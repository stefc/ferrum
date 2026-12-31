//! Einheitliches `BlockDevice`-Trait, `FirstStorageError` & `WriteProtectPolicy`.
//!
//! Die zentrale Schreibschranke [`WriteProtectPolicy`] verhindert architektonisch,
//! dass ungetestete oder fehlerhafte Dateisystem-/Shell-Befehle jemals auf interne
//! macOS-Systemlaufwerke (`Apple APFS`/`HFS+`), die aktive `FERRUMOS`-ESP oder
//! nicht explizit freigegebene Testmedien schreiben.

use ferrum_common::HalPlatform;

use crate::gpt::{GptDiskLayout, GptPartitionKind};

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

impl StorageTransport {
    /// Kurzer Bezeichner für `lsblk`, HUD und Boot-Logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UsbBot => "USB-BOT",
            Self::SataAhci => "SATA-AHCI",
            Self::NvmePcie => "PCIe-NVMe",
        }
    }
}

/// Fehlercodes der Block-Storage-Schicht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError {
    /// Zeitüberschreitung beim Warten auf Controller-/Geräteantwort.
    Timeout,
    /// Geräte- oder Transportfehler (z. B. ATA `TFES`, NVMe `SC != 0`, SCSI `Check Condition`).
    DeviceError,
    /// Kein Medium eingelegt.
    MediaNotPresent,
    /// Zugriff durch Hardware- oder Software-Schreibschutz ([`WriteProtectPolicy`]) blockiert.
    WriteProtected,
    /// Sektorbereich liegt außerhalb `[0, total_blocks)`.
    OutOfRange,
    /// Puffergröße ist kein Vielfaches von `logical_block_size` oder Alignment verletzt.
    UnalignedBuffer,
    /// Nicht unterstützte logische Sektorgröße (nur `512` oder `4096` Bytes).
    UnsupportedBlockSize,
    /// DMA-Seitenallokation in `ZoneDma32` fehlgeschlagen.
    DmaAllocFailed,
    /// Protokoll- oder Signaturfehler (`CSW`, `FIS`, `CQ`).
    ProtocolError,
    /// CRC32-Prüfsummenfehler (z. B. GPT-Header oder Entries).
    CrcMismatch,
    /// Keine gültige Partitionstabelle gefunden.
    InvalidGpt,
}

impl StorageError {
    /// Kurzes ASCII-Label für den 120-Zeichen-`[BLK-ERR]`-Flight-Recorder.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "TMO",
            Self::DeviceError => "DEV",
            Self::MediaNotPresent => "NOMEDIA",
            Self::WriteProtected => "WPROT",
            Self::OutOfRange => "OOR",
            Self::UnalignedBuffer => "ALIGN",
            Self::UnsupportedBlockSize => "BLKSIZE",
            Self::DmaAllocFailed => "DMA",
            Self::ProtocolError => "PROTO",
            Self::CrcMismatch => "CRC",
            Self::InvalidGpt => "BADGPT",
        }
    }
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
    /// Bereinigter ASCII-Modellname.
    pub model: [u8; 40],
    pub model_len: u8,
    /// Bereinigte Seriennummer.
    pub serial: [u8; 20],
    pub serial_len: u8,
}

impl BlockDeviceInfo {
    /// Liefert den bereinigten Modellnamen als `&str`.
    pub fn model_str(&self) -> &str {
        core::str::from_utf8(&self.model[..self.model_len as usize]).unwrap_or("")
    }

    /// Liefert die bereinigte Seriennummer als `&str`.
    pub fn serial_str(&self) -> &str {
        core::str::from_utf8(&self.serial[..self.serial_len as usize]).unwrap_or("")
    }

    /// Gesamtkapazität in Bytes.
    pub const fn capacity_bytes(&self) -> u64 {
        self.total_blocks
            .saturating_mul(self.logical_block_size as u64)
    }

    /// Kopiert bereinigte, druckbare ASCII-Bytes (`0x20..=0x7E`, getrimmt) in ein festes Array.
    pub fn copy_trimmed_ascii<const N: usize>(src: &[u8], dst: &mut [u8; N]) -> u8 {
        let mut end = src.len().min(N);
        while end > 0 && (src[end - 1] == b' ' || src[end - 1] == 0) {
            end -= 1;
        }
        let mut start = 0usize;
        while start < end && (src[start] == b' ' || src[start] == 0) {
            start += 1;
        }
        let mut written = 0usize;
        for &b in &src[start..end] {
            if written >= N {
                break;
            }
            dst[written] = if matches!(b, 0x20..=0x7E) { b } else { b'?' };
            written += 1;
        }
        written as u8
    }
}

/// Einheitliche synchrone Block-Device-Schnittstelle für Dateisysteme (M9+) und Diagnose.
pub trait BlockDevice {
    fn info(&self) -> &BlockDeviceInfo;

    /// Liest `buf.len() / logical_block_size` Sektoren ab `start_lba`.
    fn read_blocks(
        &mut self,
        start_lba: u64,
        buf: &mut [u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError>;

    /// Schreibt `buf.len() / logical_block_size` Sektoren ab `start_lba`.
    fn write_blocks(
        &mut self,
        start_lba: u64,
        buf: &[u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError>;

    /// Flusht den volatilen Schreibcache des Geräts (`FLUSH CACHE EXT` / `NVM FLUSH` / `SYNC CACHE`).
    fn flush(&mut self, plat: &mut dyn HalPlatform) -> Result<(), StorageError>;

    /// Liefert den allerersten aufgetretenen Hardware-/Protokollfehler (falls vorhanden).
    fn first_error(&self) -> Option<FirstStorageError> {
        None
    }
}

/// Validiert Sektor-Alignment und Bounds für eine Block-Operation und gibt die Sektoranzahl zurück.
pub fn validate_io_range(
    info: &BlockDeviceInfo,
    start_lba: u64,
    byte_len: usize,
) -> Result<u64, StorageError> {
    let bs = info.logical_block_size as usize;
    if bs != 512 && bs != 4096 {
        return Err(StorageError::UnsupportedBlockSize);
    }
    if byte_len == 0 || !byte_len.is_multiple_of(bs) {
        return Err(StorageError::UnalignedBuffer);
    }
    let blocks = (byte_len / bs) as u64;
    let end = start_lba
        .checked_add(blocks)
        .ok_or(StorageError::OutOfRange)?;
    if end > info.total_blocks {
        return Err(StorageError::OutOfRange);
    }
    Ok(blocks)
}

/// Einstufung eines Blockgeräts durch die zentrale Schreibschranke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteGuardMode {
    /// Internes Laufwerk (SATA/NVMe) – standardmäßig hart schreibgeschützt.
    ReadOnlySystemDisk,
    /// Wechselmedium (USB-Stick) – standardmäßig schreibgeschützt bis zum expliziten Entsperren.
    ReadOnlyRemovable,
    /// Explizit freigeschaltete `FERRUM-TEST`-Region `[start_lba, end_lba_inclusive]`.
    TestRangeUnlocked {
        start_lba: u64,
        end_lba_inclusive: u64,
    },
}

impl WriteGuardMode {
    /// Kurzer Status-String für `lsblk`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnlySystemDisk => "RO-SYS",
            Self::ReadOnlyRemovable => "RO",
            Self::TestRangeUnlocked { .. } => "RW-TEST",
        }
    }
}

/// Zentrale, transportunabhängige Schreibschutz-Politik (`AGENTS.md` Speicher-Sicherheitsregel).
pub struct WriteProtectPolicy;

impl WriteProtectPolicy {
    /// Ermittelt den initialen Schutzmodus eines frisch erkannten Laufwerks.
    pub const fn initial_mode(info: &BlockDeviceInfo) -> WriteGuardMode {
        if info.removable {
            WriteGuardMode::ReadOnlyRemovable
        } else {
            WriteGuardMode::ReadOnlySystemDisk
        }
    }

    /// Prüft, ob eine Partition als geschütztes System-/Boot-Volume gesperrt bleiben muss
    /// (nur noch `EFI-System`; Apple-Partitionen sind für Installation/Partitionierung freigegeben).
    pub fn is_protected_partition_kind(kind: GptPartitionKind) -> bool {
        matches!(kind, GptPartitionKind::EfiSystem)
    }

    /// Prüft vor jedem Hardware-Schreibzugriff, ob `[start_lba, start_lba + block_count)`
    /// tatsächlich beschrieben werden darf.
    pub fn check_write_allowed(
        info: &BlockDeviceInfo,
        layout: &GptDiskLayout,
        mode: WriteGuardMode,
        start_lba: u64,
        block_count: u64,
    ) -> Result<(), StorageError> {
        if info.hw_read_only || block_count == 0 {
            return Err(StorageError::WriteProtected);
        }
        let end_exclusive = start_lba
            .checked_add(block_count)
            .ok_or(StorageError::OutOfRange)?;
        if end_exclusive > info.total_blocks {
            return Err(StorageError::OutOfRange);
        }
        let end_inclusive = end_exclusive - 1;

        let (unlocked_start, unlocked_end) = match mode {
            WriteGuardMode::TestRangeUnlocked {
                start_lba,
                end_lba_inclusive,
            } => (start_lba, end_lba_inclusive),
            WriteGuardMode::ReadOnlySystemDisk | WriteGuardMode::ReadOnlyRemovable => {
                return Err(StorageError::WriteProtected);
            }
        };

        // Ziel muss vollständig im explizit freigeschalteten Testfenster liegen.
        if start_lba < unlocked_start || end_inclusive > unlocked_end {
            return Err(StorageError::WriteProtected);
        }

        // GPT-Metadaten (Protective MBR, Primary/Backup Header & Entries) niemals überschreiben.
        if layout.first_usable_lba > 0 && start_lba < layout.first_usable_lba {
            return Err(StorageError::WriteProtected);
        }
        if layout.last_usable_lba > 0 && end_inclusive > layout.last_usable_lba {
            return Err(StorageError::WriteProtected);
        }

        // Überlappung mit jeglicher geschützten EFI-System-Partition hart blockieren.
        for p in layout.as_slice() {
            let overlaps = start_lba <= p.last_lba && end_inclusive >= p.first_lba;
            if overlaps && Self::is_protected_partition_kind(p.kind) {
                return Err(StorageError::WriteProtected);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpt::{GptPartitionEntry, PartitionScheme};

    fn sample_info(removable: bool) -> BlockDeviceInfo {
        BlockDeviceInfo {
            transport: if removable {
                StorageTransport::UsbBot
            } else {
                StorageTransport::NvmePcie
            },
            logical_block_size: 512,
            physical_block_size: 512,
            total_blocks: 32_768,
            max_transfer_blocks: 128,
            removable,
            hw_read_only: false,
            model: [0; 40],
            model_len: 0,
            serial: [0; 20],
            serial_len: 0,
        }
    }

    #[test]
    fn write_protect_policy_blocks_internal_disks_and_apfs_esp() {
        let mut layout = GptDiskLayout::empty();
        layout.scheme = PartitionScheme::Gpt;
        layout.first_usable_lba = 34;
        layout.last_usable_lba = 32_734;
        layout.partitions[0] = GptPartitionEntry {
            kind: GptPartitionKind::EfiSystem,
            type_guid: crate::gpt::GUID_EFI_SYSTEM,
            unique_guid: [0; 16],
            first_lba: 2048,
            last_lba: 4095,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        layout.partitions[1] = GptPartitionEntry {
            kind: GptPartitionKind::AppleApfs,
            type_guid: crate::gpt::GUID_APPLE_APFS,
            unique_guid: [0; 16],
            first_lba: 4096,
            last_lba: 16383,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        layout.partitions[2] = GptPartitionEntry {
            kind: GptPartitionKind::FerrumTest,
            type_guid: crate::gpt::GUID_FERRUM_TEST,
            unique_guid: [0; 16],
            first_lba: 16384,
            last_lba: 32700,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        layout.count = 3;

        let internal = sample_info(false);
        assert_eq!(
            WriteProtectPolicy::initial_mode(&internal),
            WriteGuardMode::ReadOnlySystemDisk
        );
        assert_eq!(
            WriteProtectPolicy::check_write_allowed(
                &internal,
                &layout,
                WriteGuardMode::ReadOnlySystemDisk,
                16384,
                1
            ),
            Err(StorageError::WriteProtected)
        );

        let removable = sample_info(true);
        assert_eq!(
            WriteProtectPolicy::check_write_allowed(
                &removable,
                &layout,
                WriteGuardMode::ReadOnlyRemovable,
                16384,
                1
            ),
            Err(StorageError::WriteProtected)
        );

        let test_unlocked = WriteGuardMode::TestRangeUnlocked {
            start_lba: 16384,
            end_lba_inclusive: 32700,
        };
        // Erlaubt innerhalb von FERRUM-TEST:
        assert_eq!(
            WriteProtectPolicy::check_write_allowed(&removable, &layout, test_unlocked, 16384, 8),
            Ok(())
        );
        // Geblockt auf EFI/GPT-Header sowie außerhalb des freigeschalteten Testfensters:
        assert!(!WriteProtectPolicy::is_protected_partition_kind(
            GptPartitionKind::AppleApfs
        ));
        assert!(WriteProtectPolicy::is_protected_partition_kind(
            GptPartitionKind::EfiSystem
        ));
        assert_eq!(
            WriteProtectPolicy::check_write_allowed(&removable, &layout, test_unlocked, 4096, 1),
            Err(StorageError::WriteProtected)
        );
        assert_eq!(
            WriteProtectPolicy::check_write_allowed(&removable, &layout, test_unlocked, 2048, 1),
            Err(StorageError::WriteProtected)
        );
        assert_eq!(
            WriteProtectPolicy::check_write_allowed(&removable, &layout, test_unlocked, 1, 1),
            Err(StorageError::WriteProtected)
        );
    }

    #[test]
    fn validate_io_range_checks_alignment_and_bounds() {
        let info = sample_info(true);
        assert_eq!(validate_io_range(&info, 0, 512), Ok(1));
        assert_eq!(validate_io_range(&info, 10, 4096), Ok(8));
        assert_eq!(
            validate_io_range(&info, 0, 100),
            Err(StorageError::UnalignedBuffer)
        );
        assert_eq!(
            validate_io_range(&info, 32_768, 512),
            Err(StorageError::OutOfRange)
        );
    }
}
