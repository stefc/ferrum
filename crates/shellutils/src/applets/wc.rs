//! Applet `wc`: zählt Zeilen, Wörter und Bytes aus `OP_EXEC_READ_STDIN`.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{read_stdin_chunk, sys_exit};

/// Applet `9 = "wc"`: zählt Zeilen, Wörter und Bytes aus `OP_EXEC_READ_STDIN`.
#[no_mangle]
pub extern "C" fn applet_wc() -> ! {
    let mut chunk = [0u8; 1024];
    let mut off = 0usize;
    let mut lines = 0usize;
    let mut words = 0usize;
    let mut bytes = 0usize;
    let mut in_word = false;
    let mut last_was_nl = true;

    while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
        if got == 0 {
            break;
        }
        for &b in &chunk[..got] {
            bytes += 1;
            if b == b'\n' {
                lines += 1;
                last_was_nl = true;
            } else {
                last_was_nl = false;
            }
            if b.is_ascii_whitespace() {
                in_word = false;
            } else if !in_word {
                words += 1;
                in_word = true;
            }
        }
        off = off.saturating_add(got);
        if off >= total {
            break;
        }
    }
    if bytes > 0 && !last_was_nl {
        lines += 1;
    }

    let mut out = BufWriter::<128>::new();
    let _ = writeln!(out, "{:>6} {:>6} {:>6}", lines, words, bytes);
    let _ = out.flush_stdout();
    sys_exit(0)
}
