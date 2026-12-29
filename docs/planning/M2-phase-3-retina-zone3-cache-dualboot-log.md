# Milestone M2 – Phase 3: Retina-`2×2`-Upscaling, Zone-3-Cache, `Esc`-Dual-Boot & `boot.log`

## 1. Zielsetzung

Macht den Bootscreen auch auf `2560×1600`-Retina-Displays (`A1425`, `A1502`) geschmeidig, trennt
Grafik-Default sauber vom `Esc`-Textkonsolen-Fallback und persistiert sowohl die gemessene Bootdauer
im UEFI-NVRAM als auch vollständige Diagnose-Logs direkt auf dem USB-Stick.

## 2. Betroffene Crates & Dateien

- `crates/boot/src/splash.rs`:
  - Ergänzt `title_glow_cache` und `title_static_cache` (Zone-3-Caching), stellt alle Dirty-Rects
    ausschließlich per RAM-Zeilen-Bursts (`copy_nonoverlapping`) wieder her und aktiviert ab
    `height >= 1200` automatisches `2×2`-Upscaling für Hintergrund/Logo samt 2-stufigem Fade bei
    nativ scharfen Schriften.
- `crates/boot/src/main.rs` & `crates/boot/src/uefi.rs`:
  - Dual-Boot-Weiche: Default startet direkt im Grafikmodus (`enable_cursor(false)`) ohne
    Tastendruck; `Esc` beim Start schaltet auf den ASCII-Textkonsolen-Boot (`FerrumOS`).
  - Schreibt `<YYYYMMDD-HHMMSS>-boot.log` über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` auf das Boot-Volume
    und speichert `ferrum_boot_duration` im UEFI-NVRAM (Default beim ersten Start `10000 ms`).
  - Entfernt veraltete `TestString`-/`HII`-Checks nach negativem Apple-EFI-Test.
- `scripts/mount-usb-ro.sh`, `scripts/umount-usb.sh`:
  - Hilfsskripte zum sicheren Read-Only-Auslesen der `*-boot.log`-Dateien vom USB-Stick.

## 3. Pflicht-Unit-Tests & Checks

- Prüfung der geschriebenen `<YYYYMMDD-HHMMSS>-boot.log`-Dateien von QEMU/OVMF sowie von **A1278**,
  **A1425** und **A1502** (inkl. `2560×1600`-Retina-Pfad).
- Verifikation beider Boot-Modi (Default-Grafik und `Esc`-Konsole).

## 4. Phasen-Gate

- Retina-Displays (`A1425`, `A1502`) und `1280×800` (`A1278`) rendern flackerfrei; jeder Boot erzeugt
  ein persistentes Log auf dem FAT32-ESP.
