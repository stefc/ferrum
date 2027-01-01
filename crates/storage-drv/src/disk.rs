//! Blockgeräte-Abstraktion (`DiskId`, `DiskBackend`, `RegisteredDisk`) und Heap-Layout-Allokator.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt::Write;

use ferrum_hal_storage::ahci::port::AhciDiskPort;
use ferrum_hal_storage::nvme::NvmeNamespaceDrive;
use ferrum_hal_storage::{
    BlockDevice, BlockDeviceInfo, GptDiskLayout, GptPartitionKind, PartitionScheme, WriteGuardMode,
};
use ferrum_storage_drv::wprot::PartitionAccessToken;

pub use ferrum_storage_drv::{fmt_size_human, DiskId};

use ferrum_storage_drv::usb_bot::{UsbBotHandle, UsbBotIpcBorrow};

pub enum DiskBackend {
    Ahci(Box<AhciDiskPort>),
    Nvme(Box<NvmeNamespaceDrive>),
    UsbBot(Box<UsbBotHandle>),
}

pub struct RegisteredDisk {
    pub id: DiskId,
    pub name: [u8; 12],
    pub name_len: u8,
    pub info: BlockDeviceInfo,
    pub layout: Box<GptDiskLayout>,
    pub write_mode: WriteGuardMode,
    pub part_tokens: [PartitionAccessToken; ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
    /// Gepackte Hardware-Adresse für UEFI-Boot-Device-Path:
    /// `transport (1=AHCI, 2=NVMe) | (pci_bdf << 8) | (port_or_nsid << 24)`.
    pub hw_loc: u64,
    pub backend: DiskBackend,
}

impl RegisteredDisk {
    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("?")
    }

    pub fn set_name(name: &str) -> ([u8; 12], u8) {
        let mut out = [0u8; 12];
        let n = name.len().min(out.len());
        out[..n].copy_from_slice(&name.as_bytes()[..n]);
        (out, n as u8)
    }

    pub fn format_part_name(&self, part_idx: usize) -> String {
        let mut s = String::new();
        let _ = write!(s, "{}p{}", self.name_str(), part_idx + 1);
        s
    }
}

/// Alloziert `GptDiskLayout` direkt auf dem Ring-3-Heap und initialisiert alle Enums explizit.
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

pub fn with_disk_io<R>(
    disk: &mut RegisteredDisk,
    usb_shm_ptr: *mut u8,
    f: impl FnOnce(&mut dyn BlockDevice) -> R,
) -> R {
    match disk.backend {
        DiskBackend::Ahci(ref mut a) => f(a.as_mut()),
        DiskBackend::Nvme(ref mut n) => f(n.as_mut()),
        DiskBackend::UsbBot(ref mut u) => {
            let mut b = UsbBotIpcBorrow {
                handle: u,
                usb_shm_ptr,
            };
            f(&mut b)
        }
    }
}
