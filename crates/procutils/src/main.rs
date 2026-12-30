//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `procutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Prozess-, Scheduler- und IPC-Introspektions-Befehle
//! direkt ohne `run`: `ps`, `capls`, `ipctrace`, `ipcbench`, `sched`/`tasks`, `faulttest`, `drvkill`.
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod common;
mod discovery;

use core::panic::PanicInfo;

use applets::{
    applet_capls, applet_drvkill, applet_faulttest, applet_ipcbench, applet_ipctrace, applet_ps,
    applet_sched,
};
use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 8] = [
    applet_discover,
    applet_ps,
    applet_capls,
    applet_ipctrace,
    applet_ipcbench,
    applet_sched,
    applet_faulttest,
    applet_drvkill,
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
