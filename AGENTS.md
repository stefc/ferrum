---
description: Projektregeln, Sicherheitsleitplanken und Build-Invarianten für FerrumOS.
---

# FerrumOS – Agenten-Regeln

## Sprache & Kommunikation
- Antworte auf Deutsch und halte Repo-Dokumentation (`README.md`, `docs/*`) sowie Code-Kommentare auf Deutsch.
- Gib ehrlich an, welche Tests/Prüfungen tatsächlich gelaufen sind und welche noch offen sind (z. B. echte MacBook-Hardware oder YAML-Parsing).

## Scope & Hardware-Sicherheit
- Implementiere immer nur den explizit angefragten Milestone/Sprint (vgl. `docs/roadmap.md`). Nicht eigenmächtig zum nächsten Milestone springen.
- **Speicher-Sicherheitsregel:** Ungetesteten Storage- oder Dateisystem-Code niemals gegen das interne macOS-Volume eines MacBooks testen. Immer zuerst QEMU/OVMF verwenden, auf echter Hardware ausschließlich einen separaten USB-Stick oder eine Testpartition.
- Hardware-Zielreihenfolge: Start mit **A1278** (`x86_64-unknown-uefi`), spätere Ausdehnung auf A1425, A1502, A1708 und ggf. A1181.

## Build- & Repo-Invarianten
- Kein Default-Target in `.cargo/config.toml` setzen, damit Host-Tests (`cargo test -p ferrum-common -p ferrum-kernel`) direkt laufen. Für den Bootloader `--target x86_64-unknown-uefi` immer explizit angeben.
- `rust-toolchain.toml` nicht von `nightly` / `rust-src` / `x86_64-unknown-uefi` wegändern, solange nicht ausdrücklich gewünscht.
- `efi_main` in `crates/boot` als `pub unsafe extern "efiapi" fn efi_main(...)` mit `# Safety`-Dokumentation belassen (vermeidet `clippy::not_unsafe_ptr_arg_deref`).
- Bootfähige USB-Images für Apple EFI immer als **GPT + FAT32-ESP (`set 1 esp on`)** über `scripts/make-usb-img.sh` erzeugen, nicht als rohes Superfloppy-FAT32.
- Keine Build-Binaries oder Images (`target/`, `dist/`, `*.efi`, `*.img`) committen; `Cargo.lock` wird getrackt. `LICENSE-APACHE` unverändert (SPDX-Original) belassen.
- Keine lokalen Benutzerpfade in Repo-Dateien aufnehmen (öffentliches Repository).
