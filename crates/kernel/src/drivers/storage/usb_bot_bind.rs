//! USB-BOT-Massenspeicher-Anbindung über den Ring-3-`usb-drv.elf`-Server (`0` `ferrum-hal-usb` in Ring 0!).

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal::storage::gpt::read_partitions_into;
use ferrum_hal::storage::scsi::{
    cdb_inquiry, cdb_read10, cdb_read16, cdb_read_capacity10, cdb_read_capacity16,
    cdb_synchronize_cache10, cdb_test_unit_ready, cdb_write10, cdb_write16, parse_inquiry,
    parse_read_capacity10, parse_read_capacity16,
};
use ferrum_hal::storage::{
    BlockDevice, BlockDeviceInfo, FirstStorageError, PartitionScheme, StorageError,
    StorageTransport, WriteProtectPolicy,
};

use crate::drivers::usb::UsbSubsystem;

use super::registry::{alloc_gpt_layout_boxed, DiskBackend, RegisteredBlockDisk};
use super::{BlockSubsystem, StorageDiagLine};

/// USB-BOT-Blockgerät, das seine SCSI-Bulk-Kommandos per IPC an `usb-drv.elf` delegiert.
pub struct UsbBotHandle {
    #[allow(dead_code)]
    pub controller_idx: usize,
    #[allow(dead_code)]
    pub dev_addr: u8,
    pub bot_idx: u16,
    pub info: BlockDeviceInfo,
    pub first_err: Option<FirstStorageError>,
}

/// Führt eine einzelne SCSI-BOT-Transaktion über `usb-drv.elf` (Ring 3) aus.
fn usb_bot_scsi_cmd(
    handle: &mut UsbBotHandle,
    usb: &mut UsbSubsystem,
    cdb: &[u8],
    data: &mut [u8],
    dir_in: bool,
) -> Result<(), StorageError> {
    match usb.execute_bot_scsi_cmd(handle.bot_idx, cdb, data, dir_in) {
        Ok(()) => Ok(()),
        Err((csw_status, detail)) => {
            if handle.first_err.is_none() {
                handle.first_err = Some(FirstStorageError {
                    step: "bot_scsi_r3",
                    attempt: 1,
                    err: StorageError::DeviceError,
                    raw_status: csw_status as u32,
                    raw_detail: detail,
                });
            }
            Err(StorageError::DeviceError)
        }
    }
}

/// Implementiert `BlockDevice` über ein `UsbBotHandle` + `&mut UsbSubsystem` (IPC zu `usb-drv.elf`).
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
        _plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let total =
            ferrum_hal::storage::block::validate_io_range(&self.handle.info, start_lba, buf.len())?;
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
                usb_bot_scsi_cmd(
                    self.handle,
                    self.usb,
                    &cdb,
                    &mut buf[dst_off..dst_off + bytes],
                    true,
                )?;
            } else {
                let cdb = cdb_read10(lba as u32, chunk as u16);
                usb_bot_scsi_cmd(
                    self.handle,
                    self.usb,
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
            ferrum_hal::storage::block::validate_io_range(&self.handle.info, start_lba, buf.len())?;
        let bs = self.handle.info.logical_block_size as usize;
        let max_blk = self.handle.info.max_transfer_blocks.max(1) as u64;
        let mut done = 0u64;
        let mut tmp = alloc::vec![0u8; (max_blk as usize) * bs];
        while done < total {
            let chunk = (total - done).min(max_blk);
            let bytes = (chunk as usize) * bs;
            let src_off = (done as usize) * bs;
            tmp[..bytes].copy_from_slice(&buf[src_off..src_off + bytes]);
            let lba = start_lba + done;
            if lba > u32::MAX as u64 {
                let cdb = cdb_write16(lba, chunk as u32);
                usb_bot_scsi_cmd(self.handle, self.usb, &cdb, &mut tmp[..bytes], false)?;
            } else {
                let cdb = cdb_write10(lba as u32, chunk as u16);
                usb_bot_scsi_cmd(self.handle, self.usb, &cdb, &mut tmp[..bytes], false)?;
            }
            done += chunk;
        }
        Ok(())
    }

    fn flush(&mut self, _plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
        let cdb = cdb_synchronize_cache10();
        usb_bot_scsi_cmd(self.handle, self.usb, &cdb, &mut [], false)
    }

    fn first_error(&self) -> Option<FirstStorageError> {
        self.handle.first_err
    }
}

/// Freigabe eines `UsbBotHandle` (Bulk-Pipes & DMA-Puffer liegen vollständig in `usb-drv.elf`).
pub(super) fn release_usb_bot_handle(
    _handle: UsbBotHandle,
    _usb: &mut UsbSubsystem,
    _plat: &mut dyn HalPlatform,
) {
}

#[inline(never)]
pub(super) fn init_usb_bot_disks(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
    pump_audio: &mut dyn FnMut(),
) {
    let bot_devs = usb.list_bot_devices();
    let mut usb_idx = 0usize;

    for d in bot_devs {
        pump_audio();
        let mut handle = Box::new(UsbBotHandle {
            controller_idx: d.hc_idx as usize,
            dev_addr: d.dev_addr,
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
        if usb_bot_scsi_cmd(&mut handle, usb, &inq_cdb, &mut ibuf, true).is_ok() {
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
            if usb_bot_scsi_cmd(&mut handle, usb, &tur_cdb, &mut [], true).is_ok() {
                ready = true;
                break;
            }
            plat.stall_us(delay_us);
            pump_audio();
        }

        let mut cap_ok = false;
        if ready {
            let c10 = cdb_read_capacity10();
            let mut cb = [0u8; 8];
            if usb_bot_scsi_cmd(&mut handle, usb, &c10, &mut cb, true).is_ok() {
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
                        if usb_bot_scsi_cmd(&mut handle, usb, &c16, &mut cb16, true).is_ok() {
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
