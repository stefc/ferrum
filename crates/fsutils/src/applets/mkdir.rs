//! Applet `mkdir`: legt ein Verzeichnis an.

use ferrum_user_rt::uabi::OP_VFS_MKDIR;

use crate::common::single_path_rw_op;

/// Applet `11 = "mkdir"`: legt ein Verzeichnis an.
#[no_mangle]
pub extern "C" fn applet_mkdir() -> ! {
    single_path_rw_op(OP_VFS_MKDIR, "mkdir", "mkdir <dir>")
}
