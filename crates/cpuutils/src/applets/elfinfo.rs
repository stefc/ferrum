//! Applet `elfinfo`: prüft `ELF64`-Segmente, `W^X` und Ed25519-`SIG1`/`APP1` via `CpuInspectGateway`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::OP_CPU_ELFINFO;

use crate::common::stream_cpu_arg_text;

/// Applet `4 = "elfinfo"`: prüft `ELF64`-Segmente, `W^X` und Ed25519-`SIG1`/`APP1` via `CpuInspectGateway`.
#[no_mangle]
pub extern "C" fn applet_elfinfo() -> ! {
    let args = ExecArgsBuf::fetch();
    let arg = args.args().trim();
    if arg.is_empty() {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[ELF] usage: elfinfo <path>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(stream_cpu_arg_text(OP_CPU_ELFINFO, arg))
}
