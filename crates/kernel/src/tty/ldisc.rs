//! Zeilendisziplin (`LineDiscipline`) für das Rex-inspirierte TTY-Backend.
//!
//! Der Interrupt-/RX-Byte-Ring (`rx_ring: [u8; 256]`) bleibt statisch und
//! heap-frei. Eingabezeile (`line_buf` bis `1024 B`) und Command-History
//! (`64` Einträge) liegen nach `mm::init()` auf dem Kernel-Heap.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use crate::input::DecodedKey;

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

/// Zustand des kleinen Escape-/CSI-Parsers für `COM1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscState {
    Ground,
    Esc,
    Csi,
}

/// Ereignis nach Verarbeitung eines Eingabebytes oder einer [`DecodedKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LdiscEvent {
    None,
    /// Echo-Byte soll an die angeschlossenen Clients gesendet werden.
    EchoByte(u8),
    /// Ein Zeichen wurde gelöscht (`BS SP BS`).
    EchoBackspace,
    /// Zeile oder Cursor wurden verändert (Live-Konsole neu zeichnen).
    LineMutated,
    /// Komplette Zeile wurde per Enter abgeschlossen (`len` Bytes in `last_ready_line`).
    LineReady(usize),
    /// `Ctrl+C` (Interrupt).
    Interrupt,
    /// `Ctrl+L` (Clear Screen).
    ClearScreen,
    /// `ESC :` über `COM1` – wechselt direkt in den Vim-Befehlsmodus.
    EnterVimCommand,
}

/// Zustand der interaktiven `Ctrl+R`-Rückwärtssuche durch die History (`[UX-06]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevSearchState {
    pub query: String,
    pub match_idx: Option<usize>,
    pub saved_line: String,
}

/// Zeilendisziplin mit statischem `rx_ring`, UTF-8-Cursor-Editing und Heap-History.
pub struct LineDiscipline {
    pub mode: LdiscMode,
    pub echo: bool,
    rx_ring: [u8; 256],
    rx_head: usize,
    rx_tail: usize,
    line_buf: Vec<u8>,
    cursor_byte: usize,
    revision: u64,
    utf8_buf: [u8; 4],
    utf8_len: u8,
    utf8_expected: u8,
    esc_state: EscState,
    csi_param: u16,
    last_ready_line: String,
    history: VecDeque<String>,
    history_cursor: Option<usize>,
    rev_search: Option<RevSearchState>,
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
            cursor_byte: 0,
            revision: 0,
            utf8_buf: [0; 4],
            utf8_len: 0,
            utf8_expected: 0,
            esc_state: EscState::Ground,
            csi_param: 0,
            last_ready_line: String::new(),
            history: VecDeque::new(),
            history_cursor: None,
            rev_search: None,
        }
    }

    /// Initialisiert einen `alloc_zeroed`-Speicherplatz explizit und niche-sicher in-place.
    ///
    /// # Safety
    /// `dst` muss auf gültigen, ausgerichteten Speicher für `LineDiscipline` zeigen.
    pub unsafe fn init_in_place(dst: *mut Self) {
        unsafe {
            core::ptr::addr_of_mut!((*dst).mode).write(LdiscMode::Canonical);
            core::ptr::addr_of_mut!((*dst).echo).write(true);
            core::ptr::addr_of_mut!((*dst).rx_head).write(0);
            core::ptr::addr_of_mut!((*dst).rx_tail).write(0);
            core::ptr::addr_of_mut!((*dst).line_buf).write(Vec::new());
            core::ptr::addr_of_mut!((*dst).cursor_byte).write(0);
            core::ptr::addr_of_mut!((*dst).revision).write(0);
            core::ptr::addr_of_mut!((*dst).utf8_buf).write([0; 4]);
            core::ptr::addr_of_mut!((*dst).utf8_len).write(0);
            core::ptr::addr_of_mut!((*dst).utf8_expected).write(0);
            core::ptr::addr_of_mut!((*dst).esc_state).write(EscState::Ground);
            core::ptr::addr_of_mut!((*dst).csi_param).write(0);
            core::ptr::addr_of_mut!((*dst).last_ready_line).write(String::new());
            core::ptr::addr_of_mut!((*dst).history).write(VecDeque::new());
            core::ptr::addr_of_mut!((*dst).history_cursor).write(None);
            core::ptr::addr_of_mut!((*dst).rev_search).write(None);
        }
    }

    /// Entnimmt ein rohes Byte direkt aus dem `rx_ring` (z. B. für Vim-`:`-Eingaben).
    pub fn pop_rx_byte(&mut self) -> Option<u8> {
        if self.rx_tail == self.rx_head {
            return None;
        }
        let b = self.rx_ring[self.rx_tail];
        self.rx_tail = (self.rx_tail + 1) & 0xFF;
        Some(b)
    }

    /// Monoton steigender Revisionszähler (ändert sich bei jeder sichtbaren Text-/Cursor-Änderung).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Aktueller Inhalt der Eingabezeile als gültiger UTF-8-Slice.
    pub fn current_line_str(&self) -> &str {
        core::str::from_utf8(&self.line_buf).unwrap_or("")
    }

    /// Aktuelle Cursor-Position in Bytes (stets auf gültiger UTF-8-Grenze).
    pub fn cursor_byte(&self) -> usize {
        self.cursor_byte
    }

    /// Aktuelle Cursor-Position in Unicode-Codepoints (`chars`).
    pub fn cursor_char_index(&self) -> usize {
        let clamped = self.cursor_byte.min(self.line_buf.len());
        self.current_line_str()
            .get(..clamped)
            .map_or(0, |s| s.chars().count())
    }

    /// Liefert das Zeichen direkt unter dem Cursor (`None` am Zeilenende).
    pub fn char_at_cursor(&self) -> Option<char> {
        let clamped = self.cursor_byte.min(self.line_buf.len());
        self.current_line_str().get(clamped..)?.chars().next()
    }

    /// Ersetzt die Eingabezeile durch einen gültigen UTF-8-Präfix von `s` (max. `MAX_LINE_BYTES`)
    /// und setzt den Cursor ans Zeilenende.
    pub fn set_line_str(&mut self, s: &str) {
        let mut cut = s.len().min(MAX_LINE_BYTES);
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        let target = &s.as_bytes()[..cut];
        let changed = self.line_buf.as_slice() != target || self.cursor_byte != target.len();
        self.line_buf.clear();
        self.line_buf.extend_from_slice(target);
        self.cursor_byte = self.line_buf.len();
        if changed {
            self.bump_revision();
        }
    }

    #[inline]
    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    #[inline]
    fn reset_utf8(&mut self) {
        self.utf8_len = 0;
        self.utf8_expected = 0;
    }

    fn prev_char_boundary(&self, idx: usize) -> usize {
        let s = self.current_line_str();
        let mut pos = idx.min(s.len());
        if pos == 0 {
            return 0;
        }
        pos -= 1;
        while pos > 0 && !s.is_char_boundary(pos) {
            pos -= 1;
        }
        pos
    }

    fn next_char_boundary(&self, idx: usize) -> usize {
        let s = self.current_line_str();
        let mut pos = idx.min(s.len());
        if pos >= s.len() {
            return s.len();
        }
        pos += 1;
        while pos < s.len() && !s.is_char_boundary(pos) {
            pos += 1;
        }
        pos
    }

    fn insert_char(&mut self, ch: char) -> bool {
        let mut enc = [0u8; 4];
        let bytes = ch.encode_utf8(&mut enc).as_bytes();
        if self.line_buf.len() + bytes.len() > MAX_LINE_BYTES {
            return false;
        }
        let cur = self.cursor_byte.min(self.line_buf.len());
        let old_len = self.line_buf.len();
        self.line_buf.resize(old_len + bytes.len(), 0);
        self.line_buf.copy_within(cur..old_len, cur + bytes.len());
        self.line_buf[cur..cur + bytes.len()].copy_from_slice(bytes);
        self.cursor_byte = cur + bytes.len();
        self.history_cursor = None;
        self.bump_revision();
        true
    }

    fn delete_prev_char(&mut self) -> bool {
        if self.cursor_byte == 0 || self.line_buf.is_empty() {
            return false;
        }
        let end = self.cursor_byte.min(self.line_buf.len());
        let start = self.prev_char_boundary(end);
        self.line_buf.drain(start..end);
        self.cursor_byte = start;
        self.history_cursor = None;
        self.bump_revision();
        true
    }

    fn delete_next_char(&mut self) -> bool {
        if self.cursor_byte >= self.line_buf.len() {
            return false;
        }
        let start = self.cursor_byte;
        let end = self.next_char_boundary(start);
        self.line_buf.drain(start..end);
        self.history_cursor = None;
        self.bump_revision();
        true
    }

    fn kill_to_start(&mut self) -> bool {
        if self.cursor_byte == 0 {
            return false;
        }
        let end = self.cursor_byte.min(self.line_buf.len());
        self.line_buf.drain(..end);
        self.cursor_byte = 0;
        self.history_cursor = None;
        self.bump_revision();
        true
    }

    /// Klassifiziert Wortzeichen für `Option + ←/→` und `Ctrl+W`
    /// (`/` `-` `.` und Leerzeichen trennen Pfadsegmente sauber; UTF-8-Umlaute sind Wortzeichen).
    #[inline]
    fn is_word_char(ch: char) -> bool {
        ch.is_ascii_alphanumeric() || ch == '_' || !ch.is_ascii()
    }

    /// Berechnet die Byte-Position am Anfang des vorherigen Wortsegments.
    fn word_left_boundary(&self, from_byte: usize) -> usize {
        let s = self.current_line_str();
        let mut start = from_byte.min(s.len());
        while start > 0 {
            let prev = self.prev_char_boundary(start);
            let ch = s[prev..start].chars().next();
            if matches!(ch, Some(c) if !Self::is_word_char(c)) {
                start = prev;
            } else {
                break;
            }
        }
        while start > 0 {
            let prev = self.prev_char_boundary(start);
            let ch = s[prev..start].chars().next();
            if matches!(ch, Some(c) if Self::is_word_char(c)) {
                start = prev;
            } else {
                break;
            }
        }
        start
    }

    /// Berechnet die Byte-Position am Ende/Beginn des nächsten Wortsegments.
    fn word_right_boundary(&self, from_byte: usize) -> usize {
        let s = self.current_line_str();
        let len = s.len();
        let mut pos = from_byte.min(len);
        while pos < len {
            let next = self.next_char_boundary(pos);
            let ch = s[pos..next].chars().next();
            if matches!(ch, Some(c) if !Self::is_word_char(c)) {
                pos = next;
            } else {
                break;
            }
        }
        while pos < len {
            let next = self.next_char_boundary(pos);
            let ch = s[pos..next].chars().next();
            if matches!(ch, Some(c) if Self::is_word_char(c)) {
                pos = next;
            } else {
                break;
            }
        }
        pos
    }

    /// Ersetzt das Token `[start_byte..end_byte]` (z. B. durch `Tab`-Completion).
    pub fn replace_range(&mut self, start_byte: usize, end_byte: usize, replacement: &str) {
        let s_byte = start_byte.min(self.line_buf.len());
        let e_byte = end_byte.max(s_byte).min(self.line_buf.len());
        let rep_bytes = replacement.as_bytes();
        let new_len = self.line_buf.len() - (e_byte - s_byte) + rep_bytes.len();
        if new_len > MAX_LINE_BYTES {
            return;
        }
        self.line_buf
            .splice(s_byte..e_byte, rep_bytes.iter().copied());
        self.cursor_byte = s_byte + rep_bytes.len();
        self.history_cursor = None;
        self.bump_revision();
    }

    fn kill_prev_word(&mut self) -> bool {
        if self.cursor_byte == 0 {
            return false;
        }
        let end = self.cursor_byte.min(self.line_buf.len());
        let start = self.word_left_boundary(end);
        if start == end {
            return false;
        }
        self.line_buf.drain(start..end);
        self.cursor_byte = start;
        self.history_cursor = None;
        self.bump_revision();
        true
    }

    fn commit_line(&mut self) -> LdiscEvent {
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
        self.cursor_byte = 0;
        self.history_cursor = None;
        self.bump_revision();
        LdiscEvent::LineReady(len)
    }

    /// Fügt `text` an der aktuellen Cursor-Position ein (z. B. `p` / `Ctrl+Y` Cross-Session-Yank).
    pub fn paste_str(&mut self, text: &str) {
        let mut inserted = false;
        for ch in text.chars() {
            if ch == '\r' || ch == '\n' {
                continue;
            }
            if !self.insert_char(ch) {
                break;
            }
            inserted = true;
        }
        if inserted {
            self.bump_revision();
        }
    }

    /// Liefert `(query, matched_cmd)`, solange `Ctrl+R` aktiv ist.
    pub fn rev_search_prompt(&self) -> Option<(&str, &str)> {
        let rs = self.rev_search.as_ref()?;
        let matched = rs
            .match_idx
            .and_then(|i| self.history.get(i))
            .map_or("", String::as_str);
        Some((rs.query.as_str(), matched))
    }

    fn find_history_match_back(&self, query: &str, before_idx: usize) -> Option<usize> {
        if self.history.is_empty() || before_idx == 0 {
            return None;
        }
        let end = before_idx.min(self.history.len());
        let q_low: String = query.chars().flat_map(char::to_lowercase).collect();
        for idx in (0..end).rev() {
            if q_low.is_empty() {
                return Some(idx);
            }
            let h_low: String = self.history[idx]
                .chars()
                .flat_map(char::to_lowercase)
                .collect();
            if h_low.contains(q_low.as_str()) {
                return Some(idx);
            }
        }
        None
    }

    fn update_rev_search_line(&mut self) {
        let matched = self
            .rev_search
            .as_ref()
            .and_then(|rs| rs.match_idx)
            .and_then(|i| self.history.get(i))
            .cloned();
        if let Some(m) = matched {
            self.set_line_str(&m);
        } else {
            self.bump_revision();
        }
    }

    /// Verarbeitet ein bereits dekodiertes Tastaturereignis (USB-HID oder CSI).
    pub fn apply_decoded_key(&mut self, key: DecodedKey) -> LdiscEvent {
        // Interaktive `Ctrl+R`-Rückwärtssuche durch die History (`[UX-06]`).
        if self.rev_search.is_some() {
            match key {
                DecodedKey::Control(0x12) => {
                    let (q, start_before) = {
                        let rs = self.rev_search.as_ref().unwrap();
                        let cur = rs.match_idx.unwrap_or(self.history.len());
                        (rs.query.clone(), cur)
                    };
                    let next = self.find_history_match_back(&q, start_before);
                    if let Some(rs) = self.rev_search.as_mut() {
                        if next.is_some() {
                            rs.match_idx = next;
                        }
                    }
                    self.update_rev_search_line();
                    return LdiscEvent::LineMutated;
                }
                DecodedKey::Escape | DecodedKey::Control(0x07) | DecodedKey::Control(0x03) => {
                    if let Some(rs) = self.rev_search.take() {
                        self.set_line_str(&rs.saved_line);
                    }
                    return LdiscEvent::LineMutated;
                }
                DecodedKey::ArrowRight | DecodedKey::Tab => {
                    self.rev_search = None;
                    self.bump_revision();
                    return LdiscEvent::LineMutated;
                }
                DecodedKey::Enter => {
                    self.rev_search = None;
                    return self.commit_line();
                }
                DecodedKey::Backspace => {
                    let q = {
                        let rs = self.rev_search.as_mut().unwrap();
                        rs.query.pop();
                        rs.query.clone()
                    };
                    let m = self.find_history_match_back(&q, self.history.len());
                    if let Some(rs) = self.rev_search.as_mut() {
                        rs.match_idx = m;
                    }
                    self.update_rev_search_line();
                    return LdiscEvent::LineMutated;
                }
                DecodedKey::Unicode(ch) => {
                    let q = {
                        let rs = self.rev_search.as_mut().unwrap();
                        if rs.query.len() + ch.len_utf8() <= 64 {
                            rs.query.push(ch);
                        }
                        rs.query.clone()
                    };
                    let m = self.find_history_match_back(&q, self.history.len());
                    if let Some(rs) = self.rev_search.as_mut() {
                        rs.match_idx = m;
                    }
                    self.update_rev_search_line();
                    return LdiscEvent::LineMutated;
                }
                _ => return LdiscEvent::None,
            }
        }
        if key == DecodedKey::Control(0x12) {
            let saved = String::from(self.current_line_str());
            let initial = self.find_history_match_back("", self.history.len());
            self.rev_search = Some(RevSearchState {
                query: String::new(),
                match_idx: initial,
                saved_line: saved,
            });
            self.update_rev_search_line();
            return LdiscEvent::LineMutated;
        }

        match key {
            DecodedKey::Unicode(ch) => {
                if self.insert_char(ch) {
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::Backspace => {
                if self.delete_prev_char() {
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::Delete => {
                if self.delete_next_char() {
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::ArrowLeft => {
                let prev = self.prev_char_boundary(self.cursor_byte);
                if prev != self.cursor_byte {
                    self.cursor_byte = prev;
                    self.bump_revision();
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::ArrowRight => {
                let next = self.next_char_boundary(self.cursor_byte);
                if next != self.cursor_byte {
                    self.cursor_byte = next;
                    self.bump_revision();
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::WordLeft => {
                let prev = self.word_left_boundary(self.cursor_byte);
                if prev != self.cursor_byte {
                    self.cursor_byte = prev;
                    self.bump_revision();
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::WordRight => {
                let next = self.word_right_boundary(self.cursor_byte);
                if next != self.cursor_byte {
                    self.cursor_byte = next;
                    self.bump_revision();
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::Home | DecodedKey::Control(0x01) => {
                if self.cursor_byte != 0 {
                    self.cursor_byte = 0;
                    self.bump_revision();
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::End | DecodedKey::Control(0x05) => {
                let end = self.line_buf.len();
                if self.cursor_byte != end {
                    self.cursor_byte = end;
                    self.bump_revision();
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::ArrowUp => {
                if let Some(prev) = self.history_prev() {
                    let s = String::from(prev);
                    let rev_before = self.revision;
                    self.set_line_str(&s);
                    if self.revision != rev_before {
                        LdiscEvent::LineMutated
                    } else {
                        LdiscEvent::None
                    }
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::ArrowDown => {
                let rev_before = self.revision;
                if let Some(next) = self.history_next() {
                    let s = String::from(next);
                    self.set_line_str(&s);
                } else if self.history_cursor.is_none() && !self.line_buf.is_empty() {
                    self.line_buf.clear();
                    self.cursor_byte = 0;
                    self.bump_revision();
                }
                if self.revision != rev_before {
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::Control(0x03) => {
                let changed = !self.line_buf.is_empty() || self.cursor_byte != 0;
                self.line_buf.clear();
                self.cursor_byte = 0;
                self.history_cursor = None;
                if changed {
                    self.bump_revision();
                }
                LdiscEvent::Interrupt
            }
            DecodedKey::Control(0x0C) => LdiscEvent::ClearScreen,
            DecodedKey::Control(0x15) => {
                if self.kill_to_start() {
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::Control(0x17) => {
                if self.kill_prev_word() {
                    LdiscEvent::LineMutated
                } else {
                    LdiscEvent::None
                }
            }
            DecodedKey::Enter => self.commit_line(),
            DecodedKey::None
            | DecodedKey::Control(_)
            | DecodedKey::Tab
            | DecodedKey::Escape
            | DecodedKey::PageUp
            | DecodedKey::PageDown
            | DecodedKey::ScrollLineUp
            | DecodedKey::ScrollLineDown
            | DecodedKey::Function(_) => LdiscEvent::None,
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

    /// Verarbeitet das nächste Byte aus dem `rx_ring` (inkl. 4-Byte-UTF-8 und CSI-Sequenzen).
    pub fn process_next(&mut self) -> LdiscEvent {
        if self.rx_tail == self.rx_head {
            return LdiscEvent::None;
        }
        let b = self.rx_ring[self.rx_tail];
        self.rx_tail = (self.rx_tail + 1) & 0xFF;

        if self.mode == LdiscMode::Raw {
            return LdiscEvent::EchoByte(b);
        }

        // 1. Escape- / CSI-Parser (`ESC [ A/B/C/D/H/F`, `ESC [ 3 ~`, `ESC :` für Vim-Befehle).
        match self.esc_state {
            EscState::Esc => {
                if b == b'[' {
                    self.esc_state = EscState::Csi;
                    self.csi_param = 0;
                } else if b == b':' {
                    self.esc_state = EscState::Ground;
                    return LdiscEvent::EnterVimCommand;
                } else {
                    self.esc_state = EscState::Ground;
                }
                return LdiscEvent::None;
            }
            EscState::Csi => {
                return match b {
                    b'0'..=b'9' => {
                        self.csi_param = self
                            .csi_param
                            .saturating_mul(10)
                            .saturating_add((b - b'0') as u16);
                        LdiscEvent::None
                    }
                    b';' | b'?' => LdiscEvent::None,
                    b'A' => {
                        self.esc_state = EscState::Ground;
                        self.apply_decoded_key(DecodedKey::ArrowUp)
                    }
                    b'B' => {
                        self.esc_state = EscState::Ground;
                        self.apply_decoded_key(DecodedKey::ArrowDown)
                    }
                    b'C' => {
                        self.esc_state = EscState::Ground;
                        self.apply_decoded_key(DecodedKey::ArrowRight)
                    }
                    b'D' => {
                        self.esc_state = EscState::Ground;
                        self.apply_decoded_key(DecodedKey::ArrowLeft)
                    }
                    b'H' => {
                        self.esc_state = EscState::Ground;
                        self.apply_decoded_key(DecodedKey::Home)
                    }
                    b'F' => {
                        self.esc_state = EscState::Ground;
                        self.apply_decoded_key(DecodedKey::End)
                    }
                    b'~' => {
                        let param = self.csi_param;
                        self.esc_state = EscState::Ground;
                        if param == 3 {
                            self.apply_decoded_key(DecodedKey::Delete)
                        } else {
                            LdiscEvent::None
                        }
                    }
                    _ => {
                        self.esc_state = EscState::Ground;
                        LdiscEvent::None
                    }
                };
            }
            EscState::Ground => {}
        }

        // 2. Laufende 4-Byte-UTF-8-Sequenz vervollständigen.
        if self.utf8_expected > 0 {
            if (b & 0xC0) == 0x80 {
                let idx = self.utf8_len as usize;
                self.utf8_buf[idx] = b;
                self.utf8_len += 1;
                if self.utf8_len == self.utf8_expected {
                    let len = self.utf8_len as usize;
                    let mut tmp = [0u8; 4];
                    tmp[..len].copy_from_slice(&self.utf8_buf[..len]);
                    self.reset_utf8();
                    if let Ok(s) = core::str::from_utf8(&tmp[..len]) {
                        if let Some(ch) = s.chars().next() {
                            if self.insert_char(ch) {
                                return LdiscEvent::LineMutated;
                            }
                        }
                    }
                }
                return LdiscEvent::None;
            }
            // Ungültiges Folgebyte -> Assembler zurücksetzen und Byte normal weiterverarbeiten.
            self.reset_utf8();
        }

        // 3. Neue Mehrbyte-UTF-8-Sequenz erkennen.
        let expected = match b {
            0xC2..=0xDF => 2u8,
            0xE0..=0xEF => 3u8,
            0xF0..=0xF4 => 4u8,
            _ => 0u8,
        };
        if expected > 0 {
            self.utf8_buf[0] = b;
            self.utf8_len = 1;
            self.utf8_expected = expected;
            return LdiscEvent::None;
        }

        // 4. ASCII- und Steuerzeichen.
        match b {
            0x1B => {
                self.esc_state = EscState::Esc;
                LdiscEvent::None
            }
            0x01 | 0x03 | 0x05 | 0x0C | 0x15 | 0x17 => {
                self.apply_decoded_key(DecodedKey::Control(b))
            }
            0x08 | 0x7F => {
                if self.delete_prev_char() {
                    LdiscEvent::EchoBackspace
                } else {
                    LdiscEvent::None
                }
            }
            b'\r' | b'\n' => self.commit_line(),
            0x20..=0x7E => {
                if self.insert_char(b as char) && self.echo {
                    return LdiscEvent::EchoByte(b);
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

    #[test]
    fn utf8_editing_cursor_and_controls() {
        let mut ld = LineDiscipline::new();
        for ch in ['ä', 'ö', 'ü', 'ß', '€'] {
            assert_eq!(
                ld.apply_decoded_key(DecodedKey::Unicode(ch)),
                LdiscEvent::LineMutated
            );
        }
        assert_eq!(ld.current_line_str(), "äöüß€");
        assert_eq!(ld.cursor_char_index(), 5);
        assert_eq!(ld.cursor_byte(), "äöüß€".len());

        // Zwei Zeichen nach links -> zwischen 'ü' und 'ß'
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::ArrowLeft),
            LdiscEvent::LineMutated
        );
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::ArrowLeft),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.cursor_char_index(), 3);
        assert_eq!(ld.cursor_byte(), "äöü".len());

        // Backspace löscht 'ü', Delete löscht 'ß'
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Backspace),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "äöß€");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Delete),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "äö€");

        // Home / End + Ctrl+A / Ctrl+E
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Home),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.cursor_byte(), 0);
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::End),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.cursor_byte(), "äö€".len());
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Control(0x01)),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.cursor_byte(), 0);
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Control(0x05)),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.cursor_byte(), "äö€".len());

        // Ctrl+W löscht letztes Wort, Ctrl+U löscht bis Zeilenanfang
        ld.set_line_str("echo äöü welt");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Control(0x17)),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "echo äöü ");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Control(0x15)),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "");
        assert_eq!(ld.cursor_byte(), 0);

        // History-Navigation über ArrowUp / ArrowDown
        ld.set_line_str("eins");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Enter),
            LdiscEvent::LineReady(4)
        );
        ld.set_line_str("zwei");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Enter),
            LdiscEvent::LineReady(4)
        );
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::ArrowUp),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "zwei");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::ArrowUp),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "eins");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::ArrowDown),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "zwei");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::ArrowDown),
            LdiscEvent::LineMutated
        );
        assert_eq!(ld.current_line_str(), "");
    }

    #[test]
    fn com1_utf8_and_csi_sequences() {
        let mut ld = LineDiscipline::new();
        // UTF-8 für "aä€b" über COM1
        for &b in "aä€b".as_bytes() {
            assert!(ld.push_rx_byte(b));
        }
        let mut events = Vec::new();
        loop {
            let ev = ld.process_next();
            if ev == LdiscEvent::None && ld.rx_tail == ld.rx_head {
                break;
            }
            events.push(ev);
        }
        assert_eq!(ld.current_line_str(), "aä€b");
        assert_eq!(ld.cursor_char_index(), 4);
        assert!(events.contains(&LdiscEvent::LineMutated));

        // CSI ArrowLeft (\x1b[D), Home (\x1b[H), End (\x1b[F), Delete (\x1b[3~)
        for &b in b"\x1b[D\x1b[D\x1b[3~\x1b[H\x1b[F" {
            assert!(ld.push_rx_byte(b));
        }
        while ld.rx_tail != ld.rx_head {
            let _ = ld.process_next();
        }
        assert_eq!(ld.current_line_str(), "aäb");
        assert_eq!(ld.cursor_byte(), "aäb".len());
    }

    #[test]
    fn option_arrow_jumps_utf8_words_and_path_segments() {
        let mut ld = LineDiscipline::new();
        let line = "cat /boot/efi/gruß-äöü€.txt";
        ld.set_line_str(line);
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::WordLeft),
            LdiscEvent::LineMutated
        );
        assert_eq!(
            &ld.current_line_str()[..ld.cursor_byte()],
            "cat /boot/efi/gruß-äöü€."
        );
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::WordLeft),
            LdiscEvent::LineMutated
        );
        assert_eq!(
            &ld.current_line_str()[..ld.cursor_byte()],
            "cat /boot/efi/gruß-"
        );
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::WordLeft),
            LdiscEvent::LineMutated
        );
        assert_eq!(&ld.current_line_str()[..ld.cursor_byte()], "cat /boot/efi/");
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::WordRight),
            LdiscEvent::LineMutated
        );
        assert_eq!(
            &ld.current_line_str()[..ld.cursor_byte()],
            "cat /boot/efi/gruß"
        );
        ld.replace_range(ld.cursor_byte(), line.len(), "ß.txt");
        assert_eq!(ld.current_line_str(), "cat /boot/efi/grußß.txt");
    }

    #[test]
    fn esc_colon_enters_vim_command_without_breaking_csi_arrows() {
        let mut ld = LineDiscipline::new();
        for &b in b"sys\r" {
            assert!(ld.push_rx_byte(b));
        }
        while ld.process_next() != LdiscEvent::LineReady(3) {}

        // `\x1b:` öffnet den Vim-Befehlsmodus und lässt Restbytes im rx_ring für vim_cmd.
        for &b in b"\x1b:south\r" {
            assert!(ld.push_rx_byte(b));
        }
        assert_eq!(ld.process_next(), LdiscEvent::None); // 0x1B
        assert_eq!(ld.process_next(), LdiscEvent::EnterVimCommand); // ':'
        let mut rest = Vec::new();
        while let Some(b) = ld.pop_rx_byte() {
            rest.push(b);
        }
        assert_eq!(rest.as_slice(), b"south\r");

        // `\x1b[A` ruft weiterhin normal den History-Eintrag ab.
        for &b in b"\x1b[A" {
            assert!(ld.push_rx_byte(b));
        }
        assert_eq!(ld.process_next(), LdiscEvent::None); // 0x1B
        assert_eq!(ld.process_next(), LdiscEvent::None); // '['
        assert_eq!(ld.process_next(), LdiscEvent::LineMutated); // 'A'
        assert_eq!(ld.current_line_str(), "sys");
    }

    #[test]
    fn ctrl_r_reverse_isearch_cycles_matches_and_cancels_cleanly() {
        let mut ld = LineDiscipline::new();
        for cmd in ["lsblk", "lspci -v", "mem --top", "lspci"] {
            ld.set_line_str(cmd);
            let _ = ld.apply_decoded_key(DecodedKey::Enter);
        }
        ld.set_line_str("original");

        // Ctrl+R starten -> Query "ls" findet zuerst "lspci".
        assert_eq!(
            ld.apply_decoded_key(DecodedKey::Control(0x12)),
            LdiscEvent::LineMutated
        );
        let _ = ld.apply_decoded_key(DecodedKey::Unicode('l'));
        let _ = ld.apply_decoded_key(DecodedKey::Unicode('s'));
        assert_eq!(ld.rev_search_prompt(), Some(("ls", "lspci")));
        assert_eq!(ld.current_line_str(), "lspci");

        // Erneutes Ctrl+R springt zum älteren Treffer "lspci -v".
        let _ = ld.apply_decoded_key(DecodedKey::Control(0x12));
        assert_eq!(ld.rev_search_prompt(), Some(("ls", "lspci -v")));
        assert_eq!(ld.current_line_str(), "lspci -v");

        // Noch ein Ctrl+R springt zu "lsblk".
        let _ = ld.apply_decoded_key(DecodedKey::Control(0x12));
        assert_eq!(ld.rev_search_prompt(), Some(("ls", "lsblk")));

        // Abbruch per Esc stellt die ursprüngliche Zeile wieder her.
        let _ = ld.apply_decoded_key(DecodedKey::Escape);
        assert_eq!(ld.rev_search_prompt(), None);
        assert_eq!(ld.current_line_str(), "original");
    }
}
