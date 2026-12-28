//! FerrumOS Kernel (`no_std`).
//!
//! Architektur-Module orientieren sich an den Sprints in `docs/roadmap.md`:
//! - [`arch`]: GDT, IDT, Exceptions, ACPI, APIC & Timer (Sprints 3 & 5)
//! - [`mm`]: Frame-Allocator, Paging, Kernel-Heap (Sprint 4)
//! - [`graphics`]: Framebuffer-Primitiven, Bitmap-Font, Splash-Bild (Sprints 2 & 3)
//! - [`drivers`]: PCI, USB/EHCI/HID-Tastatur, AHCI, Intel HDA (Sprints 6–10)
//! - [`fs`]: Block-Device-Trait, GPT, FAT32 (Sprints 8 & 9)
//! - [`audio`]: PCM-Ausgabe & WAV-Boot-Sound (Sprints 10 & 11)
//! - [`terminal`]: Font-Rendering, Zellraster, VTE, Nerd Font (Sprints 12 & 13)
//! - [`shell`]: Interaktive Shell mit `uutils`-inspirierten Befehlen (Sprints 13 & 14)

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod arch;
pub mod audio;
pub mod drivers;
pub mod fs;
pub mod graphics;
#[cfg_attr(
    any(
        all(target_arch = "x86_64", target_os = "none"),
        not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))
    ),
    allow(dead_code)
)]
pub mod hud;
pub mod input;
pub mod ipc;
pub mod media_worker;
pub mod mm;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub mod panic;
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub mod platform;
pub mod proc;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub mod runtime;
pub mod sched;
pub mod services;
pub mod shell;
pub mod terminal;
pub mod tty;

use ferrum_common::BootInfo;

/// Zentraler Kernel-Einstiegspunkt nach `ExitBootServices` (Sprint 3 / M3).
pub fn init(_boot_info: &BootInfo) {
    // Wird ab Sprint 3 schrittweise aufgebaut:
    // 1. graphics::init(boot_info.framebuffer)
    // 2. arch::init_exceptions()
    // 3. mm::init(...)
    // 4. arch::init_interrupts(boot_info.rsdp_addr)
    // 5. drivers::init()
    // 6. fs::init()
    // 7. audio::play_boot_sound()
    // 8. terminal::run_shell()
}
