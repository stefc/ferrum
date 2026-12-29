//! Ed25519-signierter hardwarefreier Ring-3-Dateisystem-Server `vfs-server.elf` (Microkernel `Phase B`).
//!
//! Besitzt **`0` Hardware-Capabilities** (kein `DmaPool`, kein `DeviceMmio`, kein `PciDevice`,
//! kein `IrqControl`) und spricht ausschließlich per Ring-3-IPC (`CAP_DRV_PEER_EP` +
//! `CAP_DRV_PEER_SHMEM`) mit `storage-drv.elf`.
//!
//! Betreibt die echten `ferrum-hal-fs`-Dateisysteme:
//! - `FAT32`: strikt Read-Only (`/boot/efi`), `64-KiB`-Extent-Bursts.
//! - `exFAT`: Read/Write (`/mnt/data` / `/mnt/*`), inkl. `FLUSH`-Kette bei `umount`/`sync_all`.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_common::drv_ipc::{
    StoragePartWire, MAX_STORAGE_PART_ENTRIES, OP_BLK_PART_FLUSH, OP_BLK_PART_LIST,
    OP_BLK_PART_READ, OP_BLK_PART_UNLOCK_RW, OP_BLK_PART_WRITE, OP_VFS_SRV_AUTOMOUNT,
    OP_VFS_SRV_CHECK_VALID_PATH, OP_VFS_SRV_COPY_MOVE, OP_VFS_SRV_LIST_MOUNTS, OP_VFS_SRV_MKDIR,
    OP_VFS_SRV_MOUNT, OP_VFS_SRV_READDIR, OP_VFS_SRV_READ_RANGE, OP_VFS_SRV_RM, OP_VFS_SRV_RMDIR,
    OP_VFS_SRV_STAT, OP_VFS_SRV_SYNC_ALL, OP_VFS_SRV_UMOUNT, OP_VFS_SRV_UNMOUNT_DISK_IDS,
    OP_VFS_SRV_WRITE_FILE, PART_FLAG_IS_ESP, PART_FLAG_IS_FERRUM_TEST, PART_FLAG_IS_PROTECTED,
    PART_FLAG_REMOVABLE, PART_FLAG_RW_ALLOWED, VFS_ERR_ALREADY_EXISTS, VFS_ERR_DIR_NOT_EMPTY,
    VFS_ERR_DISK_FULL, VFS_ERR_INVALID_NAME, VFS_ERR_IO, VFS_ERR_IS_A_DIR, VFS_ERR_NOT_A_DIR,
    VFS_ERR_NOT_FOUND, VFS_ERR_OK, VFS_ERR_OTHER, VFS_ERR_READ_ONLY_FS, VFS_ERR_READ_ONLY_MOUNT,
    VFS_ERR_WRITE_PROTECTED,
};
use ferrum_common::uabi::{
    copy_fixed_str, CAP_DRV_PEER_EP, CAP_DRV_PEER_SHMEM, CAP_DRV_XFER_SHMEM, DRV_XFER_SHMEM_BYTES,
    OP_DRV_INJECT_FAULT_COMMON,
};
use ferrum_common::uabi_wire::{VfsEntryWire, VfsMountWire, VFS_KIND_DIR, VFS_KIND_FILE};
use ferrum_hal_fs::{
    probe_and_mount, FsDirEntry, FsError, FsKind, FsNodeKind, FsVolumeStats, MountedVolume,
    PartitionIo,
};
use ferrum_hal_storage::StorageError;
use ferrum_user_rt::syscall::{
    sys_call_words, sys_exit, sys_mem_map, sys_recv, sys_reply, MEM_MAP_FLAG_WRITE,
};

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[unsafe(no_mangle)]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(1)
}

/// Maximale gleichzeitige Mounts im VFS-Server.
const MAX_MOUNTS: usize = 8;
/// Maximale Dateigröße für `OP_VFS_SRV_COPY_MOVE` (`8 MiB`).
const COPY_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Legacy-Ping-Opcodes.
const OP_VFS_PING: u16 = 0x0001;
const OP_VFS_STATUS: u16 = 0x0002;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MountMode {
    ReadOnly,
    ReadWrite,
}

impl MountMode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "ro",
            Self::ReadWrite => "rw",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EspMatchTier {
    NonRemovableFerrumOs = 1,
    RemovableGenericBoot = 2,
    RemovableFerrumOs = 3,
}

fn classify_esp_candidate(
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

/// Hardwarefreier `PartitionIo`-Adapter über Ring-3-IPC (`CAP_DRV_PEER_EP` → `storage-drv.elf`).
struct StorageIpcPartitionIo {
    peer_shm_ptr: *mut u8,
    part: StoragePartWire,
    read_only: bool,
}

impl StorageIpcPartitionIo {
    fn pack_key(&self) -> u64 {
        (self.part.pack_disk_id() as u64) | ((self.part.part_idx as u64) << 32)
    }
}

impl PartitionIo for StorageIpcPartitionIo {
    fn logical_block_size(&self) -> u32 {
        self.part.logical_block_size
    }

    fn total_blocks(&self) -> u64 {
        self.part.block_count()
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let bs = self.part.logical_block_size as usize;
        if self.peer_shm_ptr.is_null() || bs == 0 || !buf.len().is_multiple_of(bs) {
            return Err(FsError::OutOfBounds);
        }
        let max_chunk = (DRV_XFER_SHMEM_BYTES / bs) * bs;
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(max_chunk);
            let lba_cur = rel_lba + (done / bs) as u64;
            let words = [self.pack_key(), lba_cur, chunk as u64, 0, 0];
            let rep = sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_READ, words);
            if rep.status == 0 {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        self.peer_shm_ptr,
                        buf.as_mut_ptr().add(done),
                        chunk,
                    );
                }
                done += chunk;
            } else {
                return Err(FsError::Io(StorageError::DeviceError));
            }
        }
        Ok(())
    }

    fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError> {
        if self.read_only {
            return Err(FsError::ReadOnlyMount);
        }
        let bs = self.part.logical_block_size as usize;
        if self.peer_shm_ptr.is_null() || bs == 0 || !buf.len().is_multiple_of(bs) {
            return Err(FsError::OutOfBounds);
        }
        let max_chunk = (DRV_XFER_SHMEM_BYTES / bs) * bs;
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(max_chunk);
            let lba_cur = rel_lba + (done / bs) as u64;
            unsafe {
                core::ptr::copy_nonoverlapping(buf.as_ptr().add(done), self.peer_shm_ptr, chunk);
            }
            let words = [self.pack_key(), lba_cur, chunk as u64, 0, 0];
            let rep = sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_WRITE, words);
            if rep.status == 0 {
                done += chunk;
            } else if rep.status == -11 {
                return Err(FsError::WriteProtected);
            } else {
                return Err(FsError::Io(StorageError::DeviceError));
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), FsError> {
        let words = [self.part.pack_disk_id() as u64, 0, 0, 0, 0];
        if sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_FLUSH, words).status == 0 {
            Ok(())
        } else {
            Err(FsError::Io(StorageError::DeviceError))
        }
    }
}

fn query_storage_parts(peer_shm_ptr: *mut u8) -> Vec<StoragePartWire> {
    let mut out = Vec::new();
    if peer_shm_ptr.is_null() {
        return out;
    }
    // `words[0] = 1` → `storage-drv.elf` schreibt in `storage_vfs_mem`!
    let rep = sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_LIST, [1, 0, 0, 0, 0]);
    if rep.status != 0 {
        return out;
    }
    let cnt = (rep.words[0] as usize).min(MAX_STORAGE_PART_ENTRIES);
    for i in 0..cnt {
        let mut raw = [0u8; StoragePartWire::SIZE];
        unsafe {
            core::ptr::copy_nonoverlapping(
                peer_shm_ptr.add(i * StoragePartWire::SIZE),
                raw.as_mut_ptr(),
                StoragePartWire::SIZE,
            );
        }
        if let Some(p) = StoragePartWire::from_le_bytes(&raw) {
            out.push(p);
        }
    }
    out
}

fn unlock_storage_part_rw(part: &StoragePartWire) -> Result<(), FsError> {
    let key = (part.pack_disk_id() as u64) | ((part.part_idx as u64) << 32);
    let rep = sys_call_words(CAP_DRV_PEER_EP, OP_BLK_PART_UNLOCK_RW, [key, 0, 0, 0, 0]);
    if rep.status == 0 {
        Ok(())
    } else if rep.status == -11 {
        Err(FsError::WriteProtected)
    } else {
        Err(FsError::Io(StorageError::DeviceError))
    }
}

fn resolve_canonical_path(input: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in input.trim().split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let _ = parts.pop();
        } else {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        return String::from("/");
    }
    let mut out = String::new();
    for seg in parts {
        out.push('/');
        out.push_str(seg);
    }
    out
}

fn strip_mount_prefix<'a>(path: &'a str, mountpoint: &str) -> Option<&'a str> {
    if mountpoint == "/" {
        return Some(path);
    }
    if path == mountpoint {
        return Some("/");
    }
    let rest = path.strip_prefix(mountpoint)?;
    if rest.starts_with('/') {
        Some(rest)
    } else {
        None
    }
}

fn immediate_virtual_child<'a>(dir: &str, mountpoint: &'a str) -> Option<&'a str> {
    let rest = if dir == "/" {
        mountpoint.strip_prefix('/')?
    } else {
        let after = mountpoint.strip_prefix(dir)?;
        after.strip_prefix('/')?
    };
    let child = rest.split('/').next()?;
    if child.is_empty() {
        None
    } else {
        Some(child)
    }
}

fn map_fs_error(e: FsError) -> u64 {
    match e {
        FsError::NotFound => VFS_ERR_NOT_FOUND,
        FsError::NotADirectory => VFS_ERR_NOT_A_DIR,
        FsError::IsADirectory => VFS_ERR_IS_A_DIR,
        FsError::ReadOnlyMount => VFS_ERR_READ_ONLY_MOUNT,
        FsError::ReadOnlyFilesystem => VFS_ERR_READ_ONLY_FS,
        FsError::WriteProtected => VFS_ERR_WRITE_PROTECTED,
        FsError::AlreadyExists => VFS_ERR_ALREADY_EXISTS,
        FsError::DirectoryNotEmpty => VFS_ERR_DIR_NOT_EMPTY,
        FsError::InvalidFileName | FsError::OutOfBounds => VFS_ERR_INVALID_NAME,
        FsError::DiskFull => VFS_ERR_DISK_FULL,
        FsError::Io(_) => VFS_ERR_IO,
        _ => VFS_ERR_OTHER,
    }
}

fn dir_entry_to_wire(e: &FsDirEntry) -> VfsEntryWire {
    let (has_time, year, month, day, hour, minute) = match e.modified {
        Some(ts) => (1u8, ts.year, ts.month, ts.day, ts.hour, ts.minute),
        None => (0u8, 0, 0, 0, 0, 0),
    };
    VfsEntryWire {
        size: e.size,
        kind: if e.kind == FsNodeKind::Directory {
            VFS_KIND_DIR
        } else {
            VFS_KIND_FILE
        },
        read_only: u8::from(e.read_only_attr),
        hidden: u8::from(e.hidden_attr),
        has_time,
        year,
        month,
        day,
        hour,
        minute,
        name: copy_fixed_str::<64>(&e.name),
    }
}

struct MountEntry {
    mountpoint: String,
    device_name: String,
    part: StoragePartWire,
    mode: MountMode,
    fs_kind: FsKind,
    label: String,
    volume: MountedVolume,
}

struct VfsServerState {
    mounts: Vec<MountEntry>,
}

impl VfsServerState {
    fn new() -> Self {
        Self { mounts: Vec::new() }
    }

    fn find_mount_idx<'a>(&self, canonical: &'a str) -> Option<(usize, &'a str)> {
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

    fn is_virtual_dir(&self, canonical: &str) -> bool {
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
        if mp == "/" || self.mounts.iter().any(|m| m.mountpoint == mp) {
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
            unlock_storage_part_rw(&part)?;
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

    fn mount_by_dev_spec(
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
        if mp == "/" || self.mounts.iter().any(|m| m.mountpoint == mp) {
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

    fn auto_mount_boot_esp(&mut self, peer_shm_ptr: *mut u8) -> (String, usize) {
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
            let has_ferrum_txt = vol.stat_path("/FERRUM.TXT", &mut io).is_ok();
            let has_efi_bin = vol.stat_path("/EFI/BOOT/BOOTX64.EFI", &mut io).is_ok()
                || vol.stat_path("/EFI/BOOT/BOOTIA32.EFI", &mut io).is_ok();

            if let Some(tier) =
                classify_esp_candidate(removable, &stats.label, has_ferrum_txt, has_efi_bin)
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
                if let Ok((stats, actual_mode)) = self.adopt_mounted_volume(
                    "/mnt/data",
                    dpart,
                    None,
                    vol,
                    pre_stats,
                    peer_shm_ptr,
                ) {
                    let _ = writeln!(
                        log,
                        "[FS] /mnt/data -> {} ({} '{}', {} MiB, {})",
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

    fn stat_path(&mut self, canonical: &str, peer_shm_ptr: *mut u8) -> Result<FsDirEntry, FsError> {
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

    fn read_dir(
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

    fn read_file_range(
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

    fn write_file(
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

    fn create_dir(&mut self, canonical: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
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

    fn remove_file(&mut self, canonical: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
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

    fn remove_dir(&mut self, canonical: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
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

    fn copy_move(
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

    fn unmount(&mut self, mountpoint: &str, peer_shm_ptr: *mut u8) -> Result<(), FsError> {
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

    fn sync_all(&mut self, peer_shm_ptr: *mut u8) {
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

    fn list_mounts(&mut self, with_stats: bool, peer_shm_ptr: *mut u8) -> Vec<VfsMountWire> {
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

fn read_str_from_shm(src: *const u8, off: usize, len: usize) -> String {
    if src.is_null() || len == 0 || off + len > DRV_XFER_SHMEM_BYTES {
        return String::new();
    }
    let mut tmp = vec![0u8; len];
    unsafe {
        core::ptr::copy_nonoverlapping(src.add(off), tmp.as_mut_ptr(), len);
    }
    String::from(core::str::from_utf8(&tmp).unwrap_or(""))
}

fn map_rw_shm(cap: u32) -> *mut u8 {
    let addr = sys_mem_map(cap, 0, MEM_MAP_FLAG_WRITE);
    if addr > 0 {
        addr as usize as *mut u8
    } else {
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn drv_main() -> ! {
    // 0 Hardware-Capabilities! Nur die beiden SharedMem-Fenster werden gemappt.
    let xfer_ptr = map_rw_shm(CAP_DRV_XFER_SHMEM);
    let peer_shm_ptr = map_rw_shm(CAP_DRV_PEER_SHMEM);

    let mut state = VfsServerState::new();
    let mut io_scratch: Vec<u8> = Vec::new();

    loop {
        let msg = sys_recv(0, 0);
        if msg.status != 0 || msg.is_pulse {
            continue;
        }

        match msg.op_code {
            OP_VFS_PING => {
                let _ = sys_reply(msg.reply_cap, 0, [0x5646_5333, 0, 0, 0, 0]);
            }
            OP_VFS_STATUS => {
                let _ = sys_reply(msg.reply_cap, 0, [state.mounts.len() as u64, 0, 0, 0, 0]);
            }
            OP_VFS_SRV_AUTOMOUNT => {
                let (log, cnt) = state.auto_mount_boot_esp(peer_shm_ptr);
                let n = if !xfer_ptr.is_null() {
                    let b = log.as_bytes();
                    let k = b.len().min(DRV_XFER_SHMEM_BYTES);
                    unsafe {
                        core::ptr::copy_nonoverlapping(b.as_ptr(), xfer_ptr, k);
                    }
                    k
                } else {
                    0
                };
                let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, n as u64, cnt as u64, 0, 0]);
            }
            OP_VFS_SRV_STAT => {
                let path = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let canonical = resolve_canonical_path(&path);
                match state.stat_path(&canonical, peer_shm_ptr) {
                    Ok(meta) => {
                        let raw = dir_entry_to_wire(&meta).to_bytes();
                        if !xfer_ptr.is_null() {
                            unsafe {
                                core::ptr::copy_nonoverlapping(raw.as_ptr(), xfer_ptr, raw.len());
                            }
                        }
                        let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, 0, 0, 0, 0]);
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, 0, [map_fs_error(e), 0, 0, 0, 0]);
                    }
                }
            }
            OP_VFS_SRV_READDIR => {
                let path = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let start_idx = msg.words[1] as usize;
                let max_entries =
                    (msg.words[2] as usize).min(DRV_XFER_SHMEM_BYTES / VfsEntryWire::SIZE);
                let canonical = resolve_canonical_path(&path);
                let mut entries = Vec::new();
                match state.read_dir(&canonical, peer_shm_ptr, &mut entries) {
                    Ok(()) => {
                        let total = entries.len();
                        let take = if start_idx < total {
                            (total - start_idx).min(max_entries)
                        } else {
                            0
                        };
                        if !xfer_ptr.is_null() && take > 0 {
                            for (i, e) in entries[start_idx..start_idx + take].iter().enumerate() {
                                let raw = dir_entry_to_wire(e).to_bytes();
                                unsafe {
                                    core::ptr::copy_nonoverlapping(
                                        raw.as_ptr(),
                                        xfer_ptr.add(i * VfsEntryWire::SIZE),
                                        VfsEntryWire::SIZE,
                                    );
                                }
                            }
                        }
                        let _ = sys_reply(
                            msg.reply_cap,
                            0,
                            [VFS_ERR_OK, take as u64, total as u64, 0, 0],
                        );
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, 0, [map_fs_error(e), 0, 0, 0, 0]);
                    }
                }
            }
            OP_VFS_SRV_READ_RANGE => {
                let path = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let offset = msg.words[1];
                let want = (msg.words[2] as usize).min(DRV_XFER_SHMEM_BYTES);
                let canonical = resolve_canonical_path(&path);
                if want == 0 || xfer_ptr.is_null() {
                    let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, 0, 0, 0, 0]);
                    continue;
                }
                if io_scratch.len() < want {
                    io_scratch.resize(want, 0);
                }
                match state.read_file_range(
                    &canonical,
                    offset,
                    &mut io_scratch[..want],
                    peer_shm_ptr,
                ) {
                    Ok(got) => {
                        if got > 0 {
                            unsafe {
                                core::ptr::copy_nonoverlapping(io_scratch.as_ptr(), xfer_ptr, got);
                            }
                        }
                        let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, got as u64, 0, 0, 0]);
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, 0, [map_fs_error(e), 0, 0, 0, 0]);
                    }
                }
            }
            OP_VFS_SRV_WRITE_FILE => {
                let path_len = (msg.words[0] as usize).min(256);
                let data_len =
                    (msg.words[1] as usize).min(DRV_XFER_SHMEM_BYTES.saturating_sub(path_len));
                let append = (msg.words[2] & 1) != 0;
                let path = read_str_from_shm(xfer_ptr, 0, path_len);
                let canonical = resolve_canonical_path(&path);
                let mut data = vec![0u8; data_len];
                if data_len > 0 && !xfer_ptr.is_null() {
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            xfer_ptr.add(path_len),
                            data.as_mut_ptr(),
                            data_len,
                        );
                    }
                }
                match state.write_file(&canonical, &data, append, peer_shm_ptr) {
                    Ok(()) => {
                        let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, data_len as u64, 0, 0, 0]);
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, 0, [map_fs_error(e), 0, 0, 0, 0]);
                    }
                }
            }
            OP_VFS_SRV_MKDIR => {
                let path = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let canonical = resolve_canonical_path(&path);
                let code = match state.create_dir(&canonical, peer_shm_ptr) {
                    Ok(()) => VFS_ERR_OK,
                    Err(e) => map_fs_error(e),
                };
                let _ = sys_reply(msg.reply_cap, 0, [code, 0, 0, 0, 0]);
            }
            OP_VFS_SRV_RM => {
                let path = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let canonical = resolve_canonical_path(&path);
                let code = match state.remove_file(&canonical, peer_shm_ptr) {
                    Ok(()) => VFS_ERR_OK,
                    Err(e) => map_fs_error(e),
                };
                let _ = sys_reply(msg.reply_cap, 0, [code, 0, 0, 0, 0]);
            }
            OP_VFS_SRV_RMDIR => {
                let path = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let canonical = resolve_canonical_path(&path);
                let code = match state.remove_dir(&canonical, peer_shm_ptr) {
                    Ok(()) => VFS_ERR_OK,
                    Err(e) => map_fs_error(e),
                };
                let _ = sys_reply(msg.reply_cap, 0, [code, 0, 0, 0, 0]);
            }
            OP_VFS_SRV_COPY_MOVE => {
                let src_len = (msg.words[0] as usize).min(256);
                let dst_len = (msg.words[1] as usize).min(256);
                let is_move = msg.words[2] != 0;
                let src = resolve_canonical_path(&read_str_from_shm(xfer_ptr, 0, src_len));
                let dst = resolve_canonical_path(&read_str_from_shm(xfer_ptr, src_len, dst_len));
                match state.copy_move(&src, &dst, is_move, peer_shm_ptr) {
                    Ok(n) => {
                        let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, n, 0, 0, 0]);
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, 0, [map_fs_error(e), 0, 0, 0, 0]);
                    }
                }
            }
            OP_VFS_SRV_LIST_MOUNTS => {
                let with_stats = msg.words[0] != 0;
                let mounts = state.list_mounts(with_stats, peer_shm_ptr);
                let cnt = mounts.len().min(MAX_MOUNTS);
                if !xfer_ptr.is_null() {
                    for (i, m) in mounts.iter().take(cnt).enumerate() {
                        let raw = m.to_bytes();
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                raw.as_ptr(),
                                xfer_ptr.add(i * VfsMountWire::SIZE),
                                VfsMountWire::SIZE,
                            );
                        }
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, cnt as u64, 0, 0, 0]);
            }
            OP_VFS_SRV_MOUNT => {
                let dev_len = (msg.words[0] as usize).min(64);
                let mp_len = (msg.words[1] as usize).min(256);
                let mode = match msg.words[2] {
                    1 => Some(MountMode::ReadOnly),
                    2 => Some(MountMode::ReadWrite),
                    _ => None,
                };
                let dev_spec = read_str_from_shm(xfer_ptr, 0, dev_len);
                let mp = read_str_from_shm(xfer_ptr, dev_len, mp_len);
                match state.mount_by_dev_spec(dev_spec.trim(), mp.trim(), mode, peer_shm_ptr) {
                    Ok(wire) => {
                        let raw = wire.to_bytes();
                        if !xfer_ptr.is_null() {
                            unsafe {
                                core::ptr::copy_nonoverlapping(raw.as_ptr(), xfer_ptr, raw.len());
                            }
                        }
                        let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, 0, 0, 0, 0]);
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, 0, [map_fs_error(e), 0, 0, 0, 0]);
                    }
                }
            }
            OP_VFS_SRV_UMOUNT => {
                let mp = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let code = match state.unmount(&mp, peer_shm_ptr) {
                    Ok(()) => VFS_ERR_OK,
                    Err(e) => map_fs_error(e),
                };
                let _ = sys_reply(msg.reply_cap, 0, [code, 0, 0, 0, 0]);
            }
            OP_VFS_SRV_SYNC_ALL => {
                state.sync_all(peer_shm_ptr);
                let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, 0, 0, 0, 0]);
            }
            OP_VFS_SRV_UNMOUNT_DISK_IDS => {
                let cnt = (msg.words[0] as usize).min(32);
                let mut detached = Vec::with_capacity(cnt);
                if !xfer_ptr.is_null() {
                    for i in 0..cnt {
                        let mut b = [0u8; 4];
                        unsafe {
                            core::ptr::copy_nonoverlapping(xfer_ptr.add(i * 4), b.as_mut_ptr(), 4);
                        }
                        detached.push(u32::from_le_bytes(b));
                    }
                }
                let before = state.mounts.len();
                state
                    .mounts
                    .retain(|m| !detached.contains(&m.part.pack_disk_id()));
                let removed = before - state.mounts.len();
                let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, removed as u64, 0, 0, 0]);
            }
            OP_VFS_SRV_CHECK_VALID_PATH => {
                let path = read_str_from_shm(xfer_ptr, 0, (msg.words[0] as usize).min(256));
                let canonical = resolve_canonical_path(&path);
                let valid =
                    state.is_virtual_dir(&canonical) || state.find_mount_idx(&canonical).is_some();
                let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, u64::from(valid), 0, 0, 0]);
            }
            OP_DRV_INJECT_FAULT_COMMON => {
                // Gezielter Ring-3-#PF für den Live-Supervisor-Recovery-Test (`drvkill vfs`)!
                unsafe {
                    core::arch::asm!("mov {0}, [0]", out(reg) _, options(nostack, readonly));
                }
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
            _ => {
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
        }
    }
}
