//! Ed25519-signierter Ring-3-Massenspeicher-Treiber-Server `storage-drv.elf` (Microkernel `Phase B`).
//!
//! Betreibt die echten Block-Treiber (`AHCI`, `NVMe`, `USB-BOT` via Ring-3-IPC zu `usb-drv.elf`),
//! GPT-/MBR-Erkennung und die doppelte `WriteProtectPolicy` (`WPROT`) vollständig in Ring 3
//! innerhalb der isolierten `VT-d`-`Domain 3`.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_common::drv_ipc::{
    StorageCtrlSpecWire, StoragePartWire, UsbBotDevWire, MAX_STORAGE_DRV_CONTROLLERS,
    MAX_STORAGE_PART_ENTRIES, MAX_USB_BOT_DEVICES, OP_BLK_BOOT_SUMMARY, OP_BLK_FORMAT_GPT,
    OP_BLK_FORMAT_LSBLK, OP_BLK_INIT_CONTROLLERS, OP_BLK_LIST_NAMES, OP_BLK_PART_FLUSH,
    OP_BLK_PART_LIST, OP_BLK_PART_READ, OP_BLK_PART_UNLOCK_RW, OP_BLK_PART_WRITE, OP_BLK_READ_HEX,
    OP_BLK_REBIND_USB, OP_BLK_SHUTDOWN_ALL, OP_BLK_TEST_WRITE, OP_BLK_UNLOCK_TEST, OP_USB_BOT_LIST,
    OP_USB_BOT_SCSI_CMD, PART_FLAG_IS_ESP, PART_FLAG_IS_FERRUM_TEST, PART_FLAG_IS_PROTECTED,
    PART_FLAG_REMOVABLE, PART_FLAG_RW_ALLOWED, STORAGE_CTRL_KIND_AHCI,
    STORAGE_CTRL_KIND_NOTE_PCIE_AHCI, STORAGE_CTRL_KIND_NVME,
};
use ferrum_common::kimg::crc32_ieee;
use ferrum_common::uabi::{
    copy_fixed_str, CAP_DRV_DMA_POOL, CAP_DRV_PEER_EP, CAP_DRV_PEER_SHMEM, CAP_DRV_XFER_SHMEM,
    DRV_XFER_SHMEM_BYTES, OP_DRV_INJECT_FAULT_COMMON,
};
use ferrum_common::HalPlatform;
use ferrum_hal_storage::ahci::port::AhciDiskPort;
use ferrum_hal_storage::gpt::{format_guid, read_partitions_into};
use ferrum_hal_storage::nvme::NvmeNamespaceDrive;
use ferrum_hal_storage::scsi::{
    cdb_inquiry, cdb_read10, cdb_read16, cdb_read_capacity10, cdb_read_capacity16,
    cdb_synchronize_cache10, cdb_test_unit_ready, cdb_write10, cdb_write16, parse_inquiry,
    parse_read_capacity10, parse_read_capacity16,
};
use ferrum_hal_storage::{
    BlockDevice, BlockDeviceInfo, FirstStorageError, GptDiskLayout, GptPartitionKind,
    PartitionScheme, StorageError, StorageTransport, WriteGuardMode, WriteProtectPolicy,
};
use ferrum_storage_drv::wprot::{
    authorize_write, is_immutable_protected_guid, PartitionAccessToken, PartitionPolicyEntry,
    ERRNO_WRITE_PROTECTED,
};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::pci_proxy::UserPciBus;
use ferrum_user_rt::syscall::{
    sys_call_words, sys_exit, sys_mem_map, sys_recv, sys_reply, MEM_MAP_FLAG_WRITE,
};

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[unsafe(no_mangle)]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(1)
}

/// Zusätzlicher `SharedMem`-Slot für `storage-drv` <-> `usb-drv` Bulk-Daten (vom Supervisor vergeben).
const CAP_STORAGE_USB_SHMEM: u32 = 14;

/// Legacy-Ping-Opcodes.
const OP_BLK_PING: u16 = 0x0001;
const OP_BLK_STATUS: u16 = 0x0002;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskId {
    slot: u16,
    generation: u16,
}

impl DiskId {
    const fn pack(self) -> u32 {
        (self.slot as u32) | ((self.generation as u32) << 16)
    }

    const fn unpack(v: u32) -> Self {
        Self {
            slot: (v & 0xFFFF) as u16,
            generation: (v >> 16) as u16,
        }
    }
}

struct UsbBotHandle {
    bot_idx: u16,
    info: BlockDeviceInfo,
    first_err: Option<FirstStorageError>,
}

enum DiskBackend {
    Ahci(Box<AhciDiskPort>),
    Nvme(Box<NvmeNamespaceDrive>),
    UsbBot(Box<UsbBotHandle>),
}

struct RegisteredDisk {
    id: DiskId,
    name: [u8; 12],
    name_len: u8,
    info: BlockDeviceInfo,
    layout: Box<GptDiskLayout>,
    write_mode: WriteGuardMode,
    part_tokens: [PartitionAccessToken; ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
    backend: DiskBackend,
}

impl RegisteredDisk {
    fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("?")
    }

    fn set_name(name: &str) -> ([u8; 12], u8) {
        let mut out = [0u8; 12];
        let n = name.len().min(out.len());
        out[..n].copy_from_slice(&name.as_bytes()[..n]);
        (out, n as u8)
    }

    fn format_part_name(&self, part_idx: usize) -> String {
        let mut s = String::new();
        let _ = write!(s, "{}p{}", self.name_str(), part_idx + 1);
        s
    }
}

/// Alloziert `GptDiskLayout` direkt auf dem Ring-3-Heap und initialisiert alle Enums explizit.
#[inline(never)]
fn alloc_gpt_layout_boxed() -> Box<GptDiskLayout> {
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

/// Führt eine SCSI-BOT-Transaktion per Ring-3-IPC (`CAP_DRV_PEER_EP` → `usb-drv.elf`) aus.
fn usb_bot_ipc_scsi(
    usb_shm_ptr: *mut u8,
    handle: &mut UsbBotHandle,
    cdb: &[u8],
    data: &mut [u8],
    dir_in: bool,
) -> Result<(), StorageError> {
    if usb_shm_ptr.is_null() || data.len() > DRV_XFER_SHMEM_BYTES || cdb.len() > 16 {
        return Err(StorageError::UnalignedBuffer);
    }
    if !dir_in && !data.is_empty() {
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), usb_shm_ptr, data.len());
        }
    }
    let mut cdb_pad = [0u8; 16];
    cdb_pad[..cdb.len()].copy_from_slice(cdb);
    let cdb_lo = u64::from_le_bytes([
        cdb_pad[0], cdb_pad[1], cdb_pad[2], cdb_pad[3], cdb_pad[4], cdb_pad[5], cdb_pad[6],
        cdb_pad[7],
    ]);
    let cdb_hi = u64::from_le_bytes([
        cdb_pad[8],
        cdb_pad[9],
        cdb_pad[10],
        cdb_pad[11],
        cdb_pad[12],
        cdb_pad[13],
        cdb_pad[14],
        cdb_pad[15],
    ]);
    // Bit 16..23 = dir_in, Bit 24..31 = use_peer_shmem (1 -> usb_storage_mem!)
    let w0 = (handle.bot_idx as u64) | ((u64::from(dir_in)) << 16) | (1u64 << 24);
    let words = [w0, data.len() as u64, cdb_lo, cdb_hi, cdb.len() as u64];
    let rep = sys_call_words(CAP_DRV_PEER_EP, OP_USB_BOT_SCSI_CMD, words);
    if rep.status == 0 {
        if dir_in && !data.is_empty() {
            unsafe {
                core::ptr::copy_nonoverlapping(usb_shm_ptr, data.as_mut_ptr(), data.len());
            }
        }
        Ok(())
    } else {
        if handle.first_err.is_none() {
            handle.first_err = Some(FirstStorageError {
                step: "usb_bot_ipc",
                attempt: 1,
                err: StorageError::DeviceError,
                raw_status: rep.status as u32,
                raw_detail: 0,
            });
        }
        Err(StorageError::DeviceError)
    }
}

struct UsbBotIpcBorrow<'a> {
    handle: &'a mut UsbBotHandle,
    usb_shm_ptr: *mut u8,
}

impl BlockDevice for UsbBotIpcBorrow<'_> {
    fn info(&self) -> &BlockDeviceInfo {
        &self.handle.info
    }

    fn read_blocks(
        &mut self,
        start_lba: u64,
        buf: &mut [u8],
        _plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let total =
            ferrum_hal_storage::block::validate_io_range(&self.handle.info, start_lba, buf.len())?;
        let bs = self.handle.info.logical_block_size as usize;
        let max_blk = self.handle.info.max_transfer_blocks.max(1) as u64;
        let mut done = 0u64;
        while done < total {
            let chunk = (total - done).min(max_blk);
            let bytes = (chunk as usize) * bs;
            let dst_off = (done as usize) * bs;
            let lba = start_lba + done;
            if lba > u32::MAX as u64 {
                let cdb = cdb_read16(lba, chunk as u32);
                usb_bot_ipc_scsi(
                    self.usb_shm_ptr,
                    self.handle,
                    &cdb,
                    &mut buf[dst_off..dst_off + bytes],
                    true,
                )?;
            } else {
                let cdb = cdb_read10(lba as u32, chunk as u16);
                usb_bot_ipc_scsi(
                    self.usb_shm_ptr,
                    self.handle,
                    &cdb,
                    &mut buf[dst_off..dst_off + bytes],
                    true,
                )?;
            }
            done += chunk;
        }
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u64,
        buf: &[u8],
        _plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let total =
            ferrum_hal_storage::block::validate_io_range(&self.handle.info, start_lba, buf.len())?;
        let bs = self.handle.info.logical_block_size as usize;
        let max_blk = self.handle.info.max_transfer_blocks.max(1) as u64;
        let mut done = 0u64;
        let mut tmp = vec![0u8; (max_blk as usize) * bs];
        while done < total {
            let chunk = (total - done).min(max_blk);
            let bytes = (chunk as usize) * bs;
            let src_off = (done as usize) * bs;
            tmp[..bytes].copy_from_slice(&buf[src_off..src_off + bytes]);
            let lba = start_lba + done;
            if lba > u32::MAX as u64 {
                let cdb = cdb_write16(lba, chunk as u32);
                usb_bot_ipc_scsi(
                    self.usb_shm_ptr,
                    self.handle,
                    &cdb,
                    &mut tmp[..bytes],
                    false,
                )?;
            } else {
                let cdb = cdb_write10(lba as u32, chunk as u16);
                usb_bot_ipc_scsi(
                    self.usb_shm_ptr,
                    self.handle,
                    &cdb,
                    &mut tmp[..bytes],
                    false,
                )?;
            }
            done += chunk;
        }
        Ok(())
    }

    fn flush(&mut self, _plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
        let cdb = cdb_synchronize_cache10();
        usb_bot_ipc_scsi(self.usb_shm_ptr, self.handle, &cdb, &mut [], false)
    }

    fn first_error(&self) -> Option<FirstStorageError> {
        self.handle.first_err
    }
}

fn with_disk_io<R>(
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

fn fmt_size_human(bytes: u64, buf: &mut [u8; 16]) -> &str {
    struct W<'a> {
        b: &'a mut [u8],
        n: usize,
    }
    impl Write for W<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let src = s.as_bytes();
            let k = src.len().min(self.b.len().saturating_sub(self.n));
            self.b[self.n..self.n + k].copy_from_slice(&src[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut w = W { b: buf, n: 0 };
    if bytes >= 1024 * 1024 * 1024 {
        let tenths = (bytes as u128 * 10) / (1024 * 1024 * 1024);
        let _ = write!(w, "{}.{}G", tenths / 10, tenths % 10);
    } else if bytes >= 1024 * 1024 {
        let tenths = (bytes as u128 * 10) / (1024 * 1024);
        let _ = write!(w, "{}.{}M", tenths / 10, tenths % 10);
    } else {
        let _ = write!(w, "{}K", bytes / 1024);
    }
    let n = w.n;
    core::str::from_utf8(&buf[..n]).unwrap_or("?")
}

struct StorageServerState {
    disks: Vec<RegisteredDisk>,
    next_slot: u16,
    next_gen: u16,
    atapi_skipped: u8,
    notes: Vec<String>,
    diag_errors: Vec<String>,
}

impl StorageServerState {
    fn new() -> Self {
        Self {
            disks: Vec::new(),
            next_slot: 0,
            next_gen: 1,
            atapi_skipped: 0,
            notes: Vec::new(),
            diag_errors: Vec::new(),
        }
    }

    fn alloc_disk_id(&mut self) -> DiskId {
        let slot = self.next_slot;
        self.next_slot = self.next_slot.wrapping_add(1);
        let gen = self.next_gen;
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        DiskId {
            slot,
            generation: gen,
        }
    }

    fn resolve_target(&self, spec: &str) -> Option<(usize, Option<usize>)> {
        if let Some(idx) = self.disks.iter().position(|d| d.name_str() == spec) {
            return Some((idx, None));
        }
        if let Some(p_pos) = spec.rfind('p') {
            let base = &spec[..p_pos];
            let num_str = &spec[p_pos + 1..];
            if let Ok(pnum) = num_str.parse::<usize>() {
                if pnum >= 1 {
                    if let Some(didx) = self.disks.iter().position(|d| d.name_str() == base) {
                        if pnum <= self.disks[didx].layout.count {
                            return Some((didx, Some(pnum - 1)));
                        }
                    }
                }
            }
        }
        None
    }

    fn init_usb_bot_disks(
        &mut self,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
        scratch: &mut [u8],
    ) -> usize {
        if usb_shm_ptr.is_null() {
            return 0;
        }
        // `words[0] = 1` → `usb-drv.elf` schreibt in das geteilte `usb_storage_mem`!
        let rep = sys_call_words(CAP_DRV_PEER_EP, OP_USB_BOT_LIST, [1, 0, 0, 0, 0]);
        if rep.status != 0 {
            return 0;
        }
        let count = (rep.words[0] as usize).min(MAX_USB_BOT_DEVICES);
        let mut bot_devs = Vec::with_capacity(count);
        for i in 0..count {
            let mut raw = [0u8; UsbBotDevWire::SIZE];
            unsafe {
                core::ptr::copy_nonoverlapping(
                    usb_shm_ptr.add(i * UsbBotDevWire::SIZE),
                    raw.as_mut_ptr(),
                    UsbBotDevWire::SIZE,
                );
            }
            if let Some(d) = UsbBotDevWire::from_le_bytes(&raw) {
                bot_devs.push(d);
            }
        }

        let mut usb_idx = 0usize;
        let mut bound = 0usize;
        for d in bot_devs {
            let mut handle = Box::new(UsbBotHandle {
                bot_idx: d.bot_idx,
                info: BlockDeviceInfo {
                    transport: StorageTransport::UsbBot,
                    logical_block_size: 512,
                    physical_block_size: 512,
                    total_blocks: 0,
                    max_transfer_blocks: 128,
                    removable: true,
                    hw_read_only: false,
                    model: [0; 40],
                    model_len: 0,
                    serial: [0; 20],
                    serial_len: 0,
                },
                first_err: None,
            });

            let inq_cdb = cdb_inquiry(36);
            let mut ibuf = [0u8; 36];
            if usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &inq_cdb, &mut ibuf, true).is_ok() {
                if let Some(inq) = parse_inquiry(&ibuf) {
                    let mut combined = [0u8; 25];
                    combined[0..8].copy_from_slice(&inq.vendor);
                    combined[8] = b' ';
                    combined[9..25].copy_from_slice(&inq.product);
                    handle.info.model_len =
                        BlockDeviceInfo::copy_trimmed_ascii(&combined, &mut handle.info.model);
                    handle.info.removable = true;
                }
            }

            let tur_cdb = cdb_test_unit_ready();
            const TUR_BACKOFF_US: [u64; 6] = [2_000, 5_000, 15_000, 15_000, 15_000, 15_000];
            let mut ready = false;
            for &delay_us in &TUR_BACKOFF_US {
                if usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &tur_cdb, &mut [], true).is_ok() {
                    ready = true;
                    break;
                }
                plat.stall_us(delay_us);
            }

            let mut cap_ok = false;
            if ready {
                let c10 = cdb_read_capacity10();
                let mut cb = [0u8; 8];
                if usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &c10, &mut cb, true).is_ok() {
                    if let Some((tot_opt, bs)) = parse_read_capacity10(&cb) {
                        if let Some(total) = tot_opt {
                            handle.info.total_blocks = total;
                            handle.info.logical_block_size = bs;
                            handle.info.physical_block_size = bs;
                            handle.info.max_transfer_blocks = (64 * 1024 / bs.max(512)).max(1);
                            cap_ok = true;
                        } else {
                            let c16 = cdb_read_capacity16(32);
                            let mut cb16 = [0u8; 32];
                            if usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &c16, &mut cb16, true)
                                .is_ok()
                            {
                                if let Some((total, bs16)) = parse_read_capacity16(&cb16) {
                                    handle.info.total_blocks = total;
                                    handle.info.logical_block_size = bs16;
                                    handle.info.physical_block_size = bs16;
                                    handle.info.max_transfer_blocks =
                                        (64 * 1024 / bs16.max(512)).max(1);
                                    cap_ok = true;
                                }
                            }
                        }
                    }
                }
            }

            if !cap_ok {
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] USB-BOT HC{} A{} {:04X}:{:04X} ready={} cap_failed",
                    d.hc_idx, d.dev_addr, d.vendor_id, d.product_id, ready
                );
                self.diag_errors.push(msg);
                continue;
            }

            let info = handle.info;
            let mut layout = alloc_gpt_layout_boxed();
            {
                let mut borrow = UsbBotIpcBorrow {
                    handle: &mut handle,
                    usb_shm_ptr,
                };
                if read_partitions_into(&mut borrow, plat, scratch, &mut layout).is_err() {
                    layout.scheme = PartitionScheme::None;
                    layout.count = 0;
                }
            }
            let mut nbuf = String::new();
            let _ = write!(nbuf, "usb{}", usb_idx);
            usb_idx += 1;
            let (name, name_len) = RegisteredDisk::set_name(&nbuf);
            let id = self.alloc_disk_id();
            self.disks.push(RegisteredDisk {
                id,
                name,
                name_len,
                info,
                layout,
                write_mode: WriteProtectPolicy::initial_mode(&info),
                part_tokens: [PartitionAccessToken::ReadOnly;
                    ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
                backend: DiskBackend::UsbBot(handle),
            });
            bound += 1;
        }
        bound
    }

    fn init_controllers(
        &mut self,
        specs: &[StorageCtrlSpecWire],
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) {
        self.disks.clear();
        self.notes.clear();
        self.diag_errors.clear();
        self.atapi_skipped = 0;

        let mut scratch = vec![0u8; 4096];
        let mut sata_idx = 0usize;
        let mut nvme_idx = 0usize;
        let mut noop = || {};

        for sp in specs {
            let bus = (sp.bdf >> 8) as u8;
            let dev = ((sp.bdf >> 3) & 0x1F) as u8;
            let func = (sp.bdf & 0x07) as u8;

            if sp.kind == STORAGE_CTRL_KIND_NOTE_PCIE_AHCI {
                let mut note = String::new();
                let _ = write!(
                    note,
                    "[BLK] note: PCIe-AHCI {:04X}:{:04X} at {:02X}:{:02X}.{} detected (kernel.a1502 built with storage-nvme only)",
                    sp.vendor_id, sp.device_id, bus, dev, func
                );
                self.notes.push(note);
                continue;
            }

            // MSE + BME (auch nach einem `drvkill storage`-Respawn!) sicher aktivieren.
            let mut pci_bus = UserPciBus::new(sp.pci_cap_slot as u32, sp.bdf);
            let _ = pci_bus.write_command_safe(0x0006, 0);
            let bar_off = sp.bar_phys & 0xFFF;
            let Some(bar_virt_base) = plat.map_and_register_mmio_bar(
                sp.mmio_cap_slot as u32,
                sp.bar_phys & !0xFFF,
                sp.bar_len.saturating_add(bar_off),
            ) else {
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] MMIO-Map failed {:02X}:{:02X}.{} BAR=0x{:X}",
                    bus, dev, func, sp.bar_phys
                );
                self.diag_errors.push(msg);
                continue;
            };
            let bar_virt = (bar_virt_base as u64) + bar_off;

            if sp.kind == STORAGE_CTRL_KIND_AHCI {
                match unsafe {
                    ferrum_hal_storage::ahci::probe_and_init_ports(bar_virt, plat, &mut noop)
                } {
                    Ok(mut res) => {
                        self.atapi_skipped = self.atapi_skipped.saturating_add(res.atapi_skipped);
                        for slot in res.disks.iter_mut().take(res.disk_count) {
                            if let Some(mut disk) = slot.take() {
                                let info = *disk.info();
                                let mut layout = alloc_gpt_layout_boxed();
                                if read_partitions_into(&mut disk, plat, &mut scratch, &mut layout)
                                    .is_err()
                                {
                                    layout.scheme = PartitionScheme::None;
                                    layout.count = 0;
                                }
                                let mut nbuf = String::new();
                                let _ = write!(nbuf, "sata{}", sata_idx);
                                sata_idx += 1;
                                let (name, name_len) = RegisteredDisk::set_name(&nbuf);
                                let id = self.alloc_disk_id();
                                self.disks.push(RegisteredDisk {
                                    id,
                                    name,
                                    name_len,
                                    info,
                                    layout,
                                    write_mode: WriteProtectPolicy::initial_mode(&info),
                                    part_tokens: [PartitionAccessToken::ReadOnly;
                                        ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
                                    backend: DiskBackend::Ahci(Box::new(disk)),
                                });
                            }
                        }
                    }
                    Err(e) => {
                        let mut msg = String::new();
                        let _ = write!(
                            msg,
                            "[BLK-ERR] AHCI {:02X}:{:02X}.{} {:04X}:{:04X} ABAR=0x{:X} err={}",
                            bus,
                            dev,
                            func,
                            sp.vendor_id,
                            sp.device_id,
                            sp.bar_phys,
                            e.as_str()
                        );
                        self.diag_errors.push(msg);
                    }
                }
            } else if sp.kind == STORAGE_CTRL_KIND_NVME {
                match unsafe { NvmeNamespaceDrive::init(bar_virt, plat, &mut noop) } {
                    Ok(mut drv) => {
                        let info = *drv.info();
                        let mut layout = alloc_gpt_layout_boxed();
                        if read_partitions_into(&mut drv, plat, &mut scratch, &mut layout).is_err()
                        {
                            layout.scheme = PartitionScheme::None;
                            layout.count = 0;
                        }
                        let mut nbuf = String::new();
                        let _ = write!(nbuf, "nvme{}n1", nvme_idx);
                        nvme_idx += 1;
                        let (name, name_len) = RegisteredDisk::set_name(&nbuf);
                        let id = self.alloc_disk_id();
                        self.disks.push(RegisteredDisk {
                            id,
                            name,
                            name_len,
                            info,
                            layout,
                            write_mode: WriteProtectPolicy::initial_mode(&info),
                            part_tokens: [PartitionAccessToken::ReadOnly;
                                ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
                            backend: DiskBackend::Nvme(Box::new(drv)),
                        });
                    }
                    Err(e) => {
                        let mut msg = String::new();
                        let _ = write!(
                            msg,
                            "[BLK-ERR] NVMe {:02X}:{:02X}.{} {:04X}:{:04X} BAR0=0x{:X} err={}",
                            bus,
                            dev,
                            func,
                            sp.vendor_id,
                            sp.device_id,
                            sp.bar_phys,
                            e.as_str()
                        );
                        self.diag_errors.push(msg);
                    }
                }
            }
        }

        // Danach USB-BOT-Geräte über Ring-3-IPC an `usb-drv.elf` einbinden!
        let _ = self.init_usb_bot_disks(usb_shm_ptr, plat, &mut scratch);
    }

    fn format_boot_summary(&self) -> String {
        let mut out = String::new();
        for note in &self.notes {
            out.push_str(note);
            out.push('\n');
        }
        if self.disks.is_empty() && self.diag_errors.is_empty() {
            out.push_str("[BLK] 0 block device(s) detected\n");
            return out;
        }
        for d in &self.disks {
            let mut sbuf = [0u8; 16];
            let sz = fmt_size_human(d.info.capacity_bytes(), &mut sbuf);
            let _ = write!(
                out,
                "[BLK] {} {} {} ({}B, {}, {}):",
                d.name_str(),
                d.info.transport.as_str(),
                sz,
                d.info.logical_block_size,
                d.write_mode.as_str(),
                d.layout.scheme.as_str()
            );
            if d.layout.count == 0 {
                let _ = write!(out, " (no partitions)");
            } else {
                for (i, p) in d.layout.as_slice().iter().enumerate() {
                    let mut pbuf = [0u8; 16];
                    let psz = fmt_size_human(
                        p.block_count()
                            .saturating_mul(d.info.logical_block_size as u64),
                        &mut pbuf,
                    );
                    if i > 0 {
                        let _ = write!(out, " |");
                    }
                    if !p.name_str().is_empty() {
                        let _ = write!(
                            out,
                            " p{} {} '{}' {}",
                            i + 1,
                            p.kind.as_str(),
                            p.name_str(),
                            psz
                        );
                    } else {
                        let _ = write!(out, " p{} {} {}", i + 1, p.kind.as_str(), psz);
                    }
                }
            }
            out.push('\n');
        }
        for err in &self.diag_errors {
            out.push_str(err);
            out.push('\n');
        }
        out
    }

    fn format_lsblk(&self) -> String {
        let mut out = String::new();
        if self.disks.is_empty() {
            let _ = writeln!(out, "[BLK] no block devices detected");
            return out;
        }
        let _ = writeln!(
            out,
            "NAME     TRAN       SECT    SIZE MODE     MODEL / PARTITIONS"
        );
        for d in &self.disks {
            let mut sbuf = [0u8; 16];
            let sz = fmt_size_human(d.info.capacity_bytes(), &mut sbuf);
            let _ = writeln!(
                out,
                "{:<8} {:<10} {:>4} {:>7} {:<8} {}",
                d.name_str(),
                d.info.transport.as_str(),
                d.info.logical_block_size,
                sz,
                d.write_mode.as_str(),
                d.info.model_str()
            );
            let part_count = d.layout.as_slice().len();
            for (i, p) in d.layout.as_slice().iter().enumerate() {
                let mut pbuf = [0u8; 16];
                let psz = fmt_size_human(
                    p.block_count()
                        .saturating_mul(d.info.logical_block_size as u64),
                    &mut pbuf,
                );
                let pmode = if WriteProtectPolicy::is_protected_partition_kind(p.kind) {
                    "RO-PROT"
                } else if matches!(
                    d.write_mode,
                    WriteGuardMode::TestRangeUnlocked { start_lba, end_lba_inclusive }
                    if p.first_lba >= start_lba && p.last_lba <= end_lba_inclusive
                ) {
                    "RW-TEST"
                } else {
                    "RO"
                };
                let branch = if i + 1 == part_count {
                    " └─"
                } else {
                    " ├─"
                };
                let _ = writeln!(
                    out,
                    "{}p{:<4} {:<10} {:>4} {:>7} {:<8} LBA {}..{} '{}'",
                    branch,
                    i + 1,
                    p.kind.as_str(),
                    d.info.logical_block_size,
                    psz,
                    pmode,
                    p.first_lba,
                    p.last_lba,
                    p.name_str()
                );
            }
        }
        out
    }

    fn format_gpt(&self, dev_name: &str) -> String {
        let mut out = String::new();
        let Some((idx, _)) = self.resolve_target(dev_name) else {
            let _ = writeln!(out, "[BLK] unknown device '{}'", dev_name);
            return out;
        };
        let d = &self.disks[idx];
        let l = &d.layout;
        let mut gbuf = [0u8; 36];
        let _ = writeln!(
            out,
            "[GPT] {} scheme={} pmbr={} backup={} hdr_crc={} ent_crc={} usable={}..{}",
            d.name_str(),
            l.scheme.as_str(),
            l.has_protective_mbr,
            l.used_backup_header,
            l.header_crc_ok,
            l.entries_crc_ok,
            l.first_usable_lba,
            l.last_usable_lba
        );
        let _ = writeln!(
            out,
            "      disk_guid={}",
            format_guid(&l.disk_guid, &mut gbuf)
        );
        for (i, p) in l.as_slice().iter().enumerate() {
            let mut tbuf = [0u8; 36];
            let _ = writeln!(
                out,
                "  p{}: {} {}..{} ({} blk) '{}' {}",
                i + 1,
                p.kind.as_str(),
                p.first_lba,
                p.last_lba,
                p.block_count(),
                p.name_str(),
                format_guid(&p.type_guid, &mut tbuf)
            );
        }
        out
    }

    fn cmd_read_hex(
        &mut self,
        spec: &str,
        rel_lba: u64,
        count: u64,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) -> String {
        let mut out = String::new();
        let Some((didx, pidx)) = self.resolve_target(spec) else {
            let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
            return out;
        };
        let disk = &mut self.disks[didx];
        let bs = disk.info.logical_block_size as usize;
        let abs_lba = if let Some(pi) = pidx {
            disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
        } else {
            rel_lba
        };
        let cnt = count.clamp(1, 4) as usize;
        let mut buf = vec![0u8; cnt * bs];
        let res = with_disk_io(disk, usb_shm_ptr, |dev| {
            dev.read_blocks(abs_lba, &mut buf, plat)
        });
        if let Err(e) = res {
            let _ = writeln!(
                out,
                "[BLK-ERR] read {} lba={} err={}",
                spec,
                abs_lba,
                e.as_str()
            );
            return out;
        }
        let crc = crc32_ieee(&buf);
        let _ = writeln!(
            out,
            "[BLK] READ {} lba={} ({} blk, {} B) crc32=0x{:08X}",
            spec,
            abs_lba,
            cnt,
            buf.len(),
            crc
        );
        let preview = buf.len().min(64);
        for row in (0..preview).step_by(16) {
            let _ = write!(out, "  {:04X}:", row);
            for &b in &buf[row..row + 16] {
                let _ = write!(out, " {:02X}", b);
            }
            let _ = write!(out, "  ");
            for &b in &buf[row..row + 16] {
                let ch = if matches!(b, 0x20..=0x7E) {
                    b as char
                } else {
                    '.'
                };
                out.push(ch);
            }
            out.push('\n');
        }
        out
    }

    fn cmd_unlock_test(&mut self, spec: &str) -> String {
        let mut out = String::new();
        let Some((didx, Some(pidx))) = self.resolve_target(spec) else {
            let _ = writeln!(
                out,
                "[BLK] REFUSED: specify a dedicated FERRUM-TEST partition (e.g. usb0p2)"
            );
            return out;
        };
        let disk = &mut self.disks[didx];
        let part = disk.layout.partitions[pidx];
        if is_immutable_protected_guid(&part.type_guid)
            || (part.kind != GptPartitionKind::FerrumTest && part.name_str() != "FERRUM-TEST")
        {
            let _ = writeln!(
                out,
                "[BLK] REFUSED: '{}' is {} (only FerrumTest / 'FERRUM-TEST' allowed)",
                spec,
                part.kind.as_str()
            );
            return out;
        }
        disk.write_mode = WriteGuardMode::TestRangeUnlocked {
            start_lba: part.first_lba,
            end_lba_inclusive: part.last_lba,
        };
        disk.part_tokens[pidx] = PartitionAccessToken::ReadWrite;
        let _ = writeln!(
            out,
            "[BLK] UNLOCKED {} (LBA {}..{}) for safe test-write",
            spec, part.first_lba, part.last_lba
        );
        out
    }

    fn cmd_test_write(
        &mut self,
        spec: &str,
        rel_lba: u64,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) -> String {
        let mut out = String::new();
        let Some((didx, pidx)) = self.resolve_target(spec) else {
            let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
            return out;
        };
        let disk = &mut self.disks[didx];
        let abs_lba = if let Some(pi) = pidx {
            disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
        } else {
            rel_lba
        };

        if let Some(pi) = pidx {
            let part = &disk.layout.partitions[pi];
            let entry = PartitionPolicyEntry {
                type_guid: part.type_guid,
                start_lba: part.first_lba,
                sector_count: part.block_count(),
                token: disk.part_tokens[pi],
            };
            if authorize_write(&entry, rel_lba, 1).is_err() {
                let _ = writeln!(
                    out,
                    "[BLK] REFUSED: target '{}' lba={} is write-protected (WPROT)",
                    spec, abs_lba
                );
                return out;
            }
        }
        if let Err(e) = WriteProtectPolicy::check_write_allowed(
            &disk.info,
            &disk.layout,
            disk.write_mode,
            abs_lba,
            1,
        ) {
            let _ = writeln!(
                out,
                "[BLK] REFUSED: target '{}' lba={} is write-protected ({})",
                spec,
                abs_lba,
                e.as_str()
            );
            return out;
        }

        let bs = disk.info.logical_block_size as usize;
        let mut orig = vec![0u8; bs];
        let mut pat = vec![0u8; bs];
        let mut back = vec![0u8; bs];
        for (i, b) in pat.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(37)) ^ 0xA5) as u8;
        }
        let pat_crc = crc32_ieee(&pat);

        let r1 = with_disk_io(disk, usb_shm_ptr, |dev| {
            dev.read_blocks(abs_lba, &mut orig, plat)
        });
        if let Err(e) = r1 {
            let _ = writeln!(out, "[BLK-ERR] test-write read-save failed: {}", e.as_str());
            return out;
        }
        let orig_crc = crc32_ieee(&orig);

        let w1 = with_disk_io(disk, usb_shm_ptr, |dev| {
            dev.write_blocks(abs_lba, &pat, plat)?;
            dev.flush(plat)?;
            dev.read_blocks(abs_lba, &mut back, plat)
        });
        with_disk_io(disk, usb_shm_ptr, |dev| {
            let _ = dev.write_blocks(abs_lba, &orig, plat);
            let _ = dev.flush(plat);
        });

        match w1 {
            Ok(()) => {
                let back_crc = crc32_ieee(&back);
                if back_crc == pat_crc {
                    let _ = writeln!(
                        out,
                        "[BLK] TEST-WRITE PASS {} lba={} (pat_crc=0x{:08X} orig_restored=0x{:08X})",
                        spec, abs_lba, back_crc, orig_crc
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "[BLK-ERR] TEST-WRITE CRC MISMATCH {} want=0x{:08X} got=0x{:08X}",
                        spec, pat_crc, back_crc
                    );
                }
            }
            Err(e) => {
                let _ = writeln!(out, "[BLK-ERR] test-write failed: {}", e.as_str());
            }
        }
        out
    }

    fn format_device_names(&self) -> String {
        let mut out = String::new();
        for d in &self.disks {
            out.push_str(d.name_str());
            out.push('\n');
            for i in 0..d.layout.count {
                let _ = writeln!(out, "{}p{}", d.name_str(), i + 1);
            }
        }
        out
    }

    fn build_part_list(&self) -> Vec<StoragePartWire> {
        let mut out = Vec::new();
        for d in &self.disks {
            for (i, p) in d.layout.as_slice().iter().enumerate() {
                if out.len() >= MAX_STORAGE_PART_ENTRIES {
                    break;
                }
                let is_protected = WriteProtectPolicy::is_protected_partition_kind(p.kind)
                    || is_immutable_protected_guid(&p.type_guid);
                let is_ferrum_test =
                    p.kind == GptPartitionKind::FerrumTest || p.name_str() == "FERRUM-TEST";
                let rw_allowed = !is_protected && (d.info.removable || is_ferrum_test);
                let mut flags = 0u16;
                if d.info.removable {
                    flags |= PART_FLAG_REMOVABLE;
                }
                if rw_allowed {
                    flags |= PART_FLAG_RW_ALLOWED;
                }
                if p.kind == GptPartitionKind::EfiSystem {
                    flags |= PART_FLAG_IS_ESP;
                }
                if is_ferrum_test {
                    flags |= PART_FLAG_IS_FERRUM_TEST;
                }
                if is_protected {
                    flags |= PART_FLAG_IS_PROTECTED;
                }
                let dev_name = d.format_part_name(i);
                out.push(StoragePartWire {
                    disk_slot: d.id.slot,
                    disk_gen: d.id.generation,
                    part_idx: i as u16,
                    flags,
                    logical_block_size: d.info.logical_block_size,
                    _pad: 0,
                    first_lba: p.first_lba,
                    last_lba: p.last_lba,
                    dev_name: copy_fixed_str::<16>(&dev_name),
                    part_name: copy_fixed_str::<16>(p.name_str()),
                });
            }
        }
        out
    }
}

fn write_str_to_shm(dst: *mut u8, s: &str) -> usize {
    if dst.is_null() {
        return 0;
    }
    let bytes = s.as_bytes();
    let n = bytes.len().min(DRV_XFER_SHMEM_BYTES);
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n);
    }
    n
}

fn read_str_from_shm(src: *const u8, len: usize) -> String {
    if src.is_null() || len == 0 {
        return String::new();
    }
    let n = len.min(256);
    let mut tmp = vec![0u8; n];
    unsafe {
        core::ptr::copy_nonoverlapping(src, tmp.as_mut_ptr(), n);
    }
    String::from(core::str::from_utf8(&tmp).unwrap_or(""))
}

fn map_rw_shm(cap: u32) -> *mut u8 {
    let addr = sys_mem_map(cap, 0, MEM_MAP_FLAG_WRITE);
    if addr > 0 {
        addr as usize as *mut u8
    } else {
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn drv_main() -> ! {
    let mut plat = UserHalPlatform::new(CAP_DRV_DMA_POOL, 2_500_000_000);
    let xfer_ptr = map_rw_shm(CAP_DRV_XFER_SHMEM);
    let vfs_peer_ptr = map_rw_shm(CAP_DRV_PEER_SHMEM);
    let usb_shm_ptr = map_rw_shm(CAP_STORAGE_USB_SHMEM);

    let mut state = StorageServerState::new();
    let mut part_io_buf: Vec<u8> = Vec::new();

    loop {
        let msg = sys_recv(0, 0);
        if msg.status != 0 || msg.is_pulse {
            continue;
        }

        match msg.op_code {
            OP_BLK_PING => {
                let _ = sys_reply(msg.reply_cap, 0, [0x5354_4F52, 0, 0, 0, 0]);
            }
            OP_BLK_STATUS => {
                let total_parts: usize = state.disks.iter().map(|d| d.layout.count).sum();
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [state.disks.len() as u64, total_parts as u64, 0, 0, 0],
                );
            }
            OP_BLK_INIT_CONTROLLERS => {
                let count = (msg.words[0] as usize).min(MAX_STORAGE_DRV_CONTROLLERS);
                let mut specs = Vec::with_capacity(count);
                if !xfer_ptr.is_null() {
                    for i in 0..count {
                        let mut raw = [0u8; StorageCtrlSpecWire::SIZE];
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                xfer_ptr.add(i * StorageCtrlSpecWire::SIZE),
                                raw.as_mut_ptr(),
                                StorageCtrlSpecWire::SIZE,
                            );
                        }
                        if let Some(sp) = StorageCtrlSpecWire::from_le_bytes(&raw) {
                            specs.push(sp);
                        }
                    }
                }
                state.init_controllers(&specs, usb_shm_ptr, &mut plat);
                let total_parts: usize = state.disks.iter().map(|d| d.layout.count).sum();
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [state.disks.len() as u64, total_parts as u64, 0, 0, 0],
                );
            }
            OP_BLK_REBIND_USB => {
                let mut detached: Vec<u32> = Vec::new();
                let mut kept = Vec::new();
                for d in state.disks.drain(..) {
                    match d.backend {
                        DiskBackend::UsbBot(_) => detached.push(d.id.pack()),
                        other => kept.push(RegisteredDisk {
                            backend: other,
                            ..d
                        }),
                    }
                }
                state.disks = kept;
                let mut scratch = vec![0u8; 4096];
                let bound = state.init_usb_bot_disks(usb_shm_ptr, &mut plat, &mut scratch);
                let det_cnt = detached.len().min(32);
                if !xfer_ptr.is_null() {
                    for (i, &id_u32) in detached.iter().take(det_cnt).enumerate() {
                        let b = id_u32.to_le_bytes();
                        unsafe {
                            core::ptr::copy_nonoverlapping(b.as_ptr(), xfer_ptr.add(i * 4), 4);
                        }
                    }
                }
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [det_cnt as u64, bound as u64, state.disks.len() as u64, 0, 0],
                );
            }
            OP_BLK_BOOT_SUMMARY => {
                let s = state.format_boot_summary();
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_FORMAT_LSBLK => {
                let s = state.format_lsblk();
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_FORMAT_GPT => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let s = state.format_gpt(spec.trim());
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_READ_HEX => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let lba = msg.words[1];
                let cnt = msg.words[2];
                let s = state.cmd_read_hex(spec.trim(), lba, cnt, usb_shm_ptr, &mut plat);
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_UNLOCK_TEST => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let s = state.cmd_unlock_test(spec.trim());
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_TEST_WRITE => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let lba = msg.words[1];
                let s = state.cmd_test_write(spec.trim(), lba, usb_shm_ptr, &mut plat);
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_LIST_NAMES => {
                let s = state.format_device_names();
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_SHUTDOWN_ALL => {
                for d in &mut state.disks {
                    match d.backend {
                        DiskBackend::Nvme(ref mut n) => n.shutdown_notify(&mut plat),
                        _ => {
                            let _ = with_disk_io(d, usb_shm_ptr, |dev| dev.flush(&mut plat));
                        }
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [0; 5]);
            }
            OP_BLK_PART_LIST => {
                let use_peer = msg.words[0] != 0;
                let dst = if use_peer { vfs_peer_ptr } else { xfer_ptr };
                let parts = state.build_part_list();
                let cnt = parts.len().min(MAX_STORAGE_PART_ENTRIES);
                if !dst.is_null() {
                    for (i, p) in parts.iter().take(cnt).enumerate() {
                        let raw = p.to_le_bytes();
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                raw.as_ptr(),
                                dst.add(i * StoragePartWire::SIZE),
                                StoragePartWire::SIZE,
                            );
                        }
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [cnt as u64, 0, 0, 0, 0]);
            }
            OP_BLK_PART_READ => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let part_idx = (msg.words[0] >> 32) as usize;
                let rel_lba = msg.words[1];
                let byte_len = msg.words[2] as usize;
                if vfs_peer_ptr.is_null() || byte_len == 0 || byte_len > DRV_XFER_SHMEM_BYTES {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let Some(part) = disk.layout.as_slice().get(part_idx).copied() else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let bs = disk.info.logical_block_size as usize;
                if bs == 0 || !byte_len.is_multiple_of(bs) {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let blocks = (byte_len / bs) as u64;
                let Some(abs_lba) = part.first_lba.checked_add(rel_lba) else {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                };
                let Some(end) = abs_lba.checked_add(blocks) else {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                };
                if end > part.last_lba.saturating_add(1) {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                }
                if part_io_buf.len() < byte_len {
                    part_io_buf.resize(byte_len, 0);
                }
                let res = with_disk_io(disk, usb_shm_ptr, |dev| {
                    dev.read_blocks(abs_lba, &mut part_io_buf[..byte_len], &mut plat)
                });
                match res {
                    Ok(()) => {
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                part_io_buf.as_ptr(),
                                vfs_peer_ptr,
                                byte_len,
                            );
                        }
                        let _ = sys_reply(msg.reply_cap, 0, [byte_len as u64, 0, 0, 0, 0]);
                    }
                    Err(_) => {
                        let _ = sys_reply(msg.reply_cap, -2, [0; 5]);
                    }
                }
            }
            OP_BLK_PART_WRITE => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let part_idx = (msg.words[0] >> 32) as usize;
                let rel_lba = msg.words[1];
                let byte_len = msg.words[2] as usize;
                if vfs_peer_ptr.is_null() || byte_len == 0 || byte_len > DRV_XFER_SHMEM_BYTES {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let Some(part) = disk.layout.as_slice().get(part_idx).copied() else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let bs = disk.info.logical_block_size as usize;
                if bs == 0 || !byte_len.is_multiple_of(bs) {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let blocks = (byte_len / bs) as u64;
                // Doppelte WPROT-Schranke #1: `wprot::authorize_write` (GUID + Token + Range)!
                let policy = PartitionPolicyEntry {
                    type_guid: part.type_guid,
                    start_lba: part.first_lba,
                    sector_count: part.block_count(),
                    token: disk.part_tokens[part_idx],
                };
                if let Err(errno) = authorize_write(&policy, rel_lba, blocks) {
                    let _ = sys_reply(msg.reply_cap, errno, [0; 5]);
                    continue;
                }
                let Some(abs_lba) = part.first_lba.checked_add(rel_lba) else {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                };
                // Doppelte WPROT-Schranke #2: `WriteProtectPolicy::check_write_allowed`!
                if WriteProtectPolicy::check_write_allowed(
                    &disk.info,
                    &disk.layout,
                    disk.write_mode,
                    abs_lba,
                    blocks,
                )
                .is_err()
                {
                    let _ = sys_reply(msg.reply_cap, ERRNO_WRITE_PROTECTED, [0; 5]);
                    continue;
                }
                if part_io_buf.len() < byte_len {
                    part_io_buf.resize(byte_len, 0);
                }
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        vfs_peer_ptr,
                        part_io_buf.as_mut_ptr(),
                        byte_len,
                    );
                }
                let res = with_disk_io(disk, usb_shm_ptr, |dev| {
                    dev.write_blocks(abs_lba, &part_io_buf[..byte_len], &mut plat)
                });
                match res {
                    Ok(()) => {
                        let _ = sys_reply(msg.reply_cap, 0, [byte_len as u64, 0, 0, 0, 0]);
                    }
                    Err(_) => {
                        let _ = sys_reply(msg.reply_cap, -2, [0; 5]);
                    }
                }
            }
            OP_BLK_PART_FLUSH => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let res = with_disk_io(disk, usb_shm_ptr, |dev| dev.flush(&mut plat));
                let _ = sys_reply(msg.reply_cap, if res.is_ok() { 0 } else { -2 }, [0; 5]);
            }
            OP_BLK_PART_UNLOCK_RW => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let part_idx = (msg.words[0] >> 32) as usize;
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let Some(part) = disk.layout.as_slice().get(part_idx).copied() else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let is_protected = WriteProtectPolicy::is_protected_partition_kind(part.kind)
                    || is_immutable_protected_guid(&part.type_guid);
                let is_ferrum_test =
                    part.kind == GptPartitionKind::FerrumTest || part.name_str() == "FERRUM-TEST";
                if is_protected || (!disk.info.removable && !is_ferrum_test) {
                    let _ = sys_reply(msg.reply_cap, ERRNO_WRITE_PROTECTED, [0; 5]);
                    continue;
                }
                disk.write_mode = WriteGuardMode::TestRangeUnlocked {
                    start_lba: part.first_lba,
                    end_lba_inclusive: part.last_lba,
                };
                disk.part_tokens[part_idx] = PartitionAccessToken::ReadWrite;
                let _ = sys_reply(msg.reply_cap, 0, [0; 5]);
            }
            OP_DRV_INJECT_FAULT_COMMON => {
                // Gezielter Ring-3-#PF für den Live-Supervisor-Recovery-Test (`drvkill storage`)!
                unsafe {
                    core::arch::asm!("mov {0}, [0]", out(reg) _, options(nostack, readonly));
                }
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
            _ => {
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
        }
    }
}
