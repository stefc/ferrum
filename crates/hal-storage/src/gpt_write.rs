//! `#![no_std]`-GPT-Schreib- & Verifikations-Engine (`[UX-16]` `#65`) für `512 B` und `4Kn`.
//!
//! Alle Schreiboperationen laufen ausschließlich in `storage-drv.elf` (bzw. `install.elf`),
//! niemals im Kernel (`0 B` in Ring 0). Erzwingt:
//! 1. Unveränderlichen Byte-Erhalt aller geschützten Apple-/UEFI-Partitionen
//!    (`verify_protected_entries_preserved`).
//! 2. `1-MiB`-Alignment (`2048` Sektoren bei `512 B`, `256` Sektoren bei `4Kn`) & Überlappungsfreiheit.
//! 3. Crash-sichere Schreibreihenfolge: **Backup-Entries + Backup-Header + `flush()`** vor
//!    **Primary-Entries + Primary-Header + `flush()`**.

use ferrum_common::kimg::crc32_ieee;
use ferrum_common::HalPlatform;

use crate::block::{BlockDevice, StorageError};
use crate::gpt::{
    GptDiskLayout, GptPartitionKind, GUID_EFI_SYSTEM, GUID_FERRUM_TEST, GUID_LINUX_FS,
    GUID_MICROSOFT_BASIC_DATA,
};

/// Feste GPT-Konstanten nach UEFI-Spezifikation 2.10.
pub const GPT_SIGNATURE: [u8; 8] = *b"EFI PART";
pub const GPT_REVISION_1_0: u32 = 0x0001_0000;
pub const GPT_HEADER_SIZE: u32 = 92;
pub const GPT_ENTRY_SIZE: usize = 128;
pub const GPT_MIN_ENTRIES: usize = 128;
/// Schutzdeckel für das On-Disk-Entry-Array (`64 KiB`, identisch zu `gpt.rs`).
pub const GPT_MAX_ENTRY_ARRAY_BYTES: usize = 64 * 1024;

/// Fehler beim Prüfen oder Bearbeiten einer GPT-Partitionstabelle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GptWriteError {
    NoGpt,
    WriteProtected,
    ProtectedMutation,
    Overlap,
    OutOfRange,
    Unaligned,
    NoSpace,
    SlotOccupied,
    SlotEmpty,
    InvalidSlot,
    InvalidArgs,
    NameTooLong,
    BufferTooSmall,
    Io(StorageError),
}

impl GptWriteError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoGpt => "no valid GPT found",
            Self::WriteProtected => "partition is write-protected (WPROT)",
            Self::ProtectedMutation => "WPROT invariant violation: protected entry altered",
            Self::Overlap => "partition range overlaps existing partition",
            Self::OutOfRange => "LBA range outside usable disk area",
            Self::Unaligned => "start LBA is not 1-MiB aligned",
            Self::NoSpace => "no contiguous free space of requested size",
            Self::SlotOccupied => "requested partition slot is already in use",
            Self::SlotEmpty => "requested partition slot is empty",
            Self::InvalidSlot => "partition slot number out of range",
            Self::InvalidArgs => "invalid GPT edit arguments",
            Self::NameTooLong => "partition name exceeds 35 characters",
            Self::BufferTooSmall => "scratch buffer too small",
            Self::Io(_) => "block device I/O error",
        }
    }
}

/// Zusammenhängende freie LBA-Lücke innerhalb `[first_usable_lba..=last_usable_lba]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FreeExtent {
    pub start_lba: u64,
    pub end_lba: u64,
}

impl FreeExtent {
    pub const fn sector_count(&self) -> u64 {
        if self.end_lba >= self.start_lba {
            self.end_lba - self.start_lba + 1
        } else {
            0
        }
    }
}

/// Prüfbericht für `gpt -v <disk>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GptVerifyReport {
    pub sector_size: u32,
    pub total_blocks: u64,
    pub has_protective_mbr: bool,
    pub primary_header_ok: bool,
    pub backup_header_ok: bool,
    pub primary_entries_ok: bool,
    pub backup_entries_ok: bool,
    pub headers_consistent: bool,
    pub overlap_count: u32,
    pub out_of_range_count: u32,
    pub unaligned_count: u32,
    pub total_partitions: u32,
    pub free_extents_count: u32,
}

impl GptVerifyReport {
    pub const fn is_clean(&self) -> bool {
        self.primary_header_ok
            && self.backup_header_ok
            && self.primary_entries_ok
            && self.backup_entries_ok
            && self.headers_consistent
            && self.overlap_count == 0
            && self.out_of_range_count == 0
    }
}

/// Einzelne GPT-Mutationsoperation (`-n`, `-d`, `-c`, `-t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GptEditOp {
    Create {
        /// `0` = nächster freier Slot, sonst 1-basierte Partitionsnummer.
        slot: u32,
        /// `0` = erste passende freie Lücke (`1-MiB`-aligned), sonst absolute Start-LBA.
        start_lba: u64,
        /// `0` = Ende der gewählten Lücke, sonst absolute End-LBA (inklusive) oder relativ via `size_sectors`.
        end_lba: u64,
        /// Wenn `> 0`: relative Größe in Sektoren (überschreibt `end_lba`).
        size_sectors: u64,
        type_guid: [u8; 16],
        name: [u8; 36],
        name_len: u8,
    },
    Delete {
        /// 1-basierte Partitionsnummer.
        slot: u32,
    },
    Rename {
        /// 1-basierte Partitionsnummer.
        slot: u32,
        name: [u8; 36],
        name_len: u8,
    },
    SetType {
        /// 1-basierte Partitionsnummer.
        slot: u32,
        type_guid: [u8; 16],
    },
}

/// Ergebnis einer (trockenen oder geschriebenen) GPT-Mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GptEditSummary {
    pub slot: u32,
    pub first_lba: u64,
    pub last_lba: u64,
    pub type_guid: [u8; 16],
    pub unique_guid: [u8; 16],
    pub primary_entries_crc: u32,
    pub dry_run: bool,
}

/// Sektoren pro `1 MiB` (`2048` bei `512 B`, `256` bei `4096 B`).
#[inline]
pub const fn align_1mib_sectors(sector_size: u32) -> u64 {
    let ss = if sector_size == 0 { 512 } else { sector_size } as u64;
    (1024 * 1024) / ss
}

/// Rundet `lba` auf das nächste Vielfache von `align` auf.
#[inline]
pub const fn align_up(lba: u64, align: u64) -> u64 {
    if align <= 1 {
        return lba;
    }
    let rem = lba % align;
    if rem == 0 {
        lba
    } else {
        lba.saturating_add(align - rem)
    }
}

/// Prüft, ob eine Typ-GUID unveränderlich durch `WPROT` geschützt ist (nur `EFI-SYS`;
/// Apple-Partitionen sind für die Installation/Partitionierung freigegeben).
#[inline]
pub fn is_protected_type_guid(guid: &[u8; 16]) -> bool {
    *guid == GUID_EFI_SYSTEM
}

/// Kompatibilitäts-Prädikat: Apple-WPROT ist deaktiviert, gibt immer `false` zurück.
#[inline]
pub fn is_immutable_apple_guid(_guid: &[u8; 16]) -> bool {
    false
}

/// Stufe-1-Invarianten-Check: Jeder Slot, der in `before` eine geschützte Typ-GUID trug,
/// muss in `after` über alle `entry_size` Bytes **byte-identisch** erhalten geblieben sein.
pub fn verify_protected_entries_preserved(
    before: &[u8],
    after: &[u8],
    entry_size: usize,
) -> Result<(), GptWriteError> {
    if before.len() != after.len()
        || entry_size < GPT_ENTRY_SIZE
        || !before.len().is_multiple_of(entry_size)
    {
        return Err(GptWriteError::ProtectedMutation);
    }
    let slots = before.len() / entry_size;
    for i in 0..slots {
        let off = i * entry_size;
        let b_slot = &before[off..off + entry_size];
        let a_slot = &after[off..off + entry_size];
        let mut guid = [0u8; 16];
        guid.copy_from_slice(&b_slot[0..16]);
        if is_protected_type_guid(&guid) && b_slot != a_slot {
            return Err(GptWriteError::ProtectedMutation);
        }
    }
    Ok(())
}

/// Berechnet alle sortierten freien LBA-Lücken `>= min_sectors` innerhalb eines `GptDiskLayout`.
pub fn compute_free_extents(
    layout: &GptDiskLayout,
    min_sectors: u64,
    out: &mut [FreeExtent],
) -> usize {
    if layout.first_usable_lba == 0 || layout.last_usable_lba < layout.first_usable_lba {
        return 0;
    }
    // Belegte Bereiche kopieren und per einfachem In-Place-Insertionsort nach `first_lba` ordnen.
    let mut used = [(0u64, 0u64); crate::gpt::MAX_GPT_PARTITIONS];
    let mut ucnt = 0usize;
    for p in layout.as_slice() {
        if p.first_lba > 0 && p.last_lba >= p.first_lba {
            used[ucnt] = (p.first_lba, p.last_lba);
            ucnt += 1;
        }
    }
    for i in 1..ucnt {
        let key = used[i];
        let mut j = i;
        while j > 0 && used[j - 1].0 > key.0 {
            used[j] = used[j - 1];
            j -= 1;
        }
        used[j] = key;
    }

    let mut cur = layout.first_usable_lba;
    let mut found = 0usize;
    for &(start, end) in &used[..ucnt] {
        if start > cur {
            let gap_end = start - 1;
            let len = gap_end - cur + 1;
            if len >= min_sectors && found < out.len() {
                out[found] = FreeExtent {
                    start_lba: cur,
                    end_lba: gap_end,
                };
                found += 1;
            }
        }
        let next = end.saturating_add(1);
        if next > cur {
            cur = next;
        }
    }
    if cur <= layout.last_usable_lba {
        let len = layout.last_usable_lba - cur + 1;
        if len >= min_sectors && found < out.len() {
            out[found] = FreeExtent {
                start_lba: cur,
                end_lba: layout.last_usable_lba,
            };
            found += 1;
        }
    }
    found
}

/// Parst Typ-Kurzcodes (`0700`/`basic`, `8300`/`linux`, `ef00`/`esp`, `ferrum`/`fe00`)
/// oder eine 36-Zeichen-UEFI-Mixed-Endian-GUID (`XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`).
pub fn parse_type_code_or_guid(s: &str) -> Option<[u8; 16]> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("0700") || t.eq_ignore_ascii_case("basic") {
        return Some(GUID_MICROSOFT_BASIC_DATA);
    }
    if t.eq_ignore_ascii_case("8300") || t.eq_ignore_ascii_case("linux") {
        return Some(GUID_LINUX_FS);
    }
    if t.eq_ignore_ascii_case("ef00") || t.eq_ignore_ascii_case("esp") {
        return Some(GUID_EFI_SYSTEM);
    }
    if t.eq_ignore_ascii_case("fe00") || t.eq_ignore_ascii_case("ferrum") {
        return Some(GUID_FERRUM_TEST);
    }
    parse_guid_mixed_endian(t)
}

#[inline]
fn hex_byte(a: u8, b: u8) -> Option<u8> {
    let n = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    Some((n(a)? << 4) | n(b)?)
}

/// Parst eine kanonische 36-Zeichen-GUID in das UEFI-Mixed-Endian-Byte-Array.
pub fn parse_guid_mixed_endian(s: &str) -> Option<[u8; 16]> {
    let b = s.as_bytes();
    if b.len() != 36 || b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
        return None;
    }
    let mut raw = [0u8; 16];
    let offsets = [0, 2, 4, 6, 9, 11, 14, 16, 19, 21, 24, 26, 28, 30, 32, 34];
    for (i, &o) in offsets.iter().enumerate() {
        raw[i] = hex_byte(b[o], b[o + 1])?;
    }
    // UEFI Mixed-Endian: erste 3 Gruppen (u32, u16, u16) sind Little-Endian!
    Some([
        raw[3], raw[2], raw[1], raw[0], raw[5], raw[4], raw[7], raw[6], raw[8], raw[9], raw[10],
        raw[11], raw[12], raw[13], raw[14], raw[15],
    ])
}

/// Parst eine LBA- oder Größenangabe (`0`, `+512M`, `+1G`, `+4096K`, `+64S`, absolute LBA).
/// Gibt `(is_relative_size, value_in_sectors)` zurück.
pub fn parse_lba_or_size(s: &str, sector_size: u32) -> Option<(bool, u64)> {
    let t = s.trim();
    if t.is_empty() || t == "0" {
        return Some((false, 0));
    }
    let ss = (sector_size.max(512)) as u64;
    if let Some(rest) = t.strip_prefix('+') {
        if rest.is_empty() {
            return None;
        }
        let last = rest.as_bytes()[rest.len() - 1];
        let (num_s, mult_bytes): (&str, Option<u64>) = match last {
            b'k' | b'K' => (&rest[..rest.len() - 1], Some(1024)),
            b'm' | b'M' => (&rest[..rest.len() - 1], Some(1024 * 1024)),
            b'g' | b'G' => (&rest[..rest.len() - 1], Some(1024 * 1024 * 1024)),
            b's' | b'S' => (&rest[..rest.len() - 1], None),
            _ => (rest, None),
        };
        let n = num_s.parse::<u64>().ok()?;
        if n == 0 {
            return None;
        }
        let sectors = match mult_bytes {
            Some(m) => n.checked_mul(m)?.div_ceil(ss),
            None => n,
        };
        Some((true, sectors))
    } else {
        let abs = t.parse::<u64>().ok()?;
        Some((false, abs))
    }
}

/// Kodiert einen ASCII-/UTF-8-Partitionsnamen (`<= 35` Zeichen) als UTF-16LE + NUL in `72 B`.
pub fn encode_utf16le_name(name: &str, out: &mut [u8; 72]) -> Result<(), GptWriteError> {
    out.fill(0);
    for (idx, ch) in name.chars().enumerate() {
        if idx >= 35 {
            return Err(GptWriteError::NameTooLong);
        }
        let code = ch as u32;
        if code > 0xFFFF {
            return Err(GptWriteError::InvalidArgs);
        }
        let le = (code as u16).to_le_bytes();
        out[idx * 2] = le[0];
        out[idx * 2 + 1] = le[1];
    }
    Ok(())
}

#[inline]
const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Erzeugt eine RFC-4122-UUIDv4 im UEFI-Mixed-Endian-Format (`A1181`-sicher ohne `rdrand`-Zwang).
pub fn generate_uuid_v4(disk_guid: &[u8; 16], slot: u32, entropy: u64) -> [u8; 16] {
    let g0 = u64::from_le_bytes([
        disk_guid[0],
        disk_guid[1],
        disk_guid[2],
        disk_guid[3],
        disk_guid[4],
        disk_guid[5],
        disk_guid[6],
        disk_guid[7],
    ]);
    let g1 = u64::from_le_bytes([
        disk_guid[8],
        disk_guid[9],
        disk_guid[10],
        disk_guid[11],
        disk_guid[12],
        disk_guid[13],
        disk_guid[14],
        disk_guid[15],
    ]);
    let lo = splitmix64(entropy ^ g0 ^ ((slot as u64).wrapping_mul(0x517C_C1B7_2722_0A95)));
    let hi = splitmix64(lo ^ g1 ^ 0xA24B_AED4_963E_E407);
    let mut u = [0u8; 16];
    u[0..8].copy_from_slice(&lo.to_le_bytes());
    u[8..16].copy_from_slice(&hi.to_le_bytes());
    // RFC 4122 v4 in UEFI Mixed-Endian: Byte 7 = High-Byte von time_hi_and_version, Byte 8 = clk_seq_hi.
    u[7] = (u[7] & 0x0F) | 0x40;
    u[8] = (u[8] & 0x3F) | 0x80;
    u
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

fn write_u32_le(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn write_u64_le(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

#[derive(Clone, Copy)]
struct RawHeader {
    my_lba: u64,
    alt_lba: u64,
    first_usable_lba: u64,
    last_usable_lba: u64,
    disk_guid: [u8; 16],
    entry_lba: u64,
    num_entries: u32,
    entry_size: u32,
    entries_crc32: u32,
}

fn parse_raw_header(sec: &[u8], expected_lba: u64) -> Option<RawHeader> {
    if sec.len() < 92 || sec[0..8] != GPT_SIGNATURE {
        return None;
    }
    let hdr_size = read_u32_le(sec, 12) as usize;
    if hdr_size < 92 || hdr_size > sec.len() {
        return None;
    }
    let stored_crc = read_u32_le(sec, 16);
    let mut tmp = [0u8; 128];
    let copy_len = hdr_size.min(tmp.len());
    tmp[..copy_len].copy_from_slice(&sec[..copy_len]);
    tmp[16..20].fill(0);
    if crc32_ieee(&tmp[..copy_len]) != stored_crc {
        return None;
    }
    let my_lba = read_u64_le(sec, 24);
    if my_lba != expected_lba {
        return None;
    }
    let alt_lba = read_u64_le(sec, 32);
    let first_usable_lba = read_u64_le(sec, 40);
    let last_usable_lba = read_u64_le(sec, 48);
    let mut disk_guid = [0u8; 16];
    disk_guid.copy_from_slice(&sec[56..72]);
    let entry_lba = read_u64_le(sec, 72);
    let num_entries = read_u32_le(sec, 80);
    let entry_size = read_u32_le(sec, 84);
    let entries_crc32 = read_u32_le(sec, 88);
    if entry_size < 128 || num_entries == 0 {
        return None;
    }
    let total_bytes = (num_entries as usize).checked_mul(entry_size as usize)?;
    if total_bytes > GPT_MAX_ENTRY_ARRAY_BYTES {
        return None;
    }
    Some(RawHeader {
        my_lba,
        alt_lba,
        first_usable_lba,
        last_usable_lba,
        disk_guid,
        entry_lba,
        num_entries,
        entry_size,
        entries_crc32,
    })
}

fn build_header_sector(hdr: &RawHeader, sector_size: usize, out: &mut [u8]) {
    out[..sector_size].fill(0);
    out[0..8].copy_from_slice(&GPT_SIGNATURE);
    write_u32_le(out, 8, GPT_REVISION_1_0);
    write_u32_le(out, 12, GPT_HEADER_SIZE);
    write_u32_le(out, 16, 0);
    write_u32_le(out, 20, 0);
    write_u64_le(out, 24, hdr.my_lba);
    write_u64_le(out, 32, hdr.alt_lba);
    write_u64_le(out, 40, hdr.first_usable_lba);
    write_u64_le(out, 48, hdr.last_usable_lba);
    out[56..72].copy_from_slice(&hdr.disk_guid);
    write_u64_le(out, 72, hdr.entry_lba);
    write_u32_le(out, 80, hdr.num_entries);
    write_u32_le(out, 84, hdr.entry_size);
    write_u32_le(out, 88, hdr.entries_crc32);
    let crc = crc32_ieee(&out[0..92]);
    write_u32_le(out, 16, crc);
}

fn read_entry_array<D: BlockDevice + ?Sized>(
    dev: &mut D,
    plat: &mut dyn HalPlatform,
    entry_lba: u64,
    total_bytes: usize,
    sector_size: usize,
    dst: &mut [u8],
    sector_buf: &mut [u8],
) -> Result<(), GptWriteError> {
    if dst.len() < total_bytes || sector_buf.len() < sector_size {
        return Err(GptWriteError::BufferTooSmall);
    }
    let sectors = total_bytes.div_ceil(sector_size);
    let mut written = 0usize;
    for s in 0..sectors {
        dev.read_blocks(entry_lba + s as u64, &mut sector_buf[..sector_size], plat)
            .map_err(GptWriteError::Io)?;
        let take = (total_bytes - written).min(sector_size);
        dst[written..written + take].copy_from_slice(&sector_buf[..take]);
        written += take;
    }
    Ok(())
}

fn write_entry_array<D: BlockDevice + ?Sized>(
    dev: &mut D,
    plat: &mut dyn HalPlatform,
    entry_lba: u64,
    entries: &[u8],
    sector_size: usize,
    sector_buf: &mut [u8],
) -> Result<(), GptWriteError> {
    if sector_buf.len() < sector_size {
        return Err(GptWriteError::BufferTooSmall);
    }
    let sectors = entries.len().div_ceil(sector_size);
    let mut offset = 0usize;
    for s in 0..sectors {
        sector_buf[..sector_size].fill(0);
        let take = (entries.len() - offset).min(sector_size);
        sector_buf[..take].copy_from_slice(&entries[offset..offset + take]);
        dev.write_blocks(entry_lba + s as u64, &sector_buf[..sector_size], plat)
            .map_err(GptWriteError::Io)?;
        offset += take;
    }
    Ok(())
}

/// Führt eine vollständige `gpt -v`-Integritätsprüfung (Primary + Backup Header/Entries,
/// Konsistenz, Überlappungen, Grenzen, `1-MiB`-Alignment) aus.
pub fn verify_gpt_disk<D: BlockDevice + ?Sized>(
    dev: &mut D,
    plat: &mut dyn HalPlatform,
    entry_buf: &mut [u8],
    sector_buf: &mut [u8],
) -> Result<GptVerifyReport, GptWriteError> {
    let info = *dev.info();
    let ss = info.logical_block_size as usize;
    if (ss != 512 && ss != 4096) || info.total_blocks < 6 {
        return Err(GptWriteError::NoGpt);
    }
    if sector_buf.len() < ss {
        return Err(GptWriteError::BufferTooSmall);
    }

    let mut rep = GptVerifyReport {
        sector_size: info.logical_block_size,
        total_blocks: info.total_blocks,
        ..GptVerifyReport::default()
    };

    // LBA 0: Protective MBR
    dev.read_blocks(0, &mut sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;
    if sector_buf[510] == 0x55 && sector_buf[511] == 0xAA {
        for i in 0..4 {
            if sector_buf[446 + i * 16 + 4] == 0xEE {
                rep.has_protective_mbr = true;
                break;
            }
        }
    }

    // LBA 1: Primary Header
    dev.read_blocks(1, &mut sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;
    let pri = parse_raw_header(&sector_buf[..ss], 1);
    rep.primary_header_ok = pri.is_some();

    // Letzter Sektor: Backup Header
    let last_lba = info.total_blocks - 1;
    dev.read_blocks(last_lba, &mut sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;
    let bak = parse_raw_header(&sector_buf[..ss], last_lba);
    rep.backup_header_ok = bak.is_some();

    if let (Some(p), Some(b)) = (pri, bak) {
        rep.headers_consistent = p.disk_guid == b.disk_guid
            && p.first_usable_lba == b.first_usable_lba
            && p.last_usable_lba == b.last_usable_lba
            && p.num_entries == b.num_entries
            && p.entry_size == b.entry_size
            && p.entries_crc32 == b.entries_crc32
            && p.alt_lba == last_lba
            && b.alt_lba == 1;
    }

    if let Some(p) = pri {
        let total_bytes = (p.num_entries as usize) * (p.entry_size as usize);
        if total_bytes <= entry_buf.len() {
            read_entry_array(
                dev,
                plat,
                p.entry_lba,
                total_bytes,
                ss,
                entry_buf,
                sector_buf,
            )?;
            rep.primary_entries_ok = crc32_ieee(&entry_buf[..total_bytes]) == p.entries_crc32;

            let align = align_1mib_sectors(info.logical_block_size);
            let mut spans = [(0u64, 0u64); 128];
            let mut scnt = 0usize;
            for i in 0..(p.num_entries as usize) {
                let off = i * (p.entry_size as usize);
                let sl = &entry_buf[off..off + p.entry_size as usize];
                if sl[0..16] == [0u8; 16] {
                    continue;
                }
                let fl = read_u64_le(sl, 32);
                let ll = read_u64_le(sl, 40);
                rep.total_partitions += 1;
                if fl < p.first_usable_lba || ll > p.last_usable_lba || ll < fl {
                    rep.out_of_range_count += 1;
                }
                if align > 0 && !fl.is_multiple_of(align) {
                    rep.unaligned_count += 1;
                }
                if scnt < spans.len() {
                    spans[scnt] = (fl, ll);
                    scnt += 1;
                }
            }
            for i in 0..scnt {
                for j in (i + 1)..scnt {
                    if spans[i].0 <= spans[j].1 && spans[j].0 <= spans[i].1 {
                        rep.overlap_count += 1;
                    }
                }
            }
        }
    }

    if let Some(b) = bak {
        let total_bytes = (b.num_entries as usize) * (b.entry_size as usize);
        if total_bytes <= entry_buf.len() {
            read_entry_array(
                dev,
                plat,
                b.entry_lba,
                total_bytes,
                ss,
                entry_buf,
                sector_buf,
            )?;
            rep.backup_entries_ok = crc32_ieee(&entry_buf[..total_bytes]) == b.entries_crc32;
        }
    }

    Ok(rep)
}

/// Wendet eine einzelne [`GptEditOp`] unter striktem `WPROT`-Schutz auf `dev` an.
///
/// - `before_entries` & `after_entries` müssen mindestens `num_entries * entry_size` Bytes fassen
///   (empfohlen `16 KiB`–`64 KiB` auf dem Heap von `storage-drv.elf`).
/// - Bei `dry_run == true` wird kein einziger Sektor geschrieben.
#[allow(clippy::too_many_arguments)]
pub fn apply_gpt_edit_on_disk<D: BlockDevice + ?Sized>(
    dev: &mut D,
    plat: &mut dyn HalPlatform,
    op: &GptEditOp,
    dry_run: bool,
    entropy: u64,
    before_entries: &mut [u8],
    after_entries: &mut [u8],
    sector_buf: &mut [u8],
) -> Result<GptEditSummary, GptWriteError> {
    let info = *dev.info();
    let ss = info.logical_block_size as usize;
    if (ss != 512 && ss != 4096) || info.total_blocks < 6 {
        return Err(GptWriteError::NoGpt);
    }
    if sector_buf.len() < ss {
        return Err(GptWriteError::BufferTooSmall);
    }

    dev.read_blocks(1, &mut sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;
    let pri = parse_raw_header(&sector_buf[..ss], 1).ok_or(GptWriteError::NoGpt)?;
    let esz = pri.entry_size as usize;
    let total_bytes = (pri.num_entries as usize) * esz;
    if before_entries.len() < total_bytes || after_entries.len() < total_bytes {
        return Err(GptWriteError::BufferTooSmall);
    }

    read_entry_array(
        dev,
        plat,
        pri.entry_lba,
        total_bytes,
        ss,
        before_entries,
        sector_buf,
    )?;
    if crc32_ieee(&before_entries[..total_bytes]) != pri.entries_crc32 {
        return Err(GptWriteError::NoGpt);
    }
    after_entries[..total_bytes].copy_from_slice(&before_entries[..total_bytes]);

    let align = align_1mib_sectors(info.logical_block_size);
    let summary = match *op {
        GptEditOp::Delete { slot } => {
            if slot == 0 || slot > pri.num_entries {
                return Err(GptWriteError::InvalidSlot);
            }
            let off = (slot as usize - 1) * esz;
            let mut old_guid = [0u8; 16];
            old_guid.copy_from_slice(&after_entries[off..off + 16]);
            if old_guid == [0u8; 16] {
                return Err(GptWriteError::SlotEmpty);
            }
            if is_protected_type_guid(&old_guid) {
                return Err(GptWriteError::WriteProtected);
            }
            let fl = read_u64_le(&after_entries[off..], 32);
            let ll = read_u64_le(&after_entries[off..], 40);
            let mut uguid = [0u8; 16];
            uguid.copy_from_slice(&after_entries[off + 16..off + 32]);
            after_entries[off..off + esz].fill(0);
            GptEditSummary {
                slot,
                first_lba: fl,
                last_lba: ll,
                type_guid: old_guid,
                unique_guid: uguid,
                primary_entries_crc: 0,
                dry_run,
            }
        }
        GptEditOp::Rename {
            slot,
            name,
            name_len,
        } => {
            if slot == 0 || slot > pri.num_entries {
                return Err(GptWriteError::InvalidSlot);
            }
            let off = (slot as usize - 1) * esz;
            let mut old_guid = [0u8; 16];
            old_guid.copy_from_slice(&after_entries[off..off + 16]);
            if old_guid == [0u8; 16] {
                return Err(GptWriteError::SlotEmpty);
            }
            if is_protected_type_guid(&old_guid) {
                return Err(GptWriteError::WriteProtected);
            }
            let s = core::str::from_utf8(&name[..name_len as usize])
                .map_err(|_| GptWriteError::InvalidArgs)?;
            let mut utf16 = [0u8; 72];
            encode_utf16le_name(s, &mut utf16)?;
            after_entries[off + 56..off + 128].copy_from_slice(&utf16);
            let fl = read_u64_le(&after_entries[off..], 32);
            let ll = read_u64_le(&after_entries[off..], 40);
            let mut uguid = [0u8; 16];
            uguid.copy_from_slice(&after_entries[off + 16..off + 32]);
            GptEditSummary {
                slot,
                first_lba: fl,
                last_lba: ll,
                type_guid: old_guid,
                unique_guid: uguid,
                primary_entries_crc: 0,
                dry_run,
            }
        }
        GptEditOp::SetType { slot, type_guid } => {
            if slot == 0 || slot > pri.num_entries {
                return Err(GptWriteError::InvalidSlot);
            }
            if type_guid == [0u8; 16] {
                return Err(GptWriteError::InvalidArgs);
            }
            let off = (slot as usize - 1) * esz;
            let mut old_guid = [0u8; 16];
            old_guid.copy_from_slice(&after_entries[off..off + 16]);
            if old_guid == [0u8; 16] {
                return Err(GptWriteError::SlotEmpty);
            }
            if is_protected_type_guid(&old_guid) {
                return Err(GptWriteError::WriteProtected);
            }
            after_entries[off..off + 16].copy_from_slice(&type_guid);
            let fl = read_u64_le(&after_entries[off..], 32);
            let ll = read_u64_le(&after_entries[off..], 40);
            let mut uguid = [0u8; 16];
            uguid.copy_from_slice(&after_entries[off + 16..off + 32]);
            GptEditSummary {
                slot,
                first_lba: fl,
                last_lba: ll,
                type_guid,
                unique_guid: uguid,
                primary_entries_crc: 0,
                dry_run,
            }
        }
        GptEditOp::Create {
            slot,
            start_lba,
            end_lba,
            size_sectors,
            type_guid,
            name,
            name_len,
        } => {
            if type_guid == [0u8; 16] {
                return Err(GptWriteError::InvalidArgs);
            }
            // Ziel-Slot bestimmen
            let chosen_slot = if slot == 0 {
                let mut found = None;
                for i in 0..(pri.num_entries as usize) {
                    let off = i * esz;
                    if after_entries[off..off + 16] == [0u8; 16] {
                        found = Some((i + 1) as u32);
                        break;
                    }
                }
                found.ok_or(GptWriteError::NoSpace)?
            } else {
                if slot > pri.num_entries {
                    return Err(GptWriteError::InvalidSlot);
                }
                let off = (slot as usize - 1) * esz;
                if after_entries[off..off + 16] != [0u8; 16] {
                    return Err(GptWriteError::SlotOccupied);
                }
                slot
            };

            // Belegte Spannen sammeln (sortiert)
            let mut used = [(0u64, 0u64); 128];
            let mut ucnt = 0usize;
            for i in 0..(pri.num_entries as usize) {
                let off = i * esz;
                if after_entries[off..off + 16] == [0u8; 16] {
                    continue;
                }
                if ucnt < used.len() {
                    used[ucnt] = (
                        read_u64_le(&after_entries[off..], 32),
                        read_u64_le(&after_entries[off..], 40),
                    );
                    ucnt += 1;
                }
            }
            for i in 1..ucnt {
                let k = used[i];
                let mut j = i;
                while j > 0 && used[j - 1].0 > k.0 {
                    used[j] = used[j - 1];
                    j -= 1;
                }
                used[j] = k;
            }

            let (fl, ll) = if start_lba == 0 {
                // Erste passende freie Lücke (1-MiB-aligned) suchen
                let mut cur = align_up(pri.first_usable_lba, align);
                let mut picked = None;
                for &(us, ue) in &used[..ucnt] {
                    if us > cur {
                        let gap_end = us - 1;
                        let avail = gap_end.saturating_sub(cur) + 1;
                        let need = if size_sectors > 0 {
                            size_sectors
                        } else {
                            align
                        };
                        if avail >= need {
                            let end = if size_sectors > 0 {
                                cur + size_sectors - 1
                            } else {
                                gap_end
                            };
                            picked = Some((cur, end));
                            break;
                        }
                    }
                    let next = align_up(ue.saturating_add(1), align);
                    if next > cur {
                        cur = next;
                    }
                }
                if picked.is_none() && cur <= pri.last_usable_lba {
                    let avail = pri.last_usable_lba - cur + 1;
                    let need = if size_sectors > 0 {
                        size_sectors
                    } else {
                        align
                    };
                    if avail >= need {
                        let end = if size_sectors > 0 {
                            cur + size_sectors - 1
                        } else {
                            pri.last_usable_lba
                        };
                        picked = Some((cur, end));
                    }
                }
                picked.ok_or(GptWriteError::NoSpace)?
            } else {
                if align > 0 && !start_lba.is_multiple_of(align) {
                    return Err(GptWriteError::Unaligned);
                }
                let end = if size_sectors > 0 {
                    start_lba
                        .checked_add(size_sectors)
                        .and_then(|v| v.checked_sub(1))
                        .ok_or(GptWriteError::OutOfRange)?
                } else if end_lba > 0 {
                    end_lba
                } else {
                    pri.last_usable_lba
                };
                (start_lba, end)
            };

            if fl < pri.first_usable_lba || ll > pri.last_usable_lba || ll < fl {
                return Err(GptWriteError::OutOfRange);
            }
            for &(us, ue) in &used[..ucnt] {
                if fl <= ue && us <= ll {
                    return Err(GptWriteError::Overlap);
                }
            }

            let s = core::str::from_utf8(&name[..name_len as usize])
                .map_err(|_| GptWriteError::InvalidArgs)?;
            let mut utf16 = [0u8; 72];
            encode_utf16le_name(s, &mut utf16)?;
            let uguid = generate_uuid_v4(&pri.disk_guid, chosen_slot, entropy);

            let off = (chosen_slot as usize - 1) * esz;
            after_entries[off..off + esz].fill(0);
            after_entries[off..off + 16].copy_from_slice(&type_guid);
            after_entries[off + 16..off + 32].copy_from_slice(&uguid);
            write_u64_le(&mut after_entries[off..], 32, fl);
            write_u64_le(&mut after_entries[off..], 40, ll);
            write_u64_le(&mut after_entries[off..], 48, 0);
            after_entries[off + 56..off + 128].copy_from_slice(&utf16);

            GptEditSummary {
                slot: chosen_slot,
                first_lba: fl,
                last_lba: ll,
                type_guid,
                unique_guid: uguid,
                primary_entries_crc: 0,
                dry_run,
            }
        }
    };

    // STUFE 1: Unumgehbarer Byte-Diff für alle geschützten Partitionen!
    verify_protected_entries_preserved(
        &before_entries[..total_bytes],
        &after_entries[..total_bytes],
        esz,
    )?;

    let new_entries_crc = crc32_ieee(&after_entries[..total_bytes]);
    let mut final_summary = summary;
    final_summary.primary_entries_crc = new_entries_crc;

    if dry_run {
        return Ok(final_summary);
    }

    let entry_sectors = total_bytes.div_ceil(ss) as u64;
    let backup_header_lba = info.total_blocks - 1;
    let backup_entry_lba = backup_header_lba
        .checked_sub(entry_sectors)
        .ok_or(GptWriteError::OutOfRange)?;

    // STUFE 5: Crash-sichere Schreibreihenfolge: Backup-Entries -> Backup-Header -> flush
    write_entry_array(
        dev,
        plat,
        backup_entry_lba,
        &after_entries[..total_bytes],
        ss,
        sector_buf,
    )?;
    let bak_hdr = RawHeader {
        my_lba: backup_header_lba,
        alt_lba: 1,
        first_usable_lba: pri.first_usable_lba,
        last_usable_lba: pri.last_usable_lba,
        disk_guid: pri.disk_guid,
        entry_lba: backup_entry_lba,
        num_entries: pri.num_entries,
        entry_size: pri.entry_size,
        entries_crc32: new_entries_crc,
    };
    build_header_sector(&bak_hdr, ss, sector_buf);
    dev.write_blocks(backup_header_lba, &sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;
    dev.flush(plat).map_err(GptWriteError::Io)?;

    // Primary-Entries -> Primary-Header -> flush
    write_entry_array(
        dev,
        plat,
        pri.entry_lba,
        &after_entries[..total_bytes],
        ss,
        sector_buf,
    )?;
    let pri_hdr = RawHeader {
        my_lba: 1,
        alt_lba: backup_header_lba,
        first_usable_lba: pri.first_usable_lba,
        last_usable_lba: pri.last_usable_lba,
        disk_guid: pri.disk_guid,
        entry_lba: pri.entry_lba,
        num_entries: pri.num_entries,
        entry_size: pri.entry_size,
        entries_crc32: new_entries_crc,
    };
    build_header_sector(&pri_hdr, ss, sector_buf);
    dev.write_blocks(1, &sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;
    dev.flush(plat).map_err(GptWriteError::Io)?;

    Ok(final_summary)
}

/// Initialisiert eine leere Disk mit Protective-MBR + gültiger leerer GPT (für `install.elf` auf leeren SSDs).
pub fn init_empty_gpt_on_disk<D: BlockDevice + ?Sized>(
    dev: &mut D,
    plat: &mut dyn HalPlatform,
    entropy: u64,
    sector_buf: &mut [u8],
) -> Result<[u8; 16], GptWriteError> {
    let info = *dev.info();
    let ss = info.logical_block_size as usize;
    if (ss != 512 && ss != 4096) || info.total_blocks < 128 {
        return Err(GptWriteError::OutOfRange);
    }
    if sector_buf.len() < ss {
        return Err(GptWriteError::BufferTooSmall);
    }

    let entry_bytes = GPT_MIN_ENTRIES * GPT_ENTRY_SIZE; // 16 KiB
    let entry_sectors = entry_bytes.div_ceil(ss) as u64;
    let first_usable = 2 + entry_sectors;
    let backup_header_lba = info.total_blocks - 1;
    let backup_entry_lba = backup_header_lba - entry_sectors;
    let last_usable = backup_entry_lba - 1;
    if last_usable <= first_usable {
        return Err(GptWriteError::OutOfRange);
    }

    let disk_guid = generate_uuid_v4(&[0xFE; 16], 0, entropy);
    let zero_entries_crc = {
        let mut crc = 0xFFFF_FFFFu32;
        for _ in 0..entry_bytes {
            crc ^= 0;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    };

    // LBA 0: Protective MBR
    sector_buf[..ss].fill(0);
    sector_buf[446 + 4] = 0xEE;
    sector_buf[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    let mbr_secs = (info.total_blocks - 1).min(u32::MAX as u64) as u32;
    sector_buf[446 + 12..446 + 16].copy_from_slice(&mbr_secs.to_le_bytes());
    sector_buf[510] = 0x55;
    sector_buf[511] = 0xAA;
    dev.write_blocks(0, &sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;

    // Leere Entry-Arrays (Primary + Backup)
    sector_buf[..ss].fill(0);
    for s in 0..entry_sectors {
        dev.write_blocks(backup_entry_lba + s, &sector_buf[..ss], plat)
            .map_err(GptWriteError::Io)?;
        dev.write_blocks(2 + s, &sector_buf[..ss], plat)
            .map_err(GptWriteError::Io)?;
    }

    let bak_hdr = RawHeader {
        my_lba: backup_header_lba,
        alt_lba: 1,
        first_usable_lba: first_usable,
        last_usable_lba: last_usable,
        disk_guid,
        entry_lba: backup_entry_lba,
        num_entries: GPT_MIN_ENTRIES as u32,
        entry_size: GPT_ENTRY_SIZE as u32,
        entries_crc32: zero_entries_crc,
    };
    build_header_sector(&bak_hdr, ss, sector_buf);
    dev.write_blocks(backup_header_lba, &sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;

    let pri_hdr = RawHeader {
        my_lba: 1,
        alt_lba: backup_header_lba,
        first_usable_lba: first_usable,
        last_usable_lba: last_usable,
        disk_guid,
        entry_lba: 2,
        num_entries: GPT_MIN_ENTRIES as u32,
        entry_size: GPT_ENTRY_SIZE as u32,
        entries_crc32: zero_entries_crc,
    };
    build_header_sector(&pri_hdr, ss, sector_buf);
    dev.write_blocks(1, &sector_buf[..ss], plat)
        .map_err(GptWriteError::Io)?;
    dev.flush(plat).map_err(GptWriteError::Io)?;

    Ok(disk_guid)
}

/// Hilfsfunktion zum Benennen einer Typ-GUID für Ausgaben.
pub fn guid_kind_label(guid: &[u8; 16]) -> &'static str {
    GptPartitionKind::from_guid(guid).as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::{BlockDeviceInfo, StorageTransport};
    use crate::gpt::read_partitions_into;

    struct DummyPlat;
    impl HalPlatform for DummyPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _addr: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            1_234_567
        }
    }

    struct MemDisk {
        info: BlockDeviceInfo,
        data: Vec<u8>,
        flushes: usize,
    }

    impl MemDisk {
        fn new(blocks: u64, sector_size: u32) -> Self {
            let info = BlockDeviceInfo {
                transport: StorageTransport::SataAhci,
                logical_block_size: sector_size,
                physical_block_size: sector_size,
                total_blocks: blocks,
                max_transfer_blocks: 64,
                removable: false,
                hw_read_only: false,
                model: [0; 40],
                model_len: 0,
                serial: [0; 20],
                serial_len: 0,
            };
            Self {
                info,
                data: vec![0u8; blocks as usize * sector_size as usize],
                flushes: 0,
            }
        }
    }

    impl BlockDevice for MemDisk {
        fn info(&self) -> &BlockDeviceInfo {
            &self.info
        }
        fn read_blocks(
            &mut self,
            lba: u64,
            buf: &mut [u8],
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), StorageError> {
            let ss = self.info.logical_block_size as usize;
            let off = lba as usize * ss;
            buf.copy_from_slice(&self.data[off..off + buf.len()]);
            Ok(())
        }
        fn write_blocks(
            &mut self,
            lba: u64,
            buf: &[u8],
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), StorageError> {
            let ss = self.info.logical_block_size as usize;
            let off = lba as usize * ss;
            self.data[off..off + buf.len()].copy_from_slice(buf);
            Ok(())
        }
        fn flush(&mut self, _plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
            self.flushes += 1;
            Ok(())
        }
    }

    fn mk_name(s: &str) -> ([u8; 36], u8) {
        let mut b = [0u8; 36];
        let n = s.len().min(36);
        b[..n].copy_from_slice(&s.as_bytes()[..n]);
        (b, n as u8)
    }

    #[test]
    fn roundtrip_512b_and_4kn_create_rename_settype_delete_and_verify() {
        for &ss in &[512u32, 4096u32] {
            let blocks = (64 * 1024 * 1024) / ss as u64; // 64 MiB
            let mut disk = MemDisk::new(blocks, ss);
            let mut plat = DummyPlat;
            let mut sec = vec![0u8; ss as usize];
            let mut before = vec![0u8; 16 * 1024];
            let mut after = vec![0u8; 16 * 1024];

            init_empty_gpt_on_disk(&mut disk, &mut plat, 0xCAFE_BABE, &mut sec).unwrap();
            let rep0 = verify_gpt_disk(&mut disk, &mut plat, &mut before, &mut sec).unwrap();
            assert!(rep0.is_clean());
            assert_eq!(rep0.total_partitions, 0);

            // Create +16M Basic Data
            let (name, nlen) = mk_name("FerrumData");
            let (_, sz) = parse_lba_or_size("+16M", ss).unwrap();
            let op_create = GptEditOp::Create {
                slot: 0,
                start_lba: 0,
                end_lba: 0,
                size_sectors: sz,
                type_guid: GUID_MICROSOFT_BASIC_DATA,
                name,
                name_len: nlen,
            };
            let s1 = apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &op_create,
                false,
                42,
                &mut before,
                &mut after,
                &mut sec,
            )
            .unwrap();
            assert_eq!(s1.slot, 1);
            assert_eq!(s1.first_lba % align_1mib_sectors(ss), 0);

            // Rename
            let (n2, n2len) = mk_name("FerrumOS");
            let op_ren = GptEditOp::Rename {
                slot: 1,
                name: n2,
                name_len: n2len,
            };
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &op_ren,
                false,
                43,
                &mut before,
                &mut after,
                &mut sec,
            )
            .unwrap();

            // SetType -> Linux
            let op_t = GptEditOp::SetType {
                slot: 1,
                type_guid: GUID_LINUX_FS,
            };
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &op_t,
                false,
                44,
                &mut before,
                &mut after,
                &mut sec,
            )
            .unwrap();

            // Re-Parse über read_partitions_into()
            let mut layout = GptDiskLayout::empty();
            read_partitions_into(&mut disk, &mut plat, &mut sec, &mut layout).unwrap();
            assert_eq!(layout.count, 1);
            assert_eq!(layout.partitions[0].name_str(), "FerrumOS");
            assert_eq!(layout.partitions[0].kind, GptPartitionKind::LinuxFilesystem);

            let rep1 = verify_gpt_disk(&mut disk, &mut plat, &mut before, &mut sec).unwrap();
            assert!(rep1.is_clean());
            assert_eq!(rep1.total_partitions, 1);

            // Delete
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::Delete { slot: 1 },
                false,
                45,
                &mut before,
                &mut after,
                &mut sec,
            )
            .unwrap();
            let rep2 = verify_gpt_disk(&mut disk, &mut plat, &mut before, &mut sec).unwrap();
            assert!(rep2.is_clean());
            assert_eq!(rep2.total_partitions, 0);
        }
    }

    #[test]
    fn wprot_blocks_delete_rename_settype_on_esp_and_allows_apple_partitions() {
        use crate::gpt::{
            GUID_APPLE_APFS, GUID_APPLE_BOOT, GUID_APPLE_CORESTORAGE, GUID_APPLE_HFS_PLUS,
        };

        let mut disk = MemDisk::new(65_536, 512);
        let mut plat = DummyPlat;
        let mut sec = vec![0u8; 512];
        let mut before = vec![0u8; 16 * 1024];
        let mut after = vec![0u8; 16 * 1024];
        init_empty_gpt_on_disk(&mut disk, &mut plat, 99, &mut sec).unwrap();

        // Slot 1: EFI System bleibt durch WPROT geschützt.
        let (name, nlen) = mk_name("Protected");
        let op = GptEditOp::Create {
            slot: 1,
            start_lba: 0,
            end_lba: 0,
            size_sectors: 2048,
            type_guid: GUID_EFI_SYSTEM,
            name,
            name_len: nlen,
        };
        apply_gpt_edit_on_disk(
            &mut disk,
            &mut plat,
            &op,
            false,
            0,
            &mut before,
            &mut after,
            &mut sec,
        )
        .unwrap();

        assert_eq!(
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::Delete { slot: 1 },
                false,
                1,
                &mut before,
                &mut after,
                &mut sec,
            ),
            Err(GptWriteError::WriteProtected)
        );
        assert_eq!(
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::Rename {
                    slot: 1,
                    name,
                    name_len: nlen,
                },
                false,
                1,
                &mut before,
                &mut after,
                &mut sec,
            ),
            Err(GptWriteError::WriteProtected)
        );
        assert_eq!(
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::SetType {
                    slot: 1,
                    type_guid: GUID_MICROSOFT_BASIC_DATA,
                },
                false,
                1,
                &mut before,
                &mut after,
                &mut sec,
            ),
            Err(GptWriteError::WriteProtected)
        );

        // Invarianten-Diff erkennt auch 1-Bit-Mutation an Slot 1 (EFI System)!
        after.copy_from_slice(&before);
        after[40] ^= 0x01;
        assert_eq!(
            verify_protected_entries_preserved(&before, &after, 128),
            Err(GptWriteError::ProtectedMutation)
        );

        // Apple-Partitionen dürfen ohne WPROT-Blockade gelöscht werden.
        let apple_guids = [
            GUID_APPLE_APFS,
            GUID_APPLE_HFS_PLUS,
            GUID_APPLE_CORESTORAGE,
            GUID_APPLE_BOOT,
        ];
        for (idx, &guid) in apple_guids.iter().enumerate() {
            let slot = 2;
            let (aname, alen) = mk_name("ApplePart");
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::Create {
                    slot,
                    start_lba: 0,
                    end_lba: 0,
                    size_sectors: 2048,
                    type_guid: guid,
                    name: aname,
                    name_len: alen,
                },
                false,
                (idx + 10) as u64,
                &mut before,
                &mut after,
                &mut sec,
            )
            .unwrap();
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::Delete { slot },
                false,
                (idx + 20) as u64,
                &mut before,
                &mut after,
                &mut sec,
            )
            .unwrap();
        }
    }

    #[test]
    fn rejects_overlap_unaligned_and_parses_codes_and_guids() {
        assert_eq!(
            parse_type_code_or_guid("0700"),
            Some(GUID_MICROSOFT_BASIC_DATA)
        );
        assert_eq!(parse_type_code_or_guid("ef00"), Some(GUID_EFI_SYSTEM));
        assert_eq!(
            parse_type_code_or_guid("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"),
            Some(GUID_MICROSOFT_BASIC_DATA)
        );
        assert_eq!(parse_type_code_or_guid("invalid"), None);

        let mut disk = MemDisk::new(32_768, 512);
        let mut plat = DummyPlat;
        let mut sec = vec![0u8; 512];
        let mut before = vec![0u8; 16 * 1024];
        let mut after = vec![0u8; 16 * 1024];
        init_empty_gpt_on_disk(&mut disk, &mut plat, 7, &mut sec).unwrap();

        let (n, nl) = mk_name("P1");
        // Unaligned start
        assert_eq!(
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::Create {
                    slot: 1,
                    start_lba: 2049,
                    end_lba: 4095,
                    size_sectors: 0,
                    type_guid: GUID_MICROSOFT_BASIC_DATA,
                    name: n,
                    name_len: nl,
                },
                false,
                1,
                &mut before,
                &mut after,
                &mut sec,
            ),
            Err(GptWriteError::Unaligned)
        );

        // Gültige Partition 2048..=4095
        apply_gpt_edit_on_disk(
            &mut disk,
            &mut plat,
            &GptEditOp::Create {
                slot: 1,
                start_lba: 2048,
                end_lba: 4095,
                size_sectors: 0,
                type_guid: GUID_MICROSOFT_BASIC_DATA,
                name: n,
                name_len: nl,
            },
            false,
            1,
            &mut before,
            &mut after,
            &mut sec,
        )
        .unwrap();

        // Überlappende Partition 2048..=6143 -> Overlap!
        assert_eq!(
            apply_gpt_edit_on_disk(
                &mut disk,
                &mut plat,
                &GptEditOp::Create {
                    slot: 2,
                    start_lba: 2048,
                    end_lba: 6143,
                    size_sectors: 0,
                    type_guid: GUID_MICROSOFT_BASIC_DATA,
                    name: n,
                    name_len: nl,
                },
                false,
                2,
                &mut before,
                &mut after,
                &mut sec,
            ),
            Err(GptWriteError::Overlap)
        );
    }
}
