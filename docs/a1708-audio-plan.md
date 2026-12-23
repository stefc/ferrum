# Implementierungsplan: Audio-Strategie A1708 (`CS8409`), 24-Bit-Upgrade (alle Modelle) & Bi-Amp-Crossover (`A1502` + `A1708`)

## Zielsetzung

Dieser kombinierte Plan vereint drei eng verzahnte Ausbaustufen für `ferrum-common` und `ferrum-hal-audio`:

1. **Flächendeckendes Klangqualitäts-Upgrade für alle MacBooks (`A1181`, `A1278`, `A1425`, `A1502`, `A1708`):**
   - Behebung der aktuellen doppelten Pegelabsenkung (`MASTER_VOLUME = 0.05` → `i16`-Truncation → `scale_pcm_q15`), die das Signal bislang auf effektiv **~6,8 Bit (`peak = 110..114` Stufen)** reduziert.
   - Umstellung auf **`f32`-Gain-Fusion** direkt vor der Quantisierung sowie **native 24-Bit-HDA-Ausgabe (`S24_LE` im 32-Bit-Container, `48 kHz`)** auf allen Codecs mit `R24`-Support (mit gedithertem `16-Bit`-Fallback für QEMU `ich9-intel-hda`).
2. **Gemeinsames digitales 2-Wege-Bi-Amp-Crossover (`A1502` + `A1708`):**
   - Sowohl das **MacBook Pro A1502** (`CS4208`: Tweeter-DAC `0x03` → Pin `0x12`, Woofer-DAC `0x04` → Pin `0x13`) als auch das **MacBook Pro A1708** (`CS8409` → `4× SSM3515` über `ASP1`-TDM) besitzen physisch getrennte Hoch- und Tieftöner.
   - Über **einen einzigen 4-Kanal-HDA-DMA-Stream** (`SD_FMT = 0x0033`, `[L_tw, R_tw, L_wf, R_wf]`) und eine gemeinsame `#![no_std]`-Linkwitz-Riley-Frequenzweiche (`crossover.rs`) erhalten beide Plattformen echtes aktives Bi-Amping ohne zweiten DMA-Ring.
3. **Neue isolierte Audio-Strategie `cs8409.rs` + `kernel.a1708` für das MacBook Pro A1708 (`MacBookPro13,1` / `MacBookPro14,1`):**
   - Unterstützung für Intel Sunrise Point-LP HDA (`8086:9D70` / `8086:9D71`, VT-d über `EFI_PCI_IO_PROTOCOL`), die digitale `CS8409`-HDA/TDM/I²C-Bridge (`1013:8409`, `Vendor-NID 0x47`), die vier `SSM3515`-Smart-Amplifier (`ASP1`) und den `CS42L83`-Kopfhörer-Codec (`ASP2`).

---

## 1. Technische Klangqualitäts-Analyse

### 1.1 Aktueller Flaschenhals (alle Modelle): Doppelte Dämpfung & frühe `i16`-Truncation

Im bisherigen Signalfluss ([`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) → [`crates/hal-audio/src/transport.rs`](../crates/hal-audio/src/transport.rs)) wird zweimal gedämpft:

1. **`audio_dt::pcm`:** Multipliziert das `f32`-Synthesesignal fest mit `MASTER_VOLUME = 0.05` (**`-26,0 dB`**) und schneidet per `as i16` ohne Dithering ab (`max ≈ ±1.638`).
2. **`transport::scale_pcm_q15`:** Teilt die bereits auf `i16` quantisierten Samples nochmals in Festkomma-Arithmetik durch `ChimeVolume` (Default `0x40` = `64/127` → `volume_q15 = 2457` ≈ **`7,5 %` / `-22,5 dB`**).

**Messbefund (aus QEMU-WAV-Mitschnitten):**
- `peak = 110..114` (von `32.767`), `rms = 18..19` LSB-Stufen (**`-49 dBFS`**).
- Effektiv bleiben nur **`~6,8 Bit` Auflösung** übrig; in Hallfahnen (`Room`), Becken-Ausklang (`CRASH`/`HAT`) und im Fade-Out sinkt die Auflösung auf **3–4 Bit** (Quantisierungsrauschen / Treppenstufen-Verzerrung).

**Lösung für alle Targets (`~0 %` CPU-Mehrkosten):**
- **`f32`-Gain-Fusion:** `MASTER_VOLUME * volume_gain_f32` wird direkt im `f32`-Ausgangspfad von `Song` verrechnet, sodass nur **einmal** am Ende auf das Hardware-Zielformat gerundet wird.
- **`S24_in_32`-HDA-Transport (`24 Bit` gültig in `32-Bit`-LE-Container, HDA `BITS = 0b011`):**
  - Alle vier echten MacBook-Codec-Familien (`ALC885`/`ALC889A` auf `A1181`, `CS4206`/`4207` auf `A1278`/`A1425`, `CS4208` auf `A1502`, `CS8409`+`SSM3515`/`CS42L83` auf `A1708`) unterstützen `24 Bit @ 48 kHz`.
  - Selbst bei `-48,5 dB` Hintergrundpegel steigt die effektive Auflösung von `±114` Stufen (**6,8 Bit**) auf **`±29.000` Stufen (~14,8 Bit)** (+48 dB Rauschabstand in leisen Passagen).
- **TPDF-Dithering auf dem `16-Bit`-Fallback (QEMU):** Deterministischer `xorshift32`-Dither (`±0,5 LSB`) verhindert nichtlineare Truncation-Verzerrungen, falls ein virtueller Codec nur `16 Bit` meldet.

### 1.2 Aktives digitales 2-Wege-Bi-Amping auf `A1502` (`CS4208`) **und** `A1708` (`CS8409`)

Beide Retina-Baureihen besitzen vier interne Lautsprecher-Treiber (Left Tweeter, Right Tweeter, Left Woofer, Right Woofer):

- **Bisher auf dem `A1502` ([`crates/hal-audio/src/strategy/cirrus.rs`](../crates/hal-audio/src/strategy/cirrus.rs)):**
  `DAC 0x03` (Tweeter → Pin `0x12`) und `DAC 0x04` (Woofer → Pin `0x13`) werden beide mit `SET_CHANNEL_STREAMID` (`0x706`) auf **`Lowest Channel = 0`** desselben 2-Kanal-Streams gesetzt. Hochtöner und Tieftöner erhalten dadurch ungefiltert exakt dasselbe Full-Range-Signal (`33 Hz` Bass-Pedal auf den Hochtönern; Phaseninterferenz im Überlappungsbereich `1,5–5 kHz`).
- **Warum für `A1502` kein zweiter DMA-Stream nötig ist (HDA 1.0a §7.3.3.11):**
  Verb `0x706` kodiert `(stream_tag << 4) | lowest_channel`. Mit **einem einzigen 4-Kanal-Stream** (`SD_FMT = 0x0033`: `48 kHz`, `24-in-32-Bit`, `NUM_CHAN = 3` → 4 Kanäle `[Ch0, Ch1, Ch2, Ch3]`) greift:
  - auf **`A1502` (`CS4208`, Lautsprecher aktiv):**
    - `DAC 0x03` (Tweeter → Pin `0x12`): `0x706 = (HDA_STREAM_TAG << 4) | 0x0` → liest **Kanäle `0 & 1` (`L_tw, R_tw`)**
    - `DAC 0x04` (Woofer → Pin `0x13`): `0x706 = (HDA_STREAM_TAG << 4) | 0x2` → liest **Kanäle `2 & 3` (`L_wf, R_wf`)**
    - `DAC 0x02` (Headphone → Pin `0x10`): `0x706 = 0x00` (abgekoppelt)
  - auf **`A1708` (`CS8409`, Lautsprecher aktiv):**
    - `ASP1`-TDM verteilt exakt dieselben 4 Kanäle `[L_tw, R_tw, L_wf, R_wf]` auf die vier `SSM3515`-Smart-Amps!
  - **Bei eingestecktem Kopfhörer (`A1502` Pin `0x10` bzw. `A1708` `CS42L83` an `ASP2`):**
    Beide Strategien melden `PcmStreamFormat::S24In32Stereo` (`0x0031`, 2 Kanäle **ohne** Frequenzweiche), sodass Kopfhörer ein lineares Full-Range-Signal erhalten.

**Gemeinsame `#![no_std]`-Frequenzweiche (`crates/hal-audio/src/crossover.rs`):**
- Pro Stereoseite:
  1. **Subsonic-Schutz-Hochpass (`2. Ordnung Butterworth @ 75 Hz`):** Entlastet die flachen MacBook-Tieftöner von unhörbarem Hub und verhindert Gehäusescheppern.
  2. **Phasenstarre Linkwitz-Riley-Weiche (`LR2` bzw. `LR4 @ 2.000 Hz`):** Teilt das Signal in Woofer-Tiefpass und Tweeter-Hochpass (flache Summen-Amplitude, keine Kammfilter-Auslöschung, physischer Schutz der `A1708`/`A1502`-Tweeter vor Tiefton).
- Koeffizienten werden offline mit [`tools/audio-ddsp/rbj.py`](../tools/audio-ddsp/rbj.py) berechnet und per Unit-Test Jury-/Schur-stabilitätsgeprüft.

### 1.3 Bewusste Abgrenzung
- **Keine Erhöhung der Sample-Rate auf `96/192 kHz`:** Alle Biquads (`CAB`) und Zeitkonstanten in `audio_dt.rs` sind fest auf `48 kHz` ausgelegt; `48 kHz / 24 Bit` liefert bereits den vollen hörbaren Qualitätsgewinn ohne doppelten CPU-/DMA-Verbrauch.

---

## 2. Hardware-Topologie der vier Audio-Strategien im Überblick

```mermaid
flowchart TD
    SONG["ferrum_common::audio_dt::Song\n48 kHz f32 + direkte Gain-Fusion (ChimeVolume)"]
    FMT{"Codec & PinSense\n(configure_codec)"}

    S16["S16Stereo (0x0011)\n16-Bit + TPDF-Dither, 2ch\n(QEMU Fallback, 384 KiB Ring)"]
    S24["S24In32Stereo (0x0031)\n24-in-32-Bit, 2ch Full-Range\n(A1181, A1278, A1425 + HP auf A1502/A1708, 768 KiB Ring)"]
    Q24["S24In32QuadBiAmp (0x0033)\n24-in-32-Bit, 4ch LR-Crossover [L_tw, R_tw, L_wf, R_wf]\n(A1502 CS4208 DAC 0x03/0x04 & A1708 CS8409 4x SSM3515, 1,5 MiB Ring)"]

    SONG --> FMT
    FMT -->|"kein R24"| S16
    FMT -->|"2ch Speaker / Kopfhörer"| S24
    FMT -->|"Bi-Amp Speaker"| Q24
```

### Besonderheiten des MacBook Pro A1708 (`cs8409.rs`)
- **Zielmodelle (Non-Touch Bar, 2× Thunderbolt 3):**
  - `MacBookPro13,1` (Late 2016, Skylake, Sunrise Point-LP HDA `8086:9D70`, `SSID 106B:3300`)
  - `MacBookPro14,1` (Mid 2017, Kaby Lake `i5-7360U`, Sunrise Point-LP HDA `8086:9D71`, `SSID 106B:3900`)
  - *(Abgrenzung: `MacBookPro13,2`/`14,2` ist das Touch-Bar-Modell **A1706** mit `MAX98706`-Amps statt `SSM3515` und darf nicht blind mit der `SSM3515`-I²C-Sequenz initialisiert werden!)*
- **DMA / VT-d:** Wie beim `A1502` ist Apple-EFI-VT-d aktiv → `prefer_direct_dma = false` (`EFI_PCI_IO_PROTOCOL` mit `EfiBootServicesData`).
- **I²C-Bridge über `CS8409_VENDOR_NID` (`0x47`):**
  Der `CS8409` (`1013:8409`) besitzt keine analogen Lautsprecher-Ausgänge, sondern steuert über Coefficient-Register (`0x56..0x5D` auf `NID 0x47`) einen internen I²C-Master an:
  - **`ASP1` (TDM):** 4× **Analog Devices `SSM3515`** digitale Class-D-Amps (`Reg 0x02` Power/48 kHz, `Reg 0x03` `DAC_VOLUME`).
  - **`ASP2` (I²S):** **Cirrus Logic `CS42L83`** Headset-Codec inkl. Jack-Sense.
- **Sicherheits-Invariante für `SSM3515`:** Vor dem Start des TDM-Streams muss `Reg 0x03` (`DAC_VOLUME`) aller `SSM3515` zwingend auf einen konservativen Hardware-Deckenpegel begrenzt werden, da kein analoger HDA-Out-Amp dazwischenliegt.

---

## 3. Geplante Änderungen nach Komponenten

### 3.1 `ferrum-common` (ABI v8, `PcmStreamFormat` & `f32`-Gain-Fusion)

#### [MODIFY] [`crates/common/src/lib.rs`](../crates/common/src/lib.rs)
- `AudioStrategyKind::Cs8409 = 4` ergänzen.
- Neues `#[repr(u8)]`-Enum für Handoff & Transport:
  ```rust
  #[repr(u8)]
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum PcmStreamFormat {
      /// 48 kHz, 16-Bit signed LE, 2 Kanäle (`SD_FMT = 0x0011`, 4 B/Frame).
      S16Stereo = 0,
      /// 48 kHz, 24-Bit signed in 32-Bit LE Container, 2 Kanäle (`SD_FMT = 0x0031`, 8 B/Frame).
      S24In32Stereo = 1,
      /// 48 kHz, 24-Bit signed in 32-Bit LE Container, 4 Kanäle `[L_tw, R_tw, L_wf, R_wf]` (`SD_FMT = 0x0033`, 16 B/Frame).
      S24In32QuadBiAmp = 2,
  }
  ```
- `AudioHandoffState`: `pub stream_format: PcmStreamFormat` in eines der vorhandenen Padding-Bytes (`_pad` / `_pad_end`) legen, sodass die Gesamtgröße (`88 B`) stabil bleibt, **trotzdem** gemäß Projektregel `FERRUM_BOOT_ABI_VERSION` von **`7` auf `8`** erhöhen und `size_of`/`offset_of!`-Asserts aktualisieren.
- `PcmSource`:
  - Neuer Primärpfad `fn render_stereo_f32(&mut self, out_lr: &mut [[f32; 2]])` (oder blockweise `CHUNK_FRAMES = 64`), aus dem der Transport wahlweise `S16Stereo` (mit TPDF-Dither), `S24In32Stereo` oder über `crossover.rs` `S24In32QuadBiAmp` erzeugt — mit einmaliger `f32`-Gain-Multiplikation!
  - `render_i16` bleibt als bequemer Wrapper für bestehende Unit-Tests erhalten.

#### [MODIFY] [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs)
- Extrahiert den Soft-Knee-Limiter (`a > 0.79`) vor der `i16`-Skalierung in `soft_limit_f32(x: f32) -> f32` (skaliert mit `MASTER_VOLUME = 0.05` in `f32`, ohne verfrühten `as i16`-Cast), sodass die volle 24-Bit-Mantisse von `f32` für `S24_in_32` und das Crossover erhalten bleibt.

---

### 3.2 `ferrum-hal-audio` (Dynamischer 24-Bit-/4ch-Transport, Crossover, `cirrus.rs` & `cs8409.rs`)

#### [NEW] `crates/hal-audio/src/crossover.rs`
- Kompakter `#![no_std]`-2→4-Kanal-Bi-Amp-Prozessor (`BiAmpCrossover`):
  - Zustandsbehaftet über Blockgrenzen hinweg (wichtig für nahtloses `pump()`!).
  - Hinweis für Bootloader→Kernel-Handoff: Der winzige Filterzustand (`12 × f32 = 48 Bytes` für Links/Rechts Subsonic-HPF + LR-Weiche) startet im Kernel glatt bzw. kann optional im `Song`/Handoff oder per 32-Sample-Warmup ohne Knacksen übernommen werden.
  - Wandelt `[L, R]` (`f32`, bereits mit `volume_gain_f32` skaliert) direkt in `[i32; 4]` (`[L_tw, R_tw, L_wf, R_wf]`, 24-Bit signed geclampt auf `[-8_388_607, +8_388_607]`) um.

#### [MODIFY] [`crates/hal-audio/src/transport.rs`](../crates/hal-audio/src/transport.rs)
- `HdaPciDevice`: ergänzt `(0x8086, 0x9D70)` (*Intel Sunrise Point-LP HDA (A1708 2016)*) und `(0x8086, 0x9D71)` (*Intel Sunrise Point-LP HDA (A1708 2017)*) inkl. `is_known_macbook()`.
- **PCM-Puffer-Allokation erst nach `configure_codec()`:**
  `ctrl_cpu`/`ctrl_dma` (4 KiB für CORB/RIRB/BDL) wird vor dem Codec-Init reserviert, `pcm_cpu`/`pcm_dma` erst **nachdem** `active_strategy.configure_codec(...)` das gewählte `cfg.stream_format` zurückgegeben hat:
  - `S16Stereo` (`0x0011`): `4 × 96 KiB = 384 KiB`
  - `S24In32Stereo` (`0x0031`): `4 × 192 KiB = 768 KiB`
  - `S24In32QuadBiAmp` (`0x0033`): `4 × 384 KiB = 1.536 KiB`
- `SD_FMT` wird mit `cfg.stream_format.hda_format_code()` statt fest `0x0011` programmiert; `boot.log` weist Format & Bittiefe explizit aus (z. B. `24-Bit 4ch Bi-Amp` vs. `24-Bit Stereo` vs. `16-Bit Stereo`).

#### [MODIFY] [`crates/hal-audio/src/strategy/mod.rs`](../crates/hal-audio/src/strategy/mod.rs)
- `CODEC_CS8409 = 0x1013_8409` + `codec_description()`.
- `CodecConfigResult` erhält `pub stream_format: PcmStreamFormat`.
- Neuer Helfer ` codec_supports_24bit(platform, verbs, cad, afg_nid, dac_nid) -> bool` prüft HDA-Parameter `0xF00 / 0x0A` (*Supported PCM Size, Rates*, Bit 19 = `R24`, Bit 6 = `48 kHz`):
  - `configure_generic_hda_widgets` (genutzt von **`intel_hda.rs`** für `A1278`/`A1425` und **`realtek.rs`** für `A1181`) programmiert die DACs automatisch auf **`0x0031` (`S24In32Stereo`)**, sobald `R24` unterstützt wird, und fällt sonst (z. B. in QEMU) sauber auf `0x0011` (`S16Stereo`) zurück!
- Deduplizierter LP-PCH-PCI-Helfer `prepare_intel_lp_hda_controller(...)` (`D3hot → D0`, `MSE|BME`, `TCSEL = TC0`, `CGCTL.MISCBDCGE`, PCIe-Cap `0x10` `DEVC.NOSNOOP`), gemeinsam genutzt von `cirrus.rs` und `cs8409.rs`.

#### [MODIFY] [`crates/hal-audio/src/strategy/cirrus.rs`](../crates/hal-audio/src/strategy/cirrus.rs)
- **Bi-Amp-Upgrade für `A1502` (`CS4208`):**
  1. Liest `PinSense` auf `PIN_HP` (`0x10`) **vor** der DAC-Stream-Zuweisung aus.
  2. **Kopfhörer eingesteckt (`hp_plugged == true`):**
     - `res.stream_format = PcmStreamFormat::S24In32Stereo` (`0x0031`)
     - `DAC 0x02` (HP): `0x706 = (HDA_STREAM_TAG << 4) | 0x0`, `0x200 = 0x0031`
     - `DAC 0x03` / `0x04`: `0x706 = 0x00` (stumm), `GPIO = 0x02`
  3. **Interne Lautsprecher aktiv (`hp_plugged == false`):**
     - `res.stream_format = PcmStreamFormat::S24In32QuadBiAmp` (`0x0033`)
     - `DAC 0x03` (Tweeter → Pin `0x12`): `0x706 = (HDA_STREAM_TAG << 4) | 0x0` (Kanäle `0..1`), `0x200 = 0x0033`
     - `DAC 0x04` (Woofer → Pin `0x13`): `0x706 = (HDA_STREAM_TAG << 4) | 0x2` (Kanäle `2..3`), `0x200 = 0x0033`
     - `DAC 0x02` (HP): `0x706 = 0x00`, `GPIO = 0x01`

#### [NEW] `crates/hal-audio/src/strategy/cs8409.rs` (Feature `cs8409`)
- Neue Strategie `CS8409_STRATEGY` (`AudioStrategyKind::Cs8409`, Name `"cirrus-cs8409"`):
  - `controller_priority`: `(0x8086, 0x9D70) | (0x8086, 0x9D71) => 125` (vor generischem `intel-hda`).
  - `supports_codec`: `vendor_id == CODEC_CS8409 && matches!(subsystem_id, 0x106B_3300 | 0x106B_3900)`.
    *(Bei unbekannter `CS8409`-`SSID` wie Touch-Bar-`MAX98706` loggt die Strategie die gefundene `SSID` im Diagnosebericht und lässt die Endstufen aus Sicherheitsgründen stumm!)*
  - Kapselt `coef_read`/`coef_write` und `i2c_read`/`i2c_write` über `CS8409_VENDOR_NID = 0x47` mit strikten Timeout-Schranken.
  - Prüft per `CS42L83` I²C-Status, ob ein Kopfhörer steckt (`ASP2` → `S24In32Stereo`) oder die vier `SSM3515` über `ASP1` (`S24In32QuadBiAmp`, inkl. hartem `DAC_VOLUME`-Deckel in Reg `0x03`) angesteuert werden.

---

### 3.3 Bootloader, `kernel.a1708` & Build-System

#### [MODIFY] [`crates/boot/src/sysinfo.rs`](../crates/boot/src/sysinfo.rs) & [`crates/boot/src/main.rs`](../crates/boot/src/main.rs)
- `detect_hardware_target` & `model_log_prefix`: `"MacBookPro13,1" | "MacBookPro14,1" => HardwareTarget::A1708` (`MacBookPro14,2` = A1706 entfernen, damit kein A1706 fälschlich als Non-Touch-Bar A1708 klassifiziert wird).
- `MacBook-Treffer: ja (A1181/A1278/A1425/A1502/A1708)`.

#### [MODIFY] `Cargo.toml` (`hal-audio`, `hal`, `kernel`) & [`Makefile`](../Makefile)
- `ferrum-hal-audio`: Feature `cs8409 = []`
- `ferrum-hal`: `audio-cs8409 = ["dep:ferrum-hal-audio", "ferrum-hal-audio/cs8409"]`, `hw-a1708 = ["audio-cs8409"]`, `hw-all = ["audio-intel-hda", "audio-cirrus", "audio-realtek", "audio-cs8409"]`
- `ferrum-kernel`: `target-a1708 = ["ferrum-hal/hw-a1708", "ferrum-hal/gpu-softpipe"]`, gebaut mit `targets/x86_64-unknown-none-broadwell.json` (Skylake/Kaby Lake unterstützt AVX2 + FMA3) → gepackt als `target/kernels/kernel.a1708`.
- `scripts/make-usb-img.sh` & `scripts/update-usb-efi.sh` kopieren `kernel.a*` bereits generisch über das Glob-Muster und nehmen `kernel.a1708` automatisch mit.

#### [MODIFY] Sichtbare Modell-Anzeigen im Kernel (gemäß `AGENTS.md`)
- [`crates/kernel/src/graphics/header.rs`](../crates/kernel/src/graphics/header.rs): `HardwareTarget::A1708 => ("MacBookPro14,1 · A1708", "Kaby Lake · AVX2")`
- [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs) & [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs): Retina-Puffergrößen (`2880×1800` auf A1708 prüfen → `SPRITE_MAX_W`/`SPRITE_MAX_H` und `FOOTER_BAND_BUF` für `target-a1708` passend auf `2880×1800` dimensionieren!), Profilname `"a1708/cs8409"`, Prompt `"ferrum@a1708"`, GPU-Zeile `"SoftPipe active"`.

> [!WARNING]
> **Wichtiger Retina-Auflösungs-Befund für `kernel.a1708` (`2880×1800`!):**
> Laut [`docs/audio-benchmarks.md`](audio-benchmarks.md) läuft das `MacBookPro14,1` im GOP mit **`2880×1800`** (nicht `2560×1600` wie A1425/A1502!). Die statischen Zeilen-/Panel-Puffer in `crates/kernel/src/main.rs` (`SPRITE_MAX_W`, `SPRITE_MAX_H`, `FOOTER_BAND_BUF`, Kompositions-Zeilenpuffer `<= 2560 px`) müssen für `target-a1708` zwingend auf **`2880×1800`** erweitert werden, sonst wird das Panel abgeschnitten oder geclampt.

---

## 4. Stufenweiser Umsetzungs- & Verifikationsplan

### Etappe A – 24-Bit-Transport, `f32`-Gain-Fusion & Bi-Amp-Crossover (`A1181`–`A1502` + QEMU)
1. Implementierung von `PcmStreamFormat`, `ABI v8`, `f32`-Gain-Fusion, TPDF-Dither (`16-Bit`), `S24_in_32`-Ausgabe und `crossover.rs` + Bi-Amp-Kanalzuweisung (`0x0` / `0x2`) in `cirrus.rs`.
2. **Automatisierte Prüfungen:**
   - Unit-Test: Effektiver Peak bei Default-Volume (`64/127`) in `S24_in_32` `> 20.000` LSB-Stufen (statt `114` in `i16`), `0` Clipping bei Volume `127/127`.
   - Unit-Test: Jury-/Schur-Polprüfung (`r < 0.9999`) und Frequenzweichen-Summenprüfung (`|LPF(f) + HPF(f)|` flach, Tiefton `< 100 Hz` auf Tweeter um `> 24 dB` gedämpft).
   - Unit-Test (`MockVerbBus`): `cirrus.rs` setzt ohne Kopfhörer `0x0033` + `0x706 = 0x10` (`DAC 0x03`) / `0x12` (`DAC 0x04`) und mit Kopfhörer `0x0031` + `0x706 = 0x10` (`DAC 0x02`).
   - QEMU-Tests (`-cpu core2duo` + `-enable-kvm -cpu host`) inkl. WAV-Auswertung.
3. **Hardware-Hörtest:** Gegenprüfung auf `MacBook5,2` (`A1181`), `A1278`, `A1425` und insbesondere Bi-Amp-Hörtest (Lautsprecher vs. Kopfhörer) auf dem **`A1502`**.

### Etappe B – Diagnose-Probe & `kernel.a1708` (`2880×1800`) auf dem `MacBookPro14,1`
1. `target-a1708` (`2880×1800`-Puffer, Header/Prompt, QEMU-`screendump`-Check) + PCI-/Codec-Erkennung (`8086:9D70`/`9D71`, `1013:8409`) zunächst **ohne** `SSM3515`-Unmute bauen.
2. Vom separaten USB-Stick auf dem `MacBookPro14,1` booten und `A1708-*-boot.log` auswerten (`SSID`, `STATESTS`, `EFI_PCI_IO_PROTOCOL`, GOP `2880×1800`, `PAT-WC`).

### Etappe C – Freischaltung von `cs8409.rs` (`CS8409` + `SSM3515` + `CS42L83`)
1. Aktivierung der I²C-Sequenz für die im `boot.log` bestätigte `SSID` mit konservativem `SSM3515` `DAC_VOLUME`-Limit (`Reg 0x03`) und aktivem `2,0 kHz`-Crossover.
2. Erster Hörtest auf dem `MacBookPro14,1` bei kleinem Pegel, danach Kopfhörer-Umschalt-Test (`CS42L83`) und Fortschreibung der Messwerte in [`docs/audio-benchmarks.md`](audio-benchmarks.md).
