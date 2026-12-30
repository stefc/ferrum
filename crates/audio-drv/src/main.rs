//! Ed25519-signierter Ring-3-Audio-Treiber-Server `audio-drv.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Linkt `ferrum-hal-audio` (`intel-hda`, `cirrus`, `realtek`) direkt in Ring 3, übernimmt den
//! laufenden `AudioHandoffState` nach `ExitBootServices()` über `DeviceMmio` (`HDA BAR0`),
//! `PciDevice` und Handoff-`DmaMem` in `VT-d` `Domain 4`, pumpt den One-Shot-DDSP-Boot-Chime
//! bis zum sauberen Stream-Stopp und meldet `oneshot_done` für das Stufe-B-UEFI-Memory-Reclaim.

#![no_std]
#![no_main]

extern crate alloc;

mod rpc;

use core::panic::PanicInfo;

use ferrum_user_rt::syscall::sys_exit;
use rpc::applet_audio_drv_main;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(-1)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [applet_audio_drv_main];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_audio_drv_main()
}
