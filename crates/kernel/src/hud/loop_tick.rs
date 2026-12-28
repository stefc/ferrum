//! Phase-C-Hauptschleife, 10-Hz-Footer, Post-Audio-Reclaim, `CoopScheduler`-Anbindung
//! und driftfreies `RDTSC`-Frame-Pacing.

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
use ferrum_common::audio_dt::Song;
use ferrum_common::splash::BootScreenRenderer;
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
use ferrum_hal::gpu::SPRITE_DEFAULT_COLOR_KEY;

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
use crate::hud::FADE_OUT_DURATION_MS;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::hud::{cursor, dispatch, glass, transition};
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
use crate::platform::serial_write_str;
use crate::platform::{read_tsc, KernelHalPlatform};
use crate::runtime::KernelRuntimeState;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::runtime::{select_lighting_rig, SlidePhase, StackBuf, ROW_SCRATCH_BUF};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::tty;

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

    // Monotone `RDTSC`-Zeitbasis bevorzugen, damit FPS-Fenster und 10-Hz-Footer selbst bei
    // Timer-Jitter oder fehlendem 1000-Hz-LAPIC-IRQ exakt takten.
    let uptime_ms = rt.monotonic_ms(now_tsc);
    let hud = &mut rt.hud;
    if hud.fps_window_start_ms == 0 {
        hud.fps_window_start_ms = uptime_ms;
        hud.fps_frame_count = 0;
    } else {
        hud.fps_frame_count = hud.fps_frame_count.saturating_add(1);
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
    let tel = glass::build_footer_telemetry(rt, dir, uptime_ms, hda_playing);
    rt.hud.usable_ram_mib = tel.free_ram_mib;
    let atlas = dispatch::active_atlas(rt.sessions.is_fullscreen());
    let band_buf: &mut [u32] = &mut rt.hud.footer_band_buf;
    let fb_virt = mm::fb_info_virt(fb);
    let (x_pad, band_y_rel, band_w, band_h) = unsafe {
        graphics::footer::render_telemetry_footer(
            atlas,
            &fb_virt,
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
        )
    };
    // Synchron in `sprite_overlay_buf` spiegeln, damit `tick_background_through_sprite`
    // auf den folgenden 120-Hz-Frames niemals alte Footer-Pixel in vierstellige WC-Werte blittet!
    glass::sync_footer_band_into_sprite(rt, x_pad, band_y_rel, band_w, band_h);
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

/// Leert ausstehende Service-Log-Nachrichten aus `TTY_LOG_INBOX` in die Session `North`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn drain_service_log_inbox(rt: &mut KernelRuntimeState) {
    loop {
        let next = crate::services::TTY_LOG_INBOX.lock().pop();
        let Some(entry) = next else {
            break;
        };
        if let Some(north) = rt.sessions.get_mut(tty::CompassDir::North) {
            north.server.push_log_str(entry.as_str());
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
    let now_ms = rt.monotonic_ms(now_tsc);

    drain_service_log_inbox(rt);

    if drivers::usb::poll_pending_irqs(&mut rt.usb) > 0 {
        if let Some(h) = rt.usb_hid_task {
            rt.sched.wake_now(h);
        }
    }

    let mut footer_sched_handle = None;
    let mut rtc_solar_due = false;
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
                        rt.hud.hotplug_pulse_until_ms = now_ms.saturating_add(800);
                        rt.hud.refresh_in_place = true;
                        rt.hud.panel_rendered_once = false;
                    }
                }
            }
            crate::sched::KernelJob::HudFooter10Hz => {
                // Niemals VOR `tick_background_through_sprite` rendern — sonst überschreibt der
                // Hintergrund-Sprite-Blit im selben Frame den frischen Footer und bremst den
                // regulären End-of-Frame-Footer über `last_footer_ms` aus!
                footer_sched_handle = Some(handle);
                continue;
            }
            crate::sched::KernelJob::RtcSolar1Hz => {
                rtc_solar_due = true;
                // 1-Hz-Housekeeper: abgelaufene `Parked`-Prozess-Hüllen (`IDLE_TTL = 5 s`) abräumen.
                let _ = crate::proc::sched_proc::PROCESS_TABLE
                    .lock()
                    .sweep_expired_parked_kernel(now_ms);
                rt.rtc_now = CmosRtc.read_utc();
                // Zero-Syscall-`ClockPage` (Seqlock) & IPC-Timeouts im `1-Hz`-Takt aktualisieren.
                crate::ipc::on_1hz_rtc_tick(read_tsc(), now_ms, rt.rtc_now);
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
                let mut smc_io = drivers::smc::X86SmcPorts;
                let _ =
                    drivers::smc::poll_smc_snapshot(&mut rt.smc_snapshot, &mut smc_io, rt.tsc_hz);
            }
            crate::sched::KernelJob::Custom(_) => {}
        }
        rt.sched
            .record_duration(handle, read_tsc().wrapping_sub(t0), rt.tsc_hz);
    }
    let _ = rtc_solar_due;

    dispatch::poll_shell_and_commands(boot_info, rt, audio_ctx, plat, row_scratch, now_tsc, now_ms);

    // Aktiven `watch [ms] <cmd>`-Dashboard-Job nicht-blockierend aktualisieren (`[UX-08]`).
    if let Some((wdir, ref job)) = rt.sessions.watch_job {
        if now_ms >= job.next_due_ms {
            let cmd_copy = job.command.clone();
            let iv = job.interval_ms.max(50);
            if let Some((_, ref mut jmut)) = rt.sessions.watch_job {
                jmut.next_due_ms = now_ms.saturating_add(iv);
            }
            if let Some(ws) = rt.sessions.get_mut(wdir) {
                ws.server.clear_scrollback();
                ws.server.push_log_str("\x1b]7501;state=working\x07");
            }
            dispatch::dispatch_shell_line(
                boot_info,
                rt,
                audio_ctx,
                plat,
                dispatch::ShellDispatchArgs {
                    now_tsc,
                    now_ms,
                    dir: wdir,
                    line_str: &cmd_copy,
                },
            );
        }
    }

    if !matches!(
        rt.hud.slide_phase,
        SlidePhase::Idle | SlidePhase::LockPulse { .. }
    ) || !rt.hud.panel_rendered_once
    {
        return;
    }

    let Some(dir) = rt.sessions.active_dir() else {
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

    // 120-Hz-Subpixel-Scroll-Physik (`Shift+Up`/`Shift+Down`-Hold bis 5 Zeilen/s + Nachlauf).
    let scroll_hold = if matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Command(_)) {
        0
    } else {
        rt.input.held_scroll_dir()
    };
    rt.hud.smooth_scroll.set_hold_dir(scroll_hold);
    if rt.hud.smooth_scroll.is_animating() {
        let dt_s = if rt.hud.last_scroll_tsc != 0 && rt.tsc_hz > 0 {
            let ticks = now_tsc.wrapping_sub(rt.hud.last_scroll_tsc);
            (ticks as f64 / rt.tsc_hz as f64) as f32
        } else {
            1.0 / 120.0
        };
        rt.hud.last_scroll_tsc = now_tsc;
        let cols = rt.hud.console_cols.max(1);
        let reserve_cmd = !matches!(rt.sessions.vim_mode, tty::WindowCmdMode::Prompt)
            || rt.sessions.vim_status().is_some();
        let sc_cap = rt
            .hud
            .console_visible_rows
            .saturating_sub(if reserve_cmd { 2 } else { 1 })
            .max(1);
        let max_s = rt
            .sessions
            .get(dir)
            .map(|s| s.server.total_visual_rows(cols).saturating_sub(sc_cap))
            .unwrap_or(rt.hud.max_scroll_rows);
        rt.hud.max_scroll_rows = max_s;
        rt.hud.smooth_scroll.step(dt_s, max_s as f32);
        let rounded = rt.hud.smooth_scroll.rounded_rows();
        if let Some(sess) = rt.sessions.get_mut(dir) {
            sess.server.set_visual_scroll_offset(rounded);
        }
    } else {
        rt.hud.last_scroll_tsc = 0;
    }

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

    let cell_h = dispatch::active_atlas(rt.sessions.is_fullscreen()).cell_h();
    let cur_scroll_px = rt.hud.smooth_scroll.total_scroll_px(cell_h);
    let need_full_band = rt.hud.last_drawn_dir != Some(dir)
        || rt.hud.last_drawn_fullscreen != rt.sessions.is_fullscreen()
        || rt.hud.last_drawn_tty_gen != tty_gen
        || rt.hud.last_drawn_vim_rev != rt.sessions.vim_rev()
        || rt.hud.last_drawn_scroll_px != cur_scroll_px;
    if need_full_band {
        dispatch::redraw_console_band_in_place(boot_info, rt, dir, row_scratch);
    } else if rt.hud.last_drawn_ldisc_rev != ldisc_rev {
        dispatch::redraw_prompt_row_in_place(boot_info, rt, dir, row_scratch);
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

    cursor::step_cursor_plane(boot_info, rt, row_scratch, cur_char);
    if now_ms < rt.hud.hotplug_pulse_until_ms {
        let rem = rt.hud.hotplug_pulse_until_ms.saturating_sub(now_ms) as f32 / 800.0;
        glass::render_lock_pulse_rim(boot_info, rt, row_scratch, rem.clamp(0.0, 1.0));
    }
    let ftr_t0 = read_tsc();
    step_footer_10hz(boot_info, rt, dir, row_scratch, ftr_t0, audio_ctx.is_some());
    if let Some(fh) = footer_sched_handle {
        rt.sched
            .record_duration(fh, read_tsc().wrapping_sub(ftr_t0), rt.tsc_hz);
    }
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
    let bb_ptr = if rt.anim_state.backbuffer_addr != 0 {
        mm::phys_to_virt(rt.anim_state.backbuffer_addr) as *const u32
    } else {
        core::ptr::null()
    };
    if bb_ptr.is_null() || fb.base == 0 {
        return;
    }
    let backbuffer = unsafe { core::slice::from_raw_parts(bb_ptr, bb_len) };

    if !rt.hud.panel_rendered_once && rt.sessions.active_dir().is_some() {
        rt.hud.panel_rendered_once = true;
        dispatch::render_panel_once(boot_info, rt, backbuffer, audio_ctx, plat, now_tsc);
    }

    if !matches!(rt.hud.slide_phase, SlidePhase::Idle) {
        let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };
        let now_ms = rt.monotonic_ms(now_tsc);
        if matches!(rt.hud.slide_phase, SlidePhase::LockPulse { .. }) {
            step_settled_hud_and_shell(boot_info, rt, renderer, fb_sink, audio_ctx, plat, now_tsc);
            if matches!(rt.hud.slide_phase, SlidePhase::LockPulse { .. }) {
                transition::step_slide_transition(
                    boot_info,
                    rt,
                    backbuffer,
                    row_scratch,
                    (now_tsc, fade_elapsed_ms),
                );
            }
        } else {
            dispatch::poll_shell_and_commands(
                boot_info,
                rt,
                audio_ctx,
                plat,
                row_scratch,
                now_tsc,
                now_ms,
            );
            transition::step_slide_transition(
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
            let pci_pending =
                arch::irq::PCI_IRQ_PENDING.load(core::sync::atomic::Ordering::Acquire) != 0;
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            let input_pending = rt.input.has_pending();
            #[cfg(not(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            )))]
            let input_pending = false;
            if crate::hud::pacing::should_break_out_of_pace(pci_pending, input_pending, false) {
                // Sofortiger Input-/PCI-IRQ-Breakout (`< 1 ms` Reaktionszeit, `[PERF-04]`).
                break;
            }
            let rem = rt.next_deadline_tsc.wrapping_sub(read_tsc());
            if rem >= (1u64 << 63) {
                break;
            }
            let hlt_ok = !audio_active
                && !rt.hlt_timer_unreliable
                && arch::interrupts_enabled()
                && arch::irq::timer_ticks_ms() >= 32
                && rem > hlt_thresh_ticks;
            if hlt_ok {
                let hlt_t0 = read_tsc();
                arch::halt_until_next_irq();
                // Schläft `hlt` länger als 25 ms (z. B. x2APIC ohne 1000-Hz-IRQ oder im C-State
                // gestoppter LAPIC-Timer), dauerhaft auf `RDTSC`-Spin-Pacing umschalten (`120 fps`
                // statt `1 fps`-Einbruch nach Ende des Boot-Sounds auf `A1502`!).
                if read_tsc().wrapping_sub(hlt_t0) > (tsc_hz / 40).max(1) {
                    rt.hlt_timer_unreliable = true;
                }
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
                // Überlappte End-Choreografie (`[PERF-05]`): Nord-Panel direkt während des
                // Splash-Fade-Outs im RAM vorbacken und ab 40% Fade-Out parallel einschieben!
                #[cfg(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))]
                if t_fade >= 0.40 {
                    step_phase_c_frame(
                        boot_info,
                        rt,
                        (r, &mut fb_sink),
                        &mut audio_ctx,
                        &mut plat,
                        (now_tsc, fade_elapsed_ms),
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
