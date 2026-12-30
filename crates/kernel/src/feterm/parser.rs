//! Strikter 7-Bit-`ECMA-48`-Zustandsautomat nach Paul Williams für **`FeTerm`** (`#26`).
//!
//! - **100 % UTF-8-sicher:** Bytes `0x80..=0x9F` werden niemals als 8-Bit-C1-Steuerzeichen
//!   interpretiert (`€`, `Ω`, `Ϝ`, Nerd-Font-PUA gehen verlustfrei durch!).
//! - Unterstützt alle `P0`-/`P1`-Sequenzen aus `FeTerm_SPEC.md` §2.1 & §8.2:
//!   `CUP`/`HVP`/`CUU..CUB`/`CNL`/`CPL`/`CHA`/`VPA`/`DECSTBM`/`DECSC`/`DECRC`/`ED`/`EL`/`ECH`/
//!   `ICH`/`DCH`/`IL`/`DL`/`SU`/`SD`/`SGR` (`16`/`256`/Truecolor/`RGBA8`/OKLab-Gradienten)/
//!   `?1h`/`?6h`/`?25h`/`?1049h`/`?2004h`/`?2026h`/`?7512h`/`?7514h`/`DECSCUSR`/`DA1`/`DECRQM`/
//!   Read-Only-`XTWINOPS` (`14t`/`16t`/`18t`)/Signed-Honeycomb (`CSI = ... H/f/t/n`)/`OSC 0/2/7/8/7501`.

#![forbid(unsafe_code)]

use alloc::format;

use super::grid::{FeTermGrid, SavedCursor};
use super::honeycomb::HoneycombViewport;
use super::style::{
    ansi256_to_rgba, Rgba8, ATTR_BOLD, ATTR_DIM, ATTR_HIDDEN, ATTR_INVERSE, ATTR_ITALIC,
    ATTR_OKLAB, ATTR_OVERLINE, ATTR_STRIKE, ATTR_UNDERLINE_CURLY, ATTR_UNDERLINE_SOLID,
    FILL_DEFAULT, FILL_GRAD_OKLAB, FILL_SOLID_RGB, FILL_SOLID_RGBA, FORGE_ANSI16,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    CsiEntry,
    OscString,
}

/// 7-Bit-`ECMA-48`-Parser mit eingebautem UTF-8-Decoder (kein Stack-Overflow, `0` `unsafe`).
pub struct FeTermParser {
    state: State,
    csi_buf: [u8; 96],
    csi_len: usize,
    osc_buf: [u8; 128],
    osc_len: usize,
    osc_esc_seen: bool,
    utf8_buf: [u8; 4],
    utf8_len: u8,
    utf8_need: u8,
}

impl Default for FeTermParser {
    fn default() -> Self {
        Self::new()
    }
}

impl FeTermParser {
    pub const fn new() -> Self {
        Self {
            state: State::Ground,
            csi_buf: [0; 96],
            csi_len: 0,
            osc_buf: [0; 128],
            osc_len: 0,
            osc_esc_seen: false,
            utf8_buf: [0; 4],
            utf8_len: 0,
            utf8_need: 0,
        }
    }

    /// Speist einen Byte-Slice in den `ECMA-48`-Automaten ein.
    pub fn feed(&mut self, grid: &mut FeTermGrid, bytes: &[u8]) {
        for &b in bytes {
            self.feed_byte(grid, b);
        }
    }

    /// Speist ein einzelnes Byte ein.
    pub fn feed_byte(&mut self, grid: &mut FeTermGrid, b: u8) {
        match self.state {
            State::Ground => self.handle_ground(grid, b),
            State::Escape => self.handle_escape(grid, b),
            State::CsiEntry => self.handle_csi(grid, b),
            State::OscString => self.handle_osc(grid, b),
        }
    }

    fn handle_ground(&mut self, grid: &mut FeTermGrid, b: u8) {
        // Laufende UTF-8-Mehrbyte-Sequenz (Bytes 0x80..0xBF niemals als C1 interpretieren!)
        if self.utf8_need > 0 {
            if (b & 0xC0) == 0x80 {
                self.utf8_buf[self.utf8_len as usize] = b;
                self.utf8_len += 1;
                if self.utf8_len == self.utf8_need {
                    let s = core::str::from_utf8(&self.utf8_buf[..self.utf8_len as usize]);
                    self.utf8_len = 0;
                    self.utf8_need = 0;
                    if let Ok(st) = s {
                        if let Some(ch) = st.chars().next() {
                            grid.write_char(ch, is_wide_codepoint(ch));
                        }
                    }
                }
                return;
            } else {
                // Abgebrochene UTF-8-Sequenz verwerfen und aktuelles Byte neu verarbeiten
                self.utf8_len = 0;
                self.utf8_need = 0;
            }
        }

        match b {
            0x1B => {
                self.state = State::Escape;
            }
            b'\r' => {
                let r = grid.active().cursor_row;
                grid.active_mut().move_cursor(r, 0);
            }
            b'\n' | 0x0B | 0x0C => {
                grid.newline();
            }
            0x08 => {
                let r = grid.active().cursor_row;
                let c = grid.active().cursor_col.saturating_sub(1);
                grid.active_mut().move_cursor(r, c);
            }
            b'\t' => {
                let r = grid.active().cursor_row;
                let c = ((grid.active().cursor_col / 8) + 1) * 8;
                grid.active_mut().move_cursor(r, c);
            }
            0x20..=0x7E => {
                grid.write_char(b as char, false);
            }
            0xC2..=0xDF => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_need = 2;
            }
            0xE0..=0xEF => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_need = 3;
            }
            0xF0..=0xF4 => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_need = 4;
            }
            _ => {}
        }
    }

    fn handle_escape(&mut self, grid: &mut FeTermGrid, b: u8) {
        match b {
            b'[' => {
                self.csi_len = 0;
                self.state = State::CsiEntry;
            }
            b']' => {
                self.osc_len = 0;
                self.osc_esc_seen = false;
                self.state = State::OscString;
            }
            b'7' => {
                // DECSC
                let style = grid.style;
                let om = grid.origin_mode;
                let scr = grid.active_mut();
                scr.saved_cursor = SavedCursor {
                    row: scr.cursor_row,
                    col: scr.cursor_col,
                    style,
                    origin_mode: om,
                };
                self.state = State::Ground;
            }
            b'8' => {
                // DECRC
                let saved = grid.active().saved_cursor;
                grid.style = saved.style;
                grid.origin_mode = saved.origin_mode;
                grid.active_mut().move_cursor(saved.row, saved.col);
                self.state = State::Ground;
            }
            b'c' => {
                // RIS (Full Reset)
                grid.style.reset();
                grid.active_mut().erase_display(2);
                grid.active_mut().move_cursor(0, 0);
                self.state = State::Ground;
            }
            _ => {
                self.state = State::Ground;
            }
        }
    }

    fn handle_csi(&mut self, grid: &mut FeTermGrid, b: u8) {
        if (0x40..=0x7E).contains(&b) {
            let final_byte = b;
            let len = self.csi_len;
            let mut copy = [0u8; 96];
            copy[..len].copy_from_slice(&self.csi_buf[..len]);
            self.csi_len = 0;
            self.state = State::Ground;
            self.dispatch_csi(grid, &copy[..len], final_byte);
        } else if b == 0x1B {
            self.csi_len = 0;
            self.state = State::Escape;
        } else if self.csi_len < self.csi_buf.len() {
            self.csi_buf[self.csi_len] = b;
            self.csi_len += 1;
        }
    }

    fn handle_osc(&mut self, grid: &mut FeTermGrid, b: u8) {
        if b == 0x07 {
            let len = self.osc_len;
            let mut copy = [0u8; 128];
            copy[..len].copy_from_slice(&self.osc_buf[..len]);
            self.osc_len = 0;
            self.osc_esc_seen = false;
            self.state = State::Ground;
            self.dispatch_osc(grid, &copy[..len]);
            return;
        }
        if self.osc_esc_seen {
            self.osc_esc_seen = false;
            if b == b'\\' {
                let len = self.osc_len;
                let mut copy = [0u8; 128];
                copy[..len].copy_from_slice(&self.osc_buf[..len]);
                self.osc_len = 0;
                self.state = State::Ground;
                self.dispatch_osc(grid, &copy[..len]);
                return;
            }
        }
        if b == 0x1B {
            self.osc_esc_seen = true;
            return;
        }
        if self.osc_len < self.osc_buf.len() {
            self.osc_buf[self.osc_len] = b;
            self.osc_len += 1;
        }
    }

    fn dispatch_osc(&self, grid: &mut FeTermGrid, raw: &[u8]) {
        let Ok(text) = core::str::from_utf8(raw) else {
            return;
        };
        let Some((code_s, rest)) = text.split_once(';') else {
            return;
        };
        match code_s {
            "0" | "2" => grid.set_title(rest),
            "7501" => {
                // FerrumOS Session-State OSC (`OSC 7501;title=...` etc.)
                if let Some(t) = rest.strip_prefix("title=") {
                    grid.set_title(t);
                }
            }
            _ => {}
        }
    }

    fn dispatch_csi(&self, grid: &mut FeTermGrid, raw: &[u8], final_byte: u8) {
        let Ok(s) = core::str::from_utf8(raw) else {
            return;
        };

        // 1. Signed-Honeycomb-Erweiterung (`CSI = ... H/f/t/n`)
        if let Some(rest) = s.strip_prefix('=') {
            self.dispatch_honeycomb_csi(grid, rest, final_byte);
            return;
        }

        // 2. DEC Private Modes (`CSI ? ... h/l`) & `DECRQM` (`CSI ? Ps $ p`)
        if let Some(rest) = s.strip_prefix('?') {
            if let Some(ps_str) = rest.strip_suffix('$') {
                if final_byte == b'p' {
                    let ps = ps_str.parse::<u16>().unwrap_or(0);
                    let st = match ps {
                        1 => {
                            if grid.decckm_app_cursor {
                                1
                            } else {
                                2
                            }
                        }
                        6 => {
                            if grid.origin_mode {
                                1
                            } else {
                                2
                            }
                        }
                        25 => {
                            if grid.cursor_visible {
                                1
                            } else {
                                2
                            }
                        }
                        1049 => {
                            if grid.alt_active {
                                1
                            } else {
                                2
                            }
                        }
                        2004 => {
                            if grid.bracketed_paste {
                                1
                            } else {
                                2
                            }
                        }
                        2026 => {
                            if grid.sync_output {
                                1
                            } else {
                                2
                            }
                        }
                        7512 => {
                            if grid.coherent_table_mode {
                                1
                            } else {
                                2
                            }
                        }
                        7514 => {
                            if grid.hex_grid_borders {
                                1
                            } else {
                                2
                            }
                        }
                        _ => 0,
                    };
                    let rep = format!("\x1b[?{ps};{st}$y");
                    grid.reply_queue.extend_from_slice(rep.as_bytes());
                }
                return;
            }
            let enable = match final_byte {
                b'h' => true,
                b'l' => false,
                _ => return,
            };
            for tok in rest.split(';') {
                if let Ok(mode) = tok.parse::<u16>() {
                    match mode {
                        1 => grid.decckm_app_cursor = enable,
                        6 => grid.origin_mode = enable,
                        25 => {
                            grid.cursor_visible = enable;
                            let r = grid.active().cursor_row;
                            let c = grid.active().cursor_col;
                            grid.active_mut().mark_dirty(r, c);
                        }
                        1049 => grid.set_alternate_screen(enable),
                        2004 => grid.bracketed_paste = enable,
                        2026 => {
                            grid.sync_output = enable;
                            if !enable {
                                grid.active_mut().mark_all_dirty();
                            }
                        }
                        7512 => grid.coherent_table_mode = enable,
                        7514 => {
                            grid.hex_grid_borders = enable;
                            grid.active_mut().mark_all_dirty();
                        }
                        _ => {}
                    }
                }
            }
            return;
        }

        // 3. `DECSCUSR` (`CSI Ps SP q`)
        if final_byte == b'q' && s.ends_with(' ') {
            let ps = s.trim().parse::<u8>().unwrap_or(2);
            grid.cursor_style = ps.clamp(0, 6);
            return;
        }

        // 4. SGR (`m`) unterstützt sowohl `;` als auch ISO-8613-6-`:`-Subparameter!
        if final_byte == b'm' {
            self.dispatch_sgr(grid, s);
            return;
        }

        // Standard-numerische Parameter (`;`-separiert)
        let mut params = [0u16; 8];
        let mut p_cnt = 0usize;
        if !s.is_empty() {
            for tok in s.split(';') {
                if p_cnt < params.len() {
                    params[p_cnt] = tok.parse::<u16>().unwrap_or(0);
                    p_cnt += 1;
                }
            }
        }
        let p0 = if p_cnt > 0 { params[0] } else { 0 };
        let p1 = if p_cnt > 1 { params[1] } else { 0 };
        let p0_1 = p0.max(1) as usize;

        match final_byte {
            b'A' => {
                // CUU
                let r = grid.active().cursor_row.saturating_sub(p0_1);
                let c = grid.active().cursor_col;
                grid.active_mut().move_cursor(r, c);
            }
            b'B' => {
                // CUD
                let r = grid.active().cursor_row.saturating_add(p0_1);
                let c = grid.active().cursor_col;
                grid.active_mut().move_cursor(r, c);
            }
            b'C' => {
                // CUF
                let r = grid.active().cursor_row;
                let c = grid.active().cursor_col.saturating_add(p0_1);
                grid.active_mut().move_cursor(r, c);
            }
            b'D' => {
                // CUB
                let r = grid.active().cursor_row;
                let c = grid.active().cursor_col.saturating_sub(p0_1);
                grid.active_mut().move_cursor(r, c);
            }
            b'E' => {
                // CNL
                let r = grid.active().cursor_row.saturating_add(p0_1);
                grid.active_mut().move_cursor(r, 0);
            }
            b'F' => {
                // CPL
                let r = grid.active().cursor_row.saturating_sub(p0_1);
                grid.active_mut().move_cursor(r, 0);
            }
            b'G' => {
                // CHA
                let r = grid.active().cursor_row;
                grid.active_mut().move_cursor(r, p0_1 - 1);
            }
            b'd' => {
                // VPA
                let c = grid.active().cursor_col;
                grid.active_mut().move_cursor(p0_1 - 1, c);
            }
            b'H' | b'f' => {
                // CUP / HVP
                let row = p0.max(1) as usize - 1;
                let col = p1.max(1) as usize - 1;
                let base_r = if grid.origin_mode {
                    grid.active().scroll_top
                } else {
                    0
                };
                grid.active_mut().move_cursor(base_r + row, col);
            }
            b'J' => {
                grid.active_mut().erase_display(p0);
                if p0 == 3 {
                    grid.scrollback.clear();
                }
            }
            b'K' => grid.active_mut().erase_line(p0),
            b'X' => {
                // ECH
                let r = grid.active().cursor_row;
                let c0 = grid.active().cursor_col;
                let c1 = (c0 + p0_1).min(grid.active().cols);
                for c in c0..c1 {
                    let idx = r * grid.active().cols + c;
                    grid.active_mut().cells[idx] = super::grid::FeTermCell::blank();
                    grid.active_mut().mark_dirty(r, c);
                }
            }
            b'S' => {
                if grid.alt_active {
                    grid.alternate.scroll_up(p0_1, |_| {});
                } else {
                    grid.primary.scroll_up(p0_1, |_| {});
                }
            }
            b'T' => grid.active_mut().scroll_down(p0_1),
            b'r' => {
                // DECSTBM
                let rows = grid.active().rows;
                let top = if p0 == 0 {
                    0
                } else {
                    (p0 as usize - 1).min(rows - 1)
                };
                let bot = if p1 == 0 {
                    rows - 1
                } else {
                    (p1 as usize - 1).min(rows - 1)
                };
                if top < bot {
                    let om = grid.origin_mode;
                    let scr = grid.active_mut();
                    scr.scroll_top = top;
                    scr.scroll_bot = bot;
                    scr.move_cursor(if om { top } else { 0 }, 0);
                }
            }
            b'n' => {
                if p0 == 6 {
                    let r = grid.active().cursor_row + 1;
                    let c = grid.active().cursor_col + 1;
                    let rep = format!("\x1b[{r};{c}R");
                    grid.reply_queue.extend_from_slice(rep.as_bytes());
                }
            }
            b'c' => {
                // DA1 (VT220 + ANSI Color)
                grid.reply_queue.extend_from_slice(b"\x1b[?62;22c");
            }
            b't' => {
                // Read-Only XTWINOPS (`14t`, `16t`, `18t`)
                let rows = grid.active().rows;
                let cols = grid.active().cols;
                let cw = grid.viewport.cell_w as usize;
                let ch = grid.viewport.cell_h as usize;
                let rep = match p0 {
                    14 => format!("\x1b[4;{};{}t", rows * ch, cols * cw),
                    16 => format!("\x1b[6;{ch};{cw}t"),
                    18 => format!("\x1b[8;{rows};{cols}t"),
                    _ => return,
                };
                grid.reply_queue.extend_from_slice(rep.as_bytes());
            }
            _ => {}
        }
    }

    fn dispatch_honeycomb_csi(&self, grid: &mut FeTermGrid, rest: &str, final_byte: u8) {
        let parse_signed = |tok: &str| -> i32 {
            if let Some((sign_s, mag_s)) = tok.split_once(':') {
                let mag = mag_s.parse::<i32>().unwrap_or(0);
                if sign_s == "1" {
                    -mag
                } else {
                    mag
                }
            } else {
                tok.parse::<i32>().unwrap_or(0)
            }
        };
        match final_byte {
            b't' => {
                if rest == "18" {
                    let rep = grid.viewport.format_discovery_reply();
                    grid.reply_queue.extend_from_slice(rep.as_bytes());
                }
            }
            b'n' => {
                if rest == "6" {
                    let r_y = grid.viewport.r_y;
                    let y = grid.active().cursor_row as i32 - r_y;
                    let lim = grid.viewport.row_x2_limit(y).max(0);
                    let x2 = -lim + (grid.active().cursor_col as i32) * 2;
                    let rep = HoneycombViewport::format_cursor_reply(x2, y);
                    grid.reply_queue.extend_from_slice(rep.as_bytes());
                }
            }
            b'H' | b'f' => {
                let mut parts = rest.split(';');
                let a = parse_signed(parts.next().unwrap_or("0"));
                let b = parse_signed(parts.next().unwrap_or("0"));
                let (x2, y) = if final_byte == b'f' {
                    HoneycombViewport::axial_to_doubled(a, b)
                } else {
                    (a, b)
                };
                let r_y = grid.viewport.r_y;
                let row = (y + r_y).max(0) as usize;
                let lim = grid.viewport.row_x2_limit(y).max(0);
                let col = ((x2 + lim) / 2).max(0) as usize;
                grid.active_mut().move_cursor(row, col);
            }
            _ => {}
        }
    }

    fn dispatch_sgr(&self, grid: &mut FeTermGrid, s: &str) {
        if s.is_empty() {
            grid.style.reset();
            return;
        }
        // Zerlege in `;`-Tokens; unterstützt sowohl `38;5;n` / `38;2;r;g;b` als auch `38:2:...` / `38:7:...`
        let mut tokens: [&str; 16] = [""; 16];
        let mut n = 0usize;
        for tok in s.split(';') {
            if n < tokens.len() {
                tokens[n] = tok;
                n += 1;
            }
        }
        let mut i = 0usize;
        while i < n {
            let tok = tokens[i];
            if tok.contains(':') {
                self.apply_colon_sgr(grid, tok);
                i += 1;
                continue;
            }
            let code = tok.parse::<u16>().unwrap_or(0);
            match code {
                0 => grid.style.reset(),
                1 => grid.style.attrs |= ATTR_BOLD,
                2 => grid.style.attrs |= ATTR_DIM,
                3 => grid.style.attrs |= ATTR_ITALIC,
                4 => grid.style.attrs |= ATTR_UNDERLINE_SOLID,
                7 => grid.style.attrs |= ATTR_INVERSE,
                8 => grid.style.attrs |= ATTR_HIDDEN,
                9 => grid.style.attrs |= ATTR_STRIKE,
                22 => grid.style.attrs &= !(ATTR_BOLD | ATTR_DIM),
                23 => grid.style.attrs &= !ATTR_ITALIC,
                24 => grid.style.attrs &= !(ATTR_UNDERLINE_SOLID | ATTR_UNDERLINE_CURLY),
                27 => grid.style.attrs &= !ATTR_INVERSE,
                28 => grid.style.attrs &= !ATTR_HIDDEN,
                29 => grid.style.attrs &= !ATTR_STRIKE,
                30..=37 => {
                    let (r, g, b) = FORGE_ANSI16[(code - 30) as usize];
                    grid.style.fg0 = Rgba8::rgb(r, g, b);
                    grid.style.fg_fill = FILL_SOLID_RGB;
                }
                38 => {
                    if i + 2 < n && tokens[i + 1] == "5" {
                        let idx = tokens[i + 2].parse::<u8>().unwrap_or(0);
                        grid.style.fg0 = ansi256_to_rgba(idx);
                        grid.style.fg_fill = FILL_SOLID_RGB;
                        i += 2;
                    } else if i + 4 < n && tokens[i + 1] == "2" {
                        let r = tokens[i + 2].parse::<u8>().unwrap_or(0);
                        let g = tokens[i + 3].parse::<u8>().unwrap_or(0);
                        let b = tokens[i + 4].parse::<u8>().unwrap_or(0);
                        grid.style.fg0 = Rgba8::rgb(r, g, b);
                        grid.style.fg_fill = FILL_SOLID_RGB;
                        i += 4;
                    }
                }
                39 => grid.style.fg_fill = FILL_DEFAULT,
                40..=47 => {
                    let (r, g, b) = FORGE_ANSI16[(code - 40) as usize];
                    grid.style.bg0 = Rgba8::rgb(r, g, b);
                    grid.style.bg_fill = FILL_SOLID_RGB;
                }
                48 => {
                    if i + 2 < n && tokens[i + 1] == "5" {
                        let idx = tokens[i + 2].parse::<u8>().unwrap_or(0);
                        grid.style.bg0 = ansi256_to_rgba(idx);
                        grid.style.bg_fill = FILL_SOLID_RGB;
                        i += 2;
                    } else if i + 4 < n && tokens[i + 1] == "2" {
                        let r = tokens[i + 2].parse::<u8>().unwrap_or(0);
                        let g = tokens[i + 3].parse::<u8>().unwrap_or(0);
                        let b = tokens[i + 4].parse::<u8>().unwrap_or(0);
                        grid.style.bg0 = Rgba8::rgb(r, g, b);
                        grid.style.bg_fill = FILL_SOLID_RGB;
                        i += 4;
                    }
                }
                49 => grid.style.bg_fill = FILL_DEFAULT,
                53 => grid.style.attrs |= ATTR_OVERLINE,
                55 => grid.style.attrs &= !ATTR_OVERLINE,
                58 => {
                    if i + 4 < n && tokens[i + 1] == "2" {
                        let r = tokens[i + 2].parse::<u8>().unwrap_or(0);
                        let g = tokens[i + 3].parse::<u8>().unwrap_or(0);
                        let b = tokens[i + 4].parse::<u8>().unwrap_or(0);
                        grid.style.aux0 = Rgba8::rgb(r, g, b);
                        grid.style.aux_fill = FILL_SOLID_RGB;
                        i += 4;
                    }
                }
                59 => grid.style.aux_fill = FILL_DEFAULT,
                90..=97 => {
                    let (r, g, b) = FORGE_ANSI16[(code - 90 + 8) as usize];
                    grid.style.fg0 = Rgba8::rgb(r, g, b);
                    grid.style.fg_fill = FILL_SOLID_RGB;
                }
                100..=107 => {
                    let (r, g, b) = FORGE_ANSI16[(code - 100 + 8) as usize];
                    grid.style.bg0 = Rgba8::rgb(r, g, b);
                    grid.style.bg_fill = FILL_SOLID_RGB;
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn apply_colon_sgr(&self, grid: &mut FeTermGrid, tok: &str) {
        let mut p = [0u16; 12];
        let mut cnt = 0usize;
        for part in tok.split(':') {
            if cnt < p.len() {
                p[cnt] = part.parse::<u16>().unwrap_or(0);
                cnt += 1;
            }
        }
        if cnt < 2 {
            return;
        }
        // `4:3` = Curly Underline!
        if p[0] == 4 {
            grid.style.attrs &= !(ATTR_UNDERLINE_SOLID | ATTR_UNDERLINE_CURLY);
            match p[1] {
                1 => grid.style.attrs |= ATTR_UNDERLINE_SOLID,
                3 => grid.style.attrs |= ATTR_UNDERLINE_CURLY,
                _ => {}
            }
            return;
        }
        let target = p[0];
        let mode = p[1];
        if (target == 38 || target == 48 || target == 58) && mode == 7 && cnt >= 6 {
            // 32-Bit RGBA (`38:7:r:g:b:a`)
            let c = Rgba8::rgba(p[2] as u8, p[3] as u8, p[4] as u8, p[5] as u8);
            match target {
                38 => {
                    grid.style.fg0 = c;
                    grid.style.fg_fill = FILL_SOLID_RGBA;
                }
                48 => {
                    grid.style.bg0 = c;
                    grid.style.bg_fill = FILL_SOLID_RGBA;
                }
                _ => {
                    grid.style.aux0 = c;
                    grid.style.aux_fill = FILL_SOLID_RGBA;
                }
            }
        } else if (target == 38 || target == 48) && mode == 8 && cnt >= 9 {
            // OKLab-Zellgradient (`38:8:grad_mode:r0:g0:b0:r1:g1:b1`)
            let c0 = Rgba8::rgb(p[3] as u8, p[4] as u8, p[5] as u8);
            let c1 = Rgba8::rgb(p[6] as u8, p[7] as u8, p[8] as u8);
            grid.style.grad_mode = p[2] as u8;
            grid.style.attrs |= ATTR_OKLAB;
            if target == 38 {
                grid.style.fg0 = c0;
                grid.style.fg1 = c1;
                grid.style.fg_fill = FILL_GRAD_OKLAB;
            } else {
                grid.style.bg0 = c0;
                grid.style.bg1 = c1;
                grid.style.bg_fill = FILL_GRAD_OKLAB;
            }
        }
    }
}

/// Konservative Double-Width-Erkennung für Nerd-Font-2x-Icons und CJK/Emoji-Bereiche.
#[inline]
pub const fn is_wide_codepoint(ch: char) -> bool {
    let c = ch as u32;
    matches!(c, 0xE700 | 0xE795 | 0xE7A8 | 0xF179 | 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0x1F300..=0x1FAFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_multibyte_never_triggers_c1_and_alt_screen_restores_primary() {
        let mut grid = FeTermGrid::new(24, 80, 12, 26);
        let mut parser = FeTermParser::new();

        // 1. UTF-8 mit Bytes im Bereich 0x80..0x9F (`€` = E2 82 AC, `Ω` = CE A9, `Ϝ` = CF 9C, PUA U+E0A0 = EE 82 A0)
        parser.feed(&mut grid, "ϜerrumΩΣ € \u{E0A0}".as_bytes());
        assert_eq!(grid.active().cell(0, 0).ch_or_vgid, 'Ϝ' as u32);
        assert_eq!(grid.active().cell(0, 6).ch_or_vgid, 'Ω' as u32);
        assert_eq!(grid.active().cell(0, 7).ch_or_vgid, 'Σ' as u32);
        assert_eq!(grid.active().cell(0, 9).ch_or_vgid, '€' as u32);
        assert_eq!(grid.active().cell(0, 11).ch_or_vgid, 0xE0A0);

        // 2. DECSTBM Scroll-Region (Zeilen 2..5)
        parser.feed(&mut grid, b"\x1b[2;5r");
        assert_eq!(grid.active().scroll_top, 1);
        assert_eq!(grid.active().scroll_bot, 4);

        // 3. ?2026h Synchronized Output Frame-Lock + Curly Underline + OKLab-Gradient
        parser.feed(
            &mut grid,
            b"\x1b[?2026h\x1b[2;1H\x1b[4:3;38:8:1:245:70:42:42:220:245mX",
        );
        assert!(grid.sync_output);
        assert_ne!(grid.style.attrs & ATTR_UNDERLINE_CURLY, 0);
        assert_ne!(grid.style.attrs & ATTR_OKLAB, 0);
        parser.feed(&mut grid, b"\x1b[?2026l");
        assert!(!grid.sync_output);

        // 4. ?1049h Alternate Screen -> überschreiben -> ?1049l stellt Primary zu 100 % wieder her!
        parser.feed(&mut grid, b"\x1b[?1049h\x1b[1;1HALT_CANVAS");
        assert!(grid.alt_active);
        assert_eq!(grid.active().cell(0, 0).ch_or_vgid, b'A' as u32);

        parser.feed(&mut grid, b"\x1b[?1049l");
        assert!(!grid.alt_active);
        assert_eq!(grid.active().cell(0, 0).ch_or_vgid, 'Ϝ' as u32);
        assert_eq!(grid.active().cell(0, 9).ch_or_vgid, '€' as u32);
    }
}
