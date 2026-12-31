# Milestone M14 – Phase 2: `gpt`-Partitionierungs-Tool (`sgdisk`-analog) & 5-stufiger `WPROT`-Schutz (`[UX-16]` `#65`)

## 1. Zielsetzung

Erweitert das bisher rein lesende Ring-3-Applet `gpt` (`hwutils.elf`) gemäß Detailplan
[`docs/research/gpt-partition-edit-plan.md`](../research/gpt-partition-edit-plan.md) um Cleanroom-Optionen
zum Prüfen, Anlegen, Löschen, Umbenennen und Typisieren von GPT-Partitionen (`-p`, `-v`, `-n`, `-d`, `-c`,
`-t`, `--dry-run`, `--yes-confirm-disk=<disk>`). Alle Schreiboperationen laufen vollständig isoliert in
`storage-drv.elf` (`0 B` im Kernel) unter einem unumgehbaren 5-stufigen `WPROT`-Schutznetz für macOS- und
EFI-Systempartitionen.

## 2. Betroffene Crates & Dateien

- **`crates/hal-storage/src/gpt_write.rs` (NEU) & `crates/hal-storage/src/lib.rs`:**
  - Reine `#![no_std]`-Datenstrukturen (`Stack <= 1.024 B`/Fn):
    - `GptEditOp` (`Create { slot, start, end, type_guid, name }`, `Delete { slot }`,
      `Rename { slot, name }`, `SetType { slot, type_guid }`), `FreeExtent`, `GptVerifyReport`, `GptEditPlan`.
  - Free-Gap-Berechnung (sortierte freie LBA-Lücken `>= 1 MiB`), `1-MiB`-Alignment (`2048` Sektoren bei
    `512 B`, `256` Sektoren bei `4Kn`), Größen- & LBA-Parser (`0`, `+512M`, `+1G`, `+4096K`, absolute LBA).
  - Typ-Kurzcode-Tabelle (`0700`/`basic` → `Microsoft Basic Data`, `8300`/`linux`, `ef00`/`esp`,
    `ferrum`/`fe00` → `GUID_FERRUM_TEST`, volle 36-Zeichen-GUID in UEFI-Mixed-Endian) und
    UTF-16LE-Namenskodierer (`<= 35` Zeichen + NUL).
  - `verify_protected_entries_preserved(before, after)`: Prüft byte-identischen Erhalt aller
    `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot` und `EFI-System`-Slots inkl.
    `unique_guid`, LBA-Grenzen, Attributen und Namen.
  - RFC-4122-UUIDv4-Erzeugung (`rdrand` nach `CPUID.01H:ECX[30]`, `splitmix64(RDTSC ^ disk_guid ^ slot)` als
    `A1181`-Fallback) sowie Backup- und Primary-Header-/Entry-Array-Serialisierung mit frischer IEEE-CRC32
    (`ferrum_common::kimg::crc32_ieee`) für `512 B` und `4Kn`.
- **`crates/uabi/src/` & `crates/common/src/drv_ipc.rs`:**
  - Neue strukturierte IPC-Opcodes `OP_BLK_GPT_VERIFY` / `OP_BLK_GPT_EDIT` (`storage-drv.elf`) sowie
    `OP_HW_GPT_VERIFY` / `OP_HW_GPT_EDIT` (Kernel-HW-Gateway, schreibender Pfad erzwingt `CAP_BIT_HW_CTRL`).
- **`crates/storage-drv/src/{wprot.rs,rpc.rs,disk.rs}`:**
  - Durchsetzung des 5-stufigen Schutznetzes serverseitig:
    1. `is_immutable_protected_guid()` + `verify_protected_entries_preserved()` auf dem kompletten
       on-disk-Entry-Array (bis `64 KiB` auf dem Heap von `storage-drv.elf`).
    2. Überlappungs-, Bereichs- (`[first_usable_lba..=last_usable_lba]`) und Valid-GPT-Prüfung.
    3. Sperre für das aktive Boot-Medium und aktiv gemountete Zielpartitionen (`ERRNO_BUSY`).
    4. Vollständiger `--dry-run`-Diff ohne Sektor-Write.
    5. Crash-sichere Schreibreihenfolge: **Backup-Entry-Array + Backup-Header + `flush_disk()`** vor
       **Primary-Entry-Array + Primary-Header + `flush_disk()`**, gefolgt von Live-Re-Probe
       (`read_partitions_into()`) mit initialem `PartitionAccessToken::ReadOnly` für neue Partitionen.
- **`crates/hwutils/src/applets/gpt.rs` & `crates/hwutils/applets.txt`:**
  - Capability für `gpt` auf `0x000C0001` (`CAP_BIT_TTY_OUT | CAP_BIT_HW_RO | CAP_BIT_HW_CTRL`) erweitern
    (Read-Only `-p`/`-v` bleiben schreibfrei).
  - Vollständiger Flag-Parser (`-p`, `-v`, `-n`, `-d`, `-c`, `-t`, `--dry-run`, `--yes-confirm-disk=<disk>`),
    Lückenanzeige in `-p` und interaktive Gerätenamen-Bestätigung über die TTY-Eingabe.
  - Bewusst **nicht** enthalten: destruktive Whole-Disk-Flags (`-o`/`-Z`) und In-Place-Resizing.

## 3. Pflicht-Unit- & Integrationstests

- **Host-Unit-Tests (`cargo test -p ferrum-hal-storage -p ferrum-storage-drv --lib`):**
  - Roundtrip für `512 B` und `4Kn` (`create` → `rename` → `set_type` → `delete` → Re-Parse via
    `read_partitions_into()` + Backup-Header-Konsistenz).
  - `WPROT`-Negativtests: `-d`, `-c`, `-t` auf `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot`
    und `EFI-System` liefern zwingend `ERRNO_WRITE_PROTECTED`; simulierte Byte-Änderung an einem geschützten
    Slot schlägt im Invarianten-Diff fehl.
  - Grenzfall-Tests: überlappende LBA-Bereiche, unaligned Start-LBA, zu kleine Lücke, volle Tabelle, Namen
    `> 35` Zeichen, ungültiger GUID-Kurzcode, fehlende GPT-Signatur.
- **QEMU- & Host-Validierung:**
  - Temporäres Test-Image (`/tmp/ferrum-gpt-test.raw`) mit `EFI-SYS` + `Apple-APFS`-Dummy + freiem Bereich in
    QEMU per `gpt -p`, `gpt -n 0:0:+64M -t 0700 -c FerrumOS`, `gpt -v` und negativem `gpt -d 2` testen;
    anschließend das Image am Host per `sgdisk -v` (`0` Fehler!) prüfen.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`,
  `check-stack-sizes.py` (`<= 2.048 B`), `check-driver-isolation.py --strict` (`0` Storage-Symbole im Kernel),
  `check-isa-gates.py` (`0` verbotene Opcodes in `hwutils.elf`/`storage-drv.elf`) sowie bestandener
  `sgdisk -v`-Roundtrip auf dem QEMU-Test-Image.
