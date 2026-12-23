#![allow(dead_code)]
//! Zeilendisziplin (`LineDiscipline`) für das Rex-inspirierte TTY-Backend.
//!
//! Der Interrupt-/RX-Byte-Ring (`rx_ring: [u8; 256]`) bleibt statisch und
//! heap-frei. Eingabezeile (`line_buf` bis `1024 B`) und Command-History
//! (`64` Einträge) liegen nach `mm::init()` auf dem Kernel-Heap.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

/// Maximale Länge einer Eingabezeile in Bytes.
pub const MAX_LINE_BYTES: usize = 1024;
/// Maximale Anzahl gespeicherter History-Einträge.
pub const MAX_HISTORY: usize = 64;

/// Betriebsmodus der Zeilendisziplin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LdiscMode {
    Canonical,
    Raw,
}

/// Ereignis nach Verarbeitung eines Eingabebytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LdiscEvent {
    None,
    /// Echo-Byte soll an die angeschlossenen Clients gesendet werden.
    EchoByte(u8),
    /// Ein Zeichen wurde gelöscht (`BS SP BS`).
    EchoBackspace,
    /// Komplette Zeile wurde per Enter abgeschlossen (`len` Bytes in `last_ready_line`).
    LineReady(usize),
    /// `Ctrl+C` (Interrupt).
    Interrupt,
    /// `Ctrl+L` (Clear Screen).
    ClearScreen,
}

/// Zeilendisziplin mit statischem `rx_ring` und dynamischer Heap-History.
pub struct LineDiscipline {
    pub mode: LdiscMode,
    pub echo: bool,
    rx_ring: [u8; 256],
    rx_head: usize,
    rx_tail: usize,
    line_buf: Vec<u8>,
    last_ready_line: String,
    history: VecDeque<String>,
    history_cursor: Option<usize>,
}

impl Default for LineDiscipline {
    fn default() -> Self {
        Self::new()
    }
}

impl LineDiscipline {
    /// Erzeugt eine leere `LineDiscipline` ohne Heap-Allokation (geeignet für `static`).
    pub const fn new() -> Self {
        Self {
            mode: LdiscMode::Canonical,
            echo: true,
            rx_ring: [0; 256],
            rx_head: 0,
            rx_tail: 0,
            line_buf: Vec::new(),
            last_ready_line: String::new(),
            history: VecDeque::new(),
            history_cursor: None,
        }
    }

    /// Legt ein empfangenes Byte im `rx_ring` ab (`false`, wenn der Puffer voll ist).
    pub fn push_rx_byte(&mut self, byte: u8) -> bool {
        let next = (self.rx_head + 1) & 0xFF;
        if next == self.rx_tail {
            return false;
        }
        self.rx_ring[self.rx_head] = byte;
        self.rx_head = next;
        true
    }

    /// Verarbeitet das nächste Byte aus dem `rx_ring`.
    pub fn process_next(&mut self) -> LdiscEvent {
        if self.rx_tail == self.rx_head {
            return LdiscEvent::None;
        }
        let b = self.rx_ring[self.rx_tail];
        self.rx_tail = (self.rx_tail + 1) & 0xFF;

        if self.mode == LdiscMode::Raw {
            return LdiscEvent::EchoByte(b);
        }

        match b {
            0x03 => {
                // Ctrl+C
                self.line_buf.clear();
                self.history_cursor = None;
                LdiscEvent::Interrupt
            }
            0x0C => LdiscEvent::ClearScreen, // Ctrl+L
            0x15 => {
                // Ctrl+U
                self.line_buf.clear();
                self.history_cursor = None;
                LdiscEvent::None
            }
            0x08 | 0x7F => {
                if self.line_buf.pop().is_some() {
                    self.history_cursor = None;
                    LdiscEvent::EchoBackspace
                } else {
                    LdiscEvent::None
                }
            }
            b'\r' | b'\n' => {
                let len = self.line_buf.len();
                let line_str = core::str::from_utf8(&self.line_buf).unwrap_or("");
                self.last_ready_line.clear();
                self.last_ready_line.push_str(line_str);
                let trimmed = line_str.trim();
                if !trimmed.is_empty() && self.history.back().map(String::as_str) != Some(trimmed) {
                    self.history.push_back(String::from(trimmed));
                    if self.history.len() > MAX_HISTORY {
                        self.history.pop_front();
                    }
                }
                self.line_buf.clear();
                self.history_cursor = None;
                LdiscEvent::LineReady(len)
            }
            0x20..=0x7E => {
                if self.line_buf.len() < MAX_LINE_BYTES {
                    self.line_buf.push(b);
                    self.history_cursor = None;
                    if self.echo {
                        return LdiscEvent::EchoByte(b);
                    }
                }
                LdiscEvent::None
            }
            _ => LdiscEvent::None,
        }
    }

    /// Liefert die zuletzt per Enter abgeschlossene Eingabezeile.
    pub fn take_line(&mut self) -> &str {
        self.last_ready_line.as_str()
    }

    /// Anzahl der gespeicherten History-Einträge (`0..=64`).
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Iteriert über alle History-Einträge (ältester zuerst).
    pub fn iter_history(&self) -> impl Iterator<Item = &str> {
        self.history.iter().map(String::as_str)
    }

    /// Navigiert einen Eintrag rückwärts in der History (vorbereitet für Pfeil-hoch).
    pub fn history_prev(&mut self) -> Option<&str> {
        if self.history.is_empty() {
            return None;
        }
        let next = match self.history_cursor {
            None => self.history.len() - 1,
            Some(0) => 0,
            Some(idx) => idx - 1,
        };
        self.history_cursor = Some(next);
        self.history.get(next).map(String::as_str)
    }

    /// Navigiert einen Eintrag vorwärts in der History (vorbereitet für Pfeil-runter).
    pub fn history_next(&mut self) -> Option<&str> {
        let cur = self.history_cursor?;
        if cur + 1 < self.history.len() {
            let next = cur + 1;
            self.history_cursor = Some(next);
            self.history.get(next).map(String::as_str)
        } else {
            self.history_cursor = None;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn canonical_line_editing_and_history() {
        let mut ld = LineDiscipline::new();
        for &b in b"syx\x08s\r" {
            assert!(ld.push_rx_byte(b));
        }
        assert_eq!(ld.process_next(), LdiscEvent::EchoByte(b's'));
        assert_eq!(ld.process_next(), LdiscEvent::EchoByte(b'y'));
        assert_eq!(ld.process_next(), LdiscEvent::EchoByte(b'x'));
        assert_eq!(ld.process_next(), LdiscEvent::EchoBackspace);
        assert_eq!(ld.process_next(), LdiscEvent::EchoByte(b's'));
        assert_eq!(ld.process_next(), LdiscEvent::LineReady(3));
        assert_eq!(ld.take_line(), "sys");
        assert_eq!(ld.history_len(), 1);
    }

    #[test]
    fn history_deduplicates_and_caps_at_64() {
        let mut ld = LineDiscipline::new();

        // Lange Zeile (> 128 B) sauber puffern und empfangen.
        let long_cmd: String = core::iter::repeat_n('x', 200).collect();
        for b in long_cmd.bytes() {
            assert!(ld.push_rx_byte(b));
            let _ = ld.process_next();
        }
        assert!(ld.push_rx_byte(b'\n'));
        assert_eq!(ld.process_next(), LdiscEvent::LineReady(200));
        assert_eq!(ld.take_line(), long_cmd.as_str());
        assert_eq!(ld.history_len(), 1);

        // Duplikat direkt dahinter unterdrücken.
        for b in long_cmd.bytes() {
            assert!(ld.push_rx_byte(b));
            let _ = ld.process_next();
        }
        assert!(ld.push_rx_byte(b'\n'));
        assert_eq!(ld.process_next(), LdiscEvent::LineReady(200));
        assert_eq!(ld.history_len(), 1);

        // 70 weitere eindeutige Befehle einfügen -> Ring-Cap bei 64.
        for i in 0..70 {
            let cmd = format!("cmd-{i}");
            for b in cmd.bytes() {
                assert!(ld.push_rx_byte(b));
                let _ = ld.process_next();
            }
            assert!(ld.push_rx_byte(b'\n'));
            let _ = ld.process_next();
        }
        assert_eq!(ld.history_len(), MAX_HISTORY);
        assert_eq!(ld.iter_history().next(), Some("cmd-6"));
        assert_eq!(ld.history_prev(), Some("cmd-69"));
        assert_eq!(ld.history_prev(), Some("cmd-68"));
        assert_eq!(ld.history_next(), Some("cmd-69"));
        assert_eq!(ld.history_next(), None);
    }
}
