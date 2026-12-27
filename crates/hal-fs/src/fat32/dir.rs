//! Read-Only-Verzeichnis-Eintragstypen für FAT32.

use alloc::string::String;

use crate::types::{FsDirEntry, FsNodeKind, FsTimestamp};

pub const ATTR_READ_ONLY: u8 = 0x01;
pub const ATTR_HIDDEN: u8 = 0x02;
pub const ATTR_VOLUME_ID: u8 = 0x08;
pub const ATTR_DIRECTORY: u8 = 0x10;
pub const ATTR_LFN: u8 = 0x0F;

/// Intern aufgelöster FAT32-Eintrag inkl. Startcluster.
#[derive(Debug, Clone)]
pub struct Fat32Entry {
    pub meta: FsDirEntry,
    pub first_cluster: u32,
}

/// Dekodiert FAT-MS-DOS-Datum/Uhrzeit (`offset 22..26`).
pub fn decode_fat_timestamp(time_raw: u16, date_raw: u16) -> Option<FsTimestamp> {
    if date_raw == 0 {
        return None;
    }
    let year = 1980u16.saturating_add((date_raw >> 9) & 0x7F);
    let month = ((date_raw >> 5) & 0x0F) as u8;
    let day = (date_raw & 0x1F) as u8;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let hour = ((time_raw >> 11) & 0x1F) as u8;
    let minute = ((time_raw >> 5) & 0x3F) as u8;
    let second = ((time_raw & 0x1F) * 2) as u8;
    Some(FsTimestamp {
        year,
        month,
        day,
        hour: hour.min(23),
        minute: minute.min(59),
        second: second.min(59),
    })
}

/// Baut einen [`Fat32Entry`] aus einem `32-Byte`-Standard-Verzeichniseintrag.
pub fn parse_short_entry(entry: &[u8; 32], name: String) -> Fat32Entry {
    let attr = entry[11];
    let hi = u16::from_le_bytes([entry[20], entry[21]]) as u32;
    let lo = u16::from_le_bytes([entry[26], entry[27]]) as u32;
    let first_cluster = (hi << 16) | lo;
    let mod_time = u16::from_le_bytes([entry[22], entry[23]]);
    let mod_date = u16::from_le_bytes([entry[24], entry[25]]);
    let size = u32::from_le_bytes([entry[28], entry[29], entry[30], entry[31]]) as u64;
    let kind = if (attr & ATTR_DIRECTORY) != 0 {
        FsNodeKind::Directory
    } else {
        FsNodeKind::File
    };
    Fat32Entry {
        meta: FsDirEntry {
            name,
            kind,
            size: if kind == FsNodeKind::Directory {
                0
            } else {
                size
            },
            modified: decode_fat_timestamp(mod_time, mod_date),
            read_only_attr: (attr & ATTR_READ_ONLY) != 0,
            hidden_attr: (attr & ATTR_HIDDEN) != 0,
        },
        first_cluster,
    }
}
