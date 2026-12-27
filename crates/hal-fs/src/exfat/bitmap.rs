//! exFAT-`Allocation Bitmap` (`EntryType 0x81`, Bit `0` = Cluster `2`).

use crate::cache::SectorCache;
use crate::exfat::boot::ExFatBootSector;
use crate::part::PartitionIo;
use crate::types::FsError;

/// Metadaten und Operationen auf der primären exFAT-`Allocation Bitmap`.
#[derive(Debug, Clone, Copy)]
pub struct AllocationBitmap {
    pub first_cluster: u32,
    pub data_length: u64,
    pub is_valid: bool,
}

impl AllocationBitmap {
    pub const fn empty() -> Self {
        Self {
            first_cluster: 0,
            data_length: 0,
            is_valid: false,
        }
    }

    fn bit_location(
        &self,
        boot: &ExFatBootSector,
        cluster: u32,
    ) -> Result<(u64, usize, u8), FsError> {
        if !self.is_valid || cluster < 2 || cluster >= boot.cluster_count.saturating_add(2) {
            return Err(FsError::CorruptChain);
        }
        let bit_idx = (cluster - 2) as u64;
        let byte_idx = bit_idx / 8;
        if byte_idx >= self.data_length {
            return Err(FsError::CorruptChain);
        }
        let bps = boot.bytes_per_sector as u64;
        let base_lba = boot.cluster_to_lba(self.first_cluster)?;
        let lba = base_lba + byte_idx / bps;
        let off = (byte_idx % bps) as usize;
        let mask = 1u8 << (bit_idx % 8);
        Ok((lba, off, mask))
    }

    /// Zählt alle freien Cluster in der Bitmap (`0`-Bits).
    pub fn count_free(
        &self,
        boot: &ExFatBootSector,
        cache: &mut SectorCache,
        io: &mut dyn PartitionIo,
    ) -> Result<u32, FsError> {
        if !self.is_valid {
            return Ok(0);
        }
        let bps = boot.bytes_per_sector as u64;
        let base_lba = boot.cluster_to_lba(self.first_cluster)?;
        let total_bits = boot.cluster_count;
        let total_bytes = (total_bits as u64).div_ceil(8).min(self.data_length);
        let mut free = 0u32;
        let mut seen_bits = 0u32;
        let mut byte_pos = 0u64;
        while byte_pos < total_bytes {
            let lba = base_lba + byte_pos / bps;
            let sec = cache.read_sector(lba, io)?;
            let mut off = (byte_pos % bps) as usize;
            while off < sec.len() && byte_pos < total_bytes && seen_bits < total_bits {
                let rem = (total_bits - seen_bits).min(8);
                let val = sec[off];
                for b in 0..rem {
                    if (val & (1u8 << b)) == 0 {
                        free += 1;
                    }
                }
                seen_bits += rem;
                byte_pos += 1;
                off += 1;
            }
        }
        Ok(free)
    }

    /// Prüft, ob ein Cluster aktuell als belegt markiert ist.
    pub fn is_allocated(
        &self,
        boot: &ExFatBootSector,
        cluster: u32,
        cache: &mut SectorCache,
        io: &mut dyn PartitionIo,
    ) -> Result<bool, FsError> {
        let (lba, off, mask) = self.bit_location(boot, cluster)?;
        let sec = cache.read_sector(lba, io)?;
        Ok((sec[off] & mask) != 0)
    }

    /// Markiert einen Cluster als belegt (`true`) oder frei (`false`).
    pub fn set_cluster(
        &self,
        boot: &ExFatBootSector,
        cluster: u32,
        allocated: bool,
        cache: &mut SectorCache,
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        let (lba, off, mask) = self.bit_location(boot, cluster)?;
        let sec = cache.write_sector_mut(lba, io)?;
        if allocated {
            sec[off] |= mask;
        } else {
            sec[off] &= !mask;
        }
        Ok(())
    }

    /// Sucht bevorzugt einen **zusammenhängenden** Bereich von `count` freien Clustern
    /// (`NoFatChain = 1`!) und belegt ihn atomar. Liefert `None`, wenn kein zusammenhängender
    /// Block frei ist (dann folgt in `exfat/mod.rs` der fragmentierte FAT-Chain-Fallback).
    pub fn alloc_contiguous(
        &self,
        boot: &ExFatBootSector,
        count: u32,
        cache: &mut SectorCache,
        io: &mut dyn PartitionIo,
    ) -> Result<Option<u32>, FsError> {
        if count == 0 {
            return Ok(None);
        }
        let max_cl = boot.cluster_count.saturating_add(2);
        let mut run_start = 2u32;
        let mut run_len = 0u32;
        let mut cl = 2u32;
        while cl < max_cl {
            if !self.is_allocated(boot, cl, cache, io)? {
                if run_len == 0 {
                    run_start = cl;
                }
                run_len += 1;
                if run_len == count {
                    for c in run_start..run_start + count {
                        self.set_cluster(boot, c, true, cache, io)?;
                    }
                    return Ok(Some(run_start));
                }
            } else {
                run_len = 0;
            }
            cl += 1;
        }
        Ok(None)
    }

    /// Alloziert einen einzelnen freien Cluster ab `start_hint` (`Err(DiskFull)` falls voll).
    pub fn alloc_one(
        &self,
        boot: &ExFatBootSector,
        start_hint: u32,
        cache: &mut SectorCache,
        io: &mut dyn PartitionIo,
    ) -> Result<u32, FsError> {
        let max_cl = boot.cluster_count.saturating_add(2);
        let hint = start_hint.clamp(2, max_cl.saturating_sub(1));
        for cl in (hint..max_cl).chain(2..hint) {
            if !self.is_allocated(boot, cl, cache, io)? {
                self.set_cluster(boot, cl, true, cache, io)?;
                return Ok(cl);
            }
        }
        Err(FsError::DiskFull)
    }
}
