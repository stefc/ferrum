//! Applet `bootchart`: zeichnet das 320-Stufen-Achtelbalken-Diagramm (`--ascii` Fallback) in Ring 3.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::{fixed_str_slice, OP_SYS_BOOTCHART};
use ferrum_user_rt::uabi_wire::BootchartWire;

use crate::common::call_read_struct;

/// Applet `7 = "bootchart"`: zeichnet das 320-Stufen-Achtelbalken-Diagramm (`--ascii` Fallback) in Ring 3.
#[no_mangle]
pub extern "C" fn applet_bootchart() -> ! {
    let exec_args = ExecArgsBuf::fetch();
    let ascii_mode = exec_args
        .args()
        .split_ascii_whitespace()
        .any(|tok| tok == "--ascii" || tok == "-a");

    let mut out = BufWriter::<512>::new();
    let mut buf = [0u8; BootchartWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_BOOTCHART, &mut buf, [0; 4]) != 0 {
        let _ = writeln!(out, "[BOOTCHART] unavailable");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let Some(bc) = BootchartWire::from_bytes(&buf) else {
        sys_exit(1)
    };
    let cnt = (bc.count as usize).min(11);
    let mut max_ms = 1u64;
    for it in &bc.items[..cnt] {
        if it.ms > max_ms {
            max_ms = it.ms;
        }
    }
    let _ = write!(out, "\x1b[1;38;5;222m[BOOTCHART]\x1b[0m kernel_ready=");
    if bc.kernel_ready_ms >= 0 {
        let _ = write!(out, "{}ms", bc.kernel_ready_ms);
    } else {
        let _ = write!(out, "n/a");
    }
    let _ = write!(out, " | ui_settled=");
    if bc.ui_settled_ms >= 0 {
        let _ = writeln!(out, "{}ms", bc.ui_settled_ms);
    } else {
        let _ = writeln!(out, "n/a");
    }
    let _ = out.flush_stdout();
    let mut prev_ms = 0u64;
    const BAR_W: usize = 40;
    const SUB_TOTAL: u128 = (BAR_W * 8) as u128;
    const EIGHTHS: [&str; 8] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"];

    for it in &bc.items[..cnt] {
        let ms = it.ms;
        let delta = ms.saturating_sub(prev_ms);
        let start_sub = ((prev_ms.min(ms) as u128 * SUB_TOTAL) / max_ms as u128) as usize;
        let raw_end_sub = ((ms as u128 * SUB_TOTAL) / max_ms as u128).min(SUB_TOTAL) as usize;
        let end_sub = raw_end_sub.max(start_sub.saturating_add(1)).min(BAR_W * 8);

        if ascii_mode {
            let fill_start = (start_sub / 8).min(BAR_W);
            let fill_end = end_sub
                .div_ceil(8)
                .max(fill_start.saturating_add(1))
                .min(BAR_W);
            let mut bar = [b'.'; BAR_W];
            for slot in &mut bar[fill_start..fill_end] {
                *slot = b'#';
            }
            let bar_s = core::str::from_utf8(&bar).unwrap_or("");
            let _ = writeln!(
                out,
                "  \x1b[36m{:<14}\x1b[0m {:>5}ms (+{:>4}ms) [{}]",
                fixed_str_slice(&it.label),
                ms,
                delta,
                bar_s
            );
        } else {
            let color: u8 = if delta < 100 {
                81
            } else if delta < 250 {
                221
            } else {
                208
            };
            let _ = write!(
                out,
                "  \x1b[36m{:<14}\x1b[0m {:>5}ms (+{:>4}ms) │",
                fixed_str_slice(&it.label),
                ms,
                delta,
            );
            let mut colored = false;
            for cell in 0..BAR_W {
                let c0 = cell * 8;
                let c1 = c0 + 8;
                if end_sub <= c0 || start_sub >= c1 {
                    if colored {
                        let _ = write!(out, "\x1b[0m");
                        colored = false;
                    }
                    let _ = write!(out, "░");
                } else {
                    if !colored {
                        let _ = write!(out, "\x1b[38;5;{}m", color);
                        colored = true;
                    }
                    let lo = start_sub.max(c0);
                    let hi = end_sub.min(c1);
                    let eighths = (hi - lo).clamp(1, 8);
                    let _ = write!(out, "{}", EIGHTHS[eighths - 1]);
                }
            }
            if colored {
                let _ = write!(out, "\x1b[0m");
            }
            let _ = writeln!(out, "│");
        }
        let _ = out.flush_stdout();
        if ms > prev_ms {
            prev_ms = ms;
        }
    }
    sys_exit(0)
}
