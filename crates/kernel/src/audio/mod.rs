//! Audio-Subsystem des FerrumOS-Kernels (Sprints 10 & 11 / M10, M11).
//!
//! Stellt [`KernelHalPlatform`] (`RDTSC`-basiertes Stall) und die optionale
//! nahtlose Stream-Übernahme aus [`ferrum_common::AudioHandoffState`] bereit.
//! Durch Cargo-Features (`target-a1278`, `target-a1425`, `target-a1502`) wird
//! jeweils nur die benötigte Audio-HAL-Strategie einkompiliert.

use ferrum_common::{AudioHandoffState, HalPlatform};

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub use ferrum_hal::audio::{AudioDiagReport, AudioOutput, AudioStatus};

/// Bare-Metal-Plattform-Implementierung für den Kernel nach `ExitBootServices()`.
#[derive(Clone, Copy, Debug)]
pub struct KernelHalPlatform {
    tsc_hz: u64,
}

impl KernelHalPlatform {
    /// Erzeugt eine neue Kernel-Plattform-Instanz mit bekannter TSC-Frequenz.
    #[inline]
    pub const fn new(tsc_hz: u64) -> Self {
        Self { tsc_hz }
    }
}

impl HalPlatform for KernelHalPlatform {
    fn stall_us(&mut self, us: u64) {
        if self.tsc_hz == 0 {
            for _ in 0..us.saturating_mul(100) {
                core::hint::spin_loop();
            }
            return;
        }
        let target_ticks = ((us as u128).saturating_mul(self.tsc_hz as u128) / 1_000_000) as u64;
        let start = self.read_tsc();
        while self.read_tsc().wrapping_sub(start) < target_ticks {
            core::hint::spin_loop();
        }
    }

    fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
        // Wird mit dem Kernel-Frame-Allocator (Milestone 4) angebunden.
        None
    }

    fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
        None
    }

    fn free_pages(&mut self, _phys: u64, _pages: usize) {}

    #[inline]
    fn read_tsc(&self) -> u64 {
        #[cfg(target_arch = "x86_64")]
        {
            unsafe { core::arch::x86_64::_rdtsc() }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            0
        }
    }
}

/// Übernimmt einen vom Bootloader übergebenen Ring-DMA-Stream im Kernel.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub fn resume_audio(
    state: &AudioHandoffState,
    platform: &KernelHalPlatform,
) -> Option<AudioOutput> {
    AudioOutput::resume_from_handoff(state, platform.read_tsc())
}

/// Stub-Implementierung, falls kein Hardware-Target-Feature aktiv ist.
#[cfg(not(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
)))]
pub fn resume_audio(_state: &AudioHandoffState, _platform: &KernelHalPlatform) -> Option<()> {
    None
}
