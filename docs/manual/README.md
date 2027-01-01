# ϜerrumΩΣ (`FerrumOS`) – Benutzerhandbuch (`v1.0`)

Willkommen im deutschen Benutzerhandbuch für **ϜerrumΩΣ** — ein Cleanroom-Microkernel-Betriebssystem in
`#![no_std]`-Rust für klassische Intel-MacBooks (**A1181** `MacBook5,2`, **A1278** `MacBookPro9,2`,
**A1425** `MacBookPro10,2`, **A1502** `MacBookPro12,1`).

## Inhaltsverzeichnis

1. [**Shell-Befehlsreferenz**](shell-commands.md) — Alle Ring-3-Utilities (`coreutils`, `shellutils`,
   `fsutils`, `hwutils`, `cpuutils`, `kbdutils`, `hudutils`, `procutils`, USB-exklusives `install`) und
   Ring-0-Builtins (`run`, `watch`, `trap`, Pipes & Umleitungen).
2. [**Tastenkombinationen & `:vim`-Referenz**](shortcuts-and-vim.md) — 8-Wege-Kompass-Sessions,
   Tastaturlayout (`Cmd+Space` `DE <-> US`), Scrollback, `Ctrl+R`-Suche und `:vim`-Kommandos.
3. [**SSD-Installationsleitfaden**](ssd-installation.md) — Sichere Vorbereitung und Installation auf eine
   interne oder externe SSD (`gpt` → `mkfs.exfat` → `install`) unter macOS-Dual-Boot-Schutz (`WPROT`).
4. [**Dateisystem-Hierarchie**](../arch/filesystem-hierarchy.md) — Übersicht der realen Verzeichnisse
   (`/boot/efi`, `/bin`, `/etc`, `/root`, `/var/log`, `/mnt`) und bewusster Verzicht auf Pseudo-Ordner.

## 1. Bauen aus dem Quelltext

```bash
# Vollständiges bootfähiges GPT/FAT32-USB-Image erzeugen (inkl. 4 Kernels, 9 Utilities, 4 Treiber, FGF-Fonts)
make image-release

# Nur EFI-Systempartition (target/esp/) aktualisieren
make esp-release

# Qualitäts-, Sicherheits-, Stack-, Isolations-, ISA- und QEMU-Gates ausführen
cargo fmt --all -- --check
make test
make clippy
make test-qemu-smoke
```

## 2. Booten (QEMU/OVMF & MacBook-Hardware)

- **QEMU/OVMF (Entwicklung & Smoke-Tests):**
  `make test-qemu-smoke` startet die komplette automatisierte QEMU-Matrix über alle Zielprofile (`a1181`
  Core 2 Duo TCG, `a1278` AHCI/xHCI/EHCI/High-RAM/HT-SMP, `a1502` NVMe `512 B`/`4Kn` & Intel `VT-d`,
  Supervisor-Recovery, Ed25519-Tamper, `gpt`/`mkfs.exfat`, SSD-Install und `FGF`-`CRC-32`-Negativtest).
- **MacBook-Hardware (`A1181`–`A1502`):**
  1. `FERRUMOS`-USB-Stick anstecken, MacBook einschalten und **`Alt`/`Option`** gedrückt halten.
  2. Im Apple-Startup-Manager das Volumen **FerrumOS** auswählen.
  3. Boot-Optionen: `Esc` wechselt in die klassische UEFI-Textkonsole und schreibt
     `<MODELL>-hardware.yaml` (`F2` erzwingt einen Hardware-YAML-Refresh vor dem Grafikboot); im regulären
     Grafikboot erscheint direkt der animierte Forge-Glass-Bootscreen ohne Textmodus und ohne
     Hardware-Dump, gefolgt vom 120-Hz-`FeTerm`-HUD.

## 3. Modellspezifische Hinweise & Sicherheitsgarantien

- **Speicher-Schutz (`WPROT`):** `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage` und `Apple-Boot` sind
  serverseitig in `storage-drv.elf` unter allen Umständen unveränderlich schreibgeschützt
  (`ERRNO_WRITE_PROTECTED`) — selbst für den USB-exklusiven Installer `install.elf`.
- **`A1181` (`MacBook5,2`, Core 2 Duo, 32-Bit-EFI):** Läuft über `BOOTIA32.EFI` + `kernel.a1181` (`0`
  AVX/SSE4.1/`PCID`/`LZCNT`). Da 32-Bit-Apple-EFI keinen 64-Bit-Runtime-`SetVariable`-Thunk anbietet,
  erfolgt die Startvolumen-Auswahl nach einer SSD-Installation über **`Alt`/`Option`**.
- **`A1278` / `A1425` (Ivy Bridge):** `AHCI` + `xHCI`/`EHCI`, `VT-d` aktiv, `CS4206`/`CS4207` Audio.
- **`A1502` (Broadwell Retina):** `PCIe-NVMe` (Bus `04`, `512 B`/`4Kn`) + `xHCI`, `VT-d` mit
  `INTR_REMAP`, `CS4208` Audio, adaptives NVMe-Micro-Polling (`[PERF-08]`).
- **Automatische Boot-Logs:** Der Bootloader schreibt im regulären Boot ausschließlich
  `<MODELL>-<TS>-boot.log` auf die eigene Boot-ESP (sowie `<MODELL>-hardware.yaml` nur bei `Esc` oder `F2`);
  der Kernel persistiert nach `UiSettled` automatisch `<MODELL>-<TS>-kernel.log` nach `/var/log/` (SSD)
  bzw. `/mnt/data/` (gemeinsame `exFAT`-Datenpartition `FERRUM-DATA` auf Single- und Multi-Image-USB-Sticks).
