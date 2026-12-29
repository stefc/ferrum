# Milestone M13 – Phase 3: `[TD-34]`-Cleanup (`#57`, `#41`), Dynamischer LRU-`FgfGlyphCache` & Prozedurale Block-Glyphen (`#59`)

## 1. Zielsetzung

Bereinigt die verwaisten Sprint-3-Altlasten und öffnet die Grafik-/TTY-Datenstrukturen des Kernels für
Host-`--lib`-Tests (`[TD-34]` [#57](https://github.com/stefc/ferrum/issues/57) & `[TD-14]`
[#41](https://github.com/stefc/ferrum/issues/41)), ersetzt das statisch eingebackene `106`-Glyphen-Array durch
einen dynamischen, `AP1`-beschleunigten **On-Demand-LRU-`FgfGlyphCache`** über **`jetbrains-mono.fgf`**
(Primär) und **`boot.fgf`** (Fallback) und ergänzt den prozeduralen `0-B`-Zell-Renderer für
Unicode-Block-Glyphen samt `320`-Stufen-`bootchart` (`[UX-13]`
[#59](https://github.com/stefc/ferrum/issues/59)).

## 2. Betroffene Crates & Dateien

- **Rückbau verwaister Stubs & Lint-Bereinigung (`[TD-34]` `#57`, `[TD-14]` `#41`):**
  - Entfernen von `crates/kernel/src/audio/mod.rs` (`94 LOC`), `crates/kernel/src/terminal/mod.rs` (`7 LOC`)
    und der ungenutzten Funktion `crates/kernel/src/lib.rs::init`.
  - Abbau pauschaler `#![allow(dead_code)]`- und `#[allow(clippy::too_many_arguments)]`-Attribute in
    `crates/kernel/src/{lib.rs,main.rs}`, `crates/kernel/src/tty/*` und `crates/kernel/src/hud/*` zugunsten
    präziser `#[cfg_attr(not(...), allow(...))]`-Gates und kompakter Parameter-Structs.
  - Herauslösen der reinen Atlas-/Cache- und Session-Datenstrukturen aus `target_os = "none"`-Sperren, sodass
    `cargo test -p ferrum-kernel --lib` und `cargo clippy -p ferrum-kernel --lib -- -D warnings` die neue
    Font-/Terminal-Logik direkt auf dem Host prüfen.
- **`crates/kernel/src/graphics/{fgf_cache.rs,atlas.rs}` & `crates/kernel/src/media_worker.rs` (+ Entfall des
  statischen `jetbrains_mono_data.rs`):**
  - **`FgfFontSet`:** Übernimmt beim frühen Kernel-Start die aus `BootModuleTable` (`BOOT_MOD_FLAG_FONT`)
    übergebenen Bytes von `jetbrains-mono.fgf` und `boot.fgf` in den Kernel-Heap, validiert beide über
    `KernelFgfDecoder` (`Tier 2/3`) und implementiert die Fallback-Kette:
    1. `jetbrains-mono.fgf` (inkl. `EXT_KERN_LIGA`-Ligaturen, Nerd-Font-PUA-Icons, `EXT_COLR` und
       `2`-Zellen-Breite aus `EXT_METRICS`),
    2. `boot.fgf` (Fallback für Display-/Markenglyphen),
    3. Deterministische `.notdef`-Tofu-Box mit Hex-Mini-Indikator (niemals stiller Leerzeichen-Drop!).
  - **`FgfGlyphCache` (`alloc_zeroed`-initialisiert, Normal `15 pt` & Retina-Compact `13 pt`):**
    - Feste Fastpath-Slots `0..212` für `ASCII 0x20..=0x7E` + häufigste Umlaute/Prompt-Icons (`O(1)`
      Array-Index), parallel beim Booten auf **`AP1`** (`media_worker.rs`) vorgebacken.
    - Dynamischer LRU-Slot-Pool (`212..MAX_SLOTS`) mit offen adressierter Hash-Tabelle
      `(glyph_key, style_flags) -> slot_id` (`style_flags`: `Regular`, `Bold`, `Italic`, `BoldItalic`,
      `SubScale`, `WideRightHalf`) — **0 Heap-Allokationen** während des `120-Hz`-Frame-Renderings!
    - Respektiert Non-Retina (`A1181`/`A1278`: `EXT_HINT`-Stem-Snapping + flaches Bold ohne Impasto,
      Normalschnitt auch im Fullscreen) vs. Retina (`A1425`/`A1502`: `24×52` / `20×44` + Acryl-Meniskus).
- **`crates/kernel/src/graphics/block_glyphs.rs` (NEU) & `crates/coreutils/src/main.rs` (`[UX-13]` `#59`):**
  - Prozeduraler, nahtloser Pixel-Renderer für Unicode-Block-Elemente (`U+2580..=U+259F`: horizontale
    Achtelblöcke `▏..█`, vertikale Achtelblöcke `▁..▇`, `▀`, `▐`, `▕` sowie Alpha-Schattierungen `░` `25 %`,
    `▒` `50 %`, `▓` `75 %`) mit Subpixel-Scroll-Clipping und `SPRITE_DEFAULT_COLOR_KEY`-Schutz (`0 B`
    Atlas-RAM).
  - Upgrade von `bootchart` (`coreutils.elf` & `crates/kernel/src/shell/bootchart.rs`) auf `40 × 8 = 320`
    Sub-Cell-Stufen (`│░░████▋░│`), dauerabhängige ANSI-256-Farben (`< 100 ms` Cyan `81`, `100..249 ms` Amber
    `221`, `>= 250 ms` Ember `208`) und `bootchart --ascii`-Fallback (`<= 94` sichtbare Spalten).

## 3. Pflicht-Unit-Tests (`cargo test -p ferrum-kernel --lib`)

- `graphics::fgf_cache::tests::prebake_and_lru_eviction_preserve_hot_ascii_and_cache_pua_wide_glyphs`: Prüft
  `O(1)`-ASCII-Lookup, On-Demand-Rasterung von Nerd-Font-PUA-Icons (`1x` und `2x` Double-Width),
  `Italic`-Shear, Fallback `jetbrains-mono.fgf -> boot.fgf -> .notdef` sowie verlustfreie LRU-Verdrängung ohne
  Heap-Reallokation.
- `graphics::fgf_cache::tests::alloc_zeroed_cache_state_has_no_enum_niche_ub`: Prüft frisch genullten
  Cache-Speicher + `init_in_place()`.
- `graphics::block_glyphs::tests::renders_eighth_blocks_and_shades_across_all_four_metrics_without_colorkey_collision`:
  Prüft Pixel-Füllbreiten (`1/8..8/8`), Clipping und Color-Key-Vermeidung für `12×26`, `24×52`, `10×22` und
  `20×44`.
- `shell::bootchart::tests::formats_320_step_unicode_and_ascii_fallback_within_94_cols`: Prüft
  UTF-8-Zeichenbreite `<= 94` Spalten, Mindest-Sichtbarkeit (`▏`) für `1-ms`-Phasen und `--ascii`.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, featureloses
  `cargo clippy -p ferrum-kernel --lib -- -D warnings`, `make clippy`, `make image-release`
  (`check-stack-sizes.py`, `check-driver-isolation.py --strict` `total_ring0_hal_symbols == 0`,
  `check-isa-gates.py`) und `smoke-test-qemu.py` **`12/12 PASS`** (inkl. `bootchart` & `bootchart --ascii`).
