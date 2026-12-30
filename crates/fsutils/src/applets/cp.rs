//! Applet `cp`: kopiert Dateien unter `WriteProtectPolicy`.

use crate::common::run_copy_move;

/// Applet `9 = "cp"`: kopiert Dateien unter `WriteProtectPolicy`.
#[no_mangle]
pub extern "C" fn applet_cp() -> ! {
    run_copy_move("cp", false)
}
