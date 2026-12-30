//! Applet `history`: listet Befehls-History der aktiven Session.

use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_HISTORY;

use crate::common::stream_text_gateway;

/// Applet `4 = "history"`: listet Befehls-History der aktiven Session.
#[no_mangle]
pub extern "C" fn applet_history() -> ! {
    sys_exit(stream_text_gateway(CAP_SYSINFO, OP_SYS_HISTORY, [0; 3], 0))
}
