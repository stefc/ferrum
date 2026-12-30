//! Applet `xxd`: farbiger Hex+ASCII-Dump für Piped-`stdin`, VFS-Dateien oder `--phys`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    read_stdin_chunk, sys_call_leases, sys_exit, LeaseDesc, CAP_CPU_INSPECT, CAP_VFS, LEASE_READ,
    LEASE_WRITE,
};
use ferrum_user_rt::uabi::{OP_CPU_XXD_PHYS, OP_VFS_READ_RANGE};

use crate::common::stream_text_gateway;

fn parse_hex_or_dec_u64(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        let mut acc = 0u64;
        let mut any = false;
        for b in hex.bytes() {
            if b == b'_' {
                continue;
            }
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u64,
                b'a'..=b'f' => (b - b'a' + 10) as u64,
                b'A'..=b'F' => (b - b'A' + 10) as u64,
                _ => return None,
            };
            acc = acc.checked_mul(16)?.checked_add(d)?;
            any = true;
        }
        any.then_some(acc)
    } else {
        t.parse::<u64>().ok()
    }
}

fn format_xxd_colored(base_addr: u64, bytes: &[u8], out: &mut BufWriter<512>) {
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let addr = base_addr.wrapping_add((row * 16) as u64);
        let _ = write!(out, "{:08x}: ", addr);
        for i in 0..16 {
            if let Some(&b) = chunk.get(i) {
                let col = if b == 0 {
                    "\x1b[90m"
                } else if (0x20..=0x7E).contains(&b) {
                    "\x1b[32m"
                } else {
                    "\x1b[33m"
                };
                let _ = write!(out, "{}{:02x}\x1b[0m", col, b);
            } else {
                let _ = write!(out, "  ");
            }
            if i % 2 == 1 {
                let _ = write!(out, " ");
            }
        }
        let _ = write!(out, " ");
        for &b in chunk {
            if (0x20..=0x7E).contains(&b) {
                let _ = write!(out, "\x1b[32m{}\x1b[0m", b as char);
            } else {
                let _ = write!(out, "\x1b[90m.\x1b[0m");
            }
        }
        let _ = writeln!(out);
    }
}

fn fs_err_str(code: u64) -> &'static str {
    match code {
        1 => "not found",
        2 => "not a directory",
        3 => "is a directory",
        4 => "already exists",
        5 => "not empty",
        6 => "read-only filesystem",
        7 => "read-only mount",
        8 => "write protected",
        9 => "disk full",
        10 => "invalid filename",
        11 => "out of bounds",
        12 => "I/O error",
        _ => "error",
    }
}

/// Applet `10 = "xxd"`: farbiger Hex+ASCII-Dump für Piped-`stdin`, VFS-Dateien oder `--phys`.
#[no_mangle]
pub extern "C" fn applet_xxd() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    let mut out = BufWriter::<512>::new();

    if trimmed.is_empty() {
        // Pipe-Modus: liest `stdin` in 256-B-Blöcken (16-B-aligned) und dumpt farbig.
        let mut chunk = [0u8; 256];
        let mut off = 0usize;
        let mut any = false;
        while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
            if got == 0 {
                break;
            }
            any = true;
            format_xxd_colored(off as u64, &chunk[..got], &mut out);
            off = off.saturating_add(got);
            if off >= total || off >= 16 * 1024 {
                break;
            }
        }
        if !any {
            let _ = writeln!(
                out,
                "[XXD] usage: xxd <path> | xxd --phys <0xADDR> [len] | <cmd> | xxd"
            );
        }
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    let mut parts = trimmed.split_whitespace();
    let first = parts.next().unwrap_or("");
    if first == "--phys" {
        let Some(addr_s) = parts.next() else {
            let _ = writeln!(out, "[XXD] usage: xxd --phys <0xADDR> [len]");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let Some(addr) = parse_hex_or_dec_u64(addr_s) else {
            let _ = writeln!(out, "[XXD] invalid address");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let len = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(128)
            .clamp(1, 512);
        let rc = stream_text_gateway(CAP_CPU_INSPECT, OP_CPU_XXD_PHYS, [addr, len, 0], 2);
        sys_exit(rc)
    }

    // VFS-Datei (bis 512 B) via `CAP_VFS::OP_VFS_READ_RANGE`.
    let mut fbuf = [0u8; 512];
    let leases = [
        LeaseDesc {
            user_vaddr: first.as_ptr() as u64,
            len: first.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: fbuf.as_mut_ptr() as u64,
            len: fbuf.len() as u32,
            flags: LEASE_WRITE,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_READ_RANGE, &leases, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let got = (rep.words[1] as usize).min(fbuf.len());
        format_xxd_colored(0, &fbuf[..got], &mut out);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[XXD] {}: {}", first, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}
