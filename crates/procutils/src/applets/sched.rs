//! Applet `sched` (`sched`, `tasks`): listet kooperative Scheduler-Tasks.

use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_SCHED;

use crate::common::stream_gateway_text;

/// Applet `5 = "sched"` (`sched`, `tasks`): listet kooperative Scheduler-Tasks.
#[no_mangle]
pub extern "C" fn applet_sched() -> ! {
    sys_exit(stream_gateway_text(CAP_SYSINFO, OP_SYS_SCHED, [0; 2], 0))
}
