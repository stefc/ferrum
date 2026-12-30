//! Applet `ps`: zeigt die Prozesstabelle inkl. `Parked`-Rebirth-Zähler.

use ferrum_user_rt::syscall::{sys_exit, CAP_PROC};
use ferrum_user_rt::uabi::OP_PROC_PS;

use crate::common::stream_gateway_text;

/// Applet `1 = "ps"`: zeigt die Prozesstabelle inkl. `Parked`-Rebirth-Zähler.
#[no_mangle]
pub extern "C" fn applet_ps() -> ! {
    sys_exit(stream_gateway_text(CAP_PROC, OP_PROC_PS, [0; 2], 0))
}
