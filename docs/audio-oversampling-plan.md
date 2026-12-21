# Plan: Oversampling für die prozedurale Audio-Synthese (`ferrum-common`)

**Ziel:** Den charakteristischen „8-Bit-/Chiptune“-Aliasing-Effekt in [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) bei **0 Bytes zusätzlichem Sample-Speicher**, **0 Bytes Heap** und minimaler CPU-Zusatzlast deutlich reduzieren.

**Kontext:** Die Synthese läuft bereits in **48 kHz, 16-Bit Stereo** mit Hardware-AVX (1.0) auf `A1278`/`A1425` (Ivy Bridge) und `A1502` (Broadwell). Der raue Retro-Beigeschmack entsteht nicht durch die Bit-Tiefe, sondern vor allem durch **starkes Waveshaping (`sat()`) ohne Oversampling** sowie scharfe Wellenform-Knicke (`spike`, `tri`).

---

## 1. Ist-Analyse der Aliasing-Quellen

In [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) gibt es vier `sat()`-Aufrufe (`a * (27 + a²) / (27 + 9a²)`, geclampt auf `[-3.0, 3.0]`):

| Stelle | Datei / Zeile | Drive / Signal | Aliasing-Risiko | Priorität |
|---|---|---|---|---|
| **Gitarre – Vorstufe (`tube`)** | `guitar()` (~Z. 495) | `drive = 2.95..4.5` + `pick` + `spike`/`tri` | **Sehr hoch** (Hauptursache) | **1 (Pflicht)** |
| **Gitarre – Endstufe (`post`)** | `guitar()` (~Z. 497) | `2.5 * (tube - 0.73 * mids) + 0.24 * tight` | **Sehr hoch** (zweite Sättigung in Reihe) | **1 (Pflicht)** |
| **Bass (`amp`)** | `bass()` (~Z. 549) | `1.09 * (body + bite) * velocity` | Niedrig–mittel (nur bei hohem `bite`/Noise) | 2 (Optional) |
| **Kick (`sound`)** | `drum()` (~Z. 588) | `1.42 * body` (tiefe Sinus-Oszillatoren) | Sehr niedrig (kaum Hochfrequenz-Energie) | 3 (Optional) |

Zusätzlich enthält die Gitarren-Stimme bereits **vor** `sat()` spektrale Energie oberhalb von `24 kHz` (Nyquist):
- `spike = (1.0 - 20.0 * |p - 0.23|).max(0.0)` erzeugt einen sehr steilen, kurzen Puls pro Periode.
- `tri = 1.0 - 4.0 * |p - 0.5|` erzeugt scharfe Knicke bei `p = 0.0` und `p = 0.5`.

---

## 2. Architektur-Entscheidungen

| Thema | Entscheidung | Begründung |
|---|---|---|
| **Oversampling-Faktor** | **2× (96 kHz)** als Standard; **4× (192 kHz)** nur optional für A/B-Benchmark | 2× halbiert den CPU-Aufwand gegenüber 4×, fängt aber bei kubischem/rationalem Soft-Clipper (`sat()`) bereits den Großteil der hörbaren Aliasing-Faltungen unterhalb 16 kHz ab. |
| **Umfang Stufe 1** | Nur **beide Gitarren-Sättigungsstufen (`tube` → `mids` → `post`)** inkl. `guitar()`-Spuren (`LEFT`, `RIGHT`, `LEAD`) | Dort entsteht der weitaus größte Teil des rauen Klangs; 6 von 9 Spuren (`BASS`, Drums, Becken) bleiben zunächst unverändert schnell. |
| **Filter-Typ** | **Polyphase-Halfband-FIR (kurz, z. B. 7–11 Taps)** *oder* **2-stufiges Allpass-Halfband-IIR (HIIR-Prinzip)** | Komplett `#![no_std]`, feste Array-Größe im `Voice`-Struct (nur wenige `f32`-Zustände), kein Heap, deterministisch, gut inline-/AVX-fähig. |
| **SIMD-Vorgaben** | **Strikt AVX 1.0 + SSE2** + skalarer Fallback | Ivy Bridge (`A1278`, `A1425`) besitzt weder AVX2/FMA3 noch sollte SSE4.1 vorausgesetzt werden. |
| **ABI / Handoff** | **Keine** Änderung an `BootInfo` / `AudioHandoffState` | `FERRUM_BOOT_ABI_VERSION` bleibt unverändert; die Änderung liegt gekapselt in `ferrum_common::audio_dt`. |
| **Filter-Skalierung bei 2×** | Einpol-Tiefpass `mids` zwischen `tube` und `post` an `96 kHz` anpassen | Bei `48 kHz` gilt `k = 0.42`. Für identische Grenzfrequenz bei `96 kHz` gilt `k_os = 1 - sqrt(1 - k) ≈ 0.238`. |

---

## 3. Technischer Ablauf für 2×-Oversampling in `guitar()`

```mermaid
flowchart LR
    A["Oszillator + Pick (48 kHz)\n`tight`"] --> B["2× Upsampling\n(96 kHz, 2 Sub-Samples)"]
    B --> C["Stufe 1: `tube = sat(...)`\n(96 kHz)"]
    C --> D["`mids = low(..., k_os=0.238)`\n(96 kHz)"]
    D --> E["Stufe 2: `post = sat(...)`\n(96 kHz)"]
    E --> F["2× Halfband-Tiefpass\n+ Dezimierung auf 48 kHz"]
    F --> G["`mid`-Filter & `CAB`-Biquads\n(48 kHz, unverändert)"]
```

### Alternativ-Variante (wenn `spike`/`tri` selbst aliasen)
Wenn der Hörtest zeigt, dass nach dem Oversampling von `tube`/`post` noch Aliasing-Pfeifen bei hohen Lead-Noten hörbar ist, wird die **Oszillator-Schleife selbst mit 2×-Zeitschritt (`1 / 96_000`)** berechnet und direkt in `sat()` eingespeist – dann entfällt sogar das Upsampling-Filter vor `tube`, und es wird **nur ein Dezimierungsfilter** nach `post` benötigt.

**Vorteil dieser Variante:**
- Nur **1 Filter** statt Upsampling + Downsampling.
- Weniger Gruppenlaufzeit und einfacherer Zustand im `Voice`-Struct.
- **Nachteil:** Oszillator-Phase und `sine_avx` laufen doppelt so oft pro Gitarrenspur (bei maximal 3 Gitarrenspuren auf `A1278` dank AVX 1.0 aber gut messbar).

> **Empfehlung:** Erst **Oversampling um den Amp-Block** (`Upsample → tube → mids → post → Downsample`) umsetzen, gegen die **2×-Oszillator-Variante** auf dem Host vergleichen (Klang + `ns/frame`) und die bessere Variante beibehalten.

---

## 4. Konkreter Umsetzungsplan

### Phase 1: Amp-Block extrahieren & Host-Referenz sichern
1. In [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) den unveränderten Referenzklang über einen kleinen Host-Test oder CLI-Hilfslauf als WAV/Roh-PCM exportieren (Baseline für A/B-Hörtest & Spektrumanalyse).
2. Die Zeilen `tight` → `tube` → `mids` → `post` in `guitar()` in eine kleine `#[inline(always)]`-Funktion `guitar_amp_step(...)` auslagern.
3. Prüfen, ob bestehende Unit-Tests (`render_matches_next_stems_and_silence_gate` u. ä.) unverändert bestehen.

### Phase 2: `HalfbandDownsampler2x` & Amp-Oversampling implementieren
1. Kleinen, heap-freien `#![no_std]`-Filtertyp direkt in [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) ergänzen (fester Zustand im `Voice`-Struct, z. B. `os_prev: f32` + Allpass-/FIR-Verzögerungsarray; in `SILENT` und `trigger()` sauber zurücksetzen).
2. Für `LEFT`, `RIGHT` und `LEAD` pro 48-kHz-Frame:
   - Lineares oder Polyphase-Upsampling auf 2 Sub-Samples (`s0`, `s1`) bei `96 kHz` (optional Vergleich mit direktem 2×-Oszillator-Schritt).
   - `guitar_amp_step` zweimal ausführen (mit `k_os = 0.238` für `mids`).
   - Ergebnis durch den `HalfbandDownsampler2x` auf `48 kHz` dezimieren und in `mid` / `CAB` einspeisen.
3. Bei `trigger()` und nach Stille-Gate die Filterzustände auf `0.0` zurücksetzen, damit kein DC-Rest oder Knacksen entsteht.

### Phase 3: Optionaler Feinschliff (falls noch zu „digital“)
1. `spike` und `tri` in `guitar()` bei `48 kHz` leicht entschärfen oder per 2×-Oszillator-Schritt bandbegrenzen.
2. Vergleichsmessung: bringt 2×-Oversampling bei `bass()` (`amp`) oder `4×` bei `guitar()` noch einen hörbaren Vorteil im Verhältnis zur CPU-Zeit?
3. Optionales Nachführen der Hüllkurven-Konstanten nur, wenn `guitar()` komplett mit `96 kHz` läuft (sonst bleiben `bend`, `edge`, `attack`, `env` unverändert bei `48 kHz`).

### Phase 4: Verifikation, Benchmarks & Dokumentation
1. **Host-Tests & Lints:**
   - `cargo test -p ferrum-common -p ferrum-kernel`
   - `cargo clippy -p ferrum-common -p ferrum-kernel -- -D warnings`
   - `make clippy && make esp-release`
2. **Spektral- & A/B-Hörtest (Host):**
   - Hohe Lead-Passagen (`LEAD`) und stark verzerrte Powerchords (`LEFT`/`RIGHT`) vor und nach Oversampling als WAV rendern und vergleichen (besonders Höhen/Aliasing oberhalb ~8–16 kHz).
3. **Performance-Prüfung:**
   - `Block0` (`500 ms`) und volle `2.000 ms` Audio-Synthesezeit in QEMU/OVMF messen.
   - Auf echter Hardware (**A1278**, anschließend **A1425** / **A1502**) per USB-Stick (`./scripts/update-usb-efi.sh`) testen und Ergebnisse in [`docs/audio-benchmarks.md`](audio-benchmarks.md) fortschreiben.
4. **Abgleich `target/esp`:** Nach `--release`-Build `target/esp/EFI/BOOT/BOOTX64.EFI` und `*-kernel.img` synchronisieren.

---

## 5. Abnahmekriterien & Risiken

### Abnahmekriterien
- **Speicher:** `0 Bytes` zusätzliche Audio-Samples, `0 Bytes` Heap; vernachlässigbarer Zuwachs in `Voice` (< 64 Bytes pro Spur).
- **Echtzeit-Safety:** Synthesezeit für `2.000 ms` Audio bleibt auch auf `A1278` (Ivy Bridge, AVX 1.0) weit unter dem Echtzeit-Budget (Ziel: `< 2×` der bisherigen Synthesezeit, kein Underrun in `pump()`).
- **Klang:** Hörbar weichere, weniger „sägende“ Höhen bei den verzerrten Gitarrenspuren ohne Lautstärke- oder EQ-Einbruch.
- **Stabilität:** Kein Clipping/NaN/Inf in den Filterzuständen, keine Regression in `make test` / `make clippy` / `make esp-release`.

### Risiken & Gegenmaßnahmen
- **Klang wird zu dumpf:** Falscher Tiefpass-Cutoff oder nicht skaliertes `mids` (`0.42` statt `0.238`). Gegenmaßnahme: Halfband-Cutoff strikt nahe `22–24 kHz` halten und `mids`-Frequenzgang per A/B-Test abgleichen.
- **Erhöhte CPU-Last beim Booten (Time-to-First-Sound):** Nur die **3 Gitarrenspuren** oversampeln (nicht `BASS`/Drums), Filterzustand klein und verzweigungsfrei halten.
- **Erwartungsmanagement:** Oversampling entfernt **Aliasing** (den „digitalen Säge“-Anteil), macht aus prozeduraler Synthese aber noch keine echte Studio-Gitarre oder echte Becken. Für einen noch größeren Sprung bleiben später kleine komprimierte Samples (Hybrid) oder **Opus/WAV** (vgl. Sprint 11 in [`docs/roadmap.md`](roadmap.md)).
