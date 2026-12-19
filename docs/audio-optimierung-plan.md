# Plan Audio-Optimierung – Synthese, Startlatenz & Live-Pacing (`ferrum-boot` / `ferrum-common`)

**Kontext (vgl. [`docs/milestone-2-abschlussbericht.md`](milestone-2-abschlussbericht.md) & [`docs/milestone-3-plan.md`](milestone-3-plan.md)):**
In Milestone 2 wurde die prozedurale 9-Spur-Synthese (`D.T.`, 48 kHz, 16-Bit-Stereo) durch die Aktivierung von Hardware-AVX von `775 ms` auf `41 ms` (MacBook Pro A1278) bzw. `33 ms` (A1425) und `30 ms` (A1502) für `2.000 ms` Audio beschleunigt. Dieser Plan fasst die nächste Optimierungsstufe zusammen, bevor bzw. während der Audio-Zustand in Milestone 3 nahtlos über `ExitBootServices()` an den Kernel übergeben wird.

---

## 1. Analyse der verbleibenden Flaschenhälse

1. **Synthese- & Compiler-Durchsatz (`41 ms` / `2.000 ms` Audio ≈ `1.068` CPU-Takte/Frame auf A1278):**
   - `[profile.release]` in [`Cargo.toml`](../Cargo.toml) steht aktuell auf `opt-level = "z"` (minimale Codegröße) und unterdrückt damit in LLVM Loop-Unrolling, aggressives Inlining und fast die gesamte AVX-Auto-Vektorisierung.
   - [`crates/boot/src/audio_dt.rs`](../crates/boot/src/audio_dt.rs) verarbeitet jeden der `48.000` Frames/s einzeln quer über alle 9 `Voice`-/`Room`-Strukturen (~12 KiB), rechnet `spatial()` inklusive **36 Primzahl-Modulo-Divisionen (`% 587`) alle 4 Frames** selbst auf komplett stummen Spuren weiter (in den ersten 19 s sind 5–6 von 9 Spuren inaktiv) und berechnet die unabhängigen Gitarrensaiten/Oszillatoren skalar nacheinander.
2. **Startlatenz beim Booten („Time-to-First-Sound“, aktuell > 400 ms nach `efi_main`):**
   - In [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) blockieren `calibrate_tsc_hz` (`50 ms`) und das `Esc`-Polling-Fenster (`150 ms`) = **200 ms** untätig, *bevor* Intel HDA überhaupt initialisiert wird.
   - [`crates/boot/src/hda.rs`](../crates/boot/src/hda.rs) scannt alle `256 × 32 = 8.192` PCI-Slots per langsamem Port-I/O (`0xCF8`/`0xCFC`, ~8–10 ms), wartet starr `2 × 10 ms` + `50 µs` pro Codec-Verb und rendert erst volle `2.000 ms` (alle 4 Blöcke), bevor `SD_CTL = RUN` gesetzt wird.
   - Zusätzlich beginnt `SCORE` in [`crates/boot/src/audio_dt.rs`](../crates/boot/src/audio_dt.rs) erst bei `109 ms` (`109 ms` Anfangsstille vor dem ersten Schlag).
3. **Frame-Time-Spikes & MMIO-Last im Live-Betrieb (`BackgroundAudio::pump()`):**
   - `pump()` füllt alle `500 ms` einen kompletten `500-ms`-Block (`24.000` Frames) monolithisch am Stück (~10 ms Spike mitten im `16,6-ms`-Budget der 60-FPS-Animation) und liest bei jedem einzelnen `on_pump()`-Aufruf ungedrosselt `SD_LPIB` über den PCI-MMIO-Bus.

**Zielwerte:**
- Synthesezeit für `2.000 ms` Audio auf A1278 von `41 ms` auf **< 8–10 ms** senken (**4–5× schneller**).
- Zeit vom Eintritt in `efi_main` bis zum ersten hörbaren Schlag (`CRASH` + `KICK`) um **~320–360 ms** verkürzen.
- Maximale CPU-Last pro `pump()`-Aufruf während der 60-FPS-Bootscreen-Animation (und später im Kernel) auf **< 0,3 ms** glätten.

---

## 2. Architektur- & Design-Entscheidungen

| Thema | Entscheidung | Begründung / Invariante |
|---|---|---|
| **SIMD-Befehlssatz** | **Strikt AVX 1.0 + SSE2** (kein AVX2 / kein FMA3) + skalarer Fallback | Ivy Bridge (**A1278 `i5-3210M`**, **A1425 `i7-3540M`**) besitzt nur AVX 1.0 (`_mm256_add_ps`, `_mm256_sub_ps`, `_mm256_mul_ps`, `_mm256_min_ps`, `_mm256_max_ps`, `_mm256_and_ps`, `_mm256_cmp_ps`, `_mm256_blendv_ps`). |
| **Boot-Einstieg vs. Loop** | Beim ersten Boot-Start Einstieg bei **`105 ms`** (`seek_initial_hit()`), Loop unverändert ab `0 ms` | `4 ms` (`192` Frames) saubere Null-Samples vor `hit(109, CRASH)` + `hit(110, KICK)` verhindern DC-Knacksen; `Song::new()` und `rewind()` starten weiterhin bei Frame `0`, sodass Loop-Übergang und Tests identisch bleiben. |
| **Ablage von `audio_dt`** | Verschiebung nach **`crates/common/src/audio_dt.rs`** (Re-Export in `ferrum-boot`) | Reines `#![no_std]`-Modul ohne UEFI-Abhängigkeit: `make test` (`cargo test -p ferrum-common -p ferrum-kernel`) führt dadurch alle `audio_dt`-Tests inkl. AVX-Vergleich automatisch auf dem Host aus und bereitet das `#[repr(C)]`-Sharing für M3 vor. |
| **Release-Profil** | `opt-level = 3`, `codegen-units = 1`, `lto = true` | Schaltet Loop-Unrolling, Inlining und AVX-Vektorisierung für Audio-DSP und GOP-Bootscreen frei; der leichte Größenzuwachs des `.efi`-Binaries ist auf der FAT32-ESP unkritisch. |

---

## 3. Ablaufvergleich beim Booten

```mermaid
flowchart LR
    subgraph Vorher["Vorher (~410 ms bis 1. Schlag)"]
        V1["SMBIOS + GOP + NVRAM"] --> V2["TSC-Stall (50 ms)"]
        V2 --> V3["Esc-Fenster (150 ms)"]
        V3 --> V4["PCI-Scan 256 Busse\n+ HDA-Init (~45 ms)"]
        V4 --> V5["Pre-Render 4x500 ms\n(41 ms) -> DMA RUN"]
        V5 --> V6["Partitur-Stille\n(109 ms) -> 1. Schlag"]
    end

    subgraph Nachher["Nachher (~30-45 ms bis 1. Schlag)"]
        N1["PCI Bus 0 Fastpath\n+ HDA Reset"] --> N2["AFG D0 Wait + parallele\nTSC-Kalibrierung (10 ms)"]
        N2 --> N3["Codec Batch-Init +\nseek(105 ms) + Block 0 (~2 ms)"]
        N3 --> N4["DMA RUN! (4 ms Vorlauf\n-> 1. Schlag erklingt)"]
        N4 --> N5["Parallel zur Musik:\nBlöcke 1..3 + Esc + SMBIOS + Log"]
    end
```

---

## 4. Geplante Änderungen nach Komponenten

### 4.1 Workspace-Build-Profil ([`Cargo.toml`](../Cargo.toml))

- `[profile.release]` von `opt-level = "z"` auf `opt-level = 3` und `codegen-units = 1` umstellen:

```diff
 [profile.release]
 panic = "abort"
 lto = true
-opt-level = "z"
+codegen-units = 1
+opt-level = 3
```

---

### 4.2 Prozedurale Synthese-Engine (`crates/common/src/audio_dt.rs`)

- **Verschiebung:** `crates/boot/src/audio_dt.rs` → `crates/common/src/audio_dt.rs`, Export als `pub mod audio_dt;` in [`crates/common/src/lib.rs`](../crates/common/src/lib.rs) und Einbindung in `ferrum-boot`.
- **1. Boot-Start-Seek (`BOOT_START_FRAME = 105 * 48`):**
  ```rust
  /// Startposition für den Boot-Einstieg: 105 ms (4 ms vor dem ersten Schlag bei 109 ms).
  pub const BOOT_START_FRAME: usize = 105 * 48;

  pub fn seek_initial_hit(&mut self) {
      self.rewind();
      self.pos = BOOT_START_FRAME;
      self.delay_idx = ((BOOT_START_FRAME / 4) % DELAY) as u16;
  }
  ```
- **2. Divisionsfreier Hall-Ringindex & verlustfreies `Room`-Silence-Gate:**
  - Gemeinsamer `delay_idx: u16` (`0..587`) in `Song`, der bei `(pos & 3) == 3` ohne `%`-Division hochzählt (`if idx + 1 == DELAY { 0 } else { idx + 1 }`). Die drei Tap-Offsets (`+ 184`, `+ 326`, `+ 109`) wrappen per einfacher Subtraktion statt `% 587`.
  - `Room` erhält `active: bool` und `zero_run: u16` (initial `false` / `0`, kompatibel mit `write_bytes(..., 0)` in `Song::init_in_place`).
  - Erst bei `x != 0.0` wird `room.active = true` gesetzt. Sobald `r.delay` über einen kompletten Umlauf (`587` Ticks) nur `0i16` führt und `mag(wet_l) + mag(wet_r) < 1e-7`, werden Restzustände genullt und `room.active = false` gesetzt (0 Zyklen auf stummen Spuren).
- **3. Explizites AVX-1.0-SIMD (`#[cfg(all(target_arch = "x86_64", target_feature = "avx"))]` + skalarer Fallback):**
  - `Voice.phase: [f32; 8]` (32-Byte-aligned) wird direkt als `__m256` geladen und zurückgeschrieben.
  - **`guitar()`:** Vorberechnete `const`-Tabellen `GUITAR_FREQ_MUL: [[[f32; 8]; 7]; 3]` (`FRETS * TUNING`, Lanes `5..7` = `0.0`), `WEIGHTS8: [f32; 8]` und `GUITAR_LAG: [[f32; 8]; 3]`. Alle 5 Saiten berechnen Phasenfortschritt, `sine(p)`, `sine(2p)`, `sine(3p)`, `tri` und `spike` parallel in einem `__m256`-Durchlauf ohne innere Schleife; Summation der 5 aktiven Lanes in Original-Reihenfolge `((((w0 + w1) + w2) + w3) + w4)`.
  - **`bass()`:** Alle 5 Harmonischen (`[1.0, 2.001, 3.006, 4.012, 5.025, 0, 0, 0]`) in einem einzigen `__m256`-`sine_avx`-Aufruf.
  - **`drum()`:** Die 3–4 Membran-/Metall-Oszillatoren parallel in einem 128-Bit-SSE-Vektor (`__m128`, `sine_sse`).
- **4. Spurweises 64-Frame-Chunking in `Song::render()`:**
  - Teilt den Ausgabepuffer an `SCORE`-Event-Grenzen, `SONG_FRAMES` sowie den 6 festen Song-Abschnittsgrenzen (`46.4 s`, `66.15 s`, `74.6 s`, `94.43 s`, `118.0 s`, `138.85 s`) in Chunks von `n <= 64` Frames (keine Positions-Branches mehr im inneren Loop).
  - Überspringt inaktive Spuren (`v.env < 0.00006 && !room.active`) für den gesamten `n`-Frame-Chunk in `O(1)`.
  - Rendert aktive Spuren sequentiell in einen L1-lokalen `[[f32; 2]; 64]`-Mischpuffer und konvertiert anschließend per `pcm()` nach `i16`.

---

### 4.3 Intel-HDA-Treiber & Sub-Block-Ring-DMA ([`crates/boot/src/hda.rs`](../crates/boot/src/hda.rs))

- **1. PCI-Bus-0-Fastpath (`find_all_hda_controllers()`):**
  - Scannt zuerst Bus `0` (`dev 0..32`). Wurde dort bereits ein bekannter MacBook-PCH-Controller (`is_known_macbook()`) oder ein analoger Nicht-HDMI-Controller (`!is_hdmi_audio()`) gefunden, entfällt der Scan über Bus `1..=255` (~8.000 Port-I/Os gespart; auf A1502 werden dennoch beide Bus-0-Controller `00:03.0` HDMI + `00:1B.0` PCH für das Boot-Log erfasst).
- **2. Schnelleres Hardware-Polling, CORB-Batching & integrierte TSC-Kalibrierung:**
  - `reset_controller()`: `GCTL`-Polling mit `10 µs` statt `50 µs`; nach `CRST = 1` erst `600 µs` (> `521 µs` HDA-Spec) warten, dann bis `10 ms` in `200-µs`-Schritten auf `STATESTS != 0` (+ `200 µs` Settle für Zweit-Codecs) pollen.
  - **Überlappte TSC-Kalibrierung:** Während des notwendigen `10_000 µs` (`10 ms`) Power-Up-Waits nach `AFG -> D0` (`0x705`) misst `BackgroundAudio::start` direkt `tsc_hz` (`delta * 100`), sofern `tsc_hz == 0` übergeben wurde, und gibt den kalibrierten Wert zurück (0 ms Zusatzwartezeit).
  - `CorbRirb`: `5-µs`-RIRB-Polling statt `50 µs` sowie gebündeltes Senden reiner Set-Verben (`send_verbs_batch`) über den CORB-Ring mit gemeinsamem RIRB-Drain (automatischer Einzel-Fallback bei `use_immediate == true`).
- **3. Early-DMA-Start & 62,5-ms-Sub-Block-Pumping (`pump()`):**
  - Hardware-BDL behält `4 × 500 ms` (`RING_BLOCKS = 4`), Software-Nachfüllung teilt jeden Block in `SUB_SLICES_PER_BLOCK = 8` Teilscheiben (`3.000` Stereo-Frames = `62,5 ms` = `12.000 Bytes`).
  - `BackgroundAudio::start()` ruft `(*song_ptr).seek_initial_hit()` auf, rendert initial nur Block `0` (`500 ms`), nullt Blöcke `1..3` und setzt **sofort `SD_CTL = (HDA_STREAM_TAG << 20) | 0x02` (`RUN`)** (`write_block = 1, write_slice = 0`).
  - `BackgroundAudio::pump()`:
    - **MMIO-Drossel:** Wenn zuletzt kein freier Block vorlag und `now_tsc < self.next_lpib_poll_tsc` (`~5 ms` Intervall), kehrt `pump()` sofort nach einem `RDTSC`-Vergleich ohne PCI-MMIO-Read auf `SD_LPIB` zurück.
    - Rendert pro Aufruf bis zu `2` Sub-Slices (`125 ms` Audio in `< 0,3 ms` CPU-Zeit; automatischer Catch-up bei `>= 2` freien Blöcken) und flusht nur das geschriebene `12.000-Byte`-Fenster per `clflush`.
  - Mikrosekunden-Metriken (`init_us`, `first_block_us`, `last_render_us`, `max_render_us`) statt grob gerundeter Millisekunden.

---

### 4.4 Latenzoptimierte Boot-Sequenz ([`crates/boot/src/main.rs`](../crates/boot/src/main.rs))

1. Früher `poll_esc_pressed(st.con_in)`-Check direkt zu Beginn von `efi_main`.
2. **Sofortiger Aufruf von `BackgroundAudio::start(st.boot_services, 0)`** inklusive integrierter TSC-Kalibrierung (Fallback auf `calibrate_tsc_hz` mit `10_000 µs` nur falls kein HDA-Controller aktiv wurde).
3. Abfrage von `query_memory_stats`, `read_cpu_info`, `read_smbios_info`, `locate_gop` und `read_boot_duration_ms` mit zwischengeschaltetem `pump()`.
4. Kooperatives `Esc`-Erkennungsfenster (`5 × 25 ms = 125 ms`), in dessen Schleife `bg_audio.pump()` die verbleibenden Ringblöcke `1..3` auf volle `2.000 ms` Pufferreserve auffüllt, **während die Musik bereits spielt**.
5. Unveränderte Diagnose-Berichterstattung (`MirrorOut` für Konsole + `<timestamp>-boot.log`, ergänzt um `init_us` und `first_block_us`) sowie Mikrosekunden-Anzeige im Splashscreen.

---

## 5. Verifikationsplan

### 5.1 Automatisierte Prüfungen & QEMU/OVMF-KVM
1. **Host-Unit-Tests & AVX-Äquivalenztest:**
   ```bash
   make test
   RUSTFLAGS="-C target-feature=+avx" cargo test -p ferrum-common --release -- --nocapture
   ```
   - Prüft: Partitur-Ordnung, Blockgrößen-Invarianz (`512` vs. `66 + 446`), Loop-Wraparound bei `SONG_FRAMES`, `seek_initial_hit()` (`105 ms`), Silence-Gate-Verlustfreiheit, AVX-vs.-Skalar-Abweichung (`<= 1 LSB`) über den gesamten Song sowie Host-Durchsatzmessung für `2.000 ms` Audio.
2. **Formatierung & Lints (`-D warnings`):**
   ```bash
   make fmt
   make check
   make clippy
   ```
3. **UEFI-Release-Build, `target/esp`-Synchronisierung & GPT-USB-Image:**
   ```bash
   make esp-release
   make image-release
   ```
4. **Headless-QEMU/OVMF-KVM-Lauf mit HDA-WAV-Capture:**
   - Prüft im erzeugten `<timestamp>-boot.log` die neuen `init_us` / `first_block_us`-Werte.
   - Prüft in der aufgenommenen WAV-Datei den sofortigen Einsatz bei `~4 ms`, sauberen Pegel und `0` Underruns (`ur=0`).

### 5.2 Echte MacBook-Hardware
- Test-USB-Stick über `./scripts/update-usb-efi.sh` aktualisieren (internes macOS-Volume bleibt unangetastet).
- Auf **MacBook Pro A1278** (sowie optional **A1425** / **A1502**) booten:
  - Sofortigen Audio-Einsatz, flüssige 60-FPS-Animation ohne `500-ms`-Ruckler, `Esc`-Konsolenmodus und die gemessenen Mikrosekunden-Werte im neuen `<timestamp>-boot.log` gegen den M2-Stand (`41 ms` auf A1278, `33 ms` auf A1425) gegenprüfen.
