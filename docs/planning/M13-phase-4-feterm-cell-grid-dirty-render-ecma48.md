# Milestone M13 – Phase 4: `FeTerm`-Zellraster, `32-B`-`FeTermStyle`, Dirty-Cell-Rendering & `ECMA-48`-Parser (`#26`)

## 1. Zielsetzung

Implementiert den normativen Terminal-Kern **`FeTerm` (`FeTerm-SPEC-1.0`,
[`docs/spec/FeTerm_SPEC.md`](../spec/FeTerm_SPEC.md), [#26](https://github.com/stefc/ferrum/issues/26))** als
vollständig Host-testbares `#![no_std]`-Subsystem in `crates/kernel/src/feterm/`: ein `alloc_zeroed`-sicheres
Zellraster mit `32-Byte`-`FeTermStyle`, Dual-Screen (`Primary` + `?1049h` `Alternate Screen`), inkrementellem
`[u64; 4]`-Dirty-Cell-Rendering bei `120 Hz` (`0` VRAM-Reads), Rechteck-Standardansicht (`orient = 0`) samt
live zuschaltbarem zentriertem Honeycomb-Wabenraster (`orient = 1/2`) sowie einem strikt UTF-8-sicheren
7-Bit-`ECMA-48`-Escape-Zustandsautomaten.

## 2. Betroffene Crates & Dateien

- **`crates/kernel/src/feterm/style.rs` (NEU):**
  - Exaktes `32-Byte`-Struct `#[repr(C, align(8))] pub struct FeTermStyle`
    (`const _: () = assert!(size_of::<FeTermStyle>() == 32);`) mit `fg0`, `fg1`, `bg0`, `bg1`, `aux0`, `aux1`
    (`Rgba8`), ganzzahligen Füll-Tags (`FILL_DEFAULT = 0` bis `FILL_MESH_QUAD = 9` — **keinerlei
    `Option<Enum>`-Niche-Falle nach `alloc_zeroed`!**), `attrs: u16` (`BOLD`, `DIM`, `ITALIC`,
    `UNDERLINE_SOLID`, `UNDERLINE_CURLY`, `INVERSE`, `HIDDEN`, `STRIKE`, `OVERLINE`, `OKLAB`) und
    `block_width: u16`.
  - Farbkonvertierung & Interpolation: `16`-Farben Forge-Glass-Palette, `256`-Farben-Würfel/Grautreppe,
    `24-Bit` sRGB, `32-Bit` transluzentes RGBA-Glass sowie schnelle `Q8.8`-sRGB- und wahrnehmungstreue
    **OKLab**-Interpolation für intra-zellulare Verläufe (`SGR 38/48/58 : 7..10`, Modi `1..7` inkl.
    $60^\circ$/$120^\circ$-Hex-Facetten & vorberechneter Radial-LUT ohne Laufzeit-`sqrt()`).
- **`crates/kernel/src/feterm/{grid.rs,honeycomb.rs}` (NEU):**
  - `FeTermCell`: `ch_or_vgid: u32`, `cell_flags: u8` (`CELL_NARROW = 0`, `CELL_WIDE_LEAD = 1`,
    `CELL_WIDE_TRAIL = 2`, `CELL_LIGA_LEAD = 3`, `CELL_LIGA_TRAIL = 4`, `CELL_COLR = 8`),
    `style: FeTermStyle`. Überschreibt ein Zeichen die linke oder rechte Hälfte einer `2`-Zellen-Glyphe,
    bereinigt `FeTermGrid` automatisch die Partnerzelle und markiert beide Bits im Dirty-Bitset.
  - **Dual-Screen & verlustfreie `LogicalLine`:**
    - `Primary Screen`: speichert ungekürzte `LogicalLine`s im Scrollback-Ringpuffer
      (`DEFAULT_MAX_SCROLLBACK_LINES = 512..1024`), sodass Tabellen beim Scrollen durch schmalere
      Honeycomb-Kappen niemals destruktiv hart umgebrochen werden.
    - `Alternate Screen` (`DECSET ?1049h/l`): eigenständiges Direkt-Canvas für interaktive Fullscreen-TUIs
      inkl. atomarem Cursor-/Style-Save & -Restore; beim Verlassen (`?1049l`) erscheint der Primary-Scrollback
      zu `100 %` unverändert.
  - **Viewport-Modi (`HexOrientation`):**
    - **Default beim Booten (`HexOrientation::Rect`, `orient = 0`):** Volle rechteckige Spaltenbreite des
      Forge-Glass-Panels (keine Rand-Abschneidung bei langen Boot-/Logzeilen).
    - **Live umschaltbares Honeycomb-Raster (`orient = 1` Flat-Top & `orient = 2` Pointy-Top,
      `cell_orient = 2`):** Vorberechnete `HEX_CELL_MASK[c_h][c_w]` (`<= 1.5 KiB` RAM, `0` Trigonometrie zur
      Laufzeit), Ursprung `(0, 0)` exakt in der Mittelzelle, Paritätsgesetz $(x_2 + y) \equiv 0 \pmod 2$,
      `?7514l` Borderless Clean Glass vs. `?7514h` Wabengitter und `?7512h` Coherent Table Block Mode.
- **`crates/kernel/src/feterm/parser.rs` (NEU, ersetzt/erweitert `tty/vt.rs`):**
  - Strikter 7-Bit-`ESC`-Zustandsautomat nach Paul Williams (`0x80..0x9F` werden niemals als 8-Bit-C1
    interpretiert → `100 %` UTF-8-sicher).
  - Unterstützt alle `P0`- und `P1`-Sequenzen aus `FeTerm_SPEC.md` §2.1:
    - Cursor & Scroll-Margins: `CUP`/`HVP` (`H`,`f`), `CUU`..`CUB` (`A..D`), `CNL`/`CPL` (`E`,`F`), `CHA`
      (`G`), `VPA` (`d`), `DECSC`/`DECRC` (`ESC 7`/`8`), `DSR`/`CPR` (`CSI 6 n`), `DECSTBM` (`CSI top;bot r`),
      `DECOM` (`?6h`) sowie Signed-Honeycomb-Adressierung (`CSI = sx:x2 ; sy:y H`, `CSI = sq:q ; sr:r f`,
      `CSI = 18 t`, `CSI = 19 ; sy:ay t`, `CSI = 6 n`, `CSI = sx:dx2 @`).
    - Editieren & Löschen: `ED` (`0J..3J`), `EL` (`0K..2K`), `ECH` (`X`), `ICH`/`DCH` (`@`,`P`), `IL`/`DL`
      (`L`,`M`), `SU`/`SD` (`S`,`T`).
    - Typografie, Farben & Modi: `SGR 0..9, 22..29, 30..39, 40..49, 53, 55, 58, 59, 90..97, 100..107` (inkl.
      `;`- und ISO-8613-6-`:`-Syntax), `?25h/l`, `DECSCUSR` (`CSI Ps SP q`), `?1049h/l`, `?2004h/l`,
      `?2026h/l` (Synchronized Output), `?2048h/l`, `?7512h/l`, `?7514h/l`, `?7516h/l`, `?7548h/l`, `DA1`
      (`CSI c`), `DECRQM` (`CSI ? Ps $ p`), `XTWINOPS` Read-Only (`14t`, `16t`, `18t` — keine unsicheren
      Window-Move-/Title-Readback-Sequenzen!) sowie `OSC 0/2`, `OSC 7`, `OSC 8` und FerrumOS `OSC 7501`.
- **`crates/kernel/src/feterm/render.rs` & `crates/kernel/src/hud/`:**
  - **Dirty-Cell-Engine:** Jede sichtbare Zeile führt `dirty_cells: [u64; 4]` (bis `256` Spalten) plus
    `full_redraw: bool`. Während `?2026h` aktiv ist, puffert `FeTerm` Zell-Updates ohne Zwischen-Flush (mit
    Timeout-Guard, damit kein hängendes Programm das HUD einfriert) und rendert beim `?2026l` in einem
    einzigen tear-freien `120-Hz`-Burst ausschließlich die geänderten Zellen über `ROW_SCRATCH_BUF` in
    `sprite_overlay_buf` / `backbuffer` (`0` VRAM-Reads!).
  - **Kontrast-Ember-Cursor:** Zeichnet Block-, Beam- oder Bottom-Facet-Cursor (`DECSCUSR`) mit automatischer
    Vordergrund-Kontrastinvertierung (`best_contrast_ink_rgb`) und markiert beim Cursor-Sprung exakt alte und
    neue Zelle als dirty.

## 3. Pflicht-Unit-Tests (`cargo test -p ferrum-kernel --lib`)

- `feterm::style::tests::size_32b_alloc_zeroed_safe_and_oklab_gradient_midpoint`: Prüft
  `size_of::<FeTermStyle>() == 32`, Null-Initialisierung == `FILL_DEFAULT` und farbtreue OKLab-Mittelwerte
  ohne Grau-Kollaps.
- `feterm::honeycomb::tests::normative_spec_triad_and_lossless_table_scroll_vectors`: Prüft exakt alle
  Vektoren aus `FeTerm_SPEC.md` §8.1 & §8.2 (`"Hello World!"`, `"Hallo Welt!"`, `"Hola Mundo"`, `\x1b[=18t`,
  `\x1b[=1:11;1:1H` $\equiv$ `\x1b[=1:5;1:1f` und `25`-Zellen-`?7512h`-Tabellen-Scroll `y=0 -> y=-9 -> y=0`).
- `feterm::grid::tests::wide_glyph_overwrite_and_dirty_bitset_touch_only_affected_cells`: Prüft, dass das
  Tippen eines Einzelzeichens exakt `1` Bit in `dirty_cells` setzt und das Überschreiben einer
  `2`-Zellen-Glyphe exakt beide Hälften bereinigt.
- `feterm::parser::tests::utf8_multibyte_never_triggers_c1_and_alt_screen_restores_primary`: Prüft UTF-8 mit
  Bytes `0x80..0x9F` (`€`, `Ω`, `Ϝ`, Nerd-PUA), `DECSTBM`-Scrollregionen, `?1049h/l`-Roundtrip und
  `?2026h/l`-Frame-Lock.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`
  (`check-stack-sizes.py` <= `2.048 B`/Fn, `check-driver-isolation.py --strict`, `check-isa-gates.py`) und
  `smoke-test-qemu.py` **`12/12 PASS`** mit aktivem Dirty-Cell-`FeTerm`-Renderer.
