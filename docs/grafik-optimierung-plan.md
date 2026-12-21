# Plan Grafik- & Framebuffer-Optimierung – Splashscreen, Font-Engine & HAL-Video (`ferrum-boot` / `ferrum-hal`)

**Kontext (vgl. [`docs/milestone-2-abschlussbericht.md`](milestone-2-abschlussbericht.md), [`docs/milestone-3-plan.md`](milestone-3-plan.md), [`docs/audio-optimierung-plan.md`](audio-optimierung-plan.md) & [`docs/hal-audio-plan.md`](hal-audio-plan.md)):**
Der prozedurale GOP-Bootscreen ([`crates/boot/src/splash.rs`](../crates/boot/src/splash.rs), [`crates/boot/src/font.rs`](../crates/boot/src/font.rs)) nutzt seit Milestone 2 bereits Hardware-AVX, Zone-3-Caching und 2×2-Retina-Upscaling. Eine detaillierte Analyse der Render- und Speicherpfade zeigt jedoch vier weitere große Performance-Hebel, die das visuelle Ergebnis unverändert lassen (inklusive der `0 px`-Invariante in Zone 4), aber CPU-Zyklen, L1/L2-Cache-Verdrängung und PCIe-/VRAM-Bandbreite vor allem auf den `2560×1600`-Retina-Panels (**A1425**, **A1502**) sowie auf dem **A1278** (`1280×800`) drastisch reduzieren. Gleichzeitig bildet der neue Low-Level-Blitter das Fundament für die Grafik-Komponente im geplanten **Hardware Abstraction Layer (`ferrum_hal::video`)** sowie für die Kernel-Konsole (M3) und das spätere Nerd-Font-Terminal (M12/M13).

---

## 1. Analyse der aktuellen Grafik-Flaschenhälse

1. **Live-60-FPS-Loop (`BootScreenRenderer::tick()`):**
   - **Unnötige 60-Hz-Spline-Rasterisierung von `Ϝ`, `Ω`, `Σ`:** Durch `if logo_moved || self.last_hero_phase != Some(hero_phase)` werden `Ϝ`, `Ω` und `Σ` fast in jedem 60-FPS-Frame komplett neu aus Bézier-Segmenten gerastert (auf Retina > 2 Mio. Segment-Distanztests/Frame), obwohl `hero_phase` nur mit **8 Hz** wechselt und `sin_lut` lediglich **32 diskrete Phasen** besitzt.
   - **Volle Bildschirmbreite in Zone 3 (`title_rect`):** Zone 3 kopiert, mischt und blittet aktuell die gesamte Breite (`2560 px` = `3,48 MiB` pro Update auf Retina), obwohl Titel + Logo-Überlapp nur die mittleren ~44 % belegen.
   - **Verbliebene Einzelpixel-VRAM-Writes bei Funken & Swirl-Pulsen:** Die 24 Swirl-Pulse und 36 Funken schreiben nach einem vorherigen `restore_rect` noch Pixel für Pixel (`*fb_ptr.add(...) = blended` inkl. `f32`-Unpack/Pack) direkt über PCIe ins VRAM.
   - **Redundante Zeilenarbeit im Ladebalken (`draw_progress_bar_impl`):** Rein spaltenabhängige Terme (`frac`, Farbverlauf, Schimmer, Spitzen-Bloom) werden für jede der ~94 Zeilen identisch neu berechnet; außerdem ruft `sd_rounded_box` auch auf den > 95 % gerader Mittelstrecke `sqrt_f` auf.
2. **Spline-Font-Engine aus der `+soft-float`-Phase ([`crates/boot/src/font.rs`](../crates/boot/src/font.rs)):**
   - `dist_sq_seg_i32` führt in der innersten `Pixel × Segment`-Schleife eine **64-Bit-Integer-Division (`idiv`, ~40–80 Takte)** durch, obwohl `len_sq` pro Segment konstant ist, verzichtet auf ein Scanline-Y-Pruning der Segmente und nutzt in `isqrt_u32` eine 16-stufige Software-Schleife statt Hardware-SSE2-`sqrtss`.
3. **Boot-Start & Layer-Fade-In (`init_layered`):**
   - `render_background` berechnet linke und rechte Bildschirmhälfte getrennt, obwohl die Formel ausschließlich von `u²` abhängt (`col(-u, v) == col(+u, v)`).
   - `shade_logo_layer_rgba` wertet `atan2_f` bzw. 14 SDF-Primitive samt 4 Nachbar-Samples auch im leeren Innenring des Zahnrads und außerhalb der Krabben-AABB aus.
   - `fade_layer_in` dividiert pro Farbkanal skalar durch `255` (statt SSE2 `pavgb` bei `alpha = 128` bzw. Direkt-Blit bei `alpha = 255`), und `prev_buffer` (`16,38 MiB` auf Retina) bleibt nach dem Fade-In ungenutzt reserviert.
4. **VRAM-Bus, L1/L2-Cache-Verschmutzung & MTRR/PAT:**
   - Große `copy_nonoverlapping`-Blits ins GOP-VRAM laufen durch die CPU-Caches und verdrängen heiße Daten aus dem `32-KiB`-L1-Cache (Backbuffer-Ausschnitte, Font-Segmente, Audio-Synthese), statt **Non-Temporal Streaming-Stores (`_mm256_stream_si256` / `vmovntdq`)** direkt in die Write-Combining-Fill-Buffers zu schreiben.
   - Es fehlt bisher eine Diagnose im `<timestamp>-boot.log`, ob die Firmware den GOP-BAR (`0x90000000` auf A1278/A1425, `0xB0000000` auf A1502) in den MTRRs tatsächlich als **`Write-Combining (WC)`** und nicht als langsames `Uncacheable (UC)` gemappt hat.

**Zielwerte:**
- **0 % Qualitätsverlust** (identische Optik, Zone-4-Diff weiterhin exakt `0 px`).
- **Live-60-FPS-Framezeit (`tick`)** um **Faktor 3–6×** senken.
- **Spline-Text-Rasterisierung (`font.rs`)** um **Faktor 4–8×** beschleunigen.
- **16,38 MiB RAM** auf Retina unmittelbar nach dem Fade-In wieder freigeben.

---

## 2. Architektur der optimierten Grafik-Pipeline

```mermaid
flowchart LR
    subgraph Content["Prozeduraler Content (Bootloader & M3-Handoff)"]
        FONT["font.rs (v2)\ninv_len_sq Fixpunkt (0 idiv)\nScanline-Y-Pruning + SSE2 sqrtss"]
        Z3["Zone 3 (X-Cropped)\nPre-Multiplied Static Cache\n+ Ϝ/Ω/Σ Phasen-Sprite-Cache"]
        PART["Funken & Swirl-Pulse\n48x48 Integer-RAM-Patch\n(Union-Rect Restore+Draw in 1 Pass)"]
        BAR["Progress-Bar\nSpalten-LUT (1x pro X)\n+ sqrt-freies Mittelstück"]
    end

    subgraph HAL_Video["HAL-kompatible Framebuffer-Schicht (ferrum_hal::video)"]
        SIMD["SSE2 Pixel-Kerne (Ivy-Bridge-sicher)\n_mm_adds_epu8 (paddusb Glow)\n_mm_avg_epu8 (pavgb Retina-Fade)\nSWAR Shift-Blend"]
        NT["Non-Temporal VRAM-Blitter\n32-Byte Prolog -> vmovntdq (ymm)\n-> Epilog -> _mm_sfence()"]
        MTRR["x86_64 MTRR/PAT-Inspector\nPrüft GOP-BAR auf Write-Combining (WC)"]
    end

    VRAM["GOP Framebuffer (PCIe / GMADR)\n0x90000000 (A1278/A1425)\n0xB0000000 (A1502)"]

    FONT --> Z3
    Z3 --> SIMD
    PART --> SIMD
    BAR --> NT
    SIMD --> NT
    NT -->|"0 Einzelpixel-Writes,\nschont L1/L2-Cache"| VRAM
    MTRR -.->|"Diagnose im boot.log\n& Pflicht für M4-Paging"| VRAM
```

---

## 3. Wichtige Architektur- & Hardware-Invarianten

| Thema | Festlegung | Begründung / Schutz vor Hardware-Faults |
|---|---|---|
| **SIMD-Befehlssatz** | **AVX 1.0** für `256-Bit`-Float & `vmovntdq`-Streaming, **128-Bit-SSE2** für Integer-Pixel-Blending | **A1278** und **A1425** sind Ivy Bridge (kein AVX2!). 256-Bit-Integer-Befehle (`vpaddusb ymm`, `vpavgb ymm`) würden `#UD` auslösen; 128-Bit-SSE2 (`paddusb`, `pavgb`, `pmullw`, 4 Pixel/Takt) sowie 256-Bit-`vmovntdq` (`_mm256_stream_si256`, AVX 1.0) laufen auf A1278, A1425, A1502 und QEMU. |
| **32-Byte-Alignment bei `vmovntdq`** | Zwingender skalarer Prolog (`0..7` Pixel) bis `(dst & 31) == 0`, dann `_mm256_loadu_si256` → `_mm256_stream_si256`, skalarer Epilog + `_mm_sfence()` | `vmovntdq` wirft bei nicht 32-Byte-ausgerichteter Zieladresse `#GP(0)`, während Dirty-Rects an beliebigen `x`-Koordinaten (`4-Byte`-aligned) beginnen. |
| **ABI-Stabilität (`BootAnimState`)** | `BootAnimState` in [`crates/common/src/lib.rs`](../crates/common/src/lib.rs) bleibt unverändert `#[repr(C)]` ohne Rust-`Option` | Alle neuen Caches (`title_static_cache`, `greek_phase_cache`) sind rein interne Beschleuniger des Renderers und verändern den M3-Übergabevertrag nicht. |
| **HAL- & M4/M12-Weiterverwendung** | Low-Level-Blitter & MTRR-Inspector werden UEFI-frei gekapselt (`video_blit` → `ferrum_hal::video`) | Nutzbar für Bootscreen, M3-Kernel-Konsole und M12-Terminal (Dirty-Cell-Blits). Für **Milestone 4 (Paging)** gilt als feste Invariante: Eigene Seitentabellen müssen den GOP-Framebuffer zwingend mit **PAT Write-Combining (`WC`)** mappen, niemals als `UC`. |

---

## 4. Geplante Änderungen nach Komponenten

### 4.1 Spline-Font-Engine ohne `idiv` ([`crates/boot/src/font.rs`](../crates/boot/src/font.rs))

1. **Vorberechnung pro Segment in `tessellate_glyph` (`<= 64` Segmente pro Glyphe):**
   - `SegI32` speichert zusätzlich `bax`, `bay`, die Segment-Bounding-Box (`min_x`, `max_x`, `min_y`, `max_y`) sowie die Fixpunkt-Reziproke `inv_len_sq_q32 = ((1u64 << 32) / len_sq as u64) as u32`.
2. **Divisionsfreie Distanzfunktion `dist_sq_seg_fast`:**
   - Ersetzt `((dot << 8) / len_sq)` durch `((dot * seg.inv_len_sq_q32 as i64) >> 24)` → **0 `idiv`-Instruktionen** im gesamten Font-Renderer.
3. **Hardware-Wurzel `fast_isqrt_u32`:**
   - Nutzt auf `x86_64` SSE2 `sqrtss` (`_mm_cvtss_f32(_mm_sqrt_ss(_mm_cvtsi32_ss(..., n as i32))) as u32`, bit-genau für alle Font-Distanzen `n < 2^23`; `isqrt_u32` bleibt als Referenz & Fallback erhalten).
4. **Scanline-Y-Pruning in `draw_one_spline_glyph`:**
   - Filtert vor jeder Zeile `y` nur Segmente mit `py_q4 ∈ [seg.min_y - reach, seg.max_y + reach]` in ein kurzes `row_segs`-Array und begrenzt `[gx0..gx1]` pro Zeile auf die X-Ausdehnung der aktiven Segmente.

---

### 4.2 HAL-kompatibler Framebuffer-Blitter, SIMD-Blending & MTRR-Check (`video_blit` / `ferrum_hal::video`)

1. **Non-Temporal Streaming-Blitter (`blit_span_nt`, `blit_rect_nt`, `flush_wc`):**
   - Schreibt ausgerichtete 32-Byte-Blöcke (`8 Pixel`) per `_mm256_stream_si256` (`4×` entrollt = `128 Bytes`/Iteration = 2 volle Write-Combining-Cachelines) am L1/L2/L3-Cache vorbei ins VRAM und schließt einen Frame-Tick mit einem einzigen `_mm_sfence()` ab.
2. **SSE2-/SWAR-Pixel-Kerne:**
   - `add_glow_row_sse2`: Saturierende 4-Pixel-Byte-Addition per `_mm_adds_epu8` (`paddusb`) in 1 Takt.
   - `blend_half_row_sse2`: `50 %`-Alpha-Fade (`alpha = 128`, Retina-Zwischenstufe) per `_mm_avg_epu8` (`pavgb`) ohne Entpacken und ohne `/ 255`.
   - `blend_alpha_row_swar`: Divisionsfreies 2-Kanal-Shift-Blending (`0x00FF_00FF` / `0x0000_FF00`, `>> 8`) für beliebige Alpha-Stufen.
3. **MTRR-/PAT-Diagnose (`inspect_framebuffer_caching`):**
   - Prüft per `CPUID` und `RDMSR` (`IA32_MTRR_CAP = 0xFE`, `IA32_MTRR_DEF_TYPE = 0x2FF`, Variable-Range-MTRRs `0x200..`), ob der GOP-Framebuffer als `Write-Combining (WC)` eingetragen ist, und protokolliert den Befund im `<timestamp>-boot.log`.

---

### 4.3 Live-60-FPS-Loop & Boot-Fade-In ([`crates/boot/src/splash.rs`](../crates/boot/src/splash.rs), [`crates/boot/src/main.rs`](../crates/boot/src/main.rs))

1. **Zone-3-X-Cropping, Pre-Multiplied-Cache & `Ϝ`/`Ω`/`Σ`-Phasen-Cache:**
   - `title_rect.x` und `title_rect.w` auf die 8-Pixel-ausgerichtete horizontale Vereinigung von Titel-Box (`ϜerrumΩΣ` inkl. Glow + Slant) und `logo_union_rect` zuschneiden (reduziert die Zone-3-Fläche auf Retina um > 55 %).
   - `title_static_cache` als premultiplied RGBA + aktive Zeilen-Spannen `(row_x0, row_x1)` speichern.
   - Drei kompakte Sprite-Boxen für die zuletzt gerasterte Phase `(hero_phase & 31)` von `Ϝ`, `Ω` und `Σ` cachen: Ändert sich in einem Frame nur `logo_moved`, nicht aber `(hero_phase & 31)` (~87 % aller 60-FPS-Frames), werden `Ϝ`, `Ω`, `Σ` ohne Tessellierung/Segment-Schleife direkt aus dem Phasen-Cache geblendet.
2. **Union-Rect RAM-Patch-Bursts für Funken & Swirl-Pulse:**
   - Kombiniert Restore + Redraw überlappender Partikel/Pulse in einem kleinen `48×48`-RAM-Patch mit reiner Integer-Glow-Addition und streamt das Ergebnis in einem einzigen Zeilen-Burst ins VRAM (**0 Einzelpixel-VRAM-Writes** im gesamten Bootscreen).
3. **Spalten-Vorberechnung & `sqrt`-freier Mittelteil im Ladebalken:**
   - Berechnet horizontale Füllfarbe, Schimmer und Spitzen-Abstand einmal pro Spalte `col_i in 0..r.w` vor der Zeilenschleife; `sqrt_f` läuft nur noch auf den ~15 px breiten runden Endkappen.
4. **Schnelleres `init_layered` & `16-MiB`-RAM-Freigabe:**
   - `render_background`: Nutzt die `u²`-Achsensymmetrie (`x = 0 ..= width / 2` mit 8-fach-AVX `_mm256_sqrt_ps`) und spiegelt nach `width - 1 - x`.
   - `shade_logo_layer_rgba`: Radialer `r²`-Early-Out im Zahnrad-Innenloch (`r² < 0.185²`) und Außenbereich sowie AABB-Check für `sd_crab` vor `atan2_f` und den 4 Nachbar-SDF-Samples.
   - `fade_layer_in`: Nutzt `blend_half_row_sse2` (`alpha = 128`), `blend_alpha_row_swar` (`64`/`192`) und direkten Non-Temporal-Blit (`alpha = 255`).
   - `run_gop_bootscreen` in [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) gibt `prev_buffer` unmittelbar nach Abschluss von `init_layered` per `free_pages` frei und protokolliert `GOP-Cache (MTRR)`, `splash_init_ms` sowie `avg_tick_us`/`max_tick_us`.

*(Zusätzlich profitiert die gesamte Grafik-Pipeline automatisch von der Umstellung auf `opt-level = 3` und `codegen-units = 1` aus [`docs/audio-optimierung-plan.md`](audio-optimierung-plan.md).)*

---

## 5. Verifikationsplan

### 5.1 Automatisierte Prüfungen & Benchmarks
1. **Host-Unit-Tests:**
   ```bash
   make test
   ```
   - Prüft `dist_sq_seg_fast` gegen `dist_sq_seg_i32`, `fast_isqrt_u32` gegen `isqrt_u32`, `blit_span_nt` über alle ungeraden Start-Alignments (`0..31` Bytes) und Längen (`0..129` Pixel) sowie SSE2/SWAR-Blending gegen die skalare Referenz.
2. **Formatierung & Lints (`-D warnings`):**
   ```bash
   make fmt
   make check
   make clippy
   ```
3. **UEFI-Release-Build & Headless-QEMU/OVMF-KVM-Test (`1280×800`):**
   ```bash
   make esp-release
   make image-release
   ```
   - Prüft per Zwei-Zeitpunkt-`screendump`: **Zone-4-Diff = `0 px`**, visuell identisches Rendering aller Zonen, MTRR-Diagnosezeile im `<timestamp>-boot.log` sowie gemessene Reduktion von `splash_init_ms` und `tick_us`.

### 5.2 Echte MacBook-Hardware
- Test-USB-Stick über `./scripts/update-usb-efi.sh` aktualisieren (internes macOS-Volume bleibt unangetastet).
- Auf **MacBook Pro A1278 (`1280×800`)**, **A1425 (`2560×1600`)** und **A1502 (`2560×1600`)** prüfen:
  - Flüssiges Fade-In und 60-FPS-Loop ohne Flackern oder Tearing.
  - Vergleich der neuen Mikrosekunden-Metriken (`splash_init_ms`, `avg_tick_us`, `max_tick_us`) und des `GOP-Cache (MTRR)`-Eintrags im `<timestamp>-boot.log`.
