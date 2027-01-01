//! Applet `ipcbench`: führt die `RDTSC`-IPC- & `Parked`-Rebirth-Benchmark-Suite aus
//! (`--json`, `--yaml`, `--help`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_PROC};
use ferrum_user_rt::uabi::OP_PROC_IPCBENCH;

use crate::common::stream_gateway_text;

#[derive(Clone, Copy, PartialEq, Eq)]
enum IpcBenchMode {
    Boxed = 0,
    Json = 1,
    Yaml = 2,
    Help = 3,
}

/// Applet `4 = "ipcbench"`: führt die `RDTSC`-IPC- & `Parked`-Rebirth-Benchmark-Suite aus.
#[no_mangle]
pub extern "C" fn applet_ipcbench() -> ! {
    let exec_args = ExecArgsBuf::fetch();
    let mut mode: Option<IpcBenchMode> = None;
    let mut out = BufWriter::<256>::new();

    for tok in exec_args.args().split_ascii_whitespace() {
        let parsed = match tok {
            "--json" | "-j" => IpcBenchMode::Json,
            "--yaml" | "-y" => IpcBenchMode::Yaml,
            "--help" | "-h" => IpcBenchMode::Help,
            _ => {
                let _ = writeln!(out, "ipcbench: unknown option '{}' (try --help)", tok);
                let _ = out.flush_stdout();
                sys_exit(2);
            }
        };
        if parsed == IpcBenchMode::Help {
            mode = Some(IpcBenchMode::Help);
            break;
        }
        if let Some(prev) = mode {
            if prev != parsed {
                let _ = writeln!(
                    out,
                    "ipcbench: conflicting output flags (--json, --yaml are mutually exclusive)"
                );
                let _ = out.flush_stdout();
                sys_exit(2);
            }
        }
        mode = Some(parsed);
    }

    let mode = mode.unwrap_or(IpcBenchMode::Boxed);
    if mode == IpcBenchMode::Help {
        let _ = writeln!(out, "Usage: ipcbench [--json|-j | --yaml|-y | --help|-h]");
        let _ = out.flush_stdout();
        sys_exit(0);
    }

    sys_exit(stream_gateway_text(
        CAP_PROC,
        OP_PROC_IPCBENCH,
        [0, mode as u64],
        0,
    ))
}
