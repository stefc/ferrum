//! Applet `mv`: verschiebt Dateien unter `WriteProtectPolicy`.

use crate::common::run_copy_move;

/// Applet `10 = "mv"`: verschiebt Dateien unter `WriteProtectPolicy`.
#[no_mangle]
pub extern "C" fn applet_mv() -> ! {
    run_copy_move("mv", true)
}
