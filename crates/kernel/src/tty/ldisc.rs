#![allow(dead_code)]
//! Zeilendisziplin (`LineDiscipline`) für das Rex-inspirierte TTY-Backend.
//!
//! Heap-frei (statische `.bss`- bzw. Inline-Ringpuffer), unterstützt `Canonical`
//! und `Raw`, Echo, Zeilen-Editing (`Backspace`, `Ctrl+U`, `Ctrl+L`, `Ctrl+C`)
//! sowie einen 8-Zeilen-History-Ring.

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
    /// Komplette Zeile wurde per Enter abgeschlossen (`len` in `line_buf`).
    LineReady(usize),
    /// `Ctrl+C` (Interrupt).
    Interrupt,
    /// `Ctrl+L` (Clear Screen).
    ClearScreen,
}

/// Statische, heap-freie Zeilendisziplin.
pub struct LineDiscipline {
    pub mode: LdiscMode,
    pub echo: bool,
    rx_ring: [u8; 256],
    rx_head: usize,
    rx_tail: usize,
    line_buf: [u8; 128],
    line_len: usize,
    history: [[u8; 128]; 8],
    history_lens: [u8; 8],
    history_head: usize,
    history_count: usize,
}

impl Default for LineDiscipline {
    fn default() -> Self {
        Self::new()
    }
}

impl LineDiscipline {
    pub const fn new() -> Self {
        Self {
            mode: LdiscMode::Canonical,
            echo: true,
            rx_ring: [0; 256],
            rx_head: 0,
            rx_tail: 0,
            line_buf: [0; 128],
            line_len: 0,
            history: [[0; 128]; 8],
            history_lens: [0; 8],
            history_head: 0,
            history_count: 0,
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
                self.line_len = 0;
                LdiscEvent::Interrupt
            }
            0x0C => LdiscEvent::ClearScreen, // Ctrl+L
            0x15 => {
                // Ctrl+U
                self.line_len = 0;
                LdiscEvent::None
            }
            0x08 | 0x7F => {
                if self.line_len > 0 {
                    self.line_len -= 1;
                    LdiscEvent::EchoBackspace
                } else {
                    LdiscEvent::None
                }
            }
            b'\r' | b'\n' => {
                let len = self.line_len;
                if len > 0 {
                    self.history[self.history_head][..len].copy_from_slice(&self.line_buf[..len]);
                    self.history_lens[self.history_head] = len as u8;
                    self.history_head = (self.history_head + 1) & 7;
                    if self.history_count < 8 {
                        self.history_count += 1;
                    }
                }
                LdiscEvent::LineReady(len)
            }
            0x20..=0x7E => {
                if self.line_len < self.line_buf.len() {
                    self.line_buf[self.line_len] = b;
                    self.line_len += 1;
                    if self.echo {
                        return LdiscEvent::EchoByte(b);
                    }
                }
                LdiscEvent::None
            }
            _ => LdiscEvent::None,
        }
    }

    /// Liefert die aktuelle Eingabezeile als Byteslice und setzt die Pufferlänge zurück.
    pub fn take_line(&mut self) -> &[u8] {
        let len = self.line_len;
        self.line_len = 0;
        &self.line_buf[..len]
    }

    /// Anzahl der gespeicherten History-Einträge (`0..=8`).
    pub const fn history_count(&self) -> usize {
        self.history_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(ld.take_line(), b"sys");
        assert_eq!(ld.history_count(), 1);
    }
}
