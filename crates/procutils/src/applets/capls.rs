//! Applet `capls`: listet Capability-Handles aller oder eines bestimmten Prozess-Slots.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_PROC};
use ferrum_user_rt::uabi::OP_PROC_CAPLS;

use crate::common::stream_gateway_text;

/// Applet `2 = "capls"`: listet Capability-Handles aller oder eines bestimmten Prozess-Slots.
#[no_mangle]
pub extern "C" fn applet_capls() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    let (has_filter, slot) = if trimmed.is_empty() {
        (0u64, 0u64)
    } else if let Some(v) = trimmed
        .split(':')
        .next()
        .and_then(|s| s.parse::<u64>().ok())
    {
        (1u64, v)
    } else {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[CAPLS] usage: capls [pid[:gen]]");
        let _ = out.flush_stdout();
        sys_exit(1)
    };
    sys_exit(stream_gateway_text(
        CAP_PROC,
        OP_PROC_CAPLS,
        [has_filter, slot],
        2,
    ))
}
