//! Applet `power` (`reboot`, `poweroff`, `shutdown`): ruft `PowerControl` (Slot `8`) auf.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_POWER};
use ferrum_user_rt::uabi::{OP_POWER_POWEROFF, OP_POWER_REBOOT};

/// Applet `10 = "power"` (`reboot`, `poweroff`, `shutdown`): ruft `PowerControl` (Slot `8`) auf.
#[no_mangle]
pub extern "C" fn applet_power() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<128>::new();
    let (op, msg) = match args.verb() {
        "reboot" => (
            OP_POWER_REBOOT,
            "[POWER] Syncing VFS/storage & rebooting...\n",
        ),
        _ => (
            OP_POWER_POWEROFF,
            "[POWER] Syncing VFS/storage & ACPI S5 poweroff...\n",
        ),
    };
    let rep = sys_call_reg(CAP_POWER, op, [0; 5]);
    if rep.status == 0 {
        let _ = write!(out, "{}", msg);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[POWER] PowerControl denied (rc={})", rep.status);
    let _ = out.flush_stdout();
    sys_exit(1)
}
