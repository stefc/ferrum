# M9 – Phase 4: Virtueller Mount-Baum (`Vfs`), Pfad-Auflösung & Auto-Mount der Boot-ESP unter `/boot/efi`

**Master-Plan:** [`M9.md`](M9.md) · **Vorherige Phase:**
[`M9-phase-3-exfat-driver.md`](M9-phase-3-exfat-driver.md) · **Nächste Phase:**
[`M9-phase-5-shell-fs-commands-assets.md`](M9-phase-5-shell-fs-commands-assets.md)  
**Ziel-Release:** `v0.9.0` · **Voraussetzungen:** Phase 1 (`drivers/storage/registry`), Phase 2
(`ferrum-hal-fs` Core + FAT32), Phase 3 (`exFAT`)

---

## 1. Zielsetzung & Motivation

Phase 4 verbindet die Dateisystem-Treiber (`FAT32` und `exFAT`) mit dem Kernel-`BlockSubsystem` zu einem
schlanken, heap-basierten **virtuellen Dateisystem (`crates/kernel/src/fs/`)** und erfüllt die zentrale
M9-Anforderung aus [`docs/roadmap.md`](../roadmap.md):

- **Nach dem Booten ist die EFI-System-Partition (ESP) des Boot-USB-Sticks automatisch Read-Only unter
  `/boot/efi` gemountet.**
- **Kanonische Pfad-Auflösung** für absolute und relative Pfade (`.`, `..`, Mehrfach-`/`) inklusive aktuellem
  Arbeitsverzeichnis (`cwd`, Startwert `/`) und synthetischen Elternknoten (`/`, `/boot`, `/mnt`).
- **Sichere manuelle Mounts (`/mnt/<name>`)** für FAT32- und exFAT-Volumes mit automatischer
  Dateisystem-Erkennung (`probe_and_mount`) und harter Kopplung an `WriteProtectPolicy`.

---

## 2. Betroffene Dateien (`crates/kernel/src/fs/`)

- `mod.rs`: `VfsState` (im Heap innerhalb von `KernelRuntimeState`), `MountEntry`,
  `MountMode { ReadOnly, ReadWrite }`, `sync_all()`.
- `path.rs`: Reine `#![no_std]`-Pfadnormalisierung
  `resolve_canonical_path(cwd: &str, input: &str) -> Result<String, FsError>` (`0` I/O-Abhängigkeiten, 100 %
  Host-unit-testbar).
- `automount.rs`: 3-stufige Boot-ESP-Erkennung `auto_mount_boot_esp(&mut vfs, &mut block_sub, &mut plat)` +
  `[FS]`/`[FS-ERR]`-Boot-Log-Ausgabe.

---

## 3. Architektur-Details & Sicherheits-Invarianten

### 3.1 Synthetischer Wurzelbaum & Mount-Table (`MAX_MOUNTS = 8`)

Damit `ls /`, `cd /boot`, `ls`, `cd efi`, `pwd` → `/boot/efi` sich wie ein echtes Unix-Dateisystem verhalten,
ohne ein separates Root-RAMFS zu benötigen, bildet `VfsState` nicht-gemountete Zwischenpfade automatisch als
virtuelle Read-Only-Verzeichnisse ab:

- `ls /` zeigt automatisch `boot/` (sobald `/boot/efi` aktiv ist) sowie `mnt/` (sobald mindestens ein
  `/mnt/<ziel>` gemountet ist — oder leer vorbereitet).
- `ls /boot` zeigt `efi/`.
- Jeder Zugriff unterhalb eines Mountpoints (Longest-Prefix-Match, z. B. `/boot/efi/EFI/BOOT/BOOTX64.EFI` →
  Mount `/boot/efi`, Subpfad `/EFI/BOOT/BOOTX64.EFI`) wird an das zugehörige `MountedVolume` (`Fat32` oder
  `ExFat`) delegiert.

### 3.2 Dreistufiger Auto-Mount-Matcher für `/boot/efi` (MacBook-Hardware & QEMU!)

> [!IMPORTANT]
> **Warum ein reiner `removable == true`-Filter in QEMU scheitern würde — und warum wir auf echter Hardware
> trotzdem niemals die interne macOS-ESP erwischen dürfen:**
> Auf allen echten MacBooks (`A1181`..`A1502`) erscheint der `FERRUMOS`-Stick als `usb0p1`
> (`removable == true`), während die interne SSD (`sata0p1` bzw. `nvme0n1p1`, `removable == false`) ebenfalls
> eine FAT32-`EFI`-Systempartition besitzt! In Standard-QEMU-Läufen
> (`-drive format=raw,file=target/ferrumos.img`) hängt `ferrumos.img` hingegen am virtuellen `ICH9-AHCI`-Bus
> (`sata0p1`, `removable == false`).

Deshalb prüft `auto_mount_boot_esp` alle `EfiSystem`- (bzw. Legacy-MBR-FAT32-)Partitionen streng Read-Only in
genau dieser Reihenfolge:

1. **Stufe 1 (Exakter `FERRUMOS`-USB-Treffer — Standard auf allen 4 MacBooks):**
   `disk.info.removable == true` **und** FAT32-Mount erfolgreich **und**
   (`label.eq_ignore_ascii_case("FERRUMOS")` **oder** Datei `/FERRUM.TXT` existiert).
2. **Stufe 2 (Generischer Boot-USB-Treffer):**
   `disk.info.removable == true` **und** FAT32-Mount erfolgreich **und** (`/EFI/BOOT/BOOTX64.EFI` oder
   `/EFI/BOOT/BOOTIA32.EFI` existiert).
3. **Stufe 3 (QEMU-AHCI/NVMe-Boot-Image-Fallback — schließt interne macOS-ESPs sicher aus!):**
   `!disk.info.removable` **nur dann**, wenn das FAT32-Volume **explizit**
   `label.eq_ignore_ascii_case("FERRUMOS")` trägt **und** `/FERRUM.TXT` im Root-Verzeichnis besitzt (eine
   interne Apple-macOS-`EFI`-Partition hat Label `"EFI"` und kein `/FERRUM.TXT` → wird niemals als `/boot/efi`
   gemountet!).

- **Mount-Modus von `/boot/efi`:** Immer **`MountMode::ReadOnly`**.
- **Zweite Partition auf dem physischen Test-USB-Stick (`p2`, `512 MiB` exFAT):** Liegt auf demselben
  Boot-Stick eine zweite Partition mit `PARTLABEL="FERRUM-TEST"` / exFAT-Label `"FERRUM-DATA"` vor, wird sie
  initial Read-Only unter `/mnt/data` bereitgestellt (und kann für gezielte Schreibtests per
  `mount --rw <usbXp2> /mnt/data` in den Read/Write-Modus geschaltet werden).
- **On-Screen-Telemetrie ohne Tastatur:**
  - Erfolg: `[FS] /boot/efi -> usb0p1 (FAT32 'FERRUMOS', 33 MiB, ro)` im sichtbaren HUD-Konsolenband.
  - Fehler: Ungekürzte `120`-Zeichen-Zeile `[FS-ERR] /boot/efi automount failed: ...` im Flight-Recorder.

### 3.3 Kopplung von `mount --rw` an `WriteProtectPolicy`

- `mount <devpart> /mnt/<name>` hängt standardmäßig **Read-Only** (`MountMode::ReadOnly`) ein (automatische
  Erkennung: erst `ExFat` anhand `*b"EXFAT   "`, sonst Read-Only-`Fat32`).
- `mount --rw <devpart> /mnt/<name>` ist **ausschließlich für `ExFat`-Volumes** zulässig (ein `mount --rw` auf
  `Fat32` liefert sofort `Err(FsError::ReadOnlyFilesystem)`!) und nur dann, wenn:
  1. die Partition vom Typ `GptPartitionKind::FerrumTest` (`"FERRUM-TEST"`) ist **oder** auf einem
     `removable == true`-Test-USB-Medium liegt und **keine** geschützte System-GUID (`EfiSystem`, `AppleApfs`,
     `AppleHfsPlus`, `AppleCoreStorage`, `AppleBoot`) trägt, **und**
  2. `WriteProtectPolicy` für `[part.first_lba ..= part.last_lba]` das `TestRangeUnlocked`-Fenster freigibt.
- Bei `umount <ziel>`, USB-Hotplug-Detach, `reboot` und `poweroff` wird automatisch `VfsState::sync_all()` →
  `BlockSubsystem::flush_all()` ausgeführt.

---

## 4. Pflicht-Unit-Tests (Phase 4)

- **Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
  1. `path::resolves_absolute_relative_dot_dotdot_and_root_clamp`: Prüft `("/", "boot/efi/..") -> "/boot"`,
     `("/boot/efi", "../../..") -> "/"`, `("/boot/efi", "./EFI//BOOT/") -> "/boot/efi/EFI/BOOT"`.
  2. `vfs::synthetic_dirs_list_boot_and_mnt_cleanly`: Prüft `read_dir("/")`, `read_dir("/boot")` und
     `cd("/boot")` → `cd("efi")`.
  3. `automount::prefers_removable_ferrumos_usb_over_internal_macos_esp_and_supports_qemu_sata_ferrumos`:
     Simuliert (a) MacBook mit interner `sata0p1` (`"EFI"`) + `usb0p1` (`"FERRUMOS"` + `FERRUM.TXT`) → wählt
     `usb0p1`; (b) MacBook ohne USB-Stick (nur interne `"EFI"`) → kein Fehl-Mount; (c) QEMU mit `sata0p1`
     (`"FERRUMOS"` + `FERRUM.TXT`) → wählt `sata0p1`.
  4. `vfs::mount_rw_rejects_fat32_boot_efi_and_apfs_partitions`: Prüft `Err(FsError::ReadOnlyFilesystem)` bei
     `mount --rw` auf FAT32 sowie `Err(FsError::WriteProtected)` für `/boot/efi` und interne Disks.
