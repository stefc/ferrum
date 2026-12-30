//! Applet `dmesg`: zeigt Scrollback-Log oder speichert es via `VfsGateway` (`dmesg --save [pfad]`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_SYSINFO, CAP_VFS, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{OP_SYS_DMESG, OP_VFS_WRITE_FILE};

use crate::common::stream_sysinfo_text;

/// Applet `9 = "dmesg"`: zeigt Scrollback-Log oder speichert es via `VfsGateway` (`dmesg --save [pfad]`).
#[no_mangle]
pub extern "C" fn applet_dmesg() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    if let Some(rest) = trimmed.strip_prefix("--save") {
        let path = if rest.trim().is_empty() {
            "/mnt/data/dmesg.log"
        } else {
            rest.trim()
        };
        let mut out = BufWriter::<256>::new();
        let mut chunk = [0u8; 1024];
        let mut off = 0u64;
        let mut first = true;
        let mut total_written = 0usize;
        loop {
            let lease = [LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: chunk.len() as u32,
                flags: LEASE_WRITE,
            }];
            let rep = sys_call_leases(CAP_SYSINFO, OP_SYS_DMESG, &lease, [off, 0, 0, 0]);
            if rep.status < 0 {
                let _ = writeln!(out, "[DMESG-ERR] read failed (rc={})", rep.status);
                let _ = out.flush_stdout();
                sys_exit(1)
            }
            let got = (rep.words[0] as usize).min(chunk.len());
            let total = rep.words[1];
            if got == 0 && !first {
                break;
            }
            let w_leases = [
                LeaseDesc {
                    user_vaddr: path.as_ptr() as u64,
                    len: path.len() as u32,
                    flags: LEASE_READ,
                },
                LeaseDesc {
                    user_vaddr: chunk.as_ptr() as u64,
                    len: got as u32,
                    flags: LEASE_READ,
                },
            ];
            let mode = u64::from(!first); // 0 = create/truncate, 1 = append
            let wrep = sys_call_leases(CAP_VFS, OP_VFS_WRITE_FILE, &w_leases, [mode, 0, 0, 0]);
            if wrep.status < 0 {
                let _ = writeln!(
                    out,
                    "[DMESG-ERR] save '{}' rejected (rc={})",
                    path, wrep.status
                );
                let _ = out.flush_stdout();
                sys_exit(1)
            }
            first = false;
            total_written += got;
            off = off.saturating_add(got as u64);
            if got == 0 || off >= total {
                break;
            }
        }
        let _ = writeln!(out, "[DMESG] saved {} B -> {}", total_written, path);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let rc = stream_sysinfo_text(OP_SYS_DMESG, 0);
    sys_exit(rc)
}
