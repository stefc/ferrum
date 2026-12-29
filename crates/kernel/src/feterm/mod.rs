//! **`FeTerm` (`FeTerm-SPEC-1.0`, `#26`)** — Vektorbasiertes Nerd-Font-Terminal für FerrumOS.
//!
//! - [`style`]: `32-Byte` `alloc_zeroed`-sicheres [`FeTermStyle`] inkl. `16`/`256`/Truecolor/`RGBA8` & OKLab.
//! - [`honeycomb`]: Rechteck-Default (`orient = 0`) + live umschaltbares Honeycomb-Raster (`orient = 1/2`).
//! - [`grid`]: Dual-Screen (`Primary` + `?1049h` `Alternate Screen`), verlustfreies `LogicalLine`-Scrollback
//!   und `[u64; 4]`-Dirty-Cell-Bitsets.
//! - [`parser`]: Strikter 7-Bit-`ECMA-48`-Zustandsautomat (`100 %` UTF-8-sicher).
//! - [`render`]: Inkrementeller `120-Hz`-Dirty-Cell-Renderer (`0` VRAM-Reads!) über `FgfGlyphCache`.

#![forbid(unsafe_code)]
#![cfg_attr(
    all(target_arch = "x86_64", target_os = "none"),
    allow(dead_code, unused_imports)
)]

pub mod grid;
pub mod honeycomb;
pub mod parser;
pub mod render;
pub mod style;

pub use grid::{
    FeTermCell, FeTermGrid, LogicalLine, ScreenBuffer, CELL_COLR, CELL_LIGA_LEAD, CELL_LIGA_TRAIL,
    CELL_NARROW, CELL_WIDE_LEAD, CELL_WIDE_TRAIL, DEFAULT_MAX_SCROLLBACK_LINES, MAX_GRID_COLS,
};
pub use honeycomb::{project_honeycomb_line, HexCellMask, HexOrientation, HoneycombViewport};
pub use parser::FeTermParser;
pub use render::{best_contrast_ink_rgb, render_dirty_cells, DirtyRenderStats, EMBER_CURSOR_RGB};
pub use style::{
    ansi256_to_rgba, lerp_oklab_rgba, lerp_srgb_q8, FeTermStyle, Rgba8, ATTR_BOLD, ATTR_DIM,
    ATTR_HIDDEN, ATTR_INVERSE, ATTR_ITALIC, ATTR_OKLAB, ATTR_OVERLINE, ATTR_STRIKE,
    ATTR_UNDERLINE_CURLY, ATTR_UNDERLINE_SOLID, FILL_DEFAULT, FILL_GRAD_OKLAB, FILL_SOLID_RGB,
    FILL_SOLID_RGBA,
};
