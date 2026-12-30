# Milestone M13 – Phase 1: `FGF`-Asset-Pipeline (`boot.fgf` & `jetbrains-mono.fgf`), `BootModuleTable`-Preload, Build-Turbo (`#19`) & CI-ISA-Gate (`#55`)

## 1. Zielsetzung

Schafft das deterministische Build-, Packaging- und Boot-Handoff-Fundament für Milestone M13: Beide
produktiven Font-Dateien (**`boot.fgf`** und **`jetbrains-mono.fgf`**) werden reproduzierbar per
Python-3-Standardbibliothek erzeugt, im ESP-Image unter `\EFI\FERRUM\FONTS\` verankert, durch
`scripts/verify-ferrum.py` auf `CRC-32`-Integrität geprüft und vor `ExitBootServices()` über die bestehende
`BootModuleTable` (`BootInfo` ABI v8, unverändert `400 B`) in den Kernel übergeben. Gleichzeitig werden die
Image-Build-Pipeline um `3–4×` beschleunigt (`[PERF-07]`, [#19](https://github.com/stefc/ferrum/issues/19))
und Worktree-Git-Hashes samt automatisiertem CI-ISA-Gate gehärtet (`[TD-32]`,
[#55](https://github.com/stefc/ferrum/issues/55)).

## 2. Betroffene Crates, Skripte & Dateien

- **`scripts/build-fgf-fonts.py` (NEU) & `scripts/fgf-encoder.py`:**
  - Erzeugt **`target/fonts/boot.fgf`** (`FGF v1.0`, **`Tier 1 Small`**, `coord_fmt = U8`, `SYNTH_STYLES = 1`,
    `MONOSPACE = 0`):
    - Enthält `ASCII 0x20..=0x7E`, die Markenglyphen `Ϝ` (`U+03DC`), `Ω` (`U+03A9`), `Σ` (`U+03A3`) sowie
      Status-/Fehlerbanner-Zeichen, kodiert ausschließlich mit `Tier 0/1`-Opcodes (`M, L, HV, Z, Q, A, CIRC`),
      diedrischen Symmetrien (`FEAT_SYMMETRY`) und `KIND_DERIVED` (`0` kubische Béziers `C`).
  - Erzeugt **`target/fonts/jetbrains-mono.fgf`** (`FGF v1.0`, **`Tier 2/3 Medium/Large`**,
    `coord_fmt = I12_EM`, `SYNTH_STYLES = 1`, `MONOSPACE = 1`):
    - Enthält den vollständigen JetBrains-Mono-Zeichensatz inkl. `§ ° µ Ä Ö Ü ß ä ö ü €` + `Σ Ω Ϝ`,
      deklaratives Auto-Hinting (`EXT_HINT`, Tag `0x02`) für konturscharfe Non-Retina-Stems, Coding-Ligaturen
      (`EXT_KERN_LIGA`, Tag `0x03`: `->`, `=>`, `!=`, `<=`, `>=`, `==`),
      `SUBR`/`KIND_COMPOSITE`-Wiederverwendung, kuratierte Nerd-Font-Private-Use-Icons (`U+E0A0..` Powerline,
      Ordner, RO-Lock, Git, Rust, Binary/ELF, CPU, RAM, Disk, USB, Apple, Uhr, Batterie, Check `✓`, Cross
      `✗`), `EXT_METRICS` (Tag `0x01`) für doppelt breite `2`-Zellen-Symbole sowie ein mehrfarbiges
      `EXT_COLR`-Emblem (Tag `0x06`).
  - **CI-Reproduzierbarkeit:** Kompakte, lizenzreine (`SIL OFL-1.1` / Eigenentwurf) Vektor-Quelldaten liegen
    versioniert im Repo, sodass `make esp-release` auch auf Ubuntu-CI-Runnern ohne vorinstallierte System-TTFs
    bit-identische `.fgf`-Dateien erzeugt.
- **`crates/common/src/boot_mod.rs`, `crates/boot/src/fs_boot.rs` & `crates/kernel/src/mm/reclaim.rs`:**
  - Neues Flag `pub const BOOT_MOD_FLAG_FONT: u32 = 1 << 1;` in `boot_mod.rs` (`BootModuleDesc` bleibt `40 B`,
    `MAX_BOOT_MODULES = 16` deckt `4` Treiber-ELFs + `2` Font-Dateien mit `10` Slots Reserve ab).
  - `fs_boot.rs` lädt vor `ExitBootServices()` neben `\EFI\FERRUM\DRV\*.elf` auch alle `*.fgf`-Dateien aus
    `\EFI\FERRUM\FONTS\` in den `< 4 GiB`-`EfiLoaderData`-Block; `mm/reclaim.rs` schützt die Font-Seiten bis
    zur Übernahme in den Kernel-Font-Store.
- **`Makefile`, `scripts/make-usb-img.sh`, `scripts/update-usb-efi.sh`, `scripts/verify-ferrum.py` &
  `.github/workflows/release.yml` (`[PERF-07]` `#19`):**
  - Neues Target `make fonts-release`; Ablage von `boot.fgf` und `jetbrains-mono.fgf` unter
    `::/EFI/FERRUM/FONTS/` im Image, in `target/esp/` und beim USB-Stick-Sync.
  - `scripts/verify-ferrum.py`: validiert neben PE-/ELF64-Ed25519-Signaturen auch `\x89FGF`-Magic,
    `version_major == 1`, erwarteten `max_file_tier` (`<= 1` für `boot.fgf`, `>= 2` für `jetbrains-mono.fgf`)
    und die abschließende IEEE-802.3-`CRC-32` beider Font-Dateien.
  - **`[PERF-07]` (`#19`):** Eigene `--target-dir`-Trennung bzw. Artefakt-Wiederverwendung für identische
    `ivy`-Builds (`a1278`/`a1425`), gebündelter `cargo build`-Aufruf für alle 8 `userutils` bzw. 4 `drivers`,
    parallele Asset-/Font-Erzeugung und Caching von `.VolumeIcon.icns`/`.disk_label*` unter `target/assets/`
    (strikte LTO-Release-Flags in `release.yml` bleiben unangetastet).
- **`crates/common/build.rs`, `scripts/check-isa-gates.py` (NEU) & `.github/workflows/ci.yml` (`[TD-32]`
  `#55`):**
  - `crates/common/build.rs` ermittelt `HEAD`, `packed-refs` und Branch-Ref über `git rev-parse --git-path`,
    sodass Builds in `.worktrees/implement` oder `.worktrees/feature` stets den exakten aktuellen Commit-Hash
    in `FERRUM_VERSION` einbetten.
  - `scripts/check-isa-gates.py` disassembliert `BOOTIA32.EFI`, `BOOTX64.EFI`, `kernel.a1181`..`kernel.a1502`
    sowie alle `12` Ring-3-ELFs gegen die Core-2-Duo-/Ivy-Bridge-Verbotslisten (`0` AVX/SSE4.1/`PCID` auf
    `A1181`/Bootloader; `0` AVX2/FMA3/`LZCNT`/`TZCNT` auf `A1181`..`A1425` & Ring-3) und läuft automatisch in
    `ci.yml`.

## 3. Pflicht-Unit- & Skript-Tests

- `python3 scripts/build-fgf-fonts.py --check`: Prüft deterministischen Bit-für-Bit-Roundtrip, Glyph-Anzahl,
  `REQ_TIER_CLOSURE` (`max_tier(boot.fgf) == 1`, `max_tier(jetbrains-mono.fgf) in {2, 3}`) und gültige
  `CRC-32` beider Font-Dateien.
- `ferrum_common::boot_mod::tests::font_and_driver_flags_preserve_400b_bootinfo_v8`: Prüft
  `BOOT_MOD_FLAG_DRIVER` vs. `BOOT_MOD_FLAG_FONT` sowie unveränderte `size_of`/`offset_of!`-Garantien von
  `BootInfo` (`400 B`) und `BootModuleDesc` (`40 B`).
- `python3 scripts/check-isa-gates.py --self-test`: Verifiziert anhand synthetischer Disassembly-Snippets,
  dass verbotene Mnemonics (`vaddps`, `pinsrd`, `lzcnt`, `tzcnt`, `invpcid`) zuverlässig erkannt werden.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release` (spürbar
  beschleunigt durch `#19`!), `python3 scripts/check-isa-gates.py`,
  `python3 scripts/verify-ferrum.py dist/ferrumos.img` (inkl. `boot.fgf` + `jetbrains-mono.fgf` `CRC-32` PASS)
  und `smoke-test-qemu.py` **`12/12 PASS`**.
