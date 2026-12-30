//! Applet `umount`: hängt einen Mountpunkt über `CAP_VFS_ADMIN` aus.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_VFS_ADMIN, LEASE_READ};
use ferrum_user_rt::uabi::OP_VFS_UMOUNT;

use crate::common::fs_err_str;

/// Applet `8 = "umount"`: hängt einen Mountpunkt über `CAP_VFS_ADMIN` aus.
#[no_mangle]
pub extern "C" fn applet_umount() -> ! {
    let args = ExecArgsBuf::fetch();
    let mp = args.args().trim();
    let mut out = BufWriter::<256>::new();
    if mp.is_empty() {
        let _ = writeln!(out, "[FS] usage: umount <mountpoint>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let lease = [LeaseDesc {
        user_vaddr: mp.as_ptr() as u64,
        len: mp.len() as u32,
        flags: LEASE_READ,
    }];
    let rep = sys_call_leases(CAP_VFS_ADMIN, OP_VFS_UMOUNT, &lease, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(out, "[FS] unmounted {}", mp);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] umount {}: {}", mp, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}
