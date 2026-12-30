//! Applet `ipcbench`: führt die `RDTSC`-IPC- & `Parked`-Rebirth-Benchmark-Suite aus.

use ferrum_user_rt::syscall::{sys_exit, CAP_PROC};
use ferrum_user_rt::uabi::OP_PROC_IPCBENCH;

use crate::common::stream_gateway_text;

/// Applet `4 = "ipcbench"`: führt die `RDTSC`-IPC- & `Parked`-Rebirth-Benchmark-Suite aus.
#[no_mangle]
pub extern "C" fn applet_ipcbench() -> ! {
    sys_exit(stream_gateway_text(CAP_PROC, OP_PROC_IPCBENCH, [0; 2], 0))
}
