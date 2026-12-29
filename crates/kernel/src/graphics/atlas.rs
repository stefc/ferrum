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
use ferrum_hal::gpu::shaders::{shade_acrylic_glyph_cell, shade_acrylic_glyph_cell_clipped};
use ferrum_hal::gpu::LightingRig;

use crate::graphics::block_glyphs;
use crate::graphics::fgf_cache::{GLOBAL_FONT_SET, STYLE_BOLD, STYLE_REGULAR};
use crate::mm::sync::IrqSpinLock;

const JETBRAINS_FIRST_CHAR: u8 = 0x20;
const JETBRAINS_LAST_CHAR: u8 = 0x7E;
/// 14 fest eingebackene Sonder- & Markenzeichen (`§ ° µ Ä Ö Ü ß ä ö ü € Σ Ω Ϝ`).
const EXTRA_HOT_CODEPOINTS: [u32; 14] = [
    0x00A7, 0x00B0, 0x00B5, 0x00C4, 0x00D6, 0x00DC, 0x00DF, 0x00E4, 0x00F6, 0x00FC, 0x20AC, 0x03A3,
    0x03A9, 0x03DC,
];

/// Kompaktes On-Demand-LRU-Overlay für alle Unicode-/Nerd-Font-Zeichen außerhalb der `109` Hot-Slots.
const DYN_OVERLAY_SLOTS: usize = 64;

struct DynGlyphEntry {
    key: (u32, bool, u16, u16),
    last_use: u64,
    slot_w: usize,
    slot_h: usize,
    rg8: Vec<[u8; 2]>,
}

struct DynamicGlyphOverlay {
    clock: u64,
    entries: Vec<DynGlyphEntry>,
}

impl DynamicGlyphOverlay {
    const fn new() -> Self {
        Self {
            clock: 0,
            entries: Vec::new(),
        }
    }

    /// Liefert (oder rastert on-demand aus `GLOBAL_FONT_SET`) das `RG8Unorm`-Slot-Bild für `(ch, bold)`.
    fn get_or_rasterize(
        &mut self,
        ch: char,
        bold: bool,
        cell_w: usize,
        cell_h: usize,
        gutter_px: usize,
        scale: f32,
    ) -> (&[[u8; 2]], usize, usize) {
        self.clock = self.clock.wrapping_add(1);
        let key = (ch as u32, bold, cell_w as u16, cell_h as u16);
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            self.entries[pos].last_use = self.clock;
            let e = &self.entries[pos];
            return (&e.rg8, e.slot_w, e.slot_h);
        }

        let slot_w = cell_w + gutter_px * 2;
        let slot_h = cell_h + gutter_px * 2;
        let ss = if scale >= 1.5 { 2usize } else { 4usize };
        let style_flags = if bold { STYLE_BOLD } else { STYLE_REGULAR };
        let mut alpha_buf = vec![0u8; slot_w * slot_h];
        {
            let fset = GLOBAL_FONT_SET.lock();
            let _ = fset.rasterize_glyph_into_slot(
                ch as u32,
                style_flags,
                cell_w,
                cell_h,
                gutter_px,
                ss,
                &mut alpha_buf,
            );
        }
        let mut rg8 = vec![[0u8, 0u8]; slot_w * slot_h];
        for i in 0..slot_w * slot_h {
            rg8[i] = [alpha_buf[i], 0];
        }

        let target_idx = if self.entries.len() < DYN_OVERLAY_SLOTS {
            self.entries.push(DynGlyphEntry {
                key,
                last_use: self.clock,
                slot_w,
                slot_h,
                rg8,
            });
            self.entries.len() - 1
        } else {
            let victim = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_use)
                .map_or(0, |(i, _)| i);
            self.entries[victim] = DynGlyphEntry {
                key,
                last_use: self.clock,
                slot_w,
                slot_h,
                rg8,
            };
            victim
        };
        let e = &self.entries[target_idx];
        (&e.rg8, e.slot_w, e.slot_h)
    }
}

static DYNAMIC_GLYPH_OVERLAY: IrqSpinLock<DynamicGlyphOverlay> =
    IrqSpinLock::new(DynamicGlyphOverlay::new());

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

#[allow(dead_code)]
pub const SLOT_W: usize = CELL_W + GUTTER_PX * 2;
#[allow(dead_code)]
pub const SLOT_H: usize = CELL_H + GUTTER_PX * 2;
#[allow(dead_code)]
pub const SLOTS_PER_ROW: usize = ATLAS_W / SLOT_W;
#[allow(dead_code)]
pub const TOTAL_ROWS: usize = ATLAS_H / SLOT_H;
#[allow(dead_code)]
pub const MAX_SLOTS: usize = SLOTS_PER_ROW * TOTAL_ROWS;
/// ASCII `0x20..=0x7E` = 95 Zeichen.
const ASCII_COUNT: usize = 95;
/// 14 fest eingebackene Sonder- & Markenzeichen (`§ ° µ Ä Ö Ü ß ä ö ü € Σ Ω Ϝ`).
const EXTRA_COUNT: usize = 14;
/// Gesamtzahl fest eingebackener Glyphen pro Schnitt (`95 + 14 = 109`).
pub const TOTAL_BAKED_GLYPHS: usize = ASCII_COUNT + EXTRA_COUNT;
/// Erster dynamisch vergebener Unicode-Slot hinter den 218 festen Slots (`109 × 2`).
pub const DYNAMIC_SLOT_START: usize = TOTAL_BAKED_GLYPHS * 2;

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

/// Parametrisierte Atlas-Geometrie (`Normal ~15 pt` vs. `Compact ~13 pt` im Fullscreen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasMetrics {
    pub atlas_w: usize,
    pub atlas_h: usize,
    pub cell_w: usize,
    pub cell_h: usize,
    pub gutter_px: usize,
}

impl AtlasMetrics {
    /// Standard-Atlas (`12×26 px` Non-Retina / `24×52 px` Retina).
    pub const NORMAL: Self = Self {
        atlas_w: ATLAS_W,
        atlas_h: ATLAS_H,
        cell_w: CELL_W,
        cell_h: CELL_H,
        gutter_px: GUTTER_PX,
    };

    /// Wählt die lesbaren Atlas-Metriken: auf Non-Retina (`height < 1200`) bleibt auch im
    /// Fullscreen der größere Normalschnitt erhalten (Backlog §14).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn for_mode(fullscreen: bool, is_retina: bool) -> Self {
        if fullscreen && is_retina {
            Self::COMPACT
        } else {
            Self::NORMAL
        }
    }

    /// Auf Non-Retina (`height < 1200`) werden Bold-Glyphen flach/konturscharf ohne
    /// 3D-Impasto-Glanzlicht gebacken (Backlog §14).
    #[inline]
    pub const fn use_flat_bold(is_retina: bool) -> bool {
        !is_retina
    }

    /// Kompakter Fullscreen-Atlas (`-2 pt`: `10×22 px` Non-Retina / `20×44 px` Retina).
    #[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
    pub const COMPACT: Self = Self {
        atlas_w: 512,
        atlas_h: 384,
        cell_w: 10,
        cell_h: 22,
        gutter_px: 2,
    };

    /// Kompakter Fullscreen-Atlas (`-2 pt`: `10×22 px` Non-Retina / `20×44 px` Retina).
    #[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
    pub const COMPACT: Self = Self {
        atlas_w: 1024,
        atlas_h: 768,
        cell_w: 20,
        cell_h: 44,
        gutter_px: 2,
    };

    #[inline]
    pub const fn slot_w(self) -> usize {
        self.cell_w + self.gutter_px * 2
    }

    #[inline]
    pub const fn slot_h(self) -> usize {
        self.cell_h + self.gutter_px * 2
    }

    #[inline]
    pub const fn slots_per_row(self) -> usize {
        self.atlas_w / self.slot_w()
    }

    #[inline]
    pub const fn total_rows(self) -> usize {
        self.atlas_h / self.slot_h()
    }

    #[inline]
    pub const fn max_slots(self) -> usize {
        self.slots_per_row() * self.total_rows()
    }
}

/// Heap-basierter `RG8Unorm`-Atlas (`Vec<[u8; 2]>` + dynamischer `BTreeMap`-Slot-Cache).
pub struct GlyphAtlas {
    pub data: Vec<[u8; 2]>,
    metrics: AtlasMetrics,
    dynamic_slots: BTreeMap<(char, bool), usize>,
    next_dynamic_slot: usize,
    pub initialized: bool,
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self::empty()
    }
}

/// Prüft, ob `ch` ein unterstütztes Unicode-/Nerd-Font-Rahmenzeichen ist.
#[inline]
pub const fn is_box_drawing_char(ch: char) -> bool {
    matches!(
        ch,
        '─' | '│'
            | '┌'
            | '┐'
            | '└'
            | '┘'
            | '╭'
            | '╮'
            | '╰'
            | '╯'
            | '├'
            | '┤'
            | '┬'
            | '┴'
            | '┼'
    )
}

/// Rendert ein Unicode-Rahmenzeichen nahtlos Kante-zu-Kante über die volle `cell_w × cell_h`-Zelle
/// (ohne Lücken zwischen benachbarten Zellen auf `12×26`, `24×52`, `10×22` und `20×44 px`).
#[allow(clippy::too_many_arguments)]
fn draw_box_drawing_char(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    ch: char,
    start_x: usize,
    start_y: usize,
    cell_w: usize,
    cell_h: usize,
    fg_rgb: (u8, u8, u8),
    bold: bool,
) -> bool {
    draw_box_drawing_char_clipped(
        sprite_buf,
        sprite_stride_px,
        panel_w,
        panel_h,
        ch,
        start_x,
        start_y as i32,
        0,
        panel_h,
        cell_w,
        cell_h,
        fg_rgb,
        bold,
    )
}

/// Wie [`draw_box_drawing_char`], jedoch mit vorzeichenbehaftetem `start_y` und vertikalem Clipping
/// `[clip_y_min..clip_y_max)` für Subpixel-Smooth-Scrolling.
#[allow(clippy::too_many_arguments)]
fn draw_box_drawing_char_clipped(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    ch: char,
    start_x: usize,
    start_y: i32,
    clip_y_min: usize,
    clip_y_max: usize,
    cell_w: usize,
    cell_h: usize,
    fg_rgb: (u8, u8, u8),
    bold: bool,
) -> bool {
    if !is_box_drawing_char(ch) {
        return false;
    }
    let key_rgb = ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let cw = cell_w as f32;
    let ch_f = cell_h as f32;
    let cx = cw * 0.5;
    let cy = ch_f * 0.5;
    // Strichstärke proportional zur Zellgröße (~1,2 px Non-Retina / ~2,4 px Retina).
    let stroke_r = (cw * if bold { 0.095 } else { 0.062 }).max(0.65);
    let corner_r = (cw * 0.42).max(2.0);
    let y_start = start_y.max(clip_y_min as i32);
    let y_end = (start_y + cell_h as i32).min(clip_y_max.min(panel_h) as i32);
    if y_start >= y_end {
        return true;
    }
    let x_end = (start_x + cell_w).min(panel_w);

    for py_i in y_start..y_end {
        let py_abs = py_i as usize;
        let ly = (py_i - start_y) as f32 + 0.5;
        let row = py_abs * sprite_stride_px;
        for px_abs in start_x..x_end {
            let idx = row + px_abs;
            if idx >= sprite_buf.len() {
                continue;
            }
            let lx = (px_abs - start_x) as f32 + 0.5;
            let dx = lx - cx;
            let dy = ly - cy;
            let adx = if dx < 0.0 { -dx } else { dx };
            let ady = if dy < 0.0 { -dy } else { dy };

            let dist = match ch {
                '─' => ady,
                '│' => adx,
                '┼' => adx.min(ady),
                '├' => adx.min(if lx >= cx - stroke_r { ady } else { 999.0 }),
                '┤' => adx.min(if lx <= cx + stroke_r { ady } else { 999.0 }),
                '┬' => ady.min(if ly >= cy - stroke_r { adx } else { 999.0 }),
                '┴' => ady.min(if ly <= cy + stroke_r { adx } else { 999.0 }),
                '┌' => {
                    let dh = if lx >= cx - stroke_r { ady } else { 999.0 };
                    let dv = if ly >= cy - stroke_r { adx } else { 999.0 };
                    dh.min(dv)
                }
                '┐' => {
                    let dh = if lx <= cx + stroke_r { ady } else { 999.0 };
                    let dv = if ly >= cy - stroke_r { adx } else { 999.0 };
                    dh.min(dv)
                }
                '└' => {
                    let dh = if lx >= cx - stroke_r { ady } else { 999.0 };
                    let dv = if ly <= cy + stroke_r { adx } else { 999.0 };
                    dh.min(dv)
                }
                '┘' => {
                    let dh = if lx <= cx + stroke_r { ady } else { 999.0 };
                    let dv = if ly <= cy + stroke_r { adx } else { 999.0 };
                    dh.min(dv)
                }
                // Abgerundete Ecken: Viertelkreisbogen + gerade Verlängerungen bis exakt an den Zellrand!
                '╭' => {
                    let ox = cx + corner_r;
                    let oy = cy + corner_r;
                    if lx <= ox && ly <= oy {
                        let rx = lx - ox;
                        let ry = ly - oy;
                        let d_arc = sqrt_f32(rx * rx + ry * ry) - corner_r;
                        if d_arc < 0.0 {
                            -d_arc
                        } else {
                            d_arc
                        }
                    } else if lx > ox && ly <= oy {
                        ady
                    } else if lx <= ox && ly > oy {
                        adx
                    } else {
                        999.0
                    }
                }
                '╮' => {
                    let ox = cx - corner_r;
                    let oy = cy + corner_r;
                    if lx >= ox && ly <= oy {
                        let rx = lx - ox;
                        let ry = ly - oy;
                        let d_arc = sqrt_f32(rx * rx + ry * ry) - corner_r;
                        if d_arc < 0.0 {
                            -d_arc
                        } else {
                            d_arc
                        }
                    } else if lx < ox && ly <= oy {
                        ady
                    } else if lx >= ox && ly > oy {
                        adx
                    } else {
                        999.0
                    }
                }
                '╰' => {
                    let ox = cx + corner_r;
                    let oy = cy - corner_r;
                    if lx <= ox && ly >= oy {
                        let rx = lx - ox;
                        let ry = ly - oy;
                        let d_arc = sqrt_f32(rx * rx + ry * ry) - corner_r;
                        if d_arc < 0.0 {
                            -d_arc
                        } else {
                            d_arc
                        }
                    } else if lx > ox && ly >= oy {
                        ady
                    } else if lx <= ox && ly < oy {
                        adx
                    } else {
                        999.0
                    }
                }
                '╯' => {
                    let ox = cx - corner_r;
                    let oy = cy - corner_r;
                    if lx >= ox && ly >= oy {
                        let rx = lx - ox;
                        let ry = ly - oy;
                        let d_arc = sqrt_f32(rx * rx + ry * ry) - corner_r;
                        if d_arc < 0.0 {
                            -d_arc
                        } else {
                            d_arc
                        }
                    } else if lx < ox && ly >= oy {
                        ady
                    } else if lx >= ox && ly < oy {
                        adx
                    } else {
                        999.0
                    }
                }
                _ => 999.0,
            };

            let cov = clamp_f32(stroke_r + 0.5 - dist, 0.0, 1.0);
            if cov <= 0.01 {
                continue;
            }
            let bg = sprite_buf[idx];
            let inv = 1.0 - cov;
            let r = (fg_rgb.0 as f32 * cov + ((bg >> 16) & 0xFF) as f32 * inv + 0.5) as u32;
            let g = (fg_rgb.1 as f32 * cov + ((bg >> 8) & 0xFF) as f32 * inv + 0.5) as u32;
            let b = (fg_rgb.2 as f32 * cov + (bg & 0xFF) as f32 * inv + 0.5) as u32;
            let mut packed = (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
            if packed == key_rgb {
                packed ^= 1;
            }
            sprite_buf[idx] = packed;
        }
    }
    true
}

impl GlyphAtlas {
    /// Erzeugt einen leeren Standard-Atlas-Header (`15 pt`) ohne Heap-Allokation.
    pub const fn empty() -> Self {
        Self::empty_with_metrics(AtlasMetrics::NORMAL)
    }

    /// Erzeugt einen leeren Atlas-Header mit parametrisierter Zell-/Atlas-Geometrie.
    pub const fn empty_with_metrics(metrics: AtlasMetrics) -> Self {
        Self {
            data: Vec::new(),
            metrics,
            dynamic_slots: BTreeMap::new(),
            next_dynamic_slot: DYNAMIC_SLOT_START,
            initialized: false,
        }
    }

    #[inline]
    pub const fn cell_w(&self) -> usize {
        self.metrics.cell_w
    }

    #[inline]
    pub const fn cell_h(&self) -> usize {
        self.metrics.cell_h
    }

    #[allow(dead_code)]
    #[inline]
    pub const fn metrics(&self) -> AtlasMetrics {
        self.metrics
    }

    /// Alloziert den `RG8Unorm`-Pixelpuffer einmalig nach `mm::init()` (bevorzugt `ZoneNormal`).
    #[inline(never)]
    pub fn allocate_storage(&mut self) -> bool {
        let needed = self.metrics.atlas_w * self.metrics.atlas_h;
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
                'Σ' => Some(ASCII_COUNT + 11),
                'Ω' => Some(ASCII_COUNT + 12),
                'Ϝ' => Some(ASCII_COUNT + 13),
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
        if self.next_dynamic_slot >= self.metrics.max_slots() {
            return None;
        }
        let slot = self.next_dynamic_slot;
        self.next_dynamic_slot += 1;
        self.dynamic_slots.insert((ch, bold), slot);
        Some(slot)
    }

    /// Rasterisiert alle `106` festen Glyphen (`0x20..=0x7E` + `§ ° µ Ä Ö Ü ß ä ö ü €`)
    /// live aus dem geladenen [`GLOBAL_FONT_SET`] (`jetbrains-mono.fgf` → `boot.fgf` → `.notdef`)
    /// in den `RG8Unorm`-Atlas (`Regular` + `Bold`).
    /// `on_slice` wird regelmäßig aufgerufen, damit der Audio-Ring-DMA auf Retina-Macs
    /// (z. B. A1425) während des Backens niemals leerläuft.
    #[inline(never)]
    pub fn bake_ascii_with_pump<F: FnMut()>(&mut self, scale: f32, mut on_slice: F) {
        if self.initialized || !self.allocate_storage() {
            return;
        }
        let m = self.metrics;
        let slot_w = m.slot_w();
        let slot_h = m.slot_h();
        let slots_per_row = m.slots_per_row();
        let bevel_w_px = 1.85 * scale;
        let flat_bold = AtlasMetrics::use_flat_bold(scale >= 1.5);
        // Auf Non-Retina 4×4 SSAA (17 Stufen), auf Retina 2×2 SSAA — exakt wie v0.12.
        let ss = if scale >= 1.5 { 2usize } else { 4usize };

        // Temporäre Rasterpuffer auf dem Heap schonen den 16-KiB-Kernel-Stack.
        let mut cov_tmp = vec![0u8; slot_w * slot_h];
        let mut dist_tmp = vec![0u8; slot_w * slot_h];
        let fset = GLOBAL_FONT_SET.lock();

        for bold in [false, true] {
            let style_flags = if bold { STYLE_BOLD } else { STYLE_REGULAR };
            for g_idx in 0..TOTAL_BAKED_GLYPHS {
                if (g_idx & 7) == 0 {
                    on_slice();
                }
                let cp = if g_idx < ASCII_COUNT {
                    JETBRAINS_FIRST_CHAR as u32 + g_idx as u32
                } else {
                    EXTRA_HOT_CODEPOINTS[g_idx - ASCII_COUNT]
                };
                let slot = if bold {
                    TOTAL_BAKED_GLYPHS + g_idx
                } else {
                    g_idx
                };
                let col = slot % slots_per_row;
                let row = slot / slots_per_row;
                let sx0 = col * slot_w;
                let sy0 = row * slot_h;
                if sy0 + slot_h > m.atlas_h || cp == 0x20 {
                    continue;
                }

                // 1. Live-Rasterung aus `jetbrains-mono.fgf` (Fallback `boot.fgf` -> `.notdef`)
                // direkt in den vollen Slot inkl. Gutter mit 4×4/2×2 SSAA & analytischem Bold.
                cov_tmp.fill(0);
                let _ = fset.rasterize_glyph_into_slot(
                    cp,
                    style_flags,
                    m.cell_w,
                    m.cell_h,
                    m.gutter_px,
                    ss,
                    &mut cov_tmp,
                );

                // 2. Für Bold auf Retina: 2-Pass-Distanzfeld für das G8-Acryl-Meniskus-Höhenfeld.
                if bold && !flat_bold {
                    for i in 0..slot_w * slot_h {
                        dist_tmp[i] = if cov_tmp[i] > 100 { 255 } else { 0 };
                    }
                    for ly in 1..slot_h - 1 {
                        for lx in 1..slot_w - 1 {
                            let idx = ly * slot_w + lx;
                            if dist_tmp[idx] == 0 {
                                continue;
                            }
                            let m_d = dist_tmp[idx - 1]
                                .min(dist_tmp[idx - slot_w])
                                .saturating_add(1);
                            if m_d < dist_tmp[idx] {
                                dist_tmp[idx] = m_d;
                            }
                        }
                    }
                    for ly in (1..slot_h - 1).rev() {
                        for lx in (1..slot_w - 1).rev() {
                            let idx = ly * slot_w + lx;
                            if dist_tmp[idx] == 0 {
                                continue;
                            }
                            let m_d = dist_tmp[idx + 1]
                                .min(dist_tmp[idx + slot_w])
                                .saturating_add(1);
                            if m_d < dist_tmp[idx] {
                                dist_tmp[idx] = m_d;
                            }
                        }
                    }
                }

                // 3. In den 2-Kanal-RG8Unorm-Atlas übernehmen (Flat-Bold bei Non-Retina `scale < 1.5`).
                for ly in 0..slot_h {
                    let a_row = (sy0 + ly) * m.atlas_w + sx0;
                    let s_row = ly * slot_w;
                    for lx in 0..slot_w {
                        let alpha = cov_tmp[s_row + lx];
                        let height = if bold && !flat_bold && alpha > 0 {
                            let d_in =
                                (dist_tmp[s_row + lx] as f32) + (alpha as f32 / 255.0) * 0.45;
                            let t = clamp_f32(d_in / bevel_w_px, 0.0, 1.0);
                            let h_prof = sqrt_f32(t) * (0.94 + 0.06 * t);
                            (h_prof * 255.0 + 0.5).min(255.0) as u8
                        } else {
                            0u8 // Regular und Non-Retina-Bold bleiben strikt flach!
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
        let m = self.metrics;
        if !self.initialized || cell_x >= m.cell_w || cell_y >= m.cell_h {
            return 0;
        }
        let slot = Self::slot_index(ch, bold);
        let slot_w = m.slot_w();
        let slot_h = m.slot_h();
        let slots_per_row = m.slots_per_row();
        let col = slot % slots_per_row;
        let row = slot / slots_per_row;
        let ax = col * slot_w + m.gutter_px + cell_x;
        let ay = row * slot_h + m.gutter_px + cell_y;
        let idx = ay * m.atlas_w + ax;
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
        let m = self.metrics;
        let slot_w = m.slot_w();
        let slot_h = m.slot_h();
        let slots_per_row = m.slots_per_row();
        let mut x = start_x as i32;
        let y = start_y as i32;
        for ch in text.chars() {
            if x >= 0
                && block_glyphs::render_block_glyph_clipped(
                    sprite_buf,
                    sprite_stride_px,
                    panel_h,
                    x as usize,
                    start_y,
                    m.cell_w,
                    m.cell_h,
                    0,
                    panel_h,
                    ch,
                    fg_rgb,
                )
            {
                x += m.cell_w as i32;
                continue;
            }
            if x >= 0
                && draw_box_drawing_char(
                    sprite_buf,
                    sprite_stride_px,
                    panel_w,
                    panel_h,
                    ch,
                    x as usize,
                    start_y,
                    m.cell_w,
                    m.cell_h,
                    fg_rgb,
                    bold,
                )
            {
                x += m.cell_w as i32;
                continue;
            }
            if Self::glyph_index(ch).is_some() {
                let slot = Self::slot_index(ch, bold);
                let col = slot % slots_per_row;
                let row = slot / slots_per_row;
                shade_acrylic_glyph_cell(
                    sprite_buf,
                    sprite_stride_px,
                    panel_w,
                    panel_h,
                    &self.data,
                    m.atlas_w,
                    col * slot_w,
                    row * slot_h,
                    slot_w,
                    slot_h,
                    x - m.gutter_px as i32,
                    y - m.gutter_px as i32,
                    fg_rgb,
                    bold,
                    light,
                    scale,
                );
            } else {
                let mut dyn_cache = DYNAMIC_GLYPH_OVERLAY.lock();
                let (rg8, dw, dh) =
                    dyn_cache.get_or_rasterize(ch, bold, m.cell_w, m.cell_h, m.gutter_px, scale);
                shade_acrylic_glyph_cell(
                    sprite_buf,
                    sprite_stride_px,
                    panel_w,
                    panel_h,
                    rg8,
                    dw,
                    0,
                    0,
                    dw,
                    dh,
                    x - m.gutter_px as i32,
                    y - m.gutter_px as i32,
                    fg_rgb,
                    bold,
                    light,
                    scale,
                );
            }
            x += m.cell_w as i32;
        }
    }

    /// Zeichnet ein einzelnes gestyltes Monospace-Zeichen (inkl. optionalem ANSI-Hintergrund
    /// und nahtloser Kante-zu-Kante-Rahmenzeichen).
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn draw_styled_char(
        &self,
        sprite_buf: &mut [u32],
        sprite_stride_px: usize,
        panel_w: usize,
        panel_h: usize,
        ch: char,
        start_x: usize,
        start_y: usize,
        fg_rgb: (u8, u8, u8),
        bg_rgb: Option<(u8, u8, u8)>,
        bold: bool,
        light: &LightingRig,
        scale: f32,
    ) {
        self.draw_styled_char_clipped(
            sprite_buf,
            sprite_stride_px,
            panel_w,
            panel_h,
            ch,
            start_x,
            start_y as i32,
            0,
            panel_h,
            fg_rgb,
            bg_rgb,
            bold,
            light,
            scale,
        );
    }

    /// Wie [`Self::draw_styled_char`], jedoch mit vorzeichenbehaftetem `start_y` und vertikalem
    /// Clipping-Fenster `[clip_y_min..clip_y_max)` für fließendes Subpixel-Scrollen.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_styled_char_clipped(
        &self,
        sprite_buf: &mut [u32],
        sprite_stride_px: usize,
        panel_w: usize,
        panel_h: usize,
        ch: char,
        start_x: usize,
        start_y: i32,
        clip_y_min: usize,
        clip_y_max: usize,
        fg_rgb: (u8, u8, u8),
        bg_rgb: Option<(u8, u8, u8)>,
        bold: bool,
        light: &LightingRig,
        scale: f32,
    ) {
        let m = self.metrics;
        let y_max = clip_y_max.min(panel_h);
        if clip_y_min >= y_max {
            return;
        }
        if let Some(bg) = bg_rgb {
            let key_rgb = ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
            let mut packed = ((bg.0 as u32) << 16) | ((bg.1 as u32) << 8) | (bg.2 as u32);
            if packed == key_rgb {
                packed ^= 1;
            }
            let y_start = start_y.max(clip_y_min as i32);
            let y_end = (start_y + m.cell_h as i32).min(y_max as i32);
            let x_end = (start_x + m.cell_w).min(panel_w);
            if y_start < y_end {
                for py_i in y_start..y_end {
                    let row = (py_i as usize) * sprite_stride_px;
                    for px in start_x..x_end {
                        let idx = row + px;
                        if idx < sprite_buf.len() {
                            sprite_buf[idx] = packed;
                        }
                    }
                }
            }
        }
        if ch == ' ' {
            return;
        }
        if start_y >= 0
            && block_glyphs::render_block_glyph_clipped(
                sprite_buf,
                sprite_stride_px,
                panel_h,
                start_x,
                start_y as usize,
                m.cell_w,
                m.cell_h,
                clip_y_min,
                y_max,
                ch,
                fg_rgb,
            )
        {
            return;
        }
        if draw_box_drawing_char_clipped(
            sprite_buf,
            sprite_stride_px,
            panel_w,
            panel_h,
            ch,
            start_x,
            start_y,
            clip_y_min,
            y_max,
            m.cell_w,
            m.cell_h,
            fg_rgb,
            bold,
        ) {
            return;
        }
        if Self::glyph_index(ch).is_some() {
            let slot = Self::slot_index(ch, bold);
            let slot_w = m.slot_w();
            let slot_h = m.slot_h();
            let slots_per_row = m.slots_per_row();
            let col = slot % slots_per_row;
            let row = slot / slots_per_row;
            shade_acrylic_glyph_cell_clipped(
                sprite_buf,
                sprite_stride_px,
                panel_w,
                panel_h,
                &self.data,
                m.atlas_w,
                col * slot_w,
                row * slot_h,
                slot_w,
                slot_h,
                start_x as i32 - m.gutter_px as i32,
                start_y - m.gutter_px as i32,
                clip_y_min,
                y_max,
                fg_rgb,
                bold,
                light,
                scale,
            );
        } else {
            let mut dyn_cache = DYNAMIC_GLYPH_OVERLAY.lock();
            let (rg8, dw, dh) =
                dyn_cache.get_or_rasterize(ch, bold, m.cell_w, m.cell_h, m.gutter_px, scale);
            shade_acrylic_glyph_cell_clipped(
                sprite_buf,
                sprite_stride_px,
                panel_w,
                panel_h,
                rg8,
                dw,
                0,
                0,
                dw,
                dh,
                start_x as i32 - m.gutter_px as i32,
                start_y - m.gutter_px as i32,
                clip_y_min,
                y_max,
                fg_rgb,
                bold,
                light,
                scale,
            );
        }
    }

    /// Zeichnet einen horizontalen Ausschnitt einer ANSI-gestylten [`crate::tty::TtyLine`]
    /// ab Zeichenindex `start_char` (bis maximal `max_cols` Zellen).
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_tty_line_slice(
        &self,
        sprite_buf: &mut [u32],
        sprite_stride_px: usize,
        panel_w: usize,
        panel_h: usize,
        line: &crate::tty::TtyLine,
        start_char: usize,
        max_cols: usize,
        start_x: usize,
        start_y: usize,
        light: &LightingRig,
        scale: f32,
    ) {
        self.draw_tty_line_slice_clipped(
            sprite_buf,
            sprite_stride_px,
            panel_w,
            panel_h,
            line,
            start_char,
            max_cols,
            start_x,
            start_y as i32,
            0,
            panel_h,
            light,
            scale,
        );
    }

    /// Wie [`Self::draw_tty_line_slice`], jedoch mit vorzeichenbehaftetem `start_y` und vertikalem
    /// Clipping-Fenster `[clip_y_min..clip_y_max)` für 120-Hz-Subpixel-Smooth-Scrolling.
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_tty_line_slice_clipped(
        &self,
        sprite_buf: &mut [u32],
        sprite_stride_px: usize,
        panel_w: usize,
        panel_h: usize,
        line: &crate::tty::TtyLine,
        start_char: usize,
        max_cols: usize,
        start_x: usize,
        start_y: i32,
        clip_y_min: usize,
        clip_y_max: usize,
        light: &LightingRig,
        scale: f32,
    ) {
        let cell_w = self.metrics.cell_w;
        for (col, (idx, ch)) in line
            .as_str()
            .chars()
            .enumerate()
            .skip(start_char)
            .take(max_cols)
            .enumerate()
        {
            let st = line.style_at_char(idx).resolve();
            self.draw_styled_char_clipped(
                sprite_buf,
                sprite_stride_px,
                panel_w,
                panel_h,
                ch,
                start_x + col * cell_w,
                start_y,
                clip_y_min,
                clip_y_max,
                st.fg,
                st.bg,
                st.bold,
                light,
                scale,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_slot_allocation_preserves_ascii_fastpath() {
        let mut atlas = GlyphAtlas::empty();
        assert_eq!(TOTAL_BAKED_GLYPHS, 109);
        assert_eq!(DYNAMIC_SLOT_START, 218);
        // ASCII 0x20..=0x7E + 14 Sonder-/Markenzeichen nutzen den direkten O(1)-Bereich 0..218.
        assert_eq!(atlas.lookup_or_reserve_slot(' ', false), Some(0));
        assert_eq!(atlas.lookup_or_reserve_slot('A', false), Some(33));
        assert_eq!(atlas.lookup_or_reserve_slot('~', false), Some(94));
        assert_eq!(atlas.lookup_or_reserve_slot('§', false), Some(95));
        assert_eq!(atlas.lookup_or_reserve_slot('ß', false), Some(101));
        assert_eq!(atlas.lookup_or_reserve_slot('ä', false), Some(102));
        assert_eq!(atlas.lookup_or_reserve_slot('€', false), Some(105));
        assert_eq!(atlas.lookup_or_reserve_slot('Σ', false), Some(106));
        assert_eq!(atlas.lookup_or_reserve_slot('Ω', false), Some(107));
        assert_eq!(atlas.lookup_or_reserve_slot('Ϝ', false), Some(108));
        assert_eq!(atlas.lookup_or_reserve_slot(' ', true), Some(109));
        assert_eq!(atlas.lookup_or_reserve_slot('~', true), Some(203));
        assert_eq!(atlas.lookup_or_reserve_slot('ß', true), Some(210));
        assert_eq!(atlas.lookup_or_reserve_slot('ä', true), Some(211));
        assert_eq!(atlas.lookup_or_reserve_slot('€', true), Some(214));
        assert_eq!(atlas.lookup_or_reserve_slot('Ϝ', true), Some(217));

        // Weitere Unicode-Zeichen erhalten dynamische Slots ab DYNAMIC_SLOT_START (218).
        let s_delta = atlas.lookup_or_reserve_slot('Δ', false);
        let s_pi = atlas.lookup_or_reserve_slot('Π', false);
        let s_delta_bold = atlas.lookup_or_reserve_slot('Δ', true);
        assert_eq!(s_delta, Some(DYNAMIC_SLOT_START));
        assert_eq!(s_pi, Some(DYNAMIC_SLOT_START + 1));
        assert_eq!(s_delta_bold, Some(DYNAMIC_SLOT_START + 2));
        // Wiederholter Zugriff liefert denselben gecachten Slot.
        assert_eq!(atlas.lookup_or_reserve_slot('Δ', false), s_delta);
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

    #[test]
    fn compact_atlas_fits_all_baked_glyphs_and_box_chars_touch_edges() {
        assert!(AtlasMetrics::COMPACT.max_slots() > DYNAMIC_SLOT_START);
        assert_eq!(
            AtlasMetrics::COMPACT.cell_w + 2,
            AtlasMetrics::NORMAL.cell_w
        );
        assert_eq!(
            AtlasMetrics::COMPACT.cell_h + 4,
            AtlasMetrics::NORMAL.cell_h
        );

        for m in [AtlasMetrics::NORMAL, AtlasMetrics::COMPACT] {
            let mut buf = vec![0u32; m.cell_w * m.cell_h];
            // Horizontale Linie muss linke UND rechte Zellkante berühren.
            assert!(draw_box_drawing_char(
                &mut buf,
                m.cell_w,
                m.cell_w,
                m.cell_h,
                '─',
                0,
                0,
                m.cell_w,
                m.cell_h,
                (0xE0, 0x90, 0x50),
                false,
            ));
            let mid_y = m.cell_h / 2;
            assert!(buf[mid_y * m.cell_w] != 0);
            assert!(buf[mid_y * m.cell_w + m.cell_w - 1] != 0);

            // Vertikale Linie muss obere UND untere Zellkante berühren.
            buf.fill(0);
            assert!(draw_box_drawing_char(
                &mut buf,
                m.cell_w,
                m.cell_w,
                m.cell_h,
                '│',
                0,
                0,
                m.cell_w,
                m.cell_h,
                (0xE0, 0x90, 0x50),
                false,
            ));
            let mid_x = m.cell_w / 2;
            assert!(buf[mid_x] != 0);
            assert!(buf[(m.cell_h - 1) * m.cell_w + mid_x] != 0);

            // Abgerundete Ecke '╭' berührt rechte und untere Zellkante.
            buf.fill(0);
            assert!(draw_box_drawing_char(
                &mut buf,
                m.cell_w,
                m.cell_w,
                m.cell_h,
                '╭',
                0,
                0,
                m.cell_w,
                m.cell_h,
                (0xE0, 0x90, 0x50),
                false,
            ));
            assert!(buf[mid_y * m.cell_w + m.cell_w - 1] != 0);
            assert!(buf[(m.cell_h - 1) * m.cell_w + mid_x] != 0);
        }
    }

    #[test]
    fn non_retina_fullscreen_keeps_readable_cell_metrics_and_flat_bold() {
        // Non-Retina (1280x800, is_retina = false): Fullscreen behält NORMAL & Flat-Bold!
        assert_eq!(AtlasMetrics::for_mode(true, false), AtlasMetrics::NORMAL);
        assert_eq!(AtlasMetrics::for_mode(false, false), AtlasMetrics::NORMAL);
        assert!(AtlasMetrics::use_flat_bold(false));

        // Retina (2560x1600, is_retina = true): Fullscreen nutzt COMPACT & 3D-Impasto-Bold.
        assert_eq!(AtlasMetrics::for_mode(true, true), AtlasMetrics::COMPACT);
        assert_eq!(AtlasMetrics::for_mode(false, true), AtlasMetrics::NORMAL);
        assert!(!AtlasMetrics::use_flat_bold(true));
    }
}
