//! Applet `lsblk` (`lsblk`, `disks`): listet Blockgeräte & Partitionen.

use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::OP_HW_LSBLK;

use crate::common::stream_hw_text;

/// Applet `3 = "lsblk"` (`lsblk`, `disks`): listet Blockgeräte & Partitionen.
#[no_mangle]
pub extern "C" fn applet_lsblk() -> ! {
    sys_exit(stream_hw_text(OP_HW_LSBLK, [0, 0, 0], 0))
}
