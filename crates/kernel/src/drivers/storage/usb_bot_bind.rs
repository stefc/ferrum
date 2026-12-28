//! USB-BOT-Massenspeicher-Anbindung (`xHCI`, `EHCI`, `OHCI`) inkl. sauberem Detach/Cleanup (`[TD-06]`).

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal::storage::gpt::read_partitions_into;
use ferrum_hal::storage::scsi::{
    cdb_inquiry, cdb_read10, cdb_read16, cdb_read_capacity10, cdb_read_capacity16,
    cdb_request_sense, cdb_synchronize_cache10, cdb_test_unit_ready, cdb_write10, cdb_write16,
    parse_inquiry, parse_read_capacity10, parse_read_capacity16, parse_request_sense,
};
use ferrum_hal::storage::{
    BlockDevice, BlockDeviceInfo, FirstStorageError, PartitionScheme, StorageError,
    StorageTransport, WriteProtectPolicy,
};
use ferrum_hal::usb::bot::{BotTransport, CSW_STATUS_PASSED};
use ferrum_hal::usb::ch9::{InterfaceClass, SetupPacket};
use ferrum_hal::usb::UsbBulkPairConfig;

use crate::drivers::usb::UsbSubsystem;

use super::registry::{alloc_gpt_layout_boxed, DiskBackend, RegisteredBlockDisk};
use super::{BlockSubsystem, StorageDiagLine};

/// Konkretes, modellspezifisch ge-gatetes USB-BOT-Blockgerät (verknüpft mit `UsbSubsystem`).
pub struct UsbBotHandle {
    pub controller_idx: usize,
    pub dev_addr: u8,
    pub bot: BotTransport,
    pub bounce_cpu: usize,
    pub bounce_dma: u64,
    pub info: BlockDeviceInfo,
    pub first_err: Option<FirstStorageError>,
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
    let sense_cdb = cdb_request_sense(18);
    let _ = handle
        .bot
        .execute_command(hc, 0, &sense_cdb, handle.bounce_dma, 18, true, plat);
    let mut sbuf = [0u8; 18];
    unsafe {
        core::ptr::copy_nonoverlapping(handle.bounce_cpu as *const u8, sbuf.as_mut_ptr(), 18);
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
pub struct UsbBotBorrow<'a> {
    pub handle: &'a mut UsbBotHandle,
    pub usb: &'a mut UsbSubsystem,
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
                    self.handle.bounce_cpu as *const u8,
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
                    self.handle.bounce_cpu as *mut u8,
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

/// Schließt alle Bulk-Pipes und DMA-Puffer einer `UsbBotHandle` sauber.
pub(super) fn release_usb_bot_handle(
    handle: UsbBotHandle,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
) {
    if let Some(entry) = usb.controllers.get_mut(handle.controller_idx) {
        entry
            .controller
            .as_controller_mut()
            .close_bulk_pair(handle.bot.pair, plat);
    }
    if handle.bounce_dma != 0 {
        plat.free_dma_buffer(handle.bounce_cpu as u64, handle.bounce_dma, 16);
    }
    if handle.bot.cmd_dma_phys != 0 {
        let cmd_cpu = plat.phys_to_virt(handle.bot.cmd_dma_phys) as u64;
        plat.free_dma_buffer(cmd_cpu, handle.bot.cmd_dma_phys, 1);
    }
}

#[inline(never)]
pub(super) fn init_usb_bot_disks(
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

            let Some(cmd_alloc) = plat.alloc_dma_region(1) else {
                continue;
            };
            let Some(bounce_alloc) = plat.alloc_dma_region(16) else {
                plat.free_dma_region(cmd_alloc);
                continue;
            };
            let cmd_dma_phys = cmd_alloc.dma_phys;
            let bounce_cpu = bounce_alloc.cpu_virt;
            let bounce_dma = bounce_alloc.dma_phys;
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
                plat.free_dma_region(bounce_alloc);
                plat.free_dma_region(cmd_alloc);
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
                bounce_cpu,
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
                    core::ptr::copy_nonoverlapping(bounce_cpu as *const u8, ibuf.as_mut_ptr(), 36);
                }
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
                if usb_bot_scsi_cmd(&mut handle, usb, &tur_cdb, 0, true, plat).is_ok() {
                    ready = true;
                    break;
                }
                plat.stall_us(delay_us);
                pump_audio();
            }

            let mut cap_ok = false;
            if ready {
                let c10 = cdb_read_capacity10();
                if usb_bot_scsi_cmd(&mut handle, usb, &c10, 8, true, plat).is_ok() {
                    let mut cb = [0u8; 8];
                    unsafe {
                        core::ptr::copy_nonoverlapping(bounce_cpu as *const u8, cb.as_mut_ptr(), 8);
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
                                        bounce_cpu as *const u8,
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
                plat.free_dma_region(bounce_alloc);
                plat.free_dma_region(cmd_alloc);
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
                    layout.scheme = PartitionScheme::None;
                    layout.count = 0;
                }
            }
            let mut nbuf = String::new();
            let _ = write!(nbuf, "usb{}", usb_idx);
            usb_idx += 1;
            let (name, name_len) = RegisteredBlockDisk::set_name(&nbuf);
            let id = sub.alloc_disk_id();
            sub.disks.push(RegisteredBlockDisk {
                id,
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
