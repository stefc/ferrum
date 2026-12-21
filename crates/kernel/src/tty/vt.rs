#![allow(dead_code)]
//! Kompakter `#![no_std]` VT/ANSI/OSC-Parser mit Rex-`OSC 7501` Session-States.

/// Strukturierter Sitzungszustand gemäß Rex-Protokoll (`OSC 7501`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TtySessionState {
    Idle,
    Working,
    Blocked,
    Done,
    Fault,
}

impl TtySessionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Fault => "fault",
        }
    }
}

/// Cursorform (`DECSCUSR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TtyCursorShape {
    Block,
    Beam,
    Underline,
}

/// Ausgabeereignis des `VtParser`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtEvent {
    None,
    /// Druckbares Zeichen / Byte für den aktuellen Zellpuffer.
    Char(u8),
    /// Zeilenumbruch (`\n`).
    Newline,
    /// Wagenrücklauf (`\r`).
    CarriageReturn,
    /// Neuer Rex-Sitzungszustand über `OSC 7501`.
    SessionState(TtySessionState),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParserState {
    Ground,
    Escape,
    Csi,
    Osc,
}

/// Minimaler VT/OSC-Zustandsautomat ohne Heap.
pub struct VtParser {
    state: ParserState,
    osc_buf: [u8; 48],
    osc_len: usize,
    pub session_state: TtySessionState,
    pub cursor_shape: TtyCursorShape,
}

impl Default for VtParser {
    fn default() -> Self {
        Self::new()
    }
}

impl VtParser {
    pub const fn new() -> Self {
        Self {
            state: ParserState::Ground,
            osc_buf: [0; 48],
            osc_len: 0,
            session_state: TtySessionState::Idle,
            cursor_shape: TtyCursorShape::Block,
        }
    }

    /// Speist ein Byte in den Parser ein und liefert ein optionales `VtEvent`.
    pub fn feed(&mut self, byte: u8) -> VtEvent {
        match self.state {
            ParserState::Ground => match byte {
                0x1B => {
                    self.state = ParserState::Escape;
                    VtEvent::None
                }
                b'\n' => VtEvent::Newline,
                b'\r' => VtEvent::CarriageReturn,
                0x20..=0x7E => VtEvent::Char(byte),
                _ => VtEvent::None,
            },
            ParserState::Escape => match byte {
                b'[' => {
                    self.state = ParserState::Csi;
                    VtEvent::None
                }
                b']' => {
                    self.state = ParserState::Osc;
                    self.osc_len = 0;
                    VtEvent::None
                }
                _ => {
                    self.state = ParserState::Ground;
                    VtEvent::None
                }
            },
            ParserState::Csi => {
                if (0x40..=0x7E).contains(&byte) {
                    self.state = ParserState::Ground;
                }
                VtEvent::None
            }
            ParserState::Osc => {
                if byte == 0x07 {
                    self.state = ParserState::Ground;
                    return self.handle_osc();
                }
                if self.osc_len < self.osc_buf.len() {
                    self.osc_buf[self.osc_len] = byte;
                    self.osc_len += 1;
                }
                VtEvent::None
            }
        }
    }

    fn handle_osc(&mut self) -> VtEvent {
        let s = &self.osc_buf[..self.osc_len];
        const PREFIX: &[u8] = b"7501;state=";
        if s.len() > PREFIX.len() && &s[..PREFIX.len()] == PREFIX {
            let val = &s[PREFIX.len()..];
            let new_state = match val {
                b"idle" => Some(TtySessionState::Idle),
                b"working" => Some(TtySessionState::Working),
                b"blocked" => Some(TtySessionState::Blocked),
                b"done" => Some(TtySessionState::Done),
                b"fault" => Some(TtySessionState::Fault),
                _ => None,
            };
            if let Some(st) = new_state {
                self.session_state = st;
                return VtEvent::SessionState(st);
            }
        }
        VtEvent::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osc_7501_session_state() {
        let mut p = VtParser::new();
        assert_eq!(p.session_state, TtySessionState::Idle);
        let mut last = VtEvent::None;
        for &b in b"\x1b]7501;state=working\x07" {
            last = p.feed(b);
        }
        assert_eq!(last, VtEvent::SessionState(TtySessionState::Working));
        assert_eq!(p.session_state, TtySessionState::Working);
    }
}
