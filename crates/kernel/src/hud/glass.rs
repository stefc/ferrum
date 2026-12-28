//! Einheitliche, farbformat- (`Rgb`/`Bgr`) und `SPRITE_DEFAULT_COLOR_KEY`-sichere
//! Smoked-Paper-Glass-Restauration sowie Sprite-Band-Blit, Lock-Pulse-Rim und Footer-Stamping.

#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
use ferrum_common::BootInfo;
use ferrum_common::PixelFormat;

/// Parameter-Struct für eine rechteckige Smoked-Paper-Glass-Restauration.
#[derive(Clone, Copy, Debug)]
pub struct GlassRestoreSpec {
    pub fb_w: usize,
    pub fb_h: usize,
    pub fb_format: PixelFormat,
    pub panel_x: usize,
    pub panel_y: usize,
    pub panel_w: usize,
    pub panel_h: usize,
    pub panel_stride_px: usize,
    pub rect_x0: usize,
    pub rect_y0: usize,
    pub rect_w: usize,
    pub rect_h: usize,
    pub color_key: u32,
}

/// Berechnet einen einzelnen Smoked-Paper-Glass-Pixel mit explizitem `Bgr`/`Rgb`- und
/// Color-Key-Kollisionsschutz (`0` transparente Pixellöcher im Glas!).
#[inline]
pub fn smoked_glass_pixel_from_backbuffer(
    bb_px: u32,
    fb_format: PixelFormat,
    lx: usize,
    ly: usize,
    color_key: u32,
) -> u32 {
    let key_rgb = color_key & 0x00FF_FFFF;
    let (br, bg_g, bb_b) = if fb_format == PixelFormat::Rgb {
        (
            (bb_px & 0xFF) as i32,
            ((bb_px >> 8) & 0xFF) as i32,
            ((bb_px >> 16) & 0xFF) as i32,
        )
    } else {
        (
            ((bb_px >> 16) & 0xFF) as i32,
            ((bb_px >> 8) & 0xFF) as i32,
            (bb_px & 0xFF) as i32,
        )
    };
    let grain = simple_paper_grain_i32(lx, ly);
    let r = (((9 * 214 + br * 41 + 128) >> 8) + grain).clamp(0, 255) as u32;
    let g = (((12 * 214 + bg_g * 41 + 128) >> 8) + grain).clamp(0, 255) as u32;
    let b = (((18 * 214 + bb_b * 41 + 128) >> 8) + grain).clamp(0, 255) as u32;
    let mut p = (r << 16) | (g << 8) | b;
    if p == key_rgb {
        p ^= 1;
    }
    p
}

/// Exakt identische Papierkorn-Formel wie `ferrum_hal_gpu::shaders::paper_grain_i32`,
/// damit auch der featurelose Host-Build (`cargo test -p ferrum-kernel --lib`) prüfbar bleibt.
#[inline]
fn simple_paper_grain_i32(x: usize, y: usize) -> i32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    ((h & 7) as i32) - 3
}

/// Restauriert ein Rechteck in `sprite_buf` direkt aus dem RAM-`backbuffer` (niemals VRAM-Reads!).
///
/// Einzige zentrale Restaurationsfunktion für Viewport-, Prompt- und Cursor-Dirty-Rects (`[TD-04]`).
pub fn restore_smoked_glass_rect(
    sprite_buf: &mut [u32],
    backbuffer: &[u32],
    spec: GlassRestoreSpec,
) {
    if spec.rect_w == 0 || spec.rect_h == 0 || spec.fb_w == 0 || spec.fb_h == 0 {
        return;
    }
    let y_end = spec.rect_y0.saturating_add(spec.rect_h).min(spec.panel_h);
    let x_end = spec.rect_x0.saturating_add(spec.rect_w).min(spec.panel_w);
    for ly in spec.rect_y0..y_end {
        let sy = spec.panel_y.saturating_add(ly);
        if sy >= spec.fb_h {
            break;
        }
        let srow = ly.saturating_mul(spec.panel_stride_px);
        let brow = sy.saturating_mul(spec.fb_w);
        for lx in spec.rect_x0..x_end {
            let sx = spec.panel_x.saturating_add(lx);
            if sx >= spec.fb_w {
                break;
            }
            let bb_idx = brow + sx;
            let sp_idx = srow + lx;
            if bb_idx >= backbuffer.len() || sp_idx >= sprite_buf.len() {
                break;
            }
            sprite_buf[sp_idx] = smoked_glass_pixel_from_backbuffer(
                backbuffer[bb_idx],
                spec.fb_format,
                lx,
                ly,
                spec.color_key,
            );
        }
    }
}

#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
#[inline(never)]
pub(crate) fn clear_and_restore_sprite_band(
    boot_info: &BootInfo,
    rt: &mut crate::runtime::KernelRuntimeState,
    y0: usize,
    band_h: usize,
    x0: usize,
    band_w: usize,
) {
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let bb_ptr = if rt.anim_state.backbuffer_addr != 0 {
        crate::mm::phys_to_virt(rt.anim_state.backbuffer_addr) as *const u32
    } else {
        core::ptr::null()
    };
    if bb_ptr.is_null() || fb.base == 0 || band_h == 0 || band_w == 0 {
        return;
    }
    let backbuffer = unsafe { core::slice::from_raw_parts(bb_ptr, fb_w * fb_h) };
    let spec = GlassRestoreSpec {
        fb_w,
        fb_h,
        fb_format: fb.format,
        panel_x: rt.hud.panel_x,
        panel_y: rt.hud.panel_y_target,
        panel_w: rt.hud.panel_w,
        panel_h: rt.hud.panel_h,
        panel_stride_px: rt.hud.panel_stride_px,
        rect_x0: x0,
        rect_y0: y0,
        rect_w: band_w,
        rect_h: band_h,
        color_key: ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY,
    };
    restore_smoked_glass_rect(&mut rt.hud.sprite_overlay_buf, backbuffer, spec);
}

/// Blittet einen fertigen rechteckigen Ausschnitt aus `sprite_overlay_buf` zeilenweise ins VRAM.
#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
#[inline(never)]
pub(crate) fn blit_sprite_band_to_fb(
    boot_info: &BootInfo,
    rt: &crate::runtime::KernelRuntimeState,
    row_scratch: &mut [u32],
    y0: usize,
    band_h: usize,
    x0: usize,
    band_w: usize,
) {
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let stride = fb.stride as usize;
    let fb_ptr = if fb.base != 0 {
        crate::mm::phys_to_virt(fb.base) as *mut u32
    } else {
        core::ptr::null_mut()
    };
    if fb_ptr.is_null() {
        return;
    }
    let hud = &rt.hud;
    let y_end = (y0 + band_h).min(hud.panel_h);
    let x_end = (x0 + band_w).min(hud.panel_w);
    let w_px = x_end.saturating_sub(x0).min(row_scratch.len());
    if w_px == 0 {
        return;
    }
    for ly in y0..y_end {
        let sy = hud.panel_y_target + ly;
        if sy >= fb_h {
            break;
        }
        let srow = ly * hud.panel_stride_px + x0;
        let sx0 = hud.panel_x + x0;
        if sx0 >= fb_w {
            break;
        }
        let copy_w = w_px.min(fb_w - sx0);
        for i in 0..copy_w {
            let p = hud.sprite_overlay_buf[srow + i];
            row_scratch[i] = ferrum_common::pixel::pack_rgb(
                fb,
                ((p >> 16) & 0xFF) as u8,
                ((p >> 8) & 0xFF) as u8,
                (p & 0xFF) as u8,
            );
        }
        unsafe {
            let dst = fb_ptr.add(sy * stride + sx0);
            ferrum_hal::framebuf::blit_span_nt(dst, row_scratch.as_ptr(), copy_w);
        }
    }
    ferrum_hal::framebuf::flush_wc();
}

/// Zeichnet den kurzen Kupfer-Induktionsschimmer (`lock_pulse`) nach dem magnetischen Einrasten
/// entlang der 4 äußeren Panel-Kanten ohne VRAM-Reads und ohne `sprite_overlay_buf` zu verändern.
#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
#[inline(never)]
pub(crate) fn render_lock_pulse_rim(
    boot_info: &BootInfo,
    rt: &crate::runtime::KernelRuntimeState,
    row_scratch: &mut [u32],
    pulse: f32,
) {
    let fb = &boot_info.framebuffer;
    let fb_ptr = if fb.base != 0 {
        crate::mm::phys_to_virt(fb.base) as *mut u32
    } else {
        core::ptr::null_mut()
    };
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let stride = fb.stride as usize;
    if fb_ptr.is_null() {
        return;
    }
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let rim_px = (3.0 * scale) as usize;
    let hud = &rt.hud;
    let spr = &hud.sprite_overlay_buf;
    let key_rgb = ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let glow_a = (pulse * 0.72).clamp(0.0, 0.72);
    let glow_r = 255.0f32;
    let glow_g = 166.0f32;
    let glow_b = 76.0f32;
    let mix_px = |sp: u32, strength: f32| -> u32 {
        let a = (glow_a * strength).clamp(0.0, 1.0);
        let r = (((sp >> 16) & 0xFF) as f32 * (1.0 - a) + glow_r * a + 0.5) as u8;
        let g = (((sp >> 8) & 0xFF) as f32 * (1.0 - a) + glow_g * a + 0.5) as u8;
        let b = ((sp & 0xFF) as f32 * (1.0 - a) + glow_b * a + 0.5) as u8;
        ferrum_common::pixel::pack_rgb(fb, r, g, b)
    };
    let mut draw_edge_span = |ly: usize, x0: usize, x1: usize, strength: f32| {
        let sy = hud.panel_y_target + ly;
        if sy >= fb_h || x1 <= x0 {
            return;
        }
        let srow = ly * hud.panel_stride_px;
        let mut run_start: Option<usize> = None;
        for lx in x0..x1.min(hud.panel_w) {
            let sx = hud.panel_x + lx;
            if sx >= fb_w {
                break;
            }
            let sp = spr[srow + lx] & 0x00FF_FFFF;
            if sp == key_rgb {
                if let Some(rs) = run_start.take() {
                    let len = lx - rs;
                    if len > 0 {
                        unsafe {
                            let dst = fb_ptr.add(sy * stride + hud.panel_x + rs);
                            ferrum_hal::framebuf::blit_span_nt(dst, row_scratch.as_ptr(), len);
                        }
                    }
                }
                continue;
            }
            let rs = *run_start.get_or_insert(lx);
            let dst_i = lx - rs;
            if dst_i < row_scratch.len() {
                row_scratch[dst_i] = mix_px(sp, strength);
            }
        }
        if let Some(rs) = run_start {
            let end = x1.min(hud.panel_w).min(fb_w.saturating_sub(hud.panel_x));
            let len = end.saturating_sub(rs).min(row_scratch.len());
            if len > 0 {
                unsafe {
                    let dst = fb_ptr.add(sy * stride + hud.panel_x + rs);
                    ferrum_hal::framebuf::blit_span_nt(dst, row_scratch.as_ptr(), len);
                }
            }
        }
    };
    let corner_skip = if hud.panel_corner_r > 0.5 {
        (hud.panel_corner_r as usize).min(hud.panel_w / 4)
    } else {
        0
    };
    for k in 0..rim_px {
        let strength = 1.0 - (k as f32 / rim_px as f32) * 0.65;
        draw_edge_span(
            k,
            corner_skip,
            hud.panel_w.saturating_sub(corner_skip),
            strength,
        );
        draw_edge_span(
            hud.panel_h.saturating_sub(1 + k),
            corner_skip,
            hud.panel_w.saturating_sub(corner_skip),
            strength,
        );
    }
    let y_lo = corner_skip;
    let y_hi = hud.panel_h.saturating_sub(corner_skip);
    for ly in y_lo..y_hi {
        draw_edge_span(ly, 0, rim_px, 0.90);
        draw_edge_span(ly, hud.panel_w.saturating_sub(rim_px), hud.panel_w, 0.90);
    }
    ferrum_hal::framebuf::flush_wc();
}

/// Erstellt einen aktuellen `FooterTelemetry`-Snapshot für die angegebene Session.
#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
#[inline(never)]
pub(crate) fn build_footer_telemetry(
    rt: &crate::runtime::KernelRuntimeState,
    dir: crate::tty::CompassDir,
    uptime_ms: u64,
    hda_playing: bool,
) -> crate::graphics::footer::FooterTelemetry {
    // Leichtgewichtiger Live-Snapshot ohne 48-KiB-Stack-Sentinel-Scan im 10-Hz-Footer-Pfad.
    let buddy_free = crate::mm::BUDDY_ALLOC.lock().stats().free_pages();
    let slub_bytes = crate::mm::slub::SLUB_ALLOC.lock().stats().allocated_bytes;
    let free_ram_mib = crate::mm::buddy::BuddyStats::pages_to_mib(buddy_free);
    let heap_used_kib = (slub_bytes as u64).div_ceil(1024);
    let light =
        crate::runtime::select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let session_state = rt
        .sessions
        .get(dir)
        .map_or(crate::tty::TtySessionState::Idle, |s| {
            s.server.session_state()
        });
    crate::graphics::footer::FooterTelemetry {
        uptime_ms,
        boot_duration_5ms: rt.boot_duration_5ms,
        free_ram_mib,
        heap_used_kib,
        fps: rt.hud.measured_fps,
        frame_us: rt.hud.last_frame_us,
        is_wc: rt.fb_is_wc,
        local_weekday: rt.local_now.local.weekday_short(),
        local_hour: rt.local_now.local.hour,
        local_min: rt.local_now.local.minute,
        tz_abbr: rt.local_now.tz_abbr,
        geo_coord: rt
            .geo_info
            .coord
            .map(|c| (c.lat_deg as f32, c.lng_deg as f32)),
        is_day: light.is_day,
        hda_playing,
        com1_ready: rt.serial_present,
        battery: crate::graphics::footer::BatteryFooterState {
            battery_present: rt.smc_snapshot.battery_present,
            ac_online: rt.smc_snapshot.ac_online,
            charging: rt.smc_snapshot.charging,
            charge_pct: rt.smc_snapshot.charge_pct,
        },
        session_state,
        active_dir: Some(dir),
        occupied_mask: rt.sessions.occupied_mask(),
        bezel_px: rt.hud.bezel_px,
        corner_radius_px: rt.hud.panel_corner_r,
    }
}

/// Kopiert den fertig gerenderten Footer-Streifen in `sprite_overlay_buf`.
#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
#[inline(never)]
pub(crate) fn stamp_footer_into_sprite(
    rt: &mut crate::runtime::KernelRuntimeState,
    dir: crate::tty::CompassDir,
    atlas: &crate::graphics::atlas::GlyphAtlas,
    light: &ferrum_hal::gpu::LightingRig,
    scale: f32,
    hda_playing: bool,
) {
    let uptime_ms = rt.monotonic_ms(crate::platform::read_tsc());
    let tel = build_footer_telemetry(rt, dir, uptime_ms, hda_playing);
    let max_w = rt.hud.panel_w.min(2560);
    let (x_pad, band_y_rel, band_w, band_h) = crate::graphics::footer::render_footer_to_buf(
        atlas,
        rt.hud.panel_w,
        rt.hud.panel_h,
        &tel,
        light,
        rt.anim_state.last_t,
        scale,
        &mut rt.hud.footer_band_buf,
        max_w,
    );
    sync_footer_band_into_sprite(rt, x_pad, band_y_rel, band_w, band_h);
}

/// Spiegelt den bereits in `rt.hud.footer_band_buf` gerenderten Footer-Streifen synchron in
/// `rt.hud.sprite_overlay_buf`, damit `tick_background_through_sprite` bei durchlaufenden
/// Hintergrund-Funken/Swirls niemals veraltete Boot-Pixel (`0fps 0 µs` / `1fps`) über
/// vierstellige Live-`WC`-Werte im Footer blittet!
#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
#[inline(never)]
pub(crate) fn sync_footer_band_into_sprite(
    rt: &mut crate::runtime::KernelRuntimeState,
    x_pad: usize,
    band_y_rel: usize,
    band_w: usize,
    band_h: usize,
) {
    if band_w == 0 || band_h == 0 {
        return;
    }
    let key_rgb = ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let stride = rt.hud.panel_stride_px;
    let clip_corners = rt.hud.bezel_px > 0 && rt.hud.panel_corner_r > 0.5;
    for y in 0..band_h {
        let sy = band_y_rel + y;
        if sy >= rt.hud.panel_h {
            break;
        }
        let (ix0, ix1) = if clip_corners {
            ferrum_hal::gpu::shaders::panel_interior_row_span(
                sy,
                rt.hud.panel_w,
                rt.hud.panel_h,
                rt.hud.panel_corner_r,
                rt.hud.bezel_px as f32,
            )
        } else {
            (x_pad, x_pad + band_w)
        };
        let lx0 = ix0.saturating_sub(x_pad).min(band_w);
        let lx1 = ix1.saturating_sub(x_pad).min(band_w);
        let srow = sy * stride + x_pad;
        let frow = y * band_w;
        for x in lx0..lx1 {
            let mut p = rt.hud.footer_band_buf[frow + x] & 0x00FF_FFFF;
            if p == key_rgb {
                p ^= 1;
            }
            if srow + x < rt.hud.sprite_overlay_buf.len() {
                rt.hud.sprite_overlay_buf[srow + x] = p;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoked_glass_restore_never_emits_sprite_color_key_in_rgb_or_bgr() {
        let key_rgb = 0x0009_0C12u32;
        let mut sprite = [0u32; 64];
        // Erzwingt exakte Kollisionssuche über sämtliche RGB-nahe Hintergrundpixel.
        let mut bb = [0u32; 64];
        for (i, slot) in bb.iter_mut().enumerate() {
            *slot = ((i as u32) * 0x0001_0203) & 0x00FF_FFFF;
        }
        for fmt in [PixelFormat::Bgr, PixelFormat::Rgb] {
            let spec = GlassRestoreSpec {
                fb_w: 8,
                fb_h: 8,
                fb_format: fmt,
                panel_x: 0,
                panel_y: 0,
                panel_w: 8,
                panel_h: 8,
                panel_stride_px: 8,
                rect_x0: 0,
                rect_y0: 0,
                rect_w: 8,
                rect_h: 8,
                color_key: key_rgb,
            };
            restore_smoked_glass_rect(&mut sprite, &bb, spec);
            for (i, &px) in sprite.iter().enumerate() {
                assert_ne!(
                    px, key_rgb,
                    "Transparente Colorkey-Lücke bei fmt={:?}, idx={}",
                    fmt, i
                );
            }
        }
        // Direkter Treffer-Test: smoked_glass_pixel_from_backbuffer darf key niemals liefern.
        for r in 0..=255u32 {
            let px = smoked_glass_pixel_from_backbuffer(
                (r << 16) | (0x0C << 8) | 0x12,
                PixelFormat::Bgr,
                0,
                0,
                0x0009_0C12,
            );
            assert_ne!(px, 0x0009_0C12);
        }
    }
}
