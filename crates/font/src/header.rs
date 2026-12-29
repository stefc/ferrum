//! Zero-Copy-Header-, Verzeichnis-, `CRC-32`- und Extension-Parser für `FGF v1.0`.
//!
//! Implementiert `FGF_SPEC.md` §3, §4 und §11.1 vollständig `#![no_std]` und
//! `#![forbid(unsafe_code)]` mit `0 B` Heap-Allokation.

#![forbid(unsafe_code)]

use crate::crc32::crc32_ieee;

/// Magische 4-Byte-Signatur (`\x89FGF`).
pub const FGF_MAGIC: [u8; 4] = [0x89, b'F', b'G', b'F'];

/// Maximale Dateigröße für Freestanding-Prüfung (`4 MiB`).
pub const FGF_MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

/// Kanonische `FGF v1.0`-Opcode-IDs (`FGF_SPEC.md` §6.2).
pub const OP_M: u8 = 0;
pub const OP_L: u8 = 1;
pub const OP_HV: u8 = 2;
pub const OP_Z: u8 = 3;
pub const OP_Q: u8 = 4;
pub const OP_RQ: u8 = 5;
pub const OP_A: u8 = 6;
pub const OP_EA: u8 = 7;
pub const OP_CIRC: u8 = 8;
pub const OP_LP: u8 = 9;
pub const OP_CR: u8 = 10;
pub const OP_CLOTHOID: u8 = 11;
pub const OP_WAVE: u8 = 12;
pub const OP_SYM: u8 = 13;
pub const OP_CALL: u8 = 14;
pub const OP_STROKE: u8 = 15;

/// Section-2-TLV-Chunk-Tags (`FGF_SPEC.md` §4.3).
pub const EXT_TAG_METRICS: u8 = 0x01;
pub const EXT_TAG_HINT: u8 = 0x02;
pub const EXT_TAG_KERN_LIGA: u8 = 0x03;
pub const EXT_TAG_ANCHOR: u8 = 0x04;
pub const EXT_TAG_UVS_ITAL: u8 = 0x05;
pub const EXT_TAG_COLR: u8 = 0x06;
pub const EXT_TAG_VAR: u8 = 0x07;

/// Fehler beim Parsen oder Auswerten einer `FGF v1.0`-Font-Datei.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FgfError {
    /// Datei ist kürzer als 68 Bytes (64 B Header + 4 B CRC-32) oder überschreitet Grenzen.
    Truncated,
    /// Magische Bytes `\x89FGF` fehlen.
    BadMagic,
    /// Ungültige Hauptversion (`version_major != 1`).
    UnsupportedVersion,
    /// IEEE-802.3-`CRC-32`-Prüfsumme stimmt nicht überein (Tamper / Korruption).
    BadCrc32,
    /// Koordinatenformat (`coord_fmt`) wird vom aktiven Conformance-Tier nicht unterstützt.
    UnsupportedCoordFormat,
    /// Ungültige oder inkonsistente Sektionsgrößen im Container.
    BadContainerLayout,
    /// Glyph-Verzeichnis ist nicht streng aufsteigend sortiert (`ERR_UNSORTED_DIRECTORY`).
    UnsortedDirectory,
    /// Nicht-Null-Padding-Bits am Ende eines Bitstreams (`ERR_NONZERO_PAD_BITS`).
    NonZeroPadBits,
    /// Bitstream endet unerwartet (`ERR_TRUNCATED_STREAM`).
    TruncatedStream,
    /// Unbekannter oder für den aktuellen Tier nicht erlaubter Opcode.
    InvalidOpcode,
    /// Maximale `CALL`-Rekursionstiefe überschritten (`> MAX_CALL_DEPTH`).
    CallDepthExceeded,
    /// Maximale `KIND_DERIVED`-Tiefe überschritten (`> MAX_DERIVE_DEPTH`).
    DeriveCycle,
    /// Maximale Opcode- oder Segmentanzahl pro Glyphe überschritten.
    ResourceLimitExceeded,
    /// Ungültige Subroutine- oder Glyph-Referenz.
    InvalidReference,
}

/// Geparster 64-Byte-`FGF v1.0`-Dateikopf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FgfHeader {
    pub version_major: u8,
    pub version_minor: u8,
    pub coord_fmt: u8,
    pub y_axis_down: bool,
    pub delta_mode: bool,
    pub align_shift: u8,
    pub min_glyph_tier: u8,
    pub max_file_tier: u8,
    pub monospace: bool,
    pub synth_styles: bool,
    pub active_opcode_mask: u32,
    pub feature_mask: u16,
    pub units_per_em: u16,
    pub ascender: i16,
    pub descender: i16,
    pub cap_height: u16,
    pub x_height: u16,
    pub default_advance: u16,
    pub base_weight_div10: u8,
    pub weight_gain: u8,
    pub italic_slope_q1_7: i8,
    pub optical_and_lower: u8,
    pub super_scale_uq2_6: u8,
    pub super_rise_i8: i8,
    pub sub_scale_uq2_6: u8,
    pub sub_drop_i8: i8,
    pub glyph_count: u16,
    pub payload_size: u32,
    pub subr_count: u16,
    pub ext_words: u16,
    pub name_len: u8,
    pub name_utf8: [u8; 19],
    /// Dynamische Opcode-Bitbreite `w_op = max(1, ceil(log2(popcnt(active_opcode_mask))))`.
    pub w_op: u8,
    /// Kompakte Opcode-LUT (`local_idx -> canonical_op_id`, `0xFF` = ungenutzt).
    pub op_lut: [u8; 32],
    /// Gesamte Anzahl aktiver Opcodes.
    pub op_count: u8,
    /// Geprüfte IEEE-802.3-`CRC-32`.
    pub crc32: u32,
}

impl FgfHeader {
    /// Liefert den Familiennamen als `&str`.
    #[inline]
    pub fn name_str(&self) -> &str {
        let len = (self.name_len as usize).min(self.name_utf8.len());
        core::str::from_utf8(&self.name_utf8[..len]).unwrap_or("")
    }

    /// Bitbreite einer einzelnen Koordinate gemäß `coord_fmt`.
    #[inline]
    pub const fn coord_bits(&self) -> u8 {
        match self.coord_fmt {
            0 => 4,
            1 => 6,
            2 | 3 => 8,
            4 => 12,
            5 => 16,
            _ => 0,
        }
    }

    /// Gibt an, ob Koordinaten vorzeichenbehaftet (`I8`, `I12_EM`, `I16_EM`) sind.
    #[inline]
    pub const fn coord_signed(&self) -> bool {
        self.coord_fmt >= 3
    }

    /// Parst und validiert Header + IEEE-802.3-`CRC-32` über die gesamte Datei (`[0..len-4)`).
    pub fn parse_and_verify(raw: &[u8]) -> Result<Self, FgfError> {
        if raw.len() < 68 || raw.len() > FGF_MAX_FILE_BYTES {
            return Err(FgfError::Truncated);
        }
        let body_len = raw.len() - 4;
        let body = &raw[..body_len];
        let expected_crc = u32::from_le_bytes([
            raw[body_len],
            raw[body_len + 1],
            raw[body_len + 2],
            raw[body_len + 3],
        ]);
        let actual_crc = crc32_ieee(body);
        if actual_crc != expected_crc {
            return Err(FgfError::BadCrc32);
        }

        if body[0..4] != FGF_MAGIC {
            return Err(FgfError::BadMagic);
        }
        let version_major = body[4];
        let version_minor = body[5];
        if version_major != 1 {
            return Err(FgfError::UnsupportedVersion);
        }

        let coord_prec = body[6];
        let coord_fmt = coord_prec & 0x0F;
        if coord_fmt > 5 {
            return Err(FgfError::UnsupportedCoordFormat);
        }
        let y_axis_down = ((coord_prec >> 4) & 1) != 0;
        let delta_mode = ((coord_prec >> 5) & 1) != 0;
        let align_shift = (coord_prec >> 6) & 3;

        let tier_flags = body[7];
        let min_glyph_tier = tier_flags & 7;
        let max_file_tier = (tier_flags >> 3) & 7;
        let monospace = ((tier_flags >> 6) & 1) != 0;
        let synth_styles = ((tier_flags >> 7) & 1) != 0;

        let active_opcode_mask = u32::from_le_bytes([body[8], body[9], body[10], body[11]]);
        if (active_opcode_mask & 0xFFFF_0000) != 0 {
            return Err(FgfError::InvalidOpcode);
        }
        let feature_mask = u16::from_le_bytes([body[12], body[13]]);
        let units_per_em = u16::from_le_bytes([body[14], body[15]]);
        if units_per_em == 0 || units_per_em > 16_384 {
            return Err(FgfError::BadContainerLayout);
        }
        let ascender = i16::from_le_bytes([body[16], body[17]]);
        let descender = i16::from_le_bytes([body[18], body[19]]);
        let cap_height = u16::from_le_bytes([body[20], body[21]]);
        let x_height = u16::from_le_bytes([body[22], body[23]]);
        let default_advance = u16::from_le_bytes([body[24], body[25]]);
        let base_weight_div10 = body[26];
        let weight_gain = body[27];
        let italic_slope_q1_7 = body[28] as i8;
        let optical_and_lower = body[29];
        let super_scale_uq2_6 = body[30];
        let super_rise_i8 = body[31] as i8;
        let sub_scale_uq2_6 = body[32];
        let sub_drop_i8 = body[33] as i8;
        let glyph_count = u16::from_le_bytes([body[34], body[35]]);
        let payload_size = u32::from_le_bytes([body[36], body[37], body[38], body[39]]);
        let subr_count = u16::from_le_bytes([body[40], body[41]]);
        let ext_words = u16::from_le_bytes([body[42], body[43]]);
        let name_len = body[44].min(19);
        let mut name_utf8 = [0u8; 19];
        name_utf8.copy_from_slice(&body[45..64]);

        // Container-Sektionsgrenzen exakt prüfen
        let ext_bytes = (ext_words as usize).saturating_mul(4);
        let dir_bytes = (glyph_count as usize).saturating_mul(8);
        let subr_bytes = (subr_count as usize).saturating_mul(4);
        let expected_body = 64usize
            .checked_add(ext_bytes)
            .and_then(|v| v.checked_add(dir_bytes))
            .and_then(|v| v.checked_add(subr_bytes))
            .and_then(|v| v.checked_add(payload_size as usize))
            .ok_or(FgfError::BadContainerLayout)?;
        if expected_body != body_len {
            return Err(FgfError::BadContainerLayout);
        }

        // Opcode-LUT und dynamische Bitbreite `w_op` aufbauen
        let mut op_lut = [0xFFu8; 32];
        let mut op_count = 0u8;
        for op in 0u8..16 {
            if ((active_opcode_mask >> op) & 1) != 0 {
                op_lut[op_count as usize] = op;
                op_count += 1;
            }
        }
        let w_op = if op_count == 0 {
            0
        } else if op_count <= 2 {
            1
        } else if op_count <= 4 {
            2
        } else if op_count <= 8 {
            3
        } else {
            4
        };

        Ok(Self {
            version_major,
            version_minor,
            coord_fmt,
            y_axis_down,
            delta_mode,
            align_shift,
            min_glyph_tier,
            max_file_tier,
            monospace,
            synth_styles,
            active_opcode_mask,
            feature_mask,
            units_per_em,
            ascender,
            descender,
            cap_height,
            x_height,
            default_advance,
            base_weight_div10,
            weight_gain,
            italic_slope_q1_7,
            optical_and_lower,
            super_scale_uq2_6,
            super_rise_i8,
            sub_scale_uq2_6,
            sub_drop_i8,
            glyph_count,
            payload_size,
            subr_count,
            ext_words,
            name_len,
            name_utf8,
            w_op,
            op_lut,
            op_count,
            crc32: actual_crc,
        })
    }

    /// Byte-Offset von Section 2 (`EXT_*`).
    #[inline]
    pub const fn ext_offset(&self) -> usize {
        64
    }

    /// Byte-Offset von Section 3 (`Glyph Directory`).
    #[inline]
    pub const fn dir_offset(&self) -> usize {
        64 + (self.ext_words as usize) * 4
    }

    /// Byte-Offset von Section 4 (`SUBR Index`).
    #[inline]
    pub const fn subr_offset(&self) -> usize {
        self.dir_offset() + (self.glyph_count as usize) * 8
    }

    /// Byte-Offset von Section 5 (`Payload Pool`).
    #[inline]
    pub const fn payload_offset(&self) -> usize {
        self.subr_offset() + (self.subr_count as usize) * 4
    }
}

/// Dekodierter 8-Byte-Eintrag aus Section 3 (`Glyph & Variant Directory`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphDirEntry {
    /// 21-Bit Unicode-Codepoint (`0..=0x10FFFF`) oder Variant-GID (`0x110000..=0x1FFFFF`).
    pub codepoint: u32,
    /// `0 = EMPTY`, `1 = STREAM`, `2 = DERIVED`, `3 = COMPOSITE`.
    pub kind: u8,
    /// Diedrische Symmetriegruppe (`0 = keine`, `1..=7`).
    pub sym_mode: u8,
    /// Symmetrie-Verbindungsflag (`0` = separat, `1` = zusammenhängend).
    pub sym_join: bool,
    /// Custom Advance im Bitstream-Präambel-Feld vorhanden.
    pub has_custom_advance: bool,
    /// Minimal erforderlicher Conformance-Tier (`0..=4`).
    pub req_tier: u8,
    /// Vorzeichenbehaftetes Left Side-Bearing im Präambel-Feld vorhanden.
    pub has_lsb: bool,
    /// Byte-Offset im Payload-Pool (bereits mit `align_shift` skaliert).
    pub payload_off: usize,
    /// Bitlänge (bei `KIND_STREAM`) bzw. Bytelänge (bei `KIND_DERIVED`/`KIND_COMPOSITE`).
    pub bit_or_byte_len: u16,
}

impl GlyphDirEntry {
    /// Parst einen 8-Byte-Eintrag an Index `gid` aus `dir_bytes`.
    #[inline]
    pub fn read_at(dir_bytes: &[u8], gid: usize, align_shift: u8) -> Option<Self> {
        let off = gid.checked_mul(8)?;
        if off + 8 > dir_bytes.len() {
            return None;
        }
        let w0 = u32::from_le_bytes([
            dir_bytes[off],
            dir_bytes[off + 1],
            dir_bytes[off + 2],
            dir_bytes[off + 3],
        ]);
        let w1 = u32::from_le_bytes([
            dir_bytes[off + 4],
            dir_bytes[off + 5],
            dir_bytes[off + 6],
            dir_bytes[off + 7],
        ]);
        Some(Self {
            codepoint: w0 & 0x1F_FFFF,
            kind: ((w0 >> 21) & 3) as u8,
            sym_mode: ((w0 >> 23) & 7) as u8,
            sym_join: ((w0 >> 26) & 1) != 0,
            has_custom_advance: ((w0 >> 27) & 1) != 0,
            req_tier: ((w0 >> 28) & 7) as u8,
            has_lsb: ((w0 >> 31) & 1) != 0,
            payload_off: ((w1 & 0x000F_FFFF) as usize) << (2 * align_shift as usize),
            bit_or_byte_len: ((w1 >> 20) & 0x0FFF) as u16,
        })
    }
}

/// Prüft, ob das Glyph-Verzeichnis streng aufsteigend sortiert ist.
pub fn validate_directory_sorted(dir_bytes: &[u8], glyph_count: usize) -> Result<(), FgfError> {
    let mut prev: Option<u32> = None;
    for i in 0..glyph_count {
        let off = i * 8;
        if off + 8 > dir_bytes.len() {
            return Err(FgfError::BadContainerLayout);
        }
        let w0 = u32::from_le_bytes([
            dir_bytes[off],
            dir_bytes[off + 1],
            dir_bytes[off + 2],
            dir_bytes[off + 3],
        ]);
        let cp = w0 & 0x1F_FFFF;
        if let Some(p) = prev {
            if cp <= p {
                return Err(FgfError::UnsortedDirectory);
            }
        }
        prev = Some(cp);
    }
    Ok(())
}

/// $O(\log N)$ Binary-Search nach `codepoint` im sortierten Glyph-Verzeichnis.
pub fn find_glyph_index(dir_bytes: &[u8], glyph_count: usize, codepoint: u32) -> Option<usize> {
    let mut lo = 0usize;
    let mut hi = glyph_count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let off = mid * 8;
        let w0 = u32::from_le_bytes([
            dir_bytes[off],
            dir_bytes[off + 1],
            dir_bytes[off + 2],
            dir_bytes[off + 3],
        ]);
        let cp = w0 & 0x1F_FFFF;
        if cp == codepoint {
            return Some(mid);
        } else if cp < codepoint {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    None
}

/// Zero-Copy-Iterator über Section-2-TLV-Chunks mit $O(1)$-Tier-Skipping (`req_tier > max_tier`).
pub struct ExtChunkIter<'a> {
    data: &'a [u8],
    pos: usize,
    max_tier: u8,
    skipped_chunks: usize,
}

impl<'a> ExtChunkIter<'a> {
    /// Erzeugt einen neuen TLV-Iterator, der alle Chunks mit `req_tier > max_tier` in $O(1)$ überspringt.
    #[inline]
    pub const fn new(data: &'a [u8], max_tier: u8) -> Self {
        Self {
            data,
            pos: 0,
            max_tier,
            skipped_chunks: 0,
        }
    }

    /// Anzahl der in $O(1)$ übersprungenen Chunks mit `req_tier > max_tier`.
    #[inline]
    pub const fn skipped_count(&self) -> usize {
        self.skipped_chunks
    }
}

/// Ein gültiger Section-2-TLV-Chunk (`tag`, `req_tier`, Payload-Slice).
#[derive(Clone, Copy, Debug)]
pub struct ExtChunk<'a> {
    pub tag: u8,
    pub req_tier: u8,
    pub payload: &'a [u8],
}

impl<'a> Iterator for ExtChunkIter<'a> {
    type Item = ExtChunk<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.pos + 4 <= self.data.len() {
            let tag = self.data[self.pos];
            let req_tier = self.data[self.pos + 1];
            let words =
                u16::from_le_bytes([self.data[self.pos + 2], self.data[self.pos + 3]]) as usize;
            let byte_len = words.saturating_mul(4);
            let next_pos = self.pos.saturating_add(4).saturating_add(byte_len);
            if next_pos > self.data.len() {
                self.pos = self.data.len();
                return None;
            }
            let payload = &self.data[self.pos + 4..next_pos];
            self.pos = next_pos;
            if req_tier > self.max_tier {
                self.skipped_chunks += 1;
                continue;
            }
            return Some(ExtChunk {
                tag,
                req_tier,
                payload,
            });
        }
        None
    }
}
