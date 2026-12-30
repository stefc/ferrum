//! Applet `smc`: zeigt den Apple-SMC-Sensor-/Lüfter-Status.

use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::OP_HW_SMC_BATTERY;

use crate::common::stream_hw_text;

/// Applet `7 = "smc"`: zeigt den Apple-SMC-Sensor-/Lüfter-Status.
#[no_mangle]
pub extern "C" fn applet_smc() -> ! {
    sys_exit(stream_hw_text(OP_HW_SMC_BATTERY, [1, 0, 0], 1))
}
