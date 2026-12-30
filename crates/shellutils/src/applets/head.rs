//! Applet `head`: gibt die ersten `N` Zeilen (Default `10`) aus `OP_EXEC_READ_STDIN` aus.

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{read_stdin_chunk, sys_exit};

use crate::common::parse_line_count_arg;

/// Applet `7 = "head"`: gibt die ersten `N` Zeilen (Default `10`) aus `OP_EXEC_READ_STDIN` aus.
#[no_mangle]
pub extern "C" fn applet_head() -> ! {
    let args = ExecArgsBuf::fetch();
    let limit = parse_line_count_arg(args.args(), 10);
    if limit == 0 {
        sys_exit(0)
    }

    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 512];
    let mut off = 0usize;
    let mut lines_done = 0usize;
    let mut last_was_nl = true;
    let mut saw_any = false;

    'outer: while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
        if got == 0 {
            break;
        }
        let mut emit_end = got;
        for (i, &b) in chunk[..got].iter().enumerate() {
            saw_any = true;
            last_was_nl = b == b'\n';
            if b == b'\n' {
                lines_done += 1;
                if lines_done >= limit {
                    emit_end = i + 1;
                    out.write_all_bytes(&chunk[..emit_end]);
                    break 'outer;
                }
            }
        }
        out.write_all_bytes(&chunk[..emit_end]);
        off = off.saturating_add(got);
        if off >= total {
            break;
        }
    }
    if saw_any && !last_was_nl && lines_done < limit {
        out.write_all_bytes(b"\n");
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
