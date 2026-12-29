# Milestone M1 – Phase 2: Apple-EFI-Konsole, GPT+FAT32-USB-Image & `.VolumeIcon.icns`

## 1. Zielsetzung

Macht `BOOTX64.EFI` auf echten Apple-MacBooks sichtbar und über den Apple-Startup-Manager (`Option`/`Alt`)
zuverlässig bootbar — inklusive korrekter GPT-ESP-Partitionierung, eigenem Volume-Icon und
sicherheitsgeprüftem USB-Deployment.

## 2. Betroffene Crates & Dateien

- `crates/boot/src/uefi.rs`, `crates/boot/src/main.rs`:
  - Ergänzt `EFI_CONSOLE_CONTROL_PROTOCOL` (`GUID F42F7782-012E-4C12-9956-49F94304F721`) und ruft vor
    der ersten Textausgabe `SetMode(Text)` auf, damit Apple-EFI-Displays aus dem Grafik-Startbildschirm
    in den Textmodus wechseln.
  - Verwendet für `con_out` konsequent ASCII (`FerrumOS`), da Apple-EFI-Bitmap-Fonts keine
    altgriechischen Zeichen enthalten.
- `scripts/make-usb-img.sh`:
  - Erzeugt ein bootfähiges GPT-Image mit FAT32-ESP (`parted` + `set 1 esp on`, `mkfs.vfat`, `mcopy`),
    bestückt mit `EFI/BOOT/BOOTX64.EFI`, `FERRUM.TXT` und `.VolumeIcon.icns`.
- `scripts/make-volume-icon.sh` & `assets/ferrum.png`:
  - Generiert `.VolumeIcon.icns` inkl. klassischer `it32`/`t8mk`-Chunks für ältere Apple-EFI-Versionen
    (`*.icns` und `Ferrum.iconset/` bleiben in `.gitignore`).
- `scripts/update-usb-efi.sh`:
  - Schreibt Updates ausschließlich auf einen per `TRAN=usb`, `vfat`, `LABEL=FERRUMOS` und
    `FERRUM.TXT` verifizierten USB-Stick mit anschließender `cmp -s`-Kontrolle.

## 3. Pflicht-Unit-Tests & Checks

- `make image-release` prüft GPT-Partitionstabelle, ESP-Flag und vollständige Dateien im FAT32-Image.
- Visuelle Prüfung des Startup-Manager-Icons und der Textausgabe nach `SetMode(Text)` in QEMU/OVMF
  sowie auf echter MacBook-Hardware.

## 4. Phasen-Gate

- Der `FERRUMOS`-USB-Stick erscheint im Apple-Startup-Manager (`Alt`) mit eigenem Icon und startet
  `BOOTX64.EFI` mit klar lesbarer Textausgabe auf **A1278**, **A1425** und **A1502**.
