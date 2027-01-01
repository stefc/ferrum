//! 2D-Kompass-Slides (`MagneticSpringDamper`), Zero-Gap-Fullscreen-Crossfade sowie
//! On-Demand-Allokation und Idle-Freigabe von `sprite_prev_buf` (`[TD-13]`).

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
use core::fmt::Write;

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
use ferrum_hal::gpu::{exit_ramp_progress, NormalizedSlideSpring};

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
use crate::hud::{dispatch, geometry, glass};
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
use crate::platform::{serial_write_str, KernelHalPlatform};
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
use crate::runtime::{
    select_lighting_rig, CrossfadeMode, ExitAfter, KernelRuntimeState, SlidePhase, StackBuf,
};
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
use crate::tty;

/// Abstrakte Transitions-Phase für den Lebenszyklus von `sprite_prev_buf` (`[TD-13]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionPhaseKind {
    Idle,
    Exit,
    Enter,
    Switch,
    Crossfade,
    LockPulse,
}

/// Entscheidet, ob `sprite_prev_buf` im aktuellen Zustand freigegeben werden darf (`[TD-13]`).
///
/// Gibt `true` ausschließlich bei [`TransitionPhaseKind::Idle`] und belegter Pufferkapazität
/// zurück — unabhängig von der Zahl offener Sessions und niemals während aktiver Transitionen
/// (`Switch`, `Crossfade`, `Exit`, `Enter`, `LockPulse`).
#[inline]
pub const fn should_release_prev_sprite(
    phase: TransitionPhaseKind,
    prev_buf_capacity: usize,
) -> bool {
    matches!(phase, TransitionPhaseKind::Idle) && prev_buf_capacity > 0
}

/// Gibt `prev_buf` bei [`TransitionPhaseKind::Idle`] sofort an den Allocator zurück
/// (`len == 0 && capacity == 0`); aktive Transitionen bleiben unberührt (`[TD-13]`).
#[inline]
pub fn release_prev_sprite_buf_if_idle(
    phase: TransitionPhaseKind,
    prev_buf: &mut alloc::vec::Vec<u32>,
) -> bool {
    if should_release_prev_sprite(phase, prev_buf.capacity()) {
        drop(core::mem::take(prev_buf));
        true
    } else {
        false
    }
}

/// Stellt einen genullten `sprite_prev_buf` der Länge `need_len` Pixel über `try_reserve_exact`
/// bereit, ohne bei Fragmentierung/OOM (z. B. `~15,6 MiB` Retina `2560×1600`) zu paniken (`[TD-13]`).
#[inline(never)]
pub fn ensure_prev_sprite_buf(buf: &mut alloc::vec::Vec<u32>, need_len: usize) -> bool {
    if buf.len() == need_len {
        return true;
    }
    if buf.capacity() > 0 {
        drop(core::mem::take(buf));
    }
    if need_len == 0 {
        return true;
    }
    let mut next = alloc::vec::Vec::new();
    if next.try_reserve_exact(need_len).is_err() {
        return false;
    }
    next.resize(need_len, 0);
    *buf = next;
    true
}

/// Parameter-Bündel für einen gekoppelten Slide- oder Crossfade-Wechsel.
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
pub(crate) struct SwitchSpec {
    pub now_tsc: u64,
    pub to: tty::CompassDir,
    pub enter_dir: (i8, i8),
    pub close_after: Option<tty::CompassDir>,
}

/// Berechnet die minimale Verschiebedistanz in X/Y, damit das Panel vollständig aus dem Viewport gleitet.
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
pub(crate) fn slide_travel_px(
    dir_step: i8,
    panel_pos: usize,
    panel_size: usize,
    fb_size: usize,
) -> f32 {
    if dir_step > 0 {
        fb_size.saturating_sub(panel_pos).saturating_add(12) as f32
    } else if dir_step < 0 {
        panel_pos.saturating_add(panel_size).saturating_add(12) as f32
    } else {
        0.0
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
#[inline]
const fn slide_phase_kind(phase: &SlidePhase) -> TransitionPhaseKind {
    match phase {
        SlidePhase::Idle => TransitionPhaseKind::Idle,
        SlidePhase::Exit { .. } => TransitionPhaseKind::Exit,
        SlidePhase::Enter { .. } => TransitionPhaseKind::Enter,
        SlidePhase::Switch { .. } => TransitionPhaseKind::Switch,
        SlidePhase::Crossfade { .. } => TransitionPhaseKind::Crossfade,
        SlidePhase::LockPulse { .. } => TransitionPhaseKind::LockPulse,
    }
}

/// Gibt `sprite_prev_buf` im Leerlauf (`SlidePhase::Idle`) sofort frei (`[TD-13]`) —
/// unabhängig von der Zahl offener Sessions und niemals während aktiver Transitionen
/// (`Switch` / `Crossfade` / `Exit` / `Enter` / `LockPulse`).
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
pub(crate) fn release_prev_sprite_if_idle(rt: &mut KernelRuntimeState) {
    let phase = slide_phase_kind(&rt.hud.slide_phase);
    let _ = release_prev_sprite_buf_if_idle(phase, &mut rt.hud.sprite_prev_buf);
}

/// Beendet eine ggf. noch laufende `CloseSession`-Aktion sofort, damit kein Heap-Slot leakt.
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
pub(crate) fn finalize_pending_close(rt: &mut KernelRuntimeState) {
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
/// Crossfade im Fullscreen-Modus). Bei fragmentiertem Heap ohne freien Sekundärpuffer
/// (`~3,9 MiB` Non-Retina / `~15,6 MiB` Retina) greift automatisch ein Single-Buffer-Fallback.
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
pub(crate) fn start_coupled_switch(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    audio_ctx: &mut crate::drivers::audio_client::AudioDriverClient,
    plat: &KernelHalPlatform,
    spec: SwitchSpec,
) {
    let fb = &boot_info.framebuffer;
    let scale = if fb.height >= 1200 { 2.0f32 } else { 1.0f32 };
    let need_len = rt.hud.sprite_overlay_buf.len();
    let has_prev_buf = ensure_prev_sprite_buf(&mut rt.hud.sprite_prev_buf, need_len);
    let from_geom_base = (
        rt.hud.panel_x as i32,
        rt.hud.panel_y_target as i32,
        rt.hud.panel_w,
        rt.hud.panel_h,
        rt.hud.panel_stride_px,
    );
    let prev_from_rect = rt.hud.prev_panel_rect;
    if has_prev_buf {
        if let Some(cur_dir) = rt.sessions.active_dir() {
            let light = select_lighting_rig(rt.rtc_now, rt.solar_state, rt.hud.light_override);
            let atlas = dispatch::active_atlas(rt.sessions.is_fullscreen());
            glass::stamp_footer_into_sprite(
                rt,
                cur_dir,
                atlas,
                &light,
                scale,
                audio_ctx.is_active(),
            );
        }
        core::mem::swap(&mut rt.hud.sprite_overlay_buf, &mut rt.hud.sprite_prev_buf);
    }

    let inherit = alloc::string::String::from(rt.sessions.active_cwd());
    let (sess, _created) = rt.sessions.ensure_session(spec.to, &inherit);
    let valid_cwd = rt.vfs.ensure_valid_cwd(&sess.cwd);
    sess.cwd = valid_cwd.clone();
    rt.vfs.set_cwd(valid_cwd);
    rt.sessions.set_active_raw(Some(spec.to));
    rt.sessions.vim_mode = tty::WindowCmdMode::Prompt;
    rt.sessions.clear_vim_status();
    dispatch::render_panel_for_dir(boot_info, rt, spec.to, backbuffer, audio_ctx, plat);

    if has_prev_buf {
        if rt.sessions.is_fullscreen() {
            rt.hud.slide_phase = SlidePhase::Crossfade {
                target: spec.to,
                elapsed_s: 0.0,
                duration_s: 0.24,
                mode: CrossfadeMode::Switch {
                    close_after: spec.close_after,
                },
            };
        } else {
            rt.hud.slide_phase = SlidePhase::Switch {
                target: spec.to,
                enter_dx: spec.enter_dir.0,
                enter_dy: spec.enter_dir.1,
                spring: NormalizedSlideSpring::new(scale),
                from_geom_base,
                prev_from_rect,
                prev_to_rect: (0, 0, 0, 0),
                close_after: spec.close_after,
            };
        }
    } else {
        if let Some(closed) = spec.close_after {
            let _ = rt.sessions.close_session(closed);
        }
        if rt.sessions.is_fullscreen() {
            rt.hud.slide_phase = SlidePhase::Crossfade {
                target: spec.to,
                elapsed_s: 0.0,
                duration_s: 0.22,
                mode: CrossfadeMode::FadeIn,
            };
        } else {
            rt.hud.slide_phase = SlidePhase::Enter {
                target: spec.to,
                enter_dx: spec.enter_dir.0,
                enter_dy: spec.enter_dir.1,
                spring: NormalizedSlideSpring::new(scale),
            };
        }
    }
    rt.hud.panel_rendered_once = true;
    rt.hud.last_slide_tsc = spec.now_tsc;
    rt.hud.logged_slide_locked = false;
}

/// Löst einen Richtungswechsel, Toggle-Hide oder Show per gekoppelter Magnet-Transition aus.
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
pub(crate) fn trigger_compass_dir(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut crate::drivers::audio_client::AudioDriverClient,
    plat: &KernelHalPlatform,
    now_tsc: u64,
    target: tty::CompassDir,
) {
    let fb = &boot_info.framebuffer;
    let bb_ptr = if rt.anim_state.backbuffer_addr != 0 {
        crate::mm::phys_to_virt(rt.anim_state.backbuffer_addr) as *const u32
    } else {
        core::ptr::null()
    };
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
            dispatch::render_panel_for_dir(boot_info, rt, to, backbuffer, audio_ctx, plat);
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
                SwitchSpec {
                    now_tsc,
                    to,
                    enter_dir: (dx, dy),
                    close_after: None,
                },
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
pub(crate) fn trigger_hide_active(rt: &mut KernelRuntimeState, now_tsc: u64) {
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
pub(crate) fn trigger_close_active(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    audio_ctx: &mut crate::drivers::audio_client::AudioDriverClient,
    plat: &KernelHalPlatform,
    now_tsc: u64,
) {
    finalize_pending_close(rt);
    let Some(cur) = rt.sessions.active_dir() else {
        release_prev_sprite_if_idle(rt);
        return;
    };
    let (dx, dy) = cur.vector();
    if let Some(prev) = rt.sessions.previous_session(cur) {
        let fb = &boot_info.framebuffer;
        let bb_ptr = if rt.anim_state.backbuffer_addr != 0 {
            crate::mm::phys_to_virt(rt.anim_state.backbuffer_addr) as *const u32
        } else {
            core::ptr::null()
        };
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
                SwitchSpec {
                    now_tsc,
                    to: prev,
                    enter_dir: (-dx, -dy),
                    close_after: Some(cur),
                },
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
pub(crate) fn toggle_fullscreen_mode(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    row_scratch: &mut [u32],
) {
    let fs = rt.sessions.toggle_fullscreen();
    if rt.sessions.active_dir().is_some() {
        geometry::clear_prev_panel_on_fb(boot_info, rt, row_scratch);
        geometry::apply_panel_geometry(boot_info, rt);
        rt.hud.refresh_in_place = true;
        rt.hud.panel_rendered_once = false;
        rt.hud.last_footer_ms = 0;
        rt.hud.last_breath_step = None;
    } else {
        geometry::apply_panel_geometry(boot_info, rt);
    }
    let mut msg = StackBuf::<96>::new();
    let _ = writeln!(
        msg,
        "\n[FS] fullscreen={} panel={}x{}\n",
        fs, rt.hud.panel_w, rt.hud.panel_h
    );
    serial_write_str(msg.as_str());
}

/// Führt einen Schritt der gekoppelten magnetischen 2D-Transition aus.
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
pub(crate) fn step_slide_transition(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    backbuffer: &[u32],
    row_scratch: &mut [u32],
    timing: (u64, u64),
) {
    let (now_tsc, fade_elapsed_ms) = timing;
    let fb_virt = crate::mm::fb_info_virt(&boot_info.framebuffer);
    let fb = &fb_virt;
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
        SlidePhase::Idle => {
            release_prev_sprite_if_idle(rt);
        }
        SlidePhase::LockPulse { ref mut spring } => {
            let _ = spring.step_dt(dt_s);
            let pulse = spring.lock_pulse();
            glass::render_lock_pulse_rim(boot_info, rt, row_scratch, pulse);
            if pulse <= 0.001 {
                rt.hud.slide_phase = SlidePhase::Idle;
                release_prev_sprite_if_idle(rt);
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
                        release_prev_sprite_if_idle(rt);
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
                        release_prev_sprite_if_idle(rt);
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
                        release_prev_sprite_if_idle(rt);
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
                release_prev_sprite_if_idle(rt);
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
                    crate::services::BOOT_STAGE_TIMELINE
                        .lock()
                        .record(crate::services::BootStage::UiSettled, now_tsc);
                    if rt.boot_duration_raw_ms == 0 {
                        dispatch::commit_nvram_and_log(boot_info, rt, now_tsc, fade_elapsed_ms);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_prev_sprite_frees_only_in_idle_regardless_of_session_count() {
        // Simuliert aktiven Non-Retina-Wechselpuffer (~3,9 MiB -> hier kompakt geprüft).
        let mut buf = alloc::vec![0x0012_3456u32; 4096];
        let orig_cap = buf.capacity();
        assert!(orig_cap >= 4096);

        // Aktive Transitionen dürfen den Sekundärpuffer niemals freigeben.
        for active_phase in [
            TransitionPhaseKind::Switch,
            TransitionPhaseKind::Crossfade,
            TransitionPhaseKind::Exit,
            TransitionPhaseKind::Enter,
            TransitionPhaseKind::LockPulse,
        ] {
            assert!(!should_release_prev_sprite(active_phase, buf.capacity()));
            assert!(!release_prev_sprite_buf_if_idle(active_phase, &mut buf));
            assert_eq!(buf.len(), 4096);
            assert_eq!(buf.capacity(), orig_cap);
            assert_eq!(buf[0], 0x0012_3456);
        }

        // Im Leerlauf (`Idle`) sofortige Freigabe ohne Warten auf `open_count() == 0`.
        assert!(should_release_prev_sprite(
            TransitionPhaseKind::Idle,
            buf.capacity()
        ));
        assert!(release_prev_sprite_buf_if_idle(
            TransitionPhaseKind::Idle,
            &mut buf
        ));
        assert!(buf.is_empty());
        assert_eq!(buf.capacity(), 0);

        // Idempotenz bei bereits leerem Puffer.
        assert!(!should_release_prev_sprite(
            TransitionPhaseKind::Idle,
            buf.capacity()
        ));
        assert!(!release_prev_sprite_buf_if_idle(
            TransitionPhaseKind::Idle,
            &mut buf
        ));
    }

    #[test]
    fn ensure_prev_sprite_buf_handles_non_retina_retina_and_oom_cleanly() {
        let mut buf = alloc::vec::Vec::new();

        // 0-Pixel-Fall (z. B. Headless ohne Framebuffer) allokiert nichts.
        assert!(ensure_prev_sprite_buf(&mut buf, 0));
        assert_eq!(buf.capacity(), 0);

        // Non-Retina 1280x800 (~3,91 MiB <= 16 MiB Buddy Max-Order).
        let nr_pixels = 1280usize * 800usize;
        assert!(nr_pixels * 4 <= (4096usize << 12));
        assert!(ensure_prev_sprite_buf(&mut buf, nr_pixels));
        assert_eq!(buf.len(), nr_pixels);
        assert!(release_prev_sprite_buf_if_idle(
            TransitionPhaseKind::Idle,
            &mut buf
        ));
        assert_eq!(buf.capacity(), 0);

        // Retina 2560x1600 (~15,625 MiB <= 16 MiB Buddy Max-Order).
        let retina_pixels = 2560usize * 1600usize;
        assert!(retina_pixels * 4 <= (4096usize << 12));
        assert!(ensure_prev_sprite_buf(&mut buf, retina_pixels));
        assert_eq!(buf.len(), retina_pixels);
        assert!(!release_prev_sprite_buf_if_idle(
            TransitionPhaseKind::Crossfade,
            &mut buf
        ));
        assert_eq!(buf.len(), retina_pixels);
        assert!(release_prev_sprite_buf_if_idle(
            TransitionPhaseKind::Idle,
            &mut buf
        ));
        assert_eq!(buf.capacity(), 0);

        // Unmögliche Größe schlägt sturzsicher fehl (`false`, kein Panic).
        assert!(!ensure_prev_sprite_buf(&mut buf, usize::MAX / 4));
        assert_eq!(buf.capacity(), 0);
    }
}
