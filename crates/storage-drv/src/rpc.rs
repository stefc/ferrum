//! RPC-Hauptschleife (`drv_main`) und Shared-Memory-Helfer für `storage-drv.elf`.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use ferrum_common::drv_ipc::{
    StorageCtrlSpecWire, StoragePartWire, MAX_STORAGE_DRV_CONTROLLERS, MAX_STORAGE_PART_ENTRIES,
    OP_BLK_BOOT_SUMMARY, OP_BLK_FORMAT_GPT, OP_BLK_FORMAT_LSBLK, OP_BLK_GPT_EDIT,
    OP_BLK_GPT_VERIFY, OP_BLK_INIT_CONTROLLERS, OP_BLK_INSTALL_RAW_IO, OP_BLK_LIST_NAMES,
    OP_BLK_PART_FLUSH, OP_BLK_PART_LIST, OP_BLK_PART_READ, OP_BLK_PART_UNLOCK_RW,
    OP_BLK_PART_WRITE, OP_BLK_READ_HEX, OP_BLK_REBIND_USB, OP_BLK_SHUTDOWN_ALL, OP_BLK_TEST_WRITE,
    OP_BLK_UNLOCK_TEST,
};
use ferrum_common::uabi::{
    CAP_DRV_DMA_POOL, CAP_DRV_PEER_SHMEM, CAP_DRV_XFER_SHMEM, DRV_XFER_SHMEM_BYTES,
    OP_DRV_INJECT_FAULT_COMMON,
};
use ferrum_hal_storage::{GptPartitionKind, WriteGuardMode, WriteProtectPolicy};
use ferrum_storage_drv::wprot::{
    authorize_write, is_immutable_protected_guid, PartitionAccessToken, PartitionPolicyEntry,
    ERRNO_WRITE_PROTECTED,
};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::syscall::{sys_mem_map, sys_recv, sys_reply, MEM_MAP_FLAG_WRITE};

use crate::disk::{with_disk_io, DiskBackend, DiskId, RegisteredDisk};
use crate::state::StorageServerState;

/// Zusätzlicher `SharedMem`-Slot für `storage-drv` <-> `usb-drv` Bulk-Daten (vom Supervisor vergeben).
const CAP_STORAGE_USB_SHMEM: u32 = 14;

/// Legacy-Ping-Opcodes.
const OP_BLK_PING: u16 = 0x0001;
const OP_BLK_STATUS: u16 = 0x0002;

fn write_str_to_shm(dst: *mut u8, s: &str) -> usize {
    if dst.is_null() {
        return 0;
    }
    let bytes = s.as_bytes();
    let n = bytes.len().min(DRV_XFER_SHMEM_BYTES);
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n);
    }
    n
}

fn read_str_from_shm(src: *const u8, len: usize) -> String {
    if src.is_null() || len == 0 {
        return String::new();
    }
    let n = len.min(256);
    let mut tmp = vec![0u8; n];
    unsafe {
        core::ptr::copy_nonoverlapping(src, tmp.as_mut_ptr(), n);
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
    let mut plat = UserHalPlatform::new(CAP_DRV_DMA_POOL, 2_500_000_000);
    let xfer_ptr = map_rw_shm(CAP_DRV_XFER_SHMEM);
    let vfs_peer_ptr = map_rw_shm(CAP_DRV_PEER_SHMEM);
    let usb_shm_ptr = map_rw_shm(CAP_STORAGE_USB_SHMEM);

    let mut state = StorageServerState::new();
    let mut part_io_buf: Vec<u8> = Vec::new();

    loop {
        let msg = sys_recv(0, 0);
        if msg.status != 0 || msg.is_pulse {
            continue;
        }

        match msg.op_code {
            OP_BLK_PING => {
                let _ = sys_reply(msg.reply_cap, 0, [0x5354_4F52, 0, 0, 0, 0]);
            }
            OP_BLK_STATUS => {
                let total_parts: usize = state.disks.iter().map(|d| d.layout.count).sum();
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [state.disks.len() as u64, total_parts as u64, 0, 0, 0],
                );
            }
            OP_BLK_INIT_CONTROLLERS => {
                let count = (msg.words[0] as usize).min(MAX_STORAGE_DRV_CONTROLLERS);
                let mut specs = Vec::with_capacity(count);
                if !xfer_ptr.is_null() {
                    for i in 0..count {
                        let mut raw = [0u8; StorageCtrlSpecWire::SIZE];
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                xfer_ptr.add(i * StorageCtrlSpecWire::SIZE),
                                raw.as_mut_ptr(),
                                StorageCtrlSpecWire::SIZE,
                            );
                        }
                        if let Some(sp) = StorageCtrlSpecWire::from_le_bytes(&raw) {
                            specs.push(sp);
                        }
                    }
                }
                state.init_controllers(&specs, usb_shm_ptr, &mut plat);
                let total_parts: usize = state.disks.iter().map(|d| d.layout.count).sum();
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [state.disks.len() as u64, total_parts as u64, 0, 0, 0],
                );
            }
            OP_BLK_REBIND_USB => {
                let mut detached: Vec<u32> = Vec::new();
                let mut kept = Vec::new();
                for d in state.disks.drain(..) {
                    match d.backend {
                        DiskBackend::UsbBot(_) => detached.push(d.id.pack()),
                        other => kept.push(RegisteredDisk {
                            backend: other,
                            ..d
                        }),
                    }
                }
                state.disks = kept;
                let mut scratch = vec![0u8; 4096];
                let bound = state.init_usb_bot_disks(usb_shm_ptr, &mut plat, &mut scratch);
                let det_cnt = if xfer_ptr.is_null() {
                    0
                } else {
                    let cap = detached
                        .len()
                        .min(ferrum_storage_drv::MAX_REBIND_DETACHED_IDS)
                        .min(DRV_XFER_SHMEM_BYTES / 4);
                    let dst = unsafe { core::slice::from_raw_parts_mut(xfer_ptr, cap * 4) };
                    ferrum_storage_drv::encode_detached_disk_ids(&detached, dst)
                };
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [det_cnt as u64, bound as u64, state.disks.len() as u64, 0, 0],
                );
            }
            OP_BLK_BOOT_SUMMARY => {
                let s = state.format_boot_summary();
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_FORMAT_LSBLK => {
                let s = state.format_lsblk();
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_FORMAT_GPT => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let s = state.format_gpt(spec.trim());
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_GPT_VERIFY => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let (s, rc) = state.cmd_gpt_verify(spec.trim(), usb_shm_ptr, &mut plat);
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, rc, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_GPT_EDIT => {
                let req = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let mounted = msg.words[1] != 0;
                let (s, rc) = state.cmd_gpt_edit(req.trim(), mounted, usb_shm_ptr, &mut plat);
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, rc, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_INSTALL_RAW_IO => {
                let subop = msg.words[0];
                let dlen = (msg.words[1] as usize).min(32);
                let start_lba = msg.words[2];
                let byte_len = (msg.words[3] as usize).min(DRV_XFER_SHMEM_BYTES.saturating_sub(64));
                let disk_name = read_str_from_shm(xfer_ptr, dlen);
                let Some((didx, None)) = state.resolve_target(disk_name.trim()) else {
                    let _ = sys_reply(msg.reply_cap, -2, [0; 5]);
                    continue;
                };
                match subop {
                    0 => {
                        let d = &state.disks[didx];
                        let has_gpt =
                            u64::from(d.layout.scheme == ferrum_hal_storage::PartitionScheme::Gpt);
                        let _ = sys_reply(
                            msg.reply_cap,
                            0,
                            [
                                d.info.total_blocks,
                                d.info.logical_block_size as u64,
                                u64::from(d.info.removable),
                                has_gpt,
                                d.hw_loc,
                            ],
                        );
                    }
                    1 => {
                        let d = &mut state.disks[didx];
                        let bs = d.info.logical_block_size as usize;
                        if xfer_ptr.is_null()
                            || bs == 0
                            || byte_len == 0
                            || !byte_len.is_multiple_of(bs)
                        {
                            let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                            continue;
                        }
                        part_io_buf.resize(byte_len, 0);
                        let res = with_disk_io(d, usb_shm_ptr, |dev| {
                            dev.read_blocks(start_lba, &mut part_io_buf[..byte_len], &mut plat)
                        });
                        if res.is_ok() {
                            unsafe {
                                core::ptr::copy_nonoverlapping(
                                    part_io_buf.as_ptr(),
                                    xfer_ptr.add(64),
                                    byte_len,
                                );
                            }
                            let _ = sys_reply(msg.reply_cap, 0, [byte_len as u64, 0, 0, 0, 0]);
                        } else {
                            let _ = sys_reply(msg.reply_cap, -5, [0; 5]);
                        }
                    }
                    2 => {
                        let d = &mut state.disks[didx];
                        let bs = d.info.logical_block_size as usize;
                        if xfer_ptr.is_null()
                            || bs == 0
                            || byte_len == 0
                            || !byte_len.is_multiple_of(bs)
                        {
                            let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                            continue;
                        }
                        let sectors = (byte_len / bs) as u64;
                        if let Err(werr) = ferrum_storage_drv::wprot::authorize_install_raw_write(
                            &d.layout, start_lba, sectors,
                        ) {
                            let _ = sys_reply(msg.reply_cap, werr, [0; 5]);
                            continue;
                        }
                        part_io_buf.resize(byte_len, 0);
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                xfer_ptr.add(64),
                                part_io_buf.as_mut_ptr(),
                                byte_len,
                            );
                        }
                        let res = with_disk_io(d, usb_shm_ptr, |dev| {
                            dev.write_blocks(start_lba, &part_io_buf[..byte_len], &mut plat)
                        });
                        if res.is_ok() {
                            let _ = sys_reply(msg.reply_cap, 0, [byte_len as u64, 0, 0, 0, 0]);
                        } else {
                            let _ = sys_reply(msg.reply_cap, -5, [0; 5]);
                        }
                    }
                    3 => {
                        let d = &mut state.disks[didx];
                        let bs = d.info.logical_block_size as usize;
                        let mut sec = vec![0u8; bs.max(512)];
                        let fl_res = with_disk_io(d, usb_shm_ptr, |dev| dev.flush(&mut plat));
                        let mut new_layout = crate::disk::alloc_gpt_layout_boxed();
                        let rp_res = with_disk_io(d, usb_shm_ptr, |dev| {
                            ferrum_hal_storage::gpt::read_partitions_into(
                                dev,
                                &mut plat,
                                &mut sec,
                                &mut new_layout,
                            )
                        });
                        if rp_res.is_ok() {
                            d.layout = new_layout;
                            d.part_tokens = [PartitionAccessToken::ReadOnly;
                                ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS];
                        }
                        let rc = if fl_res.is_ok() { 0 } else { -5 };
                        let _ = sys_reply(msg.reply_cap, rc, [d.layout.count as u64, 0, 0, 0, 0]);
                    }
                    _ => {
                        let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    }
                }
            }
            OP_BLK_READ_HEX => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let lba = msg.words[1];
                let cnt = msg.words[2];
                let s = state.cmd_read_hex(spec.trim(), lba, cnt, usb_shm_ptr, &mut plat);
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_UNLOCK_TEST => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let s = state.cmd_unlock_test(spec.trim());
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_TEST_WRITE => {
                let spec = read_str_from_shm(xfer_ptr, msg.words[0] as usize);
                let lba = msg.words[1];
                let s = state.cmd_test_write(spec.trim(), lba, usb_shm_ptr, &mut plat);
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_LIST_NAMES => {
                let s = state.format_device_names();
                let n = write_str_to_shm(xfer_ptr, &s);
                let _ = sys_reply(msg.reply_cap, 0, [n as u64, 0, 0, 0, 0]);
            }
            OP_BLK_SHUTDOWN_ALL => {
                for d in &mut state.disks {
                    match d.backend {
                        DiskBackend::Nvme(ref mut n) => n.shutdown_notify(&mut plat),
                        _ => {
                            let _ = with_disk_io(d, usb_shm_ptr, |dev| dev.flush(&mut plat));
                        }
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [0; 5]);
            }
            OP_BLK_PART_LIST => {
                let use_peer = msg.words[0] != 0;
                let dst = if use_peer { vfs_peer_ptr } else { xfer_ptr };
                let parts = state.build_part_list();
                let cnt = parts.len().min(MAX_STORAGE_PART_ENTRIES);
                if !dst.is_null() {
                    for (i, p) in parts.iter().take(cnt).enumerate() {
                        let raw = p.to_le_bytes();
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                raw.as_ptr(),
                                dst.add(i * StoragePartWire::SIZE),
                                StoragePartWire::SIZE,
                            );
                        }
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [cnt as u64, 0, 0, 0, 0]);
            }
            OP_BLK_PART_READ => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let part_idx = (msg.words[0] >> 32) as usize;
                let rel_lba = msg.words[1];
                let byte_len = msg.words[2] as usize;
                if vfs_peer_ptr.is_null() || byte_len == 0 || byte_len > DRV_XFER_SHMEM_BYTES {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let Some(part) = disk.layout.as_slice().get(part_idx).copied() else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let bs = disk.info.logical_block_size as usize;
                if bs == 0 || !byte_len.is_multiple_of(bs) {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let blocks = (byte_len / bs) as u64;
                let Some(abs_lba) = part.first_lba.checked_add(rel_lba) else {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                };
                let Some(end) = abs_lba.checked_add(blocks) else {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                };
                if end > part.last_lba.saturating_add(1) {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                }
                if part_io_buf.len() < byte_len {
                    part_io_buf.resize(byte_len, 0);
                }
                let res = with_disk_io(disk, usb_shm_ptr, |dev| {
                    dev.read_blocks(abs_lba, &mut part_io_buf[..byte_len], &mut plat)
                });
                match res {
                    Ok(()) => {
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                part_io_buf.as_ptr(),
                                vfs_peer_ptr,
                                byte_len,
                            );
                        }
                        let _ = sys_reply(msg.reply_cap, 0, [byte_len as u64, 0, 0, 0, 0]);
                    }
                    Err(_) => {
                        let _ = sys_reply(msg.reply_cap, -2, [0; 5]);
                    }
                }
            }
            OP_BLK_PART_WRITE => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let part_idx = (msg.words[0] >> 32) as usize;
                let rel_lba = msg.words[1];
                let byte_len = msg.words[2] as usize;
                if vfs_peer_ptr.is_null() || byte_len == 0 || byte_len > DRV_XFER_SHMEM_BYTES {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let Some(part) = disk.layout.as_slice().get(part_idx).copied() else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let bs = disk.info.logical_block_size as usize;
                if bs == 0 || !byte_len.is_multiple_of(bs) {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }
                let blocks = (byte_len / bs) as u64;
                // Doppelte WPROT-Schranke #1: `wprot::authorize_write` (GUID + Token + Range)!
                let policy = PartitionPolicyEntry {
                    type_guid: part.type_guid,
                    start_lba: part.first_lba,
                    sector_count: part.block_count(),
                    token: disk.part_tokens[part_idx],
                };
                if let Err(errno) = authorize_write(&policy, rel_lba, blocks) {
                    let _ = sys_reply(msg.reply_cap, errno, [0; 5]);
                    continue;
                }
                let Some(abs_lba) = part.first_lba.checked_add(rel_lba) else {
                    let _ = sys_reply(msg.reply_cap, -8, [0; 5]);
                    continue;
                };
                // Doppelte WPROT-Schranke #2: `WriteProtectPolicy::check_write_allowed`!
                if WriteProtectPolicy::check_write_allowed(
                    &disk.info,
                    &disk.layout,
                    disk.write_mode,
                    abs_lba,
                    blocks,
                )
                .is_err()
                {
                    let _ = sys_reply(msg.reply_cap, ERRNO_WRITE_PROTECTED, [0; 5]);
                    continue;
                }
                if part_io_buf.len() < byte_len {
                    part_io_buf.resize(byte_len, 0);
                }
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        vfs_peer_ptr,
                        part_io_buf.as_mut_ptr(),
                        byte_len,
                    );
                }
                let res = with_disk_io(disk, usb_shm_ptr, |dev| {
                    dev.write_blocks(abs_lba, &part_io_buf[..byte_len], &mut plat)
                });
                match res {
                    Ok(()) => {
                        let _ = sys_reply(msg.reply_cap, 0, [byte_len as u64, 0, 0, 0, 0]);
                    }
                    Err(_) => {
                        let _ = sys_reply(msg.reply_cap, -2, [0; 5]);
                    }
                }
            }
            OP_BLK_PART_FLUSH => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let res = with_disk_io(disk, usb_shm_ptr, |dev| dev.flush(&mut plat));
                let _ = sys_reply(msg.reply_cap, if res.is_ok() { 0 } else { -2 }, [0; 5]);
            }
            OP_BLK_PART_UNLOCK_RW => {
                let disk_id = DiskId::unpack((msg.words[0] & 0xFFFF_FFFF) as u32);
                let part_idx = (msg.words[0] >> 32) as usize;
                let Some(disk) = state.disks.iter_mut().find(|d| d.id == disk_id) else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let Some(part) = disk.layout.as_slice().get(part_idx).copied() else {
                    let _ = sys_reply(msg.reply_cap, -1, [0; 5]);
                    continue;
                };
                let is_protected = WriteProtectPolicy::is_protected_partition_kind(part.kind)
                    || is_immutable_protected_guid(&part.type_guid);
                let explicit_admin_mkfs = msg.words[1] == 1;
                let is_ferrum_owned = part.kind == GptPartitionKind::FerrumTest
                    || part.name_str() == "FERRUM-TEST"
                    || part.name_str().eq_ignore_ascii_case("FerrumOS");
                if is_protected
                    || (!disk.info.removable && !is_ferrum_owned && !explicit_admin_mkfs)
                {
                    let _ = sys_reply(msg.reply_cap, ERRNO_WRITE_PROTECTED, [0; 5]);
                    continue;
                }
                disk.write_mode = WriteGuardMode::TestRangeUnlocked {
                    start_lba: part.first_lba,
                    end_lba_inclusive: part.last_lba,
                };
                disk.part_tokens[part_idx] = PartitionAccessToken::ReadWrite;
                let _ = sys_reply(msg.reply_cap, 0, [0; 5]);
            }
            OP_DRV_INJECT_FAULT_COMMON => {
                // Gezielter Ring-3-#PF für den Live-Supervisor-Recovery-Test (`drvkill storage`)!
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
