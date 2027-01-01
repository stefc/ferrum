//! USB-HID-Boot-Keyboard-Treiber (`03:01:01`) für FerrumOS (`#![no_std]`).
//!
//! Stellt die HID-Class-`SetupPacket`-Helfer (`SET_PROTOCOL`, `SET_IDLE`,
//! `SET_REPORT`) sowie eine zustandshaltende 8-/9-Byte-Boot-Report-Differenzmaschine
//! ([`HidBootKeyboard`]) bereit.

use crate::ch9::{SetupPacket, BM_DIR_OUT, BM_TYPE_CLASS};

/// Empfänger: Interface (`0x01`).
const BM_RECIP_INTERFACE: u8 = 0x01;

/// HID-Class-Request: `SET_REPORT` (`0x09`).
pub const REQ_HID_SET_REPORT: u8 = 0x09;
/// HID-Class-Request: `SET_IDLE` (`0x0A`).
pub const REQ_HID_SET_IDLE: u8 = 0x0A;
/// HID-Class-Request: `SET_PROTOCOL` (`0x0B`).
pub const REQ_HID_SET_PROTOCOL: u8 = 0x0B;

/// Boot-Protokoll (`wValue = 0`).
pub const HID_PROTOCOL_BOOT: u16 = 0x0000;
/// Report-Protokoll (`wValue = 1`).
pub const HID_PROTOCOL_REPORT: u16 = 0x0001;

/// Output-Report-Typ für `SET_REPORT` (`0x0200`).
const HID_REPORT_TYPE_OUTPUT: u16 = 0x0200;

/// LED-Bitmaske: `NumLock`.
pub const HID_LED_NUM_LOCK: u8 = 1 << 0;
/// LED-Bitmaske: `CapsLock`.
pub const HID_LED_CAPS_LOCK: u8 = 1 << 1;
/// LED-Bitmaske: `ScrollLock`.
pub const HID_LED_SCROLL_LOCK: u8 = 1 << 2;

/// Modifier-Bit: Linkes `Ctrl` (`Usage 0xE0`).
pub const HID_MOD_LCTRL: u8 = 1 << 0;
/// Modifier-Bit: Linkes `Shift` (`Usage 0xE1`).
pub const HID_MOD_LSHIFT: u8 = 1 << 1;
/// Modifier-Bit: Linkes `Alt` (`Usage 0xE2`).
pub const HID_MOD_LALT: u8 = 1 << 2;
/// Modifier-Bit: Linkes `GUI` / `Command` (`Usage 0xE3`).
pub const HID_MOD_LGUI: u8 = 1 << 3;
/// Modifier-Bit: Rechtes `Ctrl` (`Usage 0xE4`).
pub const HID_MOD_RCTRL: u8 = 1 << 4;
/// Modifier-Bit: Rechtes `Shift` (`Usage 0xE5`).
pub const HID_MOD_RSHIFT: u8 = 1 << 5;
/// Modifier-Bit: Rechtes `Alt` / `AltGr` (`Usage 0xE6`).
pub const HID_MOD_RALT: u8 = 1 << 6;
/// Modifier-Bit: Rechtes `GUI` / `Command` (`Usage 0xE7`).
pub const HID_MOD_RGUI: u8 = 1 << 7;

/// HID-Usage-ID für `ErrorRollOver` (6KRO-Überlauf/Phantomzustand).
pub const HID_USAGE_ERROR_ROLLOVER: u8 = 0x01;
/// Erste gültige Nicht-Fehler-Tasten-Usage-ID im Boot-Protokoll.
const HID_USAGE_FIRST_KEY: u8 = 0x04;
/// Basis-Usage-ID für Modifier-Tasten (`0xE0..=0xE7`).
const HID_USAGE_MOD_BASE: u8 = 0xE0;

/// Erzeugt ein `SET_PROTOCOL`-Setup-Paket (`Boot = 0`, `Report = 1`).
pub const fn hid_set_protocol(interface: u8, boot_protocol: bool) -> SetupPacket {
    SetupPacket {
        bm_request_type: BM_DIR_OUT | BM_TYPE_CLASS | BM_RECIP_INTERFACE,
        b_request: REQ_HID_SET_PROTOCOL,
        w_value: if boot_protocol {
            HID_PROTOCOL_BOOT
        } else {
            HID_PROTOCOL_REPORT
        },
        w_index: interface as u16,
        w_length: 0,
    }
}

/// Erzeugt ein `SET_IDLE`-Setup-Paket (`duration = 0` → nur bei Zustandsänderung senden).
pub const fn hid_set_idle(interface: u8, duration: u8, report_id: u8) -> SetupPacket {
    SetupPacket {
        bm_request_type: BM_DIR_OUT | BM_TYPE_CLASS | BM_RECIP_INTERFACE,
        b_request: REQ_HID_SET_IDLE,
        w_value: ((duration as u16) << 8) | (report_id as u16),
        w_index: interface as u16,
        w_length: 0,
    }
}

/// Erzeugt ein `SET_REPORT(Output, 1 Byte LED-Maske)`-Setup-Paket.
pub const fn hid_set_report_leds(interface: u8) -> SetupPacket {
    SetupPacket {
        bm_request_type: BM_DIR_OUT | BM_TYPE_CLASS | BM_RECIP_INTERFACE,
        b_request: REQ_HID_SET_REPORT,
        w_value: HID_REPORT_TYPE_OUTPUT,
        w_index: interface as u16,
        w_length: 1,
    }
}

/// Einzelner Tastenübergang (Press/Release) aus einem HID-Boot-Report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidKeyTransition {
    /// USB-HID-Usage-ID (`0x04..=0x73` für Tasten, `0xE0..=0xE7` für Modifier-Edges).
    pub usage: u8,
    /// `true` = Taste neu gedrückt, `false` = Taste losgelassen.
    pub pressed: bool,
    /// Aktuelle Modifier-Bitmaske zum Zeitpunkt des Übergangs.
    pub modifiers: u8,
    /// `true`, wenn das Gerät als Apple-Tastatur (`VID == 0x05AC`) erkannt wurde.
    pub is_apple: bool,
    /// Zustand des Apple-`Fn`-Bits (Report-Byte `8`, Bit `0`).
    pub apple_fn: bool,
}

/// Zustandshaltende Differenzmaschine für USB-HID-Boot-Keyboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidBootKeyboard {
    prev_mods: u8,
    prev_keys: [u8; 6],
    is_apple: bool,
    apple_fn: bool,
}

impl HidBootKeyboard {
    /// Erzeugt einen neuen Boot-Keyboard-Zustand.
    pub const fn new(is_apple: bool) -> Self {
        Self {
            prev_mods: 0,
            prev_keys: [0; 6],
            is_apple,
            apple_fn: false,
        }
    }

    /// Liefert `true`, wenn es sich um eine Apple-Tastatur (`VID == 0x05AC`) handelt.
    pub const fn is_apple(&self) -> bool {
        self.is_apple
    }

    /// Zuletzt übernommene Modifier-Bitmaske.
    pub const fn modifiers(&self) -> u8 {
        self.prev_mods
    }

    /// Zuletzt beobachteter Zustand des Apple-`Fn`-Bits (Byte `8`, Bit `0`).
    pub const fn apple_fn(&self) -> bool {
        self.apple_fn
    }

    /// Setzt den internen Tasten-, Modifier- und Apple-`Fn`-Zustand auf ungedrückt zurück.
    ///
    /// Die Geräte-Eigenschaft [`Self::is_apple`] bleibt erhalten.
    pub fn reset(&mut self) {
        self.prev_mods = 0;
        self.prev_keys = [0; 6];
        self.apple_fn = false;
    }

    /// Erzeugt Release-Übergänge für alle aktuell gehaltenen Modifier und Tasten nach
    /// `out` und setzt den internen Zustand anschließend vollständig zurück.
    pub fn drain_releases(&mut self, out: &mut [HidKeyTransition; 16]) -> usize {
        let count = self.diff_report(&[0u8; 9], out);
        self.reset();
        count
    }

    /// Vergleicht `raw` (8-Byte-Standard- oder 9+-Byte-Apple-Boot-Report) mit dem
    /// letzten Zustand und schreibt bis zu 16 diskrete Übergänge nach `out`.
    ///
    /// Reihenfolge:
    /// 1. Modifier-Edges (`0xE0..=0xE7`)
    /// 2. Losgelassene Tasten (`in prev_keys`, nicht in `cur_keys`)
    /// 3. Neu gedrückte Tasten (`in cur_keys && >= 0x04`, nicht in `prev_keys`)
    ///
    /// Enthält `raw[2..8]` den Rollover-Code `0x01`, wird der gesamte Report
    /// verworfen (`0` Events, bisheriger Zustand bleibt erhalten).
    pub fn diff_report(&mut self, raw: &[u8], out: &mut [HidKeyTransition; 16]) -> usize {
        if raw.len() < 8 {
            return 0;
        }

        let cur_mods = raw[0];
        let cur_keys = [raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]];

        // Phantom-/6KRO-Überlaufschutz: ErrorRollOver (0x01) komplett ignorieren.
        if cur_keys.contains(&HID_USAGE_ERROR_ROLLOVER) {
            return 0;
        }

        if self.is_apple && raw.len() >= 9 {
            self.apple_fn = (raw[8] & 0x01) != 0;
        }

        let mut count = 0usize;

        // 1. Modifier-Übergänge (0xE0..=0xE7)
        let mod_diff = self.prev_mods ^ cur_mods;
        if mod_diff != 0 {
            for bit in 0..8u8 {
                let mask = 1u8 << bit;
                if (mod_diff & mask) != 0 && count < out.len() {
                    out[count] = HidKeyTransition {
                        usage: HID_USAGE_MOD_BASE + bit,
                        pressed: (cur_mods & mask) != 0,
                        modifiers: cur_mods,
                        is_apple: self.is_apple,
                        apple_fn: self.apple_fn,
                    };
                    count += 1;
                }
            }
        }

        // 2. Losgelassene Tasten
        for i in 0..6 {
            let key = self.prev_keys[i];
            if key < HID_USAGE_FIRST_KEY || self.prev_keys[..i].contains(&key) {
                continue;
            }
            if !cur_keys.contains(&key) && count < out.len() {
                out[count] = HidKeyTransition {
                    usage: key,
                    pressed: false,
                    modifiers: cur_mods,
                    is_apple: self.is_apple,
                    apple_fn: self.apple_fn,
                };
                count += 1;
            }
        }

        // 3. Neu gedrückte Tasten
        for i in 0..6 {
            let key = cur_keys[i];
            if key < HID_USAGE_FIRST_KEY || cur_keys[..i].contains(&key) {
                continue;
            }
            if !self.prev_keys.contains(&key) && count < out.len() {
                out[count] = HidKeyTransition {
                    usage: key,
                    pressed: true,
                    modifiers: cur_mods,
                    is_apple: self.is_apple,
                    apple_fn: self.apple_fn,
                };
                count += 1;
            }
        }

        self.prev_mods = cur_mods;
        self.prev_keys = cur_keys;
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn empty_out() -> [HidKeyTransition; 16] {
        [HidKeyTransition {
            usage: 0,
            pressed: false,
            modifiers: 0,
            is_apple: false,
            apple_fn: false,
        }; 16]
    }

    #[test]
    fn diffs_modifiers_multi_key_chord_and_ignores_rollover_0x01() {
        let mut kb = HidBootKeyboard::new(false);
        let mut out = empty_out();

        // LShift drücken
        let n = kb.diff_report(&[HID_MOD_LSHIFT, 0, 0, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(
            out[0],
            HidKeyTransition {
                usage: 0xE1,
                pressed: true,
                modifiers: HID_MOD_LSHIFT,
                is_apple: false,
                apple_fn: false,
            }
        );

        // 'a' (0x04) dazu
        let n = kb.diff_report(&[HID_MOD_LSHIFT, 0, 0x04, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].usage, 0x04);
        assert!(out[0].pressed);
        assert_eq!(out[0].modifiers, HID_MOD_LSHIFT);

        // 'b' (0x05) dazu
        let n = kb.diff_report(&[HID_MOD_LSHIFT, 0, 0x04, 0x05, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].usage, 0x05);
        assert!(out[0].pressed);

        // 7-Tasten-ErrorRollOver -> komplett ignorieren, kein falsches Release!
        let n = kb.diff_report(
            &[HID_MOD_LSHIFT, 0, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01],
            &mut out,
        );
        assert_eq!(n, 0);
        assert_eq!(kb.modifiers(), HID_MOD_LSHIFT);

        // 'a' loslassen, 'b' bleibt gehalten
        let n = kb.diff_report(&[HID_MOD_LSHIFT, 0, 0x05, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].usage, 0x04);
        assert!(!out[0].pressed);

        // LShift und 'b' gleichzeitig loslassen -> Modifier zuerst, dann Release
        let n = kb.diff_report(&[0, 0, 0, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 2);
        assert_eq!(out[0].usage, 0xE1);
        assert!(!out[0].pressed);
        assert_eq!(out[0].modifiers, 0);
        assert_eq!(out[1].usage, 0x05);
        assert!(!out[1].pressed);
    }

    #[test]
    fn handles_apple_9_byte_boot_report_gracefully() {
        let mut kb = HidBootKeyboard::new(true);
        let mut out = empty_out();

        // Standard-8-Byte-Report auf Apple-Tastatur (05AC:0253)
        let n = kb.diff_report(&[0, 0, 0x04, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].usage, 0x04);
        assert!(out[0].pressed);
        assert!(out[0].is_apple);
        assert!(!kb.apple_fn());

        // 9-Byte-Apple-Report mit gesetztem Fn-Bit (Byte 8 = 0x01)
        let n = kb.diff_report(&[0, 0, 0x04, 0x05, 0, 0, 0, 0, 0x01], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].usage, 0x05);
        assert!(out[0].pressed);
        assert!(out[0].is_apple);
        assert!(kb.apple_fn());
        assert!(out[0].apple_fn);

        // Setup-Helfer prüfen
        let proto = hid_set_protocol(1, true);
        assert_eq!(proto.bm_request_type, 0x21);
        assert_eq!(proto.b_request, REQ_HID_SET_PROTOCOL);
        assert_eq!(proto.w_value, HID_PROTOCOL_BOOT);
        assert_eq!(proto.w_index, 1);

        let idle = hid_set_idle(1, 0, 0);
        assert_eq!(idle.b_request, REQ_HID_SET_IDLE);
        assert_eq!(idle.w_value, 0);

        let leds = hid_set_report_leds(1);
        assert_eq!(leds.b_request, REQ_HID_SET_REPORT);
        assert_eq!(leds.w_value, 0x0200);
        assert_eq!(leds.w_length, 1);
    }

    #[test]
    fn reset_and_drain_releases_clear_all_held_keys_modifiers_and_apple_fn() {
        let mut kb = HidBootKeyboard::new(true);
        let mut out = empty_out();

        // LCtrl + LShift + 'a' + 'b' + Apple-Fn drücken
        let n = kb.diff_report(
            &[
                HID_MOD_LCTRL | HID_MOD_LSHIFT,
                0,
                0x04,
                0x05,
                0,
                0,
                0,
                0,
                0x01,
            ],
            &mut out,
        );
        assert_eq!(n, 4);
        assert!(kb.apple_fn());
        assert_eq!(kb.modifiers(), HID_MOD_LCTRL | HID_MOD_LSHIFT);

        // drain_releases liefert 4 Release-Übergänge (2 Modifier + 2 Tasten) und räumt Fn/Mods auf
        let rel = kb.drain_releases(&mut out);
        assert_eq!(rel, 4);
        assert_eq!(out[0].usage, 0xE0);
        assert!(!out[0].pressed);
        assert_eq!(out[0].modifiers, 0);
        assert!(out[0].is_apple);
        assert!(!out[0].apple_fn);
        assert_eq!(out[1].usage, 0xE1);
        assert!(!out[1].pressed);
        assert_eq!(out[2].usage, 0x04);
        assert!(!out[2].pressed);
        assert_eq!(out[3].usage, 0x05);
        assert!(!out[3].pressed);
        assert_eq!(kb.modifiers(), 0);
        assert!(!kb.apple_fn());
        assert!(kb.is_apple());

        // Zweiter drain_releases-Aufruf liefert 0 (kein Doppel-Release)
        assert_eq!(kb.drain_releases(&mut out), 0);

        // Direktes reset() löscht gehaltene Tasten, bewahrt aber is_apple
        let n = kb.diff_report(&[HID_MOD_RALT, 0, 0x06, 0, 0, 0, 0, 0, 0x01], &mut out);
        assert_eq!(n, 2);
        kb.reset();
        assert_eq!(kb.modifiers(), 0);
        assert!(!kb.apple_fn());
        assert!(kb.is_apple());
        assert_eq!(kb.drain_releases(&mut out), 0);

        // Danach erneutes Drücken von 'c' (0x06) wird wieder als Press erkannt
        let n = kb.diff_report(&[0, 0, 0x06, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].usage, 0x06);
        assert!(out[0].pressed);
    }
}
