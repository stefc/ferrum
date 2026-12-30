//! Applet `touch`: legt eine leere Datei an oder leert sie.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_READ};
use ferrum_user_rt::uabi::OP_VFS_WRITE_FILE;

use crate::common::fs_err_str;

/// Applet `12 = "touch"`: legt eine leere Datei an.
#[no_mangle]
pub extern "C" fn applet_touch() -> ! {
    let args = ExecArgsBuf::fetch();
    let path = args.args().trim();
    let mut out = BufWriter::<256>::new();
    if path.is_empty() {
        let _ = writeln!(out, "[FS] usage: touch <file>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let empty: [u8; 0] = [];
    let leases = [
        LeaseDesc {
            user_vaddr: path.as_ptr() as u64,
            len: path.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: empty.as_ptr() as u64,
            len: 0,
            flags: LEASE_READ,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_WRITE_FILE, &leases, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(out, "[FS] touch ok: {}", path);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] touch {}: {}", path, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}
