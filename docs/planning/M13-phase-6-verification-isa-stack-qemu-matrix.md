# Milestone M13 – Phase 6: Stack-, ISA-, `0`-Symbol-Isolations- & `12/12`+-QEMU-Endabnahme

## 1. Zielsetzung

Führt die abschließende Qualitäts-, Sicherheits-, Performance- und Kompatibilitäts-Abnahme für Milestone M13
(`v0.13.0`) über alle vier MacBook-Zielgenerationen (`A1181` Core 2 Duo bis `A1502` Broadwell) durch,
erweitert die automatisierte QEMU-Smoke-Matrix um dedizierte `FGF`-, `FeTerm`- und Streaming-Pipe-Prüfungen
und bereitet das signierte/verifizierte USB-Image für den physischen MacBook-Hardware-Test vor.

## 2. Betroffene Dateien & Verifikations-Suiten

- **`scripts/smoke-test-qemu.py` & `scripts/verify-ferrum.py`:**
  - **Image- & Asset-Verifikation (`verify-ferrum.py`):**
    - Prüft vor dem QEMU-Start das fertige GPT+FAT32+exFAT-Image (`dist/ferrumos.img`): Ed25519-Signaturen
      aller `4` Kernel (`FRLZ4K v2` im Release / `v1` im Dev-Lauf), aller `8` Ring-3-Utilities
      (`/EFI/FERRUM/*.elf`) und aller `4` Ring-3-Treiber (`/EFI/FERRUM/DRV/*.elf`) **sowie** Header,
      Conformance-Tier (`boot.fgf == Tier 1`, `jetbrains-mono.fgf >= Tier 2`) und IEEE-802.3-`CRC-32` beider
      Font-Dateien unter `/EFI/FERRUM/FONTS/`.
  - **Erweiterte `12/12`+-QEMU-Smoke-Matrix (`smoke-test-qemu.py`):**
    - Deckt sämtliche Zielprofile ab: `a1181` (`Penryn`/`core2duo`, `-smp 1` & `-smp 2`, `EHCI+OHCI`), `a1278`
      & `a1425` (`IvyBridge`, `-smp 4,cores=2,threads=2` Hyper-Threading), `a1502` (`Broadwell`,
      `-m 5G -smp 2` High-RAM `> 4 GiB`) sowie `a1502_vtd` (`q35` + `intel-iommu,caching-mode=on` + NVMe +
      `xHCI`).
    - Prüft automatisiert im gebooteten System:
      1. `FGF`-Handoff & Cache-Status via `fonts` (`boot.fgf` `Tier 1` + `jetbrains-mono.fgf` `Tier 2/3`
         geladen, `CRC-32 OK`, `0` Fallback-Fehler),
      2. `FeTerm`-Escape-Sequenzen (`CUP`, `EL`/`ED`, `256`-Color/Truecolor/OKLab, `?1049h`
         Alt-Screen-Ein-/Ausstieg ohne Verlust des Primary-Scrollbacks, `:hex`/`:rect`-Umschaltung),
      3. `uname -a` & `uname -A` (`#11`: `FerrumOS`-Transliteration auf `COM1`, volle Systemfelder),
      4. `bootchart` & `bootchart --ascii` (`#59`: `320`-Stufen-Block-Renderer ohne Absturz/Truncation),
      5. `> 64 KiB` Multi-Stage-Streaming-Pipeline (`#51`: z. B.
         `cat /boot/efi/EFI/FERRUM/FONTS/jetbrains-mono.fgf | wc` / `xxd | head` ohne `64-KiB`-Kappung und
         ohne `EPIPE`-Hänger),
      6. `kbd layout` / US-ANSI-Umschaltung (`#29`) sowie `drvkill`-Supervisor-Live-Recovery für die
         Ring-3-Treiber.
- **Statische Architektur- & Sicherheits-Gates (`Makefile` / CI):**
  - `python3 scripts/check-stack-sizes.py`: Jede Funktion in allen `4` Kerneln `<= 2.048 B`,
    `kernel_main <= 1.536 B`, statische Call-Chain komfortabel unter dem `16-KiB`-Stack-Limit;
    Live-Stack-Sentinel (`mem`) in QEMU geprüft.
  - `python3 scripts/check-driver-isolation.py --strict`: **`total_ring0_hal_symbols == 0`** in
    `kernel.a1181`, `kernel.a1278`, `kernel.a1425` und `kernel.a1502`.
  - `python3 scripts/check-isa-gates.py` (`#55`): **`0`** verbotene ISA-Opcodes über alle `2` EFI-Bootloader,
    `4` Kernel und `12` Ring-3-ELFs (`18` Binaries gesamt!).

## 3. Pflicht-Abnahmeläufe

- Vollständiger lokaler CI-Spiegel:
  - `cargo fmt --all -- --check`
  - `make check && make test && make clippy` (inkl. `cargo clippy -p ferrum-kernel --lib -- -D warnings`)
  - `make image-release` (Messung & Dokumentation der neuen `[PERF-07]`-Durchlaufzeit `#19`)
  - `python3 scripts/check-driver-isolation.py --strict`
  - `python3 scripts/check-isa-gates.py`
  - `python3 scripts/verify-ferrum.py dist/ferrumos.img`
  - `make test-qemu-smoke` (`12/12`+ Topologien **PASS**)
- Markdown-Qualitätsgate für alle geänderten Dokumentationsdateien:
  - `python3 scripts/wrap-markdown.py -w 110 --check docs/planning/M13*.md docs/roadmap.md docs/backlog-plan.md`

## 4. Abschluss & Übergabe an Hardware-Verifikation

- Nach grüner `12/12`+-QEMU-Abnahme und grünem GitHub-Actions-CI-Lauf auf `dev` ist `v0.13.0` bereit für den
  USB-Stick-Sync (`System/Library/CoreServices/boot.efi`, `EFI/BOOT/*`, `EFI/FERRUM/*.elf`,
  `EFI/FERRUM/DRV/*.elf` und `EFI/FERRUM/FONTS/{boot,jetbrains-mono}.fgf`) zur visuellen und funktionalen
  Prüfung auf den vier physischen Ziel-MacBooks (`A1181`, `A1278`, `A1425`, `A1502`).
