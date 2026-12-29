//! Schlanker, `0`-HAL-Ring-0-Client-Proxy für den Ring-3-Audio-Treiber-Server `audio-drv.elf`.
//!
//! Delegiert die Fortsetzung des One-Shot-Boot-Chimes vollständig an `audio-drv.elf` (`VT-d`
//! `Domain 4`) über `DeviceMmio` (`HDA BAR0`), `PciDevice` und externe Handoff-`DmaMem`-Handles.
//! Enthält keinerlei Code oder Symbole aus `ferrum-hal-audio`!

use ferrum_common::drv_ipc::{
    AudioInitHandoffWire, OP_AUDIO_INIT_HANDOFF, OP_AUDIO_PUMP, OP_AUDIO_STOP_FOR_SHUTDOWN,
};
use ferrum_common::BootInfo;

use crate::ipc::dma_mem::DMA_MEM_TABLE;
use crate::ipc::driver_rpc::{call_service_rpc, call_service_words};
use crate::ipc::pci_cap::encode_bdf;
use crate::mm::vtd::VTD_DOMAIN_AUDIO;
use crate::proc::handle::{HandleEntry, ProcessId, RIGHT_READ, RIGHT_WRITE};
use crate::proc::supervisor::{spawn_and_start_service, ServiceId, SUPERVISOR};

/// Ring-0-Steuer-Handle für den laufenden Ring-3-Audio-Server (`audio-drv.elf`).
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioDriverClient {
    active: bool,
    oneshot_done: bool,
    sd_base_virt: u64,
}

impl AudioDriverClient {
    pub const fn inactive() -> Self {
        Self {
            active: false,
            oneshot_done: true,
            sd_base_virt: 0,
        }
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active && !self.oneshot_done
    }

    #[inline]
    #[allow(dead_code)]
    pub const fn is_oneshot_done(&self) -> bool {
        self.oneshot_done
    }

    /// Startet `audio-drv.elf` in Ring 3 und übergibt (falls vom Bootloader aktiv) den
    /// `AudioHandoffState` inkl. `HDA BAR0`, `PCM-Ring` und `Song`-Mapping.
    #[inline(never)]
    pub fn start_from_boot_info(boot_info: &BootInfo) -> Self {
        let mut client = Self::inactive();
        let handoff = boot_info.audio;
        let bdf = encode_bdf(handoff.pci_bus, handoff.pci_dev, handoff.pci_func);

        let mut init_wire: Option<AudioInitHandoffWire> = None;

        if handoff.active && handoff.sd_base != 0 && handoff.pcm_phys != 0 && handoff.song_addr != 0
        {
            let sd_page_phys = handoff.sd_base & !0xFFF;
            let sd_page_off = (handoff.sd_base & 0xFFF) as u32;

            let pcm_page_phys = handoff.pcm_phys & !0xFFF;
            let pcm_page_off = (handoff.pcm_phys & 0xFFF) as u32;
            let pcm_span = handoff
                .ring_total_bytes
                .max(384 * 1024)
                .saturating_add(pcm_page_off as u64);
            let pcm_pages = (pcm_span as usize).div_ceil(4096);

            let song_page_phys = handoff.song_addr & !0xFFF;
            let song_page_off = (handoff.song_addr & 0xFFF) as u32;
            let song_span = (core::mem::size_of::<ferrum_common::audio_dt::Song>() as u64)
                .saturating_add(song_page_off as u64);
            let song_pages = (song_span as usize).div_ceil(4096);

            let pcm_dma_id = DMA_MEM_TABLE
                .lock()
                .register_external_handoff(
                    ProcessId::KERNEL_RPC,
                    VTD_DOMAIN_AUDIO,
                    bdf,
                    pcm_page_phys,
                    pcm_pages,
                )
                .ok();
            let song_dma_id = DMA_MEM_TABLE
                .lock()
                .register_external_handoff(
                    ProcessId::KERNEL_RPC,
                    VTD_DOMAIN_AUDIO,
                    bdf,
                    song_page_phys,
                    song_pages,
                )
                .ok();

            if let (Some(pcm_id), Some(song_id)) = (pcm_dma_id, song_dma_id) {
                let mut supv = SUPERVISOR.lock();
                supv.clear_hw_caps(ServiceId::Audio);
                let pci_slot = supv.push_hw_cap(
                    ServiceId::Audio,
                    HandleEntry::PciDevice {
                        bdf,
                        class_code: 0x040300,
                        allowed_bars_mask: 0x01,
                        rights: RIGHT_READ | RIGHT_WRITE,
                    },
                );
                let sd_slot = supv.push_hw_cap(
                    ServiceId::Audio,
                    HandleEntry::DeviceMmio {
                        bdf,
                        bar_idx: 0,
                        cache_wc: false,
                        base_phys: sd_page_phys,
                        page_count: 4,
                        rights: RIGHT_READ | RIGHT_WRITE,
                    },
                );
                let pcm_slot = supv.push_hw_cap(
                    ServiceId::Audio,
                    HandleEntry::DmaMem {
                        dma_id: pcm_id,
                        rights: RIGHT_READ | RIGHT_WRITE,
                    },
                );
                let song_slot = supv.push_hw_cap(
                    ServiceId::Audio,
                    HandleEntry::DmaMem {
                        dma_id: song_id,
                        rights: RIGHT_READ | RIGHT_WRITE,
                    },
                );
                drop(supv);

                if let (Some(ps), Some(ss), Some(pm), Some(sm)) =
                    (pci_slot, sd_slot, pcm_slot, song_slot)
                {
                    client.sd_base_virt = crate::mm::phys_to_virt(handoff.sd_base) as u64;
                    init_wire = Some(AudioInitHandoffWire {
                        handoff,
                        sd_page_off,
                        pcm_page_off,
                        song_page_off,
                        pci_cap_slot: ps,
                        sd_mmio_slot: ss,
                        pcm_dma_slot: pm,
                        song_dma_slot: sm,
                        bdf,
                        _pad: 0,
                    });
                }
            }
        }

        // `audio-drv.elf` immer als echten Ring-3-Daemon starten (auch ohne aktive HDA-Hardware,
        // damit `drvkill audio` stets einen echten Ring-3-Fault + Supervisor-Respawn auslöst!).
        if spawn_and_start_service(ServiceId::Audio).is_none() {
            return client;
        }

        if let Some(wire) = init_wire {
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&wire as *const AudioInitHandoffWire) as *const u8,
                    AudioInitHandoffWire::SIZE,
                )
            };
            if let Ok(rep) =
                call_service_rpc(ServiceId::Audio, OP_AUDIO_INIT_HANDOFF, [0; 5], bytes, None)
            {
                if rep.status == 0 && rep.words[0] != 0 {
                    client.active = true;
                    client.oneshot_done = false;
                    if rep.words[1] != 0 {
                        crate::platform::serial_write_str(
                            "[KERNEL] Audio PCI/MMIO/SD_CTL.RUN in Ring 3 reaktiviert!\n",
                        );
                    }
                    crate::platform::serial_write_str(
                        "[KERNEL] Audio-Handoff aktiv (audio-drv.elf in Ring 3)\n",
                    );
                }
            }
        }

        client
    }

    /// Pumpt den One-Shot-Chime über `audio-drv.elf` in Ring 3.
    /// Liefert `true`, sobald der One-Shot in diesem Schritt abgeschlossen wurde (löst Stufe-B-Reclaim aus).
    pub fn pump(&mut self, step_ms: u64) -> bool {
        if !self.active || self.oneshot_done {
            return false;
        }
        match call_service_words(ServiceId::Audio, OP_AUDIO_PUMP, [step_ms, 0, 0, 0, 0]) {
            Ok(rep) if rep.status == 0 => {
                if rep.words[1] != 0 || rep.words[0] == 0 {
                    self.active = false;
                    self.oneshot_done = true;
                    crate::platform::serial_write_str(
                        "[KERNEL] Boot-Sound beendet (audio-drv.elf One-Shot, kein Loop)\n",
                    );
                    return true;
                }
                false
            }
            _ => {
                // Bei Treiber-Fault: minimaler Notfall-SD_CTL.RUN=0 ohne `ferrum-hal-audio`,
                // damit Stufe-B-Reclaim nicht verklemmt!
                self.emergency_stop_sd_ctl();
                self.active = false;
                self.oneshot_done = true;
                true
            }
        }
    }

    /// Stoppt den Audio-Stream sauber vor `reboot`/`poweroff`.
    #[allow(dead_code)]
    pub fn stop_for_shutdown(&mut self) {
        if self.active {
            let _ = call_service_words(ServiceId::Audio, OP_AUDIO_STOP_FOR_SHUTDOWN, [0; 5]);
        }
        self.emergency_stop_sd_ctl();
        self.active = false;
        self.oneshot_done = true;
    }

    /// Direkter 4-Byte-MMIO-`SD_CTL.RUN = 0`-Stopp ohne jede `ferrum-hal-audio`-Abhängigkeit.
    fn emergency_stop_sd_ctl(&self) {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        if self.sd_base_virt != 0 {
            let sd_ctl = self.sd_base_virt as *mut u32;
            unsafe {
                let cur = core::ptr::read_volatile(sd_ctl);
                core::ptr::write_volatile(sd_ctl, cur & !0x02);
            }
        }
    }
}
