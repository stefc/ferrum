//! Kernlogik des Ring-3-Audio-Treiber-Servers (`audio-drv.elf`, M12 Phase 6).
//!
//! Verwaltet den One-Shot-Boot-Chime-Zustand nach `ExitBootServices()` und meldet
//! `OP_AUDIO_ONESHOT_DONE` bzw. `OP_AUDIO_STOP_FOR_SHUTDOWN`, damit Ring 0 deterministisch
//! Stufe-B-UEFI-Memory-Reclaim freigeben kann.

#![cfg_attr(not(test), no_std)]

/// Opcode: Audio-Treiber-Status abfragen (`[active, oneshot_done, samples_pumped, codec_id, 0]`).
pub const OP_AUDIO_STATUS: u16 = 0x0700;
/// Opcode: One-Shot-Boot-Chime als beendet markieren und Stufe-B-Reclaim anstoßen.
pub const OP_AUDIO_ONESHOT_DONE: u16 = 0x0701;
/// Opcode: Audio-DMA sauber vor `reboot`/`poweroff` stoppen.
pub const OP_AUDIO_STOP_FOR_SHUTDOWN: u16 = 0x0702;
/// Opcode: Kontrollierten Test-Fault für `drvkill audio` auslösen.
pub const OP_DRV_INJECT_FAULT: u16 = 0x07FF;

/// Zustand des Ring-3-Audio-Servers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioServerState {
    pub active: bool,
    pub oneshot_done: bool,
    pub shutdown_stopped: bool,
    pub samples_pumped: u64,
    pub codec_id: u32,
}

impl AudioServerState {
    pub const fn new(codec_id: u32) -> Self {
        Self {
            active: true,
            oneshot_done: false,
            shutdown_stopped: false,
            samples_pumped: 0,
            codec_id,
        }
    }

    pub fn mark_oneshot_done(&mut self) {
        self.active = false;
        self.oneshot_done = true;
    }

    pub fn stop_for_shutdown(&mut self) {
        self.active = false;
        self.oneshot_done = true;
        self.shutdown_stopped = true;
    }

    pub fn status_words(&self) -> [u64; 5] {
        [
            self.active as u64,
            self.oneshot_done as u64,
            self.samples_pumped,
            self.codec_id as u64,
            self.shutdown_stopped as u64,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oneshot_and_shutdown_transition_cleanly() {
        let mut st = AudioServerState::new(0x1013_4206);
        assert!(st.active);
        assert!(!st.oneshot_done);
        st.mark_oneshot_done();
        assert!(!st.active);
        assert!(st.oneshot_done);
        st.stop_for_shutdown();
        assert!(st.shutdown_stopped);
        assert_eq!(st.status_words()[1], 1);
        assert_eq!(st.status_words()[4], 1);
    }
}
