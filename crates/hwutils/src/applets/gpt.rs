//! Applet `gpt`: `sgdisk`-analoges Partitionierungs-Tool (`-p`, `-v`, `-n`, `-d`, `-c`, `-t`,
//! `--dry-run`, `--yes-confirm-disk=<disk>`) mit serverseitigem 5-stufigem `WPROT`-Schutz.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_HW, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{OP_HW_GPT, OP_HW_GPT_EDIT, OP_HW_GPT_VERIFY};

use crate::common::stream_hw_text_with_spec;

fn run_gpt_rpc_with_rc(op: u16, req: &str) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut buf = [0u8; 512];
    let mut offset = 0usize;
    let mut last_rc: i64;
    loop {
        let leases = [
            LeaseDesc {
                user_vaddr: req.as_ptr() as u64,
                len: req.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: buf.as_mut_ptr() as u64,
                len: buf.len() as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_HW, op, &leases, [offset as u64, 0, 0, 0]);
        if rep.status < 0 {
            let _ = writeln!(out, "[GPT] RPC failed (rc={})", rep.status);
            let _ = out.flush_stdout();
            return 1;
        }
        last_rc = rep.words[3] as i64;
        let got = (rep.words[0] as usize).min(buf.len());
        let total = rep.words[1] as usize;
        if got > 0 {
            out.write_all_bytes(&buf[..got]);
        }
        offset += got;
        if got == 0 || offset >= total {
            break;
        }
    }
    let _ = out.flush_stdout();
    if last_rc == 0 {
        0
    } else {
        1
    }
}

/// Applet `4 = "gpt"`: zeigt, prüft und bearbeitet GPT-Partitionstabellen unter `WPROT`.
#[no_mangle]
pub extern "C" fn applet_gpt() -> ! {
    let args = ExecArgsBuf::fetch();
    let raw = args.args().trim();
    if raw.is_empty() {
        let mut out = BufWriter::<256>::new();
        let _ = writeln!(
            out,
            "[GPT] usage: gpt [-p|-v] <disk> | gpt <disk> [-n nr:start:end] [-d nr] [-c nr:name] [-t nr:code] [--dry-run] [--yes-confirm-disk=<disk>]"
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    // Finde Disk-Name (erstes Nicht-Flag-Token, das kein Optionswert ist) und Modus.
    let mut disk = "";
    let mut mode_verify = false;
    let mut has_edit = false;
    let mut rest_buf = [0u8; 256];
    let mut rest_len = 0usize;

    let mut it = raw.split_whitespace();
    while let Some(tok) = it.next() {
        match tok {
            "-p" => {}
            "-v" => {
                mode_verify = true;
            }
            "-n" | "-d" | "-c" | "-t" => {
                has_edit = true;
                if let Some(val) = it.next() {
                    for s in [tok, val] {
                        if rest_len > 0 && rest_len < rest_buf.len() {
                            rest_buf[rest_len] = b' ';
                            rest_len += 1;
                        }
                        let take = s.len().min(rest_buf.len().saturating_sub(rest_len));
                        rest_buf[rest_len..rest_len + take].copy_from_slice(&s.as_bytes()[..take]);
                        rest_len += take;
                    }
                }
            }
            t if t == "--dry-run" || t.starts_with("--yes-confirm-disk=") => {
                has_edit = true;
                if rest_len > 0 && rest_len < rest_buf.len() {
                    rest_buf[rest_len] = b' ';
                    rest_len += 1;
                }
                let take = t.len().min(rest_buf.len().saturating_sub(rest_len));
                rest_buf[rest_len..rest_len + take].copy_from_slice(&t.as_bytes()[..take]);
                rest_len += take;
            }
            other => {
                if disk.is_empty() && !other.starts_with('-') {
                    disk = other;
                }
            }
        }
    }

    if disk.is_empty() {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[GPT] missing disk name (e.g. 'gpt -p ahci0')");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if has_edit {
        let mut req_buf = [0u8; 320];
        let mut pos = 0usize;
        let dlen = disk.len().min(req_buf.len());
        req_buf[..dlen].copy_from_slice(&disk.as_bytes()[..dlen]);
        pos += dlen;
        if rest_len > 0 && pos + 1 + rest_len <= req_buf.len() {
            req_buf[pos] = b' ';
            pos += 1;
            req_buf[pos..pos + rest_len].copy_from_slice(&rest_buf[..rest_len]);
            pos += rest_len;
        }
        let req = core::str::from_utf8(&req_buf[..pos]).unwrap_or(disk);
        sys_exit(run_gpt_rpc_with_rc(OP_HW_GPT_EDIT, req))
    }

    if mode_verify {
        sys_exit(run_gpt_rpc_with_rc(OP_HW_GPT_VERIFY, disk))
    }

    sys_exit(stream_hw_text_with_spec(OP_HW_GPT, disk, [0, 0], 0))
}
