# FerrumOS Dateisystem-Hierarchie (`filesystem-hierarchy`)

Diese Referenz beschreibt die verbindliche Verzeichnisstruktur einer installierten **ϜerrumΩΣ**-Root-Partition
(`exFAT`, Volume-Label `FerrumOS`) sowie die Abgrenzung zwischen realen persistenten
Datenträger-Verzeichnissen
und rein virtuellen VFS-/RAM-Pseudo-Verzeichnissen.

## 1. Übersicht der realen persistenten Verzeichnisse

Beim Formatieren mit `mkfs.exfat -L FerrumOS <partition>` (ohne `--no-skeleton`) sowie bei einer
SSD-Installation über `install <disk>` legt FerrumOS exakt die folgenden **6 realen Verzeichnisbäume** auf der
`exFAT`-Partition an:

| Pfad | Zugriff | Zweck & typische Inhalte |
| :--- | :--- | :--- |
| `/boot` | `RW` | Wurzel für Boot-Komponenten und den Mountpoint der EFI-Systempartition. |
| `/boot/efi` | `RO` (ESP-Mount) | Einhängepunkt der `FAT32`-EFI-Systempartition (`\EFI\FerrumOS\` auf SSD, `\EFI\BOOT\` & `\EFI\FERRUM\` auf USB). Enthält Bootloader, signierte `kernel.a*`, `FGF`-Fonts (`boot.fgf`, `jetbrains-mono.fgf`) sowie die Ring-3-Treiber und -Utilities. |
| `/bin` | `RW` | Zukünftiger Ablageort für signierte Benutzer-Binaries und Skripte auf der Root-Partition. |
| `/etc` | `RW` | Systemkonfiguration (z. B. Tastatur-Overrides, Host-/Boot-Notizen, persistente Einstellungen). |
| `/root` | `RW` | Standard-Heimatverzeichnis der interaktiven Shell (`cd`, `cd ~`). |
| `/var` & `/var/log` | `RW` | Persistente Laufzeit- und Diagnosedaten: automatisches Kernel-Boot-Log (`<MODELL>-<YYYYMMDD-HHMMSS>-kernel.log`), `dmesg --save`-Exports und Hardware-Diagnosen. |
| `/mnt` | `RW` | Einhängepunkt für zusätzliche Wechselmedien und Datenpartitionen (z. B. `/mnt/data` beim USB-Boot). |

## 2. Bewusste Abgrenzung: Keine virtuellen Pseudo-Ordner auf Disk

FerrumOS verzichtet **strikt** darauf, virtuelle Pseudo-Verzeichnisse wie `/dev`, `/tmp`, `/run` oder `/sys`
als leere Ordner auf der `exFAT`-Partition anzulegen:

- **Kein `/dev` auf Disk:** Geräte- und Block-Inventar werden capability-isoliert über die Ring-3-Treiber
  (`usb-drv.elf`, `storage-drv.elf`) und die Befehle `lsblk`, `pci`, `usb` und `gpt` exponiert.
- **Kein `/tmp` oder `/run` auf Disk:** Flüchtige IPC- und Session-Zustände leben ausschließlich im
  geschützten RAM der jeweiligen Ring-3-Server (`vfs-server.elf`, `tty`).
- **Kein `/sys` auf Disk:** System-, CPU-, Speicher- und Telemetrie-Daten werden strukturiert über die
  Read-Only-Gateways (`sys`, `mem`, `bootchart`, `cpuid`, `msr`, `acpi`, `nvram`) bereitgestellt.

## 3. USB-Live-Boot vs. SSD-Installation

- **USB-Live-Boot (`FERRUMOS`-Stick & Multi-Image-Stick):**
  - `/boot/efi` bindet die tatsächlich gebootete `FAT32`-ESP des USB-Sticks Read-Only ein. Auf
    Multi-Image-Sticks (`scripts/make-multi-usb-img.sh`) ermittelt `ferrum-boot` dazu vor
    `ExitBootServices()` die GPT-`UniquePartitionGUID` und Start-LBA aus dem UEFI-DevicePath
    (`BootModuleTableHeader` v2), sodass statt der ersten Partition gezielt das gestartete Release als
    `/boot/efi` gemountet wird.
  - Eine zweite `exFAT`-Partition (`FERRUM-DATA`, GPT-Name `FERRUM-TEST`, `GUID_FERRUM_TEST`) wird
    automatisch unter `/mnt/data` Read/Write eingehängt und steht auf Multi-Image-Sticks allen
    `exFAT`-fähigen FerrumOS-Versionen gemeinsam zur Verfügung.
  - Der USB-exklusive Installer `/boot/efi/EFI/FERRUM/install.elf` steht nur im USB-Live-Betrieb bereit.
- **Installierte Ziel-SSD (`FerrumOS`):**
  - `vfs-server.elf` erkennt die `exFAT`-Partition mit dem Volume-Label **`FerrumOS`** automatisch als
    primären **Root-Mount `/`** (`RW`) und hängt die dazugehörige `FAT32`-ESP unter `/boot/efi` (`RO`) ein.
  - Alle Kernel-, Font- und Ring-3-Systemdateien liegen koexistenzfähig unter `/boot/efi/EFI/FerrumOS/`.
  - `install.elf` wird aus Sicherheitsgründen **niemals** auf die Ziel-SSD kopiert.

## 4. Speicher-Schutz (`WPROT`)

Unabhängig vom Mountpoint bleiben macOS- und Firmware-Partitionen (`Apple-APFS`, `Apple-HFS+`,
`Apple-CoreStorage`, `Apple-Boot`, `EFI-System`) in `storage-drv.elf` unveränderlich schreibgeschützt
(`ERRNO_WRITE_PROTECTED`). `mkfs.exfat` lehnt Whole-Disk-Ziele (z. B. `sata0`), aktiv gemountete Partitionen
sowie jede `WPROT`-geschützte Partition ab, bevor ein einziger Sektor beschrieben wird.
