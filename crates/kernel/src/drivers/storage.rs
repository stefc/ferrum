//! Kernel-Massenspeicher-Subsystem (Milestone M8, modellspezifisch per Cargo-Feature-Flags).
//!
//! - `target-a1181`, `target-a1278`, `target-a1425`: **`SATA-AHCI`** + **`USB-BOT`** (**`0 B` NVMe**)
//! - `target-a1502` (vorbereitet für `target-a1708`): **`PCIe-NVMe`** + **`USB-BOT`** (**`0 B` SATA/AHCI**)
//!
//! **Speicher-Sicherheitsregel:**
//! Beim Kernel-Start werden ausschließlich Identifikations- (`IDENTIFY`/`INQUIRY`)
//! und Lesezugriffe (GPT/MBR-Scan) durchgeführt (`0` Sektor-Writes beim Boot).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::kimg::crc32_ieee;
use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci::{ensure_pci_power_d0, pci_read_u16, pci_write_u16, HybridPciBus};
use ferrum_hal::bus::pci_scan::{PciBdf, PciDeviceInfo};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425"
))]
use ferrum_hal::storage::ahci::port::AhciDiskPort;
#[cfg(feature = "target-a1502")]
use ferrum_hal::storage::nvme::NvmeNamespaceDrive;
use ferrum_hal::storage::scsi::{
    cdb_inquiry, cdb_read10, cdb_read16, cdb_read_capacity10, cdb_read_capacity16,
    cdb_request_sense, cdb_synchronize_cache10, cdb_test_unit_ready, cdb_write10, cdb_write16,
    parse_inquiry, parse_read_capacity10, parse_read_capacity16, parse_request_sense,
};
use ferrum_hal::storage::{
    gpt::{format_guid, read_partitions_into},
    BlockDevice, BlockDeviceInfo, FirstStorageError, GptDiskLayout, GptPartitionKind, StorageError,
    StorageTransport, WriteGuardMode, WriteProtectPolicy,
};
use ferrum_hal::usb::bot::{BotTransport, CSW_STATUS_PASSED};
use ferrum_hal::usb::ch9::{InterfaceClass, SetupPacket};
use ferrum_hal::usb::UsbBulkPairConfig;

use crate::drivers::usb::UsbSubsystem;
use crate::mm::sync::IrqSpinLock;

/// Konkretes, modellspezifisch ge-gatetes USB-BOT-Blockgerät (verknüpft mit `UsbSubsystem`).
pub struct UsbBotHandle {
    pub controller_idx: usize,
    pub dev_addr: u8,
    pub bot: BotTransport,
    pub bounce_dma: u64,
    pub info: BlockDeviceInfo,
    pub first_err: Option<FirstStorageError>,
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
fn alloc_gpt_layout_boxed() -> Box<GptDiskLayout> {
    let layout = core::alloc::Layout::new::<GptDiskLayout>();
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut GptDiskLayout };
    if raw.is_null() {
        alloc::alloc::handle_alloc_error(layout);
    }
    unsafe {
        core::ptr::addr_of_mut!((*raw).scheme).write(ferrum_hal::storage::PartitionScheme::None);
        core::ptr::addr_of_mut!((*raw).has_protective_mbr).write(false);
        core::ptr::addr_of_mut!((*raw).used_backup_header).write(false);
        core::ptr::addr_of_mut!((*raw).header_crc_ok).write(false);
        core::ptr::addr_of_mut!((*raw).entries_crc_ok).write(false);
        core::ptr::addr_of_mut!((*raw).count).write(0);
        let parts = core::ptr::addr_of_mut!((*raw).partitions)
            .cast::<ferrum_hal::storage::GptPartitionEntry>();
        for idx in 0..ferrum_hal::storage::gpt::MAX_GPT_PARTITIONS {
            let p = parts.add(idx);
            core::ptr::addr_of_mut!((*p).kind).write(GptPartitionKind::Other);
            core::ptr::addr_of_mut!((*p).name_len).write(0);
        }
        Box::from_raw(raw)
    }
}

/// Ein im Kernel registriertes Blockgerät inkl. heap-alloziertem GPT-/MBR-Layout.
pub struct RegisteredBlockDisk {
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
}

/// Eingefrorener Storage-Bring-up-Fehler für den 120-Zeichen-`[BLK-ERR]`-Flight-Recorder.
#[derive(Clone, Debug)]
pub struct StorageDiagLine {
    pub text: String,
}

/// Gesamtzustand aller erkannten Block-Laufwerke (liegt im Heap).
pub struct BlockSubsystem {
    pub disks: Vec<RegisteredBlockDisk>,
    pub diag_errors: Vec<StorageDiagLine>,
    pub notes: Vec<String>,
    #[cfg_attr(feature = "target-a1502", allow(dead_code))]
    pub atapi_skipped: u8,
}

impl BlockSubsystem {
    pub const fn empty() -> Self {
        Self {
            disks: Vec::new(),
            diag_errors: Vec::new(),
            notes: Vec::new(),
            atapi_skipped: 0,
        }
    }

    /// Prüft, ob ein USB-Gerät `(hc_idx, dev_addr)` als Massenspeicher (`[MSC]`) gebunden ist.
    pub fn is_bound_usb_msc(&self, hc_idx: usize, dev_addr: u8) -> bool {
        self.disks.iter().any(|d| {
            matches!(
                d.backend,
                DiskBackend::UsbBot(ref u)
                    if u.controller_idx == hc_idx && u.dev_addr == dev_addr
            )
        })
    }

    /// Prüft, ob ein PCI-Controller `(bdf)` aktiv als Storage-Treiber gebunden ist.
    pub fn is_bound_pci_storage(&self, bdf: PciBdf) -> bool {
        self.disks.iter().any(|d| {
            d.bdf
                .is_some_and(|b| b.matches_bdf(bdf.bus, bdf.dev, bdf.func))
        })
    }
}

fn enable_pci_mmio_and_bme(pci: &mut HybridPciBus, bdf: PciBdf) {
    let cmd = pci_read_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04);
    let want = cmd | 0x0006;
    if want != cmd {
        pci_write_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04, want);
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

/// Führt eine einzelne SCSI-BOT-Transaktion (inkl. `REQUEST SENSE` bei `CSW Status = 1`) aus.
fn usb_bot_scsi_cmd(
    handle: &mut UsbBotHandle,
    usb: &mut UsbSubsystem,
    cdb: &[u8],
    data_len: usize,
    dir_in: bool,
    plat: &mut dyn HalPlatform,
) -> Result<(), StorageError> {
    let hc = usb
        .controllers
        .get_mut(handle.controller_idx)
        .ok_or(StorageError::MediaNotPresent)?
        .controller
        .as_controller_mut();
    let out = handle
        .bot
        .execute_command(hc, 0, cdb, handle.bounce_dma, data_len, dir_in, plat)
        .map_err(|_| StorageError::ProtocolError)?;
    if out.csw_status == CSW_STATUS_PASSED {
        return Ok(());
    }
    // CSW Status 1 => REQUEST SENSE ausführen
    let sense_cdb = cdb_request_sense(18);
    let _ = handle
        .bot
        .execute_command(hc, 0, &sense_cdb, handle.bounce_dma, 18, true, plat);
    let mut sbuf = [0u8; 18];
    unsafe {
        core::ptr::copy_nonoverlapping(
            handle.bounce_dma as usize as *const u8,
            sbuf.as_mut_ptr(),
            18,
        );
    }
    let detail = parse_request_sense(&sbuf).map_or(0, |s| s.packed());
    if handle.first_err.is_none() {
        handle.first_err = Some(FirstStorageError {
            step: "bot_scsi",
            attempt: 1,
            err: StorageError::DeviceError,
            raw_status: out.csw_status as u32,
            raw_detail: detail,
        });
    }
    Err(StorageError::DeviceError)
}

/// Implementiert `BlockDevice` über ein `UsbBotHandle` + `&mut UsbSubsystem`.
struct UsbBotBorrow<'a> {
    handle: &'a mut UsbBotHandle,
    usb: &'a mut UsbSubsystem,
}

impl BlockDevice for UsbBotBorrow<'_> {
    fn info(&self) -> &BlockDeviceInfo {
        &self.handle.info
    }

    fn read_blocks(
        &mut self,
        start_lba: u64,
        buf: &mut [u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let total =
            ferrum_hal::storage::block::validate_io_range(&self.handle.info, start_lba, buf.len())?;
        let bs = self.handle.info.logical_block_size as usize;
        let max_blk = self.handle.info.max_transfer_blocks.max(1) as u64;
        let mut done = 0u64;
        while done < total {
            let chunk = (total - done).min(max_blk);
            let bytes = (chunk as usize) * bs;
            let lba = start_lba + done;
            let res = if lba > u32::MAX as u64 {
                let cdb = cdb_read16(lba, chunk as u32);
                usb_bot_scsi_cmd(self.handle, self.usb, &cdb, bytes, true, plat)
            } else {
                let cdb = cdb_read10(lba as u32, chunk as u16);
                usb_bot_scsi_cmd(self.handle, self.usb, &cdb, bytes, true, plat)
            };
            res?;
            let dst_off = (done as usize) * bs;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.handle.bounce_dma as usize as *const u8,
                    buf[dst_off..dst_off + bytes].as_mut_ptr(),
                    bytes,
                );
            }
            done += chunk;
        }
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u64,
        buf: &[u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let total =
            ferrum_hal::storage::block::validate_io_range(&self.handle.info, start_lba, buf.len())?;
        let bs = self.handle.info.logical_block_size as usize;
        let max_blk = self.handle.info.max_transfer_blocks.max(1) as u64;
        let mut done = 0u64;
        while done < total {
            let chunk = (total - done).min(max_blk);
            let bytes = (chunk as usize) * bs;
            let src_off = (done as usize) * bs;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buf[src_off..src_off + bytes].as_ptr(),
                    self.handle.bounce_dma as usize as *mut u8,
                    bytes,
                );
            }
            let lba = start_lba + done;
            let res = if lba > u32::MAX as u64 {
                let cdb = cdb_write16(lba, chunk as u32);
                usb_bot_scsi_cmd(self.handle, self.usb, &cdb, bytes, false, plat)
            } else {
                let cdb = cdb_write10(lba as u32, chunk as u16);
                usb_bot_scsi_cmd(self.handle, self.usb, &cdb, bytes, false, plat)
            };
            res?;
            done += chunk;
        }
        Ok(())
    }

    fn flush(&mut self, plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
        let cdb = cdb_synchronize_cache10();
        usb_bot_scsi_cmd(self.handle, self.usb, &cdb, 0, false, plat)
    }

    fn first_error(&self) -> Option<FirstStorageError> {
        self.handle.first_err
    }
}

/// Bindet alle erkannten Storage-Controller gemäß der aktiven Target-Feature-Flags
/// (`storage-ahci` auf `A1181`/`A1278`/`A1425`, `storage-nvme` auf `A1502`, `storage-usb` überall)
/// und liest strikt **Read-Only** die GPT-/MBR-Partitionstabellen ein.
#[inline(never)]
pub fn init_all<F: FnMut()>(
    pci_devs: &[PciDeviceInfo],
    pci_bus: &IrqSpinLock<HybridPciBus>,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
    mut pump_audio: F,
) -> BlockSubsystem {
    let mut sub = BlockSubsystem::empty();
    let mut scratch = vec![0u8; 4096];

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425"
    ))]
    init_ahci_disks(
        &mut sub,
        pci_devs,
        pci_bus,
        plat,
        &mut scratch,
        &mut pump_audio,
    );

    #[cfg(feature = "target-a1502")]
    init_nvme_disks(
        &mut sub,
        pci_devs,
        pci_bus,
        plat,
        &mut scratch,
        &mut pump_audio,
    );

    init_usb_bot_disks(&mut sub, usb, plat, &mut scratch, &mut pump_audio);

    sub
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425"
))]
#[inline(never)]
fn init_ahci_disks(
    sub: &mut BlockSubsystem,
    pci_devs: &[PciDeviceInfo],
    pci_bus: &IrqSpinLock<HybridPciBus>,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
    pump_audio: &mut dyn FnMut(),
) {
    let mut sata_idx = 0usize;
    for dev in pci_devs {
        if dev.class != 0x01 || dev.subclass != 0x06 || dev.prog_if != 0x01 {
            continue;
        }
        let abar = dev.bars[5].base_u64();
        if abar == 0 {
            continue;
        }
        let abar_len = dev.bars[5].size_u64().clamp(0x2000, 0x10_000);
        pump_audio();
        {
            let mut pci = pci_bus.lock();
            let _ = ensure_pci_power_d0(plat, &mut *pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
            enable_pci_mmio_and_bme(&mut pci, dev.bdf);
        }
        if !crate::mm::map_mmio_uc(abar, abar_len) {
            continue;
        }
        match unsafe { ferrum_hal::storage::ahci::probe_and_init_ports(abar, plat, pump_audio) } {
            Ok(mut res) => {
                sub.atapi_skipped = sub.atapi_skipped.saturating_add(res.atapi_skipped);
                for slot in res.disks.iter_mut().take(res.disk_count) {
                    if let Some(mut disk) = slot.take() {
                        let info = *disk.info();
                        let mut layout = alloc_gpt_layout_boxed();
                        if read_partitions_into(&mut disk, plat, scratch, &mut layout).is_err() {
                            layout.scheme = ferrum_hal::storage::PartitionScheme::None;
                            layout.count = 0;
                        }
                        let mut nbuf = String::new();
                        let _ = write!(nbuf, "sata{}", sata_idx);
                        sata_idx += 1;
                        let (name, name_len) = RegisteredBlockDisk::set_name(&nbuf);
                        sub.disks.push(RegisteredBlockDisk {
                            name,
                            name_len,
                            bdf: Some(dev.bdf),
                            info,
                            layout,
                            write_mode: WriteProtectPolicy::initial_mode(&info),
                            last_err: disk.first_error(),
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
                    dev.bdf.bus,
                    dev.bdf.dev,
                    dev.bdf.func,
                    dev.vendor_id,
                    dev.device_id,
                    abar,
                    e.as_str()
                );
                sub.diag_errors.push(StorageDiagLine { text: msg });
            }
        }
    }
}

#[cfg(feature = "target-a1502")]
#[inline(never)]
fn init_nvme_disks(
    sub: &mut BlockSubsystem,
    pci_devs: &[PciDeviceInfo],
    pci_bus: &IrqSpinLock<HybridPciBus>,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
    pump_audio: &mut dyn FnMut(),
) {
    let mut nvme_idx = 0usize;
    for dev in pci_devs {
        if dev.class == 0x01 && dev.subclass == 0x06 && dev.prog_if == 0x01 {
            let mut note = String::new();
            let _ = write!(
                note,
                "[BLK] note: PCIe-AHCI {:04X}:{:04X} at {:02X}:{:02X}.{} detected (kernel.a1502 built with storage-nvme only)",
                dev.vendor_id, dev.device_id, dev.bdf.bus, dev.bdf.dev, dev.bdf.func
            );
            sub.notes.push(note);
            continue;
        }
        if !ferrum_hal::storage::nvme::is_nvme_pci_device(
            dev.vendor_id,
            dev.device_id,
            dev.class,
            dev.subclass,
            dev.prog_if,
        ) {
            continue;
        }
        let bar0 = dev.bars[0].base_u64();
        if bar0 == 0 {
            continue;
        }
        let bar0_len = dev.bars[0].size_u64().clamp(0x4000, 0x10_0000);
        pump_audio();
        {
            let mut pci = pci_bus.lock();
            let _ = ensure_pci_power_d0(plat, &mut *pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
            enable_pci_mmio_and_bme(&mut pci, dev.bdf);
        }
        if !crate::mm::map_mmio_uc(bar0, bar0_len) {
            continue;
        }
        match unsafe { NvmeNamespaceDrive::init(bar0, plat, pump_audio) } {
            Ok(mut drv) => {
                let info = *drv.info();
                let mut layout = alloc_gpt_layout_boxed();
                if read_partitions_into(&mut drv, plat, scratch, &mut layout).is_err() {
                    layout.scheme = ferrum_hal::storage::PartitionScheme::None;
                    layout.count = 0;
                }
                let mut nbuf = String::new();
                let _ = write!(nbuf, "nvme{}n1", nvme_idx);
                nvme_idx += 1;
                let (name, name_len) = RegisteredBlockDisk::set_name(&nbuf);
                sub.disks.push(RegisteredBlockDisk {
                    name,
                    name_len,
                    bdf: Some(dev.bdf),
                    info,
                    layout,
                    write_mode: WriteProtectPolicy::initial_mode(&info),
                    last_err: drv.first_error(),
                    backend: DiskBackend::Nvme(Box::new(drv)),
                });
            }
            Err(e) => {
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] NVMe {:02X}:{:02X}.{} {:04X}:{:04X} BAR0=0x{:X} err={}",
                    dev.bdf.bus,
                    dev.bdf.dev,
                    dev.bdf.func,
                    dev.vendor_id,
                    dev.device_id,
                    bar0,
                    e.as_str()
                );
                sub.diag_errors.push(StorageDiagLine { text: msg });
            }
        }
    }
}

#[inline(never)]
fn init_usb_bot_disks(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
    pump_audio: &mut dyn FnMut(),
) {
    let mut usb_idx = 0usize;
    let hc_count = usb.controllers.len();
    for ci in 0..hc_count {
        let dev_count = usb.controllers[ci].inventory.count;
        for di in 0..dev_count {
            let d = usb.controllers[ci].inventory.as_slice()[di];
            let bot_iface = d.interfaces[..d.interface_count as usize]
                .iter()
                .copied()
                .find(|it| {
                    it.class_kind == InterfaceClass::MassStorageBot
                        && it.bulk_in_ep.is_some()
                        && it.bulk_out_ep.is_some()
                });
            let Some(iface) = bot_iface else {
                continue;
            };
            let (Some(ep_in), Some(ep_out)) = (iface.bulk_in_ep, iface.bulk_out_ep) else {
                continue;
            };
            pump_audio();

            if iface.alternate_setting != 0 {
                let mut empty = [];
                let hc = usb.controllers[ci].controller.as_controller_mut();
                let _ = hc.control_transfer_routed(
                    d.route,
                    d.address,
                    d.speed,
                    d.max_packet0,
                    SetupPacket::set_interface(iface.interface_number, iface.alternate_setting),
                    &mut empty,
                    false,
                    plat,
                );
            }

            let Some(cmd_dma_phys) = plat.alloc_dma_pages(1) else {
                continue;
            };
            let Some(bounce_dma) = plat.alloc_dma_pages(16) else {
                plat.free_pages(cmd_dma_phys, 1);
                continue;
            };
            let pair_res = {
                let hc = usb.controllers[ci].controller.as_controller_mut();
                hc.open_bulk_pair(
                    UsbBulkPairConfig {
                        dev_addr: d.address,
                        route: d.route,
                        speed: d.speed,
                        in_ep_num: ep_in.number(),
                        in_max_packet: ep_in.max_packet_size,
                        in_max_burst: ep_in.ss_max_burst,
                        out_ep_num: ep_out.number(),
                        out_max_packet: ep_out.max_packet_size,
                        out_max_burst: ep_out.ss_max_burst,
                    },
                    plat,
                )
            };
            let Ok(pair) = pair_res else {
                plat.free_pages(bounce_dma, 16);
                plat.free_pages(cmd_dma_phys, 1);
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] USB-BOT HC{} A{} {:04X}:{:04X} open_bulk_pair failed",
                    ci, d.address, d.vendor_id, d.product_id
                );
                sub.diag_errors.push(StorageDiagLine { text: msg });
                continue;
            };

            let bot = BotTransport {
                route: d.route,
                dev_addr: d.address,
                speed: d.speed,
                max_packet0: d.max_packet0,
                iface_num: iface.interface_number,
                in_ep_addr: ep_in.address,
                out_ep_addr: ep_out.address,
                pair,
                cmd_dma_phys,
                next_tag: 1,
            };
            let _ = bot.query_max_lun(usb.controllers[ci].controller.as_controller_mut(), plat);

            let mut handle = Box::new(UsbBotHandle {
                controller_idx: ci,
                dev_addr: d.address,
                bot,
                bounce_dma,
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
            if usb_bot_scsi_cmd(&mut handle, usb, &inq_cdb, 36, true, plat).is_ok() {
                let mut ibuf = [0u8; 36];
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        bounce_dma as usize as *const u8,
                        ibuf.as_mut_ptr(),
                        36,
                    );
                }
                if let Some(inq) = parse_inquiry(&ibuf) {
                    let mut combined = [0u8; 25];
                    combined[0..8].copy_from_slice(&inq.vendor);
                    combined[8] = b' ';
                    combined[9..25].copy_from_slice(&inq.product);
                    handle.info.model_len =
                        BlockDeviceInfo::copy_trimmed_ascii(&combined, &mut handle.info.model);
                    handle.info.removable = inq.removable || true;
                }
            }

            let tur_cdb = cdb_test_unit_ready();
            let mut ready = false;
            for _ in 0..6 {
                if usb_bot_scsi_cmd(&mut handle, usb, &tur_cdb, 0, true, plat).is_ok() {
                    ready = true;
                    break;
                }
                plat.stall_us(25_000);
                pump_audio();
            }

            let mut cap_ok = false;
            if ready {
                let c10 = cdb_read_capacity10();
                if usb_bot_scsi_cmd(&mut handle, usb, &c10, 8, true, plat).is_ok() {
                    let mut cb = [0u8; 8];
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            bounce_dma as usize as *const u8,
                            cb.as_mut_ptr(),
                            8,
                        );
                    }
                    if let Some((tot_opt, bs)) = parse_read_capacity10(&cb) {
                        if let Some(total) = tot_opt {
                            handle.info.total_blocks = total;
                            handle.info.logical_block_size = bs;
                            handle.info.physical_block_size = bs;
                            handle.info.max_transfer_blocks = (64 * 1024 / bs.max(512)).max(1);
                            cap_ok = true;
                        } else {
                            let c16 = cdb_read_capacity16(32);
                            if usb_bot_scsi_cmd(&mut handle, usb, &c16, 32, true, plat).is_ok() {
                                let mut cb16 = [0u8; 32];
                                unsafe {
                                    core::ptr::copy_nonoverlapping(
                                        bounce_dma as usize as *const u8,
                                        cb16.as_mut_ptr(),
                                        32,
                                    );
                                }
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
                let hc = usb.controllers[ci].controller.as_controller_mut();
                hc.close_bulk_pair(pair, plat);
                plat.free_pages(bounce_dma, 16);
                plat.free_pages(cmd_dma_phys, 1);
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] USB-BOT HC{} A{} {:04X}:{:04X} ready={} cap_failed",
                    ci, d.address, d.vendor_id, d.product_id, ready
                );
                sub.diag_errors.push(StorageDiagLine { text: msg });
                continue;
            }

            let info = handle.info;
            let mut layout = alloc_gpt_layout_boxed();
            {
                let mut borrow = UsbBotBorrow {
                    handle: &mut handle,
                    usb,
                };
                if read_partitions_into(&mut borrow, plat, scratch, &mut layout).is_err() {
                    layout.scheme = ferrum_hal::storage::PartitionScheme::None;
                    layout.count = 0;
                }
            }
            let mut nbuf = String::new();
            let _ = write!(nbuf, "usb{}", usb_idx);
            usb_idx += 1;
            let (name, name_len) = RegisteredBlockDisk::set_name(&nbuf);
            sub.disks.push(RegisteredBlockDisk {
                name,
                name_len,
                bdf: None,
                info,
                layout,
                write_mode: WriteProtectPolicy::initial_mode(&info),
                last_err: handle.first_err,
                backend: DiskBackend::UsbBot(handle),
            });
        }
    }
}

/// Schreibt eine kompakte Zusammenfassung aller erkannten Laufwerke & GPT-Partitionen
/// ins serielle Log und ins sichtbare „Forge Glass“-Konsolenband.
#[inline(never)]
pub fn emit_boot_summary<F: FnMut(&str)>(sub: &BlockSubsystem, mut emit: F) {
    for note in &sub.notes {
        let mut s = String::from(note.as_str());
        s.push('\n');
        emit(&s);
    }
    if sub.disks.is_empty() && sub.diag_errors.is_empty() {
        emit("[BLK] 0 block device(s) detected\n");
        return;
    }
    for d in &sub.disks {
        let mut sbuf = [0u8; 16];
        let sz = fmt_size_human(d.info.capacity_bytes(), &mut sbuf);
        let mut line = String::new();
        let _ = write!(
            line,
            "[BLK] {} {} {} ({}B, {}, {}):",
            d.name_str(),
            d.info.transport.as_str(),
            sz,
            d.info.logical_block_size,
            d.write_mode.as_str(),
            d.layout.scheme.as_str()
        );
        if d.layout.count == 0 {
            let _ = write!(line, " (no partitions)");
        } else {
            for (i, p) in d.layout.as_slice().iter().enumerate() {
                let mut pbuf = [0u8; 16];
                let psz = fmt_size_human(
                    p.block_count()
                        .saturating_mul(d.info.logical_block_size as u64),
                    &mut pbuf,
                );
                if i > 0 {
                    let _ = write!(line, " |");
                }
                if !p.name_str().is_empty() {
                    let _ = write!(
                        line,
                        " p{} {} '{}' {}",
                        i + 1,
                        p.kind.as_str(),
                        p.name_str(),
                        psz
                    );
                } else {
                    let _ = write!(line, " p{} {} {}", i + 1, p.kind.as_str(), psz);
                }
            }
        }
        line.push('\n');
        emit(&line);
    }
    for err in &sub.diag_errors {
        let mut s = err.text.clone();
        s.push('\n');
        emit(&s);
    }
}

/// Parst `<disk>` oder `<disk>p<num>` (z. B. `nvme0n1p2`, `sata0p3`, `usb0p1`) in `(disk_idx, Option<part_idx>)`.
pub fn resolve_target(sub: &BlockSubsystem, spec: &str) -> Option<(usize, Option<usize>)> {
    if let Some(idx) = sub.disks.iter().position(|d| d.name_str() == spec) {
        return Some((idx, None));
    }
    if let Some(p_pos) = spec.rfind('p') {
        let base = &spec[..p_pos];
        let num_str = &spec[p_pos + 1..];
        if let Ok(pnum) = num_str.parse::<usize>() {
            if pnum >= 1 {
                if let Some(didx) = sub.disks.iter().position(|d| d.name_str() == base) {
                    if pnum <= sub.disks[didx].layout.count {
                        return Some((didx, Some(pnum - 1)));
                    }
                }
            }
        }
    }
    None
}

/// Führt `lsblk` (Baumansicht aller Laufwerke & Partitionen) aus.
#[inline(never)]
pub fn format_lsblk(sub: &BlockSubsystem, out: &mut String) {
    if sub.disks.is_empty() {
        let _ = writeln!(out, "[BLK] no block devices detected");
        return;
    }
    let _ = writeln!(
        out,
        "NAME     TRAN       SECT    SIZE MODE     MODEL / PARTITIONS"
    );
    for d in &sub.disks {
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
            let _ = writeln!(
                out,
                " +-p{:<4} {:<10} {:>4} {:>7} {:<8} LBA {}..{} '{}'",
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
}

/// Führt `gpt <dev>` (Header, CRC32, Disk-GUID & vollständige Partitionstabelle) aus.
#[inline(never)]
pub fn format_gpt(sub: &BlockSubsystem, dev_name: &str, out: &mut String) {
    let Some((idx, _)) = resolve_target(sub, dev_name) else {
        let _ = writeln!(out, "[BLK] unknown device '{}'", dev_name);
        return;
    };
    let d = &sub.disks[idx];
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
}

fn with_disk_io<R>(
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

/// Liest `1..=4` Sektoren per DMA und formatiert die ersten `128 B` als Hex+ASCII + CRC32.
#[inline(never)]
pub fn cmd_read_hex(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    spec: &str,
    rel_lba: u64,
    count: u64,
    plat: &mut dyn HalPlatform,
    out: &mut String,
) {
    let Some((didx, pidx)) = resolve_target(sub, spec) else {
        let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
        return;
    };
    let disk = &mut sub.disks[didx];
    let bs = disk.info.logical_block_size as usize;
    let abs_lba = if let Some(pi) = pidx {
        disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
    } else {
        rel_lba
    };
    let cnt = count.clamp(1, 4) as usize;
    let mut buf = vec![0u8; cnt * bs];
    let res = with_disk_io(disk, usb, |dev| dev.read_blocks(abs_lba, &mut buf, plat));
    if let Err(e) = res {
        let _ = writeln!(
            out,
            "[BLK-ERR] read {} lba={} err={}",
            spec,
            abs_lba,
            e.as_str()
        );
        return;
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
}

/// Schaltet ausschließlich eine `FerrumTest`-Partition für `blk test-write` frei.
#[inline(never)]
pub fn cmd_unlock_test(sub: &mut BlockSubsystem, spec: &str, out: &mut String) {
    let Some((didx, Some(pidx))) = resolve_target(sub, spec) else {
        let _ = writeln!(
            out,
            "[BLK] REFUSED: specify a dedicated FERRUM-TEST partition (e.g. usb0p2)"
        );
        return;
    };
    let disk = &mut sub.disks[didx];
    let part = disk.layout.partitions[pidx];
    if part.kind != GptPartitionKind::FerrumTest && part.name_str() != "FERRUM-TEST" {
        let _ = writeln!(
            out,
            "[BLK] REFUSED: '{}' is {} (only FerrumTest / 'FERRUM-TEST' allowed)",
            spec,
            part.kind.as_str()
        );
        return;
    }
    disk.write_mode = WriteGuardMode::TestRangeUnlocked {
        start_lba: part.first_lba,
        end_lba_inclusive: part.last_lba,
    };
    let _ = writeln!(
        out,
        "[BLK] UNLOCKED {} (LBA {}..{}) for safe test-write",
        spec, part.first_lba, part.last_lba
    );
}

/// Führt den zerstörungsfreien Write->Flush->Readback-CRC32->Restore-Zyklus durch.
#[inline(never)]
pub fn cmd_test_write(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    spec: &str,
    rel_lba: u64,
    plat: &mut dyn HalPlatform,
    out: &mut String,
) {
    let Some((didx, pidx)) = resolve_target(sub, spec) else {
        let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
        return;
    };
    let disk = &mut sub.disks[didx];
    let abs_lba = if let Some(pi) = pidx {
        disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
    } else {
        rel_lba
    };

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
        return;
    }

    let bs = disk.info.logical_block_size as usize;
    let mut orig = vec![0u8; bs];
    let mut pat = vec![0u8; bs];
    let mut back = vec![0u8; bs];
    for (i, b) in pat.iter_mut().enumerate() {
        *b = ((i.wrapping_mul(37)) ^ 0xA5) as u8;
    }
    let pat_crc = crc32_ieee(&pat);

    let r1 = with_disk_io(disk, usb, |dev| dev.read_blocks(abs_lba, &mut orig, plat));
    if let Err(e) = r1 {
        let _ = writeln!(out, "[BLK-ERR] test-write read-save failed: {}", e.as_str());
        return;
    }
    let orig_crc = crc32_ieee(&orig);

    let w1 = with_disk_io(disk, usb, |dev| {
        dev.write_blocks(abs_lba, &pat, plat)?;
        dev.flush(plat)?;
        dev.read_blocks(abs_lba, &mut back, plat)
    });
    with_disk_io(disk, usb, |dev| {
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
}
