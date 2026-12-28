//! Dreistufiger Auto-Mount-Matcher für `/boot/efi` (`FAT32, ro`) und optionales `/mnt/data` (`exFAT, rw`).

use alloc::string::String;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal::fs::{probe_and_mount, FsKind};
use ferrum_hal::storage::GptPartitionKind;

use crate::drivers::storage::{BlockSubsystem, PartitionRef};
use crate::drivers::usb::UsbSubsystem;

use super::{KernelPartitionIo, MountMode, VfsState};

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
    let mut best: Option<(EspMatchTier, PartitionRef, String, String, u64)> = None;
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
            let label = vol
                .stats(&mut io)
                .map(|s| s.label)
                .unwrap_or_else(|_| String::new());
            let has_ferrum_txt = vol.stat_path("/FERRUM.TXT", &mut io).is_ok();
            let has_efi_bin = vol.stat_path("/EFI/BOOT/BOOTX64.EFI", &mut io).is_ok()
                || vol.stat_path("/EFI/BOOT/BOOTIA32.EFI", &mut io).is_ok();

            if let Some(tier) =
                classify_esp_candidate(removable, &label, has_ferrum_txt, has_efi_bin)
            {
                let size_mib = pref
                    .block_count()
                    .saturating_mul(pref.logical_block_size as u64)
                    / (1024 * 1024);
                let replace = best.as_ref().is_none_or(|(bt, _, _, _, _)| tier > *bt);
                if replace {
                    best = Some((tier, pref, dev_part, label, size_mib));
                }
            }
        }
    }

    let Some((_, boot_pref, dev_name, label, size_mib)) = best else {
        let mut msg = String::new();
        let _ = writeln!(
            msg,
            "[FS-ERR] automount /boot/efi failed: no FERRUMOS FAT32 ESP found ({} disk(s) scanned)",
            disk_count
        );
        emit(&msg);
        return;
    };

    match vfs.mount_partition(
        super::MountRequest {
            mountpoint: "/boot/efi",
            device_name: &dev_name,
            pref: boot_pref,
            requested_mode: Some(MountMode::ReadOnly),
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
                if label.is_empty() {
                    stats.label.as_str()
                } else {
                    label.as_str()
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
    // oder Microsoft Basic Data mit exFAT) existiert, diese per Default `rw` unter /mnt/data einhängen
    // (Fallback `ro`, falls durch `WriteProtectPolicy` geschützt).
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
        let mut io = KernelPartitionIo {
            disks: &mut storage.disks,
            usb,
            plat,
            pref: dpref,
            read_only: true,
        };
        let is_exfat = probe_and_mount(&mut io, true).is_ok_and(|v| v.as_fs() == FsKind::ExFat);
        if is_exfat {
            if let Ok((stats, actual_mode)) = vfs.mount_partition(
                super::MountRequest {
                    mountpoint: "/mnt/data",
                    device_name: &dname,
                    pref: dpref,
                    requested_mode: None,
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
}
