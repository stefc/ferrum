//! Applet `sysinfo`: Read-Only-Stream-Befehle (`acpi`, `nvram`, `idt`, `audio`).

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::{OP_SYS_ACPI, OP_SYS_IDT_AUDIO, OP_SYS_NVRAM};

use crate::common::stream_sysinfo_text;

/// Applet `8 = "sysinfo"`: Read-Only-Stream-Befehle (`acpi`, `nvram`, `idt`, `audio`).
#[no_mangle]
pub extern "C" fn applet_sys_stream() -> ! {
    let args = ExecArgsBuf::fetch();
    let rc = match args.verb() {
        "acpi" => stream_sysinfo_text(OP_SYS_ACPI, 0),
        "nvram" => stream_sysinfo_text(OP_SYS_NVRAM, 0),
        "idt" => stream_sysinfo_text(OP_SYS_IDT_AUDIO, 0),
        "audio" => stream_sysinfo_text(OP_SYS_IDT_AUDIO, 1),
        _ => 1,
    };
    sys_exit(rc)
}
