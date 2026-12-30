//! Applet `bootchart`: gerahmte End-to-End-Boot-Zeitachse (`--ascii`, `--json`, `--yaml`, `--help`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::{fixed_str_slice, OP_SYS_BOOTCHART};
use ferrum_user_rt::uabi_wire::BootchartWire;

use crate::common::call_read_struct;

type Rgb = (u8, u8, u8);
type BadgePalette = (Rgb, Rgb, Rgb, Rgb);

/// Farbpalette für `[XYZ]`-Badges gemäß `assets/icons.webp` (`01`..`15`).
/// `(c0, c1, text_rgb, bar_accent_rgb)` — alle Zellen erfüllen WCAG >= 4,5:1.
const ICON_BADGE_PALETTE: [BadgePalette; 15] = [
    (
        (0x2C, 0x17, 0x50),
        (0x76, 0x24, 0xB5),
        (0xFF, 0xFF, 0xFF),
        (0xC0, 0x7C, 0xFF),
    ), // 01 BOO
    (
        (0x16, 0x10, 0x63),
        (0x43, 0x30, 0xCE),
        (0xFF, 0xFF, 0xFF),
        (0x8E, 0x80, 0xFF),
    ), // 02 IDT
    (
        (0x0A, 0x22, 0x66),
        (0x20, 0x54, 0xDF),
        (0xFF, 0xFF, 0xFF),
        (0x6B, 0xA0, 0xFF),
    ), // 03 MEM
    (
        (0x08, 0x36, 0x6E),
        (0x16, 0x7C, 0xC4),
        (0xFF, 0xFF, 0xFF),
        (0x6E, 0xC6, 0xF2),
    ), // 04 IRQ
    (
        (0x07, 0x8F, 0xA8),
        (0x5A, 0xEF, 0xF8),
        (0x08, 0x0A, 0x0F),
        (0x54, 0xE6, 0xFA),
    ), // 05 SMP
    (
        (0x08, 0x96, 0x80),
        (0x55, 0xF2, 0xDD),
        (0x08, 0x0A, 0x0F),
        (0x42, 0xEB, 0xCE),
    ), // 06 VTD
    (
        (0x0A, 0x8E, 0x68),
        (0x54, 0xEC, 0xA8),
        (0x08, 0x0A, 0x0F),
        (0x4A, 0xE8, 0xA8),
    ), // 07 AUD
    (
        (0x16, 0x9E, 0x3C),
        (0x5F, 0xF7, 0x92),
        (0x08, 0x0A, 0x0F),
        (0x58, 0xF0, 0x82),
    ), // 08 PCI
    (
        (0x35, 0xA2, 0x22),
        (0x88, 0xF8, 0x6C),
        (0x08, 0x0A, 0x0F),
        (0x7C, 0xF0, 0x56),
    ), // 09 USB
    (
        (0x75, 0xA2, 0x12),
        (0xCC, 0xF8, 0x6A),
        (0x08, 0x0A, 0x0F),
        (0xC2, 0xEE, 0x52),
    ), // 10 STO
    (
        (0xB5, 0x8E, 0x14),
        (0xF4, 0xE8, 0x7C),
        (0x08, 0x0A, 0x0F),
        (0xF5, 0xDC, 0x42),
    ), // 11 VFS
    (
        (0xB8, 0x70, 0x16),
        (0xFF, 0xCA, 0x7A),
        (0x08, 0x0A, 0x0F),
        (0xFA, 0xBC, 0x4A),
    ), // 12 SYS
    (
        (0xBD, 0x4C, 0x06),
        (0xFF, 0xA8, 0x3E),
        (0x08, 0x0A, 0x0F),
        (0xFF, 0x9E, 0x3A),
    ), // 13 HUD
    (
        (0x6E, 0x1B, 0x0E),
        (0xC4, 0x4A, 0x2D),
        (0xFF, 0xFF, 0xFF),
        (0xE0, 0x78, 0x5A),
    ), // 14 (res.)
    (
        (0x68, 0x1A, 0x0B),
        (0xB5, 0x5B, 0x34),
        (0xFF, 0xFF, 0xFF),
        (0xEA, 0x9B, 0x62),
    ), // 15 GUI
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum BootchartMode {
    Boxed,
    Ascii,
    Json,
    Yaml,
    Help,
}

#[inline]
const fn lerp_ch(a: u8, b: u8, num: usize, den: usize) -> u8 {
    let ai = a as i32;
    let bi = b as i32;
    let v = ai + ((bi - ai) * num as i32) / den as i32;
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

#[inline]
const fn lerp_rgb(c0: Rgb, c1: Rgb, num: usize, den: usize) -> Rgb {
    (
        lerp_ch(c0.0, c1.0, num, den),
        lerp_ch(c0.1, c1.1, num, den),
        lerp_ch(c0.2, c1.2, num, den),
    )
}

struct StackFmt<'a, const N: usize> {
    buf: &'a mut [u8; N],
    len: usize,
}

impl<'a, const N: usize> Write for StackFmt<'a, N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            if self.len < N {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        Ok(())
    }
}

fn fmt_sec_sep(us: u64, sep: char, buf: &mut [u8; 16]) -> usize {
    let centi = (us.saturating_add(5_000)) / 10_000;
    let whole = centi / 100;
    let frac = centi % 100;
    let mut s = StackFmt::<16> { buf, len: 0 };
    let _ = write!(s, "{}{}{:02} s", whole, sep, frac);
    s.len
}

fn fmt_delta_comma(delta_us: u64, buf: &mut [u8; 16]) -> usize {
    let mut s = StackFmt::<16> { buf, len: 0 };
    if delta_us < 1_000_000 {
        let tenths = (delta_us.saturating_add(50)) / 100;
        let _ = write!(s, "+{},{} ms", tenths / 10, tenths % 10);
    } else {
        let centi = (delta_us.saturating_add(5_000)) / 10_000;
        let _ = write!(s, "+{},{:02} s", centi / 100, centi % 100);
    }
    s.len
}

fn write_json_str(out: &mut BufWriter<512>, s: &str) {
    let _ = write!(out, "\"");
    for ch in s.chars() {
        match ch {
            '"' => {
                let _ = write!(out, "\\\"");
            }
            '\\' => {
                let _ = write!(out, "\\\\");
            }
            _ => {
                let _ = write!(out, "{}", ch);
            }
        }
    }
    let _ = write!(out, "\"");
}

fn write_ms_dot(out: &mut BufWriter<512>, us: u64) {
    let tenths = (us.saturating_add(50)) / 100;
    let _ = write!(out, "{}.{}", tenths / 10, tenths % 10);
}

fn write_opt_ms_dot(out: &mut BufWriter<512>, val_us: i64) {
    if val_us >= 0 {
        write_ms_dot(out, val_us as u64);
    } else {
        let _ = write!(out, "null");
    }
}

/// Berechnet `(axis_max_us, cols_per_sec, label_step_sec)` für die `48`-Spalten-Zeitachse.
fn compute_axis_scale(total_us: u64) -> (u64, usize, u64) {
    const MAX_COL: usize = 45;
    if total_us <= 1_000_000 {
        return (1_000_000, MAX_COL, 1);
    }
    let sec_ceil = total_us.div_ceil(1_000_000);
    let cols_per_sec = (MAX_COL / sec_ceil as usize).max(1);
    let axis_max_us = sec_ceil.saturating_mul(1_000_000);
    let label_step = if sec_ceil > 14 {
        5
    } else if sec_ceil > 7 {
        2
    } else {
        1
    };
    (axis_max_us, cols_per_sec, label_step)
}

/// Applet `7 = "bootchart"`: gerahmte End-to-End-Boot-Zeitachse (`--ascii`, `--json`, `--yaml`, `--help`).
#[no_mangle]
pub extern "C" fn applet_bootchart() -> ! {
    let exec_args = ExecArgsBuf::fetch();
    let mut mode: Option<BootchartMode> = None;
    let mut out = BufWriter::<512>::new();

    for tok in exec_args.args().split_ascii_whitespace() {
        let parsed = match tok {
            "--ascii" | "-a" => BootchartMode::Ascii,
            "--json" | "-j" => BootchartMode::Json,
            "--yaml" | "-y" => BootchartMode::Yaml,
            "--help" | "-h" => BootchartMode::Help,
            _ => {
                let _ = writeln!(out, "bootchart: unknown option '{}' (try --help)", tok);
                let _ = out.flush_stdout();
                sys_exit(2);
            }
        };
        if parsed == BootchartMode::Help {
            mode = Some(BootchartMode::Help);
            break;
        }
        if let Some(prev) = mode {
            if prev != parsed {
                let _ = writeln!(
                    out,
                    "bootchart: conflicting output flags (--ascii, --json, --yaml are mutually exclusive)"
                );
                let _ = out.flush_stdout();
                sys_exit(2);
            }
        }
        mode = Some(parsed);
    }

    let mode = mode.unwrap_or(BootchartMode::Boxed);
    if mode == BootchartMode::Help {
        let _ = writeln!(
            out,
            "Usage: bootchart [--ascii|-a | --json|-j | --yaml|-y | --help|-h]"
        );
        let _ = out.flush_stdout();
        sys_exit(0);
    }

    let mut buf = [0u8; BootchartWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_BOOTCHART, &mut buf, [0; 4]) != 0 {
        let _ = writeln!(out, "[BOOTCHART] unavailable");
        let _ = out.flush_stdout();
        sys_exit(1);
    }
    let Some(bc) = BootchartWire::from_bytes(&buf) else {
        sys_exit(1);
    };
    let cnt = (bc.count as usize).min(bc.items.len());
    let mut total_us = 0u64;
    for it in &bc.items[..cnt] {
        if it.end_us > total_us {
            total_us = it.end_us;
        }
    }

    if mode == BootchartMode::Json {
        let total_ms = (total_us.saturating_add(500)) / 1_000;
        let _ = writeln!(out, "{{");
        let _ = writeln!(out, "  \"schema_version\": 1,");
        let _ = writeln!(out, "  \"unit\": \"ms\",");
        let _ = write!(out, "  \"bootloader_ms\": ");
        write_opt_ms_dot(&mut out, bc.bootloader_us);
        let _ = writeln!(out, ",");
        let _ = write!(out, "  \"kernel_ready_ms\": ");
        write_opt_ms_dot(&mut out, bc.kernel_ready_us);
        let _ = writeln!(out, ",");
        let _ = write!(out, "  \"ui_settled_ms\": ");
        write_opt_ms_dot(&mut out, bc.ui_settled_us);
        let _ = writeln!(out, ",");
        let _ = write!(out, "  \"total_ms\": ");
        write_ms_dot(&mut out, total_us);
        let _ = writeln!(out, ",");
        let _ = writeln!(
            out,
            "  \"total_s\": {}.{:03},",
            total_ms / 1_000,
            total_ms % 1_000
        );
        let _ = writeln!(out, "  \"stages\": [");
        let _ = out.flush_stdout();
        let mut prev_us = 0u64;
        for (idx, it) in bc.items[..cnt].iter().enumerate() {
            let end_us = it.end_us.max(prev_us);
            let dur_us = end_us.saturating_sub(prev_us);
            let _ = writeln!(out, "    {{");
            let _ = writeln!(out, "      \"index\": {},", idx);
            let _ = write!(out, "      \"code\": ");
            write_json_str(&mut out, fixed_str_slice(&it.code));
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"name\": ");
            write_json_str(&mut out, fixed_str_slice(&it.label));
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"start_ms\": ");
            write_ms_dot(&mut out, prev_us);
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"end_ms\": ");
            write_ms_dot(&mut out, end_us);
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"duration_ms\": ");
            write_ms_dot(&mut out, dur_us);
            let _ = writeln!(out);
            let _ = writeln!(out, "    }}{}", if idx + 1 < cnt { "," } else { "" });
            let _ = out.flush_stdout();
            prev_us = end_us;
        }
        let _ = writeln!(out, "  ]");
        let _ = writeln!(out, "}}");
        let _ = out.flush_stdout();
        sys_exit(0);
    }

    if mode == BootchartMode::Yaml {
        let total_ms = (total_us.saturating_add(500)) / 1_000;
        let _ = writeln!(out, "schema_version: 1");
        let _ = writeln!(out, "unit: ms");
        let _ = write!(out, "bootloader_ms: ");
        write_opt_ms_dot(&mut out, bc.bootloader_us);
        let _ = writeln!(out);
        let _ = write!(out, "kernel_ready_ms: ");
        write_opt_ms_dot(&mut out, bc.kernel_ready_us);
        let _ = writeln!(out);
        let _ = write!(out, "ui_settled_ms: ");
        write_opt_ms_dot(&mut out, bc.ui_settled_us);
        let _ = writeln!(out);
        let _ = write!(out, "total_ms: ");
        write_ms_dot(&mut out, total_us);
        let _ = writeln!(out);
        let _ = writeln!(out, "total_s: {}.{:03}", total_ms / 1_000, total_ms % 1_000);
        let _ = writeln!(out, "stages:");
        let _ = out.flush_stdout();
        let mut prev_us = 0u64;
        for (idx, it) in bc.items[..cnt].iter().enumerate() {
            let end_us = it.end_us.max(prev_us);
            let dur_us = end_us.saturating_sub(prev_us);
            let _ = writeln!(out, "  - index: {}", idx);
            let _ = writeln!(out, "    code: {}", fixed_str_slice(&it.code));
            let _ = writeln!(out, "    name: {}", fixed_str_slice(&it.label));
            let _ = write!(out, "    start_ms: ");
            write_ms_dot(&mut out, prev_us);
            let _ = writeln!(out);
            let _ = write!(out, "    end_ms: ");
            write_ms_dot(&mut out, end_us);
            let _ = writeln!(out);
            let _ = write!(out, "    duration_ms: ");
            write_ms_dot(&mut out, dur_us);
            let _ = writeln!(out);
            let _ = out.flush_stdout();
            prev_us = end_us;
        }
        sys_exit(0);
    }

    // Boxed / ASCII (`92` sichtbare Spalten, `PLOT_W = 48`).
    const BOX_W: usize = 92;
    const PLOT_W: usize = 48;
    let ascii = mode == BootchartMode::Ascii;
    let (axis_max_us, cols_per_sec, label_step) = compute_axis_scale(total_us);
    let step_us = (axis_max_us / 45).max(1);

    let mut k_buf = [0u8; 16];
    let mut u_buf = [0u8; 16];
    let mut t_buf = [0u8; 16];
    let k_s = if bc.kernel_ready_us >= 0 {
        let n = fmt_sec_sep(bc.kernel_ready_us as u64, ',', &mut k_buf);
        core::str::from_utf8(&k_buf[..n]).unwrap_or("n/a")
    } else {
        "n/a"
    };
    let u_s = if bc.ui_settled_us >= 0 {
        let n = fmt_sec_sep(bc.ui_settled_us as u64, ',', &mut u_buf);
        core::str::from_utf8(&u_buf[..n]).unwrap_or("n/a")
    } else {
        "n/a"
    };
    let t_n = fmt_sec_sep(total_us, ',', &mut t_buf);
    let t_s = core::str::from_utf8(&t_buf[..t_n]).unwrap_or("0,00 s");

    // Kopfzeile (`92` sichtbare Zeichen)
    let title_plain_len = 3 + 9 + 10 + k_s.len() + 6 + u_s.len() + 10 + t_s.len() + 1;
    let dash_fill = BOX_W.saturating_sub(title_plain_len + 1);
    if ascii {
        let _ = write!(
            out,
            "+- BOOTCHART | Kernel {} | UI {} | Gesamt {} ",
            k_s, u_s, t_s
        );
        for _ in 0..dash_fill {
            let _ = write!(out, "-");
        }
        let _ = writeln!(out, "+");
    } else {
        let _ = write!(
            out,
            "\x1b[38;5;173m╭─ \x1b[1;38;5;222mBOOTCHART\x1b[0;38;2;200;210;226m · Kernel {} · UI {} · Gesamt {} \x1b[38;5;173m",
            k_s, u_s, t_s
        );
        for _ in 0..dash_fill {
            let _ = write!(out, "─");
        }
        let _ = writeln!(out, "╮\x1b[0m");
    }
    let _ = out.flush_stdout();

    let mut prev_us = 0u64;
    for it in &bc.items[..cnt] {
        let end_us = it.end_us.max(prev_us);
        let delta_us = end_us.saturating_sub(prev_us);
        let code = fixed_str_slice(&it.code);
        let label = fixed_str_slice(&it.label);
        let mut e_buf = [0u8; 16];
        let mut d_buf = [0u8; 16];
        let e_n = fmt_sec_sep(end_us, ',', &mut e_buf);
        let d_n = fmt_delta_comma(delta_us, &mut d_buf);
        let e_s = core::str::from_utf8(&e_buf[..e_n]).unwrap_or("0,00 s");
        let d_s = core::str::from_utf8(&d_buf[..d_n]).unwrap_or("+0,0 ms");

        let c_start = ((prev_us as u128 * 45u128 + axis_max_us as u128 / 2) / axis_max_us as u128)
            .min((PLOT_W - 1) as u128) as usize;
        let bar_w = if delta_us < step_us {
            1usize
        } else if delta_us < step_us.saturating_mul(2) {
            2usize
        } else {
            let c_end = ((end_us as u128 * 45u128 + axis_max_us as u128 / 2) / axis_max_us as u128)
                .min((PLOT_W - 1) as u128) as usize;
            (c_end.saturating_sub(c_start) + 1).max(3)
        }
        .min(PLOT_W.saturating_sub(c_start));

        if ascii {
            let _ = write!(out, "| [{:<3}] {:<15} {:>6} {:>9}  ", code, label, e_s, d_s);
            for i in 0..PLOT_W {
                if i < c_start || i >= c_start + bar_w {
                    let _ = write!(out, " ");
                } else if bar_w == 1 {
                    let _ = write!(out, "|");
                } else if i == c_start || i == c_start + bar_w - 1 {
                    let _ = write!(out, "+");
                } else {
                    let _ = write!(out, "-");
                }
            }
            let _ = writeln!(out, " |");
        } else {
            let pal = ICON_BADGE_PALETTE[(it.icon_idx as usize).min(ICON_BADGE_PALETTE.len() - 1)];
            let (c0, c1, fg, accent) = pal;
            let _ = write!(out, "\x1b[38;5;173m│\x1b[0m ");
            // 5-Zellen-Badge `[XYZ]` mit Hybrid-Gradient (`48;2` Fallback + `48:8:1` Pixel-Gradient)
            let mut badge = [b' '; 5];
            badge[0] = b'[';
            let cb = code.as_bytes();
            for j in 0..3 {
                if j < cb.len() {
                    badge[1 + j] = cb[j];
                }
            }
            badge[4] = b']';
            for (k, &ch_b) in badge.iter().enumerate() {
                let s0 = lerp_rgb(c0, c1, k, 5);
                let s1 = lerp_rgb(c0, c1, k + 1, 5);
                let sm = lerp_rgb(c0, c1, k * 2 + 1, 10);
                let _ = write!(
                    out,
                    "\x1b[1;38;2;{};{};{};48;2;{};{};{};48:8:1:{}:{}:{}:{}:{}:{}m{}",
                    fg.0,
                    fg.1,
                    fg.2,
                    sm.0,
                    sm.1,
                    sm.2,
                    s0.0,
                    s0.1,
                    s0.2,
                    s1.0,
                    s1.1,
                    s1.2,
                    ch_b as char
                );
            }
            let _ = write!(
                out,
                "\x1b[0m {:<15} \x1b[38;2;200;210;226m{:>6}\x1b[0m \x1b[38;2;{};{};{}m{:>9}\x1b[0m  ",
                label, e_s, accent.0, accent.1, accent.2, d_s
            );
            // Balken mit `SGR 53` (`capped_vertical`), sodass vertikale Linien nicht verschmelzen.
            let _ = write!(out, "\x1b[53;38;2;{};{};{}m", accent.0, accent.1, accent.2);
            for i in 0..PLOT_W {
                if i < c_start || i >= c_start + bar_w {
                    let _ = write!(out, " ");
                } else if bar_w == 1 {
                    let _ = write!(out, "│");
                } else if i == c_start {
                    let _ = write!(out, "├");
                } else if i == c_start + bar_w - 1 {
                    let _ = write!(out, "┤");
                } else {
                    let _ = write!(out, "─");
                }
            }
            let _ = writeln!(out, "\x1b[0m \x1b[38;5;173m│\x1b[0m");
        }
        let _ = out.flush_stdout();
        prev_us = end_us;
    }

    // Footer-Zeile 1: Legende + Achsenlinie mit 1,0-s-Ticks
    if ascii {
        let _ = write!(out, "| Dauer: | <67ms ++ <133ms +-+ Spanne    ");
        for i in 0..PLOT_W {
            if i == 0 || (cols_per_sec > 0 && i % cols_per_sec == 0) {
                let _ = write!(out, "+");
            } else {
                let _ = write!(out, "-");
            }
        }
        let _ = writeln!(out, " |");
    } else {
        let _ = write!(
            out,
            "\x1b[38;5;173m│\x1b[0m \x1b[38;2;150;162;182mDauer: \x1b[53m│\x1b[55m <67ms \x1b[53m├┤\x1b[55m <133ms \x1b[53m├─┤\x1b[55m Spanne\x1b[0m    "
        );
        for i in 0..PLOT_W {
            if i == 0 {
                let _ = write!(out, "\x1b[38;5;222m├\x1b[38;5;173m");
            } else if cols_per_sec > 0 && i % cols_per_sec == 0 {
                let _ = write!(out, "\x1b[38;5;222m┼\x1b[38;5;173m");
            } else {
                let _ = write!(out, "─");
            }
        }
        let _ = writeln!(out, "\x1b[0m \x1b[38;5;173m│\x1b[0m");
    }

    // Footer-Zeile 2: Zeitachsen-Labels (`0,0 s`, `1,0 s`, ...)
    let mut axis_lbl = [b' '; PLOT_W];
    let max_sec = axis_max_us / 1_000_000;
    let mut s = 0u64;
    while s <= max_sec {
        if s.is_multiple_of(label_step) {
            let pos = (s as usize).saturating_mul(cols_per_sec);
            let mut lbuf = [0u8; 8];
            let mut lf = StackFmt::<8> {
                buf: &mut lbuf,
                len: 0,
            };
            let _ = write!(lf, "{},0 s", s);
            let len = lf.len;
            if pos + len <= PLOT_W {
                axis_lbl[pos..pos + len].copy_from_slice(&lbuf[..len]);
            }
        }
        s += 1;
    }
    let axis_str = core::str::from_utf8(&axis_lbl).unwrap_or("");
    if ascii {
        let _ = writeln!(
            out,
            "| Zeitachse (RDTSC | 1,0 s Raster)       {} |",
            axis_str
        );
        let _ = write!(out, "+");
        for _ in 0..(BOX_W - 2) {
            let _ = write!(out, "-");
        }
        let _ = writeln!(out, "+");
    } else {
        let _ = writeln!(
            out,
            "\x1b[38;5;173m│\x1b[0m \x1b[38;2;150;162;182mZeitachse (RDTSC · 1,0 s Raster)\x1b[0m       \x1b[38;5;222m{}\x1b[0m \x1b[38;5;173m│\x1b[0m",
            axis_str
        );
        let _ = write!(out, "\x1b[38;5;173m╰");
        for _ in 0..(BOX_W - 2) {
            let _ = write!(out, "─");
        }
        let _ = writeln!(out, "╯\x1b[0m");
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
