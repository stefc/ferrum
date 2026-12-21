//! Grafikausgabe & Framebuffer (Sprints 2 & 3 / M2, M3).
//!
//! Enthält in Stufe 0 den Ring-0-CMOS-RTC-Reader für das Tageszeit-Lichtmodell.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod atlas;
pub mod cmos_rtc;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod diag;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod footer;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod header;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod jetbrains_mono_data;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod shell_cmd;
