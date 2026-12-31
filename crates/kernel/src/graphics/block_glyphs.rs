//! Prozeduraler `0-B`-Fastpath-Renderer für Unicode-Block-Elemente (`U+2580..=U+259F`, `[UX-13]` `#59`).
//!
//! Rendert horizontale Achtelblöcke (`▏..█`), vertikale Achtelblöcke (`▁..▇`), Halbblöcke (`▀`, `▐`, `▕`, `▔`),
//! Quadranten (`▖..▟`) und Alpha-Schattierungen (`░` 25 %, `▒` 50 %, `▓` 75 %) direkt pixelgenau
//! ohne Atlas-RAM (`0 B`), mit Subpixel-Scroll-Clipping und `SPRITE_DEFAULT_COLOR_KEY`-Schutz.

#![forbid(unsafe_code)]

/// Color-Key-Sentinel des Sprite-Overlay-Puffers (`#FF00FF`, transparent).
pub const SPRITE_DEFAULT_COLOR_KEY: u32 = 0x00FF_00FF;

/// Prüft, ob `ch` im Unicode-Block-Elements-Bereich (`U+2580..=U+259F`) liegt.
#[inline]
pub const fn is_block_glyph(ch: char) -> bool {
    let c = ch as u32;
    c >= 0x2580 && c <= 0x259F
}

/// Vermeidet zufällige Kollisionen mit [`SPRITE_DEFAULT_COLOR_KEY`] im Sprite-Overlay.
#[inline]
pub const fn sanitize_sprite_rgb(px: u32) -> u32 {
    if (px & 0x00FF_FFFF) == SPRITE_DEFAULT_COLOR_KEY {
        (px & 0xFF00_0000) | 0x00FE_00FF
    } else {
        px
    }
}

#[inline]
fn blend_rgb_alpha(bg_px: u32, fg_rgb: (u8, u8, u8), alpha: u8) -> u32 {
    let a = alpha as u32;
    let inv = 255 - a;
    let br = ((bg_px >> 16) & 0xFF) * inv + fg_rgb.0 as u32 * a;
    let bg = ((bg_px >> 8) & 0xFF) * inv + fg_rgb.1 as u32 * a;
    let bb = (bg_px & 0xFF) * inv + fg_rgb.2 as u32 * a;
    let out = (((br + 127) / 255) << 16) | (((bg + 127) / 255) << 8) | ((bb + 127) / 255);
    sanitize_sprite_rgb(out)
}

/// Berechnet die gefüllte Rechteck-Spannweite `(x0, x1, y0, y1, alpha)` innerhalb `(cell_w, cell_h)`
/// für einen Block-Glyphen `U+2580..=U+259F`.
#[inline]
fn block_rect_and_alpha(
    ch: char,
    cell_w: usize,
    cell_h: usize,
) -> Option<(usize, usize, usize, usize, u8)> {
    let w = cell_w;
    let h = cell_h;
    let frac = |num: usize, den: usize, total: usize| -> usize {
        ((total * num + den / 2) / den).clamp(1, total)
    };
    match ch {
        // Obere Hälfte `▀`
        '\u{2580}' => Some((0, w, 0, frac(1, 2, h), 255)),
        // Untere Achtelblöcke `▁`..`▇` (1/8 .. 7/8 von unten)
        '\u{2581}'..='\u{2587}' => {
            let k = (ch as usize) - 0x2580; // 1..=7
            let bh = frac(k, 8, h);
            Some((0, w, h - bh, h, 255))
        }
        // Vollblock `█`
        '\u{2588}' => Some((0, w, 0, h, 255)),
        // Linke Achtelblöcke `▉` (7/8) .. `▏` (1/8)
        '\u{2589}'..='\u{258F}' => {
            let k = 0x2590 - (ch as usize); // 7..=1
            let bw = frac(k, 8, w);
            Some((0, bw, 0, h, 255))
        }
        // Rechte Hälfte `▐`
        '\u{2590}' => Some((w - frac(1, 2, w), w, 0, h, 255)),
        // Schattierungen `░` (25 %), `▒` (50 %), `▓` (75 %)
        '\u{2591}' => Some((0, w, 0, h, 64)),
        '\u{2592}' => Some((0, w, 0, h, 128)),
        '\u{2593}' => Some((0, w, 0, h, 192)),
        // Oberes Achtel `▔`
        '\u{2594}' => Some((0, w, 0, frac(1, 8, h), 255)),
        // Rechtes Achtel `▕`
        '\u{2595}' => Some((w - frac(1, 8, w), w, 0, h, 255)),
        _ => None,
    }
}

/// Gemeinsamer `8-B`-Referenz-Kontext (`&mut ClipSurface<'_>`) für den prozeduralen
/// Block-, Box-Drawing- und `FeTerm`-Renderer (`[TD-46]` `#77`).
pub struct ClipSurface<'a> {
    /// Ziel-Pixelpuffer (`0x00RRGGBB`).
    pub buf: &'a mut [u32],
    /// Zeilenlänge in Pixeln.
    pub stride: usize,
    /// Sichtbare Panel-Breite in Pixeln (`<= stride`).
    pub width: usize,
    /// Sichtbare Panel-Höhe in Pixeln.
    pub height: usize,
    /// Obere vertikale Clip-Grenze (inklusive).
    pub clip_y_min: usize,
    /// Untere vertikale Clip-Grenze (exklusive).
    pub clip_y_max: usize,
}

impl<'a> ClipSurface<'a> {
    /// Erzeugt eine geclippte Zeichenfläche `[clip_y_min..clip_y_max)`.
    #[inline]
    pub fn new(
        buf: &'a mut [u32],
        stride: usize,
        width: usize,
        height: usize,
        clip_y_min: usize,
        clip_y_max: usize,
    ) -> Self {
        Self {
            buf,
            stride,
            width,
            height,
            clip_y_min,
            clip_y_max: clip_y_max.min(height),
        }
    }

    /// Erzeugt eine ungeclippte Zeichenfläche über die gesamte Höhe `0..height`.
    #[inline]
    pub fn full(buf: &'a mut [u32], stride: usize, width: usize, height: usize) -> Self {
        Self::new(buf, stride, width, height, 0, height)
    }
}

/// Rendert ein Unicode-Block-Element (`U+2580..=U+259F`) direkt in eine [`ClipSurface`]
/// mit vertikalem Scroll-Clipping (`surf.clip_y_min..surf.clip_y_max`).
///
/// Gibt `true` zurück, wenn `ch` als Block-Element gerendert wurde.
pub fn render_block_glyph_clipped(
    surf: &mut ClipSurface<'_>,
    cell_x: usize,
    cell_y: usize,
    cell_w: usize,
    cell_h: usize,
    ch: char,
    fg_rgb: (u8, u8, u8),
) -> bool {
    if !is_block_glyph(ch) || cell_w == 0 || cell_h == 0 || surf.stride == 0 || surf.height == 0 {
        return false;
    }
    let stride = surf.stride;
    let x_lim = surf.width.min(stride);
    let y_min = cell_y.max(surf.clip_y_min);
    let y_max = cell_y
        .saturating_add(cell_h)
        .min(surf.clip_y_max)
        .min(surf.height);
    if y_min >= y_max || cell_x >= x_lim {
        return true;
    }

    if let Some((rx0, rx1, ry0, ry1, alpha)) = block_rect_and_alpha(ch, cell_w, cell_h) {
        let px0 = cell_x.saturating_add(rx0).min(x_lim);
        let px1 = cell_x.saturating_add(rx1).min(x_lim);
        let py0 = cell_y.saturating_add(ry0).max(y_min);
        let py1 = cell_y.saturating_add(ry1).min(y_max);
        let solid = sanitize_sprite_rgb(
            ((fg_rgb.0 as u32) << 16) | ((fg_rgb.1 as u32) << 8) | (fg_rgb.2 as u32),
        );
        for py in py0..py1 {
            let row = py * stride;
            if row + px1 > surf.buf.len() {
                break;
            }
            if alpha == 255 {
                for px in px0..px1 {
                    surf.buf[row + px] = solid;
                }
            } else {
                for px in px0..px1 {
                    surf.buf[row + px] = blend_rgb_alpha(surf.buf[row + px], fg_rgb, alpha);
                }
            }
        }
        return true;
    }

    // Quadranten `▖..▟` (`U+2596..=U+259F`): 4-Bit-Maske (TL=1, TR=2, BL=4, BR=8)
    let quad_mask: u8 = match ch {
        '\u{2596}' => 0b0100, // ▖ BL
        '\u{2597}' => 0b1000, // ▗ BR
        '\u{2598}' => 0b0001, // ▘ TL
        '\u{2599}' => 0b1101, // ▙ TL+BL+BR
        '\u{259A}' => 0b1001, // ▚ TL+BR
        '\u{259B}' => 0b0111, // ▛ TL+TR+BL
        '\u{259C}' => 0b1011, // ▜ TL+TR+BR
        '\u{259D}' => 0b0010, // ▝ TR
        '\u{259E}' => 0b0110, // ▞ TR+BL
        '\u{259F}' => 0b1110, // ▟ TR+BL+BR
        _ => return false,
    };
    let hw = cell_w / 2;
    let hh = cell_h / 2;
    let solid = sanitize_sprite_rgb(
        ((fg_rgb.0 as u32) << 16) | ((fg_rgb.1 as u32) << 8) | (fg_rgb.2 as u32),
    );
    let rects = [
        (0, hw, 0, hh),
        (hw, cell_w, 0, hh),
        (0, hw, hh, cell_h),
        (hw, cell_w, hh, cell_h),
    ];
    for (bit, &(rx0, rx1, ry0, ry1)) in rects.iter().enumerate() {
        if ((quad_mask >> bit) & 1) == 0 {
            continue;
        }
        let px0 = cell_x.saturating_add(rx0).min(x_lim);
        let px1 = cell_x.saturating_add(rx1).min(x_lim);
        let py0 = cell_y.saturating_add(ry0).max(y_min);
        let py1 = cell_y.saturating_add(ry1).min(y_max);
        for py in py0..py1 {
            let row = py * stride;
            if row + px1 > surf.buf.len() {
                break;
            }
            for px in px0..px1 {
                surf.buf[row + px] = solid;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn renders_eighth_blocks_and_shades_across_all_four_metrics_without_colorkey_collision() {
        let metrics = [(12usize, 26usize), (24, 52), (10, 22), (20, 44)];
        let eighths = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

        for &(cw, ch) in &metrics {
            let mut prev_count = 0usize;
            for &gl in &eighths {
                let mut fb = vec![0x0010_1418u32; cw * ch];
                let mut surf = ClipSurface::full(&mut fb, cw, cw, ch);
                assert!(render_block_glyph_clipped(
                    &mut surf,
                    0,
                    0,
                    cw,
                    ch,
                    gl,
                    (0xFF, 0x00, 0xFF), // Absichtlich exakt Color-Key!
                ));
                // Color-Key darf niemals unbereinigt im Zielpuffer landen!
                assert!(fb
                    .iter()
                    .all(|&p| (p & 0x00FF_FFFF) != SPRITE_DEFAULT_COLOR_KEY));
                let filled = fb.iter().filter(|&&p| p != 0x0010_1418).count();
                assert!(filled >= prev_count && filled > 0);
                prev_count = filled;
            }
            assert_eq!(prev_count, cw * ch);

            // Schattierungen ░ (25 %) < ▒ (50 %) < ▓ (75 %)
            let mut lums = [0u32; 3];
            for (i, &sh) in ['░', '▒', '▓'].iter().enumerate() {
                let mut fb = vec![0x0000_0000u32; cw * ch];
                let mut surf = ClipSurface::full(&mut fb, cw, cw, ch);
                assert!(render_block_glyph_clipped(
                    &mut surf,
                    0,
                    0,
                    cw,
                    ch,
                    sh,
                    (200, 200, 200),
                ));
                lums[i] = fb[0] & 0xFF;
            }
            assert!(lums[0] < lums[1] && lums[1] < lums[2]);

            // Clipping respektiert obere/untere Grenzen exakt
            let mut fb_clip = vec![0x0000_0000u32; cw * ch];
            let mut surf = ClipSurface::new(&mut fb_clip, cw, cw, ch, 4, ch - 4);
            assert!(render_block_glyph_clipped(
                &mut surf,
                0,
                0,
                cw,
                ch,
                '█',
                (255, 128, 64),
            ));
            assert_eq!(fb_clip[0], 0);
            assert_eq!(fb_clip[(ch - 1) * cw], 0);
            assert_ne!(fb_clip[4 * cw], 0);
        }
    }

    #[test]
    fn clip_surface_zero_and_out_of_bounds_never_panics() {
        let mut empty = [];
        let mut surf0 = ClipSurface::full(&mut empty, 0, 0, 0);
        assert!(!render_block_glyph_clipped(
            &mut surf0,
            0,
            0,
            12,
            26,
            '█',
            (255, 255, 255)
        ));

        let mut fb = vec![0u32; 16 * 16];
        let mut surf = ClipSurface::new(&mut fb, 16, 8, 16, 10, 6);
        assert!(render_block_glyph_clipped(
            &mut surf,
            0,
            0,
            12,
            16,
            '█',
            (255, 255, 255)
        ));
        assert!(fb.iter().all(|&p| p == 0));

        let mut surf_edge = ClipSurface::full(&mut fb, 16, 8, 16);
        assert!(render_block_glyph_clipped(
            &mut surf_edge,
            10,
            0,
            12,
            16,
            '█',
            (255, 255, 255)
        ));
        assert!(fb.iter().all(|&p| p == 0));
    }
}
