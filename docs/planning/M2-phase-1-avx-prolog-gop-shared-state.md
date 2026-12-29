# Milestone M2 – Phase 1: AVX-Prolog (`efi_start`), GOP-Framebuffer & `#[repr(C)]` Shared State

## 1. Zielsetzung

Erschließt Hardware-Floating-Point (AVX) für schnelles prozedurales Grafik- und Audio-Rendering im
UEFI-Bootloader, liest den GOP-Framebuffer vollständig aus und definiert ABI-stabile
`#[repr(C)]`-Strukturen für den nahtlosen Übergang in Milestone M3.

## 2. Betroffene Crates & Dateien

- `targets/x86_64-unknown-uefi-avx.json` & `Makefile`:
  - Definiert das benutzerdefinierte UEFI-Target mit aktivierter Hardware-SSE/AVX-Codegenerierung.
  - Trennt CI (`dev`/`main`) und Release-Deployment (`.github/workflows/{ci.yml,release.yml}`).
- `crates/boot/src/main.rs` & `crates/boot/src/uefi.rs`:
  - Ergänzt den reinen Integer-Einstiegs-Prolog `efi_start`: schaltet `CR0.EM = 0`,
    `CR4.OSFXSR | OSXMMEXCPT | OSXSAVE` und `XCR0 |= 0x7` vor dem ersten Rust-Prolog frei.
  - Ruft `EFI_GRAPHICS_OUTPUT_PROTOCOL` ab (`width`, `height`, `stride`, `fb_base`, `PixelFormat`
    `RGBR`/`BGRR`/`Bitmask`) und kalibriert die `RDTSC`-Zeitbasis.
- `crates/common/src/lib.rs`:
  - Führt `#[repr(C)]`-Typen `PixelFormat`, `FramebufferInfo`, `BootAnimState` und `BootInfo` ohne
    Rust-ABI-`Option` ein.

## 3. Pflicht-Unit-Tests & Checks

- `make test` prüft Layout-Invarianten in `ferrum-common`.
- `make clippy` auf Host und `targets/x86_64-unknown-uefi-avx.json` mit `-D warnings` grün.
- Verifikation der aktiven Registerwerte (`CR4 = 0x40668`, `XCR0 = 0x7`) im Bootlog unter QEMU/OVMF
  sowie auf A1278, A1425 und A1502.

## 4. Phasen-Gate

- Bootloader aktiviert AVX ohne `#UD` auf Ivy Bridge und Broadwell und liefert konsistente
  `FramebufferInfo`- & `TSC`-Werte.
