//! exFAT-Directory-Entry-Sets (`0x83` Label, `0x85` File, `0xC0` Stream, `0xC1` Name)
//! inkl. `16-Bit SetChecksum` und Zeitstempel-Codec.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::exfat::upcase::UpCaseTable;
use crate::types::{FsDirEntry, FsError, FsNodeKind, FsTimestamp};

pub const ENTRY_EOD: u8 = 0x00;
pub const ENTRY_BITMAP: u8 = 0x81;
pub const ENTRY_UPCASE: u8 = 0x82;
pub const ENTRY_LABEL: u8 = 0x83;
pub const ENTRY_FILE: u8 = 0x85;
pub const ENTRY_STREAM: u8 = 0xC0;
pub const ENTRY_NAME: u8 = 0xC1;

pub const ATTR_READ_ONLY: u16 = 0x0001;
pub const ATTR_HIDDEN: u16 = 0x0002;
pub const ATTR_DIRECTORY: u16 = 0x0010;
pub const ATTR_ARCHIVE: u16 = 0x0020;

pub const STREAM_FLAG_ALLOC_POSSIBLE: u8 = 0x01;
pub const STREAM_FLAG_NO_FAT_CHAIN: u8 = 0x02;

/// Vollständig geparstes exFAT-Verzeichnis-Objekt inkl. Stream-Metadaten & On-Disk-Ort.
#[derive(Debug, Clone)]
pub struct ExFatEntry {
    pub meta: FsDirEntry,
    pub name_utf16: Vec<u16>,
    pub name_hash: u16,
    pub first_cluster: u32,
    pub valid_data_length: u64,
    pub data_length: u64,
    pub no_fat_chain: bool,
    pub file_attr: u16,
    pub set_slot_start: usize,
    pub set_slot_count: usize,
}

/// Berechnet die offizielle `16-Bit`-exFAT-`SetChecksum` über `(1 + SecondaryCount) * 32` Bytes.
pub fn compute_set_checksum(raw_set: &[u8]) -> u16 {
    let mut sum = 0u16;
    for (i, &b) in raw_set.iter().enumerate() {
        if i == 2 || i == 3 {
            continue;
        }
        sum = ((sum & 1) << 15)
            .wrapping_add(sum >> 1)
            .wrapping_add(b as u16);
    }
    sum
}

/// Dekodiert einen gepackten `32-Bit`-exFAT-Zeitstempel.
pub fn decode_exfat_timestamp(raw: u32) -> Option<FsTimestamp> {
    if raw == 0 {
        return None;
    }
    let second = ((raw & 0x1F) * 2) as u8;
    let minute = ((raw >> 5) & 0x3F) as u8;
    let hour = ((raw >> 11) & 0x1F) as u8;
    let day = ((raw >> 16) & 0x1F) as u8;
    let month = ((raw >> 21) & 0x0F) as u8;
    let year = 1980u16.saturating_add(((raw >> 25) & 0x7F) as u16);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(FsTimestamp {
        year,
        month,
        day,
        hour: hour.min(23),
        minute: minute.min(59),
        second: second.min(59),
    })
}

/// Kodiert einen festen Basis-Zeitstempel (`2026-12-27 12:00:00`, falls keine Uhr übergeben).
pub const fn default_exfat_timestamp() -> u32 {
    let year = 2026u32 - 1980;
    (year << 25) | (12 << 21) | (27 << 16) | (12 << 11)
}

/// Dekodiert UTF-16LE-Code-Units nach `String`.
pub fn utf16_to_string(units: &[u16]) -> String {
    let mut s = String::with_capacity(units.len());
    for r in core::char::decode_utf16(units.iter().copied()) {
        s.push(r.unwrap_or('\u{FFFD}'));
    }
    s
}

/// Parst ein vollständiges `(1 + SecondaryCount)`-Eintragsset (`0x85`, `0xC0`, `k × 0xC1`).
pub fn parse_entry_set(
    raw_set: &[u8],
    set_slot_start: usize,
    set_slot_count: usize,
) -> Result<ExFatEntry, FsError> {
    if set_slot_count < 3 || raw_set.len() != set_slot_count * 32 {
        return Err(FsError::CorruptBpbOrHeader);
    }
    if raw_set[0] != ENTRY_FILE || raw_set[32] != ENTRY_STREAM {
        return Err(FsError::CorruptBpbOrHeader);
    }
    let stored_csum = u16::from_le_bytes([raw_set[2], raw_set[3]]);
    if compute_set_checksum(raw_set) != stored_csum {
        return Err(FsError::ChecksumMismatch);
    }

    let file_attr = u16::from_le_bytes([raw_set[4], raw_set[5]]);
    let mod_ts = u32::from_le_bytes([raw_set[12], raw_set[13], raw_set[14], raw_set[15]]);
    let sec_flags = raw_set[33];
    let name_len = raw_set[35] as usize;
    let name_hash = u16::from_le_bytes([raw_set[36], raw_set[37]]);
    let valid_data_length = u64::from_le_bytes([
        raw_set[40],
        raw_set[41],
        raw_set[42],
        raw_set[43],
        raw_set[44],
        raw_set[45],
        raw_set[46],
        raw_set[47],
    ]);
    let first_cluster = u32::from_le_bytes([raw_set[52], raw_set[53], raw_set[54], raw_set[55]]);
    let data_length = u64::from_le_bytes([
        raw_set[56],
        raw_set[57],
        raw_set[58],
        raw_set[59],
        raw_set[60],
        raw_set[61],
        raw_set[62],
        raw_set[63],
    ]);

    let name_entries = set_slot_count - 2;
    if name_len == 0 || name_len > name_entries * 15 {
        return Err(FsError::CorruptBpbOrHeader);
    }
    let mut name_utf16 = Vec::with_capacity(name_len);
    for idx in 0..name_entries {
        let base = (2 + idx) * 32;
        if raw_set[base] != ENTRY_NAME {
            return Err(FsError::CorruptBpbOrHeader);
        }
        for c in 0..15 {
            if name_utf16.len() == name_len {
                break;
            }
            let off = base + 2 + c * 2;
            name_utf16.push(u16::from_le_bytes([raw_set[off], raw_set[off + 1]]));
        }
    }

    let kind = if (file_attr & ATTR_DIRECTORY) != 0 {
        FsNodeKind::Directory
    } else {
        FsNodeKind::File
    };
    Ok(ExFatEntry {
        meta: FsDirEntry {
            name: utf16_to_string(&name_utf16),
            kind,
            size: if kind == FsNodeKind::Directory {
                0
            } else {
                data_length
            },
            modified: decode_exfat_timestamp(mod_ts),
            read_only_attr: (file_attr & ATTR_READ_ONLY) != 0,
            hidden_attr: (file_attr & ATTR_HIDDEN) != 0,
        },
        name_utf16,
        name_hash,
        first_cluster,
        valid_data_length,
        data_length,
        no_fat_chain: (sec_flags & STREAM_FLAG_NO_FAT_CHAIN) != 0,
        file_attr,
        set_slot_start,
        set_slot_count,
    })
}

/// Serialisiert ein gültiges exFAT-Entry-Set (`0x85` + `0xC0` + `k × 0xC1`) inkl. `NameHash`
/// und `16-Bit SetChecksum` (`fsck_exfat`-konform).
pub fn build_entry_set(
    name: &str,
    file_attr: u16,
    first_cluster: u32,
    data_length: u64,
    valid_data_length: u64,
    no_fat_chain: bool,
    upcase: &UpCaseTable,
) -> Vec<u8> {
    let utf16: Vec<u16> = name.encode_utf16().collect();
    let name_entries = utf16.len().div_ceil(15).max(1);
    let total_entries = 2 + name_entries;
    let mut raw = vec![0u8; total_entries * 32];

    let ts = default_exfat_timestamp();
    // 0x85 File Directory Entry
    raw[0] = ENTRY_FILE;
    raw[1] = (total_entries - 1) as u8;
    raw[4..6].copy_from_slice(&file_attr.to_le_bytes());
    raw[8..12].copy_from_slice(&ts.to_le_bytes());
    raw[12..16].copy_from_slice(&ts.to_le_bytes());
    raw[16..20].copy_from_slice(&ts.to_le_bytes());

    // 0xC0 Stream Extension
    raw[32] = ENTRY_STREAM;
    raw[33] = STREAM_FLAG_ALLOC_POSSIBLE
        | if no_fat_chain {
            STREAM_FLAG_NO_FAT_CHAIN
        } else {
            0
        };
    raw[35] = utf16.len() as u8;
    let nh = upcase.name_hash(&utf16);
    raw[36..38].copy_from_slice(&nh.to_le_bytes());
    raw[40..48].copy_from_slice(&valid_data_length.to_le_bytes());
    raw[52..56].copy_from_slice(&first_cluster.to_le_bytes());
    raw[56..64].copy_from_slice(&data_length.to_le_bytes());

    // 0xC1 File Name Entries
    for i in 0..name_entries {
        let base = (2 + i) * 32;
        raw[base] = ENTRY_NAME;
        let start = i * 15;
        let end = (start + 15).min(utf16.len());
        for (j, &cu) in utf16[start..end].iter().enumerate() {
            raw[base + 2 + j * 2..base + 4 + j * 2].copy_from_slice(&cu.to_le_bytes());
        }
    }

    let csum = compute_set_checksum(&raw);
    raw[2..4].copy_from_slice(&csum.to_le_bytes());
    raw
}
