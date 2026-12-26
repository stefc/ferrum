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
/// ASCII `0x20..=0x7E` = 95 Zeichen × 2 Schnitte (Regular + Bold) = 190 Slots.
const ASCII_COUNT: usize = 95;
/// Erster dynamisch vergebener Unicode-Slot hinter den 190 ASCII-Slots.
pub const DYNAMIC_SLOT_START: usize = ASCII_COUNT * 2;
/// JetBrains Mono Monospace-Advance in Font-Einheiten (`EM = 1000`, Advance = `600`).
const JB_ADVANCE: f32 = 600.0;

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
    const fn slot_index(ch: char, bold: bool) -> usize {
        let code = ch as u32;
        let base = if code >= JETBRAINS_FIRST_CHAR as u32 && code <= JETBRAINS_LAST_CHAR as u32 {
            (code - JETBRAINS_FIRST_CHAR as u32) as usize
        } else {
            0
        };
        if bold {
            ASCII_COUNT + base
        } else {
            base
        }
    }

    /// Liefert den Atlas-Slot für `(ch, bold)`.
    ///
    /// ASCII `0x20..=0x7E` nutzt den $O(1)$-Direktpfad (`0..190`), Unicode-Zeichen
    /// erhalten dynamisch einen freien Slot ab `DYNAMIC_SLOT_START` (`190`).
    #[allow(dead_code)]
    pub fn lookup_or_reserve_slot(&mut self, ch: char, bold: bool) -> Option<usize> {
        let code = ch as u32;
        if code >= JETBRAINS_FIRST_CHAR as u32 && code <= JETBRAINS_LAST_CHAR as u32 {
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

    /// Rasterisiert alle ASCII-Glyphen (`0x20..=0x7E`) aus **JetBrains Mono Regular & Bold**
    /// mit SSAA Even-Odd-Fill (Non-Retina 4×4, Retina 2×2) und Scanline-Y-Vorfilterung.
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

            for code in JETBRAINS_FIRST_CHAR..=JETBRAINS_LAST_CHAR {
                if (code & 7) == 0 {
                    on_slice();
                }
                let g_idx = (code - JETBRAINS_FIRST_CHAR) as usize;
                let [c_start, c_len] = glyphs[g_idx];
                let slot = Self::slot_index(code as char, bold);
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
        // ASCII 0x20..=0x7E nutzt den direkten O(1)-Bereich 0..190.
        assert_eq!(atlas.lookup_or_reserve_slot(' ', false), Some(0));
        assert_eq!(atlas.lookup_or_reserve_slot('A', false), Some(33));
        assert_eq!(atlas.lookup_or_reserve_slot('~', false), Some(94));
        assert_eq!(atlas.lookup_or_reserve_slot(' ', true), Some(95));
        assert_eq!(atlas.lookup_or_reserve_slot('~', true), Some(189));

        // Nicht-ASCII erhält dynamische Slots ab DYNAMIC_SLOT_START (190).
        let s_omega = atlas.lookup_or_reserve_slot('Ω', false);
        let s_sigma = atlas.lookup_or_reserve_slot('Σ', false);
        let s_omega_bold = atlas.lookup_or_reserve_slot('Ω', true);
        assert_eq!(s_omega, Some(DYNAMIC_SLOT_START));
        assert_eq!(s_sigma, Some(DYNAMIC_SLOT_START + 1));
        assert_eq!(s_omega_bold, Some(DYNAMIC_SLOT_START + 2));
        // Wiederholter Zugriff liefert denselben gecachten Slot.
        assert_eq!(atlas.lookup_or_reserve_slot('Ω', false), s_omega);
    }
}
