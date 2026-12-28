//! Dateisystem-HAL für FerrumOS (`#![no_std]` + `alloc`, `0 B` in `ferrum-boot`).
//!
//! Architektur-Entscheidung (`Option A`):
//! - Feature `fat32`: Schlanker, strikt **Read-Only** gehaltener FAT32-Treiber
//!   (`VFAT LFN` + `NTRes`-Kleinbuchstaben + Zyklusschutz) für die UEFI-Boot-ESP (`/boot/efi`).
//! - Feature `exfat`: Vollständiger **Read/Write**-exFAT-Treiber (`BootChecksum`,
//!   Allocation-Bitmap `0x81`, Up-Case `0x82`, `NoFatChain` + FAT-Chain, native
//!   UTF-16-Entry-Sets `0x85`/`0xC0`/`0xC1` inkl. `SetChecksum` & `NameHash`).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod cache;
pub mod part;
pub mod types;

#[cfg(feature = "fat32")]
pub mod fat32;

#[cfg(feature = "exfat")]
pub mod exfat;

pub use cache::SectorCache;
pub use part::{PartitionIo, PartitionSlice};
pub use types::{
    probe_and_mount, FileSystem, FsDirEntry, FsError, FsKind, FsNodeKind, FsTimestamp,
    FsVolumeStats, MountedVolume,
};

#[cfg(test)]
pub(crate) mod test_util {
    use alloc::vec::Vec;

    use crate::part::PartitionIo;
    use crate::types::FsError;

    /// In-Memory-Testpartition für Host-Unit-Tests (`512 B` oder `4096 B` `4Kn`).
    pub struct MemPartition {
        pub data: Vec<u8>,
        pub block_size: u32,
        pub read_only: bool,
        pub flushes: u32,
        pub reads: u32,
        pub writes: u32,
    }

    impl MemPartition {
        pub fn new(data: Vec<u8>, block_size: u32, read_only: bool) -> Self {
            Self {
                data,
                block_size,
                read_only,
                flushes: 0,
                reads: 0,
                writes: 0,
            }
        }
    }

    impl PartitionIo for MemPartition {
        fn logical_block_size(&self) -> u32 {
            self.block_size
        }

        fn total_blocks(&self) -> u64 {
            (self.data.len() / self.block_size as usize) as u64
        }

        fn read_only(&self) -> bool {
            self.read_only
        }

        fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
            let bs = self.block_size as usize;
            if !buf.len().is_multiple_of(bs) {
                return Err(FsError::OutOfBounds);
            }
            let start = (rel_lba as usize)
                .checked_mul(bs)
                .ok_or(FsError::OutOfBounds)?;
            let end = start.checked_add(buf.len()).ok_or(FsError::OutOfBounds)?;
            if end > self.data.len() {
                return Err(FsError::OutOfBounds);
            }
            buf.copy_from_slice(&self.data[start..end]);
            self.reads += 1;
            Ok(())
        }

        fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError> {
            if self.read_only {
                return Err(FsError::ReadOnlyMount);
            }
            let bs = self.block_size as usize;
            if !buf.len().is_multiple_of(bs) {
                return Err(FsError::OutOfBounds);
            }
            let start = (rel_lba as usize)
                .checked_mul(bs)
                .ok_or(FsError::OutOfBounds)?;
            let end = start.checked_add(buf.len()).ok_or(FsError::OutOfBounds)?;
            if end > self.data.len() {
                return Err(FsError::OutOfBounds);
            }
            self.data[start..end].copy_from_slice(buf);
            self.writes += 1;
            Ok(())
        }

        fn flush(&mut self) -> Result<(), FsError> {
            self.flushes += 1;
            Ok(())
        }
    }
}
