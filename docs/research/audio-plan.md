# Kombinierter Audio-Plan: 24-Bit-Transport, Bi-Amp-Crossover (`A1502`/`A1708`), `A1708`-Strategie (`CS8409`), 2×-Oversampling & Hybrid-Samples

## Überblick & Durchgehende Signalkette

Dieser Plan vereint alle offenen Audio-Ausbaustufen von **ϜerrumΩΣ** entlang der realen `#![no_std]`-Signalkette — von der Klangerzeugung in [`crates/common/src/audio_dt.rs`](../../crates/common/src/audio_dt.rs) bis zu den modellspezifischen HDA-/TDM-Strategien in [`crates/hal-audio/`](../../crates/hal-audio/src/lib.rs) — in **vier unabhängig umsetzbaren und einzeln testbaren Etappen**:

1. **Etappe 1 – `f32`-Gain-Fusion, `24-Bit`-HDA-Transport (`S24_in_32`) für alle MacBooks & Bi-Amp-Crossover auf `A1502` (`CS4208`):** Beseitigt den aktuellen `~6,8-Bit`-Quantisierungsflaschenhals (+48 dB SNR in leisen Passagen) und aktiviert echtes 2-Wege-Bi-Amping auf dem `A1502` über einen einzigen 4-Kanal-DMA-Stream (`0 B` Asset-Zuwachs).
2. **Etappe 2 – Neue Audio-Strategie `cs8409.rs` + `kernel.a1708` (`2880×1800`) für MacBook Pro A1708:** Bringt die digitale `CS8409`-HDA/TDM/I²C-Bridge (`1013:8409`), die vier `SSM3515`-Class-D-Smart-Amps (`ASP1`, nutzt das Crossover aus Etappe 1 `1:1` mit) und den `CS42L83`-Kopfhörer-Codec (`ASP2`) ans Laufen.
3. **Etappe 3 – `2×`-Oversampling (`96 → 48 kHz`) in der Gitarren-Synthese:** Reduziert nichtlineares Waveshaping-Aliasing in `tube`/`post` (`0 B` Asset-Zuwachs, `0 B` Heap, AVX 1.0 + SSE2-Pfad für `A1181`).
4. **Etappe 4 – Hybrid-Synthese mit QOA-/ADPCM-Drum-One-Shots & kurzer Cab-IR:** Ersetzt die reinen Sinus-/Noise-Drums und starren `CAB`-Biquads optional durch komprimierte CC0-/Eigen-One-Shots und eine `64–128`-Tap-Boxen-IR (`~55–120 KiB`, max. `<= 250 KiB`, `0 B` Heap).

*(Optionale DDSP-Folgepunkte zu Stufe B liegen separat in [`docs/backlog-plan.md`](../backlog-plan.md); WAV-Streaming von FAT folgt regulär in Sprint 11 laut [`docs/roadmap.md`](../roadmap.md).)*

```mermaid
flowchart LR
    subgraph Synth["ferrum-common::audio_dt (48 kHz f32, 0 B Heap)"]
        G1["Gitarren-Saiten\n(LEFT, RIGHT, LEAD)"] --> OS["Etappe 3:\n2x Oversampling (96 kHz)\ntube -> mids(0.238) -> post\n+ Halfband-Downsampler"]
        OS --> CAB["Etappe 4:\n64-128 Tap Cab-IR\n(Fallback: 6x RBJ-Biquad)"]
        DR["Etappe 4:\nQOA/ADPCM Drum-One-Shots\n(KICK, SNARE, TOMS, HAT, CRASH)"]
        BA["Prozeduraler Bass\n(BASS)"]
        CAB --> MIX["Stereo-Room & Mixer\n+ Etappe 1: f32-Gain-Fusion\n(MASTER_VOLUME * ChimeVolume)"]
        DR --> MIX
        BA --> MIX
    end

    subgraph HAL["ferrum-hal-audio (Ring-DMA 4 x 500 ms)"]
        MIX -->|"kein R24 (QEMU)"| S16["S16Stereo (0x0011)\n16-Bit + TPDF-Dither\n(384 KiB Ring)"]
        MIX -->|"A1181/A1278/A1425\noder HP auf A1502/A1708"| S24["S24In32Stereo (0x0031)\n24-in-32-Bit, 2ch Full-Range\n(768 KiB Ring)"]
        MIX -->|"Speaker auf A1502 & A1708"| XO["Etappe 1 & 2:\n75 Hz Subsonic-HPF +\n2,0 kHz Linkwitz-Riley-Weiche\nS24In32QuadBiAmp (0x0033, 1,5 MiB)"]
    end

    S24 --> ST1["realtek (ALC885) /\nintel-hda (CS4206)"]
    XO --> ST2["cirrus (A1502 CS4208\nDAC 0x03 Ch0..1 / 0x04 Ch2..3)"]
    XO --> ST3["Etappe 2: cs8409 (A1708\nASP1 TDM -> 4x SSM3515)"]
```

---

## Übergreifende Architektur- & SIMD-Invarianten

- **Dual-EFI & Core-2-Duo-Sicherheit (`A1181`):** Alle neuen DSP-Pfade in `ferrum-common` und `ferrum-hal-audio` (Gain-Fusion, Crossover, 2×-Oversampling, Cab-IR-Faltung) müssen einen **SSE2-/Skalar-Pfad ohne AVX und ohne SSE4.1** besitzen (`kernel.a1181` auf `Core 2 Duo`, `BOOTIA32.EFI`), während `BOOTX64.EFI` AVX-Helfer über `has_runtime_avx()` (`#[target_feature(enable = "avx")]`) und `kernel.a1278`–`a1708` statisches AVX 1.0 bzw. AVX2 nutzen.
- **Kein Heap im Audio-Hot-Loop:** Alle Filter-, Decoder- und Crossover-Zustände haben feste Größe (`#![no_std]`, `0 Bytes` `alloc`).
- **48-kHz-Basis bleibt erhalten:** Keine Umstellung des HDA-Streams auf `96/192 kHz` (bringt keinen hörbaren Gewinn gegenüber `48 kHz / 24 Bit` + lokalem `2×`-Amp-Oversampling, würde aber Ringpuffer- und DMA-Last verdoppeln).

---

## Etappe 1: `f32`-Gain-Fusion, `24-Bit`-HDA-Transport (alle Modelle) & Bi-Amp-Crossover (`A1502`)

### 1.1 Ursachenanalyse des aktuellen Auflösungsverlusts
Im bisherigen Pfad ([`crates/common/src/audio_dt.rs`](../../crates/common/src/audio_dt.rs) → [`crates/hal-audio/src/transport.rs`](../../crates/hal-audio/src/transport.rs)) wird zweimal gedämpft:
1. `audio_dt::pcm(x)` skaliert `f32` fest mit `MASTER_VOLUME = 0.05` (`-26,0 dB`) und schneidet per `as i16` ohne Dither ab (`max ≈ ±1.638`).
2. `transport::scale_pcm_q15` multipliziert das `i16`-Signal nochmals mit `ChimeVolume` (Default `0x40` = `64/127` → `volume_q15 = 2457` ≈ `7,5 %` / `-22,5 dB`).
- **Gemessene Folge (QEMU-WAV-Dump):** `peak = 110..114` (von `32.767`), `rms = 18..19` Stufen (`-49 dBFS`) → effektiv nur **`~6,8 Bit` Auflösung** (in Hallfahnen/Fade-Outs nur 3–4 Bit).
- **Gewinn durch `f32`-Gain-Fusion + `S24_in_32`:** Alle vier MacBook-Codec-Familien (`ALC885`, `CS4206`, `CS4208`, `CS8409`) unterstützen `24 Bit @ 48 kHz` (HDA `BITS = 0b011`, gültige 24 Bit signed im 32-Bit-LE-Container). Selbst bei `-48,5 dB` steigt die Auflösung von `±114` auf **`±29.000` Stufen (~14,8 Bit, +48 dB Rauschabstand)**.

### 1.2 Aktives Bi-Amping auf dem `A1502` (`CS4208`) ohne zweiten DMA-Stream
Auf dem `A1502` (`MacBookPro11,1`/`12,1`, `SSID 106B:7B00`) treibt `DAC 0x03` → Pin `0x12` die Hochtöner und `DAC 0x04` → Pin `0x13` die Tieftöner. Bisher erhielten beide über `0x706 = (HDA_STREAM_TAG << 4) | 0x0` denselben ungefilterten Stereo-Stream.
- Laut **Intel HDA 1.0a §7.3.3.11 (`SET_CHANNEL_STREAMID`, Verb `0x706`)** wählt das untere Nibble den Startkanal innerhalb eines Mehrkanal-Streams (`SD_FMT = 0x0033`: `48 kHz`, `24-in-32-Bit`, `4` Kanäle `[Ch0=L_tw, Ch1=R_tw, Ch2=L_wf, Ch3=R_wf]`):
  - **Lautsprecher aktiv (`!hp_plugged`, `GPIO = 0x01`):**
    - `DAC 0x03` (Tweeter → Pin `0x12`): `0x706 = (HDA_STREAM_TAG << 4) | 0x0` (Kanäle `0..1`), `0x200 = 0x0033`
    - `DAC 0x04` (Woofer → Pin `0x13`): `0x706 = (HDA_STREAM_TAG << 4) | 0x2` (Kanäle `2..3`), `0x200 = 0x0033`
    - `DAC 0x02` (Headphone → Pin `0x10`): `0x706 = 0x00` (stumm)
  - **Kopfhörer eingesteckt (`hp_plugged`, PinSense Bit 31 auf `0x10`, `GPIO = 0x02`):**
    - Stream wechselt auf **`S24In32Stereo` (`0x0031`, 2ch Full-Range ohne Crossover)**
    - `DAC 0x02` (HP): `0x706 = (HDA_STREAM_TAG << 4) | 0x0`, `0x200 = 0x0031`; `DAC 0x03`/`0x04` auf `0x00`.

### 1.3 Konkrete Datei-Änderungen (Etappe 1)
- **[`crates/common/src/lib.rs`](../../crates/common/src/lib.rs):**
  - Neues `#[repr(u8)] pub enum PcmStreamFormat { S16Stereo = 0, S24In32Stereo = 1, S24In32QuadBiAmp = 2 }` in `AudioHandoffState` (nutzt ein bestehendes Padding-Byte; `FERRUM_BOOT_ABI_VERSION` **`7 → 8`** inkl. `const`-Offset-/Size-Asserts).
  - `PcmSource` um `render_stereo_f32(&mut self, out_lr: &mut [[f32; 2]])` ergänzen (`render_i16` bleibt als Wrapper erhalten).
- **[`crates/common/src/audio_dt.rs`](../../crates/common/src/audio_dt.rs):**
  - Soft-Knee-Limiter (`a > 0.79`) + `MASTER_VOLUME` in `f32` belassen, ohne verfrühten `as i16`-Cast.
- **[NEW] `crates/hal-audio/src/crossover.rs`:**
  - `#![no_std]`-`BiAmpCrossover`: pro Seite `75 Hz` Butterworth-HPF (2. Ordnung, Gehäuseschutz) + `2.000 Hz` Linkwitz-Riley-Weiche (`LR2`/`LR4`, Koeffizienten aus [`tools/audio-ddsp/rbj.py`](../../tools/audio-ddsp/rbj.py)) → packt `[L_tw, R_tw, L_wf, R_wf]` als 24-Bit signed in `i32` (`[-8_388_607, +8_388_607]`).
- **[`crates/hal-audio/src/strategy/mod.rs`](../../crates/hal-audio/src/strategy/mod.rs) & [`transport.rs`](../../crates/hal-audio/src/transport.rs):**
  - `CodecConfigResult::stream_format: PcmStreamFormat`.
  - `codec_supports_24bit(...)` prüft HDA-Parameter `0xF00/0x0A` (Bit 19 = `R24`): `intel_hda.rs` (`A1278`/`A1425`) und `realtek.rs` (`A1181`) wählen bei `R24` automatisch `S24In32Stereo` (`0x0031`), sonst `S16Stereo` (`0x0011` + deterministischer `xorshift32`-TPDF-Dither für QEMU).
  - **PCM-DMA-Allokation erst nach `configure_codec()`** in exakter Zielgröße für `4 × 500 ms`: `384 KiB` (`S16Stereo`), `768 KiB` (`S24In32Stereo`) bzw. `1.536 KiB` (`S24In32QuadBiAmp`).

---

## Etappe 2: Audio-Strategie `cs8409.rs` & `kernel.a1708` (`MacBook Pro A1708`)

### 2.1 Hardware-Architektur & Sicherheitsregeln des A1708
- **Zielmodelle (13" Non-Touch Bar, 2× Thunderbolt 3):**
  - `MacBookPro13,1` (Late 2016, Skylake, Sunrise Point-LP HDA `8086:9D70`, `SSID 106B:3300`)
  - `MacBookPro14,1` (Mid 2017, Kaby Lake `i5-7360U`, Sunrise Point-LP HDA `8086:9D71`, `SSID 106B:3900`)
  - *(Abgrenzung: `MacBookPro13,2`/`14,2` ist das Touch-Bar-Modell **A1706** mit `MAX98706`-Amps und muss in `sysinfo.rs` und über die `SSID`-Prüfung strikt getrennt bleiben!)*
- **VT-d / DMA:** `prefer_direct_dma = false` → nutzt `EFI_PCI_IO_PROTOCOL` (`EfiBootServicesData`).
- **Digitale HDA/TDM/I²C-Bridge `CS8409` (`1013:8409`, `CS8409_VENDOR_NID = 0x47`):**
  - **`ASP1` (4ch TDM):** Speist **4× Analog Devices `SSM3515`** Class-D-Smart-Amps (`[L_tw, R_tw, L_wf, R_wf]`, nutzt `crossover.rs` und `S24In32QuadBiAmp` aus Etappe 1 identisch zum `A1502`).
  - **`ASP2` (I²S):** Speist den **Cirrus Logic `CS42L83`** Headset-Codec inkl. Jack-Sense (`S24In32Stereo`).
  - **I²C-Zugriff:** Über Koeffizienten-Register `0x56..0x5D` auf `NID 0x47` mit festen Polling-Timeouts (`stall_us`).
- **Lautsprecher-Schutzregel:** Da zwischen `CS8409` und `SSM3515` kein analoger HDA-Out-Amp liegt, **muss** `SSM3515` Register `0x03` (`DAC_VOLUME`) vor Stream-Start zwingend auf einen konservativen Deckenpegel programmiert werden; bei unbekannter `CS8409`-`SSID` bleiben die Amps stumm.

### 2.2 Konkrete Datei-Änderungen (Etappe 2)
1. **Stufe 2a – Read-Only-Probe & `kernel.a1708` (`2880×1800`!):**
   - [`crates/boot/src/sysinfo.rs`](../../crates/boot/src/sysinfo.rs) & [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs): `"MacBookPro13,1" | "MacBookPro14,1" => HardwareTarget::A1708` (entfernt `MacBookPro14,2`), `MacBook-Treffer: ja (A1181/A1278/A1425/A1502/A1708)`.
   - [`crates/hal-audio/src/transport.rs`](../../crates/hal-audio/src/transport.rs): PCI-IDs `8086:9D70` und `8086:9D71` aufnehmen; `CODEC_CS8409 = 0x1013_8409` in `strategy/mod.rs`.
   - **`2880×1800`-Retina-Puffer für `target-a1708`:** Laut [`docs/audio-benchmarks.md`](../audio-benchmarks.md) nutzt das `MacBookPro14,1` im GOP **`2880×1800`** (größer als `2560×1600` auf A1425/A1502) → `SPRITE_MAX_W`/`SPRITE_MAX_H`, Kompositions-Zeilenpuffer und `FOOTER_BAND_BUF` in [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs) sowie [`atlas.rs`](../../crates/kernel/src/graphics/atlas.rs) für `target-a1708` passend dimensionieren.
   - **UI-Konsistenz (gemäß `AGENTS.md`):** `header.rs` (`"MacBookPro14,1 · A1708"`, `"Kaby Lake · AVX2"`), `main.rs` (`"a1708/cs8409"`, Prompt `"ferrum@a1708"`, `"SoftPipe active"`).
   - Erster USB-Boot auf dem `MacBookPro14,1` schreibt `A1708-*-boot.log` zur Live-Verifikation von `SSID`, `STATESTS`, `PAT-WC` und `2880×1800`-Darstellung.
2. **Stufe 2b – Freischaltung von `crates/hal-audio/src/strategy/cs8409.rs`:**
   - `AudioStrategyKind::Cs8409 = 4`, Feature `cs8409` (`hal-audio`) → `audio-cs8409` / `hw-a1708` (`hal`) → `target-a1708` (`kernel`, gebaut mit `targets/x86_64-unknown-none-broadwell.json` nach `target/kernels/kernel.a1708`).
   - Gemeinsamen LP-PCH-Helfer `prepare_intel_lp_hda_controller` (`CGCTL.MISCBDCGE`, PCIe-Cap `0x10` `DEVC.NOSNOOP`) in `strategy/mod.rs` zwischen `cirrus.rs` und `cs8409.rs` teilen.
   - `CS8409`-Clock/PLL/TDM-Setup + `CS42L83` Jack-Sense + `SSM3515` Bring-up mit `DAC_VOLUME`-Cap und Stufentest ab kleinem `ChimeVolume` (`16/127`).

---

## Etappe 3: `2×`-Oversampling für die prozedurale Gitarren-Synthese (`ferrum-common`)

### 3.1 Aliasing-Quellen in `audio_dt.rs`
Der raue „Chiptune“-Beigeschmack in hohen Lagen entsteht durch nichtlineares Waveshaping `sat(a) = a * (27 + a²) / (27 + 9a²)` (`[-3.0, 3.0]`) bei `48 kHz` sowie steile Knicke in `spike = (1.0 - 20.0 * |p - 0.23|).max(0.0)` und `tri = 1.0 - 4.0 * |p - 0.5|`:

| Stelle | Funktion | Drive / Signal | Aliasing-Risiko | Priorität |
|---|---|---|---|---|
| **Gitarre – Vorstufe (`tube`)** | `guitar()` | `drive = 2.95..4.5` + `pick` + `spike`/`tri` | **Sehr hoch** (Hauptursache) | **1 (Pflicht)** |
| **Gitarre – Endstufe (`post`)** | `guitar()` | `2.5 * (tube - 0.73 * mids) + 0.24 * tight` | **Sehr hoch** (2. Sättigung in Reihe) | **1 (Pflicht)** |
| **Bass (`amp`)** | `bass()` | `1.09 * (body + bite) * velocity` | Niedrig–mittel | 2 (Optional) |
| **Kick (`sound`)** | `drum()` | `1.42 * body` (tiefe Sinusse) | Sehr niedrig | 3 (Entfällt bei Etappe 4) |

### 3.2 Technisches Design & Umsetzung (Etappe 3)
- **Fokus:** `2×`-Oversampling (`96 kHz`) gezielt für die **3 Gitarrenspuren** (`LEFT`, `RIGHT`, `LEAD`); die übrigen 6 Spuren bleiben auf `48 kHz`.
- **Grenzfrequenz-Invariante für `mids`:** Der Einpol-Tiefpass zwischen `tube` und `post` nutzt bei `48 kHz` `k = 0.42` → bei `96 kHz` zwingend auf **`k_os = 1 - sqrt(1 - 0.42) ≈ 0.238`** umrechnen, damit der Gitarren-Ton nicht dumpf oder verschoben klingt.
- **Zwei Varianten auf dem Host gegeneinander benchmarken:**
  1. *Amp-Block-Oversampling:* `tight (48 kHz)` → `2× Upsample` → `tube → mids(0.238) → post` (`2×`) → `HalfbandDownsampler2x` (kurzes Polyphase-Halfband-FIR `7–11` Taps oder 2-stufiges Allpass-HIIR im `Voice`-Struct, `< 64 B` Zustand, in `SILENT` und `trigger()` genullt).
  2. *Direkter 2×-Oszillator-Schritt (`1 / 96_000`):* Falls `spike`/`tri` bei hohen `LEAD`-Noten schon vor `tube` hörbar aliasen — spart das Upsampling-Filter und benötigt nur den `HalfbandDownsampler2x` nach `post`.
- **SIMD & ABI:** Strikt skalar/SSE2-kompatibel für `A1181` + Runtime-/Static-AVX für `A1278`–`A1708`; **keine** ABI-Änderung an `BootInfo`.

---

## Etappe 4: Hybrid-Synthese mit komprimierten Drum-One-Shots & Cab-IR (`ferrum-common`)

### 4.1 Warum Hybrid-Aufteilung?
Maximale Klangverbesserung pro Kilobyte bei weiterhin **0 Bytes Heap** und ohne externe Crates:

| Komponente | Aktuell (`audio_dt.rs`) | Hybrid-Ansatz | Budget (ca. QOA ~3,2 Bit/Sample) |
|---|---|---|---|
| **`KICK`** | Sinus-Pitch-Drop + `sat()` | `0,35 s` @ `24 kHz` Mono + lin./kub. Interpolation | ~3,5 KiB |
| **`SNARE`** | Sinus + Rauschen | `0,40 s` @ `48 kHz` Mono | ~7,7 KiB |
| **`TOMS`** | Sinus-Pitch-Drop | `0,45 s` @ `24 kHz` Mono (per Pitch für 2–3 Toms) | ~4,5 KiB |
| **`HAT` (closed / open)** | 4 inharm. Sinusse (`a*c+b*d`) + Noise | `0,12 s` + `0,45 s` @ `48 kHz` Mono (`carry`-Choke ~1 ms) | ~11,0 KiB |
| **`CRASH`** | 4 inharm. Sinusse + HP-Noise | `~1,2 s` @ `48 kHz` Mono + sanftes Tail-Fade/Reverb | ~23,0 KiB |
| **Gitarren-Box (`CAB`)** | 6 feste RBJ-Biquads | Kurze **Mono-Cab-IR** (`64–128` `f32`-Taps ≈ `1,3–2,7 ms`) | ~0,5–1,0 KiB |
| **Gitarren & Bass** | Prozedural (+ Etappe 3 `2×` OS) | Bleiben prozedural (spart mehrere MiB!) | **0 KiB** |

**Gesamtbudget:** **~50–55 KiB** (selbst mit 2 Velocity-Layern `< 110 KiB`; hartes Abnahmelimit **`<= 250 KiB`**).

### 4.2 Codec, Faltung & Lizenz-Invarianten (Etappe 4)
- **Codec:** **QOA (`Quite OK Audio`, ~3,2 Bit/Sample, 5:1)** bevorzugt wegen saubererer Becken-Höhen (~100–140 Zeilen `#![no_std]`-Rust ohne Heap; Alternativ-MVP: `IMA ADPCM`, 4 Bit/Sample, ~50 Zeilen).
- **Zeitbereichs-Cab-IR statt FFT:** Direkte `64`- oder `128`-Tap-Ringpuffer-Faltung für die 3 Gitarrenspuren (`convolve_ir_avx` mit `_mm256_mul_ps` + `_mm256_add_ps` ohne FMA3 + **SSE2-Fallback `_mm_mul_ps` + `_mm_add_ps` für `A1181`!**); `RMS`-pegelneutral gegen das bisherige `CAB` normiert.
- **Natürlichkeit & Knackfreiheit:**
  - Gegen „Maschinengewehr-Effekt“ bei schnellen Hi-Hats: subtile Pitch-, `velocity`- und Start-Offset-Variation über `v.seed`.
  - Beim Retrigger / Open→Closed-Hi-Hat-Choke: bestehendes `~1 ms` `carry`-Crossfade in `voice_frame()` beibehalten.
- **Feature-Flag & Lizenz-Sicherheit:**
  - Hinter Cargo-Feature (z. B. `audio-hybrid-samples`) schaltbar halten, damit die rein prozedurale Synthese als Referenz/A-B-Vergleich erhalten bleibt.
  - **Öffentliches Repo:** Ausschließlich selbst synthetisierte/aufgenommene oder nachweislich **CC0 / Public Domain**-Samples & -IRs mit Lizenznotiz einchecken.

---

## Gemeinsame Verifikation & Abnahmekriterien (alle Etappen)

1. **Automatisierte Tests & CI-Gleichlauf (`make fmt && make test && make clippy && make esp-release && make image-release`):**
   - **SNR-/24-Bit-Test (Etappe 1):** Peak in `S24_in_32` bei Default-Volume `64/127` `> 20.000` LSB-Stufen (statt `114`), `0` Clipping bei `127/127`.
   - **Crossover-Stabilität & Summenfrequenzgang (Etappe 1/2):** Jury-/Schur-Polradius `r < 0.9999`, Tiefton `< 100 Hz` auf Tweeter-Kanälen `> 24 dB` gedämpft.
   - **Strategie-Mocks (`MockVerbBus`, Etappe 1/2):** `cirrus.rs` (`0x0033` + `0x706 = 0x10/0x12` vs. HP `0x0031`) sowie `cs8409.rs` (I²C-Timeouts, `SSM3515` `DAC_VOLUME`-Cap, `CS42L83` HP-Umschaltung).
   - **Decoder- & Oversampling-Tests (Etappe 3/4):** End-of-Stream-Sicherheit, `NaN`/`Inf`-Freiheit, Stille-Gate am Song-Ende.
2. **ISA- & Größen-Audit:**
   - `/usr/bin/llvm-objdump -d` auf `BOOTIA32.EFI` und `kernel.a1181`: weiterhin **`0` AVX/VEX/SSE4.1-Instruktionen**.
   - Strategie-Isolation in den LZ4-gepackten Kerneln (`realtek` nur in `kernel.a1181`, `intel-hda` in `a1278`/`a1425`, `cirrus` in `a1502`, `cs8409` in `a1708`).
3. **QEMU- & Hardware-Benchmarks (`docs/audio-benchmarks.md`):**
   - QEMU `-cpu core2duo` (`A1181`) + `-enable-kvm -cpu host` (`A1278`) inkl. WAV-Analyse und `screendump`-Check für `A1708`.
   - Reale Mess- und Hörtests vom separaten `FERRUMOS`-USB-Stick auf **`MacBook5,2` (`A1181`)**, **`A1278`**, **`A1425`**, **`A1502`** (Bi-Amp vs. Kopfhörer) und **`MacBookPro14,1` (`A1708`)** mit Fortschreibung von `Init`, `Block0` und `splash_init_ms` in [`docs/audio-benchmarks.md`](../audio-benchmarks.md).
