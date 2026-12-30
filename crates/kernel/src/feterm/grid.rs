//! `FeTerm`-Zellraster, `[u64; 4]`-Dirty-Cell-Bitsets, verlustfreier `LogicalLine`-Scrollback
//! und Dual-Screen (`Primary` + `?1049h/l` `Alternate Screen`).
//!
//! 100 % `#![no_std]` und `#![forbid(unsafe_code)]`; `FeTermCell` nutzt reine Integer-Flags
//! (`CELL_NARROW = 0` .. `CELL_COLR = 8`) ohne `Option<Enum>`-Niche-Fallen.

#![forbid(unsafe_code)]

use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;

use super::honeycomb::{HexOrientation, HoneycombViewport};
use super::style::FeTermStyle;

/// Maximale unterstützte Spaltenzahl für `[u64; 4]`-Dirty-Cell-Bitsets (`4 * 64 = 256`).
pub const MAX_GRID_COLS: usize = 256;

/// Standard-Kapazität des verlustfreien `Primary`-Scrollback-Ringpuffers.
pub const DEFAULT_MAX_SCROLLBACK_LINES: usize = 512;

/// Zell-Typ-Flags (`u8`, `alloc_zeroed`-sicher).
pub const CELL_NARROW: u8 = 0;
pub const CELL_WIDE_LEAD: u8 = 1;
pub const CELL_WIDE_TRAIL: u8 = 2;
pub const CELL_LIGA_LEAD: u8 = 3;
pub const CELL_LIGA_TRAIL: u8 = 4;
pub const CELL_COLR: u8 = 8;

/// Eine einzelne Terminal-Zelle (`40 B`, `alloc_zeroed`-sicher).
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeTermCell {
    /// Unicode-Codepoint (`0..=0x10FFFF`) oder `FGF`-Variant-GID (`0x110000..`).
    pub ch_or_vgid: u32,
    pub cell_flags: u8,
    pub _pad: [u8; 3],
    pub style: FeTermStyle,
}

impl Default for FeTermCell {
    #[inline]
    fn default() -> Self {
        Self::blank()
    }
}

impl FeTermCell {
    #[inline]
    pub const fn blank() -> Self {
        Self {
            ch_or_vgid: b' ' as u32,
            cell_flags: CELL_NARROW,
            _pad: [0; 3],
            style: FeTermStyle {
                fg0: super::style::Rgba8 {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                },
                fg1: super::style::Rgba8 {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                },
                bg0: super::style::Rgba8 {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                },
                bg1: super::style::Rgba8 {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                },
                aux0: super::style::Rgba8 {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                },
                aux1: super::style::Rgba8 {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                },
                fg_fill: 0,
                bg_fill: 0,
                aux_fill: 0,
                grad_mode: 0,
                attrs: 0,
                block_width: 0,
            },
        }
    }

    #[inline]
    pub const fn is_wide_lead(&self) -> bool {
        (self.cell_flags & 0x07) == CELL_WIDE_LEAD || (self.cell_flags & 0x07) == CELL_LIGA_LEAD
    }

    #[inline]
    pub const fn is_wide_trail(&self) -> bool {
        (self.cell_flags & 0x07) == CELL_WIDE_TRAIL || (self.cell_flags & 0x07) == CELL_LIGA_TRAIL
    }
}

/// Verlustfreie logische Zeile im Primary-Scrollback (wird beim Honeycomb-Scroll niemals zerstört).
#[derive(Clone, Debug, Default)]
pub struct LogicalLine {
    pub cells: Vec<FeTermCell>,
    pub block_width: u16,
}

/// Gespeicherter Cursor-Zustand (`DECSC` / `DECRC` bzw. `?1049h` Alt-Screen-Save).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SavedCursor {
    pub row: usize,
    pub col: usize,
    pub style: FeTermStyle,
    pub origin_mode: bool,
}

/// Ein einzelner Bildschirm-Puffer (`Primary` oder `Alternate`) mit `[u64; 4]`-Dirty-Bitsets.
pub struct ScreenBuffer {
    pub rows: usize,
    pub cols: usize,
    pub cells: Vec<FeTermCell>,
    /// Pro Zeile `4 × 64 = 256` Dirty-Bits (exakt 1 Bit pro geänderter Zelle!).
    pub dirty_cells: Vec<[u64; 4]>,
    pub full_redraw: bool,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub prev_cursor_row: usize,
    pub prev_cursor_col: usize,
    pub scroll_top: usize,
    pub scroll_bot: usize,
    pub saved_cursor: SavedCursor,
}

impl ScreenBuffer {
    pub fn new(rows: usize, cols: usize) -> Self {
        let r = rows.max(1);
        let c = cols.clamp(1, MAX_GRID_COLS);
        Self {
            rows: r,
            cols: c,
            cells: vec![FeTermCell::blank(); r * c],
            dirty_cells: vec![[0u64; 4]; r],
            full_redraw: true,
            cursor_row: 0,
            cursor_col: 0,
            prev_cursor_row: 0,
            prev_cursor_col: 0,
            scroll_top: 0,
            scroll_bot: r - 1,
            saved_cursor: SavedCursor::default(),
        }
    }

    #[inline]
    pub fn mark_dirty(&mut self, row: usize, col: usize) {
        if row < self.rows && col < self.cols {
            self.dirty_cells[row][col >> 6] |= 1u64 << (col & 63);
        }
    }

    #[inline]
    pub fn is_dirty(&self, row: usize, col: usize) -> bool {
        if row >= self.rows || col >= self.cols {
            return false;
        }
        self.full_redraw || ((self.dirty_cells[row][col >> 6] >> (col & 63)) & 1) != 0
    }

    pub fn mark_row_dirty(&mut self, row: usize) {
        if row >= self.rows {
            return;
        }
        for c in 0..self.cols {
            self.dirty_cells[row][c >> 6] |= 1u64 << (c & 63);
        }
    }

    pub fn mark_all_dirty(&mut self) {
        self.full_redraw = true;
        for r in 0..self.rows {
            self.mark_row_dirty(r);
        }
    }

    pub fn clear_dirty(&mut self) {
        self.full_redraw = false;
        self.dirty_cells.fill([0u64; 4]);
    }

    /// Zählt alle aktuell gesetzten Dirty-Bits über alle Zeilen.
    pub fn dirty_cell_count(&self) -> usize {
        let mut n = 0usize;
        for bits in &self.dirty_cells {
            for &w in bits {
                n += w.count_ones() as usize;
            }
        }
        n
    }

    #[inline]
    pub fn cell(&self, row: usize, col: usize) -> FeTermCell {
        if row < self.rows && col < self.cols {
            self.cells[row * self.cols + col]
        } else {
            FeTermCell::blank()
        }
    }

    /// Bereinigt eine eventuell halbe Double-Width-Glyphe an `(row, col)` inkl. Partnerzelle.
    fn clear_wide_partner_if_needed(&mut self, row: usize, col: usize) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        let idx = row * self.cols + col;
        let cur = self.cells[idx];
        if cur.is_wide_lead() && col + 1 < self.cols {
            self.cells[idx + 1] = FeTermCell::blank();
            self.mark_dirty(row, col + 1);
        } else if cur.is_wide_trail() && col > 0 {
            self.cells[idx - 1] = FeTermCell::blank();
            self.mark_dirty(row, col - 1);
        }
    }

    /// Schreibt eine Zelle (`1x` oder `2x` Double-Width) und bereinigt Partnerzellen atomar.
    pub fn put_cell(
        &mut self,
        row: usize,
        col: usize,
        ch_or_vgid: u32,
        style: FeTermStyle,
        double_width: bool,
    ) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        self.clear_wide_partner_if_needed(row, col);
        let idx = row * self.cols + col;
        if double_width && col + 1 < self.cols {
            self.clear_wide_partner_if_needed(row, col + 1);
            self.cells[idx] = FeTermCell {
                ch_or_vgid,
                cell_flags: CELL_WIDE_LEAD,
                _pad: [0; 3],
                style,
            };
            self.cells[idx + 1] = FeTermCell {
                ch_or_vgid: 0,
                cell_flags: CELL_WIDE_TRAIL,
                _pad: [0; 3],
                style,
            };
            self.mark_dirty(row, col);
            self.mark_dirty(row, col + 1);
        } else {
            self.cells[idx] = FeTermCell {
                ch_or_vgid,
                cell_flags: CELL_NARROW,
                _pad: [0; 3],
                style,
            };
            self.mark_dirty(row, col);
        }
    }

    /// Bewegt den Cursor und markiert exakt alte und neue Cursor-Zelle als dirty.
    pub fn move_cursor(&mut self, row: usize, col: usize) {
        let nr = row.min(self.rows.saturating_sub(1));
        let nc = col.min(self.cols.saturating_sub(1));
        if nr != self.cursor_row || nc != self.cursor_col {
            self.mark_dirty(self.cursor_row, self.cursor_col);
            self.prev_cursor_row = self.cursor_row;
            self.prev_cursor_col = self.cursor_col;
            self.cursor_row = nr;
            self.cursor_col = nc;
            self.mark_dirty(nr, nc);
        }
    }

    /// Scrollt die Region `scroll_top..=scroll_bot` um `n` Zeilen nach oben und liefert
    /// herausgerollte Kopfzeilen (für den verlustfreien Primary-Scrollback).
    pub fn scroll_up(&mut self, n: usize, mut on_evicted: impl FnMut(LogicalLine)) {
        let top = self.scroll_top.min(self.rows.saturating_sub(1));
        let bot = self.scroll_bot.min(self.rows.saturating_sub(1));
        if top > bot || n == 0 {
            return;
        }
        let region_h = bot - top + 1;
        let shift = n.min(region_h);
        for r in 0..shift {
            let src = (top + r) * self.cols;
            let slice = &self.cells[src..src + self.cols];
            // Trailing-Spaces für kompaktes LogicalLine trimmen
            let mut end = slice.len();
            while end > 0
                && slice[end - 1].ch_or_vgid == b' ' as u32
                && slice[end - 1].style.bg_fill == 0
            {
                end -= 1;
            }
            on_evicted(LogicalLine {
                cells: slice[..end].to_vec(),
                block_width: 0,
            });
        }
        for r in top..=(bot - shift) {
            let dst = r * self.cols;
            let src = (r + shift) * self.cols;
            for c in 0..self.cols {
                self.cells[dst + c] = self.cells[src + c];
            }
            self.mark_row_dirty(r);
        }
        for r in (bot + 1 - shift)..=bot {
            let dst = r * self.cols;
            for c in 0..self.cols {
                self.cells[dst + c] = FeTermCell::blank();
            }
            self.mark_row_dirty(r);
        }
    }

    /// Scrollt die Region `scroll_top..=scroll_bot` um `n` Zeilen nach unten.
    pub fn scroll_down(&mut self, n: usize) {
        let top = self.scroll_top.min(self.rows.saturating_sub(1));
        let bot = self.scroll_bot.min(self.rows.saturating_sub(1));
        if top > bot || n == 0 {
            return;
        }
        let region_h = bot - top + 1;
        let shift = n.min(region_h);
        for r in ((top + shift)..=bot).rev() {
            let dst = r * self.cols;
            let src = (r - shift) * self.cols;
            for c in 0..self.cols {
                self.cells[dst + c] = self.cells[src + c];
            }
            self.mark_row_dirty(r);
        }
        for r in top..(top + shift) {
            let dst = r * self.cols;
            for c in 0..self.cols {
                self.cells[dst + c] = FeTermCell::blank();
            }
            self.mark_row_dirty(r);
        }
    }

    /// Löscht den Bildschirm gemäß `ED` (`0 = ab Cursor`, `1 = bis Cursor`, `2/3 = komplett`).
    pub fn erase_display(&mut self, mode: u16) {
        match mode {
            0 => {
                self.erase_line(0);
                for r in (self.cursor_row + 1)..self.rows {
                    for c in 0..self.cols {
                        self.cells[r * self.cols + c] = FeTermCell::blank();
                    }
                    self.mark_row_dirty(r);
                }
            }
            1 => {
                for r in 0..self.cursor_row {
                    for c in 0..self.cols {
                        self.cells[r * self.cols + c] = FeTermCell::blank();
                    }
                    self.mark_row_dirty(r);
                }
                self.erase_line(1);
            }
            _ => {
                for c in &mut self.cells {
                    *c = FeTermCell::blank();
                }
                self.mark_all_dirty();
            }
        }
    }

    /// Löscht die aktuelle Zeile gemäß `EL` (`0 = ab Cursor`, `1 = bis Cursor`, `2 = ganze Zeile`).
    pub fn erase_line(&mut self, mode: u16) {
        let r = self.cursor_row;
        let (c0, c1) = match mode {
            0 => (self.cursor_col, self.cols),
            1 => (0, (self.cursor_col + 1).min(self.cols)),
            _ => (0, self.cols),
        };
        for c in c0..c1 {
            self.cells[r * self.cols + c] = FeTermCell::blank();
            self.mark_dirty(r, c);
        }
    }
}

/// Vollständiger **`FeTerm`**-Terminal-Zustand (Dual-Screen + Scrollback + Honeycomb + Modi).
pub struct FeTermGrid {
    pub primary: ScreenBuffer,
    pub alternate: ScreenBuffer,
    pub alt_active: bool,
    pub scrollback: VecDeque<LogicalLine>,
    pub max_scrollback: usize,
    pub style: FeTermStyle,
    pub viewport: HoneycombViewport,
    // DEC / FeTerm Private Modes
    pub decckm_app_cursor: bool,   // ?1h
    pub origin_mode: bool,         // ?6h
    pub cursor_visible: bool,      // ?25h
    pub cursor_style: u8,          // DECSCUSR (1..6)
    pub bracketed_paste: bool,     // ?2004h
    pub sync_output: bool,         // ?2026h
    pub coherent_table_mode: bool, // ?7512h
    pub hex_grid_borders: bool,    // ?7514h
    pub title: [u8; 64],
    pub title_len: usize,
    pub reply_queue: Vec<u8>,
}

impl FeTermGrid {
    pub fn new(rows: usize, cols: usize, cell_w: u16, cell_h: u16) -> Self {
        Self {
            primary: ScreenBuffer::new(rows, cols),
            alternate: ScreenBuffer::new(rows, cols),
            alt_active: false,
            scrollback: VecDeque::new(),
            max_scrollback: DEFAULT_MAX_SCROLLBACK_LINES,
            style: FeTermStyle::default(),
            viewport: HoneycombViewport::rect(cell_w, cell_h),
            decckm_app_cursor: false,
            origin_mode: false,
            cursor_visible: true,
            cursor_style: 2, // Steady Block
            bracketed_paste: false,
            sync_output: false,
            coherent_table_mode: false,
            hex_grid_borders: false,
            title: [0; 64],
            title_len: 0,
            reply_queue: Vec::new(),
        }
    }

    #[inline]
    pub fn active(&self) -> &ScreenBuffer {
        if self.alt_active {
            &self.alternate
        } else {
            &self.primary
        }
    }

    #[inline]
    pub fn active_mut(&mut self) -> &mut ScreenBuffer {
        if self.alt_active {
            &mut self.alternate
        } else {
            &mut self.primary
        }
    }

    /// Schaltet live zwischen Rechteck-Default (`:rect`) und Honeycomb-Wabenraster (`:hex`) um.
    pub fn set_orientation(&mut self, orient: HexOrientation) {
        let rows = self.primary.rows as i32;
        let cols = self.primary.cols as i32;
        let cw = self.viewport.cell_w;
        let ch = self.viewport.cell_h;
        self.viewport = match orient {
            HexOrientation::Rect => HoneycombViewport::rect(cw, ch),
            HexOrientation::FlatTop => {
                let r_y = (rows / 2).max(1);
                let half_w = (cols - 1).max(2);
                HoneycombViewport::flat_top(r_y, 0, half_w, r_y, cw, ch)
            }
            HexOrientation::PointyTop => {
                let r_y = (rows / 2).max(1);
                let y_band = (r_y / 2).max(1);
                let half_w = (cols - 1).max(2);
                HoneycombViewport::pointy_top(r_y, y_band, half_w, 0, cw, ch)
            }
        };
        self.active_mut().mark_all_dirty();
    }

    /// Betritt (`?1049h`) bzw. verlässt (`?1049l`) den `Alternate Screen` atomar.
    pub fn set_alternate_screen(&mut self, enable: bool) {
        if enable == self.alt_active {
            return;
        }
        if enable {
            self.primary.saved_cursor = SavedCursor {
                row: self.primary.cursor_row,
                col: self.primary.cursor_col,
                style: self.style,
                origin_mode: self.origin_mode,
            };
            self.alternate.erase_display(2);
            self.alternate.cursor_row = 0;
            self.alternate.cursor_col = 0;
            self.alt_active = true;
            self.alternate.mark_all_dirty();
        } else {
            self.alt_active = false;
            let saved = self.primary.saved_cursor;
            self.primary.cursor_row = saved.row.min(self.primary.rows.saturating_sub(1));
            self.primary.cursor_col = saved.col.min(self.primary.cols.saturating_sub(1));
            self.style = saved.style;
            self.origin_mode = saved.origin_mode;
            self.primary.mark_all_dirty();
        }
    }

    /// Schreibt ein Zeichen an der aktuellen Cursor-Position (inkl. Auto-Wrap & Scrollback).
    pub fn write_char(&mut self, ch: char, double_width: bool) {
        let style = self.style;
        let is_alt = self.alt_active;
        let max_sb = self.max_scrollback;
        let width = if double_width { 2 } else { 1 };
        let cols = self.active().cols;

        if self.active().cursor_col + width > cols {
            self.newline();
            self.active_mut().cursor_col = 0;
        }
        let r = self.active().cursor_row;
        let c = self.active().cursor_col;
        self.active_mut()
            .put_cell(r, c, ch as u32, style, double_width);
        let next_col = c + width;
        if next_col < cols {
            self.active_mut().cursor_col = next_col;
            self.active_mut().mark_dirty(r, next_col);
        } else {
            self.active_mut().cursor_col = cols.saturating_sub(1);
        }
        let _ = (is_alt, max_sb);
    }

    /// Führt Linefeed (`\n`) aus — bei Erreichen von `scroll_bot` wird in den Primary-Scrollback gerollt.
    pub fn newline(&mut self) {
        let bot = self.active().scroll_bot;
        let cur_r = self.active().cursor_row;
        if cur_r >= bot {
            let max_sb = self.max_scrollback;
            if self.alt_active {
                self.alternate.scroll_up(1, |_| {});
            } else {
                let sb = &mut self.scrollback;
                self.primary.scroll_up(1, |line| {
                    if sb.len() >= max_sb {
                        sb.pop_front();
                    }
                    sb.push_back(line);
                });
            }
        } else {
            let nc = self.active().cursor_col;
            self.active_mut().move_cursor(cur_r + 1, nc);
        }
    }

    /// Setzt den Fenstertitel (`OSC 0` / `OSC 2`).
    pub fn set_title(&mut self, title: &str) {
        let b = title.as_bytes();
        let n = b.len().min(self.title.len());
        self.title[..n].copy_from_slice(&b[..n]);
        self.title_len = n;
    }

    pub fn title_str(&self) -> &str {
        core::str::from_utf8(&self.title[..self.title_len]).unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_glyph_overwrite_and_dirty_bitset_touch_only_affected_cells() {
        let mut grid = FeTermGrid::new(24, 80, 12, 26);
        grid.active_mut().clear_dirty();
        assert_eq!(grid.active().dirty_cell_count(), 0);

        // 1. Einzelzeichen schreiben -> markiert exakt die beschriebene Zelle (und neue Cursor-Zelle)
        grid.active_mut()
            .put_cell(2, 5, b'A' as u32, FeTermStyle::default(), false);
        assert!(grid.active().is_dirty(2, 5));
        assert_eq!(grid.active().dirty_cell_count(), 1);
        grid.active_mut().clear_dirty();

        // 2. Double-Width-Glyphe an (3, 10..11) schreiben -> exakt 2 Dirty-Bits
        grid.active_mut()
            .put_cell(3, 10, 0xE7A8, FeTermStyle::default(), true);
        assert_eq!(grid.active().cell(3, 10).cell_flags, CELL_WIDE_LEAD);
        assert_eq!(grid.active().cell(3, 11).cell_flags, CELL_WIDE_TRAIL);
        assert_eq!(grid.active().dirty_cell_count(), 2);
        grid.active_mut().clear_dirty();

        // 3. Rechte Hälfte (3, 11) mit schmalem Zeichen überschreiben -> bereinigt automatisch linke Hälfte (3, 10)!
        grid.active_mut()
            .put_cell(3, 11, b'X' as u32, FeTermStyle::default(), false);
        assert_eq!(grid.active().cell(3, 10).ch_or_vgid, b' ' as u32);
        assert_eq!(grid.active().cell(3, 10).cell_flags, CELL_NARROW);
        assert_eq!(grid.active().cell(3, 11).ch_or_vgid, b'X' as u32);
        assert_eq!(grid.active().dirty_cell_count(), 2);
        assert!(grid.active().is_dirty(3, 10) && grid.active().is_dirty(3, 11));
    }
}
