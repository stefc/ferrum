//! Applet `pci` (`pci`, `lspci`): Liste, `-v` und `--dump <bb:dd.f> [--ext]`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::{OP_HW_PCI, OP_HW_PCI_DUMP};

use crate::common::stream_hw_text;

fn parse_bdf(s: &str) -> Option<(u8, u8, u8)> {
    let (bus_s, rest) = s.trim().split_once(':')?;
    let (dev_s, func_s) = rest.split_once('.')?;
    let bus = u8::from_str_radix(bus_s, 16).ok()?;
    let dev = u8::from_str_radix(dev_s, 16).ok()?;
    let func = u8::from_str_radix(func_s, 16).ok()?;
    if dev < 32 && func < 8 {
        Some((bus, dev, func))
    } else {
        None
    }
}

/// Applet `1 = "pci"` (`pci`, `lspci`): Liste, `-v` und `--dump <bb:dd.f> [--ext]`.
#[no_mangle]
pub extern "C" fn applet_pci() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    if trimmed.is_empty() {
        sys_exit(stream_hw_text(OP_HW_PCI, [0, 0, 0], 1))
    }
    if trimmed == "-v" {
        sys_exit(stream_hw_text(OP_HW_PCI, [1, 0, 0], 1))
    }
    if let Some(rest) = trimmed.strip_prefix("--dump") {
        let mut parts = rest.split_whitespace();
        let mut out = BufWriter::<128>::new();
        let Some(bdf_s) = parts.next() else {
            let _ = writeln!(out, "[PCI] usage: pci --dump <bb:dd.f> [--ext]");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let Some((b, d, f)) = parse_bdf(bdf_s) else {
            let _ = writeln!(out, "[PCI] invalid BDF (expected bb:dd.f)");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let ext = u64::from(parts.any(|t| t == "--ext"));
        let bdf_packed = ((b as u64) << 16) | ((d as u64) << 8) | (f as u64);
        sys_exit(stream_hw_text(OP_HW_PCI_DUMP, [bdf_packed, ext, 0], 2))
    }
    let mut out = BufWriter::<128>::new();
    let _ = writeln!(out, "[PCI] usage: pci [-v | --dump <bb:dd.f> [--ext]]");
    let _ = out.flush_stdout();
    sys_exit(1)
}
