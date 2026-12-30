//! Kompakter `#![no_std]` VT/ANSI/OSC-Parser mit Rex-`OSC 7501` Session-States
//! sowie SGR-Farben (`16`, `256`-Color & `Truecolor`) und Bildschirm-Steuersequenzen
//! (`ESC[2J`, `ESC[3J`, `ESC[H`, `ESC[K`).

/// RGB-Farbtripel `(R, G, B)`.
pub type Rgb = (u8, u8, u8);

/// Aufgelöster Darstellungsstil `(fg, bg, bg_grad_end, bold, overline)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedStyle {
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub bg_grad_end: Option<Rgb>,
    pub bold: bool,
    pub overline: bool,
}

/// Aktiver Zeichenstil aus dem ANSI-SGR-Zustand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TtyStyle {
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub bg_grad_end: Option<Rgb>,
    pub bold: bool,
    pub dim: bool,
    pub inverse: bool,
    pub overline: bool,
}

/// Standard-Vordergrundfarbe im Smoked-Paper-Glass-Terminal.
pub const DEFAULT_FG_RGB: Rgb = (0xCE, 0xD8, 0xE6);
/// Ersatz-Hintergrund für `SGR 7` (Inverse), falls kein explizites `bg` gesetzt ist.
pub const DEFAULT_BG_RGB: Rgb = (0x0E, 0x12, 0x1A);

impl TtyStyle {
    pub const fn default_style() -> Self {
        Self {
            fg: DEFAULT_FG_RGB,
            bg: None,
            bg_grad_end: None,
            bold: false,
            dim: false,
            inverse: false,
            overline: false,
        }
    }

    /// Liefert die effektiv zu rendernde `(fg, bg, bg_grad_end, bold, overline)`-Kombination unter
    /// Berücksichtigung von `dim` und `inverse`.
    #[inline]
    pub const fn resolve(self) -> ResolvedStyle {
        let mut fg = self.fg;
        let mut bg = self.bg;
        let mut bg_grad_end = self.bg_grad_end;
        if self.dim {
            fg = (
                ((fg.0 as u16 * 62) / 100) as u8,
                ((fg.1 as u16 * 62) / 100) as u8,
                ((fg.2 as u16 * 62) / 100) as u8,
            );
        }
        if self.inverse {
            let old_bg = match bg {
                Some(b) => b,
                None => DEFAULT_BG_RGB,
            };
            bg = Some(fg);
            bg_grad_end = None;
            fg = old_bg;
        }
        ResolvedStyle {
            fg,
            bg,
            bg_grad_end,
            bold: self.bold,
            overline: self.overline,
        }
    }
}

impl Default for TtyStyle {
    fn default() -> Self {
        Self::default_style()
    }
}

/// Standard-16-Farben-Palette (abgestimmt auf dunkles Smoked-Paper-Glass).
pub const fn ansi_16_rgb(idx: u8) -> (u8, u8, u8) {
    match idx & 0x0F {
        0 => (0x1E, 0x22, 0x2A),  // Black
        1 => (0xE0, 0x6C, 0x75),  // Red
        2 => (0x78, 0xE8, 0xA8),  // Green
        3 => (0xFF, 0xC8, 0x70),  // Yellow / Amber
        4 => (0x70, 0xA8, 0xF0),  // Blue
        5 => (0xD8, 0xA8, 0xFF),  // Magenta
        6 => (0x66, 0xD9, 0xEF),  // Cyan
        7 => (0xCE, 0xD8, 0xE6),  // White
        8 => (0x6A, 0x74, 0x84),  // Bright Black (Gray)
        9 => (0xFF, 0x84, 0x8C),  // Bright Red
        10 => (0x96, 0xF5, 0xBE), // Bright Green
        11 => (0xFF, 0xE0, 0x9C), // Bright Yellow
        12 => (0x92, 0xC4, 0xFF), // Bright Blue
        13 => (0xE8, 0xBE, 0xFF), // Bright Magenta
        14 => (0x8A, 0xEC, 0xFF), // Bright Cyan
        _ => (0xF4, 0xF7, 0xFB),  // Bright White
    }
}

/// Wandelt einen xterm-256-Farbindex in RGB um.
pub const fn ansi_256_rgb(idx: u8) -> (u8, u8, u8) {
    if idx < 16 {
        return ansi_16_rgb(idx);
    }
    if idx >= 232 {
        let level = 8u16 + (idx - 232) as u16 * 10u16;
        let v = if level > 255 { 255 } else { level as u8 };
        return (v, v, v);
    }
    let c = idx - 16;
    let r = c / 36;
    let g = (c / 6) % 6;
    let b = c % 6;
    const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
    (CUBE[r as usize], CUBE[g as usize], CUBE[b as usize])
}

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
#[allow(dead_code)]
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
    /// Bildschirm löschen (`ESC[2J` / `ESC[3J`).
    ClearScreen,
    /// Cursor nach oben links (`ESC[H` / `ESC[r;cH`).
    CursorHome,
    /// Bis Zeilenende löschen (`ESC[K` / `ESC[0K`).
    EraseLine,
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

const MAX_CSI_PARAMS: usize = 24;

/// Minimaler VT/ANSI/OSC-Zustandsautomat ohne Heap.
pub struct VtParser {
    state: ParserState,
    osc_buf: [u8; 48],
    osc_len: usize,
    csi_params: [u16; MAX_CSI_PARAMS],
    csi_count: usize,
    csi_cur: u16,
    csi_has_digit: bool,
    pub style: TtyStyle,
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
            csi_params: [0; MAX_CSI_PARAMS],
            csi_count: 0,
            csi_cur: 0,
            csi_has_digit: false,
            style: TtyStyle::default_style(),
            session_state: TtySessionState::Idle,
            cursor_shape: TtyCursorShape::Block,
        }
    }

    /// Initialisiert einen `alloc_zeroed`-Speicherplatz explizit und niche-sicher in-place.
    ///
    /// # Safety
    /// `dst` muss auf gültigen, ausgerichteten Speicher für `VtParser` zeigen.
    pub unsafe fn init_in_place(dst: *mut Self) {
        unsafe {
            core::ptr::addr_of_mut!((*dst).state).write(ParserState::Ground);
            core::ptr::addr_of_mut!((*dst).osc_buf).write([0; 48]);
            core::ptr::addr_of_mut!((*dst).osc_len).write(0);
            core::ptr::addr_of_mut!((*dst).csi_params).write([0; MAX_CSI_PARAMS]);
            core::ptr::addr_of_mut!((*dst).csi_count).write(0);
            core::ptr::addr_of_mut!((*dst).csi_cur).write(0);
            core::ptr::addr_of_mut!((*dst).csi_has_digit).write(false);
            core::ptr::addr_of_mut!((*dst).style).write(TtyStyle::default_style());
            core::ptr::addr_of_mut!((*dst).session_state).write(TtySessionState::Idle);
            core::ptr::addr_of_mut!((*dst).cursor_shape).write(TtyCursorShape::Block);
        }
    }

    /// Setzt den aktiven ANSI-Stil auf Standardwerte zurück.
    pub fn reset_style(&mut self) {
        self.style = TtyStyle::default_style();
    }

    fn reset_csi(&mut self) {
        self.csi_params = [0; MAX_CSI_PARAMS];
        self.csi_count = 0;
        self.csi_cur = 0;
        self.csi_has_digit = false;
    }

    fn push_csi_param(&mut self) {
        if self.csi_count < MAX_CSI_PARAMS {
            self.csi_params[self.csi_count] = if self.csi_has_digit { self.csi_cur } else { 0 };
            self.csi_count += 1;
        }
        self.csi_cur = 0;
        self.csi_has_digit = false;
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
                    self.reset_csi();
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
            ParserState::Csi => match byte {
                b'0'..=b'9' => {
                    self.csi_cur = self
                        .csi_cur
                        .saturating_mul(10)
                        .saturating_add((byte - b'0') as u16);
                    self.csi_has_digit = true;
                    VtEvent::None
                }
                b';' | b':' => {
                    self.push_csi_param();
                    VtEvent::None
                }
                b'?' => VtEvent::None,
                0x40..=0x7E => {
                    if self.csi_has_digit || self.csi_count > 0 {
                        self.push_csi_param();
                    }
                    self.state = ParserState::Ground;
                    self.handle_csi(byte)
                }
                _ => VtEvent::None,
            },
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

    fn handle_csi(&mut self, final_byte: u8) -> VtEvent {
        match final_byte {
            b'm' => {
                self.apply_sgr();
                VtEvent::None
            }
            b'J' => {
                let p = if self.csi_count > 0 {
                    self.csi_params[0]
                } else {
                    0
                };
                if p == 2 || p == 3 {
                    VtEvent::ClearScreen
                } else {
                    VtEvent::None
                }
            }
            b'H' | b'f' => VtEvent::CursorHome,
            b'K' => VtEvent::EraseLine,
            _ => VtEvent::None,
        }
    }

    fn apply_sgr(&mut self) {
        if self.csi_count == 0 {
            self.style = TtyStyle::default_style();
            return;
        }
        let mut i = 0usize;
        while i < self.csi_count {
            let p = self.csi_params[i];
            match p {
                0 => self.style = TtyStyle::default_style(),
                1 => self.style.bold = true,
                2 => self.style.dim = true,
                7 => self.style.inverse = true,
                22 => {
                    self.style.bold = false;
                    self.style.dim = false;
                }
                27 => self.style.inverse = false,
                30..=37 => self.style.fg = ansi_16_rgb((p - 30) as u8),
                39 => self.style.fg = DEFAULT_FG_RGB,
                40..=47 => {
                    self.style.bg = Some(ansi_16_rgb((p - 40) as u8));
                    self.style.bg_grad_end = None;
                }
                49 => {
                    self.style.bg = None;
                    self.style.bg_grad_end = None;
                }
                53 => self.style.overline = true,
                55 => self.style.overline = false,
                90..=97 => self.style.fg = ansi_16_rgb((p - 90 + 8) as u8),
                100..=107 => {
                    self.style.bg = Some(ansi_16_rgb((p - 100 + 8) as u8));
                    self.style.bg_grad_end = None;
                }
                38 | 48 => {
                    let is_fg = p == 38;
                    if i + 2 < self.csi_count && self.csi_params[i + 1] == 5 {
                        let rgb = ansi_256_rgb(self.csi_params[i + 2].min(255) as u8);
                        if is_fg {
                            self.style.fg = rgb;
                        } else {
                            self.style.bg = Some(rgb);
                            self.style.bg_grad_end = None;
                        }
                        i += 2;
                    } else if i + 4 < self.csi_count && self.csi_params[i + 1] == 2 {
                        let rgb = (
                            self.csi_params[i + 2].min(255) as u8,
                            self.csi_params[i + 3].min(255) as u8,
                            self.csi_params[i + 4].min(255) as u8,
                        );
                        if is_fg {
                            self.style.fg = rgb;
                        } else {
                            self.style.bg = Some(rgb);
                            self.style.bg_grad_end = None;
                        }
                        i += 4;
                    } else if !is_fg
                        && i + 8 < self.csi_count
                        && self.csi_params[i + 1] == 8
                        && self.csi_params[i + 2] == 1
                    {
                        // Ferrum-Erweiterung: `48:8:1:r0:g0:b0:r1:g1:b1` (zellsegmentierter Pixel-Gradient).
                        let c0 = (
                            self.csi_params[i + 3].min(255) as u8,
                            self.csi_params[i + 4].min(255) as u8,
                            self.csi_params[i + 5].min(255) as u8,
                        );
                        let c1 = (
                            self.csi_params[i + 6].min(255) as u8,
                            self.csi_params[i + 7].min(255) as u8,
                            self.csi_params[i + 8].min(255) as u8,
                        );
                        self.style.bg = Some(c0);
                        self.style.bg_grad_end = Some(c1);
                        i += 8;
                    }
                }
                _ => {}
            }
            i += 1;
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

    fn feed_all(p: &mut VtParser, s: &[u8]) -> VtEvent {
        let mut last = VtEvent::None;
        for &b in s {
            last = p.feed(b);
        }
        last
    }

    #[test]
    fn parses_osc_7501_session_state() {
        let mut p = VtParser::new();
        assert_eq!(p.session_state, TtySessionState::Idle);
        let last = feed_all(&mut p, b"\x1b]7501;state=working\x07");
        assert_eq!(last, VtEvent::SessionState(TtySessionState::Working));
        assert_eq!(p.session_state, TtySessionState::Working);
    }

    #[test]
    fn parses_sgr_16_256_truecolor_and_reset() {
        let mut p = VtParser::new();
        assert_eq!(p.style, TtyStyle::default_style());

        feed_all(&mut p, b"\x1b[1;32;44m");
        assert!(p.style.bold);
        assert_eq!(p.style.fg, ansi_16_rgb(2));
        assert_eq!(p.style.bg, Some(ansi_16_rgb(4)));

        feed_all(&mut p, b"\x1b[93;49m");
        assert_eq!(p.style.fg, ansi_16_rgb(11));
        assert_eq!(p.style.bg, None);

        feed_all(&mut p, b"\x1b[38;5;173;48;2;10;20;30m");
        assert_eq!(p.style.fg, ansi_256_rgb(173));
        assert_eq!(p.style.bg, Some((10, 20, 30)));

        feed_all(&mut p, b"\x1b[7;2m");
        let resolved = p.style.resolve();
        assert_eq!(resolved.fg, (10, 20, 30));
        assert!(resolved.bg.is_some());

        feed_all(&mut p, b"\x1b[m");
        assert_eq!(p.style, TtyStyle::default_style());
    }

    #[test]
    fn parses_clear_and_cursor_home() {
        let mut p = VtParser::new();
        assert_eq!(feed_all(&mut p, b"\x1b[2J"), VtEvent::ClearScreen);
        assert_eq!(feed_all(&mut p, b"\x1b[3J"), VtEvent::ClearScreen);
        assert_eq!(feed_all(&mut p, b"\x1b[H"), VtEvent::CursorHome);
        assert_eq!(feed_all(&mut p, b"\x1b[1;1H"), VtEvent::CursorHome);
        assert_eq!(feed_all(&mut p, b"\x1b[K"), VtEvent::EraseLine);
    }
}
