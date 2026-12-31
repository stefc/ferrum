//! USB-exklusives, Ed25519-signiertes Ring-3-Binary `install.elf` (`[UX-14]` `#62`).
//!
//! Linkt exklusiv `ferrum-install-fs` ein (`0 B` in Kernel, Bootloader oder `vfs-server.elf`),
//! wird niemals auf die Ziel-SSD kopiert und steht ausschließlich im USB-Live-Betrieb bereit.

#![no_std]
#![no_main]

extern crate alloc;

mod discovery;
mod install;

use core::panic::PanicInfo;

use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;
use install::applet_install;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 2] = [applet_discover, applet_install];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
