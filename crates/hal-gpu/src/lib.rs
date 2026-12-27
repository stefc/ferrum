//! GPU- & 3-Plane-Display-HAL für FerrumOS (`#![no_std]`).
//!
//! Hängt bewusst ausschließlich von `ferrum-common` ab (wie `ferrum-hal-audio`),
//! um zyklische Abhängigkeiten zu `ferrum-hal` zu vermeiden.
//!
//! Architektur (Stufe 0 – Fundament):
//! - [`planes`]: 3-Plane-Modell (`Primary`, `SpriteOverlay`, `Cursor`) & PCI-Probe
//! - [`softpipe`]: `SoftwareDisplayPipeA` 3-Plane-Scanout-Compositor für QEMU
//! - [`gen7`]: Intel Gen7 (`8086:0166`, HD 4000) PRM-Register & `Gen7BatchValidator`

#![cfg_attr(not(test), no_std)]

pub mod lighting;
pub mod math;
pub mod physics;
pub mod planes;

#[cfg(feature = "softpipe")]
pub mod shaders;
#[cfg(feature = "softpipe")]
pub mod softpipe;

#[cfg(feature = "intel-gen7")]
pub mod gen7;

pub use lighting::LightingRig;
pub use physics::{
    exit_direction_for_switch, exit_ramp_progress, MagneticSpringDamper, NormalizedSlideSpring,
    EXIT_DURATION_S,
};
pub use planes::{
    probe_display_adapter, CursorMode, DisplayPipeState, DisplayPlane, GpuAdapterKind,
    GpuProbeInfo, PlaneSoloMode, SPRITE_DEFAULT_COLOR_KEY,
};

#[cfg(feature = "softpipe")]
pub use softpipe::SoftwareDisplayPipeA;

#[cfg(feature = "intel-gen7")]
pub use gen7::validator::{Gen7BatchValidator, Gen7DryRunReport};
