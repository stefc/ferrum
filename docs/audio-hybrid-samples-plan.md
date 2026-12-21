# Plan: Hybrid-Synthese mit komprimierten Drum-One-Shots & Cab-IR (`ferrum-common`)

**Ziel:** Den größten hörbaren Sprung weg vom „80er-Drumcomputer-/Chiptune“-Sound erreichen, indem **Drums, Becken und Gitarren-Boxensimulation** durch winzige, `#![no_std]`-komprimierte **ADPCM- oder QOA-Daten** ersetzt werden, während Bass- und Gitarren-Riffs weiterhin prozedural (platzsparend!) erzeugt werden.

**Speicherziel:** **~100–250 KiB** für alle One-Shots + kurze Cab-IR zusammen (**0 Bytes Heap**, **keine** externen Audio-Crates erforderlich).

**Abgrenzung:**
- Aliasing-Reduktion der verzerrten Gitarren: [`docs/audio-oversampling-plan.md`](audio-oversampling-plan.md).
- Offline-Parameteroptimierung (DDSP): [`docs/audio-ddsp-plan.md`](audio-ddsp-plan.md).
- Vollständige Songs als Datei (z. B. WAV/Opus von FAT): Sprint 11 in [`docs/roadmap.md`](roadmap.md).

---

## 1. Warum genau diese Aufteilung (Hybrid)?

In [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) entfällt die maximale Wahrnehmungs-Steigerung pro Byte auf drei Stellen:

| Komponente | Aktuell (`audio_dt.rs`) | Hybrid-Ansatz | Geschätzter Speicher |
|---|---|---|---|
| **Kick / Snare / Toms** | 3–4 Sinus-Oszillatoren + Pitch-Drop + Rauschen | Je 1–2 kurze **Mono-One-Shots** (Pitch-/Velocity-moduliert) | ~35–70 KiB |
| **Hi-Hat (closed/open) & Crash** | 4 inharmonische Sinus-Oszillatoren (`a*c + b*d`) + HP-Noise | Kurze **Mono-One-Shots** (Crash kürzer + sanftes Fade-Out/Layering) | ~55–120 KiB |
| **Gitarren-Box (`CAB`)** | 6 feste Biquads pro Box | **1 kurze Mono-Impulsantwort (IR)** (`64–128` Taps @ 48 kHz ≈ `1,3–2,7 ms`) | ~1–4 KiB (unkompr. `f32`) |
| **Gitarren & Bass** | Prozedurale Saiten + `sat()` (+ Oversampling) | Bleiben prozedural (spart mehrere MiB!) | **0 Bytes** |

> **Faustregel:** Schon **ein einziges** echtes Snare-/Hi-Hat-/Crash-Transienten-Sample + eine echte Cab-IR verändern den Gesamteindruck dramatischer als das doppelte Tuning an Sinus-Drum-Parametern.

---

## 2. Codec-Auswahl für `#![no_std]` (Minimal-Aufwand & kleine Daten)

| Codec | Kompression vs. 16-Bit-PCM | Decoder-Größe | Heap nötig? | Empfehlung |
|---|---|---|---|---|
| **IMA ADPCM (4 Bit/Sample)** | **4:1** (z. B. 48 kHz Mono ≈ **24 KiB/s**, 24 kHz Mono ≈ **12 KiB/s**) | ~40–60 Zeilen Rust | Nein | **Sehr einfach, super für Start/MVP** |
| **QOA (Quite OK Audio, ~3,2 Bit/Sample)** | **5:1** (~20 KiB/s @ 48 kHz Mono), deutlich sauberere Höhen als IMA ADPCM | ~100–140 Zeilen Rust | Nein | **Beste Qualität pro Byte bei minimalem Code** |
| **Opus / Vorbis** | **10–20:1** | Großer C-/Rust-Port | Oft ja / komplex | Overkill für kurze One-Shots |

**Empfehlung:**
- **Stufe 1 (MVP):** `IMA ADPCM` (4 Bit) **oder direkt `QOA`** (bessere Becken-Höhen bei ~20 % weniger Platz).
- **Samplerate-Trick:**
  - `KICK` & `TOMS`: **`24 kHz`** (oder `16 kHz`) Mono mit linearer/kubischer Interpolation auf `48 kHz` → kaum Qualitätsverlust, halber Speicher!
  - `SNARE`: **`32–48 kHz`** Mono.
  - `HAT` & `CRASH`: **`48 kHz`** Mono (Höhen bleiben spritzig), `CRASH` ggf. kurz (`~0,8–1,2 s`) und hinten mit sauberem künstlichen Decay/Reverb verlängert.

### Beispiel-Budget (QOA ~3,2 Bit/Sample)
- `KICK` (`0,35 s` @ `24 kHz` Mono): **~3,5 KiB**
- `SNARE` (`0,40 s` @ `48 kHz` Mono): **~7,7 KiB**
- `TOM` (`0,45 s` @ `24 kHz` Mono, per Pitch für 2–3 Toms): **~4,5 KiB**
- `HAT` closed (`0,12 s` @ `48 kHz`) + open (`0,45 s` @ `48 kHz`): **~11 KiB**
- `CRASH` (`1,2 s` @ `48 kHz` Mono, mit sanftem Tail-Fade): **~23 KiB**
- `CAB`-IR (`128` Taps `f32` Mono, gemeinsam oder 2 Varianten): **~0,5–1 KiB**
- **Summe:** **~50–55 KiB** für das komplette Schlagzeug + Boxen-IR (bei 2 Velocity-Layern immer noch `< 110 KiB`!).

---

## 3. Laufzeit-Architektur (`no_std`, heap-frei)

```mermaid
flowchart LR
    subgraph Drums["Drum-Spuren (KICK, SNARE, TOMS, HAT, CRASH)"]
        D1["Trigger aus `SCORE`\n(`velocity`, `color`/Pitch)"] --> D2["Streaming-Decoder\n(ADPCM / QOA, kein Heap)"]
        D2 --> D3["Lineares Resampling\n(24/32 -> 48 kHz)\n+ Decay-Envelopes"]
    end

    subgraph Guitars["Gitarren-Spuren (LEFT, RIGHT, LEAD)"]
        G1["Prozedurale Saiten\n+ `sat()` (2× OS)"] --> G2["Kurze Cab-IR-Faltung\n(`64–128` Taps Ringpuffer)"]
    end

    D3 --> M["Mixer / Spatial / Master\n(48 kHz Stereo `i16`)"]
    G2 --> M
```

### Performance-Hinweis für die Cab-IR (Ivy Bridge, AVX 1.0)
- Eine direkte Zeitbereichs-Faltung mit `64` oder `128` Taps ist für **3 Gitarrenspuren** (`LEFT`, `RIGHT`, `LEAD`) auf `A1278` dank **AVX 1.0** (`_mm256_mul_ps` + `_mm256_add_ps`, ohne FMA3!) extrem günstig:
  - `64` Taps = `8` Vektor-Multiplikationen + Additionen pro Sample (`~16–24` Takte/Sample).
- Falls die IR auf `128` Taps steigt, einfach vorab auf den `target/esp`-Build messen und in [`docs/audio-benchmarks.md`](audio-benchmarks.md) vergleichen.
- **Keine** FFT-Faltung nötig (spart Komplexität, Latenz und RAM).

### Invarianten
- **Decoder-Zustand im `Voice`-Struct:** nur wenige Integer/Index-Felder (`sample_pos`, `frac`, `predictor`, `step_index`, etc.), komplett ohne `alloc`.
- **Fallback-Schalter:** Feature-Flag in `ferrum-common` (z. B. `audio-hybrid-samples`) oder Compile-Time-Switch, damit die rein prozedurale Baseline für A/B-Tests und Größenvergleiche erhalten bleibt.
- **ABI:** `BootInfo` und `AudioHandoffState` bleiben unverändert (`FERRUM_BOOT_ABI_VERSION` unverändert).
- **Lizenz-Sicherheit:** Ausschließlich selbst erzeugte oder **CC0-/Public-Domain-One-Shots** und **eigene/CC0-IRs** ins öffentliche Repository aufnehmen (mit Quellen-/Lizenzhinweis).

---

## 4. Konkreter Umsetzungsplan

### Phase 1: Offline-Encoder & Sample-Asset-Pipeline
1. Kleine Lizenz-saubere (CC0 / selbst generierte) One-Shots (`kick`, `snare`, `tom`, `hat_closed`, `hat_open`, `crash`) und eine kurze `128`-Tap-Cab-IR auswählen und normalisieren (DC-Offset entfernen, saubere Zero-Crossings).
2. Kleines Host-Tool/Skript erstellen, das WAV → `IMA ADPCM` oder `QOA` konvertiert und als kompakte Byte-Slices (z. B. `crates/common/src/audio_samples.rs` oder `include_bytes!`) bereitstellt.
3. Cab-IR (`64` oder `128` `f32`-Taps) auf maximale Stabilität & Pegelneutralität (`RMS`-Match gegen `CAB`) normieren.

### Phase 2: `#![no_std]`-Decoder & Cab-IR-Faltung
1. Kleinen, heap-freien Decoder (`AdpcmDecoder` oder `QoaDecoder`) in `ferrum-common` implementieren + Unit-Tests gegen unkomprimierte Referenz-WAVs (max. Abweichung, kein Panicking bei End-of-Stream).
2. In [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs):
   - Für `KICK`/`SNARE`/`TOMS`/`HAT`/`CRASH` das Decoding mit `trigger()` starten und mit einfachem `velocity`/`color`-Pitch-Scaling auslesen.
   - Für `HAT` (open→closed Choke) beim neuen Trigger sanftes kurzes Ausblenden (`carry`) beibehalten.
   - `cabinet()` optional durch `convolve_ir_avx()` (AVX 1.0 + skalarer Fallback) ersetzen.

### Phase 3: Mix-Abgleich & Klangprüfung
1. Pegel der neuen Drum-Samples an die bestehenden `LEVEL`/`SEND`/`PAN`-Werte angleichen (Host-A/B-Vergleich gegen die prozedurale Baseline).
2. Prüfen, ob **alle** Spuren sauber ausklingen (Stille-Gate `rooms[lane].active` & One-Shot-Ende am Boot-Schluss).

### Phase 4: Verifikation, Größen- & Performance-Check
1. **Binary-Größe prüfen:** Differenz von `target/ferrumOs.efi64` und `*-kernel.img` messen (Ziel: **`< 150–250 KiB`** Zuwachs).
2. **Host-Tests & CI-Gleichlauf:**
   - `cargo test -p ferrum-common -p ferrum-kernel`
   - `make clippy && make esp-release`
3. **Benchmarks:** `Block0` (`500 ms`) und `2.000 ms` Synthesezeit in QEMU/OVMF sowie auf echter Hardware (**A1278**, **A1425**, **A1502**) messen und in [`docs/audio-benchmarks.md`](audio-benchmarks.md) eintragen.
4. **`target/esp` synchron halten** und USB-Update über `./scripts/update-usb-efi.sh` durchführen.

---

## 5. Abnahmekriterien & Risiken

### Abnahmekriterien
- **Speicher:** Gesamter Asset-Zuwachs (Drums + Cab-IR + Decoder) **`<= 250 KiB`** (ideal **`~60–120 KiB`**), **0 Bytes Heap**.
- **Code-Größe / Wartbarkeit:** Keine externen Audio-Crates nötig; Decoder + IR-Faltung sauber unit-getestet.
- **Performance:** Synthesezeit für `2.000 ms` Audio bleibt auch auf `A1278` (AVX 1.0) klar im Echtzeit-Budget.
- **Klang:** Drums & Becken klingen deutlich natürlicher/punchiger als die reinen Sinus-/Ringmod-Drums; Gitarren verlieren die künstliche „Dose“-Resonanz.

### Risiken & Gegenmaßnahmen
- **Lizenzfehler im öffentlichen Repo:** Nur nachweislich CC0 / selbst synthetisierte / selbst aufgenommene Samples und IRs committen; Lizenznotiz neben den Assets ablegen.
- **Maschinengewehr-Effekt bei wiederholten Drums (z. B. schnelle Hi-Hats):** Leichte `velocity`-, Pitch- und Start-Offset-Variation oder kurzes zufälliges `noise`-Transient pro Anschlag über `v.seed` ergänzen.
- **Decompression-Knackser beim Choke/Retrigger:** Wie bisher mit kurzem `carry`-Crossfade (`~1 ms`) in `voice_frame()` überblenden.
- **Höhere Boot-Binary-Größe:** `ferrum-boot` und `ferrum-kernel` teilen sich `ferrum-common` – bei Bedarf One-Shots nur einmal ablegen bzw. später von FAT laden (Sprint 11).
