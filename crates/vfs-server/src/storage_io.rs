//! Hardwarefreier `PartitionIo`-Adapter über Ring-3-IPC (`vfs-server.elf` -> `storage-drv.elf`).

use alloc::vec::Vec;

use ferrum_common::drv_ipc::{
    StoragePartWire, MAX_STORAGE_PART_ENTRIES, OP_BLK_PART_FLUSH, OP_BLK_PART_LIST,
    OP_BLK_PART_READ, OP_BLK_PART_UNLOCK_RW, OP_BLK_PART_WRITE,
};
use ferrum_common::uabi::{CAP_DRV_PEER_EP, DRV_XFER_SHMEM_BYTES};
use ferrum_hal_fs::{FsError, PartitionIo};
use ferrum_hal_storage::StorageError;
use ferrum_user_rt::syscall::sys_call_words;

/// Hardwarefreier `PartitionIo`-Adapter über Ring-3-IPC (`CAP_DRV_PEER_EP` → `storage-drv.elf`).
pub struct StorageIpcPartitionIo {
    pub peer_shm_ptr: *mut u8,
    pub part: StoragePartWire,
    pub read_only: bool,
}

impl StorageIpcPartitionIo {
    fn pack_key(&self) -> u64 {
        (self.part.pack_disk_id() as u64) | ((self.part.part_idx as u64) << 32)
    }
}

impl PartitionIo for StorageIpcPartitionIo {
    fn logical_block_size(&self) -> u32 {
        self.part.logical_block_size
    }

    fn total_blocks(&self) -> u64 {
        self.part.block_count()
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let bs = self.part.logical_block_size as usize;
        if self.peer_shm_ptr.is_null() || bs == 0 || !buf.len().is_multiple_of(bs) {
            return Err(FsError::OutOfBounds);
        }
        let max_chunk = (DRV_XFER_SHMEM_BYTES / bs) * bs;
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(max_chunk);
            let lba_cur = rel_lba + (done / bs) as u64;
            let words = [self.pack_key(), lba_cur, chunk as u64, 0, 0];
            let rep = sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_READ, words);
            if rep.status == 0 {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        self.peer_shm_ptr,
                        buf.as_mut_ptr().add(done),
                        chunk,
                    );
                }
                done += chunk;
            } else {
                return Err(FsError::Io(StorageError::DeviceError));
            }
        }
        Ok(())
    }

    fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError> {
        if self.read_only {
            return Err(FsError::ReadOnlyMount);
        }
        let bs = self.part.logical_block_size as usize;
        if self.peer_shm_ptr.is_null() || bs == 0 || !buf.len().is_multiple_of(bs) {
            return Err(FsError::OutOfBounds);
        }
        let max_chunk = (DRV_XFER_SHMEM_BYTES / bs) * bs;
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(max_chunk);
            let lba_cur = rel_lba + (done / bs) as u64;
            unsafe {
                core::ptr::copy_nonoverlapping(buf.as_ptr().add(done), self.peer_shm_ptr, chunk);
            }
            let words = [self.pack_key(), lba_cur, chunk as u64, 0, 0];
            let rep = sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_WRITE, words);
            if rep.status == 0 {
                done += chunk;
            } else if rep.status == -11 {
                return Err(FsError::WriteProtected);
            } else {
                return Err(FsError::Io(StorageError::DeviceError));
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), FsError> {
        let words = [self.part.pack_disk_id() as u64, 0, 0, 0, 0];
        if sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_FLUSH, words).status == 0 {
            Ok(())
        } else {
            Err(FsError::Io(StorageError::DeviceError))
        }
    }
}

pub fn query_storage_parts(peer_shm_ptr: *mut u8) -> Vec<StoragePartWire> {
    let mut out = Vec::new();
    if peer_shm_ptr.is_null() {
        return out;
    }
    // `words[0] = 1` → `storage-drv.elf` schreibt in `storage_vfs_mem`!
    let rep = sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_LIST, [1, 0, 0, 0, 0]);
    if rep.status != 0 {
        return out;
    }
    let cnt = (rep.words[0] as usize).min(MAX_STORAGE_PART_ENTRIES);
    for i in 0..cnt {
        let mut raw = [0u8; StoragePartWire::SIZE];
        unsafe {
            core::ptr::copy_nonoverlapping(
                peer_shm_ptr.add(i * StoragePartWire::SIZE),
                raw.as_mut_ptr(),
                StoragePartWire::SIZE,
            );
        }
        if let Some(p) = StoragePartWire::from_le_bytes(&raw) {
            out.push(p);
        }
    }
    out
}

pub fn unlock_storage_part_rw(
    part: &StoragePartWire,
    explicit_admin_mkfs: bool,
) -> Result<(), FsError> {
    let key = (part.pack_disk_id() as u64) | ((part.part_idx as u64) << 32);
    let admin_flag = u64::from(explicit_admin_mkfs);
    let rep = sys_call_words(
        CAP_DRV_PEER_EP,
        OP_BLK_PART_UNLOCK_RW,
        [key, admin_flag, 0, 0, 0],
    );
    if rep.status == 0 {
        Ok(())
    } else if rep.status == -11 {
        Err(FsError::WriteProtected)
    } else {
        Err(FsError::Io(StorageError::DeviceError))
    }
}
