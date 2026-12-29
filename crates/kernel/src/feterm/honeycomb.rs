//! Zentriertes **`FeTerm`-Honeycomb-Wabenraster** & Rechteck-Default (`FeTerm_SPEC.md` §5 & §8).
//!
//! - **Default beim Booten (`HexOrientation::Rect`, `orient = 0`):** Volle rechteckige Spaltenbreite.
//! - **Live umschaltbares Honeycomb-Raster (`orient = 1` Flat-Top & `orient = 2` Pointy-Top):**
//!   Ursprung `(0, 0)` in der Mittelzelle, Paritätsgesetz `(x2 + y) % 2 == 0`,
//!   verlustfreies Frustum-Clipping (`project_honeycomb_line`) und vorberechnete `HexCellMask` (`<= 1.5 KiB`).

#![forbid(unsafe_code)]

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Viewport-Orientierung gemäß `FeTerm_SPEC.md`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HexOrientation {
    /// Rechteck-Standardmodus (Default beim Booten).
    #[default]
    Rect = 0,
    /// Flat-Top Honeycomb (`orient = 1`).
    FlatTop = 1,
    /// Pointy-Top Honeycomb (`orient = 2`).
    PointyTop = 2,
}

/// Geometrie-Parameter eines `FeTerm`-Honeycomb-Viewports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoneycombViewport {
    pub orient: HexOrientation,
    /// Zell-Orientierung (`2` = Pointy-Top-Zelle gemäß `FeTerm_SPEC.md` §5).
    pub cell_orient: u8,
    pub r_y: i32,
    pub y_band: i32,
    pub half_w: i32,
    pub flat_h: i32,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl HoneycombViewport {
    /// Standard-Rechteck-Viewport (`orient = 0`).
    #[inline]
    pub const fn rect(cell_w: u16, cell_h: u16) -> Self {
        Self {
            orient: HexOrientation::Rect,
            cell_orient: 0,
            r_y: 0,
            y_band: 0,
            half_w: 0,
            flat_h: 0,
            cell_w,
            cell_h,
        }
    }

    /// Flat-Top-Honeycomb-Viewport (`(1, r_y, y_band, half_w, flat_h)`).
    #[inline]
    pub const fn flat_top(
        r_y: i32,
        y_band: i32,
        half_w: i32,
        flat_h: i32,
        cell_w: u16,
        cell_h: u16,
    ) -> Self {
        Self {
            orient: HexOrientation::FlatTop,
            cell_orient: 2,
            r_y,
            y_band,
            half_w,
            flat_h,
            cell_w,
            cell_h,
        }
    }

    /// Pointy-Top-Honeycomb-Viewport (`(2, r_y, y_band, half_w, flat_h)`).
    #[inline]
    pub const fn pointy_top(
        r_y: i32,
        y_band: i32,
        half_w: i32,
        flat_h: i32,
        cell_w: u16,
        cell_h: u16,
    ) -> Self {
        Self {
            orient: HexOrientation::PointyTop,
            cell_orient: 2,
            r_y,
            y_band,
            half_w,
            flat_h,
            cell_w,
            cell_h,
        }
    }

    /// Maximales `|x2|`-Limit für Zeile `y` unter Wahrung des Paritätsgesetzes `(x2 + y) % 2 == 0`.
    #[inline]
    pub const fn row_x2_limit(&self, y: i32) -> i32 {
        let ay = y.abs();
        if ay > self.r_y {
            return -1;
        }
        let raw = match self.orient {
            HexOrientation::Rect => self.half_w,
            HexOrientation::FlatTop => self.half_w - ay,
            HexOrientation::PointyTop => {
                if ay <= self.y_band {
                    self.half_w
                } else {
                    self.half_w - (ay - self.y_band)
                }
            }
        };
        if raw < 0 {
            return -1;
        }
        // Paritätsanpassung: (x2_lim + y) muss gerade sein!
        if ((raw + y) & 1) != 0 {
            raw - 1
        } else {
            raw
        }
    }

    /// Anzahl der Hex-Zellen in Zeile `y` (`W(y) = X2_lim(y) + 1`).
    #[inline]
    pub const fn row_cell_count(&self, y: i32) -> usize {
        let lim = self.row_x2_limit(y);
        if lim < 0 {
            0
        } else {
            (lim + 1) as usize
        }
    }

    /// Konvertiert Doubled-Koordinaten `(x2, y)` in Axial-Koordinaten `(q, r)`.
    #[inline]
    pub const fn doubled_to_axial(x2: i32, y: i32) -> (i32, i32) {
        ((x2 - y) / 2, y)
    }

    /// Konvertiert Axial-Koordinaten `(q, r)` in Doubled-Koordinaten `(x2, y)`.
    #[inline]
    pub const fn axial_to_doubled(q: i32, r: i32) -> (i32, i32) {
        (2 * q + r, r)
    }

    /// Formatiert die normative Discovery-Antwort für `\x1b[=18t` (`FeTerm_SPEC.md` §8.2).
    pub fn format_discovery_reply(&self) -> String {
        let max_cols = (self.half_w + 1).max(0) as u32;
        let total_rows = (2 * self.r_y + 1).max(0) as u32;
        let px_w = max_cols * self.cell_w as u32;
        // Bei gestaffelten Pointy-Top-Zellen: dy = 3/4 * cell_h -> Gesamthöhe = (total_rows - 1) * (3/4*ch) + ch
        let dy = (self.cell_h as u32 * 3) / 4;
        let px_h = if total_rows == 0 {
            0
        } else {
            (total_rows - 1) * dy + self.cell_h as u32
        };
        format!(
            "\x1b[=8;{};{};{};{};{};{};{};{};{};{}t",
            self.orient as u8,
            self.cell_orient,
            self.r_y,
            self.y_band,
            self.half_w,
            self.flat_h,
            self.cell_w,
            self.cell_h,
            px_w,
            px_h
        )
    }

    /// Formatiert eine signierte Cursor-Positionsantwort `\x1b[=6n` (`FeTerm_SPEC.md` §8.2).
    pub fn format_cursor_reply(x2: i32, y: i32) -> String {
        let (q, r) = Self::doubled_to_axial(x2, y);
        let enc = |v: i32| -> (u8, i32) {
            if v < 0 {
                (1, -v)
            } else {
                (0, v)
            }
        };
        let (sx, ax) = enc(x2);
        let (sy, ay) = enc(y);
        let (sq, aq) = enc(q);
        let (sr, ar) = enc(r);
        format!("\x1b[={sx}:{ax};{sy}:{ay};{sq}:{aq};{sr}:{ar}R")
    }
}

/// Normative verlustfreie Projektion einer `LogicalLine` auf die sichtbare Honeycomb-Zeile `y`
/// (`FeTerm_SPEC.md` §5.1 & §8.2).
///
/// - `line_len`: Länge der logischen Zeile in Zellen.
/// - `block_width`: `0` = intrinsisches `L`-Centering; `> 0` = kohärente `?7512h`-Tabellenbreite.
/// - `h_pan`: horizontaler Pan-Versatz (Standard `0`).
/// - `y`: signierte Zeilenkoordinate (`0` = Mittelzeile).
/// - `x2_lim`: maximales `|x2|` dieser Zeile (`row_x2_limit(y)`).
///
/// Liefert `Some((src_start, src_end, first_x2))` für den sichtbaren Ausschnitt `line[src_start..src_end]`.
pub fn project_honeycomb_line(
    line_len: usize,
    block_width: usize,
    h_pan: i32,
    y: i32,
    x2_lim: i32,
) -> Option<(usize, usize, i32)> {
    if line_len == 0 || x2_lim < 0 {
        return None;
    }
    let eff_len = if block_width > 0 {
        block_width.max(line_len)
    } else {
        line_len
    };
    // Ziel-Startkoordinate im Doubled-System: zentriert um 0 -> `-(eff_len - 1)`
    let mut x2_start = -(eff_len as i32 - 1) - 2 * h_pan;
    // Paritätsanpassung: `(x2_start + y)` muss gerade sein (Links-Shift `-1` erhält symmetrisches Clipping!).
    if ((x2_start + y) & 1) != 0 {
        x2_start -= 1;
    }

    // Verlustfreies Frustum-Clipping gegen `[-x2_lim ..= +x2_lim]`
    let mut src_start = 0usize;
    let mut first_x2 = x2_start;
    if first_x2 < -x2_lim {
        let skip = ((-x2_lim - first_x2) / 2) as usize;
        src_start = skip;
        first_x2 += (skip as i32) * 2;
    }
    if src_start >= line_len || first_x2 > x2_lim {
        return None;
    }
    let max_fit = ((x2_lim - first_x2) / 2 + 1) as usize;
    let src_end = line_len.min(src_start + max_fit);
    if src_start >= src_end {
        return None;
    }
    Some((src_start, src_end, first_x2))
}

/// Vorberechnete Pointy-Top-Hexagon-Zellmaske (`<= 1.5 KiB` RAM, `0` Trigonometrie zur Laufzeit).
pub struct HexCellMask {
    pub cell_w: usize,
    pub cell_h: usize,
    /// `0` = außerhalb der Wabe, `1..=255` = Anti-Aliased-Masken-Alpha, `255` = voll innen.
    pub alpha: Vec<u8>,
}

impl HexCellMask {
    /// Berechnet die Pointy-Top-Sechseck-Zellmaske einmalig für `(cell_w, cell_h)`.
    pub fn build(cell_w: usize, cell_h: usize) -> Self {
        let w = cell_w.max(4);
        let h = cell_h.max(6);
        let mut alpha = vec![0u8; w * h];
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let rx = cx.max(1.0);
        let ry = cy.max(1.0);
        // Pointy-Top-Hexagon: |dx|/rx <= 1 und (|dx|/rx)*0.5 + (|dy|/ry) <= 1.0
        for y in 0..h {
            let dy = ((y as f32 + 0.5) - cy).abs() / ry;
            let row = y * w;
            for x in 0..w {
                let dx = ((x as f32 + 0.5) - cx).abs() / rx;
                let d = dx.max(dx * 0.5 + dy);
                alpha[row + x] = if d <= 0.94 {
                    255
                } else if d >= 1.04 {
                    0
                } else {
                    (((1.04 - d) / 0.10) * 255.0) as u8
                };
            }
        }
        Self {
            cell_w: w,
            cell_h: h,
            alpha,
        }
    }

    #[inline]
    pub fn byte_size(&self) -> usize {
        self.alpha.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normative_spec_triad_and_lossless_table_scroll_vectors() {
        // 1. FeTerm_SPEC.md §8.1: (1, 6, 0, 12, 6) Flat-Top Honeycomb Triade
        let vp_flat = HoneycombViewport::flat_top(6, 0, 12, 6, 16, 24);
        assert_eq!(vp_flat.row_x2_limit(-1), 11);
        assert_eq!(vp_flat.row_cell_count(-1), 12);
        assert_eq!(vp_flat.row_x2_limit(0), 12);
        assert_eq!(vp_flat.row_cell_count(0), 13);
        assert_eq!(vp_flat.row_x2_limit(1), 11);
        assert_eq!(vp_flat.row_cell_count(1), 12);

        // "Hello World!" (12) @ y=-1 -> x2 = -11, -9, ..., +11
        let p_en = project_honeycomb_line(12, 0, 0, -1, vp_flat.row_x2_limit(-1)).unwrap();
        assert_eq!(p_en, (0, 12, -11));
        // "Hallo Welt!" (11) @ y=0 -> x2 = -10, -8, ..., 0 (' '), ..., +10
        let p_de = project_honeycomb_line(11, 0, 0, 0, vp_flat.row_x2_limit(0)).unwrap();
        assert_eq!(p_de, (0, 11, -10));
        // "Hola Mundo" (10) @ y=+1 -> x2 = -9, -7, ..., +9
        let p_es = project_honeycomb_line(10, 0, 0, 1, vp_flat.row_x2_limit(1)).unwrap();
        assert_eq!(p_es, (0, 10, -9));

        // 2. FeTerm_SPEC.md §8.2: Honeycomb Discovery (R=7, 16x24 px)
        let vp_r7 = HoneycombViewport::flat_top(7, 0, 14, 7, 16, 24);
        assert_eq!(
            vp_r7.format_discovery_reply(),
            "\x1b[=8;1;2;7;0;14;7;16;24;240;276t"
        );

        // Doubled (-11, -1) === Axial (-5, -1)
        assert_eq!(HoneycombViewport::doubled_to_axial(-11, -1), (-5, -1));
        assert_eq!(HoneycombViewport::axial_to_doubled(-5, -1), (-11, -1));
        assert_eq!(
            HoneycombViewport::format_cursor_reply(-11, -1),
            "\x1b[=1:11;1:1;1:5;1:1R"
        );

        // 3. FeTerm_SPEC.md §8.2: 25-Zellen-?7512h-Tabellen-Scroll (y=0 -> y=-9 -> y=0)
        assert_eq!(project_honeycomb_line(25, 25, 0, 0, 30), Some((0, 25, -24)));
        assert_eq!(
            project_honeycomb_line(25, 25, 0, -9, 15),
            Some((5, 21, -15))
        );
        assert_eq!(project_honeycomb_line(25, 25, 0, 0, 30), Some((0, 25, -24)));

        // 4. HEX_CELL_MASK Speicherbudget <= 1.5 KiB (24x52 = 1248 B <= 1536 B)
        let mask = HexCellMask::build(24, 52);
        assert!(mask.byte_size() <= 1536);
        assert_eq!(mask.alpha[26 * 24 + 12], 255);
    }
}
