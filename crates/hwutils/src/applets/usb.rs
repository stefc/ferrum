//! Applet `usb` (`usb`, `lsusb`): Controller-/Geräteliste, `--ports` und `--rescan`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_HW};
use ferrum_user_rt::uabi::{OP_HW_USB, OP_HW_USB_RESCAN};

use crate::common::stream_hw_text;

/// Applet `2 = "usb"` (`usb`, `lsusb`): Controller-/Geräteliste, `--ports` und `--rescan`.
#[no_mangle]
pub extern "C" fn applet_usb() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    match trimmed {
        "" => sys_exit(stream_hw_text(OP_HW_USB, [0, 0, 0], 1)),
        "--ports" => sys_exit(stream_hw_text(OP_HW_USB, [1, 0, 0], 1)),
        "--rescan" => {
            let mut out = BufWriter::<128>::new();
            let rep = sys_call_reg(CAP_HW, OP_HW_USB_RESCAN, [0; 5]);
            if rep.status == 0 {
                let _ = writeln!(out, "[USB] Triggering live root-port rescan...");
                let _ = out.flush_stdout();
                sys_exit(0)
            }
            let _ = writeln!(out, "[USB] rescan denied (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        _ => {
            let mut out = BufWriter::<128>::new();
            let _ = writeln!(out, "[USB] usage: usb [--ports | --rescan]");
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    }
}
