//! exFAT-Boot-Region-Parser (Main `0..11` & Backup `12..23`) inkl. 32-Bit-`BootChecksum`.

use crate::part::PartitionIo;
use crate::types::FsError;

/// Validierte Parameter der exFAT-Boot-Region (Rev. 1.00).
#[derive(Debug, Clone, Copy)]
pub struct ExFatBootSector {
    pub bytes_per_sector: u32,
    pub bytes_per_sector_shift: u8,
    pub sectors_per_cluster: u32,
    pub sectors_per_cluster_shift: u8,
    pub fat_offset: u32,
    pub fat_length: u32,
    pub cluster_heap_offset: u32,
    pub cluster_count: u32,
    pub root_cluster: u32,
    pub volume_length: u64,
    pub num_fats: u8,
    pub volume_flags: u16,
    pub used_backup: bool,
}

impl ExFatBootSector {
    /// Berechnet die offizielle 32-Bit-exFAT-`BootChecksum` über die `11` Sektoren `[0..11]`.
    pub fn compute_boot_checksum(sectors: &[u8], bps: usize) -> u32 {
        let mut sum = 0u32;
        for sec_idx in 0..11usize {
            let base = sec_idx * bps;
            for i in 0..bps {
                if sec_idx == 0 && (i == 106 || i == 107 || i == 112) {
                    continue;
                }
                sum = ((sum & 1) << 31)
                    .wrapping_add(sum >> 1)
                    .wrapping_add(sectors[base + i] as u32);
            }
        }
        sum
    }

    fn parse_region(sectors: &[u8], lbs: u32, used_backup: bool) -> Result<Self, FsError> {
        if sectors.len() < 12 * lbs as usize {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let s0 = &sectors[..lbs as usize];
        if &s0[3..11] != b"EXFAT   " {
            return Err(FsError::NotRecognized);
        }
        if s0[510] != 0x55 || s0[511] != 0xAA {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let bps_shift = s0[108];
        let spc_shift = s0[109];
        if (bps_shift != 9 && bps_shift != 12) || (bps_shift as u32 + spc_shift as u32) > 25 {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let bps = 1u32 << bps_shift;
        if bps != lbs {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let spc = 1u32 << spc_shift;
        let num_fats = s0[110];
        if num_fats != 1 && num_fats != 2 {
            return Err(FsError::CorruptBpbOrHeader);
        }

        let expected_sum = Self::compute_boot_checksum(sectors, bps as usize);
        let csum_base = 11 * bps as usize;
        let stored_sum = u32::from_le_bytes([
            sectors[csum_base],
            sectors[csum_base + 1],
            sectors[csum_base + 2],
            sectors[csum_base + 3],
        ]);
        if stored_sum != expected_sum {
            return Err(FsError::ChecksumMismatch);
        }

        let volume_length = u64::from_le_bytes([
            s0[72], s0[73], s0[74], s0[75], s0[76], s0[77], s0[78], s0[79],
        ]);
        let fat_offset = u32::from_le_bytes([s0[80], s0[81], s0[82], s0[83]]);
        let fat_length = u32::from_le_bytes([s0[84], s0[85], s0[86], s0[87]]);
        let cluster_heap_offset = u32::from_le_bytes([s0[88], s0[89], s0[90], s0[91]]);
        let cluster_count = u32::from_le_bytes([s0[92], s0[93], s0[94], s0[95]]);
        let root_cluster = u32::from_le_bytes([s0[96], s0[97], s0[98], s0[99]]);
        let volume_flags = u16::from_le_bytes([s0[106], s0[107]]);

        if fat_offset < 24 || fat_length == 0 || cluster_count == 0 || root_cluster < 2 {
            return Err(FsError::CorruptBpbOrHeader);
        }
        if cluster_heap_offset
            < fat_offset.saturating_add(fat_length.saturating_mul(num_fats as u32))
        {
            return Err(FsError::CorruptBpbOrHeader);
        }
        if root_cluster >= cluster_count.saturating_add(2) {
            return Err(FsError::CorruptBpbOrHeader);
        }

        Ok(Self {
            bytes_per_sector: bps,
            bytes_per_sector_shift: bps_shift,
            sectors_per_cluster: spc,
            sectors_per_cluster_shift: spc_shift,
            fat_offset,
            fat_length,
            cluster_heap_offset,
            cluster_count,
            root_cluster,
            volume_length,
            num_fats,
            volume_flags,
            used_backup,
        })
    }

    /// Liest Main-Boot-Region (`0..12`) und fällt bei Prüfsummen-/Header-Fehler
    /// automatisch auf die Backup-Boot-Region (`12..24`) zurück.
    pub fn read_and_validate(io: &mut dyn PartitionIo) -> Result<Self, FsError> {
        let lbs = io.logical_block_size();
        let region_bytes = 12 * lbs as usize;
        let mut buf = alloc::vec![0u8; region_bytes];

        io.read_blocks(0, &mut buf)?;
        match Self::parse_region(&buf, lbs, false) {
            Ok(b) => Ok(b),
            Err(first_err) => {
                io.read_blocks(12, &mut buf)?;
                Self::parse_region(&buf, lbs, true).map_err(|_| first_err)
            }
        }
    }

    #[inline]
    pub const fn cluster_size_bytes(&self) -> u32 {
        self.bytes_per_sector * self.sectors_per_cluster
    }

    #[inline]
    pub fn cluster_to_lba(&self, cluster: u32) -> Result<u64, FsError> {
        if cluster < 2 || cluster >= self.cluster_count.saturating_add(2) {
            return Err(FsError::CorruptChain);
        }
        let idx = (cluster - 2) as u64;
        (self.cluster_heap_offset as u64)
            .checked_add(
                idx.checked_mul(self.sectors_per_cluster as u64)
                    .ok_or(FsError::CorruptChain)?,
            )
            .ok_or(FsError::CorruptChain)
    }
}
