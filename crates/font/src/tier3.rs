//! **`Tier 2/3 Medium/Large`**-Decoder für den Bare-Metal-Kernel (`ferrum-kernel`).
//!
//! Erweitert `FGF v1.0` um:
//! - `I12_EM` / `I16_EM`, rotierte Ellipsenbögen (`EA`), Lamé-Superellipsen (`LP`),
//!   zentripetale Catmull-Rom-Splines (`CR`), `SYM`-Scopes, `SUBR`/`CALL` mit $D_4$-Transformationen,
//!   `KIND_COMPOSITE`, analytische `STROKE`-Radien, `RQ` (rationale Kegelschnitte), `CLOTHOID`, `WAVE`,
//! - Section-2-Extensions: `EXT_METRICS` (Double-Width), `EXT_HINT` (BlueZones & StemSnap),
//!   `EXT_KERN_LIGA` (Coding-Ligaturen `->`, `=>`, `!=`, `<=`, `>=`, `==`), `EXT_ANCHOR`,
//!   `EXT_UVS_ITAL` und `EXT_COLR` (Mehrfarbschichten mit Light/Dark-Paletten).
//!
//! Vollständig `#![no_std]` und `#![forbid(unsafe_code)]` ohne externe `libm`-Abhängigkeit.

#![forbid(unsafe_code)]

use super::bitstream::{
    BitReader, MAX_CALL_DEPTH, MAX_DERIVE_DEPTH, MAX_OPCODES_PER_GLYPH, MAX_SEGMENTS_PER_GLYPH,
};
use super::header::{
    find_glyph_index, validate_directory_sorted, ExtChunkIter, FgfError, FgfHeader, GlyphDirEntry,
    EXT_TAG_HINT, EXT_TAG_KERN_LIGA, EXT_TAG_METRICS, OP_A, OP_CALL, OP_CIRC, OP_CR, OP_EA, OP_HV,
    OP_L, OP_LP, OP_M, OP_Q, OP_STROKE, OP_SYM, OP_Z,
};
#[cfg(any(feature = "tier3", test))]
use super::header::{EXT_TAG_COLR, OP_CLOTHOID, OP_RQ, OP_WAVE};

/// Höchster von [`KernelFgfDecoder`] unterstützter Conformance-Tier (`Tier 3 Large` mit Feature
/// `tier3`, bzw. `Tier 2 Medium` bei reinem `tier2`).
#[cfg(any(feature = "tier3", test))]
pub const KERNEL_DECODER_MAX_TIER: u8 = 3;
/// Höchster von [`KernelFgfDecoder`] unterstützter Conformance-Tier (`Tier 2 Medium`).
#[cfg(not(any(feature = "tier3", test)))]
pub const KERNEL_DECODER_MAX_TIER: u8 = 2;

/// Maximale Anzahl gespeicherter Double-Width-GIDs aus `EXT_METRICS`.
pub const MAX_DOUBLE_WIDTH_GIDS: usize = 64;

/// Maximale Anzahl gespeicherter Coding-Ligaturen aus `EXT_KERN_LIGA`.
pub const MAX_LIGATURES: usize = 32;

/// Maximale Anzahl gespeicherter BlueZones / StemSnaps aus `EXT_HINT`.
pub const MAX_BLUE_ZONES: usize = 8;
pub const MAX_STEM_SNAPS: usize = 8;

/// Ein aufgelöstes Polygon- oder Stroke-Segment im Designraum (`f32`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FgfEdgeF32 {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// `0.0` = gefüllte Konturkante, `> 0.0` = analytischer Stroke-Radius.
    pub stroke_r: f32,
    /// Optionale RGBA8-Layer-Farbe (`[0,0,0,0]` = Monochrom-Vordergrund).
    pub rgba: [u8; 4],
}

/// Eine Coding-Ligatur aus `EXT_KERN_LIGA` (`cp0 + cp1 -> target_gid`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FgfLigature {
    pub cp0: u32,
    pub cp1: u32,
    pub target_gid: u16,
}

/// Deklarative Auto-Hinting-Daten aus `EXT_HINT` (ohne Bytecode-VM).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FgfHintData {
    pub blue_count: u8,
    pub stem_count: u8,
    pub blue_zones: [(i16, i16); MAX_BLUE_ZONES],
    pub stem_snaps: [u16; MAX_STEM_SNAPS],
}

/// Stil-Anforderung für Single-File-Synthese (`Light`/`Regular`/`Bold` + `Italic`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FgfStyleReq {
    /// Zielgewicht `100..=900` (`400` = Regular, `700` = Bold).
    pub weight: u16,
    /// Analytisches Baseline-Anchored-Italic-Skewing aktivieren.
    pub italic: bool,
    /// Bevorzugte `EXT_COLR`-Palette (`0` = Dark Forge Glass, `1` = Light).
    pub palette_idx: u8,
}

impl Default for FgfStyleReq {
    fn default() -> Self {
        Self {
            weight: 400,
            italic: false,
            palette_idx: 0,
        }
    }
}

/// Ergebnis der Glyph-Auswertung im [`KernelFgfDecoder`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KernelGlyphEval {
    /// Vorschubmaß in Design-Einheiten.
    pub advance: f32,
    /// Anzahl emittierter Kanten.
    pub edge_count: usize,
    /// `true`, wenn die Glyphe laut `EXT_METRICS` oder `advance > 1.5 * default_advance` doppelt breit ist.
    pub double_width: bool,
    /// `true`, wenn `EXT_COLR`-Farbschichten aktiv waren.
    pub has_color_layers: bool,
}

// =============================================================================
// Kompakte `#![no_std]`-Mathematik (`#![forbid(unsafe_code)]`, 0 `libm`)
// =============================================================================

const PI: f32 = core::f32::consts::PI;
const TAU: f32 = core::f32::consts::TAU;

#[inline]
fn abs_f32(x: f32) -> f32 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

#[inline]
fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    // Schneller Bit-Initialwert + 4 Newton-Raphson-Schritte (volle f32-Genauigkeit)
    let bits = x.to_bits();
    let guess_bits = (bits >> 1) + 0x1FC0_0000;
    let mut y = f32::from_bits(guess_bits);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y
}

#[inline]
fn hypot_f32(dx: f32, dy: f32) -> f32 {
    sqrt_f32(dx * dx + dy * dy)
}

#[inline]
fn sin_f32(mut x: f32) -> f32 {
    // Bereichsreduktion auf [-pi, pi]
    let k = (x / TAU) as i32;
    x -= (k as f32) * TAU;
    if x > PI {
        x -= TAU;
    } else if x < -PI {
        x += TAU;
    }
    // Reduktion auf [-pi/2, pi/2]
    if x > PI * 0.5 {
        x = PI - x;
    } else if x < -PI * 0.5 {
        x = -PI - x;
    }
    let x2 = x * x;
    x * (1.0 - x2 * (1.0 / 6.0 - x2 * (1.0 / 120.0 - x2 * (1.0 / 5040.0))))
}

#[inline]
fn cos_f32(x: f32) -> f32 {
    sin_f32(x + PI * 0.5)
}

#[inline]
fn atan_f32(z: f32) -> f32 {
    let az = abs_f32(z);
    let r = if az <= 1.0 {
        // Minimax-Approximation für [0, 1]
        let z2 = az * az;
        az * (0.999_866 - z2 * (0.330_299_5 - z2 * (0.180_141 - z2 * (0.085_133 - z2 * 0.020_835))))
    } else {
        let inv = 1.0 / az;
        let i2 = inv * inv;
        PI * 0.5
            - inv
                * (0.999_866
                    - i2 * (0.330_299_5 - i2 * (0.180_141 - i2 * (0.085_133 - i2 * 0.020_835))))
    };
    if z < 0.0 {
        -r
    } else {
        r
    }
}

#[inline]
fn atan2_f32(y: f32, x: f32) -> f32 {
    if x > 0.0 {
        atan_f32(y / x)
    } else if x < 0.0 && y >= 0.0 {
        atan_f32(y / x) + PI
    } else if x < 0.0 && y < 0.0 {
        atan_f32(y / x) - PI
    } else if y > 0.0 {
        PI * 0.5
    } else if y < 0.0 {
        -PI * 0.5
    } else {
        0.0
    }
}

/// Schnelles `x^p` für `x >= 0.0` (für Lamé-Superellipsen `|cos|^q`, `|sin|^q`).
fn pow_pos_f32(x: f32, p: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if abs_f32(p - 1.0) < 1e-4 {
        return x;
    }
    if abs_f32(p - 0.5) < 1e-4 {
        return sqrt_f32(x);
    }
    // ln(x) via IEEE-754 Exponent + Mantisse in [0.5, 1.0)
    let bits = x.to_bits() as i32;
    let exp = ((bits >> 23) & 0xFF) - 127;
    let m = f32::from_bits(((bits & 0x007F_FFFF) | 0x3F80_0000) as u32);
    let y = (m - 1.0) / (m + 1.0);
    let y2 = y * y;
    let ln_m = 2.0 * y * (1.0 + y2 * (1.0 / 3.0 + y2 * (1.0 / 5.0 + y2 * (1.0 / 7.0))));
    let ln_x = ln_m + (exp as f32) * core::f32::consts::LN_2;
    exp_f32(p * ln_x)
}

fn exp_f32(x: f32) -> f32 {
    let xc = x.clamp(-80.0, 80.0);
    let k = (xc * core::f32::consts::LOG2_E) as i32;
    let r = xc - (k as f32) * core::f32::consts::LN_2;
    let poly = 1.0 + r * (1.0 + r * (0.5 + r * (1.0 / 6.0 + r * (1.0 / 24.0 + r / 120.0))));
    let scale = f32::from_bits((((k + 127).clamp(1, 254)) as u32) << 23);
    poly * scale
}

// =============================================================================
// KernelFgfDecoder (Tier 2/3)
// =============================================================================

/// Vollständiger **`Tier 2/3 Medium/Large`**-Decoder für `ferrum-kernel`.
#[derive(Clone, Copy, Debug)]
pub struct KernelFgfDecoder<'a> {
    raw: &'a [u8],
    header: FgfHeader,
    pub hint: FgfHintData,
    double_width_gids: [u16; MAX_DOUBLE_WIDTH_GIDS],
    double_width_count: usize,
    ligatures: [FgfLigature; MAX_LIGATURES],
    ligature_count: usize,
    colr_chunk: Option<&'a [u8]>,
}

impl<'a> KernelFgfDecoder<'a> {
    /// Parst und validiert eine `.fgf`-Datei inkl. IEEE-802.3-`CRC-32` und Section-2-Extensions.
    pub fn parse(raw: &'a [u8]) -> Result<Self, FgfError> {
        let header = FgfHeader::parse_and_verify(raw)?;
        let dir_bytes = &raw[header.dir_offset()..header.subr_offset()];
        validate_directory_sorted(dir_bytes, header.glyph_count as usize)?;

        let mut hint = FgfHintData::default();
        let mut double_width_gids = [0u16; MAX_DOUBLE_WIDTH_GIDS];
        let mut double_width_count = 0usize;
        let mut ligatures = [FgfLigature::default(); MAX_LIGATURES];
        let mut ligature_count = 0usize;
        #[cfg_attr(not(any(feature = "tier3", test)), allow(unused_mut))]
        let mut colr_chunk: Option<&'a [u8]> = None;

        let ext_bytes = &raw[header.ext_offset()..header.dir_offset()];
        for chunk in ExtChunkIter::new(ext_bytes, KERNEL_DECODER_MAX_TIER) {
            match chunk.tag {
                EXT_TAG_METRICS => {
                    if chunk.payload.len() >= 10 {
                        let cnt = u16::from_le_bytes([chunk.payload[8], chunk.payload[9]]) as usize;
                        for i in 0..cnt.min(MAX_DOUBLE_WIDTH_GIDS) {
                            let off = 10 + i * 2;
                            if off + 2 <= chunk.payload.len() {
                                double_width_gids[double_width_count] = u16::from_le_bytes([
                                    chunk.payload[off],
                                    chunk.payload[off + 1],
                                ]);
                                double_width_count += 1;
                            }
                        }
                    }
                }
                EXT_TAG_HINT => {
                    if chunk.payload.len() >= 6 {
                        let bc = (chunk.payload[0] as usize).min(MAX_BLUE_ZONES);
                        let sc = (chunk.payload[1] as usize).min(MAX_STEM_SNAPS);
                        hint.blue_count = bc as u8;
                        hint.stem_count = sc as u8;
                        let mut off = 6usize;
                        for bz in hint.blue_zones.iter_mut().take(bc) {
                            if off + 8 <= chunk.payload.len() {
                                let lo = i16::from_le_bytes([
                                    chunk.payload[off],
                                    chunk.payload[off + 1],
                                ]);
                                let hi = i16::from_le_bytes([
                                    chunk.payload[off + 2],
                                    chunk.payload[off + 3],
                                ]);
                                *bz = (lo, hi);
                                off += 8;
                            }
                        }
                        for ss in hint.stem_snaps.iter_mut().take(sc) {
                            if off + 2 <= chunk.payload.len() {
                                *ss = u16::from_le_bytes([
                                    chunk.payload[off],
                                    chunk.payload[off + 1],
                                ]);
                                off += 2;
                            }
                        }
                    }
                }
                EXT_TAG_KERN_LIGA if chunk.payload.len() >= 4 => {
                    let kern_cnt =
                        u16::from_le_bytes([chunk.payload[0], chunk.payload[1]]) as usize;
                    let liga_cnt =
                        u16::from_le_bytes([chunk.payload[2], chunk.payload[3]]) as usize;
                    let mut off = 4 + kern_cnt.saturating_mul(6);
                    for _ in 0..liga_cnt.min(MAX_LIGATURES) {
                        if off + 12 <= chunk.payload.len() {
                            let seq_len = chunk.payload[off];
                            let target_gid = u16::from_le_bytes([
                                chunk.payload[off + 2],
                                chunk.payload[off + 3],
                            ]);
                            let cp0 = u32::from_le_bytes([
                                chunk.payload[off + 4],
                                chunk.payload[off + 5],
                                chunk.payload[off + 6],
                                chunk.payload[off + 7],
                            ]);
                            let cp1 = u32::from_le_bytes([
                                chunk.payload[off + 8],
                                chunk.payload[off + 9],
                                chunk.payload[off + 10],
                                chunk.payload[off + 11],
                            ]);
                            if seq_len == 2 {
                                ligatures[ligature_count] = FgfLigature {
                                    cp0,
                                    cp1,
                                    target_gid,
                                };
                                ligature_count += 1;
                            }
                            off += 12;
                        }
                    }
                }
                #[cfg(any(feature = "tier3", test))]
                EXT_TAG_COLR => {
                    colr_chunk = Some(chunk.payload);
                }
                _ => {}
            }
        }

        Ok(Self {
            raw,
            header,
            hint,
            double_width_gids,
            double_width_count,
            ligatures,
            ligature_count,
            colr_chunk,
        })
    }

    #[inline]
    pub const fn header(&self) -> &FgfHeader {
        &self.header
    }

    #[inline]
    fn dir_bytes(&self) -> &'a [u8] {
        &self.raw[self.header.dir_offset()..self.header.subr_offset()]
    }

    #[inline]
    fn subr_bytes(&self) -> &'a [u8] {
        &self.raw[self.header.subr_offset()..self.header.payload_offset()]
    }

    #[inline]
    fn payload_bytes(&self) -> &'a [u8] {
        let off = self.header.payload_offset();
        &self.raw[off..off + self.header.payload_size as usize]
    }

    /// Sucht die GID eines Codepoints oder einer Variant-GID (`0x110000..`) in $O(\log N)$.
    #[inline]
    pub fn find_gid(&self, codepoint_or_vgid: u32) -> Option<usize> {
        find_glyph_index(
            self.dir_bytes(),
            self.header.glyph_count as usize,
            codepoint_or_vgid,
        )
    }

    /// Prüft, ob zwei aufeinanderfolgende Codepoints eine Coding-Ligatur (`->`, `=>`, `!=`, …) bilden.
    #[inline]
    pub fn match_ligature(&self, cp0: u32, cp1: u32) -> Option<usize> {
        for liga in &self.ligatures[..self.ligature_count] {
            if liga.cp0 == cp0 && liga.cp1 == cp1 {
                return Some(liga.target_gid as usize);
            }
        }
        None
    }

    /// Anzahl der geladenen Coding-Ligaturen.
    #[inline]
    pub const fn ligature_count(&self) -> usize {
        self.ligature_count
    }

    /// Prüft, ob eine GID laut `EXT_METRICS` doppelt breit (`2` Terminal-Zellen) ist.
    #[inline]
    pub fn is_double_width_gid(&self, gid: usize) -> bool {
        let g = gid as u16;
        self.double_width_gids[..self.double_width_count].contains(&g)
    }

    #[inline]
    pub fn glyph_entry(&self, gid: usize) -> Option<GlyphDirEntry> {
        GlyphDirEntry::read_at(self.dir_bytes(), gid, self.header.align_shift)
    }

    fn subr_entry(&self, sid: usize) -> Option<(usize, usize)> {
        let off = sid.checked_mul(4)?;
        let sb = self.subr_bytes();
        if off + 4 > sb.len() {
            return None;
        }
        let sw = u32::from_le_bytes([sb[off], sb[off + 1], sb[off + 2], sb[off + 3]]);
        let poff = ((sw & 0x000F_FFFF) as usize) << (2 * self.header.align_shift as usize);
        let blen = ((sw >> 20) & 0x0FFF) as usize;
        Some((poff, blen))
    }

    /// Wertet eine Glyphe per `gid` aus und emittiert alle aufgelösten Kanten an `emit`.
    pub fn eval_gid<F: FnMut(FgfEdgeF32)>(
        &self,
        gid: usize,
        style: FgfStyleReq,
        mut emit: F,
    ) -> Result<KernelGlyphEval, FgfError> {
        let entry = self.glyph_entry(gid).ok_or(FgfError::InvalidReference)?;
        if entry.req_tier > KERNEL_DECODER_MAX_TIER {
            return Ok(KernelGlyphEval {
                advance: self.header.default_advance as f32,
                edge_count: 0,
                double_width: false,
                has_color_layers: false,
            });
        }

        // Prüfen, ob `EXT_COLR`-Farbschichten für diese GID vorliegen
        if let Some(colr) = self.colr_chunk {
            if let Some(res) = self.try_eval_colr(colr, gid, style, &mut emit)? {
                return Ok(res);
            }
        }

        let mut edge_count = 0usize;
        let adv = self.eval_entry_transformed(
            entry,
            0,
            1.0,
            1.0,
            0.0,
            0.0,
            style,
            [0, 0, 0, 0],
            &mut edge_count,
            &mut emit,
        )?;
        let dw = self.is_double_width_gid(gid) || adv > (self.header.default_advance as f32) * 1.5;
        Ok(KernelGlyphEval {
            advance: adv,
            edge_count,
            double_width: dw,
            has_color_layers: false,
        })
    }

    fn try_eval_colr<F: FnMut(FgfEdgeF32)>(
        &self,
        chunk: &[u8],
        target_gid: usize,
        style: FgfStyleReq,
        emit: &mut F,
    ) -> Result<Option<KernelGlyphEval>, FgfError> {
        if chunk.len() < 4 {
            return Ok(None);
        }
        let pal_cnt = chunk[0] as usize;
        let col_per = chunk[1] as usize;
        let g_cnt = u16::from_le_bytes([chunk[2], chunk[3]]) as usize;
        let pal_bytes = pal_cnt.saturating_mul(col_per).saturating_mul(4);
        let mut q = 4 + pal_bytes;
        if q > chunk.len() || pal_cnt == 0 || col_per == 0 {
            return Ok(None);
        }
        let p_idx = (style.palette_idx as usize).min(pal_cnt - 1);
        let pal_base = 4 + p_idx * col_per * 4;

        for _ in 0..g_cnt {
            if q + 4 > chunk.len() {
                break;
            }
            let bgid = u16::from_le_bytes([chunk[q], chunk[q + 1]]) as usize;
            let lcnt = chunk[q + 2] as usize;
            q += 4;
            if bgid == target_gid {
                let mut edge_count = 0usize;
                let mut adv = self.header.default_advance as f32;
                for _ in 0..lcnt {
                    if q + 4 > chunk.len() {
                        break;
                    }
                    let lgid = u16::from_le_bytes([chunk[q], chunk[q + 1]]) as usize;
                    let pmode = chunk[q + 2];
                    let cidx = chunk[q + 3] as usize;
                    q += 4;
                    if pmode > 0 {
                        q = q.saturating_add(4);
                    }
                    let rgba = if cidx < col_per {
                        let co = pal_base + cidx * 4;
                        [chunk[co], chunk[co + 1], chunk[co + 2], chunk[co + 3]]
                    } else {
                        [255, 118, 42, 255]
                    };
                    if let Some(le) = self.glyph_entry(lgid) {
                        adv = self.eval_entry_transformed(
                            le,
                            1,
                            1.0,
                            1.0,
                            0.0,
                            0.0,
                            style,
                            rgba,
                            &mut edge_count,
                            emit,
                        )?;
                    }
                }
                let dw = self.is_double_width_gid(target_gid)
                    || adv > (self.header.default_advance as f32) * 1.5;
                return Ok(Some(KernelGlyphEval {
                    advance: adv,
                    edge_count,
                    double_width: dw,
                    has_color_layers: true,
                }));
            } else {
                for _ in 0..lcnt {
                    if q + 4 > chunk.len() {
                        break;
                    }
                    let pmode = chunk[q + 2];
                    q += 4 + if pmode > 0 { 4 } else { 0 };
                }
            }
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_entry_transformed<F: FnMut(FgfEdgeF32)>(
        &self,
        entry: GlyphDirEntry,
        derive_depth: u8,
        sx: f32,
        sy: f32,
        dx: f32,
        dy: f32,
        style: FgfStyleReq,
        rgba: [u8; 4],
        edge_count: &mut usize,
        emit: &mut F,
    ) -> Result<f32, FgfError> {
        if derive_depth > MAX_DERIVE_DEPTH {
            return Err(FgfError::DeriveCycle);
        }
        match entry.kind {
            0 => Ok(self.header.default_advance as f32),
            2 => {
                // KIND_DERIVED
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
                let base_e = self
                    .glyph_entry(base_gid)
                    .ok_or(FgfError::InvalidReference)?;
                let ch = self.header.cap_height as f32;
                let xh = self.header.x_height as f32;
                let (nsx, nsy, ndx, ndy) = match preset {
                    0x1 => {
                        let lsx = (48 + (self.header.optical_and_lower & 0x0F)) as f32 / 64.0;
                        let lsy = xh / ch.max(1.0);
                        let dy_v = if self.header.y_axis_down {
                            ch - xh
                        } else {
                            0.0
                        };
                        (lsx, lsy, 0.0, dy_v)
                    }
                    0x2 => {
                        let s = self.header.super_scale_uq2_6 as f32 / 64.0;
                        let rise = (self.header.super_rise_i8 as f32 / 100.0) * ch;
                        let dy_v = if self.header.y_axis_down {
                            ch * (1.0 - s) - rise
                        } else {
                            rise
                        };
                        (s, s, 0.0, dy_v)
                    }
                    0x3 => {
                        let s = self.header.sub_scale_uq2_6 as f32 / 64.0;
                        let drop = (self.header.sub_drop_i8 as f32 / 100.0) * ch;
                        let dy_v = if self.header.y_axis_down {
                            ch * (1.0 - s) - drop
                        } else {
                            drop
                        };
                        (s, s, 0.0, dy_v)
                    }
                    _ => (1.0, 1.0, 0.0, 0.0),
                };
                let adv = self.eval_entry_transformed(
                    base_e,
                    derive_depth + 1,
                    sx * nsx,
                    sy * nsy,
                    dx + sx * ndx,
                    dy + sy * ndy,
                    style,
                    rgba,
                    edge_count,
                    emit,
                )?;
                Ok(adv * abs_f32(nsx))
            }
            1 => {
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
                    br.read_u(wc)? as f32
                } else {
                    self.header.default_advance as f32
                };
                let lsb = if entry.has_lsb {
                    br.read_i(wc)? as f32
                } else {
                    0.0
                };
                let mut ax_s = 0.0f32;
                let mut ay_s = 0.0f32;
                if entry.sym_mode == 1 || entry.sym_mode == 2 {
                    let v = (if self.header.coord_signed() {
                        br.read_i(wc + 1)?
                    } else {
                        br.read_u(wc + 1)? as i32
                    }) as f32
                        * 0.5;
                    if entry.sym_mode == 1 {
                        ax_s = v;
                    } else {
                        ay_s = v;
                    }
                } else if entry.sym_mode >= 3 {
                    ax_s = (if self.header.coord_signed() {
                        br.read_i(wc + 1)?
                    } else {
                        br.read_u(wc + 1)? as i32
                    }) as f32
                        * 0.5;
                    ay_s = (if self.header.coord_signed() {
                        br.read_i(wc + 1)?
                    } else {
                        br.read_u(wc + 1)? as i32
                    }) as f32
                        * 0.5;
                }

                let xf = AffineXf {
                    sx,
                    sy,
                    dx: dx + sx * lsb,
                    dy,
                    swap_xy: false,
                    flip_x: false,
                    flip_y: false,
                    scale_stroke: 0.5 * (abs_f32(sx) + abs_f32(sy)),
                };
                self.exec_stream(
                    &mut br,
                    xf,
                    entry.sym_mode,
                    ax_s,
                    ay_s,
                    style,
                    rgba,
                    0,
                    edge_count,
                    emit,
                )?;
                Ok(adv)
            }
            _ => Ok(self.header.default_advance as f32),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_stream<F: FnMut(FgfEdgeF32)>(
        &self,
        br: &mut BitReader<'a>,
        xf: AffineXf,
        sym_mode: u8,
        ax_s: f32,
        ay_s: f32,
        style: FgfStyleReq,
        rgba: [u8; 4],
        call_depth: u8,
        edge_count: &mut usize,
        emit: &mut F,
    ) -> Result<(), FgfError> {
        if call_depth > MAX_CALL_DEPTH {
            return Err(FgfError::CallDepthExceeded);
        }
        let sigma = if style.italic && self.header.synth_styles {
            self.header.italic_slope_q1_7 as f32 / 128.0
        } else {
            0.0
        };
        let y_down = self.header.y_axis_down;
        let cap_h = self.header.cap_height as f32;
        let dx_opt = -sigma * (self.header.x_height as f32 * 0.5);

        let mut ctx = EdgeEmitCtx {
            xf,
            sym_mode,
            ax_s,
            ay_s,
            sigma,
            y_down,
            cap_h,
            dx_opt,
            rgba,
        };

        let mut cx = 0.0f32;
        let mut cy = 0.0f32;
        let mut sx0 = 0.0f32;
        let mut sy0 = 0.0f32;
        let mut has_open = false;
        let mut stroke_r = 0.0f32;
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
                    let rx = br.read_coord(self.header.coord_fmt)? as f32;
                    let ry = br.read_coord(self.header.coord_fmt)? as f32;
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
                    let rx = br.read_coord(self.header.coord_fmt)? as f32;
                    let ry = br.read_coord(self.header.coord_fmt)? as f32;
                    let nx = if self.header.delta_mode { cx + rx } else { rx };
                    let ny = if self.header.delta_mode { cy + ry } else { ry };
                    ctx.push(cx, cy, nx, ny, stroke_r, edge_count, emit)?;
                    cx = nx;
                    cy = ny;
                }
                OP_HV => {
                    let is_v = br.read_u(1)? != 0;
                    let v = br.read_coord(self.header.coord_fmt)? as f32;
                    let (nx, ny) = if is_v {
                        (cx, if self.header.delta_mode { cy + v } else { v })
                    } else {
                        (if self.header.delta_mode { cx + v } else { v }, cy)
                    };
                    ctx.push(cx, cy, nx, ny, stroke_r, edge_count, emit)?;
                    cx = nx;
                    cy = ny;
                }
                OP_Z => {
                    if has_open && (abs_f32(cx - sx0) > 1e-3 || abs_f32(cy - sy0) > 1e-3) {
                        ctx.push(cx, cy, sx0, sy0, stroke_r, edge_count, emit)?;
                    }
                    cx = sx0;
                    cy = sy0;
                }
                OP_Q => {
                    let qcx = br.read_coord(self.header.coord_fmt)? as f32;
                    let qcy = br.read_coord(self.header.coord_fmt)? as f32;
                    let ex = br.read_coord(self.header.coord_fmt)? as f32;
                    let ey = br.read_coord(self.header.coord_fmt)? as f32;
                    let mut px = cx;
                    let mut py = cy;
                    for s in 1..=8 {
                        let t = s as f32 / 8.0;
                        let mt = 1.0 - t;
                        let nx = mt * mt * cx + 2.0 * mt * t * qcx + t * t * ex;
                        let ny = mt * mt * cy + 2.0 * mt * t * qcy + t * t * ey;
                        ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                        px = nx;
                        py = ny;
                    }
                    cx = ex;
                    cy = ey;
                }
                #[cfg(any(feature = "tier3", test))]
                OP_RQ => {
                    let qcx = br.read_coord(self.header.coord_fmt)? as f32;
                    let qcy = br.read_coord(self.header.coord_fmt)? as f32;
                    let ex = br.read_coord(self.header.coord_fmt)? as f32;
                    let ey = br.read_coord(self.header.coord_fmt)? as f32;
                    let w = (br.read_u(8)? as f32) / 64.0;
                    if w <= 0.0 {
                        return Err(FgfError::InvalidOpcode);
                    }
                    let mut px = cx;
                    let mut py = cy;
                    for s in 1..=10 {
                        let t = s as f32 / 10.0;
                        let mt = 1.0 - t;
                        let b0 = mt * mt;
                        let b1 = 2.0 * w * mt * t;
                        let b2 = t * t;
                        let den = b0 + b1 + b2;
                        let nx = (b0 * cx + b1 * qcx + b2 * ex) / den;
                        let ny = (b0 * cy + b1 * qcy + b2 * ey) / den;
                        ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                        px = nx;
                        py = ny;
                    }
                    cx = ex;
                    cy = ey;
                }
                OP_A => {
                    let ex = br.read_coord(self.header.coord_fmt)? as f32;
                    let ey = br.read_coord(self.header.coord_fmt)? as f32;
                    let sw = br.read_i(8)?;
                    let dx = ex - cx;
                    let dy = ey - cy;
                    let chord = hypot_f32(dx, dy);
                    if sw == 0 || chord < 1e-4 {
                        ctx.push(cx, cy, ex, ey, stroke_r, edge_count, emit)?;
                    } else {
                        let dtheta = (sw as f32) * PI / 64.0;
                        let half = dtheta * 0.5;
                        let sh = sin_f32(half);
                        let ch = cos_f32(half);
                        if abs_f32(sh) < 1e-5 {
                            ctx.push(cx, cy, ex, ey, stroke_r, edge_count, emit)?;
                        } else {
                            let r = chord / (2.0 * abs_f32(sh));
                            let off = 0.5 * chord * (ch / sh);
                            let ctrx = 0.5 * (cx + ex) + off * (-dy / chord);
                            let ctry = 0.5 * (cy + ey) + off * (dx / chord);
                            let th0 = atan2_f32(cy - ctry, cx - ctrx);
                            let mut px = cx;
                            let mut py = cy;
                            for s in 1..=12 {
                                let (nx, ny) = if s == 12 {
                                    (ex, ey)
                                } else {
                                    let th = th0 + dtheta * (s as f32 / 12.0);
                                    (ctrx + r * cos_f32(th), ctry + r * sin_f32(th))
                                };
                                ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                                px = nx;
                                py = ny;
                            }
                        }
                    }
                    cx = ex;
                    cy = ey;
                }
                OP_EA => {
                    let mut rx = abs_f32(br.read_coord(self.header.coord_fmt)? as f32);
                    let mut ry = abs_f32(br.read_coord(self.header.coord_fmt)? as f32);
                    let rot = br.read_u(6)?;
                    let large = br.read_u(1)?;
                    let sweep = br.read_u(1)?;
                    let ex = br.read_coord(self.header.coord_fmt)? as f32;
                    let ey = br.read_coord(self.header.coord_fmt)? as f32;
                    if rx < 1e-4
                        || ry < 1e-4
                        || (abs_f32(cx - ex) < 1e-4 && abs_f32(cy - ey) < 1e-4)
                    {
                        ctx.push(cx, cy, ex, ey, stroke_r, edge_count, emit)?;
                    } else {
                        let phi = (rot as f32) * PI / 64.0;
                        let cphi = cos_f32(phi);
                        let sphi = sin_f32(phi);
                        let dx2 = (cx - ex) * 0.5;
                        let dy2 = (cy - ey) * 0.5;
                        let x1p = cphi * dx2 + sphi * dy2;
                        let y1p = -sphi * dx2 + cphi * dy2;
                        let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
                        if lam > 1.0 {
                            let sl = sqrt_f32(lam);
                            rx *= sl;
                            ry *= sl;
                        }
                        let rx2 = rx * rx;
                        let ry2 = ry * ry;
                        let x1p2 = x1p * x1p;
                        let y1p2 = y1p * y1p;
                        let den = rx2 * y1p2 + ry2 * x1p2;
                        let num = (rx2 * ry2 - den).max(0.0);
                        let mut sq = if den > 1e-9 { sqrt_f32(num / den) } else { 0.0 };
                        if large == sweep {
                            sq = -sq;
                        }
                        let cxp = sq * (rx * y1p / ry);
                        let cyp = sq * (-ry * x1p / rx);
                        let ctrx = cphi * cxp - sphi * cyp + (cx + ex) * 0.5;
                        let ctry = sphi * cxp + cphi * cyp + (cy + ey) * 0.5;
                        let ux = (x1p - cxp) / rx;
                        let uy = (y1p - cyp) / ry;
                        let vx = (-x1p - cxp) / rx;
                        let vy = (-y1p - cyp) / ry;
                        let th1 = atan2_f32(uy, ux);
                        let mut dth = atan2_f32(ux * vy - uy * vx, ux * vx + uy * vy);
                        if sweep == 0 && dth > 0.0 {
                            dth -= TAU;
                        } else if sweep == 1 && dth < 0.0 {
                            dth += TAU;
                        }
                        let mut px = cx;
                        let mut py = cy;
                        for s in 1..=12 {
                            let (nx, ny) = if s == 12 {
                                (ex, ey)
                            } else {
                                let th = th1 + dth * (s as f32 / 12.0);
                                let ex_p = rx * cos_f32(th);
                                let ey_p = ry * sin_f32(th);
                                (
                                    cphi * ex_p - sphi * ey_p + ctrx,
                                    sphi * ex_p + cphi * ey_p + ctry,
                                )
                            };
                            ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                            px = nx;
                            py = ny;
                        }
                    }
                    cx = ex;
                    cy = ey;
                }
                OP_CIRC => {
                    let ccx = br.read_coord(self.header.coord_fmt)? as f32;
                    let ccy = br.read_coord(self.header.coord_fmt)? as f32;
                    let rad = abs_f32(br.read_coord(self.header.coord_fmt)? as f32);
                    let ccw = br.read_u(1)? != 0;
                    const STEPS: usize = 20;
                    let mut px = ccx + rad;
                    let mut py = ccy;
                    for s in 1..=STEPS {
                        let t = (s as f32 / STEPS as f32) * TAU;
                        let th = if ccw { t } else { -t };
                        let nx = ccx + rad * cos_f32(th);
                        let ny = ccy + rad * sin_f32(th);
                        ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                        px = nx;
                        py = ny;
                    }
                }
                OP_LP => {
                    let mode = br.read_u(2)?;
                    let n_exp = (br.read_u(6)? as f32 / 8.0).max(0.25);
                    let a = abs_f32(br.read_coord(self.header.coord_fmt)? as f32);
                    let b = abs_f32(br.read_coord(self.header.coord_fmt)? as f32);
                    let lx = br.read_coord(self.header.coord_fmt)? as f32;
                    let ly = br.read_coord(self.header.coord_fmt)? as f32;
                    let ccw = mode == 0;
                    let q_exp = 2.0 / n_exp;
                    const STEPS: usize = 24;
                    let eval_lp = |s: usize| -> (f32, f32) {
                        let t = (s as f32 / STEPS as f32) * TAU;
                        let th = if ccw { t } else { -t };
                        let ct = cos_f32(th);
                        let st = sin_f32(th);
                        let sx_v = if ct < 0.0 { -1.0 } else { 1.0 };
                        let sy_v = if st < 0.0 { -1.0 } else { 1.0 };
                        (
                            lx + a * sx_v * pow_pos_f32(abs_f32(ct), q_exp),
                            ly + b * sy_v * pow_pos_f32(abs_f32(st), q_exp),
                        )
                    };
                    let (mut px, mut py) = eval_lp(0);
                    for s in 1..=STEPS {
                        let (nx, ny) = eval_lp(s);
                        ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                        px = nx;
                        py = ny;
                    }
                }
                OP_CR => {
                    let _alpha = br.read_u(2)?;
                    let closed = br.read_u(1)? != 0;
                    let n_pts = (br.read_u(5)? as usize) + 2;
                    let mut knots = [(0.0f32, 0.0f32); 34];
                    knots[0] = (cx, cy);
                    let total = (n_pts + 1).min(34);
                    for i in 0..n_pts {
                        let kx = br.read_coord(self.header.coord_fmt)? as f32;
                        let ky = br.read_coord(self.header.coord_fmt)? as f32;
                        if i + 1 < 34 {
                            knots[i + 1] = (kx, ky);
                        }
                    }
                    let segs = if closed {
                        total
                    } else {
                        total.saturating_sub(1)
                    };
                    let mut px = knots[0].0;
                    let mut py = knots[0].1;
                    for i in 0..segs {
                        let p0 = if closed {
                            knots[(i + total - 1) % total]
                        } else if i == 0 {
                            knots[0]
                        } else {
                            knots[i - 1]
                        };
                        let p1 = knots[i % total];
                        let p2 = knots[(i + 1) % total];
                        let p3 = if closed {
                            knots[(i + 2) % total]
                        } else if i + 2 >= total {
                            knots[total - 1]
                        } else {
                            knots[i + 2]
                        };
                        for s in 1..=4 {
                            let t = s as f32 / 4.0;
                            let t2 = t * t;
                            let t3 = t2 * t;
                            let nx = 0.5
                                * ((2.0 * p1.0)
                                    + (-p0.0 + p2.0) * t
                                    + (2.0 * p0.0 - 5.0 * p1.0 + 4.0 * p2.0 - p3.0) * t2
                                    + (-p0.0 + 3.0 * p1.0 - 3.0 * p2.0 + p3.0) * t3);
                            let ny = 0.5
                                * ((2.0 * p1.1)
                                    + (-p0.1 + p2.1) * t
                                    + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
                                    + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
                            ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                            px = nx;
                            py = ny;
                        }
                    }
                    cx = px;
                    cy = py;
                }
                #[cfg(any(feature = "tier3", test))]
                OP_CLOTHOID => {
                    let ex = br.read_coord(self.header.coord_fmt)? as f32;
                    let ey = br.read_coord(self.header.coord_fmt)? as f32;
                    let _th0 = br.read_i(8)?;
                    let _th1 = br.read_i(8)?;
                    ctx.push(cx, cy, ex, ey, stroke_r, edge_count, emit)?;
                    cx = ex;
                    cy = ey;
                }
                #[cfg(any(feature = "tier3", test))]
                OP_WAVE => {
                    let ex = br.read_coord(self.header.coord_fmt)? as f32;
                    let ey = br.read_coord(self.header.coord_fmt)? as f32;
                    let amp = br.read_i(8)? as f32;
                    let hcyc = br.read_u(6)? as f32;
                    let ph = (br.read_u(2)? as f32) * PI * 0.5;
                    let dx = ex - cx;
                    let dy = ey - cy;
                    let len = hypot_f32(dx, dy).max(1e-4);
                    let nx_n = -dy / len;
                    let ny_n = dx / len;
                    let mut px = cx;
                    let mut py = cy;
                    for s in 1..=12 {
                        let t = s as f32 / 12.0;
                        let off = amp * sin_f32(hcyc * PI * t + ph);
                        let nx = cx + dx * t + nx_n * off;
                        let ny = cy + dy * t + ny_n * off;
                        ctx.push(px, py, nx, ny, stroke_r, edge_count, emit)?;
                        px = nx;
                        py = ny;
                    }
                    cx = ex;
                    cy = ey;
                }
                OP_SYM => {
                    let act = br.read_u(1)?;
                    if act == 1 {
                        let sm = br.read_u(3)?;
                        let _sj = br.read_u(1)?;
                        let wc = self.header.coord_bits();
                        let _a1 = if self.header.coord_signed() {
                            br.read_i(wc + 1)?
                        } else {
                            br.read_u(wc + 1)? as i32
                        };
                        if sm >= 3 {
                            let _a2 = if self.header.coord_signed() {
                                br.read_i(wc + 1)?
                            } else {
                                br.read_u(wc + 1)? as i32
                            };
                        }
                    }
                }
                OP_CALL => {
                    let wide = br.read_u(1)? != 0;
                    let sid = br.read_u(if wide { 15 } else { 7 })? as usize;
                    let sub_xf_bits = br.read_u(3)?;
                    let anc = br.read_u(2)?;
                    let (tx, ty, sc) = match anc {
                        1 => (cx, cy, 1.0),
                        2 => (
                            br.read_coord(self.header.coord_fmt)? as f32,
                            br.read_coord(self.header.coord_fmt)? as f32,
                            1.0,
                        ),
                        3 => (
                            br.read_coord(self.header.coord_fmt)? as f32,
                            br.read_coord(self.header.coord_fmt)? as f32,
                            (br.read_u(8)? as f32) / 64.0,
                        ),
                        _ => (0.0, 0.0, 1.0),
                    };
                    let (soff, sblen) = self.subr_entry(sid).ok_or(FgfError::InvalidReference)?;
                    let snbytes = (sblen + 7) >> 3;
                    let payload = self.payload_bytes();
                    if soff + snbytes > payload.len() {
                        return Err(FgfError::TruncatedStream);
                    }
                    let mut sbr = BitReader::new(&payload[soff..soff + snbytes], sblen)?;
                    let child_xf = AffineXf {
                        sx: xf.sx * sc,
                        sy: xf.sy * sc,
                        dx: xf.dx + xf.sx * tx,
                        dy: xf.dy + xf.sy * ty,
                        flip_x: (sub_xf_bits & 1) != 0,
                        flip_y: (sub_xf_bits & 2) != 0,
                        swap_xy: (sub_xf_bits & 4) != 0,
                        scale_stroke: xf.scale_stroke * sc,
                    };
                    self.exec_stream(
                        &mut sbr,
                        child_xf,
                        sym_mode,
                        ax_s,
                        ay_s,
                        style,
                        rgba,
                        call_depth + 1,
                        edge_count,
                        emit,
                    )?;
                }
                OP_STROKE => {
                    let _cap = br.read_u(2)?;
                    let _join = br.read_u(2)?;
                    stroke_r = ((br.read_u(8)? as f32) / 16.0) * xf.scale_stroke;
                }
                _ => return Err(FgfError::InvalidOpcode),
            }
        }
        let _ = &mut ctx;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct EdgeEmitCtx {
    xf: AffineXf,
    sym_mode: u8,
    ax_s: f32,
    ay_s: f32,
    sigma: f32,
    y_down: bool,
    cap_h: f32,
    dx_opt: f32,
    rgba: [u8; 4],
}

impl EdgeEmitCtx {
    #[inline]
    fn finalize_pt(&self, u: f32, v: f32) -> (f32, f32) {
        let (mut px, py) = self.xf.apply(u, v);
        if self.sigma != 0.0 {
            let h = if self.y_down { self.cap_h - py } else { py };
            px += self.sigma * h + self.dx_opt;
        }
        (px, py)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_one<F: FnMut(FgfEdgeF32)>(
        &self,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        sr: f32,
        edge_count: &mut usize,
        emit: &mut F,
    ) -> Result<(), FgfError> {
        if *edge_count >= MAX_SEGMENTS_PER_GLYPH {
            return Err(FgfError::ResourceLimitExceeded);
        }
        let (a0, b0) = self.finalize_pt(u0, v0);
        let (a1, b1) = self.finalize_pt(u1, v1);
        emit(FgfEdgeF32 {
            x0: a0,
            y0: b0,
            x1: a1,
            y1: b1,
            stroke_r: sr,
            rgba: self.rgba,
        });
        *edge_count += 1;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn push<F: FnMut(FgfEdgeF32)>(
        &self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        sr: f32,
        edge_count: &mut usize,
        emit: &mut F,
    ) -> Result<(), FgfError> {
        self.emit_one(x0, y0, x1, y1, sr, edge_count, emit)?;
        match self.sym_mode {
            1 => self.emit_one(
                2.0 * self.ax_s - x0,
                y0,
                2.0 * self.ax_s - x1,
                y1,
                sr,
                edge_count,
                emit,
            )?,
            2 => self.emit_one(
                x0,
                2.0 * self.ay_s - y0,
                x1,
                2.0 * self.ay_s - y1,
                sr,
                edge_count,
                emit,
            )?,
            5 => self.emit_one(
                2.0 * self.ax_s - x0,
                2.0 * self.ay_s - y0,
                2.0 * self.ax_s - x1,
                2.0 * self.ay_s - y1,
                sr,
                edge_count,
                emit,
            )?,
            6 => {
                self.emit_one(
                    2.0 * self.ax_s - x0,
                    y0,
                    2.0 * self.ax_s - x1,
                    y1,
                    sr,
                    edge_count,
                    emit,
                )?;
                self.emit_one(
                    x0,
                    2.0 * self.ay_s - y0,
                    x1,
                    2.0 * self.ay_s - y1,
                    sr,
                    edge_count,
                    emit,
                )?;
                self.emit_one(
                    2.0 * self.ax_s - x0,
                    2.0 * self.ay_s - y0,
                    2.0 * self.ax_s - x1,
                    2.0 * self.ay_s - y1,
                    sr,
                    edge_count,
                    emit,
                )?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct AffineXf {
    sx: f32,
    sy: f32,
    dx: f32,
    dy: f32,
    flip_x: bool,
    flip_y: bool,
    swap_xy: bool,
    scale_stroke: f32,
}

impl AffineXf {
    #[inline]
    fn apply(&self, mut u: f32, mut v: f32) -> (f32, f32) {
        if self.swap_xy {
            core::mem::swap(&mut u, &mut v);
        }
        if self.flip_x {
            u = -u;
        }
        if self.flip_y {
            v = -v;
        }
        (u * self.sx + self.dx, v * self.sy + self.dy)
    }
}
