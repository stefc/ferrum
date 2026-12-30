//! Applet `cat`: streamt Dateien in Chunks aus Ring 3 (`-n`, `--head N`, `--hex`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::OP_VFS_READ_RANGE;
use ferrum_user_rt::uabi_wire::VFS_KIND_DIR;

use crate::common::{fmt_bytes_short, fs_err_str, vfs_stat};

fn is_binary_preview(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(512)];
    if sample.contains(&0x00) {
        return true;
    }
    let ctrl = sample
        .iter()
        .filter(|&&b| b < 0x20 && b != b'\n' && b != b'\r' && b != b'\t')
        .count();
    !sample.is_empty() && ctrl * 8 > sample.len()
}

fn format_hex_dump(bytes: &[u8], out: &mut BufWriter<512>) {
    let show = bytes.len().min(256);
    for row in (0..show).step_by(16) {
        let chunk = &bytes[row..(row + 16).min(show)];
        let _ = write!(out, "  {:04X}:", row);
        for b in chunk {
            let _ = write!(out, " {:02X}", b);
        }
        for _ in chunk.len()..16 {
            let _ = write!(out, "   ");
        }
        let _ = write!(out, "  ");
        for &b in chunk {
            let ch = if matches!(b, 0x20..=0x7E) {
                b as char
            } else {
                '.'
            };
            let _ = write!(out, "{}", ch);
        }
        let _ = writeln!(out);
    }
}

/// Applet `4 = "cat"`: streamt Dateien in `2-KiB`-Chunks aus Ring 3 (`-n`, `--head N`, `--hex`).
#[no_mangle]
pub extern "C" fn applet_cat() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut hex_mode = false;
    let mut number_lines = false;
    let mut head_limit: Option<usize> = None;
    let mut path_arg = "";
    let mut it = args.args().split_whitespace();
    while let Some(tok) = it.next() {
        if tok == "--hex" {
            hex_mode = true;
        } else if tok == "-n" {
            number_lines = true;
        } else if tok == "--head" {
            if let Some(n_str) = it.next() {
                if let Ok(n) = n_str.parse::<usize>() {
                    head_limit = Some(n.max(1));
                }
            } else {
                head_limit = Some(256);
            }
        } else {
            path_arg = tok;
        }
    }

    let mut out = BufWriter::<512>::new();
    if path_arg.is_empty() {
        let _ = writeln!(out, "[FS] usage: cat <file> [-n] [--head N] [--hex]");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let meta = match vfs_stat(path_arg) {
        Ok(m) => m,
        Err(e) => {
            let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(e));
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    };
    if meta.kind == VFS_KIND_DIR {
        let _ = writeln!(out, "[FS] cat {}: is a directory", path_arg);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if hex_mode {
        let mut hbuf = [0u8; 512];
        let want = (meta.size as usize).min(512);
        let leases = [
            LeaseDesc {
                user_vaddr: path_arg.as_ptr() as u64,
                len: path_arg.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: hbuf.as_mut_ptr() as u64,
                len: want as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_READ_RANGE, &leases, [0; 4]);
        if rep.status == 0 && rep.words[0] == 0 {
            let got = (rep.words[1] as usize).min(want);
            let _ = write!(out, "[FS] HEX {} (", path_arg);
            fmt_bytes_short(meta.size, &mut out);
            let _ = writeln!(out, "):");
            format_hex_dump(&hbuf[..got], &mut out);
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(rep.words[0]));
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut chunk = [0u8; 2048];
    let mut offset = 0u64;
    let mut checked_bin = false;
    let mut line_no = 0usize;
    let mut at_line_start = true;
    while offset < meta.size {
        let to_read = (meta.size - offset).min(chunk.len() as u64) as usize;
        let leases = [
            LeaseDesc {
                user_vaddr: path_arg.as_ptr() as u64,
                len: path_arg.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: to_read as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_READ_RANGE, &leases, [offset, 0, 0, 0]);
        if rep.status < 0 || rep.words[0] != 0 {
            let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(rep.words[0]));
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let got = (rep.words[1] as usize).min(to_read);
        if got == 0 {
            break;
        }
        if !checked_bin {
            checked_bin = true;
            if is_binary_preview(&chunk[..got]) {
                let _ = write!(out, "[FS] binary file {} (", path_arg);
                fmt_bytes_short(meta.size, &mut out);
                let _ = writeln!(
                    out,
                    ") - use 'cat --hex {}' or 'xxd {}'",
                    path_arg, path_arg
                );
                let _ = out.flush_stdout();
                sys_exit(0)
            }
        }
        offset += got as u64;
        for &b in &chunk[..got] {
            if b == b'\r' {
                continue;
            }
            if at_line_start {
                line_no += 1;
                if number_lines {
                    let _ = write!(out, "{:>4}: ", line_no);
                }
                at_line_start = false;
            }
            if b == b'\n' {
                let _ = writeln!(out);
                at_line_start = true;
                if let Some(lim) = head_limit {
                    if line_no >= lim {
                        let _ = writeln!(out, "... (stopped at {} lines)", line_no);
                        let _ = out.flush_stdout();
                        sys_exit(0)
                    }
                }
            } else {
                let ch = if b.is_ascii() { b as char } else { '?' };
                let _ = write!(out, "{}", ch);
            }
        }
    }
    if !at_line_start {
        let _ = writeln!(out);
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
