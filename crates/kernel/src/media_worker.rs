//! Lockfreie `AMP light`-Zustandsmaschine für den zweiten CPU-Kern (`AP1`).
//!
//! `AP1` übernimmt parallel zum `BSP`-Treiber-Init das Vorbacken des `GLYPH_ATLAS`
//! (und optional `120-Hz`-Splash/Audio-Pump) mit strikt exklusivem Framebuffer-Besitz
//! pro Phase (`Acquire`/`Release`). Bei Single-Core-Systemen (`-smp 1`) bleibt der
//! Zustand nahtlos auf [`MediaPhase::IdleSingleCore`].

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Synchronisationsphase zwischen `BSP` (Kern 0) und `AP1` (Kern 1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaPhase {
    /// Single-Core-Fallback (`ap1_online == false`): `BSP` besitzt immer das GOP-VRAM.
    IdleSingleCore = 0,
    /// `AP1` ist aktiv und backt `GLYPH_ATLAS` / Splash-Ressourcen im RAM (besitzt FB).
    BootSplashAndPrebake = 1,
    /// `AP1`-Vorbacken abgeschlossen; wartet auf Handover-Freigabe des `BSP`.
    PrebakeDone = 2,
    /// `BSP` fordert exklusiven Framebuffer-Besitz für das HUD an.
    HandoverRequested = 3,
    /// `AP1` hat das GOP-VRAM endgültig abgegeben; `BSP` besitzt es exklusiv.
    HandoverAck = 4,
    /// Laufender HUD-Betrieb: `AP1` schläft stromsparend per `hlt` oder bedient Idle-Jobs.
    HudIdleOrAudio = 5,
    /// Crash-/Panic-Freeze: Partner-Kern sofort gestoppt, damit nur 1 Kern den Crash-Screen zeichnet.
    HaltedOnCrash = 6,
}

impl MediaPhase {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::BootSplashAndPrebake,
            2 => Self::PrebakeDone,
            3 => Self::HandoverRequested,
            4 => Self::HandoverAck,
            5 => Self::HudIdleOrAudio,
            6 => Self::HaltedOnCrash,
            _ => Self::IdleSingleCore,
        }
    }
}

/// Atomarer Kommunikationskanal zwischen `BSP` und `AP1` (`#[repr(C)]`, cacheline-nah).
pub struct MediaCoreChannel {
    phase: AtomicU8,
    ap1_online: AtomicBool,
    prebake_req_scale_q8: AtomicU8,
    prebake_done: AtomicBool,
    crash_freeze: AtomicBool,
}

impl MediaCoreChannel {
    pub const fn new() -> Self {
        Self {
            phase: AtomicU8::new(MediaPhase::IdleSingleCore as u8),
            ap1_online: AtomicBool::new(false),
            prebake_req_scale_q8: AtomicU8::new(0),
            prebake_done: AtomicBool::new(false),
            crash_freeze: AtomicBool::new(false),
        }
    }

    #[inline]
    pub fn phase(&self) -> MediaPhase {
        MediaPhase::from_u8(self.phase.load(Ordering::Acquire))
    }

    #[inline]
    pub fn is_ap1_online(&self) -> bool {
        self.ap1_online.load(Ordering::Acquire)
    }

    /// Aktiviert `AP1` und überträgt den initialen Framebuffer-/Prebake-Besitz an `AP1`.
    pub fn mark_ap1_online(&self) {
        self.ap1_online.store(true, Ordering::Release);
        let _ = self.phase.compare_exchange(
            MediaPhase::IdleSingleCore as u8,
            MediaPhase::BootSplashAndPrebake as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Fordert das Vorbacken des normalen `GLYPH_ATLAS` (`scale = 1.0` → `1` oder `2.0` → `2`)
    /// auf `AP1` an.
    pub fn request_atlas_prebake(&self, scale: f32) {
        let code = if scale >= 1.5 { 2 } else { 1 };
        self.prebake_req_scale_q8.store(code, Ordering::Release);
    }

    #[inline]
    pub fn take_prebake_scale(&self) -> Option<f32> {
        let code = self.prebake_req_scale_q8.swap(0, Ordering::AcqRel);
        match code {
            1 => Some(1.0),
            2 => Some(2.0),
            _ => None,
        }
    }

    /// Markiert das `AP1`-Vorbacken als abgeschlossen (`BootSplashAndPrebake -> PrebakeDone`).
    pub fn mark_prebake_done(&self) {
        self.prebake_done.store(true, Ordering::Release);
        let _ = self.phase.compare_exchange(
            MediaPhase::BootSplashAndPrebake as u8,
            MediaPhase::PrebakeDone as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn is_prebake_done(&self) -> bool {
        self.prebake_done.load(Ordering::Acquire)
    }

    /// `BSP` fordert das GOP-VRAM exklusiv für das HUD an.
    pub fn request_handover_to_hud(&self) {
        if !self.is_ap1_online() {
            return;
        }
        let cur = self.phase();
        if matches!(
            cur,
            MediaPhase::BootSplashAndPrebake | MediaPhase::PrebakeDone
        ) {
            self.phase
                .store(MediaPhase::HandoverRequested as u8, Ordering::Release);
        }
    }

    /// `AP1` bestätigt die Freigabe des GOP-VRAM (`HandoverRequested -> HandoverAck`).
    pub fn ack_handover_from_ap1(&self) -> bool {
        self.phase
            .compare_exchange(
                MediaPhase::HandoverRequested as u8,
                MediaPhase::HandoverAck as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// Überführt `AP1` nach erfolgtem Handover in den stromsparenden Idle-/Audio-Zustand.
    pub fn enter_hud_idle(&self) {
        let _ = self.phase.compare_exchange(
            MediaPhase::HandoverAck as u8,
            MediaPhase::HudIdleOrAudio as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Sofortiger Crash-/Panic-Stopp für beide Kerne (niemals gleichzeitiges VRAM-Schreiben!).
    pub fn trigger_crash_freeze(&self) {
        self.crash_freeze.store(true, Ordering::Release);
        self.phase
            .store(MediaPhase::HaltedOnCrash as u8, Ordering::Release);
    }

    #[inline]
    pub fn is_crash_frozen(&self) -> bool {
        self.crash_freeze.load(Ordering::Acquire) || self.phase() == MediaPhase::HaltedOnCrash
    }

    /// Exklusive Besitzprüfung für `AP1` (nur während `BootSplashAndPrebake` / `PrebakeDone`).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn ap1_owns_fb(&self) -> bool {
        if !self.is_ap1_online() || self.is_crash_frozen() {
            return false;
        }
        matches!(
            self.phase(),
            MediaPhase::BootSplashAndPrebake | MediaPhase::PrebakeDone
        )
    }

    /// Exklusive Besitzprüfung für `BSP` (niemals gleichzeitig mit `ap1_owns_fb()` `true`!).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn bsp_owns_fb(&self) -> bool {
        if !self.is_ap1_online() || self.is_crash_frozen() {
            return true;
        }
        matches!(
            self.phase(),
            MediaPhase::IdleSingleCore | MediaPhase::HandoverAck | MediaPhase::HudIdleOrAudio
        )
    }
}

impl Default for MediaCoreChannel {
    fn default() -> Self {
        Self::new()
    }
}

/// Globale `MediaCoreChannel`-Instanz zwischen `BSP` und `AP1`.
pub static MEDIA_CHANNEL: MediaCoreChannel = MediaCoreChannel::new();

/// Wartet auf `BSP`-Seite (unter Nachfüttern des Audio-Streams via `on_wait`), bis `AP1`
/// ein laufendes `GLYPH_ATLAS`-Prebake beendet und den exklusiven Framebuffer-Handover
/// quittiert hat (verhindert Data-Races auf `GLYPH_ATLAS` bei schnellem Retina-Boot).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn wait_handover_to_bsp_with_pump(tsc_hz: u64, mut on_wait: impl FnMut()) {
    if !MEDIA_CHANNEL.is_ap1_online() {
        return;
    }
    let max_wait_ticks = if tsc_hz > 0 {
        tsc_hz / 2 // max. 500 ms für Retina-Atlas-Prebake auf AP1
    } else {
        500_000_000
    };
    let pump_step_ticks = if tsc_hz > 0 {
        (tsc_hz / 200).max(100_000) // alle ~5 ms Audio nachfüttern
    } else {
        2_000_000
    };

    // 1. Falls AP1 gerade noch `GLYPH_ATLAS` backt, auf `PrebakeDone` warten (kein Doppel-Bake!).
    let t0 = crate::platform::read_tsc();
    let mut last_pump = t0;
    while MEDIA_CHANNEL.phase() == MediaPhase::BootSplashAndPrebake {
        let now = crate::platform::read_tsc();
        if now.wrapping_sub(t0) >= max_wait_ticks {
            break;
        }
        if now.wrapping_sub(last_pump) >= pump_step_ticks {
            last_pump = now;
            on_wait();
        }
        core::hint::spin_loop();
    }

    // 2. Handover anfordern und Quittung von AP1 abwarten.
    MEDIA_CHANNEL.request_handover_to_hud();
    let t1 = crate::platform::read_tsc();
    let ack_limit = (max_wait_ticks / 10).max(5_000_000);
    while crate::platform::read_tsc().wrapping_sub(t1) < ack_limit {
        let p = MEDIA_CHANNEL.phase();
        if matches!(
            p,
            MediaPhase::HandoverAck | MediaPhase::HudIdleOrAudio | MediaPhase::HaltedOnCrash
        ) {
            return;
        }
        core::hint::spin_loop();
    }
    // Sicherheits-Fallback, falls AP1 nicht rechtzeitig quittierte.
    MEDIA_CHANNEL
        .phase
        .store(MediaPhase::HandoverAck as u8, Ordering::Release);
}

/// Endlosschleife des zweiten CPU-Kerns (`AP1`): führt paralleles `GLYPH_ATLAS`-Vorbacken
/// aus, quittiert den Framebuffer-Handover und legt sich anschließend stromsparend schlafen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn ap1_main_loop() -> ! {
    loop {
        if MEDIA_CHANNEL.is_crash_frozen() {
            loop {
                unsafe {
                    core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
                }
            }
        }

        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        if let Some(scale) = MEDIA_CHANNEL.take_prebake_scale() {
            // SAFETY: Nur AP1 initialisiert `GLYPH_ATLAS`, solange `prebake_done == false` ist.
            let atlas = unsafe { &mut *core::ptr::addr_of_mut!(crate::runtime::GLYPH_ATLAS) };
            if !atlas.initialized {
                atlas.bake_ascii_with_pump(scale, || {});
            }
            MEDIA_CHANNEL.mark_prebake_done();
            let _ = crate::services::TTY_LOG_INBOX
                .lock()
                .push_str("[AP1] GLYPH_ATLAS prebake done\n");
            continue;
        }

        if MEDIA_CHANNEL.phase() == MediaPhase::HandoverRequested {
            let _ = MEDIA_CHANNEL.ack_handover_from_ap1();
            MEDIA_CHANNEL.enter_hud_idle();
            continue;
        }

        // Nach erfolgtem Handover in echten `hlt`-Tiefschlaf wechseln (0% CPU-/SMT-Last!).
        if matches!(
            MEDIA_CHANNEL.phase(),
            MediaPhase::HandoverAck | MediaPhase::HudIdleOrAudio
        ) {
            MEDIA_CHANNEL.enter_hud_idle();
            loop {
                unsafe {
                    core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
                }
            }
        } else {
            core::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_channel_state_transitions_enforce_exclusive_fb_ownership() {
        let ch = MediaCoreChannel::new();

        // Single-Core-Fallback (`ap1_online == false`)
        assert!(!ch.is_ap1_online());
        assert!(ch.bsp_owns_fb());
        assert!(!ch.ap1_owns_fb());

        // AP1 online -> exklusiver FB-Besitz geht auf AP1 über.
        ch.mark_ap1_online();
        assert_eq!(ch.phase(), MediaPhase::BootSplashAndPrebake);
        assert!(ch.ap1_owns_fb());
        assert!(!ch.bsp_owns_fb());

        // Prebake-Anforderung & Abschluss
        ch.request_atlas_prebake(2.0);
        assert_eq!(ch.take_prebake_scale(), Some(2.0));
        assert_eq!(ch.take_prebake_scale(), None);
        ch.mark_prebake_done();
        assert_eq!(ch.phase(), MediaPhase::PrebakeDone);
        assert!(ch.is_prebake_done());
        assert!(ch.ap1_owns_fb());
        assert!(!ch.bsp_owns_fb());

        // Handover-Schranke: während `HandoverRequested` darf KEIN Kern blind schreiben!
        ch.request_handover_to_hud();
        assert_eq!(ch.phase(), MediaPhase::HandoverRequested);
        assert!(!ch.ap1_owns_fb());
        assert!(!ch.bsp_owns_fb());

        // AP1 quittiert -> BSP besitzt exklusiv das GOP-VRAM.
        assert!(ch.ack_handover_from_ap1());
        assert_eq!(ch.phase(), MediaPhase::HandoverAck);
        assert!(!ch.ap1_owns_fb());
        assert!(ch.bsp_owns_fb());

        ch.enter_hud_idle();
        assert_eq!(ch.phase(), MediaPhase::HudIdleOrAudio);
        assert!(!ch.ap1_owns_fb());
        assert!(ch.bsp_owns_fb());

        // Crash-Freeze stoppt AP1 sofort und überlässt BSP den Crash-Screen.
        ch.trigger_crash_freeze();
        assert!(ch.is_crash_frozen());
        assert!(!ch.ap1_owns_fb());
        assert!(ch.bsp_owns_fb());
    }
}
