//! Dreistufiger Auto-Mount-Matcher für `/boot/efi` (`FAT32, ro`) und optionales `/mnt/data` (`exFAT, rw`).

use alloc::string::String;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal::fs::{probe_and_mount, FsKind};
use ferrum_hal::storage::GptPartitionKind;

use crate::drivers::storage::{BlockSubsystem, PartitionRef};
use crate::drivers::usb::UsbSubsystem;

use super::{AdoptMountRequest, KernelPartitionIo, MountMode, VfsState};

/// Bewertungsstufe für die Auswahl der echten `FERRUMOS`-Boot-ESP (schützt interne macOS-`EFI`!).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EspMatchTier {
    /// Stufe 3 (QEMU-AHCI/NVMe-Fallback): `!removable`, **nur** wenn Label `FERRUMOS` UND `/FERRUM.TXT`.
    NonRemovableFerrumOs = 1,
    /// Stufe 2 (generischer Boot-USB): `removable`, enthält `/EFI/BOOT/BOOTX64.EFI` oder `BOOTIA32.EFI`.
    RemovableGenericBoot = 2,
    /// Stufe 1 (exakter MacBook-Test-Stick): `removable` + (`LABEL == FERRUMOS` oder `/FERRUM.TXT`).
    RemovableFerrumOs = 3,
}

/// Reine Bewertungsfunktion für die 3-stufige Boot-ESP-Auswahl (Host-unit-testbar).
pub fn classify_esp_candidate(
    removable: bool,
    label: &str,
    has_ferrum_txt: bool,
    has_efi_boot_bin: bool,
) -> Option<EspMatchTier> {
    let is_ferrum_label = label.eq_ignore_ascii_case("FERRUMOS");
    if removable && (is_ferrum_label || has_ferrum_txt) {
        Some(EspMatchTier::RemovableFerrumOs)
    } else if removable && has_efi_boot_bin {
        Some(EspMatchTier::RemovableGenericBoot)
    } else if !removable && is_ferrum_label && has_ferrum_txt {
        Some(EspMatchTier::NonRemovableFerrumOs)
    } else {
        None
    }
}

/// Sucht die Boot-ESP (`FAT32`, strikt Read-Only!) und optional eine zweite `exFAT`-Datenpartition
/// (`FERRUM-TEST` / `FERRUM-DATA`) auf demselben Stick und hängt sie unter `/boot/efi` bzw.
/// `/mnt/data` ein. Schreibt `[FS]`-/`[FS-ERR]`-Meldungen über `emit`.
#[inline(never)]
pub fn auto_mount_boot_esp<F: FnMut(&str)>(
    vfs: &mut VfsState,
    storage: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
    mut emit: F,
) {
    let mut best: Option<(
        EspMatchTier,
        PartitionRef,
        String,
        ferrum_hal::fs::FsVolumeStats,
        u64,
        ferrum_hal::fs::MountedVolume,
    )> = None;
    let disk_count = storage.disks.len();

    for di in 0..disk_count {
        let removable = storage.disks[di].info.removable;
        let part_count = storage.disks[di].layout.count;
        for pi in 0..part_count {
            let Some(pref) = storage.disks[di].partition_ref(pi) else {
                continue;
            };
            if !matches!(
                pref.kind,
                GptPartitionKind::EfiSystem | GptPartitionKind::MicrosoftBasicData
            ) {
                continue;
            }
            let dev_part = storage.disks[di].format_part_name(pi);
            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref,
                read_only: true,
            };
            let Ok(mut vol) = probe_and_mount(&mut io, true) else {
                continue;
            };
            if vol.as_fs() != FsKind::Fat32 {
                continue;
            }
            let stats = vol
                .stats(&mut io)
                .unwrap_or_else(|_| ferrum_hal::fs::FsVolumeStats {
                    kind: FsKind::Fat32,
                    label: String::new(),
                    logical_block_size: 512,
                    cluster_size_bytes: 512,
                    total_clusters: 0,
                    free_clusters: None,
                });
            let has_ferrum_txt = vol.stat_path("/FERRUM.TXT", &mut io).is_ok();
            let has_efi_bin = vol.stat_path("/EFI/BOOT/BOOTX64.EFI", &mut io).is_ok()
                || vol.stat_path("/EFI/BOOT/BOOTIA32.EFI", &mut io).is_ok();

            if let Some(tier) =
                classify_esp_candidate(removable, &stats.label, has_ferrum_txt, has_efi_bin)
            {
                let size_mib = pref
                    .block_count()
                    .saturating_mul(pref.logical_block_size as u64)
                    / (1024 * 1024);
                let replace = best.as_ref().is_none_or(|(bt, _, _, _, _, _)| tier > *bt);
                if replace {
                    best = Some((tier, pref, dev_part, stats, size_mib, vol));
                }
            }
        }
    }

    let Some((_, boot_pref, dev_name, boot_stats, size_mib, boot_vol)) = best else {
        let mut msg = String::new();
        let _ = writeln!(
            msg,
            "[FS-ERR] automount /boot/efi failed: no FERRUMOS FAT32 ESP found ({} disk(s) scanned)",
            disk_count
        );
        emit(&msg);
        return;
    };

    let boot_label = boot_stats.label.clone();
    match vfs.adopt_mounted_volume(
        AdoptMountRequest {
            mountpoint: "/boot/efi",
            device_name: &dev_name,
            pref: boot_pref,
            requested_mode: Some(MountMode::ReadOnly),
            volume: boot_vol,
            pre_stats: Some(boot_stats),
        },
        storage,
        usb,
        plat,
    ) {
        Ok((stats, _)) => {
            let mut msg = String::new();
            let _ = writeln!(
                msg,
                "[FS] /boot/efi -> {} ({} '{}', {} MiB, ro)",
                dev_name,
                stats.kind.as_str(),
                if boot_label.is_empty() {
                    stats.label.as_str()
                } else {
                    boot_label.as_str()
                },
                size_mib
            );
            emit(&msg);
        }
        Err(e) => {
            let mut msg = String::new();
            let _ = writeln!(
                msg,
                "[FS-ERR] automount /boot/efi ({}) failed: {}",
                dev_name,
                e.as_str()
            );
            emit(&msg);
            return;
        }
    }

    // Bonus: Falls auf demselben Boot-Stick eine 2. exFAT-Partition ('FERRUM-TEST', 'FERRUM-DATA'
    // oder Microsoft Basic Data mit exFAT) existiert, diese ohne doppeltes Probing übernehmen
    // (per Default `rw` unter /mnt/data, Fallback `ro` gemäß `WriteProtectPolicy`).
    let mut data_candidates = alloc::vec::Vec::new();
    for d in &storage.disks {
        if d.id != boot_pref.disk_id {
            continue;
        }
        for pi in 0..d.layout.count {
            let p = &d.layout.partitions[pi];
            if p.first_lba == boot_pref.first_lba {
                continue;
            }
            if p.name_str() == "FERRUM-TEST"
                || p.name_str() == "FERRUM-DATA"
                || p.kind == GptPartitionKind::FerrumTest
                || p.kind == GptPartitionKind::MicrosoftBasicData
            {
                if let Some(pref) = d.partition_ref(pi) {
                    let size_mib = pref
                        .block_count()
                        .saturating_mul(pref.logical_block_size as u64)
                        / (1024 * 1024);
                    data_candidates.push((pref, d.format_part_name(pi), size_mib));
                }
            }
        }
    }
    for (dpref, dname, dmib) in data_candidates {
        let probed = {
            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref: dpref,
                read_only: true,
            };
            match probe_and_mount(&mut io, true) {
                Ok(mut v) if v.as_fs() == FsKind::ExFat => {
                    let pre_stats = v.stats(&mut io).ok();
                    Some((v, pre_stats))
                }
                _ => None,
            }
        };
        if let Some((vol, pre_stats)) = probed {
            if let Ok((stats, actual_mode)) = vfs.adopt_mounted_volume(
                AdoptMountRequest {
                    mountpoint: "/mnt/data",
                    device_name: &dname,
                    pref: dpref,
                    requested_mode: None,
                    volume: vol,
                    pre_stats,
                },
                storage,
                usb,
                plat,
            ) {
                let mut msg = String::new();
                let _ = writeln!(
                    msg,
                    "[FS] /mnt/data -> {} ({} '{}', {} MiB, {})",
                    dname,
                    stats.kind.as_str(),
                    stats.label,
                    dmib,
                    actual_mode.as_str()
                );
                emit(&msg);
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_removable_ferrumos_usb_over_internal_macos_esp_and_supports_qemu_sata() {
        // Interne macOS-ESP ('EFI', ohne FERRUM.TXT): niemals mounten!
        assert_eq!(classify_esp_candidate(false, "EFI", false, true), None);
        // Echter MacBook-USB-Stick: höchste Stufe 1
        assert_eq!(
            classify_esp_candidate(true, "FERRUMOS", true, true),
            Some(EspMatchTier::RemovableFerrumOs)
        );
        // Generischer Boot-USB: Stufe 2
        assert_eq!(
            classify_esp_candidate(true, "UNTITLED", false, true),
            Some(EspMatchTier::RemovableGenericBoot)
        );
        // QEMU-AHCI-Boot-Image: Stufe 3 (nur mit Label FERRUMOS UND FERRUM.TXT)
        assert_eq!(
            classify_esp_candidate(false, "FERRUMOS", true, true),
            Some(EspMatchTier::NonRemovableFerrumOs)
        );
        assert!(
            EspMatchTier::RemovableFerrumOs > EspMatchTier::RemovableGenericBoot
                && EspMatchTier::RemovableGenericBoot > EspMatchTier::NonRemovableFerrumOs
        );
    }

    #[test]
    fn automount_adopts_probed_volumes_with_single_mount_pass() {
        use core::cell::Cell;
        use ferrum_hal::fs::exfat::boot::ExFatBootSector;
        use ferrum_hal::fs::PartitionIo;
        use ferrum_hal::storage::{
            BlockDeviceInfo, PartitionScheme, StorageTransport, WriteGuardMode,
        };

        struct CountingExFatIo<'a> {
            img: &'a [u8],
            reads: Cell<u32>,
            boot_region_reads: Cell<u32>,
        }
        impl PartitionIo for CountingExFatIo<'_> {
            fn logical_block_size(&self) -> u32 {
                512
            }
            fn total_blocks(&self) -> u64 {
                (self.img.len() / 512) as u64
            }
            fn read_only(&self) -> bool {
                true
            }
            fn read_blocks(
                &mut self,
                rel_lba: u64,
                buf: &mut [u8],
            ) -> Result<(), ferrum_hal::fs::FsError> {
                self.reads.set(self.reads.get() + 1);
                if rel_lba == 0 && buf.len() == 12 * 512 {
                    self.boot_region_reads.set(self.boot_region_reads.get() + 1);
                }
                let start = (rel_lba as usize) * 512;
                let end = start + buf.len();
                buf.copy_from_slice(&self.img[start..end]);
                Ok(())
            }
            fn write_blocks(
                &mut self,
                _rel_lba: u64,
                _buf: &[u8],
            ) -> Result<(), ferrum_hal::fs::FsError> {
                Err(ferrum_hal::fs::FsError::ReadOnlyMount)
            }
            fn flush(&mut self) -> Result<(), ferrum_hal::fs::FsError> {
                Ok(())
            }
        }

        // Minimales, prüfsummengültiges exFAT-Image (64 Sektoren à 512 B)
        let mut img = alloc::vec![0u8; 64 * 512];
        img[3..11].copy_from_slice(b"EXFAT   ");
        img[72..80].copy_from_slice(&64u64.to_le_bytes()); // volume_length
        img[80..84].copy_from_slice(&24u32.to_le_bytes()); // fat_offset
        img[84..88].copy_from_slice(&4u32.to_le_bytes()); // fat_length
        img[88..92].copy_from_slice(&28u32.to_le_bytes()); // cluster_heap_offset
        img[92..96].copy_from_slice(&36u32.to_le_bytes()); // cluster_count
        img[96..100].copy_from_slice(&2u32.to_le_bytes()); // root_cluster
        img[108] = 9; // 512 B/Sektor
        img[109] = 0; // 1 Sektor/Cluster
        img[110] = 1; // 1 FAT
        img[510] = 0x55;
        img[511] = 0xAA;
        let csum = ExFatBootSector::compute_boot_checksum(&img[..11 * 512], 512);
        for off in (0..512).step_by(4) {
            img[11 * 512 + off..11 * 512 + off + 4].copy_from_slice(&csum.to_le_bytes());
        }
        // FAT-Eintrag 2 = EOC
        img[24 * 512 + 8..24 * 512 + 12].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

        let mut io = CountingExFatIo {
            img: &img,
            reads: Cell::new(0),
            boot_region_reads: Cell::new(0),
        };
        let mut vol = probe_and_mount(&mut io, true).expect("exFAT probe");
        let stats = vol.stats(&mut io).expect("exFAT stats");
        // BootChecksum-Region muss exakt in 1 Multi-Sektor-Read (12 Sektoren) gelesen worden sein.
        assert_eq!(io.boot_region_reads.get(), 1);
        let reads_after_probe = io.reads.get();

        // Dummy-Block-Device mit FERRUM-TEST-Partition registrieren und Volume OHNE zweiten Read übernehmen.
        let mut layout = crate::drivers::storage::registry::alloc_gpt_layout_boxed();
        layout.scheme = PartitionScheme::Gpt;
        layout.partitions[0] = ferrum_hal::storage::GptPartitionEntry {
            kind: GptPartitionKind::FerrumTest,
            type_guid: ferrum_hal::storage::gpt::GUID_MICROSOFT_BASIC_DATA,
            unique_guid: [0; 16],
            first_lba: 0,
            last_lba: 63,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        layout.count = 1;
        let info = BlockDeviceInfo {
            transport: StorageTransport::UsbBot,
            logical_block_size: 512,
            physical_block_size: 512,
            total_blocks: 64,
            max_transfer_blocks: 32,
            removable: true,
            hw_read_only: false,
            model: [0; 40],
            model_len: 0,
            serial: [0; 20],
            serial_len: 0,
        };
        let mut storage = BlockSubsystem::empty();
        storage
            .disks
            .push(crate::drivers::storage::registry::RegisteredBlockDisk {
                id: crate::drivers::storage::DiskId {
                    slot: 0,
                    generation: 1,
                },
                name: crate::drivers::storage::registry::RegisteredBlockDisk::set_name("usb0").0,
                name_len: 4,
                bdf: None,
                info,
                layout,
                write_mode: WriteGuardMode::ReadOnlyRemovable,
                backend: crate::drivers::storage::registry::DiskBackend::UsbBot(
                    alloc::boxed::Box::new(crate::drivers::storage::usb_bot_bind::UsbBotHandle {
                        controller_idx: 0,
                        dev_addr: 1,
                        bot: ferrum_hal::usb::bot::BotTransport {
                            route: ferrum_hal::usb::UsbRouteInfo::from_root_port(1),
                            dev_addr: 1,
                            speed: ferrum_hal::usb::UsbSpeed::High,
                            max_packet0: 64,
                            iface_num: 0,
                            in_ep_addr: 0x81,
                            out_ep_addr: 0x02,
                            pair: ferrum_hal::usb::UsbBulkPairHandle(0),
                            cmd_dma_phys: 0,
                            next_tag: 1,
                        },
                        bounce_cpu: 0,
                        bounce_dma: 0,
                        info,
                        first_err: None,
                    }),
                ),
                last_err: None,
            });
        let pref = storage.disks[0].partition_ref(0).unwrap();
        let mut usb = UsbSubsystem::empty();
        struct DummyPlat;
        impl HalPlatform for DummyPlat {
            fn stall_us(&mut self, _us: u64) {}
            fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _phys: u64, _pages: usize) {}
            fn read_tsc(&self) -> u64 {
                0
            }
        }
        let mut plat = DummyPlat;
        let mut vfs = VfsState::new();
        let (_adopted, mode) = vfs
            .adopt_mounted_volume(
                AdoptMountRequest {
                    mountpoint: "/mnt/data",
                    device_name: "usb0p1",
                    pref,
                    requested_mode: None,
                    volume: vol,
                    pre_stats: Some(stats),
                },
                &mut storage,
                &mut usb,
                &mut plat,
            )
            .expect("adopt exFAT");
        assert_eq!(mode, MountMode::ReadWrite);
        assert_eq!(io.reads.get(), reads_after_probe);
    }
}
