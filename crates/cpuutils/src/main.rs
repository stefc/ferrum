//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `cpuutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Low-Level-CPU-, MMU- und ELF-Inspektionsbefehle direkt
//! ohne `run`: `cpuid` (100 % nativ in Ring 3 ohne Kernel-Gateway!), `msr`, `ptwalk`, `elfinfo`.
//! (`trap` verbleibt bewusst als einziges Kernel-Trap-Builtin in Ring 0.)
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod common;
mod discovery;

use core::panic::PanicInfo;

use applets::{applet_cpuid, applet_elfinfo, applet_msr, applet_ptwalk};
use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 5] = [
    applet_discover,
    applet_cpuid,
    applet_msr,
    applet_ptwalk,
    applet_elfinfo,
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
