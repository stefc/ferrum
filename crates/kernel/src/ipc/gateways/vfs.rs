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
    OP_VFS_CHDIR, OP_VFS_COPY_MOVE, OP_VFS_GET_CWD, OP_VFS_LIST_MOUNTS, OP_VFS_MKDIR,
    OP_VFS_MKFS_EXFAT, OP_VFS_MOUNT, OP_VFS_READDIR, OP_VFS_READ_RANGE, OP_VFS_RM, OP_VFS_RMDIR,
    OP_VFS_STAT, OP_VFS_UMOUNT, OP_VFS_WRITE_FILE,
};

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::ipc::lease::read_lease_into_kernel_buf;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::proc::elf_cache::KernelFrameBackend;
use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ, RIGHT_WRITE};
use crate::proc::table::LeaseDesc;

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
fn map_fs_err_code(e: crate::fs::VfsErr) -> u64 {
    e.to_gateway_code()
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
                OP_VFS_MOUNT | OP_VFS_UMOUNT | OP_VFS_MKFS_EXFAT => {
                    dispatch_vfs_admin(op_code, words, client_pml4, leases)
                }
                _ => Err(Errno::InvalidArgs),
            }
        }
        _ => Err(Errno::InvalidArgs),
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
                Ok(wire) => {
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
                        raw.extend_from_slice(&e.to_bytes());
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
            let want = (out_lease.len as usize).min(ferrum_common::uabi::DRV_XFER_SHMEM_BYTES);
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
            let mounts_wire: Vec<VfsMountWire> =
                with_active_shell_ctx(|ctx| Ok(ctx.vfs.list_mounts(with_stats)))?;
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
                Ok(ctx.vfs.write_file_opts(&target, &data, append))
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
                Ok(ctx.vfs.copy_move(&src, &dst, is_move))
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
            if ctx.vfs.has_mount_for("/boot/efi") {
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
            Ok(meta) if meta.kind == ferrum_common::uabi_wire::VFS_KIND_DIR => {
                ctx.vfs.set_cwd(target);
                Ok(Ok(()))
            }
            Ok(_) => Ok(Err(crate::fs::VfsErr::NotADirectory)),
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

    match op_code {
        OP_VFS_MOUNT => {
            let dev_spec = read_path_lease(client_pml4, leases, 0, false)?;
            let mp = read_path_lease(client_pml4, leases, 1, false)?;
            let mode = match words[0] {
                1 => Some(crate::fs::MountMode::ReadOnly),
                2 => Some(crate::fs::MountMode::ReadWrite),
                _ => None,
            };
            let res = with_active_shell_ctx(|ctx| Ok(ctx.vfs.mount_by_dev(&dev_spec, &mp, mode)))?;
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
        OP_VFS_MKFS_EXFAT => {
            let part_spec = read_path_lease(client_pml4, leases, 0, false)?;
            let label = read_path_lease(client_pml4, leases, 1, true)?;
            let cluster_kib = words[0] as u32;
            let create_skeleton = words[1] != 0;
            let res = with_active_shell_ctx(|ctx| {
                Ok(ctx
                    .vfs
                    .mkfs_exfat(&part_spec, &label, cluster_kib, create_skeleton))
            })?;
            match res {
                Ok(summary) => {
                    if let Some(out_lease) = leases.get(2) {
                        let max_pa = crate::mm::paging::detect_max_phys_bits();
                        let backend = KernelFrameBackend;
                        let bytes = summary.as_bytes();
                        let take = bytes.len().min(out_lease.len as usize);
                        let _ = write_lease_from_kernel_buf(
                            client_pml4,
                            out_lease,
                            0,
                            &bytes[..take],
                            max_pa,
                            &backend,
                        )?;
                        return Ok([0, take as u64, 0, 0, 0]);
                    }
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
