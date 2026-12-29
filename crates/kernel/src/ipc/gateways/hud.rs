//! Ring-0-HUD-/GPU-/Pacing-Gateway („Pseudo-Inbox“, `HudGateway`, Slot `7`) für `hudutils.elf`:
//! - `RIGHT_READ` (`CAP_BIT_HUD_RO`): `OP_HUD_STATUS`, `OP_HUD_TEST_GEN7`
//! - `RIGHT_WRITE` (`CAP_BIT_HUD_CTRL`): `OP_HUD_SET_FPS`, `OP_HUD_REPLAY_SLIDE`,
//!   `OP_HUD_SET_LIGHT`, `OP_HUD_REFRESH_PANEL`

use ferrum_common::uabi::{
    OP_HUD_FONTS_STATUS, OP_HUD_REFRESH_PANEL, OP_HUD_REPLAY_SLIDE, OP_HUD_SET_FPS,
    OP_HUD_SET_LIGHT, OP_HUD_STATUS, OP_HUD_TEST_GEN7,
};

use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ, RIGHT_WRITE};
use crate::proc::table::LeaseDesc;

/// Bedient `HudGateway` (`Slot 7`).
#[inline(never)]
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    if kind != KernelServiceKind::HudGateway {
        return Err(Errno::InvalidArgs);
    }
    match op_code {
        OP_HUD_STATUS | OP_HUD_TEST_GEN7 => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_hud_ro(op_code, client_pml4, leases)
        }
        OP_HUD_FONTS_STATUS => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let st = crate::graphics::fgf_cache::GLOBAL_FONT_SET.lock().status();
            let w0 = (st.primary_bytes as u64 & 0xFFFF_FFFF)
                | ((st.primary_glyphs as u64) << 32)
                | ((st.primary_tier as u64) << 48)
                | (u64::from(st.primary_loaded) << 56);
            let w1 = (st.primary_crc32 as u64) | ((st.error_count as u64) << 32);
            let w2 = (st.fallback_bytes as u64 & 0xFFFF_FFFF)
                | ((st.fallback_glyphs as u64) << 32)
                | ((st.fallback_tier as u64) << 48)
                | (u64::from(st.fallback_loaded) << 56);
            let w3 = st.fallback_crc32 as u64;
            Ok([w0, w1, w2, w3, 0])
        }
        OP_HUD_SET_FPS | OP_HUD_REPLAY_SLIDE | OP_HUD_SET_LIGHT | OP_HUD_REFRESH_PANEL => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_hud_ctrl(op_code, words)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_hud_ro(
    op_code: u16,
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use ferrum_common::uabi::copy_fixed_str;
    use ferrum_common::uabi_wire::HudStatusWire;
    use ferrum_hal::clock::SolarDayState;
    use ferrum_hal::gpu::{CursorMode, LightingRig};

    use crate::ipc::gateways::{with_active_shell_ctx, write_bytes_to_lease};
    use crate::shell::FpsPacingMode;

    match op_code {
        OP_HUD_STATUS => {
            let wire = with_active_shell_ctx(|ctx| {
                let fps_code = match ctx.fps_mode {
                    FpsPacingMode::Hz60 => 0u8,
                    FpsPacingMode::Hz120 => 1u8,
                    FpsPacingMode::Hz240 => 2u8,
                    FpsPacingMode::Uncapped => 3u8,
                };
                let cur_code = match ctx.pipe_state.cursor.mode {
                    CursorMode::Disabled => 0u8,
                    CursorMode::Argb64x64 => 1u8,
                    CursorMode::Argb128x128 => 2u8,
                    CursorMode::Argb256x256 => 3u8,
                };
                let (rig, src) = if let Some((h, m)) = ctx.light_override {
                    (LightingRig::from_hm(h, m), "override")
                } else {
                    let now_m = ctx.rtc_now.minutes_of_day();
                    match ctx.solar_state {
                        Some(SolarDayState::Regular {
                            sunrise_utc_min,
                            sunset_utc_min,
                            ..
                        }) => (
                            LightingRig::from_solar_window(now_m, sunrise_utc_min, sunset_utc_min),
                            "geo-solar",
                        ),
                        Some(SolarDayState::PolarDay { solar_noon_utc_min }) => (
                            LightingRig::polar_day(now_m, solar_noon_utc_min),
                            "polar-day",
                        ),
                        Some(SolarDayState::PolarNight) => {
                            (LightingRig::polar_night(), "polar-night")
                        }
                        None => (
                            LightingRig::from_hm(ctx.rtc_now.hour, ctx.rtc_now.minute),
                            "fallback-utc",
                        ),
                    }
                };
                let (has_ov, ov_h, ov_m) = match ctx.light_override {
                    Some((h, m)) => (1u8, h, m),
                    None => (0u8, 0, 0),
                };
                let to_milli = |v: f32| -> i16 {
                    let scaled = v * 1000.0;
                    if scaled >= 0.0 {
                        (scaled + 0.5).min(32000.0) as i16
                    } else {
                        (scaled - 0.5).max(-32000.0) as i16
                    }
                };
                Ok(HudStatusWire {
                    fps_mode_code: fps_code,
                    primary_enabled: u8::from(ctx.pipe_state.primary_enabled),
                    sprite_enabled: u8::from(ctx.pipe_state.sprite.enabled),
                    cursor_mode_code: cur_code,
                    gpu_vendor_id: ctx.gpu_info.vendor_id,
                    gpu_device_id: ctx.gpu_info.device_id,
                    fps_target_us: ctx.fps_mode.target_us() as u32,
                    current_fps: ctx.current_fps,
                    current_frame_us: ctx.current_frame_us,
                    sprite_w: ctx.pipe_state.sprite.width as u32,
                    sprite_h: ctx.pipe_state.sprite.height as u32,
                    sprite_x: ctx.pipe_state.sprite.pos_x,
                    sprite_y: ctx.pipe_state.sprite.pos_y,
                    cursor_x: ctx.pipe_state.cursor.pos_x,
                    cursor_y: ctx.pipe_state.cursor.pos_y,
                    rtc_hour: ctx.rtc_now.hour,
                    rtc_minute: ctx.rtc_now.minute,
                    has_override: has_ov,
                    override_hour: ov_h,
                    override_minute: ov_m,
                    light_dir_milli: [
                        to_milli(rig.dir[0]),
                        to_milli(rig.dir[1]),
                        to_milli(rig.dir[2]),
                    ],
                    gpu_kind: copy_fixed_str::<16>(ctx.gpu_info.kind.as_str()),
                    light_src: copy_fixed_str::<16>(src),
                    light_mode: copy_fixed_str::<16>(rig.mode_label()),
                })
            })?;
            write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
        }
        OP_HUD_TEST_GEN7 => {
            #[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
            {
                let rep = with_active_shell_ctx(|ctx| {
                    Ok(ferrum_hal::gpu::Gen7BatchValidator::validate_3plane_state(
                        ctx.pipe_state,
                        0x0400_0000,
                        0x0440_0000,
                        32 * 1024,
                    ))
                })?;
                let bits = u64::from(rep.ggtt_ok)
                    | (u64::from(rep.rcs_ring_ok) << 1)
                    | (u64::from(rep.sprite_plane_ok) << 2)
                    | (u64::from(rep.cursor_plane_ok) << 3);
                Ok([1, u64::from(rep.passed), bits, 0, 0])
            }
            #[cfg(not(any(feature = "target-a1278", feature = "target-a1425")))]
            {
                Ok([0, 0, 0, 0, 0])
            }
        }
        OP_HUD_FONTS_STATUS => {
            let st = crate::graphics::fgf_cache::GLOBAL_FONT_SET.lock().status();
            let w0 = (st.primary_bytes as u64 & 0xFFFF_FFFF)
                | ((st.primary_glyphs as u64) << 32)
                | ((st.primary_tier as u64) << 48)
                | (u64::from(st.primary_loaded) << 56);
            let w1 = (st.primary_crc32 as u64) | ((st.error_count as u64) << 32);
            let w2 = (st.fallback_bytes as u64 & 0xFFFF_FFFF)
                | ((st.fallback_glyphs as u64) << 32)
                | ((st.fallback_tier as u64) << 48)
                | (u64::from(st.fallback_loaded) << 56);
            let w3 = st.fallback_crc32 as u64;
            Ok([w0, w1, w2, w3, 0])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_hud_ro(
    _op_code: u16,
    _client_pml4: u64,
    _leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_hud_ctrl(op_code: u16, words: [u64; 5]) -> Result<[u64; 5], Errno> {
    use crate::ipc::services::{PendingShellAction, ACTIVE_EXEC_STATE};

    match op_code {
        OP_HUD_SET_FPS => {
            let mode = words[0];
            if mode > 3 {
                return Err(Errno::InvalidArgs);
            }
            ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::SetFpsMode(mode as u8);
            Ok([0; 5])
        }
        OP_HUD_REPLAY_SLIDE => {
            ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::ReplaySlide;
            Ok([0; 5])
        }
        OP_HUD_SET_LIGHT => {
            let act = if words[0] == 0 {
                PendingShellAction::SetLightOverride(None)
            } else {
                let h = words[1];
                let m = words[2];
                if h >= 24 || m >= 60 {
                    return Err(Errno::InvalidArgs);
                }
                PendingShellAction::SetLightOverride(Some((h as u8, m as u8)))
            };
            ACTIVE_EXEC_STATE.lock().pending_action = act;
            Ok([0; 5])
        }
        OP_HUD_REFRESH_PANEL => {
            ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::RefreshPanel;
            Ok([0; 5])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_hud_ctrl(_op_code: u16, _words: [u64; 5]) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::handle::RIGHT_CALL;

    #[test]
    fn hud_gateway_separates_ro_and_ctrl_rights() {
        for ctrl_op in [
            OP_HUD_SET_FPS,
            OP_HUD_REPLAY_SLIDE,
            OP_HUD_SET_LIGHT,
            OP_HUD_REFRESH_PANEL,
        ] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::HudGateway,
                    RIGHT_CALL | RIGHT_READ,
                    ctrl_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle),
                "HUD ctrl op 0x{:X} muss ohne RIGHT_WRITE scheitern",
                ctrl_op
            );
        }
        assert_eq!(
            dispatch(
                KernelServiceKind::HudGateway,
                RIGHT_CALL | RIGHT_WRITE,
                OP_HUD_STATUS,
                [0; 5],
                0,
                &[],
            ),
            Err(Errno::InvalidHandle)
        );
    }
}
