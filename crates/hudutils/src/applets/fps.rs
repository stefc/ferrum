//! Applet `fps`: zeigt Live-FPS/Frame-Budget an oder schaltet das Pacing um.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_HUD};
use ferrum_user_rt::uabi::OP_HUD_SET_FPS;

use crate::common::fetch_hud_status;

/// Applet `1 = "fps"`: zeigt Live-FPS/Frame-Budget an oder schaltet das Pacing um.
#[no_mangle]
pub extern "C" fn applet_fps() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<512>::new();

    if rest.is_empty() {
        let Some(st) = fetch_hud_status() else {
            let _ = writeln!(out, "[FPS] status failed");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let _ = writeln!(
            out,
            "[FPS] mode={} ({} us budget) | live={} fps | work={} us",
            st.fps_mode_str(),
            st.fps_target_us,
            st.current_fps,
            st.current_frame_us
        );
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    let (code, msg) = match rest {
        "60" => (0u64, "[FPS] mode=60 (16667 us deadline)"),
        "120" => (1u64, "[FPS] mode=120 (8333 us deadline)"),
        "240" => (2u64, "[FPS] mode=240 (4167 us deadline)"),
        "max" => (3u64, "[FPS] mode=max (uncapped)"),
        _ => {
            let _ = writeln!(out, "[FPS] usage: fps [60|120|240|max]");
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    };
    let rep = sys_call_reg(CAP_HUD, OP_HUD_SET_FPS, [code, 0, 0, 0, 0]);
    if rep.status == 0 {
        let _ = writeln!(out, "{}", msg);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FPS] set failed (rc={})", rep.status);
    let _ = out.flush_stdout();
    sys_exit(1)
}
