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
    scroll_offset: usize,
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
            scroll_offset: 0,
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

    /// Liefert den aktuellen Scroll-Versatz in Zeilen über dem unteren Ende (`0` = live).
    #[allow(dead_code)]
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Scrollt `lines` Zeilen nach oben im Ringpuffer (geklemmt auf die Pufferlänge).
    #[allow(dead_code)]
    pub fn scroll_up(&mut self, lines: usize, visible_rows: usize) {
        let max_off = self.line_count().saturating_sub(visible_rows);
        let next = self.scroll_offset.saturating_add(lines).min(max_off);
        if next != self.scroll_offset {
            self.scroll_offset = next;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Scrollt `lines` Zeilen nach unten (Richtung `0` = neuestes Ende).
    #[allow(dead_code)]
    pub fn scroll_down(&mut self, lines: usize) {
        let next = self.scroll_offset.saturating_sub(lines);
        if next != self.scroll_offset {
            self.scroll_offset = next;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Springt sofort zurück ans untere Ende (z. B. beim nächsten Tastendruck im Prompt).
    #[allow(dead_code)]
    pub fn reset_scroll(&mut self) {
        if self.scroll_offset != 0 {
            self.scroll_offset = 0;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Liefert `max_count` sichtbare Zeilen unter Berücksichtigung von [`Self::scroll_offset`].
    #[allow(dead_code)]
    pub fn iter_window_lines(&self, max_count: usize) -> impl Iterator<Item = &str> {
        let total = self.line_count();
        let end = total.saturating_sub(self.scroll_offset);
        let skip = end.saturating_sub(max_count);
        let cur_iter = (!self.current_line.is_empty())
            .then_some(self.current_line.as_str())
            .into_iter();
        self.scrollback
            .iter()
            .map(String::as_str)
            .chain(cur_iter)
            .skip(skip)
            .take(max_count)
    }

    /// Liefert die letzten `max_count` Zeilen in chronologischer Reihenfolge.
    #[allow(dead_code)]
    pub fn iter_recent_lines(&self, max_count: usize) -> impl Iterator<Item = &str> {
        self.iter_window_lines(max_count)
    }

    /// Leert den gesamten Scrollback-Puffer und gibt die Strings an den Heap zurück.
    #[allow(dead_code)]
    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.current_line.clear();
        self.buffered_bytes = 0;
        self.scroll_offset = 0;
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

    #[test]
    fn scrollback_clamps_to_ring_bounds_and_snaps_back_on_input() {
        let mut srv = TtySessionServer::new();
        for i in 0..10 {
            let line = format!("l{i}\n");
            srv.push_log_str(&line);
        }
        assert_eq!(
            srv.iter_window_lines(3).collect::<alloc::vec::Vec<_>>(),
            ["l7", "l8", "l9"]
        );
        srv.scroll_up(3, 3);
        assert_eq!(srv.scroll_offset(), 3);
        assert_eq!(
            srv.iter_window_lines(3).collect::<alloc::vec::Vec<_>>(),
            ["l4", "l5", "l6"]
        );
        srv.scroll_up(999, 3);
        assert_eq!(srv.scroll_offset(), 7);
        assert_eq!(
            srv.iter_window_lines(3).collect::<alloc::vec::Vec<_>>(),
            ["l0", "l1", "l2"]
        );
        srv.scroll_down(2);
        assert_eq!(srv.scroll_offset(), 5);
        srv.reset_scroll();
        assert_eq!(srv.scroll_offset(), 0);
    }
}
