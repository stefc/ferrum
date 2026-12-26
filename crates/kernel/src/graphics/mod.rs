//! Grafikausgabe & Framebuffer (Sprints 2 & 3 / M2, M3).
//!
//! Enthält in Stufe 0 den Ring-0-CMOS-RTC-Reader für das Tageszeit-Lichtmodell.

#[cfg(any(
    all(target_arch = "x86_64", target_os = "none"),
    all(test, feature = "target-a1278")
))]
pub mod atlas;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod diag;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod footer;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod header;
#[cfg(any(
    all(target_arch = "x86_64", target_os = "none"),
    all(test, feature = "target-a1278")
))]
pub mod jetbrains_mono_data;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod shell_cmd;

/// Gebündelter Zeichenkontext für das HUD-Sprite-Panel (vermeidet überlange Parameterlisten).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub struct HudCanvas<'a> {
    pub atlas: &'a atlas::GlyphAtlas,
    pub spr: &'a mut [u32],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
    pub light: &'a ferrum_hal::gpu::LightingRig,
    pub scale: f32,
}
