//! Rex-inspiriertes TTY-Session-Backend (`TtySessionServer`).
//!
//! Puffert Boot-Logs und Sitzungszustände UI-unabhängig bereits vor
//! Bootscreen Phase A, damit visuelle Clients in Phase C sofort einen
//! konsistenten Snapshot erhalten.

pub mod ldisc;
pub mod serial_client;
pub mod vt;

#[allow(unused_imports)]
pub use ldisc::{LdiscEvent, LdiscMode, LineDiscipline};
pub use serial_client::SerialTtyClient;
#[allow(unused_imports)]
pub use vt::{TtyCursorShape, TtySessionState, VtEvent, VtParser};

/// Kompakte, heap-freie Ring-Konsole (Stufe 0 – Fundament).
pub struct TtySessionServer {
    #[allow(dead_code)]
    pub ldisc: LineDiscipline,
    pub vt: VtParser,
    log_ring: [u8; 4096],
    log_head: usize,
    log_len: usize,
    pub generation: u64,
}

impl Default for TtySessionServer {
    fn default() -> Self {
        Self::new()
    }
}

impl TtySessionServer {
    pub const fn new() -> Self {
        Self {
            ldisc: LineDiscipline::new(),
            vt: VtParser::new(),
            log_ring: [0; 4096],
            log_head: 0,
            log_len: 0,
            generation: 0,
        }
    }

    /// Schreibt einen UTF-8-/ASCII-String in den `VtParser` und den Scrollback-Ring.
    pub fn push_log_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            match self.vt.feed(b) {
                VtEvent::Char(ch) => self.push_ring_byte(ch),
                VtEvent::Newline => self.push_ring_byte(b'\n'),
                VtEvent::CarriageReturn => {}
                VtEvent::SessionState(_) | VtEvent::None => {}
            }
        }
        self.generation = self.generation.wrapping_add(1);
    }

    fn push_ring_byte(&mut self, b: u8) {
        self.log_ring[self.log_head] = b;
        self.log_head = (self.log_head + 1) % self.log_ring.len();
        if self.log_len < self.log_ring.len() {
            self.log_len += 1;
        }
    }

    /// Anzahl der aktuell im Scrollback-Ring gespeicherten Bytes.
    #[allow(dead_code)]
    pub const fn buffered_bytes(&self) -> usize {
        self.log_len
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

    #[test]
    fn session_server_buffers_logs_and_updates_state() {
        let mut srv = TtySessionServer::new();
        srv.push_log_str("[KERNEL] FerrumOS\n\x1b]7501;state=working\x07");
        assert!(srv.buffered_bytes() > 0);
        assert_eq!(srv.session_state(), TtySessionState::Working);
        assert!(srv.generation >= 1);
    }
}
