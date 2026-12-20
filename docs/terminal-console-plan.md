# Plan Kernel-Terminal-Konsole („Forge Glass“) & JetBrains-Mono-Spline-Engine (`ferrum-kernel` / M3-Abschluss)

**Kontext (vgl. [`docs/roadmap.md`](roadmap.md), [`docs/milestone-3-plan.md`](milestone-3-plan.md) & [`docs/grafik-optimierung-plan.md`](grafik-optimierung-plan.md)):**
In Milestone M3 (`v0.3.0`) laufen der modellspezifische ELF64-Handoff (`a1278`/`a1425`/`a1502`), `ExitBootServices()`, GDT/TSS (`IST1`)/IDT, der One-Shot-Audio-Handoff sowie die farbigen Exception-/Panic-Screens bereits vollständig. Nach Abschluss der Kernel-Bootstufen 7–15 und dem 1,5-s-Fade-Out (Phase B in [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)) verbleibt der Kernel aktuell im leeren Hintergrund-Loop (`tick_background_only`). Mit diesem Plan wird der letzte offene Punkt aus Sprint 3 – **Schrift-Rendering, Dual-Sink-Kernel-Logger und frühe Terminal-Konsole** – als wiederverwendbares Fundament für M4–M14 abgeschlossen.

---

## 1. Architektur-Ziele & festgelegte Design-Entscheidungen

1. **Floating „Forge Glass“ HUD-Panel mit lebenden Rand-Funken (0 VRAM-Reads):**
   - Nach dem regulären Bootscreen-Fade-Out (keine zusätzliche Bootloader-Skip-Taste; `ferrum-boot` und das `BootInfo`-ABI v4 bleiben zu **100 % unverändert**) blendet sich über ~350 ms ein zentriertes Smoked-Obsidian-Glass-Panel (~92 % Breite × 90 % Höhe) mit feiner gebürsteter Kupfer-Rahmenlinie ein.
   - Da der vorgerenderte Hintergrund (`anim.backbuffer_addr` mit Radialverlauf, geätzten PCB-Leiterbahnen und Energie-Swirls) im RAM erhalten bleibt, wird der Panel-Innenhintergrund direkt aus dem RAM-Backbuffer auf ~16 % Helligkeit abgedunkelt (Lesekontrast > 12:1), ohne jemals aus dem GOP-VRAM zu lesen.
   - Außerhalb des Konsolen-Rechtecks laufen die warmen Rost-Funken und Swirl-Pulse im schmalen Außenrand ruhig weiter (`tick_background_outside`).
2. **Zwei strikt getrennte, eingebettete prozedurale Spline-Fonts:**
   - **Font #1 – Shared Brand Spline Font ([`crates/hal/src/video/font.rs`](../crates/hal/src/video/font.rs), Bootloader + Kernel):**
     Bleibt unverändert schlank in `ferrum-hal` (`BOOTX64.EFI` wächst um **0 Bytes**) und bedient weiterhin Bootscreen, Crash-Banner sowie das `ϜerrumΩΣ`-Branding.
   - **Font #2 – Kompletter JetBrains-Mono-Outline-Spline-Font (`crates/kernel/src/graphics/jetbrains_mono*`, exklusiv im Kernel):**
     `JetBrainsMonoNL-Regular.ttf` (`UPM = 1000`, `advance = 600`, `ascent = 1020`, `descent = -300`, Lizenz **SIL OFL-1.1**) wird einmalig komplett per Offline-Skript eingelesen und in kompakten `#![no_std]`-Outline-Spline-Bytecode konvertiert (**alle 1.363 `cmap`-Unicode-Codepoints** inkl. vollem ASCII, Deutsch/Latin-1 `ä ö ü ß €`, Latin-Extended, Griechisch inkl. `Ω Σ`, Kyrillisch, komplettem Box-Drawing `U+2500..U+257F`, Block-Elementen `U+2580..U+259F`, Pfeilen & Symbolen `✓ → ●`, ergänzt um ein synthetisches Digamma `U+03DC` `Ϝ` = **1.364 Vektor-Glyphen** in ~65–85 KiB Kernel-`.rodata`).
3. **Dreiteiliges HUD-Layout + Live-System-Inspektor + `COM1`-Diagnose-Prompt:**
   - **Header-Bar:** Herunterskaliertes Ferrum-Krabben-Emblem (`anim.logo_crab_addr`), `ϜerrumΩΣ Kernel Console v0.3.0` und Hardware-/Schutzring-Badges (`MacBookPro9,2 · A1278` / `A1425` / `A1502`, `Ivy Bridge · AVX` bzw. `Broadwell · AVX2`, `CPL0 · CLI`).
   - **Scroll-Viewport:** Monospace-Zellraster (`CellGrid`) mit Dual-Sink-Logger (`GOP + COM1`), echtem Hardware- & UEFI-Memory-Map-Report (direkte Vorarbeit für den M4-Frame-Allocator) sowie einem per Cosinus-Kurve sanft atmenden Kupfer-Glut-Cursor.
   - **Live-Telemetrie-Footer:** `RDTSC`-Uptime, kalibrierte TSC-Frequenz, freier Conventional-RAM, GOP-Auflösung/MTRR/Redraw-Zeit in `µs`, Audio-Status und aktiver Input-Kanal.
   - **QEMU-Live-Interaktion über `COM1` (`0x3F8`):** Nicht-blockierender Zeilen-Editor & Diagnose-Interpreter (`help`, `sys`, `mem`, `mem --top`, `idt`, `gop`, `audio`, `clear`, `trap bp`, `trap panic`, `trap gp`), auf echter MacBook-Hardware ohne Legacy-UART durch einen 16550-Presence-Check sicher deaktiviert (USB-HID folgt planmäßig in M6/M7).

---

## 2. Visuelles HUD-Layout („Forge Glass“)

![Mockup: Forge Glass Kernel Console (1280x800)](../assets/forge_glass_console_mock.png)

```text
  ·  ✦         (lebende Rost-Funken & PCB-Bahnen im Außenrand; geclippt am Panel)         ✦   ·
╭───────────────────────────────────────────────────────────────────────────────────────────────╮
│ [🦀] ϜerrumΩΣ  Kernel Console v0.3.0            [MacBookPro9,2 · A1278] [Ivy Bridge] [CPL0]   │
├───────────────────────────────────────────────────────────────────────────────────────────────┤
│ [ OK ] ExitBootServices() completed - UEFI handoff ABI v4 verified (magic=FERRUMOS, 288 B)    │
│ [ARCH] 64-bit GDT + TSS (IST1 #DF stack 32 KiB) + IDT (256 vectors, #DE..#XM) active          │
│ [FONT] Dual Spline Fonts: ferrum-brand (boot+kernel) + JetBrains Mono Spline (1364 glyphs)    │
│ [HAL ] Audio handoff: Intel HDA 8086:1E20 / Cirrus CS4206 - one-shot finished (ur=0)          │
│                                                                                               │
│ ╭── HARDWARE & PROTECTION SUMMARY ────────────────┬── UEFI PHYSICAL MEMORY MAP (M3 -> M4) ──╮ │
│ │ Model   : Apple MacBookPro9,2 (A1278)           │ Conventional (Free) :  7 912.4 MiB      │ │
│ │ CPU     : Intel Core i5-3210M @ 2.50 GHz        │ Loader / Kernel ELF :     21.8 MiB      │ │
│ │ ISA/FPU : SSE2 + AVX 1.0 (XCR0=0x7)             │ BootServices Reclaim:    142.6 MiB      │ │
│ │ Tables  : RSDP 0x7FFB_E014 · SMBIOS 0x7FF9_C000 │ ACPI + UEFI Runtime :     89.2 MiB      │ │
│ │ Display : 1280x800 stride 1280 BGR [MTRR: WC]   │ MMIO / Framebuffer  :     26.0 MiB      │ │
│ ╰─────────────────────────────────────────────────┴─────────────────────────────────────────╯ │
│                                                                                               │
│ ferrum@a1278 / › █  (sanft atmender Kupfer-Glut-Cursor)                                       │
├───────────────────────────────────────────────────────────────────────────────────────────────┤
│ ● UP 00:00:18.42 (TSC 2494.3 MHz) │ RAM 7912 MiB free │ GOP [WC · 38 µs] │ HDA IDLE │ COM1    │
╰───────────────────────────────────────────────────────────────────────────────────────────────╯
```

---

## 3. Zwei-Font-Spline-Architektur & Datenfluss

```mermaid
flowchart LR
    TTF["JetBrainsMonoNL-Regular.ttf\n(1363 cmap Glyphen + U+03DC Ϝ)"] -. "einmalig offline\nscripts/gen-jetbrains-spline-font.py" .-> JB["jetbrains_mono_data.rs\n(nur ferrum-kernel .rodata ~75 KiB)"]
    HALFONT["ferrum_hal::video::font\n(Shared Boot + Kernel)"] --> HDR["HUD Header ϜerrumΩΣ\n& Crash-Banner"]
    JB --> RAST["Fixpunkt-Spline-Rasterizer\n(Non-Zero-Winding, 8-Bit AA)"]
    RAST --> CACHE["256-Slot GlyphCache (.bss)\n10x20 Non-Retina / 20x40 Retina"]
    KLOG["kprintln! / System-Inspektor\n& COM1 Diagnose-Prompt"] --> ANSI["Dual-Sink Logger (COM1 + GOP)\n& ANSI-CSI-Parser"]
    ANSI --> GRID["Statisches CellGrid (.bss)\nO(1) Ring-Scroll + Dirty-Rows"]
    CACHE --> COMP["Dirty-Row RAM Compositor\n+ anim.backbuffer Smoked Glass"]
    GRID --> COMP
    COMP --> BLIT["blit_span_nt (AVX vmovntdq)\n+ flush_wc() -> GOP VRAM"]
```

---

## 4. Technische Erst-Anforderungen & Hardware-Invarianten (M3)

| Thema | Invariante | Umsetzung & Schutzmechanismus |
|---|---|---|
| **Speichermodell (vor M4)** | **0 Bytes Heap** (`#![no_std]`, kein `alloc`) | Unveränderliche Spline-Tabellen in `.rodata` (~65–85 KiB nur im Kernel). Laufzeit-Puffer (`CellGrid`, 256-Slot-`JetBrainsMonoCache`, 32-Byte-aligned `ScanlineScratch`) liegen `const`-initialisiert in `.bss` (~320 KiB RAM, **0 Bytes** im `*-kernel.img` auf Disk, kein Stack-Overflow-Risiko). |
| **Eingabe auf echter Hardware vs. QEMU** | **Output-First** (USB-HID folgt in M6/M7) | Interne MacBook-Tastaturen hängen an USB (EHCI auf A1278/A1425, xHCI auf A1502). Die Konsole zeigt ohne Tastendruck sofort das komplette Live-Dashboard. `COM1` (`0x3F8`) wird für Eingaben **nur** gepollt, wenn ein 16550-Scratch-/LSR-Test beim Start echte UART-Hardware bestätigt (verhindert `0xFF`-Geistereingaben auf Macs). |
| **Zeitbasis (vor M5)** | **Keine Hardware-IRQs (`CLI`)** | Panel-Einblendung, Cursor-Atmen, 10-Hz-Footer-Updates und `COM1`-Polling nutzen deterministisch die kalibrierte `RDTSC`-Zeitbasis (`tsc_hz`). |
| **VRAM & SIMD** | **0 VRAM-Reads, max. AVX 1.0 + SSE2** | Kein Lesen aus `fb.base` (`WC`/`UC`). Zeilenweises RAM-Compositing mit SWAR-Alpha-Blending und Ausgabe über [`ferrum_hal::video::blit_span_nt`](../crates/hal/src/video/mod.rs) (`vmovntdq` + `flush_wc()`), 100 % kompatibel mit Ivy Bridge (**A1278**, **A1425**) und Broadwell (**A1502**). |
| **HiDPI / Retina** | Auflösungsadaptive Zellgröße | `< 1200 px` Höhe (`1280×800` A1278/QEMU): **`10×20 px`** Monospace-Zellen. `>= 1200 px` Höhe (`2560×1600` Retina A1425/A1502): **`20×40 px`** nativ aus den Splines gerasterte HiDPI-Zellen (echte Vektorkanten statt 2×2-Pixelverdopplung). |
| **Markenname** | `ϜerrumΩΣ` nur auf GOP | Auf dem GOP-Framebuffer wird `ϜerrumΩΣ` gerendert; auf `COM1` Serial wird gemäß Projektregel ausschließlich `FerrumOS` ausgegeben. |

---

## 5. Geplante Änderungen nach Komponenten

### 5.1 Offline-Spline-Konverter & Lizenzhinweis

1. **`scripts/gen-jetbrains-spline-font.py` *(neu)*:**
   - Reines Python-3-Standardbibliotheks-Skript (`struct`, keine externen Pip-Abhängigkeiten, keine lokalen Benutzerpfade; CLI-Option `--ttf` mit System-Fallback `/usr/share/fonts/TTF/JetBrainsMonoNL-Regular.ttf` sowie `--check` für CI-/Determinismus-Prüfung).
   - Parst `head`, `hhea`, `hmtx`, `cmap` (Format 12 & 4), `loca` und `glyf`:
     - **Einfache Konturen (`n_contours >= 0`):** Fügt die impliziten TrueType-On-Curve-Mittelpunkte zwischen benachbarten Off-Curve-Punkten ein und quantisiert `(x, y)` aus dem Em-Raum (`x ∈ [-120..720]`, `y ∈ [-320..1080]`) linear auf `u8` (`0..=255`, Abweichung < 0,07 px bei 20 px Zellhöhe).
     - **Composite-Glyphen (`n_contours < 0`, 570 Akzent-/Umlaut-Glyphen wie `ä`, `ö`, `ü`, `é`):** Kodiert Referenzen kompakt mit `OP_COMP (0xFB, gid_lo, gid_hi, dx_i8, dy_i8)` (5 Bytes pro Komponente; transformierte/skalierte Sonderfälle werden direkt flach in Kontur-Opcodes aufgelöst).
     - **Kontur-Opcodes:** `OP_MOVE (0xFC, x, y)`, `OP_LINE (0xFD, x, y)`, `OP_QUAD (0xFE, cx, cy, x, y)`, `OP_CLOSE (0xFF)`.
     - **Synthetisches Digamma (`U+03DC` `Ϝ`):** Ergänzt als Glyphe #1.364 eine geschlossene Outline-Kontur im exakten Strichgewicht (`88` Font-Units Stammbreite, Serifen passend zu JetBrains-Mono-`F`).
   - Schreibt deterministisch `crates/kernel/src/graphics/jetbrains_mono_data.rs`.
2. **`THIRD_PARTY_NOTICES.md` *(neu)*:**
   - Hinterlegt Copyright © JetBrains s.r.o. und den vollständigen Lizenztext der **SIL Open Font License 1.1 (OFL-1.1)** für die konvertierten JetBrains-Mono-Spline-Daten.

---

### 5.2 `ferrum-hal` – Ring-0-MTRR-Diagnose & Panel-Clipping für Rand-Funken

1. **[`crates/hal/src/video/mod.rs`](../crates/hal/src/video/mod.rs) *(ändern)*:**
   - Erweitert das `cfg`-Gate von `read_msr` und `inspect_framebuffer_caching` von `target_os = "uefi"` auf `any(target_os = "uefi", target_os = "none")`, damit der Bare-Metal-Kernel in Ring 0 (`CPL0`) den aktiven MTRR-Caching-Typ (`WC` vs. `UC`) des GOP-Framebuffers live abfragen kann.
2. **[`crates/hal/src/video/splash.rs`](../crates/hal/src/video/splash.rs) *(ändern)*:**
   - [`crates/hal/src/video/font.rs`](../crates/hal/src/video/font.rs) bleibt unverändert.
   - Ergänzt `BootScreenRenderer::tick_background_outside(&mut self, fb_ptr, stride, state, now_tsc, exclude: (usize, usize, usize, usize))`:
     Überspringt alle Funken- und Swirl-Patches, deren Bounding-Box das Konsolen-Panel `(x, y, w, h)` berührt, sodass die Hintergrund-Animation im Außenrahmen aktiv bleibt, ohne das Terminal-Panel zu übermalen.

---

### 5.3 `ferrum-kernel::graphics` – JetBrains-Mono-Rasterizer, `ForgeConsole`, Logger & Inspektor

1. **`crates/kernel/src/graphics/jetbrains_mono_data.rs` *(neu, generiert)*:**
   - Enthält `GLYPH_OPS: &[u8]`, `GLYPH_OFFSETS: &[u32]` (`1.365` Einträge) und die aufsteigend sortierte `UNICODE_CMAP: &[(u32, u16)]` (`1.364` Einträge für binäre Suche in `O(log₂ N)`).
2. **`crates/kernel/src/graphics/jetbrains_mono.rs` *(neu)*:**
   - `#![no_std]`-Fixpunkt-Outline-Spline-Rasterizer (`1/16 px` `Q4`-Koordinaten):
     - Tesselliert `OP_QUAD`-Segmente adaptiv, löst `OP_COMP` bis Tiefe 4 rekursiv auf und berechnet pro Scanline mittels **4× vertikalem Subsampling + analytischer horizontaler Trapez-Abdeckung nach Non-Zero-Winding-Regel** exakte 8-Bit-Alpha-Werte (`0..=255`) inklusive sauber freigestellter Innenpunzen (`0`, `8`, `B`, `e`, `#`, `@`).
     - Exaktes Zellkanten-Mapping für Box-Drawing und Block-Elemente (`U+2500..U+259F`), damit Rahmenlinien ohne 1-Pixel-Lücken aneinanderstoßen.
     - Optionale horizontale Subpixel-Dilatation für synthetisches `bold = true` ohne doppelten Spline-Datensatz.
   - Statischer 256-Slot-`JetBrainsMonoCache` in `.bss` (`MAX_CELL_W = 20`, `MAX_CELL_H = 40`):
     - Slots `0..128`: Beim Konsolen-Init vorgerastert (ASCII `0x20..=0x7E` + häufigste Box-Drawing-Symbole + `Ϝ Ω Σ`).
     - Slots `128..256`: On-Demand-Clock/LRU-Cache für alle übrigen ~1.236 Unicode-Glyphen (`ä ö ü ß € → ✓ …`).
3. **`crates/kernel/src/graphics/console.rs` *(neu)*:**
   - Heap-freie `ForgeConsole` in `.bss` (`MAX_COLS = 160`, `MAX_ROWS = 56`):
     - Zellstruktur `Cell { ch: char, fg: [u8; 3], bg: [u8; 3], flags: u8 }` (`SOLID_BG`, `BOLD`, `DIM`, `INVERT`).
     - `O(1)`-Ring-Scrolling über `top_row`-Indexrotation und `dirty_rows: u64`-Bitmaske.
     - **Smoked-Glass-Zeilen-Compositor:** Liest Hintergrundpixel aus `anim.backbuffer_addr` (Fallback `#090C12`), dunkelt auf ~16 % ab, zeichnet Kupfer-Rahmen, Header-/Footer-Bänder sowie SWAR-geblendete 8-Bit-Alpha-Glyphen in `ScanlineScratch` (`[u32; 4096]`, 32-Byte-aligned) und streamt geänderte Zeilen per `blit_span_nt` + `flush_wc()` ins GOP-VRAM.
     - Weiche 350-ms-Einblendung beim Start von Phase C, HUD-Header mit `logo_crab`-Sprite, 10-Hz-Telemetrie-Footer und `RDTSC`-gesteuerter Glut-Cursor.
     - UTF-8- & ANSI-CSI-Subset-Parser (`\n`, `\r`, `\t`, `\x08`, Reset/Bold/Dim, 16 ANSI-Farben, 24-Bit-Truecolor `\x1b[38;2;R;G;Bm`) + `core::fmt::Write`.
4. **`crates/kernel/src/graphics/klog.rs` *(neu)*:**
   - `AtomicBool`-geschützter Dual-Sink-Logger (`kprint!`, `kprintln!`) für synchrone Ausgabe in die GOP-`ForgeConsole` und auf `COM1` (dort ohne ANSI-Ballast und mit ASCII-Markennamen `FerrumOS`). Blockiert im Panic-/Exception-Pfad niemals (`try_lock`).
5. **`crates/kernel/src/graphics/diag.rs` *(neu)*:**
   - **Echter Laufzeit-System- & Memory-Map-Inspektor:**
     - Parst `boot_info.smbios_addr` (`_SM3_` und `_SM_`) für Hersteller, Modellname und Board-ID.
     - Liest `CPUID` (Vendor & Brand-String), `CR0`/`CR4`/`XCR0` sowie per `sgdt`/`sidt`/`str` die aktiven Schutzregister `GDTR`, `IDTR` und `TR`.
     - Wertet `boot_info.memory_map_ptr` nach UEFI-Speichertypen in Seiten & MiB aus (`Conventional`, `LoaderCode/Data`, `BootServices*`, `ACPI+Runtime`, `MMIO`) – inkl. Segmentliste für `mem --top`.
   - **Nicht-blockierender `COM1`-Zeileneditor & Diagnose-Interpreter** (`80`-Byte-Puffer):
     Unterstützt `help`, `sys`, `mem`, `mem --top`, `idt`, `gop`, `audio`, `clear`, `trap bp`, `trap panic` und `trap gp`.
6. **[`crates/kernel/src/graphics/mod.rs`](../crates/kernel/src/graphics/mod.rs) *(ändern)*:**
   - Exportiert `jetbrains_mono_data`, `jetbrains_mono`, `console`, `klog` und `diag` für Kernel-Binaries und Host-Unit-Tests.

---

### 5.4 `ferrum-kernel` – `COM1`-Presence-Check, Crash-Hintergrund & Main-Loop

1. **[`crates/kernel/src/platform.rs`](../crates/kernel/src/platform.rs) *(ändern)*:**
   - Ergänzt `serial_detect_16550() -> bool` (`LSR != 0xFF` + Scratch-Register-Test `0x3FF` mit `0x5A`/`0xA5`) und `serial_try_read_byte() -> Option<u8>` (`LSR & 0x01`).
2. **[`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs) *(ändern)*:**
   - Speichert `backbuffer_addr` und `backbuffer_bytes` im `CrashContext`: Wird ein Fault (`trap bp`, `trap panic`, `trap gp`) aus der geöffneten Terminal-Konsole heraus ausgelöst, restauriert `panic.rs` vor `tint_central_crab` den oberen Hintergrundbereich aus dem RAM-Backbuffer, damit die eingefärbte Fehler-Krabbe frei von alten Konsolenzeilen vor dem dunklen Hintergrund steht.
3. **[`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs) *(ändern)*:**
   - Bindet `mod graphics;` ein und startet in Phase C (direkt nach Abschluss des Bootscreen-Fade-Outs) den 350-ms-Panel-Reveal der `ForgeConsole`, gibt das zweispaltige Hardware-/Memory-Map-Dashboard sowie den Prompt `ferrum@<target> / › ` aus und betreibt im 60-Hz-Loop Audio-Ausklang, Rand-Funken (`tick_background_outside`), optionales `COM1`-RX-Polling, Glut-Cursor, Telemetrie-Footer und `flush_dirty()`.
4. **[`docs/roadmap.md`](roadmap.md) *(ändern bei Umsetzung)*:**
   - Aktualisiert den offenen Punkt „Schrift-Rendering & Textausgabe (Kernel-Logger / Terminal-Konsole)“ in Sprint 3 nach erfolgreicher Verifikation.

---

## 6. Verifikations- & Testplan

### 6.1 Automatisierte Host-Tests & Builds
```bash
# 1. Spline-Daten aus JetBrainsMonoNL-Regular.ttf generieren & Reproduzierbarkeit prüfen
python3 scripts/gen-jetbrains-spline-font.py --check

# 2. Host-Unit-Tests (ferrum-common, ferrum-hal, ferrum-kernel)
cargo test -p ferrum-common -p ferrum-hal -p ferrum-kernel

# 3. Linting über Host, UEFI-Bootloader und alle 3 modellspezifischen Kernel
make clippy

# 4. Release-Build + GPT/FAT32-USB-Image + Sync nach target/esp/EFI/BOOT/
make usb-img
```

Abzudeckende Unit-Tests:
- **JetBrains-Mono-Spline-Integrität (`1.364` Glyphen):** Vollständige Decodierung aller `UNICODE_CMAP`-Einträge ohne Bounds-Fehler; Punzen-Prüfung (`0`, `O`, `8`, `B` innen transparent); Composite-Prüfung (`ä`, `ö`, `ü` > Basisglyphe); nahtloser Zellkanten-Anschluss für Box-Drawing (`─`, `│`, `╭`, `╯`) bei `10×20` (`1×`) und `20×40` (`2×` Retina).
- **256-Slot-Cache, `CellGrid` & ANSI-Parser:** Pre-Bake + On-Demand-Eviction, Zeilenumbruch, `O(1)`-Ring-Scrolling über > 200 Zeilen, `dirty_rows`-Tracking, 16-Farben- & 24-Bit-Truecolor-CSI-Sequenzen.
- **Smoked-Glass-Compositor:** Pixel-Packing für `PixelFormat::{Bgr, Rgb, Bitmask}` und `stride > width` auf einem In-Memory-Framebuffer ohne Out-of-Bounds-Writes.

### 6.2 QEMU- & Hardware-Verifikation
1. **QEMU/OVMF (`1280×800` & Retina-Auflösung):** Nach dem Bootscreen-Fade-Out per QEMU-Monitor `screendump` die Darstellung (Smoked-Glass-Transparenz, keine Funken im Panel, exakte Box-Drawing-Flucht, Header-Krabbe, Live-Footer) prüfen und über `COM1` interaktiv `help`, `idt`, `mem --top`, Umlaute (`äöüß`) sowie `trap gp` (sauberer Wechsel in den lila Exception-Screen) testen.
2. **Echte MacBook-Hardware (über `./scripts/update-usb-efi.sh` auf Test-USB-Stick):** Abschließender M3-Lauf auf **A1278** (`1280×800`), **A1425** (`2560×1600` Retina) und **A1502** (`2560×1600` Retina, Broadwell/AVX2).
