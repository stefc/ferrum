//! Deterministisches Software-Key-Repeat (Typematic) auf Basis der ms-Zeitbasis.

use super::event::{DecodedKey, InputEvent, KeyAction, Modifiers};

/// Standard-Verzögerung bis zur ersten Wiederholung in Millisekunden.
pub const DEFAULT_INITIAL_DELAY_MS: u32 = 400;
/// Standard-Intervall zwischen zwei Wiederholungen in Millisekunden (~30 Hz).
pub const DEFAULT_REPEAT_INTERVAL_MS: u32 = 33;

/// Prüft, ob eine dekodierte Taste für Software-Key-Repeat freigegeben ist.
///
/// Bewusst ausgeschlossen sind `Enter`, `Escape`, `Control(_)` und `None`,
/// damit kein Shell-Befehl (z. B. `reboot`) versehentlich doppelt abgesendet wird.
#[inline]
pub const fn is_repeatable(decoded: DecodedKey) -> bool {
    matches!(
        decoded,
        DecodedKey::Unicode(_)
            | DecodedKey::Backspace
            | DecodedKey::Delete
            | DecodedKey::ArrowUp
            | DecodedKey::ArrowDown
            | DecodedKey::ArrowLeft
            | DecodedKey::ArrowRight
            | DecodedKey::PageUp
            | DecodedKey::PageDown
            | DecodedKey::ScrollLineUp
            | DecodedKey::ScrollLineDown
    )
}

/// Zustandsmaschine für Software-Key-Repeat (`Last-Key-Wins`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRepeatEngine {
    pub initial_delay_ms: u32,
    pub repeat_interval_ms: u32,
    active_usage: Option<u8>,
    active_decoded: DecodedKey,
    active_mods: Modifiers,
    next_fire_ms: u64,
}

impl KeyRepeatEngine {
    /// Erstellt eine Engine mit den Standardwerten (`400 ms` / `33 ms`).
    pub const fn new() -> Self {
        Self {
            initial_delay_ms: DEFAULT_INITIAL_DELAY_MS,
            repeat_interval_ms: DEFAULT_REPEAT_INTERVAL_MS,
            active_usage: None,
            active_decoded: DecodedKey::None,
            active_mods: Modifiers::new(0, false),
            next_fire_ms: 0,
        }
    }

    /// Aktualisiert die Repeat-Raten zur Laufzeit (z. B. via `kbd rate`).
    pub fn set_rates(&mut self, initial_delay_ms: u32, repeat_interval_ms: u32) {
        self.initial_delay_ms = initial_delay_ms;
        self.repeat_interval_ms = repeat_interval_ms.max(1);
    }

    /// Beendet eine laufende Wiederholung sofort.
    #[inline]
    pub fn stop(&mut self) {
        self.active_usage = None;
        self.active_decoded = DecodedKey::None;
        self.next_fire_ms = 0;
    }

    /// Stoppt die Wiederholung, falls sich die aktiven Modifier geändert haben.
    #[inline]
    pub fn on_modifier_change(&mut self, mods: Modifiers) {
        if self.active_usage.is_some() && !self.active_mods.same_chord(mods) {
            self.stop();
        }
    }

    /// Verarbeitet einen Tastenübergang (`Press` / `Release`).
    ///
    /// Bei `Press` einer wiederholbaren Taste gilt `Last-Key-Wins`.
    /// Bei `Release` der aktiven Taste oder bei Modifier-Wechsel wird gestoppt.
    pub fn on_key_transition(
        &mut self,
        usage: u8,
        action: KeyAction,
        decoded: DecodedKey,
        mods: Modifiers,
        now_ms: u64,
    ) {
        match action {
            KeyAction::Press => {
                if self.active_usage.is_some() && !self.active_mods.same_chord(mods) {
                    self.stop();
                }
                if is_repeatable(decoded) {
                    self.active_usage = Some(usage);
                    self.active_decoded = decoded;
                    self.active_mods = mods;
                    self.next_fire_ms = now_ms.saturating_add(self.initial_delay_ms as u64);
                }
            }
            KeyAction::Release => {
                if self.active_usage == Some(usage)
                    || (self.active_usage.is_some() && !self.active_mods.same_chord(mods))
                {
                    self.stop();
                }
            }
            KeyAction::Repeat => {}
        }
    }

    /// Liefert bei fälliger Deadline maximal **ein** [`KeyAction::Repeat`]-Event
    /// pro Aufruf (burst-sicher bei verspäteten Ticks).
    pub fn poll_repeat(&mut self, now_ms: u64) -> Option<InputEvent> {
        let usage = self.active_usage?;
        if now_ms < self.next_fire_ms {
            return None;
        }
        let interval = self.repeat_interval_ms.max(1) as u64;
        self.next_fire_ms = now_ms.saturating_add(interval);
        Some(InputEvent {
            usage,
            action: KeyAction::Repeat,
            modifiers: self.active_mods,
            decoded: self.active_decoded,
            timestamp_ms: now_ms,
        })
    }

    /// Gibt den aktuell wiederholten Usage-Code zurück, sofern aktiv.
    #[inline]
    pub const fn active_usage(&self) -> Option<u8> {
        self.active_usage
    }

    /// Liefert die aktuell physisch gehaltene wiederholbare Taste (`Press` bis `Release`
    /// oder Modifier-Wechsel) für kontinuierliche 120-Hz-Scroll-Physik.
    #[inline]
    pub const fn active_decoded(&self) -> Option<DecodedKey> {
        if self.active_usage.is_some() {
            Some(self.active_decoded)
        } else {
            None
        }
    }
}

impl Default for KeyRepeatEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::MOD_LEFT_SHIFT;

    #[test]
    fn typematic_fires_after_400ms_and_stops_on_release_or_modifier_change() {
        let mut engine = KeyRepeatEngine::new();
        let none = Modifiers::default();
        let key_a = DecodedKey::Unicode('a');

        engine.on_key_transition(0x04, KeyAction::Press, key_a, none, 0);
        assert_eq!(engine.poll_repeat(0), None);
        assert_eq!(engine.poll_repeat(399), None);

        let ev1 = engine.poll_repeat(400).expect("1. Repeat bei 400 ms");
        assert_eq!(ev1.action, KeyAction::Repeat);
        assert_eq!(ev1.usage, 0x04);
        assert_eq!(ev1.decoded, key_a);
        assert_eq!(ev1.timestamp_ms, 400);

        assert_eq!(engine.poll_repeat(432), None);
        let ev2 = engine.poll_repeat(433).expect("2. Repeat bei 433 ms");
        assert_eq!(ev2.timestamp_ms, 433);

        let ev3 = engine.poll_repeat(466).expect("3. Repeat bei 466 ms");
        assert_eq!(ev3.timestamp_ms, 466);

        // Release bei 470 ms stoppt Typematic sofort.
        engine.on_key_transition(0x04, KeyAction::Release, key_a, none, 470);
        assert_eq!(engine.poll_repeat(500), None);

        // Modifier-Wechsel stoppt ebenfalls sofort.
        engine.on_key_transition(0x04, KeyAction::Press, key_a, none, 600);
        assert!(engine.poll_repeat(1000).is_some());
        engine.on_modifier_change(Modifiers::from_raw(MOD_LEFT_SHIFT));
        assert_eq!(engine.poll_repeat(1050), None);

        // Shift+Up (`ScrollLineUp`) ist wiederholbar, meldet `active_decoded` und stoppt
        // sowohl bei Key-Release als auch beim Loslassen von Shift.
        let shift = Modifiers::from_raw(MOD_LEFT_SHIFT);
        engine.on_key_transition(
            0x52,
            KeyAction::Press,
            DecodedKey::ScrollLineUp,
            shift,
            2000,
        );
        assert_eq!(engine.active_decoded(), Some(DecodedKey::ScrollLineUp));
        let rev = engine
            .poll_repeat(2400)
            .expect("Shift+Up muss nach 400 ms wiederholen");
        assert_eq!(rev.decoded, DecodedKey::ScrollLineUp);
        engine.on_modifier_change(none);
        assert_eq!(engine.active_decoded(), None);
        assert_eq!(engine.poll_repeat(2500), None);
    }
}
