//! Applet `rmdir`: löscht ein leeres Verzeichnis.

use ferrum_user_rt::uabi::OP_VFS_RMDIR;

use crate::common::single_path_rw_op;

/// Applet `15 = "rmdir"`: löscht ein leeres Verzeichnis.
#[no_mangle]
pub extern "C" fn applet_rmdir() -> ! {
    single_path_rw_op(OP_VFS_RMDIR, "rmdir", "rmdir <dir>")
}
