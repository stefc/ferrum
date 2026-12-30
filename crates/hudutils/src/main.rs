//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `hudutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` die HUD-/Display-/Licht-Befehle `fps`, `gpu`, `light`, `hud` und `fonts`
//! direkt ohne `run` über das `Phase-A`-Gateway `HudGateway` (`Slot 7`).
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod common;
mod discovery;

use core::panic::PanicInfo;

use applets::{applet_fonts, applet_fps, applet_gpu, applet_hud, applet_light};
use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 6] = [
    applet_discover,
    applet_fps,
    applet_gpu,
    applet_light,
    applet_hud,
    applet_fonts,
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
