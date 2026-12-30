//! Applet `grep`: Ring-3-Stream-Filter (`grep [-i|-v|-iv] <pattern>`) über `OP_EXEC_READ_STDIN`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{read_stdin_chunk, sys_exit};

fn strip_ansi_into(src: &[u8], dst: &mut [u8]) -> usize {
    let mut out_len = 0usize;
    let mut in_esc = false;
    for &b in src {
        if in_esc {
            if (b'@'..=b'~').contains(&b) {
                in_esc = false;
            }
            continue;
        }
        if b == 0x1B {
            in_esc = true;
            continue;
        }
        if out_len < dst.len() {
            dst[out_len] = b;
            out_len += 1;
        }
    }
    out_len
}

fn contains_bytes(haystack: &[u8], needle: &[u8], case_insensitive: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let max_start = haystack.len() - needle.len();
    for start in 0..=max_start {
        let mut ok = true;
        for j in 0..needle.len() {
            let a = haystack[start + j];
            let b = needle[j];
            let eq = if case_insensitive {
                a.eq_ignore_ascii_case(&b)
            } else {
                a == b
            };
            if !eq {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

/// Applet `6 = "grep"`: Ring-3-Stream-Filter (`grep [-i|-v|-iv] <pattern>`) über `OP_EXEC_READ_STDIN`.
#[no_mangle]
pub extern "C" fn applet_grep() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut ci = false;
    let mut inv = false;
    let mut pat_buf = [0u8; 256];
    let mut pat_len = 0usize;

    for tok in args.args().split_whitespace() {
        match tok {
            "-i" => ci = true,
            "-v" => inv = true,
            "-iv" | "-vi" => {
                ci = true;
                inv = true;
            }
            other => {
                if pat_len > 0 && pat_len < pat_buf.len() {
                    pat_buf[pat_len] = b' ';
                    pat_len += 1;
                }
                let take = other.len().min(pat_buf.len().saturating_sub(pat_len));
                pat_buf[pat_len..pat_len + take].copy_from_slice(&other.as_bytes()[..take]);
                pat_len += take;
            }
        }
    }

    let mut out = BufWriter::<512>::new();
    if pat_len == 0 {
        let _ = writeln!(out, "[GREP] usage: <cmd> | grep [-i|-v] <pattern>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let pattern = &pat_buf[..pat_len];

    let mut chunk = [0u8; 512];
    let mut line_buf = [0u8; 512];
    let mut plain_buf = [0u8; 512];
    let mut line_len = 0usize;
    let mut off = 0usize;

    let emit_line = |line: &[u8],
                     plain: &mut [u8; 512],
                     pat: &[u8],
                     case_i: bool,
                     invert: bool,
                     w: &mut BufWriter<512>| {
        let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
        let plen = strip_ansi_into(trimmed, plain);
        let matched = contains_bytes(&plain[..plen], pat, case_i);
        if matched != invert {
            w.write_all_bytes(trimmed);
            w.write_all_bytes(b"\n");
        }
    };

    while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
        if got == 0 {
            break;
        }
        for &b in &chunk[..got] {
            if b == b'\n' {
                emit_line(
                    &line_buf[..line_len],
                    &mut plain_buf,
                    pattern,
                    ci,
                    inv,
                    &mut out,
                );
                line_len = 0;
            } else if line_len < line_buf.len() {
                line_buf[line_len] = b;
                line_len += 1;
            }
        }
        off = off.saturating_add(got);
        if off >= total {
            break;
        }
    }
    if line_len > 0 {
        emit_line(
            &line_buf[..line_len],
            &mut plain_buf,
            pattern,
            ci,
            inv,
            &mut out,
        );
    }

    let _ = out.flush_stdout();
    sys_exit(0)
}
