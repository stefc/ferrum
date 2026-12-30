//! Applet `write`: schreibt Textzeilen in eine Datei.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_READ};
use ferrum_user_rt::uabi::OP_VFS_WRITE_FILE;

use crate::common::fs_err_str;

/// Applet `13 = "write"`: schreibt Text in eine Datei.
#[no_mangle]
pub extern "C" fn applet_write() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<256>::new();
    let Some((path_tok, content)) = rest.split_once(char::is_whitespace) else {
        let _ = writeln!(out, "[FS] usage: write <file> <text...>");
        let _ = out.flush_stdout();
        sys_exit(1)
    };
    let clean = content.trim_start();
    let mut payload = [0u8; 512];
    let n = clean.len().min(511);
    payload[..n].copy_from_slice(&clean.as_bytes()[..n]);
    payload[n] = b'\n';
    let plen = n + 1;
    let leases = [
        LeaseDesc {
            user_vaddr: path_tok.as_ptr() as u64,
            len: path_tok.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: payload.as_ptr() as u64,
            len: plen as u32,
            flags: LEASE_READ,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_WRITE_FILE, &leases, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(out, "[FS] wrote {} bytes to {}", plen, path_tok);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] write {}: {}", path_tok, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}
