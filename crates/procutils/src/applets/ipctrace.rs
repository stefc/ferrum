//! Applet `ipctrace`: zeigt den IPC-Trace-Ringpuffer oder steuert `on|off|clear`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_PROC};
use ferrum_user_rt::uabi::{OP_PROC_IPCTRACE, OP_PROC_IPCTRACE_CTRL};

use crate::common::stream_gateway_text;

/// Applet `3 = "ipctrace"`: zeigt den IPC-Trace-Ringpuffer oder steuert `on|off|clear`.
#[no_mangle]
pub extern "C" fn applet_ipctrace() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    match trimmed {
        "on" | "off" | "clear" => {
            let (mode, msg) = match trimmed {
                "on" => (1u64, "[IPCTRACE] aktiviert\n"),
                "off" => (0u64, "[IPCTRACE] deaktiviert\n"),
                _ => (2u64, "[IPCTRACE] Ringpuffer geleert\n"),
            };
            let rep = sys_call_reg(CAP_PROC, OP_PROC_IPCTRACE_CTRL, [mode, 0, 0, 0, 0]);
            let mut out = BufWriter::<128>::new();
            if rep.status == 0 {
                let _ = write!(out, "{}", msg);
                let _ = out.flush_stdout();
                sys_exit(0)
            }
            let _ = writeln!(out, "[IPCTRACE] denied (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        _ => sys_exit(stream_gateway_text(CAP_PROC, OP_PROC_IPCTRACE, [0; 2], 0)),
    }
}
