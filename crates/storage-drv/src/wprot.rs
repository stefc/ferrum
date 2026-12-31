//! `WriteProtectPolicy` (`WPROT`) für `storage-drv.elf`.
//!
//! Blockiert unabhängig von Caller-Flags und Token-Rechten Schreibzugriffe auf
//! `EFI-System`-Partitionen (Apple-Partitionen sind für Installation/Partitionierung freigegeben).

use ferrum_hal_storage::gpt::{GptDiskLayout, GUID_EFI_SYSTEM};

/// Fehlercode für abgewiesene Schreibzugriffe auf schreibgeschützte Partitionen.
pub const ERRNO_WRITE_PROTECTED: i64 = -11;

/// Zugriffstoken, das `storage-drv.elf` an `vfs-server.elf` ausgibt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartitionAccessToken {
    ReadOnly,
    ReadWrite,
}

/// Partitionseintrag in der `storage-drv.elf`-Partitionstabelle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartitionPolicyEntry {
    pub type_guid: [u8; 16],
    pub start_lba: u64,
    pub sector_count: u64,
    pub token: PartitionAccessToken,
}

/// Prüft, ob eine GPT-Typ-GUID unveränderlich schreibgeschützt ist (`EFI-System`;
/// Apple-Partitionen sind nicht mehr durch `WPROT` gesperrt).
#[inline]
pub fn is_immutable_protected_guid(type_guid: &[u8; 16]) -> bool {
    *type_guid == GUID_EFI_SYSTEM
}

/// Kompatibilitäts-Prädikat: Apple-WPROT ist deaktiviert, gibt immer `false` zurück.
#[inline]
pub fn is_immutable_apple_guid(_type_guid: &[u8; 16]) -> bool {
    false
}

/// Serverseitige Prüfung für `CAP_STORAGE_INSTALL` (`OP_BLK_INSTALL_RAW_IO`):
/// Prüft LBA-Bereich auf Überlauf/Leerheit (Apple-WPROT ist deaktiviert).
pub fn authorize_install_raw_write(
    _layout: &GptDiskLayout,
    start_lba: u64,
    sector_count: u64,
) -> Result<(), i64> {
    if sector_count == 0 {
        return Err(-3);
    }
    if start_lba
        .checked_add(sector_count)
        .and_then(|v| v.checked_sub(1))
        .is_none()
    {
        return Err(-8);
    }
    Ok(())
}

/// Erzwingt beide `WPROT`-Schranken vor jedem `OP_BLK_WRITE_EXTENT`:
/// 1. Niemals Schreibzugriffe auf geschützte Apple-/UEFI-GUIDs (selbst bei `ReadWrite`-Token!).
/// 2. Partition-Token muss explizit `PartitionAccessToken::ReadWrite` tragen.
/// 3. LBA-Bereich `[lba, lba + count)` muss vollständig innerhalb der Partition liegen.
pub fn authorize_write(
    entry: &PartitionPolicyEntry,
    lba_offset: u64,
    sector_count: u64,
) -> Result<(), i64> {
    if is_immutable_protected_guid(&entry.type_guid) {
        return Err(ERRNO_WRITE_PROTECTED);
    }
    if entry.token != PartitionAccessToken::ReadWrite {
        return Err(ERRNO_WRITE_PROTECTED);
    }
    let Some(end) = lba_offset.checked_add(sector_count) else {
        return Err(-3);
    };
    if sector_count == 0 || end > entry.sector_count {
        return Err(-8);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_hal_storage::gpt::{
        GUID_APPLE_APFS, GUID_APPLE_BOOT, GUID_APPLE_CORESTORAGE, GUID_APPLE_HFS_PLUS,
        GUID_MICROSOFT_BASIC_DATA,
    };

    #[test]
    fn blocks_writes_to_esp_and_allows_apple_partitions_with_rw_token() {
        // EFI-System bleibt selbst bei gesetztem `ReadWrite`-Token geschützt.
        let esp_entry = PartitionPolicyEntry {
            type_guid: GUID_EFI_SYSTEM,
            start_lba: 2048,
            sector_count: 65_536,
            token: PartitionAccessToken::ReadWrite,
        };
        assert_eq!(
            authorize_write(&esp_entry, 0, 1),
            Err(ERRNO_WRITE_PROTECTED)
        );

        // Apple-Partitionen sind nicht mehr per WPROT unveränderlich gesperrt:
        // RO-Token blockiert weiter, RW-Token erlaubt den Schreibzugriff.
        let apple_guids = [
            GUID_APPLE_APFS,
            GUID_APPLE_HFS_PLUS,
            GUID_APPLE_CORESTORAGE,
            GUID_APPLE_BOOT,
        ];
        for guid in apple_guids {
            let ro_entry = PartitionPolicyEntry {
                type_guid: guid,
                start_lba: 2048,
                sector_count: 65_536,
                token: PartitionAccessToken::ReadOnly,
            };
            assert_eq!(authorize_write(&ro_entry, 0, 1), Err(ERRNO_WRITE_PROTECTED));
            let rw_entry = PartitionPolicyEntry {
                token: PartitionAccessToken::ReadWrite,
                ..ro_entry
            };
            assert_eq!(authorize_write(&rw_entry, 0, 1), Ok(()));
        }

        // Normale exFAT-Datenpartition (`Microsoft Basic Data`): RO-Token blockiert, RW-Token erlaubt.
        let ro_data = PartitionPolicyEntry {
            type_guid: GUID_MICROSOFT_BASIC_DATA,
            start_lba: 131_072,
            sector_count: 65_536,
            token: PartitionAccessToken::ReadOnly,
        };
        assert_eq!(authorize_write(&ro_data, 0, 8), Err(ERRNO_WRITE_PROTECTED));

        let rw_data = PartitionPolicyEntry {
            token: PartitionAccessToken::ReadWrite,
            ..ro_data
        };
        assert_eq!(authorize_write(&rw_data, 0, 8), Ok(()));
        assert_eq!(authorize_write(&rw_data, 65_530, 8), Err(-8));
    }

    #[test]
    fn install_raw_write_allows_esp_free_space_and_apple_partitions() {
        use ferrum_hal_storage::gpt::{GptPartitionEntry, GptPartitionKind};

        let mut layout = GptDiskLayout::empty();
        // p1: EFI System (2048..=133119)
        layout.partitions[0] = GptPartitionEntry {
            kind: GptPartitionKind::EfiSystem,
            type_guid: GUID_EFI_SYSTEM,
            unique_guid: [1; 16],
            first_lba: 2048,
            last_lba: 133_119,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        // p2: Apple APFS (133120..=500000)
        layout.partitions[1] = GptPartitionEntry {
            kind: GptPartitionKind::AppleApfs,
            type_guid: GUID_APPLE_APFS,
            unique_guid: [2; 16],
            first_lba: 133_120,
            last_lba: 500_000,
            attributes: 0,
            name: [0; 36],
            name_len: 0,
        };
        layout.count = 2;

        // ESP-Write, Freiraum und ehemalige Apple-APFS-Bereiche sind für install.elf erlaubt
        assert_eq!(authorize_install_raw_write(&layout, 2048, 8), Ok(()));
        assert_eq!(authorize_install_raw_write(&layout, 500_001, 64), Ok(()));
        assert_eq!(authorize_install_raw_write(&layout, 133_118, 4), Ok(()));
        assert_eq!(authorize_install_raw_write(&layout, 200_000, 1), Ok(()));
        assert_eq!(authorize_install_raw_write(&layout, 0, 0), Err(-3));
    }
}
