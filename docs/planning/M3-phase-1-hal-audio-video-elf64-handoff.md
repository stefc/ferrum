# Milestone M3 – Phase 1: `ferrum-hal` / `ferrum-hal-audio`, ELF64-Kernels & `ExitBootServices()`-Handoff

## 1. Zielsetzung

Trennt wiederverwendbare Bus-, Video- und Audio-HAL-Schichten vom Bootloader, führt eigene
modellspezifische Bare-Metal-ELF64-Kernels (`a1278`/`a1425`/`a1502`) an Link-Basis `0x04000000` ein
und vollzieht den sauberen `ExitBootServices()`-Übergang samt nahtloser `RDTSC`-Audio-/Splash-Übergabe.

## 2. Betroffene Crates & Dateien

- `crates/hal/` (`bus/pci.rs`, `bus/mmio.rs`, `video/{mod.rs,font.rs,splash.rs}`):
  - Extrahiert PCI-/MMIO-Zugriffe sowie den prozeduralen Splash-/Font-Renderer aus `ferrum-boot`,
    sodass Bootloader und Kernel denselben Code teilen.
- `crates/hal-audio/` (`transport.rs`, `strategy/{intel_hda.rs,cirrus.rs}`):
  - Entkoppelt Intel-HDA-Transport (`CORB`/`RIRB`, `BDL`-Ring-DMA, `EFI_PCI_IO_PROTOCOL` für
    `A1502`-VT-d) von Codec-Strategien (`CS4206` vs. `CS4208` mit Apple-Verb-/GPIO-Fixups).
- `targets/x86_64-unknown-none-{ivy,broadwell}.json`, `crates/kernel/kernel.ld`,
  `crates/kernel/src/{main.rs,platform.rs}`:
  - Linkt `a1278-kernel.img`, `a1425-kernel.img` (AVX 1.0) und `a1502-kernel.img` (AVX2/FMA3) an
    `0x04000000` mit `.bss` auf `ALIGN(16384)`.
- `crates/common/src/lib.rs`, `crates/boot/src/{main.rs,uefi.rs,elf64.rs}`:
  - Erweitert `BootInfo` auf ABI v4 (`FERRUM_BOOT_MAGIC`, `FramebufferInfo`, Memory-Map-Descriptor,
    `rsdp_addr`, `BootMode`, `AudioHandoffState`, `BootAnimState`), implementiert den ELF64-Loader,
    `ExitBootServices()`-Retry-Loop und `COM1`-Sofort-Lebenszeichen.

## 3. Pflicht-Unit-Tests & Checks

- `ferrum-common`-ABI-Layout-Tests für `BootInfo` v4 und `AudioHandoffState`.
- ELF64-Header-Prüfung aller 3 Kernel-Binaries (`ELF64`, `EM_X86_64`, Einstieg `kernel_entry`).
- QEMU/OVMF-Start bestätigt `ExitBootServices()`, Kernel-Eintritt und unterbrechungsfreies
  HDA-One-Shot-Weiterspielen über `RDTSC`.

## 4. Phasen-Gate

- Alle drei Ziel-Kernels bauen mit `make esp-release` und starten nach `ExitBootServices()` sauber
  durch.
