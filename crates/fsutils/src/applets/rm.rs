//! Applet `rm`: löscht eine Datei.

use ferrum_user_rt::uabi::OP_VFS_RM;

use crate::common::single_path_rw_op;

/// Applet `14 = "rm"`: löscht eine Datei.
#[no_mangle]
pub extern "C" fn applet_rm() -> ! {
    single_path_rw_op(OP_VFS_RM, "rm", "rm <file>")
}
