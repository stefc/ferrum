//! Applet `utils`: listet alle per `__discover` geladenen Ring-3-Utility-ELFs.

use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_LIST_UTILITIES;

use crate::common::stream_text_gateway;

/// Applet `5 = "utils"`: listet alle per `__discover` geladenen Ring-3-Utility-ELFs.
#[no_mangle]
pub extern "C" fn applet_utils() -> ! {
    sys_exit(stream_text_gateway(
        CAP_SYSINFO,
        OP_SYS_LIST_UTILITIES,
        [0; 3],
        0,
    ))
}
