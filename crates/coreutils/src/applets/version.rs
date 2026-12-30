//! Applet `version`: gibt Version, Ziel-Kernelprofil und BootInfo-ABI-Version aus.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_VERSION;
use ferrum_user_rt::uabi_wire::VersionInfoWire;

use crate::common::call_read_struct;

/// Applet `3 = "version"`: gibt Version, Ziel-Kernelprofil und BootInfo-ABI-Version aus.
#[no_mangle]
pub extern "C" fn applet_version() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; VersionInfoWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_VERSION, &mut buf, [0; 4]) == 0 {
        if let Some(v) = VersionInfoWire::from_bytes(&buf) {
            let profile = match v.target {
                0 => "kernel.a1278 (Ivy AVX 1.0)",
                1 => "kernel.a1425 (Ivy AVX 1.0 Retina)",
                2 => "kernel.a1502 (Broadwell AVX2/FMA3)",
                3 => "kernel.a1708 (Kaby Lake)",
                4 => "kernel.a1181 (Core2 SSE2/SSSE3)",
                _ => "kernel.generic",
            };
            let _ = writeln!(
                out,
                "FerrumOS v{} | {} | BootInfo ABI v{}",
                v.version_str(),
                profile,
                v.abi_version
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[VERSION] SysInfoReadOnly unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}
