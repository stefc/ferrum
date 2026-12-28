//! Virtuelles Dateisystem (`VfsState`), Mount-Tabelle & Auto-Mount der Boot-ESP (`/boot/efi`).
//!
//! Architektur (`Option A`, Milestone 9):
//! - `FAT32`: strikt Read-Only (`/boot/efi`).
//! - `exFAT`: primäres Read/Write-Dateisystem (`/mnt/*`), hart gekoppelt an `WriteProtectPolicy`.

pub mod path;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub mod automount;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
mod active {
    use alloc::string::String;
    use alloc::vec::Vec;

    use ferrum_common::HalPlatform;
    use ferrum_hal::fs::{
        probe_and_mount, FsDirEntry, FsError, FsKind, FsNodeKind, FsVolumeStats, MountedVolume,
        PartitionIo,
    };
    use ferrum_hal::storage::{GptPartitionKind, WriteGuardMode, WriteProtectPolicy};

    use crate::drivers::storage::{
        flush_disk, read_partition_blocks, write_partition_blocks, BlockSubsystem, DiskId,
        PartitionRef, RegisteredBlockDisk,
    };
    use crate::drivers::usb::UsbSubsystem;

    use super::path::{immediate_virtual_child, resolve_canonical_path, strip_mount_prefix};

    /// Maximale gleichzeitige Mounts im Kernel.
    pub const MAX_MOUNTS: usize = 8;

    /// Zugriffsmodus eines gemounteten Dateisystems.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    /// Gebündelte Parameter für [`VfsState::mount_partition`] (vermeidet `too_many_arguments`).
    pub struct MountRequest<'a> {
        pub mountpoint: &'a str,
        pub device_name: &'a str,
        pub pref: PartitionRef,
        pub requested_mode: Option<MountMode>,
    }

    /// Gebündelte Parameter für [`VfsState::adopt_mounted_volume`] (deduplizierter Auto-Mount).
    pub struct AdoptMountRequest<'a> {
        pub mountpoint: &'a str,
        pub device_name: &'a str,
        pub pref: PartitionRef,
        pub requested_mode: Option<MountMode>,
        pub volume: MountedVolume,
        pub pre_stats: Option<FsVolumeStats>,
    }

    /// Adapter, der `ferrum_hal_fs::PartitionIo` über `BlockSubsystem` + `WriteProtectPolicy` abbildet.
    pub struct KernelPartitionIo<'a> {
        pub disks: &'a mut [RegisteredBlockDisk],
        pub usb: &'a mut UsbSubsystem,
        pub plat: &'a mut dyn HalPlatform,
        pub pref: PartitionRef,
        pub read_only: bool,
    }

    impl PartitionIo for KernelPartitionIo<'_> {
        fn logical_block_size(&self) -> u32 {
            self.pref.logical_block_size
        }

        fn total_blocks(&self) -> u64 {
            self.pref.block_count()
        }

        fn read_only(&self) -> bool {
            self.read_only
        }

        fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
            read_partition_blocks(self.disks, self.usb, self.pref, rel_lba, buf, self.plat)
                .map_err(FsError::Io)
        }

        fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError> {
            if self.read_only {
                return Err(FsError::ReadOnlyMount);
            }
            write_partition_blocks(self.disks, self.usb, self.pref, rel_lba, buf, self.plat)
                .map_err(FsError::Io)
        }

        fn flush(&mut self) -> Result<(), FsError> {
            flush_disk(self.disks, self.usb, self.pref.disk_id, self.plat).map_err(FsError::Io)
        }
    }

    /// Ein aktiver Mount-Eintrag im Kernel-`VfsState`.
    pub struct MountEntry {
        pub mountpoint: String,
        pub device_name: String,
        pub pref: PartitionRef,
        pub mode: MountMode,
        pub fs_kind: FsKind,
        pub label: String,
        pub volume: MountedVolume,
    }

    /// Heap-haltender VFS-Zustand inkl. aktuellem Arbeitsverzeichnis (`cwd`).
    pub struct VfsState {
        pub mounts: Vec<MountEntry>,
        cwd: String,
        prev_cwd: String,
    }

    impl VfsState {
        pub fn new() -> Self {
            Self {
                mounts: Vec::new(),
                cwd: String::from("/"),
                prev_cwd: String::from("/"),
            }
        }

        pub fn cwd(&self) -> &str {
            &self.cwd
        }

        pub fn prev_cwd(&self) -> &str {
            &self.prev_cwd
        }

        pub fn set_cwd(&mut self, canonical: String) {
            if canonical != self.cwd {
                self.prev_cwd = core::mem::replace(&mut self.cwd, canonical);
            }
        }

        /// Prüft, ob `candidate` weiterhin erreichbar ist; sonst Fallback `"/"`.
        pub fn ensure_valid_cwd(&self, candidate: &str) -> String {
            let norm = resolve_canonical_path("/", candidate);
            if self.is_virtual_dir(&norm) || self.find_mount_idx(&norm).is_some() {
                norm
            } else {
                String::from("/")
            }
        }

        pub fn resolve(&self, input: &str) -> String {
            resolve_canonical_path(&self.cwd, input)
        }

        /// Longest-Prefix-Match auf einen aktiven Mountpoint.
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

        /// Prüft, ob ein kanonischer Pfad ein synthetisches Verzeichnis (`/`, `/boot`, `/mnt`) ist.
        pub fn is_virtual_dir(&self, canonical: &str) -> bool {
            if canonical == "/" || canonical == "/boot" || canonical == "/mnt" {
                return true;
            }
            self.mounts
                .iter()
                .any(|m| immediate_virtual_child(canonical, &m.mountpoint).is_some())
        }

        /// Hängt eine Partition anhand einer [`MountRequest`] ein.
        ///
        /// Bei `requested_mode == None` wird `exFAT` standardmäßig `rw` gemountet
        /// (sofern `WriteProtectPolicy` es erlaubt), `FAT32` und geschützte Partitionen
        /// bleiben strikt `ro`.
        pub fn mount_partition(
            &mut self,
            req: MountRequest<'_>,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<(FsVolumeStats, MountMode), FsError> {
            let mp = resolve_canonical_path("/", req.mountpoint);
            if mp == "/" || self.mounts.iter().any(|m| m.mountpoint == mp) {
                return Err(FsError::AlreadyExists);
            }
            if self.mounts.len() >= MAX_MOUNTS {
                return Err(FsError::DiskFull);
            }
            let disk_idx = storage
                .disks
                .iter()
                .position(|d| d.id == req.pref.disk_id)
                .ok_or(FsError::NotFound)?;

            let rw_allowed = {
                let d = &storage.disks[disk_idx];
                let p = &d.layout.partitions[req.pref.part_idx];
                let is_ferrum_test =
                    p.kind == GptPartitionKind::FerrumTest || p.name_str() == "FERRUM-TEST";
                mp != "/boot/efi"
                    && !WriteProtectPolicy::is_protected_partition_kind(p.kind)
                    && (d.info.removable || is_ferrum_test)
            };

            if req.requested_mode == Some(MountMode::ReadWrite) && !rw_allowed {
                return Err(FsError::WriteProtected);
            }

            let probe_ro = req.requested_mode != Some(MountMode::ReadWrite);
            let mut volume = {
                let mut io = KernelPartitionIo {
                    disks: &mut storage.disks,
                    usb,
                    plat,
                    pref: req.pref,
                    read_only: probe_ro,
                };
                probe_and_mount(&mut io, probe_ro)?
            };
            let fs_kind = volume.as_fs();
            if req.requested_mode == Some(MountMode::ReadWrite) && fs_kind == FsKind::Fat32 {
                return Err(FsError::ReadOnlyFilesystem);
            }

            let actual_mode = match req.requested_mode {
                Some(m) => m,
                None if fs_kind == FsKind::ExFat && rw_allowed => MountMode::ReadWrite,
                None => MountMode::ReadOnly,
            };

            if probe_ro && actual_mode == MountMode::ReadWrite {
                let mut io = KernelPartitionIo {
                    disks: &mut storage.disks,
                    usb,
                    plat,
                    pref: req.pref,
                    read_only: false,
                };
                volume = probe_and_mount(&mut io, false)?;
            }

            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref: req.pref,
                read_only: actual_mode == MountMode::ReadOnly,
            };
            let stats = volume.stats(&mut io)?;

            if actual_mode == MountMode::ReadWrite {
                let d = &mut storage.disks[disk_idx];
                d.write_mode = WriteGuardMode::TestRangeUnlocked {
                    start_lba: req.pref.first_lba,
                    end_lba_inclusive: req.pref.last_lba,
                };
            }

            self.mounts.push(MountEntry {
                mountpoint: mp,
                device_name: String::from(req.device_name),
                pref: req.pref,
                mode: actual_mode,
                fs_kind,
                label: stats.label.clone(),
                volume,
            });
            Ok((stats, actual_mode))
        }

        /// Übernimmt ein bereits geprobtes [`MountedVolume`] ohne zweiten Boot-/FAT-/Up-Case-Read
        /// (`[PERF-05]`, deduplizierter Auto-Mount).
        pub fn adopt_mounted_volume(
            &mut self,
            req: AdoptMountRequest<'_>,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<(FsVolumeStats, MountMode), FsError> {
            let mp = resolve_canonical_path("/", req.mountpoint);
            if mp == "/" || self.mounts.iter().any(|m| m.mountpoint == mp) {
                return Err(FsError::AlreadyExists);
            }
            if self.mounts.len() >= MAX_MOUNTS {
                return Err(FsError::DiskFull);
            }
            let disk_idx = storage
                .disks
                .iter()
                .position(|d| d.id == req.pref.disk_id)
                .ok_or(FsError::NotFound)?;

            let rw_allowed = {
                let d = &storage.disks[disk_idx];
                let p = &d.layout.partitions[req.pref.part_idx];
                let is_ferrum_test =
                    p.kind == GptPartitionKind::FerrumTest || p.name_str() == "FERRUM-TEST";
                mp != "/boot/efi"
                    && !WriteProtectPolicy::is_protected_partition_kind(p.kind)
                    && (d.info.removable || is_ferrum_test)
            };

            let mut volume = req.volume;
            let fs_kind = volume.as_fs();
            if req.requested_mode == Some(MountMode::ReadWrite) {
                if !rw_allowed {
                    return Err(FsError::WriteProtected);
                }
                if fs_kind == FsKind::Fat32 {
                    return Err(FsError::ReadOnlyFilesystem);
                }
            }

            let actual_mode = match req.requested_mode {
                Some(m) => m,
                None if fs_kind == FsKind::ExFat && rw_allowed => MountMode::ReadWrite,
                None => MountMode::ReadOnly,
            };
            volume.set_read_only(actual_mode == MountMode::ReadOnly);

            let stats = match req.pre_stats {
                Some(s) => s,
                None => {
                    let mut io = KernelPartitionIo {
                        disks: &mut storage.disks,
                        usb,
                        plat,
                        pref: req.pref,
                        read_only: actual_mode == MountMode::ReadOnly,
                    };
                    volume.stats(&mut io)?
                }
            };

            if actual_mode == MountMode::ReadWrite {
                let d = &mut storage.disks[disk_idx];
                d.write_mode = WriteGuardMode::TestRangeUnlocked {
                    start_lba: req.pref.first_lba,
                    end_lba_inclusive: req.pref.last_lba,
                };
            }

            self.mounts.push(MountEntry {
                mountpoint: mp,
                device_name: String::from(req.device_name),
                pref: req.pref,
                mode: actual_mode,
                fs_kind,
                label: stats.label.clone(),
                volume,
            });
            Ok((stats, actual_mode))
        }

        /// Flusht und entfernt einen Mountpunkt (gesperrt, wenn `cwd` darunter liegt? -> setzt `cwd` auf `/`).
        pub fn unmount(
            &mut self,
            mountpoint: &str,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<(), FsError> {
            let mp = resolve_canonical_path("/", mountpoint);
            let idx = self
                .mounts
                .iter()
                .position(|m| m.mountpoint == mp)
                .ok_or(FsError::NotFound)?;
            let mut entry = self.mounts.remove(idx);
            if entry.mode == MountMode::ReadWrite {
                let mut io = KernelPartitionIo {
                    disks: &mut storage.disks,
                    usb,
                    plat,
                    pref: entry.pref,
                    read_only: false,
                };
                let _ = entry.volume.sync(&mut io);
            }
            if strip_mount_prefix(&self.cwd, &mp).is_some() {
                self.cwd = String::from("/");
            }
            Ok(())
        }

        /// Invalidiert alle Mounts für abgezogene USB-`DiskId`s (`[TD-06]`).
        pub fn unmount_disk_ids(&mut self, detached: &[DiskId]) -> usize {
            let before = self.mounts.len();
            self.mounts.retain(|m| !detached.contains(&m.pref.disk_id));
            if !self.cwd_exists_virtual_or_mounted() {
                self.cwd = String::from("/");
            }
            before - self.mounts.len()
        }

        fn cwd_exists_virtual_or_mounted(&self) -> bool {
            self.is_virtual_dir(&self.cwd) || self.find_mount_idx(&self.cwd).is_some()
        }

        /// Flusht alle schmutzigen `SectorCache`-Blöcke aller `rw`-Mounts (`[TD-07]`).
        pub fn sync_all(
            &mut self,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) {
            for m in &mut self.mounts {
                if m.mode == MountMode::ReadWrite {
                    let mut io = KernelPartitionIo {
                        disks: &mut storage.disks,
                        usb,
                        plat,
                        pref: m.pref,
                        read_only: false,
                    };
                    let _ = m.volume.sync(&mut io);
                }
            }
        }

        pub fn stat_path(
            &mut self,
            canonical: &str,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<FsDirEntry, FsError> {
            if let Some((idx, sub)) = self.find_mount_idx(canonical) {
                let m = &mut self.mounts[idx];
                let mut io = KernelPartitionIo {
                    disks: &mut storage.disks,
                    usb,
                    plat,
                    pref: m.pref,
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
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
            out: &mut Vec<FsDirEntry>,
        ) -> Result<(), FsError> {
            out.clear();
            if let Some((idx, sub)) = self.find_mount_idx(canonical) {
                let m = &mut self.mounts[idx];
                let mut io = KernelPartitionIo {
                    disks: &mut storage.disks,
                    usb,
                    plat,
                    pref: m.pref,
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
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<usize, FsError> {
            let (idx, sub) = self.find_mount_idx(canonical).ok_or(FsError::NotFound)?;
            let m = &mut self.mounts[idx];
            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref: m.pref,
                read_only: m.mode == MountMode::ReadOnly,
            };
            m.volume.read_file_range(sub, offset, buf, &mut io)
        }

        pub fn write_file(
            &mut self,
            canonical: &str,
            data: &[u8],
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<(), FsError> {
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
            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref: m.pref,
                read_only: false,
            };
            m.volume.write_file(sub, data, &mut io)?;
            m.volume.sync(&mut io)
        }

        pub fn create_dir(
            &mut self,
            canonical: &str,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<(), FsError> {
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
            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref: m.pref,
                read_only: false,
            };
            m.volume.create_dir(sub, &mut io)?;
            m.volume.sync(&mut io)
        }

        pub fn remove_file(
            &mut self,
            canonical: &str,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<(), FsError> {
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
            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref: m.pref,
                read_only: false,
            };
            m.volume.remove_file(sub, &mut io)?;
            m.volume.sync(&mut io)
        }

        pub fn remove_dir(
            &mut self,
            canonical: &str,
            storage: &mut BlockSubsystem,
            usb: &mut UsbSubsystem,
            plat: &mut dyn HalPlatform,
        ) -> Result<(), FsError> {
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
            let mut io = KernelPartitionIo {
                disks: &mut storage.disks,
                usb,
                plat,
                pref: m.pref,
                read_only: false,
            };
            m.volume.remove_dir(sub, &mut io)?;
            m.volume.sync(&mut io)
        }
    }

    impl Default for VfsState {
        fn default() -> Self {
            Self::new()
        }
    }
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub use active::{AdoptMountRequest, KernelPartitionIo, MountMode, MountRequest, VfsState};
#[cfg(all(
    test,
    any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )
))]
pub use active::{MountEntry, MAX_MOUNTS};
