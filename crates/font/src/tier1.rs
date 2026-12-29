//! **`Tier 1 Small`**-Decoder für den UEFI-Bootloader (`ferrum-boot`, `BOOTX64.EFI` & `BOOTIA32.EFI`).
//!
//! - **`0 B` Heap-Allokation**, **`0` `f32`/`f64`-Instruktionen** (reine `i32`/`i64`-Fixpunkt-Arithmetik `Q12.4`).
//! - Unterstützt `U4..U8`/`I8`, `KIND_EMPTY`, `KIND_STREAM`, `KIND_DERIVED` (`2/3 B`),
//!   `M, L, HV, Z, Q, A, CIRC`, alle 7 diedrischen Symmetrien (`SYM_VERT..SYM_OCTAGONAL_D4`) sowie
//!   Single-File-Weight- & Baseline-Anchored-Italic-Synthese.
//! - **Normatives $O(1)$ Progressive Filtering (`FGF_SPEC.md` §2.2):** Überspringt Section-2-TLVs
//!   und Glyphen mit `req_tier > 1` garantiert in $O(1)$, ohne ein einziges Payload-Bit zu lesen.

#![forbid(unsafe_code)]

use super::bitstream::{
    BitReader, MAX_DERIVE_DEPTH, MAX_OPCODES_PER_GLYPH, MAX_SEGMENTS_PER_GLYPH,
};
use super::header::{
    find_glyph_index, validate_directory_sorted, ExtChunkIter, FgfError, FgfHeader, GlyphDirEntry,
    OP_A, OP_CIRC, OP_HV, OP_L, OP_M, OP_Q, OP_Z,
};

/// Höchster von [`BootFgfDecoder`] unterstützter Conformance-Tier (`Tier 1 Small`).
pub const BOOT_DECODER_MAX_TIER: u8 = 1;

/// Ein aufgelöstes Liniensegment im Fixpunkt-Pixelraum (`1/16 px`, `Q12.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegQ4 {
    pub ax: i32,
    pub ay: i32,
    pub bx: i32,
    pub by: i32,
}

/// Ergebnis der Glyph-Auflösung im [`BootFgfDecoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootGlyphEval {
    /// Skaliertes Vorschubmaß in `1/16 px` (`Q12.4`).
    pub advance_q4: i32,
    /// Anzahl emittierter Liniensegmente.
    pub segment_count: usize,
    /// `true`, wenn wegen `req_tier > 1` in $O(1)$ auf `.notdef` / `default_advance` ausgewichen wurde.
    pub skipped_higher_tier: bool,
}

/// Viertelkreis-Sinus-Tabelle (`0..=64` entspricht `0..=pi/2`, skaliert auf `Q14` = `16384`).
const SIN_Q14: [i32; 65] = [
    0, 402, 804, 1206, 1608, 2009, 2410, 2811, 3212, 3612, 4011, 4410, 4808, 5205, 5602, 5998,
    6393, 6786, 7179, 7571, 7962, 8351, 8740, 9126, 9512, 9896, 10278, 10659, 11039, 11417, 11793,
    12167, 12539, 12910, 13279, 13645, 14010, 14372, 14732, 15090, 15446, 15799, 16151, 16499,
    16846, 17189, 17530, 17869, 18204, 18537, 18868, 19195, 19519, 19841, 20159, 20475, 20787,
    21096, 21403, 21705, 22005, 22301, 22594, 22884, 23170,
];

/// Fixpunkt-Sinus für Winkel `idx` (`256` = Vollkreis `2*pi`), Ergebnis in `Q14` (`-16384..=16384`).
#[inline]
fn sin_q14(idx: i32) -> i32 {
    let a = idx.rem_euclid(256) as usize;
    // Korrigierte Skalierung: SIN_Q14[64] == 23170 (~16384*sqrt(2)); exakt `sin(k*pi/128)*16384` berechnen.
    let q = a & 63;
    match a >> 6 {
        0 => sin_quarter_q14(q),
        1 => sin_quarter_q14(64 - q),
        2 => -sin_quarter_q14(q),
        _ => -sin_quarter_q14(64 - q),
    }
}

#[inline]
fn sin_quarter_q14(q: usize) -> i32 {
    if q == 0 {
        return 0;
    }
    if q == 64 {
        return 16384;
    }
    // Exakte Bhaskara-I-Approximation in reinem i64 (Fehler < 0.0016 über [0, pi/2]):
    // sin(x) ≈ 16*x*(pi - x) / (5*pi^2 - 4*x*(pi - x)), mit x = q, pi = 128
    let x = q as i64;
    let p = x * (128 - x);
    let num = 16 * p * 16384;
    let den = 5 * 128 * 128 - 4 * p;
    (num / den) as i32
}

/// Fixpunkt-Cosinus für Winkel `idx` (`256` = Vollkreis `2*pi`), Ergebnis in `Q14`.
#[inline]
fn cos_q14(idx: i32) -> i32 {
    sin_q14(idx + 64)
}

/// Ganzzahlige Quadratwurzel für `u64`.
#[inline]
fn isqrt_u64(mut n: u64) -> u64 {
    let mut res = 0u64;
    let mut bit = 1u64 << 62;
    while bit > n {
        bit >>= 2;
    }
    while bit != 0 {
        if n >= res + bit {
            n -= res + bit;
            res = (res >> 1) + bit;
        } else {
            res >>= 1;
        }
        bit >>= 2;
    }
    res
}

/// Fixpunkt-`atan2(y, x)` in `0..256` (`256` = `2*pi`), rein in `i64`.
fn atan2_256(y: i64, x: i64) -> i32 {
    if x == 0 && y == 0 {
        return 0;
    }
    let ax = x.abs();
    let ay = y.abs();
    // Oktant-Winkel in [0..=32] über `atan(t) ≈ t * (40.74 - 8.74 * t)` in Q12
    let oct = if ax >= ay {
        let t_q12 = (ay << 12) / ax.max(1);
        ((t_q12 * (4096 * 4074 / 100 - (t_q12 * 874 / 100))) >> 24) as i32
    } else {
        let t_q12 = (ax << 12) / ay.max(1);
        64 - ((t_q12 * (4096 * 4074 / 100 - (t_q12 * 874 / 100))) >> 24) as i32
    }
    .clamp(0, 64);

    let ang = match (x >= 0, y >= 0) {
        (true, true) => oct,
        (false, true) => 128 - oct,
        (false, false) => 128 + oct,
        (true, false) => 256 - oct,
    };
    ang.rem_euclid(256)
}

/// Zero-Copy **`Tier 1 Small`**-Decoder für `ferrum-boot` (`0 B` Heap, `0` `f32`).
#[derive(Clone, Copy, Debug)]
pub struct BootFgfDecoder<'a> {
    raw: &'a [u8],
    header: FgfHeader,
    skipped_ext_chunks: usize,
}

impl<'a> BootFgfDecoder<'a> {
    /// Parst eine `.fgf`-Datei für den `Tier 1 Small`-Bootloader.
    ///
    /// - Prüft zwingend Magic, Version `1.x`, IEEE-802.3-`CRC-32`, Verzeichnis-Sortierung und
    ///   `coord_fmt <= 3` (`U4..U8`/`I8`).
    /// - **Normatives $O(1)$ Progressive Filtering:** Dateien mit `max_file_tier > 1` werden
    ///   **nicht** abgelehnt (sofern `coord_fmt <= 3`); höhere Section-2-TLVs werden in $O(1)$
    ///   übersprungen.
    pub fn parse(raw: &'a [u8]) -> Result<Self, FgfError> {
        let header = FgfHeader::parse_and_verify(raw)?;
        if header.coord_fmt > 3 {
            return Err(FgfError::UnsupportedCoordFormat);
        }
        let dir_bytes = &raw[header.dir_offset()..header.subr_offset()];
        validate_directory_sorted(dir_bytes, header.glyph_count as usize)?;

        // Section 2 in O(1) scannen und höhere Tier-Chunks zählen (0 Allokationen).
        let ext_bytes = &raw[header.ext_offset()..header.dir_offset()];
        let mut iter = ExtChunkIter::new(ext_bytes, BOOT_DECODER_MAX_TIER);
        for _ in &mut iter {}
        let skipped_ext_chunks = iter.skipped_count();

        Ok(Self {
            raw,
            header,
            skipped_ext_chunks,
        })
    }

    /// Geparster 64-Byte-Header.
    #[inline]
    pub const fn header(&self) -> &FgfHeader {
        &self.header
    }

    /// Anzahl der in $O(1)$ übersprungenen Section-2-TLV-Chunks (`req_tier > 1`).
    #[inline]
    pub const fn skipped_ext_chunks(&self) -> usize {
        self.skipped_ext_chunks
    }

    #[inline]
    fn dir_bytes(&self) -> &'a [u8] {
        &self.raw[self.header.dir_offset()..self.header.subr_offset()]
    }

    #[inline]
    fn payload_bytes(&self) -> &'a [u8] {
        let off = self.header.payload_offset();
        &self.raw[off..off + self.header.payload_size as usize]
    }

    /// Sucht die GID eines Codepoints in $O(\log N)$.
    #[inline]
    pub fn find_gid(&self, codepoint: u32) -> Option<usize> {
        find_glyph_index(
            self.dir_bytes(),
            self.header.glyph_count as usize,
            codepoint,
        )
    }

    /// Liest den Directory-Eintrag an Index `gid`.
    #[inline]
    pub fn glyph_entry(&self, gid: usize) -> Option<GlyphDirEntry> {
        GlyphDirEntry::read_at(self.dir_bytes(), gid, self.header.align_shift)
    }

    /// Misst das Vorschubmaß eines Codepoints in `1/16 px` (`Q12.4`) bei Ziel-`cap_h_q4`.
    pub fn measure_char_q4(&self, ch: char, cap_h_q4: i32) -> i32 {
        let cap_h_design = (self.header.cap_height as i32).max(1);
        let Some(gid) = self.find_gid(ch as u32) else {
            return (self.header.default_advance as i64 * cap_h_q4 as i64 / cap_h_design as i64)
                as i32;
        };
        let Some(entry) = self.glyph_entry(gid) else {
            return (self.header.default_advance as i64 * cap_h_q4 as i64 / cap_h_design as i64)
                as i32;
        };
        if entry.req_tier > BOOT_DECODER_MAX_TIER {
            return (self.header.default_advance as i64 * cap_h_q4 as i64 / cap_h_design as i64)
                as i32;
        }
        let adv_design = self.read_glyph_advance_design(entry, 0);
        (adv_design as i64 * cap_h_q4 as i64 / cap_h_design as i64) as i32
    }

    /// Misst die Gesamtbreite einer UTF-8-Zeichenkette in Pixeln (`cap_h_px` Höhe, `tracking_units`
    /// in `1/14 cap_h`-Einheiten analog `font::measure_text_px`).
    pub fn measure_text_px(&self, text: &str, cap_h_px: i32, tracking_units: i32) -> i32 {
        if text.is_empty() || cap_h_px <= 0 {
            return 0;
        }
        let cap_h_q4 = cap_h_px * 16;
        let track_q4 = (tracking_units * cap_h_q4) / 14;
        let mut total_q4 = 0i32;
        for (i, ch) in text.chars().enumerate() {
            if i > 0 {
                total_q4 += track_q4;
            }
            total_q4 += self.measure_char_q4(ch, cap_h_q4);
        }
        (total_q4 + 8) >> 4
    }

    fn read_glyph_advance_design(&self, entry: GlyphDirEntry, depth: u8) -> i32 {
        if depth > MAX_DERIVE_DEPTH {
            return self.header.default_advance as i32;
        }
        match entry.kind {
            0 => self.header.default_advance as i32,
            1 => {
                if !entry.has_custom_advance {
                    return self.header.default_advance as i32;
                }
                let nbytes = ((entry.bit_or_byte_len as usize) + 7) >> 3;
                let payload = self.payload_bytes();
                if entry.payload_off + nbytes > payload.len() {
                    return self.header.default_advance as i32;
                }
                if let Ok(mut br) = BitReader::new(
                    &payload[entry.payload_off..entry.payload_off + nbytes],
                    entry.bit_or_byte_len as usize,
                ) {
                    if let Ok(v) = br.read_u(self.header.coord_bits()) {
                        return v as i32;
                    }
                }
                self.header.default_advance as i32
            }
            2 => {
                let payload = self.payload_bytes();
                let blen = entry.bit_or_byte_len as usize;
                if blen < 2 || entry.payload_off + blen > payload.len() {
                    return self.header.default_advance as i32;
                }
                let rec = &payload[entry.payload_off..entry.payload_off + blen];
                let ctl = rec[0];
                let preset = ctl & 0x0F;
                let wide_t = ((ctl >> 4) & 1) != 0;
                let base_gid = if wide_t && blen >= 3 {
                    u16::from_le_bytes([rec[1], rec[2]]) as usize
                } else {
                    rec[1] as usize
                };
                let base_adv = self
                    .glyph_entry(base_gid)
                    .map(|e| self.read_glyph_advance_design(e, depth + 1))
                    .unwrap_or(self.header.default_advance as i32);
                let sx_q6: i32 = match preset {
                    0x1 => 48 + (self.header.optical_and_lower & 0x0F) as i32,
                    0x2 => self.header.super_scale_uq2_6 as i32,
                    0x3 => self.header.sub_scale_uq2_6 as i32,
                    _ => 64,
                };
                (base_adv * sx_q6) >> 6
            }
            _ => self.header.default_advance as i32,
        }
    }

    /// Wertet eine Glyphe (`codepoint`) in reiner Fixpunkt-Arithmetik (`Q12.4`) aus und emittiert
    /// jedes Liniensegment direkt an `emit`.
    ///
    /// - `cap_h_q4`: gewünschte Versalhöhe in `1/16 px` (`cap_h_px * 16`).
    /// - `italic_slant_q7`: optionaler Italic-Shear (`0` = aufrecht, `None` = Header-Default bei `italic=true`).
    /// - Bei `entry.req_tier > 1` wird in **$O(1)$** auf `.notdef` (GID `0`, falls `req_tier <= 1`)
    ///   bzw. `default_advance` ausgewichen, ohne Payload-Bits zu lesen.
    pub fn eval_codepoint_q4<F: FnMut(SegQ4)>(
        &self,
        codepoint: u32,
        cap_h_q4: i32,
        italic: bool,
        mut emit: F,
    ) -> Result<BootGlyphEval, FgfError> {
        let cap_h_design = (self.header.cap_height as i32).max(1);
        let Some(gid) = self.find_gid(codepoint) else {
            return self.eval_notdef_fallback(cap_h_q4, italic, false, &mut emit);
        };
        let Some(entry) = self.glyph_entry(gid) else {
            return self.eval_notdef_fallback(cap_h_q4, italic, false, &mut emit);
        };
        // Normatives O(1) Progressive Filtering (`FGF_SPEC.md` §2.2)
        if entry.req_tier > BOOT_DECODER_MAX_TIER {
            return self.eval_notdef_fallback(cap_h_q4, italic, true, &mut emit);
        }

        let slant_q7 = if italic && self.header.synth_styles {
            self.header.italic_slope_q1_7 as i32
        } else {
            0
        };
        let mut seg_count = 0usize;
        let adv_design = self.eval_entry_q6(
            entry,
            0,
            64,
            64,
            0,
            0,
            cap_h_q4,
            cap_h_design,
            slant_q7,
            &mut seg_count,
            &mut emit,
        )?;
        let advance_q4 = (adv_design as i64 * cap_h_q4 as i64 / cap_h_design as i64) as i32;
        Ok(BootGlyphEval {
            advance_q4,
            segment_count: seg_count,
            skipped_higher_tier: false,
        })
    }

    fn eval_notdef_fallback<F: FnMut(SegQ4)>(
        &self,
        cap_h_q4: i32,
        italic: bool,
        skipped_higher_tier: bool,
        emit: &mut F,
    ) -> Result<BootGlyphEval, FgfError> {
        let cap_h_design = (self.header.cap_height as i32).max(1);
        if let Some(notdef) = self.glyph_entry(0) {
            if notdef.codepoint == 0 && notdef.req_tier <= BOOT_DECODER_MAX_TIER {
                let slant_q7 = if italic && self.header.synth_styles {
                    self.header.italic_slope_q1_7 as i32
                } else {
                    0
                };
                let mut seg_count = 0usize;
                let adv_design = self.eval_entry_q6(
                    notdef,
                    0,
                    64,
                    64,
                    0,
                    0,
                    cap_h_q4,
                    cap_h_design,
                    slant_q7,
                    &mut seg_count,
                    emit,
                )?;
                let advance_q4 = (adv_design as i64 * cap_h_q4 as i64 / cap_h_design as i64) as i32;
                return Ok(BootGlyphEval {
                    advance_q4,
                    segment_count: seg_count,
                    skipped_higher_tier,
                });
            }
        }
        let advance_q4 =
            (self.header.default_advance as i64 * cap_h_q4 as i64 / cap_h_design as i64) as i32;
        Ok(BootGlyphEval {
            advance_q4,
            segment_count: 0,
            skipped_higher_tier,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_entry_q6<F: FnMut(SegQ4)>(
        &self,
        entry: GlyphDirEntry,
        derive_depth: u8,
        sx_q6: i32,
        sy_q6: i32,
        dx_q6: i32,
        dy_q6: i32,
        cap_h_q4: i32,
        cap_h_design: i32,
        slant_q7: i32,
        seg_count: &mut usize,
        emit: &mut F,
    ) -> Result<i32, FgfError> {
        if derive_depth > MAX_DERIVE_DEPTH {
            return Err(FgfError::DeriveCycle);
        }
        if entry.req_tier > BOOT_DECODER_MAX_TIER {
            return Ok(self.header.default_advance as i32);
        }
        match entry.kind {
            0 => Ok(self.header.default_advance as i32),
            2 => {
                // KIND_DERIVED (2 oder 3 Bytes)
                let payload = self.payload_bytes();
                let blen = entry.bit_or_byte_len as usize;
                if blen < 2 || entry.payload_off + blen > payload.len() {
                    return Err(FgfError::TruncatedStream);
                }
                let rec = &payload[entry.payload_off..entry.payload_off + blen];
                let ctl = rec[0];
                let preset = ctl & 0x0F;
                let wide_t = ((ctl >> 4) & 1) != 0;
                let base_gid = if wide_t {
                    if blen < 3 {
                        return Err(FgfError::TruncatedStream);
                    }
                    u16::from_le_bytes([rec[1], rec[2]]) as usize
                } else {
                    rec[1] as usize
                };
                let base_entry = self
                    .glyph_entry(base_gid)
                    .ok_or(FgfError::InvalidReference)?;
                let ch = self.header.cap_height as i32;
                let xh = self.header.x_height as i32;
                let (nsx, nsy, ndx, ndy) = match preset {
                    0x1 => {
                        let lsx = 48 + (self.header.optical_and_lower & 0x0F) as i32;
                        let lsy = ((xh * 64) / ch.max(1)).max(1);
                        let dy = if self.header.y_axis_down {
                            (ch - xh) * 64
                        } else {
                            0
                        };
                        (lsx, lsy, 0, dy)
                    }
                    0x2 => {
                        let s = self.header.super_scale_uq2_6 as i32;
                        let rise = (self.header.super_rise_i8 as i32 * ch) / 100;
                        let dy = if self.header.y_axis_down {
                            ch * (64 - s) - rise * 64
                        } else {
                            rise * 64
                        };
                        (s, s, 0, dy)
                    }
                    0x3 => {
                        let s = self.header.sub_scale_uq2_6 as i32;
                        let drop = (self.header.sub_drop_i8 as i32 * ch) / 100;
                        let dy = if self.header.y_axis_down {
                            ch * (64 - s) - drop * 64
                        } else {
                            drop * 64
                        };
                        (s, s, 0, dy)
                    }
                    0x6 => {
                        let base_adv = self.read_glyph_advance_design(base_entry, derive_depth + 1);
                        (-64, 64, base_adv * 64, 0)
                    }
                    _ => (64, 64, 0, 0),
                };
                let csx = (sx_q6 * nsx) >> 6;
                let csy = (sy_q6 * nsy) >> 6;
                let cdx = dx_q6 + ((sx_q6 * ndx) >> 6);
                let cdy = dy_q6 + ((sy_q6 * ndy) >> 6);
                let base_adv = self.eval_entry_q6(
                    base_entry,
                    derive_depth + 1,
                    csx,
                    csy,
                    cdx,
                    cdy,
                    cap_h_q4,
                    cap_h_design,
                    slant_q7,
                    seg_count,
                    emit,
                )?;
                Ok((base_adv * nsx.abs()) >> 6)
            }
            1 => {
                // KIND_STREAM
                let blen = entry.bit_or_byte_len as usize;
                let nbytes = (blen + 7) >> 3;
                let payload = self.payload_bytes();
                if entry.payload_off + nbytes > payload.len() {
                    return Err(FgfError::TruncatedStream);
                }
                let mut br = BitReader::new(
                    &payload[entry.payload_off..entry.payload_off + nbytes],
                    blen,
                )?;
                let wc = self.header.coord_bits();
                let adv = if entry.has_custom_advance {
                    br.read_u(wc)? as i32
                } else {
                    self.header.default_advance as i32
                };
                let lsb = if entry.has_lsb { br.read_i(wc)? } else { 0 };
                let mut ax_q1 = 0i32;
                let mut ay_q1 = 0i32;
                if entry.sym_mode == 1 || entry.sym_mode == 2 {
                    let v = if self.header.coord_signed() {
                        br.read_i(wc + 1)?
                    } else {
                        br.read_u(wc + 1)? as i32
                    };
                    if entry.sym_mode == 1 {
                        ax_q1 = v;
                    } else {
                        ay_q1 = v;
                    }
                } else if entry.sym_mode >= 3 {
                    ax_q1 = if self.header.coord_signed() {
                        br.read_i(wc + 1)?
                    } else {
                        br.read_u(wc + 1)? as i32
                    };
                    ay_q1 = if self.header.coord_signed() {
                        br.read_i(wc + 1)?
                    } else {
                        br.read_u(wc + 1)? as i32
                    };
                }

                let y_down = self.header.y_axis_down;
                let xh_q4 =
                    (self.header.x_height as i64 * cap_h_q4 as i64 / cap_h_design as i64) as i32;

                // Transformation Design-Q6 -> Screen-Q4 (inkl. Y-Down & Baseline-Anchored Italic Shear)
                let map_pt = |px_q6: i32, py_q6: i32| -> (i32, i32) {
                    let gx = (((px_q6 + (lsb << 6)) as i64 * sx_q6 as i64) >> 6) as i32 + dx_q6;
                    let gy = ((py_q6 as i64 * sy_q6 as i64) >> 6) as i32 + dy_q6;
                    let mut x_q4 =
                        (gx as i64 * cap_h_q4 as i64 / (cap_h_design as i64 * 64)) as i32;
                    let y_raw_q4 =
                        (gy as i64 * cap_h_q4 as i64 / (cap_h_design as i64 * 64)) as i32;
                    let y_q4 = if y_down {
                        y_raw_q4
                    } else {
                        cap_h_q4 - y_raw_q4
                    };
                    if slant_q7 != 0 {
                        let h_q4 = cap_h_q4 - y_q4;
                        x_q4 += ((h_q4 - (xh_q4 >> 1)) * slant_q7) >> 7;
                    }
                    (x_q4, y_q4)
                };

                // Emittiert ein Segment in Design-Q6 unter Berücksichtigung aller 7 diedrischen Symmetrien.
                let ax_q6 = ax_q1 << 5;
                let ay_q6 = ay_q1 << 5;
                let sym_mode = entry.sym_mode;
                let mut emit_sym_seg =
                    |x0: i32, y0: i32, x1: i32, y1: i32| -> Result<(), FgfError> {
                        let mut push =
                            |p0x: i32, p0y: i32, p1x: i32, p1y: i32| -> Result<(), FgfError> {
                                if *seg_count >= MAX_SEGMENTS_PER_GLYPH {
                                    return Err(FgfError::ResourceLimitExceeded);
                                }
                                let (ax, ay) = map_pt(p0x, p0y);
                                let (bx, by) = map_pt(p1x, p1y);
                                emit(SegQ4 { ax, ay, bx, by });
                                *seg_count += 1;
                                Ok(())
                            };
                        push(x0, y0, x1, y1)?;
                        match sym_mode {
                            0 => {}
                            1 => {
                                // SYM_VERT: x -> 2*ax - x
                                push(2 * ax_q6 - x0, y0, 2 * ax_q6 - x1, y1)?;
                            }
                            2 => {
                                // SYM_HORIZ: y -> 2*ay - y
                                push(x0, 2 * ay_q6 - y0, x1, 2 * ay_q6 - y1)?;
                            }
                            3 => {
                                // SYM_DIAG_MAIN
                                push(
                                    ax_q6 + (y0 - ay_q6),
                                    ay_q6 + (x0 - ax_q6),
                                    ax_q6 + (y1 - ay_q6),
                                    ay_q6 + (x1 - ax_q6),
                                )?;
                            }
                            4 => {
                                // SYM_DIAG_ANTI
                                push(
                                    ax_q6 - (y0 - ay_q6),
                                    ay_q6 - (x0 - ax_q6),
                                    ax_q6 - (y1 - ay_q6),
                                    ay_q6 - (x1 - ax_q6),
                                )?;
                            }
                            5 => {
                                // SYM_POINT_C2
                                push(
                                    2 * ax_q6 - x0,
                                    2 * ay_q6 - y0,
                                    2 * ax_q6 - x1,
                                    2 * ay_q6 - y1,
                                )?;
                            }
                            6 => {
                                // SYM_BIAXIAL_D2
                                push(2 * ax_q6 - x0, y0, 2 * ax_q6 - x1, y1)?;
                                push(x0, 2 * ay_q6 - y0, x1, 2 * ay_q6 - y1)?;
                                push(
                                    2 * ax_q6 - x0,
                                    2 * ay_q6 - y0,
                                    2 * ax_q6 - x1,
                                    2 * ay_q6 - y1,
                                )?;
                            }
                            7 => {
                                // SYM_OCTAGONAL_D4 (8-fach)
                                let d0x = x0 - ax_q6;
                                let d0y = y0 - ay_q6;
                                let d1x = x1 - ax_q6;
                                let d1y = y1 - ay_q6;
                                let copies = [
                                    (-d0x, d0y, -d1x, d1y),
                                    (d0x, -d0y, d1x, -d1y),
                                    (-d0x, -d0y, -d1x, -d1y),
                                    (d0y, d0x, d1y, d1x),
                                    (-d0y, d0x, -d1y, d1x),
                                    (d0y, -d0x, d1y, -d1x),
                                    (-d0y, -d0x, -d1y, -d1x),
                                ];
                                for &(a0, b0, a1, b1) in &copies {
                                    push(ax_q6 + a0, ay_q6 + b0, ax_q6 + a1, ay_q6 + b1)?;
                                }
                            }
                            _ => {}
                        }
                        Ok(())
                    };

                let mut cx = 0i32;
                let mut cy = 0i32;
                let mut sx0 = 0i32;
                let mut sy0 = 0i32;
                let mut has_open = false;
                let mut opcodes = 0usize;

                while br.remaining() >= self.header.w_op as usize && self.header.w_op > 0 {
                    opcodes += 1;
                    if opcodes > MAX_OPCODES_PER_GLYPH {
                        return Err(FgfError::ResourceLimitExceeded);
                    }
                    let local = br.read_u(self.header.w_op)? as usize;
                    if local >= self.header.op_count as usize {
                        return Err(FgfError::InvalidOpcode);
                    }
                    let op = self.header.op_lut[local];
                    match op {
                        OP_M => {
                            let rx = br.read_coord(self.header.coord_fmt)? << 6;
                            let ry = br.read_coord(self.header.coord_fmt)? << 6;
                            cx = if self.header.delta_mode && has_open {
                                cx + rx
                            } else {
                                rx
                            };
                            cy = if self.header.delta_mode && has_open {
                                cy + ry
                            } else {
                                ry
                            };
                            sx0 = cx;
                            sy0 = cy;
                            has_open = true;
                        }
                        OP_L => {
                            let rx = br.read_coord(self.header.coord_fmt)? << 6;
                            let ry = br.read_coord(self.header.coord_fmt)? << 6;
                            let nx = if self.header.delta_mode { cx + rx } else { rx };
                            let ny = if self.header.delta_mode { cy + ry } else { ry };
                            emit_sym_seg(cx, cy, nx, ny)?;
                            cx = nx;
                            cy = ny;
                        }
                        OP_HV => {
                            let is_v = br.read_u(1)? != 0;
                            let v = br.read_coord(self.header.coord_fmt)? << 6;
                            let (nx, ny) = if is_v {
                                (cx, if self.header.delta_mode { cy + v } else { v })
                            } else {
                                (if self.header.delta_mode { cx + v } else { v }, cy)
                            };
                            emit_sym_seg(cx, cy, nx, ny)?;
                            cx = nx;
                            cy = ny;
                        }
                        OP_Z => {
                            if has_open && (cx != sx0 || cy != sy0) {
                                emit_sym_seg(cx, cy, sx0, sy0)?;
                            }
                            cx = sx0;
                            cy = sy0;
                        }
                        OP_Q => {
                            let qcx = br.read_coord(self.header.coord_fmt)? << 6;
                            let qcy = br.read_coord(self.header.coord_fmt)? << 6;
                            let ex = br.read_coord(self.header.coord_fmt)? << 6;
                            let ey = br.read_coord(self.header.coord_fmt)? << 6;
                            let (pcx, pcy, p1x, p1y) = if self.header.delta_mode {
                                (cx + qcx, cy + qcy, cx + ex, cy + ey)
                            } else {
                                (qcx, qcy, ex, ey)
                            };
                            const Q_STEPS: i64 = 6;
                            let mut px = cx;
                            let mut py = cy;
                            for s in 1..=Q_STEPS {
                                let t = s;
                                let mt = Q_STEPS - s;
                                let w0 = mt * mt;
                                let w1 = 2 * mt * t;
                                let w2 = t * t;
                                let den = Q_STEPS * Q_STEPS;
                                let nx = ((w0 * cx as i64 + w1 * pcx as i64 + w2 * p1x as i64)
                                    / den) as i32;
                                let ny = ((w0 * cy as i64 + w1 * pcy as i64 + w2 * p1y as i64)
                                    / den) as i32;
                                emit_sym_seg(px, py, nx, ny)?;
                                px = nx;
                                py = ny;
                            }
                            cx = p1x;
                            cy = p1y;
                        }
                        OP_A => {
                            let rx = br.read_coord(self.header.coord_fmt)? << 6;
                            let ry = br.read_coord(self.header.coord_fmt)? << 6;
                            let sweep_i8 = br.read_i(8)?;
                            let nx = if self.header.delta_mode { cx + rx } else { rx };
                            let ny = if self.header.delta_mode { cy + ry } else { ry };
                            let dx = (nx - cx) as i64;
                            let dy = (ny - cy) as i64;
                            let chord_sq = (dx * dx + dy * dy) as u64;
                            if sweep_i8 == 0 || chord_sq < 4 {
                                emit_sym_seg(cx, cy, nx, ny)?;
                            } else {
                                let chord = isqrt_u64(chord_sq).max(1) as i64;
                                // sweep_i8 in Einheiten von pi/64 -> in 256-Grad-Skala: dtheta_256 = sweep_i8 * 2
                                let dtheta_256 = sweep_i8 * 2;
                                let half_256 = dtheta_256 / 2;
                                let sin_h = sin_q14(half_256) as i64;
                                let cos_h = cos_q14(half_256) as i64;
                                if sin_h.abs() < 16 {
                                    emit_sym_seg(cx, cy, nx, ny)?;
                                } else {
                                    let r = (chord * 16384 / (2 * sin_h.abs())).max(1);
                                    let off = (chord * cos_h) / (2 * sin_h);
                                    let mid_x = (cx as i64 + nx as i64) / 2;
                                    let mid_y = (cy as i64 + ny as i64) / 2;
                                    let ctrx = mid_x + (off * (-dy)) / chord;
                                    let ctry = mid_y + (off * dx) / chord;
                                    let th0 = atan2_256(cy as i64 - ctry, cx as i64 - ctrx);
                                    const ARC_STEPS: i32 = 8;
                                    let mut px = cx;
                                    let mut py = cy;
                                    for s in 1..=ARC_STEPS {
                                        let (qx, qy) = if s == ARC_STEPS {
                                            (nx, ny)
                                        } else {
                                            let th = th0 + (dtheta_256 * s) / ARC_STEPS;
                                            (
                                                (ctrx + (r * cos_q14(th) as i64) / 16384) as i32,
                                                (ctry + (r * sin_q14(th) as i64) / 16384) as i32,
                                            )
                                        };
                                        emit_sym_seg(px, py, qx, qy)?;
                                        px = qx;
                                        py = qy;
                                    }
                                }
                            }
                            cx = nx;
                            cy = ny;
                        }
                        OP_CIRC => {
                            let ccx = br.read_coord(self.header.coord_fmt)? << 6;
                            let ccy = br.read_coord(self.header.coord_fmt)? << 6;
                            let rad = (br.read_coord(self.header.coord_fmt)? << 6).abs();
                            let _ccw = br.read_u(1)?;
                            const CIRC_STEPS: i32 = 12;
                            let mut px = ccx + rad;
                            let mut py = ccy;
                            for s in 1..=CIRC_STEPS {
                                let th = (256 * s) / CIRC_STEPS;
                                let nx = ccx + ((rad as i64 * cos_q14(th) as i64) >> 14) as i32;
                                let ny = ccy + ((rad as i64 * sin_q14(th) as i64) >> 14) as i32;
                                emit_sym_seg(px, py, nx, ny)?;
                                px = nx;
                                py = ny;
                            }
                        }
                        _ => return Err(FgfError::InvalidOpcode),
                    }
                }
                Ok(adv)
            }
            _ => Err(FgfError::InvalidOpcode),
        }
    }
}

/// Dummy-Referenz, damit `SIN_Q14` nicht als ungenutzt gilt (Reserve-Tabelle).
#[inline]
#[allow(dead_code)]
pub const fn _sin_table_len() -> usize {
    SIN_Q14.len()
}
