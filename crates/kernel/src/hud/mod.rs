//! „Forge Glass“-HUD-Subsystem, aufgeteilt in fokussierte, teilweise Host-testbare Module
//! (`geometry`, `glass`, `transition`, `cursor`, `dispatch`, `loop_tick`).

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod cursor;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod dispatch;
pub mod geometry;
pub mod glass;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod loop_tick;
pub mod pacing;
pub mod scroll;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod transition;

/// Dauer der sanften Ausblend-Transition nach den echten Bootsteps (ms).
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub(crate) const FADE_OUT_DURATION_MS: u64 = 250;
