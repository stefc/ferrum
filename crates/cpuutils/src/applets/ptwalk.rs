//! Applet `ptwalk`: traversiert die 4-Level-`CR3`-Seitentabelle via `CpuInspectGateway`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::OP_CPU_PTWALK;

use crate::common::stream_cpu_arg_text;

/// Applet `3 = "ptwalk"`: traversiert die 4-Level-`CR3`-Seitentabelle via `CpuInspectGateway`.
#[no_mangle]
pub extern "C" fn applet_ptwalk() -> ! {
    let args = ExecArgsBuf::fetch();
    let arg = args.args().trim();
    if arg.is_empty() {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[PTWALK] usage: ptwalk <0xVADDR>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(stream_cpu_arg_text(OP_CPU_PTWALK, arg))
}
