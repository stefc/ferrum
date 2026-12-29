//! Ed25519-signierter Ring-3-Audio-Treiber-Server `audio-drv.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Linkt `ferrum-hal-audio` (`intel-hda`, `cirrus`, `realtek`) direkt in Ring 3, übernimmt den
//! laufenden `AudioHandoffState` nach `ExitBootServices()` über `DeviceMmio` (`HDA BAR0`),
//! `PciDevice` und Handoff-`DmaMem` in `VT-d` `Domain 4`, pumpt den One-Shot-DDSP-Boot-Chime
//! bis zum sauberen Stream-Stopp und meldet `oneshot_done` für das Stufe-B-UEFI-Memory-Reclaim.

#![no_std]
#![no_main]

extern crate alloc;

use core::panic::PanicInfo;

use ferrum_audio_drv::AudioServerState;
use ferrum_common::audio_dt::Song;
use ferrum_common::drv_ipc::{
    AudioInitHandoffWire, OP_AUDIO_INIT_HANDOFF, OP_AUDIO_INJECT_FAULT, OP_AUDIO_ONESHOT_DONE,
    OP_AUDIO_PUMP, OP_AUDIO_STATUS, OP_AUDIO_STOP_FOR_SHUTDOWN,
};
use ferrum_common::uabi::{
    CAP_DRV_DMA_POOL, CAP_DRV_XFER_SHMEM, DRV_XFER_SHMEM_BYTES, OP_DRV_INJECT_FAULT_COMMON,
};
use ferrum_common::HalPlatform;
use ferrum_hal_audio::AudioOutput;
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::pci_proxy::UserPciBus;
use ferrum_user_rt::syscall::{
    sys_exit, sys_mem_map, sys_recv, sys_reply, sys_yield, MEM_MAP_FLAG_WRITE,
};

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

/// Aktive Ring-3-HDA-One-Shot-Fortsetzung (`ferrum-hal-audio` in CPL=3).
struct LiveAudioContext {
    output: AudioOutput,
    song_ptr: *mut Song,
    prev_song_pos: usize,
    drain_left_ms: Option<u64>,
}

/// Einsprungpunkt des überwachten Ring-3-Audio-Treiber-Servers (`audio-drv.elf`).
#[no_mangle]
pub extern "C" fn applet_audio_drv_main() -> ! {
    let mut plat = UserHalPlatform::new(CAP_DRV_DMA_POOL, 2_000_000_000);
    let xfer_va = sys_mem_map(CAP_DRV_XFER_SHMEM, 0, MEM_MAP_FLAG_WRITE);
    let xfer_ptr = if xfer_va > 0 {
        xfer_va as *mut u8
    } else {
        core::ptr::null_mut()
    };

    let mut state = AudioServerState::new(0);
    state.active = false;
    state.oneshot_done = true;
    let mut live: Option<LiveAudioContext> = None;

    loop {
        let msg = sys_recv(0, 0);
        if msg.status != 0 {
            sys_yield();
            continue;
        }
        match msg.op_code {
            OP_AUDIO_INIT_HANDOFF => {
                let mut ok = 0u64;
                let mut reactivated = 0u64;
                if !xfer_ptr.is_null() && DRV_XFER_SHMEM_BYTES >= AudioInitHandoffWire::SIZE {
                    let wire = unsafe {
                        core::ptr::read_unaligned(xfer_ptr as *const AudioInitHandoffWire)
                    };
                    let mut handoff = wire.handoff;
                    let sd_va = sys_mem_map(wire.sd_mmio_slot, 0, MEM_MAP_FLAG_WRITE);
                    let pcm_va = sys_mem_map(wire.pcm_dma_slot, 0, MEM_MAP_FLAG_WRITE);
                    let song_va = sys_mem_map(wire.song_dma_slot, 0, MEM_MAP_FLAG_WRITE);
                    if sd_va > 0 && pcm_va > 0 && song_va > 0 {
                        let sd_base_va = (sd_va as u64).wrapping_add(wire.sd_page_off as u64);
                        let pcm_base_va = (pcm_va as u64).wrapping_add(wire.pcm_page_off as u64);
                        let song_ptr = ((song_va as usize)
                            .wrapping_add(wire.song_page_off as usize))
                            as *mut Song;

                        handoff.sd_base = sd_base_va;
                        handoff.pcm_phys = pcm_base_va;
                        let now_tsc = plat.read_tsc();
                        if let Some(out) = AudioOutput::resume_from_handoff(&handoff, now_tsc) {
                            let mut pci = UserPciBus::new(wire.pci_cap_slot, wire.bdf);
                            if out.ensure_pci_mmio_ready(&mut pci, &mut plat) {
                                reactivated = 1;
                            }
                            let prev_pos = unsafe { (*song_ptr).position() };
                            live = Some(LiveAudioContext {
                                output: out,
                                song_ptr,
                                prev_song_pos: prev_pos,
                                drain_left_ms: None,
                            });
                            state.active = true;
                            state.oneshot_done = false;
                            state.shutdown_stopped = false;
                            state.codec_id = handoff.strategy as u32;
                            ok = 1;
                        }
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [ok, reactivated, 0, 0, 0]);
            }
            OP_AUDIO_PUMP => {
                let step_ms = msg.words[0].max(1);
                let mut finished_now = false;
                let mut lpib = 0u32;
                if let Some(ref mut ctx) = live {
                    if let Some(ref mut left) = ctx.drain_left_ms {
                        if *left <= step_ms {
                            ctx.output.stop();
                            finished_now = true;
                        } else {
                            *left -= step_ms;
                        }
                    } else {
                        let song = unsafe { &mut *ctx.song_ptr };
                        ctx.output.pump(song, &plat);
                        state.samples_pumped = state.samples_pumped.saturating_add(1);
                        let cur_pos = song.position();
                        if cur_pos < ctx.prev_song_pos {
                            ctx.drain_left_ms = Some(1_500);
                        }
                        ctx.prev_song_pos = cur_pos;
                    }
                    lpib = ctx.output.lpib();
                }
                if finished_now {
                    live = None;
                    state.mark_oneshot_done();
                }
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        u64::from(state.active),
                        u64::from(state.oneshot_done),
                        state.samples_pumped,
                        lpib as u64,
                        0,
                    ],
                );
            }
            OP_AUDIO_STATUS => {
                let _ = sys_reply(msg.reply_cap, 0, state.status_words());
            }
            OP_AUDIO_ONESHOT_DONE => {
                if let Some(ref mut ctx) = live {
                    ctx.output.stop();
                }
                live = None;
                state.mark_oneshot_done();
                let _ = sys_reply(msg.reply_cap, 0, state.status_words());
            }
            OP_AUDIO_STOP_FOR_SHUTDOWN => {
                if let Some(ref mut ctx) = live {
                    ctx.output.stop();
                }
                live = None;
                state.stop_for_shutdown();
                let _ = sys_reply(msg.reply_cap, 0, state.status_words());
            }
            OP_DRV_INJECT_FAULT_COMMON | OP_AUDIO_INJECT_FAULT => {
                // Kontrollierter Ring-3-Fault für `drvkill audio` (Null-Deref -> #PF).
                unsafe {
                    core::arch::asm!("mov {0}, [0]", out(reg) _, options(nostack, readonly));
                }
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
            _ => {
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
        }
    }
}
