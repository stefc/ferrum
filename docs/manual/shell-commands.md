# ϜerrumΩΣ – Shell-Befehlsreferenz

Alle Werkzeuge laufen capability-isoliert in Ed25519-signierten Ring-3-Utilities (`__discover` beim Boot).
Mit `help <befehl>` zeigt die Shell jederzeit die kompakte Syntax, Kategorie und Quell-ELF an.

## 1. Dateisystem (`fsutils.elf`)

| Befehl | Optionen & Syntax | Beschreibung |
| :--- | :--- | :--- |
| `pwd` | `pwd [-L\|-P]` | Gibt das aktuelle Arbeitsverzeichnis aus. |
| `cd` | `cd [pfad\|~\|-]` | Wechselt das Verzeichnis (`cd` / `cd ~` → `/root` oder `/`, `cd -` → vorheriges Verzeichnis). |
| `ls` | `ls [-l\|-a\|-h\|-1\|-r\|-S] [pfad...]` | Listet Verzeichnisse oder Dateien (Langformat, versteckte Dateien, KiB/MiB, 1/Zeile, Größensortierung, umgekehrt, Streaming > 256 Einträge). |
| `cat` | `cat [-n\|-b\|-s] [--head N] [--hex] <datei>...` | Streamt eine oder mehrere Textdateien (Zeilennummern, nur nicht-leere Zeilen, Leerzeilen zusammenfassen, Hex-Vorschau). |
| `stat` | `stat <pfad>` | Zeigt Metadaten (Typ, Größe, Zeitstempel, Read-Only-Flag). |
| `df` | `df` | Zeigt alle eingehängten Dateisysteme samt Cluster- und Speicherbelegung. |
| `mount` | `mount [--ro\|--rw] <part> <mp>` | Hängt eine Partition unter einem Mountpoint ein (`CAP_VFS_ADMIN`). |
| `umount` | `umount <mp>` | Flusht Caches und hängt einen Mountpoint sauber aus (`CAP_VFS_ADMIN`). |
| `mkdir` | `mkdir [-p\|-v] <dir>...` | Legt ein oder mehrere Verzeichnisse an (`-p` inkl. Elternverzeichnisse). |
| `rmdir` | `rmdir [-p\|-v] <dir>...` | Löscht leere Verzeichnisse (`-p` inkl. leerer Eltern). |
| `touch` | `touch <datei>...` | Legt eine oder mehrere leere Dateien an. |
| `write` | `write <datei> <text>` | Schreibt Text direkt in eine Datei auf einem `RW`-Mount. |
| `cp` | `cp [-r\|-R\|-f\|-v] <src>... <dst>` | Kopiert Dateien oder Verzeichnisbäume (unter `WPROT`). |
| `mv` | `mv [-f\|-v] <src>... <dst>` | Verschiebt Dateien (inkl. Zielverzeichnis-Auflösung). |
| `rm` | `rm [-r\|-R\|-f\|-v] <pfad>...` | Löscht Dateien oder Verzeichnisbäume (`-r` erforderlich für Ordner, Zyklusschutz `MAX_DEPTH=16`). |
| `mkfs.exfat` | `mkfs.exfat -L <label> <part> [--cluster-size KiB] [--no-skeleton] --yes-confirm-part=<part>` | Formatiert eine ungemountete GPT-Partition als `exFAT` inkl. POSIX-Skeleton (`CAP_VFS_ADMIN`, `WPROT`-gesichert). |

## 2. Shell & Streaming-Filter (`shellutils.elf`)

| Befehl | Optionen & Syntax | Beschreibung |
| :--- | :--- | :--- |
| `help` | `help [befehl]` | Gruppierte Befehlsübersicht oder Detailhilfe zu einem einzelnen Befehl. |
| `echo` | `echo [-n\|-e\|-E] [--] [text...]` | Gibt Text aus (`-n` ohne Newline, `-e` Escape-Sequenzen `\n`, `\t`, `\xHH`, `\e`). |
| `clear` | `clear [-x]` | Leert den Bildschirm (`-x` erhält das Scrollback). |
| `tty` | `tty` | Zeigt Zustand der aktuellen `Rex`-TTY-Session (Zeilen, Verlauf, Puffer). |
| `history` | `history` | Listet die bis zu 64 letzten Shell-Kommandos auf. |
| `utils` | `utils` | Zeigt alle geladenen, Ed25519-verifizierten Ring-3-Utilities und Applets. |
| `grep` | `<cmd> \| grep [-i\|-v] <muster>` | Filtert Zeilen aus `stdin` (optional Case-Insensitive / invertiert). |
| `head` | `<cmd> \| head [-n] [N]` | Gibt die ersten `N` Zeilen (Standard `10`) aus. |
| `tail` | `<cmd> \| tail [-n] [N]` | Gibt die letzten `N` Zeilen (Standard `10`) aus. |
| `wc` | `<cmd> \| wc` | Zählt Zeilen, Wörter und Bytes aus `stdin`. |
| `xxd` | `xxd [pfad \| --phys 0xADDR [len]]` | Hex-Dump aus `stdin`, einer Datei oder sicherer physischer Adresse. |

## 3. System, Speicher & Energie (`coreutils.elf`)

| Befehl | Optionen & Syntax | Beschreibung |
| :--- | :--- | :--- |
| `version` | `version` | Zeigt FerrumOS-Version, aktives Kernel-Target und `BootInfo`-ABI-Version. |
| `uname` | `uname [-a\|-A\|-s\|-n\|-r\|-v\|-m\|-p\|-o]` | Cleanroom-Systeminfo (`-A` formatierte Tabelle mit MacBook-Plattform). |
| `sys` | `sys` | Kompakte Übersicht zu CPU, RAM, ACPI, PCI und Boot-Status. |
| `mem` | `mem` | Zoned-Buddy- und SLUB-Heap-Speicherstatistik (`ZoneDma32` / `ZoneNormal`). |
| `heap` | `heap` | Detaildiagnose des Kernel-SLUB-Allocators. |
| `date` | `date` | Lokale Uhrzeit (inkl. Zeitzone, Sonnenstand & Geo-Position aus NVRAM). |
| `uptime` / `irq` | `uptime` | Laufzeit, HPET/LAPIC-Timer und IRQ-Zähler (`0` Spurious). |
| `bootchart` | `bootchart [--ascii\|--json\|--yaml]` | 14-Phasen-Boot-Timeline vom UEFI-Start bis `UiSettled`. |
| `idt` / `acpi` / `audio` / `nvram` | `<befehl>` | Read-Only-Diagnose für IDT/IST1, ACPI-Tabellen, HDA-Audio und NVRAM. |
| `dmesg` | `dmesg [--save [pfad]]` | Zeigt das Kernel-Protokoll oder speichert es auf einem `RW`-Mount. |
| `reboot` / `poweroff` / `shutdown` | `reboot` / `poweroff` | Flusht alle VFS-/Storage-Caches und startet neu bzw. schaltet per ACPI S5 ab. |

## 4. Hardware, Storage & Installer (`hwutils.elf` & `install.elf`)

| Befehl | Optionen & Syntax | Beschreibung |
| :--- | :--- | :--- |
| `pci` / `lspci` | `pci [-v\|--dump BDF]` | Listet PCI/PCIe-Geräte (inkl. ECAM-Konfigurationsraum). |
| `usb` / `lsusb` | `usb [--ports\|--rescan]` | Zeigt USB-Controller (`xHCI`/`EHCI`/`OHCI`) und verbundene Geräte; `--rescan` bindet neu. |
| `lsblk` / `disks` | `lsblk` | Zeigt alle Blockgeräte (`AHCI`/`NVMe`/`USB-BOT`), Größe, Sektorgröße und `WPROT`-Status. |
| `gpt` | `gpt [-p\|-v] <disk>` / `gpt <disk> [-n\|-d\|-c\|-t ...] [--dry-run] --yes-confirm-disk=<disk>` | Prüft und bearbeitet GPT-Partitionstabellen (`sgdisk`-analog) unter 5-stufigem `WPROT`. |
| `blk` | `blk read\|unlock-test\|test-write <dev> ...` | Sektor-Inspektion und geschützter `FERRUM-TEST`-Schreibtest. |
| `battery` / `smc` | `battery` / `smc` | Liest Apple-SMC-Sensoren (Akku, Lüfter, Temperaturen). |
| `install` *(nur USB)* | `install <disk> --yes-confirm-disk=<disk> [--no-reboot]` | USB-exklusiver SSD-Installer (`CAP_STORAGE_INSTALL`; wird niemals auf die Ziel-SSD kopiert). |

## 5. Prozesse, CPU, Eingabe & HUD (`procutils`, `cpuutils`, `kbdutils`, `hudutils` & Ring-0-Builtins)

- **`procutils.elf`:** `ps`, `capls`, `ipctrace`, `ipcbench [--json|--yaml]`, `sched`/`tasks`,
  `faulttest`, `drvkill <usb|storage|vfs|audio>` (Live-Self-Healing-Test).
- **`cpuutils.elf`:** `cpuid`, `msr`, `ptwalk <vaddr>`, `elfinfo <pfad>` (Ed25519- & `W^X`-Prüfung).
- **`kbdutils.elf`:** `kbd [layout de|us|auto-de]` (Tastaturlayout umschalten).
- **`hudutils.elf`:** `fps [60|120|240|uncapped]`, `gpu`, `light [HH:MM|auto]`, `hud`, `fonts`
  (`FGF v1.0`-Status).
- **Ring-0-Builtins & Shell-Operatoren:** `run <applet>`, `watch <ms> <cmd>`, `trap`, Pipelines (`|`),
  Ausgabeumleitung (`> <datei>`, `>> <datei>`), `$?` (letzter Exit-Code).
