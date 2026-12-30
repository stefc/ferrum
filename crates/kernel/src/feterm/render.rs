//! Inkrementeller **`FeTerm`-Dirty-Cell-Renderer** (`120 Hz`, `0` VRAM-Reads!).
//!
//! Rendert ausschließlich die gesetzten Bits aus `ScreenBuffer::dirty_cells` (`[u64; 4]` pro Zeile)
//! über `FgfGlyphCache`, `block_glyphs` und optional `HexCellMask` in den RAM-Puffer
//! (`sprite_overlay_buf` / `backbuffer`), inkl. `?2026h`-Synchronized-Output mit Timeout-Guard und
//! kontrastinvertierendem Ember-Cursor (`best_contrast_ink_rgb`).

#![forbid(unsafe_code)]

use crate::graphics::block_glyphs::{
    is_block_glyph, render_block_glyph_clipped, sanitize_sprite_rgb,
};
use crate::graphics::fgf_cache::{
    FgfFontSet, FgfGlyphCache, STYLE_BOLD, STYLE_ITALIC, STYLE_REGULAR, STYLE_WIDE_RIGHT_HALF,
};

use super::grid::{FeTermCell, FeTermGrid};
use super::honeycomb::{HexCellMask, HexOrientation};
use super::style::{
    lerp_oklab_rgba, ATTR_BOLD, ATTR_INVERSE, ATTR_ITALIC, ATTR_STRIKE, ATTR_UNDERLINE_CURLY,
    ATTR_UNDERLINE_SOLID, FILL_GRAD_OKLAB,
};

/// Ember-Cursor-Farbe im Forge-Glass-Theme (`#FFD08A`).
pub const EMBER_CURSOR_RGB: (u8, u8, u8) = (0xFF, 0xD0, 0x8A);

/// Kontraststärkste Textfarbe (Tiefschwarz vs. Reinweiß) zu einer Hintergrund-/Cursorfarbe.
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

/// Ergebnis eines inkrementellen Dirty-Cell-Render-Durchlaufs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirtyRenderStats {
    /// Anzahl tatsächlich neu gerenderter Zellen in diesem Frame.
    pub cells_rendered: usize,
    /// `true`, wenn der Frame wegen aktivem `?2026h` (Synchronized Output) zurückgestellt wurde.
    pub deferred_by_sync: bool,
}

/// Rendert ausschließlich die dirty-markierten Zellen von `grid` in einen `0x00RRGGBB`-RAM-Puffer
/// (`0` VRAM-Reads!).
///
/// - `sync_held_frames`: Anzahl aufeinanderfolgender Frames mit aktivem `?2026h` (bei `>= 12` Frames
///   greift der Timeout-Guard ~100 ms bei 120 Hz, damit kein hängendes Programm das HUD einfriert).
#[allow(clippy::too_many_arguments)]
pub fn render_dirty_cells(
    grid: &mut FeTermGrid,
    font_set: &FgfFontSet,
    cache: &mut FgfGlyphCache,
    hex_mask: Option<&HexCellMask>,
    dst_ram: &mut [u32],
    dst_stride: usize,
    dst_w: usize,
    dst_h: usize,
    origin_x: usize,
    origin_y: usize,
    default_bg: u32,
    sync_held_frames: u32,
) -> DirtyRenderStats {
    if grid.sync_output && sync_held_frames < 12 {
        return DirtyRenderStats {
            cells_rendered: 0,
            deferred_by_sync: true,
        };
    }

    let cw = cache.cell_w;
    let ch = cache.cell_h;
    let cursor_vis = grid.cursor_visible;
    let is_hex = grid.viewport.orient != HexOrientation::Rect;
    let scr_rows = grid.active().rows;
    let scr_cols = grid.active().cols;
    let cur_r = grid.active().cursor_row;
    let cur_c = grid.active().cursor_col;
    let full = grid.active().full_redraw;

    let mut rendered = 0usize;

    for r in 0..scr_rows {
        let bits = grid.active().dirty_cells[r];
        if !full && bits == [0, 0, 0, 0] {
            continue;
        }
        let hex_stagger_x = if is_hex && (r & 1) == 1 { cw / 2 } else { 0 };
        let py_base = origin_y + r * ch;
        if py_base >= dst_h {
            break;
        }
        for c in 0..scr_cols {
            if !full && ((bits[c >> 6] >> (c & 63)) & 1) == 0 {
                continue;
            }
            let px_base = origin_x + hex_stagger_x + c * cw;
            if px_base + cw > dst_w {
                continue;
            }
            let cell = grid.active().cell(r, c);
            let is_cursor = cursor_vis && r == cur_r && c == cur_c;
            render_single_cell(
                cell,
                is_cursor,
                font_set,
                cache,
                if is_hex { hex_mask } else { None },
                dst_ram,
                dst_stride,
                dst_h,
                px_base,
                py_base,
                default_bg,
            );
            rendered += 1;
        }
    }

    grid.active_mut().clear_dirty();
    DirtyRenderStats {
        cells_rendered: rendered,
        deferred_by_sync: false,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_single_cell(
    cell: FeTermCell,
    is_cursor: bool,
    font_set: &FgfFontSet,
    cache: &mut FgfGlyphCache,
    hex_mask: Option<&HexCellMask>,
    dst_ram: &mut [u32],
    dst_stride: usize,
    dst_h: usize,
    px0: usize,
    py0: usize,
    default_bg: u32,
) {
    let cw = cache.cell_w;
    let ch = cache.cell_h;
    let style = cell.style;
    let inverse = (style.attrs & ATTR_INVERSE) != 0;

    let (mut fg_rgb, mut bg_px) = {
        let fg = style.effective_fg();
        let bg = style
            .effective_bg()
            .map(|(r, g, b)| sanitize_sprite_rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32))
            .unwrap_or(default_bg);
        if inverse {
            let bg_t = (
                ((bg >> 16) & 0xFF) as u8,
                ((bg >> 8) & 0xFF) as u8,
                (bg & 0xFF) as u8,
            );
            (
                bg_t,
                sanitize_sprite_rgb(((fg.0 as u32) << 16) | ((fg.1 as u32) << 8) | fg.2 as u32),
            )
        } else {
            (fg, bg)
        }
    };

    if is_cursor {
        bg_px = sanitize_sprite_rgb(
            ((EMBER_CURSOR_RGB.0 as u32) << 16)
                | ((EMBER_CURSOR_RGB.1 as u32) << 8)
                | EMBER_CURSOR_RGB.2 as u32,
        );
        fg_rgb = best_contrast_ink_rgb(EMBER_CURSOR_RGB);
    }

    // 1. Zellhintergrund füllen (optional mit Linear-/OKLab-Gradient oder HEX_CELL_MASK)
    let grad_bg = !is_cursor && style.bg_fill == FILL_GRAD_OKLAB;
    let linear_cell_grad = grad_bg && style.grad_mode == 1;
    for ly in 0..ch {
        let py = py0 + ly;
        if py >= dst_h {
            break;
        }
        let row_bg = if grad_bg && !linear_cell_grad {
            let t = ly as f32 / ch.max(1) as f32;
            let c = lerp_oklab_rgba(style.bg0, style.bg1, t);
            sanitize_sprite_rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32)
        } else {
            bg_px
        };
        let row = py * dst_stride;
        for lx in 0..cw {
            if let Some(hm) = hex_mask {
                if ly < hm.cell_h && lx < hm.cell_w && hm.alpha[ly * hm.cell_w + lx] == 0 {
                    continue;
                }
            }
            let idx = row + px0 + lx;
            if idx < dst_ram.len() {
                dst_ram[idx] = if linear_cell_grad {
                    let c = crate::graphics::box_drawing::cell_gradient_rgb(
                        (style.bg0.r, style.bg0.g, style.bg0.b),
                        (style.bg1.r, style.bg1.g, style.bg1.b),
                        lx,
                        ly,
                        cw,
                        ch,
                    );
                    sanitize_sprite_rgb(((c.0 as u32) << 16) | ((c.1 as u32) << 8) | c.2 as u32)
                } else {
                    row_bg
                };
            }
        }
    }

    // 2. Zeichen / Block-Glyphe / Box-Drawing / FGF-Glyphe zeichnen
    let cp = cell.ch_or_vgid;
    if cp == 0 || cp == b' ' as u32 {
        return;
    }
    if let Some(c_char) = char::from_u32(cp) {
        if is_block_glyph(c_char) {
            let _ = render_block_glyph_clipped(
                dst_ram,
                dst_stride,
                dst_h,
                px0,
                py0,
                cw,
                ch,
                py0,
                py0 + ch,
                c_char,
                fg_rgb,
            );
            return;
        }
        if crate::graphics::box_drawing::is_box_drawing_char(c_char) {
            let _ = crate::graphics::box_drawing::draw_box_drawing_char_clipped(
                dst_ram,
                dst_stride,
                dst_stride,
                dst_h,
                crate::graphics::box_drawing::BoxGlyphParams {
                    ch: c_char,
                    start_x: px0,
                    start_y: py0 as i32,
                    clip_y_min: py0,
                    clip_y_max: py0 + ch,
                    cell_w: cw,
                    cell_h: ch,
                    fg_rgb,
                    bold: (style.attrs & ATTR_BOLD) != 0,
                    capped_vertical: (style.attrs & crate::feterm::ATTR_OVERLINE) != 0,
                },
            );
            return;
        }
    }

    let mut sflags = STYLE_REGULAR;
    if (style.attrs & ATTR_BOLD) != 0 {
        sflags |= STYLE_BOLD;
    }
    if (style.attrs & ATTR_ITALIC) != 0 {
        sflags |= STYLE_ITALIC;
    }
    if cell.is_wide_trail() {
        sflags |= STYLE_WIDE_RIGHT_HALF;
    }

    let hit = cache.get_or_rasterize(font_set, cp, sflags);
    let alpha_buf = cache.slot_alpha(hit.slot_id);
    let grad_fg = !is_cursor && style.fg_fill == FILL_GRAD_OKLAB;

    for ly in 0..ch {
        let py = py0 + ly;
        if py >= dst_h {
            break;
        }
        let line_fg = if grad_fg {
            let t = ly as f32 / ch.max(1) as f32;
            lerp_oklab_rgba(style.fg0, style.fg1, t).to_rgb_tuple()
        } else {
            fg_rgb
        };
        let dst_row = py * dst_stride + px0;
        let src_row = ly * cw;
        for lx in 0..cw {
            let a = alpha_buf[src_row + lx] as u32;
            if a == 0 {
                continue;
            }
            if let Some(hm) = hex_mask {
                if ly < hm.cell_h && lx < hm.cell_w && hm.alpha[ly * hm.cell_w + lx] == 0 {
                    continue;
                }
            }
            let idx = dst_row + lx;
            if idx >= dst_ram.len() {
                continue;
            }
            let bg = dst_ram[idx];
            let inv = 255 - a;
            let r = (((bg >> 16) & 0xFF) * inv + line_fg.0 as u32 * a + 127) / 255;
            let g = (((bg >> 8) & 0xFF) * inv + line_fg.1 as u32 * a + 127) / 255;
            let b = ((bg & 0xFF) * inv + line_fg.2 as u32 * a + 127) / 255;
            dst_ram[idx] = sanitize_sprite_rgb((r << 16) | (g << 8) | b);
        }
    }

    // 3. Dekorationen (Underline Solid / Curly, Strike)
    let deco_px =
        sanitize_sprite_rgb(((fg_rgb.0 as u32) << 16) | ((fg_rgb.1 as u32) << 8) | fg_rgb.2 as u32);
    if (style.attrs & ATTR_UNDERLINE_SOLID) != 0 && ch >= 3 {
        let py = (py0 + ch - 2).min(dst_h.saturating_sub(1));
        for lx in 0..cw {
            let idx = py * dst_stride + px0 + lx;
            if idx < dst_ram.len() {
                dst_ram[idx] = deco_px;
            }
        }
    } else if (style.attrs & ATTR_UNDERLINE_CURLY) != 0 && ch >= 4 {
        let base_y = py0 + ch - 2;
        for lx in 0..cw {
            let dy = match lx & 3 {
                1 => 0usize,
                3 => 2usize,
                _ => 1usize,
            };
            let py = (base_y.saturating_sub(1) + dy).min(dst_h.saturating_sub(1));
            let idx = py * dst_stride + px0 + lx;
            if idx < dst_ram.len() {
                dst_ram[idx] = deco_px;
            }
        }
    }
    if (style.attrs & ATTR_STRIKE) != 0 {
        let py = (py0 + ch / 2).min(dst_h.saturating_sub(1));
        for lx in 0..cw {
            let idx = py * dst_stride + px0 + lx;
            if idx < dst_ram.len() {
                dst_ram[idx] = deco_px;
            }
        }
    }
}
