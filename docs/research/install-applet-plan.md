# Plan: USB-exklusives `install`-Applet (ESP-Backup + `/EFI/FerrumOS/`, `1-GiB`-exFAT-Root `/` & Apple-EFI-NVRAM)

**Tracking:** Backlog-Ticket `[UX-14]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#62](https://github.com/stefc/ferrum/issues/62)

![UX-14 – USB-only install-Applet, ESP-Backup, 1-GiB-exFAT-Root & Apple-EFI-NVRAM-Bless](../../assets/install-applet-sequence.png)

## 1. Zielsetzung & Anforderungen

Das neue **`install`**-Applet ermöglicht die eigenständige Installation von ϜerrumΩΣ direkt vom
bootfähigen `FERRUMOS`-USB-Stick auf ein anderes internes oder externes Ziel-Laufwerk (z. B. SATA-SSD auf
`A1181`/`A1278`/`A1425` oder PCIe-NVMe auf `A1502`/`A1708`), ohne dass bestehende EFI-Systempartitionen
zerstört werden:

1. **Pflichtparameter (`install <blockdev>`):** `install` verlangt zwingend genau ein Ziel-Blockdevice
   als Parameter (z. B. `install nvme0` oder `install sata0`). Fehlt der Parameter, zeigt das Ziel auf den
   aktiven Boot-USB-Stick oder wurde das System gar nicht von einem USB-Medium gebootet, bricht `install`
   sofort mit klarer Fehlermeldung ab.
2. **USB-Exklusivität (`install.elf` wird niemals kopiert):** Das `install`-Applet wird als eigenes,
   Ed25519-signiertes Ring-3-Binary (`/EFI/FERRUM/install.elf`) ausschließlich auf dem USB-Installationsstick
   ausgeliefert und beim Kopieren auf die Ziel-SSD explizit ausgeschlossen — eine installierte SSD-Instanz
   besitzt kein `install`-Applet.
3. **Koexistenzfähiges ESP-Layout (`/EFI/FerrumOS/` + `BOOTX64.EFI`-Backup):**
   - Existiert auf dem Ziel-Laufwerk bereits eine `EFI-System`-Partition
     (`GUID C12A7328-F81F-11D2-BA4B-00A0C93EC93B`),
     bleibt sie erhalten; ein vorhandenes `/EFI/BOOT/BOOTX64.EFI` wird vorab sicher umbenannt
     (`/EFI/BOOT/BOOTX64.EFI.bak`, ohne ein bereits vorhandenes `.bak` bei Re-Install zu überschreiben).
   - Existiert noch keine ESP auf dem Ziel-Laufwerk, legt `install` eine neue `64-MiB`-GPT-ESP (`FAT32`) an.
   - Der FerrumOS-Bootloader wird nach `/EFI/BOOT/BOOTX64.EFI` (und optional `/EFI/BOOT/BOOTIA32.EFI`)
     kopiert; sämtliche übrigen Systemdateien — Kernel (`kernel.a*`), Schriften (`boot.fgf`,
     `jetbrains-mono.fgf`), Ring-3-Utilities (`*.elf`) und Ring-3-Treiber (`DRV/*.elf`) — werden sauber
     gekapselt im Unterverzeichnis **`/EFI/FerrumOS/`** abgelegt.
4. **Neue `1-GiB`-exFAT-Root-Partition (`FerrumOS` → `/`):** Neben der ESP wird auf freiem GPT-Speicher eine
   **`1 GiB`** große `exFAT`-Partition (`Microsoft Basic Data`) mit dem Volume-Label **`FerrumOS`** angelegt
   und künftig als primärer **Root-Mount `/`** eingebunden. Alle Nutz- und Systemdateien vom USB-Stick
   (außer `install.elf`) werden auf die Ziel-SSD kopiert und vor dem Abschluss geflusht sowie verifiziert.
5. **Apple-EFI-NVRAM-Bootziel & automatischer Neustart:** Nach erfolgreichem Kopieren und Flush setzt
   `install` über den Kernel-NVRAM-Gateway die Apple-EFI-Boot-Variable (`GUID
   7C436110-AB2A-4BBB-A880-FE41995C9F82`, `efi-boot-device-data` mit der `16-Byte`-GPT-Partition-Unique-GUID
   der Ziel-ESP + `\EFI\BOOT\BOOTX64.EFI`, plus `BootNext`/`BootOrder`-Fallback für QEMU/OVMF) und löst
   anschließend einen sauberen Hardware-Reboot aus.

---

## 2. Code-IST-Abgleich & reale Architektur-Voraussetzungen

| Bereich | Aktueller Code-IST (`dev` / `v0.12.0`) | Benötigte Erweiterung für `[UX-14]` |
| :--- | :--- | :--- |
| **`WPROT`-Schutz (`storage-drv`)** | [`crates/storage-drv/src/wprot.rs`](../../crates/storage-drv/src/wprot.rs) blockiert `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot` und `EFI-System` ausnahmslos mit `ERRNO_WRITE_PROTECTED`. | **`Apple-APFS`/`HFS+`/`CoreStorage`/`Apple-Boot` bleiben strikt unveränderlich gesperrt!** Nur für das USB-exklusive `install.elf` gibt es eine explizite, per 2-Stufen-Bestätigung freigeschaltete `CAP_STORAGE_INSTALL`-Capability für (a) GPT-Header/Entries auf freiem Speicher, (b) gezielte Ziel-ESP-Writes und (c) das neue `1-GiB`-exFAT-Volume. |
| **Dateisystem-Schreibpfade** | `ferrum-hal-fs::fat32` ist bewusst **Read-Only** (`/boot/efi`); `ferrum-hal-fs::exfat` ist Read/Write, enthält aber noch keinen `mkfs.exfat`-Formatter. | Kompakter, isolierter **GPT-Partitionierer**, **FAT32-ESP-Writer/Formatter** (Rename `BOOTX64.EFI` → `.bak`, `mkdir /EFI/FerrumOS`, Datei-Write) sowie **`mkfs.exfat` (`1 GiB`, Label `FerrumOS`)** in einem eigenen Crate `ferrum-install-fs` — **nur** in `install.elf` eingelinkt (`0 B` in `ferrum-boot`, `ferrum-kernel` oder `vfs-server.elf`!). |
| **Bootloader- & VFS-Pfadsuche** | [`crates/boot/src/fs_boot.rs`](../../crates/boot/src/fs_boot.rs) und `crates/boot/src/main.rs` suchen aktuell `\EFI\BOOT\kernel.a*` und `\EFI\FERRUM\DRV\*.elf`; `vfs-server.elf` mountet `/boot/efi` & `/mnt/data`. | **Pfad-Auflösung erweitern:** `ferrum-boot` sucht Kernel, Fonts (`boot.fgf`) und `DRV/*.elf` zuerst unter **`\EFI\FerrumOS\`** (bzw. `\EFI\FerrumOS\DRV\`) und fällt abwärtskompatibel auf `\EFI\BOOT\` / `\EFI\FERRUM\DRV\` (USB-Stick) zurück. `vfs-server.elf` erkennt die `exFAT`-Partition mit Label **`FerrumOS`** automatisch als **Root-Mount `/`** (mit `/boot/efi` als eingehängter ESP und Fallback auf `/mnt/data` beim USB-Boot). |
| **Apple-EFI-NVRAM** | [`crates/hal-nvram/`](../../crates/hal-nvram) schreibt bislang nur 5-Byte-Variablen unter `FERRUM_CONFIG_GUID` (`a4197816-...`) über `KERNEL_EFI_PML4` + `EfiRuntimeCallGuard`. | Ergänzung um `APPLE_BOOT_VARIABLE_GUID` (`7C436110-AB2A-4BBB-A880-FE41995C9F82`) mit sauberem `EFI_DEVICE_PATH_PROTOCOL`-Encoder (HardDrive Media Node Typ `0x04`/`0x01`, Partition Number, Start-/Size-LBA, `16-B`-GPT-Unique-GUID, Signature Type `0x02` + FilePath Node `\EFI\BOOT\BOOTX64.EFI` + End Node `0x7F/0xFF`) für `efi-boot-device-data` sowie `EFI_GLOBAL_VARIABLE` (`8BE4DF61-...`) `BootXXXX`/`BootNext` als QEMU-/Standard-UEFI-Fallback. |
| **Ring-3-Utilities & ISA** | Alle 8 Utilities + 4 Treiber bauen gegen `targets/x86_64-unknown-none-user-sse2.json` (`0` AVX/SSE4.1/`lzcnt`/`tzcnt`), signiert mit `PT_NOTE SIG1`/`APP1`. | `install.elf` als eigenständiges, signiertes Ring-3-Binary in `crates/install-util/`, `0` AVX/SSE4.1/`lzcnt`, nur ins USB-Image (`make-usb-img.sh` / `update-usb-efi.sh`) aufgenommen. |

---

## 3. Sicherheitsmodell & Ablauf von `install <blockdev>`

> [!CAUTION]
> **Unverrückbare MacBook-Speicher-Sicherheitsregel:**
> 1. `install` darf **niemals** bestehende `Apple-APFS`-, `Apple-HFS+`-, `Apple-CoreStorage`- oder
>    `Apple-Boot`-Partitionen löschen, verkleinern oder überschreiben. Ist auf dem Ziel-Laufwerk kein
>    zusammenhängender freier Bereich `>= 1 GiB` (bzw. `>= 1.088 MiB` ohne bestehende ESP) vorhanden, bricht
>    `install` schadlos ab und nennt die benötigte freie Größe.
> 2. Vor dem ersten schreibenden Sektorzugriff zeigt `install` das vollständige Ziel-Inventar (Disk-Name,
>    Modell, Gesamtgröße, bestehende Partitionen, geplante ESP-Aktion & neue `1-GiB`-`FerrumOS`-LBA-Grenzen)
>    und verlangt eine explizite interaktive Bestätigung (Eingabe des exakten Ziel-Device-Namens, z. B.
>    `nvme0`, sofern nicht explizit in QEMU-Automatisierung mit `--yes-confirm-disk=<name>` übergeben).
> 3. **Atomare Reihenfolge:** Erst nach erfolgreichem Schreiben, Verifizieren und `FLUSH` aller Dateien auf
>    ESP und `FerrumOS`-exFAT wird die Apple-EFI-NVRAM-Variable umgeschaltet — bricht ein Schritt vorher ab,
>    bleibt das bisherige Boot-System unverändert startfähig.

### Schritt-für-Schritt-Ablauf

1. **Vorprüfung (`install <blockdev>`):**
   - Exakt `1` Pflichtargument `<blockdev>` prüfen (ohne Argument → Nutzungsausgabe & Exit-Code `2`).
   - Prüfen, dass das laufende System von einem **USB-Boot-Medium** gestartet wurde und `<blockdev>` **nicht**
     das Boot-USB-Device ist.
   - Ziel-Disk über `storage-drv` inspizieren (Sektorgröße `512 B` oder `4Kn`, Gesamt-LBA, GPT-Header,
     bestehende Partitionen, freie LBA-Lücken).
2. **GPT-Planung & Bestätigung:**
   - Fall A (*ESP vorhanden*): Bestehende ESP-Partition merken (`part_num`, `start_lba`, `size_lba`, `16-Byte`
     `unique_guid`). Freien LBA-Bereich `>= 1 GiB` (`2.097.152` 512-B-Sektoren, `1-MiB`-aligned) für die neue
     exFAT-Partition ermitteln.
   - Fall B (*leere/unformatierte Ziel-Disk ohne ESP*): Neue GPT-Tabelle (Primary + Backup Header, CRC-32),
     Partition 1 = `64 MiB` `EFI-System` (frische zufällige/deterministische `unique_guid`), Partition 2 =
     `1 GiB` `Microsoft Basic Data` (`FerrumOS`).
   - Interaktive Sicherheitsbestätigung mit Anzeige aller betroffenen LBA-Bereiche.
3. **ESP aktualisieren (`/EFI/BOOT/` + `/EFI/FerrumOS/`):**
   - Bei bestehender ESP: falls `/EFI/BOOT/BOOTX64.EFI` existiert und noch kein FerrumOS-Binary ist, sicher
     auf `/EFI/BOOT/BOOTX64.EFI.bak` umbenennen (existiert `.bak` bereits, unverändert belassen!).
   - `/EFI/BOOT/BOOTX64.EFI` (und falls vorhanden `BOOTIA32.EFI`) schreiben.
   - Unterverzeichnis `/EFI/FerrumOS/` (samt `/EFI/FerrumOS/DRV/` und `/EFI/FerrumOS/FONTS/`) anlegen und
     alle Kernel (`kernel.a*`), Schriften (`boot.fgf`, `jetbrains-mono.fgf`), Ring-3-Utilities (`*.elf`
     **strikt ohne `install.elf`!**) sowie alle 4 Ring-3-Treiber (`DRV/*.elf`) vom Boot-USB kopieren.
4. **`1-GiB`-exFAT-Root-Partition (`FerrumOS`) formatieren & befüllen:**
   - Neue Partition (`1 GiB`, Typ `Microsoft Basic Data`, GPT-Name `"FerrumOS"`) in Primary & Backup GPT
     eintragen (CRC-32 aktualisieren) und mit gültigem `exFAT` (Volume-Label **`FerrumOS`**, Allocation
     Bitmap, Upcase-Tabelle, Root-Directory) formatieren.
   - Sämtliche übrigen Dateien/Verzeichnisse vom USB-Stick (z. B. Nutzdaten von `/mnt/data`, Konfigurationen,
     Fonts — **strikt ohne `install.elf`**) kopieren und jede geschriebene Datei per Größen-/CRC-Check
     gegenprüfen.
   - Vollständiges `FLUSH` auf beiden Partitionen (`storage-drv` → `AHCI`/`NVMe` `FLUSH CACHE`).
5. **Apple-EFI-NVRAM setzen & Neustart:**
   - Über `NVRAM`-Gateway `efi-boot-device-data` (`GUID 7C436110-AB2A-4BBB-A880-FE41995C9F82`, Attr `0x7`) auf
     den binären HardDrive-Media-Device-Path der Ziel-ESP-`unique_guid` + `\EFI\BOOT\BOOTX64.EFI` setzen
     (sowie QEMU/UEFI-Standard `BootNext`/`BootOrder` als Fallback; auf `A1181` 32-Bit-EFI ohne
     Runtime-`SetVariable`-Thunk klarer Hinweis auf `Alt`-Boot).
   - Abschließendes `sync`/`FLUSH` und kontrollierter Hardware-Reboot (`arch::power::reboot`).

---

## 4. Umsetzungsphasen & Verifikation

| Phase | Umfang | Kern-Tests |
| :--- | :--- | :--- |
| **Phase 1** | `ferrum-boot` & `vfs-server`: Pfad-Lookup `\EFI\FerrumOS\` (Fallback `\EFI\BOOT` / `\EFI\FERRUM`) sowie Root-Mount `/` für exFAT-Label `FerrumOS` | Host-Unit-Tests Pfad-Resolution; QEMU-Boot von `\EFI\FerrumOS\`-ESP + `/` exFAT |
| **Phase 2** | `crates/install-fs` (`#![no_std]`): GPT-Modifier (Primary+Backup CRC-32, `Apple-APFS`/`HFS+`-Sperre), minimaler FAT32-ESP-Writer (Rename `.bak` + Mkdir + Write) & `mkfs.exfat` (`1 GiB`, Label `FerrumOS`) | Host-Unit-Tests auf In-Memory-Disk-Images + `fsck.fat -n` / `fsck.exfat` Gegenprüfung |
| **Phase 3** | `crates/hal-nvram` + Kernel-Gateway: Apple `efi-boot-device-data` (`EFI_DEVICE_PATH_PROTOCOL` HardDrive + FilePath) & UEFI `BootNext` | Host-Byte-Layout-Tests gegen echte Apple-EFI-DevicePaths (`A1278`–`A1502`) |
| **Phase 4** | `crates/install-util` (`install.elf`, USB-only, `0` AVX/SSE4.1/`lzcnt`), Ausschlussfilter (`install.elf` nie kopiert), `CAP_STORAGE_INSTALL` & End-to-End-QEMU-Test | QEMU mit 2 Laufwerken (USB-Install-Stick + (a) leere SSD, (b) vorformatierte Dual-Boot-SSD mit fremdem `BOOTX64.EFI` & simulierter `Apple-APFS`-Partition): Installation → automatischer Reboot von Ziel-SSD → `ls /`, `which install` (nicht vorhanden!), `BOOTX64.EFI.bak` intakt, `Apple-APFS` bytegenau unverändert |

---

## 5. Querverweise & Abgrenzung

- **Kein Ersatz für `WPROT`:** Die macOS-Schutzschranke in
  [`crates/storage-drv/src/wprot.rs`](../../crates/storage-drv/src/wprot.rs) bleibt für alle normalen Prozesse
  und für alle Apple-Partitionstypen (`APFS`/`HFS+`/`CoreStorage`/`Apple-Boot`) unverändert aktiv.
- **Abhängigkeit zu M13 (`FGF`-Fonts):** `boot.fgf` und `jetbrains-mono.fgf` werden beim Kopieren nach
  `/EFI/FerrumOS/` automatisch mitgenommen, sobald sie im USB-Image vorhanden sind.
- **Querverweise:** `A1181` 32-Bit-NVRAM-Schreibpfad (`docs/backlog-plan.md`), `[TD-26]` (`#49`,
  `KERNEL_EFI_PML4`-Runtime-`SetVariable`-Härte auf `A1278`–`A1502`), `[TD-36]` (Hardware-Nachtest
  Ring-3-Treiber).
