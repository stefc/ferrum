//! Applet `cd`: wechselt das Session-Arbeitsverzeichnis (`cd`, `cd ~`, `cd -`, `cd <dir>`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, CAP_VFS_CHDIR, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{OP_VFS_CHDIR, OP_VFS_GET_CWD};
use ferrum_user_rt::uabi_wire::VFS_KIND_DIR;

use crate::common::{fs_err_str, vfs_stat};

fn do_chdir(target: &str) -> Result<(), u64> {
    let lease = [LeaseDesc {
        user_vaddr: target.as_ptr() as u64,
        len: target.len() as u32,
        flags: LEASE_READ,
    }];
    let rep = sys_call_leases(CAP_VFS_CHDIR, OP_VFS_CHDIR, &lease, [0; 4]);
    if rep.status < 0 {
        return Err(10);
    }
    if rep.words[0] != 0 {
        return Err(rep.words[0]);
    }
    Ok(())
}

/// Applet `2 = "cd"`: wechselt das Session-Arbeitsverzeichnis in Ring 3 via `CAP_VFS_CHDIR`.
#[no_mangle]
pub extern "C" fn applet_cd() -> ! {
    let args = ExecArgsBuf::fetch();
    let raw = args.args().trim();
    let mut out = BufWriter::<256>::new();

    if raw == "-" {
        let mut prev_buf = [0u8; 256];
        let lease = [LeaseDesc {
            user_vaddr: prev_buf.as_mut_ptr() as u64,
            len: prev_buf.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_GET_CWD, &lease, [1, 0, 0, 0]);
        let prev = if rep.status == 0 {
            let n = (rep.words[0] as usize).min(prev_buf.len());
            core::str::from_utf8(&prev_buf[..n]).unwrap_or("/")
        } else {
            "/"
        };
        match do_chdir(prev) {
            Ok(()) => {
                let _ = writeln!(out, "{}", prev);
                let _ = out.flush_stdout();
                sys_exit(0)
            }
            Err(e) => {
                let _ = writeln!(out, "[FS] cd {}: {}", prev, fs_err_str(e));
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        }
    }

    let mut exp_buf = [0u8; 256];
    let target: &str = if raw.is_empty() || raw == "~" {
        if vfs_stat("/root")
            .map(|m| m.kind == VFS_KIND_DIR)
            .unwrap_or(false)
        {
            "/root"
        } else {
            "/"
        }
    } else if let Some(rest) = raw.strip_prefix("~/") {
        let base = if vfs_stat("/root")
            .map(|m| m.kind == VFS_KIND_DIR)
            .unwrap_or(false)
        {
            "/root"
        } else {
            ""
        };
        if base.len() + 1 + rest.len() <= exp_buf.len() {
            exp_buf[..base.len()].copy_from_slice(base.as_bytes());
            exp_buf[base.len()] = b'/';
            exp_buf[base.len() + 1..base.len() + 1 + rest.len()].copy_from_slice(rest.as_bytes());
            core::str::from_utf8(&exp_buf[..base.len() + 1 + rest.len()]).unwrap_or("/")
        } else {
            raw
        }
    } else {
        raw
    };

    match do_chdir(target) {
        Ok(()) => sys_exit(0),
        Err(e) => {
            let _ = writeln!(out, "[FS] cd {}: {}", target, fs_err_str(e));
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    }
}
