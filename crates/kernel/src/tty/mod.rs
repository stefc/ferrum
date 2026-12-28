//! Rex-inspiriertes TTY-Session-Backend (`TtySessionServer`).
//!
//! Puffert Boot-Logs, ANSI-gestylte Boxen und Sitzungszustände UI-unabhängig bereits vor
//! Bootscreen Phase A, damit visuelle Clients in Phase C sofort einen
//! konsistenten Snapshot erhalten. Scrollback-Zeilen liegen nach `mm::init()`
//! auf dem Kernel-Heap (`VecDeque<TtyLine>`).

pub mod ldisc;
pub mod manager;
pub mod serial_client;
pub mod vim_cmd;
pub mod vt;

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

#[allow(unused_imports)]
pub use ldisc::{LdiscEvent, LdiscMode, LineDiscipline};
#[allow(unused_imports)]
pub use manager::{CompassDir, CompassIntent, SessionManager, TtySession, MAX_SESSIONS};
pub use serial_client::SerialTtyClient;
#[allow(unused_imports)]
pub use vim_cmd::{
    apply_byte_to_vim_mode, apply_key_to_vim_mode, parse_vim_command, VimCmd, VimKeyOutcome,
    WindowCmdMode,
};
#[allow(unused_imports)]
pub use vt::{
    ansi_16_rgb, ansi_256_rgb, TtyCursorShape, TtySessionState, TtyStyle, VtEvent, VtParser,
    DEFAULT_BG_RGB, DEFAULT_FG_RGB,
};

/// Standard-Obergrenze für den zeilenbasierten Scrollback-Puffer.
pub const DEFAULT_MAX_SCROLLBACK_LINES: usize = 512;
/// Sicherheitsdeckel pro einzelner Zeile (bricht darüber automatisch um).
const MAX_LINE_BYTES: usize = 2048;

/// Run-Length-codiertes Stilsegment innerhalb einer [`TtyLine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TtyStyleSpan {
    /// Startindex in Unicode-Codepoints (`chars`).
    pub start_char: usize,
    pub style: TtyStyle,
}

/// Eine einzelne TTY-Logzeile samt ANSI-Stil-Spans (ASCII & UTF-8).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TtyLine {
    text: String,
    char_count: usize,
    spans: Vec<TtyStyleSpan>,
}

impl TtyLine {
    pub const fn new() -> Self {
        Self {
            text: String::new(),
            char_count: 0,
            spans: Vec::new(),
        }
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        self.text.as_str()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.text.len()
    }

    #[inline]
    pub fn char_count(&self) -> usize {
        self.char_count
    }

    pub fn push_char(&mut self, ch: char, style: TtyStyle) {
        if self.spans.last().map(|s| s.style) != Some(style) {
            self.spans.push(TtyStyleSpan {
                start_char: self.char_count,
                style,
            });
        }
        self.text.push(ch);
        self.char_count += 1;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.char_count = 0;
        self.spans.clear();
    }

    /// Liefert den Stil für den `char_idx`-ten Codepoint dieser Zeile.
    #[inline]
    pub fn style_at_char(&self, char_idx: usize) -> TtyStyle {
        let mut cur = TtyStyle::default_style();
        for span in &self.spans {
            if span.start_char > char_idx {
                break;
            }
            cur = span.style;
        }
        cur
    }

    /// Anzahl der Bildschirmzeilen beim weichen Umbruch an `max_cols`.
    #[inline]
    pub fn wrapped_row_count(&self, max_cols: usize) -> usize {
        if max_cols == 0 || self.char_count == 0 {
            1
        } else {
            self.char_count.div_ceil(max_cols)
        }
    }
}

/// Schreibt `s` auf exakt `width` sichtbare Zeichen zurechtgestutzt bzw. mit Leerzeichen
/// aufgefüllt in `out` (erhält ANSI-Escape-Sequenzen und fügt am Ende bei Bedarf `reset` an).
pub fn push_ansi_padded(out: &mut String, s: &str, width: usize) {
    let mut vis = 0usize;
    let mut in_esc = false;
    let mut in_osc = false;
    let mut saw_esc = false;
    for ch in s.chars() {
        if in_osc {
            out.push(ch);
            if ch == '\x07' {
                in_osc = false;
            }
            continue;
        }
        if in_esc {
            out.push(ch);
            if ch == ']' {
                in_osc = true;
                in_esc = false;
            } else if ch != '[' && ('@'..='~').contains(&ch) {
                in_esc = false;
            }
            continue;
        }
        if ch == '\x1b' {
            saw_esc = true;
            in_esc = true;
            out.push(ch);
            continue;
        }
        if vis < width {
            out.push(ch);
            vis += 1;
        }
    }
    if saw_esc {
        out.push_str("\x1b[0m");
    }
    while vis < width {
        out.push(' ');
        vis += 1;
    }
}

/// Rendert zwei gleich breite, ANSI-gefärbte Boxen nebeneinander (`left | gap | right`)
/// mit abgerundeten Unicode-/Nerd-Font-Rahmenzeichen (`╭─╮│╰─╯`).
/// Jede Box belegt `box_w` sichtbare Zeichen, dazwischen liegen `gap` Leerzeichen.
pub fn format_box_pair(
    out: &mut String,
    box_w: usize,
    gap: usize,
    left_title: &str,
    left_rows: &[String],
    right_title: &str,
    right_rows: &[String],
) {
    use core::fmt::Write;
    let inner_w = box_w.saturating_sub(4);
    let border_col = "\x1b[38;5;173m";
    let title_col = "\x1b[1;38;5;222m";
    let rst = "\x1b[0m";

    let push_top = |dst: &mut String, title: &str| {
        let max_title = box_w.saturating_sub(7);
        let t_vis = title.chars().count().min(max_title);
        let short_t: String = title.chars().take(t_vis).collect();
        let dashes = box_w.saturating_sub(5 + t_vis);
        dst.push_str(border_col);
        dst.push_str("╭─ ");
        dst.push_str(title_col);
        dst.push_str(&short_t);
        dst.push_str(border_col);
        dst.push(' ');
        for _ in 0..dashes {
            dst.push('─');
        }
        dst.push('╮');
        dst.push_str(rst);
    };

    let push_bot = |dst: &mut String| {
        dst.push_str(border_col);
        dst.push('╰');
        for _ in 0..box_w.saturating_sub(2) {
            dst.push('─');
        }
        dst.push('╯');
        dst.push_str(rst);
    };

    push_top(out, left_title);
    for _ in 0..gap {
        out.push(' ');
    }
    push_top(out, right_title);
    out.push('\n');

    let row_cnt = left_rows.len().max(right_rows.len());
    for i in 0..row_cnt {
        out.push_str(border_col);
        out.push_str("│ ");
        out.push_str(rst);
        push_ansi_padded(out, left_rows.get(i).map_or("", String::as_str), inner_w);
        out.push_str(border_col);
        out.push_str(" │");
        out.push_str(rst);
        for _ in 0..gap {
            out.push(' ');
        }
        out.push_str(border_col);
        out.push_str("│ ");
        out.push_str(rst);
        push_ansi_padded(out, right_rows.get(i).map_or("", String::as_str), inner_w);
        out.push_str(border_col);
        out.push_str(" │");
        out.push_str(rst);
        let _ = writeln!(out);
    }

    push_bot(out);
    for _ in 0..gap {
        out.push(' ');
    }
    push_bot(out);
    out.push('\n');
}

/// Dynamisches TTY-Session-Backend mit zeilenbasiertem ANSI-Heap-Scrollback.
pub struct TtySessionServer {
    #[allow(dead_code)]
    pub ldisc: LineDiscipline,
    pub vt: VtParser,
    scrollback: VecDeque<TtyLine>,
    current_line: TtyLine,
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
            current_line: TtyLine::new(),
            max_scrollback_lines: DEFAULT_MAX_SCROLLBACK_LINES,
            buffered_bytes: 0,
            scroll_offset: 0,
            generation: 0,
        }
    }

    /// Initialisiert einen `alloc_zeroed`-Speicherplatz explizit und niche-sicher in-place.
    ///
    /// # Safety
    /// `dst` muss auf gültigen, ausgerichteten Speicher für `TtySessionServer` zeigen.
    pub unsafe fn init_in_place(dst: *mut Self) {
        unsafe {
            LineDiscipline::init_in_place(core::ptr::addr_of_mut!((*dst).ldisc));
            VtParser::init_in_place(core::ptr::addr_of_mut!((*dst).vt));
            core::ptr::addr_of_mut!((*dst).scrollback).write(VecDeque::new());
            core::ptr::addr_of_mut!((*dst).current_line).write(TtyLine::new());
            core::ptr::addr_of_mut!((*dst).max_scrollback_lines)
                .write(DEFAULT_MAX_SCROLLBACK_LINES);
            core::ptr::addr_of_mut!((*dst).buffered_bytes).write(0);
            core::ptr::addr_of_mut!((*dst).scroll_offset).write(0);
            core::ptr::addr_of_mut!((*dst).generation).write(0);
        }
    }

    /// Übernimmt Scrollback, aktuellen Stil und Zustand aus dem frühen statischen Boot-Puffer.
    #[allow(dead_code)]
    pub fn transfer_from(&mut self, src: &mut Self) {
        self.scrollback = core::mem::take(&mut src.scrollback);
        self.current_line = core::mem::take(&mut src.current_line);
        self.buffered_bytes = core::mem::take(&mut src.buffered_bytes);
        self.scroll_offset = core::mem::take(&mut src.scroll_offset);
        self.vt.style = src.vt.style;
        self.vt.session_state = src.vt.session_state;
        self.vt.cursor_shape = src.vt.cursor_shape;
        self.generation = self.generation.wrapping_add(src.generation.max(1));
        src.generation = 0;
    }

    /// Hängt alle Zeilen aus `src` an diesen Server an (behält vorhandenen Scrollback).
    #[allow(dead_code)]
    pub fn append_from(&mut self, src: &mut Self) {
        while let Some(line) = src.scrollback.pop_front() {
            self.buffered_bytes = self.buffered_bytes.saturating_add(line.len());
            self.scrollback.push_back(line);
        }
        if !src.current_line.is_empty() {
            let line = core::mem::take(&mut src.current_line);
            self.buffered_bytes = self.buffered_bytes.saturating_add(line.len());
            self.scrollback.push_back(line);
        }
        while self.scrollback.len() > self.max_scrollback_lines {
            if let Some(removed) = self.scrollback.pop_front() {
                self.buffered_bytes = self.buffered_bytes.saturating_sub(removed.len());
            }
        }
        src.buffered_bytes = 0;
        src.generation = 0;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Schreibt einen UTF-8-/ASCII-/ANSI-String in den `VtParser` und den Scrollback-Puffer.
    /// Nicht bereits eingefärbte Kernel-Tag-Präfixe wie `[MM]`, `[USB]`, `[PCI]`, `[BLK]`,
    /// `[ACPI]`, `[IRQ]` usw. erhalten automatisch ihren eigenen fetten ANSI-256-Farbcode.
    pub fn push_log_str(&mut self, s: &str) {
        if s.contains('[') {
            let colorized = colorize_tag_prefixes(s);
            self.push_log_str_raw(colorized.as_str());
        } else {
            self.push_log_str_raw(s);
        }
    }

    fn push_log_str_raw(&mut self, s: &str) {
        for ch in s.chars() {
            if ch.is_ascii() {
                match self.vt.feed(ch as u8) {
                    VtEvent::Char(b) => {
                        if self.current_line.len() >= MAX_LINE_BYTES {
                            self.commit_current_line();
                        }
                        self.current_line.push_char(b as char, self.vt.style);
                        self.buffered_bytes = self.buffered_bytes.saturating_add(1);
                    }
                    VtEvent::Newline => self.commit_current_line(),
                    VtEvent::CarriageReturn => {
                        self.buffered_bytes =
                            self.buffered_bytes.saturating_sub(self.current_line.len());
                        self.current_line.clear();
                    }
                    VtEvent::EraseLine => {
                        self.buffered_bytes =
                            self.buffered_bytes.saturating_sub(self.current_line.len());
                        self.current_line.clear();
                    }
                    VtEvent::ClearScreen => {
                        self.scrollback.clear();
                        self.current_line.clear();
                        self.buffered_bytes = 0;
                        self.scroll_offset = 0;
                    }
                    VtEvent::CursorHome | VtEvent::SessionState(_) | VtEvent::None => {}
                }
            } else {
                if self.current_line.len() + ch.len_utf8() > MAX_LINE_BYTES {
                    self.commit_current_line();
                }
                self.current_line.push_char(ch, self.vt.style);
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

    /// Anzahl der aktuell gepufferten logischen Zeilen (inkl. nicht-leerer aktueller Zeile).
    #[allow(dead_code)]
    pub fn line_count(&self) -> usize {
        self.scrollback.len() + usize::from(!self.current_line.is_empty())
    }

    /// Gesamtanzahl umbrochener Bildschirmzeilen bei gegebener Spaltenbreite `max_cols`.
    #[allow(dead_code)]
    pub fn total_visual_rows(&self, max_cols: usize) -> usize {
        let mut total = 0usize;
        for line in &self.scrollback {
            total += line.wrapped_row_count(max_cols);
        }
        if !self.current_line.is_empty() {
            total += self.current_line.wrapped_row_count(max_cols);
        }
        total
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

    /// Liefert den aktuellen Scroll-Versatz in logischen Zeilen über dem unteren Ende (`0` = live).
    #[allow(dead_code)]
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Scrollt `lines` logische Zeilen nach oben im Ringpuffer (geklemmt auf die Pufferlänge).
    #[allow(dead_code)]
    pub fn scroll_up(&mut self, lines: usize, visible_rows: usize) {
        let max_off = self.line_count().saturating_sub(visible_rows);
        let next = self.scroll_offset.saturating_add(lines).min(max_off);
        if next != self.scroll_offset {
            self.scroll_offset = next;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Scrollt `lines` logische Zeilen nach unten (Richtung `0` = neuestes Ende).
    #[allow(dead_code)]
    pub fn scroll_down(&mut self, lines: usize) {
        let next = self.scroll_offset.saturating_sub(lines);
        if next != self.scroll_offset {
            self.scroll_offset = next;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Springt direkt auf einen logischen Scrollback-Offset (geklemmt).
    #[allow(dead_code)]
    pub fn scroll_to_offset(&mut self, offset: usize, visible_rows: usize) {
        let max_off = self.line_count().saturating_sub(visible_rows);
        let next = offset.min(max_off);
        if next != self.scroll_offset {
            self.scroll_offset = next;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Synchronisiert den visuellen Scroll-Offset ohne extra `generation`-Bump
    /// (für das 120-Hz-Smooth-Scrolling, das bereits pixelgenau über `last_drawn_scroll_px` triggert).
    #[allow(dead_code)]
    pub fn set_visual_scroll_offset(&mut self, visual_offset: usize) {
        self.scroll_offset = visual_offset;
    }

    /// Liefert die letzte nicht-leere Zeile aus dem Scrollback (für Vim `yy` / `:yank`).
    #[allow(dead_code)]
    pub fn last_non_empty_line(&self) -> Option<String> {
        self.scrollback
            .iter()
            .rev()
            .find(|l| !l.as_str().trim().is_empty())
            .map(|l| String::from(l.as_str().trim_end()))
    }

    /// Sucht `pattern` per Smartcase im Scrollback und liefert den passenden `scroll_offset`.
    #[allow(dead_code)]
    pub fn find_scrollback_match(
        &self,
        pattern: &str,
        from_offset: usize,
        search_older: bool,
    ) -> Option<usize> {
        let total = self.scrollback.len();
        if total == 0 || pattern.is_empty() {
            return None;
        }
        let start_idx = total.saturating_sub(from_offset.saturating_add(1));
        if search_older {
            for idx in (0..start_idx).rev() {
                if vim_cmd::smartcase_contains(self.scrollback[idx].as_str(), pattern) {
                    return Some(total.saturating_sub(idx.saturating_add(1)));
                }
            }
            for idx in (start_idx..total).rev() {
                if vim_cmd::smartcase_contains(self.scrollback[idx].as_str(), pattern) {
                    return Some(total.saturating_sub(idx.saturating_add(1)));
                }
            }
        } else {
            let next_start = (start_idx + 1).min(total);
            for (idx, line) in self.scrollback.iter().enumerate().skip(next_start) {
                if vim_cmd::smartcase_contains(line.as_str(), pattern) {
                    return Some(total.saturating_sub(idx.saturating_add(1)));
                }
            }
            for (idx, line) in self.scrollback.iter().enumerate().take(next_start) {
                if vim_cmd::smartcase_contains(line.as_str(), pattern) {
                    return Some(total.saturating_sub(idx.saturating_add(1)));
                }
            }
        }
        None
    }

    /// Springt sofort zurück ans untere Ende (z. B. beim nächsten Tastendruck im Prompt).
    #[allow(dead_code)]
    pub fn reset_scroll(&mut self) {
        if self.scroll_offset != 0 {
            self.scroll_offset = 0;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Liefert `max_count` sichtbare logische Zeilen als `&TtyLine` unter Berücksichtigung
    /// von [`Self::scroll_offset`].
    #[allow(dead_code)]
    pub fn iter_window_styled_lines(&self, max_count: usize) -> impl Iterator<Item = &TtyLine> {
        let total = self.line_count();
        let end = total.saturating_sub(self.scroll_offset);
        let skip = end.saturating_sub(max_count);
        let cur_iter = (!self.current_line.is_empty())
            .then_some(&self.current_line)
            .into_iter();
        self.scrollback
            .iter()
            .chain(cur_iter)
            .skip(skip)
            .take(max_count)
    }

    /// Sammelt die letzten `max_rows` umbrochenen Bildschirmzeilen `(Zeile, Start-Char)`
    /// für das aktive Scroll-Fenster (volle Zeilenbreite ohne Abschneiden!).
    #[allow(dead_code)]
    pub fn collect_visual_rows(&self, max_rows: usize, max_cols: usize) -> Vec<(&TtyLine, usize)> {
        let mut out = Vec::new();
        if max_rows == 0 || max_cols == 0 {
            return out;
        }
        let total = self.line_count();
        let end = total.saturating_sub(self.scroll_offset);
        let cur_iter = (!self.current_line.is_empty())
            .then_some(&self.current_line)
            .into_iter();
        let mut rev_rows = Vec::new();
        for line in self
            .scrollback
            .iter()
            .chain(cur_iter)
            .take(end)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            let chunks = line.wrapped_row_count(max_cols);
            for chunk_idx in (0..chunks).rev() {
                rev_rows.push((line, chunk_idx * max_cols));
                if rev_rows.len() >= max_rows {
                    rev_rows.reverse();
                    return rev_rows;
                }
            }
        }
        rev_rows.reverse();
        out.append(&mut rev_rows);
        out
    }

    /// Sammelt bis zu `max_rows` umbrochene visuelle Bildschirmzeilen ab einem exakten
    /// **visuellen** Zeilen-Versatz `visual_scroll_offset` (über dem unteren Ende) und liefert
    /// `(sichtbare_zeilen, gesamt_visuelle_zeilen)` für stufenloses Subpixel-Smooth-Scrolling.
    #[allow(dead_code)]
    pub fn collect_visual_rows_window(
        &self,
        visual_scroll_offset: usize,
        max_rows: usize,
        max_cols: usize,
    ) -> (Vec<(&TtyLine, usize)>, usize) {
        if max_rows == 0 || max_cols == 0 {
            return (Vec::new(), 0);
        }
        let cur_iter = (!self.current_line.is_empty())
            .then_some(&self.current_line)
            .into_iter();
        let mut all_rows: Vec<(&TtyLine, usize)> = Vec::new();
        for line in self.scrollback.iter().chain(cur_iter) {
            let chunks = line.wrapped_row_count(max_cols);
            for chunk_idx in 0..chunks {
                all_rows.push((line, chunk_idx * max_cols));
            }
        }
        let total = all_rows.len();
        let end = total.saturating_sub(visual_scroll_offset.min(total));
        let start = end.saturating_sub(max_rows);
        (all_rows[start..end].to_vec(), total)
    }

    /// Liefert `max_count` sichtbare Zeilen (Klartext) unter Berücksichtigung von [`Self::scroll_offset`].
    #[allow(dead_code)]
    pub fn iter_window_lines(&self, max_count: usize) -> impl Iterator<Item = &str> {
        self.iter_window_styled_lines(max_count)
            .map(TtyLine::as_str)
    }

    /// Liefert die letzten `max_count` Zeilen in chronologischer Reihenfolge (Klartext).
    #[allow(dead_code)]
    pub fn iter_recent_lines(&self, max_count: usize) -> impl Iterator<Item = &str> {
        self.iter_window_lines(max_count)
    }

    /// Leert den gesamten Scrollback-Puffer, setzt ANSI-Stil zurück und gibt den Speicher frei.
    #[allow(dead_code)]
    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.current_line.clear();
        self.vt.reset_style();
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

/// Liefert den eindeutigen ANSI-256-Farbcode für ein Kernel-/Subsystem-Tag (`[MM]`, `[USB]`, …).
fn tag_ansi_color(tag: &str) -> u8 {
    match tag {
        "KERNEL" => 214,
        "MM" => 45,
        "BUDDY" => 75,
        "SLUB" => 111,
        "PAGING" => 39,
        "RECLAIM" => 117,
        "STACK" => 147,
        "HEAP" | "HEAP-BENCH" => 81,
        "ACPI" => 177,
        "IRQ" | "IDT" => 213,
        "TIMER" => 220,
        "TTY" => 114,
        "RTC" => 159,
        "NVRAM" => 183,
        "MTRR" => 110,
        "GPU" => 208,
        "PCI" | "PCI -v" => 78,
        "USB" => 48,
        "USB-ERR" => 196,
        "BLK" => 179,
        "BLK-ERR" => 203,
        "FS" => 120,
        "KBD" | "KBD-EV" => 222,
        "SYS" => 207,
        "MEMMAP" => 51,
        "AUDIO" => 141,
        "POWER" => 202,
        "FPS" => 154,
        "LIGHT" => 228,
        "TRAP" => 198,
        "ERR" => 196,
        "HISTORY" => 180,
        "GPT" => 173,
        "REBOOT" => 202,
        other => {
            const PALETTE: [u8; 12] = [44, 74, 114, 141, 173, 179, 208, 213, 220, 81, 120, 183];
            let mut h = 0u32;
            for b in other.bytes() {
                h = h.wrapping_mul(33).wrapping_add(b as u32);
            }
            PALETTE[(h as usize) % PALETTE.len()]
        }
    }
}

/// Färbt `[TAG]`-Präfixe am Zeilenanfang oder nach `" | "` automatisch ein,
/// sofern an dieser Stelle nicht bereits eine ANSI-Escape-Sequenz aktiv ist.
fn colorize_tag_prefixes(input: &str) -> String {
    use core::fmt::Write;
    let mut out = String::with_capacity(input.len() + 24);
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut at_tag_pos = true;
    let mut in_esc = false;
    let mut in_osc = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_osc {
            out.push(b as char);
            if b == 0x07 {
                in_osc = false;
            }
            i += 1;
            continue;
        }
        if in_esc {
            out.push(b as char);
            if b == b']' {
                in_osc = true;
                in_esc = false;
            } else if b != b'[' && (0x40..=0x7E).contains(&b) {
                in_esc = false;
            }
            i += 1;
            continue;
        }
        if b == 0x1B {
            in_esc = true;
            at_tag_pos = false;
            out.push('\x1b');
            i += 1;
            continue;
        }
        if at_tag_pos && b == b'[' {
            let mut end = i + 1;
            while end < bytes.len()
                && end - (i + 1) <= 14
                && (bytes[end].is_ascii_uppercase()
                    || bytes[end].is_ascii_digit()
                    || matches!(bytes[end], b'-' | b' '))
            {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b']' && end > i + 1 {
                let tag = &input[i + 1..end];
                let trimmed = tag.trim();
                let is_tag = !trimmed.is_empty()
                    && trimmed.bytes().any(|c| c.is_ascii_uppercase())
                    && !matches!(trimmed, "KBD" if i > 0 && &input[i.saturating_sub(1)..i] == " ");
                if is_tag && !trimmed.starts_with('-') {
                    let color = tag_ansi_color(trimmed);
                    let _ = write!(out, "\x1b[1;38;5;{}m[{}]\x1b[0m", color, tag);
                    i = end + 1;
                    at_tag_pos = false;
                    continue;
                }
            }
        }

        if b == b'\n' {
            out.push('\n');
            at_tag_pos = true;
            i += 1;
            continue;
        }
        if i + 3 <= bytes.len() && &bytes[i..i + 3] == b" | " {
            out.push_str(" | ");
            at_tag_pos = true;
            i += 3;
            continue;
        }

        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
            if ch != ' ' {
                at_tag_pos = false;
            }
        } else {
            break;
        }
    }
    out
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
            srv.iter_window_lines(3).collect::<Vec<_>>(),
            ["l7", "l8", "l9"]
        );
        srv.scroll_up(3, 3);
        assert_eq!(srv.scroll_offset(), 3);
        assert_eq!(
            srv.iter_window_lines(3).collect::<Vec<_>>(),
            ["l4", "l5", "l6"]
        );
        srv.scroll_up(999, 3);
        assert_eq!(srv.scroll_offset(), 7);
        assert_eq!(
            srv.iter_window_lines(3).collect::<Vec<_>>(),
            ["l0", "l1", "l2"]
        );
        srv.scroll_down(2);
        assert_eq!(srv.scroll_offset(), 5);
        srv.reset_scroll();
        assert_eq!(srv.scroll_offset(), 0);

        // Visuelles Scroll-Fenster (`collect_visual_rows_window`) mit Zeilenumbruch prüfen.
        let mut wsrv = TtySessionServer::new();
        wsrv.push_log_str("L0\nL1\nABCDEFGHIJ\nL3\nL4\n");
        // Bei max_cols = 5 bricht "ABCDEFGHIJ" in 2 visuelle Zeilen ("ABCDE", "FGHIJ") um -> 6 Zeilen total.
        let (win0, tot) = wsrv.collect_visual_rows_window(0, 3, 5);
        assert_eq!(tot, 6);
        assert_eq!(win0.len(), 3);
        assert_eq!((win0[0].0.as_str(), win0[0].1), ("ABCDEFGHIJ", 5));
        assert_eq!((win0[1].0.as_str(), win0[1].1), ("L3", 0));
        assert_eq!((win0[2].0.as_str(), win0[2].1), ("L4", 0));

        // 1 visuelle Zeile hochscrollen + 1 Leading-Row für Subpixel-Interpolation (`max_rows = 4`).
        let (win1, _) = wsrv.collect_visual_rows_window(1, 4, 5);
        assert_eq!(win1.len(), 4);
        assert_eq!((win1[0].0.as_str(), win1[0].1), ("L1", 0));
        assert_eq!((win1[1].0.as_str(), win1[1].1), ("ABCDEFGHIJ", 0));
        assert_eq!((win1[2].0.as_str(), win1[2].1), ("ABCDEFGHIJ", 5));
        assert_eq!((win1[3].0.as_str(), win1[3].1), ("L3", 0));
    }

    #[test]
    fn ansi_styles_clear_screen_and_wrapping() {
        let mut srv = TtySessionServer::new();
        srv.push_log_str("\x1b[1;32mOK\x1b[0m plain\n");
        let line = srv.iter_window_styled_lines(1).next().unwrap();
        assert_eq!(line.as_str(), "OK plain");
        assert_eq!(line.style_at_char(0).fg, ansi_16_rgb(2));
        assert!(line.style_at_char(0).bold);
        assert_eq!(line.style_at_char(2), TtyStyle::default_style());

        // ESC[2J leert den Puffer wie clear.
        srv.push_log_str("\x1b[2J\x1b[Hfresh\n");
        assert_eq!(srv.line_count(), 1);
        assert_eq!(srv.iter_recent_lines(1).next(), Some("fresh"));

        // Weicher Umbruch an max_cols=4.
        srv.clear_scrollback();
        srv.push_log_str("abcdef\n");
        let rows = srv.collect_visual_rows(5, 4);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1, 0);
        assert_eq!(rows[1].1, 4);
    }

    #[test]
    fn box_pair_aligns_visible_widths_with_ansi() {
        let mut out = String::new();
        let left = alloc::vec![alloc::format!("\x1b[1;34mKEY\x1b[0m val")];
        let right = alloc::vec![alloc::format!("\x1b[32mOK\x1b[0m")];
        format_box_pair(&mut out, 20, 2, "LEFT", &left, "RIGHT", &right);
        let mut srv = TtySessionServer::new();
        srv.push_log_str(&out);
        let lines: Vec<&str> = srv.iter_window_lines(10).collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("╭─ LEFT "));
        assert!(lines[0].ends_with('╮'));
        assert!(lines[1].starts_with("│ KEY val"));
        assert!(lines[1].ends_with('│'));
        assert!(lines[2].starts_with("╰──────────────────╯"));
        assert!(lines[2].ends_with('╯'));
        for l in lines {
            assert_eq!(l.chars().count(), 20 + 2 + 20);
        }
    }

    #[test]
    fn colorizes_distinct_kernel_tag_prefixes() {
        let mut srv = TtySessionServer::new();
        srv.push_log_str("[MM] ok\n[TTY] com1 | [RTC] 12:00 | [NVRAM] n/a\n[USB] active\n");
        let lines: Vec<&TtyLine> = srv.iter_window_styled_lines(3).collect();
        assert_eq!(lines[0].as_str(), "[MM] ok");
        assert_eq!(lines[0].style_at_char(0).fg, ansi_256_rgb(45));
        assert!(lines[0].style_at_char(0).bold);
        assert_eq!(lines[1].style_at_char(0).fg, ansi_256_rgb(114)); // [TTY]
        let rtc_pos = lines[1].as_str().find("[RTC]").unwrap();
        assert_eq!(lines[1].style_at_char(rtc_pos).fg, ansi_256_rgb(159));
        let nv_pos = lines[1].as_str().find("[NVRAM]").unwrap();
        assert_eq!(lines[1].style_at_char(nv_pos).fg, ansi_256_rgb(183));
        assert_eq!(lines[2].style_at_char(0).fg, ansi_256_rgb(48)); // [USB]
        assert_ne!(lines[0].style_at_char(0).fg, lines[2].style_at_char(0).fg);
    }
}
