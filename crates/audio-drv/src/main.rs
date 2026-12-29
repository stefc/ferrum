//! Ed25519-signierter Ring-3-Audio-Treiber-Server `audio-drv.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Betreibt die Laufzeit-Fortsetzung des HDA-One-Shot-Boot-Chimes isoliert in `VT-d` `Domain 4`
//! über `DeviceMmio` (`HDA BAR0`), `PciDevice` und `DmaMem`, meldet `OP_AUDIO_ONESHOT_DONE`
//! für das Stufe-B-UEFI-Memory-Reclaim und unterstützt `OP_AUDIO_STOP_FOR_SHUTDOWN` sowie
//! `OP_DRV_INJECT_FAULT` (`drvkill audio`).

#![no_std]
#![no_main]

use core::panic::PanicInfo;

use ferrum_audio_drv::{
    AudioServerState, OP_AUDIO_ONESHOT_DONE, OP_AUDIO_STATUS, OP_AUDIO_STOP_FOR_SHUTDOWN,
    OP_DRV_INJECT_FAULT,
};
use ferrum_user_rt::syscall::{sys_exit, sys_recv, sys_reply, sys_yield};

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

/// Einsprungpunkt des überwachten Ring-3-Audio-Treiber-Servers (`audio-drv.elf`).
#[no_mangle]
pub extern "C" fn applet_audio_drv_main() -> ! {
    let mut state = AudioServerState::new(0);

    loop {
        let msg = sys_recv(0, 0);
        if msg.status != 0 {
            sys_yield();
            continue;
        }
        match msg.op_code {
            OP_AUDIO_STATUS => {
                let _ = sys_reply(msg.reply_cap, 0, state.status_words());
            }
            OP_AUDIO_ONESHOT_DONE => {
                state.mark_oneshot_done();
                let _ = sys_reply(msg.reply_cap, 0, state.status_words());
            }
            OP_AUDIO_STOP_FOR_SHUTDOWN => {
                state.stop_for_shutdown();
                let _ = sys_reply(msg.reply_cap, 0, state.status_words());
            }
            OP_DRV_INJECT_FAULT => {
                // Kontrollierter Ring-3-Fault für `drvkill audio` (Null-Deref -> #PF).
                unsafe {
                    let _ = core::ptr::read_volatile(0usize as *const u64);
                }
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
            _ => {
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
        }
    }
}
