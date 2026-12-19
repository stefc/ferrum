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
- **Apple-EFI-Konsole:** Vor `con_out`-Ausgaben (`SimpleTextOutputProtocol`) muss `EFI_CONSOLE_CONTROL_PROTOCOL::SetMode(Text)` (`F42F7782-012E-4C12-9956-49F94304F721`) aufgerufen werden, sofern vorhanden. Ältere Intel-Macs (getestet: A1278, A1425, A1502) starten sonst unsichtbar im Grafikmodus; OVMF besitzt dieses Protokoll nicht.
- **Volume-Icon-Pipeline:** `assets/ferrum.png` ist die getrackte Quelle; `assets/Ferrum.iconset/` und `*.icns` bleiben in `.gitignore`. `.VolumeIcon.icns` immer über `scripts/make-volume-icon.sh` erzeugen, damit Legacy-`it32`/`t8mk`-Chunks (128×128 PackBits-RLE, 4 führende Null-Bytes) für ältere Apple-EFI-Startup-Manager erhalten bleiben.
- **MacBook-„Lebenszeichen“:** Keinen Legacy-PC-Speaker-Beep (`0x61`) als Boot-Nachweis auf MacBooks verwenden (nicht verdrahtet); stattdessen UEFI-Konsole, GOP oder Intel HDA nutzen.
- **USB-Update:** Zum schnellen Aktualisieren von `EFI/BOOT/BOOTX64.EFI` auf einem bereits eingerichteten FerrumOS-Stick bevorzugt `./scripts/update-usb-efi.sh` nutzen (prüft `TRAN=usb`, `vfat`, Label `FERRUMOS` und `FERRUM.TXT`).
