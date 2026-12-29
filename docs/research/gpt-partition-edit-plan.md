# Plan: `gpt`-Tool um Anlegen & Löschen von GPT-Partitionen erweitern (`sgdisk`-analog, SSD-Installationsvorbereitung)

**Tracking:** Backlog-Ticket `[UX-16]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#65](https://github.com/stefc/ferrum/issues/65)

---

## 1. Ziel & Kontext

Um ϜerrumΩΣ perspektivisch eigenständig auf einer internen MacBook-SSD (`AHCI` auf `A1181`–`A1425`,
`NVMe`/`AHCI` auf `A1502`) oder einer dedizierten Ziel-SSD zu installieren, fehlt neben dem `exFAT`-Formatter
(`[UX-15]` / [#64](https://github.com/stefc/ferrum/issues/64)) und dem Installer (`[UX-14]` /
[#62](https://github.com/stefc/ferrum/issues/62)) bislang ein interaktives Partitionierungswerkzeug direkt in
der FerrumOS-Shell.

Dieses Ticket erweitert das bereits vorhandene Ring-3-Applet **`gpt`** (`hwutils.elf`) im Cleanroom-Entwurf
(angelehnt an die öffentlich dokumentierte CLI-Syntax des Linux-Werkzeugs `sgdisk`) um das **Anlegen, Löschen,
Umbenennen, Typisieren und Verifizieren von GPT-Partitionen** — unter strenger Wahrung aller
MacBook-`WPROT`-Sicherheitsinvarianten, sodass bestehende macOS- (`Apple-APFS`, `Apple-HFS+`,
`Apple-CoreStorage`, `Apple-Boot`) und `EFI-System`-Partitionen niemals versehentlich zerstört oder
modifiziert werden können.

```mermaid
flowchart LR
    A["1. gpt -p / -n nvme0\n([UX-16] #65)\nFreie LBA-Lücke anlegen"] --> B["2. mkfs.exfat -L FerrumOS nvme0p3\n([UX-15] #64)\nexFAT + POSIX-Grundstruktur"]
    B --> C["3. install nvme0\n([UX-14] #62)\nEFI-Dateien + NVRAM-Bootziel"]
```

---

## 2. Code-IST-Analyse

| Komponente | Aktueller Stand (`dev` / M12) | Lücke für `[UX-16]` |
|---|---|---|
| [`crates/hwutils/applets.txt`](../../crates/hwutils/applets.txt) | `gpt=applet_gpt:0x00040001:4` (`CAP_BIT_TTY_OUT \| CAP_BIT_HW_RO`, rein lesend) | Schreib-Operationen benötigen `CAP_BIT_HW_CTRL` (`0x000C0001` wie `blk`) bzw. klare Trennung zwischen RO-Anzeige und geschütztem Schreib-RPC |
| [`crates/hwutils/src/main.rs`](../../crates/hwutils/src/main.rs) | `applet_gpt` akzeptiert ausschließlich `gpt <disk>` und ruft `OP_HW_GPT` (reiner Text-Stream) auf | Kein Flag-Parser (`-p`, `-v`, `-n`, `-d`, `-c`, `-t`, `--dry-run`, `--yes-confirm-disk`) und keine interaktive Bestätigung |
| [`crates/hal-storage/src/gpt.rs`](../../crates/hal-storage/src/gpt.rs) | `#![no_std]`-Protective-MBR- & UEFI-GPT-**Parser** (`MAX_GPT_PARTITIONS = 16`, `512 B` & `4Kn`, IEEE-CRC32, Backup-Header-Fallback, GUID-Konstanten) | Kein GPT-**Writer**, kein Free-Extent-Rechner, keine UUIDv4-Erzeugung für `unique_guid`, keine Primary+Backup-Neuberechnung |
| [`crates/storage-drv/src/wprot.rs`](../../crates/storage-drv/src/wprot.rs) | `is_immutable_protected_guid()` sperrt `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot`, `EFI-System` (`ERRNO_WRITE_PROTECTED = -11`) | Prüft bisher nur sektorweise `OP_BLK_PART_WRITE` auf bestehenden Partitionen — noch keine Policy-Regeln für GPT-Metadaten-Mutationen (Delete/Rename/Retype/Add) |
| [`crates/storage-drv/src/main.rs`](../../crates/storage-drv/src/main.rs) | Verwalten von `RegisteredDisk` (`AHCI`, `NVMe`, `USB-BOT`) mit `GptDiskLayout` und `OP_BLK_FORMAT_GPT` | Keine Opcodes für GPT-Verify, GPT-Plan/Dry-Run, GPT-Commit oder Live-Re-Probe (`GptDiskLayout` + `vfs-server`-Sync nach Tabellenänderung) |
| [`crates/common/src/uabi.rs`](../../crates/common/src/uabi.rs) & [`crates/common/src/drv_ipc.rs`](../../crates/common/src/drv_ipc.rs) | `CAP_BIT_HW_RO` (`1<<18`), `CAP_BIT_HW_CTRL` (`1<<19`), `OP_HW_GPT`, `OP_BLK_FORMAT_GPT` | Neue strukturierte IPC-Opcodes (`OP_HW_GPT_EDIT` / `OP_BLK_GPT_COMMIT`, `OP_BLK_GPT_VERIFY`) fehlen |

---

## 3. Cleanroom-CLI-Design (`sgdisk`-analog)

Das Design orientiert sich sauber an der öffentlich dokumentierten `sgdisk`-Optionssemantik (Cleanroom-Entwurf
ohne Inspektion lokaler Binaries oder GPL-Quelltexte) und behält `gpt <disk>` als 100 % abwärtskompatiblen
Read-Only-Standard bei:

| Aufruf | Bedeutung | Schreibzugriff? |
|---|---|---|
| `gpt <disk>` / `gpt -p <disk>` | Zeigt GPT-Header-Infos (Sektorgröße, Disk-GUID, nutzbarer LBA-Bereich), alle Partitionen samt Typ/GUID/Name **und** alle ungenutzten freien LBA-Lücken (`>= 1 MiB`) mit Sektor- und MiB/GiB-Angaben an | Nein (`CAP_BIT_HW_RO`) |
| `gpt -v <disk>` | Prüft Protective-MBR, Primary- & Backup-GPT-Header (`EFI PART`), Header-CRC32, Partition-Entry-Array-CRC32, Übereinstimmung Primary↔Backup, fehlende Überlappungen sowie `1-MiB`-Alignment | Nein (`CAP_BIT_HW_RO`) |
| `gpt -n <partnum>:<start>:<end> [-t <code\|guid>] [-c <name>] [--dry-run] <disk>` | Legt eine neue GPT-Partition in einer freien LBA-Lücke an (Default-Typ `0700` = Microsoft Basic Data für `exFAT`) | Ja (`CAP_BIT_HW_CTRL` + Bestätigung) |
| `gpt -d <partnum> [--dry-run] <disk>` | Löscht eine **nicht geschützte**, **ungemountete** GPT-Partition aus der Tabelle (Slot wird genullt; Dateninhalt wird nicht überschrieben) | Ja (`CAP_BIT_HW_CTRL` + Bestätigung) |
| `gpt -c <partnum>:<name> [--dry-run] <disk>` | Ändert den UTF-16LE-Partitionsnamen (`<= 35` Zeichen + NUL-Terminierung, 72 B) einer nicht geschützten Partition | Ja (`CAP_BIT_HW_CTRL` + Bestätigung) |
| `gpt -t <partnum>:<code\|guid> [--dry-run] <disk>` | Ändert die Typ-GUID einer nicht geschützten Partition (z. B. `0700` ↔ `8300` ↔ `ferrum`) | Ja (`CAP_BIT_HW_CTRL` + Bestätigung) |

### 3.1 Werte-Syntax für `-n <partnum>:<start>:<end>`

- **`partnum`:** `1..=128` (im aktuellen `MAX_GPT_PARTITIONS = 16`-Cache zunächst `1..=16`, vgl. §5.2) oder
  **`0`** für den ersten freien Partitions-Slot.
- **`start`:**
  - `0` → automatisch `1-MiB`-ausgerichteter Beginn des **größten zusammenhängenden freien LBA-Bereichs**
    (analog `sgdisk`).
  - Absolute LBA-Nummer (z. B. `2048`) oder relative Größe ab Start der größten Lücke (`+1M`, `+100M`) — wird
    immer auf das nächste `1-MiB`-Vielfache aufgerundet (`2048` Sektoren bei `512 B`, `256` Sektoren bei
    `4Kn`).
- **`end`:**
  - `0` → bis zum Ende der gewählten freien LBA-Lücke (abgerundet auf `1-MiB`-Grenze minus 1 Sektor bzw.
    `last_usable_lba`).
  - Relative Partitionsgröße ab `start`: `+512M`, `+1G`, `+20G`, `+4096K` (binäre MiB/GiB/KiB) oder explizite
    inklusive End-LBA.
- **Typ-Kurzcodes (`-t`):**
  - `0700` / `basic` → `GUID_MICROSOFT_BASIC_DATA` (`EBD0A0A2-...`, Standard für `exFAT` / `FAT32`)
  - `8300` / `linux` → `GUID_LINUX_FS` (`0FC63DAF-...`)
  - `ef00` / `esp` → `GUID_EFI_SYSTEM` (`C12A7328-...`, nur für Neuanlage auf einer leeren Ziel-SSD ohne
    vorhandene ESP; nachträgliches Umwandeln in/aus `ef00` auf bestehenden geschützten Partitionen bleibt
    gesperrt)
  - `ferrum` / `fe00` → `GUID_FERRUM_TEST` (`A4197816-64AD-4D16-B3AA-F80000000001`)
  - Volle 36-Zeichen-GUID (`XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`, wird korrekt in UEFI-Mixed-Endian
    konvertiert).

### 3.2 Bewusst **nicht** (oder stark eingeschränkt) enthaltene destruktive Flags

- **`-o` / `--clear` (komplette Disk löschen) & `-Z` / `--zap-all`:** In der ersten Ausbaustufe **bewusst
  weggelassen** bzw. erst als separates, doppelt geschütztes Feature zulässig — auf einem MacBook mit interner
  macOS-SSD darf ein einzelner Tippfehler niemals eine komplette Partitionstabelle mit `Apple-APFS`
  ausradieren.
- **Resizing bestehender Partitionen:** Explizit außerhalb des Scopes von `[UX-16]`. Bestehende
  macOS-APFS-Container werden vorab sauber unter macOS (`diskutil apfs resizeContainer`) verkleinert; `gpt -n`
  belegt ausschließlich den entstandenen freien Bereich.

---

## 4. Mehrstufige Sicherheitsarchitektur (MacBook-SSD-Schutz)

Da `[UX-16]` gezielt der SSD-Installationsvorbereitung auf echten MacBooks (`A1181`–`A1502`) dient, greift ein
**5-stufiges Schutznetz**, das **serverseitig in `storage-drv.elf`** erzwungen wird (niemals nur in
`hwutils.elf`):

1. **Unveränderlicher `WPROT`-Schutz geschützter GUIDs (`crates/storage-drv/src/wprot.rs`):**
   - Bestehende Einträge mit `GUID_APPLE_APFS`, `GUID_APPLE_HFS_PLUS`, `GUID_APPLE_CORESTORAGE`,
     `GUID_APPLE_BOOT` oder `GUID_EFI_SYSTEM` sind für `-d`, `-c` und `-t` **ausnahmslos unveränderlich**
     (`ERRNO_WRITE_PROTECTED = -11`).
   - Beim Commit einer geänderten GPT-Tabelle prüft `storage-drv.elf` zusätzlich per **Invarianten-Diff
     (`verify_protected_entries_preserved`)**, dass **jeder** zuvor vorhandene geschützte Eintrag nach
     Typ-GUID, Unique-GUID, `first_lba`, `last_lba`, `attributes` und `name` **byte-identisch** am
     unveränderten Partitions-Slot erhalten bleibt!
2. **Strenge Überlappungs- & Bereichsprüfung:**
   - Neue Partitionen müssen vollständig in `[first_usable_lba..=last_usable_lba]` liegen, dürfen **null**
     Sektoren mit irgendeiner vorhandenen Partition überlappen (insbesondere nicht mit `Apple-*` oder `ESP`)
     und müssen `first_lba <= last_lba` einhalten.
   - Ein Disk-Header ohne gültige GPT (z. B. reines Legacy-MBR oder unformatierter Datenträger) wird von
     `-n`/`-d`/`-c`/`-t` abgewiesen (kein stilles Überschreiben fremder Partitionstabellen).
3. **Boot-Medium- & Mount-Sperre:**
   - Das aktive Boot-Medium (der aktuell gemountete `FERRUMOS`-USB-Stick mit `/boot/efi`) sowie jede Disk, auf
     der mindestens eine von der Mutation betroffene Partition aktuell in `vfs-server.elf` gemountet ist
     (`ERRNO_BUSY`), dürfen nicht gelöscht oder umtypisiert werden.
   - Das Anlegen (`-n`) in einer nachweislich freien Lücke auf einer SSD, deren andere Partitionen nur lesend
     gemountet sind, ist nach Bestätigung zulässig — alle gemounteten Einträge bleiben dank Invarianten-Diff
     unangetastet.
4. **Dry-Run & explizite Bestätigung:**
   - `--dry-run` durchläuft die vollständige Validierung inklusive `WPROT`- und Überlappungsprüfung in
     `storage-drv.elf` und gibt den exakten Vorher/Nachher-Diff aus, ohne einen einzigen Sektor zu schreiben.
   - Ohne `--dry-run` zeigt `gpt` Disk-Modell, Kapazität, exakte LBA-Grenzen und geplante Aktion an und
     verlangt das Eintippen des exakten Gerätenamens (z. B. `nvme0` bzw. `ahci0`; für automatisierte
     QEMU-Tests optional `--yes-confirm-disk=<disk>`).
5. **Capability- & Microkernel-Isolation:**
   - `ferrum-kernel` erhält `0 B` GPT-Write-Code (`scripts/check-driver-isolation.py --strict` bleibt grün).
   - Alle Block-Schreibvorgänge laufen ausschließlich über `storage-drv.elf` in `VT-d`-`Domain 3`.

---

## 5. Technische Architektur & Implementierungsphasen

### 5.1 Neues `#![no_std]`-Modul `crates/hal-storage/src/gpt_write.rs`

Alle reinen Byte-/Tabellen-Berechnungen liegen deterministisch und host-testbar in
`crates/hal-storage/src/gpt_write.rs` (`#![no_std]`, ohne `alloc`-Pflicht im Kern-Serializer, Stack-Frame pro
Funktion `<= 1.024 B`):

```mermaid
sequenceDiagram
    participant U as hwutils.elf (gpt)
    participant K as ferrum-kernel (HW-Gateway)
    participant S as storage-drv.elf (VT-d Dom 3)
    participant D as BlockDevice (AHCI/NVMe/USB)

    U->>K: OP_HW_GPT_EDIT (plan / dry_run=1)
    K->>S: OP_BLK_GPT_EDIT (disk, op, dry_run=1)
    S->>S: Read Primary+Backup GPT, WPROT-Invarianten-Diff, Lücken-/Overlap-Prüfung
    S-->>U: Diff-Vorschau (Start/End-LBA, Slot, Typ, Name)
    U->>U: Nutzer bestätigt Gerätenamen (z. B. "nvme0")
    U->>K: OP_HW_GPT_EDIT (commit, dry_run=0)
    K->>S: OP_BLK_GPT_EDIT (disk, op, dry_run=0)
    S->>D: 1. Write Backup Partition Array + Backup Header (last_lba) + flush_disk()
    S->>D: 2. Write Primary Partition Array (LBA 2..) + Primary Header (LBA 1) + flush_disk()
    S->>S: 3. Live Re-Probe (read_partitions_into) + part_tokens neu aufbauen
    S-->>U: OK + neue Partitionsnummer (z. B. nvme0p3)
```

### 5.2 Atomare Schreibreihenfolge & `512 B` / `4Kn`-Korrektheit

1. **Vollständige Roh-Entry-Array-Erhaltung (`128` Einträge × `128 B` = `16 KiB`):**
   - Auch wenn `GptDiskLayout` für die Laufzeitansicht `MAX_GPT_PARTITIONS = 16` Slots cached, liest
     `gpt_write.rs` beim Editieren das **komplette** on-disk Partition-Entry-Array
     (`number_of_partition_entries * size_of_partition_entry`, gedeckelt auf
     `MAX_GPT_ENTRY_ARRAY_BYTES = 64 KiB`) in einen Heap-Puffer in `storage-drv.elf`, mutiert gezielt nur den
     angeforderten `128-B`-Slot und bewahrt alle übrigen Einträge samt OEM-Attributen byte-exakt.
   - `unique_guid` für neue Partitionen wird als RFC-4122-UUIDv4 aus Hardware-Entropie (`rdrand` nach
     `CPUID.01H:ECX[30]`, Fallback auf `RDTSC ^ disk_guid ^ slot_lba` über `splitmix64` auf Core 2 Duo
     `A1181`) generiert.
2. **Sektorgröße (`512 B` und `4096 B` `4Kn`):**
   - Bei `512 B`: `LBA 0` = Protective MBR, `LBA 1` = Primary Header, `LBA 2..=33` = `128` Einträge (`32`
     Sektoren), `last_lba - 32..=last_lba - 1` = Backup Entries, `last_lba` = Backup Header.
   - Bei `4096 B` (`4Kn`): `LBA 0` = Protective MBR, `LBA 1` = Primary Header, `LBA 2..=5` = `128` Einträge
     (`4` Sektoren), `last_lba - 4..=last_lba - 1` = Backup Entries, `last_lba` = Backup Header.
   - Alle Offsets werden direkt aus dem gelesenen Header (`sector_size`, `partition_entry_lba`,
     `number_of_partition_entries`, `size_of_partition_entry`, `backup_lba`) berechnet.
3. **Crash-sichere Schreibreihenfolge (Backup vor Primary):**
   - Schritt A: Neue `partition_entry_array_crc32` (IEEE-CRC32 via `ferrum_common::kimg::crc32_ieee`)
     berechnen.
   - Schritt B: Backup-Header (`my_lba = backup_lba`, `alternate_lba = 1`,
     `partition_entry_lba = backup_entries_lba`, `header_crc32` über `0..header_size` mit genulltem CRC-Feld)
     schreiben, direkt nach dem Backup-Entry-Array, gefolgt von `flush_disk()`.
   - Schritt C: Primary-Entry-Array (`LBA 2..`) und Primary-Header (`my_lba = 1`,
     `alternate_lba = backup_lba`, frische `header_crc32`) schreiben, gefolgt von `flush_disk()`.
   - Bei Stromverlust zwischen Schritt B und C bleibt der alte Primary-Header konsistent; nach Schritt B ist
     zumindest der Backup-Header bereits valide.
4. **Live-Re-Probe & `vfs-server`-Kohärenz:**
   - Unmittelbar nach dem erfolgreichen Flush liest `storage-drv.elf` die Partitionstabelle per
     `read_partitions_into()` neu in `RegisteredDisk.layout` ein und setzt alle `part_tokens` für neue
     Partitionen sicherheitshalber initial auf `PartitionAccessToken::ReadOnly` (explicit unlock für
     `mkfs.exfat` / `mount -w` bleibt erhalten).
   - Neue Partitionen (z. B. `nvme0p3` oder `ahci0p3`) sind sofort ohne Reboot in `lsblk`, `gpt <disk>` und
     `mkfs.exfat` sichtbar.

### 5.3 Umsetzungsphasen

- **Phase 1 — `crates/hal-storage/src/gpt_write.rs` (Pure Logic + Host-Tests):**
  - Datenstrukturen `GptEditOp` (`Create`, `Delete`, `Rename`, `SetType`), `FreeExtent`, `GptVerifyReport`,
    `GptEditPlan`.
  - Free-Gap-Berechnung, `1-MiB`-Alignment, Größenparser (`+512M`, `+1G`, `0`, LBA), GUID-Kurzcode-Tabelle
    (`0700`, `8300`, `ef00`, `ferrum`), UTF-16LE-Namenskodierer, `verify_protected_entries_preserved()`,
    IEEE-CRC32-Header-/Array-Serialisierung für `512 B` und `4Kn`.
- **Phase 2 — `storage-drv.elf` & IPC-Protokoll (`crates/common`, `crates/storage-drv`):**
  - Neue Opcodes `OP_BLK_GPT_VERIFY` und `OP_BLK_GPT_EDIT` (`dry_run`-Flag + Action-Payload im
    Shared-Memory-Puffer) sowie `OP_HW_GPT_VERIFY` / `OP_HW_GPT_EDIT` im Kernel-HW-Gateway (`CAP_BIT_HW_CTRL`
    erforderlich für Schreibpfad).
  - Durchsetzung aller 5 Sicherheitsregeln aus §4 (WPROT-Invarianten-Diff, Mount-Check gegen `vfs-server`,
    Boot-Stick-Sperre, Backup→Primary-Flush, Live-Re-Probe).
- **Phase 3 — `hwutils.elf` (`crates/hwutils/src/main.rs` & `applets.txt`):**
  - `gpt`-Manifest auf `0x000C0001` (`CAP_BIT_TTY_OUT | CAP_BIT_HW_RO | CAP_BIT_HW_CTRL`) heben — alternativ
    Read-Only-Pfade weiterhin ohne `HW_CTRL`-Eskalation im Gateway prüfen.
  - Vollständiger `sgdisk`-analoger Argumentparser (`-p`, `-v`, `-n`, `-d`, `-c`, `-t`, `--dry-run`,
    `--yes-confirm-disk=<disk>`), übersichtliche Tabellen- und Lückenausgabe sowie interaktive
    Gerätenamen-Bestätigung über die TTY-Eingabe.
- **Phase 4 — End-to-End-Integration & Doku:**
  - Shell-Help (`help gpt`), Tab-Completion (`crates/kernel/src/shell/completion.rs`) und Kurz-Anleitung für
    den SSD-Vorbereitungs-Dreiklang (`gpt -n` → `mkfs.exfat` → `install`).

---

## 6. Beispiel-Ablauf: SSD für FerrumOS vorbereiten

```text
ferrum@a1502:~$ gpt -p nvme0
Disk nvme0: 238.4 GiB (500118192 sectors, 512 B/sector, GPT valid)
  #  Start LBA      End LBA        Size        Type        Name
  1  40             409639         200.0 MiB   EFI-SYS     EFI System Partition  [WPROT]
  2  409640         458175079      218.3 GiB   Apple-APFS  macOS                 [WPROT]
  -  458176512      500117503      20.0 GiB    <FREE>      (1-MiB aligned)

ferrum@a1502:~$ gpt -n 0:0:+1G -t 0700 -c FerrumOS --dry-run nvme0
[GPT DRY-RUN] nvme0: create partition #3
  LBA:  458176512..460273663 (2097152 sectors = 1024.0 MiB, 1-MiB aligned)
  Type: 0700 (Microsoft Basic Data, EBD0A0A2-B9E5-4433-87C0-68B6B72699C7)
  Name: "FerrumOS"
  Protected entries preserved: #1 (EFI-SYS), #2 (Apple-APFS) [OK]

ferrum@a1502:~$ gpt -n 0:0:+1G -t 0700 -c FerrumOS nvme0
Type exact disk name "nvme0" to commit GPT changes: nvme0
[GPT] committed backup + primary GPT on nvme0 (CRC32 OK) -> nvme0p3

ferrum@a1502:~$ gpt -v nvme0
[GPT] nvme0: Protective MBR OK, Primary GPT OK, Backup GPT OK, 0 overlaps, 1-MiB aligned
```

Anschließend formatiert `[UX-15]` (`mkfs.exfat -L FerrumOS nvme0p3`) das neue Volume und legt die
POSIX-Grundstruktur an, bevor `[UX-14]` (`install nvme0`) Kernel, Utilities und Boot-Konfiguration überträgt.

---

## 7. Verifikations- & Abnahmekriterien

- **Host-Unit-Tests (`cargo test -p ferrum-hal-storage -p ferrum-storage-drv --lib`):**
  - Roundtrip-Tests für `512 B`- und `4Kn`-In-Memory-Images (`create`, `rename`, `set_type`, `delete`,
    Re-Parse mit `read_partitions_into()`).
  - Negative `WPROT`-Tests: `-d`, `-c`, `-t` auf `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot`
    und `EFI-System` liefern zwingend `ERRNO_WRITE_PROTECTED`; simulierte Manipulation eines geschützten Slots
    schlägt im Invarianten-Diff fehl.
  - Grenzfall-Tests: überlappende LBA-Bereiche, unaligned Start-LBA, zu kleiner freier Bereich, voll belegte
    Tabelle, defekter Primary-Header, Namen `> 35` Zeichen.
- **QEMU/OVMF-Integrationstest (`make test-qemu-smoke` + dediziertes Test-Disk-Image):**
  - Separates, leeres GPT-Test-Image (mit simulierter `EFI-SYS` + `Apple-APFS`-Dummy-Partition + freiem
    Bereich) an AHCI/NVMe in QEMU anhängen.
  - `gpt -p`, `gpt -n 0:0:+64M -t 0700 -c FerrumOS`, `gpt -v`, negatives `gpt -d 2` (muss auf `Apple-APFS`
    scheitern!), `gpt -d 3` und anschließende externe Validierung des Images auf dem Host per `sgdisk -v` /
    `parted` (0 Fehler, gültige Primary+Backup-CRC32).
- **FerrumOS-Build- & Sicherheits-Gates:**
  - `make test`, `make clippy`, `make kernels-release`, `scripts/check-driver-isolation.py --strict` (`0`
    Storage-Symbole im Kernel), `scripts/check-stack-sizes.py` (`<= 2.048 B`/Fn) und Core-2-Duo-ISA-Audit für
    `hwutils.elf` und `storage-drv.elf` (`0` AVX/SSE4.1/`lzcnt`/`tzcnt`/`rdtscp`).
  - **Hardware-Sicherheitsregel:** Niemals ungetesteten Partitionierungscode auf einer echten internen
    macOS-SSD ausführen — erste Hardware-Tests ausschließlich auf einem separaten Test-USB-Stick oder einer
    dedizierten Test-SSD ohne Produktivdaten.
