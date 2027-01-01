//! Tabellengetriebene Tastaturübersetzung (`DeIso`, `MacDeIso`, `UsAnsi`)
//! inklusive Dead-Key-Automat für die USB-HID-Keyboard-Page (`0x07`).

use super::event::{DecodedKey, KeyboardLayoutKind, Modifiers};

/// Aktive Tottaste (Dead-Key) bis zum nächsten Tastenanschlag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeadKey {
    /// Zirkumflex (`^`).
    Circumflex,
    /// Akut (`´`).
    Acute,
    /// Gravis (`` ` ``).
    Grave,
    /// Trema / Anführungszeichen-Compose (`"`).
    Diaeresis,
}

impl DeadKey {
    /// Liefert das zugehörige Einzelzeichen der Tottaste.
    #[inline]
    pub const fn as_char(self) -> char {
        match self {
            Self::Circumflex => '^',
            Self::Acute => '´',
            Self::Grave => '`',
            Self::Diaeresis => '"',
        }
    }
}

/// Ergebnis eines Übersetzungsschritts (0, 1 oder 2 Keys wegen Dead-Key-Flush).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyDecodeResult {
    pub keys: [DecodedKey; 2],
    pub count: u8,
}

impl KeyDecodeResult {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            keys: [DecodedKey::None, DecodedKey::None],
            count: 0,
        }
    }

    #[inline]
    pub const fn one(key: DecodedKey) -> Self {
        Self {
            keys: [key, DecodedKey::None],
            count: 1,
        }
    }

    #[inline]
    pub const fn two(first: DecodedKey, second: DecodedKey) -> Self {
        Self {
            keys: [first, second],
            count: 2,
        }
    }

    #[inline]
    pub fn as_slice(&self) -> &[DecodedKey] {
        &self.keys[..self.count as usize]
    }
}

/// Zustand der Keymap-Übersetzung (aktuell lediglich der Dead-Key-Automat).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeymapState {
    pending_dead: Option<DeadKey>,
}

/// Internes Ergebnis des rohen Key-Lookups vor der Dead-Key-Behandlung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawMap {
    Key(DecodedKey),
    Dead(DeadKey),
}

impl KeymapState {
    pub const fn new() -> Self {
        Self { pending_dead: None }
    }

    /// Aktuell vorgemerkte Tottaste (falls vorhanden).
    #[inline]
    pub const fn pending_dead(&self) -> Option<DeadKey> {
        self.pending_dead
    }

    /// Setzt den Dead-Key-Zustand zurück.
    #[inline]
    pub fn reset(&mut self) {
        self.pending_dead = None;
    }

    /// Übersetzt einen gedrückten USB-HID-Usage-Code (`0x04..=0x65`) unter dem
    /// angegebenen Layout und den aktiven Modifiern in bis zu 2 [`DecodedKey`]s.
    #[allow(dead_code)]
    pub fn process_usage(
        &mut self,
        usage: u8,
        mods: Modifiers,
        layout: KeyboardLayoutKind,
    ) -> KeyDecodeResult {
        self.process_usage_with_fn(usage, mods, layout, false)
    }

    /// Übersetzt einen gedrückten USB-HID-Usage-Code inklusive Apple-`Fn`-Taste
    /// (`Fn+Up/Down/Left/Right/Backspace` -> `PageUp`/`PageDown`/`Home`/`End`/`Delete`).
    pub fn process_usage_with_fn(
        &mut self,
        usage: u8,
        mods: Modifiers,
        layout: KeyboardLayoutKind,
        apple_fn: bool,
    ) -> KeyDecodeResult {
        // Lock-Taste (`CapsLock`) und reine Modifier-Usages verändern keinen Dead-Key.
        if usage == 0x39 || usage >= 0xE0 {
            return KeyDecodeResult::empty();
        }

        let mapped = translate_usage_raw(usage, mods, layout, apple_fn);

        // Falls bereits eine Tottaste aktiv ist, wird sie jetzt aufgelöst.
        if let Some(dead) = self.pending_dead.take() {
            return match mapped {
                RawMap::Key(DecodedKey::None) => {
                    // Unbekannte/unbelegte Taste: Tottaste verbleibt nicht still, einfach beibehalten.
                    self.pending_dead = Some(dead);
                    KeyDecodeResult::empty()
                }
                RawMap::Key(DecodedKey::Unicode(' ')) => {
                    KeyDecodeResult::one(DecodedKey::Unicode(dead.as_char()))
                }
                RawMap::Dead(next_dead) if next_dead == dead => {
                    KeyDecodeResult::one(DecodedKey::Unicode(dead.as_char()))
                }
                RawMap::Dead(next_dead) => {
                    self.pending_dead = Some(next_dead);
                    KeyDecodeResult::one(DecodedKey::Unicode(dead.as_char()))
                }
                RawMap::Key(DecodedKey::Unicode(ch)) if dead == DeadKey::Diaeresis => {
                    if let Some(composed) = compose_diaeresis(ch) {
                        KeyDecodeResult::one(DecodedKey::Unicode(composed))
                    } else {
                        KeyDecodeResult::two(
                            DecodedKey::Unicode(dead.as_char()),
                            DecodedKey::Unicode(ch),
                        )
                    }
                }
                RawMap::Key(other) => {
                    KeyDecodeResult::two(DecodedKey::Unicode(dead.as_char()), other)
                }
            };
        }

        match mapped {
            RawMap::Dead(dead) => {
                self.pending_dead = Some(dead);
                KeyDecodeResult::empty()
            }
            RawMap::Key(DecodedKey::None) => KeyDecodeResult::empty(),
            RawMap::Key(key) => KeyDecodeResult::one(key),
        }
    }
}

/// Übersetzt ein Usage ohne Dead-Key-Zustand.
fn translate_usage_raw(
    usage: u8,
    mods: Modifiers,
    layout: KeyboardLayoutKind,
    apple_fn: bool,
) -> RawMap {
    // Auf deutschen Apple-ISO-Tastaturen sind `0x35` (< > |) und `0x64` (^ °) physisch vertauscht.
    let eff_usage = if matches!(layout, KeyboardLayoutKind::MacDeIso) {
        match usage {
            0x35 => 0x64,
            0x64 => 0x35,
            other => other,
        }
    } else {
        usage
    };

    // Layoutunabhängige Sondertasten & Navigation (inkl. Mac Cmd+Left/Right & Fn+Arrows).
    if let Some(special) = map_special_key(eff_usage, mods, layout, apple_fn) {
        return RawMap::Key(special);
    }

    let is_de = matches!(
        layout,
        KeyboardLayoutKind::DeIso | KeyboardLayoutKind::MacDeIso
    );

    // `Ctrl + a..z` (ohne AltGr) erzeugt deterministisch ASCII-Steuerzeichen 1..=26
    // unter Berücksichtigung des deutschen `y`/`z`-Tauschs.
    if mods.ctrl() && !mods.alt_gr() && !(layout == KeyboardLayoutKind::MacDeIso && mods.alt()) {
        if let Some(ctrl_code) = map_ctrl_letter(eff_usage, is_de) {
            return RawMap::Key(DecodedKey::Control(ctrl_code));
        }
    }

    match layout {
        KeyboardLayoutKind::DeIso => map_de_iso(eff_usage, mods, false),
        KeyboardLayoutKind::MacDeIso => map_de_iso(eff_usage, mods, true),
        KeyboardLayoutKind::UsAnsi | KeyboardLayoutKind::MacUsAnsi => {
            map_us_ansi(eff_usage, mods, apple_fn)
        }
    }
}

/// Sondertasten, Funktionstasten und Pfeiltasten.
fn map_special_key(
    usage: u8,
    mods: Modifiers,
    layout: KeyboardLayoutKind,
    apple_fn: bool,
) -> Option<DecodedKey> {
    let key = match usage {
        0x28 | 0x58 => DecodedKey::Enter,
        0x29 => DecodedKey::Escape,
        0x2A => {
            if apple_fn {
                DecodedKey::Delete
            } else {
                DecodedKey::Backspace
            }
        }
        0x2B => DecodedKey::Tab,
        0x2C => DecodedKey::Unicode(' '),
        0x3A..=0x45 => DecodedKey::Function(usage - 0x3A + 1),
        0x4A => DecodedKey::Home,
        0x4B => DecodedKey::PageUp,
        0x4C => DecodedKey::Delete,
        0x4D => DecodedKey::End,
        0x4E => DecodedKey::PageDown,
        0x4F => {
            if apple_fn
                || (matches!(
                    layout,
                    KeyboardLayoutKind::MacDeIso | KeyboardLayoutKind::MacUsAnsi
                ) && mods.gui())
            {
                DecodedKey::End
            } else if mods.alt() && !mods.ctrl() {
                DecodedKey::WordRight
            } else {
                DecodedKey::ArrowRight
            }
        }
        0x50 => {
            if apple_fn
                || (matches!(
                    layout,
                    KeyboardLayoutKind::MacDeIso | KeyboardLayoutKind::MacUsAnsi
                ) && mods.gui())
            {
                DecodedKey::Home
            } else if mods.alt() && !mods.ctrl() {
                DecodedKey::WordLeft
            } else {
                DecodedKey::ArrowLeft
            }
        }
        0x51 => {
            if apple_fn {
                DecodedKey::PageDown
            } else if mods.shift() && !mods.ctrl() && !mods.alt() {
                DecodedKey::ScrollLineDown
            } else {
                DecodedKey::ArrowDown
            }
        }
        0x52 => {
            if apple_fn {
                DecodedKey::PageUp
            } else if mods.shift() && !mods.ctrl() && !mods.alt() {
                DecodedKey::ScrollLineUp
            } else {
                DecodedKey::ArrowUp
            }
        }
        _ => return None,
    };
    Some(key)
}

/// Ordnet einen Buchstaben-Usage seinem `Ctrl`-Steuerzeichen (`1..=26`) zu.
fn map_ctrl_letter(usage: u8, is_de: bool) -> Option<u8> {
    let ch = letter_base(usage, is_de)?;
    Some((ch as u8) - b'a' + 1)
}

/// Basis-Kleinbuchstabe (`'a'..='z'`) für Usages `0x04..=0x1D`.
#[inline]
const fn letter_base(usage: u8, is_de: bool) -> Option<char> {
    match usage {
        0x04 => Some('a'),
        0x05 => Some('b'),
        0x06 => Some('c'),
        0x07 => Some('d'),
        0x08 => Some('e'),
        0x09 => Some('f'),
        0x0A => Some('g'),
        0x0B => Some('h'),
        0x0C => Some('i'),
        0x0D => Some('j'),
        0x0E => Some('k'),
        0x0F => Some('l'),
        0x10 => Some('m'),
        0x11 => Some('n'),
        0x12 => Some('o'),
        0x13 => Some('p'),
        0x14 => Some('q'),
        0x15 => Some('r'),
        0x16 => Some('s'),
        0x17 => Some('t'),
        0x18 => Some('u'),
        0x19 => Some('v'),
        0x1A => Some('w'),
        0x1B => Some('x'),
        0x1C => Some(if is_de { 'z' } else { 'y' }),
        0x1D => Some(if is_de { 'y' } else { 'z' }),
        _ => None,
    }
}

/// Wandelt einen ASCII-Kleinbuchstaben bei aktivem Shift XOR CapsLock in Großbuchstaben um.
#[inline]
const fn apply_alpha_case(lower: char, upper: char, shift: bool, caps_lock: bool) -> char {
    if shift ^ caps_lock {
        upper
    } else {
        lower
    }
}

/// Deutsches ISO-Layout (`DeIso` und `MacDeIso`).
fn map_de_iso(usage: u8, mods: Modifiers, is_mac: bool) -> RawMap {
    let shift = mods.shift();
    let caps = mods.caps_lock();

    // Apple-MacBook-Option-Ebene (sowohl Left Option als auch Right Option).
    if is_mac && mods.alt() && !mods.ctrl() {
        let mac_opt = match (usage, shift) {
            (0x0F, false) | (0x14, false) => Some('@'), // Option+L / Option+Q
            (0x08, false) => Some('€'),                 // Option+E
            (0x10, false) => Some('µ'),                 // Option+M
            (0x11, false) => Some('~'),                 // Option+N (sofort, kein Dead-Key)
            (0x22, false) => Some('['),                 // Option+5
            (0x23, false) => Some(']'),                 // Option+6
            (0x24, false) => Some('|'),                 // Option+7
            (0x24, true) => Some('\\'),                 // Option+Shift+7
            (0x25, false) => Some('{'),                 // Option+8
            (0x26, false) => Some('}'),                 // Option+9
            _ => None,
        };
        if let Some(ch) = mac_opt {
            return RawMap::Key(DecodedKey::Unicode(ch));
        }
    }

    // PC-AltGr-Ebene (`Right Alt` oder `Left Ctrl + Left Alt`).
    if mods.alt_gr() {
        let altgr = match usage {
            0x08 => Some('€'),  // AltGr+E
            0x10 => Some('µ'),  // AltGr+M
            0x14 => Some('@'),  // AltGr+Q
            0x1F => Some('²'),  // AltGr+2
            0x20 => Some('³'),  // AltGr+3
            0x24 => Some('{'),  // AltGr+7
            0x25 => Some('['),  // AltGr+8
            0x26 => Some(']'),  // AltGr+9
            0x27 => Some('}'),  // AltGr+0
            0x2D => Some('\\'), // AltGr+ß
            0x30 => Some('~'),  // AltGr++
            0x64 => Some('|'),  // AltGr+<
            _ => None,
        };
        if let Some(ch) = altgr {
            return RawMap::Key(DecodedKey::Unicode(ch));
        }
    }

    // Buchstaben A..Z (mit QWERTZ `y`/`z`-Tausch). `CapsLock` invertiert Groß-/Kleinschreibung.
    if let Some(lower) = letter_base(usage, true) {
        let upper = lower.to_ascii_uppercase();
        return RawMap::Key(DecodedKey::Unicode(apply_alpha_case(
            lower, upper, shift, caps,
        )));
    }

    // Umlaute (von `CapsLock` betroffen).
    match usage {
        0x2F => {
            return RawMap::Key(DecodedKey::Unicode(apply_alpha_case('ü', 'Ü', shift, caps)));
        }
        0x33 => {
            return RawMap::Key(DecodedKey::Unicode(apply_alpha_case('ö', 'Ö', shift, caps)));
        }
        0x34 => {
            return RawMap::Key(DecodedKey::Unicode(apply_alpha_case('ä', 'Ä', shift, caps)));
        }
        _ => {}
    }

    // Ziffernreihe & Satzzeichen: `CapsLock` wirkt NICHT auf diese Tasten.
    match usage {
        0x1E => char_key(if shift { '!' } else { '1' }),
        0x1F => char_key(if shift { '"' } else { '2' }),
        0x20 => char_key(if shift { '§' } else { '3' }),
        0x21 => char_key(if shift { '$' } else { '4' }),
        0x22 => char_key(if shift { '%' } else { '5' }),
        0x23 => char_key(if shift { '&' } else { '6' }),
        0x24 => char_key(if shift { '/' } else { '7' }),
        0x25 => char_key(if shift { '(' } else { '8' }),
        0x26 => char_key(if shift { ')' } else { '9' }),
        0x27 => char_key(if shift { '=' } else { '0' }),
        0x2D => char_key(if shift { '?' } else { 'ß' }),
        0x2E => {
            if shift {
                RawMap::Dead(DeadKey::Grave)
            } else {
                RawMap::Dead(DeadKey::Acute)
            }
        }
        0x30 => char_key(if shift { '*' } else { '+' }),
        0x31 | 0x32 => char_key(if shift { '\'' } else { '#' }),
        0x35 => {
            if shift {
                char_key('°')
            } else {
                RawMap::Dead(DeadKey::Circumflex)
            }
        }
        0x36 => char_key(if shift { ';' } else { ',' }),
        0x37 => char_key(if shift { ':' } else { '.' }),
        0x38 => char_key(if shift { '_' } else { '-' }),
        0x64 => char_key(if shift { '>' } else { '<' }),
        _ => RawMap::Key(DecodedKey::None),
    }
}

/// Löst `"`-Compose (`DeadKey::Diaeresis`) für deutsche Umlaute und `ß` auf.
#[inline]
const fn compose_diaeresis(ch: char) -> Option<char> {
    match ch {
        'a' => Some('ä'),
        'A' => Some('Ä'),
        'o' => Some('ö'),
        'O' => Some('Ö'),
        'u' => Some('ü'),
        'U' => Some('Ü'),
        's' => Some('ß'),
        _ => None,
    }
}

/// US-Englisches ANSI-Layout (QWERTY) mit additiver Komfort-Ebene für Umlaute, `ß` und `€`.
fn map_us_ansi(usage: u8, mods: Modifiers, apple_fn: bool) -> RawMap {
    let shift = mods.shift();
    let caps = mods.caps_lock();

    if (mods.right_alt() || apple_fn) && !mods.ctrl() {
        match usage {
            0x04 => {
                return RawMap::Key(DecodedKey::Unicode(apply_alpha_case('ä', 'Ä', shift, caps)));
            }
            0x12 => {
                return RawMap::Key(DecodedKey::Unicode(apply_alpha_case('ö', 'Ö', shift, caps)));
            }
            0x18 => {
                return RawMap::Key(DecodedKey::Unicode(apply_alpha_case('ü', 'Ü', shift, caps)));
            }
            0x16 => return char_key('ß'),
            0x08 => return char_key('€'),
            _ => {}
        }
    }

    if let Some(lower) = letter_base(usage, false) {
        let upper = lower.to_ascii_uppercase();
        return RawMap::Key(DecodedKey::Unicode(apply_alpha_case(
            lower, upper, shift, caps,
        )));
    }

    match usage {
        0x1E => char_key(if shift { '!' } else { '1' }),
        0x1F => char_key(if shift { '@' } else { '2' }),
        0x20 => char_key(if shift { '#' } else { '3' }),
        0x21 => char_key(if shift { '$' } else { '4' }),
        0x22 => char_key(if shift { '%' } else { '5' }),
        0x23 => char_key(if shift { '^' } else { '6' }),
        0x24 => char_key(if shift { '&' } else { '7' }),
        0x25 => char_key(if shift { '*' } else { '8' }),
        0x26 => char_key(if shift { '(' } else { '9' }),
        0x27 => char_key(if shift { ')' } else { '0' }),
        0x2D => char_key(if shift { '_' } else { '-' }),
        0x2E => char_key(if shift { '+' } else { '=' }),
        0x2F => char_key(if shift { '{' } else { '[' }),
        0x30 => char_key(if shift { '}' } else { ']' }),
        0x31 | 0x32 | 0x64 => char_key(if shift { '|' } else { '\\' }),
        0x33 => char_key(if shift { ':' } else { ';' }),
        0x34 => {
            if shift {
                RawMap::Dead(DeadKey::Diaeresis)
            } else {
                char_key('\'')
            }
        }
        0x35 => char_key(if shift { '~' } else { '`' }),
        0x36 => char_key(if shift { '<' } else { ',' }),
        0x37 => char_key(if shift { '>' } else { '.' }),
        0x38 => char_key(if shift { '?' } else { '/' }),
        _ => RawMap::Key(DecodedKey::None),
    }
}

#[inline]
const fn char_key(ch: char) -> RawMap {
    RawMap::Key(DecodedKey::Unicode(ch))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::{
        MOD_LEFT_ALT, MOD_LEFT_CTRL, MOD_LEFT_GUI, MOD_LEFT_SHIFT, MOD_RIGHT_ALT,
    };

    fn one_char(
        state: &mut KeymapState,
        usage: u8,
        mods: Modifiers,
        layout: KeyboardLayoutKind,
    ) -> char {
        let res = state.process_usage(usage, mods, layout);
        assert_eq!(
            res.count, 1,
            "Unerwartete Trefferanzahl für usage {usage:#04x}"
        );
        match res.keys[0] {
            DecodedKey::Unicode(ch) => ch,
            other => panic!("Unicode-Zeichen erwartet, erhalten: {other:?}"),
        }
    }

    #[test]
    fn de_iso_qwertz_umlauts_shift_and_altgr_symbols() {
        let mut km = KeymapState::new();
        let none = Modifiers::default();
        let shift = Modifiers::from_raw(MOD_LEFT_SHIFT);
        let altgr = Modifiers::from_raw(MOD_RIGHT_ALT);
        let ctrl_lalt = Modifiers::from_raw(MOD_LEFT_CTRL | MOD_LEFT_ALT);
        let de = KeyboardLayoutKind::DeIso;

        // QWERTZ: y/z getauscht
        assert_eq!(one_char(&mut km, 0x1C, none, de), 'z');
        assert_eq!(one_char(&mut km, 0x1D, none, de), 'y');
        assert_eq!(one_char(&mut km, 0x1C, shift, de), 'Z');
        assert_eq!(one_char(&mut km, 0x1D, shift, de), 'Y');

        // Ctrl+Z und Ctrl+Y folgen dem deutschen Layout.
        assert_eq!(
            km.process_usage(0x1C, Modifiers::from_raw(MOD_LEFT_CTRL), de)
                .keys[0],
            DecodedKey::Control(26)
        );
        assert_eq!(
            km.process_usage(0x1D, Modifiers::from_raw(MOD_LEFT_CTRL), de)
                .keys[0],
            DecodedKey::Control(25)
        );

        // Umlaute und Eszett
        assert_eq!(one_char(&mut km, 0x34, none, de), 'ä');
        assert_eq!(one_char(&mut km, 0x33, none, de), 'ö');
        assert_eq!(one_char(&mut km, 0x2F, none, de), 'ü');
        assert_eq!(one_char(&mut km, 0x34, shift, de), 'Ä');
        assert_eq!(one_char(&mut km, 0x33, shift, de), 'Ö');
        assert_eq!(one_char(&mut km, 0x2F, shift, de), 'Ü');
        assert_eq!(one_char(&mut km, 0x2D, none, de), 'ß');

        // Komplette Shift-Ziffernreihe + ß: !"§$%&/()=?
        let expected = ['!', '"', '§', '$', '%', '&', '/', '(', ')', '=', '?'];
        let usages = [
            0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D,
        ];
        for (u, exp) in usages.into_iter().zip(expected.into_iter()) {
            assert_eq!(one_char(&mut km, u, shift, de), exp);
        }

        // AltGr-Symbole
        assert_eq!(one_char(&mut km, 0x14, altgr, de), '@');
        assert_eq!(one_char(&mut km, 0x08, altgr, de), '€');
        assert_eq!(one_char(&mut km, 0x10, altgr, de), 'µ');
        assert_eq!(one_char(&mut km, 0x24, altgr, de), '{');
        assert_eq!(one_char(&mut km, 0x25, altgr, de), '[');
        assert_eq!(one_char(&mut km, 0x26, altgr, de), ']');
        assert_eq!(one_char(&mut km, 0x27, altgr, de), '}');
        assert_eq!(one_char(&mut km, 0x2D, altgr, de), '\\');
        assert_eq!(one_char(&mut km, 0x30, altgr, de), '~');
        assert_eq!(one_char(&mut km, 0x64, altgr, de), '|');
        assert_eq!(one_char(&mut km, 0x64, none, de), '<');
        assert_eq!(one_char(&mut km, 0x64, shift, de), '>');

        // Ctrl+LeftAlt wirkt ebenfalls als AltGr.
        assert_eq!(one_char(&mut km, 0x14, ctrl_lalt, de), '@');
    }

    #[test]
    fn mac_de_iso_swaps_0x35_0x64_and_maps_option_layer() {
        let mut km = KeymapState::new();
        let none = Modifiers::default();
        let shift = Modifiers::from_raw(MOD_LEFT_SHIFT);
        let lalt = Modifiers::from_raw(MOD_LEFT_ALT);
        let lalt_shift = Modifiers::from_raw(MOD_LEFT_ALT | MOD_LEFT_SHIFT);
        let gui = Modifiers::from_raw(MOD_LEFT_GUI);
        let mac = KeyboardLayoutKind::MacDeIso;

        // 0x35 <-> 0x64 Swap auf deutschen Apple-ISO-Tastaturen.
        assert_eq!(one_char(&mut km, 0x35, none, mac), '<');
        assert_eq!(one_char(&mut km, 0x35, shift, mac), '>');
        assert_eq!(one_char(&mut km, 0x64, shift, mac), '°');
        assert_eq!(km.process_usage(0x64, none, mac).count, 0);
        assert_eq!(one_char(&mut km, 0x2C, none, mac), '^');

        // Mac-Option-Ebene (Left Option).
        assert_eq!(one_char(&mut km, 0x0F, lalt, mac), '@');
        assert_eq!(one_char(&mut km, 0x14, lalt, mac), '@');
        assert_eq!(one_char(&mut km, 0x22, lalt, mac), '[');
        assert_eq!(one_char(&mut km, 0x23, lalt, mac), ']');
        assert_eq!(one_char(&mut km, 0x24, lalt, mac), '|');
        assert_eq!(one_char(&mut km, 0x24, lalt_shift, mac), '\\');
        assert_eq!(one_char(&mut km, 0x25, lalt, mac), '{');
        assert_eq!(one_char(&mut km, 0x26, lalt, mac), '}');
        assert_eq!(one_char(&mut km, 0x11, lalt, mac), '~');
        assert_eq!(one_char(&mut km, 0x08, lalt, mac), '€');
        assert_eq!(one_char(&mut km, 0x10, lalt, mac), 'µ');

        // Cmd+Left / Cmd+Right -> Home / End.
        assert_eq!(km.process_usage(0x50, gui, mac).keys[0], DecodedKey::Home);
        assert_eq!(km.process_usage(0x4F, gui, mac).keys[0], DecodedKey::End);

        // Apple Fn+Up/Down/Left/Right/Backspace -> PageUp/PageDown/Home/End/Delete.
        assert_eq!(
            km.process_usage_with_fn(0x52, none, mac, true).keys[0],
            DecodedKey::PageUp
        );
        assert_eq!(
            km.process_usage_with_fn(0x51, none, mac, true).keys[0],
            DecodedKey::PageDown
        );
        assert_eq!(
            km.process_usage_with_fn(0x50, none, mac, true).keys[0],
            DecodedKey::Home
        );
        assert_eq!(
            km.process_usage_with_fn(0x4F, none, mac, true).keys[0],
            DecodedKey::End
        );
        assert_eq!(
            km.process_usage_with_fn(0x2A, none, mac, true).keys[0],
            DecodedKey::Delete
        );
    }

    #[test]
    fn caps_lock_affects_letters_and_umlauts_but_not_digits() {
        let mut km = KeymapState::new();
        let caps = Modifiers::new(0, true);
        let caps_shift = Modifiers::new(MOD_LEFT_SHIFT, true);
        let de = KeyboardLayoutKind::DeIso;

        assert_eq!(one_char(&mut km, 0x04, caps, de), 'A');
        assert_eq!(one_char(&mut km, 0x34, caps, de), 'Ä');
        assert_eq!(one_char(&mut km, 0x33, caps, de), 'Ö');
        assert_eq!(one_char(&mut km, 0x2F, caps, de), 'Ü');
        assert_eq!(one_char(&mut km, 0x24, caps, de), '7');
        assert_eq!(one_char(&mut km, 0x04, caps_shift, de), 'a');
        assert_eq!(one_char(&mut km, 0x34, caps_shift, de), 'ä');
    }

    #[test]
    fn dead_key_caret_and_backtick_emit_ascii_on_space_or_consonant() {
        let mut km = KeymapState::new();
        let none = Modifiers::default();
        let shift = Modifiers::from_raw(MOD_LEFT_SHIFT);
        let de = KeyboardLayoutKind::DeIso;

        // ^ + Space -> '^'
        assert_eq!(km.process_usage(0x35, none, de).count, 0);
        assert_eq!(one_char(&mut km, 0x2C, none, de), '^');

        // Shift+´ + Space -> '`'
        assert_eq!(km.process_usage(0x2E, shift, de).count, 0);
        assert_eq!(one_char(&mut km, 0x2C, none, de), '`');

        // ^ + ^ -> '^'
        assert_eq!(km.process_usage(0x35, none, de).count, 0);
        assert_eq!(one_char(&mut km, 0x35, none, de), '^');

        // ^ + l -> "^l"
        assert_eq!(km.process_usage(0x35, none, de).count, 0);
        let res = km.process_usage(0x0F, none, de);
        assert_eq!(res.count, 2);
        assert_eq!(res.keys[0], DecodedKey::Unicode('^'));
        assert_eq!(res.keys[1], DecodedKey::Unicode('l'));
    }

    #[test]
    fn mac_us_ansi_and_cmd_space_toggle_reset_dead_keys_cleanly() {
        use super::super::event::{
            is_cmd_space_toggle, KeyAction, LayoutPolicy, MOD_LEFT_GUI, MOD_LEFT_SHIFT,
        };

        let mut km = KeymapState::new();
        let mut policy = LayoutPolicy::AutoDe;
        assert_eq!(policy.resolve(true), KeyboardLayoutKind::MacDeIso);
        assert_eq!(policy.badge_str(), "DE");

        // Offenen Dead-Key (`^`, Usage 0x64 auf MacDeIso) anlegen
        let r0 = km.process_usage(0x64, Modifiers::default(), policy.resolve(true));
        assert_eq!(r0.count, 0);
        assert!(km.pending_dead().is_some());

        // Cmd + Space (Press) erkennt Umschalter, wechselt auf AutoUs -> MacUsAnsi und resettet Dead-Key!
        let cmd = Modifiers::from_raw(MOD_LEFT_GUI);
        assert!(is_cmd_space_toggle(0x2C, cmd, KeyAction::Press));
        assert!(!is_cmd_space_toggle(0x2C, cmd, KeyAction::Repeat));
        policy = policy.toggle_de_us();
        km.reset();
        assert_eq!(policy, LayoutPolicy::AutoUs);
        assert_eq!(policy.resolve(true), KeyboardLayoutKind::MacUsAnsi);
        assert_eq!(policy.badge_str(), "US");
        assert!(km.pending_dead().is_none());

        // MacUsAnsi: kein 0x35/0x64-ISO-Swap (`0x35` bleibt Grave/Tilde), QWERTY (`0x1C` = 'y')
        let mac_us = policy.resolve(true);
        let y = km.process_usage(0x1C, Modifiers::default(), mac_us);
        assert_eq!(y.as_slice(), &[DecodedKey::Unicode('y')]);
        let tilde = km.process_usage(0x35, Modifiers::from_raw(MOD_LEFT_SHIFT), mac_us);
        assert_eq!(tilde.as_slice(), &[DecodedKey::Unicode('~')]);

        // MacUsAnsi: Cmd + Left/Right -> Home/End
        assert_eq!(
            km.process_usage(0x50, cmd, mac_us).as_slice(),
            &[DecodedKey::Home]
        );
        assert_eq!(
            km.process_usage(0x4F, cmd, mac_us).as_slice(),
            &[DecodedKey::End]
        );
    }

    #[test]
    fn us_ansi_right_alt_and_fn_umlauts() {
        let mut km = KeymapState::new();
        let ralt = Modifiers::from_raw(MOD_RIGHT_ALT);
        let ralt_shift = Modifiers::from_raw(MOD_RIGHT_ALT | MOD_LEFT_SHIFT);
        let lalt = Modifiers::from_raw(MOD_LEFT_ALT);

        for layout in [KeyboardLayoutKind::UsAnsi, KeyboardLayoutKind::MacUsAnsi] {
            assert_eq!(
                km.process_usage(0x04, ralt, layout).as_slice(),
                &[DecodedKey::Unicode('ä')]
            );
            assert_eq!(
                km.process_usage(0x04, ralt_shift, layout).as_slice(),
                &[DecodedKey::Unicode('Ä')]
            );
            assert_eq!(
                km.process_usage(0x12, ralt, layout).as_slice(),
                &[DecodedKey::Unicode('ö')]
            );
            assert_eq!(
                km.process_usage(0x12, ralt_shift, layout).as_slice(),
                &[DecodedKey::Unicode('Ö')]
            );
            assert_eq!(
                km.process_usage(0x18, ralt, layout).as_slice(),
                &[DecodedKey::Unicode('ü')]
            );
            assert_eq!(
                km.process_usage(0x18, ralt_shift, layout).as_slice(),
                &[DecodedKey::Unicode('Ü')]
            );
            assert_eq!(
                km.process_usage(0x16, ralt, layout).as_slice(),
                &[DecodedKey::Unicode('ß')]
            );
            assert_eq!(
                km.process_usage(0x08, ralt, layout).as_slice(),
                &[DecodedKey::Unicode('€')]
            );

            // apple_fn-Fallback
            assert_eq!(
                km.process_usage_with_fn(0x04, Modifiers::default(), layout, true)
                    .as_slice(),
                &[DecodedKey::Unicode('ä')]
            );
            assert_eq!(
                km.process_usage_with_fn(0x08, Modifiers::default(), layout, true)
                    .as_slice(),
                &[DecodedKey::Unicode('€')]
            );

            // Left Alt bleibt unberührt für Terminal-Shortcuts
            assert_eq!(
                km.process_usage(0x04, lalt, layout).as_slice(),
                &[DecodedKey::Unicode('a')]
            );
        }
    }

    #[test]
    fn us_ansi_diaeresis_compose() {
        let mut km = KeymapState::new();
        let shift = Modifiers::from_raw(MOD_LEFT_SHIFT);
        let layout = KeyboardLayoutKind::UsAnsi;

        // " + a -> ä
        assert!(km.process_usage(0x34, shift, layout).as_slice().is_empty());
        assert_eq!(km.pending_dead(), Some(DeadKey::Diaeresis));
        assert_eq!(
            km.process_usage(0x04, Modifiers::default(), layout)
                .as_slice(),
            &[DecodedKey::Unicode('ä')]
        );
        assert!(km.pending_dead().is_none());

        // " + A -> Ä
        assert!(km.process_usage(0x34, shift, layout).as_slice().is_empty());
        assert_eq!(
            km.process_usage(0x04, shift, layout).as_slice(),
            &[DecodedKey::Unicode('Ä')]
        );

        // " + s -> ß
        assert!(km.process_usage(0x34, shift, layout).as_slice().is_empty());
        assert_eq!(
            km.process_usage(0x16, Modifiers::default(), layout)
                .as_slice(),
            &[DecodedKey::Unicode('ß')]
        );

        // " + Space -> "
        assert!(km.process_usage(0x34, shift, layout).as_slice().is_empty());
        assert_eq!(
            km.process_usage(0x2C, Modifiers::default(), layout)
                .as_slice(),
            &[DecodedKey::Unicode('"')]
        );

        // " + " -> "
        assert!(km.process_usage(0x34, shift, layout).as_slice().is_empty());
        assert_eq!(
            km.process_usage(0x34, shift, layout).as_slice(),
            &[DecodedKey::Unicode('"')]
        );

        // " + x -> ", x
        assert!(km.process_usage(0x34, shift, layout).as_slice().is_empty());
        assert_eq!(
            km.process_usage(0x1B, Modifiers::default(), layout)
                .as_slice(),
            &[DecodedKey::Unicode('"'), DecodedKey::Unicode('x')]
        );
    }
}
