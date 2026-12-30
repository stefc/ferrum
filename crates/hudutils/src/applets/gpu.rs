//! Applet `gpu`: zeigt 3-Plane-Status, startet Slide-Replay oder Gen7-Dry-Run.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_HUD};
use ferrum_user_rt::uabi::{OP_HUD_REPLAY_SLIDE, OP_HUD_TEST_GEN7};

use crate::common::fetch_hud_status;

/// Applet `2 = "gpu"`: zeigt 3-Plane-Status, startet Slide-Replay oder Gen7-Dry-Run.
#[no_mangle]
pub extern "C" fn applet_gpu() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<512>::new();

    if rest.is_empty() || rest == "plane status" {
        let Some(st) = fetch_hud_status() else {
            let _ = writeln!(out, "[GPU] status failed");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let _ = writeln!(
            out,
            "[GPU] {:04X}:{:04X} ({}) | primary={} sprite={} ({}x{} @ {},{}) cursor={} ({},{})",
            st.gpu_vendor_id,
            st.gpu_device_id,
            st.gpu_kind_str(),
            st.primary_enabled != 0,
            st.sprite_enabled != 0,
            st.sprite_w,
            st.sprite_h,
            st.sprite_x,
            st.sprite_y,
            st.cursor_mode_str(),
            st.cursor_x,
            st.cursor_y
        );
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    if rest == "slide" {
        let rep = sys_call_reg(CAP_HUD, OP_HUD_REPLAY_SLIDE, [0; 5]);
        if rep.status == 0 {
            let _ = writeln!(out, "[GPU] Replaying magnetic slide-in...");
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        let _ = writeln!(out, "[GPU] slide failed (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if rest == "--test-gen7" {
        let rep = sys_call_reg(CAP_HUD, OP_HUD_TEST_GEN7, [0; 5]);
        if rep.status < 0 {
            let _ = writeln!(out, "[GPU] gen7-3plane-dry-run failed (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        if rep.words[0] == 0 {
            let _ = writeln!(out, "[GPU] gen7-3plane-dry-run: n/a on this target");
        } else {
            let passed = rep.words[1] != 0;
            let bits = rep.words[2];
            let _ = writeln!(
                out,
                "[GPU] gen7-3plane-dry-run: {} (ggtt={} rcs={} spr={} cur={})",
                if passed { "PASS" } else { "FAIL" },
                (bits & 1) != 0,
                (bits & 2) != 0,
                (bits & 4) != 0,
                (bits & 8) != 0
            );
        }
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    let _ = writeln!(out, "[GPU] usage: gpu [plane status|slide|--test-gen7]");
    let _ = out.flush_stdout();
    sys_exit(1)
}
