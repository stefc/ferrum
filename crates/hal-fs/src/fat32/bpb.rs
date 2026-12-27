//! FAT32-BPB- und optionaler `FSInfo`-Parser (Read-Only).

use alloc::string::String;

use crate::types::FsError;

/// Validierte FAT32-Boot-Parameter.
#[derive(Debug, Clone, Copy)]
pub struct Fat32Bpb {
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    pub reserved_sectors: u32,
    pub num_fats: u32,
    pub fat_size_sectors: u32,
    pub total_sectors: u32,
    pub first_data_sector: u32,
    pub total_clusters: u32,
    pub root_cluster: u32,
    pub fs_info_sector: u16,
    pub boot_label: [u8; 11],
}

impl Fat32Bpb {
    /// Parst und prüft einen FAT32-Bootsektor (`sector0`).
    ///
    /// Akzeptiert bewusst auch kleine `mkfs.vfat -F 32`-ESPs (wie die `33-MiB`-`FERRUMOS`-ESP)
    /// und weist FAT12/FAT16 explizit als `FsError::UnsupportedFatVariant` ab.
    pub fn parse(sec0: &[u8], logical_block_size: u32) -> Result<Self, FsError> {
        if sec0.len() < 512 {
            return Err(FsError::CorruptBpbOrHeader);
        }
        if sec0[510] != 0x55 || sec0[511] != 0xAA {
            return Err(FsError::NotRecognized);
        }
        let bytes_per_sector = u16::from_le_bytes([sec0[11], sec0[12]]) as u32;
        if bytes_per_sector != 512 && bytes_per_sector != 4096 {
            return Err(FsError::NotRecognized);
        }
        if bytes_per_sector < logical_block_size
            || !bytes_per_sector.is_multiple_of(logical_block_size)
        {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let sectors_per_cluster = sec0[13] as u32;
        if sectors_per_cluster == 0
            || sectors_per_cluster > 128
            || !sectors_per_cluster.is_power_of_two()
        {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let reserved_sectors = u16::from_le_bytes([sec0[14], sec0[15]]) as u32;
        let num_fats = sec0[16] as u32;
        let root_entry_count = u16::from_le_bytes([sec0[17], sec0[18]]);
        let fat_size_16 = u16::from_le_bytes([sec0[22], sec0[23]]);
        if root_entry_count != 0 || fat_size_16 != 0 {
            return Err(FsError::UnsupportedFatVariant);
        }
        if reserved_sectors == 0 || (num_fats != 1 && num_fats != 2) {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let total_sectors_16 = u16::from_le_bytes([sec0[19], sec0[20]]) as u32;
        let total_sectors_32 = u32::from_le_bytes([sec0[32], sec0[33], sec0[34], sec0[35]]);
        let total_sectors = if total_sectors_16 != 0 {
            total_sectors_16
        } else {
            total_sectors_32
        };
        let fat_size_sectors = u32::from_le_bytes([sec0[36], sec0[37], sec0[38], sec0[39]]);
        let root_cluster = u32::from_le_bytes([sec0[44], sec0[45], sec0[46], sec0[47]]);
        let fs_info_sector = u16::from_le_bytes([sec0[48], sec0[49]]);

        if fat_size_sectors == 0 || root_cluster < 2 {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let fat_region = num_fats
            .checked_mul(fat_size_sectors)
            .ok_or(FsError::CorruptBpbOrHeader)?;
        let first_data_sector = reserved_sectors
            .checked_add(fat_region)
            .ok_or(FsError::CorruptBpbOrHeader)?;
        if total_sectors <= first_data_sector {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let data_sectors = total_sectors - first_data_sector;
        let total_clusters = data_sectors / sectors_per_cluster;
        if total_clusters < 2 {
            return Err(FsError::CorruptBpbOrHeader);
        }

        let mut boot_label = [b' '; 11];
        boot_label.copy_from_slice(&sec0[71..82]);

        Ok(Self {
            bytes_per_sector,
            sectors_per_cluster,
            reserved_sectors,
            num_fats,
            fat_size_sectors,
            total_sectors,
            first_data_sector,
            total_clusters,
            root_cluster,
            fs_info_sector,
            boot_label,
        })
    }

    /// Erster FAT32-Sektor eines Clusters (`cluster >= 2`).
    #[inline]
    pub fn cluster_to_sector(&self, cluster: u32) -> Result<u64, FsError> {
        if cluster < 2 || cluster >= self.total_clusters.saturating_add(2) {
            return Err(FsError::CorruptChain);
        }
        let idx = (cluster - 2) as u64;
        let sec = (self.first_data_sector as u64)
            .checked_add(
                idx.checked_mul(self.sectors_per_cluster as u64)
                    .ok_or(FsError::CorruptChain)?,
            )
            .ok_or(FsError::CorruptChain)?;
        Ok(sec)
    }

    /// Clustergröße in Bytes.
    #[inline]
    pub const fn cluster_size_bytes(&self) -> u32 {
        self.bytes_per_sector * self.sectors_per_cluster
    }

    /// Formatiert das 11-Byte-Boot-Label getrimmt nach UTF-8.
    pub fn boot_label_string(&self) -> String {
        decode_label_11(&self.boot_label)
    }
}

/// Parst den optionalen `FSInfo`-Sektor für `free_clusters`.
pub fn parse_fs_info_free_count(sec: &[u8]) -> Option<u32> {
    if sec.len() < 512 {
        return None;
    }
    let lead = u32::from_le_bytes([sec[0], sec[1], sec[2], sec[3]]);
    let struc = u32::from_le_bytes([sec[484], sec[485], sec[486], sec[487]]);
    let trail = u32::from_le_bytes([sec[508], sec[509], sec[510], sec[511]]);
    if lead != 0x4161_5252 || struc != 0x6141_7272 || trail != 0xAA55_0000 {
        return None;
    }
    let free = u32::from_le_bytes([sec[488], sec[489], sec[490], sec[491]]);
    if free == 0xFFFF_FFFF {
        None
    } else {
        Some(free)
    }
}

/// Dekodiert ein 11-Byte-FAT-Volume-Label (Leerzeichen am Ende entfernt).
pub fn decode_label_11(raw: &[u8; 11]) -> String {
    let mut end = 11;
    while end > 0 && (raw[end - 1] == b' ' || raw[end - 1] == 0) {
        end -= 1;
    }
    let mut s = String::with_capacity(end);
    for &b in &raw[..end] {
        if matches!(b, 0x20..=0x7E) {
            s.push(b as char);
        } else {
            s.push('?');
        }
    }
    s
}
