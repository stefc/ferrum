//! Applet `mkfs.exfat`: formatiert eine ungemountete GPT-Partition als `exFAT` unter `WPROT`
//! und legt standardmäßig die reale POSIX-Standardstruktur (`/boot/efi`, `/bin`, `/etc`,
//! `/root`, `/var/log`, `/mnt` — ohne virtuelle Pseudo-Ordner) an.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_VFS_ADMIN, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::OP_VFS_MKFS_EXFAT;

use crate::common::fs_err_str;

/// Applet `16 = "mkfs.exfat"`: formatiert eine GPT-Partition als exFAT (`CAP_VFS_ADMIN`).
#[no_mangle]
pub extern "C" fn applet_mkfs_exfat() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<512>::new();

    let mut label = "FerrumOS";
    let mut part = "";
    let mut cluster_kib: u32 = 0;
    let mut create_skeleton = true;
    let mut confirm_part: Option<&str> = None;

    let mut it = args.args().split_whitespace();
    while let Some(tok) = it.next() {
        if tok == "-L" {
            let Some(v) = it.next() else {
                let _ = writeln!(out, "[MKFS] -L requires a label (<= 11 chars)");
                let _ = out.flush_stdout();
                sys_exit(1)
            };
            label = v;
        } else if tok == "--cluster-size" {
            let Some(v) = it.next().and_then(|s| s.parse::<u32>().ok()) else {
                let _ = writeln!(out, "[MKFS] --cluster-size requires KiB (4..=128)");
                let _ = out.flush_stdout();
                sys_exit(1)
            };
            cluster_kib = v;
        } else if tok == "--no-skeleton" {
            create_skeleton = false;
        } else if let Some(c) = tok.strip_prefix("--yes-confirm-part=") {
            confirm_part = Some(c);
        } else if !tok.starts_with('-') && part.is_empty() {
            part = tok;
        } else {
            let _ = writeln!(out, "[MKFS] unknown option '{}'", tok);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    }

    if part.is_empty() {
        let _ = writeln!(
            out,
            "[MKFS] usage: mkfs.exfat -L <label> <partition> [--cluster-size <KiB>] [--no-skeleton] --yes-confirm-part=<part>"
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if !part.contains('p') {
        let _ = writeln!(
            out,
            "[MKFS] refused: '{}' is a whole disk; specify a GPT partition (e.g. ahci0p2)",
            part
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if confirm_part != Some(part) {
        let _ = writeln!(
            out,
            "[MKFS] confirmation required: pass --yes-confirm-part={} (destructive format of '{}', label='{}')",
            part, part, label
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut summary_buf = [0u8; 512];
    let leases = [
        LeaseDesc {
            user_vaddr: part.as_ptr() as u64,
            len: part.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: label.as_ptr() as u64,
            len: label.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: summary_buf.as_mut_ptr() as u64,
            len: summary_buf.len() as u32,
            flags: LEASE_WRITE,
        },
    ];
    let rep = sys_call_leases(
        CAP_VFS_ADMIN,
        OP_VFS_MKFS_EXFAT,
        &leases,
        [cluster_kib as u64, u64::from(create_skeleton), 0, 0],
    );
    if rep.status < 0 {
        let _ = writeln!(out, "[MKFS] VfsAdmin denied (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if rep.words[0] != 0 {
        let _ = writeln!(
            out,
            "[MKFS] {} failed: {} (code={})",
            part,
            fs_err_str(rep.words[0]),
            rep.words[0]
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let n = (rep.words[1] as usize).min(summary_buf.len());
    let msg = core::str::from_utf8(&summary_buf[..n]).unwrap_or("[MKFS] ok");
    let _ = writeln!(out, "{}", msg);
    let _ = out.flush_stdout();
    sys_exit(0)
}
