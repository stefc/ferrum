//! Mount-Metadaten (`MountEntry`) und Re-Exports aus `ferrum_vfs_server`.

use alloc::string::String;

use ferrum_common::drv_ipc::StoragePartWire;
use ferrum_hal_fs::{FsKind, MountedVolume};

pub use crate::{
    classify_esp_candidate, classify_esp_candidate_with_hint, EspMatchTier, MountMode,
};

/// Maximale gleichzeitige Mounts im VFS-Server.
pub const MAX_MOUNTS: usize = 8;

pub struct MountEntry {
    pub mountpoint: String,
    pub device_name: String,
    pub part: StoragePartWire,
    pub mode: MountMode,
    pub fs_kind: FsKind,
    pub label: String,
    pub volume: MountedVolume,
}
