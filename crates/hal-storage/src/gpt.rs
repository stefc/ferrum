//! Bounds- und IEEE-CRC32-geprüfter Protective-MBR- & UEFI-GPT-Parser (`#![no_std]`).
//!
//! Unterstützt sowohl **`512 B`** als auch **`4096 B` (`4Kn`)** logische Sektorgrößen,
//! automatischen Fallback auf den Backup-GPT-Header bei beschädigtem Primary-Header
//! sowie klassische Legacy-MBR-Partitionstabellen (für unpartitionierte/MBR-FAT32-USB-Sticks).

use ferrum_common::kimg::crc32_ieee;
use ferrum_common::HalPlatform;

use crate::block::{BlockDevice, StorageError};

/// Maximale Anzahl im Speicher abgelegter Partitionen pro Laufwerk.
pub const MAX_GPT_PARTITIONS: usize = 16;

/// Maximale Größe des GPT-Partition-Entry-Arrays beim Prüfsummen-Scan (Schutzdeckel `64 KiB`).
const MAX_GPT_ENTRY_ARRAY_BYTES: usize = 64 * 1024;

/// EFI System Partition (`C12A7328-F81F-11D2-BA4B-00A0C93EC93B`, Mixed-Endian).
pub const GUID_EFI_SYSTEM: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];

/// Apple APFS (`7C3457EF-0000-11AA-AA11-00306543ECAC`).
pub const GUID_APPLE_APFS: [u8; 16] = [
    0xEF, 0x57, 0x34, 0x7C, 0x00, 0x00, 0xAA, 0x11, 0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC,
];

/// Apple HFS+ (`48465300-0000-11AA-AA11-00306543ECAC`).
pub const GUID_APPLE_HFS_PLUS: [u8; 16] = [
    0x00, 0x53, 0x46, 0x48, 0x00, 0x00, 0xAA, 0x11, 0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC,
];

/// Apple CoreStorage (`53746F72-6167-11AA-AA11-00306543ECAC`).
pub const GUID_APPLE_CORESTORAGE: [u8; 16] = [
    0x72, 0x6F, 0x74, 0x53, 0x67, 0x61, 0xAA, 0x11, 0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC,
];

/// Apple Boot / Recovery (`426F6F74-0000-11AA-AA11-00306543ECAC`).
pub const GUID_APPLE_BOOT: [u8; 16] = [
    0x74, 0x6F, 0x6F, 0x42, 0x00, 0x00, 0xAA, 0x11, 0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC,
];

/// Microsoft Basic Data (`EBD0A0A2-B9E5-4433-87C0-68B6B72699C7`).
pub const GUID_MICROSOFT_BASIC_DATA: [u8; 16] = [
    0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7,
];

/// Linux Filesystem Data (`0FC63DAF-8483-4772-8E79-3D69D8477DE4`).
pub const GUID_LINUX_FS: [u8; 16] = [
    0xAF, 0x3D, 0xC6, 0x0F, 0x83, 0x84, 0x72, 0x47, 0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4,
];

/// FerrumOS Test-Partition (`A4197816-64AD-4D16-B3AA-F80000000001`).
pub const GUID_FERRUM_TEST: [u8; 16] = [
    0x16, 0x78, 0x19, 0xA4, 0xAD, 0x64, 0x16, 0x4D, 0xB3, 0xAA, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x01,
];

/// Erkanntes Partitionierungsschema eines Mediums.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionScheme {
    None,
    Gpt,
    LegacyMbr,
}

impl PartitionScheme {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::Gpt => "GPT",
            Self::LegacyMbr => "MBR",
        }
    }
}

/// Klassifizierte Partitionsart anhand der GPT-Typ-GUID (bzw. MBR-Typbyte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GptPartitionKind {
    EfiSystem,
    AppleApfs,
    AppleHfsPlus,
    AppleCoreStorage,
    AppleBoot,
    MicrosoftBasicData,
    LinuxFilesystem,
    FerrumTest,
    Other,
}

impl GptPartitionKind {
    pub fn from_guid(guid: &[u8; 16]) -> Self {
        if *guid == GUID_EFI_SYSTEM {
            Self::EfiSystem
        } else if *guid == GUID_APPLE_APFS {
            Self::AppleApfs
        } else if *guid == GUID_APPLE_HFS_PLUS {
            Self::AppleHfsPlus
        } else if *guid == GUID_APPLE_CORESTORAGE {
            Self::AppleCoreStorage
        } else if *guid == GUID_APPLE_BOOT {
            Self::AppleBoot
        } else if *guid == GUID_MICROSOFT_BASIC_DATA {
            Self::MicrosoftBasicData
        } else if *guid == GUID_LINUX_FS {
            Self::LinuxFilesystem
        } else if *guid == GUID_FERRUM_TEST {
            Self::FerrumTest
        } else {
            Self::Other
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EfiSystem => "EFI-SYS",
            Self::AppleApfs => "Apple-APFS",
            Self::AppleHfsPlus => "Apple-HFS+",
            Self::AppleCoreStorage => "Apple-CS",
            Self::AppleBoot => "Apple-Boot",
            Self::MicrosoftBasicData => "Basic-Data",
            Self::LinuxFilesystem => "Linux-FS",
            Self::FerrumTest => "FerrumTest",
            Self::Other => "Other",
        }
    }
}

/// Einzelner geparster Partitionseintrag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GptPartitionEntry {
    pub kind: GptPartitionKind,
    pub type_guid: [u8; 16],
    pub unique_guid: [u8; 16],
    pub first_lba: u64,
    pub last_lba: u64,
    pub attributes: u64,
    pub name: [u8; 36],
    pub name_len: u8,
}

impl GptPartitionEntry {
    pub const fn empty() -> Self {
        Self {
            kind: GptPartitionKind::Other,
            type_guid: [0; 16],
            unique_guid: [0; 16],
            first_lba: 0,
            last_lba: 0,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        }
    }

    /// Partitionsname als UTF-8/ASCII-Slice.
    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("")
    }

    /// Sektoranzahl dieser Partition (inklusive Start- und End-LBA).
    pub const fn block_count(&self) -> u64 {
        if self.last_lba >= self.first_lba {
            self.last_lba - self.first_lba + 1
        } else {
            0
        }
    }
}

/// Vollständiges Ergebnis eines GPT-/MBR-Scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GptDiskLayout {
    pub scheme: PartitionScheme,
    pub has_protective_mbr: bool,
    pub used_backup_header: bool,
    pub header_crc_ok: bool,
    pub entries_crc_ok: bool,
    pub header_lba: u64,
    pub alternate_lba: u64,
    pub first_usable_lba: u64,
    pub last_usable_lba: u64,
    pub disk_guid: [u8; 16],
    pub partitions: [GptPartitionEntry; MAX_GPT_PARTITIONS],
    pub count: usize,
}

impl GptDiskLayout {
    pub const fn empty() -> Self {
        Self {
            scheme: PartitionScheme::None,
            has_protective_mbr: false,
            used_backup_header: false,
            header_crc_ok: false,
            entries_crc_ok: false,
            header_lba: 0,
            alternate_lba: 0,
            first_usable_lba: 0,
            last_usable_lba: 0,
            disk_guid: [0; 16],
            partitions: [GptPartitionEntry::empty(); MAX_GPT_PARTITIONS],
            count: 0,
        }
    }

    /// Setzt alle Felder direkt in-place zurück (vermeidet ein `~1.7-KiB`-Stack-Temporary).
    pub fn reset_in_place(&mut self) {
        self.scheme = PartitionScheme::None;
        self.has_protective_mbr = false;
        self.used_backup_header = false;
        self.header_crc_ok = false;
        self.entries_crc_ok = false;
        self.header_lba = 0;
        self.alternate_lba = 0;
        self.first_usable_lba = 0;
        self.last_usable_lba = 0;
        self.disk_guid = [0; 16];
        for p in &mut self.partitions {
            p.kind = GptPartitionKind::Other;
            p.type_guid = [0; 16];
            p.unique_guid = [0; 16];
            p.first_lba = 0;
            p.last_lba = 0;
            p.attributes = 0;
            p.name = [0; 36];
            p.name_len = 0;
        }
        self.count = 0;
    }

    pub fn as_slice(&self) -> &[GptPartitionEntry] {
        &self.partitions[..self.count]
    }
}

#[derive(Debug, Clone, Copy)]
struct ParsedGptHeader {
    header_lba: u64,
    alternate_lba: u64,
    first_usable_lba: u64,
    last_usable_lba: u64,
    disk_guid: [u8; 16],
    entry_lba: u64,
    num_entries: u32,
    entry_size: u32,
    entries_crc32: u32,
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

/// Validiert einen einzelnen `92+`-Byte-GPT-Header in `sector[..block_size]`.
fn parse_gpt_header(
    sector: &[u8],
    expected_lba: u64,
    total_blocks: u64,
) -> Result<ParsedGptHeader, StorageError> {
    if sector.len() < 92 || &sector[0..8] != b"EFI PART" {
        return Err(StorageError::InvalidGpt);
    }
    let header_size = read_u32_le(sector, 12) as usize;
    if header_size < 92 || header_size > sector.len() {
        return Err(StorageError::InvalidGpt);
    }
    let stored_crc = read_u32_le(sector, 16);
    // CRC32 über header[0..header_size] mit genullten Bytes [16..20].
    let mut crc = 0xFFFF_FFFFu32;
    for (i, &byte) in sector[..header_size].iter().enumerate() {
        let b = if (16..20).contains(&i) { 0 } else { byte };
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    if !crc != stored_crc {
        return Err(StorageError::CrcMismatch);
    }

    let my_lba = read_u64_le(sector, 24);
    if my_lba != expected_lba {
        return Err(StorageError::InvalidGpt);
    }
    let alternate_lba = read_u64_le(sector, 32);
    let first_usable_lba = read_u64_le(sector, 40);
    let last_usable_lba = read_u64_le(sector, 48);
    if first_usable_lba == 0
        || last_usable_lba < first_usable_lba
        || last_usable_lba >= total_blocks
    {
        return Err(StorageError::InvalidGpt);
    }
    let mut disk_guid = [0u8; 16];
    disk_guid.copy_from_slice(&sector[56..72]);
    let entry_lba = read_u64_le(sector, 72);
    let num_entries = read_u32_le(sector, 80);
    let entry_size = read_u32_le(sector, 84);
    let entries_crc32 = read_u32_le(sector, 88);

    if entry_size < 128 || !entry_size.is_power_of_two() || num_entries == 0 {
        return Err(StorageError::InvalidGpt);
    }
    let total_entry_bytes = (num_entries as usize).checked_mul(entry_size as usize);
    if total_entry_bytes.is_none_or(|n| n == 0 || n > MAX_GPT_ENTRY_ARRAY_BYTES) {
        return Err(StorageError::InvalidGpt);
    }

    Ok(ParsedGptHeader {
        header_lba: my_lba,
        alternate_lba,
        first_usable_lba,
        last_usable_lba,
        disk_guid,
        entry_lba,
        num_entries,
        entry_size,
        entries_crc32,
    })
}

/// Prüft, ob ein 16-Byte-GUID ausschließlich Nullbytes enthält.
fn is_zero_guid(g: &[u8; 16]) -> bool {
    g.iter().all(|&b| b == 0)
}

/// Konvertiert ein GPT-UTF-16LE-Namensfeld (`72 B` = max. `36` Zeichen) kompakt nach ASCII/UTF-8.
fn decode_utf16le_name(raw: &[u8], out: &mut [u8; 36]) -> u8 {
    let mut n = 0usize;
    let mut i = 0usize;
    while i + 1 < raw.len() && n < out.len() {
        let ch = u16::from_le_bytes([raw[i], raw[i + 1]]);
        if ch == 0 {
            break;
        }
        out[n] = if (0x20..=0x7E).contains(&ch) {
            ch as u8
        } else {
            b'?'
        };
        n += 1;
        i += 2;
    }
    n as u8
}

/// Parst `LBA 0` (MBR): liefert `(has_valid_sig, has_protective_0xee)`.
fn inspect_mbr(sector0: &[u8]) -> (bool, bool) {
    if sector0.len() < 512 || sector0[510] != 0x55 || sector0[511] != 0xAA {
        return (false, false);
    }
    let mut has_ee = false;
    for i in 0..4 {
        let off = 446 + i * 16;
        if sector0[off + 4] == 0xEE {
            has_ee = true;
        }
    }
    (true, has_ee)
}

/// Parst eine klassische MBR-Partitionstabelle (Fallback für Legacy-FAT32-USB-Sticks).
fn parse_legacy_mbr_entries(sector0: &[u8], total_blocks: u64, out: &mut GptDiskLayout) {
    out.scheme = PartitionScheme::LegacyMbr;
    for i in 0..4 {
        let off = 446 + i * 16;
        let ptype = sector0[off + 4];
        if ptype == 0 || ptype == 0xEE {
            continue;
        }
        let first_lba = read_u32_le(sector0, off + 8) as u64;
        let count = read_u32_le(sector0, off + 12) as u64;
        if first_lba == 0 || count == 0 || first_lba.saturating_add(count) > total_blocks {
            continue;
        }
        if out.count >= MAX_GPT_PARTITIONS {
            break;
        }
        let kind = match ptype {
            0xEF => GptPartitionKind::EfiSystem,
            0x0B | 0x0C | 0x06 | 0x0E => GptPartitionKind::MicrosoftBasicData,
            0x83 => GptPartitionKind::LinuxFilesystem,
            0xAF => GptPartitionKind::AppleHfsPlus,
            _ => GptPartitionKind::Other,
        };
        let mut entry = GptPartitionEntry::empty();
        entry.kind = kind;
        entry.first_lba = first_lba;
        entry.last_lba = first_lba + count - 1;
        out.partitions[out.count] = entry;
        out.count += 1;
    }
}

/// Liest Protective-MBR & GPT (bzw. Legacy-MBR) direkt in `layout` (strikt **Read-Only**,
/// ohne großes Return-by-Value-Struct auf dem `16-KiB`-Kernel-Stack).
///
/// `scratch` muss mindestens `logical_block_size` Bytes groß sein (`4096 B` empfohlen).
#[inline(never)]
pub fn read_partitions_into(
    dev: &mut dyn BlockDevice,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
    layout: &mut GptDiskLayout,
) -> Result<(), StorageError> {
    layout.reset_in_place();
    let info = *dev.info();
    let bs = info.logical_block_size as usize;
    if (bs != 512 && bs != 4096) || scratch.len() < bs {
        return Err(StorageError::UnsupportedBlockSize);
    }
    if info.total_blocks < 3 {
        return Ok(());
    }

    let sec = &mut scratch[..bs];
    dev.read_blocks(0, sec, plat)?;
    let (mbr_valid, has_ee) = inspect_mbr(sec);

    layout.has_protective_mbr = mbr_valid && has_ee;

    // Primary GPT Header an LBA 1 lesen; bei Fehler Backup-Header am letzten LBA testen.
    let mut header_opt = None;
    let mut used_backup = false;
    dev.read_blocks(1, sec, plat)?;
    if let Ok(hdr) = parse_gpt_header(sec, 1, info.total_blocks) {
        header_opt = Some(hdr);
    } else {
        let backup_lba = info.total_blocks - 1;
        dev.read_blocks(backup_lba, sec, plat)?;
        if let Ok(hdr) = parse_gpt_header(sec, backup_lba, info.total_blocks) {
            header_opt = Some(hdr);
            used_backup = true;
        }
    }

    let Some(hdr) = header_opt else {
        if mbr_valid && !has_ee {
            dev.read_blocks(0, sec, plat)?;
            parse_legacy_mbr_entries(sec, info.total_blocks, layout);
            return Ok(());
        }
        return Err(StorageError::InvalidGpt);
    };

    // Partition-Entry-Array blockweise lesen & IEEE-CRC32 validieren.
    let total_bytes = (hdr.num_entries as usize) * (hdr.entry_size as usize);
    let entry_blocks = total_bytes.div_ceil(bs) as u64;
    if hdr.entry_lba.saturating_add(entry_blocks) > info.total_blocks {
        return Err(StorageError::InvalidGpt);
    }

    layout.scheme = PartitionScheme::Gpt;
    layout.used_backup_header = used_backup;
    layout.header_crc_ok = true;
    layout.header_lba = hdr.header_lba;
    layout.alternate_lba = hdr.alternate_lba;
    layout.first_usable_lba = hdr.first_usable_lba;
    layout.last_usable_lba = hdr.last_usable_lba;
    layout.disk_guid = hdr.disk_guid;

    let mut crc = 0xFFFF_FFFFu32;
    let mut remaining = total_bytes;
    let entry_size = hdr.entry_size as usize;

    for blk_idx in 0..entry_blocks {
        dev.read_blocks(hdr.entry_lba + blk_idx, sec, plat)?;
        let take = remaining.min(bs);
        for &byte in &sec[..take] {
            crc ^= byte as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        remaining -= take;

        let mut off = 0usize;
        while off + 128 <= take && layout.count < MAX_GPT_PARTITIONS {
            let raw = &sec[off..off + 128];
            let mut type_guid = [0u8; 16];
            type_guid.copy_from_slice(&raw[0..16]);
            if !is_zero_guid(&type_guid) {
                let mut unique_guid = [0u8; 16];
                unique_guid.copy_from_slice(&raw[16..32]);
                let first_lba = read_u64_le(raw, 32);
                let last_lba = read_u64_le(raw, 40);
                let attributes = read_u64_le(raw, 48);
                let mut name = [0u8; 36];
                let name_len = decode_utf16le_name(&raw[56..128], &mut name);
                if first_lba >= hdr.first_usable_lba
                    && last_lba <= hdr.last_usable_lba
                    && last_lba >= first_lba
                {
                    let slot = &mut layout.partitions[layout.count];
                    slot.kind = GptPartitionKind::from_guid(&type_guid);
                    slot.type_guid = type_guid;
                    slot.unique_guid = unique_guid;
                    slot.first_lba = first_lba;
                    slot.last_lba = last_lba;
                    slot.attributes = attributes;
                    slot.name = name;
                    slot.name_len = name_len;
                    layout.count += 1;
                }
            }
            off += entry_size;
        }
    }

    layout.entries_crc_ok = !crc == hdr.entries_crc32;
    if !layout.entries_crc_ok {
        return Err(StorageError::CrcMismatch);
    }

    let _ = crc32_ieee(&[]);
    Ok(())
}

/// Komfort-Wrapper für Host-Tests (delegiert an [`read_partitions_into`]).
pub fn read_partitions(
    dev: &mut dyn BlockDevice,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
) -> Result<GptDiskLayout, StorageError> {
    let mut layout = GptDiskLayout::empty();
    read_partitions_into(dev, plat, scratch, &mut layout)?;
    Ok(layout)
}

/// Formatiert eine 16-Byte-Mixed-Endian-GUID in klassischer UUID-Notation (`36` ASCII-Bytes).
pub fn format_guid<'a>(guid: &[u8; 16], out: &'a mut [u8; 36]) -> &'a str {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    const ORDER: [usize; 16] = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
    let mut pos = 0usize;
    for (idx, &src_i) in ORDER.iter().enumerate() {
        if matches!(idx, 4 | 6 | 8 | 10) {
            out[pos] = b'-';
            pos += 1;
        }
        let b = guid[src_i];
        out[pos] = HEX[(b >> 4) as usize];
        out[pos + 1] = HEX[(b & 0x0F) as usize];
        pos += 2;
    }
    core::str::from_utf8(out).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::{BlockDeviceInfo, StorageTransport};

    struct MemDisk {
        info: BlockDeviceInfo,
        data: Vec<u8>,
    }

    impl BlockDevice for MemDisk {
        fn info(&self) -> &BlockDeviceInfo {
            &self.info
        }
        fn read_blocks(
            &mut self,
            start_lba: u64,
            buf: &mut [u8],
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), StorageError> {
            let bs = self.info.logical_block_size as usize;
            let off = (start_lba as usize) * bs;
            buf.copy_from_slice(&self.data[off..off + buf.len()]);
            Ok(())
        }
        fn write_blocks(
            &mut self,
            _start_lba: u64,
            _buf: &[u8],
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), StorageError> {
            Err(StorageError::WriteProtected)
        }
        fn flush(&mut self, _plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
            Ok(())
        }
    }

    struct DummyPlat;
    impl HalPlatform for DummyPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _phys: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    fn write_entry(buf: &mut [u8], idx: usize, guid: [u8; 16], first: u64, last: u64, name: &str) {
        let e = &mut buf[idx * 128..(idx + 1) * 128];
        e[0..16].copy_from_slice(&guid);
        e[16] = (idx + 1) as u8;
        e[32..40].copy_from_slice(&first.to_le_bytes());
        e[40..48].copy_from_slice(&last.to_le_bytes());
        for (ci, ch) in name.encode_utf16().take(36).enumerate() {
            let bytes = ch.to_le_bytes();
            e[56 + ci * 2] = bytes[0];
            e[56 + ci * 2 + 1] = bytes[1];
        }
    }

    fn build_gpt_disk(bs: usize, total_blocks: u64) -> MemDisk {
        let mut data = vec![0u8; (total_blocks as usize) * bs];
        // Protective MBR (LBA 0)
        data[446 + 4] = 0xEE;
        data[510] = 0x55;
        data[511] = 0xAA;

        let num_entries = 128u32;
        let entry_size = 128u32;
        let entries_bytes_len = (num_entries * entry_size) as usize;
        let entry_blocks = entries_bytes_len.div_ceil(bs) as u64;
        let first_usable = 2 + entry_blocks;
        let backup_lba = total_blocks - 1;
        let backup_entry_lba = backup_lba - entry_blocks;
        let last_usable = backup_entry_lba - 1;

        let mut entries = vec![0u8; entries_bytes_len];
        write_entry(
            &mut entries,
            0,
            GUID_EFI_SYSTEM,
            first_usable,
            first_usable + 10,
            "EFI",
        );
        write_entry(
            &mut entries,
            1,
            GUID_APPLE_APFS,
            first_usable + 11,
            first_usable + 40,
            "Macintosh HD",
        );
        write_entry(
            &mut entries,
            2,
            GUID_FERRUM_TEST,
            first_usable + 41,
            last_usable,
            "FERRUM-TEST",
        );
        let entries_crc = crc32_ieee(&entries);

        // Entries primär & backup schreiben
        let p_off = 2 * bs;
        data[p_off..p_off + entries_bytes_len].copy_from_slice(&entries);
        let b_off = (backup_entry_lba as usize) * bs;
        data[b_off..b_off + entries_bytes_len].copy_from_slice(&entries);

        let write_hdr = |buf: &mut [u8], my_lba: u64, alt_lba: u64, ent_lba: u64| {
            let h = &mut buf[(my_lba as usize) * bs..(my_lba as usize) * bs + 92];
            h[0..8].copy_from_slice(b"EFI PART");
            h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
            h[12..16].copy_from_slice(&92u32.to_le_bytes());
            h[16..20].copy_from_slice(&0u32.to_le_bytes());
            h[24..32].copy_from_slice(&my_lba.to_le_bytes());
            h[32..40].copy_from_slice(&alt_lba.to_le_bytes());
            h[40..48].copy_from_slice(&first_usable.to_le_bytes());
            h[48..56].copy_from_slice(&last_usable.to_le_bytes());
            h[56] = 0xAA;
            h[72..80].copy_from_slice(&ent_lba.to_le_bytes());
            h[80..84].copy_from_slice(&num_entries.to_le_bytes());
            h[84..88].copy_from_slice(&entry_size.to_le_bytes());
            h[88..92].copy_from_slice(&entries_crc.to_le_bytes());
            let hcrc = crc32_ieee(h);
            h[16..20].copy_from_slice(&hcrc.to_le_bytes());
        };
        write_hdr(&mut data, 1, backup_lba, 2);
        write_hdr(&mut data, backup_lba, 1, backup_entry_lba);

        MemDisk {
            info: BlockDeviceInfo {
                transport: StorageTransport::NvmePcie,
                logical_block_size: bs as u32,
                physical_block_size: bs as u32,
                total_blocks,
                max_transfer_blocks: 128,
                removable: true,
                hw_read_only: false,
                model: [0; 40],
                model_len: 0,
                serial: [0; 20],
                serial_len: 0,
            },
            data,
        }
    }

    #[test]
    fn parses_valid_gpt_on_512b_and_4096b_4kn_disks() {
        let mut scratch = vec![0u8; 4096];
        for bs in [512usize, 4096usize] {
            let mut disk = build_gpt_disk(bs, 256);
            let layout = read_partitions(&mut disk, &mut DummyPlat, &mut scratch).expect("gpt ok");
            assert_eq!(layout.scheme, PartitionScheme::Gpt);
            assert!(layout.has_protective_mbr);
            assert!(!layout.used_backup_header);
            assert!(layout.header_crc_ok);
            assert!(layout.entries_crc_ok);
            assert_eq!(layout.count, 3);
            assert_eq!(layout.partitions[0].kind, GptPartitionKind::EfiSystem);
            assert_eq!(layout.partitions[0].name_str(), "EFI");
            assert_eq!(layout.partitions[1].kind, GptPartitionKind::AppleApfs);
            assert_eq!(layout.partitions[1].name_str(), "Macintosh HD");
            assert_eq!(layout.partitions[2].kind, GptPartitionKind::FerrumTest);
            assert_eq!(layout.partitions[2].name_str(), "FERRUM-TEST");
        }
    }

    #[test]
    fn falls_back_to_backup_gpt_when_primary_crc_corrupted() {
        let mut scratch = vec![0u8; 4096];
        let mut disk = build_gpt_disk(512, 256);
        disk.data[512 + 30] ^= 0x01; // Primary Header CRC kaputt
        let layout = read_partitions(&mut disk, &mut DummyPlat, &mut scratch).expect("backup ok");
        assert_eq!(layout.scheme, PartitionScheme::Gpt);
        assert!(layout.used_backup_header);
        assert_eq!(layout.count, 3);
    }

    #[test]
    fn parses_legacy_mbr_fat32_usb_stick_when_no_0xee_present() {
        let mut data = vec![0u8; 512 * 4096];
        let p = &mut data[446..462];
        p[4] = 0x0C; // FAT32 LBA
        p[8..12].copy_from_slice(&2048u32.to_le_bytes());
        p[12..16].copy_from_slice(&1024u32.to_le_bytes());
        data[510] = 0x55;
        data[511] = 0xAA;

        let mut disk = MemDisk {
            info: BlockDeviceInfo {
                transport: StorageTransport::UsbBot,
                logical_block_size: 512,
                physical_block_size: 512,
                total_blocks: 4096,
                max_transfer_blocks: 128,
                removable: true,
                hw_read_only: false,
                model: [0; 40],
                model_len: 0,
                serial: [0; 20],
                serial_len: 0,
            },
            data,
        };
        let mut scratch = [0u8; 512];
        let layout = read_partitions(&mut disk, &mut DummyPlat, &mut scratch).expect("mbr ok");
        assert_eq!(layout.scheme, PartitionScheme::LegacyMbr);
        assert!(!layout.has_protective_mbr);
        assert_eq!(layout.count, 1);
        assert_eq!(
            layout.partitions[0].kind,
            GptPartitionKind::MicrosoftBasicData
        );
        assert_eq!(layout.partitions[0].first_lba, 2048);
        assert_eq!(layout.partitions[0].last_lba, 3071);
    }
}
