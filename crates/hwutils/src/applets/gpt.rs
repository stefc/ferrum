//! Applet `gpt`: zeigt die GPT-Partitionstabelle eines Datenträgers.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::OP_HW_GPT;

use crate::common::stream_hw_text_with_spec;

/// Applet `4 = "gpt"`: zeigt die GPT-Partitionstabelle eines Datenträgers.
#[no_mangle]
pub extern "C" fn applet_gpt() -> ! {
    let args = ExecArgsBuf::fetch();
    let spec = args.args().trim();
    if spec.is_empty() {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[GPT] usage: gpt <disk>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(stream_hw_text_with_spec(OP_HW_GPT, spec, [0, 0], 0))
}
