//! Applet `cd`: wechselt das Session-Arbeitsverzeichnis in Ring 3 via `CAP_VFS_CHDIR`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_VFS_CHDIR, LEASE_READ};
use ferrum_user_rt::uabi::OP_VFS_CHDIR;

use crate::common::fs_err_str;

/// Applet `2 = "cd"`: wechselt das Session-Arbeitsverzeichnis in Ring 3 via `CAP_VFS_CHDIR`.
#[no_mangle]
pub extern "C" fn applet_cd() -> ! {
    let args = ExecArgsBuf::fetch();
    let target = args.args().trim();
    let mut out = BufWriter::<256>::new();
    let lease = [LeaseDesc {
        user_vaddr: target.as_ptr() as u64,
        len: target.len() as u32,
        flags: LEASE_READ,
    }];
    let rep = sys_call_leases(CAP_VFS_CHDIR, OP_VFS_CHDIR, &lease, [0; 4]);
    if rep.status < 0 {
        let _ = writeln!(out, "[FS] cd denied (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if rep.words[0] != 0 {
        let _ = writeln!(out, "[FS] cd {}: {}", target, fs_err_str(rep.words[0]));
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(0)
}
