//! Bounds- und Read-Only-gesicherter Partitions-Ausschnitt (`PartitionSlice`).

use crate::types::FsError;

/// Synchroner Sektor-Zugriff auf exakt **eine** Partition (`rel_lba` ab Partitionsbeginn `0`).
pub trait PartitionIo {
    fn logical_block_size(&self) -> u32;
    fn total_blocks(&self) -> u64;
    fn read_only(&self) -> bool;
    fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError>;
    fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError>;
    fn flush(&mut self) -> Result<(), FsError>;
}

/// Beschreibt den zulässigen Sektorbereich `[first_lba, first_lba + block_count)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartitionSlice {
    pub first_lba: u64,
    pub block_count: u64,
    pub logical_block_size: u32,
    pub read_only: bool,
}

impl PartitionSlice {
    pub const fn new(
        first_lba: u64,
        block_count: u64,
        logical_block_size: u32,
        read_only: bool,
    ) -> Self {
        Self {
            first_lba,
            block_count,
            logical_block_size,
            read_only,
        }
    }

    /// Übersetzt einen relativen Partitions-LBA inkl. Overflow-/Bounds-Check in den absoluten Disk-LBA.
    pub fn translate_lba(&self, rel_lba: u64, byte_len: usize) -> Result<u64, FsError> {
        let bs = self.logical_block_size as usize;
        if (bs != 512 && bs != 4096) || !byte_len.is_multiple_of(bs) {
            return Err(FsError::OutOfBounds);
        }
        let blocks = (byte_len / bs) as u64;
        let end = rel_lba.checked_add(blocks).ok_or(FsError::OutOfBounds)?;
        if end > self.block_count {
            return Err(FsError::OutOfBounds);
        }
        self.first_lba
            .checked_add(rel_lba)
            .ok_or(FsError::OutOfBounds)
    }

    /// Prüft zusätzlich den Schreibschutz des Mounts.
    pub fn check_write(&self, rel_lba: u64, byte_len: usize) -> Result<u64, FsError> {
        if self.read_only {
            return Err(FsError::ReadOnlyMount);
        }
        self.translate_lba(rel_lba, byte_len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_slice_enforces_bounds_and_readonly_flag() {
        let ro = PartitionSlice::new(2048, 100, 512, true);
        assert_eq!(ro.translate_lba(0, 512), Ok(2048));
        assert_eq!(ro.translate_lba(99, 512), Ok(2147));
        assert_eq!(ro.translate_lba(100, 512), Err(FsError::OutOfBounds));
        assert_eq!(ro.translate_lba(0, 123), Err(FsError::OutOfBounds));
        assert_eq!(ro.check_write(0, 512), Err(FsError::ReadOnlyMount));

        let rw = PartitionSlice::new(4096, 64, 4096, false);
        assert_eq!(rw.check_write(63, 4096), Ok(4159));
        assert_eq!(rw.check_write(64, 4096), Err(FsError::OutOfBounds));
    }
}
