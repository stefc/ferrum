//! Applet `drvkill`: triggert einen gezielten Fault + Supervisor-Neustart auf einem Ring-3-Treiber.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_PROC};
use ferrum_user_rt::uabi::OP_PROC_DRVKILL;

use crate::common::stream_gateway_text;

/// Applet `7 = "drvkill"`: triggert einen gezielten Fault + Supervisor-Neustart auf einem Ring-3-Treiber.
#[no_mangle]
pub extern "C" fn applet_drvkill() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    let svc_id: u64 = match trimmed {
        "usb" | "usb-drv" => 0,
        "storage" | "storage-drv" => 1,
        "vfs" | "vfs-server" => 2,
        "audio" | "audio-drv" => 3,
        _ => {
            let mut out = BufWriter::<128>::new();
            let _ = writeln!(out, "[DRVKILL] usage: drvkill <usb|storage|vfs|audio>");
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    };
    sys_exit(stream_gateway_text(
        CAP_PROC,
        OP_PROC_DRVKILL,
        [svc_id, 0],
        1,
    ))
}
