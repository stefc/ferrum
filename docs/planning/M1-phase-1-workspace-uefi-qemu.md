# Milestone M1 – Phase 1: Rust-Nightly-Toolchain, Cargo-Workspace & QEMU/OVMF-Start

## 1. Zielsetzung

Legt das reproduzierbare Projektgerüst für FerrumOS an: `rust-toolchain.toml`, Cargo-Workspace mit
`ferrum-boot`, `ferrum-common` und dem ersten `ferrum-kernel`-Modulgerüst, `Makefile`-Ziele für
Build/Check/Test, QEMU/OVMF-Startskript sowie automatisierte CI- und Rolling-Image-Workflows.

## 2. Betroffene Crates & Dateien

- `rust-toolchain.toml`, `Cargo.toml`, `Cargo.lock`, `.gitignore`, `LICENSE-MIT`, `LICENSE-APACHE`:
  - Pinnt `nightly` samt `rust-src` und Target `x86_64-unknown-uefi`.
  - Definiert den Workspace ohne globales Default-Target in `.cargo/config.toml`, damit Host-Tests
    ohne Target-Überschreibung direkt laufen.
- `crates/common/src/lib.rs`, `crates/kernel/src/{lib.rs,arch,audio,drivers,fs,graphics,mm,shell,terminal}`:
  - Legt gemeinsame Konstanten/Typen und die spätere Kernel-Modulstruktur als `#![no_std]`-Fundament an.
- `crates/boot/src/{main.rs,uefi.rs}`:
  - Minimaler UEFI-Einstiegspunkt `pub unsafe extern "efiapi" fn efi_main(...)` mit `SimpleTextOutput`
    und erstem `Hello FerrumOS!`-Banner.
- `Makefile`, `scripts/run-qemu.sh`, `.github/workflows/{ci.yml,release.yml}`:
  - Standardisiert `make esp`, `make esp-release`, `make image`, `make run`, `make check`, `make test`
    und `make clippy` inkl. OVMF-Firmware-Erkennung unter Linux.

## 3. Pflicht-Unit-Tests & Checks

- `cargo fmt --all -- --check` und `cargo clippy` (`-D warnings`) für Host-Crates und
  `x86_64-unknown-uefi`.
- `ferrum-common`-Basis-Unit-Tests auf dem Host (`make test`).
- QEMU/OVMF-Starttest (`make run`): `BOOTX64.EFI` startet fehlerfrei und gibt den Boot-Banner aus.

## 4. Phasen-Gate

- Clean-Checkout baut `EFI/BOOT/BOOTX64.EFI` deterministisch, startet unter QEMU/OVMF und erzeugt in
  GitHub Actions ein verifiziertes Boot-Image (`00b20f9`, `bb1a848`).
