//! Applet `mount`: listet aktive Mounts oder mountet eine Partition via `CAP_VFS_ADMIN`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, CAP_VFS_ADMIN, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{OP_VFS_LIST_MOUNTS, OP_VFS_MOUNT};
use ferrum_user_rt::uabi_wire::VfsMountWire;

use crate::common::fs_err_str;

/// Applet `7 = "mount"`: listet aktive Mounts oder mountet eine Partition via `CAP_VFS_ADMIN`.
#[no_mangle]
pub extern "C" fn applet_mount() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<512>::new();
    if rest.is_empty() {
        let mut raw = [0u8; 16 * VfsMountWire::SIZE];
        let lease = [LeaseDesc {
            user_vaddr: raw.as_mut_ptr() as u64,
            len: raw.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_LIST_MOUNTS, &lease, [0; 4]);
        let cnt = if rep.status == 0 {
            (rep.words[0] as usize).min(16)
        } else {
            0
        };
        if cnt == 0 {
            let _ = writeln!(out, "[FS] no active mounts");
        } else {
            for i in 0..cnt {
                if let Some(m) = VfsMountWire::from_bytes(&raw[i * VfsMountWire::SIZE..]) {
                    let _ = writeln!(
                        out,
                        "{} -> {} ({}, '{}', {})",
                        m.mountpoint_str(),
                        m.device_str(),
                        m.fs_kind_str(),
                        m.label_str(),
                        if m.is_rw != 0 { "rw" } else { "ro" }
                    );
                }
            }
        }
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    let mut mode = 0u64;
    let mut dev = "";
    let mut mp = "";
    let mut pos_cnt = 0usize;
    for tok in rest.split_whitespace() {
        if tok == "--ro" {
            mode = 1;
        } else if tok == "--rw" {
            mode = 2;
        } else {
            if pos_cnt == 0 {
                dev = tok;
            } else if pos_cnt == 1 {
                mp = tok;
            }
            pos_cnt += 1;
        }
    }
    if pos_cnt != 2 {
        let _ = writeln!(out, "[FS] usage: mount [--ro|--rw] <part> <mountpoint>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut mraw = [0u8; VfsMountWire::SIZE];
    let leases = [
        LeaseDesc {
            user_vaddr: dev.as_ptr() as u64,
            len: dev.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: mp.as_ptr() as u64,
            len: mp.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: mraw.as_mut_ptr() as u64,
            len: mraw.len() as u32,
            flags: LEASE_WRITE,
        },
    ];
    let rep = sys_call_leases(CAP_VFS_ADMIN, OP_VFS_MOUNT, &leases, [mode, 0, 0, 0]);
    if rep.status < 0 {
        let _ = writeln!(out, "[FS] mount denied (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if rep.words[0] != 0 {
        let _ = writeln!(
            out,
            "[FS] mount {} -> {} failed: {}",
            dev,
            mp,
            fs_err_str(rep.words[0])
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if let Some(m) = VfsMountWire::from_bytes(&mraw) {
        let _ = writeln!(
            out,
            "[FS] mounted {} on {} ({}, '{}', {})",
            dev,
            mp,
            m.fs_kind_str(),
            m.label_str(),
            if m.is_rw != 0 { "rw" } else { "ro" }
        );
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
