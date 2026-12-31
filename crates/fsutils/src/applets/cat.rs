//! Applet `cat`: streamt eine oder mehrere Dateien in Chunks aus Ring 3
//! (`-n`, `-b`, `-s`, `--head N`, `--hex`).

use core::fmt::Write;

use ferrum_fsutils::{parse_cat_args, CatOpts, MAX_CLI_PATHS};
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

struct CatLineState {
    line_no: usize,
    emitted_lines: usize,
    at_line_start: bool,
    prev_was_blank: bool,
    stopped: bool,
}

fn cat_one_file(
    path_arg: &str,
    opts: CatOpts,
    st: &mut CatLineState,
    out: &mut BufWriter<512>,
) -> bool {
    let meta = match vfs_stat(path_arg) {
        Ok(m) => m,
        Err(e) => {
            let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(e));
            return false;
        }
    };
    if meta.kind == VFS_KIND_DIR {
        let _ = writeln!(out, "[FS] cat {}: is a directory", path_arg);
        return false;
    }

    if opts.hex_mode {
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
            fmt_bytes_short(meta.size, out);
            let _ = writeln!(out, "):");
            format_hex_dump(&hbuf[..got], out);
            return true;
        }
        let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(rep.words[0]));
        return false;
    }

    let mut chunk = [0u8; 2048];
    let mut offset = 0u64;
    let mut checked_bin = false;
    while offset < meta.size && !st.stopped {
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
            return false;
        }
        let got = (rep.words[1] as usize).min(to_read);
        if got == 0 {
            break;
        }
        if !checked_bin {
            checked_bin = true;
            if is_binary_preview(&chunk[..got]) {
                let _ = write!(out, "[FS] binary file {} (", path_arg);
                fmt_bytes_short(meta.size, out);
                let _ = writeln!(
                    out,
                    ") - use 'cat --hex {}' or 'xxd {}'",
                    path_arg, path_arg
                );
                return true;
            }
        }
        offset += got as u64;
        for &b in &chunk[..got] {
            if b == b'\r' {
                continue;
            }
            if b == b'\n' {
                if st.at_line_start {
                    // Leerzeile
                    if opts.squeeze_blank && st.prev_was_blank {
                        continue;
                    }
                    st.prev_was_blank = true;
                    if opts.number_all {
                        st.line_no += 1;
                        let _ = write!(out, "{:>4}: ", st.line_no);
                    }
                    let _ = writeln!(out);
                } else {
                    let _ = writeln!(out);
                    st.at_line_start = true;
                    st.prev_was_blank = false;
                }
                st.emitted_lines += 1;
                if let Some(lim) = opts.head_limit {
                    if st.emitted_lines >= lim {
                        let _ = writeln!(out, "... (stopped at {} lines)", st.emitted_lines);
                        st.stopped = true;
                        break;
                    }
                }
            } else {
                if st.at_line_start {
                    st.at_line_start = false;
                    st.prev_was_blank = false;
                    if opts.number_all || opts.number_nonblank {
                        st.line_no += 1;
                        let _ = write!(out, "{:>4}: ", st.line_no);
                    }
                }
                let ch = if b.is_ascii() { b as char } else { '?' };
                let _ = write!(out, "{}", ch);
            }
        }
    }
    true
}

/// Applet `4 = "cat"`: streamt Dateien in `2-KiB`-Chunks aus Ring 3 (`-n`, `-b`, `-s`, `--head N`, `--hex`).
#[no_mangle]
pub extern "C" fn applet_cat() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut paths = [""; MAX_CLI_PATHS];
    let (opts, count) = parse_cat_args(args.args(), &mut paths);
    let mut out = BufWriter::<512>::new();
    if count == 0 {
        let _ = writeln!(
            out,
            "[FS] usage: cat [-n|-b|-s] [--head N] [--hex] <file>..."
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut st = CatLineState {
        line_no: 0,
        emitted_lines: 0,
        at_line_start: true,
        prev_was_blank: false,
        stopped: false,
    };
    let mut ok = true;
    for &p in &paths[..count] {
        if st.stopped {
            break;
        }
        if !cat_one_file(p, opts, &mut st, &mut out) {
            ok = false;
        }
    }
    if !st.stopped && !st.at_line_start {
        let _ = writeln!(out);
    }
    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
