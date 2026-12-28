//! Kontrastinvertierender Ember-Glow-Cursor auf der Cursor Plane (`Z=2`).

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use core::fmt::Write;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::BootInfo;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::shaders::{cos_2pi_01, render_ember_cursor_argb};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::graphics;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::hud::dispatch::active_atlas;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::platform::serial_write_str;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::runtime::{KernelRuntimeState, StackBuf, CURSOR_PLANE_BUF};

/// Rendert den atmenden Ember-Glow-Cursor auf der Cursor Plane (`Z=2`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub(crate) fn step_cursor_plane(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    row_scratch: &mut [u32],
    cur_char: Option<char>,
) {
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let fb_ptr = if fb.base != 0 {
        crate::mm::phys_to_virt(fb.base) as *mut u32
    } else {
        return;
    };
    let stride = fb.stride as usize;
    let is_retina = fb_h >= 1200;
    let scale = if is_retina { 2.0f32 } else { 1.0f32 };
    let cur_sz = if is_retina { 128usize } else { 64usize };
    let atlas = active_atlas(rt.sessions.is_fullscreen());
    let cell_w = atlas.cell_w();
    let cell_h = atlas.cell_h();

    let hud = &mut rt.hud;
    let spr: &[u32] = &hud.sprite_overlay_buf;
    let breath = 0.5 + 0.5 * cos_2pi_01(rt.anim_state.last_t * 0.55);
    let breath_step = (breath * 63.0 + 0.5) as u8;

    let cur_buf = unsafe { &mut (*core::ptr::addr_of_mut!(CURSOR_PLANE_BUF)).0 };
    if hud.last_breath_step != Some(breath_step) {
        hud.last_breath_step = Some(breath_step);
        render_ember_cursor_argb(cur_buf, cur_sz, cell_w, cell_h, breath, scale);
    }

    let glyph_x0 = hud.panel_x + hud.cursor_panel_xy.0;
    let glyph_y0 = hud.panel_y_target + hud.cursor_panel_xy.1;
    let cur_center_x = glyph_x0 + cell_w / 2;
    let cur_center_y = glyph_y0 + cell_h / 2;
    let cur_x0_i = cur_center_x as i32 - (cur_sz as i32 / 2);
    let cur_y0_i = cur_center_y as i32 - (cur_sz as i32 / 2);
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let overlay_ch = cur_char.filter(|&c| c != ' ');

    for cy in 0..cur_sz {
        let sy_i = cur_y0_i + cy as i32;
        if sy_i < 0 {
            continue;
        }
        let sy = sy_i as usize;
        if sy >= fb_h {
            break;
        }
        let mut sx_start: Option<usize> = None;
        let mut w_out = 0usize;
        for cx in 0..cur_sz {
            let sx_i = cur_x0_i + cx as i32;
            if sx_i < 0 {
                continue;
            }
            let sx = sx_i as usize;
            if sx >= fb_w {
                break;
            }
            let base_rgb = if sx >= hud.panel_x
                && sx < hud.panel_x + hud.panel_w
                && sy >= hud.panel_y_target
                && sy < hud.panel_y_target + hud.panel_h
            {
                let sp = spr[(sy - hud.panel_y_target) * hud.panel_stride_px + (sx - hud.panel_x)]
                    & 0x00FF_FFFF;
                if sp != key_rgb {
                    (
                        ((sp >> 16) & 0xFF) as u8,
                        ((sp >> 8) & 0xFF) as u8,
                        (sp & 0xFF) as u8,
                    )
                } else {
                    (0x09, 0x0C, 0x12)
                }
            } else {
                (0x09, 0x0C, 0x12)
            };
            let mut mixed = ferrum_hal::gpu::softpipe::blend_premul_argb_over(
                base_rgb,
                cur_buf[cy * cur_sz + cx],
            );
            if let Some(ch) = overlay_ch {
                if sx >= glyph_x0
                    && sx < glyph_x0 + cell_w
                    && sy >= glyph_y0
                    && sy < glyph_y0 + cell_h
                {
                    let a = atlas.glyph_alpha_at(ch, false, sx - glyph_x0, sy - glyph_y0);
                    if a > 0 {
                        let ink = graphics::atlas::best_contrast_ink_rgb(mixed);
                        let ia = a as u16;
                        let inv = 255u16 - ia;
                        mixed = (
                            ((ink.0 as u16 * ia + mixed.0 as u16 * inv) / 255) as u8,
                            ((ink.1 as u16 * ia + mixed.1 as u16 * inv) / 255) as u8,
                            ((ink.2 as u16 * ia + mixed.2 as u16 * inv) / 255) as u8,
                        );
                    }
                }
            }
            let _ = sx_start.get_or_insert(sx);
            row_scratch[w_out] = ferrum_common::pixel::pack_rgb(fb, mixed.0, mixed.1, mixed.2);
            w_out += 1;
        }
        if let Some(sx0) = sx_start {
            if w_out > 0 {
                unsafe {
                    let dst = fb_ptr.add(sy * stride + sx0);
                    ferrum_hal::framebuf::blit_span_nt(dst, row_scratch.as_ptr(), w_out);
                }
            }
        }
    }
    ferrum_hal::framebuf::flush_wc();

    hud.cursor_frames = hud.cursor_frames.saturating_add(1);
    if hud.cursor_frames == 60 && !hud.logged_cursor_verify {
        hud.logged_cursor_verify = true;
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        for &px in spr.iter().step_by(8) {
            h ^= px as u64;
            h = h.wrapping_mul(0x0100_0000_01B3);
        }
        let changed = if h == hud.sprite_hash_at_lock { 0 } else { 1 };
        let mut cmsg = StackBuf::<112>::new();
        let _ = writeln!(
            cmsg,
            "[CURSOR] frames=60 mode={}x{}_ARGB sprite_plane_bytes_changed={}",
            cur_sz, cur_sz, changed
        );
        serial_write_str(cmsg.as_str());
    }
}
