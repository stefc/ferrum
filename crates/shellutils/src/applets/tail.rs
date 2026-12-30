//! Applet `tail`: gibt die letzten `N` Zeilen (Default `10`) per Rückwärts-Scan über
//! `OP_EXEC_READ_STDIN` ohne Zeilenlängen- oder Buffer-Limit aus.

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{read_stdin_chunk, sys_exit};

use crate::common::parse_line_count_arg;

/// Applet `8 = "tail"`: gibt die letzten `N` Zeilen (Default `10`) per Rückwärts-Scan über
/// `OP_EXEC_READ_STDIN` ohne Zeilenlängen- oder Buffer-Limit aus.
#[no_mangle]
pub extern "C" fn applet_tail() -> ! {
    let args = ExecArgsBuf::fetch();
    let limit = parse_line_count_arg(args.args(), 10);
    if limit == 0 {
        sys_exit(0)
    }

    let mut probe = [0u8; 1];
    let Some((_, total)) = read_stdin_chunk(0, &mut probe) else {
        sys_exit(0)
    };
    if total == 0 {
        sys_exit(0)
    }

    let mut last_b = [0u8; 1];
    let last_is_nl = read_stdin_chunk(total - 1, &mut last_b)
        .is_some_and(|(got, _)| got == 1 && last_b[0] == b'\n');
    let mut cursor = if last_is_nl { total - 1 } else { total };

    let mut chunk = [0u8; 1024];
    let mut start_off = 0usize;
    let mut newlines_seen = 0usize;

    'scan: while cursor > 0 {
        let block_start = cursor.saturating_sub(chunk.len());
        let want = cursor - block_start;
        let Some((got, _)) = read_stdin_chunk(block_start, &mut chunk[..want]) else {
            break;
        };
        if got == 0 {
            break;
        }
        for i in (0..got).rev() {
            if chunk[i] == b'\n' {
                newlines_seen += 1;
                if newlines_seen >= limit {
                    start_off = block_start + i + 1;
                    break 'scan;
                }
            }
        }
        cursor = block_start;
    }

    let mut out = BufWriter::<512>::new();
    let mut off = start_off;
    while off < total {
        let Some((got, _)) = read_stdin_chunk(off, &mut chunk) else {
            break;
        };
        if got == 0 {
            break;
        }
        out.write_all_bytes(&chunk[..got]);
        off = off.saturating_add(got);
    }
    if !last_is_nl {
        out.write_all_bytes(b"\n");
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
