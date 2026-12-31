//! RPC-Hauptschleife (`drv_main`) und Shared-Memory-Helfer für `vfs-server.elf`.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use ferrum_common::drv_ipc::{
    OP_VFS_SRV_AUTOMOUNT, OP_VFS_SRV_CHECK_VALID_PATH, OP_VFS_SRV_COPY_MOVE,
    OP_VFS_SRV_LIST_MOUNTS, OP_VFS_SRV_MKDIR, OP_VFS_SRV_MKFS_EXFAT, OP_VFS_SRV_MOUNT,
    OP_VFS_SRV_READDIR, OP_VFS_SRV_READ_RANGE, OP_VFS_SRV_RM, OP_VFS_SRV_RMDIR, OP_VFS_SRV_STAT,
    OP_VFS_SRV_SYNC_ALL, OP_VFS_SRV_UMOUNT, OP_VFS_SRV_UNMOUNT_DISK_IDS, OP_VFS_SRV_WRITE_FILE,
    VFS_ERR_OK,
};
use ferrum_common::uabi::{
    CAP_DRV_PEER_SHMEM, CAP_DRV_XFER_SHMEM, DRV_XFER_SHMEM_BYTES, OP_DRV_INJECT_FAULT_COMMON,
};
use ferrum_common::uabi_wire::{VfsEntryWire, VfsMountWire};
use ferrum_user_rt::syscall::{sys_mem_map, sys_recv, sys_reply, MEM_MAP_FLAG_WRITE};

use crate::mount::{MountMode, MAX_MOUNTS};
use crate::state::VfsServerState;
use ferrum_vfs_server::path::{dir_entry_to_wire, map_fs_error, resolve_canonical_path};

/// Legacy-Ping-Opcodes.
const OP_VFS_PING: u16 = 0x0001;
const OP_VFS_STATUS: u16 = 0x0002;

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
            OP_VFS_SRV_MKFS_EXFAT => {
                let part_len = (msg.words[0] as usize).min(64);
                let label_len = (msg.words[1] as usize).min(64);
                let cluster_kib = msg.words[2] as u32;
                let create_skeleton = msg.words[3] != 0;
                let part_spec = read_str_from_shm(xfer_ptr, 0, part_len);
                let label = read_str_from_shm(xfer_ptr, part_len, label_len);
                match state.mkfs_exfat(
                    part_spec.trim(),
                    label.trim(),
                    cluster_kib,
                    create_skeleton,
                    peer_shm_ptr,
                ) {
                    Ok(summary) => {
                        let b = summary.as_bytes();
                        let take = b.len().min(512);
                        if !xfer_ptr.is_null() {
                            unsafe {
                                core::ptr::copy_nonoverlapping(b.as_ptr(), xfer_ptr, take);
                            }
                        }
                        let _ = sys_reply(msg.reply_cap, 0, [VFS_ERR_OK, take as u64, 0, 0, 0]);
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, 0, [map_fs_error(e), 0, 0, 0, 0]);
                    }
                }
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
