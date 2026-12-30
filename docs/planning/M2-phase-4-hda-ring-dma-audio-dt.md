# Milestone M2 – Phase 4: 9-Spur-HDA-Ring-DMA (`audio_dt.rs`), `A1502`-Fix & Hardware-Abnahme

## 1. Zielsetzung

Ersetzt den kurzen blockierenden M1-Chime durch einen nicht-blockierenden 4×500-ms-Ring-DMA mit
prozeduralem 9-Spur-Boot-Song (`audio_dt.rs`), behebt den `CORB`/`RIRB`-Timeout auf dem `A1502`
(`8086:9CA0` / `CS4208`) und schließt Milestone M2 (`v0.2.0`) auf allen drei Referenz-MacBooks ab.

## 2. Betroffene Crates & Dateien

- `crates/boot/src/audio_dt.rs`:
  - Prozeduraler `#![no_std]`-9-Spur-Synthesizer (`48 kHz` Stereo `i16`) mit AVX-Beschleunigung
    (`Pre-Render` für `2000 ms` sinkt von `775 ms` auf `41 ms` auf `A1278`, `33 ms` auf `A1425`,
    `30 ms` auf `A1502` — **`18,9×` schneller**).
- `crates/boot/src/hda.rs`:
  - Nicht-blockierender 4×500-ms-BDL-Ring-DMA (`BackgroundAudio`) mit kooperativem `pump()` innerhalb
    der Bootscreen-Schleife (0 künstliche Stalls).
  - Behebt den `A1502`-`CORB`/`RIRB`-Timeout durch `PMCSR`-Wakeup (`D3hot → D0`), gezielte
    PCH-Controller-Auswahl (`8086:9CA0` statt HDMI `8086:160C`), explizites Warten auf
    `CORBRUN`/`RIRBRUN == 0` und `STATESTS`-Clear vor `GCTL.CRST = 0`.
- `docs/report/milestone-2-abschlussbericht.md` & `docs/roadmap.md`:
  - Dokumentiert Messwerte aller drei MacBooks und offene Follow-ups (`A1502` `CS4208`-Lautsprecher-Init,
    dezenter Pegel, `Esc`-Chirp, NVRAM-Bereinigung).

## 3. Pflicht-Unit-Tests & Checks

- Headless-Audio-WAV-Test in QEMU/OVMF (`19,55 s`, `peak=30645`, `0` Underruns).
- Hardware-Abnahme per USB-Stick auf **A1278** (`174504`), **A1425** (`174527`) und **A1502**
  (`174201`).

## 4. Phasen-Gate

- Milestone M2 (`v0.2.0`, `01057df`) auf allen drei MacBooks bestätigt; Abschlussbericht unter
  [`docs/report/milestone-2-abschlussbericht.md`](../report/milestone-2-abschlussbericht.md) abgelegt.
