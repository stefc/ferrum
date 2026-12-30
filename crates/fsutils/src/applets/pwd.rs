//! Applet `pwd`: gibt das aktuelle Arbeitsverzeichnis aus.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_WRITE};
use ferrum_user_rt::uabi::OP_VFS_GET_CWD;

/// Applet `1 = "pwd"`: gibt das aktuelle Arbeitsverzeichnis aus.
#[no_mangle]
pub extern "C" fn applet_pwd() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; 256];
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len() as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_GET_CWD, &lease, [0; 4]);
    if rep.status == 0 {
        let n = (rep.words[0] as usize).min(buf.len());
        let s = core::str::from_utf8(&buf[..n]).unwrap_or("/");
        let _ = writeln!(out, "{}", s);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] pwd failed (rc={})", rep.status);
    let _ = out.flush_stdout();
    sys_exit(1)
}
