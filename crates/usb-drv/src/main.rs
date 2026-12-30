//! Ed25519-signierter Ring-3-USB-Treiber-Server (`usb-drv.elf`, Microkernel `Phase B`).
//!
//! Betreibt `ferrum-hal-usb` (`xHCI -> EHCI -> OHCI`, Multi-Tier-Hubs, HID-Boot-Keyboards &
//! USB-BOT-Bulk-Massenspeicher) vollständig isoliert in Ring 3 (`VT-d` `Domain 2`) auf Basis
//! von `UserHalPlatform`, `UserPciBus` und `IrqPulseHandle`.
//! Gebaut gegen `targets/x86_64-unknown-none-user-sse2.json` (**`0` AVX/SSE4.1/`lzcnt`**).

#![no_std]
#![no_main]

extern crate alloc;

mod bot;
mod hc;
mod hid;
mod rpc;
mod state;

use core::panic::PanicInfo;

use ferrum_user_rt::syscall::sys_exit;
use rpc::drv_main;

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(-1)
}
