//! Ring-3-IPC-Bridge für USB-BOT-Massenspeicher (`storage-drv.elf` -> `usb-drv.elf`).

use alloc::vec;

use ferrum_common::drv_ipc::OP_USB_BOT_SCSI_CMD;
use ferrum_common::uabi::{CAP_DRV_PEER_EP, DRV_XFER_SHMEM_BYTES};
use ferrum_common::HalPlatform;
use ferrum_hal_storage::scsi::{
    cdb_read10, cdb_read16, cdb_synchronize_cache10, cdb_write10, cdb_write16,
};
use ferrum_hal_storage::{BlockDevice, BlockDeviceInfo, FirstStorageError, StorageError};
use ferrum_user_rt::syscall::sys_call_words;

pub struct UsbBotHandle {
    pub bot_idx: u16,
    pub info: BlockDeviceInfo,
    pub first_err: Option<FirstStorageError>,
}

/// Führt eine SCSI-BOT-Transaktion per Ring-3-IPC (`CAP_DRV_PEER_EP` → `usb-drv.elf`) aus.
pub fn usb_bot_ipc_scsi(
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
        let residue = rep.words[0];
        let actual_len = rep.words[1];
        if residue > 0
            || (!data.is_empty() && actual_len > 0 && (actual_len as usize) < data.len())
        {
            if handle.first_err.is_none() {
                handle.first_err = Some(FirstStorageError {
                    step: "usb_bot_ipc_underrun",
                    attempt: 1,
                    err: StorageError::DeviceError,
                    raw_status: rep.status as u32,
                    raw_detail: residue as u32,
                });
            }
            return Err(StorageError::DeviceError);
        }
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

pub struct UsbBotIpcBorrow<'a> {
    pub handle: &'a mut UsbBotHandle,
    pub usb_shm_ptr: *mut u8,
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
