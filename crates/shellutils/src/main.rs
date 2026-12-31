//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `shellutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Shell-UI-Befehle & Streaming-Pipe-Filter direkt ohne `run`:
//! `help`, `clear`, `tty`, `history`, `utils`, `grep`, `head`, `tail`, `wc`, `xxd`.
//!
//! Pipe-Filter lesen ihren Eingabestrom direkt über `CAP_STDIO::OP_EXEC_READ_STDIN`
//! (mit minimalen Rechten `CAP_BIT_TTY_OUT` ohne VFS-/Hardware-Zugriff!).
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod common;
mod discovery;

use core::panic::PanicInfo;

use applets::{
    applet_clear, applet_echo, applet_grep, applet_head, applet_help, applet_history, applet_tail,
    applet_tty, applet_utils, applet_wc, applet_xxd,
};
use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 12] = [
    applet_discover,
    applet_help,
    applet_clear,
    applet_tty,
    applet_history,
    applet_utils,
    applet_grep,
    applet_head,
    applet_tail,
    applet_wc,
    applet_xxd,
    applet_echo,
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
