//! Schlanker, `0`-HAL-Ring-0-Client-Proxy (`VfsState`) für den hardwarefreien Ring-3-Server
//! `vfs-server.elf` (Microkernel `Phase B`).
//!
//! Sämtliche `FAT32`- (RO `/boot/efi`) und `exFAT`- (RW `/mnt/*`) Dateisystem-Logik läuft
//! isoliert in `vfs-server.elf` mit **`0` Hardware-Capabilities**. Diese Datei besitzt
//! **`0` Imports aus `ferrum_hal::fs` und `ferrum_hal::storage`**!

pub mod path;

use core::sync::atomic::{AtomicU64, Ordering};

static BOOT_PART_GUID_LO: AtomicU64 = AtomicU64::new(0);
static BOOT_PART_GUID_HI: AtomicU64 = AtomicU64::new(0);
static BOOT_PART_START_LBA: AtomicU64 = AtomicU64::new(0);

/// Hinterlegt die vom Bootloader über `BootModuleTableHeader` gelieferte GPT-`UniquePartitionGUID`
/// und Start-LBA der Boot-ESP als opake Bytes/Integers im Ring-0-Kernel (`0` HAL-Symbole!).
pub fn record_boot_esp_hint(guid: [u8; 16], start_lba: u64) {
    let lo = u64::from_le_bytes([
        guid[0], guid[1], guid[2], guid[3], guid[4], guid[5], guid[6], guid[7],
    ]);
    let hi = u64::from_le_bytes([
        guid[8], guid[9], guid[10], guid[11], guid[12], guid[13], guid[14], guid[15],
    ]);
    BOOT_PART_GUID_LO.store(lo, Ordering::Release);
    BOOT_PART_GUID_HI.store(hi, Ordering::Release);
    BOOT_PART_START_LBA.store(start_lba, Ordering::Release);
}

/// Liefert die zuletzt über [`record_boot_esp_hint`] hinterlegte `(guid, start_lba)`.
#[cfg_attr(
    not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )),
    allow(dead_code)
)]
pub fn current_boot_esp_hint() -> ([u8; 16], u64) {
    let lo = BOOT_PART_GUID_LO.load(Ordering::Acquire).to_le_bytes();
    let hi = BOOT_PART_GUID_HI.load(Ordering::Acquire).to_le_bytes();
    let lba = BOOT_PART_START_LBA.load(Ordering::Acquire);
    let guid = [
        lo[0], lo[1], lo[2], lo[3], lo[4], lo[5], lo[6], lo[7], hi[0], hi[1], hi[2], hi[3], hi[4],
        hi[5], hi[6], hi[7],
    ];
    (guid, lba)
}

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

    use ferrum_common::drv_ipc::{
        VfsAutomountReq, OP_VFS_SRV_AUTOMOUNT, OP_VFS_SRV_CHECK_VALID_PATH, OP_VFS_SRV_COPY_MOVE,
        OP_VFS_SRV_LIST_MOUNTS, OP_VFS_SRV_MKDIR, OP_VFS_SRV_MKFS_EXFAT, OP_VFS_SRV_MOUNT,
        OP_VFS_SRV_READDIR, OP_VFS_SRV_READ_RANGE, OP_VFS_SRV_RM, OP_VFS_SRV_RMDIR,
        OP_VFS_SRV_STAT, OP_VFS_SRV_SYNC_ALL, OP_VFS_SRV_UMOUNT, OP_VFS_SRV_UNMOUNT_DISK_IDS,
        OP_VFS_SRV_WRITE_FILE, VFS_ERR_ALREADY_EXISTS, VFS_ERR_DIR_NOT_EMPTY, VFS_ERR_DISK_FULL,
        VFS_ERR_INVALID_NAME, VFS_ERR_IO, VFS_ERR_IS_A_DIR, VFS_ERR_NOT_A_DIR, VFS_ERR_NOT_FOUND,
        VFS_ERR_OK, VFS_ERR_READ_ONLY_FS, VFS_ERR_READ_ONLY_MOUNT, VFS_ERR_WRITE_PROTECTED,
    };
    use ferrum_common::uabi::DRV_XFER_SHMEM_BYTES;
    use ferrum_common::uabi_wire::{VfsEntryWire, VfsMountWire};
    use ferrum_common::HalPlatform;

    use crate::drivers::storage::BlockSubsystem;
    use crate::drivers::usb::UsbSubsystem;
    use crate::ipc::driver_rpc::{call_service_rpc, call_service_words};
    use crate::proc::supervisor::{spawn_and_start_service, ServiceId};

    use super::path::{resolve_canonical_path, strip_mount_prefix};

    /// Zugriffsmodus eines gemounteten Dateisystems.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MountMode {
        ReadOnly,
        ReadWrite,
    }

    /// Ring-0-Fehlercodes ohne Abhängigkeit auf `ferrum-hal-fs`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum VfsErr {
        NotFound,
        NotADirectory,
        IsADirectory,
        ReadOnlyMount,
        ReadOnlyFilesystem,
        WriteProtected,
        AlreadyExists,
        DirectoryNotEmpty,
        InvalidFileName,
        DiskFull,
        Io,
        Other,
    }

    impl VfsErr {
        pub const fn from_wire(code: u64) -> Self {
            match code {
                VFS_ERR_NOT_FOUND => Self::NotFound,
                VFS_ERR_NOT_A_DIR => Self::NotADirectory,
                VFS_ERR_IS_A_DIR => Self::IsADirectory,
                VFS_ERR_READ_ONLY_MOUNT => Self::ReadOnlyMount,
                VFS_ERR_READ_ONLY_FS => Self::ReadOnlyFilesystem,
                VFS_ERR_WRITE_PROTECTED => Self::WriteProtected,
                VFS_ERR_ALREADY_EXISTS => Self::AlreadyExists,
                VFS_ERR_DIR_NOT_EMPTY => Self::DirectoryNotEmpty,
                VFS_ERR_INVALID_NAME => Self::InvalidFileName,
                VFS_ERR_DISK_FULL => Self::DiskFull,
                VFS_ERR_IO => Self::Io,
                _ => Self::Other,
            }
        }

        pub const fn to_gateway_code(self) -> u64 {
            match self {
                Self::NotFound => 1,
                Self::NotADirectory => 2,
                Self::IsADirectory => 3,
                Self::ReadOnlyMount | Self::ReadOnlyFilesystem | Self::WriteProtected => 4,
                Self::AlreadyExists => 5,
                Self::DirectoryNotEmpty => 6,
                Self::InvalidFileName => 7,
                Self::DiskFull => 8,
                Self::Io => 9,
                Self::Other => 10,
            }
        }

        pub const fn as_str(self) -> &'static str {
            match self {
                Self::NotFound => "not found",
                Self::NotADirectory => "not a directory",
                Self::IsADirectory => "is a directory",
                Self::ReadOnlyMount => "read-only mount",
                Self::ReadOnlyFilesystem => "read-only filesystem",
                Self::WriteProtected => "write-protected",
                Self::AlreadyExists => "already exists",
                Self::DirectoryNotEmpty => "directory not empty",
                Self::InvalidFileName => "invalid name",
                Self::DiskFull => "disk full",
                Self::Io => "i/o error",
                Self::Other => "fs error",
            }
        }
    }

    fn automount_words_for_hint(clear_existing: bool, guid: [u8; 16], start_lba: u64) -> [u64; 5] {
        VfsAutomountReq {
            clear_existing,
            boot_part_guid: if guid != [0u8; 16] { Some(guid) } else { None },
            boot_part_start_lba: if start_lba != 0 {
                Some(start_lba)
            } else {
                None
            },
        }
        .to_words()
    }

    /// Re-initialisiert die Auto-Mounts nach einem Live-Respawn von `vfs-server`/`storage-drv`/`usb-drv`.
    pub fn reinit_after_respawn() {
        let mut dummy = alloc::vec![0u8; 512];
        let (guid, start_lba) = super::current_boot_esp_hint();
        let words = automount_words_for_hint(true, guid, start_lba);
        let _ = call_service_rpc(
            ServiceId::Vfs,
            OP_VFS_SRV_AUTOMOUNT,
            words,
            &[],
            Some(&mut dummy),
        );
    }

    /// Session-`cwd`-Zustand + schlanker Ring-0-IPC-Proxy zu `vfs-server.elf` (`0` HAL-Typen!).
    pub struct VfsState {
        cwd: String,
        prev_cwd: String,
        server_ready: bool,
        boot_part_guid: [u8; 16],
        boot_part_start_lba: u64,
    }

    impl VfsState {
        pub fn new() -> Self {
            let (boot_part_guid, boot_part_start_lba) = super::current_boot_esp_hint();
            Self {
                cwd: String::from("/"),
                prev_cwd: String::from("/"),
                server_ready: false,
                boot_part_guid,
                boot_part_start_lba,
            }
        }

        #[cfg_attr(not(test), allow(dead_code))]
        pub fn set_boot_part_hint(&mut self, guid: [u8; 16], start_lba: u64) {
            self.boot_part_guid = guid;
            self.boot_part_start_lba = start_lba;
        }

        fn build_automount_words(&self, clear_existing: bool) -> [u64; 5] {
            let (guid, start_lba) =
                if self.boot_part_guid != [0u8; 16] || self.boot_part_start_lba != 0 {
                    (self.boot_part_guid, self.boot_part_start_lba)
                } else {
                    super::current_boot_esp_hint()
                };
            automount_words_for_hint(clear_existing, guid, start_lba)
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

        pub fn resolve(&self, input: &str) -> String {
            resolve_canonical_path(&self.cwd, input)
        }

        fn parse_automount_log(status: i64, raw_len: u64, log_buf: &[u8]) -> Option<String> {
            if status != 0 {
                return Some(String::from("[FS-ERR] automount IPC fehlgeschlagen\n"));
            }
            let len = (raw_len as usize).min(log_buf.len());
            if len == 0 {
                return None;
            }
            core::str::from_utf8(&log_buf[..len])
                .ok()
                .filter(|s| !s.is_empty())
                .map(String::from)
        }

        #[inline(never)]
        fn call_automount_rpc(&mut self, clear_existing: bool) -> Option<String> {
            let mut log_buf = alloc::vec![0u8; 2048];
            let words = self.build_automount_words(clear_existing);
            match call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_AUTOMOUNT,
                words,
                &[],
                Some(&mut log_buf),
            ) {
                Ok(rep) => Self::parse_automount_log(rep.status, rep.words[1], &log_buf),
                Err(_) => Some(String::from("[FS-ERR] automount IPC fehlgeschlagen\n")),
            }
        }

        /// Startet `vfs-server.elf` (`0` Hardware-Capabilities!) und führt Auto-Mount aus.
        #[inline(never)]
        pub fn auto_mount_boot_esp<F: FnMut(&str)>(&mut self, mut emit: F) {
            crate::drivers::register_driver_respawn_hooks();
            if !self.server_ready {
                if spawn_and_start_service(ServiceId::Vfs).is_some() {
                    self.server_ready = true;
                } else {
                    emit("[FS-ERR] vfs-server.elf konnte nicht gestartet werden\n");
                    return;
                }
            }
            if let Some(msg) = self.call_automount_rpc(true) {
                emit(&msg);
            }
        }

        /// Zieht fehlende Boot-Mounts (`/boot/efi` & Datenpartition) nicht-destruktiv nach
        /// (`words[0] = 1`), ohne bestehende manuelle Mounts zu verwerfen.
        #[inline(never)]
        pub fn ensure_boot_mounts(&mut self) -> Option<String> {
            if !self.server_ready {
                return None;
            }
            self.call_automount_rpc(false)
        }

        /// Prüft, ob `candidate` über `vfs-server.elf` (virtuelles Dir oder Mount) gültig ist.
        pub fn ensure_valid_cwd(&self, candidate: &str) -> String {
            let norm = resolve_canonical_path("/", candidate);
            if norm == "/" || norm == "/boot" || norm == "/mnt" {
                return norm;
            }
            if !self.server_ready {
                return String::from("/");
            }
            let pb = norm.as_bytes();
            if let Ok(rep) = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_CHECK_VALID_PATH,
                [pb.len() as u64, 0, 0, 0, 0],
                pb,
                None,
            ) {
                if rep.status == 0 && rep.words[1] != 0 {
                    return norm;
                }
            }
            String::from("/")
        }

        /// Prüft, ob ein Mount für `canonical` aktiv ist (z. B. `cd` ohne Argumente -> `/boot/efi`).
        pub fn has_mount_for(&self, canonical: &str) -> bool {
            if !self.server_ready {
                return false;
            }
            let pb = canonical.as_bytes();
            call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_CHECK_VALID_PATH,
                [pb.len() as u64, 0, 0, 0, 0],
                pb,
                None,
            )
            .is_ok_and(|rep| rep.status == 0 && rep.words[1] != 0)
        }

        pub fn stat_path(
            &mut self,
            canonical: &str,
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) -> Result<VfsEntryWire, VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::NotFound);
            }
            let mut raw = [0u8; VfsEntryWire::SIZE];
            let pb = canonical.as_bytes();
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_STAT,
                [pb.len() as u64, 0, 0, 0, 0],
                pb,
                Some(&mut raw),
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] != VFS_ERR_OK {
                return Err(VfsErr::from_wire(rep.words[0]));
            }
            VfsEntryWire::from_bytes(&raw).ok_or(VfsErr::Other)
        }

        pub fn read_dir(
            &mut self,
            canonical: &str,
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
            out: &mut Vec<VfsEntryWire>,
        ) -> Result<(), VfsErr> {
            out.clear();
            if !self.server_ready {
                return Err(VfsErr::NotFound);
            }
            let pb = canonical.as_bytes();
            let max_per_call = (DRV_XFER_SHMEM_BYTES / VfsEntryWire::SIZE).min(256);
            let mut raw = alloc::vec![0u8; max_per_call * VfsEntryWire::SIZE];
            let mut start_idx = 0usize;
            loop {
                let rep = call_service_rpc(
                    ServiceId::Vfs,
                    OP_VFS_SRV_READDIR,
                    [pb.len() as u64, start_idx as u64, max_per_call as u64, 0, 0],
                    pb,
                    Some(&mut raw),
                )
                .map_err(|_| VfsErr::Io)?;
                if rep.words[0] != VFS_ERR_OK {
                    return Err(VfsErr::from_wire(rep.words[0]));
                }
                let count = (rep.words[1] as usize).min(max_per_call);
                let total = rep.words[2] as usize;
                for i in 0..count {
                    let off = i * VfsEntryWire::SIZE;
                    if let Some(e) = VfsEntryWire::from_bytes(&raw[off..off + VfsEntryWire::SIZE]) {
                        out.push(e);
                    }
                }
                start_idx += count;
                if count == 0 || start_idx >= total {
                    break;
                }
            }
            Ok(())
        }

        pub fn read_file_range(
            &mut self,
            canonical: &str,
            offset: u64,
            buf: &mut [u8],
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) -> Result<usize, VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::NotFound);
            }
            if buf.is_empty() {
                return Ok(0);
            }
            let want = buf.len().min(DRV_XFER_SHMEM_BYTES);
            let pb = canonical.as_bytes();
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_READ_RANGE,
                [pb.len() as u64, offset, want as u64, 0, 0],
                pb,
                Some(&mut buf[..want]),
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] != VFS_ERR_OK {
                return Err(VfsErr::from_wire(rep.words[0]));
            }
            Ok((rep.words[1] as usize).min(want))
        }

        pub fn write_file(
            &mut self,
            canonical: &str,
            data: &[u8],
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), VfsErr> {
            self.write_file_opts(canonical, data, false)
        }

        pub fn write_file_opts(
            &mut self,
            canonical: &str,
            data: &[u8],
            append: bool,
        ) -> Result<(), VfsErr> {
            if canonical == "/boot/efi" || canonical.starts_with("/boot/efi/") {
                return Err(VfsErr::ReadOnlyFilesystem);
            }
            if !self.server_ready {
                return Err(VfsErr::ReadOnlyMount);
            }
            let pb = canonical.as_bytes();
            let max_chunk = DRV_XFER_SHMEM_BYTES.saturating_sub(pb.len()).max(1);
            if data.is_empty() {
                let rep = call_service_rpc(
                    ServiceId::Vfs,
                    OP_VFS_SRV_WRITE_FILE,
                    [pb.len() as u64, 0, u64::from(append), 0, 0],
                    pb,
                    None,
                )
                .map_err(|_| VfsErr::Io)?;
                return if rep.words[0] == VFS_ERR_OK {
                    Ok(())
                } else {
                    Err(VfsErr::from_wire(rep.words[0]))
                };
            }
            let mut off = 0usize;
            while off < data.len() {
                let chunk = (data.len() - off).min(max_chunk);
                let mut payload = Vec::with_capacity(pb.len() + chunk);
                payload.extend_from_slice(pb);
                payload.extend_from_slice(&data[off..off + chunk]);
                let is_app = append || off > 0;
                let rep = call_service_rpc(
                    ServiceId::Vfs,
                    OP_VFS_SRV_WRITE_FILE,
                    [pb.len() as u64, chunk as u64, u64::from(is_app), 0, 0],
                    &payload,
                    None,
                )
                .map_err(|_| VfsErr::Io)?;
                if rep.words[0] != VFS_ERR_OK {
                    return Err(VfsErr::from_wire(rep.words[0]));
                }
                off += chunk;
            }
            Ok(())
        }

        pub fn create_dir(
            &mut self,
            canonical: &str,
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::ReadOnlyMount);
            }
            let pb = canonical.as_bytes();
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_MKDIR,
                [pb.len() as u64, 0, 0, 0, 0],
                pb,
                None,
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] == VFS_ERR_OK {
                Ok(())
            } else {
                Err(VfsErr::from_wire(rep.words[0]))
            }
        }

        pub fn remove_file(
            &mut self,
            canonical: &str,
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::ReadOnlyMount);
            }
            let pb = canonical.as_bytes();
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_RM,
                [pb.len() as u64, 0, 0, 0, 0],
                pb,
                None,
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] == VFS_ERR_OK {
                Ok(())
            } else {
                Err(VfsErr::from_wire(rep.words[0]))
            }
        }

        pub fn remove_dir(
            &mut self,
            canonical: &str,
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::ReadOnlyMount);
            }
            let pb = canonical.as_bytes();
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_RMDIR,
                [pb.len() as u64, 0, 0, 0, 0],
                pb,
                None,
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] == VFS_ERR_OK {
                Ok(())
            } else {
                Err(VfsErr::from_wire(rep.words[0]))
            }
        }

        pub fn copy_move(&mut self, src: &str, dst: &str, is_move: bool) -> Result<u64, VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::ReadOnlyMount);
            }
            let sb = src.as_bytes();
            let db = dst.as_bytes();
            let mut payload = Vec::with_capacity(sb.len() + db.len());
            payload.extend_from_slice(sb);
            payload.extend_from_slice(db);
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_COPY_MOVE,
                [sb.len() as u64, db.len() as u64, u64::from(is_move), 0, 0],
                &payload,
                None,
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] == VFS_ERR_OK {
                Ok(rep.words[1])
            } else {
                Err(VfsErr::from_wire(rep.words[0]))
            }
        }

        pub fn list_mounts(&mut self, with_stats: bool) -> Vec<VfsMountWire> {
            let mut out = Vec::new();
            if !self.server_ready {
                return out;
            }
            let mut raw = [0u8; 8 * VfsMountWire::SIZE];
            if let Ok(rep) = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_LIST_MOUNTS,
                [u64::from(with_stats), 0, 0, 0, 0],
                &[],
                Some(&mut raw),
            ) {
                if rep.status == 0 && rep.words[0] == VFS_ERR_OK {
                    let cnt = (rep.words[1] as usize).min(8);
                    for i in 0..cnt {
                        let off = i * VfsMountWire::SIZE;
                        if let Some(m) =
                            VfsMountWire::from_bytes(&raw[off..off + VfsMountWire::SIZE])
                        {
                            out.push(m);
                        }
                    }
                }
            }
            out
        }

        pub fn mount_by_dev(
            &mut self,
            dev_spec: &str,
            mountpoint: &str,
            mode: Option<MountMode>,
        ) -> Result<VfsMountWire, VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::Io);
            }
            let db = dev_spec.as_bytes();
            let mb = mountpoint.as_bytes();
            let mut payload = Vec::with_capacity(db.len() + mb.len());
            payload.extend_from_slice(db);
            payload.extend_from_slice(mb);
            let mode_code = match mode {
                None => 0u64,
                Some(MountMode::ReadOnly) => 1u64,
                Some(MountMode::ReadWrite) => 2u64,
            };
            let mut raw = [0u8; VfsMountWire::SIZE];
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_MOUNT,
                [db.len() as u64, mb.len() as u64, mode_code, 0, 0],
                &payload,
                Some(&mut raw),
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] != VFS_ERR_OK {
                return Err(VfsErr::from_wire(rep.words[0]));
            }
            VfsMountWire::from_bytes(&raw).ok_or(VfsErr::Other)
        }

        pub fn unmount(
            &mut self,
            mountpoint: &str,
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::NotFound);
            }
            let mp = resolve_canonical_path("/", mountpoint);
            let pb = mp.as_bytes();
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_UMOUNT,
                [pb.len() as u64, 0, 0, 0, 0],
                pb,
                None,
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] != VFS_ERR_OK {
                return Err(VfsErr::from_wire(rep.words[0]));
            }
            if strip_mount_prefix(&self.cwd, &mp).is_some() {
                self.cwd = String::from("/");
            }
            Ok(())
        }

        /// Formatiert eine ungemountete GPT-Partition als exFAT über `vfs-server.elf` (`0 B` FS-Code im Kernel).
        #[inline(never)]
        pub fn mkfs_exfat(
            &mut self,
            part_spec: &str,
            label: &str,
            cluster_kib: u32,
            create_skeleton: bool,
        ) -> Result<String, VfsErr> {
            if !self.server_ready {
                return Err(VfsErr::NotFound);
            }
            let pb = part_spec.as_bytes();
            let lb = label.as_bytes();
            let mut tx = Vec::with_capacity(pb.len() + lb.len());
            tx.extend_from_slice(pb);
            tx.extend_from_slice(lb);
            let mut rx = alloc::vec![0u8; 512];
            let rep = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_MKFS_EXFAT,
                [
                    pb.len() as u64,
                    lb.len() as u64,
                    cluster_kib as u64,
                    u64::from(create_skeleton),
                    0,
                ],
                &tx,
                Some(&mut rx),
            )
            .map_err(|_| VfsErr::Io)?;
            if rep.words[0] != VFS_ERR_OK {
                return Err(VfsErr::from_wire(rep.words[0]));
            }
            let n = (rep.words[1] as usize).min(rx.len());
            Ok(String::from(
                core::str::from_utf8(&rx[..n]).unwrap_or("mkfs.exfat ok"),
            ))
        }

        /// Invalidiert alle Mounts für abgezogene USB-`DiskId`s (`[TD-06]`).
        pub fn unmount_disk_ids(&mut self, detached: &[u32]) -> usize {
            if !self.server_ready || detached.is_empty() {
                return 0;
            }
            let cnt = detached.len().min(32);
            let mut payload = Vec::with_capacity(cnt * 4);
            for &id in detached.iter().take(cnt) {
                payload.extend_from_slice(&id.to_le_bytes());
            }
            let removed = call_service_rpc(
                ServiceId::Vfs,
                OP_VFS_SRV_UNMOUNT_DISK_IDS,
                [cnt as u64, 0, 0, 0, 0],
                &payload,
                None,
            )
            .ok()
            .filter(|r| r.status == 0)
            .map_or(0, |r| r.words[1] as usize);
            let valid_cwd = self.ensure_valid_cwd(&self.cwd);
            self.cwd = valid_cwd;
            removed
        }

        /// Flusht alle `rw`-Mounts im `vfs-server.elf` (`[TD-07]`).
        pub fn sync_all(
            &mut self,
            _storage: &mut BlockSubsystem,
            _usb: &mut UsbSubsystem,
            _plat: &mut dyn HalPlatform,
        ) {
            if self.server_ready {
                let _ = call_service_words(ServiceId::Vfs, OP_VFS_SRV_SYNC_ALL, [0; 5]);
            }
        }
    }

    impl Default for VfsState {
        fn default() -> Self {
            Self::new()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ensure_boot_mounts_returns_none_when_server_not_ready() {
            let mut vfs = VfsState::new();
            assert_eq!(vfs.ensure_boot_mounts(), None);
            assert_eq!(vfs.unmount_disk_ids(&[1]), 0);
        }

        #[test]
        fn parse_automount_log_handles_ok_empty_and_error() {
            let buf = b"[FS] /boot/efi -> usb0p1\n";
            assert_eq!(
                VfsState::parse_automount_log(0, buf.len() as u64, buf),
                Some(String::from("[FS] /boot/efi -> usb0p1\n"))
            );
            assert_eq!(VfsState::parse_automount_log(0, 0, buf), None);
            assert_eq!(
                VfsState::parse_automount_log(-2, 0, buf),
                Some(String::from("[FS-ERR] automount IPC fehlgeschlagen\n"))
            );
        }

        #[test]
        fn build_automount_words_packs_boot_guid_and_lba_for_boot_and_ensure() {
            let guid = [
                0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE,
                0xFF, 0x01,
            ];
            let mut vfs = VfsState::new();
            vfs.set_boot_part_hint(guid, 129_024);

            let boot_req = VfsAutomountReq::from_words(vfs.build_automount_words(true));
            assert!(boot_req.clear_existing);
            assert_eq!(boot_req.boot_part_guid, Some(guid));
            assert_eq!(boot_req.boot_part_start_lba, Some(129_024));

            let ensure_req = VfsAutomountReq::from_words(vfs.build_automount_words(false));
            assert!(!ensure_req.clear_existing);
            assert_eq!(ensure_req.boot_part_guid, Some(guid));
            assert_eq!(ensure_req.boot_part_start_lba, Some(129_024));
        }
    }
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub use active::{reinit_after_respawn, MountMode, VfsErr, VfsState};
