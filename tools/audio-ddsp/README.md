# `tools/audio-ddsp` – Offline-Optimierung (Stufe A)

Offline-Werkzeuge für **Ausbaustufe A** (Restpunkte zu Stufe B siehe
[GitHub-Issue #24](https://github.com/stefc/ferrum/issues/24)).
Der Cargo-Workspace (`ferrum-common`, `ferrum-kernel`, `ferrum-boot`) bleibt reines `#![no_std]`-Rust ohne
ML-Abhängigkeiten.

## Dateien
- `rbj.py` – RBJ-Biquad-Berechnung (`hpf`, `lpf`, `peaking`) und Jury-/Schur-Stabilitätsprüfung (Pole strikt
  im Einheitskreis).
- `stft_loss.py` – Multi-Scale-STFT-Loss (`256, 512, 1024, 2048`), RMS-Hüllkurven-Loss und
  16-Bit-PCM-WAV-Reader (reine Python-3-Stdlib).
- `dsp_model.py` – 1:1-Skalarspiegel der Parameter und Kernfunktionen aus `crates/common/src/audio_dt.rs`
  (`CAB`, `GUITAR_LANES`, `GUITAR_TONE`, `BASS_TONE`).
- `codegen_rust.py` – Validiert und exportiert ein Stage-A-JSON-Preset als Rust-`const`-Blöcke für
  `crates/common/src/audio_dt.rs`.
- `optimize_stage_a.py` – CLI zum Optimieren gegen eine lokale 48-kHz-Referenz-WAV (oder `--self-test`).

## Anwendung

### 1. Selbsttest (ohne externe WAV-Datei)
```bash
python3 tools/audio-ddsp/optimize_stage_a.py --self-test
```

### 2. Gegen eigene Referenz-WAV optimieren
*(Keine urheberrechtlich geschützten Fremd-Aufnahmen ins Repository committen!)*
```bash
python3 tools/audio-ddsp/optimize_stage_a.py \
  --target /pfad/zur/referenz-left.wav \
  --lane left \
  --freq 132.0 \
  --rounds 4 \
  --out-json /tmp/stage_a_left.json \
  --out-rust /tmp/stage_a_left.rs
```

### 3. Nur Rust-Export aus JSON erzeugen
```bash
python3 tools/audio-ddsp/codegen_rust.py /tmp/stage_a_left.json -o /tmp/stage_a_left.rs
```
