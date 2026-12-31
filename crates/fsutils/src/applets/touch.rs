//! Applet `touch`: legt eine oder mehrere leere Dateien an (`touch a b c`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_READ};
use ferrum_user_rt::uabi::OP_VFS_WRITE_FILE;

use crate::common::fs_err_str;

/// Applet `12 = "touch"`: legt eine oder mehrere leere Dateien an.
#[no_mangle]
pub extern "C" fn applet_touch() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<256>::new();
    let mut count = 0usize;
    let mut ok = true;
    let empty: [u8; 0] = [];

    for path in args.args().split_whitespace() {
        if path == "--" {
            continue;
        }
        count += 1;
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
        } else {
            let _ = writeln!(out, "[FS] touch {}: {}", path, fs_err_str(rep.words[0]));
            ok = false;
        }
    }

    if count == 0 {
        let _ = writeln!(out, "[FS] usage: touch <file>...");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
