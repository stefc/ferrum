//! Zustandsautomat `VfsServerState`: Mount-Tabelle, Auto-Mount und Datei-/Verzeichnisoperationen.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::drv_ipc::{
    StoragePartWire, VfsAutomountReq, PART_FLAG_IS_ESP, PART_FLAG_IS_FERRUM_TEST,
    PART_FLAG_IS_PROTECTED, PART_FLAG_RW_ALLOWED,
};
use ferrum_common::uabi::copy_fixed_str;
use ferrum_common::uabi_wire::VfsMountWire;
use ferrum_hal_fs::{
    probe_and_mount, FsDirEntry, FsError, FsKind, FsNodeKind, FsVolumeStats, MountedVolume,
    PartitionIo,
};

use crate::mount::{
    classify_esp_candidate_with_hint, EspMatchTier, MountEntry, MountMode, MAX_MOUNTS,
};
use crate::path::{immediate_virtual_child, resolve_canonical_path, strip_mount_prefix};
use crate::storage_io::{query_storage_parts, unlock_storage_part_rw, StorageIpcPartitionIo};

/// Abstraktion der Block-Storage-Operationen für Host-Unit-Tests ohne Ring-3-Syscalls.
pub trait VfsPartBackend {
    fn query_parts(&mut self) -> Vec<StoragePartWire>;
    fn unlock_rw(
        &mut self,
        part: &StoragePartWire,
        explicit_admin_mkfs: bool,
    ) -> Result<(), FsError>;
    fn with_io<R>(
        &mut self,
        part: StoragePartWire,
        read_only: bool,
        f: impl FnOnce(&mut dyn PartitionIo) -> R,
    ) -> R;
}

struct IpcPartBackend {
    peer_shm_ptr: *mut u8,
}

impl VfsPartBackend for IpcPartBackend {
    fn query_parts(&mut self) -> Vec<StoragePartWire> {
        query_storage_parts(self.peer_shm_ptr)
    }

    fn unlock_rw(
        &mut self,
        part: &StoragePartWire,
        explicit_admin_mkfs: bool,
    ) -> Result<(), FsError> {
        unlock_storage_part_rw(part, explicit_admin_mkfs)
    }

    fn with_io<R>(
        &mut self,
        part: StoragePartWire,
        read_only: bool,
        f: impl FnOnce(&mut dyn PartitionIo) -> R,
    ) -> R {
        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr: self.peer_shm_ptr,
            part,
            read_only,
        };
        f(&mut io)
    }
}

/// Maximale Dateigröße für `OP_VFS_SRV_COPY_MOVE` (`8 MiB`).
const COPY_MAX_BYTES: u64 = 8 * 1024 * 1024;

pub struct VfsServerState {
    pub mounts: Vec<MountEntry>,
}

impl VfsServerState {
    pub fn new() -> Self {
        Self { mounts: Vec::new() }
    }

    pub fn find_mount_idx<'a>(&self, canonical: &'a str) -> Option<(usize, &'a str)> {
        let mut best: Option<(usize, usize, &'a str)> = None;
        for (i, m) in self.mounts.iter().enumerate() {
            if let Some(sub) = strip_mount_prefix(canonical, &m.mountpoint) {
                let len = m.mountpoint.len();
                if best.is_none_or(|(_, bl, _)| len > bl) {
                    best = Some((i, len, sub));
                }
            }
        }
        best.map(|(i, _, sub)| (i, sub))
    }

    pub fn is_virtual_dir(&self, canonical: &str) -> bool {
        if canonical == "/" || canonical == "/boot" || canonical == "/mnt" {
            return true;
        }
        self.mounts
            .iter()
            .any(|m| immediate_virtual_child(canonical, &m.mountpoint).is_some())
    }

    fn adopt_mounted_volume_with(
        &mut self,
        mountpoint: &str,
        part: StoragePartWire,
        requested_mode: Option<MountMode>,
        mut volume: MountedVolume,
        pre_stats: Option<FsVolumeStats>,
        backend: &mut impl VfsPartBackend,
    ) -> Result<(FsVolumeStats, MountMode), FsError> {
        let mp = resolve_canonical_path(mountpoint);
        if self.mounts.iter().any(|m| m.mountpoint == mp) {
            return Err(FsError::AlreadyExists);
        }
        if self.mounts.len() >= MAX_MOUNTS {
            return Err(FsError::DiskFull);
        }
        let rw_allowed = mp != "/boot/efi"
            && (part.flags & PART_FLAG_RW_ALLOWED) != 0
            && (part.flags & PART_FLAG_IS_PROTECTED) == 0;

        let fs_kind = volume.as_fs();
        if requested_mode == Some(MountMode::ReadWrite) {
            if !rw_allowed {
                return Err(FsError::WriteProtected);
            }
            if fs_kind == FsKind::Fat32 {
                return Err(FsError::ReadOnlyFilesystem);
            }
        }

        let actual_mode = match requested_mode {
            Some(m) => m,
            None if fs_kind == FsKind::ExFat && rw_allowed => MountMode::ReadWrite,
            None => MountMode::ReadOnly,
        };
        volume.set_read_only(actual_mode == MountMode::ReadOnly);

        let stats = match pre_stats {
            Some(s) => s,
            None => backend.with_io(part, actual_mode == MountMode::ReadOnly, |io| {
                volume.stats(io)
            })?,
        };

        if actual_mode == MountMode::ReadWrite {
            backend.unlock_rw(&part, false)?;
        }

        self.mounts.push(MountEntry {
            mountpoint: mp,
            device_name: String::from(part.dev_name_str()),
            part,
            mode: actual_mode,
            fs_kind,
            label: stats.label.clone(),
            volume,
        });
        Ok((stats, actual_mode))
    }

    pub fn mount_by_dev_spec(
        &mut self,
        dev_spec: &str,
        mountpoint: &str,
        requested_mode: Option<MountMode>,
        peer_shm_ptr: *mut u8,
    ) -> Result<VfsMountWire, FsError> {
        let mut backend = IpcPartBackend { peer_shm_ptr };
        self.mount_by_dev_spec_with(dev_spec, mountpoint, requested_mode, &mut backend)
    }

    pub fn mount_by_dev_spec_with(
        &mut self,
        dev_spec: &str,
        mountpoint: &str,
        requested_mode: Option<MountMode>,
        backend: &mut impl VfsPartBackend,
    ) -> Result<VfsMountWire, FsError> {
        let parts = backend.query_parts();
        let part = parts
            .into_iter()
            .find(|p| p.dev_name_str() == dev_spec)
            .ok_or(FsError::NotFound)?;

        let mp = resolve_canonical_path(mountpoint);
        if self.mounts.iter().any(|m| m.mountpoint == mp) {
            return Err(FsError::AlreadyExists);
        }
        let rw_allowed = mp != "/boot/efi"
            && (part.flags & PART_FLAG_RW_ALLOWED) != 0
            && (part.flags & PART_FLAG_IS_PROTECTED) == 0;
        if requested_mode == Some(MountMode::ReadWrite) && !rw_allowed {
            return Err(FsError::WriteProtected);
        }

        let probe_ro = requested_mode != Some(MountMode::ReadWrite);
        let vol = backend.with_io(part, probe_ro, |io| probe_and_mount(io, probe_ro))?;
        let (stats, actual_mode) =
            self.adopt_mounted_volume_with(&mp, part, requested_mode, vol, None, backend)?;
        let fs_k = match stats.kind {
            FsKind::Fat32 => 1u8,
            FsKind::ExFat => 2u8,
        };
        Ok(VfsMountWire {
            cluster_size_bytes: stats.cluster_size_bytes,
            total_clusters: stats.total_clusters,
            free_clusters: stats.free_clusters.map_or(-1, |v| v as i64),
            fs_kind: fs_k,
            is_rw: u8::from(actual_mode == MountMode::ReadWrite),
            mountpoint: copy_fixed_str::<24>(&mp),
            device_name: copy_fixed_str::<16>(dev_spec),
            label: copy_fixed_str::<32>(&stats.label),
        })
    }

    /// Entfernt alle Mounts abgezogener `DiskId`s nach einem best-effort `sync` auf `rw`-Mounts.
    pub fn unmount_disk_ids(&mut self, detached: &[u32], peer_shm_ptr: *mut u8) -> usize {
        let mut backend = IpcPartBackend { peer_shm_ptr };
        self.unmount_disk_ids_with(detached, &mut backend)
    }

    /// Testbare Kernlogik für [`Self::unmount_disk_ids`].
    pub fn unmount_disk_ids_with(
        &mut self,
        detached: &[u32],
        backend: &mut impl VfsPartBackend,
    ) -> usize {
        if detached.is_empty() {
            return 0;
        }
        for m in &mut self.mounts {
            if detached.contains(&m.part.pack_disk_id()) && m.mode == MountMode::ReadWrite {
                let vol = &mut m.volume;
                let part = m.part;
                let _ = backend.with_io(part, false, |io| vol.sync(io));
            }
        }
        let before = self.mounts.len();
        self.mounts
            .retain(|m| !detached.contains(&m.part.pack_disk_id()));
        before - self.mounts.len()
    }

    pub fn auto_mount_boot_esp(&mut self, peer_shm_ptr: *mut u8) -> (String, usize) {
        self.mount_boot_esp_internal(true, peer_shm_ptr)
    }

    /// Hängt Boot-ESP (`/boot/efi`) sowie zugehörige Datenpartition (`/mnt/data` bzw. `/`) ein.
    ///
    /// Bei `clear_existing = false` bleiben bestehende manuelle Mounts erhalten und nur fehlende
    /// Boot-Mounts werden nachgezogen.
    pub fn mount_boot_esp_internal(
        &mut self,
        clear_existing: bool,
        peer_shm_ptr: *mut u8,
    ) -> (String, usize) {
        self.mount_boot_esp_with_req(
            VfsAutomountReq {
                clear_existing,
                boot_part_guid: None,
                boot_part_start_lba: None,
            },
            peer_shm_ptr,
        )
    }

    /// Hängt Boot-ESP (`/boot/efi`) inkl. optionalem GUID-/Start-LBA-Hint aus [`VfsAutomountReq`] ein.
    pub fn mount_boot_esp_with_req(
        &mut self,
        req: VfsAutomountReq,
        peer_shm_ptr: *mut u8,
    ) -> (String, usize) {
        let mut backend = IpcPartBackend { peer_shm_ptr };
        self.mount_boot_esp_with_req_backend(req, &mut backend)
    }

    /// Testbare Kernlogik für [`Self::mount_boot_esp_internal`] (ohne GUID-/LBA-Hint).
    pub fn mount_boot_esp_with(
        &mut self,
        clear_existing: bool,
        backend: &mut impl VfsPartBackend,
    ) -> (String, usize) {
        self.mount_boot_esp_with_req_backend(
            VfsAutomountReq {
                clear_existing,
                boot_part_guid: None,
                boot_part_start_lba: None,
            },
            backend,
        )
    }

    /// Testbare Kernlogik für [`Self::mount_boot_esp_with_req`] (GUID + LBA-Tie-Breaker + 3-Stufen-Fallback).
    pub fn mount_boot_esp_with_req_backend(
        &mut self,
        req: VfsAutomountReq,
        backend: &mut impl VfsPartBackend,
    ) -> (String, usize) {
        let clear_existing = req.clear_existing;
        let mut log = String::new();
        if clear_existing {
            // Bestehende Auto-Mounts bei Re-Init (z. B. nach `drvkill storage`/`drvkill usb`) sauber erneuern.
            self.mounts.clear();
        }

        let parts = backend.query_parts();
        let mut disk_ids: Vec<u32> = Vec::new();
        for p in &parts {
            let did = p.pack_disk_id();
            if !disk_ids.contains(&did) {
                disk_ids.push(did);
            }
        }

        let existing_boot_part = if !clear_existing {
            self.mounts
                .iter()
                .find(|m| m.mountpoint == "/boot/efi")
                .map(|m| m.part)
        } else {
            None
        };

        let boot_part = if let Some(bp) = existing_boot_part {
            bp
        } else {
            let mut best: Option<(
                EspMatchTier,
                bool,
                StoragePartWire,
                FsVolumeStats,
                u64,
                MountedVolume,
            )> = None;

            for &part in &parts {
                let is_esp_or_data = (part.flags & PART_FLAG_IS_ESP) != 0
                    || (part.flags & PART_FLAG_IS_PROTECTED) == 0;
                if !is_esp_or_data {
                    continue;
                }
                let probed = backend.with_io(part, true, |io| {
                    let Ok(mut vol) = probe_and_mount(io, true) else {
                        return None;
                    };
                    if vol.as_fs() != FsKind::Fat32 {
                        return None;
                    }
                    let stats = vol.stats(io).unwrap_or_else(|_| FsVolumeStats {
                        kind: FsKind::Fat32,
                        label: String::new(),
                        logical_block_size: 512,
                        cluster_size_bytes: 512,
                        total_clusters: 0,
                        free_clusters: None,
                    });
                    let has_ferrum_marker = vol.stat_path("/FERRUM.TXT", io).is_ok()
                        || vol.stat_path("/EFI/FerrumOS", io).is_ok();
                    let has_efi_bin = vol.stat_path("/EFI/BOOT/BOOTX64.EFI", io).is_ok()
                        || vol.stat_path("/EFI/BOOT/BOOTIA32.EFI", io).is_ok();
                    Some((vol, stats, has_ferrum_marker, has_efi_bin))
                });
                let Some((vol, stats, has_ferrum_marker, has_efi_bin)) = probed else {
                    continue;
                };

                if let Some((tier, lba_match)) = classify_esp_candidate_with_hint(
                    &part,
                    &stats.label,
                    has_ferrum_marker,
                    has_efi_bin,
                    &req,
                ) {
                    let size_mib = part
                        .block_count()
                        .saturating_mul(part.logical_block_size as u64)
                        / (1024 * 1024);
                    let replace = best
                        .as_ref()
                        .is_none_or(|(bt, blba, _, _, _, _)| (tier, lba_match) > (*bt, *blba));
                    if replace {
                        best = Some((tier, lba_match, part, stats, size_mib, vol));
                    }
                }
            }

            let Some((tier, lba_match, boot_part, boot_stats, size_mib, boot_vol)) = best else {
                let _ = writeln!(
                    log,
                    "[FS-ERR] automount /boot/efi failed: no FERRUMOS FAT32 ESP found ({} disk(s) scanned)",
                    disk_ids.len()
                );
                return (log, self.mounts.len());
            };

            let match_src = match tier {
                EspMatchTier::ExactBootGuid => {
                    if lba_match {
                        "guid+lba"
                    } else {
                        "guid"
                    }
                }
                _ if lba_match => "lba",
                _ => "tier",
            };
            let dev_name = String::from(boot_part.dev_name_str());
            let boot_label = boot_stats.label.clone();
            match self.adopt_mounted_volume_with(
                "/boot/efi",
                boot_part,
                Some(MountMode::ReadOnly),
                boot_vol,
                Some(boot_stats),
                backend,
            ) {
                Ok((stats, _)) => {
                    let _ = writeln!(
                        log,
                        "[FS] /boot/efi -> {} ({} '{}', {} MiB, ro, match={})",
                        dev_name,
                        stats.kind.as_str(),
                        if boot_label.is_empty() {
                            stats.label.as_str()
                        } else {
                            boot_label.as_str()
                        },
                        size_mib,
                        match_src
                    );
                }
                Err(e) => {
                    let _ = writeln!(
                        log,
                        "[FS-ERR] automount /boot/efi ({}) failed: {}",
                        dev_name,
                        e.as_str()
                    );
                    return (log, self.mounts.len());
                }
            }
            boot_part
        };

        // Bonus: zweite exFAT-Datenpartition auf demselben Boot-Stick unter `/mnt/data` (oder `/`) einhängen.
        let boot_disk_id = boot_part.pack_disk_id();
        for &dpart in &parts {
            if dpart.pack_disk_id() != boot_disk_id || dpart.first_lba == boot_part.first_lba {
                continue;
            }
            let pname = dpart.part_name_str();
            let candidate = pname == "FERRUM-TEST"
                || pname == "FERRUM-DATA"
                || (dpart.flags & PART_FLAG_IS_FERRUM_TEST) != 0
                || (dpart.flags & PART_FLAG_IS_PROTECTED) == 0;
            if !candidate {
                continue;
            }
            if !clear_existing
                && self.mounts.iter().any(|m| {
                    m.part.pack_disk_id() == dpart.pack_disk_id()
                        && m.part.first_lba == dpart.first_lba
                })
            {
                break;
            }
            let dmib = dpart
                .block_count()
                .saturating_mul(dpart.logical_block_size as u64)
                / (1024 * 1024);
            let probed = backend.with_io(dpart, true, |io| match probe_and_mount(io, true) {
                Ok(mut v) if v.as_fs() == FsKind::ExFat => {
                    let pre_stats = v.stats(io).ok();
                    Some((v, pre_stats))
                }
                _ => None,
            });
            if let Some((vol, pre_stats)) = probed {
                let dname = String::from(dpart.dev_name_str());
                let is_ferrum_root = pre_stats
                    .as_ref()
                    .is_some_and(|s| s.label.eq_ignore_ascii_case("FerrumOS"));
                let target_mp = if is_ferrum_root { "/" } else { "/mnt/data" };
                if !clear_existing && self.mounts.iter().any(|m| m.mountpoint == target_mp) {
                    break;
                }
                if let Ok((stats, actual_mode)) =
                    self.adopt_mounted_volume_with(target_mp, dpart, None, vol, pre_stats, backend)
                {
                    let _ = writeln!(
                        log,
                        "[FS] {} -> {} ({} '{}', {} MiB, {})",
                        target_mp,
                        dname,
                        stats.kind.as_str(),
                        stats.label,
                        dmib,
                        actual_mode.as_str()
                    );
                }
                break;
            }
        }

        (log, self.mounts.len())
    }

    pub fn stat_path(
        &mut self,
        canonical: &str,
        peer_shm_ptr: *mut u8,
    ) -> Result<FsDirEntry, FsError> {
        if let Some((idx, sub)) = self.find_mount_idx(canonical) {
            let m = &mut self.mounts[idx];
            let mut io = StorageIpcPartitionIo {
                peer_shm_ptr,
                part: m.part,
                read_only: m.mode == MountMode::ReadOnly,
            };
            return m.volume.stat_path(sub, &mut io);
        }
        if self.is_virtual_dir(canonical) {
            let name = canonical.rsplit('/').next().unwrap_or("/");
            return Ok(FsDirEntry {
                name: if name.is_empty() {
                    String::from("/")
                } else {
                    String::from(name)
                },
                kind: FsNodeKind::Directory,
                size: 0,
                modified: None,
                read_only_attr: true,
                hidden_attr: false,
            });
        }
        Err(FsError::NotFound)
    }

    pub fn read_dir(
        &mut self,
        canonical: &str,
        peer_shm_ptr: *mut u8,
        out: &mut Vec<FsDirEntry>,
    ) -> Result<(), FsError> {
        out.clear();
        if let Some((idx, sub)) = self.find_mount_idx(canonical) {
            let m = &mut self.mounts[idx];
            let mut io = StorageIpcPartitionIo {
                peer_shm_ptr,
                part: m.part,
                read_only: m.mode == MountMode::ReadOnly,
            };
            return m.volume.read_dir(sub, &mut io, out);
        }
        if self.is_virtual_dir(canonical) {
            let mut children: Vec<&str> = Vec::new();
            if canonical == "/" {
                children.push("boot");
                children.push("mnt");
            }
            for m in &self.mounts {
                if let Some(child) = immediate_virtual_child(canonical, &m.mountpoint) {
                    if !children.contains(&child) {
                        children.push(child);
                    }
                }
            }
            children.sort_unstable();
            for name in children {
                out.push(FsDirEntry {
                    name: String::from(name),
                    kind: FsNodeKind::Directory,
                    size: 0,
                    modified: None,
                    read_only_attr: true,
                    hidden_attr: false,
                });
            }
            return Ok(());
        }
        Err(FsError::NotFound)
    }

    pub fn read_file_range(
        &mut self,
        canonical: &str,
        offset: u64,
        buf: &mut [u8],
        peer_shm_ptr: *mut u8,
    ) -> Result<usize, FsError> {
        let (idx, sub) = self.find_mount_idx(canonical).ok_or(FsError::NotFound)?;
        let m = &mut self.mounts[idx];
        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr,
            part: m.part,
            read_only: m.mode == MountMode::ReadOnly,
        };
        m.volume.read_file_range(sub, offset, buf, &mut io)
    }

    pub fn write_file(
        &mut self,
        canonical: &str,
        data: &[u8],
        append: bool,
        peer_shm_ptr: *mut u8,
    ) -> Result<(), FsError> {
        if canonical == "/boot/efi" || canonical.starts_with("/boot/efi/") {
            return Err(FsError::ReadOnlyFilesystem);
        }
        let (idx, sub) = self
            .find_mount_idx(canonical)
            .ok_or(FsError::ReadOnlyMount)?;
        let m = &mut self.mounts[idx];
        if m.fs_kind == FsKind::Fat32 {
            return Err(FsError::ReadOnlyFilesystem);
        }
        if m.mode != MountMode::ReadWrite {
            return Err(FsError::ReadOnlyMount);
        }
        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr,
            part: m.part,
            read_only: false,
        };
        if append {
            let mut combined = Vec::new();
            if let Ok(meta) = m.volume.stat_path(sub, &mut io) {
                let existing_len = meta.size.min(256 * 1024) as usize;
                combined.resize(existing_len, 0);
                let mut off = 0u64;
                while (off as usize) < existing_len {
                    let want = (existing_len - off as usize).min(16_384);
                    match m.volume.read_file_range(
                        sub,
                        off,
                        &mut combined[off as usize..off as usize + want],
                        &mut io,
                    ) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => off += n as u64,
                    }
                }
                combined.truncate(off as usize);
            }
            combined.extend_from_slice(data);
            m.volume.write_file(sub, &combined, &mut io)?;
        } else {
            m.volume.write_file(sub, data, &mut io)?;
        }
        m.volume.sync(&mut io)
    }

    pub fn create_dir(&mut self, canonical: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
        if canonical == "/boot/efi" || canonical.starts_with("/boot/efi/") {
            return Err(FsError::ReadOnlyFilesystem);
        }
        let (idx, sub) = self
            .find_mount_idx(canonical)
            .ok_or(FsError::ReadOnlyMount)?;
        let m = &mut self.mounts[idx];
        if m.fs_kind == FsKind::Fat32 {
            return Err(FsError::ReadOnlyFilesystem);
        }
        if m.mode != MountMode::ReadWrite {
            return Err(FsError::ReadOnlyMount);
        }
        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr,
            part: m.part,
            read_only: false,
        };
        m.volume.create_dir(sub, &mut io)?;
        m.volume.sync(&mut io)
    }

    pub fn remove_file(&mut self, canonical: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
        if canonical == "/boot/efi" || canonical.starts_with("/boot/efi/") {
            return Err(FsError::ReadOnlyFilesystem);
        }
        let (idx, sub) = self
            .find_mount_idx(canonical)
            .ok_or(FsError::ReadOnlyMount)?;
        let m = &mut self.mounts[idx];
        if m.fs_kind == FsKind::Fat32 {
            return Err(FsError::ReadOnlyFilesystem);
        }
        if m.mode != MountMode::ReadWrite {
            return Err(FsError::ReadOnlyMount);
        }
        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr,
            part: m.part,
            read_only: false,
        };
        m.volume.remove_file(sub, &mut io)?;
        m.volume.sync(&mut io)
    }

    pub fn remove_dir(&mut self, canonical: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
        if canonical == "/boot/efi" || canonical.starts_with("/boot/efi/") {
            return Err(FsError::ReadOnlyFilesystem);
        }
        let (idx, sub) = self
            .find_mount_idx(canonical)
            .ok_or(FsError::ReadOnlyMount)?;
        let m = &mut self.mounts[idx];
        if m.fs_kind == FsKind::Fat32 {
            return Err(FsError::ReadOnlyFilesystem);
        }
        if m.mode != MountMode::ReadWrite {
            return Err(FsError::ReadOnlyMount);
        }
        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr,
            part: m.part,
            read_only: false,
        };
        m.volume.remove_dir(sub, &mut io)?;
        m.volume.sync(&mut io)
    }

    pub fn copy_move(
        &mut self,
        src: &str,
        dst: &str,
        is_move: bool,
        peer_shm_ptr: *mut u8,
    ) -> Result<u64, FsError> {
        let meta = self.stat_path(src, peer_shm_ptr)?;
        if meta.kind == FsNodeKind::Directory {
            return Err(FsError::IsADirectory);
        }
        if meta.size > COPY_MAX_BYTES {
            return Err(FsError::DiskFull);
        }
        let mut data = vec![0u8; meta.size as usize];
        let mut off = 0u64;
        while off < meta.size {
            let want = (meta.size - off).min(65_536) as usize;
            let got = self.read_file_range(
                src,
                off,
                &mut data[off as usize..off as usize + want],
                peer_shm_ptr,
            )?;
            if got == 0 {
                break;
            }
            off += got as u64;
        }
        data.truncate(off as usize);
        self.write_file(dst, &data, false, peer_shm_ptr)?;
        if is_move {
            self.remove_file(src, peer_shm_ptr)?;
        }
        Ok(data.len() as u64)
    }

    #[inline(never)]
    pub fn mkfs_exfat(
        &mut self,
        part_spec: &str,
        label: &str,
        cluster_kib: u32,
        create_skeleton: bool,
        peer_shm_ptr: *mut u8,
    ) -> Result<String, FsError> {
        // 1. Whole-Disk kategorisch ablehnen (muss GPT-Partition `...p<N>` sein)
        if !part_spec.contains('p') {
            return Err(FsError::InvalidFileName);
        }
        // 2. Aktiv gemountete Partitionen ablehnen
        if self.mounts.iter().any(|m| m.device_name == part_spec) {
            return Err(FsError::AlreadyExists);
        }
        let parts = query_storage_parts(peer_shm_ptr);
        let part = parts
            .into_iter()
            .find(|p| p.dev_name_str() == part_spec)
            .ok_or(FsError::NotFound)?;

        // 3. WPROT-Schranke in storage-drv.elf: geschützte Apple-/EFI-Partitionen ablehnen!
        if (part.flags & PART_FLAG_IS_PROTECTED) != 0 || (part.flags & PART_FLAG_IS_ESP) != 0 {
            return Err(FsError::WriteProtected);
        }
        unlock_storage_part_rw(&part, true)?;

        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr,
            part,
            read_only: false,
        };
        let cluster_bytes = if cluster_kib > 0 {
            Some(cluster_kib.saturating_mul(1024))
        } else {
            None
        };
        let sum = ferrum_hal_fs::exfat::format::format_exfat_and_skeleton(
            &mut io,
            part.first_lba,
            label,
            cluster_bytes,
            create_skeleton,
            0xFE14_0015,
        )?;
        let mut msg = String::new();
        let _ = write!(
            msg,
            "[MKFS] {} formatted as exFAT label='{}' cluster={}KiB clusters={} skeleton={} crc=0x{:08X}",
            part_spec,
            label,
            sum.plan.cluster_bytes / 1024,
            sum.plan.cluster_count,
            if sum.skeleton_created { "yes" } else { "no" },
            sum.boot_checksum
        );
        Ok(msg)
    }

    pub fn unmount(&mut self, mountpoint: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
        let mp = resolve_canonical_path(mountpoint);
        let idx = self
            .mounts
            .iter()
            .position(|m| m.mountpoint == mp)
            .ok_or(FsError::NotFound)?;
        let mut entry = self.mounts.remove(idx);
        if entry.mode == MountMode::ReadWrite {
            let mut io = StorageIpcPartitionIo {
                peer_shm_ptr,
                part: entry.part,
                read_only: false,
            };
            let _ = entry.volume.sync(&mut io);
        }
        Ok(())
    }

    pub fn sync_all(&mut self, peer_shm_ptr: *mut u8) {
        for m in &mut self.mounts {
            if m.mode == MountMode::ReadWrite {
                let mut io = StorageIpcPartitionIo {
                    peer_shm_ptr,
                    part: m.part,
                    read_only: false,
                };
                let _ = m.volume.sync(&mut io);
            }
        }
    }

    pub fn list_mounts(&mut self, with_stats: bool, peer_shm_ptr: *mut u8) -> Vec<VfsMountWire> {
        let mut out = Vec::with_capacity(self.mounts.len());
        for m in &mut self.mounts {
            let fs_kind_u8 = match m.fs_kind {
                FsKind::Fat32 => 1u8,
                FsKind::ExFat => 2u8,
            };
            let mut cluster_size = 0u32;
            let mut total_clusters = 0u32;
            let mut free_clusters = -1i64;
            let mut label_str = m.label.clone();
            if with_stats {
                let mut io = StorageIpcPartitionIo {
                    peer_shm_ptr,
                    part: m.part,
                    read_only: m.mode == MountMode::ReadOnly,
                };
                if let Ok(st) = m.volume.stats(&mut io) {
                    cluster_size = st.cluster_size_bytes;
                    total_clusters = st.total_clusters;
                    free_clusters = st.free_clusters.map_or(-1, |v| v as i64);
                    label_str = st.label;
                }
            }
            out.push(VfsMountWire {
                cluster_size_bytes: cluster_size,
                total_clusters,
                free_clusters,
                fs_kind: fs_kind_u8,
                is_rw: u8::from(m.mode == MountMode::ReadWrite),
                mountpoint: copy_fixed_str::<24>(&m.mountpoint),
                device_name: copy_fixed_str::<16>(&m.device_name),
                label: copy_fixed_str::<32>(&label_str),
            });
        }
        out
    }
}

impl Default for VfsServerState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_common::drv_ipc::PART_FLAG_REMOVABLE;
    use ferrum_hal_fs::exfat::format::format_exfat_and_skeleton;

    struct MemDiskPart {
        wire: StoragePartWire,
        data: Vec<u8>,
        flushes: usize,
    }

    struct MemPartIo<'a> {
        data: &'a mut [u8],
        read_only: bool,
        flushes: &'a mut usize,
    }

    impl PartitionIo for MemPartIo<'_> {
        fn logical_block_size(&self) -> u32 {
            512
        }

        fn total_blocks(&self) -> u64 {
            (self.data.len() / 512) as u64
        }

        fn read_only(&self) -> bool {
            self.read_only
        }

        fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
            let off = rel_lba as usize * 512;
            let end = off.checked_add(buf.len()).ok_or(FsError::OutOfBounds)?;
            if end > self.data.len() {
                return Err(FsError::OutOfBounds);
            }
            buf.copy_from_slice(&self.data[off..end]);
            Ok(())
        }

        fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError> {
            if self.read_only {
                return Err(FsError::ReadOnlyMount);
            }
            let off = rel_lba as usize * 512;
            let end = off.checked_add(buf.len()).ok_or(FsError::OutOfBounds)?;
            if end > self.data.len() {
                return Err(FsError::OutOfBounds);
            }
            self.data[off..end].copy_from_slice(buf);
            Ok(())
        }

        fn flush(&mut self) -> Result<(), FsError> {
            *self.flushes += 1;
            Ok(())
        }
    }

    struct MockBackend {
        parts: Vec<MemDiskPart>,
        io_calls: Vec<(u32, u16, bool)>,
    }

    struct MissingPartIo;

    impl PartitionIo for MissingPartIo {
        fn logical_block_size(&self) -> u32 {
            512
        }

        fn total_blocks(&self) -> u64 {
            0
        }

        fn read_only(&self) -> bool {
            true
        }

        fn read_blocks(&mut self, _rel_lba: u64, _buf: &mut [u8]) -> Result<(), FsError> {
            Err(FsError::Io(ferrum_hal_storage::StorageError::DeviceError))
        }

        fn write_blocks(&mut self, _rel_lba: u64, _buf: &[u8]) -> Result<(), FsError> {
            Err(FsError::Io(ferrum_hal_storage::StorageError::DeviceError))
        }

        fn flush(&mut self) -> Result<(), FsError> {
            Err(FsError::Io(ferrum_hal_storage::StorageError::DeviceError))
        }
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                parts: Vec::new(),
                io_calls: Vec::new(),
            }
        }

        fn add_part(&mut self, wire: StoragePartWire, data: Vec<u8>) {
            self.parts.push(MemDiskPart {
                wire,
                data,
                flushes: 0,
            });
        }

        fn saw_rw_sync_call(&self, disk_id: u32, part_idx: u16) -> bool {
            self.io_calls
                .iter()
                .any(|&(d, p, ro)| d == disk_id && p == part_idx && !ro)
        }
    }

    impl VfsPartBackend for MockBackend {
        fn query_parts(&mut self) -> Vec<StoragePartWire> {
            self.parts.iter().map(|p| p.wire).collect()
        }

        fn unlock_rw(
            &mut self,
            part: &StoragePartWire,
            _explicit_admin_mkfs: bool,
        ) -> Result<(), FsError> {
            if (part.flags & PART_FLAG_RW_ALLOWED) != 0
                && (part.flags & PART_FLAG_IS_PROTECTED) == 0
            {
                Ok(())
            } else {
                Err(FsError::WriteProtected)
            }
        }

        fn with_io<R>(
            &mut self,
            part: StoragePartWire,
            read_only: bool,
            f: impl FnOnce(&mut dyn PartitionIo) -> R,
        ) -> R {
            self.io_calls
                .push((part.pack_disk_id(), part.part_idx, read_only));
            let Some(entry) = self.parts.iter_mut().find(|p| {
                p.wire.pack_disk_id() == part.pack_disk_id() && p.wire.part_idx == part.part_idx
            }) else {
                let mut missing = MissingPartIo;
                return f(&mut missing);
            };
            let mut io = MemPartIo {
                data: &mut entry.data,
                read_only,
                flushes: &mut entry.flushes,
            };
            f(&mut io)
        }
    }

    fn build_minimal_fat32(label: &[u8; 11], with_ferrum_txt: bool) -> Vec<u8> {
        let bps = 512usize;
        let reserved = 4usize;
        let num_fats = 2usize;
        let fat_secs = 4usize;
        let first_data = reserved + num_fats * fat_secs;
        let total_clusters = 32usize;
        let total_secs = first_data + total_clusters;
        let mut img = vec![0u8; total_secs * bps];

        img[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
        img[3..11].copy_from_slice(b"MSDOS5.0");
        img[11..13].copy_from_slice(&(bps as u16).to_le_bytes());
        img[13] = 1;
        img[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
        img[16] = num_fats as u8;
        img[32..36].copy_from_slice(&(total_secs as u32).to_le_bytes());
        img[36..40].copy_from_slice(&(fat_secs as u32).to_le_bytes());
        img[44..48].copy_from_slice(&2u32.to_le_bytes());
        img[48..50].copy_from_slice(&1u16.to_le_bytes());
        img[71..82].copy_from_slice(label);
        img[510] = 0x55;
        img[511] = 0xAA;

        let fsi = bps;
        img[fsi..fsi + 4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        img[fsi + 484..fsi + 488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        img[fsi + 488..fsi + 492].copy_from_slice(&20u32.to_le_bytes());
        img[fsi + 508..fsi + 512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());

        for f in 0..num_fats {
            let fat_base = (reserved + f * fat_secs) * bps;
            img[fat_base..fat_base + 4].copy_from_slice(&0x0FFF_FFF8u32.to_le_bytes());
            img[fat_base + 4..fat_base + 8].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
            img[fat_base + 8..fat_base + 12].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
            img[fat_base + 12..fat_base + 16].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
        }

        let root_off = first_data * bps;
        img[root_off..root_off + 11].copy_from_slice(label);
        img[root_off + 11] = 0x08;
        if with_ferrum_txt {
            let e = root_off + 32;
            img[e..e + 11].copy_from_slice(b"FERRUM  TXT");
            img[e + 11] = 0x20;
            img[e + 26..e + 28].copy_from_slice(&3u16.to_le_bytes());
            img[e + 28..e + 32].copy_from_slice(&8u32.to_le_bytes());
            let txt_off = (first_data + 1) * bps;
            img[txt_off..txt_off + 8].copy_from_slice(b"FerrumOS");
        }
        img
    }

    fn build_exfat(label: &str) -> Vec<u8> {
        let mut data = vec![0u8; 2048 * 512];
        let mut flushes = 0usize;
        let mut io = MemPartIo {
            data: &mut data,
            read_only: false,
            flushes: &mut flushes,
        };
        format_exfat_and_skeleton(&mut io, 2048, label, Some(4096), false, 0x1122_3344)
            .expect("exFAT test image format");
        data
    }

    fn make_part_wire_with_guid(
        slot: u16,
        gen: u16,
        part_idx: u16,
        flags: u16,
        first_lba: u64,
        blocks: u64,
        dev_name: &str,
        part_name: &str,
        unique_guid: [u8; 16],
    ) -> StoragePartWire {
        StoragePartWire {
            disk_slot: slot,
            disk_gen: gen,
            part_idx,
            flags,
            logical_block_size: 512,
            _pad: 0,
            first_lba,
            last_lba: first_lba + blocks - 1,
            dev_name: copy_fixed_str::<16>(dev_name),
            part_name: copy_fixed_str::<16>(part_name),
            unique_guid,
        }
    }

    fn make_part_wire(
        slot: u16,
        gen: u16,
        part_idx: u16,
        flags: u16,
        first_lba: u64,
        blocks: u64,
        dev_name: &str,
        part_name: &str,
    ) -> StoragePartWire {
        make_part_wire_with_guid(
            slot, gen, part_idx, flags, first_lba, blocks, dev_name, part_name, [0u8; 16],
        )
    }

    #[test]
    fn unmount_disk_ids_syncs_rw_mounts_and_preserves_other_disks() {
        let mut backend = MockBackend::new();
        let usb_esp = make_part_wire(
            0,
            1,
            0,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "usb0p1",
            "EFI-SYS",
        );
        let usb_data = make_part_wire(
            0,
            1,
            1,
            PART_FLAG_REMOVABLE | PART_FLAG_RW_ALLOWED,
            4096,
            2048,
            "usb0p2",
            "FERRUM-DATA",
        );
        let sata_data = make_part_wire(
            1,
            1,
            0,
            PART_FLAG_RW_ALLOWED | PART_FLAG_IS_FERRUM_TEST,
            2048,
            2048,
            "sata0p3",
            "FERRUM-TEST",
        );
        backend.add_part(usb_esp, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(usb_data, build_exfat("FERRUM-DATA"));
        backend.add_part(sata_data, build_exfat("FERRUM-SATA"));

        let mut vfs = VfsServerState::new();
        let (_, cnt) = vfs.mount_boot_esp_with(true, &mut backend);
        assert_eq!(cnt, 2);
        vfs.mount_by_dev_spec_with(
            "sata0p3",
            "/mnt/sata",
            Some(MountMode::ReadWrite),
            &mut backend,
        )
        .expect("manual sata mount");
        assert_eq!(vfs.mounts.len(), 3);

        let usb_id = usb_esp.pack_disk_id();
        let sata_id = sata_data.pack_disk_id();
        // Dirty-Block im exFAT-Cache ohne expliziten sync erzeugen, um echten Flush zu testen.
        let rw_entry = vfs
            .mounts
            .iter_mut()
            .find(|m| m.mountpoint == "/mnt/data")
            .expect("/mnt/data mounted");
        let part_copy = rw_entry.part;
        let vol_ref = &mut rw_entry.volume;
        backend
            .with_io(part_copy, false, |io| {
                vol_ref.write_file("/dirty.txt", b"pending-sync", io)
            })
            .expect("dirty write into cache");

        backend.io_calls.clear();
        let removed = vfs.unmount_disk_ids_with(&[usb_id], &mut backend);
        assert_eq!(removed, 2);
        assert_eq!(vfs.mounts.len(), 1);
        assert_eq!(vfs.mounts[0].mountpoint, "/mnt/sata");
        assert!(
            backend.saw_rw_sync_call(usb_id, 1),
            "RW-Mount usb0p2 muss vor Unmount best-effort gesynct werden"
        );
        assert!(
            backend
                .parts
                .iter()
                .find(|p| p.wire.pack_disk_id() == usb_id && p.wire.part_idx == 1)
                .is_some_and(|p| p.flushes > 0),
            "Dirty-Sektoren auf RW-Mount usb0p2 müssen beim Detach geflusht werden"
        );
        assert!(!backend.saw_rw_sync_call(usb_id, 0));
        assert!(!backend.saw_rw_sync_call(sata_id, 0));
    }

    #[test]
    fn non_destructive_automount_reports_error_when_boot_usb_is_unplugged_and_keeps_manual_mounts()
    {
        let mut backend = MockBackend::new();
        let usb_esp = make_part_wire(
            0,
            1,
            0,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "usb0p1",
            "EFI-SYS",
        );
        let sata_data = make_part_wire(
            1,
            1,
            0,
            PART_FLAG_RW_ALLOWED | PART_FLAG_IS_FERRUM_TEST,
            2048,
            2048,
            "sata0p3",
            "FERRUM-TEST",
        );
        backend.add_part(usb_esp, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(sata_data, build_exfat("FERRUM-SATA"));

        let mut vfs = VfsServerState::new();
        let (_, cnt) = vfs.mount_boot_esp_with(true, &mut backend);
        assert_eq!(cnt, 1);
        vfs.mount_by_dev_spec_with(
            "sata0p3",
            "/mnt/sata",
            Some(MountMode::ReadWrite),
            &mut backend,
        )
        .expect("manual mount");

        // USB-Stick physisch abgezogen (nicht neu gebunden): /boot/efi fehlt dauerhaft.
        let usb_id = usb_esp.pack_disk_id();
        backend.parts.retain(|p| p.wire.pack_disk_id() != usb_id);
        let removed = vfs.unmount_disk_ids_with(&[usb_id], &mut backend);
        assert_eq!(removed, 1);

        let (log, total) = vfs.mount_boot_esp_with(false, &mut backend);
        assert!(log.contains("[FS-ERR] automount /boot/efi failed"));
        assert_eq!(total, 1);
        assert_eq!(vfs.mounts[0].mountpoint, "/mnt/sata");
    }

    #[test]
    fn non_destructive_automount_restores_boot_mounts_after_usb_rebind_and_keeps_manual_mounts() {
        let mut backend = MockBackend::new();
        let usb_esp_old = make_part_wire(
            0,
            1,
            0,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "usb0p1",
            "EFI-SYS",
        );
        let usb_data_old = make_part_wire(
            0,
            1,
            1,
            PART_FLAG_REMOVABLE | PART_FLAG_RW_ALLOWED,
            4096,
            2048,
            "usb0p2",
            "FERRUM-DATA",
        );
        let sata_data = make_part_wire(
            1,
            1,
            0,
            PART_FLAG_RW_ALLOWED | PART_FLAG_IS_FERRUM_TEST,
            2048,
            2048,
            "sata0p3",
            "FERRUM-TEST",
        );
        backend.add_part(usb_esp_old, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(usb_data_old, build_exfat("FERRUM-DATA"));
        backend.add_part(sata_data, build_exfat("FERRUM-SATA"));

        let mut vfs = VfsServerState::new();
        let (_, cnt) = vfs.mount_boot_esp_with(true, &mut backend);
        assert_eq!(cnt, 2);
        vfs.mount_by_dev_spec_with(
            "sata0p3",
            "/mnt/sata",
            Some(MountMode::ReadWrite),
            &mut backend,
        )
        .expect("manual mount");

        // Simuliere OP_BLK_REBIND_USB: alte DiskId abgezogen, usb0 mit neuer slot/gen neu gebunden.
        let old_id = usb_esp_old.pack_disk_id();
        backend.parts.retain(|p| p.wire.pack_disk_id() != old_id);
        let usb_esp_new = make_part_wire(
            2,
            2,
            0,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "usb0p1",
            "EFI-SYS",
        );
        let usb_data_new = make_part_wire(
            2,
            2,
            1,
            PART_FLAG_REMOVABLE | PART_FLAG_RW_ALLOWED,
            4096,
            2048,
            "usb0p2",
            "FERRUM-DATA",
        );
        backend.add_part(usb_esp_new, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(usb_data_new, build_exfat("FERRUM-DATA"));

        let removed = vfs.unmount_disk_ids_with(&[old_id], &mut backend);
        assert_eq!(removed, 2);
        assert_eq!(vfs.mounts.len(), 1);

        let (log, total) = vfs.mount_boot_esp_with(false, &mut backend);
        assert_eq!(total, 3);
        assert!(log.contains("[FS] /boot/efi -> usb0p1"));
        assert!(log.contains("[FS] /mnt/data -> usb0p2"));
        assert!(vfs.mounts.iter().any(|m| m.mountpoint == "/mnt/sata"));
        assert_eq!(
            vfs.mounts
                .iter()
                .find(|m| m.mountpoint == "/boot/efi")
                .map(|m| m.part.pack_disk_id()),
            Some(usb_esp_new.pack_disk_id())
        );

        // Erneuter Aufruf bei bereits vorhandenen Boot-Mounts ist ein stiller No-Op.
        let (noop_log, total_again) = vfs.mount_boot_esp_with(false, &mut backend);
        assert!(noop_log.is_empty());
        assert_eq!(total_again, 3);

        // Destruktiver Aufruf (clear_existing = true) verwirft manuelle Mounts wie beim Respawn.
        let (_, reset_cnt) = vfs.mount_boot_esp_with(true, &mut backend);
        assert_eq!(reset_cnt, 2);
        assert!(!vfs.mounts.iter().any(|m| m.mountpoint == "/mnt/sata"));
    }

    #[test]
    fn non_destructive_automount_is_noop_when_ssd_boot_and_secondary_usb_unplugged() {
        let mut backend = MockBackend::new();
        let ssd_esp = make_part_wire(
            0,
            1,
            0,
            PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "sata0p1",
            "EFI-SYS",
        );
        let ssd_root = make_part_wire(
            0,
            1,
            1,
            PART_FLAG_RW_ALLOWED,
            4096,
            2048,
            "sata0p2",
            "FerrumOS",
        );
        let usb_stick = make_part_wire(
            1,
            1,
            0,
            PART_FLAG_REMOVABLE | PART_FLAG_RW_ALLOWED,
            2048,
            2048,
            "usb0p1",
            "USB-DATA",
        );
        backend.add_part(ssd_esp, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(ssd_root, build_exfat("FerrumOS"));
        backend.add_part(usb_stick, build_exfat("USB-DATA"));

        let mut vfs = VfsServerState::new();
        let (_, cnt) = vfs.mount_boot_esp_with(true, &mut backend);
        assert_eq!(cnt, 2);
        vfs.mount_by_dev_spec_with(
            "usb0p1",
            "/mnt/usb",
            Some(MountMode::ReadWrite),
            &mut backend,
        )
        .expect("mount usb");

        let removed = vfs.unmount_disk_ids_with(&[usb_stick.pack_disk_id()], &mut backend);
        assert_eq!(removed, 1);

        let (log, total) = vfs.mount_boot_esp_with(false, &mut backend);
        assert!(
            log.is_empty(),
            "erwartet leeres Log ohne Fehler, war: {log}"
        );
        assert_eq!(total, 2);
        assert!(vfs.mounts.iter().any(|m| m.mountpoint == "/boot/efi"));
        assert!(vfs.mounts.iter().any(|m| m.mountpoint == "/"));
    }

    #[test]
    fn multi_image_stick_mounts_exact_boot_guid_and_shared_exfat_and_survives_respawn() {
        let mut backend = MockBackend::new();
        let p1_guid = [0x11; 16];
        let p2_guid = [0x22; 16];
        let p3_guid = [0x33; 16];
        let mac_esp_guid = [0x44; 16];

        let p1 = make_part_wire_with_guid(
            0,
            1,
            0,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "usb0p1",
            "Ferrum-v0.1.0",
            p1_guid,
        );
        let p2 = make_part_wire_with_guid(
            0,
            1,
            1,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            129_024,
            44,
            "usb0p2",
            "Ferrum-v0.14.0",
            p2_guid,
        );
        let p3 = make_part_wire_with_guid(
            0,
            1,
            2,
            PART_FLAG_REMOVABLE | PART_FLAG_RW_ALLOWED | PART_FLAG_IS_FERRUM_TEST,
            256_000,
            2048,
            "usb0p3",
            "FERRUM-TEST",
            p3_guid,
        );
        // Interne macOS-ESP darf ohne GUID-Match niemals ausgewählt werden.
        let mac_esp = make_part_wire_with_guid(
            1,
            1,
            0,
            PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "sata0p1",
            "EFI System",
            mac_esp_guid,
        );

        backend.add_part(p1, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(p2, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(p3, build_exfat("FERRUM-DATA"));
        backend.add_part(mac_esp, build_minimal_fat32(b"EFI        ", false));

        // 1. Gezielter Boot von Partition 2 (GUID + Start-LBA)
        let req_p2 = VfsAutomountReq {
            clear_existing: true,
            boot_part_guid: Some(p2_guid),
            boot_part_start_lba: Some(129_024),
        };
        let mut vfs = VfsServerState::new();
        let (log, cnt) = vfs.mount_boot_esp_with_req_backend(req_p2, &mut backend);
        assert_eq!(cnt, 2);
        assert!(log.contains("[FS] /boot/efi -> usb0p2"), "log={log}");
        assert!(log.contains("match=guid+lba"), "log={log}");
        assert!(log.contains("[FS] /mnt/data -> usb0p3"), "log={log}");
        assert_eq!(
            vfs.mounts
                .iter()
                .find(|m| m.mountpoint == "/boot/efi")
                .map(|m| (m.device_name.as_str(), m.mode)),
            Some(("usb0p2", MountMode::ReadOnly))
        );
        assert_eq!(
            vfs.mounts
                .iter()
                .find(|m| m.mountpoint == "/mnt/data")
                .map(|m| (m.device_name.as_str(), m.mode)),
            Some(("usb0p3", MountMode::ReadWrite))
        );

        // 2. Schreib-/Leseprobe auf gemeinsamem /mnt/data (rw)
        let mut rw_buf = [0u8; 8];
        let rw_entry = vfs
            .mounts
            .iter_mut()
            .find(|m| m.mountpoint == "/mnt/data")
            .unwrap();
        let rw_part = rw_entry.part;
        backend
            .with_io(rw_part, false, |io| {
                rw_entry.volume.write_file("/shared.txt", b"multi-ok", io)?;
                rw_entry
                    .volume
                    .read_file_range("/shared.txt", 0, &mut rw_buf, io)
            })
            .expect("write/read on /mnt/data");
        assert_eq!(&rw_buf, b"multi-ok");

        // 3. Simulierter `drvkill storage`-Respawn (clear_existing=true mit gleichem GUID-Hint)
        let (respawn_log, respawn_cnt) = vfs.mount_boot_esp_with_req_backend(req_p2, &mut backend);
        assert_eq!(respawn_cnt, 2);
        assert!(
            respawn_log.contains("[FS] /boot/efi -> usb0p2"),
            "respawn={respawn_log}"
        );
        assert!(
            respawn_log.contains("[FS] /mnt/data -> usb0p3"),
            "respawn={respawn_log}"
        );

        // 4. Ohne GUID (Single-Image-Stick-Fallback) greift weiterhin p1 (`RemovableFerrumOs`) und
        //    macOS-ESP bleibt ausgeschlossen.
        let (fallback_log, fb_cnt) = vfs.mount_boot_esp_with(true, &mut backend);
        assert_eq!(fb_cnt, 2);
        assert!(
            fallback_log.contains("[FS] /boot/efi -> usb0p1"),
            "fb={fallback_log}"
        );
        assert!(fallback_log.contains("match=tier"), "fb={fallback_log}");
    }

    #[test]
    fn cloned_guid_uses_start_lba_tie_breaker_and_no_guid_uses_lba_fallback() {
        let mut backend = MockBackend::new();
        let shared_guid = [0x77; 16];
        let p1 = make_part_wire_with_guid(
            0,
            1,
            0,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            2048,
            44,
            "usb0p1",
            "Ferrum-A",
            shared_guid,
        );
        let p2 = make_part_wire_with_guid(
            0,
            1,
            1,
            PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            129_024,
            44,
            "usb0p2",
            "Ferrum-B",
            shared_guid,
        );
        backend.add_part(p1, build_minimal_fat32(b"FERRUMOS   ", true));
        backend.add_part(p2, build_minimal_fat32(b"FERRUMOS   ", true));

        let mut vfs = VfsServerState::new();
        // Geklonte GUIDs: Start-LBA 129_024 entscheidet eindeutig zugunsten usb0p2.
        let (log_cloned, _) = vfs.mount_boot_esp_with_req_backend(
            VfsAutomountReq {
                clear_existing: true,
                boot_part_guid: Some(shared_guid),
                boot_part_start_lba: Some(129_024),
            },
            &mut backend,
        );
        assert!(
            log_cloned.contains("[FS] /boot/efi -> usb0p2"),
            "log={log_cloned}"
        );
        assert!(log_cloned.contains("match=guid+lba"), "log={log_cloned}");

        // Fehlende GUID (Apple-EFI-Fallback): Start-LBA 129_024 bricht Gleichstand zwischen
        // zwei `RemovableFerrumOs`-Partitionen zugunsten usb0p2.
        let (log_lba, _) = vfs.mount_boot_esp_with_req_backend(
            VfsAutomountReq {
                clear_existing: true,
                boot_part_guid: None,
                boot_part_start_lba: Some(129_024),
            },
            &mut backend,
        );
        assert!(
            log_lba.contains("[FS] /boot/efi -> usb0p2"),
            "log={log_lba}"
        );
        assert!(log_lba.contains("match=lba"), "log={log_lba}");
    }
}
