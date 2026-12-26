//! Rex-inspiriertes TTY-Session-Backend (`TtySessionServer`).
//!
//! Puffert Boot-Logs und Sitzungszustände UI-unabhängig bereits vor
//! Bootscreen Phase A, damit visuelle Clients in Phase C sofort einen
//! konsistenten Snapshot erhalten. Scrollback-Zeilen liegen nach `mm::init()`
//! auf dem Kernel-Heap (`VecDeque<String>`).

pub mod ldisc;
pub mod serial_client;
pub mod vt;

use alloc::collections::VecDeque;
use alloc::string::String;

#[allow(unused_imports)]
pub use ldisc::{LdiscEvent, LdiscMode, LineDiscipline};
pub use serial_client::SerialTtyClient;
#[allow(unused_imports)]
pub use vt::{TtyCursorShape, TtySessionState, VtEvent, VtParser};

/// Standard-Obergrenze für den zeilenbasierten Scrollback-Puffer.
pub const DEFAULT_MAX_SCROLLBACK_LINES: usize = 512;
/// Sicherheitsdeckel pro einzelner Zeile (bricht darüber automatisch um).
const MAX_LINE_BYTES: usize = 2048;

/// Dynamisches TTY-Session-Backend mit zeilenbasiertem Heap-Scrollback.
pub struct TtySessionServer {
    #[allow(dead_code)]
    pub ldisc: LineDiscipline,
    pub vt: VtParser,
    scrollback: VecDeque<String>,
    current_line: String,
    max_scrollback_lines: usize,
    buffered_bytes: usize,
    pub generation: u64,
}

impl Default for TtySessionServer {
    fn default() -> Self {
        Self::new()
    }
}

impl TtySessionServer {
    /// Erzeugt einen leeren Server ohne Heap-Allokation (geeignet für `static`).
    pub const fn new() -> Self {
        Self {
            ldisc: LineDiscipline::new(),
            vt: VtParser::new(),
            scrollback: VecDeque::new(),
            current_line: String::new(),
            max_scrollback_lines: DEFAULT_MAX_SCROLLBACK_LINES,
            buffered_bytes: 0,
            generation: 0,
        }
    }

    /// Schreibt einen UTF-8-/ASCII-String in den `VtParser` und den Scrollback-Puffer.
    pub fn push_log_str(&mut self, s: &str) {
        for ch in s.chars() {
            if ch.is_ascii() {
                match self.vt.feed(ch as u8) {
                    VtEvent::Char(b) => {
                        if self.current_line.len() >= MAX_LINE_BYTES {
                            self.commit_current_line();
                        }
                        let c = b as char;
                        self.current_line.push(c);
                        self.buffered_bytes = self.buffered_bytes.saturating_add(1);
                    }
                    VtEvent::Newline => self.commit_current_line(),
                    VtEvent::CarriageReturn | VtEvent::SessionState(_) | VtEvent::None => {}
                }
            } else {
                if self.current_line.len() + ch.len_utf8() > MAX_LINE_BYTES {
                    self.commit_current_line();
                }
                self.current_line.push(ch);
                self.buffered_bytes = self.buffered_bytes.saturating_add(ch.len_utf8());
            }
        }
        self.generation = self.generation.wrapping_add(1);
    }

    fn commit_current_line(&mut self) {
        let line = core::mem::take(&mut self.current_line);
        self.scrollback.push_back(line);
        while self.scrollback.len() > self.max_scrollback_lines {
            if let Some(removed) = self.scrollback.pop_front() {
                self.buffered_bytes = self.buffered_bytes.saturating_sub(removed.len());
            }
        }
    }

    /// Anzahl der aktuell gepufferten Zeilen (inkl. nicht-leerer aktueller Zeile).
    #[allow(dead_code)]
    pub fn line_count(&self) -> usize {
        self.scrollback.len() + usize::from(!self.current_line.is_empty())
    }

    /// Konfigurierte Obergrenze der Scrollback-Zeilen.
    #[allow(dead_code)]
    pub const fn max_scrollback_lines(&self) -> usize {
        self.max_scrollback_lines
    }

    /// Anzahl der aktuell im Scrollback gespeicherten Bytes.
    #[allow(dead_code)]
    pub const fn buffered_bytes(&self) -> usize {
        self.buffered_bytes
    }

    /// Liefert die letzten `max_count` Zeilen in chronologischer Reihenfolge.
    #[allow(dead_code)]
    pub fn iter_recent_lines(&self, max_count: usize) -> impl Iterator<Item = &str> {
        let total = self.line_count();
        let skip = total.saturating_sub(max_count);
        let cur_iter = (!self.current_line.is_empty())
            .then_some(self.current_line.as_str())
            .into_iter();
        self.scrollback
            .iter()
            .map(String::as_str)
            .chain(cur_iter)
            .skip(skip)
    }

    /// Leert den gesamten Scrollback-Puffer und gibt die Strings an den Heap zurück.
    #[allow(dead_code)]
    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.current_line.clear();
        self.buffered_bytes = 0;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Aktueller `OSC 7501`-Sitzungszustand.
    #[allow(dead_code)]
    pub const fn session_state(&self) -> TtySessionState {
        self.vt.session_state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn session_server_buffers_logs_and_updates_state() {
        let mut srv = TtySessionServer::new();
        srv.push_log_str("[KERNEL] FerrumOS\n\x1b]7501;state=working\x07");
        assert!(srv.buffered_bytes() > 0);
        assert_eq!(srv.line_count(), 1);
        assert_eq!(srv.session_state(), TtySessionState::Working);
        assert!(srv.generation >= 1);
    }

    #[test]
    fn scrollback_caps_at_512_lines_and_clears() {
        let mut srv = TtySessionServer::new();
        for i in 0..600 {
            let line = format!("line {i}\n");
            srv.push_log_str(&line);
        }
        assert_eq!(srv.line_count(), 512);
        assert_eq!(srv.iter_recent_lines(512).next(), Some("line 88"));
        assert_eq!(srv.iter_recent_lines(1).next(), Some("line 599"));
        assert!(srv.buffered_bytes() > 0);

        srv.clear_scrollback();
        assert_eq!(srv.line_count(), 0);
        assert_eq!(srv.buffered_bytes(), 0);
    }
}
