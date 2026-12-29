# Milestone M1 – Phase 4: Früher PCI-/Intel-HDA-Startup-Chime & Hardware-Abnahme

## 1. Zielsetzung

Liefert als Bonus über den reinen „Hello UEFI“-Umfang hinaus einen ersten hardwarenahen
Intel-HDA-Treiber direkt im Bootloader (`hda.rs`, `audio.rs`), der beim Start einen mehrstimmigen
`F#`-Dur-Startup-Chime abspielt, und schließt Milestone M1 (`v0.1.0`) auf echter Hardware ab.

## 2. Betroffene Crates & Dateien

- `crates/boot/src/hda.rs`:
  - Direkter Legacy-PCI-Config-Scan (`0xCF8`/`0xCFC`) nach Klasse `04:03` (Intel HD Audio, u. a.
    `8086:1E20` auf `A1278`/`A1425` sowie `8086:8C20`/`9C20`/`9CA0` auf `A1502`).
  - Controller-Bring-up: `TCSEL = TC0`, `GCTL.CRST`-Reset, `CORB`/`RIRB`-Befehlsringe mit explizitem
    `clflush` zur Cache-Kohärenz sowie Multi-Codec-Scan über `STATESTS`.
  - Apple-Codec-Fixups: `CS4206`/`CS4207` (`1013:4206`) mit `GPIO 0x0E` (Lautsprecher & Kopfhörer auf
    `A1278`/`A1425`) sowie erster `CS4208`-`GPIO0`-Fixup (`0x01`) für `A1502`.
- `crates/boot/src/audio.rs`:
  - Prozedurale `F#`-Dur-Akkord-Synthese (`48 kHz` Stereo `i16`) und BDL-/Stream-DMA-Wiedergabe.
- `docs/roadmap.md`:
  - Markiert Sprint 1 / Milestone M1 als abgeschlossen (`d830967`, Tag `v0.1.0`).

## 3. Pflicht-Unit-Tests & Checks

- `make check`, `make test`, `make clippy` (`-D warnings`) und `make image-release` grün.
- Hardware-Verifikation: Boot auf **A1278**, **A1425** und **A1502** über `FERRUMOS`-USB-Stick;
  Hörtest des `F#`-Chimes auf **A1278** (`8086:1E20` / `CS4206`) über interne Lautsprecher und
  Kopfhörer positiv bestätigt (Hörtest auf `A1425`/`A1502` als Follow-up in M2 übernommen).

## 4. Phasen-Gate

- Tag `v0.1.0` (`d830967`) abgeschlossen; Milestone M1 erreicht.
