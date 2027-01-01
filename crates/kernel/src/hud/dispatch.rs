//! Panel-Viewport-Renderer, Tastatur-/Shortcut-/`COM1`-Routing, Vim-Befehlsmodus
//! und Shell-Befehlsdispatch.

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
use ferrum_common::{BootInfo, HardwareTarget};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::shaders::{render_rusty_forge_frame_opts, render_smoked_paper_glass};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::{LightingRig, NormalizedSlideSpring};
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

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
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
use crate::hud::{geometry, glass, transition};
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
use crate::platform::{serial_write_byte, serial_write_str, KernelHalPlatform};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::runtime::{
    select_lighting_rig, KernelRuntimeState, SlidePhase, StackBuf, CURSOR_PLANE_BUF, GLYPH_ATLAS,
    GLYPH_ATLAS_FS, ROW_SCRATCH_BUF,
};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::tty;

/// Gebündelte Parameter für [`dispatch_shell_line`] (vermeidet `too_many_arguments`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub(crate) struct ShellDispatchArgs<'a> {
    pub now_tsc: u64,
    pub now_ms: u64,
    pub dir: tty::CompassDir,
    pub line_str: &'a str,
}

/// Wählt den aktiven Atlas (`GLYPH_ATLAS_FS` nur auf Retina-Displays `height >= 1200`,
/// damit Non-Retina `1280×800` den größeren, klar lesbaren Normalschnitt behält!).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline]
pub(crate) fn active_atlas(fullscreen: bool) -> &'static graphics::atlas::GlyphAtlas {
    let use_compact = fullscreen && cfg!(any(feature = "target-a1425", feature = "target-a1502"));
    if use_compact {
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
pub(crate) fn ensure_active_atlas_baked<F: FnMut()>(
    fullscreen: bool,
    scale: f32,
    on_slice: F,
) -> &'static graphics::atlas::GlyphAtlas {
    let use_compact = fullscreen && scale >= 1.5;
    let atlas = if use_compact {
        unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS_FS) }
    } else {
        unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS) }
    };
    if !atlas.initialized {
        atlas.bake_ascii_with_pump(scale, on_slice);
    }
    atlas
}

/// Formatiert den aktuellen Prompt samt sichtbarem Eingabeausschnitt als echte ANSI-`TtyLine`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub(crate) fn build_prompt_tty_line(
    target: HardwareTarget,
    cwd: &str,
    input_str: &str,
    cur_col: usize,
    max_cols: usize,
) -> (tty::TtyLine, usize, usize) {
    let prompt_user = geometry::prompt_user_for(target);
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
pub(crate) fn echo_prompt_command(
    tty_srv: &mut tty::TtySessionServer,
    target: HardwareTarget,
    cwd: &str,
    line_str: &str,
) {
    let prompt_user = geometry::prompt_user_for(target);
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
    let diag = rt.usb.diag_snapshot();
    if diag.last_bind_err_code != 0 {
        let _ = writeln!(
            sys_line,
            "\x1b[1;35m[SYS]\x1b[0m {} Vol {}{} -> {}ms (q={}) | {:02}:{:02} UTC | KBD:{} \x1b[33merr:{}\x1b[0m",
            get_chime(bc).label(),
            chime_volume(vol),
            if chime_muted(vol) { "M" } else { "/127" },
            rt.boot_duration_5ms,
            boot_time_code(rt.nvram_store.handoff().boot_config),
            rt.rtc_now.hour,
            rt.rtc_now.minute,
            rt.usb.keyboard_count(),
            ferrum_common::drv_ipc::UsbDiagSnapshot::err_tag(diag.last_bind_err_code),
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
            rt.usb.keyboard_count(),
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
        tty::WindowCmdMode::Normal { .. } => {
            ansi.push_str(
                "\x1b[1;33;40m [NORMAL] \x1b[0m\x1b[90m j/k gg/G /suche n/N yy/p :Befehl i Prompt\x1b[0m",
            );
        }
        tty::WindowCmdMode::Command(buf) => {
            let max_buf = max_cols.saturating_sub(2);
            let shown: alloc::string::String = buf.chars().take(max_buf).collect();
            let _ = write!(ansi, "\x1b[1;38;5;222m:\x1b[97m{}\x1b[0m", shown);
            cursor_col = Some(1 + shown.chars().count());
        }
        tty::WindowCmdMode::Search(buf) => {
            let max_buf = max_cols.saturating_sub(2);
            let shown: alloc::string::String = buf.chars().take(max_buf).collect();
            let _ = write!(ansi, "\x1b[1;33m/\x1b[97m{}\x1b[0m", shown);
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
pub(crate) fn draw_console_viewport(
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
    let geom = geometry::compute_console_geometry(
        rt.hud.panel_w,
        rt.hud.panel_h,
        scale,
        fullscreen,
        cell_w,
        cell_h,
    );
    let reserve_cmd_row = !matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Prompt)
        || rt.sessions.vim_status().is_some();
    let scroll_cap = geom
        .visible_rows
        .saturating_sub(if reserve_cmd_row { 2 } else { 1 });

    // Bei Session-Wechsel Smooth-Scroll-Position an die gespeicherte Session angleichen.
    if rt.hud.last_drawn_dir != Some(dir) {
        if let Some(sess) = rt.sessions.get(dir) {
            rt.hud
                .smooth_scroll
                .sync_from_offset(sess.server.scroll_offset());
        }
    }
    let (active_base_row, active_sub_px) = rt.hud.smooth_scroll.visual_row_and_sub_px(cell_h);
    let cur_scroll_px = rt.hud.smooth_scroll.total_scroll_px(cell_h);
    let clip_y_min = geom.console_y0;
    let clip_y_max = geom.console_y0 + scroll_cap * cell_h;

    let (tty_gen, ldisc_rev, prompt_row, max_scroll_rows, cwd_copy, input_copy, cur_char_idx) = {
        let Some(sess) = rt.sessions.get(dir) else {
            return;
        };
        let tty_srv = &sess.server;
        let active_search = rt.sessions.last_search.as_deref();
        let draw_pane = |spr: &mut [u32],
                         pane_srv: &tty::TtySessionServer,
                         pane_geom: geometry::HudViewportGeometry,
                         search_pat: Option<&str>,
                         base_row: usize,
                         sub_px: i32| {
            let want_rows = if sub_px > 0 {
                scroll_cap + 1
            } else {
                scroll_cap
            };
            let (rows, total_vis) =
                pane_srv.collect_visual_rows_window(base_row, want_rows, pane_geom.max_cols);
            let has_leading = sub_px > 0 && rows.len() > scroll_cap;
            for (row_idx, (line, start_char)) in rows.iter().enumerate() {
                let slot_i32 = if has_leading {
                    row_idx as i32 - 1
                } else {
                    row_idx as i32
                };
                let y = pane_geom.console_y0 as i32 + slot_i32 * (cell_h as i32) + sub_px;
                let matched = search_pat
                    .is_some_and(|pat| tty::vim_cmd::smartcase_contains(line.as_str(), pat));
                if matched {
                    let mut hi_s = alloc::string::String::with_capacity(line.as_str().len() + 16);
                    let _ = write!(hi_s, "\x1b[30;43m{}\x1b[0m", line.as_str());
                    let hl_opt = {
                        let mut tmp = tty::TtySessionServer::new();
                        tmp.push_log_str(&hi_s);
                        let x = tmp.iter_window_styled_lines(1).next().cloned();
                        x
                    };
                    if let Some(hl) = hl_opt {
                        atlas.draw_tty_line_slice_clipped(
                            spr,
                            rt.hud.panel_stride_px,
                            rt.hud.panel_w,
                            rt.hud.panel_h,
                            &hl,
                            *start_char,
                            pane_geom.max_cols,
                            pane_geom.body_x,
                            y,
                            clip_y_min,
                            clip_y_max,
                            light,
                            scale,
                        );
                        continue;
                    }
                }
                atlas.draw_tty_line_slice_clipped(
                    spr,
                    rt.hud.panel_stride_px,
                    rt.hud.panel_w,
                    rt.hud.panel_h,
                    line,
                    *start_char,
                    pane_geom.max_cols,
                    pane_geom.body_x,
                    y,
                    clip_y_min,
                    clip_y_max,
                    light,
                    scale,
                );
            }
            (rows.len(), total_vis)
        };

        let spr: &mut [u32] = &mut rt.hud.sprite_overlay_buf;
        let (row_cnt, total_vis) =
            if let Some(peer_dir) = rt.sessions.vsplit_peer.filter(|_| fullscreen) {
                let (left_g, right_g, div_x) = geometry::compute_vsplit_panes(geom, cell_w);
                let left_res = draw_pane(
                    spr,
                    tty_srv,
                    left_g,
                    active_search,
                    active_base_row,
                    active_sub_px,
                );
                for r in 0..geom.visible_rows {
                    let y = geom.console_y0 + r * cell_h;
                    atlas.draw_text(
                        spr,
                        rt.hud.panel_stride_px,
                        rt.hud.panel_w,
                        rt.hud.panel_h,
                        "│",
                        div_x,
                        y,
                        (208, 128, 72),
                        false,
                        light,
                        scale,
                    );
                }
                if let Some(peer_sess) = rt.sessions.get(peer_dir) {
                    let _ = draw_pane(
                        spr,
                        &peer_sess.server,
                        right_g,
                        None,
                        peer_sess.server.scroll_offset(),
                        0,
                    );
                }
                left_res
            } else {
                draw_pane(
                    spr,
                    tty_srv,
                    geom,
                    active_search,
                    active_base_row,
                    active_sub_px,
                )
            };
        let badge_rows = if active_base_row > 0 || active_sub_px > 0 {
            rt.hud.smooth_scroll.rounded_rows().max(1)
        } else {
            0
        };
        if badge_rows > 0 {
            let mut badge_s = alloc::string::String::with_capacity(28);
            let _ = write!(badge_s, "\x1b[1;33;40m[-{}L]\x1b[0m", badge_rows);
            let mut tmp = tty::TtySessionServer::new();
            tmp.push_log_str(&badge_s);
            let badge_line = tmp.iter_window_styled_lines(1).next().cloned();
            if let Some(badge_line) = badge_line {
                let blen = badge_line.char_count();
                let bx = geom.body_x + geom.max_cols.saturating_sub(blen) * cell_w;
                atlas.draw_tty_line_slice(
                    spr,
                    rt.hud.panel_stride_px,
                    rt.hud.panel_w,
                    rt.hud.panel_h,
                    &badge_line,
                    0,
                    blen,
                    bx,
                    geom.console_y0,
                    light,
                    scale,
                );
            }
        }
        let pr = if badge_rows > 0 {
            scroll_cap
        } else {
            row_cnt.min(scroll_cap)
        };
        (
            tty_srv.generation,
            tty_srv.ldisc.revision(),
            pr,
            total_vis.saturating_sub(scroll_cap),
            alloc::string::String::from(sess.cwd.as_str()),
            alloc::string::String::from(tty_srv.ldisc.current_line_str()),
            tty_srv.ldisc.cursor_char_index(),
        )
    };

    let prompt_y = geom.console_y0 + prompt_row * cell_h;
    let (prompt_line, prefix_len, cursor_col) = build_prompt_tty_line(
        boot_info.target,
        &cwd_copy,
        &input_copy,
        cur_char_idx,
        geom.max_cols,
    );
    atlas.draw_tty_line_slice(
        &mut rt.hud.sprite_overlay_buf,
        rt.hud.panel_stride_px,
        rt.hud.panel_w,
        rt.hud.panel_h,
        &prompt_line,
        0,
        geom.max_cols,
        geom.body_x,
        prompt_y,
        light,
        scale,
    );
    if let Some(ref rp) = rt.sessions.last_rprompt {
        let rlen = rp.chars().count();
        if rlen + cursor_col + 2 < geom.max_cols {
            let rx = geom.body_x + geom.max_cols.saturating_sub(rlen) * cell_w;
            atlas.draw_text(
                &mut rt.hud.sprite_overlay_buf,
                rt.hud.panel_stride_px,
                rt.hud.panel_w,
                rt.hud.panel_h,
                rp.as_str(),
                rx,
                prompt_y,
                (148, 152, 164),
                false,
                light,
                scale,
            );
        }
    }

    let mut cur_xy = (geom.body_x + cursor_col * cell_w, prompt_y);
    let rev_prompt = rt
        .sessions
        .get(dir)
        .and_then(|s| s.server.ldisc.rev_search_prompt())
        .map(|(q, _)| alloc::format!("(bck-i-search)`{q}`:"));
    if reserve_cmd_row || rev_prompt.is_some() {
        let cmd_y = geom.console_y0 + geom.visible_rows.saturating_sub(1) * cell_h;
        let rev_status = rev_prompt.as_deref().map(|s| (s, false));
        if let Some((vim_line, vim_cur_col)) = build_vim_row_line(
            &rt.sessions.vim_mode,
            rev_status.or_else(|| rt.sessions.vim_status()),
            geom.max_cols,
        ) {
            atlas.draw_tty_line_slice(
                &mut rt.hud.sprite_overlay_buf,
                rt.hud.panel_stride_px,
                rt.hud.panel_w,
                rt.hud.panel_h,
                &vim_line,
                0,
                geom.max_cols,
                geom.body_x,
                cmd_y,
                light,
                scale,
            );
            if let Some(col) = vim_cur_col {
                cur_xy = (geom.body_x + col * cell_w, cmd_y);
            }
        }
    }

    rt.hud.console_band_y = geom.console_y0;
    rt.hud.console_band_h = geom.band_h;
    rt.hud.console_cols = geom.max_cols;
    rt.hud.console_visible_rows = geom.visible_rows;
    rt.hud.prompt_row_xy = (geom.body_x, prompt_y);
    rt.hud.prompt_prefix_len = prefix_len;
    rt.hud.cursor_panel_xy = cur_xy;
    rt.hud.last_drawn_dir = Some(dir);
    rt.hud.last_drawn_fullscreen = fullscreen;
    rt.hud.last_drawn_tty_gen = tty_gen;
    rt.hud.last_drawn_ldisc_rev = ldisc_rev;
    rt.hud.last_drawn_vim_rev = rt.sessions.vim_rev();
    rt.hud.last_drawn_scroll_px = cur_scroll_px;
    rt.hud.max_scroll_rows = max_scroll_rows;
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
    let diag = rt.usb.diag_snapshot();
    if diag.bind_fail_count == 0 && diag.last_bind_err_code == 0 {
        return;
    }
    let mut line = StackBuf::<160>::new();
    let _ = writeln!(
        line,
        "[USB-ERR] usb-drv.elf bind_fail={} last_err={}",
        diag.bind_fail_count,
        ferrum_common::drv_ipc::UsbDiagSnapshot::err_tag(diag.last_bind_err_code),
    );
    serial_write_str(line.as_str());
    tty_srv.push_log_str(line.as_str());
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
    let geom = geometry::compute_console_geometry(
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
        geom.max_cols,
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
pub(crate) fn render_panel_for_dir(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    backbuffer: &[u32],
    audio_ctx: &mut drivers::audio_client::AudioDriverClient,
    plat: &KernelHalPlatform,
) {
    let fb = &boot_info.framebuffer;
    let fb_h = fb.height as usize;
    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let fullscreen = rt.sessions.is_fullscreen();
    geometry::apply_panel_geometry(boot_info, rt);

    let _ = plat;
    let mut pump_now = || {
        let _ = audio_ctx.pump(8);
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
                    mm::phys_to_virt(rt.anim_state.logo_crab_addr) as *const u32,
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
    glass::stamp_footer_into_sprite(rt, dir, atlas, &light, scale, audio_ctx.is_active());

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
pub(crate) fn render_panel_once(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    audio_ctx: &mut drivers::audio_client::AudioDriverClient,
    plat: &KernelHalPlatform,
    now_tsc: u64,
) {
    let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
    let fb = &boot_info.framebuffer;
    let Some(dir) = rt.sessions.active_dir() else {
        return;
    };
    render_panel_for_dir(boot_info, rt, dir, backbuffer, audio_ctx, plat);
    crate::services::BOOT_STAGE_TIMELINE.lock().record(
        crate::services::BootStage::HudPrebake,
        crate::platform::read_tsc(),
    );

    let was_refresh_in_place = rt.hud.refresh_in_place;
    {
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
            let fb_virt = mm::fb_info_virt(fb);
            hud.prev_panel_rect = unsafe {
                hud.soft_pipe.blit_sprite_rect_2d_ram(
                    &fb_virt,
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
    if was_refresh_in_place {
        crate::hud::transition::release_prev_sprite_if_idle(rt);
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
pub(crate) fn commit_nvram_and_log(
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
    maybe_persist_kernel_boot_log(boot_info, rt);
}

/// Persistiert nach `BootStage::UiSettled` einmalig das reine ASCII-Kernel-Boot-Log
/// `<MODELL>-<YYYYMMDD-HHMMSS>-kernel.log` nach `/var/log/` (SSD-Root) bzw. `/mnt/data/` (USB),
/// oder führt auf Read-Only-Medien einen sauberen, nicht-fatalen Skip aus (`[UX-12]` `#58`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn maybe_persist_kernel_boot_log(boot_info: &BootInfo, rt: &mut KernelRuntimeState) {
    let model = match boot_info.target {
        ferrum_common::HardwareTarget::A1181 => "A1181",
        ferrum_common::HardwareTarget::A1278 => "A1278",
        ferrum_common::HardwareTarget::A1425 => "A1425",
        ferrum_common::HardwareTarget::A1502 => "A1502",
        ferrum_common::HardwareTarget::A1708 => "A1708",
    };
    let mut ts_buf = [0u8; 15];
    let ts_str =
        ferrum_common::format_boot_timestamp_ascii(boot_info.boot_time_packed, &mut ts_buf);

    let mounts = rt.vfs.list_mounts(false);
    let target_dir = if mounts
        .iter()
        .any(|m| m.mountpoint_str() == "/" && m.is_rw != 0)
    {
        Some("/var/log")
    } else if mounts
        .iter()
        .any(|m| m.mountpoint_str() == "/mnt/data" && m.is_rw != 0)
    {
        Some("/mnt/data")
    } else {
        None
    };

    let Some(dir) = target_dir else {
        serial_write_str("[BOOTLOG] skip (no rw mount)\n");
        return;
    };

    let path = alloc::format!("{}/{}-{}-kernel.log", dir, model, ts_str);
    let mut body = alloc::string::String::with_capacity(1024);
    let _ = writeln!(
        body,
        "FerrumOS {} | model={} | abi=v{} | ts={}",
        ferrum_common::FERRUM_VERSION,
        model,
        ferrum_common::FERRUM_BOOT_ABI_VERSION,
        ts_str
    );
    let _ = writeln!(
        body,
        "pre_handoff_ms={} boot_total_ms={} ui_settled_5ms={}",
        boot_info.boot_pre_handoff_ms, rt.boot_duration_raw_ms, rt.boot_duration_5ms
    );
    {
        let tl = crate::services::BOOT_STAGE_TIMELINE.lock();
        for stage in crate::services::BootStage::all() {
            if let Some(us) = tl.stage_us(stage) {
                let _ = writeln!(
                    body,
                    "stage {:<18} {:>7}.{:03} ms",
                    stage.label(),
                    us / 1000,
                    us % 1000
                );
            }
        }
    }

    let mut plat = crate::platform::KernelHalPlatform::new(rt.tsc_hz);
    match rt.vfs.write_file(
        &path,
        body.as_bytes(),
        &mut rt.storage,
        &mut rt.usb,
        &mut plat,
    ) {
        Ok(()) => {
            rt.vfs.sync_all(&mut rt.storage, &mut rt.usb, &mut plat);
            let mut msg = StackBuf::<160>::new();
            let _ = writeln!(msg, "[BOOTLOG] persisted {} ({} B)", path, body.len());
            serial_write_str(msg.as_str());
        }
        Err(_) => {
            serial_write_str("[BOOTLOG] skip (write failed)\n");
        }
    }
}

/// Zeichnet ausschließlich die aktive Prompt-Zeile neu (`< 25 µs`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub(crate) fn redraw_prompt_row_in_place(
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
    glass::blit_sprite_band_to_fb(boot_info, rt, row_scratch, old_y0, cur_sz, old_x0, cur_sz);
    glass::clear_and_restore_sprite_band(boot_info, rt, prompt_y, cell_h, body_x, band_w);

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
    glass::blit_sprite_band_to_fb(boot_info, rt, row_scratch, prompt_y, cell_h, body_x, band_w);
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
pub(crate) fn redraw_console_band_in_place(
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
    glass::blit_sprite_band_to_fb(boot_info, rt, row_scratch, old_y0, cur_sz, old_x0, cur_sz);
    glass::clear_and_restore_sprite_band(boot_info, rt, console_y0, band_h, body_x, band_w);

    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let atlas = active_atlas(rt.sessions.is_fullscreen());
    draw_console_viewport(boot_info, rt, dir, atlas, &light, scale);
    glass::blit_sprite_band_to_fb(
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

/// Richtet einen nicht-blockierenden `watch [ms] <cmd>`-Job für `dir` ein (`[UX-08]`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn start_watch_job(rt: &mut KernelRuntimeState, dir: tty::CompassDir, rest: &str, now_ms: u64) {
    let mut parts = rest.split_whitespace();
    let (interval_ms, cmd_str) = match parts.next() {
        Some(tok) if tok.bytes().all(|b| b.is_ascii_digit()) => {
            let ms = tok.parse::<u64>().unwrap_or(250).max(50);
            let tail = rest.trim_start_matches(tok).trim();
            (ms, tail)
        }
        _ => (250u64, rest.trim()),
    };
    if !cmd_str.is_empty() {
        rt.sessions.watch_job = Some((
            dir,
            crate::tty::manager::WatchJob {
                command: alloc::string::String::from(cmd_str),
                interval_ms,
                next_due_ms: now_ms,
            },
        ));
        if let Some(sess) = rt.sessions.get_mut(dir) {
            sess.server.push_log_str("\x1b]7501;state=working\x07");
            let mut m = StackBuf::<96>::new();
            let _ = writeln!(
                m,
                "[WATCH] {}ms: '{}' (Ctrl+C/q zum Beenden)",
                interval_ms, cmd_str
            );
            sess.server.push_log_str(m.as_str());
        }
    }
    serial_write_str("ferrum> ");
}

/// Führt eine einzelne Pipeline-Stufe vollständig isoliert in Ring 3 (`COMMAND_REGISTRY` +
/// `OP_EXEC_READ_STDIN`) ohne Ring-0-Fallback aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn exec_ring3_pipe_stage(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    dir: tty::CompassDir,
    now_ms: u64,
    raw_stage: &str,
    stdin_bytes: &[u8],
) -> Result<alloc::string::String, alloc::string::String> {
    let trimmed = raw_stage.trim();
    let (verb, stage_args) = match trimmed.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (trimmed, ""),
    };
    if verb.is_empty() {
        return Ok(alloc::string::String::from_utf8_lossy(stdin_bytes).into_owned());
    }
    // Lock-Guard vor dem Ring-3-Aufruf explizit freigeben!
    let reg_cmd = crate::shell::registry::COMMAND_REGISTRY.lock().lookup(verb);
    let Some(reg_cmd) = reg_cmd else {
        return Err(alloc::format!(
            "[PIPE-ERR] unknown Ring-3 filter '{}'\n",
            verb
        ));
    };

    let cwd = alloc::string::String::from(rt.vfs.cwd());
    let Some(sess) = rt.sessions.get_mut(dir) else {
        return Err(alloc::string::String::from(
            "[PIPE-ERR] no active session\n",
        ));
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
        pci_bus: &rt.pci_bus,
        smc_snapshot: &rt.smc_snapshot,
        usb_sub: &mut rt.usb,
        storage: &mut rt.storage,
        vfs: &mut rt.vfs,
        plat,
        sched: &rt.sched,
        input_sys: &mut rt.input,
        now_ms,
        tty_srv: &mut sess.server,
    };

    let run_res = {
        // SAFETY: `ctx` wird erst nach dem Drop von `_guard` wieder berührt.
        let _guard = unsafe { crate::ipc::gateways::ActiveShellContextGuard::enter(&mut ctx) };
        crate::shell::proc_cmds::run_elf_applet_with_stdin(
            reg_cmd.elf_id,
            reg_cmd.applet_idx,
            reg_cmd.effective_caps,
            verb,
            stage_args,
            &cwd,
            stdin_bytes,
            true,
            false,
        )
    };

    match run_res {
        Ok((crate::proc::sched_proc::Ring3RunOutcome::Exited(0), captured, _, _)) => Ok(captured),
        Ok((crate::proc::sched_proc::Ring3RunOutcome::Exited(code), captured, _, _)) => {
            if !captured.is_empty() {
                Err(captured)
            } else {
                Err(alloc::format!(
                    "[PIPE-ERR] '{}' exited with code={}\n",
                    verb,
                    code
                ))
            }
        }
        Ok((crate::proc::sched_proc::Ring3RunOutcome::Faulted(fi), _, _, _)) => {
            Err(alloc::format!(
                "[PIPE-ERR] '{}' isolated Ring-3 fault: vec={} cr2=0x{:X}\n",
                verb,
                fi.vector,
                fi.cr2
            ))
        }
        Ok((crate::proc::sched_proc::Ring3RunOutcome::NotRunnable, _, _, _)) => {
            Err(alloc::format!("[PIPE-ERR] '{}' not runnable\n", verb))
        }
        Err(e) => Err(alloc::format!("[PIPE-ERR] '{}': {}\n", verb, e)),
    }
}

/// Führt Ring-3-Pipeline-Filterstufen (`shellutils.elf`) und optionale Ring-0-Dateiumleitungen
/// (`>`, `>>` auf `/mnt/data`) aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn apply_pipe_and_redirect(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    dir: tty::CompassDir,
    now_ms: u64,
    captured_buf: &str,
    parsed_pipe: &crate::shell::pipe::ParsedPipeline,
) -> i32 {
    let mut filtered = alloc::string::String::from(captured_buf);
    for raw_stage in &parsed_pipe.stages {
        match exec_ring3_pipe_stage(
            boot_info,
            rt,
            plat,
            dir,
            now_ms,
            raw_stage,
            filtered.as_bytes(),
        ) {
            Ok(next_out) => filtered = next_out,
            Err(err_msg) => {
                if let Some(sess) = rt.sessions.get_mut(dir) {
                    serial_write_str(&err_msg);
                    sess.server.push_log_str(&err_msg);
                }
                return 1;
            }
        }
    }
    if let Some(ref redir) = parsed_pipe.redirect {
        let mut payload = alloc::vec::Vec::new();
        let canonical = crate::fs::path::resolve_canonical_path(rt.vfs.cwd(), &redir.path);
        if redir.append {
            let mut existing = alloc::vec![0u8; 64 * 1024];
            if let Ok(n) = rt.vfs.read_file_range(
                &canonical,
                0,
                &mut existing,
                &mut rt.storage,
                &mut rt.usb,
                plat,
            ) {
                payload.extend_from_slice(&existing[..n]);
            }
        }
        payload.extend_from_slice(filtered.as_bytes());
        if canonical == "/boot/efi" || canonical.starts_with("/boot/efi/") {
            if let Some(sess) = rt.sessions.get_mut(dir) {
                sess.server
                    .push_log_str("[PIPE-ERR] /boot/efi is read-only (FAT32)\n");
            }
            return 1;
        }
        if let Err(e) = rt
            .vfs
            .write_file(&canonical, &payload, &mut rt.storage, &mut rt.usb, plat)
        {
            if let Some(sess) = rt.sessions.get_mut(dir) {
                let mut m = StackBuf::<112>::new();
                let _ = writeln!(m, "[PIPE-ERR] {}: {}", canonical, e.as_str());
                sess.server.push_log_str(m.as_str());
            }
            return 1;
        }
    } else if let Some(sess) = rt.sessions.get_mut(dir) {
        serial_write_str(&filtered);
        sess.server.push_log_str(&filtered);
    }
    0
}

/// Führt einen Shell-Befehl aus und leitet die Ausgabe optional über einen heap-allozierten
/// Capture-Server (entlastet den Stack-Frame von `dispatch_shell_line` unter `1.400 B`, `[TD-23]`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn exec_shell_cmd_into_session(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    dir: tty::CompassDir,
    trimmed_base: &str,
    now_ms: u64,
    use_capture: bool,
    captured_buf: &mut alloc::string::String,
) -> Option<crate::shell::ShellAction> {
    let sess = rt.sessions.get_mut(dir)?;
    // Heap-Allokation statt Stack-`Option<TtySessionServer>` (`[TD-23]`).
    let mut sink_srv = if use_capture {
        let layout = core::alloc::Layout::new::<tty::TtySessionServer>();
        let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut tty::TtySessionServer };
        if raw.is_null() {
            alloc::alloc::handle_alloc_error(layout);
        }
        unsafe { tty::TtySessionServer::init_in_place(raw) };
        Some(unsafe { alloc::boxed::Box::from_raw(raw) })
    } else {
        None
    };
    let target_srv = sink_srv.as_deref_mut().unwrap_or(&mut sess.server);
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
        pci_bus: &rt.pci_bus,
        smc_snapshot: &rt.smc_snapshot,
        usb_sub: &mut rt.usb,
        storage: &mut rt.storage,
        vfs: &mut rt.vfs,
        plat,
        sched: &rt.sched,
        input_sys: &mut rt.input,
        now_ms,
        tty_srv: target_srv,
    };
    let res = crate::shell::execute_command(trimmed_base, &mut ctx, |s: &str| {
        if !use_capture {
            serial_write_str(s);
        }
    });
    if let Some(cap) = sink_srv {
        for line in cap.iter_recent_lines(512) {
            captured_buf.push_str(line);
            captured_buf.push('\n');
        }
    }
    Some(res)
}

/// Bereinigt abgezogene USB-Disk-IDs im VFS, zieht fehlende Boot-Mounts nicht-destruktiv nach
/// und synchronisiert das aktive Session-`cwd` (`#[inline(never)]` schützt Caller-Stackframes).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub(crate) fn finish_usb_rescan_mounts(
    rt: &mut KernelRuntimeState,
    detached: &[u32],
) -> (usize, Option<alloc::string::String>) {
    let um = rt.vfs.unmount_disk_ids(detached);
    let remount_log = if um > 0 {
        let log = rt.vfs.ensure_boot_mounts();
        rt.sessions.sync_cwd_from_vfs(rt.vfs.cwd());
        log
    } else {
        None
    };
    (um, remount_log)
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub(crate) fn log_to_serial_and_session(
    rt: &mut KernelRuntimeState,
    dir: tty::CompassDir,
    msg: &str,
) {
    serial_write_str(msg);
    if let Some(sess) = rt.sessions.get_mut(dir) {
        sess.server.push_log_str(msg);
    }
}

/// Führt eine vom Shell-Befehl zurückgelieferte [`crate::shell::ShellAction`] aus (`[TD-23]`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[cold]
#[inline(never)]
fn apply_shell_action(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    dir: tty::CompassDir,
    now_tsc: u64,
    act: crate::shell::ShellAction,
) {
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
        crate::shell::ShellAction::Clear => {
            rt.hud.smooth_scroll.jump_to_bottom();
        }
        crate::shell::ShellAction::RefreshPanel => {
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
        }
        crate::shell::ShellAction::RescanUsb => {
            let total = drivers::usb::rescan_ports(&mut rt.usb, plat);
            let detached =
                drivers::storage::rebind_usb_bot_disks(&mut rt.storage, &mut rt.usb, plat);
            let (um, remount_log) = finish_usb_rescan_mounts(rt, &detached);
            let mut msg = StackBuf::<112>::new();
            let _ = writeln!(
                msg,
                "[USB] rescan: {} dev(s), {} kbd(s), detached_msc={} umount={}\n",
                total,
                rt.usb.keyboard_count(),
                detached.len(),
                um
            );
            log_to_serial_and_session(rt, dir, msg.as_str());
            if let Some(ref rmsg) = remount_log {
                log_to_serial_and_session(rt, dir, rmsg);
            }
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
        }
        crate::shell::ShellAction::Reboot => {
            let _ = crate::ipc::driver_rpc::call_service_words(
                crate::proc::supervisor::ServiceId::Audio,
                ferrum_common::drv_ipc::OP_AUDIO_STOP_FOR_SHUTDOWN,
                [0; 5],
            );
            rt.vfs.sync_all(&mut rt.storage, &mut rt.usb, plat);
            drivers::storage::shutdown_notify_all(&mut rt.storage, &mut rt.usb, plat);
            arch::power::reboot(&rt.acpi_info);
        }
        crate::shell::ShellAction::ConfirmReboot => {
            rt.hud.pending_reboot_confirm = true;
            let prompt = "[INSTALL] Reboot now? (y/n) - mit Enter bestaetigen:\n";
            serial_write_str(prompt);
            if let Some(sess) = rt.sessions.get_mut(dir) {
                sess.server.push_log_str(prompt);
            }
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
        }
        crate::shell::ShellAction::PowerOff => {
            execute_poweroff(rt, plat);
        }
        crate::shell::ShellAction::None => {}
    }
}

/// Führt den kontrollierten ACPI-S5-Shutdown inklusive Audio-Stopp und Storage-Sync aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
fn execute_poweroff(rt: &mut KernelRuntimeState, plat: &mut KernelHalPlatform) {
    let _ = crate::ipc::driver_rpc::call_service_words(
        crate::proc::supervisor::ServiceId::Audio,
        ferrum_common::drv_ipc::OP_AUDIO_STOP_FOR_SHUTDOWN,
        [0; 5],
    );
    rt.vfs.sync_all(&mut rt.storage, &mut rt.usb, plat);
    drivers::storage::shutdown_notify_all(&mut rt.storage, &mut rt.usb, plat);
    arch::power::poweroff(&rt.acpi_info);
}

/// Führt eine abgeschlossene Shell-Befehlszeile für Session `dir` aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub(crate) fn dispatch_shell_line(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    _audio_ctx: &mut drivers::audio_client::AudioDriverClient,
    plat: &mut KernelHalPlatform,
    args: ShellDispatchArgs<'_>,
) {
    let dir = args.dir;
    if rt.hud.pending_reboot_confirm {
        rt.hud.pending_reboot_confirm = false;
        let ans = args.line_str.trim();
        if ans.eq_ignore_ascii_case("y")
            || ans.eq_ignore_ascii_case("yes")
            || ans.eq_ignore_ascii_case("j")
            || ans.eq_ignore_ascii_case("ja")
        {
            apply_shell_action(
                boot_info,
                rt,
                plat,
                dir,
                args.now_tsc,
                crate::shell::ShellAction::Reboot,
            );
            return;
        }
        let msg = "[INSTALL] Reboot uebersprungen (spaeter mit 'reboot' neu starten).\n";
        serial_write_str(msg);
        if let Some(sess) = rt.sessions.get_mut(dir) {
            sess.server.push_log_str(msg);
        }
        rt.hud.refresh_in_place = true;
        rt.hud.panel_rendered_once = false;
        serial_write_str("ferrum> ");
        return;
    }
    let parsed_pipe = crate::shell::pipe::parse_pipeline(args.line_str);
    let trimmed_base = parsed_pipe.base_cmd.trim();

    // `watch [ms] <cmd>` (Default 250 ms, Min 50 ms) setzt OSC 7501 `working` (`[UX-08]`).
    if let Some(rest) = trimmed_base.strip_prefix("watch ") {
        start_watch_job(rt, dir, rest, args.now_ms);
        return;
    }

    let t0_cmd = crate::platform::read_tsc();
    let use_capture = !parsed_pipe.stages.is_empty() || parsed_pipe.redirect.is_some();
    let mut captured_buf = alloc::string::String::new();
    let Some(act) = exec_shell_cmd_into_session(
        boot_info,
        rt,
        plat,
        dir,
        trimmed_base,
        args.now_ms,
        use_capture,
        &mut captured_buf,
    ) else {
        return;
    };
    let elapsed_cyc = crate::platform::read_tsc().wrapping_sub(t0_cmd);
    let exit_code = if use_capture {
        apply_pipe_and_redirect(
            boot_info,
            rt,
            plat,
            dir,
            args.now_ms,
            &captured_buf,
            &parsed_pipe,
        )
    } else {
        0
    };

    rt.sessions.last_rprompt = Some(crate::shell::pipe::format_rprompt(
        exit_code,
        elapsed_cyc,
        rt.tsc_hz,
    ));
    rt.sessions.sync_cwd_from_vfs(rt.vfs.cwd());

    if !matches!(act, crate::shell::ShellAction::None) {
        apply_shell_action(boot_info, rt, plat, dir, args.now_tsc, act);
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
pub(crate) fn execute_vim_cmd(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut drivers::audio_client::AudioDriverClient,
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
        tty::VimCmd::VSplit(peer) => {
            rt.sessions.clear_vim_status();
            let inherit = alloc::string::String::from(rt.sessions.active_cwd());
            let _ = rt.sessions.ensure_session(peer, &inherit);
            rt.sessions.vsplit_peer = Some(peer);
            if !rt.sessions.is_fullscreen() {
                transition::toggle_fullscreen_mode(boot_info, rt, row_scratch);
            }
            let mut msg = StackBuf::<64>::new();
            let _ = write!(msg, "[VSPLIT] peer={}", peer.label());
            rt.sessions
                .set_vim_status(alloc::string::String::from(msg.as_str()), false);
        }
        tty::VimCmd::VClose => {
            rt.sessions.vsplit_peer = None;
            rt.sessions.clear_vim_status();
        }
        tty::VimCmd::YankOut => {
            if let Some(y) = rt
                .sessions
                .active_session()
                .and_then(|s| s.server.last_non_empty_line())
            {
                let len = y.len();
                rt.sessions.set_yank(&y);
                rt.sessions
                    .set_vim_status(alloc::format!("[YANK] {} B copied", len), false);
            }
        }
        tty::VimCmd::Search(pat) => {
            if !pat.is_empty() {
                rt.sessions.last_search = Some(pat.clone());
                let scroll_cap = rt.hud.console_visible_rows.saturating_sub(2).max(1);
                let found = rt.sessions.active_session_mut().and_then(|s| {
                    let off =
                        s.server
                            .find_scrollback_match(&pat, s.server.scroll_offset(), true)?;
                    s.server.scroll_to_offset(off, scroll_cap);
                    Some(off)
                });
                if let Some(off) = found {
                    rt.sessions
                        .set_vim_status(alloc::format!("/{pat} [-{off}L]"), false);
                } else {
                    rt.sessions
                        .set_vim_status(alloc::format!("[SEARCH] not found: {pat}"), true);
                }
            }
        }
        tty::VimCmd::Quit => {
            rt.sessions.clear_vim_status();
            transition::trigger_close_active(boot_info, rt, audio_ctx, plat, now_tsc);
        }
        tty::VimCmd::ToggleFullscreen => {
            rt.sessions.clear_vim_status();
            transition::toggle_fullscreen_mode(boot_info, rt, row_scratch);
        }
        tty::VimCmd::Compass(dir) => {
            rt.sessions.clear_vim_status();
            transition::trigger_compass_dir(boot_info, rt, audio_ctx, plat, now_tsc, dir);
        }
        tty::VimCmd::Hide => {
            rt.sessions.clear_vim_status();
            transition::trigger_hide_active(rt, now_tsc);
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
        tty::VimCmd::SetHexMode(enable) => {
            let msg = if enable {
                "[FETERM] viewport=honeycomb (orient=1 FlatTop)\n"
            } else {
                "[FETERM] viewport=rect (orient=0)\n"
            };
            serial_write_str(msg);
            if let Some(sess) = rt.sessions.active_session_mut() {
                sess.server.push_log_str(msg);
            }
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
pub(crate) fn poll_shell_and_commands(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut drivers::audio_client::AudioDriverClient,
    plat: &mut KernelHalPlatform,
    row_scratch: &mut [u32],
    now_tsc: u64,
    now_ms: u64,
) {
    let scroll_cap = rt.hud.console_visible_rows.saturating_sub(1).max(1);

    // 1. USB-HID-Events: erst Fn+PowerOn-Shutdown (#32), dann Cmd-Shortcuts, Vim-Modus, `ldisc`.
    while let Some(ev) = rt.input.pop_event() {
        if ev.action == crate::input::KeyAction::Release {
            continue;
        }
        if ev.usage == crate::input::HID_USAGE_POWER && ev.action == crate::input::KeyAction::Press
        {
            execute_poweroff(rt, plat);
            continue;
        }
        if ev.modifiers.gui() && !ev.modifiers.ctrl() && !ev.modifiers.alt() {
            if ev.action == crate::input::KeyAction::Press {
                if ev.usage == 0x04 {
                    transition::toggle_fullscreen_mode(boot_info, rt, row_scratch);
                    continue;
                }
                if ev.usage == 0x14 {
                    transition::trigger_close_active(boot_info, rt, audio_ctx, plat, now_tsc);
                    continue;
                }
                if let Some(dir) = tty::CompassDir::from_hid_usage(ev.usage) {
                    transition::trigger_compass_dir(boot_info, rt, audio_ctx, plat, now_tsc, dir);
                    continue;
                }
            }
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

        // Aktiver `watch`-Job kann per Ctrl+C oder `q` sofort beendet werden (`[UX-08]`).
        if rt.sessions.watch_job.is_some()
            && matches!(
                ev.decoded,
                crate::input::DecodedKey::Control(0x03) | crate::input::DecodedKey::Unicode('q')
            )
        {
            if let Some((wdir, _)) = rt.sessions.watch_job.take() {
                if let Some(ws) = rt.sessions.get_mut(wdir) {
                    ws.server
                        .push_log_str("\x1b]7501;state=idle\x07[WATCH] stopped\n");
                }
            }
            continue;
        }

        // Ctrl+Y fügt das globale Cross-Session-Yank-Register direkt in den Prompt ein (`[UX-05]`).
        if matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Prompt)
            && ev.decoded == crate::input::DecodedKey::Control(0x19)
        {
            let text = alloc::string::String::from(rt.sessions.yank());
            if let Some(sess) = rt.sessions.get_mut(active_dir) {
                sess.server.ldisc.paste_str(&text);
            }
            continue;
        }

        if !matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Command(_)) {
            let page_step = scroll_cap.saturating_sub(1).max(1) as f32;
            let cols = rt.hud.console_cols.max(1);
            let max_scroll = rt
                .sessions
                .get(active_dir)
                .map(|s| s.server.total_visual_rows(cols).saturating_sub(scroll_cap))
                .unwrap_or(rt.hud.max_scroll_rows);
            rt.hud.max_scroll_rows = max_scroll;
            let max_s = max_scroll as f32;
            let scrolled = match ev.decoded {
                crate::input::DecodedKey::PageUp => {
                    rt.hud.smooth_scroll.nudge_lines(page_step, max_s);
                    true
                }
                crate::input::DecodedKey::PageDown => {
                    rt.hud.smooth_scroll.nudge_lines(-page_step, max_s);
                    true
                }
                crate::input::DecodedKey::ScrollLineUp => {
                    // Bei Press: sanfter 1-Zeilen-Impuls; beim Gedrückthalten übernimmt
                    // `SmoothScrollPhysics::set_hold_dir(+1)` die kontinuierliche Beschleunigung
                    // bis max. 5 Zeilen/s (kein stotternder 30-Hz-Typematic-Sprung).
                    if ev.action == crate::input::KeyAction::Press {
                        rt.hud.smooth_scroll.nudge_lines(1.0, max_s);
                    }
                    true
                }
                crate::input::DecodedKey::ScrollLineDown => {
                    if ev.action == crate::input::KeyAction::Press {
                        rt.hud.smooth_scroll.nudge_lines(-1.0, max_s);
                    }
                    true
                }
                _ => false,
            };
            if scrolled {
                continue;
            }
        }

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
            tty::VimKeyOutcome::ScrollLines(delta) => {
                let cols = rt.hud.console_cols.max(1);
                let max_s = rt
                    .sessions
                    .get(active_dir)
                    .map(|s| s.server.total_visual_rows(cols).saturating_sub(scroll_cap))
                    .unwrap_or(rt.hud.max_scroll_rows);
                rt.hud.max_scroll_rows = max_s;
                rt.hud.smooth_scroll.nudge_lines(delta as f32, max_s as f32);
                continue;
            }
            tty::VimKeyOutcome::ScrollHalfPage(up) => {
                let half = (scroll_cap / 2).max(1) as f32;
                let cols = rt.hud.console_cols.max(1);
                let max_s = rt
                    .sessions
                    .get(active_dir)
                    .map(|s| s.server.total_visual_rows(cols).saturating_sub(scroll_cap))
                    .unwrap_or(rt.hud.max_scroll_rows);
                rt.hud.max_scroll_rows = max_s;
                let delta = if up { half } else { -half };
                rt.hud.smooth_scroll.nudge_lines(delta, max_s as f32);
                continue;
            }
            tty::VimKeyOutcome::ScrollTop => {
                let cols = rt.hud.console_cols.max(1);
                let max_s = rt
                    .sessions
                    .get(active_dir)
                    .map(|s| s.server.total_visual_rows(cols).saturating_sub(scroll_cap))
                    .unwrap_or(rt.hud.max_scroll_rows);
                rt.hud.max_scroll_rows = max_s;
                rt.hud.smooth_scroll.scroll_to(max_s as f32, max_s as f32);
                continue;
            }
            tty::VimKeyOutcome::ScrollBottom => {
                let max_s = rt.hud.max_scroll_rows as f32;
                rt.hud.smooth_scroll.scroll_to(0.0, max_s);
                continue;
            }
            tty::VimKeyOutcome::SearchNext(older) => {
                if let Some(pat) = rt.sessions.last_search.clone() {
                    let found = rt.sessions.get_mut(active_dir).and_then(|s| {
                        let off = s.server.find_scrollback_match(
                            &pat,
                            s.server.scroll_offset(),
                            older,
                        )?;
                        s.server.scroll_to_offset(off, scroll_cap);
                        Some(off)
                    });
                    if let Some(off) = found {
                        let max_s = rt.hud.max_scroll_rows.max(off) as f32;
                        rt.hud.smooth_scroll.scroll_to(off as f32, max_s);
                        rt.sessions
                            .set_vim_status(alloc::format!("/{pat} [-{off}L]"), false);
                    }
                }
                continue;
            }
            tty::VimKeyOutcome::YankLine => {
                if let Some(y) = rt
                    .sessions
                    .get(active_dir)
                    .and_then(|s| s.server.last_non_empty_line())
                {
                    let len = y.len();
                    rt.sessions.set_yank(&y);
                    rt.sessions
                        .set_vim_status(alloc::format!("[YANK] {} B", len), false);
                }
                continue;
            }
            tty::VimKeyOutcome::PasteYank => {
                let text = alloc::string::String::from(rt.sessions.yank());
                if let Some(sess) = rt.sessions.get_mut(active_dir) {
                    sess.server.ldisc.paste_str(&text);
                }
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
                _ => {
                    tty_srv.reset_scroll();
                    rt.hud.smooth_scroll.jump_to_bottom();
                }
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
                    rt.hud.smooth_scroll.jump_to_bottom();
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
                boot_info,
                rt,
                audio_ctx,
                plat,
                ShellDispatchArgs {
                    now_tsc,
                    now_ms,
                    dir: active_dir,
                    line_str: &line_str,
                },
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
                _ => {
                    rt.sessions.bump_vim_rev();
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
                        boot_info,
                        rt,
                        audio_ctx,
                        plat,
                        ShellDispatchArgs {
                            now_tsc,
                            now_ms,
                            dir,
                            line_str: &line_str,
                        },
                    );
                } else {
                    let _ = rt.com1_fallback_ldisc.take_line();
                    serial_write_str("[TTY] No active session (use Cmd+E or ESC:north)\nferrum> ");
                }
            }
        }
    }
}
