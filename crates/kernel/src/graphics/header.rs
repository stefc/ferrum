//! `[E3]` HUD-Header für die „Forge Glass“-Konsole (`SpriteOverlay Plane`).
//!
//! Enthält:
//! - Originales Ferrum-Krabben-Emblem (`anim.logo_crab_addr`) via bilinearer Skalierung
//! - Brand-Wortmarke `ϜerrumΩΣ` (`U+03DC`, `U+03A9`, `U+03A3`, nur GOP/GPU!) + Version
//! - 3 schwebende Apple-„Liquid Glass“-Status-Widgets oben rechts

use ferrum_common::font::{
    dist_sq_seg_compact, fast_isqrt_u32, lookup_char, tessellate_glyph_compact, SegCompact,
};
use ferrum_common::HardwareTarget;
use ferrum_hal::gpu::shaders::{render_apple_liquid_glass_pill, render_textured_sprite_bilinear};
use ferrum_hal::gpu::{LightingRig, SPRITE_DEFAULT_COLOR_KEY};

/// Zeichnet anti-aliased UTF-8-Text über die prozedurale Spline-Font direkt in
/// `sprite_buf` (inkl. `ϜerrumΩΣ`). Liefert die gezeichnete Breite in Pixeln.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn draw_spline_text_on_sprite(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    text: &str,
    start_x: i32,
    center_y: i32,
    cap_h_px: i32,
    stroke_r_q4: i32,
    tracking_units: i32,
    fg_rgb: (u8, u8, u8),
) -> i32 {
    if text.is_empty() || cap_h_px <= 0 {
        return 0;
    }
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let cap_h_q4 = cap_h_px << 4;
    let origin_y_q4 = (center_y - cap_h_px / 2) << 4;
    let mut pen_x_q4 = start_x << 4;
    let aa_q4 = 14i32;
    let outer_q4 = stroke_r_q4 + aa_q4;
    let outer_sq = (outer_q4 as u32) * (outer_q4 as u32);
    let pad_px = (outer_q4 >> 4) + 2;
    // Kompaktes 20-B-Segmentarray (1.280 B statt 2.816 B Stack-Belegung).
    let mut segs: [SegCompact; 64] = [SegCompact::default(); 64];

    for ch in text.chars() {
        let glyph = lookup_char(ch);
        let n_segs = tessellate_glyph_compact(
            glyph,
            pen_x_q4,
            origin_y_q4,
            cap_h_q4,
            4,
            0,
            0,
            0,
            &mut segs,
        );
        if n_segs > 0 {
            let mut min_x = i32::MAX;
            let mut max_x = i32::MIN;
            let mut min_y = i32::MAX;
            let mut max_y = i32::MIN;
            for seg in &segs[..n_segs] {
                min_x = min_x.min(seg.ax.min(seg.bx));
                max_x = max_x.max(seg.ax.max(seg.bx));
                min_y = min_y.min(seg.ay.min(seg.by));
                max_y = max_y.max(seg.ay.max(seg.by));
            }
            let x0 = ((min_x >> 4) - pad_px).max(0);
            let x1 = ((max_x >> 4) + pad_px).min(panel_w as i32 - 1);
            let y0 = ((min_y >> 4) - pad_px).max(0);
            let y1 = ((max_y >> 4) + pad_px).min(panel_h as i32 - 1);
            for py in y0..=y1 {
                let py_q4 = (py << 4) + 8;
                let row = py as usize * sprite_stride_px;
                for px in x0..=x1 {
                    let px_q4 = (px << 4) + 8;
                    let mut best = u32::MAX;
                    for seg in &segs[..n_segs] {
                        let d2 = dist_sq_seg_compact(px_q4, py_q4, *seg);
                        if d2 < best {
                            best = d2;
                        }
                    }
                    if best > outer_sq {
                        continue;
                    }
                    let d = fast_isqrt_u32(best) as i32;
                    let alpha = if d <= stroke_r_q4 {
                        255u32
                    } else {
                        let rem = outer_q4 - d;
                        ((rem.max(0) as u32) * 255 / aa_q4 as u32).min(255)
                    };
                    if alpha == 0 {
                        continue;
                    }
                    let idx = row + px as usize;
                    if idx >= sprite_buf.len() {
                        continue;
                    }
                    let bg = sprite_buf[idx];
                    let inv = 255 - alpha;
                    let r = (fg_rgb.0 as u32 * alpha + ((bg >> 16) & 0xFF) * inv) / 255;
                    let g = (fg_rgb.1 as u32 * alpha + ((bg >> 8) & 0xFF) * inv) / 255;
                    let b = (fg_rgb.2 as u32 * alpha + (bg & 0xFF) * inv) / 255;
                    let mut packed = (r << 16) | (g << 8) | b;
                    if packed == key_rgb {
                        packed ^= 1;
                    }
                    sprite_buf[idx] = packed;
                }
            }
        }
        pen_x_q4 += ((glyph.advance as i32 + tracking_units) * cap_h_q4) / 14;
    }
    (pen_x_q4 >> 4) - start_x
}

fn measure_utf8_px(text: &str, cap_h_px: i32, tracking_units: i32) -> i32 {
    let mut pen_q4 = 0i32;
    let cap_h_q4 = cap_h_px << 4;
    for ch in text.chars() {
        let g = lookup_char(ch);
        pen_q4 += ((g.advance as i32 + tracking_units) * cap_h_q4) / 14;
    }
    pen_q4 >> 4
}

/// Rendert den kompletten `[E3]`-HUD-Header in `sprite_buf`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn render_hud_header(
    sprite_buf: &mut [u32],
    sprite_stride_px: usize,
    panel_w: usize,
    panel_h: usize,
    crab_sprite: &[u32],
    crab_w: usize,
    crab_h: usize,
    target: HardwareTarget,
    scale: f32,
    light: &LightingRig,
) {
    let bezel_px = (11.5 * scale) as usize;
    let header_h = (54.0 * scale) as usize;
    let header_cy = (bezel_px + header_h / 2) as i32;

    // 1. Originales Ferrum-Krabben-Emblem oben links.
    let icon_sz = (36.0 * scale) as usize;
    let icon_x = bezel_px + (16.0 * scale) as usize;
    let icon_y = bezel_px + header_h.saturating_sub(icon_sz) / 2;
    if !crab_sprite.is_empty() && crab_w > 0 && crab_h > 0 {
        render_textured_sprite_bilinear(
            sprite_buf,
            sprite_stride_px,
            panel_w,
            panel_h,
            crab_sprite,
            crab_w,
            crab_h,
            icon_x,
            icon_y,
            icon_sz,
            icon_sz,
        );
    }

    // 2. Wortmarke `ϜerrumΩΣ` (nur GOP/GPU!) + `Kernel Console v<version>` –
    //    bewusst leichter, nicht-fetter Strich mit luftigem Tracking für Retina & Non-Retina.
    let text_x = (icon_x + icon_sz + (14.0 * scale) as usize) as i32;
    let brand_h = (20.0 * scale) as i32;
    let brand_stroke = (brand_h * 16 * 52 / 1000).max(11);
    let brand_tracking = 3;
    // Leichter Kontaktschatten für Plastizität unter dem Sonnenbogen.
    let _ = draw_spline_text_on_sprite(
        sprite_buf,
        sprite_stride_px,
        panel_w,
        panel_h,
        "ϜerrumΩΣ",
        text_x + (1.0 * scale) as i32,
        header_cy - (7.0 * scale) as i32 + (1.0 * scale) as i32,
        brand_h,
        brand_stroke,
        brand_tracking,
        (0x12, 0x0A, 0x06),
    );
    let _ = draw_spline_text_on_sprite(
        sprite_buf,
        sprite_stride_px,
        panel_w,
        panel_h,
        "ϜerrumΩΣ",
        text_x,
        header_cy - (7.0 * scale) as i32,
        brand_h,
        brand_stroke,
        brand_tracking,
        (0xFF, 0xE2, 0xB8),
    );

    let sub_h = (9.0 * scale) as i32;
    let sub_stroke = (sub_h * 16 * 50 / 1000).max(7);
    let mut sub_buf = [0u8; 64];
    let prefix = b"KERNEL CONSOLE ";
    let ver = ferrum_common::FERRUM_VERSION_LABEL.as_bytes();
    let p_len = prefix.len().min(sub_buf.len());
    sub_buf[..p_len].copy_from_slice(&prefix[..p_len]);
    let v_len = ver.len().min(sub_buf.len() - p_len);
    sub_buf[p_len..p_len + v_len].copy_from_slice(&ver[..v_len]);
    let sub_text = core::str::from_utf8(&sub_buf[..p_len + v_len]).unwrap_or("KERNEL CONSOLE");
    let _ = draw_spline_text_on_sprite(
        sprite_buf,
        sprite_stride_px,
        panel_w,
        panel_h,
        sub_text,
        text_x,
        header_cy + (12.0 * scale) as i32,
        sub_h,
        sub_stroke,
        2,
        (0xA8, 0xB3, 0xC2),
    );

    // 3. Drei schwebende Apple-„Liquid Glass“-Status-Pills oben rechts (keine Buttons).
    let (model_lbl, arch_lbl): (&str, &str) = match target {
        HardwareTarget::A1181 => ("MacBook5,2 · A1181", "Core 2 Duo · SSE2"),
        HardwareTarget::A1425 => ("MacBookPro10,2 · A1425", "Ivy Bridge · AVX"),
        HardwareTarget::A1502 => ("MacBookPro12,1 · A1502", "Broadwell · AVX2"),
        _ => ("MacBookPro9,2 · A1278", "Ivy Bridge · AVX"),
    };
    struct GlassPillSpec {
        label: &'static str,
        tint: [f32; 3],
        text_rgb: (u8, u8, u8),
    }
    let pills = [
        GlassPillSpec {
            label: model_lbl,
            tint: [0.30, 0.56, 0.90],
            text_rgb: (0xE8, 0xF2, 0xFF),
        },
        GlassPillSpec {
            label: arch_lbl,
            tint: [0.85, 0.50, 0.22],
            text_rgb: (0xFF, 0xE8, 0xCC),
        },
        GlassPillSpec {
            label: "CPL0 · CLI",
            tint: [0.22, 0.72, 0.48],
            text_rgb: (0xD6, 0xFF, 0xE8),
        },
    ];

    let pill_h = (31.0 * scale) as usize;
    let pill_y = bezel_px + header_h.saturating_sub(pill_h) / 2;
    let pill_gap = (14.0 * scale) as usize;
    let pill_pad_x = (18.0 * scale) as usize;
    let lbl_h = (10.0 * scale) as i32;
    let lbl_stroke = (lbl_h * 16 * 50 / 1000).max(8);
    let lbl_tracking = 2;

    let mut right_edge = panel_w.saturating_sub(bezel_px + (18.0 * scale) as usize);
    for pill in pills.iter().rev() {
        let tw = measure_utf8_px(pill.label, lbl_h, lbl_tracking).max(20) as usize;
        let pw = tw + pill_pad_x * 2;
        if right_edge < pw + (220.0 * scale) as usize {
            break;
        }
        let px = right_edge - pw;
        render_apple_liquid_glass_pill(
            sprite_buf,
            sprite_stride_px,
            panel_w,
            panel_h,
            px,
            pill_y,
            pw,
            pill_h,
            pill.tint,
            light,
            scale,
        );
        let _ = draw_spline_text_on_sprite(
            sprite_buf,
            sprite_stride_px,
            panel_w,
            panel_h,
            pill.label,
            (px + pill_pad_x) as i32,
            (pill_y + pill_h / 2) as i32,
            lbl_h,
            lbl_stroke,
            lbl_tracking,
            pill.text_rgb,
        );
        right_edge = px.saturating_sub(pill_gap);
    }
}
