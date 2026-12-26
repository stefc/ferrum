//! 2-Kanal-`RG8Unorm`-Glyphen-Atlas aus echten **JetBrains Mono Regular & Bold**
//! Vektorkonturen (~15 pt, `12×26 px` Non-Retina / `24×52 px` Retina).
//!
//! - `Regular`-Slots (`bold == false`): `R8 = Coverage α` (4×4 SSAA Even-Odd), **`G8 = 0`**.
//! - `Bold`-Slots (`bold == true`): `R8 = Coverage α` (echtes JetBrains Mono Bold),
//!   **`G8 = Acryl-Meniskus-Höhenfeld h`** für das 3D-Impasto-Relief.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use ferrum_hal::gpu::math::{clamp_f32, sqrt_f32};
use ferrum_hal::gpu::shaders::shade_acrylic_glyph_cell;
use ferrum_hal::gpu::LightingRig;

use crate::graphics::jetbrains_mono_data::{
    JB_BOLD_CONTOURS, JB_BOLD_GLYPHS, JB_BOLD_POINTS, JB_REGULAR_CONTOURS, JB_REGULAR_GLYPHS,
    JB_REGULAR_POINTS, JETBRAINS_FIRST_CHAR, JETBRAINS_LAST_CHAR,
};

/// Atlas-Dimensionen passend zur Zielauflösung (Abschnitt 6.2).
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub const ATLAS_W: usize = 512;
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub const ATLAS_H: usize = 512;
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub const CELL_W: usize = 12;
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub const CELL_H: usize = 26;
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub const GUTTER_PX: usize = 2;

#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub const ATLAS_W: usize = 1024;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub const ATLAS_H: usize = 1024;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub const CELL_W: usize = 24;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub const CELL_H: usize = 52;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub const GUTTER_PX: usize = 2;

pub const SLOT_W: usize = CELL_W + GUTTER_PX * 2;
pub const SLOT_H: usize = CELL_H + GUTTER_PX * 2;
pub const SLOTS_PER_ROW: usize = ATLAS_W / SLOT_W;
pub const TOTAL_ROWS: usize = ATLAS_H / SLOT_H;
pub const MAX_SLOTS: usize = SLOTS_PER_ROW * TOTAL_ROWS;
/// ASCII `0x20..=0x7E` = 95 Zeichen.
const ASCII_COUNT: usize = 95;
/// 11 fest eingebackene deutsche/europäische Sonderzeichen (`§ ° µ Ä Ö Ü ß ä ö ü €`).
const EXTRA_COUNT: usize = 11;
/// Gesamtzahl fest eingebackener Glyphen pro Schnitt (`95 + 11 = 106`).
pub const TOTAL_BAKED_GLYPHS: usize = ASCII_COUNT + EXTRA_COUNT;
/// Erster dynamisch vergebener Unicode-Slot hinter den 212 festen Slots (`106 × 2`).
pub const DYNAMIC_SLOT_START: usize = TOTAL_BAKED_GLYPHS * 2;
/// JetBrains Mono Monospace-Advance in Font-Einheiten (`EM = 1000`, Advance = `600`).
const JB_ADVANCE: f32 = 600.0;

/// Berechnet die kontraststärkste Textfarbe (Tiefschwarz vs. Reinweiß) zu einer
/// Hintergrund-/Cursor-Farbe anhand der relativen sRGB-Luminanz (WCAG-Näherung).
///
/// - Auf hellem Ember-Cursor (`#FFD08A`, `Y ≈ 215`) wird Tiefschwarz `(8, 10, 15)` gewählt.
/// - Auf dunklem Hintergrund/Cursor (`Y < 128`) wird Reinweiß `(255, 255, 255)` gewählt.
#[inline]
pub const fn best_contrast_ink_rgb(bg_rgb: (u8, u8, u8)) -> (u8, u8, u8) {
    let lum = (2126u32 * bg_rgb.0 as u32 + 7152u32 * bg_rgb.1 as u32 + 722u32 * bg_rgb.2 as u32)
        / 10_000u32;
    if lum >= 128 {
        (0x08, 0x0A, 0x0F)
    } else {
        (0xFF, 0xFF, 0xFF)
    }
}

/// Heap-basierter `RG8Unorm`-Atlas (`Vec<[u8; 2]>` + dynamischer `BTreeMap`-Slot-Cache).
pub struct GlyphAtlas {
    pub data: Vec<[u8; 2]>,
    dynamic_slots: BTreeMap<(char, bool), usize>,
    next_dynamic_slot: usize,
    pub initialized: bool,
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self::empty()
    }
}

/// Sammelt alle Even-Odd-Schnittpunkte `x_hit` einer horizontalen Scanline `py`
/// (nur 1 Division pro schneidender Kante statt pro Pixel/Subsample).
#[inline]
fn collect_scanline_hits(
    py: f32,
    points: &[[i16; 2]],
    contours: &[[u32; 2]],
    c_start: usize,
    c_len: usize,
    out: &mut [f32; 48],
) -> usize {
    let mut n = 0usize;
    for &[p_start, p_len] in &contours[c_start..c_start + c_len] {
        let ps = p_start as usize;
        let pl = p_len as usize;
        if pl < 3 {
            continue;
        }
        let mut j = pl - 1;
        for i in 0..pl {
            let [x0i, y0i] = points[ps + i];
            let [x1i, y1i] = points[ps + j];
            let y0 = y0i as f32;
            let y1 = y1i as f32;
            if (y0 > py) != (y1 > py) {
                let x0 = x0i as f32;
                let x1 = x1i as f32;
                let x_hit = x0 + (py - y0) * (x1 - x0) / (y1 - y0);
                if n < out.len() {
                    out[n] = x_hit;
                    n += 1;
                }
            }
            j = i;
        }
    }
    n
}

impl GlyphAtlas {
    /// Erzeugt einen leeren Atlas-Header ohne Heap-Allokation.
    pub const fn empty() -> Self {
        Self {
            data: Vec::new(),
            dynamic_slots: BTreeMap::new(),
            next_dynamic_slot: DYNAMIC_SLOT_START,
            initialized: false,
        }
    }

    /// Alloziert den `RG8Unorm`-Pixelpuffer einmalig nach `mm::init()` (bevorzugt `ZoneNormal`).
    #[inline(never)]
    pub fn allocate_storage(&mut self) -> bool {
        let needed = ATLAS_W * ATLAS_H;
        if self.data.len() == needed {
            return true;
        }
        self.data = vec![[0u8, 0u8]; needed];
        self.data.len() == needed
    }

    #[inline]
    const fn glyph_index(ch: char) -> Option<usize> {
        let code = ch as u32;
        if code >= JETBRAINS_FIRST_CHAR as u32 && code <= JETBRAINS_LAST_CHAR as u32 {
            Some((code - JETBRAINS_FIRST_CHAR as u32) as usize)
        } else {
            match ch {
                '§' => Some(ASCII_COUNT),
                '°' => Some(ASCII_COUNT + 1),
                'µ' => Some(ASCII_COUNT + 2),
                'Ä' => Some(ASCII_COUNT + 3),
                'Ö' => Some(ASCII_COUNT + 4),
                'Ü' => Some(ASCII_COUNT + 5),
                'ß' => Some(ASCII_COUNT + 6),
                'ä' => Some(ASCII_COUNT + 7),
                'ö' => Some(ASCII_COUNT + 8),
                'ü' => Some(ASCII_COUNT + 9),
                '€' => Some(ASCII_COUNT + 10),
                _ => None,
            }
        }
    }

    #[inline]
    const fn slot_index(ch: char, bold: bool) -> usize {
        let base = match Self::glyph_index(ch) {
            Some(idx) => idx,
            None => 0,
        };
        if bold {
            TOTAL_BAKED_GLYPHS + base
        } else {
            base
        }
    }

    /// Liefert den Atlas-Slot für `(ch, bold)`.
    ///
    /// ASCII `0x20..=0x7E` sowie `§ ° µ Ä Ö Ü ß ä ö ü €` nutzen den $O(1)$-Direktpfad
    /// (`0..212`); weitere Unicode-Zeichen erhalten dynamisch einen freien Slot ab
    /// `DYNAMIC_SLOT_START` (`212`).
    #[allow(dead_code)]
    pub fn lookup_or_reserve_slot(&mut self, ch: char, bold: bool) -> Option<usize> {
        if Self::glyph_index(ch).is_some() {
            return Some(Self::slot_index(ch, bold));
        }
        if let Some(&slot) = self.dynamic_slots.get(&(ch, bold)) {
            return Some(slot);
        }
        if self.next_dynamic_slot >= MAX_SLOTS {
            return None;
        }
        let slot = self.next_dynamic_slot;
        self.next_dynamic_slot += 1;
        self.dynamic_slots.insert((ch, bold), slot);
        Some(slot)
    }

    /// Rasterisiert alle `106` festen Glyphen (`0x20..=0x7E` + `§ ° µ Ä Ö Ü ß ä ö ü €`)
    /// aus **JetBrains Mono Regular & Bold** mit SSAA Even-Odd-Fill (Non-Retina 4×4,
    /// Retina 2×2) und Scanline-Y-Vorfilterung.
    /// `on_slice` wird regelmäßig aufgerufen, damit der Audio-Ring-DMA auf Retina-Macs
    /// (z. B. A1425) während des Backens niemals leerläuft.
    #[inline(never)]
    pub fn bake_ascii_with_pump<F: FnMut()>(&mut self, scale: f32, mut on_slice: F) {
        if self.initialized || !self.allocate_storage() {
            return;
        }
        // Exakte Monospace-Skalierung: Advance 600 -> CELL_W (12 px => 20 px Em-Höhe!).
        let px_per_unit = CELL_W as f32 / JB_ADVANCE;
        let inv_scale = 1.0 / px_per_unit;
        let origin_x = GUTTER_PX as f32;
        let baseline_y = GUTTER_PX as f32 + CELL_H as f32 * 0.77;
        // Auf Retina (24×52 px) ist 2×2 SSAA 4× schneller und optisch genauso scharf.
        let ss = if scale >= 1.5 { 2usize } else { 4usize };
        let inv_ss = 1.0 / ss as f32;
        let ss_total = (ss * ss) as u32;
        let bevel_w_px = 1.85 * scale;

        // Temporäre Rasterpuffer auf dem Heap schonen den 64-KiB-Kernel-Stack.
        let mut cov_tmp = vec![0u8; SLOT_W * SLOT_H];
        let mut dist_tmp = vec![0u8; SLOT_W * SLOT_H];
        let mut hits_buf = [0.0f32; 48];

        for bold in [false, true] {
            let (points, contours, glyphs) = if bold {
                (JB_BOLD_POINTS, JB_BOLD_CONTOURS, JB_BOLD_GLYPHS)
            } else {
                (JB_REGULAR_POINTS, JB_REGULAR_CONTOURS, JB_REGULAR_GLYPHS)
            };

            for (g_idx, &[c_start, c_len]) in glyphs.iter().enumerate().take(TOTAL_BAKED_GLYPHS) {
                if (g_idx & 7) == 0 {
                    on_slice();
                }
                let slot = if bold {
                    TOTAL_BAKED_GLYPHS + g_idx
                } else {
                    g_idx
                };
                let col = slot % SLOTS_PER_ROW;
                let row = slot / SLOTS_PER_ROW;
                let sx0 = col * SLOT_W;
                let sy0 = row * SLOT_H;
                if sy0 + SLOT_H > ATLAS_H || c_len == 0 {
                    continue;
                }

                // 1. Scanline-vorgefilterter SSAA Even-Odd-Fill (0 Divisionen in der X-Schleife).
                cov_tmp.fill(0);
                for ly in 0..SLOT_H {
                    let row_off = ly * SLOT_W;
                    for sy in 0..ss {
                        let py_px = ly as f32 + (sy as f32 + 0.5) * inv_ss;
                        let fy = (baseline_y - py_px) * inv_scale;
                        let n_hits = collect_scanline_hits(
                            fy,
                            points,
                            contours,
                            c_start as usize,
                            c_len as usize,
                            &mut hits_buf,
                        );
                        if n_hits == 0 {
                            continue;
                        }
                        let active = &hits_buf[..n_hits];
                        for lx in 0..SLOT_W {
                            let mut row_hits = 0u8;
                            for sx in 0..ss {
                                let px_px = lx as f32 + (sx as f32 + 0.5) * inv_ss;
                                let fx = (px_px - origin_x) * inv_scale;
                                let mut inside = false;
                                for &xh in active {
                                    if fx < xh {
                                        inside = !inside;
                                    }
                                }
                                if inside {
                                    row_hits += 1;
                                }
                            }
                            cov_tmp[row_off + lx] = cov_tmp[row_off + lx].saturating_add(row_hits);
                        }
                    }
                    for lx in 0..SLOT_W {
                        let h = cov_tmp[row_off + lx] as u32;
                        cov_tmp[row_off + lx] = ((h * 255) / ss_total) as u8;
                    }
                }

                // 2. Für Bold: schnelle 2-Pass-Distanztransformation nach innen für G8-Höhenfeld.
                if bold {
                    for i in 0..SLOT_W * SLOT_H {
                        dist_tmp[i] = if cov_tmp[i] > 100 { 255 } else { 0 };
                    }
                    for ly in 1..SLOT_H - 1 {
                        for lx in 1..SLOT_W - 1 {
                            let idx = ly * SLOT_W + lx;
                            if dist_tmp[idx] == 0 {
                                continue;
                            }
                            let m = dist_tmp[idx - 1]
                                .min(dist_tmp[idx - SLOT_W])
                                .saturating_add(1);
                            if m < dist_tmp[idx] {
                                dist_tmp[idx] = m;
                            }
                        }
                    }
                    for ly in (1..SLOT_H - 1).rev() {
                        for lx in (1..SLOT_W - 1).rev() {
                            let idx = ly * SLOT_W + lx;
                            if dist_tmp[idx] == 0 {
                                continue;
                            }
                            let m = dist_tmp[idx + 1]
                                .min(dist_tmp[idx + SLOT_W])
                                .saturating_add(1);
                            if m < dist_tmp[idx] {
                                dist_tmp[idx] = m;
                            }
                        }
                    }
                }

                // 3. In den 2-Kanal-RG8Unorm-Atlas übernehmen.
                for ly in 0..SLOT_H {
                    let a_row = (sy0 + ly) * ATLAS_W + sx0;
                    let s_row = ly * SLOT_W;
                    for lx in 0..SLOT_W {
                        let alpha = cov_tmp[s_row + lx];
                        let height = if bold && alpha > 0 {
                            let d_in =
                                (dist_tmp[s_row + lx] as f32) + (alpha as f32 / 255.0) * 0.45;
                            let t = clamp_f32(d_in / bevel_w_px, 0.0, 1.0);
                            let h_prof = sqrt_f32(t) * (0.94 + 0.06 * t);
                            (h_prof * 255.0 + 0.5).min(255.0) as u8
                        } else {
                            0u8 // Regular bleibt strikt flach!
                        };
                        self.data[a_row + lx] = [alpha, height];
                    }
                }
            }
        }
        self.initialized = true;
    }

    /// Liest die `R8`-Coverage (`0..=255`) einer Glyphe an Zellenposition `(cell_x, cell_y)` aus.
    #[inline]
    pub fn glyph_alpha_at(&self, ch: char, bold: bool, cell_x: usize, cell_y: usize) -> u8 {
        if !self.initialized || cell_x >= CELL_W || cell_y >= CELL_H {
            return 0;
        }
        let slot = Self::slot_index(ch, bold);
        let col = slot % SLOTS_PER_ROW;
        let row = slot / SLOTS_PER_ROW;
        let ax = col * SLOT_W + GUTTER_PX + cell_x;
        let ay = row * SLOT_H + GUTTER_PX + cell_y;
        let idx = ay * ATLAS_W + ax;
        self.data.get(idx).map_or(0, |px| px[0])
    }

    /// Zeichnet einen Monospace-String in die `SpriteOverlaySurface` (`bold=false` flach,
    /// `bold=true` 3D-Acryl-Impasto).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        sprite_buf: &mut [u32],
        sprite_stride_px: usize,
        panel_w: usize,
        panel_h: usize,
        text: &str,
        start_x: usize,
        start_y: usize,
        fg_rgb: (u8, u8, u8),
        bold: bool,
        light: &LightingRig,
        scale: f32,
    ) {
        let mut x = start_x as i32;
        let y = start_y as i32;
        for ch in text.chars() {
            let slot = Self::slot_index(ch, bold);
            let col = slot % SLOTS_PER_ROW;
            let row = slot / SLOTS_PER_ROW;
            shade_acrylic_glyph_cell(
                sprite_buf,
                sprite_stride_px,
                panel_w,
                panel_h,
                &self.data,
                ATLAS_W,
                col * SLOT_W,
                row * SLOT_H,
                SLOT_W,
                SLOT_H,
                x - GUTTER_PX as i32,
                y - GUTTER_PX as i32,
                fg_rgb,
                bold,
                light,
                scale,
            );
            x += CELL_W as i32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_slot_allocation_preserves_ascii_fastpath() {
        let mut atlas = GlyphAtlas::empty();
        assert_eq!(TOTAL_BAKED_GLYPHS, 106);
        assert_eq!(DYNAMIC_SLOT_START, 212);
        // ASCII 0x20..=0x7E + 11 Sonderzeichen nutzen den direkten O(1)-Bereich 0..212.
        assert_eq!(atlas.lookup_or_reserve_slot(' ', false), Some(0));
        assert_eq!(atlas.lookup_or_reserve_slot('A', false), Some(33));
        assert_eq!(atlas.lookup_or_reserve_slot('~', false), Some(94));
        assert_eq!(atlas.lookup_or_reserve_slot('§', false), Some(95));
        assert_eq!(atlas.lookup_or_reserve_slot('ß', false), Some(101));
        assert_eq!(atlas.lookup_or_reserve_slot('ä', false), Some(102));
        assert_eq!(atlas.lookup_or_reserve_slot('€', false), Some(105));
        assert_eq!(atlas.lookup_or_reserve_slot(' ', true), Some(106));
        assert_eq!(atlas.lookup_or_reserve_slot('~', true), Some(200));
        assert_eq!(atlas.lookup_or_reserve_slot('ß', true), Some(207));
        assert_eq!(atlas.lookup_or_reserve_slot('ä', true), Some(208));
        assert_eq!(atlas.lookup_or_reserve_slot('€', true), Some(211));

        // Weitere Unicode-Zeichen erhalten dynamische Slots ab DYNAMIC_SLOT_START (212).
        let s_omega = atlas.lookup_or_reserve_slot('Ω', false);
        let s_sigma = atlas.lookup_or_reserve_slot('Σ', false);
        let s_omega_bold = atlas.lookup_or_reserve_slot('Ω', true);
        assert_eq!(s_omega, Some(DYNAMIC_SLOT_START));
        assert_eq!(s_sigma, Some(DYNAMIC_SLOT_START + 1));
        assert_eq!(s_omega_bold, Some(DYNAMIC_SLOT_START + 2));
        // Wiederholter Zugriff liefert denselben gecachten Slot.
        assert_eq!(atlas.lookup_or_reserve_slot('Ω', false), s_omega);
    }

    #[test]
    fn best_contrast_ink_picks_black_on_ember_and_white_on_dark() {
        // Heller Ember-Cursor (#FFD08A / #E89640) -> tiefschwarze Glyphe.
        assert_eq!(
            best_contrast_ink_rgb((0xFF, 0xD0, 0x8A)),
            (0x08, 0x0A, 0x0F)
        );
        assert_eq!(
            best_contrast_ink_rgb((0xFF, 0xFF, 0xFF)),
            (0x08, 0x0A, 0x0F)
        );
        assert_eq!(
            best_contrast_ink_rgb((0xE8, 0x96, 0x40)),
            (0x08, 0x0A, 0x0F)
        );
        // Dunkler Hintergrund / Cursor -> reinweiße Glyphe.
        assert_eq!(
            best_contrast_ink_rgb((0x09, 0x0C, 0x12)),
            (0xFF, 0xFF, 0xFF)
        );
        assert_eq!(
            best_contrast_ink_rgb((0x18, 0x24, 0x60)),
            (0xFF, 0xFF, 0xFF)
        );
    }
}
