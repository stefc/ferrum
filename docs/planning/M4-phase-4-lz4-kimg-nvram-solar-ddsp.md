# Milestone M4 – Phase 4: `FRLZ4K v1` LZ4-Kernels, 5-Byte-NVRAM, NOAA-Solar-Clock & DDSP-Audio

## 1. Zielsetzung

Verkleinert die Kernel-Images auf dem ESP durch deterministische LZ4-Kompression, führt die
5-Byte-NVRAM-Spezifikation samt astronomischem NOAA-Sonnenstand ein, entfernt die alte
`10,1-s`-Boot-Simulationsbremse und ergänzt die Offline-DDSP-Audio-Toolchain.

## 2. Betroffene Crates & Dateien

- `scripts/pack-kernel.py` & `crates/common/src/kimg.rs` (`crates/common/src/lib.rs`):
  - Verpackt ELF64-Kernels als `FRLZ4K\0\x01`-Container (`24 B` Header + Raw-LZ4-Block + IEEE-CRC-32,
    Dateinamen `EFI/BOOT/kernel.<modell>`); `ferrum-boot` prüft CRC-32 und entpackt vor dem
    ELF-Loading.
- `crates/hal-nvram/` (`lib.rs`, `backend.rs`, `boot_config.rs`, `volume.rs`, `geo.rs`) &
  `docs/spec/NVRAM_SPEC.md`:
  - Streng feature-getrennt: `default` (rein lesend im Bootloader ohne `alloc`/`SetVariable`/`h3o`,
    inkl. `header_size >= 136`-Guard für fehlendes `QueryVariableInfo` auf Apple EFI `0x0001000A`) vs.
    `write` + `geo` im Kernel.
  - 5-Byte-Layout (GUID `a4197816-64ad-4d16-b3aa-c177894e8021`): `BootConfig` (`1 B`,
    2-Stufen-Wear-Leveling), `ChimeVolume` (`1 B`), `GeoPosition` (`3 B` LE H3 Res 6 für
    Hamburg/Berlin/München).
- `crates/hal-clock/` (`cmos.rs`, `solar.rs`, `lib.rs`) & `crates/hal-gpu/src/lighting.rs`:
  - Verschiebt CMOS-RTC (UTC) nach `ferrum-hal-clock` und berechnet den astronomischen NOAA-Sonnenstand
    aus `GeoPosition` + UTC für das Tag-/Nacht-`LightingRig`.
- `tools/audio-ddsp/` (`dsp_model.py`, `rbj.py`, `stft_loss.py`, `optimize_stage_a.py`, `codegen_rust.py`) &
  `scripts/make-disk-label.sh`:
  - Offline-Multi-Scale-STFT-Optimierung + Rust-Codegen für `audio_dt` (dezenter `5-%`-Pegel) sowie
    einzeilige Mac-CLUT-`.disk_label` / `.disk_label_2x`-Erzeugung.

## 3. Pflicht-Unit-Tests & Checks

- Host-Unit-Tests für `kimg` (LZ4-Roundtrip + CRC-32-Fehlererkennung), 5-Byte-NVRAM-Wear-Leveling,
  H3-Res-6-Dekodierung (Hamburg/Berlin/München) und NOAA-Sonnenstand.
- Hardware-Vorabstand `v0.4.31` bestätigt `BootConfig=0x63` und Echtzeit-Bootdauer (`~1,5 s`).

## 4. Phasen-Gate

- Alle vier `kernel.<modell>` bauen als `FRLZ4K v1`; NVRAM-Persistenz und Solar-Beleuchtung arbeiten
  stabil in QEMU und auf MacBook-Hardware.
