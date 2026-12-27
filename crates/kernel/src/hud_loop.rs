//! Phase-C-HUD-Hauptschleife, Panel-Renderer, Magnet-Slide-In, Shell-Polling,
//! PCI-IRQ-Drain (`PCI_IRQ_PENDING`) und 10-Hz-Telemetrie-Footer.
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
    cos_2pi_01, render_ember_cursor_argb, render_rusty_forge_frame, render_smoked_paper_glass,
};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::{LightingRig, SPRITE_DEFAULT_COLOR_KEY};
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
use crate::platform::{read_tsc, serial_write_str, KernelHalPlatform};
use crate::runtime::KernelRuntimeState;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::runtime::{
    select_lighting_rig, StackBuf, CURSOR_PLANE_BUF, GLYPH_ATLAS, ROW_SCRATCH_BUF,
};
use crate::tty;

/// Dauer der sanften Ausblend-Transition nach den echten Bootsteps (ms).
pub(crate) const FADE_OUT_DURATION_MS: u64 = 250;

/// Zeichnet die kompakte `[SYS]`-Statuszeile, das 3-zeilige Live-Scrollback-Konsolenband
/// sowie den aktiven Shell-Prompt in `spr` (ausgelagert aus `render_panel_once`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn draw_status_and_prompt(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    atlas: &graphics::atlas::GlyphAtlas,
    light: &LightingRig,
    scale: f32,
    tty_srv: &tty::TtySessionServer,
) {
    let hud = &mut rt.hud;
    let spr: &mut [u32] = &mut hud.sprite_overlay_buf;
    let cell_w = graphics::atlas::CELL_W;
    let cell_h = graphics::atlas::CELL_H;
    let body_x = ((11.5 * scale) as usize) + (24.0 * scale) as usize;
    let sys_y = ((11.5 * scale) as usize)
        + (54.0 * scale) as usize
        + (24.0 * scale) as usize
        + (224.0 * scale) as usize
        + (26.0 * scale) as usize
        + (180.0 * scale) as usize
        + (9.0 * scale) as usize;
    let row_gap = cell_h;

    let mut sys_line = alloc::string::String::with_capacity(112);
    let bc = boot_info.nvram.boot_config;
    let vol = boot_info.nvram.chime_volume;
    if let Some(err) = rt.usb.last_bind_err {
        let _ = write!(
            sys_line,
            "{} Vol {}{} -> {}ms (q={}) | {:02}:{:02} UTC | KBD:{} err:{:?}",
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
        let _ = write!(
            sys_line,
            "{} Vol {}{} -> {}ms (q={}) | {:02}:{:02} UTC | KBD:{} act",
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
    let tag = "[SYS] ";
    atlas.draw_text(
        spr,
        hud.panel_stride_px,
        hud.panel_w,
        hud.panel_h,
        tag,
        body_x,
        sys_y,
        (0xD8, 0xA8, 0xFF),
        true,
        light,
        scale,
    );
    atlas.draw_text(
        spr,
        hud.panel_stride_px,
        hud.panel_w,
        hud.panel_h,
        sys_line.as_str(),
        body_x + tag.len() * cell_w,
        sys_y,
        (0xD8, 0xDF, 0xE8),
        false,
        light,
        scale,
    );
    hud.nvram_row_xy = (body_x, sys_y);

    // 3 sichtbare Scrollback-Zeilen + 1 aktive Prompt-Zeile.
    let console_y0 = sys_y + row_gap + (6.0 * scale) as usize;
    let max_cols = hud
        .panel_w
        .saturating_sub(body_x * 2)
        .checked_div(cell_w)
        .unwrap_or(60);
    for (lines_drawn, line) in tty_srv.iter_recent_lines(3).enumerate() {
        let y = console_y0 + lines_drawn * row_gap;
        let shown: alloc::string::String = line.chars().take(max_cols).collect();
        atlas.draw_text(
            spr,
            hud.panel_stride_px,
            hud.panel_w,
            hud.panel_h,
            shown.as_str(),
            body_x,
            y,
            (0xA8, 0xC6, 0xE8),
            false,
            light,
            scale,
        );
    }

    let prompt_y = console_y0 + 3 * row_gap;
    let prompt_user = match boot_info.target {
        HardwareTarget::A1181 => "ferrum@a1181",
        HardwareTarget::A1425 => "ferrum@a1425",
        HardwareTarget::A1502 => "ferrum@a1502",
        _ => "ferrum@a1278",
    };
    let cwd_compact = crate::fs::path::compact_prompt_path(rt.vfs.cwd(), 26);
    let mut prompt_sep = alloc::string::String::with_capacity(cwd_compact.len() + 4);
    prompt_sep.push(' ');
    prompt_sep.push_str(&cwd_compact);
    prompt_sep.push_str(" > ");
    let prefix_len = prompt_user.len() + prompt_sep.chars().count();
    atlas.draw_text(
        spr,
        hud.panel_stride_px,
        hud.panel_w,
        hud.panel_h,
        prompt_user,
        body_x,
        prompt_y,
        (0x78, 0xE8, 0xA8),
        true,
        light,
        scale,
    );
    atlas.draw_text(
        spr,
        hud.panel_stride_px,
        hud.panel_w,
        hud.panel_h,
        prompt_sep.as_str(),
        body_x + prompt_user.len() * cell_w,
        prompt_y,
        (0xFF, 0xB8, 0x70),
        false,
        light,
        scale,
    );
    let input_str = tty_srv.ldisc.current_line_str();
    let max_input_cols = max_cols.saturating_sub(prefix_len + 1).max(1);
    let cur_col = tty_srv.ldisc.cursor_char_index();
    let win_start = cur_col.saturating_sub(max_input_cols.saturating_sub(1));
    let visible_input: alloc::string::String = input_str
        .chars()
        .skip(win_start)
        .take(max_input_cols)
        .collect();
    if !visible_input.is_empty() {
        let first_word = input_str.split_whitespace().next().unwrap_or("");
        let cmd_color = if crate::shell::completion::is_known_command(first_word) {
            (0x78, 0xE8, 0xA8)
        } else {
            (0xFF, 0xB8, 0x70)
        };
        let split_col = if win_start == 0 {
            let lead_ws = visible_input
                .chars()
                .take_while(|c| c.is_whitespace())
                .count();
            let word_chars = first_word.chars().count();
            (lead_ws + word_chars).min(visible_input.chars().count())
        } else {
            0
        };
        if split_col > 0 {
            let cmd_part: alloc::string::String = visible_input.chars().take(split_col).collect();
            let rest_part: alloc::string::String = visible_input.chars().skip(split_col).collect();
            atlas.draw_text(
                spr,
                hud.panel_stride_px,
                hud.panel_w,
                hud.panel_h,
                cmd_part.as_str(),
                body_x + prefix_len * cell_w,
                prompt_y,
                cmd_color,
                false,
                light,
                scale,
            );
            if !rest_part.is_empty() {
                atlas.draw_text(
                    spr,
                    hud.panel_stride_px,
                    hud.panel_w,
                    hud.panel_h,
                    rest_part.as_str(),
                    body_x + (prefix_len + split_col) * cell_w,
                    prompt_y,
                    (0xF0, 0xF4, 0xF8),
                    false,
                    light,
                    scale,
                );
            }
        } else {
            atlas.draw_text(
                spr,
                hud.panel_stride_px,
                hud.panel_w,
                hud.panel_h,
                visible_input.as_str(),
                body_x + prefix_len * cell_w,
                prompt_y,
                (0xF0, 0xF4, 0xF8),
                false,
                light,
                scale,
            );
        }
    }

    hud.console_band_y = console_y0;
    hud.console_band_h = 4 * row_gap;
    hud.prompt_row_xy = (body_x, prompt_y);
    hud.prompt_prefix_len = prefix_len;
    hud.cursor_panel_xy = (
        body_x + (prefix_len + cur_col.saturating_sub(win_start)) * cell_w,
        prompt_y,
    );
    hud.last_drawn_tty_gen = tty_srv.generation;
    hud.last_drawn_ldisc_rev = tty_srv.ldisc.revision();
}

/// Gibt bei fehlgeschlagenen USB-Ports oder fehlender Tastatur automatisch eine ungekürzte
/// (~120 Zeichen breite) First-Error-Diagnosezeile in das sichtbare 3-Zeilen-Konsolenband aus.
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

/// Rendert das komplette „Forge Glass“-Panel einmalig in `hud.sprite_overlay_buf`.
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
    tty_srv: &mut tty::TtySessionServer,
) {
    let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
    let fb = &boot_info.framebuffer;
    let fb_h = fb.height as usize;
    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };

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
    render_rusty_forge_frame(
        &mut rt.hud.sprite_overlay_buf,
        rt.hud.panel_stride_px,
        rt.hud.panel_w,
        rt.hud.panel_h,
        rt.hud.panel_corner_r,
        scale,
        &light,
    );
    pump_now();

    let atlas = unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS) };
    atlas.bake_ascii_with_pump(scale, &mut pump_now);
    pump_now();

    let crab_w = rt.anim_state.logo_sprite_w as usize;
    let crab_h = rt.anim_state.logo_sprite_h as usize;
    let crab_slice: &[u32] = if rt.anim_state.logo_crab_addr != 0 && crab_w > 0 && crab_h > 0 {
        unsafe {
            core::slice::from_raw_parts(rt.anim_state.logo_crab_addr as *const u32, crab_w * crab_h)
        }
    } else {
        &[]
    };

    let memmap = unsafe { graphics::diag::MemoryMapSummary::from_boot_info(boot_info) };
    rt.last_memmap = memmap;
    let mm_kpi = mm::kpi_snapshot();
    rt.hud.usable_ram_mib = mm::buddy::BuddyStats::pages_to_mib(mm_kpi.buddy.free_pages());
    {
        let mut mm_msg = StackBuf::<112>::new();
        let _ = writeln!(
            mm_msg,
            "[MEMMAP] total={} MiB usable={} MiB descriptors={} | buddy_free={} MiB",
            graphics::diag::MemoryMapSummary::pages_to_mib(memmap.total_pages),
            graphics::diag::MemoryMapSummary::pages_to_mib(memmap.usable_pages),
            memmap.descriptors,
            rt.hud.usable_ram_mib
        );
        serial_write_str(mm_msg.as_str());
        tty_srv.push_log_str(mm_msg.as_str());
    }
    push_usb_fail_diag_if_any(rt, tty_srv);

    {
        let mut canvas = graphics::HudCanvas {
            atlas,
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
        );
        pump_now();
        graphics::diag::render_split_cards(
            &mut canvas,
            boot_info,
            &rt.hud.gpu_info,
            &memmap,
            &mm_kpi,
        );
        pump_now();
        graphics::diag::render_pci_usb_cards(
            &mut canvas,
            &rt.pci_devs,
            rt.pci_used_ecam,
            &rt.usb,
            &rt.storage,
        );
        pump_now();
    }

    draw_status_and_prompt(boot_info, rt, atlas, &light, scale, tty_srv);

    let hud = &mut rt.hud;
    let spr: &mut [u32] = &mut hud.sprite_overlay_buf;
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for &px in spr.iter().step_by(8) {
        h ^= px as u64;
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    hud.sprite_hash_at_lock = h;

    if hud.refresh_in_place {
        hud.refresh_in_place = false;
        hud.slide_spring.settled = true;
        hud.soft_pipe.state.sprite.enabled = true;
        hud.soft_pipe.state.sprite.pos_y = hud.panel_y_target as i32;
        hud.soft_pipe.state.sprite.height = hud.panel_h;
        hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
        unsafe {
            hud.soft_pipe.blit_sprite_panel_ram(
                fb,
                backbuffer,
                spr,
                row_scratch,
                hud.prev_panel_vis.0,
                hud.prev_panel_vis.1,
            );
            ferrum_hal::framebuf::flush_wc();
        }
        hud.prev_panel_vis = (hud.panel_y_target, hud.panel_y_target + hud.panel_h);
    } else {
        hud.slide_spring.reset();
        hud.last_slide_tsc = now_tsc;
        let _ = core::ptr::addr_of!(CURSOR_PLANE_BUF);
        let mut s_msg = StackBuf::<160>::new();
        let _ = writeln!(
            s_msg,
            "[SLIDE] start panel={}x{} target_y={} r={} | [LIGHT] {:02}:{:02} mode={}",
            hud.panel_w,
            hud.panel_h,
            hud.panel_y_target,
            hud.panel_corner_r as u32,
            rt.rtc_now.hour,
            rt.rtc_now.minute,
            light.mode_label()
        );
        serial_write_str(s_msg.as_str());
    }
}

/// Schreibt nach dem Einrasten des Panels einmalig `BootConfig` (mit Wear-Leveling)
/// ins NVRAM und aktualisiert die einzelne `[NVRAM]`-Zeile in-place.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn commit_nvram_and_update_row(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    row_scratch: &mut [u32],
    now_tsc: u64,
    fade_elapsed_ms: u64,
) {
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let fb_ptr = fb.base as *mut u32;
    let stride = fb.stride as usize;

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

    let hud = &mut rt.hud;
    if hud.nvram_row_xy.1 == 0 {
        return;
    }
    let spr: &mut [u32] = &mut hud.sprite_overlay_buf;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let bezel_px = (11.5 * scale) as usize;
    let row_x = hud.nvram_row_xy.0;
    let row_y = hud.nvram_row_xy.1;
    let row_h = (graphics::atlas::CELL_H + 4).min(hud.panel_h.saturating_sub(row_y));
    let row_w = hud
        .panel_w
        .saturating_sub(bezel_px + 2)
        .saturating_sub(row_x);
    if row_w == 0 || row_h == 0 {
        return;
    }

    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    for dy in 0..row_h {
        let py = row_y + dy;
        let bb_y = (hud.panel_y_target + py).min(fb_h - 1);
        let bb_row = bb_y * fb_w;
        let spr_row = py * hud.panel_stride_px;
        for dx in 0..row_w {
            let px = row_x + dx;
            let bb_x = (hud.panel_x + px).min(fb_w - 1);
            let bb_px = backbuffer[bb_row + bb_x];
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
            let gr = ferrum_hal::gpu::shaders::paper_grain_i32(px, py);
            let r = (((9 * 214 + br * 41 + 128) >> 8) + gr).clamp(0, 255) as u32;
            let g = (((12 * 214 + bg_g * 41 + 128) >> 8) + gr).clamp(0, 255) as u32;
            let b = (((18 * 214 + bb_b * 41 + 128) >> 8) + gr).clamp(0, 255) as u32;
            let mut p = (r << 16) | (g << 8) | b;
            if p == key_rgb {
                p ^= 1;
            }
            spr[spr_row + px] = p;
        }
    }

    let mut nvram_line = StackBuf::<96>::new();
    let bc = boot_info.nvram.boot_config;
    let vol = boot_info.nvram.chime_volume;
    let _ = write!(
        nvram_line,
        "{} Vol {}{} | est ",
        get_chime(bc).label(),
        chime_volume(vol),
        if chime_muted(vol) { " (mute)" } else { "/127" },
    );
    if let Some(est_ms) = decode_boot_time_ms(bc) {
        let _ = write!(nvram_line, "{}ms", est_ms);
    } else {
        let _ = write!(nvram_line, "unknown");
    }
    let _ = write!(
        nvram_line,
        " -> boot {}ms (q={})",
        rt.boot_duration_5ms,
        boot_time_code(rt.nvram_store.handoff().boot_config)
    );
    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, hud.light_override);
    let atlas = unsafe { &(*core::ptr::addr_of!(GLYPH_ATLAS)) };
    let tag = "[NVRAM] ";
    atlas.draw_text(
        spr,
        hud.panel_stride_px,
        hud.panel_w,
        hud.panel_h,
        tag,
        row_x,
        row_y,
        (0xD8, 0xA8, 0xFF),
        true,
        &light,
        scale,
    );
    atlas.draw_text(
        spr,
        hud.panel_stride_px,
        hud.panel_w,
        hud.panel_h,
        nvram_line.as_str(),
        row_x + tag.len() * graphics::atlas::CELL_W,
        row_y,
        (0xD8, 0xDF, 0xE8),
        false,
        &light,
        scale,
    );
    for dy in 0..row_h {
        let py = row_y + dy;
        let sy = hud.panel_y_target + py;
        if sy >= fb_h {
            break;
        }
        let spr_row = py * hud.panel_stride_px + row_x;
        let dst = unsafe { fb_ptr.add(sy * stride + hud.panel_x + row_x) };
        if fb.format == ferrum_common::PixelFormat::Bgr {
            unsafe {
                ferrum_hal::framebuf::blit_span_nt(dst, spr.as_ptr().add(spr_row), row_w);
            }
        } else {
            for dx in 0..row_w {
                let p = spr[spr_row + dx];
                row_scratch[dx] = ferrum_common::pixel::pack_rgb(
                    fb,
                    ((p >> 16) & 0xFF) as u8,
                    ((p >> 8) & 0xFF) as u8,
                    (p & 0xFF) as u8,
                );
            }
            unsafe {
                ferrum_hal::framebuf::blit_span_nt(dst, row_scratch.as_ptr(), row_w);
            }
        }
    }
    ferrum_hal::framebuf::flush_wc();

    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for &px in spr.iter().step_by(8) {
        h ^= px as u64;
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    hud.sprite_hash_at_lock = h;
}

/// Führt einen Schritt der Magnet-Slide-In-Animation aus und triggert beim Einrasten
/// den einmaligen NVRAM-Bootzeit-Commit.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn step_slide_and_commit_nvram(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    row_scratch: &mut [u32],
    now_tsc: u64,
    fade_elapsed_ms: u64,
) {
    let fb = &boot_info.framebuffer;
    let fb_h = fb.height as usize;
    let tsc_hz = rt.tsc_hz;
    let hud = &mut rt.hud;
    let spr: &mut [u32] = &mut hud.sprite_overlay_buf;

    let dt_s = if tsc_hz > 0 && hud.last_slide_tsc != 0 {
        let ticks = now_tsc.wrapping_sub(hud.last_slide_tsc);
        (ticks as f64 / tsc_hz as f64) as f32
    } else {
        0.016
    };
    hud.last_slide_tsc = now_tsc;
    let y_cur = hud.slide_spring.step_dt(dt_s);
    if y_cur > hud.slide_max_y {
        hud.slide_max_y = y_cur;
    }

    if y_cur < 0 {
        let clip_top = (-y_cur) as usize;
        if clip_top >= hud.panel_h {
            hud.soft_pipe.state.sprite.enabled = false;
        } else {
            hud.soft_pipe.state.sprite.enabled = true;
            hud.soft_pipe.state.sprite.pos_y = 0;
            hud.soft_pipe.state.sprite.height = hud.panel_h - clip_top;
            hud.soft_pipe.state.sprite.lin_offset_bytes = clip_top * hud.panel_stride_px * 4;
        }
    } else {
        hud.soft_pipe.state.sprite.enabled = true;
        hud.soft_pipe.state.sprite.pos_y = y_cur;
        hud.soft_pipe.state.sprite.height = hud.panel_h;
        hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
    }

    let cur_y0 = if hud.soft_pipe.state.sprite.enabled {
        hud.soft_pipe.state.sprite.pos_y.max(0) as usize
    } else {
        0
    };
    let cur_y1 = if hud.soft_pipe.state.sprite.enabled {
        (cur_y0 + hud.soft_pipe.state.sprite.height).min(fb_h)
    } else {
        0
    };

    unsafe {
        hud.soft_pipe.blit_sprite_panel_ram(
            fb,
            backbuffer,
            spr,
            row_scratch,
            hud.prev_panel_vis.0,
            hud.prev_panel_vis.1,
        );
        ferrum_hal::framebuf::flush_wc();
    }
    hud.prev_panel_vis = (cur_y0, cur_y1);

    if hud.slide_spring.settled && !hud.logged_slide_locked {
        hud.logged_slide_locked = true;
        let slide_max_y = hud.slide_max_y;
        let slide_elapsed_ms = (hud.slide_spring.elapsed_s * 1000.0) as u32;
        if rt.boot_duration_raw_ms == 0 {
            commit_nvram_and_update_row(
                boot_info,
                rt,
                backbuffer,
                row_scratch,
                now_tsc,
                fade_elapsed_ms,
            );
        }
        let mut lock_msg = StackBuf::<112>::new();
        let _ = writeln!(
            lock_msg,
            "[SLIDE] locked y={} max_overshoot_y={} elapsed_ms={}",
            y_cur, slide_max_y, slide_elapsed_ms
        );
        serial_write_str(lock_msg.as_str());
        serial_write_str("[SHELL] Ready on COM1 (type 'help')\nferrum> ");
    }
}

/// Restauriert einen horizontalen Streifen `(y0..y0+h)` des Panels in `sprite_overlay_buf`
/// über Smoked-Paper-Glass aus `backbuffer` und blittet ihn zeilenweise ins VRAM.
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
            let bg = backbuffer[brow + sx];
            let r = ((bg >> 16) & 0xFF) as u8;
            let g = ((bg >> 8) & 0xFF) as u8;
            let b = (bg & 0xFF) as u8;
            let nr = ((r as u16 * 56) / 100 + 8).min(255) as u8;
            let ng = ((g as u16 * 56) / 100 + 11).min(255) as u8;
            let nb = ((b as u16 * 56) / 100 + 16).min(255) as u8;
            hud.sprite_overlay_buf[srow + lx] =
                ((nr as u32) << 16) | ((ng as u32) << 8) | (nb as u32);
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

/// Zeichnet ausschließlich die aktive Prompt-Zeile neu (`< 25 µs`), ohne das restliche Panel
/// anzufassen. Der alte Cursor-Glow wird automatisch mitbereinigt.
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
    tty_srv: &tty::TtySessionServer,
    row_scratch: &mut [u32],
) {
    let fb_h = boot_info.framebuffer.height as usize;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let cell_w = graphics::atlas::CELL_W;
    let cell_h = graphics::atlas::CELL_H;
    let (body_x, prompt_y) = rt.hud.prompt_row_xy;
    if prompt_y == 0 || rt.hud.panel_w <= body_x * 2 {
        return;
    }
    let band_w = rt.hud.panel_w - body_x * 2;
    let old_cur_xy = rt.hud.cursor_panel_xy;
    let cur_sz = if fb_h >= 1200 { 128usize } else { 64usize };

    // Altes Cursor-Rechteck (überragt ggf. vertikal leicht die Prompt-Zeile) sauber zurücksetzen.
    let old_x0 = old_cur_xy.0.saturating_sub(cur_sz / 2);
    let old_y0 = old_cur_xy.1.saturating_sub(cur_sz / 2);
    blit_sprite_band_to_fb(boot_info, rt, row_scratch, old_y0, cur_sz, old_x0, cur_sz);

    clear_and_restore_sprite_band(boot_info, rt, prompt_y, cell_h, body_x, band_w);

    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let atlas = unsafe { &(*core::ptr::addr_of!(GLYPH_ATLAS)) };
    let prompt_user = match boot_info.target {
        HardwareTarget::A1181 => "ferrum@a1181",
        HardwareTarget::A1425 => "ferrum@a1425",
        HardwareTarget::A1502 => "ferrum@a1502",
        _ => "ferrum@a1278",
    };
    let cwd_compact = crate::fs::path::compact_prompt_path(rt.vfs.cwd(), 26);
    let mut prompt_sep = alloc::string::String::with_capacity(cwd_compact.len() + 4);
    prompt_sep.push(' ');
    prompt_sep.push_str(&cwd_compact);
    prompt_sep.push_str(" > ");
    let prefix_len = prompt_user.len() + prompt_sep.chars().count();
    atlas.draw_text(
        &mut rt.hud.sprite_overlay_buf,
        rt.hud.panel_stride_px,
        rt.hud.panel_w,
        rt.hud.panel_h,
        prompt_user,
        body_x,
        prompt_y,
        (0x78, 0xE8, 0xA8),
        true,
        &light,
        scale,
    );
    atlas.draw_text(
        &mut rt.hud.sprite_overlay_buf,
        rt.hud.panel_stride_px,
        rt.hud.panel_w,
        rt.hud.panel_h,
        prompt_sep.as_str(),
        body_x + prompt_user.len() * cell_w,
        prompt_y,
        (0xFF, 0xB8, 0x70),
        false,
        &light,
        scale,
    );
    let max_cols = band_w / cell_w;
    let max_input_cols = max_cols.saturating_sub(prefix_len + 1).max(1);
    let input_str = tty_srv.ldisc.current_line_str();
    let cur_col = tty_srv.ldisc.cursor_char_index();
    let win_start = cur_col.saturating_sub(max_input_cols.saturating_sub(1));
    let visible_input: alloc::string::String = input_str
        .chars()
        .skip(win_start)
        .take(max_input_cols)
        .collect();
    if !visible_input.is_empty() {
        let first_word = input_str.split_whitespace().next().unwrap_or("");
        let cmd_color = if crate::shell::completion::is_known_command(first_word) {
            (0x78, 0xE8, 0xA8)
        } else {
            (0xFF, 0xB8, 0x70)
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
            atlas.draw_text(
                &mut rt.hud.sprite_overlay_buf,
                rt.hud.panel_stride_px,
                rt.hud.panel_w,
                rt.hud.panel_h,
                cmd_part.as_str(),
                body_x + prefix_len * cell_w,
                prompt_y,
                cmd_color,
                false,
                &light,
                scale,
            );
            if !rest_part.is_empty() {
                atlas.draw_text(
                    &mut rt.hud.sprite_overlay_buf,
                    rt.hud.panel_stride_px,
                    rt.hud.panel_w,
                    rt.hud.panel_h,
                    rest_part.as_str(),
                    body_x + (prefix_len + split_col) * cell_w,
                    prompt_y,
                    (0xF0, 0xF4, 0xF8),
                    false,
                    &light,
                    scale,
                );
            }
        } else {
            atlas.draw_text(
                &mut rt.hud.sprite_overlay_buf,
                rt.hud.panel_stride_px,
                rt.hud.panel_w,
                rt.hud.panel_h,
                visible_input.as_str(),
                body_x + prefix_len * cell_w,
                prompt_y,
                (0xF0, 0xF4, 0xF8),
                false,
                &light,
                scale,
            );
        }
    }
    rt.hud.cursor_panel_xy = (
        body_x + (prefix_len + cur_col.saturating_sub(win_start)) * cell_w,
        prompt_y,
    );
    rt.hud.last_drawn_ldisc_rev = tty_srv.ldisc.revision();
    blit_sprite_band_to_fb(boot_info, rt, row_scratch, prompt_y, cell_h, body_x, band_w);
}

/// Zeichnet die 3 sichtbaren Scrollback-Zeilen + aktive Prompt-Zeile neu (`< 95 µs`).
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
    tty_srv: &tty::TtySessionServer,
    row_scratch: &mut [u32],
) {
    let fb_h = boot_info.framebuffer.height as usize;
    let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
    let cell_w = graphics::atlas::CELL_W;
    let cell_h = graphics::atlas::CELL_H;
    let body_x = rt.hud.prompt_row_xy.0;
    let console_y0 = rt.hud.console_band_y;
    let band_h = rt.hud.console_band_h;
    if console_y0 == 0 || band_h == 0 || rt.hud.panel_w <= body_x * 2 {
        return;
    }
    let band_w = rt.hud.panel_w - body_x * 2;
    let row_gap = cell_h;
    let max_cols = band_w / cell_w;

    clear_and_restore_sprite_band(boot_info, rt, console_y0, band_h, body_x, band_w);

    let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
    let atlas = unsafe { &(*core::ptr::addr_of!(GLYPH_ATLAS)) };
    for (lines_drawn, line) in tty_srv.iter_window_lines(3).enumerate() {
        let y = console_y0 + lines_drawn * row_gap;
        let shown: alloc::string::String = line.chars().take(max_cols).collect();
        atlas.draw_text(
            &mut rt.hud.sprite_overlay_buf,
            rt.hud.panel_stride_px,
            rt.hud.panel_w,
            rt.hud.panel_h,
            shown.as_str(),
            body_x,
            y,
            (0xA8, 0xC6, 0xE8),
            false,
            &light,
            scale,
        );
    }
    if tty_srv.scroll_offset() > 0 {
        let mut badge = StackBuf::<16>::new();
        let _ = write!(badge, "[-{}L]", tty_srv.scroll_offset());
        let bx = body_x + max_cols.saturating_sub(badge.as_str().len()) * cell_w;
        atlas.draw_text(
            &mut rt.hud.sprite_overlay_buf,
            rt.hud.panel_stride_px,
            rt.hud.panel_w,
            rt.hud.panel_h,
            badge.as_str(),
            bx,
            console_y0,
            (0xFF, 0xB8, 0x70),
            true,
            &light,
            scale,
        );
    }
    blit_sprite_band_to_fb(
        boot_info,
        rt,
        row_scratch,
        console_y0,
        3 * row_gap,
        body_x,
        band_w,
    );
    rt.hud.last_drawn_tty_gen = tty_srv.generation;
    redraw_prompt_row_in_place(boot_info, rt, tty_srv, row_scratch);
}

/// Führt eine abgeschlossene Shell-Befehlszeile zentral aus (geteilt von USB-HID & COM1).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn dispatch_shell_line(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    now_tsc: u64,
    now_ms: u64,
    tty_srv: &mut tty::TtySessionServer,
    line_str: &str,
) {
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
        tty_srv,
    };
    let act = crate::shell::execute_command(line_str, &mut ctx, serial_write_str);
    match act {
        crate::shell::ShellAction::ReplaySlide => {
            rt.hud.slide_spring.reset();
            rt.hud.prev_panel_vis = (0, 0);
            rt.hud.logged_slide_locked = false;
            rt.hud.last_slide_tsc = now_tsc;
        }
        crate::shell::ShellAction::SetLightOverride(ov) => {
            rt.hud.light_override = ov;
            rt.hud.panel_rendered_once = false;
        }
        crate::shell::ShellAction::SetFpsMode(m) => {
            rt.hud.fps_mode = m;
            rt.next_deadline_tsc = 0;
        }
        crate::shell::ShellAction::Clear | crate::shell::ShellAction::RefreshPanel => {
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
            tty_srv.push_log_str(msg.as_str());
            rt.hud.refresh_in_place = true;
            rt.hud.panel_rendered_once = false;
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

/// Pollt nicht-blockierend USB-HID-Events und COM1-Eingaben und führt fertige Shell-Kommandos aus.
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
    plat: &mut KernelHalPlatform,
    now_tsc: u64,
    now_ms: u64,
    tty_srv: &mut tty::TtySessionServer,
) {
    // 1. Dekodierte USB-HID-Events in dieselbe `LineDiscipline` einspeisen (+ Scrollback & Tab-Completion).
    while let Some(ev) = rt.input.pop_event() {
        if ev.action == crate::input::KeyAction::Release {
            continue;
        }
        match ev.decoded {
            crate::input::DecodedKey::PageUp => {
                tty_srv.scroll_up(3, 3);
                continue;
            }
            crate::input::DecodedKey::PageDown => {
                tty_srv.scroll_down(3);
                continue;
            }
            crate::input::DecodedKey::ScrollLineUp => {
                tty_srv.scroll_up(1, 3);
                continue;
            }
            crate::input::DecodedKey::ScrollLineDown => {
                tty_srv.scroll_down(1);
                continue;
            }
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
                        let mut line = alloc::string::String::from("[TAB] ");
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
            tty::LdiscEvent::None | tty::LdiscEvent::LineMutated => {}
            tty::LdiscEvent::EchoByte(b) => serial_write_byte(b),
            tty::LdiscEvent::EchoBackspace => serial_write_str("\x08 \x08"),
            tty::LdiscEvent::Interrupt => serial_write_str("^C\nferrum> "),
            tty::LdiscEvent::ClearScreen => {
                rt.hud.panel_rendered_once = false;
                serial_write_str("\nferrum> ");
            }
            tty::LdiscEvent::LineReady(_) => {
                serial_write_str("\n");
                let line_str = alloc::string::String::from(tty_srv.ldisc.take_line());
                let mut echo_cmd = alloc::string::String::with_capacity(line_str.len() + 6);
                let _ = writeln!(echo_cmd, "> {}", line_str);
                tty_srv.push_log_str(echo_cmd.as_str());
                dispatch_shell_line(boot_info, rt, plat, now_tsc, now_ms, tty_srv, &line_str);
            }
        }
    }

    // 2. COM1-Serial-Eingaben parallel unterstützen.
    if rt.serial_present {
        while let Some(rx_b) = tty::serial_client::try_read_com1_byte() {
            tty_srv.ldisc.push_rx_byte(rx_b);
        }
    }
    loop {
        match tty_srv.ldisc.process_next() {
            tty::LdiscEvent::None => break,
            tty::LdiscEvent::LineMutated => {}
            tty::LdiscEvent::EchoByte(b) => {
                serial_write_byte(b);
            }
            tty::LdiscEvent::EchoBackspace => {
                serial_write_str("\x08 \x08");
            }
            tty::LdiscEvent::Interrupt => {
                serial_write_str("^C\nferrum> ");
            }
            tty::LdiscEvent::ClearScreen => {
                rt.hud.panel_rendered_once = false;
                serial_write_str("\nferrum> ");
            }
            tty::LdiscEvent::LineReady(_) => {
                serial_write_str("\n");
                let line_str = alloc::string::String::from(tty_srv.ldisc.take_line());
                let mut echo_cmd = alloc::string::String::with_capacity(line_str.len() + 6);
                let _ = writeln!(echo_cmd, "> {}", line_str);
                tty_srv.push_log_str(echo_cmd.as_str());
                dispatch_shell_line(boot_info, rt, plat, now_tsc, now_ms, tty_srv, &line_str);
            }
        }
    }
}

/// Rendert den atmenden Ember-Glow-Cursor auf der Cursor Plane (`Z=2`), ohne `sprite_overlay_buf` zu verändern.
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
    let cell_w = graphics::atlas::CELL_W;
    let cell_h = graphics::atlas::CELL_H;

    let hud = &mut rt.hud;
    let spr: &[u32] = &hud.sprite_overlay_buf;
    let breath = 0.5 + 0.5 * cos_2pi_01(rt.anim_state.last_t * 0.55);
    let breath_step = (breath * 63.0 + 0.5) as u8;

    let cur_buf = unsafe { &mut (*core::ptr::addr_of_mut!(CURSOR_PLANE_BUF)).0 };
    if hud.last_breath_step != Some(breath_step) {
        hud.last_breath_step = Some(breath_step);
        render_ember_cursor_argb(cur_buf, cur_sz, cell_w, cell_h, breath, scale);
    }

    let atlas = unsafe { &(*core::ptr::addr_of!(GLYPH_ATLAS)) };
    let glyph_x0 = hud.panel_x + hud.cursor_panel_xy.0;
    let glyph_y0 = hud.panel_y_target + hud.cursor_panel_xy.1;
    let cur_center_x = glyph_x0 + cell_w / 2;
    let cur_center_y = glyph_y0 + cell_h / 2;
    let cur_x0 = cur_center_x.saturating_sub(cur_sz / 2);
    let cur_y0 = cur_center_y.saturating_sub(cur_sz / 2);
    let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
    let overlay_ch = cur_char.filter(|&c| c != ' ');

    for cy in 0..cur_sz {
        let sy = cur_y0 + cy;
        if sy >= fb_h {
            break;
        }
        let mut w_out = 0usize;
        for cx in 0..cur_sz {
            let sx = cur_x0 + cx;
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
            // Steht der Cursor auf einem Zeichen, wird die Glyphe in der kontraststärksten
            // Farbe (z. B. tiefschwarz auf hellem Ember-Glow) scharf darübergeblendet.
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
            row_scratch[cx] = ferrum_common::pixel::pack_rgb(fb, mixed.0, mixed.1, mixed.2);
            w_out = cx + 1;
        }
        if w_out > 0 {
            unsafe {
                let dst = fb_ptr.add(sy * stride + cur_x0);
                ferrum_hal::framebuf::blit_span_nt(dst, row_scratch.as_ptr(), w_out);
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

/// Aktualisiert den 10-Hz-Telemetrie-Footer inklusive 1-Hz-RTC-Poll und FPS-Zähler.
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
    row_scratch: &mut [u32],
    now_tsc: u64,
    hda_playing: bool,
    tty_srv: &tty::TtySessionServer,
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

    // CMOS-RTC nur 1× pro Sekunde pollen (spart 90 % langsame Port-I/O).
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
    let live_mm = mm::kpi_snapshot();
    rt.hud.usable_ram_mib = mm::buddy::BuddyStats::pages_to_mib(live_mm.buddy.free_pages());
    let heap_used_kib = (live_mm.slub.allocated_bytes as u64).div_ceil(1024);
    let tel = graphics::footer::FooterTelemetry {
        uptime_ms,
        boot_duration_5ms: rt.boot_duration_5ms,
        tsc_mhz: rt.tsc_hz / 1_000_000,
        free_ram_mib: rt.hud.usable_ram_mib,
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
        session_state: tty_srv.session_state(),
    };
    let atlas = unsafe { &(*core::ptr::addr_of!(GLYPH_ATLAS)) };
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
            "[FOOTER] UP={}ms RAM={}MiB fps={} frame={}us LIGHT={} HDA={}",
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

/// Führt nach dem Ende des One-Shot-Boot-Sounds (oder beim Eintritt in Phase C ohne Audio)
/// einmalig Stufe B des UEFI-Memory-Reclaims (`EfiLoaderData` + `EfiBootServicesData`) aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn trigger_post_audio_reclaim(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    tty_srv: &mut tty::TtySessionServer,
) {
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
        tty_srv.push_log_str(msg.as_str());
        rt.hud.refresh_in_place = true;
        rt.hud.panel_rendered_once = false;
    }
}

/// Führt den kooperativen 1000-Hz-Scheduler aus (`usb-hid-poll`, `kbd-typematic`,
/// `usb-hotplug`, `hud-footer`, `rtc-solar`).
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
    plat: &mut KernelHalPlatform,
    frame_meta: (u64, bool),
    tty_srv: &mut tty::TtySessionServer,
) {
    if !rt.hud.logged_slide_locked {
        rt.hud.logged_slide_locked = true;
        serial_write_str("[SHELL] Ready on COM1 (type 'help')\nferrum> ");
    }
    let (now_tsc, hda_playing) = frame_meta;
    let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
    let now_ms = arch::irq::timer_ticks_ms();

    // Ausstehende PCI-/USB-Interrupts drainen & HID-Task sofort aufwecken.
    if drivers::usb::poll_pending_irqs(&mut rt.usb) > 0 {
        if let Some(h) = rt.usb_hid_task {
            rt.sched.wake_now(h);
        }
    }

    // Kooperativen Scheduler einmalig für alle fälligen Jobs abarbeiten.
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
                    tty_srv.push_log_str(hmsg.as_str());
                    rt.hud.refresh_in_place = true;
                    rt.hud.panel_rendered_once = false;
                }
            }
            crate::sched::KernelJob::HudFooter10Hz
            | crate::sched::KernelJob::RtcSolar1Hz
            | crate::sched::KernelJob::Custom(_) => {}
        }
        rt.sched
            .record_duration(handle, read_tsc().wrapping_sub(t0), rt.tsc_hz);
    }

    poll_shell_and_commands(boot_info, rt, plat, now_tsc, now_ms, tty_srv);

    // 0-µs-Dirty-Check für das Live-Konsolenfenster im „Forge Glass“-Panel.
    if tty_srv.generation != rt.hud.last_drawn_tty_gen {
        redraw_console_band_in_place(boot_info, rt, tty_srv, row_scratch);
    } else if tty_srv.ldisc.revision() != rt.hud.last_drawn_ldisc_rev {
        redraw_prompt_row_in_place(boot_info, rt, tty_srv, row_scratch);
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

    step_cursor_plane(boot_info, rt, row_scratch, tty_srv.ldisc.char_at_cursor());
    step_footer_10hz(boot_info, rt, row_scratch, now_tsc, hda_playing, tty_srv);
}

/// Führt einen Phase-C-Frame aus (Panel-Render, Slide-In oder eingerastetes HUD).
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
    tty_srv: &mut tty::TtySessionServer,
) {
    let (renderer, fb_sink) = display;
    let (now_tsc, fade_elapsed_ms) = timing;
    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let bb_len = fb_w * fb_h;
    let bb_ptr = rt.anim_state.backbuffer_addr as *const u32;
    if bb_ptr.is_null() || fb.base == 0 {
        return;
    }
    let backbuffer = unsafe { core::slice::from_raw_parts(bb_ptr, bb_len) };

    if !rt.hud.panel_rendered_once {
        rt.hud.panel_rendered_once = true;
        render_panel_once(boot_info, rt, backbuffer, audio_ctx, plat, now_tsc, tty_srv);
    }

    if !rt.hud.slide_spring.settled {
        let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
        step_slide_and_commit_nvram(
            boot_info,
            rt,
            backbuffer,
            row_scratch,
            now_tsc,
            fade_elapsed_ms,
        );
    } else {
        let hda_playing = audio_ctx.is_some();
        step_settled_hud_and_shell(
            boot_info,
            rt,
            renderer,
            fb_sink,
            plat,
            (now_tsc, hda_playing),
            tty_srv,
        );
    }
}

/// Führt pro Frame den One-Shot-Audio-Pump aus und beendet den Stream sauber nach dem ersten Durchlauf.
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
    tty_srv: &mut tty::TtySessionServer,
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
        trigger_post_audio_reclaim(boot_info, rt, tty_srv);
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
    tty_srv: &mut tty::TtySessionServer,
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
            tty_srv,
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
                    serial_write_str("[KERNEL] Echte Bootsteps fertig – blende Vordergrund aus\n");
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
                    serial_write_str(
                        "[KERNEL] Phase C aktiv (Stufe 1: Smoked-Glass + Magnet-Slide-In)\n",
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
                        trigger_post_audio_reclaim(boot_info, rt, tty_srv);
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
                    tty_srv,
                );
                #[cfg(not(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                )))]
                let _ = (boot_info, tty_srv);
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
