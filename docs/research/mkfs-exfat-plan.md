# Plan: `fsutils`-Applet `mkfs.exfat` — GPT-Volume mit `exFAT`, Volume-Label & minimaler POSIX-Standardstruktur formatieren

**Tracking:** Backlog-Ticket `[UX-15]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#64](https://github.com/stefc/ferrum/issues/64)

## 1. Zielsetzung & Ehrlicher Code-IST-Abgleich

Unter ϜerrumΩΣ lassen sich `exFAT`-Partitionen bislang nur am Linux-Host (`mkfs.exfat`) erzeugen; im laufenden
System fehlen sowohl ein Formatier-Befehl als auch ein verbindlich dokumentierter, minimaler
POSIX-Verzeichnisbaum für `root`-Single-User-Volumes. Dieses Ticket definiert:

1. Ein neues Ring-3-Dateisystem-Applet **`mkfs.exfat`** in `fsutils.elf`, das eine gezielt gewählte
   **GPT-Partition** (`<partition>`, z. B. `usb0p2` oder `sata0p3`) mit einem standardkonformen
   **`exFAT`**-Dateisystem und einem benutzerdefinierten **Volume-Label** formatiert.
2. Das automatische Anlegen der **realen, persistenten Standard-Verzeichnisstruktur** direkt nach der
   Formatierung: **`boot/efi`**, **`bin/`**, **`etc/`**, **`root/`**, **`var/log/`** und **`mnt/`** — **strikt
   ohne** Pseudo-Verzeichnisse (`/dev`, `/tmp`, `/run`, `/sys`), da diese ausschließlich virtuell im RAM/VFS
   existieren und nicht als reale Ordner auf das Blockgerät gehören.
3. Eine **ausführliche Referenz-Dokumentation** (`docs/arch/filesystem-hierarchy.md`, verlinkt aus `README.md`
   und dem Benutzerhandbuch `[UX-11]`), die Zweck, Rechte, typische Inhalte und Abgrenzung für jeden einzelnen
   Ordner genau erläutert.

### Code-IST-Stand
- **`crates/fsutils/` (`fsutils.elf`):** Exportiert per
  [`crates/fsutils/applets.txt`](../../crates/fsutils/applets.txt) aktuell `15` Applets (`pwd`, `cd`, `ls`,
  `cat`, `stat`, `df`, `mount`, `umount`, `cp`, `mv`, `mkdir`, `touch`, `write`, `rm`, `rmdir`) über
  `VfsGateway` (`RO`/`RW`), `VfsChdir` und `VfsAdmin` (`CAP_BIT_VFS_ADMIN = 0x0100`). Ein `mkfs.exfat`-Applet
  existiert noch nicht.
- **`crates/hal-fs/src/exfat/`:** Besitzt einen vollständigen `#![no_std]`-`exFAT`-Read/Write-Treiber
  (`boot.rs` inkl. `ExFatBootSector::compute_boot_checksum`, `bitmap.rs`, `entries.rs`, `upcase.rs`,
  `mod.rs`), enthält jedoch noch keinen Cleanroom-Formatter (`format.rs`).
- **`crates/storage-drv/src/wprot.rs`:** Erzwingt die unveränderliche doppelte `WPROT`-Schranke —
  `is_immutable_protected_guid` blockiert `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot` und
  `EFI-System` ausnahmslos mit `ERRNO_WRITE_PROTECTED (-11)`.
- **Synergie mit `[UX-14]` ([#62](https://github.com/stefc/ferrum/issues/62)) & `[UX-12]`
  ([#58](https://github.com/stefc/ferrum/issues/58)):** Der Cleanroom-exFAT-Formatter in
  `crates/hal-fs/src/exfat/format.rs` dient zugleich als gemeinsame Basis für die `1-GiB`-Root-Partition des
  `install`-Applets (`[UX-14]`) und stellt mit `/var/log/` den kanonischen Ablageort für persistente
  Kernel-Boot-Logs (`[UX-12]`) bereit.

---

## 2. Ablauf & Sicherheitsarchitektur

```mermaid
flowchart TD
    CLI["fsutils.elf (Ring 3): mkfs.exfat -L &lt;label&gt; &lt;partition&gt;"] --> ARG["1. Argument- &amp; Label-Check<br/>UTF-16LE &lt;= 11 Zeichen, keine Steuer-/Pfadzeichen"]
    ARG --> VFSCHK["2. vfs-server: Partition derzeit gemountet?<br/>(Falls ja: Abbruch → erst 'umount' verlangen)"]
    VFSCHK --> WPROT{"3. storage-drv (wprot.rs):<br/>GPT-Typ geschützt?"}
    WPROT -- "Apple-APFS / HFS+ / CoreStorage /<br/>Apple-Boot / EFI-System / Whole-Disk" --> DENY["ABBRUCH: ERRNO_WRITE_PROTECTED (-11)<br/>0 Sektoren geschrieben!"]
    WPROT -- "Microsoft Basic Data / FerrumTest" --> CONF["4. Inventar anzeigen (Disk, Part, LBA, Größe, altes Label)<br/>&amp; exakten Partitionsnamen bestätigen lassen"]
    CONF --> FMT["5. Cleanroom exFAT-Formatter (exfat/format.rs)<br/>Main+Backup Boot (0..23) · BootChecksum · FAT · Bitmap 0x81 · UpCase 0x82 · Label 0x83"]
    FMT --> FLUSH["6. flush_disk() (SCSI SYNC CACHE / NVMe FLUSH)"]
    FLUSH --> VERIFY["7. Immediate Self-Mount via ExFatFs::mount()<br/>&amp; Standard-Struktur anlegen (sofern nicht --no-skeleton)"]
    VERIFY --> DIRS["create_dir(): /boot, /boot/efi, /bin, /etc, /root, /var, /var/log, /mnt<br/>(KEINE Pseudo-Ordner /dev, /tmp, /run, /sys!)"]
    DIRS --> DONE["8. Finaler sync() + flush_disk() → OK + Volume-Zusammenfassung"]
```

---

## 3. CLI-Spezifikation & Sicherheitsregeln (`mkfs.exfat`)

### 3.1 Aufruf & Optionen (Cleanroom-Entwurf)
```text
mkfs.exfat -L <label> <partition> [--cluster-size <KiB>] [--no-skeleton] [--yes-confirm-part=<part>]
mkfs.exfat --help
```

- **`-L <label>` / `--label <label>` (Pflicht oder Default `""`):** Volume-Label für den exFAT-Root-Eintrag
  `0x83` (`VolumeLabel`). Strenge Validierung gemäß exFAT-Spezifikation §7.3:
  - Maximal **`11` UTF-16-Code-Units** (`CharacterCount <= 11`), keine Kontrollzeichen (`< 0x20`) und keines
    der verbotenen Zeichen `" * / : < > ? \ |`.
  - Bei ungültigem Label sofortiger Abbruch vor jedem Disk-Zugriff (Exit-Code `2`).
- **`<partition>` (Pflicht):** Exakter GPT-Partitionsbezeichner aus `storage-drv` (z. B. `usb0p2`, `sata0p3`,
  `nvme0n1p4`). **Ganze Blockdevices (`usb0`, `sata0`, `nvme0n1`) werden strikt abgelehnt**, damit niemals
  eine GPT-Tabelle versehentlich überschrieben wird.
- **`--cluster-size <KiB>` (optional):** Explizite Clustergröße (`4`, `8`, `16`, `32`, `64`, `128` KiB;
  Zweierpotenz `>= logical_block_size`). Ohne Angabe wählt der Formatter automatisch gemäß Volume-Größe
  (`<= 256 MiB` → `4 KiB`, `<= 32 GiB` → `32 KiB`, `> 32 GiB` → `128 KiB`).
- **`--no-skeleton` (optional):** Formatiert das Volume leer (ohne die 6 Standard-Ordner), z. B. für reine
  Austausch-Sticks. Standardmäßig (ohne Flag) wird die vollständige FerrumOS-Standardstruktur angelegt.
- **Interaktive Bestätigung (Pflicht auf echter Hardware):** Vor dem ersten Schreibzugriff gibt `mkfs.exfat`
  Disk-Modell, Partition, Sektorgröße (`512 B`/`4Kn`), Start-/End-LBA, MiB-Größe, GPT-Typ und ggf. das
  bisherige Dateisystem/Label aus und verlangt die exakte Eingabe des Partitionsnamens (für automatisierte
  QEMU-Tests explizit über `--yes-confirm-part=<partition>` überbrückbar).

### 3.2 Unverrückbare Speicher-Sicherheitsgrenzen
> [!CAUTION]
> 1. **`WPROT` bleibt unumgehbar:** `crates/storage-drv/src/wprot.rs::is_immutable_protected_guid()` blockiert
>    `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot` und `EFI-System` ausnahmslos — selbst mit
>    `CAP_BIT_VFS_ADMIN`. Eine interne macOS-Partition oder Boot-ESP kann über `mkfs.exfat` **niemals**
>    formatiert werden.
> 2. **Unmount-Pflicht:** Ist `<partition>` aktuell in `vfs-server` eingehängt (z. B. `/mnt/data`), lehnt
>    `mkfs.exfat` mit `ERR_BUSY` ab und weist auf `umount` hin, damit keine offenen Sektor-Caches
>    korrumpieren.
> 3. **Ring-0-Freiheit:** `0 B` Formatier-Code in `ferrum-boot` und `ferrum-kernel`
>    (`check-driver-isolation.py --strict` bleibt unverändert grün); die Formatierlogik liegt in
>    `crates/hal-fs/src/exfat/format.rs` und läuft isoliert im Ring-3-`vfs-server` (angestoßen über
>    `OP_VFS_MKFS_EXFAT` aus `fsutils.elf` mit `CAP_BIT_VFS_ADMIN`).

---

## 4. Cleanroom-`exFAT`-Formatter (`crates/hal-fs/src/exfat/format.rs`)

Der neue `#![no_std]`-Formatter (kompatibel mit `512 B` und `4096 B` `4Kn`) erzeugt ein vollständig zu
Microsoft exFAT Rev. 1.00 sowie Linux `fsck.exfat` kompatibles Dateisystem:

1. **Layout-Berechnung (`ExFatFormatPlan::compute(total_sectors, sector_size, cluster_bytes)`):**
   - Mindestgröße prüfen (genug Sektoren für Main/Backup Boot Region `24` Sektoren + FAT + mind. `16`
     Cluster).
   - `fat_offset = 24` (bzw. auf `4 KiB` / Cluster-Grenze ausgerichtet).
   - `cluster_heap_offset = align_up(fat_offset + fat_length, sectors_per_cluster)`.
   - `cluster_count = (total_sectors - cluster_heap_offset) / sectors_per_cluster` (max. `0xFFFF_FFF5`).
2. **Main & Backup Boot Region (Sektoren `0..11` und identisch `12..23`):**
   - Sektor `0`: JumpBoot `[0xEB, 0x76, 0x90]`, OEM-Name `"EXFAT   "`, `PartitionOffset` (echte
     GPT-`start_lba`), `VolumeLength`, `FatOffset`, `FatLength`, `ClusterHeapOffset`, `ClusterCount`,
     `FirstClusterOfRootDirectory`, `VolumeSerialNumber` (aus `RDTSC ^ RTC`), `FileSystemRevision = 0x0100`,
     `VolumeFlags = 0x0000`, `BytesPerSectorShift` (`9` oder `12`), `SectorsPerClusterShift`,
     `NumberOfFats = 1`, `DriveSelect = 0x80`, `PercentInUse = 0xFF`, Boot-Signatur `0x55 0xAA`.
   - Sektoren `1..8`: Extended Boot Sectors (Nullen + `0x00 0x00 0x55 0xAA` am Ende jedes Sektors).
   - Sektor `9` (OEM Parameters) & `10` (Reserved): genullt.
   - Sektor `11`: 32-Bit-`BootChecksum` (via `ExFatBootSector::compute_boot_checksum`) über den gesamten
     Sektor wiederholt.
   - Sektoren `12..23`: Exakte Kopie von `0..11` (Backup Boot Region).
3. **FAT-Region & Cluster Heap:**
   - **FAT:** `FAT[0] = 0xFFFF_FFF8`, `FAT[1] = 0xFFFF_FFFF`; Cluster-Chains mit `0xFFFF_FFFF` (EOF) für
     Allocation Bitmap, Up-Case Table und Root Directory.
   - **Allocation Bitmap (ab Cluster `2`):** Größe `ceil(cluster_count / 8)` Bytes; belegt genau die Bits der
     Bitmap-, Up-Case- und Root-Cluster (LSB-first gemäß exFAT-Spec).
   - **Up-Case Table:** Komprimierte/standardkonforme exFAT-Up-Case-Tabelle inkl. exakter
     32-Bit-`TableChecksum` (identisch zum Prüfalgorithmus in
     [`crates/hal-fs/src/exfat/upcase.rs`](../../crates/hal-fs/src/exfat/upcase.rs)).
   - **Root-Directory-Cluster:**
     - Eintrag `0` (`0x83`): `VolumeLabel` (UTF-16LE, `CharacterCount`, unbenutzte Zeichen `0x0000`) —
       entfällt nur bei leerem Label.
     - Eintrag `1` (`0x81`): `AllocationBitmap` (`FirstCluster = 2`, `DataLength`).
     - Eintrag `2` (`0x82`): `UpCaseTable` (`TableChecksum`, `FirstCluster`, `DataLength`).
4. **Immediate Self-Mount & Standard-Verzeichnisbaum:**
   - Nach `io.flush()` mountet der Formatter das Volume sofort über `ExFatFs::mount(io, false)` und legt die
     Standard-Ordner über reguläre `create_dir()`-Aufrufe an (`/boot`, `/boot/efi`, `/bin`, `/etc`, `/root`,
     `/var`, `/var/log`, `/mnt`). Das dient gleichzeitig als harter Selbsttest des frisch geschriebenen
     Dateisystems!

---

## 5. Ausführliche Dokumentation der Standard-Verzeichnisstruktur (`docs/arch/filesystem-hierarchy.md`)

Als fester Bestandteil dieses Tickets wird eine eigenständige deutsche Referenzdokumentation
**`docs/arch/filesystem-hierarchy.md`** (verlinkt aus `README.md`, `docs/arch/architecture.md` und dem
Benutzerhandbuch `[UX-11]`) erstellt. Sie beschreibt präzise die Zuständigkeit **jedes einzelnen Ordners**
sowie die klare Trennung zwischen **realen, persistenten Verzeichnissen auf dem exFAT-Volume** und **rein
virtuellen Pseudo-Verzeichnissen im RAM**:

### 5.1 Reale, persistente Verzeichnisse (von `mkfs.exfat` auf dem Volume angelegt)

| Verzeichnis | Rolle & Zuständigkeit | Typische Inhalte | Zugriffsmodell & Grenzen |
| :--- | :--- | :--- | :--- |
| **`/boot/`** | Container-Verzeichnis für bootrelevante Mountpoints und spätere Boot-Konfigurationen, getrennt von Laufzeit-Nutzerdaten. | Enthält den Unterordner `/boot/efi/` als Einhängepunkt der EFI-Systempartition. | Elternordner auf dem Root-Volume; keine flüchtigen Logs oder Nutzerdateien hier ablegen. |
| **`/boot/efi/`** | **Einhängepunkt (Mountpoint) der `FAT32`-EFI-Systempartition (`ESP`).** Auf dem `exFAT`-Volume bleibt dieser Ordner leer — beim Systemstart mountet `vfs-server` die `FAT32`-ESP genau hierüber. | Im gemounteten Zustand: `EFI/BOOT/BOOTX64.EFI`, `BOOTIA32.EFI`, `EFI/FerrumOS/` (Kernel `kernel.a*`, Fonts `*.fgf`, Ring-3-Utilities & Treiber `DRV/*.elf`), `FERRUM.TXT`, Bootloader-Logs `*-boot.log`. | Im laufenden Kernel **strikt Read-Only (`ro`)** (`0 B` FAT32-Schreibcode im VFS-Normalbetrieb), damit die Bootfähigkeit der Maschine niemals durch Laufzeitfehler gefährdet wird. |
| **`/bin/`** | **Ausführbare System- & Shell-Programme (Single-Level ohne `/usr`- oder `/sbin`-Split).** Enthält die statisch gelinkten, Ed25519-signierten Ring-3-Utilities für den `root`-Benutzer. | Signierte Multi-Applet-ELFs (`coreutils.elf`, `fsutils.elf`, `hwutils.elf`, `cpuutils.elf`, `kbdutils.elf`, `hudutils.elf`, `procutils.elf`, `shellutils.elf`) sowie künftige nachinstallierte Werkzeuge. | Zur Laufzeit vom Benutzer nicht versehentlich zu überschreiben; jedes Binary durchläuft vor Ausführung zwingend den Ed25519-`PT_NOTE`-Verifier (`SIG1`/`APP1`) und `W^X`-Mapping. |
| **`/etc/`** | **Statische, maschinenspezifische Systemkonfiguration.** Alle menschenlesbaren Konfigurationsdateien, die über Reboots hinweg gelten und nach dem VFS-Mount von Kernel-Services oder Ring-3-Servern gelesen werden. | Hostname/Profil, Tastaturlayout-Präferenz, Zeitzonen-/Geo-Konfiguration (ergänzend zum 5-Byte-UEFI-NVRAM), Mount-Regeln (`fstab`), Service-/Supervisor-Startlisten, Shell-Initialisierung. | Dauerhaft auf Platte, selten geändert (`rw` für `root`); darf **keine** großen Laufzeit-Logs, Binaries oder temporären Caches enthalten. |
| **`/root/`** | **Persönliches Heimatverzeichnis (`~` / `$HOME`) des einzigen Benutzers `root`.** Trennt persönliche Arbeitsdateien sauber von System- und Konfigurationsordnern. | Interaktive Shell-History, eigene Testskripte, persönliche Diagnose-Exports (`xxd`, `bootchart --ascii`, `lspci`-Dumps), eigene Dokumente. | Vollständig `rw` für `root`; kein Systemdienst darf sich darauf verlassen, dass Dateien in `/root/` vorhanden sind (System bootet auch mit leerem `/root/`). |
| **`/var/`** | **Variable, sich im laufenden Betrieb ändernde persistente Daten.** Sammelt alles, was das System selbst während des Betriebs fortschreibt, getrennt von statischer Konfiguration (`/etc/`) und Programmen (`/bin/`). | Enthält den Standard-Unterordner `/var/log/` (künftig optional erweiterbar um `/var/cache/` oder `/var/lib/`, sobald benötigt). | Dauerhaft `rw`; darf wachsen, ohne `/etc/` oder `/boot/` zu vermüllen. |
| **`/var/log/`** | **Zentrale Ablage für persistente System-, Kernel- und Treiber-Protokolle.** Ermöglicht Offline-Diagnose auf echten MacBooks ohne serielle `COM1`-Konsole nach Neustart oder Ausbau des Mediums. | Automatische Kernel-Boot-Timing-Logs (`<MODELL>-<TS>-kernel.log`, vgl. `[UX-12]` `#58`), manuelle `dmesg --save`-Exports, Supervisor-Crash-/Respawn-Protokolle der Ring-3-Treiber (`usb-drv`, `storage-drv`, `vfs-server`, `audio-drv`). | Dauerhaft `rw`, append-/write-fähig durch berechtigte Dienste/Shell; klare Trennung von den Pre-`ExitBootServices()`-Logs auf `/boot/efi/`. |
| **`/mnt/`** | **Container für temporäre Einhängepunkte externer oder zusätzlicher Datenträger.** Hält das Root-Verzeichnis `/` sauber, wenn USB-Sticks oder Zweitpartitionen eingebunden werden. | Unter-Mountpoints wie `/mnt/data` (USB-Datenpartition `FERRUM-DATA`), `/mnt/usb0`, `/mnt/usb1` für manuelles `mount`/`umount` oder Auto-Mount von Wechselmedien. | Auf der Root-Partition leerer Basisordner; nur für temporäre Fremd-Mounts, niemals für dauerhafte Systemdateien. |

### 5.2 Bewusst NICHT auf dem Blockgerät angelegt: Virtuelle Pseudo-Verzeichnisse (RAM/VFS)

Die folgenden POSIX-/Unix-Standardverzeichnisse werden von `mkfs.exfat` **bewusst nicht** als reale
`exFAT`-Ordner erstellt, weil sie keine persistenten Dateien speichern, sondern erst zur Laufzeit vom
`vfs-server` bzw. Microkernel als **virtuelle In-Memory-Dateisysteme** eingeblendet werden (`0`
Flash-/SSD-Writes, nach jedem Reboot garantiert sauber leer):

| Virtueller Pfad | Warum nur virtuell (nicht real auf `exFAT`)? | Künftige Aufgabe im Microkernel |
| :--- | :--- | :--- |
| **`/dev/`** *(POSIX-Pflicht)* | Geräteknoten sind keine Datenblöcke, sondern IPC-Endpunkte zu Treibern (`storage-drv`, `usb-drv`, `tty`). | Virtuelle Nodes wie `/dev/null`, `/dev/zero`, `/dev/tty`, `/dev/console`, `/dev/nvram` und Blockgeräte (`/dev/usb0p2`). |
| **`/tmp/`** *(POSIX-Pflicht)* | Flüchtige Arbeitsdateien dürfen das Medium weder abnutzen noch Datenmüll über Reboots hinterlassen. | RAM-basiertes `tmpfs` im VFS (bei Neustart automatisch geleert). |
| **`/run/`** | Ephemere Laufzeitzustände (PIDs, aktive IPC-Sockets, Mount-Tabelle) wären nach einem Stromausfall veraltet. | Reines In-Memory-Verzeichnis für laufende Ring-3-Server und Supervisor-Status. |
| **`/sys/`** *(bzw. `/proc/`)* | Live-Telemetrie des Microkernels ändert sich im Millisekundentakt und wird erst bei `read()` generiert. | Read-Only-Einblick in Kernel-Zustände (`bootchart`, `mem`, `cpu`, `pci`, `vtd`, `drivers`) für `cat` und Stream-Pipes. |

---

## 6. Verifikations- & Abnahmekriterien

- **Host-Unit-Tests (`cargo test -p ferrum-hal-fs -p ferrum-storage-drv`):**
  - Cleanroom-`exFAT`-Formatter erzeugt valide Images für `512 B` und `4Kn` (`MemPartition`), deren Main- und
    Backup-`BootChecksum` exakt stimmen, die sich sofort per `ExFatFs::mount()` einhängen lassen und nach
    Anlage des Skeletons exakt `/boot/efi`, `/bin`, `/etc`, `/root`, `/var/log` und `/mnt` enthalten — und
    **keines** der Pseudo-Verzeichnisse `/dev`, `/tmp`, `/run`, `/sys`!
  - Volume-Label-Validierung: `0..=11` Zeichen inkl. Umlaute/UTF-16LE erlaubt; `>= 12` Zeichen, Steuerzeichen
    oder `/ : * ? " < > |` sauber abgelehnt.
  - `WPROT`-Negativtests: Formatierversuch auf `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot`,
    `EFI-System`, Whole-Disk (`usb0`) und aktiv gemountete Partition bricht deterministisch vor dem ersten
    Sektor-Write ab.
- **Externe Konformitätsprüfung (`fsck.exfat`):**
  - Ein in Host-Test oder QEMU formatiertes Test-Image besteht `fsck.exfat -n` auf Linux mit `0` Fehlern und
    zeigt das gesetzte Volume-Label sowie exakt die 6 Standard-Ordner (`boot/efi`, `bin`, `etc`, `root`,
    `var/log`, `mnt`).
- **Build-, ISA-, Stack- & Isolations-Gates (`make test && make clippy && make esp-release`):**
  - `fsutils.elf` bleibt strikt `0` AVX/SSE4.1/`lzcnt`/`tzcnt`/`rdtscp` (`A1181`-kompatibel).
  - `check-driver-isolation.py --strict` und `check-stack-sizes.py` bleiben grün (`0 B` Formatier-Code in
    `ferrum-boot` und `ferrum-kernel`).
- **QEMU/OVMF-Smoke (`make test-qemu-smoke`):**
  - Dual-Partition-USB-Lauf (`FAT32` + `exFAT`) testet `umount /mnt/data` →
    `mkfs.exfat -L FerrumOS usb0p2 --yes-confirm-part=usb0p2` → `mount usb0p2 /mnt/data` → `ls /mnt/data`
    (`boot`, `bin`, `etc`, `root`, `var`, `mnt`) + `ls /mnt/data/boot` (`efi`) + `ls /mnt/data/var` (`log`).
- **Dokumentation:**
  - `docs/arch/filesystem-hierarchy.md` vollständig angelegt, per
    `python3 scripts/wrap-markdown.py -w 110 --check` geprüft, ohne lokale Pfade und aus `README.md` verlinkt.
