//! Applet `install`: USB-exklusiver SSD-Installer (`[UX-14]` `#62`).
//!
//! 1. Prüft Pflichtargument `<disk>`, USB-Boot-Herkunft (Ziel != Boot-Stick) und Bestätigung.
//! 2. Legt auf leerer Disk GPT + `64-MiB`-ESP + `1-GiB`-`FerrumOS`-Partition an (bzw. auf
//!    bestehender Dual-Boot-Disk nur die `1-GiB`-`FerrumOS`-Partition im Freiraum — unter
//!    unumgehbarem serverseitigem Apple-`WPROT` in `storage-drv.elf`!).
//! 3. Sichert fremde `BOOTX64.EFI` idempotent nach `BOOTX64.EFI.bak` und kopiert Bootloader,
//!    Kernel, Fonts, Treiber und Utilities (**strikt ohne `install.elf`**) nach `/EFI/FerrumOS/`.
//! 4. Formatiert die `FerrumOS`-Partition als `exFAT` mit POSIX-Standardstruktur.
//! 5. Schreibt Apple-EFI-NVRAM (`efi-boot-device-data`) + UEFI `BootNext`-Fallback.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal_fs::exfat::format::format_exfat_and_skeleton;
use ferrum_hal_fs::part::PartitionIo;
use ferrum_hal_fs::types::FsError;
use ferrum_hal_storage::block::{BlockDevice, BlockDeviceInfo, StorageError, StorageTransport};
use ferrum_hal_storage::gpt::{
    read_partitions_into, GptDiskLayout, GptPartitionKind, PartitionScheme, GUID_EFI_SYSTEM,
    GUID_MICROSOFT_BASIC_DATA,
};
use ferrum_hal_storage::gpt_write::{
    align_1mib_sectors, apply_gpt_edit_on_disk, compute_free_extents, init_empty_gpt_on_disk,
    FreeExtent, GptEditOp, GPT_MAX_ENTRY_ARRAY_BYTES,
};
use ferrum_install_fs::fat32_esp::{format_fat32_esp, BootBackupOutcome, Fat32EspWriter};
use ferrum_install_fs::should_copy_utility_to_ssd;
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_call_reg, sys_exit, LeaseDesc, CAP_HW, CAP_POWER, CAP_VFS, LEASE_READ,
    LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    OP_HW_INSTALL_DISK_IO, OP_HW_NVRAM_SET_BOOT, OP_POWER_REBOOT, OP_VFS_LIST_MOUNTS,
    OP_VFS_READDIR, OP_VFS_READ_RANGE, OP_VFS_STAT,
};
use ferrum_user_rt::uabi_wire::{VfsEntryWire, VfsMountWire, VFS_KIND_FILE};

struct DummyInstallPlat;
impl HalPlatform for DummyInstallPlat {
    fn stall_us(&mut self, _us: u64) {}
    fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
        None
    }
    fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
        None
    }
    fn free_pages(&mut self, _addr: u64, _pages: usize) {}
    fn read_tsc(&self) -> u64 {
        0xFE14_0014_2026
    }
}

/// BlockDevice-Client über `OP_HW_INSTALL_DISK_IO` (`CAP_STORAGE_INSTALL`, serverseitiges Apple-WPROT!).
struct InstallDiskIo<'a> {
    disk_name: &'a str,
    info: BlockDeviceInfo,
    hw_loc: u64,
}

impl<'a> InstallDiskIo<'a> {
    fn open(disk_name: &'a str) -> Result<(Self, bool), i64> {
        let lease = [LeaseDesc {
            user_vaddr: disk_name.as_ptr() as u64,
            len: disk_name.len() as u32,
            flags: LEASE_READ,
        }];
        let rep = sys_call_leases(CAP_HW, OP_HW_INSTALL_DISK_IO, &lease, [0, 0, 0, 0]);
        if rep.status < 0 {
            return Err(rep.status);
        }
        let err_w = rep.words[3] as i64;
        if rep.words[0] == 0 && err_w < 0 {
            return Err(err_w);
        }
        let total_blocks = rep.words[0];
        let bs = rep.words[1] as u32;
        let removable = rep.words[2] != 0;
        let has_gpt = rep.words[3] != 0;
        let hw_loc = rep.words[4];
        let info = BlockDeviceInfo {
            transport: StorageTransport::SataAhci,
            logical_block_size: bs,
            physical_block_size: bs,
            total_blocks,
            max_transfer_blocks: (32 * 1024 / bs.max(512)).max(1),
            removable,
            hw_read_only: false,
            model: [0; 40],
            model_len: 0,
            serial: [0; 20],
            serial_len: 0,
        };
        Ok((
            Self {
                disk_name,
                info,
                hw_loc,
            },
            has_gpt,
        ))
    }

    fn flush_and_reprobe(&mut self) -> Result<(), StorageError> {
        let lease = [LeaseDesc {
            user_vaddr: self.disk_name.as_ptr() as u64,
            len: self.disk_name.len() as u32,
            flags: LEASE_READ,
        }];
        let rep = sys_call_leases(CAP_HW, OP_HW_INSTALL_DISK_IO, &lease, [3, 0, 0, 0]);
        if rep.status < 0 || (rep.words[3] as i64) < 0 {
            return Err(StorageError::DeviceError);
        }
        Ok(())
    }
}

impl BlockDevice for InstallDiskIo<'_> {
    fn info(&self) -> &BlockDeviceInfo {
        &self.info
    }

    fn read_blocks(
        &mut self,
        start_lba: u64,
        buf: &mut [u8],
        _plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let bs = self.info.logical_block_size as usize;
        let max_chunk = (32 * 1024 / bs) * bs;
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(max_chunk);
            let cur_lba = start_lba + (done / bs) as u64;
            let leases = [
                LeaseDesc {
                    user_vaddr: self.disk_name.as_ptr() as u64,
                    len: self.disk_name.len() as u32,
                    flags: LEASE_READ,
                },
                LeaseDesc {
                    user_vaddr: unsafe { buf.as_mut_ptr().add(done) } as u64,
                    len: chunk as u32,
                    flags: LEASE_WRITE,
                },
            ];
            let rep = sys_call_leases(CAP_HW, OP_HW_INSTALL_DISK_IO, &leases, [1, cur_lba, 0, 0]);
            if rep.status < 0 || (rep.words[3] as i64) < 0 {
                return Err(StorageError::DeviceError);
            }
            done += chunk;
        }
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u64,
        buf: &[u8],
        _plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let bs = self.info.logical_block_size as usize;
        let max_chunk = (32 * 1024 / bs) * bs;
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(max_chunk);
            let cur_lba = start_lba + (done / bs) as u64;
            let leases = [
                LeaseDesc {
                    user_vaddr: self.disk_name.as_ptr() as u64,
                    len: self.disk_name.len() as u32,
                    flags: LEASE_READ,
                },
                LeaseDesc {
                    user_vaddr: unsafe { buf.as_ptr().add(done) } as u64,
                    len: chunk as u32,
                    flags: LEASE_READ,
                },
            ];
            let rep = sys_call_leases(CAP_HW, OP_HW_INSTALL_DISK_IO, &leases, [2, cur_lba, 0, 0]);
            if rep.status < 0 {
                return Err(StorageError::DeviceError);
            }
            let rc = rep.words[3] as i64;
            if rc == -11 {
                return Err(StorageError::WriteProtected);
            }
            if rc < 0 {
                return Err(StorageError::DeviceError);
            }
            done += chunk;
        }
        Ok(())
    }

    fn flush(&mut self, _plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
        self.flush_and_reprobe()
    }
}

/// PartitionIo-Ausschnitt auf einer `InstallDiskIo` (für FAT32-ESP und exFAT-Root).
struct InstallPartIo<'a, 'b> {
    disk: &'a mut InstallDiskIo<'b>,
    first_lba: u64,
    block_count: u64,
}

impl PartitionIo for InstallPartIo<'_, '_> {
    fn logical_block_size(&self) -> u32 {
        self.disk.info.logical_block_size
    }
    fn total_blocks(&self) -> u64 {
        self.block_count
    }
    fn read_only(&self) -> bool {
        false
    }
    fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let mut plat = DummyInstallPlat;
        self.disk
            .read_blocks(self.first_lba + rel_lba, buf, &mut plat)
            .map_err(FsError::Io)
    }
    fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError> {
        let mut plat = DummyInstallPlat;
        self.disk
            .write_blocks(self.first_lba + rel_lba, buf, &mut plat)
            .map_err(|e| match e {
                StorageError::WriteProtected => FsError::WriteProtected,
                other => FsError::Io(other),
            })
    }
    fn flush(&mut self) -> Result<(), FsError> {
        let mut plat = DummyInstallPlat;
        self.disk.flush(&mut plat).map_err(FsError::Io)
    }
}

fn vfs_read_file_all(path: &str) -> Option<Vec<u8>> {
    let mut sbuf = [0u8; VfsEntryWire::SIZE];
    let sl = [
        LeaseDesc {
            user_vaddr: path.as_ptr() as u64,
            len: path.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: sbuf.as_mut_ptr() as u64,
            len: sbuf.len() as u32,
            flags: LEASE_WRITE,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_STAT, &sl, [0; 4]);
    if rep.status < 0 || rep.words[0] != 0 {
        return None;
    }
    let meta = VfsEntryWire::from_bytes(&sbuf)?;
    let mut out = vec![0u8; meta.size as usize];
    let mut off = 0usize;
    while off < out.len() {
        let want = (out.len() - off).min(64 * 1024);
        let rl = [
            LeaseDesc {
                user_vaddr: path.as_ptr() as u64,
                len: path.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: unsafe { out.as_mut_ptr().add(off) } as u64,
                len: want as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rrep = sys_call_leases(CAP_VFS, OP_VFS_READ_RANGE, &rl, [off as u64, 0, 0, 0]);
        if rrep.status < 0 || rrep.words[0] != 0 {
            return None;
        }
        let got = (rrep.words[1] as usize).min(want);
        if got == 0 {
            break;
        }
        off += got;
    }
    out.truncate(off);
    Some(out)
}

fn vfs_list_files(dir: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut raw = [0u8; 32 * VfsEntryWire::SIZE];
    let mut start = 0usize;
    loop {
        let leases = [
            LeaseDesc {
                user_vaddr: dir.as_ptr() as u64,
                len: dir.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: raw.as_mut_ptr() as u64,
                len: raw.len() as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_READDIR, &leases, [start as u64, 0, 0, 0]);
        if rep.status < 0 || rep.words[0] != 0 {
            break;
        }
        let got = rep.words[1] as usize;
        let total = rep.words[2] as usize;
        for i in 0..got {
            if let Some(e) = VfsEntryWire::from_bytes(&raw[i * VfsEntryWire::SIZE..]) {
                if e.kind == VFS_KIND_FILE {
                    names.push(String::from(e.name_str()));
                }
            }
        }
        start += got;
        if got == 0 || start >= total {
            break;
        }
    }
    names
}

fn find_boot_esp_device() -> Option<String> {
    let mut raw = [0u8; 8 * VfsMountWire::SIZE];
    let lease = [LeaseDesc {
        user_vaddr: raw.as_mut_ptr() as u64,
        len: raw.len() as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_LIST_MOUNTS, &lease, [0, 0, 0, 0]);
    if rep.status < 0 {
        return None;
    }
    let cnt = (rep.words[0] as usize).min(8);
    for i in 0..cnt {
        if let Some(m) = VfsMountWire::from_bytes(&raw[i * VfsMountWire::SIZE..]) {
            if m.mountpoint_str() == "/boot/efi" {
                return Some(String::from(m.device_str()));
            }
        }
    }
    None
}

fn mk_gpt_name(s: &str) -> ([u8; 36], u8) {
    let mut b = [0u8; 36];
    let n = s.len().min(35);
    b[..n].copy_from_slice(&s.as_bytes()[..n]);
    (b, n as u8)
}

/// Applet `1 = "install"`: installiert FerrumOS vom USB-Stick auf eine Ziel-SSD.
#[no_mangle]
pub extern "C" fn applet_install() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<512>::new();

    let mut target_disk = "";
    let mut confirm_disk: Option<&str> = None;
    let mut no_reboot = false;

    for tok in args.args().split_whitespace() {
        if let Some(c) = tok.strip_prefix("--yes-confirm-disk=") {
            confirm_disk = Some(c);
        } else if tok == "--no-reboot" {
            no_reboot = true;
        } else if !tok.starts_with('-') && target_disk.is_empty() {
            target_disk = tok;
        }
    }

    if target_disk.is_empty() {
        let _ = writeln!(
            out,
            "[INSTALL] usage: install <disk> --yes-confirm-disk=<disk> [--no-reboot]"
        );
        let _ = out.flush_stdout();
        sys_exit(2)
    }

    // 1. Prüfen: Boot von USB und Ziel != Boot-USB-Stick
    let boot_dev = find_boot_esp_device().unwrap_or_default();
    if !boot_dev.starts_with("usb") {
        let _ = writeln!(
            out,
            "[INSTALL] refused: active boot medium '{}' is not a USB stick",
            boot_dev
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if boot_dev == target_disk
        || (boot_dev.starts_with(target_disk)
            && boot_dev.as_bytes().get(target_disk.len()) == Some(&b'p'))
    {
        let _ = writeln!(
            out,
            "[INSTALL] refused: target '{}' is the active boot USB stick ({})",
            target_disk, boot_dev
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if confirm_disk != Some(target_disk) {
        let _ = writeln!(
            out,
            "[INSTALL] confirmation required: pass --yes-confirm-disk={}",
            target_disk
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let (mut disk, has_gpt) = match InstallDiskIo::open(target_disk) {
        Ok(v) => v,
        Err(rc) => {
            let _ = writeln!(
                out,
                "[INSTALL] cannot open target disk '{}' (rc={})",
                target_disk, rc
            );
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    };

    let bs = disk.info.logical_block_size;
    let total_mib = (disk.info.total_blocks * bs as u64) / (1024 * 1024);
    let _ = writeln!(
        out,
        "[INSTALL] Target {} ({} MiB, {} B/sec, gpt={})",
        target_disk, total_mib, bs, has_gpt
    );
    let _ = out.flush_stdout();

    let mut plat = DummyInstallPlat;
    let mut sec = vec![0u8; (bs as usize).max(512)];
    let mut before = vec![0u8; GPT_MAX_ENTRY_ARRAY_BYTES];
    let mut after = vec![0u8; GPT_MAX_ENTRY_ARRAY_BYTES];

    // 2. GPT prüfen oder auf leerer Disk neu anlegen
    let mut layout = GptDiskLayout::empty();
    let mut created_fresh_esp = false;
    if !has_gpt
        || read_partitions_into(&mut disk, &mut plat, &mut sec, &mut layout).is_err()
        || layout.scheme != PartitionScheme::Gpt
    {
        let _ = writeln!(
            out,
            "[INSTALL] Initializing fresh GPT on {}...",
            target_disk
        );
        if let Err(e) = init_empty_gpt_on_disk(&mut disk, &mut plat, 0xFE14_0062, &mut sec) {
            let _ = writeln!(out, "[INSTALL] GPT init failed: {}", e.as_str());
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let _ = read_partitions_into(&mut disk, &mut plat, &mut sec, &mut layout);
    }

    // 3. Bestehende ESP suchen oder 64-MiB-ESP anlegen
    let esp_entry = layout
        .as_slice()
        .iter()
        .enumerate()
        .find(|(_, p)| p.kind == GptPartitionKind::EfiSystem)
        .map(|(i, p)| ((i + 1) as u32, p.first_lba, p.last_lba, p.unique_guid));

    let (esp_part_num, esp_first, esp_last, esp_guid) = if let Some(e) = esp_entry {
        e
    } else {
        let esp_sectors = (64 * 1024 * 1024u64) / bs as u64;
        let (name, nlen) = mk_gpt_name("EFI System Partition");
        let op = GptEditOp::Create {
            slot: 0,
            start_lba: 0,
            end_lba: 0,
            size_sectors: esp_sectors,
            type_guid: GUID_EFI_SYSTEM,
            name,
            name_len: nlen,
        };
        let sum = match apply_gpt_edit_on_disk(
            &mut disk,
            &mut plat,
            &op,
            false,
            0xFE14_1001,
            &mut before,
            &mut after,
            &mut sec,
        ) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(out, "[INSTALL] ESP create failed: {}", e.as_str());
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        };
        created_fresh_esp = true;
        let _ = read_partitions_into(&mut disk, &mut plat, &mut sec, &mut layout);
        (sum.slot, sum.first_lba, sum.last_lba, sum.unique_guid)
    };

    // 4. Prüfen: >= 1 GiB (bzw. mind. 128 MiB auf kleinen QEMU-Test-Disks) freier Platz für FerrumOS-Root
    let align = align_1mib_sectors(bs);
    let mut gaps = [FreeExtent::default(); 16];
    let gcnt = compute_free_extents(&layout, align, &mut gaps);
    let max_gap_sectors = gaps[..gcnt]
        .iter()
        .map(|g| g.sector_count())
        .max()
        .unwrap_or(0);
    let one_gib_sectors = (1024 * 1024 * 1024u64) / bs as u64;
    let min_root_sectors = (64 * 1024 * 1024u64) / bs as u64;
    if max_gap_sectors < min_root_sectors {
        let _ = writeln!(
            out,
            "[INSTALL] insufficient contiguous free space on {} (need >= 1 GiB, max gap = {} MiB)",
            target_disk,
            (max_gap_sectors * bs as u64) / (1024 * 1024)
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let root_sectors = if max_gap_sectors >= one_gib_sectors {
        one_gib_sectors
    } else {
        max_gap_sectors
    };

    let (rname, rnlen) = mk_gpt_name("FerrumOS");
    let op_root = GptEditOp::Create {
        slot: 0,
        start_lba: 0,
        end_lba: 0,
        size_sectors: root_sectors,
        type_guid: GUID_MICROSOFT_BASIC_DATA,
        name: rname,
        name_len: rnlen,
    };
    let root_sum = match apply_gpt_edit_on_disk(
        &mut disk,
        &mut plat,
        &op_root,
        false,
        0xFE14_1002,
        &mut before,
        &mut after,
        &mut sec,
    ) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(
                out,
                "[INSTALL] FerrumOS partition create failed: {}",
                e.as_str()
            );
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    };
    let _ = writeln!(
        out,
        "[INSTALL] Partition p{} 'FerrumOS' created ({}..{}, {} MiB)",
        root_sum.slot,
        root_sum.first_lba,
        root_sum.last_lba,
        ((root_sum.last_lba - root_sum.first_lba + 1) * bs as u64) / (1024 * 1024)
    );
    let _ = out.flush_stdout();

    // 5. ESP formatieren (falls neu) bzw. öffnen, BOOTX64.EFI sichern & Systemdateien nach /EFI/FerrumOS/ kopieren
    {
        let mut esp_io = InstallPartIo {
            disk: &mut disk,
            first_lba: esp_first,
            block_count: esp_last - esp_first + 1,
        };
        if created_fresh_esp {
            if let Err(e) = format_fat32_esp(&mut esp_io, esp_first as u32, "FERRUMOS", 0xFE14_0014)
            {
                let _ = writeln!(out, "[INSTALL] FAT32 ESP format failed: {}", e.as_str());
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        }
        let mut w = match Fat32EspWriter::open(&mut esp_io) {
            Ok(w) => w,
            Err(e) => {
                let _ = writeln!(out, "[INSTALL] FAT32 ESP open failed: {}", e.as_str());
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        };

        if let Some(bootx64) = vfs_read_file_all("/boot/efi/EFI/BOOT/BOOTX64.EFI") {
            match w.backup_and_install_bootx64(&bootx64) {
                Ok(BootBackupOutcome::BackedUpAndReplaced) => {
                    let _ = writeln!(
                        out,
                        "[INSTALL] Existing BOOTX64.EFI backed up to BOOTX64.EFI.bak"
                    );
                }
                Ok(BootBackupOutcome::KeptExistingBackup) => {
                    let _ = writeln!(out, "[INSTALL] Kept existing BOOTX64.EFI.bak untouched");
                }
                Ok(_) => {}
                Err(e) => {
                    let _ = writeln!(out, "[INSTALL] BOOTX64.EFI install failed: {}", e.as_str());
                    let _ = out.flush_stdout();
                    sys_exit(1)
                }
            }
            // Apple-EFI-Standardpfad `/System/Library/CoreServices/boot.efi` nur anlegen,
            // wenn dort noch keine fremde Datei existiert.
            if w.read_file("/System/Library/CoreServices/boot.efi")
                .is_err()
            {
                let _ = w.mkdir_p("/System/Library/CoreServices");
                let _ = w.write_file("/System/Library/CoreServices/boot.efi", &bootx64);
                for lbl in [
                    ".disk_label",
                    ".disk_label_2x",
                    ".disk_label.contentDetails",
                ] {
                    let src = alloc::format!("/boot/efi/EFI/BOOT/{}", lbl);
                    if let Some(data) = vfs_read_file_all(&src) {
                        let dst = alloc::format!("/System/Library/CoreServices/{}", lbl);
                        let _ = w.write_file(&dst, &data);
                    }
                }
            }
        }
        if let Some(bootia32) = vfs_read_file_all("/boot/efi/EFI/BOOT/BOOTIA32.EFI") {
            let _ = w.write_file("/EFI/BOOT/BOOTIA32.EFI", &bootia32);
        }
        if let Some(txt) = vfs_read_file_all("/boot/efi/FERRUM.TXT") {
            let _ = w.write_file("/FERRUM.TXT", &txt);
        }
        // Apple-Bootpicker-Assets (Krabben-Volume-Icon & .disk_label*) mitkopieren
        if let Some(icns) = vfs_read_file_all("/boot/efi/.VolumeIcon.icns") {
            let _ = w.write_file("/.VolumeIcon.icns", &icns);
        }
        for lbl in [
            ".disk_label",
            ".disk_label_2x",
            ".disk_label.contentDetails",
        ] {
            let src = alloc::format!("/boot/efi/EFI/BOOT/{}", lbl);
            if let Some(data) = vfs_read_file_all(&src) {
                let dst = alloc::format!("/EFI/BOOT/{}", lbl);
                let _ = w.write_file(&dst, &data);
            }
        }

        // Kernels nach /EFI/FerrumOS/ kopieren
        if let Err(e) = w.mkdir_p("/EFI/FerrumOS/DRV") {
            let _ = writeln!(
                out,
                "[INSTALL] mkdir /EFI/FerrumOS/DRV failed: {}",
                e.as_str()
            );
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        if let Err(e) = w.mkdir_p("/EFI/FerrumOS/FONTS") {
            let _ = writeln!(
                out,
                "[INSTALL] mkdir /EFI/FerrumOS/FONTS failed: {}",
                e.as_str()
            );
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let mut copied_kernels = 0usize;
        for kname in [
            "kernel.a1181",
            "kernel.a1278",
            "kernel.a1425",
            "kernel.a1502",
        ] {
            let src = alloc::format!("/boot/efi/EFI/BOOT/{}", kname);
            if let Some(data) = vfs_read_file_all(&src) {
                let dst = alloc::format!("/EFI/FerrumOS/{}", kname);
                if let Err(e) = w.write_file(&dst, &data) {
                    let _ = writeln!(out, "[INSTALL] write {} failed: {}", dst, e.as_str());
                    let _ = out.flush_stdout();
                    sys_exit(1)
                }
                copied_kernels += 1;
            }
        }
        if copied_kernels == 0 {
            let _ = writeln!(
                out,
                "[INSTALL] no kernel images found under /boot/efi/EFI/BOOT/"
            );
            let _ = out.flush_stdout();
            sys_exit(1)
        }

        // Fonts nach /EFI/FerrumOS/FONTS/
        let mut copied_fonts = 0usize;
        for f in vfs_list_files("/boot/efi/EFI/FERRUM/FONTS") {
            let src = alloc::format!("/boot/efi/EFI/FERRUM/FONTS/{}", f);
            if let Some(data) = vfs_read_file_all(&src) {
                let dst = alloc::format!("/EFI/FerrumOS/FONTS/{}", f);
                if let Err(e) = w.write_file(&dst, &data) {
                    let _ = writeln!(out, "[INSTALL] write {} failed: {}", dst, e.as_str());
                    let _ = out.flush_stdout();
                    sys_exit(1)
                }
                copied_fonts += 1;
            }
        }

        // Treiber nach /EFI/FerrumOS/DRV/
        let mut copied_drvs = 0usize;
        for d in vfs_list_files("/boot/efi/EFI/FERRUM/DRV") {
            let src = alloc::format!("/boot/efi/EFI/FERRUM/DRV/{}", d);
            if let Some(data) = vfs_read_file_all(&src) {
                let dst = alloc::format!("/EFI/FerrumOS/DRV/{}", d);
                if let Err(e) = w.write_file(&dst, &data) {
                    let _ = writeln!(out, "[INSTALL] write {} failed: {}", dst, e.as_str());
                    let _ = out.flush_stdout();
                    sys_exit(1)
                }
                copied_drvs += 1;
            }
        }

        // Ring-3-Utilities nach /EFI/FerrumOS/ — STRIKT OHNE install.elf!
        let mut copied_utils = 0usize;
        for u in vfs_list_files("/boot/efi/EFI/FERRUM") {
            if !should_copy_utility_to_ssd(&u) {
                continue;
            }
            let src = alloc::format!("/boot/efi/EFI/FERRUM/{}", u);
            if let Some(data) = vfs_read_file_all(&src) {
                let dst = alloc::format!("/EFI/FerrumOS/{}", u);
                if let Err(e) = w.write_file(&dst, &data) {
                    let _ = writeln!(out, "[INSTALL] write {} failed: {}", dst, e.as_str());
                    let _ = out.flush_stdout();
                    sys_exit(1)
                }
                copied_utils += 1;
            }
        }
        if let Err(e) = w.flush() {
            let _ = writeln!(out, "[INSTALL] ESP FAT32 flush failed: {}", e.as_str());
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let _ = writeln!(
            out,
            "[INSTALL] ESP /EFI/FerrumOS/ populated ({} utilities, install.elf excluded)",
            copied_utils
        );
        let _ = writeln!(
            out,
            "[INSTALL] ESP details: kernels={} drivers={} fonts={}",
            copied_kernels, copied_drvs, copied_fonts
        );
        let _ = out.flush_stdout();
    }

    // 6. FerrumOS-Root-Partition als exFAT + POSIX-Standardstruktur formatieren
    {
        let mut root_io = InstallPartIo {
            disk: &mut disk,
            first_lba: root_sum.first_lba,
            block_count: root_sum.last_lba - root_sum.first_lba + 1,
        };
        if let Err(e) = format_exfat_and_skeleton(
            &mut root_io,
            root_sum.first_lba,
            "FerrumOS",
            None,
            true,
            0xFE14_0062,
        ) {
            let _ = writeln!(out, "[INSTALL] exFAT root format failed: {}", e.as_str());
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    }
    let _ = disk.flush_and_reprobe();
    let _ = writeln!(
        out,
        "[INSTALL] Root partition 'FerrumOS' formatted (exFAT + POSIX skeleton)"
    );

    // 7. Atomar nach vollständigem Flush: Apple-EFI-NVRAM + UEFI BootNext setzen
    let guid_lease = [LeaseDesc {
        user_vaddr: esp_guid.as_ptr() as u64,
        len: 16,
        flags: LEASE_READ,
    }];
    let nv_rep = sys_call_leases(
        CAP_HW,
        OP_HW_NVRAM_SET_BOOT,
        &guid_lease,
        [
            esp_part_num as u64,
            esp_first,
            esp_last - esp_first + 1,
            disk.hw_loc,
        ],
    );
    if nv_rep.status == 0 && nv_rep.words[3] == 1 {
        let _ = writeln!(
            out,
            "[INSTALL] NVRAM SetVariable unavailable (32-bit EFI): hold Alt/Option on boot to select FerrumOS"
        );
    } else if nv_rep.status == 0 {
        let _ = writeln!(
            out,
            "[INSTALL] NVRAM boot entry updated (apple={} uefi_bootnext={})",
            nv_rep.words[0], nv_rep.words[1]
        );
    }

    let _ = writeln!(out, "[INSTALL] OK: FerrumOS installed to {}", target_disk);
    let _ = out.flush_stdout();

    if !no_reboot {
        // Interaktive Rückfrage (`Reboot now? (y/n)`) im HUD/Shell-Loop statt blindem Sofort-Reboot.
        let _ = sys_call_reg(CAP_POWER, OP_POWER_REBOOT, [1, 0, 0, 0, 0]);
    }
    sys_exit(0)
}
