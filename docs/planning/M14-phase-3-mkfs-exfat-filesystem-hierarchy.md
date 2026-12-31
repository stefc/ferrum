# Milestone M14 – Phase 3: `mkfs.exfat`-Applet, POSIX-Standardstruktur & Verzeichnisbaum-Referenz (`[UX-15]` `#64`)

## 1. Zielsetzung

Implementiert gemäß Detailplan [`docs/research/mkfs-exfat-plan.md`](../research/mkfs-exfat-plan.md) einen
Cleanroom-`#![no_std]`-`exFAT`-Formatter, das Ring-3-Applet **`mkfs.exfat`** in `fsutils.elf` inkl.
automatischer Anlage der minimalen persistenten POSIX-Standardstruktur (`/boot/efi`, `/bin`, `/etc`, `/root`,
`/var/log`, `/mnt` — **strikt ohne** virtuelle Pseudo-Ordner `/dev`, `/tmp`, `/run`, `/sys`) sowie die
ausführliche Referenzdokumentation [`docs/arch/filesystem-hierarchy.md`](../arch/filesystem-hierarchy.md).

## 2. Betroffene Crates, Module & Dokumentation

- **`crates/hal-fs/src/exfat/format.rs` (NEU) & `crates/hal-fs/src/exfat/mod.rs`:**
  - `ExFatFormatPlan::compute(total_sectors, sector_size, cluster_bytes)` für `512 B` und `4096 B` (`4Kn`):
    - Automatische Clustergröße (`<= 256 MiB` → `4 KiB`, `<= 32 GiB` → `32 KiB`, `> 32 GiB` → `128 KiB`) oder
      explizites `--cluster-size` (`4..=128 KiB`, Zweierpotenz `>= sector_size`).
    - Main- & identische Backup-Boot-Region (Sektoren `0..11` und `12..23`), `PartitionOffset = start_lba`,
      `FileSystemRevision = 0x0100`, Extended Boot Sectors (`0x00 0x00 0x55 0xAA`), `BootChecksum` über
      `ExFatBootSector::compute_boot_checksum`.
    - FAT (`FAT[0] = 0xFFFF_FFF8`, `FAT[1] = 0xFFFF_FFFF`), LSB-first Allocation-Bitmap (`0x81`, Cluster `2`),
      standardkonforme Up-Case-Table (`0x82`) mit identischer `TableChecksum` wie `exfat/upcase.rs`,
      Volume-Label (`0x83`, `<= 11` UTF-16LE-Code-Units, Verbot von `< 0x20` und `" * / : < > ? \ |`).
  - `format_exfat_and_skeleton(...)`: Schreibt das Dateisystem, ruft `io.flush()` auf, mountet sofort als
    Selbsttest via `ExFatFs::mount(io, false)` und legt (sofern nicht `--no-skeleton`) über reguläre
    `create_dir()`-Aufrufe genau `/boot`, `/boot/efi`, `/bin`, `/etc`, `/root`, `/var`, `/var/log` und `/mnt`
    an, gefolgt von einem finalen `flush()`.
- **`crates/uabi/src/`, `crates/vfs-server/src/` & `crates/fsutils/`:**
  - Neuer IPC-Opcode `OP_VFS_MKFS_EXFAT` (gesichert durch `CAP_BIT_VFS_ADMIN = 0x0100`).
  - `vfs-server.elf` prüft vorab:
    1. Ziel ist eine **GPT-Partition** (Whole-Disk wie `usb0` oder `nvme0` wird kategorisch abgelehnt!).
    2. Partition ist **nicht aktiv gemountet** (`ERR_BUSY`, Hinweis auf `umount`).
    3. `storage-drv.elf` erzwingt `WPROT` (`Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot`,
       `EFI-System` → `ERRNO_WRITE_PROTECTED`, `0` Sektoren geschrieben).
  - Neues Applet `crates/fsutils/src/applets/mkfs_exfat.rs` + Eintrag in `crates/fsutils/applets.txt`:
    - CLI:
      `mkfs.exfat -L <label> <partition> [--cluster-size <KiB>] [--no-skeleton] [--yes-confirm-part=<part>]`.
    - Zeigt vor dem Schreiben Disk-Modell, Partition, Sektorgröße, Start-/End-LBA, Größe und GPT-Typ an und
      verlangt die exakte Eingabe des Partitionsnamens.
- **`docs/arch/filesystem-hierarchy.md` (NEU) & `README.md`:**
  - Vollständige deutsche Dokumentation aller realen Verzeichnisse (`/boot`, `/boot/efi`, `/bin`, `/etc`,
    `/root`, `/var`, `/var/log`, `/mnt`) samt Zweck, Zugriffsmodell und typischen Inhalten sowie klarer
    Abgrenzung zu den rein virtuellen RAM-/VFS-Pseudo-Verzeichnissen (`/dev`, `/tmp`, `/run`, `/sys`).
  - Verlinkung in `README.md` (und später in `docs/manual/` aus Phase 6).

## 3. Pflicht-Unit- & Konformitätstests

- **Host-Unit-Tests (`cargo test -p ferrum-hal-fs -p ferrum-vfs-server -p ferrum-storage-drv --lib`):**
  - Formatter-Roundtrip für `512 B` und `4Kn` (`MemPartition`): Main-/Backup-`BootChecksum` gültig,
    `ExFatFs::mount()` erfolgreich, exakte 6 Skeleton-Pfade vorhanden und **keines** von `/dev`, `/tmp`,
    `/run`, `/sys` angelegt; Gegenprobe mit `--no-skeleton` (leeres Root-Verzeichnis).
  - Label-Validator: `0..=11` Zeichen inkl. UTF-16LE-Umlaute OK; `>= 12` Zeichen, Steuerzeichen und verbotene
    Zeichen abgelehnt.
  - `WPROT`- & Sicherheits-Negativtests: Formatierversuch auf `Apple-APFS`, `Apple-HFS+`,
    `Apple-CoreStorage`, `Apple-Boot`, `EFI-System`, Whole-Disk (`usb0`) und gemountete Partition bricht mit
    `0` geschriebenen Sektoren ab.
- **Externe Konformitätsprüfung (`fsck.exfat -n`):**
  - Formatiertes Test-Image aus Host-Test bzw. QEMU-Lauf besteht `fsck.exfat -n` am Linux-Host mit `0`
    Fehlern.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`,
  `check-stack-sizes.py` (`<= 2.048 B`), `check-driver-isolation.py --strict` (`0` FS-Symbole im Kernel),
  `check-isa-gates.py` (`0` verbotene Opcodes in `fsutils.elf`/`vfs-server.elf`), `fsck.exfat -n` PASS und
  `python3 scripts/wrap-markdown.py -w 110 --check docs/arch/filesystem-hierarchy.md`.
