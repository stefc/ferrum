# M9 – Phase 2: Crate `ferrum-hal-fs` – Core-Traits, `PartitionSlice`, Heap-`SectorCache` & schlanker Read-Only-FAT32-Treiber

**Master-Plan:** [`M9.md`](M9.md) · **Vorherige Phase:**
[`M9-phase-1-kernel-mod-storage-flush-ohci.md`](M9-phase-1-kernel-mod-storage-flush-ohci.md) · **Nächste
Phase:** [`M9-phase-3-exfat-driver.md`](M9-phase-3-exfat-driver.md)  
**Ziel-Release:** `v0.9.0` · **Voraussetzungen:** `ferrum-common`, `ferrum-hal-storage`

---

## 1. Zielsetzung & Motivation

Phase 2 legt das neue, zyklusfreie `#![cfg_attr(not(test), no_std)]`-HAL-Crate **`crates/hal-fs`
(`ferrum-hal-fs`)** an und implementiert neben der gemeinsamen Dateisystem-Abstraktion (`FileSystem`,
`PartitionSlice`, `SectorCache` inkl. Dirty-Writeback-Support für Phase 3 `exFAT`) einen bewusst **strikt
Read-Only gehaltenen FAT32-Treiber** (`512 B` & `4096 B` `4Kn`).

**Architektur-Entscheidung (`Option A`):**
- Da UEFI und Apple EFI (`0x0001000A`) für die Boot-ESP (`/boot/efi`) zwingend FAT32 verlangen, braucht der
  Kernel einen zuverlässigen FAT32-Leser für `/boot/efi` (`FERRUM.TXT`, `<MODELL>-hardware.txt`,
  `<MODELL>-*-boot.log`, `EFI/BOOT/*`, `System/Library/CoreServices/boot.efi`).
- Auf sämtlichen historischen FAT32-Schreibballast (`BASENA~1.EXT`-Kollisionsnamen, rückwärts laufende
  LFN-Schreibketten, doppelte FAT-Spiegelung) wird im Kernel **komplett verzichtet (`0 Bytes`
  FAT32-Schreibcode)**. Alle Schreiboperationen laufen in FerrumOS ausschließlich über **exFAT** (Phase 3).

---

## 2. Crate-Zuschnitt & Feature-Verdrahtung

- **Neues Crate [`crates/hal-fs/Cargo.toml`](../../crates/hal-fs/Cargo.toml):**
  - `dependencies`: nur `ferrum-common` und `ferrum-hal-storage` (`default-features = false`).
  - `features`: `default = []`, `fat32 = []`, `exfat = []`.
  - **`0 Bytes` in `ferrum-boot`:** `crates/boot/Cargo.toml` bindet `ferrum-hal-fs` nicht ein.
- **Umbrella [`crates/hal/Cargo.toml`](../../crates/hal/Cargo.toml) &
  [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml):**
  - `fs-core = ["dep:ferrum-hal-fs", "storage-core"]`
  - `fs-fat32 = ["fs-core", "ferrum-hal-fs/fat32"]`
  - `fs-exfat = ["fs-core", "ferrum-hal-fs/exfat"]`
  - Alle vier Kernel-Targets (`target-a1181`, `target-a1278`, `target-a1425`, `target-a1502`) aktivieren
    `ferrum-hal/fs-fat32` und `ferrum-hal/fs-exfat`.
  - `Makefile`: ergänzt Host-Unit-Tests & Clippy-Läufe für `ferrum-hal-fs` (`--no-default-features`,
    `--features fat32`, `--features exfat`, `--features "fat32,exfat"`).

---

## 3. Kern-Datenstrukturen & Traits (`crates/hal-fs/src/{types,part,cache}.rs`)

### 3.1 `PartitionSlice` & Heap-`SectorCache` (`0 B` Sektor-Arrays auf dem Stack!)

- **`BlockIoContext` / `PartitionSlice`:**
  - Kapselt `(first_lba, block_count, logical_block_size, read_only)` einer GPT-/MBR-Partition.
  - Jede Sektoradresse `rel_lba` wird mit `checked_add` gegen `[0, block_count)` geprüft
    (`FsError::OutOfBounds`), bevor `first_lba + rel_lba` an das `BlockDevice` weitergereicht wird.
  - Ist `read_only == true` (z. B. `/boot/efi`), blockiert bereits `PartitionSlice::write_blocks` jeden
    Schreibversuch mit `FsError::ReadOnlyMount`, noch bevor `WriteProtectPolicy` greift.
- **`SectorCache` (`crates/hal-fs/src/cache.rs`):**
  - Hält `N = 8` Cache-Linien der Größe `logical_block_size` (`512` oder `4096 B`) in einem einzigen
    Heap-`Vec<u8>` (`0 B` auf dem `16-KiB`-Kernel-Stack!).
  - Unterstützt `read_sector(rel_lba)` (Zero-Copy-Slice `&[u8]` aus dem Cache), `write_sector_mut(rel_lba)`
    (markiert Linie `dirty = true`, nur erlaubt wenn `!read_only`) und `flush_dirty()` (schreibt schmutzige
    Linien aufsteigend nach LBA sortiert via `sort_unstable_by_key` zurück und ruft anschließend
    `dev.flush(plat)` auf).

### 3.2 Gemeinsames Dateisystem-Interface (`crates/hal-fs/src/types.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsKind {
    Fat32,
    ExFat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsNodeKind {
    File,
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FsTimestamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsDirEntry {
    pub name: alloc::string::String,
    pub kind: FsNodeKind,
    pub size: u64,
    pub modified: Option<FsTimestamp>,
    pub read_only_attr: bool,
    pub hidden_attr: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsVolumeStats {
    pub kind: FsKind,
    pub label: alloc::string::String,
    pub logical_block_size: u32,
    pub cluster_size_bytes: u32,
    pub total_clusters: u32,
    pub free_clusters: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    Io(ferrum_hal_storage::StorageError),
    NotRecognized,
    UnsupportedFatVariant,
    CorruptBpbOrHeader,
    ChecksumMismatch,
    CorruptChain,
    NotFound,
    NotADirectory,
    IsADirectory,
    AlreadyExists,
    DirectoryNotEmpty,
    InvalidFileName,
    DiskFull,
    OutOfBounds,
    ReadOnlyMount,
    ReadOnlyFilesystem,
    WriteProtected,
}
```

- Einheitliches `FileSystem`-Trait (bzw. `MountedVolume`-Enum
  `Fat32(Box<Fat32Volume>) | ExFat(Box<ExFatVolume>)` ohne `dyn`-Vtable-Overhead):
  - `stats(&mut self, io) -> Result<FsVolumeStats, FsError>`
  - `stat_path(&mut self, path: &str, io) -> Result<FsDirEntry, FsError>`
  - `read_dir(&mut self, path: &str, io, out: &mut Vec<FsDirEntry>) -> Result<(), FsError>`
  - `read_file_range(&mut self, path: &str, offset: u64, buf: &mut [u8], io) -> Result<usize, FsError>`
  - `write_file(&mut self, path: &str, data: &[u8], io) -> Result<(), FsError>` (Create/Overwrite + Truncate)
  - `create_dir(&mut self, path: &str, io) -> Result<(), FsError>`
  - `remove_file(&mut self, path: &str, io) -> Result<(), FsError>`
  - `remove_dir(&mut self, path: &str, io) -> Result<(), FsError>`
  - `sync(&mut self, io) -> Result<(), FsError>`

---

## 4. Schlanker Read-Only-FAT32-Treiber (`crates/hal-fs/src/fat32/{mod,bpb,lfn,dir}.rs`)

1. **BPB- & optionaler `FSInfo`-Parser (`bpb.rs`):**
   - Prüft Bootsektor-Signatur `0x55 0xAA`, `bytes_per_sector` (`512` oder `4096`, Vielfaches von
     `logical_block_size`), `sectors_per_cluster` (Zweierpotenz `1..=128`), `reserved_sectors > 0`, `num_fats`
     (`1..=2`), `root_entry_count == 0`, `fat_size_16 == 0`, `fat_size_32 > 0`, `root_cluster >= 2`.
   - Erkennt FAT12/FAT16 (`fat_size_16 != 0 || root_entry_count != 0`) explizit und gibt
     `Err(FsError::UnsupportedFatVariant)` zurück, akzeptiert aber kleine `mkfs.vfat -F 32`-ESPs (wie den
     `33-MiB`-`FERRUMOS`-Stick!).
   - Liest Volume-Label aus dem Root-Directory-`ATTR_VOLUME_ID`-Eintrag (Vorrang, wie unter macOS/Linux) mit
     Fallback auf `BS_VolLab` im Extended BPB sowie den optionalen `free_count`-Hinweis aus `FSInfo`.
2. **Read-Only-Cluster-Kettenleser mit Zyklusschutz (`mod.rs`):**
   - Maskiert `raw_entry & 0x0FFF_FFFF` (`0x0000_0000` frei, `0x0FFF_FFF7` defekt, `>= 0x0FFF_FFF8` EOC).
   - Bricht Kettenläufe nach `> total_clusters` Schritten mit `FsError::CorruptChain` ab.
3. **`8.3`- & `VFAT-LFN`/`NTRes`-Verzeichnisleser (`lfn.rs`, `dir.rs`):**
   - Dekodiert LFN-Sequenzen (`attr == 0x0F`, `ord & 0x40` Start, 8.3-Prüfsumme
     `((sum & 1) << 7) + (sum >> 1)`, UTF-16LE inkl. Surrogate-Paaren → UTF-8) sowie die zwei
     `NTRes`-Kleinbuchstaben-Bits (`0x08` Basisname / `0x10` Extension, damit `boot.efi` als `boot.efi` statt
     `BOOT.EFI` gelesen wird).
4. **Harte Read-Only-Schranke (`0 B` Schreibcode):**
   - `write_file`, `create_dir`, `remove_file` und `remove_dir` geben auf `Fat32Volume` unmittelbar
     `Err(FsError::ReadOnlyFilesystem)` zurück; `sync()` ist ein reines `Ok(())`-No-Op.

---

## 5. Pflicht-Unit-Tests (Phase 2)

- **Synthetische & `mkfs.vfat -F 32`-Abbildtests (`cargo test -p ferrum-hal-fs --features fat32`):**
  1. `fat32_reads_33mib_esp_with_nested_dirs_ntres_and_lfn_umlauts`: Prüft `/EFI/BOOT/BOOTX64.EFI`,
     `/System/Library/CoreServices/boot.efi` (`NTRes`-Lowercase), `.disk_label_2x`,
     `A1278-20261227-114822-boot.log` und `gruß-äöü€.txt` sowohl auf **`512 B`** als auch auf **`4096 B`
     (`4Kn`)** Sektorgröße.
  2. `fat32_detects_circular_cluster_chain_without_hang`: Setzt `FAT[5] = 6, FAT[6] = 5` und prüft sofortiges
     `Err(FsError::CorruptChain)`.
  3. `fat32_rejects_all_write_operations_with_readonly_filesystem`: Prüft, dass `write_file`, `create_dir`,
     `remove_file` und `remove_dir` deterministisch `Err(FsError::ReadOnlyFilesystem)` liefern und `0`
     Sektoren verändert werden.
  4. `partition_slice_and_sector_cache_enforce_bounds_readonly_and_dirty_flush`: Verifiziert `OutOfBounds`,
     `ReadOnlyMount` sowie sortiertes Dirty-Writeback im `SectorCache` (als Fundament für Phase 3 `exFAT`).
