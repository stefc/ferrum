//! Ring-0-Dateisystem-Gateways („Pseudo-Inboxes“) für `fsutils.elf` und `dmesg --save`:
//! - `VfsGateway` (Slot `5`): Read-Only (`RIGHT_READ`: `pwd`, `ls`, `cat`, `stat`, `df`, `mount` list)
//!   und Read/Write (`RIGHT_WRITE`: `write`, `touch`, `mkdir`, `rm`, `rmdir`, `cp`, `mv`, `dmesg --save`)
//!   unter strikter Durchsetzung der `WriteProtectPolicy` (`/boot/efi` strikt `FAT32 ro`!).
//! - `VfsChdir` (Slot `10`): Exklusiv für `cd` (`OP_VFS_CHDIR`, mutiert Session-`cwd`).
//! - `VfsAdmin` (Slot `11`): Exklusiv für `mount` & `umount` (`OP_VFS_MOUNT`, `OP_VFS_UMOUNT`).

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use alloc::string::String;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use alloc::vec::Vec;

use ferrum_common::uabi::{
    OP_VFS_CHDIR, OP_VFS_COPY_MOVE, OP_VFS_GET_CWD, OP_VFS_LIST_MOUNTS, OP_VFS_MKDIR, OP_VFS_MOUNT,
    OP_VFS_READDIR, OP_VFS_READ_RANGE, OP_VFS_RM, OP_VFS_RMDIR, OP_VFS_STAT, OP_VFS_UMOUNT,
    OP_VFS_WRITE_FILE,
};

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::ipc::lease::read_lease_into_kernel_buf;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::proc::elf_cache::KernelFrameBackend;
use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ, RIGHT_WRITE};
use crate::proc::table::LeaseDesc;

/// Maximale Dateigröße für `OP_VFS_COPY_MOVE` (`8 MiB`, identisch zum bisherigen Ring-0-Limit).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const COPY_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Maximale Pfadlänge pro VFS-Request (`256 B`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MAX_VFS_PATH_BYTES: usize = 256;

/// Liest einen UTF-8-Pfad `SMAP`-sicher aus `leases[idx]` (`LEASE_READ`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn read_path_lease(
    client_pml4: u64,
    leases: &[LeaseDesc],
    idx: usize,
    allow_empty: bool,
) -> Result<String, Errno> {
    let lease = leases.get(idx).ok_or(Errno::LeaseBounds)?;
    let len = lease.len as usize;
    if len == 0 {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err(Errno::InvalidArgs)
        };
    }
    if len > MAX_VFS_PATH_BYTES {
        return Err(Errno::InvalidArgs);
    }
    let mut buf = alloc::vec![0u8; len];
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let backend = KernelFrameBackend;
    let got = read_lease_into_kernel_buf(client_pml4, lease, 0, &mut buf, max_pa, &backend)?;
    let s = core::str::from_utf8(&buf[..got]).map_err(|_| Errno::InvalidArgs)?;
    Ok(String::from(s))
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn fs_dir_entry_to_wire(e: &ferrum_hal::fs::FsDirEntry) -> ferrum_common::uabi_wire::VfsEntryWire {
    use ferrum_common::uabi::copy_fixed_str;
    use ferrum_common::uabi_wire::{VfsEntryWire, VFS_KIND_DIR, VFS_KIND_FILE};
    let (has_time, year, month, day, hour, minute) = match e.modified {
        Some(ts) => (1u8, ts.year, ts.month, ts.day, ts.hour, ts.minute),
        None => (0u8, 0, 0, 0, 0, 0),
    };
    VfsEntryWire {
        size: e.size,
        kind: if e.kind == ferrum_hal::fs::FsNodeKind::Directory {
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

/// Bedient `VfsGateway` (`RIGHT_READ`/`RIGHT_WRITE`), `VfsChdir` und `VfsAdmin`.
#[inline(never)]
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    match kind {
        KernelServiceKind::VfsGateway => match op_code {
            OP_VFS_GET_CWD | OP_VFS_STAT | OP_VFS_READDIR | OP_VFS_READ_RANGE
            | OP_VFS_LIST_MOUNTS => {
                if (rights & RIGHT_READ) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                dispatch_vfs_ro(op_code, words, client_pml4, leases)
            }
            OP_VFS_WRITE_FILE | OP_VFS_MKDIR | OP_VFS_RM | OP_VFS_RMDIR | OP_VFS_COPY_MOVE => {
                if (rights & RIGHT_WRITE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                dispatch_vfs_rw(op_code, words, client_pml4, leases)
            }
            _ => Err(Errno::InvalidArgs),
        },
        KernelServiceKind::VfsChdir => {
            if (rights & RIGHT_WRITE) == 0 || op_code != OP_VFS_CHDIR {
                return Err(Errno::InvalidHandle);
            }
            dispatch_vfs_chdir(client_pml4, leases)
        }
        KernelServiceKind::VfsAdmin => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            match op_code {
                OP_VFS_MOUNT | OP_VFS_UMOUNT => {
                    dispatch_vfs_admin(op_code, words, client_pml4, leases)
                }
                _ => Err(Errno::InvalidArgs),
            }
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn map_fs_err_code(e: ferrum_hal::fs::FsError) -> u64 {
    use ferrum_hal::fs::FsError;
    match e {
        FsError::NotFound => 1,
        FsError::NotADirectory => 2,
        FsError::IsADirectory => 3,
        FsError::ReadOnlyMount | FsError::ReadOnlyFilesystem | FsError::WriteProtected => 4,
        FsError::AlreadyExists => 5,
        FsError::DirectoryNotEmpty => 6,
        FsError::InvalidFileName | FsError::OutOfBounds => 7,
        FsError::DiskFull => 8,
        FsError::Io(_) => 9,
        _ => 10,
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_vfs_ro(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use crate::ipc::gateways::{
        with_active_shell_ctx, write_bytes_to_lease, write_text_chunk_to_lease,
    };
    use crate::ipc::lease::write_lease_from_kernel_buf;
    use ferrum_common::uabi::copy_fixed_str;
    use ferrum_common::uabi_wire::{VfsEntryWire, VfsMountWire};

    match op_code {
        OP_VFS_GET_CWD => {
            let want_prev = words[0] == 1;
            let s = with_active_shell_ctx(|ctx| {
                Ok(String::from(if want_prev {
                    ctx.vfs.prev_cwd()
                } else {
                    ctx.vfs.cwd()
                }))
            })?;
            write_text_chunk_to_lease(&s, 0, client_pml4, leases)
        }
        OP_VFS_STAT => {
            let raw_path = read_path_lease(client_pml4, leases, 0, true)?;
            let out_lease = leases.get(1).ok_or(Errno::LeaseBounds)?;
            let res = with_active_shell_ctx(|ctx| {
                let target = if raw_path.is_empty() {
                    String::from(ctx.vfs.cwd())
                } else {
                    ctx.vfs.resolve(&raw_path)
                };
                Ok(ctx
                    .vfs
                    .stat_path(&target, ctx.storage, ctx.usb_sub, ctx.plat))
            })?;
            match res {
                Ok(meta) => {
                    let wire = fs_dir_entry_to_wire(&meta);
                    let max_pa = crate::mm::paging::detect_max_phys_bits();
                    let backend = KernelFrameBackend;
                    let _ = write_lease_from_kernel_buf(
                        client_pml4,
                        out_lease,
                        0,
                        &wire.to_bytes(),
                        max_pa,
                        &backend,
                    )?;
                    Ok([0, 0, 0, 0, 0])
                }
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_READDIR => {
            let raw_path = read_path_lease(client_pml4, leases, 0, true)?;
            let out_lease = leases.get(1).ok_or(Errno::LeaseBounds)?;
            let start_idx = words[0] as usize;
            let res = with_active_shell_ctx(|ctx| {
                let target = if raw_path.is_empty() {
                    String::from(ctx.vfs.cwd())
                } else {
                    ctx.vfs.resolve(&raw_path)
                };
                let mut entries = Vec::new();
                match ctx
                    .vfs
                    .read_dir(&target, ctx.storage, ctx.usb_sub, ctx.plat, &mut entries)
                {
                    Ok(()) => Ok(Ok(entries)),
                    Err(fe) => Ok(Err(fe)),
                }
            })?;
            match res {
                Ok(entries) => {
                    let total = entries.len();
                    if start_idx >= total {
                        return Ok([0, 0, total as u64, 0, 0]);
                    }
                    let max_entries = (out_lease.len as usize) / VfsEntryWire::SIZE;
                    if max_entries == 0 {
                        return Err(Errno::LeaseBounds);
                    }
                    let take = (total - start_idx).min(max_entries);
                    let mut raw = Vec::with_capacity(take * VfsEntryWire::SIZE);
                    for e in &entries[start_idx..start_idx + take] {
                        raw.extend_from_slice(&fs_dir_entry_to_wire(e).to_bytes());
                    }
                    let max_pa = crate::mm::paging::detect_max_phys_bits();
                    let backend = KernelFrameBackend;
                    let _ = write_lease_from_kernel_buf(
                        client_pml4,
                        out_lease,
                        0,
                        &raw,
                        max_pa,
                        &backend,
                    )?;
                    Ok([0, take as u64, total as u64, 0, 0])
                }
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_READ_RANGE => {
            let raw_path = read_path_lease(client_pml4, leases, 0, false)?;
            let out_lease = leases.get(1).ok_or(Errno::LeaseBounds)?;
            let offset = words[0];
            let want = (out_lease.len as usize).min(4096);
            if want == 0 {
                return Ok([0, 0, 0, 0, 0]);
            }
            let mut tmp = alloc::vec![0u8; want];
            let res = with_active_shell_ctx(|ctx| {
                let target = ctx.vfs.resolve(&raw_path);
                Ok(ctx.vfs.read_file_range(
                    &target,
                    offset,
                    &mut tmp,
                    ctx.storage,
                    ctx.usb_sub,
                    ctx.plat,
                ))
            })?;
            match res {
                Ok(got) => {
                    if got > 0 {
                        let max_pa = crate::mm::paging::detect_max_phys_bits();
                        let backend = KernelFrameBackend;
                        let _ = write_lease_from_kernel_buf(
                            client_pml4,
                            out_lease,
                            0,
                            &tmp[..got],
                            max_pa,
                            &backend,
                        )?;
                    }
                    Ok([0, got as u64, 0, 0, 0])
                }
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_LIST_MOUNTS => {
            let with_stats = words[0] != 0;
            let mounts_wire: Vec<VfsMountWire> = with_active_shell_ctx(|ctx| {
                let mut out = Vec::with_capacity(ctx.vfs.mounts.len());
                for m in &mut ctx.vfs.mounts {
                    let fs_kind_u8 = match m.fs_kind {
                        ferrum_hal::fs::FsKind::Fat32 => 1u8,
                        ferrum_hal::fs::FsKind::ExFat => 2u8,
                    };
                    let mut cluster_size = 0u32;
                    let mut total_clusters = 0u32;
                    let mut free_clusters = -1i64;
                    let mut label_str = m.label.clone();
                    if with_stats {
                        let mut io = crate::fs::KernelPartitionIo {
                            disks: &mut ctx.storage.disks,
                            usb: ctx.usb_sub,
                            plat: ctx.plat,
                            pref: m.pref,
                            read_only: m.mode == crate::fs::MountMode::ReadOnly,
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
                        is_rw: u8::from(m.mode == crate::fs::MountMode::ReadWrite),
                        mountpoint: copy_fixed_str::<24>(&m.mountpoint),
                        device_name: copy_fixed_str::<16>(&m.device_name),
                        label: copy_fixed_str::<32>(&label_str),
                    });
                }
                Ok(out)
            })?;
            let mut raw = Vec::with_capacity(mounts_wire.len() * VfsMountWire::SIZE);
            for m in &mounts_wire {
                raw.extend_from_slice(&m.to_bytes());
            }
            if !raw.is_empty() {
                let _ = write_bytes_to_lease(&raw, client_pml4, leases)?;
            }
            Ok([mounts_wire.len() as u64, 0, 0, 0, 0])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_vfs_ro(
    _op_code: u16,
    _words: [u64; 5],
    _client_pml4: u64,
    _leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_vfs_rw(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use crate::ipc::gateways::with_active_shell_ctx;

    match op_code {
        OP_VFS_WRITE_FILE => {
            let raw_path = read_path_lease(client_pml4, leases, 0, false)?;
            let data_lease = leases.get(1).ok_or(Errno::LeaseBounds)?;
            let append = words[0] != 0;
            let dlen = (data_lease.len as usize).min(4096);
            let mut data = alloc::vec![0u8; dlen];
            if dlen > 0 {
                let max_pa = crate::mm::paging::detect_max_phys_bits();
                let backend = KernelFrameBackend;
                let got = read_lease_into_kernel_buf(
                    client_pml4,
                    data_lease,
                    0,
                    &mut data,
                    max_pa,
                    &backend,
                )?;
                data.truncate(got);
            }
            let res = with_active_shell_ctx(|ctx| {
                let target = ctx.vfs.resolve(&raw_path);
                if target == "/boot/efi" || target.starts_with("/boot/efi/") {
                    return Ok(Err(ferrum_hal::fs::FsError::ReadOnlyFilesystem));
                }
                if append {
                    let mut combined = Vec::new();
                    if let Ok(meta) = ctx
                        .vfs
                        .stat_path(&target, ctx.storage, ctx.usb_sub, ctx.plat)
                    {
                        let existing_len = meta.size.min(256 * 1024) as usize;
                        combined.resize(existing_len, 0);
                        let mut off = 0u64;
                        while (off as usize) < existing_len {
                            let want = (existing_len - off as usize).min(4096);
                            match ctx.vfs.read_file_range(
                                &target,
                                off,
                                &mut combined[off as usize..off as usize + want],
                                ctx.storage,
                                ctx.usb_sub,
                                ctx.plat,
                            ) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => off += n as u64,
                            }
                        }
                        combined.truncate(off as usize);
                    }
                    combined.extend_from_slice(&data);
                    Ok(ctx
                        .vfs
                        .write_file(&target, &combined, ctx.storage, ctx.usb_sub, ctx.plat))
                } else {
                    Ok(ctx
                        .vfs
                        .write_file(&target, &data, ctx.storage, ctx.usb_sub, ctx.plat))
                }
            })?;
            match res {
                Ok(()) => Ok([0, data.len() as u64, 0, 0, 0]),
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_MKDIR => {
            let raw_path = read_path_lease(client_pml4, leases, 0, false)?;
            let res = with_active_shell_ctx(|ctx| {
                let target = ctx.vfs.resolve(&raw_path);
                Ok(ctx
                    .vfs
                    .create_dir(&target, ctx.storage, ctx.usb_sub, ctx.plat))
            })?;
            match res {
                Ok(()) => Ok([0; 5]),
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_RM => {
            let raw_path = read_path_lease(client_pml4, leases, 0, false)?;
            let res = with_active_shell_ctx(|ctx| {
                let target = ctx.vfs.resolve(&raw_path);
                Ok(ctx
                    .vfs
                    .remove_file(&target, ctx.storage, ctx.usb_sub, ctx.plat))
            })?;
            match res {
                Ok(()) => Ok([0; 5]),
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_RMDIR => {
            let raw_path = read_path_lease(client_pml4, leases, 0, false)?;
            let res = with_active_shell_ctx(|ctx| {
                let target = ctx.vfs.resolve(&raw_path);
                Ok(ctx
                    .vfs
                    .remove_dir(&target, ctx.storage, ctx.usb_sub, ctx.plat))
            })?;
            match res {
                Ok(()) => Ok([0; 5]),
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_COPY_MOVE => {
            let raw_src = read_path_lease(client_pml4, leases, 0, false)?;
            let raw_dst = read_path_lease(client_pml4, leases, 1, false)?;
            let is_move = words[0] != 0;
            let res = with_active_shell_ctx(|ctx| {
                let src = ctx.vfs.resolve(&raw_src);
                let dst = ctx.vfs.resolve(&raw_dst);
                let meta = match ctx.vfs.stat_path(&src, ctx.storage, ctx.usb_sub, ctx.plat) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                if meta.kind == ferrum_hal::fs::FsNodeKind::Directory {
                    return Ok(Err(ferrum_hal::fs::FsError::IsADirectory));
                }
                if meta.size > COPY_MAX_BYTES {
                    return Ok(Err(ferrum_hal::fs::FsError::DiskFull));
                }
                let mut data = alloc::vec![0u8; meta.size as usize];
                let mut off = 0u64;
                while off < meta.size {
                    let want = (meta.size - off).min(4096) as usize;
                    match ctx.vfs.read_file_range(
                        &src,
                        off,
                        &mut data[off as usize..off as usize + want],
                        ctx.storage,
                        ctx.usb_sub,
                        ctx.plat,
                    ) {
                        Ok(0) => break,
                        Ok(n) => off += n as u64,
                        Err(e) => return Ok(Err(e)),
                    }
                }
                data.truncate(off as usize);
                if let Err(e) = ctx
                    .vfs
                    .write_file(&dst, &data, ctx.storage, ctx.usb_sub, ctx.plat)
                {
                    return Ok(Err(e));
                }
                if is_move {
                    if let Err(e) = ctx
                        .vfs
                        .remove_file(&src, ctx.storage, ctx.usb_sub, ctx.plat)
                    {
                        return Ok(Err(e));
                    }
                }
                Ok(Ok(data.len() as u64))
            })?;
            match res {
                Ok(n) => Ok([0, n, 0, 0, 0]),
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_vfs_rw(
    _op_code: u16,
    _words: [u64; 5],
    _client_pml4: u64,
    _leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_vfs_chdir(client_pml4: u64, leases: &[LeaseDesc]) -> Result<[u64; 5], Errno> {
    use crate::ipc::gateways::with_active_shell_ctx;
    use crate::ipc::services::{PendingShellAction, ACTIVE_EXEC_STATE};

    let raw_arg = read_path_lease(client_pml4, leases, 0, true)?;
    let res = with_active_shell_ctx(|ctx| {
        let target = if raw_arg.is_empty() {
            if ctx.vfs.find_mount_idx("/boot/efi").is_some() {
                String::from("/boot/efi")
            } else {
                String::from("/")
            }
        } else if raw_arg == "-" {
            String::from(ctx.vfs.prev_cwd())
        } else {
            ctx.vfs.resolve(&raw_arg)
        };
        match ctx
            .vfs
            .stat_path(&target, ctx.storage, ctx.usb_sub, ctx.plat)
        {
            Ok(meta) if meta.kind == ferrum_hal::fs::FsNodeKind::Directory => {
                ctx.vfs.set_cwd(target);
                Ok(Ok(()))
            }
            Ok(_) => Ok(Err(ferrum_hal::fs::FsError::NotADirectory)),
            Err(e) => Ok(Err(e)),
        }
    })?;
    match res {
        Ok(()) => {
            ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::RefreshPanel;
            Ok([0; 5])
        }
        Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_vfs_chdir(_client_pml4: u64, _leases: &[LeaseDesc]) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_vfs_admin(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use crate::ipc::gateways::with_active_shell_ctx;
    use crate::ipc::lease::write_lease_from_kernel_buf;
    use crate::ipc::services::{PendingShellAction, ACTIVE_EXEC_STATE};
    use ferrum_common::uabi::copy_fixed_str;
    use ferrum_common::uabi_wire::VfsMountWire;

    match op_code {
        OP_VFS_MOUNT => {
            let dev_spec = read_path_lease(client_pml4, leases, 0, false)?;
            let mp = read_path_lease(client_pml4, leases, 1, false)?;
            let mode = match words[0] {
                1 => Some(crate::fs::MountMode::ReadOnly),
                2 => Some(crate::fs::MountMode::ReadWrite),
                _ => None,
            };
            let res = with_active_shell_ctx(|ctx| {
                let Some((didx, Some(pidx))) =
                    crate::drivers::storage::resolve_target(ctx.storage, &dev_spec)
                else {
                    return Ok(Err(ferrum_hal::fs::FsError::NotFound));
                };
                let Some(pref) = ctx.storage.disks[didx].partition_ref(pidx) else {
                    return Ok(Err(ferrum_hal::fs::FsError::InvalidFileName));
                };
                match ctx.vfs.mount_partition(
                    crate::fs::MountRequest {
                        mountpoint: &mp,
                        device_name: &dev_spec,
                        pref,
                        requested_mode: mode,
                    },
                    ctx.storage,
                    ctx.usb_sub,
                    ctx.plat,
                ) {
                    Ok((stats, actual_mode)) => {
                        let fs_k = match stats.kind {
                            ferrum_hal::fs::FsKind::Fat32 => 1u8,
                            ferrum_hal::fs::FsKind::ExFat => 2u8,
                        };
                        Ok(Ok(VfsMountWire {
                            cluster_size_bytes: stats.cluster_size_bytes,
                            total_clusters: stats.total_clusters,
                            free_clusters: stats.free_clusters.map_or(-1, |v| v as i64),
                            fs_kind: fs_k,
                            is_rw: u8::from(actual_mode == crate::fs::MountMode::ReadWrite),
                            mountpoint: copy_fixed_str::<24>(&mp),
                            device_name: copy_fixed_str::<16>(&dev_spec),
                            label: copy_fixed_str::<32>(&stats.label),
                        }))
                    }
                    Err(e) => Ok(Err(e)),
                }
            })?;
            match res {
                Ok(wire) => {
                    if let Some(out_lease) = leases.get(2) {
                        let max_pa = crate::mm::paging::detect_max_phys_bits();
                        let backend = KernelFrameBackend;
                        let _ = write_lease_from_kernel_buf(
                            client_pml4,
                            out_lease,
                            0,
                            &wire.to_bytes(),
                            max_pa,
                            &backend,
                        )?;
                    }
                    Ok([0; 5])
                }
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        OP_VFS_UMOUNT => {
            let mp = read_path_lease(client_pml4, leases, 0, false)?;
            let res = with_active_shell_ctx(|ctx| {
                Ok(ctx.vfs.unmount(&mp, ctx.storage, ctx.usb_sub, ctx.plat))
            })?;
            match res {
                Ok(()) => {
                    ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::RefreshPanel;
                    Ok([0; 5])
                }
                Err(fe) => Ok([map_fs_err_code(fe), 0, 0, 0, 0]),
            }
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_vfs_admin(
    _op_code: u16,
    _words: [u64; 5],
    _client_pml4: u64,
    _leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::handle::RIGHT_CALL;

    #[test]
    fn vfs_gateway_strictly_isolates_ro_rw_chdir_and_admin() {
        // Read-Only VfsGateway (wie `ls`/`cat`) darf KEINE Schreib-Ops ausführen!
        for rw_op in [
            OP_VFS_WRITE_FILE,
            OP_VFS_MKDIR,
            OP_VFS_RM,
            OP_VFS_RMDIR,
            OP_VFS_COPY_MOVE,
        ] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::VfsGateway,
                    RIGHT_CALL | RIGHT_READ,
                    rw_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle),
                "RW op 0x{:X} muss ohne RIGHT_WRITE scheitern",
                rw_op
            );
        }

        // VfsChdir ohne RIGHT_WRITE scheitert!
        assert_eq!(
            dispatch(
                KernelServiceKind::VfsChdir,
                RIGHT_CALL | RIGHT_READ,
                OP_VFS_CHDIR,
                [0; 5],
                0,
                &[],
            ),
            Err(Errno::InvalidHandle)
        );

        // VfsAdmin ohne RIGHT_WRITE scheitert!
        assert_eq!(
            dispatch(
                KernelServiceKind::VfsAdmin,
                RIGHT_CALL | RIGHT_READ,
                OP_VFS_MOUNT,
                [0; 5],
                0,
                &[],
            ),
            Err(Errno::InvalidHandle)
        );
        assert_eq!(
            dispatch(
                KernelServiceKind::VfsAdmin,
                RIGHT_CALL | RIGHT_READ,
                OP_VFS_UMOUNT,
                [0; 5],
                0,
                &[],
            ),
            Err(Errno::InvalidHandle)
        );
    }
}
