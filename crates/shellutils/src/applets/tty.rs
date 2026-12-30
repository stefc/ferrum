//! Applet `tty`: zeigt Rex-TTY-Session-Status.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_TTY;
use ferrum_user_rt::uabi_wire::TtyStatusWire;

use crate::common::call_read_struct;

/// Applet `3 = "tty"`: zeigt Rex-TTY-Session-Status.
#[no_mangle]
pub extern "C" fn applet_tty() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; TtyStatusWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_TTY, &mut buf, [0; 4]) == 0 {
        if let Some(t) = TtyStatusWire::from_bytes(&buf) {
            let _ = writeln!(
                out,
                "[TTY] Rex session server active | clients: ForgeGlass, COM1 | scrollback_lines={} scrollback_bytes={} max_lines={} history_entries={} (max={}) session_state={}",
                t.line_count, t.buffered_bytes, t.max_lines, t.history_len, t.max_history, t.state_str()
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[TTY] unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}
