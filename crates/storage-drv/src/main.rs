//! Ed25519-signierter Ring-3-Massenspeicher-Treiber-Server `storage-drv.elf` (Microkernel `Phase B`).
//!
//! Betreibt die echten Block-Treiber (`AHCI`, `NVMe`, `USB-BOT` via Ring-3-IPC zu `usb-drv.elf`),
//! GPT-/MBR-Erkennung und die doppelte `WriteProtectPolicy` (`WPROT`) vollständig in Ring 3
//! innerhalb der isolierten `VT-d`-`Domain 3`.

#![no_std]
#![no_main]

extern crate alloc;

mod disk;
mod rpc;
mod state;
mod usb_bot;

use core::panic::PanicInfo;

use ferrum_user_rt::syscall::sys_exit;
use rpc::drv_main;

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[unsafe(no_mangle)]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(1)
}
