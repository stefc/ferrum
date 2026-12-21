# Plan: Nutzung des Kernel-Heaps (`alloc`) in der „Forge Glass“-Terminalkonsole

**Kontext:** Mit Abschluss von **Milestone 4** (`crates/kernel/src/mm/`: Linux-Zoned-Buddy `DMA32`/`Normal`, 4-Level-Paging mit `IA32_PAT` `WC`, `W^X`, SLUB-Heap `#[global_allocator]` über 11 Größenklassen `8..2048 B` + Direct-Buddy bis `4 MiB`) ist `alloc` (`Vec`, `VecDeque`, `String`, `Box`, `BTreeMap`, `format!`) ab Bootstep 7 (`mm::init`) im gesamten `ferrum-kernel` nutzbar.

Dieser Plan beschreibt die schrittweise Umstellung der **direkt profitierenden Konsolen-Komponenten** (TTY-Scrollback/History, Formatierungs-Puffer, Glyphen-Atlas sowie `FOOTER_BAND_BUF` & `SPRITE_OVERLAY_BUF` in `ZoneNormal` via `MAX_ORDER = 12`) auf den Kernel-Heap — ohne die Exception-Sicherheit (`IST1`) zu verletzen.

---

## 1. Leitplanken & bewusst statische Bereiche

| Bereich | Status | Begründung |
|---|---|---|
| **Scrollback & History (`tty/`)** | **Umbau auf Heap** | Kleine, dynamische `SLUB`-Allokationen (`16 B .. 512 B`, $O(1)$, ~51 ns/op) – ideal für beliebig lange Zeilen & wachsenden Scrollback. |
| **Formatierungs-Puffer (`shell_cmd.rs`, `diag.rs`)** | **Umbau auf Heap** | Eliminiert fixe `CmdBuf<1024>`/`LineBuf<48>`-Abschneider und duplizierte Stack-Writer. |
| **Glyphen-Atlas (`graphics/atlas.rs`)** | **Umbau auf Heap (`ZoneNormal`)** | `512 KiB` (A1278, Order 7) bzw. `2 MiB` (Retina A1425/A1502, Order 9). Bereitet On-Demand-Unicode-/Nerd-Font-Slots (M12/M13) vor. |
| **`FOOTER_BAND_BUF`** | **Umbau auf Heap (`ZoneNormal`)** | `188 KiB` (A1278, Order 6) bzw. `675 KiB` (Retina, Order 8). Einmalige Allokation beim Start, weiterhin `0` Allokationen im `10-Hz`-Footer-Loop. |
| **`SPRITE_OVERLAY_BUF`** | **Umbau auf Heap (`ZoneNormal`)** | `3,38 MiB` (A1278, Order 10 = `4 MiB`) bzw. `13,51 MiB` (Retina A1425/A1502, **Order 12 = `16 MiB`**). Erfordert Anhebung von `MAX_ORDER` von `10` auf `12` in [`buddy.rs`](../crates/kernel/src/mm/buddy.rs). |
| **`CURSOR_PLANE_BUF` (`256 KiB`)** | **Bleibt `.bss`** | Muss lock- und heap-frei im Exception-/Panic-Handler ([panic.rs](../crates/kernel/src/panic.rs), `IST1`) erreichbar bleiben. |
| **Exception-/Panic-Pfad (`panic.rs`)** | **Strikt heap-frei** | Vermeidet Deadlocks bei einem Crash während eines gehaltenen `SLUB_ALLOC`-/`BUDDY_ALLOC`-Locks. |

### Auswirkung auf `.bss` & `.data`

| Kernel | `.data` aktuell | `.bss` aktuell | `.bss` nach Umbau | Einsparung |
|---|---:|---:|---:|---:|
| **`a1278-kernel.img`** (`1280×800`) | `8 KiB` | **`4,45 MiB`** | **`~370 KiB`** | **−92 %** |
| **`a1425-kernel.img`** (`2560×1600`) | `8 KiB` | **`16,54 MiB`** | **`~370 KiB`** | **−98 %** |
| **`a1502-kernel.img`** (`2560×1600`) | `8 KiB` | **`16,54 MiB`** | **`~370 KiB`** | **−98 %** |

*(In `.bss` verbleiben lediglich: `CURSOR_PLANE_BUF` `256 KiB` + Kernel-Stack `64 KiB` + `4 KiB` Guard + `IST1`-Stack `32 KiB` + `ROW_SCRATCH_BUF` `10 KiB` + `IDT` `4 KiB`. Außerdem schrumpft `.data` auf Disk, da `TTY_SERVER` `5.648 B` durch `echo: true` dort lag.)*

---

## 2. Schritt 1 – Dynamischer Scrollback & History im TTY-Backend (`crates/kernel/src/tty/`)

### Ist-Zustand
- [`TtySessionServer`](../crates/kernel/src/tty/mod.rs): fester Byte-Ring `log_ring: [u8; 4096]` (`4 KiB`, keine Zeilenstruktur, verliert ältere Boot-/Diagnosemeldungen).
- [`LineDiscipline`](../crates/kernel/src/tty/ldisc.rs): fixe `line_buf: [u8; 128]` und `history: [[u8; 128]; 8]` (max. 8 Befehle à 128 Bytes).
- [`main.rs`](../crates/kernel/src/main.rs): `tty_srv.push_log_str("[KERNEL] GDT/TSS(IST1)/IDT aktiv\n")` läuft aktuell **vor** `mm::init()`.

### Ziel-Design
1. **Reihenfolge in [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs):**
   - `TtySessionServer::new()` bleibt eine `const fn` mit **leeren** `VecDeque::new()` / `Vec::new()` / `String::new()` (0 Bytes Heap-Allokation zur Compile-Zeit!).
   - Das erste `tty_srv.push_log_str("[KERNEL] GDT/TSS(IST1)/IDT aktiv\n")` wird **direkt hinter `mm::init(...)`** verschoben, sodass jeder Allokationspfad im TTY garantiert nach aktiviertem SLUB-Heap läuft.
2. **`TtySessionServer` ([`crates/kernel/src/tty/mod.rs`](../crates/kernel/src/tty/mod.rs)):**
   - Ersetzt `log_ring: [u8; 4096]` durch einen zeilenorientierten Scrollback-Speicher mit konfigurierbarem Deckel (OOM-Schutz für langlebige Sessions):
     ```rust
     pub const DEFAULT_MAX_SCROLLBACK_LINES: usize = 512;

     pub struct TtySessionServer {
         pub ldisc: LineDiscipline,
         pub vt: VtParser,
         scrollback: VecDeque<String>,
         current_line: String,
         max_scrollback_lines: usize,
         total_bytes: usize,
         pub generation: u64,
     }
     ```
   - `push_log_str(&mut self, s: &str)` füllt `current_line` und schiebt abgeschlossene Zeilen (`\n`) in `scrollback`; überschreitet `scrollback.len()` das Limit (`512`), wird die älteste Zeile per `pop_front()` freigegeben (der SLUB-Speicher wandert sofort zurück in die Größenklassen-Freelists).
   - Neue Read-Only-Methoden für spätere sichtbare Scrollback-Views (M12/M13) und KPIs: `line_count(&self) -> usize`, `iter_recent_lines(&self, count: usize)`, `buffered_bytes(&self) -> usize`.
   - `clear_scrollback(&mut self)` (für `clear` / `Ctrl+L`).
3. **`LineDiscipline` ([`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs)):**
   - Ersetzt `line_buf: [u8; 128]` durch `line_buf: Vec<u8>` (mit weichem Sicherheitslimit `MAX_LINE_BYTES = 1024`, damit fehlerhafte UART-Ströme nicht unbegrenzt RAM fressen).
   - Ersetzt `history: [[u8; 128]; 8]` durch `history: VecDeque<String>` (Standard-Limit `MAX_HISTORY = 64` Einträge, **vermeidet doppelte direkte Wiederholung** des zuletzt abgeschickten Befehls).
   - `history_prev(&mut self)` / `history_next(&mut self)` vorbereiten für Pfeiltasten-Navigation (`↑`/`↓`) ab USB-HID (M7) oder ANSI-Sequenzen über `COM1`.
   - Bestehendes `rx_ring: [u8; 256]` bleibt bewusst statisch als fester Ringpuffer (zero-alloc ISR-/Polling-tauglich für zukünftige IRQ-getriebene Eingaben).

### Erwartete KPI-Wirkung
- Sichtbare Bewegung im `SLUB`-Heap statt `used=0 B`: typ. `1–4 KiB` live belegt (Boot-Logs + History), demonstriert die **Größenklassen `32–256 B`** im `heap`-Befehl sofort praxisnah.

---

## 3. Schritt 2 – `String` / `format!` statt fixer Puffer (`shell_cmd.rs` & `diag.rs`)

### Ist-Zustand
- [`shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs): eigener `struct CmdBuf<const N: usize>` (`1024 B` auf dem Stack), verwirft alles stillschweigend nach 1.024 Bytes.
- [`diag.rs`](../crates/kernel/src/graphics/diag.rs): eigener `struct LineBuf<const N: usize>` (`48 B` auf dem Stack) für jede KV-Zeile der Split-Cards.
- [`main.rs`](../crates/kernel/src/main.rs): `StackBuf<N>` bleibt dort, wo vor `mm::init()` geloggt wird; **nach** `mm::init()` ist `alloc::format!` nutzbar.

### Ziel-Design
1. **`shell_cmd.rs` ([`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)):**
   - Entfernt `CmdBuf<N>` vollständig.
   - `execute_command` baut seine Ausgabe in `let mut out = String::new();` (`writeln!(out, ...)` bzw. `format!(...)`) auf — **keine stille Trunkierung** bei wachsenden Befehlen (`mem --top`, `heap`, spätere `lspci`-/GPT-/FAT32-Listings in M6–M9!).
   - Optionaler Parameter `tty_srv: &mut TtySessionServer`: Spiegelt jede Shell-Ausgabe zusätzlich direkt in den neuen Heap-Scrollback, damit Ausgaben später nahtlos in der „Forge Glass“-Konsole angezeigt werden können.
   - Neuer Unterbefehl **`tty`** erweitert: meldet jetzt live `scrollback_lines`, `scrollback_bytes` und `history_count`.
2. **`diag.rs` ([`crates/kernel/src/graphics/diag.rs`](../crates/kernel/src/graphics/diag.rs)):**
   - Entfernt `LineBuf<N>` aus `render_split_cards` und nutzt `alloc::format!` für die dynamischen Zeilen.
   - `fmt_u64_commas` bleibt unverändert **heap-frei** (wird auch im 10-Hz-Footer [`footer.rs`](../crates/kernel/src/graphics/footer.rs) aufgerufen, um im `10-Hz`-Hotpath keine unnötige Heap-Aktivität zu erzeugen!).
3. **Bewusster Grundsatz für [`footer.rs`](../crates/kernel/src/graphics/footer.rs):**
   - Im `10-Hz`-Telemetrie-Footer bleiben `FooterBuf` und `fmt_u64_commas` vorerst bewusst auf dem Stack (`0` Heap-Allokationen pro Frame, stabile `~1 ms`-Framezeit).

---

## 4. Schritt 3 – Heap-backed & erweiterbarer Glyphen-Atlas (`crates/kernel/src/graphics/atlas.rs`)

### Ist-Zustand
- `GLYPH_ATLAS` liegt in [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs) als statisches `static mut` in `.bss`:
  - **A1278** (`512×512 × 2 B`): **`512 KiB`** (`544` Slots, aktuell `190` ASCII-Slots belegt, `354` frei).
  - **A1425 / A1502 Retina** (`1024×1024 × 2 B`): **`2 MiB`** (`648` Slots, aktuell `190` ASCII-Slots belegt, `458` frei).
- `GlyphAtlas::new()` erfordert `#[allow(clippy::large_unopt_stack_frames)]`, weil Rust beim Erzeugen potenziell große Stack-Temporaries anlegt.

### Ziel-Design
1. **Auslagerung von `data` auf den Kernel-Heap (Direct-Buddy):**
   - `GlyphAtlas` hält die Texturdaten statt als Inline-Array als heap-allozierten `Box<[[u8; 2]]>` (bzw. `Vec<[u8; 2]>` mit exakt `ATLAS_W * ATLAS_H` Einträgen, nach `mm::init()` einmalig über `alloc::vec![[0u8, 0u8]; ATLAS_W * ATLAS_H]` angelegt):
     - A1278 (`512 KiB`): **Buddy Order 7** (`128` Seiten, sauber unter `4 MiB`!).
     - A1425 / A1502 (`2 MiB`): **Buddy Order 9** (`512` Seiten, sauber unter `4 MiB`!).
   - `GlyphAtlas::new()` bleibt eine winzige `const fn` ohne `large_unopt_stack_frames`.
   - `cov_tmp` und `dist_tmp` in `bake_ascii_with_pump` werden temporär als `Vec<u8>` alloziert und nach dem Backen direkt wieder freigegeben (`drop`).
   - Vorteil für **8-/16-GiB-MacBooks (A1278/A1425/A1502)**: Der Atlas landet automatisch in **`ZoneNormal` (`>= 4 GiB`)** und entlastet sowohl die `.bss`-Größe des Kernels als auch den wertvollen `< 4 GiB`-`DMA32`-Speicher!
2. **Dynamisches Slot-Caching für Nicht-ASCII-Glyphen (Vorbereitung M12/M13):**
   - Slots `0..190` bleiben fest für ASCII Regular (`0..95`) & Bold (`95..190`) reserviert (`O(1)`-Index ohne Lookup).
   - Die verbleibenden freien Slots (`354` auf A1278 / `458` auf Retina) werden über ein schlankes `BTreeMap<(char, bool), usize>` (Key = `(Zeichen, bold)`, Value = `slot_idx`) verwaltet:
     - `slot_for(&mut self, ch: char, bold: bool) -> usize` schlägt Nicht-ASCII-Zeichen (`ä`, `ö`, `ü`, `ß`, `°`, Box-Drawing, spätere Nerd-Font-Icons) nach und allokiert bei Bedarf den nächsten freien Slot.
     - Ist eine Atlas-Seite voll, kann in M12/M13 entweder per LRU-Zähler verdrängt oder eine zweite `Vec<AtlasPage>`-Texturseite über den Heap angehängt werden (jede Seite ≤ `2 MiB`, also unbegrenzt skalierbar trotz `4-MiB`-Buddy-Limit!).

---

## 5. Schritt 4 – `FOOTER_BAND_BUF` & `SPRITE_OVERLAY_BUF` in `ZoneNormal` (`MAX_ORDER = 12`)

### Änderung am Buddy-Allocator ([`crates/kernel/src/mm/buddy.rs`](../crates/kernel/src/mm/buddy.rs))
- `MAX_ORDER` von **`10` (`4 MiB`)** auf **`12` (`16 MiB`)** erhöhen (`NUM_ORDERS = 13`).
- **Zonen-Invariante bleibt erhalten:** `DMA32_LIMIT_PFN = 1_048_576` ist exakt durch `1 << 12 = 4096` teilbar (`1_048_576 % 4096 == 0`), sodass kein Buddy-Pair die `4-GiB`-Grenze überschreitet.
- Im `mem`-Shell-Befehl ([`shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)) werden automatisch `O0..O12` ausgegeben.

### Auslagerung der Grafik-Puffer ([`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs))
- **`SPRITE_OVERLAY_BUF`** (`3,38 MiB` A1278 / `13,51 MiB` Retina):
  - Einmalige Allokation in Phase C über `BUDDY_ALLOC` / `Box<[u32]>` mit **`ZonePolicy::NormalPreferred`** (bevorzugt `>= 4 GiB`, automatischer Fallback auf `ZoneDma32`).
  - **Wichtig:** Ausrichtung auf `4096 B` (automatisch durch Direct-Buddy erfüllt; die `16-MiB`-Order liefert sogar `16-MiB`-Alignment!).
  - Volle native Retina-Schärfe (`2432×1456`) bleibt zu **100 % erhalten**.
- **`FOOTER_BAND_BUF`** (`188 KiB` A1278 / `675 KiB` Retina):
  - Einmalig zusammen mit dem Sprite-Puffer per `alloc::vec![0u32; ...]` in `ZoneNormal` alloziert (`0` Allokationen im `10-Hz`-Footer-Loop).

---

## 6. Minimale Speicherausstattung (keine 9 GB nötig!)

Da der Buddy-Allocator mit **`ZonePolicy::NormalPreferred`** arbeitet, wird `ZoneNormal` (`>= 4 GiB`) **automatisch bevorzugt**, sobald RAM oberhalb von `4 GiB` existiert — auf Systemen mit weniger RAM fällt er **transparent auf `ZoneDma32` (`< 4 GiB`)** zurück.

| Komponente | Non-Retina (`1280×800`, A1278 / QEMU) | Retina (`2560×1600`, A1425 / A1502) |
|---|---:|---:|
| Kernel (`text` + `data` + `.bss`) | `~0,75 MiB` | `~0,75 MiB` |
| Buddy-State-Bitmap + 4-Level-Paging (`2M`) | `~0,15 – 0,85 MiB` | `~0,35 – 0,85 MiB` |
| Bootloader-Handoff (`backbuffer`, Sprites, Caches, HDA) | `~12 MiB` *(Peak beim Init ~`16 MiB`)* | `~45 MiB` *(Peak beim Init ~`60 MiB`)* |
| `SPRITE_OVERLAY_BUF` (`ZoneNormal` → Fallback `DMA32`) | `4 MiB` *(Order 10 für `3,38 MiB`)* | `16 MiB` *(Order 12 für `13,51 MiB`)* |
| `GLYPH_ATLAS` (`ZoneNormal` → Fallback `DMA32`) | `512 KiB` *(Order 7)* | `2 MiB` *(Order 9)* |
| `FOOTER_BAND_BUF` (`ZoneNormal` → Fallback `DMA32`) | `256 KiB` *(Order 6 für `188 KiB`)* | `1 MiB` *(Order 8 für `675 KiB`)* |
| `TTY_SERVER` Scrollback + `SLUB`-Reserve-Slabs | `~0,25 – 1 MiB` | `~0,25 – 1 MiB` |
| **Realer RAM-Bedarf ϜerrumΩΣ (netto)** | **`~18 – 22 MiB`** | **`~65 – 80 MiB`** |
| **Firmware-Reservation (UEFI/ACPI/MMIO, typ.)** | `~60 MiB` | `~60 – 120 MiB` |
| **Empfohlenes Minimum (QEMU / Hardware)** | **`512 MiB`** *(technisch ab `~128 MiB`)* | **`1 GiB`** *(MacBooks ab Werk `>= 4–8 GiB`)* |

- **Ergebnis:** **Es werden keine 9 GB RAM benötigt.** Selbst mit **`512 MiB` in QEMU** stehen nach Abzug der UEFI-Reservation ~`449 MiB` frei (inkl. zusammenhängender `16-MiB`-Blöcke für Retina-Sprites).
- **Wann `ZoneNormal` (`>= 4 GiB`) aktiv greift:** Erst ab **> 4 GiB RAM** (z. B. QEMU `-m 6144M`, **A1425** `8 GiB`, **A1278** `16 GiB`, **A1502** `16 GiB`). Auf einem hypothetischen 4-GiB-Gerät mit PCI-MMIO-Hole bei `2–3 GiB` liegt ein kleiner Teil `>= 4 GiB` in `ZoneNormal` (~`1–2 GiB`), der Rest in `DMA32` — `NormalPreferred` nutzt beides nahtlos aus.

---

## 7. Umsetzungsreihenfolge & Abhängigkeiten

```mermaid
flowchart LR
    S0["0. buddy.rs\nMAX_ORDER 10 -> 12\n(16-MiB-Blöcke)"] --> S1["1. main.rs\nErstes push_log_str\nhinter mm::init()"]
    S1 --> S2["2. tty/mod.rs & ldisc.rs\nVecDeque<String> Scrollback\n& dynamische History"]
    S2 --> S3["3. shell_cmd.rs & diag.rs\nString/format! statt\nCmdBuf / LineBuf"]
    S3 --> S4["4. graphics/atlas.rs\nVec<[u8;2]> Heap-Atlas\n+ BTreeMap Slot-Cache"]
    S4 --> S5["5. main.rs\nFOOTER_BAND_BUF &\nSPRITE_OVERLAY_BUF\nin ZoneNormal"]
    S5 --> S6["6. Tests & QEMU\n.bss ~370 KiB, heap, tty,\n512M & 6144M Check"]
```

---

## 8. Verifikationsplan

### Automatisierte Host- & Build-Tests
- `make fmt`, `make test`, `make clippy` (`-D warnings` über alle Crates, Feature-Profile & alle 3 Ziel-Kernel) sowie `make esp-release` / `make image-release`.
- `size target/kernels/*-kernel.img`: Prüfen, dass `.bss` auf **allen drei Kernels auf `~370 KiB`** sinkt und `.data` kleiner wird.
- **Neue/erweiterte Unit-Tests in `ferrum-kernel --lib`:**
  - `buddy::tests::splits_and_coalesces_up_to_order_12`: Prüft `MAX_ORDER = 12` (`16 MiB`) und Zonen-Grenze `DMA32_LIMIT_PFN % 4096 == 0`.
  - `tty::tests::scrollback_enforces_line_limit_and_clears`: Prüft `VecDeque`-Deckel (`pop_front`), Zeilenzählung, `OSC 7501`-State und `clear_scrollback()`.
  - `tty::ldisc::tests::dynamic_history_deduplicates_and_wraps`: Prüft dynamisches Zeilen-Editing > 128 B, History-Limit (`64`) und Duplikat-Vermeidung.
  - `graphics::atlas::tests::dynamic_slot_map_reserves_ascii_and_allocates_unicode` *(Host-testbar, sofern `slot_for`/Indexierung feature-unabhängig ausgegliedert wird)*.

### QEMU/OVMF-KVM-Prüfung
1. **`-m 512M`:** Prüfen, dass `ZoneDma32`-Fallback lückenlos greift, `SPRITE_OVERLAY_BUF` (`4 MiB` Order 10), `GLYPH_ATLAS` (`512 KiB`) und `FOOTER_BAND_BUF` (`256 KiB`) im `heap`-Befehl unter `large=` erscheinen, `SLUB` live belegte Scrollback-/History-Bytes (> `0 B`) anzeigt und `tty` die exakte Zeilenzahl meldet.
2. **`-m 6144M`:** Prüfen, dass alle großen Grafik-Puffer bevorzugt aus **`ZoneNormal` (`>= 4 GiB`)** alloziert werden (`NORM` sinkt entsprechend, `DMA32` bleibt weitgehend frei).
3. **`COM1`-Shell:** `help`, `tty`, `mem` (`O0..O12`), `heap`, `heap --bench`, `clear` testen und sicherstellen, dass `clear` den Scrollback-Puffer sauber freigibt (`allocated_bytes` sinkt wieder).
4. **Audio-Regression (`ICH9-HDA`):** Sicherstellen, dass `bake_ascii_with_pump` auf Heap-Atlas ohne Underruns/Stottern durchläuft.

### Echte Hardware (offen bis USB-Test)
- Auf **A1278** (`16 GiB`), **A1425** (`8 GiB` Retina, `16-MiB`-Order-12-Sprite in `ZoneNormal`) & **A1502** (`16 GiB` Retina, `ZoneNormal`) per `./scripts/update-usb-efi.sh` prüfen: konsistente Darstellung, Audio-One-Shot ohne Aussetzer und plausibler `SLUB`/`BUDDY`-Stand auf der rechten KPI-Split-Card.
