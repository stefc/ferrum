//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `hwutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Bus-, Storage- und SMC-Befehle direkt ohne `run`:
//! `pci`/`lspci`, `usb`/`lsusb`, `lsblk`/`disks`, `gpt`, `blk`, `battery`, `smc`.
//!
//! Sämtliche Hardwarezugriffe laufen isoliert über `HwGateway` (`CAP_HW`, Slot `13`)
//! mit strikter Trennung zwischen `CAP_BIT_HW_RO` und `CAP_BIT_HW_CTRL` (`Phase A`).
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod common;
mod discovery;

use core::panic::PanicInfo;

use applets::{
    applet_battery, applet_blk, applet_gpt, applet_lsblk, applet_pci, applet_smc, applet_usb,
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
    applet_pci,
    applet_usb,
    applet_lsblk,
    applet_gpt,
    applet_blk,
    applet_battery,
    applet_smc,
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
