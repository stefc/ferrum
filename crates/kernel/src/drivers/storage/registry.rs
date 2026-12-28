//! Generationssichere Block-Device-Registry (`DiskId`, `PartitionRef`, `WriteProtectPolicy`-Schranke).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci_scan::PciBdf;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425"
))]
use ferrum_hal::storage::ahci::port::AhciDiskPort;
#[cfg(feature = "target-a1502")]
use ferrum_hal::storage::nvme::NvmeNamespaceDrive;
use ferrum_hal::storage::{
    BlockDevice, BlockDeviceInfo, FirstStorageError, GptDiskLayout, GptPartitionKind,
    PartitionScheme, StorageError, WriteGuardMode, WriteProtectPolicy,
};

use crate::drivers::usb::UsbSubsystem;

use super::usb_bot_bind::{UsbBotBorrow, UsbBotHandle};

/// Generationssichere Kennung eines registrierten Blockgeräts.
///
/// Schützt offene Mounts zuverlässig vor Stale-Handle-Verwechslungen nach USB-Hotplug/Rescan:
/// Wird ein Stick abgezogen und später ein neuer im selben Slot eingesteckt, steigt `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskId {
    pub slot: u16,
    pub generation: u16,
}

/// Stabiler Verweis auf eine Partition eines bestimmten [`DiskId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartitionRef {
    pub disk_id: DiskId,
    pub part_idx: usize,
    pub first_lba: u64,
    pub last_lba: u64,
    pub logical_block_size: u32,
    pub kind: GptPartitionKind,
}

impl PartitionRef {
    pub const fn block_count(&self) -> u64 {
        if self.last_lba >= self.first_lba {
            self.last_lba - self.first_lba + 1
        } else {
            0
        }
    }
}

/// Abstrahierte Backend-Referenz eines registrierten Laufwerks.
pub enum DiskBackend {
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425"
    ))]
    Ahci(Box<AhciDiskPort>),
    #[cfg(feature = "target-a1502")]
    Nvme(Box<NvmeNamespaceDrive>),
    UsbBot(Box<UsbBotHandle>),
}

/// Alloziert einen `GptDiskLayout` direkt auf dem Heap (`0 B` auf dem `16-KiB`-Kernel-Stack).
#[inline(never)]
pub fn alloc_gpt_layout_boxed() -> Box<GptDiskLayout> {
    let layout = core::alloc::Layout::new::<GptDiskLayout>();
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut GptDiskLayout };
    if raw.is_null() {
        alloc::alloc::handle_alloc_error(layout);
    }
    unsafe {
        core::ptr::addr_of_mut!((*raw).scheme).write(PartitionScheme::None);
        core::ptr::addr_of_mut!((*raw).has_protective_mbr).write(false);
        core::ptr::addr_of_mut!((*raw).used_backup_header).write(false);
        core::ptr::addr_of_mut!((*raw).header_crc_ok).write(false);
        core::ptr::addr_of_mut!((*raw).entries_crc_ok).write(false);
        core::ptr::addr_of_mut!((*raw).count).write(0);
        for p in &mut *core::ptr::addr_of_mut!((*raw).partitions) {
            core::ptr::addr_of_mut!(p.kind).write(GptPartitionKind::Other);
            core::ptr::addr_of_mut!(p.name_len).write(0);
        }
        Box::from_raw(raw)
    }
}

/// Ein im Kernel registriertes Blockgerät inkl. generationssicherer `DiskId` & GPT-Layout.
pub struct RegisteredBlockDisk {
    pub id: DiskId,
    pub name: [u8; 12],
    pub name_len: u8,
    pub bdf: Option<PciBdf>,
    pub info: BlockDeviceInfo,
    pub layout: Box<GptDiskLayout>,
    pub write_mode: WriteGuardMode,
    pub backend: DiskBackend,
    #[allow(dead_code)]
    pub last_err: Option<FirstStorageError>,
}

impl RegisteredBlockDisk {
    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("?")
    }

    pub fn set_name(name: &str) -> ([u8; 12], u8) {
        let mut out = [0u8; 12];
        let n = name.len().min(out.len());
        out[..n].copy_from_slice(&name.as_bytes()[..n]);
        (out, n as u8)
    }

    /// Erzeugt ein [`PartitionRef`] für die `0`-basierte Partition `part_idx`.
    pub fn partition_ref(&self, part_idx: usize) -> Option<PartitionRef> {
        let p = self.layout.as_slice().get(part_idx)?;
        Some(PartitionRef {
            disk_id: self.id,
            part_idx,
            first_lba: p.first_lba,
            last_lba: p.last_lba,
            logical_block_size: self.info.logical_block_size,
            kind: p.kind,
        })
    }

    /// Formatiert `<disk>p<num>` (z. B. `usb0p1`, `sata0p2`).
    pub fn format_part_name(&self, part_idx: usize) -> String {
        let mut s = String::new();
        let _ = write!(s, "{}p{}", self.name_str(), part_idx + 1);
        s
    }
}

/// Führt eine Operation auf dem konkreten Block-Backend eines registrierten Laufwerks aus.
pub fn with_disk_io<R>(
    disk: &mut RegisteredBlockDisk,
    usb: &mut UsbSubsystem,
    f: impl FnOnce(&mut dyn BlockDevice) -> R,
) -> R {
    match disk.backend {
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425"
        ))]
        DiskBackend::Ahci(ref mut a) => f(a.as_mut()),
        #[cfg(feature = "target-a1502")]
        DiskBackend::Nvme(ref mut n) => f(n.as_mut()),
        DiskBackend::UsbBot(ref mut u) => {
            let mut b = UsbBotBorrow { handle: u, usb };
            f(&mut b)
        }
    }
}

/// Liest Sektoren innerhalb einer [`PartitionRef`] unter Prüfung von `DiskId`-Generation & Grenzen.
pub fn read_partition_blocks(
    disks: &mut [RegisteredBlockDisk],
    usb: &mut UsbSubsystem,
    pref: PartitionRef,
    rel_lba: u64,
    buf: &mut [u8],
    plat: &mut dyn HalPlatform,
) -> Result<(), StorageError> {
    let disk = disks
        .iter_mut()
        .find(|d| d.id == pref.disk_id)
        .ok_or(StorageError::MediaNotPresent)?;
    let bs = pref.logical_block_size as usize;
    if bs == 0 || !buf.len().is_multiple_of(bs) {
        return Err(StorageError::UnalignedBuffer);
    }
    let blocks = (buf.len() / bs) as u64;
    let abs_lba = pref
        .first_lba
        .checked_add(rel_lba)
        .ok_or(StorageError::OutOfRange)?;
    let end = abs_lba
        .checked_add(blocks)
        .ok_or(StorageError::OutOfRange)?;
    if end > pref.last_lba.saturating_add(1) {
        return Err(StorageError::OutOfRange);
    }
    with_disk_io(disk, usb, |dev| dev.read_blocks(abs_lba, buf, plat))
}

/// Schreibt Sektoren innerhalb einer [`PartitionRef`] — erzwingt zwingend `DiskId`-Generation
/// **und** [`WriteProtectPolicy::check_write_allowed`] vor jedem Hardware-Aufruf!
pub fn write_partition_blocks(
    disks: &mut [RegisteredBlockDisk],
    usb: &mut UsbSubsystem,
    pref: PartitionRef,
    rel_lba: u64,
    buf: &[u8],
    plat: &mut dyn HalPlatform,
) -> Result<(), StorageError> {
    let disk = disks
        .iter_mut()
        .find(|d| d.id == pref.disk_id)
        .ok_or(StorageError::MediaNotPresent)?;
    let bs = pref.logical_block_size as usize;
    if bs == 0 || !buf.len().is_multiple_of(bs) {
        return Err(StorageError::UnalignedBuffer);
    }
    let blocks = (buf.len() / bs) as u64;
    let abs_lba = pref
        .first_lba
        .checked_add(rel_lba)
        .ok_or(StorageError::OutOfRange)?;
    let end = abs_lba
        .checked_add(blocks)
        .ok_or(StorageError::OutOfRange)?;
    if end > pref.last_lba.saturating_add(1) {
        return Err(StorageError::OutOfRange);
    }
    WriteProtectPolicy::check_write_allowed(
        &disk.info,
        &disk.layout,
        disk.write_mode,
        abs_lba,
        blocks,
    )?;
    with_disk_io(disk, usb, |dev| dev.write_blocks(abs_lba, buf, plat))
}

/// Flusht den volatilen Schreibcache eines über [`DiskId`] referenzierten Laufwerks.
pub fn flush_disk(
    disks: &mut [RegisteredBlockDisk],
    usb: &mut UsbSubsystem,
    disk_id: DiskId,
    plat: &mut dyn HalPlatform,
) -> Result<(), StorageError> {
    let disk = disks
        .iter_mut()
        .find(|d| d.id == disk_id)
        .ok_or(StorageError::MediaNotPresent)?;
    with_disk_io(disk, usb, |dev| dev.flush(plat))
}

/// Liefert alle registrierten Disk- und Partitionsnamen (z. B. für `Tab`-Completion).
pub fn collect_device_names(disks: &[RegisteredBlockDisk], out: &mut Vec<String>) {
    for d in disks {
        out.push(String::from(d.name_str()));
        for i in 0..d.layout.count {
            out.push(d.format_part_name(i));
        }
    }
}

/// Reiner Generation-Check (auch unabhängig von echter Hardware im Host-Unit-Test prüfbar).
#[cfg_attr(not(test), allow(dead_code))]
pub const fn matches_disk_id(existing: DiskId, requested: DiskId) -> bool {
    existing.slot == requested.slot && existing.generation == requested.generation
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_hal::storage::{GptPartitionEntry, StorageTransport};

    struct DummyPlat;
    impl HalPlatform for DummyPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _addr: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    #[test]
    fn generation_mismatch_rejects_stale_disk_id_after_usb_detach() {
        let old_id = DiskId {
            slot: 0,
            generation: 1,
        };
        let new_id = DiskId {
            slot: 0,
            generation: 2,
        };
        assert!(matches_disk_id(old_id, old_id));
        assert!(!matches_disk_id(new_id, old_id));
    }

    #[test]
    fn partition_io_always_enforces_write_protect_policy() {
        let mut layout = alloc_gpt_layout_boxed();
        layout.scheme = PartitionScheme::Gpt;
        layout.first_usable_lba = 34;
        layout.last_usable_lba = 4060;
        layout.partitions[0] = GptPartitionEntry {
            kind: GptPartitionKind::EfiSystem,
            type_guid: ferrum_hal::storage::gpt::GUID_EFI_SYSTEM,
            unique_guid: [0; 16],
            first_lba: 2048,
            last_lba: 3000,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        layout.partitions[1] = GptPartitionEntry {
            kind: GptPartitionKind::AppleApfs,
            type_guid: ferrum_hal::storage::gpt::GUID_APPLE_APFS,
            unique_guid: [0; 16],
            first_lba: 3001,
            last_lba: 4000,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        layout.count = 2;

        let info = BlockDeviceInfo {
            transport: StorageTransport::UsbBot,
            logical_block_size: 512,
            physical_block_size: 512,
            total_blocks: 4096,
            max_transfer_blocks: 64,
            removable: true,
            hw_read_only: false,
            model: [0; 40],
            model_len: 0,
            serial: [0; 20],
            serial_len: 0,
        };

        let mut usb = UsbSubsystem::empty();
        let mut plat = DummyPlat;
        let fake_bot = Box::new(UsbBotHandle {
            controller_idx: 0,
            dev_addr: 1,
            bot: ferrum_hal::usb::bot::BotTransport {
                route: ferrum_hal::usb::UsbRouteInfo::from_root_port(1),
                dev_addr: 1,
                speed: ferrum_hal::usb::UsbSpeed::Full,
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
        });
        let id = DiskId {
            slot: 0,
            generation: 1,
        };
        let mut disks = alloc::vec![RegisteredBlockDisk {
            id,
            name: RegisteredBlockDisk::set_name("usb0").0,
            name_len: 4,
            bdf: None,
            info,
            layout,
            write_mode: WriteGuardMode::TestRangeUnlocked {
                start_lba: 2048,
                end_lba_inclusive: 4000,
            },
            backend: DiskBackend::UsbBot(fake_bot),
            last_err: None,
        }];

        let efi_ref = disks[0].partition_ref(0).unwrap();
        let apfs_ref = disks[0].partition_ref(1).unwrap();
        let sector = [0u8; 512];
        assert_eq!(
            write_partition_blocks(&mut disks, &mut usb, efi_ref, 0, &sector, &mut plat),
            Err(StorageError::WriteProtected)
        );
        assert_eq!(
            write_partition_blocks(&mut disks, &mut usb, apfs_ref, 0, &sector, &mut plat),
            Err(StorageError::WriteProtected)
        );
        let stale = PartitionRef {
            disk_id: DiskId {
                slot: 0,
                generation: 99,
            },
            ..efi_ref
        };
        assert_eq!(
            read_partition_blocks(&mut disks, &mut usb, stale, 0, &mut [0u8; 512], &mut plat),
            Err(StorageError::MediaNotPresent)
        );
    }
}
