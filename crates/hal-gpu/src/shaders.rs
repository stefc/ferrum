//! Software-Fragment-Shader für die `SpriteOverlay Plane` (`FS_SMOKED_PAPER_GLASS`).
//!
//! Alle Shader arbeiten **100 % ohne VRAM-Reads** (Hintergrund kommt aus dem
//! RAM-`backbuffer` von `BootScreenRenderer`).

use ferrum_common::{FramebufferInfo, PixelFormat};

use crate::lighting::LightingRig;
use crate::math::{clamp_f32, max_f32, sdf_apple_squircle_euclid, sqrt_f32};
use crate::planes::SPRITE_DEFAULT_COLOR_KEY;

/// Deterministische matte Büttenpapier-Mikrokörnung in `[-0.012, +0.012]`.
#[inline]
pub fn paper_grain(x: usize, y: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B9) ^ (y as u32).wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    let u = (h & 0xFFFF) as f32 / 65535.0;
    (u - 0.5) * 0.024
}

/// Integer-Äquivalent zu [`paper_grain`] im 8-Bit-Wertebereich `[-3, +3]` (0 `f32`).
#[inline]
pub fn paper_grain_i32(x: usize, y: usize) -> i32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B9) ^ (y as u32).wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    // Skaliert (u - 0.5) * 0.024 * 255 ≈ (h_16 - 32768) * 6 / 65536.
    (((h & 0xFFFF) as i32 - 32768) * 6 + 32768) >> 16
}

/// Reiner Integer-Fast-Path für das innere Smoked-Paper-Glass-Rechteck (0 `f32`, 0 SDF).
#[inline]
fn shade_smoked_glass_pixel_int(bg_rgb: (u8, u8, u8), x: usize, y: usize, key_rgb: u32) -> u32 {
    let grain = paper_grain_i32(x, y);
    // Obsidian #090C12 * 0.84 + bg * 0.16 + grain (Q8-Festpunkt: 214 + 41 = 255).
    let r = (((9 * 214 + bg_rgb.0 as i32 * 41 + 128) >> 8) + grain).clamp(0, 255) as u32;
    let g = (((12 * 214 + bg_rgb.1 as i32 * 41 + 128) >> 8) + grain).clamp(0, 255) as u32;
    let b = (((18 * 214 + bg_rgb.2 as i32 * 41 + 128) >> 8) + grain).clamp(0, 255) as u32;
    let mut packed = (r << 16) | (g << 8) | b;
    if packed == key_rgb {
        packed ^= 1;
    }
    packed
}

use ferrum_common::pixel::unpack_rgb;

/// Rendert `[E1]` (`FS_SMOKED_PAPER_GLASS`) einmalig in die `SpriteOverlaySurface`:
/// - Vier $G^2$-stetige Apple-Mac-mini-Außenecken ($L_4$-Superellipse) werden mit
///   `SPRITE_DEFAULT_COLOR_KEY` freigestellt, sodass die `Primary Plane` durchscheint.
/// - Innen: `16 %` des statischen RAM-Backbuffers + Obsidian-Grundton `#090C12` +
///   feine matte Büttenpapier-Mikrokörnung.
#[allow(clippy::too_many_arguments)]
pub fn render_smoked_paper_glass(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    corner_radius_px: f32,
    backbuffer: &[u32],
    fb: &FramebufferInfo,
    panel_x: usize,
    panel_y: usize,
) {
    let hw = panel_w as f32 * 0.5;
    let hh = panel_h as f32 * 0.5;
    // Obsidian-Grundton `#090C12` (RGB 9, 12, 18).
    let base_r = 9.0f32 / 255.0;
    let base_g = 12.0f32 / 255.0;
    let base_b = 18.0f32 / 255.0;
    let inv_255 = 1.0f32 / 255.0;
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let r_cut = if corner_radius_px <= 0.5 {
        0
    } else {
        ((corner_radius_px as usize).saturating_add(2))
            .min(panel_w / 2)
            .min(panel_h / 2)
    };

    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    for y in 0..panel_h {
        let row_dst = y * sprite_stride_px;
        let py = (y as f32 + 0.5) - hh;
        let bb_y = (panel_y + y).min(fb_h.saturating_sub(1));
        let row_bb = bb_y * fb_w;
        let interior_y = y >= r_cut && y < panel_h.saturating_sub(r_cut);

        let fast_x0 = if interior_y { 0 } else { r_cut };
        let fast_x1 = if interior_y {
            panel_w
        } else {
            panel_w.saturating_sub(r_cut)
        };

        // 1. Gerader Innenbereich (> 96 % auf Retina): reiner Integer-Fast-Path ohne SDF.
        let bb_max_x = fb_w.saturating_sub(1);
        if row_dst + fast_x1 <= sprite_buf.len()
            && panel_x + fast_x1 <= fb_w
            && row_bb + panel_x + fast_x1 <= backbuffer.len()
        {
            if fb.format != PixelFormat::Rgb {
                for x in fast_x0..fast_x1 {
                    let px_bb = backbuffer[row_bb + panel_x + x];
                    let bg = (
                        ((px_bb >> 16) & 0xFF) as u8,
                        ((px_bb >> 8) & 0xFF) as u8,
                        (px_bb & 0xFF) as u8,
                    );
                    sprite_buf[row_dst + x] = shade_smoked_glass_pixel_int(bg, x, y, key_rgb);
                }
            } else {
                for x in fast_x0..fast_x1 {
                    let px_bb = backbuffer[row_bb + panel_x + x];
                    let bg = (
                        (px_bb & 0xFF) as u8,
                        ((px_bb >> 8) & 0xFF) as u8,
                        ((px_bb >> 16) & 0xFF) as u8,
                    );
                    sprite_buf[row_dst + x] = shade_smoked_glass_pixel_int(bg, x, y, key_rgb);
                }
            }
        } else {
            for x in fast_x0..fast_x1 {
                if row_dst + x >= sprite_buf.len() {
                    break;
                }
                let bb_x = (panel_x + x).min(bb_max_x);
                let bg = if row_bb + bb_x < backbuffer.len() {
                    unpack_rgb(fb, backbuffer[row_bb + bb_x])
                } else {
                    (0, 0, 0)
                };
                sprite_buf[row_dst + x] = shade_smoked_glass_pixel_int(bg, x, y, key_rgb);
            }
        }

        if interior_y {
            continue;
        }

        // 2. Nur die 4 kleinen Eckquadrate nutzen die exakte L4-Squircle-SDF.
        for range in [0..fast_x0, fast_x1..panel_w] {
            for x in range {
                if row_dst + x >= sprite_buf.len() {
                    break;
                }
                let px = (x as f32 + 0.5) - hw;
                let d = sdf_apple_squircle_euclid(px, py, hw, hh, corner_radius_px);

                if d > 0.5 {
                    // Außerhalb der Apple-Mac-mini-Squircle-Ecken: Color-Key (transparent).
                    sprite_buf[row_dst + x] = SPRITE_DEFAULT_COLOR_KEY;
                    continue;
                }

                let bb_x = (panel_x + x).min(bb_max_x);
                let (bg_r, bg_g, bg_b) = if row_bb + bb_x < backbuffer.len() {
                    let (r, g, b) = unpack_rgb(fb, backbuffer[row_bb + bb_x]);
                    (r as f32 * inv_255, g as f32 * inv_255, b as f32 * inv_255)
                } else {
                    (0.0, 0.0, 0.0)
                };

                // 16 % Rauchglas-Durchscheinen + Obsidian + Büttenpapier-Grain.
                let grain = paper_grain(x, y);
                let r = base_r * 0.84 + bg_r * 0.16 + grain;
                let g = base_g * 0.84 + bg_g * 0.16 + grain;
                let b = base_b * 0.84 + bg_b * 0.16 + grain;

                let ir = (clamp_f32(r, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let ig = (clamp_f32(g, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let ib = (clamp_f32(b, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let mut packed = (ir << 16) | (ig << 8) | ib;
                if packed == key_rgb {
                    packed ^= 1;
                }
                sprite_buf[row_dst + x] = packed;
            }
        }
    }
}

#[inline]
fn hash2(ix: i32, iy: i32) -> f32 {
    let mut h = (ix as u32).wrapping_mul(0x9E37_79B9) ^ (iy as u32).wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

#[inline]
fn value_noise(x: f32, y: f32) -> f32 {
    let ix = if x >= 0.0 { x as i32 } else { (x as i32) - 1 };
    let iy = if y >= 0.0 { y as i32 } else { (y as i32) - 1 };
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);

    let a = hash2(ix, iy);
    let b = hash2(ix + 1, iy);
    let c = hash2(ix, iy + 1);
    let d = hash2(ix + 1, iy + 1);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

/// Deterministisches 4-Oktaven-Value-FBM für Rost-Patina & Schmiedeeisen-Pitting.
#[inline]
pub fn rust_fbm_4oct(x: f32, y: f32) -> f32 {
    let mut sum = 0.0f32;
    let mut amp = 0.50f32;
    let mut freq = 1.0f32;
    for _ in 0..4 {
        sum += amp * value_noise(x * freq, y * freq);
        freq *= 2.07;
        amp *= 0.50;
    }
    sum
}

/// Schnelles 2-Oktaven-FBM für Finite-Difference-Bump-Normalen (spart 50 % `value_noise`).
#[inline]
fn rust_fbm_2oct(x: f32, y: f32) -> f32 {
    0.66 * value_noise(x, y) + 0.34 * value_noise(x * 2.07, y * 2.07)
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn normalize3(x: f32, y: f32, z: f32) -> [f32; 3] {
    let l = max_f32(sqrt_f32(x * x + y * y + z * z), 1.0e-5);
    [x / l, y / l, z / l]
}

#[inline]
fn pow_fast_pos(base: f32, exp_int: u32) -> f32 {
    let mut acc = 1.0f32;
    for _ in 0..exp_int {
        acc *= base;
    }
    acc
}

/// Berechnet die nach außen zeigende 2D-Einheitsnormale der Mac-mini-SDF per
/// Zentraldifferenzen.
#[inline]
fn squircle_grad(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> (f32, f32) {
    let eps = 0.5f32;
    let dx = sdf_apple_squircle_euclid(px + eps, py, hw, hh, r)
        - sdf_apple_squircle_euclid(px - eps, py, hw, hh, r);
    let dy = sdf_apple_squircle_euclid(px, py + eps, hw, hh, r)
        - sdf_apple_squircle_euclid(px, py - eps, hw, hh, r);
    let len = max_f32(sqrt_f32(dx * dx + dy * dy), 1.0e-5);
    (dx / len, dy / len)
}

/// Rendert `[E2]` (`FS_SDF_RUSTY_FORGE_FRAME`):
/// - Breiter rosttexturierter Schmiedeeisen-Kupfer-Außenrahmen (`11,5 px` Non-Retina /
///   `23,0 px` Retina) mit vier $G^2$-stetigen Mac-mini-Außenecken ($R_c = 30/60\text{ px}$).
/// - 3D-Fasen-Profil, innere Schattenfuge, 4-Oktaven-Rost-/Pitting-FBM + Tageszeit-Licht.
/// - Zwei horizontale `1,5 px` (`3,0 px` Retina) Rost-Kupfer-Trennlinien für Header & Footer.
#[allow(clippy::too_many_arguments)]
pub fn render_rusty_forge_frame(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    corner_radius_px: f32,
    scale: f32,
    light: &LightingRig,
) {
    render_rusty_forge_frame_opts(
        sprite_buf,
        sprite_stride_px,
        panel_w,
        panel_h,
        corner_radius_px,
        11.5 * scale,
        true,
        scale,
        light,
    );
}

/// Konfigurierbare Variante von [`render_rusty_forge_frame`] (u. a. für Fullscreen
/// ohne Rahmen; Header- und Footer-Trennlinien bleiben bewusst deaktiviert).
#[allow(clippy::too_many_arguments)]
pub fn render_rusty_forge_frame_opts(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    corner_radius_px: f32,
    bezel_w: f32,
    _draw_header_divider: bool,
    scale: f32,
    light: &LightingRig,
) {
    let hw = panel_w as f32 * 0.5;
    let hh = panel_h as f32 * 0.5;
    let tex_scale = 0.085 / max_f32(scale, 0.5);

    // Basisfarben: Walzeisen (#302624), tiefrotes Eisenoxid (#8F3D1C), Ocker-Rostader (#D66B26).
    let iron = [48.0 / 255.0, 38.0 / 255.0, 36.0 / 255.0];
    let oxide = [143.0 / 255.0, 61.0 / 255.0, 28.0 / 255.0];
    let ochre = [214.0 / 255.0, 107.0 / 255.0, 38.0 / 255.0];

    let l = light.dir;
    let h_vec = normalize3(l[0], l[1], l[2] + 1.0);
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;

    // 1. Äußerer Rost-Rahmen (nur Pixel nahe der Außenkante bearbeiten -> extrem schnell!).
    let margin = (bezel_w + 4.0) as usize;
    let corner_box = if corner_radius_px > 0.5 {
        (corner_radius_px + bezel_w + 4.0) as usize
    } else {
        0
    };
    for y in 0..panel_h {
        let row_dst = y * sprite_stride_px;
        let py = (y as f32 + 0.5) - hh;
        let in_y_edge = y < margin || y >= panel_h.saturating_sub(margin);
        let in_y_corner = y < corner_box || y >= panel_h.saturating_sub(corner_box);

        for x in 0..panel_w {
            let in_x_edge = x < margin || x >= panel_w.saturating_sub(margin);
            let in_x_corner = x < corner_box || x >= panel_w.saturating_sub(corner_box);
            if !in_y_edge && !in_x_edge && !(in_y_corner && in_x_corner) {
                continue;
            }
            if row_dst + x >= sprite_buf.len() {
                break;
            }

            let px = (x as f32 + 0.5) - hw;
            let d = sdf_apple_squircle_euclid(px, py, hw, hh, corner_radius_px);

            if d > 0.5 {
                sprite_buf[row_dst + x] = SPRITE_DEFAULT_COLOR_KEY;
                continue;
            }
            if d < -bezel_w - 2.0 {
                continue;
            }

            // Weiche innere Schattenfuge auf dem Rauchglas direkt neben dem Bezel (`-bezel_w-2 .. -bezel_w`).
            if d < -bezel_w {
                let t = clamp_f32((-bezel_w - d) / 2.0, 0.0, 1.0);
                let ao = 0.42 + 0.58 * t;
                let bg = sprite_buf[row_dst + x];
                let r = (((bg >> 16) & 0xFF) as f32 * ao) as u32;
                let g = (((bg >> 8) & 0xFF) as f32 * ao) as u32;
                let b = ((bg & 0xFF) as f32 * ao) as u32;
                sprite_buf[row_dst + x] = (r << 16) | (g << 8) | b;
                continue;
            }

            // 3D-Fasen-Profil über u_prof ∈ [0, 1] (0 = Außenkante, 1 = Innenkante).
            let u_prof = clamp_f32(-d / bezel_w, 0.0, 1.0);
            let (nx2, ny2) = squircle_grad(px, py, hw, hh, corner_radius_px);

            let tilt = if u_prof < 0.22 {
                // Äußere Lichtfase: stark nach außen gekippt.
                0.85 * (1.0 - u_prof / 0.22) + 0.12
            } else if u_prof > 0.80 {
                // Innere Einfassungsnut: leicht nach innen gekippt.
                -0.65 * ((u_prof - 0.80) / 0.20)
            } else {
                // Breiter geschmiedeter Rücken mit leichter Wölbung.
                0.12 * (1.0 - (u_prof - 0.22) / 0.58)
            };

            // 4-Oktaven-Rost-Patina + schnelle 2-Oktaven-Bump-Ableitung.
            let tx = x as f32 * tex_scale;
            let ty = y as f32 * tex_scale;
            let fbm = rust_fbm_4oct(tx, ty);
            let fbm_b = rust_fbm_2oct(tx, ty);
            let fbm_dx = rust_fbm_2oct(tx + 0.35, ty) - fbm_b;
            let fbm_dy = rust_fbm_2oct(tx, ty + 0.35) - fbm_b;

            let brush_coord = (px * ny2 - py * nx2) * (0.04 / max_f32(scale, 0.5));
            let brush = (value_noise(brush_coord, u_prof * 14.0) - 0.5) * 0.16;
            let rust_mask = clamp_f32((fbm - 0.36) * 2.6 + brush, 0.0, 1.0);
            let vein_mask = clamp_f32((fbm - 0.58) * 3.8, 0.0, 1.0);

            let mut albedo = [
                lerp_f32(iron[0], oxide[0], rust_mask),
                lerp_f32(iron[1], oxide[1], rust_mask),
                lerp_f32(iron[2], oxide[2], rust_mask),
            ];
            albedo[0] = lerp_f32(albedo[0], ochre[0], vein_mask * 0.78);
            albedo[1] = lerp_f32(albedo[1], ochre[1], vein_mask * 0.78);
            albedo[2] = lerp_f32(albedo[2], ochre[2], vein_mask * 0.78);

            // Perturbierte Pitting-Bump-Normale.
            let bump = 0.85 * (0.5 + rust_mask);
            let n = normalize3(nx2 * tilt + fbm_dx * bump, ny2 * tilt + fbm_dy * bump, 1.0);
            let ndl = max_f32(n[0] * l[0] + n[1] * l[1] + n[2] * l[2], 0.0);
            let ndh = max_f32(n[0] * h_vec[0] + n[1] * h_vec[1] + n[2] * h_vec[2], 0.0);

            // Blanke Eisenpartien glänzen; raue Rostinseln streuen matt-diffus.
            let metal = 1.0 - rust_mask * 0.82;
            let spec = pow_fast_pos(ndh, 14) * (0.48 * metal + 0.06);
            let diff = 0.38 + 0.82 * ndl;
            let groove_ao = if u_prof > 0.82 {
                1.0 - 0.45 * ((u_prof - 0.82) / 0.18)
            } else {
                1.0
            };

            let r = (albedo[0] * diff * light.rgb[0] + spec * light.rgb[0]) * groove_ao;
            let g = (albedo[1] * diff * light.rgb[1] + spec * light.rgb[1]) * groove_ao;
            let b = (albedo[2] * diff * light.rgb[2] + spec * light.rgb[2]) * groove_ao;

            // Dezentes Anti-Aliasing an der äußersten Mac-mini-Kante (-0.5..+0.5).
            let mut packed = ((clamp_f32(r, 0.0, 1.0) * 255.0 + 0.5) as u32) << 16
                | ((clamp_f32(g, 0.0, 1.0) * 255.0 + 0.5) as u32) << 8
                | ((clamp_f32(b, 0.0, 1.0) * 255.0 + 0.5) as u32);
            if d > -0.5 {
                let cov = clamp_f32(0.5 - d, 0.0, 1.0);
                let inv = 1.0 - cov;
                let dr = (((packed >> 16) & 0xFF) as f32 * cov + 12.0 * inv) as u32;
                let dg = (((packed >> 8) & 0xFF) as f32 * cov + 10.0 * inv) as u32;
                let db = ((packed & 0xFF) as f32 * cov + 10.0 * inv) as u32;
                packed = (dr << 16) | (dg << 8) | db;
            }
            if packed == key_rgb {
                packed ^= 1;
            }
            sprite_buf[row_dst + x] = packed;
        }
    }
}

/// Prüft, ob `(x, y)` innerhalb des abgerundeten Panel-Innenbereichs (`d <= -bezel_w`) liegt.
#[inline]
pub fn is_inside_panel_interior(
    x: usize,
    y: usize,
    panel_w: usize,
    panel_h: usize,
    corner_radius_px: f32,
    bezel_w: f32,
) -> bool {
    if bezel_w <= 0.0 || corner_radius_px <= 0.5 {
        return x < panel_w && y < panel_h;
    }
    let hw = panel_w as f32 * 0.5;
    let hh = panel_h as f32 * 0.5;
    let px = (x as f32 + 0.5) - hw;
    let py = (y as f32 + 0.5) - hh;
    sdf_apple_squircle_euclid(px, py, hw, hh, corner_radius_px) <= -bezel_w
}

/// Berechnet die gültige horizontale Spanne `[x0, x1)` einer Zeile `y` innerhalb
/// der Panel-Innenfläche (für rahmen- und artefaktfreie Rounded-Corner-Streifen).
#[inline(never)]
pub fn panel_interior_row_span(
    y: usize,
    panel_w: usize,
    panel_h: usize,
    corner_radius_px: f32,
    bezel_w: f32,
) -> (usize, usize) {
    let bx = bezel_w.max(0.0) as usize;
    if corner_radius_px <= 0.5 || bx == 0 {
        return (bx, panel_w.saturating_sub(bx));
    }
    let r_check = (corner_radius_px + 2.0) as usize;
    if y >= r_check && y < panel_h.saturating_sub(r_check) {
        return (bx, panel_w.saturating_sub(bx));
    }
    let mut x0 = bx;
    let max_x = panel_w.saturating_sub(bx);
    while x0 < max_x
        && !is_inside_panel_interior(x0, y, panel_w, panel_h, corner_radius_px, bezel_w)
    {
        x0 += 1;
    }
    let mut x1 = max_x;
    while x1 > x0
        && !is_inside_panel_interior(x1 - 1, y, panel_w, panel_h, corner_radius_px, bezel_w)
    {
        x1 -= 1;
    }
    (x0, x1)
}

#[derive(Clone, Copy)]
struct MetalBandSpec {
    panel_w: usize,
    panel_h: usize,
    dst_x_off: usize,
    dst_y0: usize,
    band_y_panel: usize,
    band_h: usize,
    corner_radius_px: f32,
    bezel_w: f32,
    base_rgb: [f32; 3],
    hi_rgb: [f32; 3],
    scale: f32,
    clip_corners: bool,
}

#[inline(never)]
fn render_brushed_metal_band(
    buf: &mut [u32],
    stride_px: usize,
    spec: &MetalBandSpec,
    light: &LightingRig,
) {
    if spec.band_h == 0 || spec.panel_w == 0 {
        return;
    }
    let panel_w = spec.panel_w;
    let panel_h = spec.panel_h;
    let dst_x_off = spec.dst_x_off;
    let dst_y0 = spec.dst_y0;
    let band_y_panel = spec.band_y_panel;
    let band_h = spec.band_h;
    let corner_radius_px = spec.corner_radius_px;
    let bezel_w = spec.bezel_w;
    let base_rgb = spec.base_rgb;
    let hi_rgb = spec.hi_rgb;
    let scale = spec.scale;
    let clip_corners = spec.clip_corners;
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let inv_h = 1.0 / max_f32((band_h.saturating_sub(1)) as f32, 1.0);
    let inv_w = 1.0 / max_f32(panel_w as f32, 1.0);
    let s = max_f32(scale, 0.5);
    let lx = light.dir[0];
    let bevel_px = 4.0 * s;

    for ly in 0..band_h {
        let py_panel = band_y_panel + ly;
        let (ix0, ix1) = if clip_corners {
            panel_interior_row_span(py_panel, panel_w, panel_h, corner_radius_px, bezel_w)
        } else {
            let bx = bezel_w.max(0.0) as usize;
            (bx, panel_w.saturating_sub(bx))
        };
        if ix1 <= ix0 {
            continue;
        }
        let v = ly as f32 * inv_h;
        // Satinierte horizontale Glanzband-Reflexion (oben-mittig).
        let sheen_d = (v - 0.34) / 0.30;
        let sheen = 1.0 / (1.0 + sheen_d * sheen_d * 2.2);
        let sub_d = (v - 0.80) / 0.24;
        let sub_sheen = 0.28 / (1.0 + sub_d * sub_d * 3.0);
        // Dezente vertikale Kantenfase oben und unten.
        let top_ao = clamp_f32((ly as f32 + 1.0) / bevel_px, 0.0, 1.0);
        let bot_ao = clamp_f32(((band_h - ly) as f32) / bevel_px, 0.0, 1.0);
        let edge_ao = 0.72 + 0.28 * top_ao.min(bot_ao);
        let row_brush =
            (((ly as u32).wrapping_mul(0x85EB_CA6B) ^ 0x9E37_79B9) & 0xFF) as f32 / 255.0;
        let row_streak = (row_brush - 0.5) * 0.045;
        let dst_row = (dst_y0 + ly) * stride_px;
        let y_freq = (py_panel as f32) * (0.48 / s);

        let base_r = lerp_f32(
            base_rgb[0],
            hi_rgb[0],
            clamp_f32(sheen * 0.86 + sub_sheen, 0.0, 1.0),
        );
        let base_g = lerp_f32(
            base_rgb[1],
            hi_rgb[1],
            clamp_f32(sheen * 0.86 + sub_sheen, 0.0, 1.0),
        );
        let base_b = lerp_f32(
            base_rgb[2],
            hi_rgb[2],
            clamp_f32(sheen * 0.86 + sub_sheen, 0.0, 1.0),
        );

        // Feine horizontale Polierstreifen + dezente Tageslicht-Richtung.
        for px_panel in ix0..ix1 {
            if px_panel < dst_x_off {
                continue;
            }
            let dx = px_panel - dst_x_off;
            if dst_row + dx >= buf.len() {
                break;
            }
            let u = px_panel as f32 * inv_w - 0.5;
            let light_tilt = 0.94 + 0.14 * clamp_f32(u * lx * 2.2 + 0.5, 0.0, 1.0);
            let micro = (value_noise(px_panel as f32 * (0.018 / s), y_freq) - 0.5) * 0.048;
            let gain = (light_tilt + row_streak + micro) * edge_ao;
            // Dezente Lichtwärme ohne die Metallfarbe auszuwaschen.
            let r = clamp_f32(base_r * gain * (0.88 + 0.12 * light.rgb[0]), 0.0, 1.0);
            let g = clamp_f32(base_g * gain * (0.88 + 0.12 * light.rgb[1]), 0.0, 1.0);
            let b = clamp_f32(base_b * gain * (0.88 + 0.12 * light.rgb[2]), 0.0, 1.0);
            let mut packed = ((r * 255.0 + 0.5) as u32) << 16
                | ((g * 255.0 + 0.5) as u32) << 8
                | ((b * 255.0 + 0.5) as u32);
            if packed == key_rgb {
                packed ^= 1;
            }
            buf[dst_row + dx] = packed;
        }
    }
}

/// Rendert einen opaken Hintergrund aus **poliertem Kupfer** für den HUD-Header
/// (pixelgenau innerhalb des abgerundeten Rahmens geclippt).
#[allow(clippy::too_many_arguments)]
pub fn render_polished_copper_bar(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    band_y: usize,
    band_h: usize,
    corner_radius_px: f32,
    bezel_w: f32,
    light: &LightingRig,
    scale: f32,
) {
    let spec = MetalBandSpec {
        panel_w,
        panel_h,
        dst_x_off: 0,
        dst_y0: band_y,
        band_y_panel: band_y,
        band_h,
        corner_radius_px,
        bezel_w,
        base_rgb: [0.37, 0.16, 0.075], // dunkles poliertes Kupfer
        hi_rgb: [0.72, 0.36, 0.18],    // glänzendes Kupfer-Highlight
        scale,
        clip_corners: true,
    };
    render_brushed_metal_band(sprite_buf, sprite_stride_px, &spec, light);
}

/// Rendert einen opaken Hintergrund aus **poliertem Kupfer** in den kompakten
/// Footer-Streifen (passend zum Header, `dst_x_off = x_pad`, `dst_y0 = 0`).
#[allow(clippy::too_many_arguments)]
pub fn render_polished_copper_footer_bar(
    band_buf: &mut [u32],
    band_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    x_pad: usize,
    band_y_panel: usize,
    band_h: usize,
    corner_radius_px: f32,
    bezel_w: f32,
    light: &LightingRig,
    scale: f32,
) {
    let spec = MetalBandSpec {
        panel_w,
        panel_h,
        dst_x_off: x_pad,
        dst_y0: 0,
        band_y_panel,
        band_h,
        corner_radius_px,
        bezel_w,
        base_rgb: [0.37, 0.16, 0.075], // gleiches poliertes Kupfer wie im Header
        hi_rgb: [0.68, 0.34, 0.17],    // etwas beruhigtes Highlight für helle Footer-Schrift
        scale,
        clip_corners: false,
    };
    render_brushed_metal_band(band_buf, band_stride_px, &spec, light);
}

/// Bilineares Alpha-Blitting eines `ARGB8888`-Sprites (z. B. `logo_crab`) in die
/// `SpriteOverlaySurface` (`FS_TEXTURED_SPRITE`).
#[allow(clippy::too_many_arguments)]
pub fn render_textured_sprite_bilinear(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    src_argb: &[u32],
    src_w: usize,
    src_h: usize,
    dst_x: usize,
    dst_y: usize,
    dst_w: usize,
    dst_h: usize,
) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let max_sx = (src_w - 1) as f32;
    let max_sy = (src_h - 1) as f32;

    let sample_ch =
        |x0: usize, y0: usize, x1: usize, y1: usize, fx: f32, fy: f32, sh: u32| -> f32 {
            let p00 = ((src_argb[y0 * src_w + x0] >> sh) & 0xFF) as f32;
            let p10 = ((src_argb[y0 * src_w + x1] >> sh) & 0xFF) as f32;
            let p01 = ((src_argb[y1 * src_w + x0] >> sh) & 0xFF) as f32;
            let p11 = ((src_argb[y1 * src_w + x1] >> sh) & 0xFF) as f32;
            let top = p00 + (p10 - p00) * fx;
            let bot = p01 + (p11 - p01) * fx;
            top + (bot - top) * fy
        };

    for dy in 0..dst_h {
        let py = dst_y + dy;
        if py >= panel_h {
            break;
        }
        let v = (dy as f32 + 0.5) * (src_h as f32 / dst_h as f32) - 0.5;
        let vc = clamp_f32(v, 0.0, max_sy);
        let y0 = vc as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = vc - y0 as f32;
        let row_dst = py * sprite_stride_px;

        for dx in 0..dst_w {
            let px = dst_x + dx;
            if px >= panel_w || row_dst + px >= sprite_buf.len() {
                break;
            }
            let u = (dx as f32 + 0.5) * (src_w as f32 / dst_w as f32) - 0.5;
            let uc = clamp_f32(u, 0.0, max_sx);
            let x0 = uc as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = uc - x0 as f32;

            let a = sample_ch(x0, y0, x1, y1, fx, fy, 24) / 255.0;
            if a < 0.01 {
                continue;
            }
            let sr = sample_ch(x0, y0, x1, y1, fx, fy, 16);
            let sg = sample_ch(x0, y0, x1, y1, fx, fy, 8);
            let sb = sample_ch(x0, y0, x1, y1, fx, fy, 0);
            let dst = sprite_buf[row_dst + px];
            let inv = 1.0 - a;
            let r = (sr * a + ((dst >> 16) & 0xFF) as f32 * inv) as u32;
            let g = (sg * a + ((dst >> 8) & 0xFF) as f32 * inv) as u32;
            let b = (sb * a + (dst & 0xFF) as f32 * inv) as u32;
            let mut packed = (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
            if packed == key_rgb {
                packed ^= 1;
            }
            sprite_buf[row_dst + px] = packed;
        }
    }
}

/// Rendert eine schwebende Apple-„Liquid Glass“-Kapsel (`FS_APPLE_LIQUID_GLASS`):
/// - Konvexes Meniskus-Linsenprofil mit 3D-Normalen aus der Kapsel-SDF (`R_c = h / 2`)
/// - Optische Hintergrund-Refraktion & subtile chromatische RGB-Dispersion (`1.12/1.00/0.88`)
/// - Milchglas-Tint, nasser Specular-Rim an `LightingRig` & Gegenkanten-Kaustik
/// - Weicher Schwebe-Schatten darunter
#[allow(clippy::too_many_arguments)]
pub fn render_apple_liquid_glass_pill(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    pill_x: usize,
    pill_y: usize,
    pill_w: usize,
    pill_h: usize,
    tint_rgb: [f32; 3],
    light: &LightingRig,
    scale: f32,
) {
    if pill_w < 8 || pill_h < 8 || pill_x >= panel_w || pill_y >= panel_h {
        return;
    }
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let hw = pill_w as f32 * 0.5;
    let hh = pill_h as f32 * 0.5;
    let r = hh;
    let pad = (6.0 * scale) as usize;
    let x0 = pill_x.saturating_sub(pad);
    let y0 = pill_y.saturating_sub(pad);
    let x1 = (pill_x + pill_w + pad).min(panel_w);
    let y1 = (pill_y + pill_h + pad + (4.0 * scale) as usize).min(panel_h);
    let cw = x1.saturating_sub(x0);
    let ch = y1.saturating_sub(y0);
    if cw == 0 || ch == 0 {
        return;
    }

    let cx = pill_x as f32 + hw;
    let cy = pill_y as f32 + hh;
    let l = light.dir;
    let h_vec = normalize3(l[0], l[1], l[2] + 1.0);
    let rim_band = max_f32(5.5 * scale, 3.0);
    let refract_px = 4.5 * scale;

    // Lokaler Schnappschuss der Kapselumgebung via Stack-unabhängiger Koordinaten-Prüfung:
    // Nur echte Hintergrundpixel unverändert zurücklesen (mit max. 8px Offset im Rahmen).
    let sample_rgb = |buf: &[u32], sx: f32, sy: f32, ch_shift: u32| -> f32 {
        let ix = clamp_f32(sx, x0 as f32, (x1 - 1) as f32) as usize;
        let iy = clamp_f32(sy, y0 as f32, (y1 - 1) as f32) as usize;
        let idx = iy * sprite_stride_px + ix;
        if idx < buf.len() {
            ((buf[idx] >> ch_shift) & 0xFF) as f32 / 255.0
        } else {
            0.04
        }
    };

    let capsule_sdf = |px: f32, py: f32| -> f32 {
        let qx = max_f32((if px < 0.0 { -px } else { px }) - (hw - r), 0.0);
        sqrt_f32(qx * qx + py * py) - r
    };

    for y in y0..y1 {
        let row_dst = y * sprite_stride_px;
        let py = (y as f32 + 0.5) - cy;
        for x in x0..x1 {
            if row_dst + x >= sprite_buf.len() {
                break;
            }
            let px = (x as f32 + 0.5) - cx;
            let d = capsule_sdf(px, py);

            if d > 0.75 {
                // Weicher Schwebe-Schatten leicht nach unten versetzt.
                let sd = capsule_sdf(px, py - 3.0 * scale);
                if sd < 6.0 * scale {
                    let sh = clamp_f32(1.0 - max_f32(sd, 0.0) / (6.0 * scale), 0.0, 1.0);
                    let dim = 1.0 - 0.36 * sh * sh;
                    let bg = sprite_buf[row_dst + x];
                    let br = (((bg >> 16) & 0xFF) as f32 * dim) as u32;
                    let bg_g = (((bg >> 8) & 0xFF) as f32 * dim) as u32;
                    let bb = ((bg & 0xFF) as f32 * dim) as u32;
                    sprite_buf[row_dst + x] = (br << 16) | (bg_g << 8) | bb;
                }
                continue;
            }

            // 3D-Meniskus-Linsennormale aus SDF-Gradienten.
            let eps = 0.75f32;
            let gx = capsule_sdf(px + eps, py) - capsule_sdf(px - eps, py);
            let gy = capsule_sdf(px, py + eps) - capsule_sdf(px, py - eps);
            let glen = max_f32(sqrt_f32(gx * gx + gy * gy), 1.0e-5);
            let ex = gx / glen;
            let ey = gy / glen;

            let edge_t = clamp_f32(1.0 + d / rim_band, 0.0, 1.0);
            let slope = edge_t * edge_t;
            let n = normalize3(ex * slope * 1.15, ey * slope * 1.15, 1.0);

            // Chromatisch dispergierte Refraktion (`1.12 / 1.00 / 0.88`).
            let br = sample_rgb(
                sprite_buf,
                x as f32 - n[0] * refract_px * 1.12,
                y as f32 - n[1] * refract_px * 1.12,
                16,
            );
            let bg_g = sample_rgb(
                sprite_buf,
                x as f32 - n[0] * refract_px,
                y as f32 - n[1] * refract_px,
                8,
            );
            let bb = sample_rgb(
                sprite_buf,
                x as f32 - n[0] * refract_px * 0.88,
                y as f32 - n[1] * refract_px * 0.88,
                0,
            );

            // Milchglas-Körper + subtiler vertikaler Glanzverlauf.
            let v_grad = clamp_f32(0.5 - py / pill_h as f32, 0.0, 1.0);
            let frost = 0.24 + 0.14 * v_grad;
            let mut cr = br * (1.0 - frost) + tint_rgb[0] * frost;
            let mut cg = bg_g * (1.0 - frost) + tint_rgb[1] * frost;
            let mut cb = bb * (1.0 - frost) + tint_rgb[2] * frost;

            // Nasser Specular-Rim an der dem Licht zugewandten Kante.
            let ndh = max_f32(n[0] * h_vec[0] + n[1] * h_vec[1] + n[2] * h_vec[2], 0.0);
            let spec = pow_fast_pos(ndh, 16) * (0.20 + 0.65 * edge_t);

            // Gegenläufige interne Fresnel-/Kaustik-Lippe `(1 - n_z)^2.1`.
            let fres = clamp_f32(1.0 - n[2], 0.0, 1.0);
            let caustic = fres * fres * 1.15;
            let opp_light = max_f32(-(n[0] * l[0] + n[1] * l[1]), 0.0);
            let rim_glow = caustic * (0.35 + 0.65 * opp_light);

            cr += spec * light.rgb[0] + rim_glow * (tint_rgb[0] * 0.65 + 0.35);
            cg += spec * light.rgb[1] + rim_glow * (tint_rgb[1] * 0.65 + 0.35);
            cb += spec * light.rgb[2] + rim_glow * (tint_rgb[2] * 0.65 + 0.35);

            // Gestochen scharfe innere Glas-Lichtkante (`d ∈ [-1.2, 0.75]`).
            if d > -1.2 {
                let lip = 1.0 - clamp_f32(crate::math::abs_f32(d + 0.4) / 1.15, 0.0, 1.0);
                cr += lip * 0.28;
                cg += lip * 0.30;
                cb += lip * 0.34;
            }

            // Anti-Aliasing am äußeren Kapselrand (`-0.5..+0.75`).
            let cov = clamp_f32(0.75 - d, 0.0, 1.0);
            let orig = sprite_buf[row_dst + x];
            let or = ((orig >> 16) & 0xFF) as f32 / 255.0;
            let og = ((orig >> 8) & 0xFF) as f32 / 255.0;
            let ob = (orig & 0xFF) as f32 / 255.0;

            let out_r = (clamp_f32(or * (1.0 - cov) + cr * cov, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let out_g = (clamp_f32(og * (1.0 - cov) + cg * cov, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let out_b = (clamp_f32(ob * (1.0 - cov) + cb * cov, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let mut packed = (out_r << 16) | (out_g << 8) | out_b;
            if packed == key_rgb {
                packed ^= 1;
            }
            sprite_buf[row_dst + x] = packed;
        }
    }
}

/// `FS_ACRYLIC_IMPASTO_GLYPH` Dual-Path-Shader für den 2-Kanal-`RG8Unorm`-Atlas (`[α, h]`):
/// - `bold == false` (Regular): **1-Tap flacher Mattdruck** (`0` Schattenpixel, `0` Specular).
/// - `bold == true` (Bold): **5-Tap 3D-Acryl-Impasto-Relief** (Höhen-Normalen, Blinn-Phong-
///   Glanzkante unter `LightingRig` & gerichteter Kontaktschatten entgegen `L_xy / L_z`).
#[allow(clippy::too_many_arguments)]
pub fn shade_acrylic_glyph_cell(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    atlas: &[[u8; 2]],
    atlas_w: usize,
    slot_x: usize,
    slot_y: usize,
    slot_w: usize,
    slot_h: usize,
    dst_x: i32,
    dst_y: i32,
    fg_rgb: (u8, u8, u8),
    bold: bool,
    light: &LightingRig,
    scale: f32,
) {
    shade_acrylic_glyph_cell_clipped(
        sprite_buf,
        sprite_stride_px,
        panel_w,
        panel_h,
        atlas,
        atlas_w,
        slot_x,
        slot_y,
        slot_w,
        slot_h,
        dst_x,
        dst_y,
        0,
        panel_h,
        fg_rgb,
        bold,
        light,
        scale,
    );
}

/// Wie [`shade_acrylic_glyph_cell`], clippt jedoch vertikal strikt auf `[clip_y_min..clip_y_max)`
/// (für pixelgenaues 120-Hz-Subpixel-Smooth-Scrolling ohne Überzeichnen von Header/Prompt).
#[allow(clippy::too_many_arguments)]
pub fn shade_acrylic_glyph_cell_clipped(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    atlas: &[[u8; 2]],
    atlas_w: usize,
    slot_x: usize,
    slot_y: usize,
    slot_w: usize,
    slot_h: usize,
    dst_x: i32,
    dst_y: i32,
    clip_y_min: usize,
    clip_y_max: usize,
    fg_rgb: (u8, u8, u8),
    bold: bool,
    light: &LightingRig,
    scale: f32,
) {
    let y_min_i = clip_y_min as i32;
    let y_max_u = clip_y_max.min(panel_h);
    if y_min_i as usize >= y_max_u {
        return;
    }
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let l = light.dir;
    let h_vec = normalize3(l[0], l[1], l[2] + 1.0);
    let fg = [
        fg_rgb.0 as f32 / 255.0,
        fg_rgb.1 as f32 / 255.0,
        fg_rgb.2 as f32 / 255.0,
    ];

    let sample_rg = |lx: i32, ly: i32| -> (f32, f32) {
        if lx < 0 || ly < 0 || lx as usize >= slot_w || ly as usize >= slot_h {
            return (0.0, 0.0);
        }
        let idx = (slot_y + ly as usize) * atlas_w + (slot_x + lx as usize);
        if idx >= atlas.len() {
            return (0.0, 0.0);
        }
        let p = atlas[idx];
        (p[0] as f32 / 255.0, p[1] as f32 / 255.0)
    };

    // Für Bold: gerichteter Kontaktschatten entgegen der projizierten Lichtrichtung.
    let paint_h_px = 2.1 * scale;
    let lz_safe = max_f32(l[2], 0.30);
    let sh_dx = (l[0] / lz_safe) * paint_h_px;
    let sh_dy = (l[1] / lz_safe) * paint_h_px;
    let k_impasto = 4.6f32;
    let k_spec = if light.is_day { 0.48f32 } else { 0.36f32 };

    for ly in 0..slot_h as i32 {
        let py = dst_y + ly;
        if py < y_min_i || py as usize >= y_max_u {
            continue;
        }
        let row_dst = py as usize * sprite_stride_px;

        for lx in 0..slot_w as i32 {
            let px = dst_x + lx;
            if px < 0 || px as usize >= panel_w || row_dst + px as usize >= sprite_buf.len() {
                continue;
            }
            let (alpha, _h_c) = sample_rg(lx, ly);

            if !bold {
                // 1-Tap-Fast-Path: ruhiger, flacher Mattdruck (0 Schatten, 0 Specular).
                if alpha <= 0.004 {
                    continue;
                }
                let bg = sprite_buf[row_dst + px as usize];
                let inv = 1.0 - alpha;
                let r = (fg[0] * alpha + ((bg >> 16) & 0xFF) as f32 / 255.0 * inv) * 255.0 + 0.5;
                let g = (fg[1] * alpha + ((bg >> 8) & 0xFF) as f32 / 255.0 * inv) * 255.0 + 0.5;
                let b = (fg[2] * alpha + (bg & 0xFF) as f32 / 255.0 * inv) * 255.0 + 0.5;
                let mut packed = (clamp_f32(r, 0.0, 255.0) as u32) << 16
                    | (clamp_f32(g, 0.0, 255.0) as u32) << 8
                    | (clamp_f32(b, 0.0, 255.0) as u32);
                if packed == key_rgb {
                    packed ^= 1;
                }
                sprite_buf[row_dst + px as usize] = packed;
                continue;
            }

            // 5-Tap 3D-Acryl-Impasto-Pfad für BOLD-Glyphen.
            let sh_x = (lx as f32 + sh_dx + 0.5) as i32;
            let sh_y = (ly as f32 + sh_dy + 0.5) as i32;
            let sh_alpha = sample_rg(sh_x, sh_y).0;
            if alpha <= 0.004 && sh_alpha <= 0.004 {
                continue;
            }

            let bg = sprite_buf[row_dst + px as usize];
            let mut br = ((bg >> 16) & 0xFF) as f32 / 255.0;
            let mut bg_g = ((bg >> 8) & 0xFF) as f32 / 255.0;
            let mut bb = (bg & 0xFF) as f32 / 255.0;

            // Kontaktschatten auf dem matten Papierglas (nur außerhalb der Deckfläche).
            if sh_alpha > alpha {
                let sh_cov = (sh_alpha - alpha) * 0.58;
                let dim = 1.0 - sh_cov;
                br *= dim;
                bg_g *= dim;
                bb *= dim;
            }

            if alpha > 0.004 {
                let h_l = sample_rg(lx - 1, ly).1;
                let h_r = sample_rg(lx + 1, ly).1;
                let h_u = sample_rg(lx, ly - 1).1;
                let h_d = sample_rg(lx, ly + 1).1;
                let n = normalize3((h_l - h_r) * k_impasto, (h_u - h_d) * k_impasto, 1.0);

                let ndl = max_f32(n[0] * l[0] + n[1] * l[1] + n[2] * l[2], 0.0);
                let ndh = max_f32(n[0] * h_vec[0] + n[1] * h_vec[1] + n[2] * h_vec[2], 0.0);
                let f_diff = 0.78 + 0.34 * ndl;
                let spec = pow_fast_pos(ndh, 16) * k_spec;

                let pr = clamp_f32(fg[0] * f_diff + light.rgb[0] * spec, 0.0, 1.0);
                let pg = clamp_f32(fg[1] * f_diff + light.rgb[1] * spec, 0.0, 1.0);
                let pb = clamp_f32(fg[2] * f_diff + light.rgb[2] * spec, 0.0, 1.0);

                let inv = 1.0 - alpha;
                br = pr * alpha + br * inv;
                bg_g = pg * alpha + bg_g * inv;
                bb = pb * alpha + bb * inv;
            }

            let ir = (clamp_f32(br, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let ig = (clamp_f32(bg_g, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let ib = (clamp_f32(bb, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let mut packed = (ir << 16) | (ig << 8) | ib;
            if packed == key_rgb {
                packed ^= 1;
            }
            sprite_buf[row_dst + px as usize] = packed;
        }
    }
}

/// `FS_SDF_ROUNDED_FRAME`: Rendert eine abgerundete Rex-Split-Card mit Kupfer-/Eisenrahmen,
/// dezentem Acryl-Glanz entlang der Oberkante (`LightingRig`), abgedunkelter Innenfläche
/// und sauberer **Titel-Aussparung** oben links (`title_cutout_x0..title_cutout_x1`).
#[allow(clippy::too_many_arguments)]
pub fn render_rounded_card_frame(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    card_x: usize,
    card_y: usize,
    card_w: usize,
    card_h: usize,
    corner_r: f32,
    title_cutout_x0: usize,
    title_cutout_x1: usize,
    accent_rgb: [f32; 3],
    light: &LightingRig,
    scale: f32,
) {
    if card_w < 24 || card_h < 24 || card_x >= panel_w || card_y >= panel_h {
        return;
    }
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let hw = card_w as f32 * 0.5;
    let hh = card_h as f32 * 0.5;
    let cx = card_x as f32 + hw;
    let cy = card_y as f32 + hh;
    let stroke = max_f32(1.5 * scale, 1.0);
    let r = corner_r;

    let x0 = card_x;
    let y0 = card_y;
    let x1 = (card_x + card_w).min(panel_w);
    let y1 = (card_y + card_h).min(panel_h);

    let rbox_sdf = |px: f32, py: f32| -> f32 {
        let qx = (if px < 0.0 { -px } else { px }) - (hw - r);
        let qy = (if py < 0.0 { -py } else { py }) - (hh - r);
        let ax = max_f32(qx, 0.0);
        let ay = max_f32(qy, 0.0);
        sqrt_f32(ax * ax + ay * ay) + max_f32(qx, qy).min(0.0) - r
    };

    for y in y0..y1 {
        let row_dst = y * sprite_stride_px;
        let py = (y as f32 + 0.5) - cy;
        let is_top_band = y < y0 + (8.0 * scale) as usize;

        for x in x0..x1 {
            if row_dst + x >= sprite_buf.len() {
                break;
            }
            let px = (x as f32 + 0.5) - cx;
            let d = rbox_sdf(px, py);
            if d > 0.75 {
                continue;
            }

            let orig = sprite_buf[row_dst + x];
            let mut cr = ((orig >> 16) & 0xFF) as f32 / 255.0;
            let mut cg = ((orig >> 8) & 0xFF) as f32 / 255.0;
            let mut cb = (orig & 0xFF) as f32 / 255.0;

            if d < -stroke {
                // Subtil abgedunkelter Karten-Innenkörper (hoher Lesekontrast, lässt Funken durch).
                cr *= 0.72;
                cg *= 0.74;
                cb *= 0.80;
            } else {
                // Titel-Cutout oben links: Rahmenlinie sauber unterbrechen!
                if is_top_band && x >= title_cutout_x0 && x <= title_cutout_x1 {
                    continue;
                }
                let dist_center = crate::math::abs_f32(d + stroke * 0.5);
                let cov = clamp_f32(1.0 - dist_center / (stroke * 0.85), 0.0, 1.0);
                // Leichter Glanzakzent passend zum Sonnenbogen (oben/links heller bei Morgenlicht).
                let side_bias = 0.82
                    + 0.28
                        * clamp_f32(
                            (-px / hw) * light.dir[0] + (-py / hh) * light.dir[1],
                            -0.5,
                            1.0,
                        );
                let lr = accent_rgb[0] * side_bias * light.rgb[0];
                let lg = accent_rgb[1] * side_bias * light.rgb[1];
                let lb = accent_rgb[2] * side_bias * light.rgb[2];
                cr = cr * (1.0 - cov) + lr * cov;
                cg = cg * (1.0 - cov) + lg * cov;
                cb = cb * (1.0 - cov) + lb * cov;
            }

            let ir = (clamp_f32(cr, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let ig = (clamp_f32(cg, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let ib = (clamp_f32(cb, 0.0, 1.0) * 255.0 + 0.5) as u32;
            let mut packed = (ir << 16) | (ig << 8) | ib;
            if packed == key_rgb {
                packed ^= 1;
            }
            sprite_buf[row_dst + x] = packed;
        }
    }
}

/// Schnelle `#![no_std]`-Cosinus-Approximation für `phase_01 ∈ [0, 1]` (Atmungskurve).
#[inline]
pub fn cos_2pi_01(phase_01: f32) -> f32 {
    let mut t = phase_01;
    while t < 0.0 {
        t += 1.0;
    }
    while t >= 1.0 {
        t -= 1.0;
    }
    // Parabel-Approximation von `cos(2πt)` auf `[0, 1]`.
    let d = if t <= 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 };
    let u = d * d * (3.0 - 2.0 * d);
    1.0 - 2.0 * u
}

/// `FS_EMBER_CURSOR`: Rendert den atmenden „Ember Glow“-Kupfer-Glut-Cursor direkt
/// als **Premultiplied `ARGB8888`** in die `Cursor Plane` (`64×64` bzw. `128×128`).
///
/// - Abgerundeter Glut-Kern (`#FFD08A` -> `#E87424`), leicht vergrößert mit weichen Ecken
/// - Weicher radialer Kupfer-Halo (`approx exp(-d * 0.55)`)
/// - `breath` ∈ `[0.0, 1.0]` moduliert Glut-Intensität und sanft die Kerngröße
pub fn render_ember_cursor_argb(
    cursor_buf: &mut [u32],
    cur_size_px: usize,
    cell_w: usize,
    cell_h: usize,
    breath: f32,
    scale: f32,
) {
    if cur_size_px == 0 || cursor_buf.len() < cur_size_px * cur_size_px {
        return;
    }
    let cx = cur_size_px as f32 * 0.5;
    let cy = cur_size_px as f32 * 0.5;
    let b = clamp_f32(breath, 0.0, 1.0);
    let size_pulse = 0.96 + 0.12 * b;
    let hw = cell_w as f32 * 0.56 * size_pulse;
    let hh = cell_h as f32 * 0.47 * size_pulse;
    let r = (4.2 * scale).min(hw).min(hh);
    let glow_gain = 0.65 + 0.35 * b;

    for y in 0..cur_size_px {
        let py = (y as f32 + 0.5) - cy;
        let row = y * cur_size_px;
        for x in 0..cur_size_px {
            let px = (x as f32 + 0.5) - cx;
            // Abgerundete Rechteck-SDF des Glut-Kerns.
            let qx = (if px < 0.0 { -px } else { px }) - (hw - r);
            let qy = (if py < 0.0 { -py } else { py }) - (hh - r);
            let ax = max_f32(qx, 0.0);
            let ay = max_f32(qy, 0.0);
            let d = sqrt_f32(ax * ax + ay * ay) + max_f32(qx, qy).min(0.0) - r;

            if d <= 0.5 {
                // Heißer Glut-Kern (#FFD08A oben/Mitte -> #E87424 unten/Rand).
                let cov = clamp_f32(0.5 - d, 0.0, 1.0);
                let v = clamp_f32(0.5 - py / (hh * 2.0), 0.0, 1.0);
                let cr = lerp_f32(0.91, 1.00, v) * (0.90 + 0.10 * b);
                let cg = lerp_f32(0.45, 0.82, v) * (0.85 + 0.15 * b);
                let cb = lerp_f32(0.14, 0.54, v) * (0.80 + 0.20 * b);
                let a = cov;
                let ia = (clamp_f32(a, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let ir = (clamp_f32(cr * a, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let ig = (clamp_f32(cg * a, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let ib = (clamp_f32(cb * a, 0.0, 1.0) * 255.0 + 0.5) as u32;
                cursor_buf[row + x] = (ia << 24) | (ir << 16) | (ig << 8) | ib;
            } else {
                // Weicher radialer Kupfer-Bloom-Halo (rationale Approximation von `exp(-d*0.55)`).
                let dn = d / max_f32(scale, 0.5);
                let fall = 1.0 / (1.0 + dn * 0.24 + dn * dn * 0.028);
                let edge_fade = clamp_f32(
                    1.0 - max_f32(
                        if px < 0.0 { -px } else { px },
                        if py < 0.0 { -py } else { py },
                    ) / (cx - 1.0),
                    0.0,
                    1.0,
                );
                let a = clamp_f32(fall * edge_fade * 0.62 * glow_gain, 0.0, 1.0);
                if a <= 0.005 {
                    cursor_buf[row + x] = 0;
                    continue;
                }
                let ia = (a * 255.0 + 0.5) as u32;
                let ir = (clamp_f32(1.00 * a, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let ig = (clamp_f32(0.56 * a, 0.0, 1.0) * 255.0 + 0.5) as u32;
                let ib = (clamp_f32(0.18 * a, 0.0, 1.0) * 255.0 + 0.5) as u32;
                cursor_buf[row + x] = (ia << 24) | (ir << 16) | (ig << 8) | ib;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoked_paper_glass_interior_fast_path_matches_float_ref() {
        let w = 160usize;
        let h = 128usize;
        let fb = FramebufferInfo {
            base: 0,
            size: (w * h * 4) as u64,
            width: w as u32,
            height: h as u32,
            stride: w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        let mut bb = vec![0u32; w * h];
        for (i, px) in bb.iter_mut().enumerate() {
            *px = (((i * 3) & 0xFF) as u32) << 16
                | (((i * 7) & 0xFF) as u32) << 8
                | (((i * 11) & 0xFF) as u32);
        }
        let mut spr = vec![0u32; w * h];
        render_smoked_paper_glass(&mut spr, w, w, h, 30.0, &bb, &fb, 0, 0);

        for y in 36..(h - 36) {
            for x in 36..(w - 36) {
                let got = spr[y * w + x];
                let (br, bg, bb_c) = unpack_rgb(&fb, bb[y * w + x]);
                let g = paper_grain(x, y);
                let exp_r = (clamp_f32(
                    (9.0 / 255.0) * 0.84 + (br as f32 / 255.0) * 0.16 + g,
                    0.0,
                    1.0,
                ) * 255.0
                    + 0.5) as i32;
                let exp_g = (clamp_f32(
                    (12.0 / 255.0) * 0.84 + (bg as f32 / 255.0) * 0.16 + g,
                    0.0,
                    1.0,
                ) * 255.0
                    + 0.5) as i32;
                let exp_b = (clamp_f32(
                    (18.0 / 255.0) * 0.84 + (bb_c as f32 / 255.0) * 0.16 + g,
                    0.0,
                    1.0,
                ) * 255.0
                    + 0.5) as i32;
                assert!((((got >> 16) & 0xFF) as i32 - exp_r).abs() <= 1);
                assert!((((got >> 8) & 0xFF) as i32 - exp_g).abs() <= 1);
                assert!(((got & 0xFF) as i32 - exp_b).abs() <= 1);
            }
        }
    }

    #[test]
    fn smoked_paper_glass_cuts_out_squircle_corners() {
        let w = 128usize;
        let h = 96usize;
        let fb = FramebufferInfo {
            base: 0,
            size: (w * h * 4) as u64,
            width: w as u32,
            height: h as u32,
            stride: w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        let bb = vec![0x0040_2010u32; w * h];
        let mut spr = vec![0u32; w * h];
        render_smoked_paper_glass(&mut spr, w, w, h, 24.0, &bb, &fb, 0, 0);

        // Äußerste Ecke muss Color-Key sein.
        assert_eq!(spr[0], SPRITE_DEFAULT_COLOR_KEY);
        assert_eq!(spr[w - 1], SPRITE_DEFAULT_COLOR_KEY);
        // Zentrum darf NICHT Color-Key sein.
        assert_ne!(spr[(h / 2) * w + (w / 2)], SPRITE_DEFAULT_COLOR_KEY);
    }

    #[test]
    fn rusty_forge_frame_has_texture_variance_and_reacts_to_lighting() {
        let w = 240usize;
        let h = 160usize;
        let fb = FramebufferInfo {
            base: 0,
            size: (w * h * 4) as u64,
            width: w as u32,
            height: h as u32,
            stride: w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        let bb = vec![0x0010_1218u32; w * h];
        let mut spr_morn = vec![0u32; w * h];
        let mut spr_eve = vec![0u32; w * h];

        render_smoked_paper_glass(&mut spr_morn, w, w, h, 30.0, &bb, &fb, 0, 0);
        render_rusty_forge_frame(
            &mut spr_morn,
            w,
            w,
            h,
            30.0,
            1.0,
            &LightingRig::from_hm(8, 0),
        );

        render_smoked_paper_glass(&mut spr_eve, w, w, h, 30.0, &bb, &fb, 0, 0);
        render_rusty_forge_frame(
            &mut spr_eve,
            w,
            w,
            h,
            30.0,
            1.0,
            &LightingRig::from_hm(17, 30),
        );

        // Prüfe Rost-Texturvarianz entlang der oberen Kante (y = 5).
        let mut min_r = 255u32;
        let mut max_r = 0u32;
        let mut diff_morning_evening = 0usize;
        for x in 40..(w - 40) {
            let pm = spr_morn[5 * w + x];
            let pe = spr_eve[5 * w + x];
            let r = (pm >> 16) & 0xFF;
            min_r = min_r.min(r);
            max_r = max_r.max(r);
            if pm != pe {
                diff_morning_evening += 1;
            }
        }
        assert!(
            max_r - min_r > 20,
            "expected rich rust texture variance, got range {min_r}..={max_r}"
        );
        assert!(
            diff_morning_evening > 40,
            "expected lighting shift between 08:00 and 17:30, got {diff_morning_evening} px"
        );
        // Äußerste Ecke bleibt transparent (Color-Key).
        assert_eq!(spr_morn[0], SPRITE_DEFAULT_COLOR_KEY);
    }

    #[test]
    fn apple_liquid_glass_pill_creates_specular_rim_and_tint() {
        let w = 220usize;
        let h = 64usize;
        let mut spr = vec![0x0010_141Cu32; w * h];
        render_apple_liquid_glass_pill(
            &mut spr,
            w,
            w,
            h,
            20,
            16,
            160,
            32,
            [0.32, 0.58, 0.90],
            &LightingRig::from_hm(10, 0),
            1.0,
        );
        // Inneres der Kapsel muss heller/anders als der dunkle Hintergrund sein.
        let inner = spr[32 * w + 100];
        let rim_top = spr[17 * w + 100];
        assert_ne!(inner, 0x0010_141C);
        assert!((rim_top & 0xFF) > (0x1C), "expected specular/blue rim lift");
    }

    #[test]
    fn acrylic_impasto_regular_has_zero_shadow_and_bold_shifts_with_sun() {
        let slot_w = 16usize;
        let slot_h = 20usize;
        let mut atlas = vec![[0u8; 2]; slot_w * slot_h];
        // Einfaches zentriertes Quadrat mit Meniskus-Höhe in Kanal G.
        for y in 6..14 {
            for x in 5..11 {
                let dx = (x - 5).min(10 - x) as f32;
                let dy = (y - 6).min(13 - y) as f32;
                let h = ((dx.min(dy) + 1.0) / 3.0).clamp(0.0, 1.0);
                atlas[y * slot_w + x] = [255, (h * 255.0) as u8];
            }
        }
        let bg_val = 0x0020_242Cu32;
        let mut buf_reg = vec![bg_val; 32 * 32];
        shade_acrylic_glyph_cell(
            &mut buf_reg,
            32,
            32,
            32,
            &atlas,
            slot_w,
            0,
            0,
            slot_w,
            slot_h,
            4,
            4,
            (220, 200, 180),
            false,
            &LightingRig::from_hm(7, 0),
            1.0,
        );
        // Regular: Pixel außerhalb der Silhouette müssen exakt unverändert sein (0 Schattenpixel).
        assert_eq!(buf_reg[(4 + 14) * 32 + (4 + 11)], bg_val);
        assert_eq!(buf_reg[(4 + 5) * 32 + (4 + 4)], bg_val);

        let mut buf_morn = vec![bg_val; 32 * 32];
        let mut buf_eve = vec![bg_val; 32 * 32];
        shade_acrylic_glyph_cell(
            &mut buf_morn,
            32,
            32,
            32,
            &atlas,
            slot_w,
            0,
            0,
            slot_w,
            slot_h,
            4,
            4,
            (220, 200, 180),
            true,
            &LightingRig::from_hm(7, 0),
            1.0,
        );
        shade_acrylic_glyph_cell(
            &mut buf_eve,
            32,
            32,
            32,
            &atlas,
            slot_w,
            0,
            0,
            slot_w,
            slot_h,
            4,
            4,
            (220, 200, 180),
            true,
            &LightingRig::from_hm(17, 30),
            1.0,
        );
        assert_ne!(
            buf_morn, buf_eve,
            "expected Bold acrylic relief to shift with solar arc"
        );
        // Bei 07:00 (Licht aus links-oben) entsteht rechts-unten ein abgedunkelter Kontaktschatten.
        let shadow_px = buf_morn[(4 + 14) * 32 + (4 + 11)];
        assert!(
            (shadow_px & 0xFF) < (bg_val & 0xFF),
            "expected morning contact shadow bottom-right"
        );
    }

    #[test]
    fn ember_cursor_has_bright_core_and_fading_halo() {
        let mut cur_lo = vec![0u32; 64 * 64];
        let mut cur_hi = vec![0u32; 64 * 64];
        render_ember_cursor_argb(&mut cur_lo, 64, 12, 26, 0.0, 1.0);
        render_ember_cursor_argb(&mut cur_hi, 64, 12, 26, 1.0, 1.0);
        let center = cur_hi[32 * 64 + 32];
        let halo = cur_hi[32 * 64 + 44];
        let edge = cur_hi[0];
        assert_eq!((center >> 24) & 0xFF, 255, "core must be opaque");
        let halo_a = (halo >> 24) & 0xFF;
        assert!(
            halo_a > 5 && halo_a < 220,
            "halo must be translucent, got {halo_a}"
        );
        assert_eq!(edge, 0, "outer corner of cursor plane must be transparent");
        let opaque_lo = cur_lo.iter().filter(|&&p| (p >> 24) == 0xFF).count();
        let opaque_hi = cur_hi.iter().filter(|&&p| (p >> 24) == 0xFF).count();
        assert!(
            opaque_hi > opaque_lo,
            "cursor core should pulse larger ({opaque_hi} > {opaque_lo})"
        );
    }
}
