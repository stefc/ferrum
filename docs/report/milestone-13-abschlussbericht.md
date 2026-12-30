# ϜerrumΩΣ – Abschlussbericht Milestone 13 (`v0.13.0`)

**Datum:** 30. Dezember 2026  
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI` + `System/Library/CoreServices/boot.efi`), 4×
LZ4-gepackte Higher-Half-ELF64-Kernel `kernel.a1181` (`696.182 B`), `kernel.a1278` (`716.654 B`),
`kernel.a1425` (`716.842 B`), `kernel.a1502` (`727.964 B`), 8 Ed25519-signierte Ring-3-Utilities unter
`/EFI/FERRUM/*.elf` (modularisiert pro Applet), 4 Ed25519-signierte Ring-3-Treiber-Server unter
`/EFI/FERRUM/DRV/*.elf` sowie **2 IEEE-802.3-`CRC-32`-gesicherte `FGF v1.0`-Fonts** unter
`/EFI/FERRUM/FONTS/` (`boot.fgf` `2.507 B`, `jetbrains-mono.fgf` `20.576 B`)  
**ABI-Basis:** `BootInfo` ABI v8 (`400 Bytes`, `#[repr(C)]`, Cross-Bitness 32/64 ohne `usize`/`Option`;
`BOOT_MOD_FLAG_FONT` für Font-Preload vor `ExitBootServices()`) + eigenständige `ferrum-uabi`-Crate  
**Status Milestone M13:** **Erreicht (`v0.13.0` – `FGF v1.0`-Font-Pipeline, `FeTerm`-Zellraster-Terminal,
`ECMA-48`, `14`-Phasen-`bootchart`, `uname`, Applet-Modularisierung & `13/13`-QEMU-Smoke-Matrix inkl.
Ed25519-Tamper-Negativtest bestanden; echte MacBook-Hardware `A1181`–`A1502` für M13 als
[`[TD-43]` #81](https://github.com/stefc/ferrum/issues/81) offen)**

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

| Testprofil / Gerät | Topologie & geprüfter Stand | Ergebnis |
| --- | --- | --- |
| **QEMU / OVMF-KVM (`a1278`, `5G` High-RAM, HT `2C/4T`)** | `a68488b`: `-m 5G -smp 2`, `-smp 4,cores=2,threads=2` (`schedtest`), `-smp 2` & `-smp 1` mit **49** interaktiven Ring-3-Shell-Befehlen | **OK** – `PASS`, `NORM > 0 MiB`, `RWX = 0`, `49/49` Befehle |
| **QEMU / OVMF-KVM (`a1502` NVMe `512 B`/`4Kn` & `a1502_vtd`)** | `a68488b`: NVMe Bus `04` (`512 B` & `4096 B`, `-smp 2` & `-smp 1`) + `intel-iommu` (`[VTD] active`) | **OK** – `PASS`, `storage-drv.elf` + `VT-d`-Domänen aktiv |
| **QEMU / OVMF-TCG (`a1181` `core2duo` + `OHCI`)** | `a68488b`: `-cpu core2duo` ohne KVM/AVX/SSE4.1/PCID/RDTSCP, `EHCI` + `OHCI` (`-smp 2` & `-smp 1`) | **OK** – `PASS`, `0` verbotene Opcodes in allen `18` Binaries |
| **QEMU / OVMF-KVM (`a1278_drvkill` Self-Healing)** | `a68488b`: Live-`drvkill` für alle 4 Ring-3-Treiber + `8` interaktive Befehle | **OK** – `PASS`, Supervisor-Recovery ohne Reboot |
| **QEMU / OVMF-KVM (`a1278_elf_tamper`, `[TD-27]`)** | `a68488b`: 1-Bit-Tamper in `PT_LOAD`, `SIG1` & `APP1` + `5` interaktive Befehle | **OK** – `PASS` (`13/13` Gesamt-Matrix), alle 3 Manipulationen abgelehnt |
| **MacBook `A1181`** (`MacBook5,2`, Core 2 Duo `P7350`) | M13-Gegentest (`boot.fgf`, `FeTerm`, `bootchart`, `Cmd+Space`) | **Offen** – kein `FERRUMOS`-USB-Stick verbunden (`[TD-43]`) |
| **MacBook Pro `A1278`** (`MacBookPro9,2`, `i5-3210M`) | M13-Gegentest (`boot.fgf`, `FeTerm`, `bootchart`, `Cmd+Space`) | **Offen** – kein `FERRUMOS`-USB-Stick verbunden (`[TD-43]`) |
| **MacBook Pro `A1425`** (`MacBookPro10,2`, `i7-3540M`, Retina) | M13-Gegentest (Retina `4×4`-SSAA, `FeTerm`, `bootchart`, `Cmd+Space`) | **Offen** – kein `FERRUMOS`-USB-Stick verbunden (`[TD-43]`) |
| **MacBook Pro `A1502`** (`MacBookPro12,1`, `i5-5287U`, Retina) | M13-Gegentest (Retina `4×4`-SSAA, `FeTerm`, `bootchart`, `Cmd+Space`) | **Offen** – kein `FERRUMOS`-USB-Stick verbunden (`[TD-43]`) |

---

## 2. Erreichte Ergebnisse in Milestone 13 (`v0.13.0`)

### 2.1 Phase 1 – `FGF`-Asset-Pipeline, `BootModuleTable`-Preload, Build-Turbo & CI-ISA-Gate (`0387866`)
- Deterministischer Offline-Generator [`scripts/build-fgf-fonts.py`](../../scripts/build-fgf-fonts.py)
  erzeugt **`boot.fgf`** (`2.507 B`, `Tier 0..1`, `101` Glyphen, `CRC-32 = 0xCEDC61E5`) und
  **`jetbrains-mono.fgf`** (`20.576 B`, `Tier 2..3`, `150` Glyphen, `2` Subrs, `52` Ext-Words,
  `CRC-32 = 0x386CCF87`).
- `ferrum-boot` lädt beide Fonts vor `ExitBootServices()` über `BootModuleTable` (`BOOT_MOD_FLAG_FONT`)
  ohne Änderung der `400-B`-`BootInfo`-ABI v8.
- Build- & CI-Härtung (`[PERF-07]` `#19`, `[TD-32]` `#55`): gebündelte Cargo-Builds für Utilities/Treiber,
  `scripts/check-isa-gates.py` (inkl. `--self-test`) fest in `Makefile`, `.github/workflows/ci.yml` und
  `.github/workflows/release.yml` verankert.

### 2.2 Phase 2 – Geteilter `#![no_std]`-`FGF`-Decoder & Live-`boot.fgf`-Splash (`ccdfa44`, `d2f24b3`)
- Eigenständige Crate [`crates/font/`](../../crates/font/src/lib.rs) (`#![no_std]`,
  `#![forbid(unsafe_code)]`) mit gestaffelten Feature-Tiers `tier0..tier3`:
  - `BootFgfDecoder` (`Tier 1 Small`): `0 B` Heap, reine `i64`/`Q14`-Fixpunkt-Arithmetik, $O(1)$-Tier-Skip.
  - `KernelFgfDecoder` (`Tier 2/3`): `I12_EM`/`I16_EM`, `LP`/`CR`/`EA`, `SUBR`/`CALL`, `EXT_METRICS`,
    `EXT_HINT`, `EXT_KERN_LIGA` und `EXT_COLR`.
- Live-`boot.fgf`-Rendering direkt im UEFI-GOP-Bootscreen.

### 2.3 Phase 3 – `[TD-34]`-Cleanup, LRU-`FgfGlyphCache` & prozedurale Block-Glyphen (`d979928`, `da6037f`)
- Verwaiste Sprint-3-Stubs (`crates/kernel/src/audio/`, `crates/kernel/src/terminal/`) entfernt und
  Kernel-`--lib`-Tests geöffnet (`[TD-34]` `#57`).
- `FgfGlyphCache` (`jetbrains-mono.fgf` → `boot.fgf` → `.notdef`) mit `4×4`-SSAA, analytischem Bold,
  frühem Font-Ingest vor `AP1` sowie Hot-Slots für `ϜerrumΩΣ` und Nerd-Font-Icons.
- Prozeduraler `0-B`-Fastpath
  [`crates/kernel/src/graphics/block_glyphs.rs`](../../crates/kernel/src/graphics/block_glyphs.rs)
  (`U+2580..=U+259F`) und
  [`crates/kernel/src/graphics/box_drawing.rs`](../../crates/kernel/src/graphics/box_drawing.rs).

### 2.4 Phase 4 – `FeTerm`-Zellraster, `32-B`-`FeTermStyle`, Dirty-Cell-Engine & `ECMA-48` (`f7d74b2`)
- Neues `#![forbid(unsafe_code)]`-Subsystem
  [`crates/kernel/src/feterm/`](../../crates/kernel/src/feterm/mod.rs)
  (`#26`): exakt `32-B` `alloc_zeroed`-sicherer `FeTermStyle`, `Primary`- + `?1049h`-`Alternate Screen`,
  `[u64; 4]`-Dirty-Cell-Bitsets (`120 Hz`, `0` VRAM-Reads), Rechteck-Default + `:hex`-Honeycomb sowie
  vollständiger 7-Bit-`ECMA-48`-Parser (Truecolor, `RGBA8`, OKLab-Verläufe, `DECSTBM`, `?2026h`).

### 2.5 Phase 5 & 6 – Input, Nerd-Shell, `uname`, `ferrum-uabi`, Applet-Split & `bootchart` (`ca3e132`..`33dfe14`)
- `MacUsAnsi`/`AutoUs` samt globalem `Cmd + Space`-Live-Umschalter `DE <-> US` (`#29`).
- Cleanroom-`uname` (`crates/coreutils/src/applets/uname.rs`, `[UX-09]` `#11`) mit `ϜerrumΩΣ`-Ausgabe im
  GOP-Renderer und ASCII-Transliteration auf `COM1`, plus `fonts`-Diagnose-Applet.
- Eigenständige `ferrum-uabi`-Crate ([`crates/uabi/`](../../crates/uabi/src/lib.rs), `dcac9a6`).
- Vollständige Ring-3-Applet-Separierung (`src/applets/<name>.rs`) und Treiber-Server-Modularisierung
  (`[TD-40]` `#66`, `d202ba4`).
- `14`-Phasen-`bootchart` mit rundem Kupfer-Rahmen, `│`/`├┤`/`├─┤`-Balken, Pixel-Gradienten,
  `1,0 s`-Raster und `--json`/`--yaml`/`--ascii` (`[UX-13]` `#59`, Bugfix `#73`: `86c739e`, `33dfe14`).
- Automatisierter Ed25519-Tamper-Negativtest `a1278_elf_tamper` (`[TD-27]` `#50`, `3a2b709`).

---

## 3. Durchgeführte Verifikationen

- **`cargo fmt --all -- --check` & `make check`:** **PASS** (inkl. `ferrum-font` `tier0..tier3`,
  `ferrum-uabi`, `8` Utilities, `4` Ring-3-Treiber).
- **`make test`:** **PASS** (alle Host-Unit-Test-Suites im Workspace).
- **`make clippy`:** **PASS** (`0` Warnungen, inkl. featurelosem
  `cargo clippy -p ferrum-kernel --lib -- -D warnings`).
- **`make image-release`:** **PASS** inkl.:
  - **`scripts/check-stack-sizes.py`:** **PASS** (alle Frames `<= 2.048 B`; Spitzenwerte
    `build_renderer_boxed = 2.048 B`, `dispatch_sysinfo_ro = 2.024 B`).
  - **`scripts/check-driver-isolation.py --strict`:** **PASS** (`total_ring0_hal_symbols=0` auf `core2`,
    `ivy` und `broadwell`).
- **`make isa-check` (`scripts/check-isa-gates.py`):** **PASS (`18/18` Binaries, `0` verbotene
  Instruktionen)**.
- **`python3 scripts/verify-ferrum.py --allow-unsigned-dev --pubkey target/dev-keys/user-signing.pub target/ferrumos.img`:**
  **PASS (`22/22` Artefakte)** inkl. `BOOTX64.EFI`, `BOOTIA32.EFI`, `boot.efi`, `4` Kernels, `8` Utilities,
  `4` Treiber-ELFs, `boot.fgf` und `jetbrains-mono.fgf`.
- **`python3 scripts/smoke-test-qemu.py --image target/ferrumos.img`:** **`13/13 PASS`** (inkl. `49`
  interaktiver Ring-3-Befehle, `a1502_vtd`, `a1278_drvkill` und `a1278_elf_tamper`).
- **Echte MacBook-Hardware (`A1181`–`A1502`):** **Offen** (kein `FERRUMOS`-Stick angeschlossen; nachgeführt
  als `[TD-43]`).

---

## 4. Offene Punkte, Top-5-Tech-Debts & Ausblick auf M14 (`v1.0`)

1. **Top-5-Tech-Debts aus dem M13-Audit (direkt als GitHub-Issues mit Issue Type `Technical Debt` angelegt,
   nicht in `docs/backlog-plan.md`):**
   - **`[TD-42]` ([#79](https://github.com/stefc/ferrum/issues/79))** Monolithische `ferrum-font` (`tier3.rs`
     `1.392 LOC`) & `ferrum-uabi` (`wire.rs` `1.365 LOC`) aufteilen sowie `clippy::too_many_arguments`-
     Signaturen bereinigen.
   - **`[TD-43]` ([#81](https://github.com/stefc/ferrum/issues/81))** Echter MacBook-Hardware-Gegentest für
     M13 (`boot.fgf`/`jetbrains-mono.fgf`, `FeTerm`, `bootchart`, `uname`, `Cmd+Space` auf `A1181`–`A1502`).
   - **`[TD-44]` ([#78](https://github.com/stefc/ferrum/issues/78))** Dateiweites `#![allow(dead_code)]` in
     `fgf_cache.rs` & Alt-`atlas.rs`-Duplikat abbauen.
   - **`[TD-45]` ([#80](https://github.com/stefc/ferrum/issues/80))** Python-Unit-Tests für
     `scripts/build-fgf-fonts.py` (`864 LOC`) & automatisierter `FGF`-`CRC-32`-Negativtest in QEMU.
   - **`[TD-46]` ([#77](https://github.com/stefc/ferrum/issues/77))** Gemeinsamer
     `&mut ClipSurface<'_>`-Kontext
     für `block_glyphs.rs`, `box_drawing.rs` & `feterm/render.rs` (inkl. Stack-Headroom für
     `build_renderer_boxed` / `dispatch_sysinfo_ro`).
2. **Bereinigtes Backlog:** Alle `[x]`-Einträge und abgeschlossenen M13-Pakete (`[TD-30]`, `[TD-31]`,
   `[TD-32]`, `[TD-33]`, `[TD-34]`, `[TD-38]`, `[TD-40]`, `[TD-01]`, `[TD-27]`, `[PERF-07]`, `[UX-09]`,
   `[UX-13]`, `#26`, `#29`) wurden ersatzlos aus [`docs/backlog-plan.md`](../backlog-plan.md) entfernt.
   Offen bleibt u. a. die vollständige Ring-3-Verdrahtung von `pipe_stream.rs` (`[TD-28]` `#51`) sowie die
   `allow(dead_code)`-Reste in `tty/` (`[TD-14]` `#41`).
3. **Ausblick auf Milestone M14 (`v1.0`):** `uutils`-Basis-Befehle, USB-exklusives `install`-Applet
   (`[UX-14]` `#62`), `A1502`-NVMe-Storage-Optimierung (`[PERF-08]` `#60`), deutsches Benutzerhandbuch
   `docs/manual/` (`[UX-11]` `#17`) und finale 4-MacBook-Endabnahme.
