//! Zustandsautomat `VfsServerState`: Mount-Tabelle, Auto-Mount und Datei-/Verzeichnisoperationen.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::drv_ipc::{
    StoragePartWire, PART_FLAG_IS_ESP, PART_FLAG_IS_FERRUM_TEST, PART_FLAG_IS_PROTECTED,
    PART_FLAG_REMOVABLE, PART_FLAG_RW_ALLOWED,
};
use ferrum_common::uabi::copy_fixed_str;
use ferrum_common::uabi_wire::VfsMountWire;
use ferrum_hal_fs::{
    probe_and_mount, FsDirEntry, FsError, FsKind, FsNodeKind, FsVolumeStats, MountedVolume,
};

use crate::mount::{classify_esp_candidate, EspMatchTier, MountEntry, MountMode, MAX_MOUNTS};
use crate::storage_io::{query_storage_parts, unlock_storage_part_rw, StorageIpcPartitionIo};
use ferrum_vfs_server::path::{
    immediate_virtual_child, resolve_canonical_path, strip_mount_prefix,
};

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

    fn adopt_mounted_volume(
        &mut self,
        mountpoint: &str,
        part: StoragePartWire,
        requested_mode: Option<MountMode>,
        mut volume: MountedVolume,
        pre_stats: Option<FsVolumeStats>,
        peer_shm_ptr: *mut u8,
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
            None => {
                let mut io = StorageIpcPartitionIo {
                    peer_shm_ptr,
                    part,
                    read_only: actual_mode == MountMode::ReadOnly,
                };
                volume.stats(&mut io)?
            }
        };

        if actual_mode == MountMode::ReadWrite {
            unlock_storage_part_rw(&part, false)?;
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
        let parts = query_storage_parts(peer_shm_ptr);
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
        let mut io = StorageIpcPartitionIo {
            peer_shm_ptr,
            part,
            read_only: probe_ro,
        };
        let vol = probe_and_mount(&mut io, probe_ro)?;
        let (stats, actual_mode) =
            self.adopt_mounted_volume(&mp, part, requested_mode, vol, None, peer_shm_ptr)?;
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

    pub fn auto_mount_boot_esp(&mut self, peer_shm_ptr: *mut u8) -> (String, usize) {
        let mut log = String::new();
        // Bestehende Auto-Mounts bei Re-Init (z. B. nach `drvkill storage`/`drvkill usb`) sauber erneuern.
        self.mounts.clear();

        let parts = query_storage_parts(peer_shm_ptr);
        let mut disk_ids: Vec<u32> = Vec::new();
        for p in &parts {
            let did = p.pack_disk_id();
            if !disk_ids.contains(&did) {
                disk_ids.push(did);
            }
        }

        let mut best: Option<(
            EspMatchTier,
            StoragePartWire,
            FsVolumeStats,
            u64,
            MountedVolume,
        )> = None;

        for &part in &parts {
            let is_esp_or_data =
                (part.flags & PART_FLAG_IS_ESP) != 0 || (part.flags & PART_FLAG_IS_PROTECTED) == 0;
            if !is_esp_or_data {
                continue;
            }
            let removable = (part.flags & PART_FLAG_REMOVABLE) != 0;
            let mut io = StorageIpcPartitionIo {
                peer_shm_ptr,
                part,
                read_only: true,
            };
            let Ok(mut vol) = probe_and_mount(&mut io, true) else {
                continue;
            };
            if vol.as_fs() != FsKind::Fat32 {
                continue;
            }
            let stats = vol.stats(&mut io).unwrap_or_else(|_| FsVolumeStats {
                kind: FsKind::Fat32,
                label: String::new(),
                logical_block_size: 512,
                cluster_size_bytes: 512,
                total_clusters: 0,
                free_clusters: None,
            });
            let has_ferrum_marker = vol.stat_path("/FERRUM.TXT", &mut io).is_ok()
                || vol.stat_path("/EFI/FerrumOS", &mut io).is_ok();
            let has_efi_bin = vol.stat_path("/EFI/BOOT/BOOTX64.EFI", &mut io).is_ok()
                || vol.stat_path("/EFI/BOOT/BOOTIA32.EFI", &mut io).is_ok();

            if let Some(tier) =
                classify_esp_candidate(removable, &stats.label, has_ferrum_marker, has_efi_bin)
            {
                let size_mib = part
                    .block_count()
                    .saturating_mul(part.logical_block_size as u64)
                    / (1024 * 1024);
                let replace = best.as_ref().is_none_or(|(bt, _, _, _, _)| tier > *bt);
                if replace {
                    best = Some((tier, part, stats, size_mib, vol));
                }
            }
        }

        let Some((_, boot_part, boot_stats, size_mib, boot_vol)) = best else {
            let _ = writeln!(
                log,
                "[FS-ERR] automount /boot/efi failed: no FERRUMOS FAT32 ESP found ({} disk(s) scanned)",
                disk_ids.len()
            );
            return (log, 0);
        };

        let dev_name = String::from(boot_part.dev_name_str());
        let boot_label = boot_stats.label.clone();
        match self.adopt_mounted_volume(
            "/boot/efi",
            boot_part,
            Some(MountMode::ReadOnly),
            boot_vol,
            Some(boot_stats),
            peer_shm_ptr,
        ) {
            Ok((stats, _)) => {
                let _ = writeln!(
                    log,
                    "[FS] /boot/efi -> {} ({} '{}', {} MiB, ro)",
                    dev_name,
                    stats.kind.as_str(),
                    if boot_label.is_empty() {
                        stats.label.as_str()
                    } else {
                        boot_label.as_str()
                    },
                    size_mib
                );
            }
            Err(e) => {
                let _ = writeln!(
                    log,
                    "[FS-ERR] automount /boot/efi ({}) failed: {}",
                    dev_name,
                    e.as_str()
                );
                return (log, 0);
            }
        }

        // Bonus: zweite exFAT-Datenpartition auf demselben Boot-Stick unter `/mnt/data` einhängen.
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
            let dmib = dpart
                .block_count()
                .saturating_mul(dpart.logical_block_size as u64)
                / (1024 * 1024);
            let probed = {
                let mut io = StorageIpcPartitionIo {
                    peer_shm_ptr,
                    part: dpart,
                    read_only: true,
                };
                match probe_and_mount(&mut io, true) {
                    Ok(mut v) if v.as_fs() == FsKind::ExFat => {
                        let pre_stats = v.stats(&mut io).ok();
                        Some((v, pre_stats))
                    }
                    _ => None,
                }
            };
            if let Some((vol, pre_stats)) = probed {
                let dname = String::from(dpart.dev_name_str());
                let is_ferrum_root = pre_stats
                    .as_ref()
                    .is_some_and(|s| s.label.eq_ignore_ascii_case("FerrumOS"));
                let target_mp = if is_ferrum_root { "/" } else { "/mnt/data" };
                if let Ok((stats, actual_mode)) =
                    self.adopt_mounted_volume(target_mp, dpart, None, vol, pre_stats, peer_shm_ptr)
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
