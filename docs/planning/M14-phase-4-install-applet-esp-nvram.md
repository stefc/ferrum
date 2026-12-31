# Milestone M14 – Phase 4: USB-exklusives `install`-Applet, `/EFI/FerrumOS/` & Apple-EFI-NVRAM (`[UX-14]` `#62`)

## 1. Zielsetzung

Realisiert gemäß Detailplan [`docs/research/install-applet-plan.md`](../research/install-applet-plan.md) die
eigenständige Installation von ϜerrumΩΣ vom `FERRUMOS`-USB-Stick auf ein anderes Ziellaufwerk (`AHCI`-SSD auf
`A1181`–`A1425`, `NVMe`-SSD auf `A1502`): Koexistenzfähiges ESP-Backup (`BOOTX64.EFI` → `.bak` ohne
Überschreiben bestehender `.bak`), Ablage aller Systemdateien unter `/EFI/FerrumOS/`, Anlage einer `1-GiB`-
`exFAT`-Root-Partition (`FerrumOS` → `/`), Setzen der Apple-EFI-NVRAM-Boot-GUID (`efi-boot-device-data` +
`BootNext`-Fallback) und garantierte USB-Exklusivität (`install.elf` wird niemals auf die Ziel-SSD kopiert).

## 2. Betroffene Crates, Module & Build-Skripte

- **Teil A – Bootloader- & VFS-Pfadauflösung (`crates/boot/src/fs_boot.rs`, `crates/vfs-server/src/`):**
  - `ferrum-boot`: Sucht Kernel (`kernel.a*`), `FGF`-Fonts (`boot.fgf`, `jetbrains-mono.fgf`) und
    Ring-3-Treiber (`DRV/*.elf`) zuerst unter **`\EFI\FerrumOS\`** (samt `\EFI\FerrumOS\FONTS\` und
    `\EFI\FerrumOS\DRV\`) und fällt 100 % abwärtskompatibel auf `\EFI\BOOT\` / `\EFI\FERRUM\` (USB-Stick)
    zurück. `BootInfo` ABI v8 (`400 B`) bleibt unverändert!
  - `vfs-server.elf`: Erkennt eine `exFAT`-Partition mit Volume-Label **`FerrumOS`** automatisch als
    primären **Root-Mount `/`** (mit `/boot/efi` als eingehängter `FAT32`-ESP und Utility-Auflösung unter
    `/boot/efi/EFI/FerrumOS/*.elf` bzw. Fallback `/boot/efi/EFI/FERRUM/*.elf` + `/mnt/data` beim USB-Boot).
- **Teil B – Isolierter Crate `crates/install-fs/` (NEU, `#![no_std]`):**
  - Wird **ausschließlich** in `install.elf` eingelinkt (`0 B` in `ferrum-boot`, `ferrum-kernel` oder
    `vfs-server.elf`!).
  - Minimaler, Cleanroom-FAT32-ESP-Writer & -Formatter (`64 MiB` ESP bei leerer Ziel-Disk):
    - Sicheres Rename `/EFI/BOOT/BOOTX64.EFI` → `/EFI/BOOT/BOOTX64.EFI.bak` (nur wenn noch kein
      FerrumOS-Binary und `.bak` noch nicht existiert!).
    - `mkdir` (`/EFI/BOOT`, `/EFI/FerrumOS`, `/EFI/FerrumOS/DRV`, `/EFI/FerrumOS/FONTS`) und Datei-Write
      mit Größen-/Hash-Verifikation.
  - Wiederverwendung von `ferrum_hal_storage::gpt_write` (Phase 2) und `ferrum_hal_fs::exfat::format`
    (Phase 3) für die `1-GiB`-Root-Partition (`FerrumOS`) inkl. POSIX-Standardstruktur.
- **Teil C – Apple-EFI-NVRAM (`crates/hal-nvram/` & Kernel-NVRAM-Gateway):**
  - Ergänzt `APPLE_BOOT_VARIABLE_GUID` (`7C436110-AB2A-4BBB-A880-FE41995C9F82`) und einen
    `#![forbid(unsafe_code)]`-`EFI_DEVICE_PATH_PROTOCOL`-Encoder:
    - HardDrive Media Device Path Node (Typ `0x04`, Subtyp `0x01`, `42 B`: Partition Number, Start-LBA,
      Size-LBA, `16-B`-GPT-Unique-GUID, Format `0x02` GPT, Signature Type `0x02` GUID)
    - FilePath Media Device Path Node (Typ `0x04`, Subtyp `0x04`, UTF-16LE `\EFI\BOOT\BOOTX64.EFI\0`)
    - End of Hardware Device Path Node (`0x7F`, `0xFF`, `0x04 0x00`)
  - Schreibt `efi-boot-device-data` (Attr `0x07`) über `KERNEL_EFI_PML4` + `EfiRuntimeCallGuard` sowie
    `EFI_GLOBAL_VARIABLE` (`8BE4DF61-...`) `BootXXXX`/`BootNext` als QEMU/OVMF-Fallback.
  - Auf `A1181` 32-Bit-EFI (ohne Runtime-`SetVariable`-Thunk) liefert der Gateway eine klare Meldung mit
    Hinweis auf den Apple-Startup-Manager (`Alt`).
- **Teil D – USB-exklusives Ring-3-Binary `crates/install-util/` (NEU → `/EFI/FERRUM/install.elf`):**
  - Neue Capability `CAP_STORAGE_INSTALL` (nur für `install.elf` im signierten `APP1`-Manifest): erlaubt
    ausschließlich das Beschreiben von GPT-Freiraum, Ziel-ESP und neuer `1-GiB`-`FerrumOS`-Partition —
    **`Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage` und `Apple-Boot` bleiben auch für `install.elf`
    absolut unveränderlich gesperrt (`ERRNO_WRITE_PROTECTED`)!**
  - Pflichtprüfungen vor dem ersten Write:
    1. Pflichtargument `install <blockdev>` (ohne Argument → Exit `2`).
    2. Laufendes System stammt von einem USB-Boot-Medium und `<blockdev>` ist **nicht** der Boot-USB-Stick.
    3. Ziel-Disk besitzt zusammenhängenden freien Speicher `>= 1 GiB` (bzw. `>= 1.088 MiB` ohne bestehende
       ESP); sonst schadloser Abbruch.
    4. Anzeige des Ziel-Inventars + interaktive Bestätigung des exakten Gerätenamens (oder
       `--yes-confirm-disk=<name>` in QEMU).
  - Kopier-Ausschlussfilter: `install.elf` wird **strikt niemals** auf die Ziel-SSD kopiert.
  - Atomare Reihenfolge: Erst nach vollständigem Kopieren, Verifizieren und `flush_disk()` auf ESP und
    `FerrumOS`-Root wird die NVRAM-Boot-Variable gesetzt und der Reboot ausgelöst.
- **`Makefile`, `Cargo.toml`, `scripts/make-usb-img.sh`, `scripts/update-usb-efi.sh`,
  `scripts/verify-ferrum.py` &
  `scripts/check-isa-gates.py`:**
  - `install.elf` baut gegen `targets/x86_64-unknown-none-user-sse2.json`, wird Ed25519-signiert, ins
    USB-Image unter `/EFI/FERRUM/install.elf` aufgenommen und durch `check-isa-gates.py` (`0`
    AVX/SSE4.1/`lzcnt`)
    sowie `verify-ferrum.py` geprüft.

## 3. Pflicht-Unit- & Dual-Drive-QEMU-Tests

- **Host-Unit-Tests:**
  - `crates/install-fs`: In-Memory-FAT32-ESP-Create, Rename `BOOTX64.EFI` → `.bak` (inkl. Idempotenz: zweiter
    Lauf überschreibt bestehendes `.bak` **nicht**!), `mkdir /EFI/FerrumOS`, Datei-Write + `fsck.fat -n`
    Validierung.
  - `crates/hal-nvram`: Exakte Byte-Layout-Tests für `efi-boot-device-data` (`HardDrive` + `FilePath` +
    `End`-Node, Gesamtlänge & Little-Endian-Felder) sowie `BootXXXX`/`BootNext`.
  - `crates/boot` & `crates/vfs-server`: Pfad-Priorität `\EFI\FerrumOS\` vor `\EFI\BOOT\` / `\EFI\FERRUM\`
    und Root-Mount `/` bei exFAT-Label `FerrumOS`.
  - `crates/storage-drv`: Negativtest, dass `CAP_STORAGE_INSTALL` trotz ESP-Schreibrecht **niemals** auf
    `Apple-APFS`/`HFS+`/`CoreStorage`/`Apple-Boot` schreiben darf.
- **QEMU Dual-Drive-End-to-End-Test:**
  - Szenario A (*leere Ziel-SSD*): Boot von USB → `install ahci0 --yes-confirm-disk=ahci0` → Reboot **ohne
    USB-Stick** direkt von Ziel-SSD → `ls /`, `ls /boot/efi/EFI/FerrumOS`, `which install` (nicht vorhanden!).
  - Szenario B (*Dual-Boot-SSD mit fremdem `BOOTX64.EFI` + simulierter `Apple-APFS`-Partition + freiem
    `1,2-GiB`-Bereich*): Installation → `BOOTX64.EFI.bak` byte-identisch zum Original, `Apple-APFS`-Partition
    byte-identisch unverändert, `sgdisk -v` & `fsck.exfat -n` mit `0` Fehlern.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`,
  `check-stack-sizes.py` (`<= 2.048 B`), `check-driver-isolation.py --strict` (`0` HAL-/Install-FS-Symbole im
  Kernel), `check-isa-gates.py` (alle Binaries inkl. `install.elf` `0` verbotene Opcodes) und bestandener
  Dual-Drive-QEMU-Install-Roundtrip.
