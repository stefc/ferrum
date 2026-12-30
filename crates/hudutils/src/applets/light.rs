//! Applet `light`: zeigt aktuelles LightingRig oder setzt manuelle Tageszeit / `auto`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_HUD};
use ferrum_user_rt::uabi::OP_HUD_SET_LIGHT;

use crate::common::{fetch_hud_status, fmt_milli_2dp, parse_hh_mm};

/// Applet `3 = "light"`: zeigt aktuelles LightingRig oder setzt manuelle Tageszeit / `auto`.
#[no_mangle]
pub extern "C" fn applet_light() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<512>::new();

    if rest.is_empty() {
        let Some(st) = fetch_hud_status() else {
            let _ = writeln!(out, "[LIGHT] status failed");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let _ = write!(
            out,
            "[LIGHT] {:02}:{:02} UTC src={} mode={} dir=(",
            st.rtc_hour,
            st.rtc_minute,
            st.light_src_str(),
            st.light_mode_str()
        );
        fmt_milli_2dp(st.light_dir_milli[0], &mut out);
        let _ = write!(out, ",");
        fmt_milli_2dp(st.light_dir_milli[1], &mut out);
        let _ = write!(out, ",");
        fmt_milli_2dp(st.light_dir_milli[2], &mut out);
        let _ = writeln!(out, ")");
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    if rest == "auto" {
        let rep = sys_call_reg(CAP_HUD, OP_HUD_SET_LIGHT, [0; 5]);
        if rep.status == 0 {
            let _ = writeln!(out, "[LIGHT] auto (CMOS-RTC)");
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        let _ = writeln!(out, "[LIGHT] auto failed (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if let Some(arg) = rest.strip_prefix("time ") {
        if let Some((h, m)) = parse_hh_mm(arg.trim()) {
            let rep = sys_call_reg(CAP_HUD, OP_HUD_SET_LIGHT, [1, h as u64, m as u64, 0, 0]);
            if rep.status == 0 {
                let _ = writeln!(out, "[LIGHT] override {:02}:{:02}", h, m);
                let _ = out.flush_stdout();
                sys_exit(0)
            }
            let _ = writeln!(out, "[LIGHT] override failed (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    }

    let _ = writeln!(out, "[LIGHT] usage: light [auto|time HH:MM]");
    let _ = out.flush_stdout();
    sys_exit(1)
}
