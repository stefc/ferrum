# Milestone M4 – Phase 5: Dual-EFI (`BOOTX64`/`BOOTIA32`), `trampoline32`, UGA & MacBook `A1181` (`v0.4.1`)

## 1. Zielsetzung

Erweitert FerrumOS rückwärtskompatibel bis zum Core-2-Duo-MacBook **A1181** (`MacBook5,2`, ohne
AVX/SSE4.1 und teils mit 32-Bit-EFI/UGA) durch paralleles Dual-EFI, einen 32→64-Bit-Long-Mode-Trampolinpfad,
das dedizierte Target `kernel.a1181` und die neue Realtek-/MCP79-Audio-Strategie.

## 2. Betroffene Crates & Dateien

- `targets/{x86_64-unknown-uefi-sse2,i686-unknown-uefi-sse2,x86_64-unknown-none-core2}.json` & `Makefile`:
  - Stellt `ferrum-boot` von Pflicht-AVX auf SSE2-Baseline + bedingtes `CPUID`-AVX-Unlock um und baut
    parallel `BOOTX64.EFI` und `BOOTIA32.EFI` sowie `kernel.a1181` (`0` AVX/SSE4.1).
- `crates/boot/src/{trampoline32.rs,uga.rs,main.rs,uefi.rs}` & `crates/common/src/lib.rs`:
  - `uga.rs`: Apple-UGA-Framebuffer-Fallback für ältere 32-Bit-MacBooks ohne GOP.
  - `trampoline32.rs`: `24-KiB`-Identity-Map (`0..4 GiB`) und sauberer 32→64-Bit-Long-Mode-Switch in
    den 64-Bit-ELF64-Kernel.
  - `BootInfo` ABI v7 (`400 B`): Cross-Bitness-sicher ohne `usize` und ohne Rust-`Option`.
- `crates/hal-audio/src/strategy/{mod.rs,realtek.rs}` & `crates/hal-audio/src/transport.rs`:
  - Neue Strategie `realtek.rs` (`ALC885`/`ALC889A`, GPIO `0x03`) samt Nvidia-MCP79-Quirk
    `AZX_DCAPS_CORBRP_SELF_CLEAR` (`10DE:0AC0`).
- `crates/hal/src/video/mod.rs` & `crates/common/src/audio_dt.rs`:
  - Runtime-ISA-Dispatch (`AVX 1.0` vs. `SSE2`-Fallback) für Video-Streaming und Audio-Synthese.
- `docs/report/milestone-4-abschlussbericht.md`, `docs/backlog-plan.md`, `docs/roadmap.md`:
  - Dokumentiert die erfolgreiche `A1181`-Verifikation und räumt abgeschlossene Einzelpläne auf
    (`3802ab0`, Tag `v0.4.1`).

## 3. Pflicht-Unit-Tests & Checks

- `ferrum-common` Cross-Bitness-`size_of`/`offset_of!`-Tests für `BootInfo` ABI v7 (`400 B`).
- `make clippy` über beide UEFI-Targets (`x86_64` + `i686`) und alle 4 Kernel-Targets (`core2`, `ivy`,
  `broadwell`).
- Echte Hardware-Verifikation auf **`A1181` (`MacBook5,2`)**: GOP `1280×800`, `BootConfig`-NVRAM,
  MCP79/Realtek-Ton, `2,0 s` Bootzeit und `101 fps` bestätigt (`OVMF32.fd`/`MacBook2,1` als Backlog
  notiert).

## 4. Phasen-Gate

- Milestone M4 (`v0.4.0` / `v0.4.1`) abgeschlossen; alle 4 MacBook-Zielmodelle (`A1181`, `A1278`,
  `A1425`, `A1502`) werden vom gemeinsamen Build- und USB-Image-System abgedeckt.
