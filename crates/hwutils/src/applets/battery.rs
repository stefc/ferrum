//! Applet `battery`: zeigt den Apple-SMC-Akkuzustand.

use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::OP_HW_SMC_BATTERY;

use crate::common::stream_hw_text;

/// Applet `6 = "battery"`: zeigt den Apple-SMC-Akkuzustand.
#[no_mangle]
pub extern "C" fn applet_battery() -> ! {
    sys_exit(stream_hw_text(OP_HW_SMC_BATTERY, [0, 0, 0], 1))
}
