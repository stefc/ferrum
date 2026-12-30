//! Applet `clear`: leert Scrollback über `SessionControl` (`CAP_SESSION_CTRL`).

use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_SESSION_CTRL};
use ferrum_user_rt::uabi::OP_TTY_CLEAR;

/// Applet `2 = "clear"`: leert Scrollback über `SessionControl` (`CAP_SESSION_CTRL`).
#[no_mangle]
pub extern "C" fn applet_clear() -> ! {
    let rep = sys_call_reg(CAP_SESSION_CTRL, OP_TTY_CLEAR, [0; 5]);
    sys_exit(if rep.status == 0 { 0 } else { 1 })
}
