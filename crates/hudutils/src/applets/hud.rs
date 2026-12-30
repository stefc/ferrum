//! Applet `hud`: gebündelte HUD-Diagnose, Panel-Refresh und Slide-Replay.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_HUD};
use ferrum_user_rt::uabi::{OP_HUD_REFRESH_PANEL, OP_HUD_REPLAY_SLIDE};

use crate::common::fetch_hud_status;

/// Applet `4 = "hud"`: gebündelte HUD-Diagnose, Panel-Refresh und Slide-Replay.
#[no_mangle]
pub extern "C" fn applet_hud() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<512>::new();

    if rest.is_empty() || rest == "status" {
        let Some(st) = fetch_hud_status() else {
            let _ = writeln!(out, "[HUD] status failed");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let _ = writeln!(
            out,
            "[HUD] Forge Glass | GPU {:04X}:{:04X} ({}) | sprite {}x{} @ ({},{}) | cursor {} ({},{})",
            st.gpu_vendor_id,
            st.gpu_device_id,
            st.gpu_kind_str(),
            st.sprite_w,
            st.sprite_h,
            st.sprite_x,
            st.sprite_y,
            st.cursor_mode_str(),
            st.cursor_x,
            st.cursor_y
        );
        let _ = write!(
            out,
            "      pacing={} ({} us) live={} fps work={} us | light={} ({})",
            st.fps_mode_str(),
            st.fps_target_us,
            st.current_fps,
            st.current_frame_us,
            st.light_mode_str(),
            st.light_src_str()
        );
        if st.has_override != 0 {
            let _ = write!(
                out,
                " override {:02}:{:02}",
                st.override_hour, st.override_minute
            );
        }
        let _ = writeln!(out);
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    if rest == "refresh" {
        let rep = sys_call_reg(CAP_HUD, OP_HUD_REFRESH_PANEL, [0; 5]);
        if rep.status == 0 {
            let _ = writeln!(out, "[HUD] Refreshing Forge Glass panel...");
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        let _ = writeln!(out, "[HUD] refresh failed (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if rest == "slide" {
        let rep = sys_call_reg(CAP_HUD, OP_HUD_REPLAY_SLIDE, [0; 5]);
        if rep.status == 0 {
            let _ = writeln!(out, "[HUD] Replaying magnetic slide-in...");
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        let _ = writeln!(out, "[HUD] slide failed (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let _ = writeln!(out, "[HUD] usage: hud [status|refresh|slide]");
    let _ = out.flush_stdout();
    sys_exit(1)
}
