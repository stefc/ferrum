//! Grundtypen und lock-freier Ringpuffer für Tastatureingaben.
//!
//! Alle Typen sind heap-frei, `Copy` (wo sinnvoll) und für den Einsatz im
//! Kernel ohne `unsafe`-Code ausgelegt.

/// Unterstützte physische und logische Tastaturlayouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardLayoutKind {
    /// Deutsches Standard-PC-ISO-Layout (105 Tasten, QWERTZ).
    DeIso,
    /// Deutsches Apple-MacBook-ISO-Layout (QWERTZ + Option-Layer + `0x35`/`0x64`-Swap).
    MacDeIso,
    /// US-Englisches ANSI-Layout (QWERTY).
    UsAnsi,
    /// US-Englisches Apple-MacBook-ANSI-Layout (QWERTY + `Cmd+Left/Right -> Home/End`, kein `0x35`/`0x64`-Swap).
    MacUsAnsi,
}

/// Richtlinie zur Layout-Auswahl pro angeschlossener Tastatur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutPolicy {
    /// Wählt automatisch [`KeyboardLayoutKind::MacDeIso`] für Apple-Tastaturen
    /// (`VID == 0x05AC`), sonst [`KeyboardLayoutKind::DeIso`].
    AutoDe,
    /// Wählt automatisch [`KeyboardLayoutKind::MacUsAnsi`] für Apple-Tastaturen
    /// (`VID == 0x05AC`), sonst [`KeyboardLayoutKind::UsAnsi`].
    AutoUs,
    /// Erzwingt ein festes Layout unabhängig vom Hersteller.
    Fixed(KeyboardLayoutKind),
}

impl LayoutPolicy {
    /// Löst das tatsächlich aktive Layout für ein Ereignis auf.
    #[inline]
    pub const fn resolve(self, is_apple: bool) -> KeyboardLayoutKind {
        match self {
            Self::AutoDe => {
                if is_apple {
                    KeyboardLayoutKind::MacDeIso
                } else {
                    KeyboardLayoutKind::DeIso
                }
            }
            Self::AutoUs => {
                if is_apple {
                    KeyboardLayoutKind::MacUsAnsi
                } else {
                    KeyboardLayoutKind::UsAnsi
                }
            }
            Self::Fixed(kind) => kind,
        }
    }

    /// Schaltet per `Cmd + Space` verzögerungsfrei zwischen `DE` und `US` um (`#29`).
    #[inline]
    pub const fn toggle_de_us(self) -> Self {
        match self {
            Self::AutoDe
            | Self::Fixed(KeyboardLayoutKind::DeIso | KeyboardLayoutKind::MacDeIso) => Self::AutoUs,
            Self::AutoUs
            | Self::Fixed(KeyboardLayoutKind::UsAnsi | KeyboardLayoutKind::MacUsAnsi) => {
                Self::AutoDe
            }
        }
    }

    /// Dekodiert ein `KeyboardLayout`-Byte aus NVRAM (`NVRAM_SPEC.md` v1.2) in eine [`LayoutPolicy`].
    /// Reservierte Werte (`0x06..=0xFF`) fallen sicher auf [`Self::AutoDe`] zurück.
    #[inline]
    pub const fn from_nvram_byte(byte: u8) -> Self {
        match byte {
            0x00 => Self::AutoDe,
            0x01 => Self::AutoUs,
            0x02 => Self::Fixed(KeyboardLayoutKind::DeIso),
            0x03 => Self::Fixed(KeyboardLayoutKind::MacDeIso),
            0x04 => Self::Fixed(KeyboardLayoutKind::UsAnsi),
            0x05 => Self::Fixed(KeyboardLayoutKind::MacUsAnsi),
            _ => Self::AutoDe,
        }
    }

    /// Kodiert die [`LayoutPolicy`] als 1-Byte-ID für die NVRAM-Variable `KeyboardLayout`.
    #[inline]
    pub const fn to_nvram_byte(self) -> u8 {
        match self {
            Self::AutoDe => 0x00,
            Self::AutoUs => 0x01,
            Self::Fixed(KeyboardLayoutKind::DeIso) => 0x02,
            Self::Fixed(KeyboardLayoutKind::MacDeIso) => 0x03,
            Self::Fixed(KeyboardLayoutKind::UsAnsi) => 0x04,
            Self::Fixed(KeyboardLayoutKind::MacUsAnsi) => 0x05,
        }
    }

    /// Kurzes Layout-Badge für HUD & Prompt (`"DE"` vs. `"US"`).
    #[inline]
    pub const fn badge_str(self) -> &'static str {
        match self {
            Self::AutoDe
            | Self::Fixed(KeyboardLayoutKind::DeIso | KeyboardLayoutKind::MacDeIso) => "DE",
            Self::AutoUs
            | Self::Fixed(KeyboardLayoutKind::UsAnsi | KeyboardLayoutKind::MacUsAnsi) => "US",
        }
    }
}

/// USB-HID-Usage-Code für `Keyboard Power` (HID Usage Tables, Page `0x07`).
pub const HID_USAGE_POWER: u8 = 0x66;

/// Prüft, ob ein USB-HID-Tastendruck der globale `Cmd + Space`-Layout-Umschalter (`#29`) ist
/// (nur bei `Press` mit `GUI`/`Cmd` und ohne `Ctrl`/`Alt`).
#[inline]
pub const fn is_cmd_space_toggle(usage: u8, mods: Modifiers, action: KeyAction) -> bool {
    matches!(action, KeyAction::Press) && usage == 0x2C && mods.gui() && !mods.ctrl() && !mods.alt()
}

/// Prüft, ob `Fn + PowerOn` (`#32`) einen kontrollierten ACPI-S5-Shutdown auslösen soll
/// (nur bei eindeutigem `Press`-Übergang mit aktivem Apple-`Fn` und Usage `0x66`).
#[inline]
pub const fn is_fn_power_shutdown(usage: u8, apple_fn: bool, action: KeyAction) -> bool {
    matches!(action, KeyAction::Press) && apple_fn && usage == HID_USAGE_POWER
}

/// Art einer Tastenaktion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Taste wurde neu gedrückt.
    Press,
    /// Taste wurde durch Software-Typematic wiederholt.
    Repeat,
    /// Taste wurde losgelassen.
    Release,
}

/// USB-HID-Modifier-Bits gemäß Boot-Protocol-Spezifikation.
pub const MOD_LEFT_CTRL: u8 = 1 << 0;
pub const MOD_LEFT_SHIFT: u8 = 1 << 1;
pub const MOD_LEFT_ALT: u8 = 1 << 2;
pub const MOD_LEFT_GUI: u8 = 1 << 3;
pub const MOD_RIGHT_CTRL: u8 = 1 << 4;
pub const MOD_RIGHT_SHIFT: u8 = 1 << 5;
pub const MOD_RIGHT_ALT: u8 = 1 << 6;
pub const MOD_RIGHT_GUI: u8 = 1 << 7;

/// Aktiver Zustand aller Modifier- und Lock-Tasten.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Roh-Bitmaske aus dem USB-HID-Report.
    pub raw: u8,
    /// Logischer Zustand der `CapsLock`-Taste.
    pub caps_lock: bool,
}

impl Modifiers {
    /// Erstellt einen neuen [`Modifiers`]-Zustand.
    #[inline]
    pub const fn new(raw: u8, caps_lock: bool) -> Self {
        Self { raw, caps_lock }
    }

    /// Erstellt einen Zustand ohne aktives `CapsLock`.
    #[inline]
    pub const fn from_raw(raw: u8) -> Self {
        Self {
            raw,
            caps_lock: false,
        }
    }

    #[inline]
    pub const fn left_ctrl(self) -> bool {
        (self.raw & MOD_LEFT_CTRL) != 0
    }

    #[inline]
    pub const fn right_ctrl(self) -> bool {
        (self.raw & MOD_RIGHT_CTRL) != 0
    }

    #[inline]
    pub const fn left_shift(self) -> bool {
        (self.raw & MOD_LEFT_SHIFT) != 0
    }

    #[inline]
    pub const fn right_shift(self) -> bool {
        (self.raw & MOD_RIGHT_SHIFT) != 0
    }

    #[inline]
    pub const fn left_alt(self) -> bool {
        (self.raw & MOD_LEFT_ALT) != 0
    }

    #[inline]
    pub const fn right_alt(self) -> bool {
        (self.raw & MOD_RIGHT_ALT) != 0
    }

    #[inline]
    pub const fn left_gui(self) -> bool {
        (self.raw & MOD_LEFT_GUI) != 0
    }

    #[inline]
    pub const fn right_gui(self) -> bool {
        (self.raw & MOD_RIGHT_GUI) != 0
    }

    #[inline]
    pub const fn shift(self) -> bool {
        self.left_shift() || self.right_shift()
    }

    #[inline]
    pub const fn ctrl(self) -> bool {
        self.left_ctrl() || self.right_ctrl()
    }

    #[inline]
    pub const fn alt(self) -> bool {
        self.left_alt() || self.right_alt()
    }

    /// `AltGr` entspricht `Right Alt` oder unter PC-Konvention `Left Ctrl + Left Alt`.
    #[inline]
    pub const fn alt_gr(self) -> bool {
        self.right_alt() || (self.left_ctrl() && self.left_alt())
    }

    #[inline]
    pub const fn gui(self) -> bool {
        self.left_gui() || self.right_gui()
    }

    #[inline]
    pub const fn caps_lock(self) -> bool {
        self.caps_lock
    }

    /// Prüft, ob Modifier-Maske und `CapsLock` exakt übereinstimmen.
    #[inline]
    pub const fn same_chord(self, other: Self) -> bool {
        self.raw == other.raw && self.caps_lock == other.caps_lock
    }
}

/// Semantisch dekodiertes Tastenereignis für Terminal, LineDiscipline und Shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodedKey {
    None,
    /// Druckbarer Unicode-Codepoint (ASCII `0x20..=0x7E` + deutsche Sonderzeichen `äöüÄÖÜß€°§µ`).
    Unicode(char),
    /// Steuerzeichen aus `Ctrl+<Taste>` (z. B. `0x03` = `Ctrl+C`, `0x0C` = `Ctrl+L`, `0x15` = `Ctrl+U`).
    Control(u8),
    Enter,
    Backspace,
    Delete,
    Tab,
    Escape,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    WordLeft,
    WordRight,
    ScrollLineUp,
    ScrollLineDown,
    Home,
    End,
    PageUp,
    PageDown,
    /// Funktionstaste `F1..=F12`.
    Function(u8),
}

/// Ein vollständig aufbereitetes Eingabeereignis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputEvent {
    pub usage: u8,
    pub action: KeyAction,
    pub modifiers: Modifiers,
    pub decoded: DecodedKey,
    pub timestamp_ms: u64,
}

impl InputEvent {
    /// Leerer Platzhalter-Eintrag zur statischen Array-Initialisierung.
    pub const EMPTY: Self = Self {
        usage: 0,
        action: KeyAction::Release,
        modifiers: Modifiers::new(0, false),
        decoded: DecodedKey::None,
        timestamp_ms: 0,
    };
}

/// Roher Diagnose-Eintrag für `kbd --events`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawEventLogEntry {
    pub usage: u8,
    pub pressed: bool,
    pub raw_mods: u8,
    pub is_apple: bool,
    pub timestamp_ms: u64,
}

impl RawEventLogEntry {
    pub const EMPTY: Self = Self {
        usage: 0,
        pressed: false,
        raw_mods: 0,
        is_apple: false,
        timestamp_ms: 0,
    };
}

/// Kapazität des Diagnose-Rings für `kbd --events`.
pub const RECENT_RAW_EVENT_CAP: usize = 16;

/// Kleiner Ringpuffer für die letzten `16` rohen HID-Übergänge.
#[derive(Clone, Debug)]
pub struct RecentRawEventRing {
    entries: [RawEventLogEntry; RECENT_RAW_EVENT_CAP],
    head: usize,
    len: usize,
    total_recorded: u64,
}

impl RecentRawEventRing {
    pub const fn new() -> Self {
        Self {
            entries: [RawEventLogEntry::EMPTY; RECENT_RAW_EVENT_CAP],
            head: 0,
            len: 0,
            total_recorded: 0,
        }
    }

    /// Zeichnet einen rohen Übergang auf (überschreibt älteste Einträge bei Vollstand).
    pub fn record(&mut self, entry: RawEventLogEntry) {
        self.entries[self.head] = entry;
        self.head = (self.head + 1) % RECENT_RAW_EVENT_CAP;
        if self.len < RECENT_RAW_EVENT_CAP {
            self.len += 1;
        }
        self.total_recorded = self.total_recorded.wrapping_add(1);
    }

    /// Kopiert die gespeicherten Einträge in chronologischer Reihenfolge (ältester zuerst)
    /// nach `out` und gibt die geschriebene Anzahl zurück.
    pub fn copy_chronological(&self, out: &mut [RawEventLogEntry]) -> usize {
        let count = self.len.min(out.len());
        let start = if self.len == RECENT_RAW_EVENT_CAP {
            self.head
        } else {
            0
        };
        let skip = self.len.saturating_sub(count);
        for (i, slot) in out.iter_mut().take(count).enumerate() {
            let idx = (start + skip + i) % RECENT_RAW_EVENT_CAP;
            *slot = self.entries[idx];
        }
        count
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn total_recorded(&self) -> u64 {
        self.total_recorded
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

impl Default for RecentRawEventRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Heap-freier Ringpuffer für dekodierte [`InputEvent`]-Einträge.
#[derive(Clone, Debug)]
pub struct InputEventQueue<const N: usize = 128> {
    events: [InputEvent; N],
    head: usize,
    tail: usize,
    len: usize,
    /// Gesamtanzahl erfolgreich eingereihter Events.
    pub total_pushed: u64,
    /// Gesamtanzahl wegen vollem Puffer verworfener Events.
    pub dropped_overflow: u64,
}

impl<const N: usize> InputEventQueue<N> {
    /// Erstellt eine leere Event-Queue fester Größe `N`.
    pub const fn new() -> Self {
        Self {
            events: [InputEvent::EMPTY; N],
            head: 0,
            tail: 0,
            len: 0,
            total_pushed: 0,
            dropped_overflow: 0,
        }
    }

    /// Reiht ein Event ein. Gibt `false` zurück und zählt `dropped_overflow`, falls voll.
    pub fn push(&mut self, ev: InputEvent) -> bool {
        if N == 0 || self.len >= N {
            self.dropped_overflow = self.dropped_overflow.wrapping_add(1);
            return false;
        }
        self.events[self.tail] = ev;
        self.tail = (self.tail + 1) % N;
        self.len += 1;
        self.total_pushed = self.total_pushed.wrapping_add(1);
        true
    }

    /// Entnimmt das älteste Event aus dem Ringpuffer.
    pub fn pop(&mut self) -> Option<InputEvent> {
        if self.len == 0 {
            return None;
        }
        let ev = self.events[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(ev)
    }

    /// Leert den Ringpuffer (Zähler bleiben für Diagnosezwecke erhalten).
    pub fn clear(&mut self) {
        self.head = 0;
        self.tail = 0;
        self.len = 0;
    }

    /// Aktuelle Anzahl gepufferter Events.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Prüft, ob der Ringpuffer leer ist.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Maximale Kapazität der Queue.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }
}

impl<const N: usize> Default for InputEventQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_event(usage: u8, ts: u64) -> InputEvent {
        InputEvent {
            usage,
            action: KeyAction::Press,
            modifiers: Modifiers::default(),
            decoded: DecodedKey::Unicode('a'),
            timestamp_ms: ts,
        }
    }

    #[test]
    fn ring_queue_wraps_around_and_counts_overflows() {
        let mut q: InputEventQueue<128> = InputEventQueue::new();
        assert!(q.is_empty());

        // Erste Füllung bis zur Kapazität (128).
        for i in 0..128u8 {
            assert!(q.push(mk_event(i, i as u64)));
        }
        assert_eq!(q.len(), 128);
        assert_eq!(q.total_pushed, 128);
        assert_eq!(q.dropped_overflow, 0);

        // Überlauf wird sauber verworfen und gezählt.
        assert!(!q.push(mk_event(200, 200)));
        assert!(!q.push(mk_event(201, 201)));
        assert_eq!(q.dropped_overflow, 2);
        assert_eq!(q.total_pushed, 128);

        // Halbes Entleeren + erneutes Füllen erzwingt Wrap-Around.
        for i in 0..64u8 {
            let ev = q.pop().expect("Event muss vorhanden sein");
            assert_eq!(ev.usage, i);
            assert_eq!(ev.timestamp_ms, i as u64);
        }
        assert_eq!(q.len(), 64);

        for i in 0..64u8 {
            assert!(q.push(mk_event(128 + i, 128 + i as u64)));
        }
        assert_eq!(q.len(), 128);
        assert_eq!(q.total_pushed, 192);

        // Rest in exakter FIFO-Reihenfolge entnehmen.
        for i in 64..192u8 {
            let ev = q.pop().expect("Event nach Wrap-Around muss vorhanden sein");
            assert_eq!(ev.usage, i);
            assert_eq!(ev.timestamp_ms, i as u64);
        }
        assert!(q.is_empty());
        assert_eq!(q.pop(), None);
    }
}
