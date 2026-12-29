//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `hudutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` die HUD-/Display-/Licht-Befehle `fps`, `gpu`, `light` und `hud`
//! direkt ohne `run` über das `Phase-A`-Gateway `HudGateway` (`Slot 7`).

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_call_reg, sys_exit, LeaseDesc, CAP_HUD, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_HUD_CTRL, CAP_BIT_HUD_RO,
    CAP_BIT_TTY_OUT, OP_HUD_FONTS_STATUS, OP_HUD_REFRESH_PANEL, OP_HUD_REPLAY_SLIDE,
    OP_HUD_SET_FPS, OP_HUD_SET_LIGHT, OP_HUD_STATUS, OP_HUD_TEST_GEN7,
};
use ferrum_user_rt::uabi_wire::HudStatusWire;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 6] = [
    applet_discover,
    applet_fps,
    applet_gpu,
    applet_light,
    applet_hud,
    applet_fonts,
];

const CAPS_HUD: u32 = CAP_BIT_TTY_OUT | CAP_BIT_HUD_RO | CAP_BIT_HUD_CTRL;

static HUD_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "fps",
        1,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "fps [60|120|240|max]",
        "60|120|240|max",
    ),
    CommandDescriptor::new(
        "gpu",
        2,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "gpu [plane status|slide|--test-gen7]",
        "plane|slide|--test-gen7",
    ),
    CommandDescriptor::new(
        "light",
        3,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "light [auto|time HH:MM]",
        "auto|time",
    ),
    CommandDescriptor::new(
        "hud",
        4,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "hud [status|refresh|slide]",
        "status|refresh|slide",
    ),
    CommandDescriptor::new(
        "fonts",
        5,
        CommandCategory::Hud,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_HUD_RO,
        "fonts",
        "",
    ),
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}

#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(HUD_COMMANDS)
}

fn fetch_hud_status() -> Option<HudStatusWire> {
    let mut raw = [0u8; HudStatusWire::SIZE];
    let lease = [LeaseDesc {
        user_vaddr: raw.as_mut_ptr() as u64,
        len: raw.len() as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(CAP_HUD, OP_HUD_STATUS, &lease, [0; 4]);
    if rep.status < 0 {
        return None;
    }
    HudStatusWire::from_bytes(&raw)
}

fn fmt_milli_2dp(milli: i16, out: &mut BufWriter<512>) {
    let neg = milli < 0;
    let abs = milli.unsigned_abs() as u32;
    let centi = (abs + 5) / 10;
    let whole = centi / 100;
    let frac = centi % 100;
    if neg {
        let _ = write!(out, "-");
    }
    let _ = write!(out, "{}.{:02}", whole, frac);
}

fn parse_hh_mm(s: &str) -> Option<(u8, u8)> {
    let b = s.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return None;
    }
    let digit = |c: u8| -> Option<u8> {
        if c.is_ascii_digit() {
            Some(c - b'0')
        } else {
            None
        }
    };
    let h = digit(b[0])? * 10 + digit(b[1])?;
    let m = digit(b[3])? * 10 + digit(b[4])?;
    if h < 24 && m < 60 {
        Some((h, m))
    } else {
        None
    }
}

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

/// Applet `5 = "fonts"`: zeigt Live-Status von `jetbrains-mono.fgf` & `boot.fgf` inkl. Showcase.
#[no_mangle]
pub extern "C" fn applet_fonts() -> ! {
    let mut out = BufWriter::<512>::new();
    let rep = sys_call_reg(CAP_HUD, OP_HUD_FONTS_STATUS, [0; 5]);
    if rep.status < 0 {
        let _ = writeln!(out, "[FGF] font status unavailable (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let w0 = rep.words[0];
    let w1 = rep.words[1];
    let w2 = rep.words[2];
    let w3 = rep.words[3];

    let p_bytes = (w0 & 0xFFFF_FFFF) as u32;
    let p_glyphs = ((w0 >> 32) & 0xFFFF) as u16;
    let p_tier = ((w0 >> 48) & 0xFF) as u8;
    let p_loaded = ((w0 >> 56) & 1) != 0;
    let p_crc = (w1 & 0xFFFF_FFFF) as u32;
    let err_cnt = ((w1 >> 32) & 0xFFFF_FFFF) as u32;

    let f_bytes = (w2 & 0xFFFF_FFFF) as u32;
    let f_glyphs = ((w2 >> 32) & 0xFFFF) as u16;
    let f_tier = ((w2 >> 48) & 0xFF) as u8;
    let f_loaded = ((w2 >> 56) & 1) != 0;
    let f_crc = (w3 & 0xFFFF_FFFF) as u32;

    let _ = writeln!(out, "\x1b[1;38;5;222m[FGF FONTS]\x1b[0m errors={}", err_cnt);
    let _ = writeln!(
        out,
        "  primary  : jetbrains-mono.fgf loaded={} tier={} glyphs={} size={}B crc32=0x{:08X}",
        p_loaded, p_tier, p_glyphs, p_bytes, p_crc
    );
    let _ = writeln!(
        out,
        "  fallback : boot.fgf           loaded={} tier={} glyphs={} size={}B crc32=0x{:08X}",
        f_loaded, f_tier, f_glyphs, f_bytes, f_crc
    );
    let _ = writeln!(
        out,
        "  showcase : \u{E0A0} git  \u{F07B} rw  \u{F023} ro  \u{E7A8} rust  \u{F179} mac  ligas: -> => != <= >= =="
    );
    let _ = writeln!(
        out,
        "  styles   : \x1b[1mBold\x1b[0m \x1b[3mItalic\x1b[0m \x1b[4:3mCurly\x1b[0m \x1b[38:8:1:245:70:42:42:220:245mOKLab-FeTerm\x1b[0m"
    );
    let _ = out.flush_stdout();
    sys_exit(0)
}
