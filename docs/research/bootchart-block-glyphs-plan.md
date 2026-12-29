# Plan: `bootchart` mit Unicode-Block-Glyphen (`U+2580..=U+2595`) & prozeduralem Zell-Renderer

**Tracking:** Backlog-Ticket `[UX-13]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#59](https://github.com/stefc/ferrum/issues/59)

## 1. Zielsetzung & Ehrlicher Code-IST-Abgleich

Der Shell-Befehl `bootchart` visualisiert die in `BOOT_STAGE_TIMELINE` per `RDTSC` gemessenen Bootphasen
(`KernelEntry` bis `UiSettled`) im Terminal. Bislang werden die Balken rein mit groben ASCII-Zeichen (`'#'`
und `'.'`) gezeichnet, wodurch kurze Phasen (`< 45 ms`) stark quantisiert werden und die Darstellung deutlich
hinter der sonstigen „Forge Glass“-Qualität zurückbleibt.

### Code-IST-Stand
- **Ring-3-Applet ([`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs), `applet_bootchart`):**
  Rendert einen `40`-Zeichen-Balken `[...#####...]` über `let mut bar = [b'.'; 40];` mit genau `40` diskreten
  Stufen (1 Zeichen = `2,5 %` der Gesamtbootzeit) und ohne dauerabhängige Farbhervorhebung der Balken.
- **Host-Formatierer ([`crates/kernel/src/shell/bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs),
  `format_bootchart`):** Nutzt ebenfalls `'#'` und `'.'` (abgesichert durch den Host-Unit-Test
  `bootchart_formats_monotonic_phase_bars_within_94_cols`).
- **TTY & VT-Parser ([`crates/kernel/src/tty/mod.rs`](../../crates/kernel/src/tty/mod.rs)):** `TtyLine` speichert
  bereits beliebige mehrbytige UTF-8-`char`s samt zeichengenauen ANSI-256-Stil-Spans (`MAX_LINE_BYTES = 2048`
  — ausreichend für `40` 3-Byte-UTF-8-Block-Glyphen plus Escape-Sequenzen).
- **Terminal-Renderer ([`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs)):**
  Besitzt neben `106` gebackenen JetBrains-Mono-Spline-Glyphen bereits den nahtlosen
  Kante-zu-Kante-Prozeduralrenderer `draw_box_drawing_char_clipped` für 15 Rahmenzeichen
  (`─ │ ┌ ┐ └ ┘ ╭ ╮ ╰ ╯ ├ ┤ ┬ ┴ ┼`), kennt jedoch noch **keine** Unicode-Block-Elemente (`U+2580..=U+259F`).
  Deren Ausgabe würde derzeit über `slot_index` stillschweigend auf Slot `0` (Leerzeichen) fallen.

### Zielzustand
`bootchart` zeichnet seine Phasenbalken künftig mit gestochen scharfen, nahtlos aneinanderschließenden
**Unicode-Block-Glyphen** (`│░░░████▋░░│`) in **8-facher Sub-Cell-Auflösung (`320` Stufen)** und
dauerabhängiger ANSI-256-Farbskala, getragen von einem dedizierten, prozeduralen Zell-Renderer
`block_glyphs.rs` ohne zusätzlichen `GlyphAtlas`-RAM-Bedarf oder Bootzeit-Overhead.

---

## 2. Architektur- & Geometrie-Blueprint

![Blueprint: bootchart mit Unicode-Block-Glyphen & prozeduralem Zell-Renderer](../../assets/bootchart-block-glyphs-blueprint.png)

```mermaid
flowchart LR
    A["coreutils.elf (Ring 3)\napplet_bootchart\n(320 Sub-Cell-Stufen + --ascii)"] --> B["TtyLine / VtParser\nUTF-8 char + SGR 256\n(MAX_LINE_BYTES=2048)"]
    B --> C{"draw_styled_char_clipped\n(atlas.rs)"}
    C -- "Box Drawing\n(─ │ ╭ … ╯)" --> D["draw_box_drawing_char_clipped"]
    C -- "Block Elements\n(U+2580..=U+2595)" --> E["block_glyphs.rs (NEU)\ndraw_block_element_char_clipped\n0 B Atlas-RAM · 0 ms Prebake"]
    C -- "Text-Glyphen" --> F["RG8Unorm GlyphAtlas\n(106 JetBrains Mono Splines)"]
    D --> G["SpriteOverlaySurface\n120 Hz · Smooth-Scroll-Clip"]
    E --> G
    F --> G
```

---

## 3. Detailentwurf & Betroffene Komponenten

### 3.1 Prozeduraler Block-Element-Renderer (`crates/kernel/src/graphics/block_glyphs.rs`)

Statt Block-Zeichen als Vektor-Konturen in `jetbrains_mono_data.rs` einzubacken (was Atlas-Slots,
Boot-Prebake-Zeit auf `A1181`/`A1425` und SSAA-Kantenfugen zwischen benachbarten Balkenzellen erzeugen würde),
werden sie analog zu `draw_box_drawing_char_clipped` direkt im Zellraster (`cell_w × cell_h`: `12×26`,
`24×52`, `10×22`, `20×44 px`) gerendert. Um
[`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs) (`1.159 LOC`, vgl. `[TD-12]`)
nicht weiter zu vergrößern, entsteht ein eigenes, vollständig host-testbares Teilmodul
`crates/kernel/src/graphics/block_glyphs.rs` (`~120 LOC`):

- **Unterstützte Unicode-Codepoints (`is_block_element_char(ch: char) -> bool`):**
  - **Horizontale Achtel-Blöcke (linksbündig, `bootchart`-Kern):**
    - `'█'` (`U+2588`, `8/8` Full Block), `'▉'` (`U+2589`, `7/8`), `'▊'` (`U+258A`, `6/8`), `'▋'` (`U+258B`,
      `5/8`), `'▌'` (`U+258C`, `4/8`), `'▍'` (`U+258D`, `3/8`), `'▎'` (`U+258E`, `2/8`), `'▏'` (`U+258F`,
      `1/8`).
    - Füllbreite in Pixeln: `fill_w = ((cell_w * k + 4) / 8).clamp(1, cell_w)` für `k = 1..=7`, `cell_w` für
      `k = 8`.
  - **Rechtsbündige Kanten (für exakte Phasen-Startpositionen):**
    - `'▐'` (`U+2590`, Right Half) und `'▕'` (`U+2595`, Right One Eighth).
  - **Schattierungs-Blöcke (für den unbefüllten Balken-Track statt `'.'`):**
    - `'░'` (`U+2591`, Light Shade = `25 %` Foreground-Alpha auf dem Smoked-Glass-Hintergrund),
    - `'▒'` (`U+2592`, Medium Shade = `50 %` Alpha),
    - `'▓'` (`U+2593`, Dark Shade = `75 %` Alpha).
  - **Vertikale Achtel-Blöcke (leichtgewichtiger Bonus für künftige `watch`-Sparklines & M13 `FeTerm` /
    `#26`):**
    - `'▁'`..`'▇'` (`U+2581..=U+2587`, `1/8..7/8` von unten) sowie `'▀'` (`U+2580`, Upper Half).
- **Render-Invarianten (`draw_block_element_char_clipped`):**
  - Respektiert `[clip_y_min..clip_y_max)` und vorzeichenbehaftetes `start_y: i32` für fließendes
    `120-Hz`-Subpixel-Smooth-Scrolling.
  - Schützt gegen zufällige Treffer auf `SPRITE_DEFAULT_COLOR_KEY` (`if packed == key_rgb { packed ^= 1; }`).
  - Flache, konturscharfe Füllung ohne 3D-Impasto (auch bei `bold == true`), damit angrenzende Zellen ohne
    sichtbare Naht verschmelzen.
- **Integration in [`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs):**
  - In `GlyphAtlas::draw_text` und `GlyphAtlas::draw_styled_char_clipped` direkt nach
    `draw_box_drawing_char_clipped` einhängen (`0` zusätzliche Zweige im ASCII-Text-Hotpath erst nach
    `ch >= '\u{2500}'`-Prüfung).

### 3.2 `bootchart`-Balkenberechnung in Sub-Cell-Präzision (`coreutils` & `kernel`)

- **Betroffene Dateien:**
  - [`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs) (`applet_bootchart`, produktiver
    Ring-3-Befehl).
  - [`crates/kernel/src/shell/bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs) (`format_bootchart`,
    Host-Referenz & Unit-Tests).
- **Sub-Cell-Balkenalgorithmus (`40` Zellen × `8` Sub-Steps = `320` Stufen):**
  - Skaliere `prev_ms` und `ms` auf `sub_total = BAR_W * 8` (`320`):
    - `start_sub = ((prev_ms.min(ms) as u128 * 320) / max_ms as u128) as usize`
    - `end_sub = ((ms as u128 * 320) / max_ms as u128).min(320) as usize`
    - Garantiere mindestens `1` Sub-Step Sichtbarkeit
      (`end_sub = end_sub.max(start_sub.saturating_add(1)).min(320)`), sodass selbst `1–5 ms`-Phasen als
      feiner `▏`-Strich statt eines vollen `#`-Blocks dargestellt werden.
  - Für jede der `40` Zellen (`cell = 0..40`, Bereich `[c0..c1)` mit `c0 = cell * 8`, `c1 = c0 + 8`):
    - Kein Überlapp (`end_sub <= c0 || start_sub >= c1`): `'░'` (Track-Farbe `\x1b[38;5;240m`).
    - Voll gefüllt (`start_sub <= c0 && end_sub >= c1`): `'█'` (Phasenfarbe).
    - Teilweise am Balkenende (`start_sub <= c0 && end_sub < c1`): linksbündiger Achtel-Block
      `['▏', '▎', '▍', '▌', '▋', '▊', '▉'][rem - 1]`.
    - Teilweise am Balkenanfang (`start_sub > c0`): sauberer Quantisierungs-Start auf Zellgrenze oder `'▐'`
      bei `>= 4/8` Offset, damit Track und Balken ohne Hintergrund-Hack klar getrennt bleiben.
  - Rahmen links/rechts mit `'│'` (`U+2502`, bereits nahtlos in `draw_box_drawing_char_clipped` unterstützt)
    statt `[` / `]`.
- **Dauerabhängige ANSI-256-Farbcodierung (Flaschenhals-Highlight):**
  - `delta < 100 ms`: Cyan (`\x1b[38;5;81m`)
  - `100 ms <= delta < 250 ms`: Amber/Gold (`\x1b[38;5;221m`)
  - `delta >= 250 ms`: Kupfer/Ember (`\x1b[38;5;208m`)
  - Track (`'░'`): Gedimmtes Grau (`\x1b[38;5;240m`)
- **CLI-Option `--ascii`:**
  - `bootchart` (Default): Unicode-Block-Glyphen + ANSI-Farbstufen.
  - `bootchart --ascii`: Klassisches `[...#####...]` für reine ASCII-Pipelines
    (`bootchart --ascii > /mnt/data/bootchart.txt`, konsistent mit dem automatischen ASCII-Boot-Log in
    `[UX-12]` / `#58`).
- **Speicher- & Zeilenbudget:**
  - Sichtbare Breite bleibt strikt `<= 94` Spalten (`chars().count()` ohne ANSI-Sequenzen).
  - In `applet_bootchart` (`crates/coreutils/src/main.rs`) bleibt der Pufferbedarf pro Zeile (`~190 B` UTF-8 +
    SGR) sicher innerhalb von `BufWriter::<512>` und im `16-KiB`-Kernel-Stack-Budget (`0 B` Zusatz-Stack im
    Kernel).

---

## 4. Verifikations- & Abnahmekriterien

- **Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
  - `block_glyphs::tests`: Pixelgenaue Coverage-Prüfung für alle `U+2580..=U+2595`-Zeichen über alle 4
    Atlas-Geometrien (`12×26`, `24×52`, `10×22`, `20×44 px`), vertikales Clipping (`clip_y_min..clip_y_max`),
    `SPRITE_DEFAULT_COLOR_KEY`-Schutz und `false`-Rückgabe für normale Textzeichen.
  - `shell::bootchart::tests`:
    - Block-Modus erzeugt ausschließlich gültige Block-Glyphen (`░`, `█`, `▏..▉`, `▐`), enthält keine `#`/`.`
      im Balken und bleibt strikt `<= 94` sichtbare Spalten breit.
    - Sub-Cell-Test: Eine kurze Phase (`5 ms` bei `2000 ms` Gesamtzeit) rendert als schmaler Teilblock (`▏`)
      statt als voller Block (`█`).
    - `--ascii`-Modus liefert rückwärtskompatibel das klassische `[...###...]`-Format.
- **Clippy, Stack & Build (`make test && make clippy && make esp-release`):**
  - `cargo clippy -p ferrum-kernel --lib -- -D warnings` und `cargo clippy -p ferrum-coreutils` ohne
    Warnungen.
  - `python3 scripts/check-stack-sizes.py`: alle Funktionen `<= 2.048 B`, `kernel_main <= 1.536 B`.
- **QEMU/OVMF-Smoke (`make test-qemu-smoke`):**
  - Interaktiver `bootchart`- und `bootchart --ascii`-Aufruf über Ring-3-`coreutils.elf` ohne Fault oder
    Zeilenumbruch-Überlauf; optional visuelle Screenshot-Kontrolle (`screendump`) der nahtlosen Block-Balken
    im „Forge Glass“-Panel.
- **Echte MacBook-Hardware (`A1181`–`A1502`):**
  - Visuelle Prüfung auf Non-Retina (`A1181`/`A1278`, `12×26 px`) und Retina (`A1425`/`A1502`, `24×52 px`)
    inklusive `Cmd+A`-Fullscreen (`20×44 px`) und `Shift+↑/↓`-Smooth-Scrolling ohne Kantenfugen.
