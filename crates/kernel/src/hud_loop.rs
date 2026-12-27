//! Phase-C-HUD-Hauptschleife, Panel-Renderer, 2D-Single-Buffer-Slide-Transitionen,
//! Fullscreen (`-2 pt`), Vim-Befehlsmodus (`Esc` + `:`), Shell-Polling und 10-Hz-Windrose-Footer.
//!
//! Alle Teilphasen sind gezielt mit `#[inline(never)]` getrennt, sodass jeder
//! Stack-Frame im Release-Build komfortabel unterhalb des `2.048-B`-Budgets bleibt.

use core::fmt::Write;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::audio_dt::Song;
use ferrum_common::splash::BootScreenRenderer;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::HardwareTarget;
use ferrum_common::{BootInfo, HalPlatform};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::audio::AudioOutput;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::clock::{resolve_local_time, CmosRtc, RealtimeClock};
use ferrum_hal::framebuf::LinearFramebuffer;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::shaders::{
    cos_2pi_01, render_ember_cursor_argb, render_rusty_forge_frame_opts, render_smoked_paper_glass,
};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::{
    exit_ramp_progress, LightingRig, NormalizedSlideSpring, SPRITE_DEFAULT_COLOR_KEY,
};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::nvram::{
    boot_time_code, chime_muted, chime_volume, decode_boot_time_ms, get_chime, round_up_5ms,
    BootTimeCommitOutcome,
};

use crate::arch;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::drivers;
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
use crate::mm;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::platform::serial_write_byte;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::platform::serial_write_str;
use crate::platform::{read_tsc, KernelHalPlatform};
use crate::runtime::KernelRuntimeState;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::runtime::{
    select_lighting_rig, CrossfadeMode, ExitAfter, SlidePhase, StackBuf, CURSOR_PLANE_BUF,
    GLYPH_ATLAS, GLYPH_ATLAS_FS, ROW_SCRATCH_BUF, SPRITE_MAX_H, SPRITE_MAX_W,
};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::tty;

/// Dauer der sanften Ausblend-Transition nach den echten Bootsteps (ms).
pub(crate) const FADE_OUT_DURATION_MS: u64 = 250;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline]
fn active_atlas(fullscreen: bool) -> &'static graphics::atlas::GlyphAtlas {
    if fullscreen {
        unsafe { &*core::ptr::addr_of!(GLYPH_ATLAS_FS) }
    } else {
        unsafe { &*core::ptr::addr_of!(GLYPH_ATLAS) }
    }
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn ensure_active_atlas_baked<F: FnMut()>(
    fullscreen: bool,
    scale: f32,
    on_slice: F,
) -> &'static graphics::atlas::GlyphAtlas {
    let atlas = if fullscreen {
        unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS_FS) }
    } else {
        unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS) }
    };
    if !atlas.initialized {
        atlas.bake_ascii_with_pump(scale, on_slice);
    }
    atlas
}

/// Berechnet die Innengeometrie des TTY-Viewports passend zu Normal vs. Fullscreen und Zellgröße.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline]
fn compute_console_geometry(
    panel_w: usize,
    panel_h: usize,
    scale: f32,
    fullscreen: bool,
    cell_w: usize,
    cell_h: usize,
) -> (usize, usize, usize, usize, usize, usize) {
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
    let max_cols = (band_w / cell_w).max(1);
    let avail_h = footer_top.saturating_sub(header_bottom + pad_y * 2);
    let visible_rows = (avail_h / cell_h).max(2);
    let band_h = visible_rows * cell_h;
    let console_y0 = header_bottom + pad_y + avail_h.saturating_sub(band_h) / 2;
    (body_x, console_y0, band_w, band_h, max_cols, visible_rows)
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline]
fn prompt_user_for(target: HardwareTarget) -> &'static str {
    match target {
        HardwareTarget::A1181 => "root@A1181",
        HardwareTarget::A1425 => "root@A1425",
        HardwareTarget::A1502 => "root@A1502",
        _ => "root@A1278",
    }
}

/// Übernimmt die aktive Panel-Geometrie (Normal vs. Fullscreen) in `rt.hud`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn apply_panel_geometry(boot_info: &BootInfo, rt: &mut KernelRuntimeState) {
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
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn clear_prev_panel_on_fb(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    row_scratch: &mut [u32],
) {
    let fb = &boot_info.framebuffer;
    let bb_ptr = rt.anim_state.backbuffer_addr as *const u32;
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
            fb,
            backbuffer,
            &hud.sprite_overlay_buf,
            row_scratch,
            prev,
        )
    };
}

/// Erstellt einen aktuellen `FooterTelemetry`-Snapshot für die angegebene Session.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn build_footer_telemetry(
    rt: &KernelRuntimeState,
    dir: tty::CompassDir,
    uptime_ms: u64,
    hda_playing: bool,
) -> graphics::footer::FooterTelemetry {
    let live_mm = mm::kpi_snapshot();
    let free_ram_mib = mm::buddy::BuddyStats::pages_to_mib(live_mm.buddy.free_pages());
    let heap_used_kib = (live_mm.slub.allocated_bytes as u64).div_ceil(1024);
    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let session_state = rt
        .sessions
        .get(dir)
        .map_or(tty::TtySessionState::Idle, |s| s.server.session_state());
    graphics::footer::FooterTelemetry {
        uptime_ms,
        boot_duration_5ms: rt.boot_duration_5ms,
        free_ram_mib,
        heap_used_kib,
        fps: rt.hud.measured_fps,
        frame_us: rt.hud.last_frame_us,
        is_wc: rt.fb_is_wc || live_mm.paging.fb_pat_wc_active,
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
        session_state,
        active_dir: Some(dir),
        occupied_mask: rt.sessions.occupied_mask(),
        bezel_px: rt.hud.bezel_px,
        corner_radius_px: rt.hud.panel_corner_r,
    }
}

/// Formatiert den aktuellen Prompt samt sichtbarem Eingabeausschnitt als echte ANSI-`TtyLine`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn build_prompt_tty_line(
    target: HardwareTarget,
    cwd: &str,
    input_str: &str,
    cur_col: usize,
    max_cols: usize,
) -> (tty::TtyLine, usize, usize) {
    let prompt_user = prompt_user_for(target);
    let cwd_compact = crate::fs::path::compact_prompt_path(cwd, 26);
    let mut prefix_plain =
        alloc::string::String::with_capacity(prompt_user.len() + cwd_compact.len() + 4);
    prefix_plain.push_str(prompt_user);
    prefix_plain.push(' ');
    prefix_plain.push_str(&cwd_compact);
    prefix_plain.push_str(" > ");
    let prefix_len = prefix_plain.chars().count();
    let max_input_cols = max_cols.saturating_sub(prefix_len + 1).max(1);
    let win_start = cur_col.saturating_sub(max_input_cols.saturating_sub(1));
    let visible_input: alloc::string::String = input_str
        .chars()
        .skip(win_start)
        .take(max_input_cols)
        .collect();

    let mut ansi = alloc::string::String::with_capacity(prefix_len + visible_input.len() + 48);
    let _ = write!(
        ansi,
        "\x1b[1;32m{}\x1b[0m\x1b[33m {} > \x1b[0m",
        prompt_user, cwd_compact
    );
    if !visible_input.is_empty() {
        let first_word = input_str.split_whitespace().next().unwrap_or("");
        let cmd_sgr = if crate::shell::completion::is_known_command(first_word) {
            "\x1b[32m"
        } else {
            "\x1b[33m"
        };
        let split_col = if win_start == 0 {
            let lead_ws = visible_input
                .chars()
                .take_while(|c| c.is_whitespace())
                .count();
            (lead_ws + first_word.chars().count()).min(visible_input.chars().count())
        } else {
            0
        };
        if split_col > 0 {
            let cmd_part: alloc::string::String = visible_input.chars().take(split_col).collect();
            let rest_part: alloc::string::String = visible_input.chars().skip(split_col).collect();
            let _ = write!(ansi, "{}{}\x1b[0m", cmd_sgr, cmd_part);
            if !rest_part.is_empty() {
                let _ = write!(ansi, "\x1b[97m{}\x1b[0m", rest_part);
            }
        } else {
            let _ = write!(ansi, "\x1b[97m{}\x1b[0m", visible_input);
        }
    }

    let mut tmp = tty::TtySessionServer::new();
    tmp.push_log_str(&ansi);
    let line = tmp
        .iter_window_styled_lines(1)
        .next()
        .cloned()
        .unwrap_or_default();
    let cursor_col = prefix_len + cur_col.saturating_sub(win_start);
    (line, prefix_len, cursor_col)
}

/// Echo einer abgeschlossenen Shell-Eingabezeile in den Scrollback (mit Syntaxfarbe).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn echo_prompt_command(
    tty_srv: &mut tty::TtySessionServer,
    target: HardwareTarget,
    cwd: &str,
    line_str: &str,
) {
    let prompt_user = prompt_user_for(target);
    let cwd_compact = crate::fs::path::compact_prompt_path(cwd, 26);
    let trimmed_start = line_str.trim_start();
    let first_word = trimmed_start.split_whitespace().next().unwrap_or("");
    let cmd_sgr = if crate::shell::completion::is_known_command(first_word) {
        "\x1b[32m"
    } else {
        "\x1b[33m"
    };
    let mut echo_cmd = alloc::string::String::with_capacity(line_str.len() + 72);
    if first_word.is_empty() {
        let _ = writeln!(
            echo_cmd,
            "\x1b[1;32m{}\x1b[0m\x1b[33m {} > \x1b[0m",
            prompt_user, cwd_compact
        );
    } else {
        let lead_bytes = line_str.len() - trimmed_start.len();
        let split = lead_bytes + first_word.len();
        let _ = writeln!(
            echo_cmd,
            "\x1b[1;32m{}\x1b[0m\x1b[33m {} > \x1b[0m{}{}\x1b[0m{}",
            prompt_user,
            cwd_compact,
            cmd_sgr,
            &line_str[..split],
            &line_str[split..]
        );
    }
    tty_srv.push_log_str(echo_cmd.as_str());
}

/// Schreibt die kompakte `[SYS]`-Statuszeile als ANSI-TTY-Ausgabe in `tty_srv`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn emit_sys_status_tty_line(
    boot_info: &BootInfo,
    rt: &KernelRuntimeState,
    tty_srv: &mut tty::TtySessionServer,
) {
    let bc = boot_info.nvram.boot_config;
    let vol = boot_info.nvram.chime_volume;
    let mut sys_line = alloc::string::String::with_capacity(144);
    if let Some(err) = rt.usb.last_bind_err {
        let _ = writeln!(
            sys_line,
            "\x1b[1;35m[SYS]\x1b[0m {} Vol {}{} -> {}ms (q={}) | {:02}:{:02} UTC | KBD:{} \x1b[33merr:{:?}\x1b[0m",
            get_chime(bc).label(),
            chime_volume(vol),
            if chime_muted(vol) { "M" } else { "/127" },
            rt.boot_duration_5ms,
            boot_time_code(rt.nvram_store.handoff().boot_config),
            rt.rtc_now.hour,
            rt.rtc_now.minute,
            rt.usb.keyboards.len(),
            err,
        );
    } else {
        let _ = writeln!(
            sys_line,
            "\x1b[1;35m[SYS]\x1b[0m {} Vol {}{} -> {}ms (q={}) | {:02}:{:02} UTC | KBD:{} \x1b[32mact\x1b[0m",
            get_chime(bc).label(),
            chime_volume(vol),
            if chime_muted(vol) { "M" } else { "/127" },
            rt.boot_duration_5ms,
            boot_time_code(rt.nvram_store.handoff().boot_config),
            rt.rtc_now.hour,
            rt.rtc_now.minute,
            rt.usb.keyboards.len(),
        );
    }
    tty_srv.push_log_str(sys_line.as_str());
}

/// Baut die optionale Vim-Status-/Befehlszeile für die unterste TTY-Zeile über dem Footer.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn build_vim_row_line(
    vim_mode: &tty::WindowCmdMode,
    vim_status: Option<(&str, bool)>,
    max_cols: usize,
) -> Option<(tty::TtyLine, Option<usize>)> {
    let mut ansi = alloc::string::String::with_capacity(96);
    let mut cursor_col = None;
    match vim_mode {
        tty::WindowCmdMode::Normal => {
            ansi.push_str("\x1b[1;33;40m [NORMAL] \x1b[0m\x1b[90m : Befehl  i/Esc Eingabe\x1b[0m");
        }
        tty::WindowCmdMode::Command(buf) => {
            let max_buf = max_cols.saturating_sub(2);
            let shown: alloc::string::String = buf.chars().take(max_buf).collect();
            let _ = write!(ansi, "\x1b[1;38;5;222m:\x1b[97m{}\x1b[0m", shown);
            cursor_col = Some(1 + shown.chars().count());
        }
        tty::WindowCmdMode::Prompt => {
            let (text, is_error) = vim_status?;
            if is_error {
                let _ = write!(ansi, "\x1b[1;31m{}\x1b[0m", text);
            } else {
                let _ = write!(ansi, "\x1b[33m{}\x1b[0m", text);
            }
        }
    }
    let mut tmp = tty::TtySessionServer::new();
    tmp.push_log_str(&ansi);
    let line = tmp.iter_window_styled_lines(1).next().cloned()?;
    Some((line, cursor_col))
}

/// Zeichnet den gesamten Innenbereich des Fensters für Session `dir` aus dem `SessionManager`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn draw_console_viewport(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    atlas: &graphics::atlas::GlyphAtlas,
    light: &LightingRig,
    scale: f32,
) {
    let cell_w = atlas.cell_w();
    let cell_h = atlas.cell_h();
    let fullscreen = rt.sessions.is_fullscreen();
    let (body_x, console_y0, band_w, band_h, max_cols, visible_rows) = compute_console_geometry(
        rt.hud.panel_w,
        rt.hud.panel_h,
        scale,
        fullscreen,
        cell_w,
        cell_h,
    );
    let reserve_cmd_row = !matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Prompt)
        || rt.sessions.vim_status().is_some();
    let scroll_cap = visible_rows.saturating_sub(if reserve_cmd_row { 2 } else { 1 });

    let (tty_gen, ldisc_rev, prompt_row, cwd_copy, input_copy, cur_char_idx, scroll_off) = {
        let Some(sess) = rt.sessions.get(dir) else {
            return;
        };
        let tty_srv = &sess.server;
        let rows = tty_srv.collect_visual_rows(scroll_cap, max_cols);
        let spr: &mut [u32] = &mut rt.hud.sprite_overlay_buf;
        for (row_idx, (line, start_char)) in rows.iter().enumerate() {
            let y = console_y0 + row_idx * cell_h;
            atlas.draw_tty_line_slice(
                spr,
                rt.hud.panel_stride_px,
                rt.hud.panel_w,
                rt.hud.panel_h,
                line,
                *start_char,
                max_cols,
                body_x,
                y,
                light,
                scale,
            );
        }
        if tty_srv.scroll_offset() > 0 {
            let mut badge_s = alloc::string::String::with_capacity(28);
            let _ = write!(
                badge_s,
                "\x1b[1;33;40m[-{}L]\x1b[0m",
                tty_srv.scroll_offset()
            );
            let mut tmp = tty::TtySessionServer::new();
            tmp.push_log_str(&badge_s);
            let badge_line = tmp.iter_window_styled_lines(1).next().cloned();
            if let Some(badge_line) = badge_line {
                let blen = badge_line.char_count();
                let bx = body_x + max_cols.saturating_sub(blen) * cell_w;
                atlas.draw_tty_line_slice(
                    spr,
                    rt.hud.panel_stride_px,
                    rt.hud.panel_w,
                    rt.hud.panel_h,
                    &badge_line,
                    0,
                    blen,
                    bx,
                    console_y0,
                    light,
                    scale,
                );
            }
        }
        let pr = if tty_srv.scroll_offset() > 0 {
            scroll_cap
        } else {
            rows.len().min(scroll_cap)
        };
        (
            tty_srv.generation,
            tty_srv.ldisc.revision(),
            pr,
            alloc::string::String::from(sess.cwd.as_str()),
            alloc::string::String::from(tty_srv.ldisc.current_line_str()),
            tty_srv.ldisc.cursor_char_index(),
            tty_srv.scroll_offset(),
        )
    };
    let _ = scroll_off;

    let prompt_y = console_y0 + prompt_row * cell_h;
    let (prompt_line, prefix_len, cursor_col) = build_prompt_tty_line(
        boot_info.target,
        &cwd_copy,
        &input_copy,
        cur_char_idx,
        max_cols,
    );
    atlas.draw_tty_line_slice(
        &mut rt.hud.sprite_overlay_buf,
        rt.hud.panel_stride_px,
        rt.hud.panel_w,
        rt.hud.panel_h,
        &prompt_line,
        0,
        max_cols,
        body_x,
        prompt_y,
        light,
        scale,
    );

    let mut cur_xy = (body_x + cursor_col * cell_w, prompt_y);
    if reserve_cmd_row {
        let cmd_y = console_y0 + visible_rows.saturating_sub(1) * cell_h;
        if let Some((vim_line, vim_cur_col)) =
            build_vim_row_line(&rt.sessions.vim_mode, rt.sessions.vim_status(), max_cols)
        {
            atlas.draw_tty_line_slice(
                &mut rt.hud.sprite_overlay_buf,
                rt.hud.panel_stride_px,
                rt.hud.panel_w,
                rt.hud.panel_h,
                &vim_line,
                0,
                max_cols,
                body_x,
                cmd_y,
                light,
                scale,
            );
            if let Some(col) = vim_cur_col {
                cur_xy = (body_x + col * cell_w, cmd_y);
            }
        }
    }

    let _ = band_w;
    rt.hud.console_band_y = console_y0;
    rt.hud.console_band_h = band_h;
    rt.hud.console_cols = max_cols;
    rt.hud.console_visible_rows = visible_rows;
    rt.hud.prompt_row_xy = (body_x, prompt_y);
    rt.hud.prompt_prefix_len = prefix_len;
    rt.hud.cursor_panel_xy = cur_xy;
    rt.hud.last_drawn_dir = Some(dir);
    rt.hud.last_drawn_fullscreen = fullscreen;
    rt.hud.last_drawn_tty_gen = tty_gen;
    rt.hud.last_drawn_ldisc_rev = ldisc_rev;
    rt.hud.last_drawn_vim_rev = rt.sessions.vim_rev();
    rt.hud.rendered_dir = dir;
}

/// Gibt bei fehlgeschlagenen USB-Ports eine ungekürzte First-Error-Diagnosezeile aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[cold]
#[inline(never)]
fn push_usb_fail_diag_if_any(rt: &KernelRuntimeState, tty_srv: &mut tty::TtySessionServer) {
    let any_fail = rt
        .usb
        .controllers
        .iter()
        .any(|hc| hc.inventory.failed_ports > 0);
    if !any_fail && rt.usb.bind_fail_count == 0 {
        return;
    }
    for (ci, hc) in rt.usb.controllers.iter().enumerate() {
        if hc.inventory.failed_ports == 0 {
            continue;
        }
        let mut line = StackBuf::<160>::new();
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425"
        ))]
        if let crate::drivers::usb::ActiveUsbController::Ehci(ref ehci) = hc.controller {
            let d = ehci.debug_diag(1);
            let _ = writeln!(
                line,
                "[USB-ERR] HC{} EHCI {:02X}:{:02X}.{} {}:{}({:?}) ac64={} leg={:08X} rs0={:04X} ests={:04X} tok={:08X} cmd={:05X} ps1={:04X} fr={:04X} pcmd={:04X}",
                ci,
                hc.bdf.bus,
                hc.bdf.dev,
                hc.bdf.func,
                hc.inventory.last_fail_step,
                if d.first_err_step.is_empty() { "-" } else { d.first_err_step },
                hc.inventory.last_fail_err,
                d.hccparams & 1,
                d.legsup_after,
                d.sts_after_rs & 0xFFFF,
                d.first_err_sts & 0xFFFF,
                d.first_err_tok,
                d.usbcmd & 0xF_FFFF,
                d.portsc & 0xFFFF,
                d.frindex & 0xFFFF,
                d.pci_cmd
            );
            serial_write_str(line.as_str());
            tty_srv.push_log_str(line.as_str());
            continue;
        }
        let _ = writeln!(
            line,
            "[USB-ERR] HC{} {} {:02X}:{:02X}.{} failed_ports={} first={}:{:?}",
            ci,
            hc.kind.as_str(),
            hc.bdf.bus,
            hc.bdf.dev,
            hc.bdf.func,
            hc.inventory.failed_ports,
            hc.inventory.last_fail_step,
            hc.inventory.last_fail_err
        );
        serial_write_str(line.as_str());
        tty_srv.push_log_str(line.as_str());
    }
}

/// Kopiert den fertig gerenderten Footer-Streifen in `sprite_overlay_buf`, damit
/// Slide-In- und Slide-Out-Transitionen den Windrose-Footer sauber mitführen.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn stamp_footer_into_sprite(
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    atlas: &graphics::atlas::GlyphAtlas,
    light: &LightingRig,
    scale: f32,
    hda_playing: bool,
) {
    let irq_ms = arch::irq::timer_ticks_ms();
    let uptime_ms = if irq_ms > 0 {
        rt.boot_irq_offset_ms.saturating_add(irq_ms)
    } else {
        rt.fallback_ms
    };
    let tel = build_footer_telemetry(rt, dir, uptime_ms, hda_playing);
    let max_w = rt.hud.panel_w.min(2560);
    let (x_pad, band_y_rel, band_w, band_h) = graphics::footer::render_footer_to_buf(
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
    if band_w == 0 || band_h == 0 {
        return;
    }
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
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

/// Gibt die 4 Unicode-Box-Diagnosekarten, `[SYS]`, `[MEMMAP]` und ggf. USB-Fehler
/// einmalig beim ersten Boot in Session `N` aus (eigener Stack-Frame für `<= 2.048 B`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn emit_boot_cards_once(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    scale: f32,
    fullscreen: bool,
    atlas: &graphics::atlas::GlyphAtlas,
) {
    rt.hud.boot_boxes_emitted = true;
    let memmap = unsafe { graphics::diag::MemoryMapSummary::from_boot_info(boot_info) };
    rt.last_memmap = memmap;
    let mm_kpi = mm::kpi_snapshot();
    rt.hud.usable_ram_mib = mm::buddy::BuddyStats::pages_to_mib(mm_kpi.buddy.free_pages());
    let (_bx, _y0, _bw, _bh, max_cols, _vr) = compute_console_geometry(
        rt.hud.panel_w,
        rt.hud.panel_h,
        scale,
        fullscreen,
        atlas.cell_w(),
        atlas.cell_h(),
    );
    let mut sys_card_buf = tty::TtySessionServer::new();
    graphics::diag::emit_boot_tty_cards(
        &mut sys_card_buf,
        max_cols,
        boot_info,
        &rt.hud.gpu_info,
        &mm_kpi,
        &rt.pci_devs,
        rt.pci_used_ecam,
        &rt.usb,
        &rt.storage,
    );
    emit_sys_status_tty_line(boot_info, rt, &mut sys_card_buf);
    let mut mm_msg = StackBuf::<160>::new();
    let _ = writeln!(
        mm_msg,
        "\x1b[1;36m[MEMMAP]\x1b[0m total={} MiB usable={} MiB descriptors={} | buddy_free={} MiB",
        graphics::diag::MemoryMapSummary::pages_to_mib(memmap.total_pages),
        graphics::diag::MemoryMapSummary::pages_to_mib(memmap.usable_pages),
        memmap.descriptors,
        rt.hud.usable_ram_mib
    );
    serial_write_str(mm_msg.as_str());
    sys_card_buf.push_log_str(mm_msg.as_str());
    push_usb_fail_diag_if_any(rt, &mut sys_card_buf);

    if let Some(north) = rt.sessions.get_mut(tty::CompassDir::North) {
        north.server.append_from(&mut sys_card_buf);
    }
}

/// Rendert das komplette „Forge Glass“-Panel für Session `dir` in den einzigen `sprite_overlay_buf`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn render_panel_for_dir(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    backbuffer: &[u32],
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &KernelHalPlatform,
) {
    let fb = &boot_info.framebuffer;
    let fb_h = fb.height as usize;
    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let fullscreen = rt.sessions.is_fullscreen();
    apply_panel_geometry(boot_info, rt);

    let mut pump_now = || {
        if let Some((ref mut ao, sp)) = audio_ctx {
            let song = unsafe { &mut **sp };
            ao.pump(song, plat);
        }
    };

    pump_now();
    render_smoked_paper_glass(
        &mut rt.hud.sprite_overlay_buf,
        rt.hud.panel_stride_px,
        rt.hud.panel_w,
        rt.hud.panel_h,
        rt.hud.panel_corner_r,
        backbuffer,
        fb,
        rt.hud.panel_x,
        rt.hud.panel_y_target,
    );
    pump_now();
    if !fullscreen {
        render_rusty_forge_frame_opts(
            &mut rt.hud.sprite_overlay_buf,
            rt.hud.panel_stride_px,
            rt.hud.panel_w,
            rt.hud.panel_h,
            rt.hud.panel_corner_r,
            rt.hud.bezel_px as f32,
            true,
            scale,
            &light,
        );
        pump_now();
    }

    let atlas = ensure_active_atlas_baked(fullscreen, scale, &mut pump_now);
    pump_now();

    if dir == tty::CompassDir::North && !rt.hud.boot_boxes_emitted {
        emit_boot_cards_once(boot_info, rt, scale, fullscreen, atlas);
    }

    if !fullscreen {
        let crab_w = rt.anim_state.logo_sprite_w as usize;
        let crab_h = rt.anim_state.logo_sprite_h as usize;
        let crab_slice: &[u32] = if rt.anim_state.logo_crab_addr != 0 && crab_w > 0 && crab_h > 0 {
            unsafe {
                core::slice::from_raw_parts(
                    rt.anim_state.logo_crab_addr as *const u32,
                    crab_w * crab_h,
                )
            }
        } else {
            &[]
        };
        let mut canvas = graphics::HudCanvas {
            spr: &mut rt.hud.sprite_overlay_buf,
            stride: rt.hud.panel_stride_px,
            width: rt.hud.panel_w,
            height: rt.hud.panel_h,
            light: &light,
            scale,
        };
        graphics::header::render_hud_header(
            &mut canvas,
            crab_slice,
            crab_w,
            crab_h,
            boot_info.target,
            rt.hud.panel_corner_r,
            rt.tsc_hz / 1_000_000,
        );
        pump_now();
    }

    draw_console_viewport(boot_info, rt, dir, atlas, &light, scale);
    stamp_footer_into_sprite(rt, dir, atlas, &light, scale, audio_ctx.is_some());

    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for &px in rt.hud.sprite_overlay_buf.iter().step_by(8) {
        h ^= px as u64;
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    rt.hud.sprite_hash_at_lock = h;
    rt.hud.last_breath_step = None;
    rt.hud.last_footer_ms = 0;
}

/// Rendert das Panel einmalig beim Boot oder In-Place-Refresh.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn render_panel_once(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &KernelHalPlatform,
    now_tsc: u64,
) {
    let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
    let fb = &boot_info.framebuffer;
    let Some(dir) = rt.sessions.active_dir() else {
        return;
    };
    render_panel_for_dir(boot_info, rt, dir, backbuffer, audio_ctx, plat);

    let hud = &mut rt.hud;
    if hud.refresh_in_place {
        hud.refresh_in_place = false;
        hud.slide_phase = SlidePhase::Idle;
        hud.soft_pipe.state.sprite.enabled = true;
        hud.soft_pipe.state.sprite.pos_x = hud.panel_x as i32;
        hud.soft_pipe.state.sprite.pos_y = hud.panel_y_target as i32;
        hud.soft_pipe.state.sprite.width = hud.panel_w;
        hud.soft_pipe.state.sprite.height = hud.panel_h;
        hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
        let prev = hud.prev_panel_rect;
        hud.prev_panel_rect = unsafe {
            hud.soft_pipe.blit_sprite_rect_2d_ram(
                fb,
                backbuffer,
                &hud.sprite_overlay_buf,
                row_scratch,
                prev,
            )
        };
    } else {
        let scale = if fb.height >= 1200 { 2.0f32 } else { 1.0f32 };
        let (edx, edy) = dir.vector();
        hud.slide_phase = SlidePhase::Enter {
            target: dir,
            enter_dx: edx,
            enter_dy: edy,
            spring: NormalizedSlideSpring::new(scale),
        };
        hud.last_slide_tsc = now_tsc;
        hud.logged_slide_locked = false;
        let _ = core::ptr::addr_of!(CURSOR_PLANE_BUF);
        let light = select_lighting_rig(rt.rtc_now, rt.solar_state, hud.light_override);
        let mut s_msg = StackBuf::<160>::new();
        let _ = writeln!(
            s_msg,
            "[SLIDE] start dir={} panel={}x{} fs={} target=({},{}) | [LIGHT] {:02}:{:02} mode={}",
            dir.label(),
            hud.panel_w,
            hud.panel_h,
            rt.sessions.is_fullscreen(),
            hud.panel_x,
            hud.panel_y_target,
            rt.rtc_now.hour,
            rt.rtc_now.minute,
            light.mode_label()
        );
        serial_write_str(s_msg.as_str());
    }
}

/// Schreibt nach dem ersten Einrasten einmalig `BootConfig` ins NVRAM.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn commit_nvram_and_log(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    now_tsc: u64,
    fade_elapsed_ms: u64,
) {
    rt.boot_duration_raw_ms = rt
        .anim_state
        .elapsed_ms(now_tsc)
        .unwrap_or(rt.handoff_elapsed_ms.saturating_add(fade_elapsed_ms));
    rt.boot_duration_5ms = round_up_5ms(rt.boot_duration_raw_ms);
    rt.nvram_commit_msg.clear();
    match rt
        .nvram_store
        .commit_boot_duration_once(rt.boot_duration_raw_ms)
    {
        BootTimeCommitOutcome::Written {
            old_q,
            new_q,
            new_byte,
        } => {
            let _ = write!(
                rt.nvram_commit_msg,
                "written BootConfig=0x{:02X} (old_q={} -> q={})",
                new_byte, old_q, new_q
            );
        }
        BootTimeCommitOutcome::SkippedWithinThreshold { old_q, new_q } => {
            let _ = write!(
                rt.nvram_commit_msg,
                "skip (<2 steps: old_q={} new_q={})",
                old_q, new_q
            );
        }
        BootTimeCommitOutcome::AlreadyCommitted => {
            let _ = write!(rt.nvram_commit_msg, "already committed");
        }
        BootTimeCommitOutcome::WriteFailed(err) => {
            let _ = write!(rt.nvram_commit_msg, "write err: {:?}", err);
        }
    }
    let mut nv_msg = StackBuf::<160>::new();
    let _ = writeln!(
        nv_msg,
        "[NVRAM] boot={}ms (ui={}ms) -> {}",
        rt.boot_duration_raw_ms,
        rt.boot_duration_5ms,
        rt.nvram_commit_msg.as_str()
    );
    serial_write_str(nv_msg.as_str());

    let mut nvram_tty = alloc::string::String::with_capacity(144);
    let bc = boot_info.nvram.boot_config;
    let vol = boot_info.nvram.chime_volume;
    let _ = write!(
        nvram_tty,
        "\x1b[1;35m[NVRAM]\x1b[0m {} Vol {}{} | est ",
        get_chime(bc).label(),
        chime_volume(vol),
        if chime_muted(vol) { " (mute)" } else { "/127" },
    );
    if let Some(est_ms) = decode_boot_time_ms(bc) {
        let _ = write!(nvram_tty, "{}ms", est_ms);
    } else {
        let _ = write!(nvram_tty, "unknown");
    }
    let _ = writeln!(
        nvram_tty,
        " -> boot {}ms (q={})",
        rt.boot_duration_5ms,
        boot_time_code(rt.nvram_store.handoff().boot_config)
    );
    if let Some(north) = rt.sessions.get_mut(tty::CompassDir::North) {
        north.server.push_log_str(nvram_tty.as_str());
    }
}

/// Berechnet die minimale Verschiebedistanz in X/Y, damit das Panel vollständig aus dem Viewport gleitet.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline]
fn slide_travel_px(dir_step: i8, panel_pos: usize, panel_size: usize, fb_size: usize) -> f32 {
    if dir_step > 0 {
        fb_size.saturating_sub(panel_pos).saturating_add(12) as f32
    } else if dir_step < 0 {
        panel_pos.saturating_add(panel_size).saturating_add(12) as f32
    } else {
        0.0
    }
}

/// Beendet eine ggf. noch laufende `CloseSession`-Aktion sofort, damit kein Heap-Slot leakt.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
fn finalize_pending_close(rt: &mut KernelRuntimeState) {
    match rt.hud.slide_phase {
        SlidePhase::Exit {
            after: ExitAfter::CloseSession(closed),
            ..
        }
        | SlidePhase::Crossfade {
            mode:
                CrossfadeMode::Switch {
                    close_after: Some(closed),
                }
                | CrossfadeMode::FadeOut(ExitAfter::CloseSession(closed)),
            ..
        } => {
            let _ = rt.sessions.close_session(closed);
            rt.hud.slide_phase = SlidePhase::Idle;
        }
        SlidePhase::Switch {
            close_after: Some(closed),
            ..
        } => {
            let _ = rt.sessions.close_session(closed);
            rt.hud.slide_phase = SlidePhase::Idle;
        }
        _ => {}
    }
}

/// Startet einen nahtlos gekoppelten magnetischen Slide-Wechsel (oder ein lückenloses
/// Crossfade im Fullscreen-Modus).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn start_coupled_switch(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &KernelHalPlatform,
    now_tsc: u64,
    to: tty::CompassDir,
    enter_dir: (i8, i8),
    close_after: Option<tty::CompassDir>,
) {
    let fb = &boot_info.framebuffer;
    let scale = if fb.height >= 1200 { 2.0f32 } else { 1.0f32 };
    let need_len = rt.hud.sprite_overlay_buf.len();
    if rt.hud.sprite_prev_buf.len() != need_len {
        rt.hud.sprite_prev_buf = alloc::vec![0u32; need_len];
    }
    if let Some(cur_dir) = rt.sessions.active_dir() {
        let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
        let atlas = active_atlas(rt.sessions.is_fullscreen());
        stamp_footer_into_sprite(rt, cur_dir, atlas, &light, scale, audio_ctx.is_some());
    }
    let from_geom_base = (
        rt.hud.panel_x as i32,
        rt.hud.panel_y_target as i32,
        rt.hud.panel_w,
        rt.hud.panel_h,
        rt.hud.panel_stride_px,
    );
    let prev_from_rect = rt.hud.prev_panel_rect;
    core::mem::swap(&mut rt.hud.sprite_overlay_buf, &mut rt.hud.sprite_prev_buf);

    let inherit = alloc::string::String::from(rt.sessions.active_cwd());
    let (sess, _created) = rt.sessions.ensure_session(to, &inherit);
    let valid_cwd = rt.vfs.ensure_valid_cwd(&sess.cwd);
    sess.cwd = valid_cwd.clone();
    rt.vfs.set_cwd(valid_cwd);
    rt.sessions.set_active_raw(Some(to));
    rt.sessions.vim_mode = tty::WindowCmdMode::Prompt;
    rt.sessions.clear_vim_status();
    render_panel_for_dir(boot_info, rt, to, backbuffer, audio_ctx, plat);

    if rt.sessions.is_fullscreen() {
        rt.hud.slide_phase = SlidePhase::Crossfade {
            target: to,
            elapsed_s: 0.0,
            duration_s: 0.24,
            mode: CrossfadeMode::Switch { close_after },
        };
    } else {
        rt.hud.slide_phase = SlidePhase::Switch {
            target: to,
            enter_dx: enter_dir.0,
            enter_dy: enter_dir.1,
            spring: NormalizedSlideSpring::new(scale),
            from_geom_base,
            prev_from_rect,
            prev_to_rect: (0, 0, 0, 0),
            close_after,
        };
    }
    rt.hud.panel_rendered_once = true;
    rt.hud.last_slide_tsc = now_tsc;
    rt.hud.logged_slide_locked = false;
}

/// Löst einen Richtungswechsel, Toggle-Hide oder Show per gekoppelter Magnet-Transition aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn trigger_compass_dir(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &KernelHalPlatform,
    now_tsc: u64,
    target: tty::CompassDir,
) {
    let fb = &boot_info.framebuffer;
    let bb_ptr = rt.anim_state.backbuffer_addr as *const u32;
    if bb_ptr.is_null() || fb.base == 0 {
        return;
    }
    let backbuffer =
        unsafe { core::slice::from_raw_parts(bb_ptr, fb.width as usize * fb.height as usize) };
    let scale = if fb.height >= 1200 { 2.0f32 } else { 1.0f32 };

    rt.sessions.sync_cwd_from_vfs(rt.vfs.cwd());
    finalize_pending_close(rt);

    match rt.sessions.resolve_compass_intent(target) {
        tty::CompassIntent::Hide(cur) => {
            let (dx, dy) = cur.vector();
            if rt.sessions.is_fullscreen() {
                rt.hud.slide_phase = SlidePhase::Crossfade {
                    target: cur,
                    elapsed_s: 0.0,
                    duration_s: 0.22,
                    mode: CrossfadeMode::FadeOut(ExitAfter::Hide),
                };
            } else {
                rt.hud.slide_phase = SlidePhase::Exit {
                    exit_dx: dx,
                    exit_dy: dy,
                    elapsed_s: 0.0,
                    after: ExitAfter::Hide,
                };
            }
            rt.hud.last_slide_tsc = now_tsc;
            let mut msg = StackBuf::<96>::new();
            let _ = writeln!(
                msg,
                "\n[TTY-SLIDE] hide {} fs={} dir=({},{})\n",
                cur.label(),
                rt.sessions.is_fullscreen(),
                dx,
                dy
            );
            serial_write_str(msg.as_str());
        }
        tty::CompassIntent::Show(to) => {
            let inherit = alloc::string::String::from(rt.sessions.active_cwd());
            let (sess, _created) = rt.sessions.ensure_session(to, &inherit);
            let valid_cwd = rt.vfs.ensure_valid_cwd(&sess.cwd);
            sess.cwd = valid_cwd.clone();
            rt.vfs.set_cwd(valid_cwd);
            rt.sessions.set_active_raw(Some(to));
            rt.sessions.vim_mode = tty::WindowCmdMode::Prompt;
            rt.sessions.clear_vim_status();
            render_panel_for_dir(boot_info, rt, to, backbuffer, audio_ctx, plat);
            let (dx, dy) = to.vector();
            if rt.sessions.is_fullscreen() {
                rt.hud.slide_phase = SlidePhase::Crossfade {
                    target: to,
                    elapsed_s: 0.0,
                    duration_s: 0.22,
                    mode: CrossfadeMode::FadeIn,
                };
            } else {
                rt.hud.slide_phase = SlidePhase::Enter {
                    target: to,
                    enter_dx: dx,
                    enter_dy: dy,
                    spring: NormalizedSlideSpring::new(scale),
                };
            }
            rt.hud.panel_rendered_once = true;
            rt.hud.last_slide_tsc = now_tsc;
            rt.hud.logged_slide_locked = false;
            let mut msg = StackBuf::<96>::new();
            let _ = writeln!(
                msg,
                "\n[TTY-SLIDE] show {} fs={} from=({},{})\n",
                to.label(),
                rt.sessions.is_fullscreen(),
                dx,
                dy
            );
            serial_write_str(msg.as_str());
        }
        tty::CompassIntent::Switch { from, to } => {
            let (dx, dy) = to.vector();
            start_coupled_switch(
                boot_info,
                rt,
                backbuffer,
                audio_ctx,
                plat,
                now_tsc,
                to,
                (dx, dy),
                None,
            );
            let mut msg = StackBuf::<112>::new();
            let _ = writeln!(
                msg,
                "\n[TTY-SLIDE] switch {} -> {} coupled enter=({},{})\n",
                from.label(),
                to.label(),
                dx,
                dy
            );
            serial_write_str(msg.as_str());
        }
    }
}

/// Blendet die aktive Session aus, ohne sie zu beenden (`:hide` / `:close`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn trigger_hide_active(rt: &mut KernelRuntimeState, now_tsc: u64) {
    if let Some(cur) = rt.sessions.active_dir() {
        rt.sessions.sync_cwd_from_vfs(rt.vfs.cwd());
        let (dx, dy) = cur.vector();
        if rt.sessions.is_fullscreen() {
            rt.hud.slide_phase = SlidePhase::Crossfade {
                target: cur,
                elapsed_s: 0.0,
                duration_s: 0.22,
                mode: CrossfadeMode::FadeOut(ExitAfter::Hide),
            };
        } else {
            rt.hud.slide_phase = SlidePhase::Exit {
                exit_dx: dx,
                exit_dy: dy,
                elapsed_s: 0.0,
                after: ExitAfter::Hide,
            };
        }
        rt.hud.last_slide_tsc = now_tsc;
        let mut msg = StackBuf::<96>::new();
        let _ = writeln!(
            msg,
            "\n[TTY-SLIDE] hide {} dir=({},{})\n",
            cur.label(),
            dx,
            dy
        );
        serial_write_str(msg.as_str());
    }
}

/// Schließt die aktive Session endgültig (bringt die vorherige offene Session nahtlos
/// in den Vordergrund oder zeigt den leeren Desktop, falls keine Session übrig ist).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn trigger_close_active(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &KernelHalPlatform,
    now_tsc: u64,
) {
    finalize_pending_close(rt);
    let Some(cur) = rt.sessions.active_dir() else {
        return;
    };
    let (dx, dy) = cur.vector();
    if let Some(prev) = rt.sessions.previous_session(cur) {
        let fb = &boot_info.framebuffer;
        let bb_ptr = rt.anim_state.backbuffer_addr as *const u32;
        if !bb_ptr.is_null() && fb.base != 0 {
            let backbuffer = unsafe {
                core::slice::from_raw_parts(bb_ptr, fb.width as usize * fb.height as usize)
            };
            start_coupled_switch(
                boot_info,
                rt,
                backbuffer,
                audio_ctx,
                plat,
                now_tsc,
                prev,
                (-dx, -dy),
                Some(cur),
            );
            let mut msg = StackBuf::<112>::new();
            let _ = writeln!(
                msg,
                "\n[TTY-SLIDE] close {} -> focus {} dir=({},{})\n",
                cur.label(),
                prev.label(),
                dx,
                dy
            );
            serial_write_str(msg.as_str());
            return;
        }
    }
    if rt.sessions.is_fullscreen() {
        rt.hud.slide_phase = SlidePhase::Crossfade {
            target: cur,
            elapsed_s: 0.0,
            duration_s: 0.22,
            mode: CrossfadeMode::FadeOut(ExitAfter::CloseSession(cur)),
        };
    } else {
        rt.hud.slide_phase = SlidePhase::Exit {
            exit_dx: dx,
            exit_dy: dy,
            elapsed_s: 0.0,
            after: ExitAfter::CloseSession(cur),
        };
    }
    rt.hud.last_slide_tsc = now_tsc;
    let mut msg = StackBuf::<96>::new();
    let _ = writeln!(
        msg,
        "\n[TTY-SLIDE] close {} dir=({},{})\n",
        cur.label(),
        dx,
        dy
    );
    serial_write_str(msg.as_str());
}

/// Schaltet Fullscreen (`Cmd+A` / `:fullscreen`) mit lazy `-2 pt`-Atlas um.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn toggle_fullscreen_mode(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    row_scratch: &mut [u32],
) {
    let fs = rt.sessions.toggle_fullscreen();
    if rt.sessions.active_dir().is_some() {
        clear_prev_panel_on_fb(boot_info, rt, row_scratch);
        apply_panel_geometry(boot_info, rt);
        rt.hud.refresh_in_place = true;
        rt.hud.panel_rendered_once = false;
        rt.hud.last_footer_ms = 0;
        rt.hud.last_breath_step = None;
    } else {
        apply_panel_geometry(boot_info, rt);
    }
    let mut msg = StackBuf::<96>::new();
    let _ = writeln!(
        msg,
        "\n[FS] fullscreen={} panel={}x{}\n",
        fs, rt.hud.panel_w, rt.hud.panel_h
    );
    serial_write_str(msg.as_str());
}

/// Zeichnet den kurzen Kupfer-Induktionsschimmer (`lock_pulse`) nach dem magnetischen Einrasten
/// entlang der 4 äußeren Panel-Kanten ohne VRAM-Reads und ohne `sprite_overlay_buf` zu verändern.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn render_lock_pulse_rim(
    boot_info: &BootInfo,
    rt: &KernelRuntimeState,
    row_scratch: &mut [u32],
    pulse: f32,
) {
    let fb = &boot_info.framebuffer;
    let fb_ptr = fb.base as *mut u32;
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
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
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

/// Führt einen Schritt der gekoppelten magnetischen 2D-Transition aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn step_slide_transition(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    row_scratch: &mut [u32],
    timing: (u64, u64),
) {
    let (now_tsc, fade_elapsed_ms) = timing;
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let tsc_hz = rt.tsc_hz;

    let dt_s = if tsc_hz > 0 && rt.hud.last_slide_tsc != 0 {
        let ticks = now_tsc.wrapping_sub(rt.hud.last_slide_tsc);
        ((ticks as f64 / tsc_hz as f64) as f32).clamp(0.0, 0.05)
    } else {
        0.016
    };
    rt.hud.last_slide_tsc = now_tsc;

    let mut phase = rt.hud.slide_phase;
    match phase {
        SlidePhase::Idle => {}
        SlidePhase::LockPulse { ref mut spring } => {
            let _ = spring.step_dt(dt_s);
            let pulse = spring.lock_pulse();
            render_lock_pulse_rim(boot_info, rt, row_scratch, pulse);
            if pulse <= 0.001 {
                rt.hud.slide_phase = SlidePhase::Idle;
            } else {
                rt.hud.slide_phase = phase;
            }
        }
        SlidePhase::Crossfade {
            target,
            ref mut elapsed_s,
            duration_s,
            mode,
        } => {
            *elapsed_s += dt_s;
            let t = (*elapsed_s / duration_s.max(0.01)).clamp(0.0, 1.0);
            let smooth = t * t * (3.0 - 2.0 * t);
            let alpha_q8 = (smooth * 256.0 + 0.5) as u32;
            let pw = rt.hud.panel_w.min(fb_w);
            let ph = rt.hud.panel_h.min(fb_h);
            match mode {
                CrossfadeMode::Switch { close_after } => unsafe {
                    rt.hud.soft_pipe.blit_crossfade_2d_ram(
                        fb,
                        &rt.hud.sprite_prev_buf,
                        rt.hud.panel_stride_px,
                        false,
                        &rt.hud.sprite_overlay_buf,
                        rt.hud.panel_stride_px,
                        false,
                        pw,
                        ph,
                        alpha_q8,
                        row_scratch,
                    );
                    if t >= 1.0 {
                        if let Some(closed) = close_after {
                            let _ = rt.sessions.close_session(closed);
                        }
                        rt.hud.soft_pipe.state.sprite.enabled = true;
                        rt.hud.soft_pipe.state.sprite.pos_x = 0;
                        rt.hud.soft_pipe.state.sprite.pos_y = 0;
                        rt.hud.soft_pipe.state.sprite.width = pw;
                        rt.hud.soft_pipe.state.sprite.height = ph;
                        rt.hud.prev_panel_rect = (0, 0, pw as i32, ph as i32);
                        rt.hud.slide_phase = SlidePhase::Idle;
                        rt.hud.last_breath_step = None;
                        rt.hud.last_footer_ms = 0;
                        let mut msg = StackBuf::<112>::new();
                        let _ = writeln!(
                            msg,
                            "[CROSSFADE] locked dir={} open={}",
                            target.label(),
                            rt.sessions.open_count()
                        );
                        serial_write_str(msg.as_str());
                        serial_write_str("[SHELL] Ready on COM1 (type 'help')\nferrum> ");
                    } else {
                        rt.hud.slide_phase = phase;
                    }
                },
                CrossfadeMode::FadeIn => unsafe {
                    rt.hud.soft_pipe.blit_crossfade_2d_ram(
                        fb,
                        backbuffer,
                        fb_w,
                        true,
                        &rt.hud.sprite_overlay_buf,
                        rt.hud.panel_stride_px,
                        false,
                        pw,
                        ph,
                        alpha_q8,
                        row_scratch,
                    );
                    if t >= 1.0 {
                        rt.hud.prev_panel_rect = (0, 0, pw as i32, ph as i32);
                        rt.hud.slide_phase = SlidePhase::Idle;
                        rt.hud.last_breath_step = None;
                        rt.hud.last_footer_ms = 0;
                    } else {
                        rt.hud.slide_phase = phase;
                    }
                },
                CrossfadeMode::FadeOut(after) => unsafe {
                    rt.hud.soft_pipe.blit_crossfade_2d_ram(
                        fb,
                        &rt.hud.sprite_overlay_buf,
                        rt.hud.panel_stride_px,
                        false,
                        backbuffer,
                        fb_w,
                        true,
                        pw,
                        ph,
                        alpha_q8,
                        row_scratch,
                    );
                    if t >= 1.0 {
                        rt.hud.prev_panel_rect = (0, 0, 0, 0);
                        match after {
                            ExitAfter::Hide => {
                                rt.sessions.set_active_raw(None);
                                serial_write_str("[CROSSFADE] hidden (live background active)\n");
                            }
                            ExitAfter::CloseSession(closed) => {
                                let _ = rt.sessions.close_session(closed);
                                let mut msg = StackBuf::<96>::new();
                                let _ = writeln!(
                                    msg,
                                    "[CROSSFADE] closed {} open={}\n",
                                    closed.label(),
                                    rt.sessions.open_count()
                                );
                                serial_write_str(msg.as_str());
                            }
                        }
                        rt.hud.slide_phase = SlidePhase::Idle;
                    } else {
                        rt.hud.slide_phase = phase;
                    }
                },
            }
        }
        SlidePhase::Exit {
            exit_dx,
            exit_dy,
            ref mut elapsed_s,
            after,
        } => {
            *elapsed_s += dt_s;
            let p = exit_ramp_progress(*elapsed_s);
            let tx = slide_travel_px(exit_dx, rt.hud.panel_x, rt.hud.panel_w, fb_w);
            let ty = slide_travel_px(exit_dy, rt.hud.panel_y_target, rt.hud.panel_h, fb_h);
            let px = rt.hud.panel_x as i32 + (exit_dx as f32 * tx * p) as i32;
            let py = rt.hud.panel_y_target as i32 + (exit_dy as f32 * ty * p) as i32;
            if p >= 1.0 {
                rt.hud.soft_pipe.state.sprite.enabled = false;
                let prev = rt.hud.prev_panel_rect;
                rt.hud.prev_panel_rect = unsafe {
                    rt.hud.soft_pipe.blit_sprite_rect_2d_ram(
                        fb,
                        backbuffer,
                        &rt.hud.sprite_overlay_buf,
                        row_scratch,
                        prev,
                    )
                };
                match after {
                    ExitAfter::Hide => {
                        rt.sessions.set_active_raw(None);
                        rt.hud.slide_phase = SlidePhase::Idle;
                        serial_write_str("[TTY-SLIDE] hidden (live background active)\n");
                    }
                    ExitAfter::CloseSession(closed) => {
                        let _ = rt.sessions.close_session(closed);
                        rt.hud.slide_phase = SlidePhase::Idle;
                        let mut msg = StackBuf::<96>::new();
                        let _ = writeln!(
                            msg,
                            "[TTY-SLIDE] closed {} open={}\n",
                            closed.label(),
                            rt.sessions.open_count()
                        );
                        serial_write_str(msg.as_str());
                    }
                }
            } else {
                rt.hud.soft_pipe.state.sprite.enabled = true;
                rt.hud.soft_pipe.state.sprite.pos_x = px;
                rt.hud.soft_pipe.state.sprite.pos_y = py;
                rt.hud.soft_pipe.state.sprite.width = rt.hud.panel_w;
                rt.hud.soft_pipe.state.sprite.height = rt.hud.panel_h;
                rt.hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
                let prev = rt.hud.prev_panel_rect;
                rt.hud.prev_panel_rect = unsafe {
                    rt.hud.soft_pipe.blit_sprite_rect_2d_ram(
                        fb,
                        backbuffer,
                        &rt.hud.sprite_overlay_buf,
                        row_scratch,
                        prev,
                    )
                };
                rt.hud.slide_phase = phase;
            }
        }
        SlidePhase::Enter {
            target,
            enter_dx,
            enter_dy,
            ref mut spring,
        } => {
            let p = spring.step_dt(dt_s);
            let rem = 1.0 - p;
            let tx = slide_travel_px(enter_dx, rt.hud.panel_x, rt.hud.panel_w, fb_w);
            let ty = slide_travel_px(enter_dy, rt.hud.panel_y_target, rt.hud.panel_h, fb_h);
            let disp_px = |travel: f32| -> f32 {
                if rem >= 0.0 {
                    travel * rem
                } else {
                    rem * travel.min(768.0 * scale)
                }
            };
            let px = rt.hud.panel_x as i32 + (enter_dx as f32 * disp_px(tx)) as i32;
            let py = rt.hud.panel_y_target as i32 + (enter_dy as f32 * disp_px(ty)) as i32;
            if py > rt.hud.slide_max_y {
                rt.hud.slide_max_y = py;
            }

            rt.hud.soft_pipe.state.sprite.enabled = true;
            rt.hud.soft_pipe.state.sprite.pos_x = px;
            rt.hud.soft_pipe.state.sprite.pos_y = py;
            rt.hud.soft_pipe.state.sprite.width = rt.hud.panel_w;
            rt.hud.soft_pipe.state.sprite.height = rt.hud.panel_h;
            rt.hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
            let prev = rt.hud.prev_panel_rect;
            rt.hud.prev_panel_rect = unsafe {
                rt.hud.soft_pipe.blit_sprite_rect_2d_ram(
                    fb,
                    backbuffer,
                    &rt.hud.sprite_overlay_buf,
                    row_scratch,
                    prev,
                )
            };

            if spring.settled() {
                let elapsed_ms = (spring.elapsed_s() * 1000.0) as u32;
                rt.hud.slide_phase = SlidePhase::LockPulse { spring: *spring };
                rt.hud.last_breath_step = None;
                rt.hud.last_footer_ms = 0;
                if !rt.hud.logged_slide_locked {
                    rt.hud.logged_slide_locked = true;
                    if rt.boot_duration_raw_ms == 0 {
                        commit_nvram_and_log(boot_info, rt, now_tsc, fade_elapsed_ms);
                    }
                    let mut lock_msg = StackBuf::<128>::new();
                    let _ = writeln!(
                        lock_msg,
                        "[SLIDE] locked dir={} x={} y={} elapsed_ms={}",
                        target.label(),
                        px,
                        py,
                        elapsed_ms
                    );
                    serial_write_str(lock_msg.as_str());
                    serial_write_str("[SHELL] Ready on COM1 (type 'help')\nferrum> ");
                }
            } else {
                rt.hud.slide_phase = phase;
            }
        }
        SlidePhase::Switch {
            target,
            enter_dx,
            enter_dy,
            ref mut spring,
            from_geom_base,
            ref mut prev_from_rect,
            ref mut prev_to_rect,
            close_after,
        } => {
            let p = spring.step_dt(dt_s);
            let fullscreen = rt.sessions.is_fullscreen();
            let gap_x = if fullscreen {
                (16.0 * scale) as usize
            } else {
                rt.hud.panel_x.saturating_add(4)
            };
            let gap_y = if fullscreen {
                (16.0 * scale) as usize
            } else {
                rt.hud.panel_y_target.saturating_add(4)
            };
            let tx = from_geom_base.2.max(rt.hud.panel_w).saturating_add(gap_x) as f32;
            let ty = from_geom_base.3.max(rt.hud.panel_h).saturating_add(gap_y) as f32;
            let rem = 1.0 - p;
            let to_disp = |travel: f32| -> f32 {
                if rem >= 0.0 {
                    travel * rem
                } else {
                    rem * travel.min(768.0 * scale)
                }
            };
            let fx = from_geom_base.0 - (enter_dx as f32 * tx * p) as i32;
            let fy = from_geom_base.1 - (enter_dy as f32 * ty * p) as i32;
            let mx = rt.hud.panel_x as i32 + (enter_dx as f32 * to_disp(tx)) as i32;
            let my = rt.hud.panel_y_target as i32 + (enter_dy as f32 * to_disp(ty)) as i32;

            let (new_f, new_t) = unsafe {
                rt.hud.soft_pipe.blit_coupled_sprites_2d_ram(
                    fb,
                    backbuffer,
                    &rt.hud.sprite_prev_buf,
                    (fx, fy, from_geom_base.2, from_geom_base.3, from_geom_base.4),
                    &rt.hud.sprite_overlay_buf,
                    (
                        mx,
                        my,
                        rt.hud.panel_w,
                        rt.hud.panel_h,
                        rt.hud.panel_stride_px,
                    ),
                    row_scratch,
                    *prev_from_rect,
                    *prev_to_rect,
                )
            };
            *prev_from_rect = new_f;
            *prev_to_rect = new_t;
            rt.hud.prev_panel_rect = new_t;

            if spring.settled() {
                if let Some(closed) = close_after {
                    let _ = rt.sessions.close_session(closed);
                }
                rt.hud.soft_pipe.state.sprite.enabled = true;
                rt.hud.soft_pipe.state.sprite.pos_x = rt.hud.panel_x as i32;
                rt.hud.soft_pipe.state.sprite.pos_y = rt.hud.panel_y_target as i32;
                rt.hud.soft_pipe.state.sprite.width = rt.hud.panel_w;
                rt.hud.soft_pipe.state.sprite.height = rt.hud.panel_h;
                rt.hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
                rt.hud.slide_phase = SlidePhase::LockPulse { spring: *spring };
                rt.hud.last_breath_step = None;
                rt.hud.last_footer_ms = 0;
                let elapsed_ms = (spring.elapsed_s() * 1000.0) as u32;
                let mut lock_msg = StackBuf::<128>::new();
                let _ = writeln!(
                    lock_msg,
                    "[SLIDE] locked dir={} x={} y={} elapsed_ms={} open={}",
                    target.label(),
                    mx,
                    my,
                    elapsed_ms,
                    rt.sessions.open_count()
                );
                serial_write_str(lock_msg.as_str());
                serial_write_str("[SHELL] Ready on COM1 (type 'help')\nferrum> ");
            } else {
                rt.hud.slide_phase = phase;
            }
        }
    }
}

/// Restauriert einen rechteckigen Ausschnitt des Panels in `sprite_overlay_buf` exakt
/// passend zu `render_smoked_paper_glass` (inkl. Papierkorn) aus `backbuffer`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn clear_and_restore_sprite_band(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    y0: usize,
    band_h: usize,
    x0: usize,
    band_w: usize,
) {
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let bb_ptr = rt.anim_state.backbuffer_addr as *const u32;
    if bb_ptr.is_null() || fb.base == 0 || band_h == 0 || band_w == 0 {
        return;
    }
    let backbuffer = unsafe { core::slice::from_raw_parts(bb_ptr, fb_w * fb_h) };
    let hud = &mut rt.hud;
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let y_end = (y0 + band_h).min(hud.panel_h);
    let x_end = (x0 + band_w).min(hud.panel_w);
    for ly in y0..y_end {
        let sy = hud.panel_y_target + ly;
        if sy >= fb_h {
            break;
        }
        let srow = ly * hud.panel_stride_px;
        let brow = sy * fb_w;
        for lx in x0..x_end {
            let sx = hud.panel_x + lx;
            if sx >= fb_w {
                break;
            }
            let bb_px = backbuffer[brow + sx];
            let (br, bg_g, bb_b) = if fb.format == ferrum_common::PixelFormat::Rgb {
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
            let gr = ferrum_hal::gpu::shaders::paper_grain_i32(lx, ly);
            let r = (((9 * 214 + br * 41 + 128) >> 8) + gr).clamp(0, 255) as u32;
            let g = (((12 * 214 + bg_g * 41 + 128) >> 8) + gr).clamp(0, 255) as u32;
            let b = (((18 * 214 + bb_b * 41 + 128) >> 8) + gr).clamp(0, 255) as u32;
            let mut p = (r << 16) | (g << 8) | b;
            if p == key_rgb {
                p ^= 1;
            }
            hud.sprite_overlay_buf[srow + lx] = p;
        }
    }
}

/// Blittet einen fertigen rechteckigen Ausschnitt aus `sprite_overlay_buf` zeilenweise ins VRAM.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn blit_sprite_band_to_fb(
    boot_info: &BootInfo,
    rt: &KernelRuntimeState,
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
    let fb_ptr = fb.base as *mut u32;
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

/// Zeichnet ausschließlich die aktive Prompt-Zeile neu (`< 25 µs`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn redraw_prompt_row_in_place(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    row_scratch: &mut [u32],
) {
    let fb_h = boot_info.framebuffer.height as usize;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let atlas = active_atlas(rt.sessions.is_fullscreen());
    let cell_w = atlas.cell_w();
    let cell_h = atlas.cell_h();
    let (body_x, prompt_y) = rt.hud.prompt_row_xy;
    if prompt_y == 0 || rt.hud.panel_w <= body_x * 2 {
        return;
    }
    let band_w = rt.hud.panel_w - body_x * 2;
    let max_cols = (band_w / cell_w).max(1);
    let old_cur_xy = rt.hud.cursor_panel_xy;
    let cur_sz = if fb_h >= 1200 { 128usize } else { 64usize };

    let old_x0 = old_cur_xy.0.saturating_sub(cur_sz / 2);
    let old_y0 = old_cur_xy.1.saturating_sub(cur_sz / 2);
    blit_sprite_band_to_fb(boot_info, rt, row_scratch, old_y0, cur_sz, old_x0, cur_sz);
    clear_and_restore_sprite_band(boot_info, rt, prompt_y, cell_h, body_x, band_w);

    let (cwd_copy, input_copy, cur_char_idx, ldisc_rev) = {
        let Some(sess) = rt.sessions.get(dir) else {
            return;
        };
        (
            alloc::string::String::from(sess.cwd.as_str()),
            alloc::string::String::from(sess.server.ldisc.current_line_str()),
            sess.server.ldisc.cursor_char_index(),
            sess.server.ldisc.revision(),
        )
    };
    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let (prompt_line, prefix_len, cursor_col) = build_prompt_tty_line(
        boot_info.target,
        &cwd_copy,
        &input_copy,
        cur_char_idx,
        max_cols,
    );
    atlas.draw_tty_line_slice(
        &mut rt.hud.sprite_overlay_buf,
        rt.hud.panel_stride_px,
        rt.hud.panel_w,
        rt.hud.panel_h,
        &prompt_line,
        0,
        max_cols,
        body_x,
        prompt_y,
        &light,
        scale,
    );
    rt.hud.prompt_prefix_len = prefix_len;
    rt.hud.cursor_panel_xy = (body_x + cursor_col * cell_w, prompt_y);
    rt.hud.last_drawn_ldisc_rev = ldisc_rev;
    blit_sprite_band_to_fb(boot_info, rt, row_scratch, prompt_y, cell_h, body_x, band_w);
    if rt.hud.cursor_frames < 60 && !rt.hud.logged_cursor_verify {
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        for &px in rt.hud.sprite_overlay_buf.iter().step_by(8) {
            h ^= px as u64;
            h = h.wrapping_mul(0x0100_0000_01B3);
        }
        rt.hud.sprite_hash_at_lock = h;
    }
}

/// Zeichnet den gesamten TTY-Viewport inklusive aktivem Prompt und Vim-Befehlszeile neu.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn redraw_console_band_in_place(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    row_scratch: &mut [u32],
) {
    let fb_h = boot_info.framebuffer.height as usize;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let body_x = rt.hud.prompt_row_xy.0;
    let console_y0 = rt.hud.console_band_y;
    let band_h = rt.hud.console_band_h;
    if console_y0 == 0 || band_h == 0 || rt.hud.panel_w <= body_x * 2 {
        return;
    }
    let band_w = rt.hud.panel_w - body_x * 2;
    let old_cur_xy = rt.hud.cursor_panel_xy;
    let cur_sz = if fb_h >= 1200 { 128usize } else { 64usize };
    let old_x0 = old_cur_xy.0.saturating_sub(cur_sz / 2);
    let old_y0 = old_cur_xy.1.saturating_sub(cur_sz / 2);
    blit_sprite_band_to_fb(boot_info, rt, row_scratch, old_y0, cur_sz, old_x0, cur_sz);
    clear_and_restore_sprite_band(boot_info, rt, console_y0, band_h, body_x, band_w);

    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let atlas = active_atlas(rt.sessions.is_fullscreen());
    draw_console_viewport(boot_info, rt, dir, atlas, &light, scale);
    blit_sprite_band_to_fb(
        boot_info,
        rt,
        row_scratch,
        console_y0,
        band_h,
        body_x,
        band_w,
    );
    if rt.hud.cursor_frames < 60 && !rt.hud.logged_cursor_verify {
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        for &px in rt.hud.sprite_overlay_buf.iter().step_by(8) {
            h ^= px as u64;
            h = h.wrapping_mul(0x0100_0000_01B3);
        }
        rt.hud.sprite_hash_at_lock = h;
    }
}

/// Führt eine abgeschlossene Shell-Befehlszeile für Session `dir` aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn dispatch_shell_line(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &mut KernelHalPlatform,
    now_tsc: u64,
    now_ms: u64,
    dir: tty::CompassDir,
    line_str: &str,
) {
    let act = {
        let Some(sess) = rt.sessions.get_mut(dir) else {
            return;
        };
        let mut ctx = crate::shell::ShellContext {
            boot_info,
            gpu_info: &rt.hud.gpu_info,
            memmap: &rt.last_memmap,
            pipe_state: &rt.hud.soft_pipe.state,
            rtc_now: rt.rtc_now,
            local_now: rt.local_now,
            geo_info: &rt.geo_info,
            solar_state: rt.solar_state,
            boot_duration_raw_ms: rt.boot_duration_raw_ms,
            boot_duration_5ms: rt.boot_duration_5ms,
            reclaimed_acpi_pages: rt.reclaimed_acpi_pages,
            boot_tsc: rt.irq_start_tsc,
            tsc_hz: rt.tsc_hz,
            nvram_commit_msg: rt.nvram_commit_msg.as_str(),
            light_override: rt.hud.light_override,
            fps_mode: rt.hud.fps_mode,
            current_fps: rt.hud.measured_fps,
            current_frame_us: rt.hud.last_frame_us,
            pci_devs: &rt.pci_devs,
            pci_used_ecam: rt.pci_used_ecam,
            usb_sub: &mut rt.usb,
            storage: &mut rt.storage,
            vfs: &mut rt.vfs,
            plat,
            sched: &rt.sched,
            input_sys: &mut rt.input,
            now_ms,
            tty_srv: &mut sess.server,
        };
        crate::shell::execute_command(line_str, &mut ctx, serial_write_str)
    };
    rt.sessions.sync_cwd_from_vfs(rt.vfs.cwd());

    match act {
        crate::shell::ShellAction::ReplaySlide => {
            let scale = if boot_info.framebuffer.height >= 1200 {
                2.0f32
            } else {
                1.0f32
            };
            let (dx, dy) = dir.vector();
            rt.hud.slide_phase = SlidePhase::Enter {
                target: dir,
                enter_dx: dx,
                enter_dy: dy,
                spring: NormalizedSlideSpring::new(scale),
            };
            rt.hud.prev_panel_rect = (0, 0, 0, 0);
            rt.hud.logged_slide_locked = false;
            rt.hud.last_slide_tsc = now_tsc;
        }
        crate::shell::ShellAction::SetLightOverride(ov) => {
            rt.hud.light_override = ov;
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
        }
        crate::shell::ShellAction::SetFpsMode(m) => {
            rt.hud.fps_mode = m;
            rt.next_deadline_tsc = 0;
        }
        crate::shell::ShellAction::Clear => {}
        crate::shell::ShellAction::RefreshPanel => {
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
        }
        crate::shell::ShellAction::RescanUsb => {
            let detached =
                drivers::storage::detach_usb_bot_disks(&mut rt.storage, &mut rt.usb, plat);
            let um = rt.vfs.unmount_disk_ids(&detached);
            let total = drivers::usb::rescan_ports(&mut rt.usb, plat);
            drivers::storage::rebind_usb_bot_disks(&mut rt.storage, &mut rt.usb, plat);
            let mut msg = StackBuf::<112>::new();
            let _ = writeln!(
                msg,
                "[USB] rescan: {} dev(s), {} kbd(s), detached_msc={} umount={}\n",
                total,
                rt.usb.keyboards.len(),
                detached.len(),
                um
            );
            serial_write_str(msg.as_str());
            if let Some(sess) = rt.sessions.get_mut(dir) {
                sess.server.push_log_str(msg.as_str());
            }
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
        }
        crate::shell::ShellAction::CloseSession => {
            trigger_close_active(boot_info, rt, audio_ctx, plat, now_tsc);
        }
        crate::shell::ShellAction::Reboot => {
            rt.vfs.sync_all(&mut rt.storage, &mut rt.usb, plat);
            drivers::storage::shutdown_notify_all(&mut rt.storage, &mut rt.usb, plat);
            arch::power::reboot(&rt.acpi_info);
        }
        crate::shell::ShellAction::PowerOff => {
            rt.vfs.sync_all(&mut rt.storage, &mut rt.usb, plat);
            drivers::storage::shutdown_notify_all(&mut rt.storage, &mut rt.usb, plat);
            arch::power::poweroff(&rt.acpi_info);
        }
        crate::shell::ShellAction::None => {}
    }
    serial_write_str("ferrum> ");
}

/// Führt einen geparsten Vim-`:`-Befehl aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn execute_vim_cmd(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &mut KernelHalPlatform,
    row_scratch: &mut [u32],
    now_tsc: u64,
    cmd: tty::VimCmd,
) {
    rt.sessions.bump_vim_rev();
    match cmd {
        tty::VimCmd::Noop => {
            rt.sessions.clear_vim_status();
        }
        tty::VimCmd::Quit => {
            rt.sessions.clear_vim_status();
            trigger_close_active(boot_info, rt, audio_ctx, plat, now_tsc);
        }
        tty::VimCmd::ToggleFullscreen => {
            rt.sessions.clear_vim_status();
            toggle_fullscreen_mode(boot_info, rt, row_scratch);
        }
        tty::VimCmd::Compass(dir) => {
            rt.sessions.clear_vim_status();
            trigger_compass_dir(boot_info, rt, audio_ctx, plat, now_tsc, dir);
        }
        tty::VimCmd::Hide => {
            rt.sessions.clear_vim_status();
            trigger_hide_active(rt, now_tsc);
        }
        tty::VimCmd::ListSessions => {
            rt.sessions.clear_vim_status();
            let mut list = alloc::string::String::with_capacity(256);
            rt.sessions.format_session_list(&mut list);
            serial_write_str("\n");
            serial_write_str(list.as_str());
            if let Some(sess) = rt.sessions.active_session_mut() {
                sess.server.push_log_str(list.as_str());
            }
        }
        tty::VimCmd::Clear => {
            rt.sessions.clear_vim_status();
            if let Some(sess) = rt.sessions.active_session_mut() {
                sess.server.clear_scrollback();
            }
            serial_write_str("\x1b[2J\x1b[H");
        }
        tty::VimCmd::Reboot => {
            rt.sessions.clear_vim_status();
            serial_write_str("\n[POWER] Syncing VFS/storage & rebooting...\n");
            if let Some(north) = rt.sessions.get_mut(tty::CompassDir::North) {
                north
                    .server
                    .push_log_str("[POWER] Syncing VFS/storage & rebooting...\n");
            }
            rt.vfs.sync_all(&mut rt.storage, &mut rt.usb, plat);
            drivers::storage::shutdown_notify_all(&mut rt.storage, &mut rt.usb, plat);
            arch::power::reboot(&rt.acpi_info);
        }
        tty::VimCmd::Unknown(name) => {
            let mut err_msg = alloc::string::String::with_capacity(name.len() + 32);
            let _ = write!(err_msg, "[ERR] Unbekannter Befehl: :{}", name);
            serial_write_str("\n");
            serial_write_str(err_msg.as_str());
            serial_write_str("\n");
            rt.sessions.set_vim_status(err_msg, true);
        }
    }
    serial_write_str("ferrum> ");
}

/// Pollt nicht-blockierend USB-HID-Events (`Cmd`-Kompass vor `ldisc` + Vim-Modus) und `COM1`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn poll_shell_and_commands(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &mut KernelHalPlatform,
    row_scratch: &mut [u32],
    now_tsc: u64,
    now_ms: u64,
) {
    let scroll_cap = rt.hud.console_visible_rows.saturating_sub(1).max(1);

    // 1. USB-HID-Events: erst Cmd-Shortcuts (ohne Ctrl/Alt), dann Vim-Modus, dann `ldisc`.
    while let Some(ev) = rt.input.pop_event() {
        if ev.action == crate::input::KeyAction::Release {
            continue;
        }
        if ev.modifiers.gui() && !ev.modifiers.ctrl() && !ev.modifiers.alt() {
            if ev.action == crate::input::KeyAction::Press {
                if ev.usage == 0x04 {
                    // Cmd+A: Fullscreen-Toggle (-2 pt Atlas)
                    toggle_fullscreen_mode(boot_info, rt, row_scratch);
                    continue;
                }
                if ev.usage == 0x14 {
                    // Cmd+Q: aktive Session endgültig schließen (vorherige kommt in den Vordergrund)
                    trigger_close_active(boot_info, rt, audio_ctx, plat, now_tsc);
                    continue;
                }
                if let Some(dir) = tty::CompassDir::from_hid_usage(ev.usage) {
                    trigger_compass_dir(boot_info, rt, audio_ctx, plat, now_tsc, dir);
                    continue;
                }
            }
            // Cmd+Left / Cmd+Right bleiben Home / End auf MacDeIso!
            if !matches!(
                ev.decoded,
                crate::input::DecodedKey::Home | crate::input::DecodedKey::End
            ) {
                continue;
            }
        }

        let Some(active_dir) = rt.sessions.active_dir() else {
            continue;
        };

        // Scrollback (PgUp/PgDn bzw. Fn+Up/Down & Shift+Up/Down) auch im Normal-Modus erlauben.
        if !matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Command(_)) {
            let page_step = scroll_cap.saturating_sub(1).max(1);
            let scrolled = match ev.decoded {
                crate::input::DecodedKey::PageUp => {
                    if let Some(sess) = rt.sessions.get_mut(active_dir) {
                        sess.server.scroll_up(page_step, scroll_cap);
                    }
                    true
                }
                crate::input::DecodedKey::PageDown => {
                    if let Some(sess) = rt.sessions.get_mut(active_dir) {
                        sess.server.scroll_down(page_step);
                    }
                    true
                }
                crate::input::DecodedKey::ScrollLineUp => {
                    if let Some(sess) = rt.sessions.get_mut(active_dir) {
                        sess.server.scroll_up(1, scroll_cap);
                    }
                    true
                }
                crate::input::DecodedKey::ScrollLineDown => {
                    if let Some(sess) = rt.sessions.get_mut(active_dir) {
                        sess.server.scroll_down(1);
                    }
                    true
                }
                _ => false,
            };
            if scrolled {
                continue;
            }
        }

        // Vim-ähnlicher Esc + `:` Befehlsmodus
        if matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Prompt) {
            rt.sessions.clear_vim_status();
        }
        match tty::apply_key_to_vim_mode(&mut rt.sessions.vim_mode, ev.decoded) {
            tty::VimKeyOutcome::Passthrough => {}
            tty::VimKeyOutcome::Consumed => continue,
            tty::VimKeyOutcome::ModeChanged => {
                rt.sessions.bump_vim_rev();
                continue;
            }
            tty::VimKeyOutcome::Execute(cmd) => {
                execute_vim_cmd(boot_info, rt, audio_ctx, plat, row_scratch, now_tsc, cmd);
                continue;
            }
        }

        let mut ready_line: Option<alloc::string::String> = None;
        {
            let Some(sess) = rt.sessions.get_mut(active_dir) else {
                continue;
            };
            let tty_srv = &mut sess.server;
            match ev.decoded {
                crate::input::DecodedKey::Tab => {
                    let outcome = crate::shell::completion::complete_line(
                        tty_srv.ldisc.current_line_str(),
                        tty_srv.ldisc.cursor_byte(),
                        &mut rt.vfs,
                        &mut rt.storage,
                        &mut rt.usb,
                        plat,
                    );
                    match outcome {
                        crate::shell::completion::CompletionOutcome::Replace {
                            start_byte,
                            end_byte,
                            replacement,
                        } => {
                            tty_srv
                                .ldisc
                                .replace_range(start_byte, end_byte, &replacement);
                        }
                        crate::shell::completion::CompletionOutcome::Choices(list) => {
                            let mut line = alloc::string::String::from("\x1b[36m[TAB]\x1b[0m ");
                            for (i, c) in list.iter().take(12).enumerate() {
                                if i > 0 {
                                    line.push_str("  ");
                                }
                                line.push_str(c);
                            }
                            line.push('\n');
                            tty_srv.push_log_str(&line);
                        }
                        crate::shell::completion::CompletionOutcome::None => {}
                    }
                    continue;
                }
                _ => tty_srv.reset_scroll(),
            }
            match tty_srv.ldisc.apply_decoded_key(ev.decoded) {
                tty::LdiscEvent::None
                | tty::LdiscEvent::LineMutated
                | tty::LdiscEvent::EnterVimCommand => {}
                tty::LdiscEvent::EchoByte(b) => serial_write_byte(b),
                tty::LdiscEvent::EchoBackspace => serial_write_str("\x08 \x08"),
                tty::LdiscEvent::Interrupt => serial_write_str("^C\nferrum> "),
                tty::LdiscEvent::ClearScreen => {
                    tty_srv.clear_scrollback();
                    serial_write_str("\x1b[2J\x1b[Hferrum> ");
                }
                tty::LdiscEvent::LineReady(_) => {
                    serial_write_str("\n");
                    let line_str = alloc::string::String::from(tty_srv.ldisc.take_line());
                    echo_prompt_command(tty_srv, boot_info.target, rt.vfs.cwd(), &line_str);
                    ready_line = Some(line_str);
                }
            }
        }
        if let Some(line_str) = ready_line {
            dispatch_shell_line(
                boot_info, rt, audio_ctx, plat, now_tsc, now_ms, active_dir, &line_str,
            );
        }
    }

    // 2. COM1-Serial-Eingaben parallel unterstützen (auch wenn alle Sessions geschlossen sind!).
    if rt.serial_present {
        while let Some(rx_b) = tty::serial_client::try_read_com1_byte() {
            if let Some(sess) = rt.sessions.active_session_mut() {
                sess.server.ldisc.push_rx_byte(rx_b);
            } else {
                rt.com1_fallback_ldisc.push_rx_byte(rx_b);
            }
        }
    }
    loop {
        if !matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Prompt) {
            let next_b = if let Some(sess) = rt.sessions.active_session_mut() {
                sess.server.ldisc.pop_rx_byte()
            } else {
                rt.com1_fallback_ldisc.pop_rx_byte()
            };
            let Some(b) = next_b else {
                break;
            };
            match tty::apply_byte_to_vim_mode(&mut rt.sessions.vim_mode, b) {
                tty::VimKeyOutcome::Passthrough | tty::VimKeyOutcome::Consumed => {}
                tty::VimKeyOutcome::ModeChanged => {
                    if b == 0x08 || b == 0x7F {
                        serial_write_str("\x08 \x08");
                    } else if (0x20..=0x7E).contains(&b) {
                        serial_write_byte(b);
                    }
                    rt.sessions.bump_vim_rev();
                }
                tty::VimKeyOutcome::Execute(cmd) => {
                    execute_vim_cmd(boot_info, rt, audio_ctx, plat, row_scratch, now_tsc, cmd);
                }
            }
            continue;
        }

        let active_dir = rt.sessions.active_dir();
        let ev = if let Some(dir) = active_dir {
            match rt.sessions.get_mut(dir) {
                Some(sess) => sess.server.ldisc.process_next(),
                None => tty::LdiscEvent::None,
            }
        } else {
            rt.com1_fallback_ldisc.process_next()
        };
        match ev {
            tty::LdiscEvent::None => break,
            tty::LdiscEvent::LineMutated => {}
            tty::LdiscEvent::EnterVimCommand => {
                rt.sessions.clear_vim_status();
                rt.sessions.vim_mode = tty::WindowCmdMode::Command(alloc::string::String::new());
                rt.sessions.bump_vim_rev();
                serial_write_byte(b':');
            }
            tty::LdiscEvent::EchoByte(b) => {
                rt.sessions.clear_vim_status();
                serial_write_byte(b);
            }
            tty::LdiscEvent::EchoBackspace => {
                serial_write_str("\x08 \x08");
            }
            tty::LdiscEvent::Interrupt => {
                serial_write_str("^C\nferrum> ");
            }
            tty::LdiscEvent::ClearScreen => {
                if let Some(sess) = rt.sessions.active_session_mut() {
                    sess.server.clear_scrollback();
                }
                serial_write_str("\x1b[2J\x1b[Hferrum> ");
            }
            tty::LdiscEvent::LineReady(_) => {
                rt.sessions.clear_vim_status();
                serial_write_str("\n");
                if let Some(dir) = active_dir {
                    let line_str = match rt.sessions.get_mut(dir) {
                        Some(sess) => {
                            let s = alloc::string::String::from(sess.server.ldisc.take_line());
                            echo_prompt_command(
                                &mut sess.server,
                                boot_info.target,
                                rt.vfs.cwd(),
                                &s,
                            );
                            s
                        }
                        None => continue,
                    };
                    dispatch_shell_line(
                        boot_info, rt, audio_ctx, plat, now_tsc, now_ms, dir, &line_str,
                    );
                } else {
                    let _ = rt.com1_fallback_ldisc.take_line();
                    serial_write_str("[TTY] No active session (use Cmd+E or ESC:north)\nferrum> ");
                }
            }
        }
    }
}

/// Rendert den atmenden Ember-Glow-Cursor auf der Cursor Plane (`Z=2`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn step_cursor_plane(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    row_scratch: &mut [u32],
    cur_char: Option<char>,
) {
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let fb_ptr = fb.base as *mut u32;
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

/// Aktualisiert den 10-Hz-Footer (`N` = Telemetrie + Windrose, andere 7 = nur Windrose).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn step_footer_10hz(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    row_scratch: &mut [u32],
    now_tsc: u64,
    hda_playing: bool,
) {
    let fb = &boot_info.framebuffer;
    let fb_h = fb.height as usize;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };

    let irq_ms = arch::irq::timer_ticks_ms();
    let uptime_ms = if irq_ms > 0 {
        rt.boot_irq_offset_ms.saturating_add(irq_ms)
    } else {
        rt.anim_state.elapsed_ms(now_tsc).unwrap_or(rt.fallback_ms)
    };
    let hud = &mut rt.hud;
    hud.fps_frame_count = hud.fps_frame_count.saturating_add(1);
    if hud.fps_window_start_ms == 0 {
        hud.fps_window_start_ms = uptime_ms;
    } else {
        let dt_fps_ms = uptime_ms.saturating_sub(hud.fps_window_start_ms);
        if dt_fps_ms >= 1_000 || (hud.measured_fps == 0 && dt_fps_ms >= 250) {
            hud.measured_fps =
                ((hud.fps_frame_count as u64 * 1_000) / dt_fps_ms.max(1)).min(999) as u32;
            if dt_fps_ms >= 1_000 {
                hud.fps_frame_count = 0;
                hud.fps_window_start_ms = uptime_ms;
            }
        }
    }
    if hud.last_footer_ms != 0 && uptime_ms.saturating_sub(hud.last_footer_ms) < 100 {
        return;
    }
    hud.last_footer_ms = uptime_ms;

    let cur_sec = uptime_ms / 1_000;
    if cur_sec != hud.last_rtc_sec {
        hud.last_rtc_sec = cur_sec;
        rt.rtc_now = CmosRtc.read_utc();
        rt.local_now = resolve_local_time(
            rt.rtc_now,
            rt.geo_info.coord.map(|c| (c.lat_deg, c.lng_deg)),
        );
        rt.solar_state = rt.solar_cache.get_or_compute(
            rt.rtc_now.year,
            rt.rtc_now.month,
            rt.rtc_now.day,
            rt.geo_info.raw_bytes,
            rt.geo_info.coord.map(|c| (c.lat_deg, c.lng_deg)),
        );
    }
    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let tel = build_footer_telemetry(rt, dir, uptime_ms, hda_playing);
    rt.hud.usable_ram_mib = tel.free_ram_mib;
    let atlas = active_atlas(rt.sessions.is_fullscreen());
    let band_buf: &mut [u32] = &mut rt.hud.footer_band_buf;
    unsafe {
        graphics::footer::render_telemetry_footer(
            atlas,
            fb,
            rt.hud.panel_x,
            rt.hud.panel_y_target,
            rt.hud.panel_w,
            rt.hud.panel_h,
            &tel,
            &light,
            rt.anim_state.last_t,
            scale,
            band_buf,
            row_scratch,
        );
    }
    if rt.hud.footer_logged_count == 0
        || (rt.hud.footer_logged_count == 1 && rt.hud.cursor_frames >= 100)
    {
        rt.hud.footer_logged_count += 1;
        let mut fmsg = StackBuf::<128>::new();
        let _ = writeln!(
            fmsg,
            "[FOOTER] dir={} UP={}ms RAM={}MiB fps={} frame={}us LIGHT={} HDA={}",
            dir.label(),
            tel.uptime_ms,
            tel.free_ram_mib,
            tel.fps,
            tel.frame_us,
            if tel.is_day { "SUN" } else { "NIGHT" },
            if tel.hda_playing { "PLAY" } else { "IDLE" }
        );
        serial_write_str(fmsg.as_str());
    }
}

/// Führt Stufe B des UEFI-Memory-Reclaims nach dem One-Shot-Boot-Sound aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn trigger_post_audio_reclaim(boot_info: &BootInfo, rt: &mut KernelRuntimeState) {
    let pages = mm::reclaim_boot_data_memory_once(boot_info);
    if pages > 0 {
        let live_mm = mm::kpi_snapshot();
        rt.hud.usable_ram_mib = mm::buddy::BuddyStats::pages_to_mib(live_mm.buddy.free_pages());
        let mut msg = StackBuf::<128>::new();
        let _ = writeln!(
            msg,
            "[MM] post-audio reclaim: +{} pg (+{} MiB from EfiLoaderData/BootServicesData)\n",
            pages,
            pages / 256
        );
        serial_write_str(msg.as_str());
        if let Some(north) = rt.sessions.get_mut(tty::CompassDir::North) {
            north.server.push_log_str(msg.as_str());
        }
        if rt.sessions.active_dir().is_some() && matches!(rt.hud.slide_phase, SlidePhase::Idle) {
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
        }
    }
}

/// Führt den kooperativen 1000-Hz-Scheduler, Eingabe-Polling, Dirty-Redraw,
/// Hintergrund-Funken, Cursor Plane und Footer aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn step_settled_hud_and_shell(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    renderer: &mut BootScreenRenderer,
    fb_sink: &mut Option<LinearFramebuffer>,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &mut KernelHalPlatform,
    now_tsc: u64,
) {
    let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
    let now_ms = arch::irq::timer_ticks_ms();

    if drivers::usb::poll_pending_irqs(&mut rt.usb) > 0 {
        if let Some(h) = rt.usb_hid_task {
            rt.sched.wake_now(h);
        }
    }

    while let Some((handle, job)) = rt.sched.next_ready(now_ms) {
        let t0 = read_tsc();
        match job {
            crate::sched::KernelJob::UsbHidPoll => {
                let _ = drivers::usb::poll_hid_keyboards(&mut rt.usb, &mut rt.input, now_ms, plat);
            }
            crate::sched::KernelJob::KbdTypematic => {
                rt.input.poll_repeat(now_ms);
            }
            crate::sched::KernelJob::UsbHotplugCheck => {
                if drivers::usb::check_root_hotplug_nonblocking(&mut rt.usb) {
                    let detached =
                        drivers::storage::detach_usb_bot_disks(&mut rt.storage, &mut rt.usb, plat);
                    let _ = rt.vfs.unmount_disk_ids(&detached);
                    let total = drivers::usb::rescan_ports(&mut rt.usb, plat);
                    drivers::storage::rebind_usb_bot_disks(&mut rt.storage, &mut rt.usb, plat);
                    let mut hmsg = StackBuf::<96>::new();
                    let _ = writeln!(
                        hmsg,
                        "[USB] hotplug: {} dev(s), {} kbd(s)\n",
                        total,
                        rt.usb.keyboards.len()
                    );
                    serial_write_str(hmsg.as_str());
                    if let Some(north) = rt.sessions.get_mut(tty::CompassDir::North) {
                        north.server.push_log_str(hmsg.as_str());
                    }
                    if rt.sessions.active_dir().is_some()
                        && matches!(rt.hud.slide_phase, SlidePhase::Idle)
                    {
                        rt.hud.refresh_in_place = true;
                        rt.hud.panel_rendered_once = false;
                    }
                }
            }
            crate::sched::KernelJob::HudFooter10Hz
            | crate::sched::KernelJob::RtcSolar1Hz
            | crate::sched::KernelJob::Custom(_) => {}
        }
        rt.sched
            .record_duration(handle, read_tsc().wrapping_sub(t0), rt.tsc_hz);
    }

    poll_shell_and_commands(boot_info, rt, audio_ctx, plat, row_scratch, now_tsc, now_ms);

    // Falls ein Shortcut gerade eine Transition oder Refresh gestartet hat, hier keinen
    // Cursor/Footer auf den unfertigen Zustand zeichnen!
    if !matches!(
        rt.hud.slide_phase,
        SlidePhase::Idle | SlidePhase::LockPulse { .. }
    ) || !rt.hud.panel_rendered_once
    {
        return;
    }

    let Some(dir) = rt.sessions.active_dir() else {
        // Leerer Desktop: nur der animierte Live-Hintergrund läuft weiter.
        if let Some(ref mut sink) = fb_sink {
            renderer.tick_background_through_sprite(
                sink,
                &mut rt.anim_state,
                now_tsc,
                0,
                0,
                0,
                0,
                &[],
                0,
                SPRITE_DEFAULT_COLOR_KEY,
                0.0,
            );
        }
        return;
    };

    let (tty_gen, ldisc_rev, cur_char) = match rt.sessions.get(dir) {
        Some(sess) => (
            sess.server.generation,
            sess.server.ldisc.revision(),
            if matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Prompt) {
                sess.server.ldisc.char_at_cursor()
            } else {
                None
            },
        ),
        None => return,
    };

    let need_full_band = rt.hud.last_drawn_dir != Some(dir)
        || rt.hud.last_drawn_fullscreen != rt.sessions.is_fullscreen()
        || rt.hud.last_drawn_tty_gen != tty_gen
        || rt.hud.last_drawn_vim_rev != rt.sessions.vim_rev();
    if need_full_band {
        redraw_console_band_in_place(boot_info, rt, dir, row_scratch);
    } else if rt.hud.last_drawn_ldisc_rev != ldisc_rev {
        redraw_prompt_row_in_place(boot_info, rt, dir, row_scratch);
    }

    if let Some(ref mut sink) = fb_sink {
        let hud = &rt.hud;
        let spr: &[u32] = &hud.sprite_overlay_buf;
        renderer.tick_background_through_sprite(
            sink,
            &mut rt.anim_state,
            now_tsc,
            hud.panel_x,
            hud.panel_y_target,
            hud.panel_w,
            hud.panel_h,
            spr,
            hud.panel_stride_px,
            SPRITE_DEFAULT_COLOR_KEY,
            0.22,
        );
    }

    step_cursor_plane(boot_info, rt, row_scratch, cur_char);
    step_footer_10hz(
        boot_info,
        rt,
        dir,
        row_scratch,
        now_tsc,
        audio_ctx.is_some(),
    );
}

/// Führt einen Phase-C-Frame aus (Panel-Render, 2D-Slide-Transition oder eingerastetes HUD).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn step_phase_c_frame(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    display: (&mut BootScreenRenderer, &mut Option<LinearFramebuffer>),
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &mut KernelHalPlatform,
    timing: (u64, u64),
) {
    let (renderer, fb_sink) = display;
    let (now_tsc, fade_elapsed_ms) = timing;
    let fb = &boot_info.framebuffer;
    let bb_len = fb.width as usize * fb.height as usize;
    let bb_ptr = rt.anim_state.backbuffer_addr as *const u32;
    if bb_ptr.is_null() || fb.base == 0 {
        return;
    }
    let backbuffer = unsafe { core::slice::from_raw_parts(bb_ptr, bb_len) };

    if !rt.hud.panel_rendered_once && rt.sessions.active_dir().is_some() {
        rt.hud.panel_rendered_once = true;
        render_panel_once(boot_info, rt, backbuffer, audio_ctx, plat, now_tsc);
    }

    if !matches!(rt.hud.slide_phase, SlidePhase::Idle) {
        let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
        let now_ms = arch::irq::timer_ticks_ms();
        if matches!(rt.hud.slide_phase, SlidePhase::LockPulse { .. }) {
            step_settled_hud_and_shell(boot_info, rt, renderer, fb_sink, audio_ctx, plat, now_tsc);
            if matches!(rt.hud.slide_phase, SlidePhase::LockPulse { .. }) {
                step_slide_transition(
                    boot_info,
                    rt,
                    backbuffer,
                    row_scratch,
                    (now_tsc, fade_elapsed_ms),
                );
            }
        } else {
            // Eingaben auch während Transitionen annehmen (z. B. schnelles Cmd+X oder ESC:south).
            poll_shell_and_commands(boot_info, rt, audio_ctx, plat, row_scratch, now_tsc, now_ms);
            step_slide_transition(
                boot_info,
                rt,
                backbuffer,
                row_scratch,
                (now_tsc, fade_elapsed_ms),
            );
        }
    } else {
        step_settled_hud_and_shell(boot_info, rt, renderer, fb_sink, audio_ctx, plat, now_tsc);
    }
}

/// Führt pro Frame den One-Shot-Audio-Pump aus und beendet den Stream nach dem ersten Durchlauf.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn pump_audio_oneshot(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    plat: &KernelHalPlatform,
    prev_song_pos: &mut usize,
    song_drain_left_ms: &mut Option<u64>,
) {
    let mut stop_audio_now = false;
    if let Some((ref mut audio_out, song_ptr)) = audio_ctx {
        if let Some(ref mut left) = song_drain_left_ms {
            if *left <= 16 {
                audio_out.stop();
                stop_audio_now = true;
                serial_write_str("[KERNEL] Boot-Sound beendet (kein Loop)\n");
            } else {
                *left -= 16;
            }
        } else {
            let song = unsafe { &mut **song_ptr };
            audio_out.pump(song, plat);
            let cur_pos = song.position();
            if cur_pos < *prev_song_pos {
                *song_drain_left_ms = Some(1_500);
            }
            *prev_song_pos = cur_pos;
        }
    }
    if stop_audio_now {
        *audio_ctx = None;
        trigger_post_audio_reclaim(boot_info, rt);
    }
}

/// Führt den driftfreien RDTSC-Deadline-Pacer aus (mit `hlt`-Stromspar-Wartezeit bei Audio-Idle).
#[inline(never)]
fn pace_frame(
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    work_start_tsc: u64,
    audio_active: bool,
) {
    let work_end_tsc = read_tsc();
    let work_ticks = work_end_tsc.wrapping_sub(work_start_tsc);
    let tsc_hz = rt.tsc_hz;

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    {
        if tsc_hz > 0 {
            rt.hud.last_frame_us =
                ((work_ticks as u128).saturating_mul(1_000_000) / tsc_hz as u128) as u64;
        }
    }
    #[cfg(not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )))]
    let _ = work_ticks;

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let target_us = rt.hud.fps_mode.target_us();
    #[cfg(not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )))]
    let target_us = 8_333u64;

    if target_us > 0 && tsc_hz > 0 {
        let period_ticks = ((tsc_hz as u128).saturating_mul(target_us as u128) / 1_000_000) as u64;
        if rt.next_deadline_tsc == 0
            || work_end_tsc.wrapping_sub(rt.next_deadline_tsc) < (1u64 << 63)
        {
            rt.next_deadline_tsc = work_end_tsc.saturating_add(period_ticks);
        } else {
            rt.next_deadline_tsc = rt.next_deadline_tsc.wrapping_add(period_ticks);
        }
        let hlt_thresh_ticks = ((tsc_hz as u128).saturating_mul(1_500) / 1_000_000) as u64;
        loop {
            let rem = rt.next_deadline_tsc.wrapping_sub(read_tsc());
            if rem >= (1u64 << 63) {
                break;
            }
            if !audio_active && arch::interrupts_enabled() && rem > hlt_thresh_ticks {
                arch::halt_until_next_irq();
            } else {
                core::hint::spin_loop();
            }
        }
    } else if target_us > 0 {
        plat.stall_us(target_us);
    }
    rt.fallback_ms = rt.fallback_ms.saturating_add(target_us.max(1_000) / 1_000);
}

/// Endlos-Hauptschleife des Kernels nach Abschluss aller Bootsteps.
#[inline(never)]
pub(crate) fn run_main_loop(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    mut renderer: Option<alloc::boxed::Box<BootScreenRenderer<'static>>>,
    mut fb_sink: Option<LinearFramebuffer>,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    mut audio_ctx: Option<(AudioOutput, *mut Song)>,
    mut plat: KernelHalPlatform,
) -> ! {
    rt.fade_start_tsc = read_tsc();
    rt.fade_start_progress = rt.anim_state.progress.clamp(0.0, 1.0);

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut prev_song_pos: usize = audio_ctx
        .as_ref()
        .map(|&(_, s)| unsafe { (*s).position() })
        .unwrap_or(0);
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut song_drain_left_ms: Option<u64> = None;

    loop {
        let work_start_tsc = read_tsc();
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        pump_audio_oneshot(
            boot_info,
            rt,
            &mut audio_ctx,
            &plat,
            &mut prev_song_pos,
            &mut song_drain_left_ms,
        );

        let now_tsc = read_tsc();
        let fade_elapsed_ms = if rt.tsc_hz > 0 {
            let ticks = now_tsc.wrapping_sub(rt.fade_start_tsc);
            ((ticks as u128).saturating_mul(1_000) / rt.tsc_hz as u128) as u64
        } else {
            rt.fallback_ms
        };

        if let Some(ref mut r) = renderer {
            if fade_elapsed_ms < FADE_OUT_DURATION_MS {
                if !rt.logged_fade_start {
                    rt.logged_fade_start = true;
                    rt.fade_start_progress = rt.anim_state.progress.clamp(0.0, 1.0);
                    crate::platform::serial_write_str(
                        "[KERNEL] Echte Bootsteps fertig – blende Vordergrund aus\n",
                    );
                }
                let t_fade =
                    (fade_elapsed_ms as f32 / FADE_OUT_DURATION_MS.max(1) as f32).clamp(0.0, 1.0);
                let smooth_t = 1.0 - (1.0 - t_fade) * (1.0 - t_fade);
                let target_p = rt.fade_start_progress + (1.0 - rt.fade_start_progress) * smooth_t;
                rt.anim_state.progress = rt.anim_state.progress.max(target_p).clamp(0.0, 1.0);
                let rem = 1.0 - t_fade;
                let eased = (rem * rem * (3.0 - 2.0 * rem)).clamp(0.0, 1.0);
                let fg_alpha = (eased * 255.0) as u8;
                if let Some(ref mut sink) = fb_sink {
                    r.tick_fade_out(
                        sink,
                        &mut rt.anim_state,
                        now_tsc,
                        fg_alpha,
                        "9. Forge Glass console ready",
                        "Entering live KPI terminal...",
                    );
                }
            } else {
                if !rt.logged_ambient_start {
                    rt.logged_ambient_start = true;
                    crate::platform::serial_write_str(
                        "[KERNEL] Phase C aktiv (8-Wege TTY-Kompass + Single-Buffer-Transition)\n",
                    );
                    if let Some(ref mut sink) = fb_sink {
                        r.clear_foreground_once(sink);
                    }
                    #[cfg(any(
                        feature = "target-a1181",
                        feature = "target-a1278",
                        feature = "target-a1425",
                        feature = "target-a1502"
                    ))]
                    if audio_ctx.is_none() {
                        trigger_post_audio_reclaim(boot_info, rt);
                    }
                }
                #[cfg(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))]
                step_phase_c_frame(
                    boot_info,
                    rt,
                    (r, &mut fb_sink),
                    &mut audio_ctx,
                    &mut plat,
                    (now_tsc, fade_elapsed_ms),
                );
                #[cfg(not(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                )))]
                let _ = boot_info;
            }
        }

        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        let audio_active = audio_ctx.is_some();
        #[cfg(not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )))]
        let audio_active = false;

        pace_frame(rt, &mut plat, work_start_tsc, audio_active);
    }
}
