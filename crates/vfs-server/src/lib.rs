//! Hardwarefreie Mount-, Pfad- & `PeerDead`-Recovery-Logik für `vfs-server.elf` (M12 Phase 5).
//!
//! `vfs-server.elf` besitzt **keinerlei** Hardware-Capabilities (`0` `DeviceMmio`, `0` `DmaMem`,
//! `0` `IrqControl`, `0` `PciDevice`) und spricht ausschließlich per IPC mit `storage-drv.elf`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod mount;
pub mod path;
pub mod state;
pub(crate) mod storage_io;

/// `Errno::PeerDead` (identisch zum Kernel-ABI `-2`).
pub const ERRNO_PEER_DEAD: i64 = -2;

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

/// Klassifiziert einen FAT32-ESP-Kandidaten für das automatische `/boot/efi`-Mounting.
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
    } else if !removable && has_ferrum_txt {
        Some(EspMatchTier::NonRemovableFerrumOs)
    } else {
        None
    }
}

/// Zustand eines VFS-Mounts (`FAT32` RO `/boot/efi` oder `exFAT` RW `/mnt/data`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsMountState {
    pub read_only: bool,
    pub dirty: bool,
    pub storage_generation: u32,
    pub reopen_count: u32,
}

impl VfsMountState {
    pub const fn new(read_only: bool) -> Self {
        Self {
            read_only,
            dirty: false,
            storage_generation: 1,
            reopen_count: 0,
        }
    }

    /// Führt eine Leseoperation gegen `storage-drv.elf` aus; bricht der Aufruf mit
    /// `Err(ERRNO_PEER_DEAD)` ab (z. B. während eines Supervisor-Restarts von `storage-drv.elf`),
    /// wird für Read-Only- oder saubere (`!dirty`) Mounts transparent ein Re-Open ausgeführt
    /// und der Read wiederholt!
    pub fn read_with_peer_dead_recovery<FRead, FReopen>(
        &mut self,
        mut read_fn: FRead,
        mut reopen_fn: FReopen,
    ) -> Result<usize, i64>
    where
        FRead: FnMut(u32) -> Result<usize, i64>,
        FReopen: FnMut() -> Result<u32, i64>,
    {
        match read_fn(self.storage_generation) {
            Ok(n) => Ok(n),
            Err(ERRNO_PEER_DEAD) if self.read_only || !self.dirty => {
                let new_gen = reopen_fn()?;
                self.storage_generation = new_gen;
                self.reopen_count = self.reopen_count.saturating_add(1);
                read_fn(self.storage_generation)
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::{
        immediate_virtual_child, map_fs_error, resolve_canonical_path, strip_mount_prefix,
    };
    use ferrum_common::drv_ipc::{
        VFS_ERR_NOT_FOUND, VFS_ERR_READ_ONLY_FS, VFS_ERR_WRITE_PROTECTED,
    };
    use ferrum_hal_fs::FsError;

    #[test]
    fn recovers_clean_mount_and_retries_read_after_storage_peer_dead() {
        let mut efi_mount = VfsMountState::new(true);
        let attempts = core::cell::Cell::new(0u32);

        let got = efi_mount
            .read_with_peer_dead_recovery(
                |gen_id| {
                    let a = attempts.get() + 1;
                    attempts.set(a);
                    if gen_id == 1 {
                        Err(ERRNO_PEER_DEAD)
                    } else {
                        Ok(512)
                    }
                },
                || Ok(2),
            )
            .expect("Read-Only-Mount muss PeerDead transparent recovern");
        assert_eq!(got, 512);
        assert_eq!(attempts.get(), 2);
        assert_eq!(efi_mount.storage_generation, 2);
        assert_eq!(efi_mount.reopen_count, 1);

        let mut dirty_exfat = VfsMountState::new(false);
        dirty_exfat.dirty = true;
        let res = dirty_exfat.read_with_peer_dead_recovery(|_| Err(ERRNO_PEER_DEAD), || Ok(3));
        assert_eq!(res, Err(ERRNO_PEER_DEAD));
        assert_eq!(dirty_exfat.reopen_count, 0);
    }

    #[test]
    fn canonical_path_normalizes_dots_and_slashes() {
        assert_eq!(resolve_canonical_path(""), "/");
        assert_eq!(resolve_canonical_path("///"), "/");
        assert_eq!(
            resolve_canonical_path("/boot/efi/../efi/./BOOT/"),
            "/boot/efi/BOOT"
        );
        assert_eq!(resolve_canonical_path("/../../mnt/data"), "/mnt/data");
    }

    #[test]
    fn mount_prefix_and_virtual_children_match_strictly() {
        assert_eq!(strip_mount_prefix("/boot/efi", "/boot/efi"), Some("/"));
        assert_eq!(
            strip_mount_prefix("/boot/efi/EFI/BOOT", "/boot/efi"),
            Some("/EFI/BOOT")
        );
        assert_eq!(strip_mount_prefix("/boot/efi2", "/boot/efi"), None);
        assert_eq!(immediate_virtual_child("/", "/boot/efi"), Some("boot"));
        assert_eq!(immediate_virtual_child("/boot", "/boot/efi"), Some("efi"));
        assert_eq!(immediate_virtual_child("/mnt", "/boot/efi"), None);
    }

    #[test]
    fn esp_candidate_ranking_prefers_removable_ferrumos() {
        let r_ferrum = classify_esp_candidate(true, "FERRUMOS", true, true);
        let r_generic = classify_esp_candidate(true, "EFI", false, true);
        let nr_ferrum = classify_esp_candidate(false, "ferrumos", true, true);
        let nr_dualboot_efi = classify_esp_candidate(false, "EFI", true, true);
        let nr_macos = classify_esp_candidate(false, "EFI", false, true);
        assert_eq!(r_ferrum, Some(EspMatchTier::RemovableFerrumOs));
        assert_eq!(r_generic, Some(EspMatchTier::RemovableGenericBoot));
        assert_eq!(nr_ferrum, Some(EspMatchTier::NonRemovableFerrumOs));
        assert_eq!(nr_dualboot_efi, Some(EspMatchTier::NonRemovableFerrumOs));
        assert_eq!(nr_macos, None);
        assert!(r_ferrum > r_generic && r_generic > nr_ferrum);
    }

    #[test]
    fn fs_error_maps_to_expected_wire_codes() {
        assert_eq!(map_fs_error(FsError::NotFound), VFS_ERR_NOT_FOUND);
        assert_eq!(
            map_fs_error(FsError::ReadOnlyFilesystem),
            VFS_ERR_READ_ONLY_FS
        );
        assert_eq!(
            map_fs_error(FsError::WriteProtected),
            VFS_ERR_WRITE_PROTECTED
        );
    }
}
