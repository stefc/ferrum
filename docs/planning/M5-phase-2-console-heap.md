# M5 – Phase 2: Console-Heap-Migration & `.bss`-Schrumpfung (`ZoneNormal`)

**Master-Plan:** [`docs/planning/M5.md`](planning/M5.md) · **Vorherige Phase:**
[`docs/M5-phase-1-hal-framebuf.md`](M5-phase-1-hal-framebuf.md) ·
**Nächste Phase:** [`docs/M5-phase-3-timezone-dst.md`](M5-phase-3-timezone-dst.md) **Ziel-Release:** `v0.6.0`
· **Voraussetzungen:** Phase 1
abgeschlossen (`ferrum-hal-framebuf` aktiv)

---

## 1. Zielsetzung & Motivation

Seit Milestone 4 besitzt `ferrum-kernel` einen vollständigen Zoned Binary Buddy Allocator
(`ZoneDma32 < 4 GiB`, `ZoneNormal >= 4 GiB`), 4-Level-Paging
und einen $O(1)$-SLUB-Heap (`#[global_allocator]`). Dennoch liegen die großen Grafik-Puffer
(`SPRITE_OVERLAY_BUF`, `GLYPH_ATLAS`, `FOOTER_BAND_BUF`)
aktuell noch statisch in `.bss` (`4,45 MiB` auf Non-Retina bzw. `16,54 MiB` auf Retina im unteren
`< 4 GiB`-Adressraum bei `0x0400_0000`), und das
TTY-/Shell-Subsystem arbeitet mit starren Mini-Arrays (`log_ring: [u8; 4096]`, `history: [[u8; 128]; 8]`,
`CmdBuf<1024>`).

Phase 2 stellt die Konsole und die Offscreen-Puffer gezielt auf den Kernel-Heap um:

1. **Kernel-`.bss` sinkt auf allen 4 Ziel-Kernels (`a1181`, `a1278`, `a1425`, `a1502`) auf `~370 KiB` (−92 %
   bis −98 %)**; auf 8-/16-GiB-MacBooks
   wandern `SPRITE_OVERLAY_BUF`, `GLYPH_ATLAS` und `FOOTER_BAND_BUF` automatisch in `ZoneNormal` (`>= 4 GiB`).
2. **Keine Ausgabe-Trunkierung mehr in `shell_cmd.rs`:** `String` / `alloc::format!` ersetzt `CmdBuf<1024>`,
   sodass die neuen mehrzeiligen M5-Befehle
   (`acpi`, `timer`, `mem`) beliebig lang ausgeben können.
3. **Echter Zeilen-Scrollback (`512` Zeilen) & Command-History (`64` Einträge)** im `TtySessionServer` /
   `LineDiscipline` sowie ein dynamischer
   `BTreeMap`-Slot-Cache im `GlyphAtlas` als Fundament für M12/M13.

---

## 2. Sicherheits- & Performance-Leitplanken

> [!CAUTION]
> **Crash- & `IST1`-Pfad bleibt zu 100 % heap- und lock-frei!**
> - `CURSOR_PLANE_BUF` (`256×256 × 4 B = 256 KiB`, 4-KiB-aligned) **muss statisch in `.bss` bleiben**, da
>   [`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs) im 2-Plane-Exception-Modus darauf zugreifen
>   kann, selbst wenn eine Exception mitten
>   in `SLUB_ALLOC` oder `BUDDY_ALLOC` auftrat.
> - `panic.rs` darf keinerlei `alloc`-Typen (`String`, `Vec`, `format!`) verwenden.

> [!IMPORTANT]
> **Zero-Alloc im 120-Hz-Render- und 10-Hz-Footer-Loop!**
> - `SPRITE_OVERLAY_BUF`, `FOOTER_BAND_BUF` und `GlyphAtlas` werden **genau einmal** beim Booten direkt nach
>   `mm::init()` alloziert.
> - Im `10-Hz`-Footer ([`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs))
>   bleiben `FooterBuf` und `fmt_u64_commas`
>   bewusst auf dem Stack (`0` Heap-Allokationen pro Frame, konstante Framezeit `~900 µs`).
> - `LineDiscipline::rx_ring: [u8; 256]` bleibt ein statischer Byte-Ring ohne Heap-Allokation (vorbereitet für
>   zukünftige IRQ-Eingaben).

---

## 3. Umsetzungsablauf & Abhängigkeiten

```mermaid
flowchart LR
    S1["1. buddy.rs\nMAX_ORDER 10 -> 12\n(bis 16 MiB am Stück)"] --> S2["2. tty/mod.rs & ldisc.rs\nVecDeque<String> Scrollback (512)\n& History (64)"]
    S2 --> S3["3. shell_cmd.rs & diag.rs\nString / format!\nstatt CmdBuf<1024> & LineBuf<48>"]
    S3 --> S4["4. graphics/atlas.rs\nHeap-Vec<[u8;2]> +\nBTreeMap Unicode-Slot-Cache"]
    S4 --> S5["5. main.rs\nInit-Reihenfolge nach mm::init()\nSprite + Footer in ZoneNormal"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Buddy-Allocator bis `16 MiB` (`Order 12`)

#### [MODIFY] [`crates/kernel/src/mm/buddy.rs`](../crates/kernel/src/mm/buddy.rs)
- Erhöht `MAX_ORDER` für Retina-`SPRITE_OVERLAY_BUF` (`2432 × 1456 × 4 B = 13,51 MiB` → benötigt Order `12` =
  `4096` Seiten = `16 MiB`):
  ```rust
  /// Maximale Buddy-Order (`12` => `16 MiB` zusammenhängend für Retina-Sprite-Planes).
  pub const MAX_ORDER: usize = 12;
  /// Anzahl der Order-Buckets (`0..=12`).
  pub const NUM_ORDERS: usize = MAX_ORDER + 1;
  ```
- **Compile-Time-Zonen-Assert ergänzen:**
  ```rust
  const _: () = assert!(DMA32_LIMIT_PFN as usize % (1usize << MAX_ORDER) == 0);
  ```
  (`1_048_576 % 4096 == 0` ist exakt erfüllt → kein `16-MiB`-Buddy-Block überschreitet jemals die
  `4-GiB`-Zonengrenze!).
- Prüfen aller Schleifen/Arrays in `buddy.rs` und `slub.rs`: Da `free_lists` und `BuddyZoneStats::free_blocks`
  bereits über `NUM_ORDERS`
  parametrisiert sind, wachsen sie automatisch von `11` auf `13` Einträge.

---

### 4.2 Dynamischer TTY-Scrollback & Command-History

#### [MODIFY] [`crates/kernel/src/tty/mod.rs`](../crates/kernel/src/tty/mod.rs)
- Einbindung von `use alloc::collections::VecDeque;` und `use alloc::string::String;`.
- Umbau von `TtySessionServer`:
  ```rust
  pub const DEFAULT_MAX_SCROLLBACK_LINES: usize = 512;

  pub struct TtySessionServer {
      pub ldisc: LineDiscipline,
      pub vt: VtParser,
      scrollback: VecDeque<String>,
      current_line: String,
      max_scrollback_lines: usize,
      buffered_bytes: usize,
      pub generation: u64,
  }
  ```
- `pub const fn new()-> Self` initialisiert `VecDeque::new()` und `String::new()` (**0 Heap-Allokationen zur
  Compile-Zeit**, landet nicht mehr als
  `4 KiB`-Block in `.data`!).
- `push_log_str(&mut self, s: &str)`:
  - Füttert `self.vt.feed(b)`.
  - Bei `VtEvent::Char(ch)`: hängt `ch as char` an `current_line` an (`buffered_bytes += 1`; Sicherheitsdeckel
    pro Zeile `2048 B`, bricht darüber
    automatisch um).
  - Bei `VtEvent::Newline`: verschiebt `core::mem::take(&mut self.current_line)` per `push_back` in
    `scrollback`; falls
    `scrollback.len() > self.max_scrollback_lines`, entfernt `pop_front()` die älteste Zeile und zieht deren
    Byte-Länge von `buffered_bytes` ab.
- Neue Inspektions- und Steuer-Methoden:
  - `pub fn line_count(&self)-> usize` (inkl. nicht-leerer `current_line`)
  - `pub fn buffered_bytes(&self)-> usize`
  - `pub fn iter_recent_lines(&self, max_count: usize)-> impl Iterator<Item = &str>`
  - `pub fn clear_scrollback(&mut self)` (`scrollback.clear()`, `current_line.clear()`, `buffered_bytes = 0`,
    `generation += 1`)

#### [MODIFY] [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs)
- Umbau von `LineDiscipline`:
  - `rx_ring: [u8; 256]` bleibt unverändert statisch!
  - `line_buf: Vec<u8>` (`pub const MAX_LINE_BYTES: usize = 1024`, `const fn new()` nutzt `Vec::new()`).
  - `last_ready_line: String` (hält die zuletzt abgeschlossene Zeile für `take_line(&mut self)-> &str`).
  - `history: VecDeque<String>` (`pub const MAX_HISTORY: usize = 64`), `history_cursor: Option<usize>`.
- Beim Abschicken einer nicht-leeren Zeile (`\r`/`\n`):
  - Falls `history.back().map(|s| s.as_str())!= Some(trimmed)`, wird die Zeile per `push_back` gespeichert
    (bei `len() > MAX_HISTORY` →
    `pop_front()`).
- Methoden für History-Inspektion und Navigation:
  - `pub fn history_len(&self)-> usize`
  - `pub fn iter_history(&self)-> impl Iterator<Item = &str>`
  - `pub fn history_prev(&mut self)-> Option<&str>` / `pub fn history_next(&mut self)-> Option<&str>`
    (bereitet Pfeiltasten `↑`/`↓` vor).

---

### 4.3 `String` / `format!` in `shell_cmd.rs` & `diag.rs`

#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)
- Löscht `struct CmdBuf<const N: usize>` vollständig.
- `execute_command` erhält zusätzlich `tty_srv: &mut TtySessionServer`, schreibt alle Antworten in
  `let mut out = String::with_capacity(256);`, gibt
  `out.as_str()` über `write_fn` auf `COM1` aus **und** protokolliert die Befehlsausgabe via
  `tty_srv.push_log_str(&out)` im Scrollback.
- Aktualisiert bestehende Befehle:
  - `mem`: Zeigt alle Buddy-Orders `O0..O12` (`4K..16M`) statt bisher `O0..O10`.
  - `tty`: Gibt `scrollback_lines`, `scrollback_bytes`, `max_lines=512`, `history_entries` (`max=64`) und
    `session_state` aus.
  - `history` (neuer Kurz-Befehl): Listet die letzten Befehle aus `tty_srv.ldisc.iter_history()` nummeriert
    auf.
  - `clear`: Ruft zusätzlich `tty_srv.clear_scrollback()` auf.

#### [MODIFY] [`crates/kernel/src/graphics/diag.rs`](../crates/kernel/src/graphics/diag.rs)
- Löscht `struct LineBuf<const N: usize>` in `render_split_cards` und nutzt `alloc::format!` für die
  Karten-Zeilen (keine 48-Zeichen-Trunkierung
  mehr).
- Behält `fmt_u64_commas` unverändert heap-frei bei.

---

### 4.4 Heap-backed `GlyphAtlas` mit dynamischem Slot-Cache

#### [MODIFY] [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs)
- Konstanten ergänzen:
  ```rust
  pub const TOTAL_ROWS: usize = ATLAS_H / SLOT_H;
  pub const MAX_SLOTS: usize = SLOTS_PER_ROW * TOTAL_ROWS; // 544 (Non-Retina) bzw. 648 (Retina)
  pub const DYNAMIC_SLOT_START: usize = ASCII_COUNT * 2;   // 190
  ```
- Neue Struktur ohne `.bss`-Großarray und ohne `#[allow(clippy::large_unopt_stack_frames)]`:
  ```rust
  pub struct GlyphAtlas {
      pub data: Vec<[u8; 2]>,
      dynamic_slots: BTreeMap<(char, bool), usize>,
      next_dynamic_slot: usize,
      pub initialized: bool,
  }
  ```
- `pub const fn empty()-> Self`: Erzeugt leeren `Vec::new()` + `BTreeMap::new()`
  (`next_dynamic_slot = DYNAMIC_SLOT_START`).
- `#[inline(never)] pub fn allocate_storage(&mut self)-> bool`: Alloziert nach `mm::init()` einmalig
  `self.data = alloc::vec![[0u8, 0u8]; ATLAS_W * ATLAS_H];` (landet via Direct-Buddy automatisch in
  `ZoneNormal`: `512 KiB` Order 7 auf A1181/A1278,
  `2 MiB` Order 9 auf A1425/A1502).
- `bake_ascii_with_pump`: Alloziert die temporären Raster-Puffer `cov_tmp` und `dist_tmp` als kurze
  Heap-`Vec<u8>` (schont den 64-KiB-Kernel-Stack)
  und gibt sie am Funktionsende sofort frei.
- `pub fn lookup_or_reserve_slot(&mut self, ch: char, bold: bool)-> Option<usize>`:
  - ASCII `0x20..=0x7E`: weiterhin $O(1)$ direkt `((ch as usize)- 0x20) + if bold { 95 } else { 0 }`.
  - Nicht-ASCII: Lookup in `dynamic_slots` oder Vergabe von `next_dynamic_slot` (solange `< MAX_SLOTS`).

---

### 4.5 Umbau der großen Grafik-Puffer & Init-Reihenfolge in `main.rs`

#### [MODIFY] [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)
- Entfernt die statischen `.bss`-Giganten:
  - `static mut SPRITE_OVERLAY_BUF` (`3,38 MiB` / `13,51 MiB`) → entfernt!
  - `static mut FOOTER_BAND_BUF` (`188 KiB` / `675 KiB`) → entfernt!
  - `static mut GLYPH_ATLAS` → nur noch kleiner Header (`~48 Bytes`), oder lokale Variable
    `let mut glyph_atlas = GlyphAtlas::empty();` in
    `kernel_main`!
- Behält `static mut CURSOR_PLANE_BUF` (`256 KiB`), `ROW_SCRATCH_BUF` (`10 KiB`), `IDT` (`4 KiB`) und die
  Kernel-/IST1-Stacks in `.bss`.
- **Neue Initialisierungsreihenfolge in `kernel_main`:**
  1. `arch::init_protection(...)` & `panic::register_context(...)` (früher Crash-Schutz sofort aktiv).
  2. Bootsteps 1–6 (Audio-/GOP-Handoff, NVRAM, RTC/Geo).
  3. Bootstep 7: `mm::init(boot_info, tsc_hz, gpu_info.bar0)` → Buddy (`MAX_ORDER = 12`), `PAT-WC`-Paging &
     SLUB-Heap aktiv!
  4. **Jetzt erst** `tty_srv.push_log_str("[KERNEL] GDT/TSS(IST1)/IDT & MM/SLUB aktiv\n")` + Protokollierung
     der Boot-Zusammenfassung in den neuen
     Heap-Scrollback.
  5. Einmalige Allokation der Phase-C-Puffer in `ZoneNormal` (`Fallback ZoneDma32`):
     - `glyph_atlas.allocate_storage()`
     - `let mut sprite_overlay_buf: Vec<u32> = alloc::vec![0u32; MAX_PANEL_STRIDE * MAX_PANEL_H];` (oder exakt
       `panel_stride_px * panel_h` zur
       Laufzeit berechnet – spart auf kleineren Auflösungen wie `1024×768` in QEMU noch mehr RAM!)
     - `let mut footer_band_buf: Vec<u32> = alloc::vec![0u32; FOOTER_MAX_PIXELS];`
- Beachtung der `AGENTS.md`-Invariante: Einmalige Allokations-/Setup-Helfer mit `#[inline(never)]` aus
  `kernel_main` heraushalten, damit der
  32-KiB-L1I-Cache sauber bleibt.

---

## 5. Verifikationsplan für Phase 2

1. **Neue Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
   - `mm::buddy::tests::splits_and_coalesces_order_12_16mib`: Alloziert und verschmilzt Blöcke bis Order `12`
     (`4096` Seiten) und prüft die
     `4-GiB`-Zonengrenze.
   - `tty::tests::scrollback_caps_at_512_lines_and_clears`: Schreibt 600 Zeilen, prüft `line_count() == 512`,
     älteste Zeile `== "line 88"`,
     `clear_scrollback()` → `0`.
   - `tty::ldisc::tests::history_deduplicates_and_caps_at_64`: Prüft lange Zeilen (`> 128 B`),
     Duplikat-Unterdrückung und Ring-Cap bei `64`.
   - `graphics::atlas::tests::dynamic_slot_allocation_preserves_ascii_fastpath`: Prüft `0..190` für ASCII und
     dynamische Vergabe ab Slot `190` für
     Unicode-Zeichen.
2. **`.bss`-Größenprüfung über alle 4 Release-Kernels:**
   ```bash
   make kernels-release
   size target/x86_64-unknown-none-*/release/ferrum-kernel
   ```
   - **Abnahmekriterium:** `bss` liegt bei `kernel.a1181`, `kernel.a1278`, `kernel.a1425` und `kernel.a1502`
     jeweils unter **`420_000` Bytes
     (`~370 KiB`)**.
3. **QEMU-Tests mit `-m 512M` (`ZoneDma32`-Fallback) & `-m 6144M` (`ZoneNormal`):**
   - In `-m 6144M` über `COM1` `mem` und `heap` ausführen: `NORM` zeigt die belegten Großblöcke (`Sprite` +
     `Atlas` + `Footer`), während `DMA32`
     nahezu vollständig frei bleibt; `SLUB` zeigt `allocated_bytes > 0` durch den echten Boot-Scrollback.
   - `tty` und `history` über `COM1` testen, danach `clear` ausführen und in `heap` prüfen, dass die
     Scrollback-Strings sauber an SLUB zurückgegeben
     wurden.
