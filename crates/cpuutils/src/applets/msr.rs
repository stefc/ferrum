//! Applet `msr`: liest strikt Read-Only-whitelisted MSRs via `CpuInspectGateway`.

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::OP_CPU_MSR;

use crate::common::stream_cpu_arg_text;

/// Applet `2 = "msr"`: liest strikt Read-Only-whitelisted MSRs via `CpuInspectGateway`.
#[no_mangle]
pub extern "C" fn applet_msr() -> ! {
    let args = ExecArgsBuf::fetch();
    sys_exit(stream_cpu_arg_text(OP_CPU_MSR, args.args().trim()))
}
