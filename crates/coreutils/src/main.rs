//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `coreutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Microkernel-Steuerungs- und Kern-Diagnosebefehle direkt ohne `run`:
//! `version`, `mem`, `heap`, `date`/`tz`/`clock`, `uptime`/`timer`/`irq`,
//! `sys`, `idt`, `acpi`, `bootchart`, `dmesg`, `audio`, `nvram`, `reboot`, `poweroff`/`shutdown`, `uname`.
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod common;
mod discovery;

use core::panic::PanicInfo;

use applets::{
    applet_bootchart, applet_date, applet_dmesg, applet_heap, applet_mem, applet_power, applet_sys,
    applet_sys_stream, applet_uname, applet_uptime, applet_version,
};
use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

/// Hält alle Multi-Entry-Applet-Einstiegspunkte trotz Release-LTO / `--gc-sections` im Binary.
#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 12] = [
    applet_discover,
    applet_mem,
    applet_date,
    applet_version,
    applet_heap,
    applet_sys,
    applet_uptime,
    applet_bootchart,
    applet_sys_stream,
    applet_dmesg,
    applet_power,
    applet_uname,
];

/// Standard-Einstiegspunkt (`e_entry`), delegiert an Applet `0` (`__discover`).
#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
