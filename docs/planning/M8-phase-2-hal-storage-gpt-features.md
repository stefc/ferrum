# M8 – Phase 2: Crate `ferrum-hal-storage` – `BlockDevice`-Trait, `WriteProtectPolicy`, GPT-Parser & Feature-Flag-Matrix

**Master-Plan:** [`M8.md`](M8.md) · **Vorherige Phase:**
[`M8-phase-1-mcfg-ecam-dmar.md`](M8-phase-1-mcfg-ecam-dmar.md) · **Nächste Phase:**
[`M8-phase-3-usb-mass-storage-bot.md`](M8-phase-3-usb-mass-storage-bot.md)  
**Ziel-Release:** `v0.8.0` · **Voraussetzungen:** `ferrum-common` (`HalPlatform`, `kimg::crc32_ieee`)

---

## 1. Zielsetzung & Motivation

Phase 2 schafft das **transportunabhängige Storage-Fundament** für Milestone 8 (und das kommende
FAT32-Dateisystem in Milestone 9) als eigenständiges, zyklusfreies `#![no_std]`-HAL-Crate
**`crates/hal-storage` (`ferrum-hal-storage`)** und verdrahtet die **modellspezifischen Cargo-Feature-Flags**
über den gesamten Workspace:

1. **Modellspezifische Kernel-Feature-Flags ohne Altlasten:**
   - `kernel.a1181` (`MacBook5,2`): `storage-usb` + `storage-ahci` (**`0 B` NVMe**)
   - `kernel.a1278` (`MacBookPro8,1`/`9,2`): `storage-usb` + `storage-ahci` (**`0 B` NVMe**)
   - `kernel.a1425` (`MacBookPro10,2`, 7+17-Pin SATA-Blade): `storage-usb` + `storage-ahci` (**`0 B` NVMe**)
   - `kernel.a1502` (`MacBookPro11,1`/`12,1`, 12+16-Pin PCIe-Blade): `storage-usb` + `storage-nvme` (**`0 B`
     alter SATA/AHCI-Code!**)
   - `ferrum-boot` (`BOOTX64.EFI` / `BOOTIA32.EFI`): **`0 B` Storage-Code**, `BootInfo`-ABI v7 (`400 B`)
     bleibt unverändert.
2. **Einheitliches `BlockDevice`-Trait & `FirstStorageError`-Diagnoseschnittstelle:**
   Gemeinsamer Vertrag für USB-Sticks (`512 B` / `4 KiB`), SATA-SSDs (`512 B` / `512e` / `4Kn`) und NVMe-SSDs
   (`512 B` / `4Kn`) inkl. First-Error-Freeze für den On-Screen-Flight-Recorder.
3. **Zentrale `WriteProtectPolicy` (Speicher-Sicherheitsregel als Code-Invariante):**
   Verhindert architektonisch jeden versehentlichen Schreibzugriff auf interne MacBook-SSDs oder produktive
   Partitionen (`Apple APFS`, `Apple HFS+`, `CoreStorage`, `Apple Recovery`, aktive `FERRUMOS`-Boot-ESP).
4. **Vollständiger Protective-MBR- & UEFI-GPT-Parser (`gpt.rs`):**
   Bounds- und IEEE-CRC32-geprüfter Parser (nutzt `ferrum_common::kimg::crc32_ieee`) für sowohl **`512 B`**
   als auch **`4096 B` (`4Kn`)** logische Sektoren inkl. Primary-/Backup-Header-Abgleich und
   UTF-16LE-Partitionsnamen.
5. **Reiner `#![no_std]`-SCSI-Block-Befehlscodec (`scsi.rs`, Feature `usb-scsi`):**
   Entkoppelte, `unsafe`-freie CDB-Erzeugung und Antwort-Dekodierung für Phase 3 (`USB-BOT`).

---

## 2. Sicherheits- & Architektur-Invarianten

> [!CAUTION]
> **1. Zentrale Schreibschranke (`GuardedBlockDevice` / `WriteProtectPolicy`) vor jedem Treiberaufruf:**
> Kein Aufrufer außerhalb von `GuardedBlockDevice` ruft `raw_dev.write_blocks(...)` direkt auf. Die
> Schreibfreigabe prüft zwingend:
> - Ist das Laufwerk als `WriteMode::ReadOnlySystemDisk` eingestuft (`!info.removable` auf realer Hardware, d.
>   h. interne SATA- oder NVMe-SSD)? → **Sofort `Err(StorageError::WriteProtected)`!**
> - Überlappt der Zielbereich `[lba, lba + blocks)` den GPT-Metadatenbereich (`0..first_usable_lba` bzw.
>   `> last_usable_lba`) oder eine geschützte Partition (`PartitionKind::AppleApfs`, `AppleHfsPlus`,
>   `AppleCoreStorage`, `AppleBoot`, `EfiSystem` mit Label `"FERRUMOS"` / `"EFI"`)? → **Sofort
>   `Err(StorageError::WriteProtected)`!**
> - Schreibzugriffe gelingen ausschließlich innerhalb eines explizit entsperrten Test-Fensters
>   (`UnlockedRange { start_lba, end_lba }`), das nur für eine als **`FerrumOS Test`**
>   (`a4197816-64ad-4d16-b3aa-f80000000001` oder GPT-Name `"FERRUM-TEST"`) markierte Partition bzw. ein
>   explizit per `blk unlock-test` freigegebenes externes USB-/QEMU-Testmedium geöffnet werden kann.

> [!WARNING]
> **2. `512 B` vs. `4096 B` (`4Kn`) Sektorgröße im GPT-Parser!**
> Auf modernen NVMe-SSDs (und manchen externen USB-3.0-Bridges) beträgt `logical_block_size` **`4096 Bytes`**
> statt `512 Bytes`!
> - **Wichtig:** `LBA 1` (Primary GPT Header) beginnt bei `offset = 1 * logical_block_size` (also Byte `512`
>   bei `512e`, aber **Byte `4096`** bei `4Kn`!). Ebenso liegt `PartitionEntryLBA` (typisch `LBA 2`) in
>   Einheiten von `logical_block_size` vor.
> - `gpt::read_gpt_partitions` arbeitet daher strikt mit dem `logical_block_size` des `BlockDevice` (`512`
>   oder `4096`; andere Werte werden mit `StorageError::UnsupportedBlockSize` sauber abgewiesen) und nutzt
>   einen einzigen wiederverwendeten `4-KiB`-Scratch-Block auf dem Heap / DMA-Pool statt großer Stack-Arrays
>   (`check-stack-sizes.py <= 2.048 B`!).

> [!IMPORTANT]
> **3. Strikte Crate-Abhängigkeit (`ferrum-hal-storage` → nur `ferrum-common`):**
> Genau wie `ferrum-hal-audio` und `ferrum-hal-usb` hängt `ferrum-hal-storage` ausschließlich von
> `ferrum-common` ab (`#![cfg_attr(not(test), no_std)]`, kein `alloc`-Zwang im Basis-Crate!). Dadurch laufen
> alle GPT-, `WriteProtectPolicy`-, SCSI-, AHCI- und NVMe-Unit-Tests blitzschnell nativ auf dem Host.

---

## 3. Crate- & Feature-Flag-Architektur

```mermaid
flowchart TD
    K["ferrum-kernel"]
    K -->|"target-a1181"| A1181["usb-ehci + usb-ohci\n+ storage-usb + storage-ahci\n(0 B NVMe)"]
    K -->|"target-a1278 / target-a1425"| A1278["usb-xhci + usb-ehci\n+ storage-usb + storage-ahci\n(0 B NVMe)"]
    K -->|"target-a1502 (+ Vorb. a1708)"| A1502["usb-xhci\n+ storage-usb + storage-nvme\n(0 B SATA/AHCI!)"]

    A1181 --> HAL["ferrum-hal (Umbrella)"]
    A1278 --> HAL
    A1502 --> HAL

    HAL -->|"usb-storage"| HUSB["ferrum-hal-usb\nFeature: storage (Bulk + BOT)"]
    HAL -->|"storage-usb / storage-ahci / storage-nvme"| HSTOR["ferrum-hal-storage\nImmer: block.rs + gpt.rs\nFeatures: usb-scsi | ahci | nvme"]

    HUSB --> COM["ferrum-common\n(HalPlatform, crc32_ieee)"]
    HSTOR --> COM
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Workspace-, Umbrella- & Kernel-Features (`Cargo.toml`, `crates/hal/Cargo.toml`, `crates/kernel/Cargo.toml`, `Makefile`)

#### [MODIFY] [`Cargo.toml`](../../Cargo.toml)
- Fügt `"crates/hal-storage"` zu `[workspace.members]` hinzu.

#### [NEW] `crates/hal-storage/Cargo.toml`
```toml
[package]
name = "ferrum-hal-storage"
version.workspace = true
edition.workspace = true
license.workspace = true
description = "Block storage HAL for FerrumOS (BlockDevice trait, GPT, SCSI, SATA AHCI & PCIe NVMe)"

[features]
default = []
usb-scsi = []
ahci = []
nvme = []

[dependencies]
ferrum-common = { path = "../common" }

[lints]
workspace = true
```

#### [MODIFY] [`crates/hal/Cargo.toml`](../../crates/hal/Cargo.toml) & [`crates/hal/src/lib.rs`](../../crates/hal/src/lib.rs)
- Ergänzt optionale Dependency `ferrum-hal-storage = { path = "../hal-storage", optional = true }` und
  Features:
  ```toml
  # 5. USB-Erweiterung für Bulk-Only Mass Storage
  usb-storage = ["dep:ferrum-hal-usb", "ferrum-hal-usb/storage"]

  # 6. HAL-Komponente: Block-Storage (nur im Kernel aktiv, 0 Bytes in ferrum-boot!)
  storage-core = ["dep:ferrum-hal-storage"]
  storage-usb = ["storage-core", "usb-storage", "ferrum-hal-storage/usb-scsi"]
  storage-ahci = ["storage-core", "ferrum-hal-storage/ahci"]
  storage-nvme = ["storage-core", "ferrum-hal-storage/nvme"]
  ```
- Re-exportiert `#[cfg(feature = "storage-core")] pub use ferrum_hal_storage as storage;` in
  `crates/hal/src/lib.rs`.

#### [MODIFY] [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml)
- Exakter modellspezifischer Zuschnitt:
  ```toml
  target-a1181 = ["ferrum-hal/hw-a1181", "ferrum-hal/gpu-softpipe", "ferrum-hal/usb-ehci", "ferrum-hal/usb-ohci", "ferrum-hal/storage-usb", "ferrum-hal/storage-ahci"]
  target-a1278 = ["ferrum-hal/hw-a1278", "ferrum-hal/gpu-softpipe", "ferrum-hal/gpu-intel-gen7", "ferrum-hal/gpu-virtio", "ferrum-hal/storage-usb", "ferrum-hal/storage-ahci", "ferrum-hal/usb-ehci", "ferrum-hal/usb-xhci"]
  target-a1425 = ["ferrum-hal/hw-a1425", "ferrum-hal/gpu-softpipe", "ferrum-hal/gpu-intel-gen7", "ferrum-hal/usb-ehci", "ferrum-hal/usb-xhci", "ferrum-hal/storage-usb", "ferrum-hal/storage-ahci"]
  target-a1502 = ["ferrum-hal/hw-a1502", "ferrum-hal/gpu-softpipe", "ferrum-hal/usb-xhci", "ferrum-hal/storage-usb", "ferrum-hal/storage-nvme"]
  ```
- Aktualisiert `Makefile` (`test`, `check`, `clippy`) um alle Feature-Kombinationen von `ferrum-hal-storage`
  (`--no-default-features`, `--features usb-scsi`, `--features ahci`, `--features nvme`,
  `--features "usb-scsi,ahci,nvme"`) sowie `ferrum-hal-usb` mit `storage`.

---

### 4.2 `BlockDevice`-Trait, `FirstStorageError` & `WriteProtectPolicy` (`crates/hal-storage/src/{lib.rs,block.rs}`)

#### [NEW] `crates/hal-storage/src/block.rs`
```rust
/// Physischer Transporttyp eines Blockgeräts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageTransport {
    /// USB Mass Storage Bulk-Only Transport (`08:06:50`).
    UsbBot,
    /// Serial ATA über AHCI 1.3.1 (`01:06:01`).
    SataAhci,
    /// NVM Express über PCIe (`01:08:02`).
    NvmePcie,
}

/// Fehlercodes der Block-Storage-Schicht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError {
    Timeout,
    DeviceError,
    MediaNotPresent,
    WriteProtected,
    OutOfRange,
    UnalignedBuffer,
    UnsupportedBlockSize,
    DmaAllocFailed,
    ProtocolError,
    CrcMismatch,
    InvalidGpt,
}

/// Eingefrorener Erstfehler für den 120-Zeichen-HUD-Flight-Recorder (keine Retry-Maskierung!).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstStorageError {
    pub step: &'static str,
    pub attempt: u8,
    pub err: StorageError,
    /// Primäres Hardware-Statusregister (z. B. `PxIS`, `CSTS`, `CSW.bCSWStatus`).
    pub raw_status: u32,
    /// Sekundäres Detailwort (z. B. `PxSERR`/`PxTFD`, `CQ.status`, `SK<<16 | ASC<<8 | ASCQ`).
    pub raw_detail: u32,
}

/// Statische Geräteeigenschaften nach `IDENTIFY` / `INQUIRY` + `READ CAPACITY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockDeviceInfo {
    pub transport: StorageTransport,
    /// Logische Sektorgröße in Bytes (`512` oder `4096`).
    pub logical_block_size: u32,
    /// Physische Sektorgröße in Bytes (`512` oder `4096`).
    pub physical_block_size: u32,
    /// Gesamtzahl logischer Sektoren (`0..total_blocks`).
    pub total_blocks: u64,
    /// Maximale Sektoranzahl pro einzelnem Hardware-Transfer.
    pub max_transfer_blocks: u32,
    /// `true` für Wechselmedien (USB-Sticks), `false` für interne SATA-/NVMe-SSDs.
    pub removable: bool,
    /// Vom Medium gemeldeter Hardware-Schreibschutz.
    pub hw_read_only: bool,
    /// Bereinigter ASCII-Modellname (z. B. `"Samsung SSD 970 EVO"` oder `"SanDisk Ultra"`).
    pub model: [u8; 40],
    pub model_len: u8,
    /// Bereinigte Seriennummer.
    pub serial: [u8; 20],
    pub serial_len: u8,
}

/// Einheitliche synchrone Block-Device-Schnittstelle für Dateisysteme (M9+) und Diagnose.
pub trait BlockDevice {
    fn info(&self) -> &BlockDeviceInfo;

    /// Liest `buf.len() / logical_block_size` Sektoren ab `start_lba`.
    fn read_blocks(
        &mut self,
        start_lba: u64,
        buf: &mut [u8],
        plat: &mut dyn ferrum_common::HalPlatform,
    ) -> Result<(), StorageError>;

    /// Schreibt `buf.len() / logical_block_size` Sektoren ab `start_lba`.
    fn write_blocks(
        &mut self,
        start_lba: u64,
        buf: &[u8],
        plat: &mut dyn ferrum_common::HalPlatform,
    ) -> Result<(), StorageError>;

    /// Flusht den volatilen Schreibcache des Geräts (`FLUSH CACHE EXT` / `NVM FLUSH` / `SYNC CACHE`).
    fn flush(&mut self, plat: &mut dyn ferrum_common::HalPlatform) -> Result<(), StorageError>;

    /// Liefert den allerersten aufgetretenen Hardware-/Protokollfehler (falls vorhanden).
    fn first_error(&self) -> Option<FirstStorageError> {
        None
    }
}
```
- Ergänzt `validate_and_chunk_io(...)` (prüft `buf.len().is_multiple_of(bs)`,
  `start_lba.checked_add(blocks) <= total_blocks` und teilt große Zugriffe automatisch in
  `<= max_transfer_blocks`-Schritte auf) sowie
  `WriteProtectPolicy::check_write_allowed(info, table, unlocked_window, start_lba, block_count)`.

---

### 4.3 Protective-MBR- & UEFI-GPT-Parser (`crates/hal-storage/src/gpt.rs`)

#### [NEW] `crates/hal-storage/src/gpt.rs`
- Maximale erfasste Partitionen pro Laufwerk: `pub const MAX_GPT_PARTITIONS: usize = 16` (scannt im Array bis
  zu `128` On-Disk-Slots, übernimmt die ersten `16` nicht-leeren Einträge mit `type_guid != [0; 16]`).
- **Geprüfte GPT-Invarianten (UEFI Spec §5.3):**
  1. `LBA 0`: Signatur `0xAA55` an Offset `510..512`, mindestens ein Partitionseintrag mit `OSType == 0xEE`
     (Protective MBR) — bzw. sauberer Fallback-Hinweis `MbrOnly`, falls ein alter USB-Stick rein
     MBR-partitioniert (`0x0B`/`0x0C`/`0x07`/`0x83`) ist! *(Wichtig für echte USB-Sticks aus der Praxis: viele
     fabrikneue FAT32-Sticks haben nur eine klassische MBR-Partitionstabelle ohne GPT — `gpt.rs` erkennt
     beides sauber als `PartitionScheme::{Gpt, LegacyMbr}`!)*
  2. `LBA 1` (Primary GPT Header): Signatur `*b"EFI PART"`, `header_size` (`92..=block_size`), `header_crc32`
     (mit genulltem Feld `16..20` über `ferrum_common::kimg::crc32_ieee` geprüft!), `my_lba == 1`,
     `first_usable_lba <= last_usable_lba < total_blocks`,
     `sizeof_partition_entry >= 128 && sizeof_partition_entry.is_power_of_two()`.
  3. Partition-Entry-Array ab `partition_entry_lba`: Streaming-CRC32 über alle
     `num_partition_entries * sizeof_partition_entry` Bytes (`<= 64 KiB` Schutzdeckel gegen manipulierte
     USB-Medien!) gegen `partition_entry_array_crc32`; bei Primary-CRC-Fehler automatischer Fallback auf den
     **Backup-GPT-Header** am letzten LBA (`alternate_lba` / `total_blocks - 1`).
  4. **Bekannte Partitions-Typen (`GptPartitionKind`):**
     - `EfiSystem` (`C12A7328-F81F-11D2-BA4B-00A0C93EC93B`)
     - `AppleApfs` (`7C3457EF-0000-11AA-AA11-00306543ECAC`)
     - `AppleHfsPlus` (`48465300-0000-11AA-AA11-00306543ECAC`)
     - `AppleCoreStorage` (`53746F72-6167-11AA-AA11-00306543ECAC`)
     - `AppleBoot` (`426F6F74-0000-11AA-AA11-00306543ECAC`)
     - `MicrosoftBasicData` (`EBD0A0A2-B9E5-4433-87C0-68B6B72699C7`, FAT32/exFAT/NTFS)
     - `LinuxFilesystem` (`0FC63DAF-8483-4772-8E79-3D69D8477DE4`)
     - `FerrumTest` (`A4197816-64AD-4D16-B3AA-F80000000001`, einzige standardmäßig für `blk test-write`
       freischaltbare Partitions-GUID!)
     - `Other([u8; 16])`

---

### 4.4 SCSI-Block-Befehlscodec (`crates/hal-storage/src/scsi.rs`, Feature `usb-scsi`)

#### [NEW] `crates/hal-storage/src/scsi.rs`
- Reine `#![no_std]`-Builder & Parser (`0` `unsafe`):
  - `cdb_test_unit_ready() -> [u8; 6]` (`0x00`)
  - `cdb_request_sense(alloc_len: u8) -> [u8; 6]` (`0x03`, Dekoder für Fixed-Format `0x70`/`0x71` →
    `(sense_key, asc, ascq)`)
  - `cdb_inquiry(alloc_len: u8) -> [u8; 6]` (`0x12`, `36 B` Standard-Antwort → `peripheral_type`, `removable`,
    `vendor[8]`, `product[16]`, `rev[4]`)
  - `cdb_read_capacity10() -> [u8; 10]` (`0x25` → `(last_lba_u32, block_len_u32)`; falls
    `last_lba_u32 == 0xFFFF_FFFF` automatisch Wechsel auf `cdb_read_capacity16()` `0x9E / 0x10` mit `32 B`
    Antwort für `> 2 TiB`!)
  - `cdb_read10(lba: u32, blocks: u16)` / `cdb_read16(lba: u64, blocks: u32)` (`0x28` / `0x88`)
  - `cdb_write10(lba: u32, blocks: u16)` / `cdb_write16(lba: u64, blocks: u32)` (`0x2A` / `0x8A`)
  - `cdb_synchronize_cache10() -> [u8; 10]` (`0x35`)
  - `is_transient_unit_attention_or_spinup(sense_key: u8, asc: u8) -> bool` (`SK == 0x06` Unit Attention oder
    `SK == 0x02 && ASC == 0x04` Logical Unit Becoming Ready).

---

## 5. Verifikation & Abnahmekriterien (Phase 2)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal-storage --features "usb-scsi,ahci,nvme"`):**
   - `gpt::tests::parses_valid_gpt_on_512b_and_4096b_4kn_disks`: Baut ein komplettes synthetisches GPT-Abbild
     (Protective MBR + Primary Header + Entries `ESP`, `Apple APFS`, `FERRUM-TEST` + Backup Header) sowohl mit
     `512 B` als auch mit `4096 B` Sektorgröße und prüft alle LBAs, Typen, UTF-16LE-Labels und CRC-32-Summen.
   - `gpt::tests::falls_back_to_backup_gpt_when_primary_crc_corrupted`: Kippt 1 Bit im Primary-Header und
     verifiziert die erfolgreiche Wiederherstellung über den Backup-Header am letzten LBA.
   - `gpt::tests::parses_legacy_mbr_fat32_usb_stick_when_no_0xee_present`: Prüft, dass klassische
     MBR-formatierte FAT32-USB-Sticks (`Type 0x0C` LBA) ebenfalls mit ihrer Partition erkannt werden.
   - `block::tests::write_protect_policy_blocks_internal_disks_and_apfs_esp`: Prüft, dass Schreibversuche auf
     `!removable`, auf `AppleApfs`, auf `EfiSystem ("FERRUMOS")` und außerhalb eines `UnlockedRange`
     deterministisch `Err(StorageError::WriteProtected)` liefern.
   - `scsi::tests::encodes_big_endian_cdbs_and_decodes_capacity10_and_16`: Prüft Endianness aller CDBs,
     `0xFFFF_FFFF` → `READ CAPACITY(16)`-Umschaltung und `REQUEST SENSE`-Dekodierung.
2. **Feature-Matrix-Build (`make check` & `make clippy`):**
   - Alle 4 Ziel-Kernels kompilieren mit den neuen `storage-*`-Feature-Flags ohne Warnungen (`-D warnings`).
