//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `kbdutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` den Tastatur-Befehl `kbd` (`--status`, `--events`, `layout`, `rate`)
//! direkt ohne `run` über das `Phase-A`-Gateway `KbdGateway` (`Slot 6`).
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod discovery;

use core::panic::PanicInfo;

use applets::applet_kbd;
use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 2] = [applet_discover, applet_kbd];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
