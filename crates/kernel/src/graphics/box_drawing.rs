//! Prozeduraler Kante-zu-Kante-Renderer für Unicode-Rahmenzeichen (`U+2500..=U+257F`).
//!
//! Wird sowohl vom Live-HUD-Viewport (`graphics::atlas`) als auch vom `FeTerm`-Zellraster
//! (`feterm::render`) gemeinsam genutzt (`0 B` zusätzlicher Atlas-RAM).
//!
//! Mit `capped_vertical = true` (`SGR 53` Overline / Capped-Span) werden nur die vertikalen
//! Schenkel von `│`, `├`, `┤`, `┼` oben und unten gekürzt (`inset_y = (cell_h * 3) / 16`),
//! damit untereinanderliegende `bootchart`-Balken (`│`, `├┤`, `├─┤`) nicht vertikal
//! verschmelzen, während der Außenrahmen (`capped_vertical = false`) lückenlos schließt.

#![forbid(unsafe_code)]

use crate::graphics::block_glyphs::ClipSurface;

/// Prüft, ob `ch` ein unterstütztes Unicode-Rahmenzeichen ist.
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
            | '╵'
            | '╷'
    )
}

/// Kompakter `#![no_std]`-`sqrtf`-Ersatz (Newton-Raphson).
#[inline]
fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut g = x * 0.5;
    if g < 1.0 {
        g = 1.0;
    }
    let mut i = 0;
    while i < 5 {
        g = 0.5 * (g + x / g);
        i += 1;
    }
    g
}

#[inline]
fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// Sprite-Color-Key (identisch zu `ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY`).
const SPRITE_COLOR_KEY_RGB: u32 = 0x00FF_00FF;

/// Schützt vor versehentlicher Transparenz auf dem Sprite-Color-Key (`0x00FF_00FF`).
#[inline]
pub const fn sanitize_sprite_rgb(packed: u32) -> u32 {
    let rgb = packed & 0x00FF_FFFF;
    if rgb == SPRITE_COLOR_KEY_RGB {
        rgb ^ 1
    } else {
        rgb
    }
}

#[inline]
const fn lerp_channel(a: u8, b: u8, t: i32) -> u8 {
    let ai = a as i32;
    let bi = b as i32;
    let v = ai + ((bi - ai) * t) / 256;
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

/// Berechnet die Pixel-Hintergrundfarbe für einen zellsegmentierten Lineargradienten
/// (`[c0 -> c1]`, leichter ~15°-Metallic-Winkel passend zu `assets/icons.webp`).
#[inline]
pub const fn cell_gradient_rgb(
    c0: (u8, u8, u8),
    c1: (u8, u8, u8),
    lx: usize,
    ly: usize,
    cell_w: usize,
    cell_h: usize,
) -> (u8, u8, u8) {
    if cell_w == 0 || cell_h == 0 {
        return c0;
    }
    let num = (lx * 3 + (ly * cell_w) / cell_h) * 256;
    let den = 4 * cell_w;
    let t_raw = num / den;
    let t = if t_raw > 256 { 256 } else { t_raw } as i32;
    (
        lerp_channel(c0.0, c1.0, t),
        lerp_channel(c0.1, c1.1, t),
        lerp_channel(c0.2, c1.2, t),
    )
}

/// Gebündelte Zeichenparameter für `draw_box_drawing_char_clipped`.
#[derive(Clone, Copy, Debug)]
pub struct BoxGlyphParams {
    pub ch: char,
    pub start_x: usize,
    pub start_y: i32,
    pub cell_w: usize,
    pub cell_h: usize,
    pub fg_rgb: (u8, u8, u8),
    pub bold: bool,
    pub capped_vertical: bool,
}

/// Rendert ein Unicode-Rahmenzeichen nahtlos Kante-zu-Kante über die volle `cell_w × cell_h`-Zelle
/// in eine [`ClipSurface`] mit vertikalem Clipping `[surf.clip_y_min..surf.clip_y_max)` und optional
/// gekappten Vertikalschenkeln (`capped_vertical`).
pub fn draw_box_drawing_char_clipped(surf: &mut ClipSurface<'_>, p: BoxGlyphParams) -> bool {
    if !is_box_drawing_char(p.ch) || p.cell_w == 0 || p.cell_h == 0 || surf.stride == 0 {
        return false;
    }
    let cw = p.cell_w as f32;
    let ch_f = p.cell_h as f32;
    let cx = cw * 0.5;
    let cy = ch_f * 0.5;
    // Strichstärke proportional zur Zellgröße (~1,2 px Non-Retina / ~2,4 px Retina).
    let stroke_r = (cw * if p.bold { 0.095 } else { 0.062 }).max(0.65);
    let corner_r = (cw * 0.42).max(2.0);
    let inset_y = if p.capped_vertical {
        ((p.cell_h * 3) / 16) as f32
    } else {
        0.0
    };
    let y_start = p.start_y.max(surf.clip_y_min as i32);
    let y_end = (p.start_y + p.cell_h as i32).min(surf.clip_y_max.min(surf.height) as i32);
    if y_start >= y_end || p.start_x >= surf.width {
        return true;
    }
    let x_end = (p.start_x + p.cell_w).min(surf.width).min(surf.stride);

    for py_i in y_start..y_end {
        let py_abs = py_i as usize;
        let ly = (py_i - p.start_y) as f32 + 0.5;
        let in_v_cap = !p.capped_vertical || (ly >= inset_y && ly <= ch_f - inset_y);
        let row = py_abs * surf.stride;
        for px_abs in p.start_x..x_end {
            let idx = row + px_abs;
            if idx >= surf.buf.len() {
                continue;
            }
            let lx = (px_abs - p.start_x) as f32 + 0.5;
            let dx = lx - cx;
            let dy = ly - cy;
            let adx = if dx < 0.0 { -dx } else { dx };
            let ady = if dy < 0.0 { -dy } else { dy };

            let dv_capped = if in_v_cap { adx } else { 999.0 };
            let dist = match p.ch {
                '─' => ady,
                '│' => dv_capped,
                '┼' => dv_capped.min(ady),
                '├' => dv_capped.min(if lx >= cx - stroke_r { ady } else { 999.0 }),
                '┤' => dv_capped.min(if lx <= cx + stroke_r { ady } else { 999.0 }),
                '┬' => ady.min(if ly >= cy - stroke_r && in_v_cap {
                    adx
                } else {
                    999.0
                }),
                '┴' => ady.min(if ly <= cy + stroke_r && in_v_cap {
                    adx
                } else {
                    999.0
                }),
                '╵' => {
                    if ly <= cy + stroke_r && in_v_cap {
                        adx
                    } else {
                        999.0
                    }
                }
                '╷' => {
                    if ly >= cy - stroke_r && in_v_cap {
                        adx
                    } else {
                        999.0
                    }
                }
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
            let bg = surf.buf[idx];
            let inv = 1.0 - cov;
            let r = (p.fg_rgb.0 as f32 * cov + ((bg >> 16) & 0xFF) as f32 * inv + 0.5) as u32;
            let g = (p.fg_rgb.1 as f32 * cov + ((bg >> 8) & 0xFF) as f32 * inv + 0.5) as u32;
            let b = (p.fg_rgb.2 as f32 * cov + (bg & 0xFF) as f32 * inv + 0.5) as u32;
            let packed = (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
            surf.buf[idx] = sanitize_sprite_rgb(packed);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h_pair_joins_seamlessly_without_horizontal_gap() {
        let cw = 12;
        let ch = 26;
        let w = cw * 2;
        let mut buf = [0u32; 24 * 26];
        let base = BoxGlyphParams {
            ch: '├',
            start_x: 0,
            start_y: 0,
            cell_w: cw,
            cell_h: ch,
            fg_rgb: (255, 255, 255),
            bold: false,
            capped_vertical: true,
        };
        let mut surf = ClipSurface::full(&mut buf, w, w, ch);
        assert!(draw_box_drawing_char_clipped(&mut surf, base));
        let mut right = base;
        right.ch = '┤';
        right.start_x = cw;
        assert!(draw_box_drawing_char_clipped(&mut surf, right));
        let mid_y = ch / 2;
        // Direkt an der Zellgrenze (x = 11 und x = 12) darf keine Lücke bestehen.
        assert_ne!(buf[mid_y * w + (cw - 1)], 0);
        assert_ne!(buf[mid_y * w + cw], 0);
    }

    #[test]
    fn capped_vertical_leaves_top_and_bottom_gap() {
        let cw = 12;
        let ch = 26;
        let mut buf = [0u32; 12 * 26];
        let p = BoxGlyphParams {
            ch: '│',
            start_x: 0,
            start_y: 0,
            cell_w: cw,
            cell_h: ch,
            fg_rgb: (255, 255, 255),
            bold: false,
            capped_vertical: true,
        };
        let mut surf = ClipSurface::full(&mut buf, cw, cw, ch);
        assert!(draw_box_drawing_char_clipped(&mut surf, p));
        let cx = cw / 2;
        assert_eq!(buf[cx], 0, "Oberkante muss bei capped_vertical frei sein");
        assert_eq!(
            buf[(ch - 1) * cw + cx],
            0,
            "Unterkante muss bei capped_vertical frei sein"
        );
        assert_ne!(buf[(ch / 2) * cw + cx], 0, "Mitte muss gezeichnet sein");
    }

    #[test]
    fn box_drawing_zero_and_clipped_bounds_never_panics() {
        let mut empty = [];
        let mut surf0 = ClipSurface::full(&mut empty, 0, 0, 0);
        let p0 = BoxGlyphParams {
            ch: '─',
            start_x: 0,
            start_y: 0,
            cell_w: 12,
            cell_h: 26,
            fg_rgb: (255, 255, 255),
            bold: false,
            capped_vertical: false,
        };
        assert!(!draw_box_drawing_char_clipped(&mut surf0, p0));

        let mut buf = [0u32; 12 * 26];
        let mut surf = ClipSurface::new(&mut buf, 12, 12, 26, 20, 26);
        assert!(draw_box_drawing_char_clipped(&mut surf, p0));
        // Horizontale Linie liegt in der Mitte (y = 13), also außerhalb [20..26).
        assert!(buf.iter().all(|&px| px == 0));
    }

    #[test]
    fn cell_gradient_interpolates_smoothly() {
        let left = cell_gradient_rgb((0, 0, 0), (200, 100, 50), 0, 0, 12, 26);
        let right = cell_gradient_rgb((0, 0, 0), (200, 100, 50), 11, 25, 12, 26);
        assert_eq!(left, (0, 0, 0));
        assert!(right.0 > 180 && right.1 > 85 && right.2 > 40);
    }
}
