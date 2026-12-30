//! Applet `fonts`: zeigt Live-Status von `jetbrains-mono.fgf` & `boot.fgf` inkl. Showcase.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_HUD};
use ferrum_user_rt::uabi::OP_HUD_FONTS_STATUS;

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
