# ϜerrumΩΣ – SSD-Installationsleitfaden

Diese Anleitung beschreibt die sichere Installation von **ϜerrumΩΣ** vom `FERRUMOS`-USB-Stick auf eine
interne oder externe SSD (`AHCI` auf `A1181`–`A1425`, `PCIe-NVMe` auf `A1502`).

> [!IMPORTANT]
> **Schutz bestehender macOS-Installationen (`WPROT`):**
> `storage-drv.elf` sperrt sämtliche Schreibzugriffe auf `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`
> und `Apple-Boot` unveränderlich (`ERRNO_WRITE_PROTECTED`) — selbst für `install.elf`. Dennoch gilt vor
> jeder Änderung an einer echten SSD: **Immer zuerst ein aktuelles macOS-Backup (Time Machine) anlegen!**

## Voraussetzungen

1. Bootfähiger `FERRUMOS`-USB-Stick (enthält `/EFI/FERRUM/install.elf`).
2. Ziellaufwerk (z. B. `sata0` oder `nvme0n1`) mit mindestens **1 GiB** zusammenhängendem freien Speicherplatz
   (bei einer komplett leeren SSD ohne bestehende EFI-Systempartition mindestens **1.088 MiB**).
3. Bei Dual-Boot mit macOS: Den gewünschten freien Speicherplatz vorab im macOS-Festplattendienstprogramm
   (oder via `diskutil apfs resizeContainer`) als unpartitionierten Freiraum anlegen.

## Weg A: Vollautomatische Installation mit `install` (empfohlen)

1. Vom `FERRUMOS`-USB-Stick booten (`Alt`/`Option` beim Einschalten).
2. Verfügbare Laufwerke und freien Speicherplatz prüfen:

```text
lsblk
gpt -p sata0
gpt -v sata0
```

3. Installation auf die Ziel-SSD starten (Gerätenamen explizit bestätigen):

```text
install sata0 --yes-confirm-disk=sata0
```

Was `install` automatisch und crash-sicher ausführt:
- **Leere SSD:** Legt Protective-MBR + GPT, eine `64-MiB`-`FAT32`-ESP (`FERRUMOS`) und eine
  `1-GiB`-`exFAT`-Root-Partition (`FerrumOS`) an.
- **Bestehende Dual-Boot-SSD:** Lässt alle `Apple-*`-Partitionen byte-identisch unberührt, legt nur im
  freien Bereich die `1-GiB`-`FerrumOS`-Partition an und sichert eine vorhandene fremde
  `/EFI/BOOT/BOOTX64.EFI` idempotent nach `/EFI/BOOT/BOOTX64.EFI.bak` (eine bestehende `.bak` wird niemals
  überschrieben!).
- Kopiert Bootloader, Kernels (`kernel.a*`), `FGF`-Fonts, Treiber (`DRV/*.elf`) und Ring-3-Utilities nach
  `/EFI/FerrumOS/` — **`install.elf` wird strikt ausgeschlossen** und verbleibt ausschließlich auf dem
  USB-Stick.
- Formatiert die `FerrumOS`-Root-Partition als `exFAT` samt POSIX-Standardstruktur (`/boot/efi`, `/bin`,
  `/etc`, `/root`, `/var/log`, `/mnt`).
- Schreibt nach vollständigem `flush()` die Apple-EFI-NVRAM-Variable `efi-boot-device-data` (plus
  UEFI-`BootNext` als Fallback) und löst den Neustart aus.
- **Hinweis für `A1181` (32-Bit-EFI):** Da kein 64-Bit-Runtime-`SetVariable`-Thunk existiert, beim
  Neustart `Alt`/`Option` gedrückt halten und `FerrumOS` im Startup-Manager wählen.

## Weg B: Manuelle Vorbereitung mit `gpt` & `mkfs.exfat`

Wer Partitionierung und Formatierung Schritt für Schritt steuern möchte:

```text
# 1. Trockenlauf ohne Sektor-Schreibzugriff
gpt sata0 -n 0:0:+1G -t 0700 -c FerrumOS --dry-run

# 2. Partition tatsächlich anlegen & GPT-Prüfsummen verifizieren
gpt sata0 -n 0:0:+1G -t 0700 -c FerrumOS --yes-confirm-disk=sata0
gpt -v sata0

# 3. Neue Partition (z. B. sata0p3) als exFAT inkl. POSIX-Standardstruktur formatieren
mkfs.exfat -L FerrumOS sata0p3 --yes-confirm-part=sata0p3

# 4. Einhängen & prüfen
mount --rw sata0p3 /mnt
ls -la /mnt
```
