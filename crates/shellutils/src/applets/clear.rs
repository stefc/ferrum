//! Applet `clear`: leert Bildschirm/Scrollback (`-x` erhält Scrollback) über `SessionControl`.

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_SESSION_CTRL};
use ferrum_user_rt::uabi::OP_TTY_CLEAR;

/// Applet `2 = "clear"`: leert Bildschirm (`-x` erhält Scrollback über ANSI `CSI 2J H`).
#[no_mangle]
pub extern "C" fn applet_clear() -> ! {
    let args = ExecArgsBuf::fetch();
    let keep_scrollback = args.args().split_whitespace().any(|t| t == "-x");
    if keep_scrollback {
        let mut out = BufWriter::<32>::new();
        out.write_all_bytes(b"\x1b[2J\x1b[H");
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let rep = sys_call_reg(CAP_SESSION_CTRL, OP_TTY_CLEAR, [0; 5]);
    sys_exit(if rep.status == 0 { 0 } else { 1 })
}
