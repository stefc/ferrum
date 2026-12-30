//! Mount-Metadaten, `MountMode` und Boot-ESP-Klassifizierung (`EspMatchTier`) für `vfs-server`.

use alloc::string::String;

use ferrum_common::drv_ipc::StoragePartWire;
use ferrum_hal_fs::{FsKind, MountedVolume};

/// Maximale gleichzeitige Mounts im VFS-Server.
pub const MAX_MOUNTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountMode {
    ReadOnly,
    ReadWrite,
}

impl MountMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "ro",
            Self::ReadWrite => "rw",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EspMatchTier {
    NonRemovableFerrumOs = 1,
    RemovableGenericBoot = 2,
    RemovableFerrumOs = 3,
}

pub fn classify_esp_candidate(
    removable: bool,
    label: &str,
    has_ferrum_txt: bool,
    has_efi_boot_bin: bool,
) -> Option<EspMatchTier> {
    let is_ferrum_label = label.eq_ignore_ascii_case("FERRUMOS");
    if removable && (is_ferrum_label || has_ferrum_txt) {
        Some(EspMatchTier::RemovableFerrumOs)
    } else if removable && has_efi_boot_bin {
        Some(EspMatchTier::RemovableGenericBoot)
    } else if !removable && is_ferrum_label && has_ferrum_txt {
        Some(EspMatchTier::NonRemovableFerrumOs)
    } else {
        None
    }
}

pub struct MountEntry {
    pub mountpoint: String,
    pub device_name: String,
    pub part: StoragePartWire,
    pub mode: MountMode,
    pub fs_kind: FsKind,
    pub label: String,
    pub volume: MountedVolume,
}
