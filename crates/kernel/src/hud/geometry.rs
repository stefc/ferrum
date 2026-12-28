//! Host-testbare Layout- und Geometrie-Berechnungen für das HUD-Panel
//! (Normal, Fullscreen sowie vorbereitetes `:vsplit` für Phase 5).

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
use ferrum_common::{BootInfo, HardwareTarget};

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
use crate::runtime::{KernelRuntimeState, SPRITE_MAX_H, SPRITE_MAX_W};

/// Berechnete Innengeometrie des TTY-Viewports innerhalb eines Panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudViewportGeometry {
    pub body_x: usize,
    pub console_y0: usize,
    pub band_w: usize,
    pub band_h: usize,
    pub max_cols: usize,
    pub visible_rows: usize,
}

/// Berechnet die Innengeometrie des TTY-Viewports passend zu Normal vs. Fullscreen und Zellgröße.
#[inline]
pub fn compute_console_geometry(
    panel_w: usize,
    panel_h: usize,
    scale: f32,
    fullscreen: bool,
    cell_w: usize,
    cell_h: usize,
) -> HudViewportGeometry {
    let cw = cell_w.max(1);
    let ch = cell_h.max(1);
    let bezel_px = if fullscreen {
        0usize
    } else {
        (11.5 * scale) as usize
    };
    let header_bottom = if fullscreen {
        (6.0 * scale) as usize
    } else {
        ((11.5 + 54.0) * scale) as usize
    };
    let footer_top = panel_h.saturating_sub(bezel_px + (36.0 * scale) as usize);
    let pad_x = if fullscreen {
        (10.0 * scale) as usize
    } else {
        (22.0 * scale) as usize
    };
    let pad_y = (4.0 * scale) as usize;
    let body_x = bezel_px + pad_x;
    let band_w = panel_w.saturating_sub(body_x * 2);
    let max_cols = (band_w / cw).max(1);
    let avail_h = footer_top.saturating_sub(header_bottom + pad_y * 2);
    let visible_rows = (avail_h / ch).max(2);
    let band_h = visible_rows * ch;
    let console_y0 = header_bottom + pad_y + avail_h.saturating_sub(band_h) / 2;
    HudViewportGeometry {
        body_x,
        console_y0,
        band_w,
        band_h,
        max_cols,
        visible_rows,
    }
}

/// Teilt eine `HudViewportGeometry` im Fullscreen-`:vsplit`-Modus (`50:50` mit Trennlinie).
#[allow(dead_code)]
pub fn compute_vsplit_panes(
    base: HudViewportGeometry,
    cell_w: usize,
) -> (HudViewportGeometry, HudViewportGeometry, usize) {
    let cw = cell_w.max(1);
    let divider_px = cw; // 1 Spalte zentrierte Trennlinie `│`
    let half_w = base.band_w.saturating_sub(divider_px) / 2;
    let pane_cols = (half_w / cw).max(1);
    let left_w = pane_cols * cw;
    let div_x = base.body_x + left_w;
    let right_x = div_x + divider_px;
    let right_w = base.band_w.saturating_sub(left_w + divider_px);
    let right_cols = (right_w / cw).max(1);

    let left = HudViewportGeometry {
        body_x: base.body_x,
        console_y0: base.console_y0,
        band_w: left_w,
        band_h: base.band_h,
        max_cols: pane_cols,
        visible_rows: base.visible_rows,
    };
    let right = HudViewportGeometry {
        body_x: right_x,
        console_y0: base.console_y0,
        band_w: right_w,
        band_h: base.band_h,
        max_cols: right_cols,
        visible_rows: base.visible_rows,
    };
    (left, right, div_x)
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
#[inline]
pub(crate) fn prompt_user_for(target: HardwareTarget) -> &'static str {
    match target {
        HardwareTarget::A1181 => "root@A1181",
        HardwareTarget::A1425 => "root@A1425",
        HardwareTarget::A1502 => "root@A1502",
        _ => "root@A1278",
    }
}

/// Übernimmt die aktive Panel-Geometrie (Normal vs. Fullscreen) in `rt.hud`.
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
pub(crate) fn apply_panel_geometry(boot_info: &BootInfo, rt: &mut KernelRuntimeState) {
    let fb_w = boot_info.framebuffer.width as usize;
    let fb_h = boot_info.framebuffer.height as usize;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let hud = &mut rt.hud;
    if rt.sessions.is_fullscreen() {
        let pw = fb_w.min(SPRITE_MAX_W);
        let ph = fb_h.min(SPRITE_MAX_H);
        let pstride_px = ((pw + 15) & !15).min(SPRITE_MAX_W);
        hud.panel_x = fb_w.saturating_sub(pw) / 2;
        hud.panel_y_target = fb_h.saturating_sub(ph) / 2;
        hud.panel_w = pw;
        hud.panel_h = ph;
        hud.panel_stride_px = pstride_px;
        hud.panel_corner_r = 0.0;
        hud.bezel_px = 0;
    } else {
        hud.panel_x = hud.normal_panel_x;
        hud.panel_y_target = hud.normal_panel_y_target;
        hud.panel_w = hud.normal_panel_w;
        hud.panel_h = hud.normal_panel_h;
        hud.panel_stride_px = hud.normal_panel_stride_px;
        hud.panel_corner_r = hud.normal_panel_corner_r;
        hud.bezel_px = (11.5 * scale) as usize;
    }
    hud.soft_pipe.state.sprite.pos_x = hud.panel_x as i32;
    hud.soft_pipe.state.sprite.pos_y = hud.panel_y_target as i32;
    hud.soft_pipe.state.sprite.width = hud.panel_w;
    hud.soft_pipe.state.sprite.height = hud.panel_h;
    hud.soft_pipe.state.sprite.stride_bytes = hud.panel_stride_px * 4;
    hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
}

/// Restauriert das gesamte bisherige Panel-Rechteck sauber aus dem RAM-Backbuffer.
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
pub(crate) fn clear_prev_panel_on_fb(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    row_scratch: &mut [u32],
) {
    let fb = crate::mm::fb_info_virt(&boot_info.framebuffer);
    let bb_ptr = if rt.anim_state.backbuffer_addr != 0 {
        crate::mm::phys_to_virt(rt.anim_state.backbuffer_addr) as *const u32
    } else {
        core::ptr::null()
    };
    if bb_ptr.is_null() || fb.base == 0 {
        return;
    }
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let backbuffer = unsafe { core::slice::from_raw_parts(bb_ptr, fb_w * fb_h) };
    let hud = &mut rt.hud;
    hud.soft_pipe.state.sprite.enabled = false;
    let prev = hud.prev_panel_rect;
    hud.prev_panel_rect = unsafe {
        hud.soft_pipe.blit_sprite_rect_2d_ram(
            &fb,
            backbuffer,
            &hud.sprite_overlay_buf,
            row_scratch,
            prev,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_geometry_clips_cleanly_across_non_retina_and_retina_modes() {
        // Non-Retina 1280x800 Normal
        let nr_n = compute_console_geometry(1160, 700, 1.0, false, 10, 20);
        assert!(nr_n.body_x > 0);
        assert!(nr_n.body_x * 2 + nr_n.band_w <= 1160);
        assert!(nr_n.console_y0 + nr_n.band_h <= 700);
        assert!(nr_n.max_cols >= 80 && nr_n.visible_rows >= 20);

        // Non-Retina 1280x800 Fullscreen
        let nr_f = compute_console_geometry(1280, 800, 1.0, true, 10, 20);
        assert!(nr_f.max_cols >= 120);
        assert!(nr_f.visible_rows > nr_n.visible_rows);

        // Retina 2560x1600 Normal & Fullscreen
        let ret_n = compute_console_geometry(2320, 1400, 2.0, false, 20, 40);
        assert!(ret_n.body_x * 2 + ret_n.band_w <= 2320);
        assert!(ret_n.console_y0 + ret_n.band_h <= 1400);

        let ret_f = compute_console_geometry(2560, 1600, 2.0, true, 20, 40);
        let (left, right, div_x) = compute_vsplit_panes(ret_f, 20);
        assert_eq!(div_x, left.body_x + left.band_w);
        assert!(right.body_x > div_x);
        assert!(right.body_x + right.band_w <= 2560);
        assert!(left.max_cols >= 60 && right.max_cols >= 60);
    }
}
