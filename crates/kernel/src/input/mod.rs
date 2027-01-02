//! Hardwareunabhängiges Tastatur-Eingabesubsystem des Kernels.
//!
//! Bündelt Layout-Auflösung (`DeIso`, `MacDeIso`, `UsAnsi`), Dead-Key-Automat,
//! Software-Key-Repeat (`400 ms` / `33 ms`), LED-Status (`CapsLock`) und den
//! heap-freien Ringpuffer [`InputEventQueue`].

#![forbid(unsafe_code)]

pub mod event;
pub mod keymap;
pub mod repeat;

pub use event::{
    is_fn_power_shutdown, DecodedKey, InputEvent, InputEventQueue, KeyAction, KeyboardLayoutKind,
    LayoutPolicy, Modifiers, RawEventLogEntry, RecentRawEventRing, HID_USAGE_POWER, MOD_LEFT_ALT,
    MOD_LEFT_CTRL, MOD_LEFT_GUI, MOD_LEFT_SHIFT, MOD_RIGHT_ALT, MOD_RIGHT_CTRL, MOD_RIGHT_GUI,
    MOD_RIGHT_SHIFT, RECENT_RAW_EVENT_CAP,
};
pub use keymap::{DeadKey, KeyDecodeResult, KeymapState};
pub use repeat::{
    is_repeatable, KeyRepeatEngine, DEFAULT_INITIAL_DELAY_MS, DEFAULT_REPEAT_INTERVAL_MS,
};

/// USB-HID-LED-Bit für `CapsLock` (gemäß HID-Usage-Table Page `0x08`).
pub const HID_LED_CAPS_LOCK: u8 = 1 << 1;

/// Zeitfenster in Millisekunden für `Fast-ss` (`s` + `s` -> `ß`) auf US-Tastaturen.
pub const FAST_SS_WINDOW_MS: u64 = 180;

/// Zentrales Eingabe-Subsystem (rein sicheres Rust, heap-frei).
#[derive(Clone, Debug)]
pub struct InputSubsystem {
    pub layout_policy: LayoutPolicy,
    pub keymap: KeymapState,
    pub repeat: KeyRepeatEngine,
    pub queue: InputEventQueue<128>,
    pub recent_raw: RecentRawEventRing,
    pub modifiers: Modifiers,
    pub apple_fn: bool,
    pub led_mask: u8,
    last_us_s_ms: Option<u64>,
}

impl InputSubsystem {
    /// Erstellt ein neues Subsystem mit `AutoDe` und Standard-Repeat-Raten.
    pub const fn new() -> Self {
        Self::with_layout_policy(LayoutPolicy::AutoDe)
    }

    /// Erstellt ein neues Subsystem mit vorgegebener [`LayoutPolicy`] (z. B. aus NVRAM).
    pub const fn with_layout_policy(layout_policy: LayoutPolicy) -> Self {
        Self {
            layout_policy,
            keymap: KeymapState::new(),
            repeat: KeyRepeatEngine::new(),
            queue: InputEventQueue::new(),
            recent_raw: RecentRawEventRing::new(),
            modifiers: Modifiers::new(0, false),
            apple_fn: false,
            led_mask: 0,
            last_us_s_ms: None,
        }
    }

    /// Gibt zurück, ob die `CapsLock`-LED aktiv sein soll.
    #[inline]
    pub const fn caps_lock_led(&self) -> bool {
        (self.led_mask & HID_LED_CAPS_LOCK) != 0
    }

    /// Verarbeitet einen einzelnen HID-Tastenübergang ohne Apple-`Fn`.
    ///
    /// Gibt `true` zurück, wenn sich [`Self::led_mask`] geändert hat (z. B.
    /// durch `CapsLock`), damit der USB-Treiber `SET_REPORT` senden kann.
    #[allow(dead_code)]
    pub fn handle_transition(
        &mut self,
        usage: u8,
        pressed: bool,
        raw_mods: u8,
        is_apple: bool,
        now_ms: u64,
    ) -> bool {
        self.handle_transition_with_fn(usage, pressed, raw_mods, is_apple, false, now_ms)
    }

    /// Verarbeitet einen einzelnen HID-Tastenübergang inklusive Apple-`Fn`-Status
    /// (für `Fn+Pfeil hoch/runter` -> `PageUp`/`PageDown` auf MacBooks).
    pub fn handle_transition_with_fn(
        &mut self,
        usage: u8,
        pressed: bool,
        raw_mods: u8,
        is_apple: bool,
        apple_fn: bool,
        now_ms: u64,
    ) -> bool {
        self.recent_raw.record(RawEventLogEntry {
            usage,
            pressed,
            raw_mods,
            is_apple,
            timestamp_ms: now_ms,
        });

        let old_led_mask = self.led_mask;
        let mut caps_lock = self.modifiers.caps_lock;

        // `CapsLock` (Usage 0x39) schaltet beim Drücken um und synchronisiert die LED-Maske.
        if pressed && usage == 0x39 {
            caps_lock = !caps_lock;
            if caps_lock {
                self.led_mask |= HID_LED_CAPS_LOCK;
            } else {
                self.led_mask &= !HID_LED_CAPS_LOCK;
            }
        }

        let new_mods = Modifiers::new(raw_mods, caps_lock);
        if !new_mods.same_chord(self.modifiers) || apple_fn != self.apple_fn {
            self.repeat.on_modifier_change(new_mods);
            if apple_fn != self.apple_fn {
                self.repeat.stop();
            }
        }
        self.modifiers = new_mods;
        self.apple_fn = apple_fn;

        let layout = self.layout_policy.resolve(is_apple);

        if pressed {
            if is_fn_power_shutdown(usage, apple_fn, KeyAction::Press) {
                self.repeat.stop();
                let _ = self.queue.push(InputEvent {
                    usage,
                    action: KeyAction::Press,
                    modifiers: new_mods,
                    decoded: DecodedKey::None,
                    timestamp_ms: now_ms,
                });
                return self.led_mask != old_led_mask;
            }
            let is_us_layout = matches!(
                layout,
                KeyboardLayoutKind::UsAnsi | KeyboardLayoutKind::MacUsAnsi
            );
            let result = self
                .keymap
                .process_usage_with_fn(usage, new_mods, layout, apple_fn);
            if result.count == 1
                && result.keys[0] == DecodedKey::Unicode('s')
                && is_us_layout
                && !new_mods.ctrl()
                && !new_mods.alt()
                && !new_mods.gui()
            {
                if let Some(prev_ms) = self.last_us_s_ms {
                    if now_ms.saturating_sub(prev_ms) <= FAST_SS_WINDOW_MS {
                        self.last_us_s_ms = None;
                        for decoded in [DecodedKey::Backspace, DecodedKey::Unicode('ß')] {
                            self.queue.push(InputEvent {
                                usage,
                                action: KeyAction::Press,
                                modifiers: new_mods,
                                decoded,
                                timestamp_ms: now_ms,
                            });
                        }
                        self.repeat.on_key_transition(
                            usage,
                            KeyAction::Press,
                            DecodedKey::Unicode('ß'),
                            new_mods,
                            now_ms,
                        );
                        return self.led_mask != old_led_mask;
                    }
                }
                self.last_us_s_ms = Some(now_ms);
            } else if usage < 0xE0 && usage != 0x39 {
                self.last_us_s_ms = None;
            }
            if result.count == 0 {
                self.repeat.on_key_transition(
                    usage,
                    KeyAction::Press,
                    DecodedKey::None,
                    new_mods,
                    now_ms,
                );
            } else {
                for &decoded in result.as_slice() {
                    let ev = InputEvent {
                        usage,
                        action: KeyAction::Press,
                        modifiers: new_mods,
                        decoded,
                        timestamp_ms: now_ms,
                    };
                    self.queue.push(ev);
                    self.repeat.on_key_transition(
                        usage,
                        KeyAction::Press,
                        decoded,
                        new_mods,
                        now_ms,
                    );
                }
            }
        } else {
            self.repeat.on_key_transition(
                usage,
                KeyAction::Release,
                DecodedKey::None,
                new_mods,
                now_ms,
            );
            let ev = InputEvent {
                usage,
                action: KeyAction::Release,
                modifiers: new_mods,
                decoded: DecodedKey::None,
                timestamp_ms: now_ms,
            };
            self.queue.push(ev);
        }

        self.led_mask != old_led_mask
    }

    /// Beendet eine laufende Tastenwiederholung sofort (z. B. nach USB-Rescan, wenn die
    /// Release-Events gehaltener Tasten verloren gegangen sind).
    #[inline]
    pub fn stop_repeat(&mut self) {
        self.repeat.stop();
    }

    /// Prüft die Repeat-Engine und reiht ein ggf. fälliges `Repeat`-Event in die Queue ein.
    pub fn poll_repeat(&mut self, now_ms: u64) {
        if let Some(ev) = self.repeat.poll_repeat(now_ms) {
            self.queue.push(ev);
        }
    }

    /// Entnimmt das nächste Event aus der Queue.
    #[inline]
    pub fn pop_event(&mut self) -> Option<InputEvent> {
        self.queue.pop()
    }

    /// Meldet `true`, wenn mindestens ein unverarbeitetes Eingabe-Event ansteht.
    #[inline]
    pub fn has_pending(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Liefert die aktuell gedrückt gehaltene Zeilen-Scroll-Richtung (`+1` = `Shift+Up`,
    /// `-1` = `Shift+Down`, `0` = keine Scroll-Taste gehalten).
    #[inline]
    pub const fn held_scroll_dir(&self) -> i8 {
        match self.repeat.active_decoded() {
            Some(DecodedKey::ScrollLineUp) => 1,
            Some(DecodedKey::ScrollLineDown) => -1,
            _ => 0,
        }
    }
}

impl Default for InputSubsystem {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fn_power_shutdown_requires_fn_and_press() {
        assert!(is_fn_power_shutdown(
            HID_USAGE_POWER,
            true,
            KeyAction::Press
        ));
        assert!(!is_fn_power_shutdown(
            HID_USAGE_POWER,
            false,
            KeyAction::Press
        ));
        assert!(!is_fn_power_shutdown(
            HID_USAGE_POWER,
            true,
            KeyAction::Release
        ));
        assert!(!is_fn_power_shutdown(
            HID_USAGE_POWER,
            true,
            KeyAction::Repeat
        ));
        assert!(!is_fn_power_shutdown(0x04, true, KeyAction::Press));
    }

    #[test]
    fn input_subsystem_enqueues_power_event_only_with_fn() {
        let mut sub = InputSubsystem::new();
        let _ = sub.handle_transition_with_fn(HID_USAGE_POWER, true, 0, true, false, 100);
        assert!(sub.pop_event().is_none());

        let _ = sub.handle_transition_with_fn(HID_USAGE_POWER, true, 0, true, true, 200);
        let ev = sub.pop_event().expect("Fn+PowerOn event expected");
        assert_eq!(ev.usage, HID_USAGE_POWER);
        assert_eq!(ev.action, KeyAction::Press);
    }

    #[test]
    fn us_fast_ss_produces_eszett_within_window() {
        let mut sys = InputSubsystem::new();
        sys.layout_policy = LayoutPolicy::AutoUs;

        // Erstes 's' bei t=100ms -> 's'
        sys.handle_transition(0x16, true, 0, false, 100);
        sys.handle_transition(0x16, false, 0, false, 120);
        assert_eq!(sys.pop_event().unwrap().decoded, DecodedKey::Unicode('s'));
        assert_eq!(sys.pop_event().unwrap().decoded, DecodedKey::None);

        // Zweites 's' bei t=200ms (100ms Abstand <= FAST_SS_WINDOW_MS) -> Backspace + 'ß'
        sys.handle_transition(0x16, true, 0, false, 200);
        assert_eq!(sys.pop_event().unwrap().decoded, DecodedKey::Backspace);
        assert_eq!(sys.pop_event().unwrap().decoded, DecodedKey::Unicode('ß'));

        // Drittes 's' bei t=250ms -> normales 's' (kein ßß)
        sys.handle_transition(0x16, true, 0, false, 250);
        assert_eq!(sys.pop_event().unwrap().decoded, DecodedKey::Unicode('s'));
    }
}
