# Plan: DDSP-optimierte Synthese-Parameter (Offline-Training, `ferrum-common`)

**Ziel:** Den Klang der rein prozeduralen `#![no_std]`-Synthese in [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) durch **offline optimierte / DDSP-trainierte Instrument- und Abschnittsparameter** natürlicher machen – mit **minimalem Zusatzspeicher** (`~20–150 KiB`, Ziel deutlich `< 200 KiB`) und **0 Bytes Heap**.

**Abgrenzung:**
- Basis-Klangbereinigung (Aliasing) erfolgt zuerst über [`docs/audio-oversampling-plan.md`](audio-oversampling-plan.md).
- Echte komprimierte Drum-One-Shots / Cab-IR werden separat in [`docs/audio-hybrid-samples-plan.md`](audio-hybrid-samples-plan.md) geplant.
- **Keine** neuronale Wellenform-Inferenz im Kernel; trainiert wird ausschließlich **offline auf dem Host** (Python/PyTorch oder JAX), im Kernel laufen nur kompakte Parameter-Tabellen bzw. leichte `f32`/`i16`-DSP-Stufen.

---

## 1. Grundidee (DDSP statt Wave-NN)

Statt ein neuronales Netz die `48.000` Samples/s direkt vorhersagen zu lassen, wird ein **differenzierbares Modell der bestehenden `audio_dt`-Synthese** gegen ein Ziel-Audio (Referenz-Aufnahme / hochwertiges Studio-Rendering derselben Partitur `SCORE`) optimiert:

```mermaid
flowchart LR
    subgraph Offline["Host (Offline-Training)"]
        R["Referenz-Audio\n(Ziel-Klang pro Spur/Abschnitt)"] --> L["Multi-Scale\nSTFT-Loss"]
        P["Lernbare Parameter\n(Oberton-Gewichte, Drive,\nFilter, Hüllkurven, IR)"] --> S["Differenzierbares\nDSP-Modell (PyTorch/JAX)"]
        S --> L
        L -->|"Gradient Descent"| P
        P --> E["Quantisierung &\nRust-Codegen\n(`const` / Binärblock)"]
    end

    subgraph Kernel["FerrumOS Kernel / Bootloader (`no_std`)"]
        E --> A["`crates/common/src/audio_dt.rs`\n(AVX 1.0 + skalarer Fallback)"]
        A --> O["48 kHz Stereo PCM\n(0 B Heap)"]
    end
```

### Was sich gut optimieren lässt vs. was begrenzt bleibt
- **Sehr gut:** Harmonische Gewichte (`WEIGHTS`, `BASS_MUL`), `drive`/Sättigungskurven (`tube`, `post`), `CAB`-Biquad-Koeffizienten, Hüllkurven-Abklingfaktoren (`env`, `edge`, `attack`, `bend`), pro-Spur-EQ/Mix (`LEVEL`, `PAN`, `SEND`) sowie zeitabhängige **Makro-Automationen** (z. B. je Song-Abschnitt oder alle `10–20 ms` pro aktiver Note).
- **Begrenzt:** Hochkomplexe Transienten (Becken-Schimmer, Pick-Scrape, echte Snare-Teppich-Textur) bleiben mit rein parametrischen Sinus-/Rausch-Oszillatoren prinzipbedingt synthetisch.

---

## 2. Zwei Ausbaustufen (Speicher vs. Klanggewinn)

| Stufe | Inhalt | Zusatzspeicher | Aufwand |
|---|---|---|---|
| **Stufe A: Globale / Abschnitts-Presets** | Optimierte `CAB`-Filter, Drive-, Oberton-, Hüllkurven- und Mix-Konstanten pro Spur (und optional pro Song-Abschnitt) | **< 2 KiB** (praktisch 0 B) | **Klein–Mittel** |
| **Stufe B: Zeitveränderliche Hüllkurven-Frames** | Pro Spur kompakte, quantisierte Steuerkurven (`10 ms`–`20 ms` Raster: z. B. Helligkeit, Drive, Filter-Cutoff, Noise-Anteil) | **~20–150 KiB** (quantisiert `u8`/`i8` + Delta/RLE) | **Mittel–Hoch** |

> **Empfehlung:** Mit **Stufe A** starten (sofort direkt in die bestehenden Konstanten von [`audio_dt.rs`](../crates/common/src/audio_dt.rs) einsetzbar, **kein** neues Format nötig) und erst bei Bedarf um **Stufe B** erweitern.

---

## 3. Architektur- & Repo-Invarianten

- **Keine Laufzeit-Abhängigkeit zu ML-Frameworks:** Alle Trainings-Skripte liegen außerhalb von `crates/` (z. B. in einem eigenen `tools/audio-ddsp/`-Verzeichnis). Der Cargo-Workspace bleibt reines `#![no_std]`-Rust ohne neue Crates.
- **SIMD:** Laufzeit-Code in `ferrum-common` bleibt strikt **AVX 1.0 + SSE2** + skalarer Fallback (kein AVX2/FMA3, kein SSE4.1).
- **ABI:** `BootInfo` und `AudioHandoffState` bleiben unverändert (`FERRUM_BOOT_ABI_VERSION` unverändert).
- **Lizenz-/Rechte-Sicherheit:** Keine urheberrechtlich geschützten Fremd-Aufnahmen als Referenz-Audio oder Trainierte-Daten-Quelle ins öffentliche Repo committen; nur eigene oder frei lizenzierte Stems/Signale nutzen.

---

## 4. Konkreter Umsetzungsplan

### Phase 1: Ziel-Spezifikation & Referenz-Export
1. Festlegen, welche Spuren zuerst optimiert werden (**Empfehlung:** `LEFT`/`RIGHT`/`LEAD` und `BASS`, danach `KICK`/`SNARE`).
2. Sauberes Referenz-Signal (z. B. aus einer DAW mit echten Amp-Sims/Gitarren-Stems oder einem hochwertigen Referenz-Synth) **zeitgleich zu `SCORE`** auf `48 kHz` ausspielen – **außerhalb** des Repos ablegen.
3. Kleines Analyse-Skript auf dem Host: vergleicht aktuelle `audio_dt.rs`-Ausgabe per Multi-Scale-STFT-Spektrum mit der Referenz.

### Phase 2: Differenzierbares DSP-Modell & Offline-Optimierung (Stufe A)
1. Die bestehenden Funktionen aus [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) (`sine`, `sat`, `cabinet`, `guitar`, `bass`, `drum`) in Python/PyTorch (oder JAX) möglichst 1:1 nachbauen.
2. Trainings-Loss definieren:
   - **Multi-Scale-STFT-Loss** (Fenster z. B. `256, 512, 1024, 2048`) für Klangfarbe & Oberwellen.
   - **Loudness-/RMS-Hüllkurven-Loss** für konsistente Lautstärke/Dynamik (verhindert Clipping).
   - **Stabilitäts-Nebenbedingung** für `CAB`-Biquads (Pole strikt im Einheitskreis halten, sonst Schwingung/NaN im Kernel!).
3. Optimierte Konstanten nach Stufe A exportieren und per Script in Rust-`const`-Tabellen übersetzen.

### Phase 3: Optionale zeitveränderliche Steuerung (Stufe B)
1. Falls Stufe A den Klang noch zu statisch lässt: pro aktivem Instrument Steuerparameter im `10 ms`–`20 ms`-Raster (nur wenn die Spur tatsächlich aktiv ist!) extrahieren.
2. Auf `i8`/`u8` quantisieren (inkl. fester Skalierungsfaktoren `min`/`max` pro Kanal) und optional einfach delta-/RLE-komprimieren.
3. In [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) linear zwischen zwei Rasterpunkten interpolieren – verzweigungsarm und heap-frei.

### Phase 4: Verifikation & Benchmarks
1. **Numerische Sicherheit:** Host-Unit-Test prüft für alle optimierten `CAB`-Biquads und Parameter-Sätze, dass keine `NaN`/`Inf`-Werte oder Pegelübersteuerungen über den gesamten `174 s`-Song entstehen.
2. **Qualitätsvergleich:** A/B-WAV-Rendering (Baseline vs. Oversampling vs. Oversampling+DDSP) und STFT-Abstand dokumentieren.
3. **Host-, QEMU- & Hardware-Checks:**
   - `cargo test -p ferrum-common -p ferrum-kernel`
   - `make clippy && make esp-release`
   - Laufzeitmessung (`Block0` und `2.000 ms`) in [`docs/audio-benchmarks.md`](audio-benchmarks.md) fortschreiben (insb. `A1278` Ivy Bridge, `A1425`, `A1502`).

---

## 5. Abnahmekriterien & Risiken

### Abnahmekriterien
- **Speicher:** Stufe A `< 2 KiB` Zusatzspeicher; Stufe B strikt `< 200 KiB` gesamt; **0 Bytes Heap**.
- **Stabilität:** Alle Biquad-Filter nachweislich stabil (kein Aufschaukeln, kein NaN/Inf, keine Clipping-Spitzen).
- **Performance:** Keine nennenswerte Verschlechterung der Synthesezeit (Stufe A: **~0 %** Overhead).
- **Klang:** Nachweislich geringerer Multi-Scale-STFT-Loss zur Referenz und hörbar ausgewogenere Mitten/Höhen.

### Risiken & Gegenmaßnahmen
- **Instabile Biquads nach Training:** Durch direkte Parametrisierung über Frequenz/Q/Gain (RBJ-Formel) statt roher `a1`/`a2`-Koeffizienten ausschließen.
- **Overfitting auf ein einzelnes Segment:** Über mehrere repräsentative Abschnitte des Songs gleichzeitig optimieren (Intro, Powerchord-Riff, Solo, Muffled-Teil).
- **Diskrepanz PyTorch ↔ `no_std`-Rust:** `sine`-Parabelnäherung und `sat()`-Formel exakt angleichen; am Ende das echte Rust-Rendering erneut gegen die Referenz prüfen.
