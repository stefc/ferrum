//! Applet `uname`: Cleanroom-POSIX-`uname` (`[UX-09]` `#11`) mit `ϜerrumΩΣ` im GOP-Terminal
//! und automatischer `FerrumOS`-Transliteration auf `COM1`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_VERSION;
use ferrum_user_rt::uabi_wire::VersionInfoWire;

use crate::common::call_read_struct;

/// Applet `11 = "uname"`: Cleanroom-POSIX-`uname` (`[UX-09]` `#11`) mit `ϜerrumΩΣ` im GOP-Terminal
/// und automatischer `FerrumOS`-Transliteration auf `COM1`.
#[no_mangle]
pub extern "C" fn applet_uname() -> ! {
    let exec_args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<512>::new();
    let mut s_f = false;
    let mut r_f = false;
    let mut v_f = false;
    let mut m_f = false;
    let mut p_f = false;
    let mut i_f = false;
    let mut o_f = false;
    let mut labeled = false;

    for tok in exec_args.args().split_ascii_whitespace() {
        match tok {
            "--all" => {
                s_f = true;
                r_f = true;
                v_f = true;
                m_f = true;
                p_f = true;
                i_f = true;
                o_f = true;
            }
            "--all-labeled" => {
                s_f = true;
                r_f = true;
                v_f = true;
                m_f = true;
                p_f = true;
                i_f = true;
                o_f = true;
                labeled = true;
            }
            s if s.starts_with('-') && s.len() > 1 && !s.starts_with("--") => {
                for ch in s[1..].chars() {
                    match ch {
                        's' => s_f = true,
                        'r' => r_f = true,
                        'v' => v_f = true,
                        'm' => m_f = true,
                        'p' => p_f = true,
                        'i' => i_f = true,
                        'o' => o_f = true,
                        'a' => {
                            s_f = true;
                            r_f = true;
                            v_f = true;
                            m_f = true;
                            p_f = true;
                            i_f = true;
                            o_f = true;
                        }
                        'A' => {
                            s_f = true;
                            r_f = true;
                            v_f = true;
                            m_f = true;
                            p_f = true;
                            i_f = true;
                            o_f = true;
                            labeled = true;
                        }
                        _ => {
                            let _ = writeln!(out, "uname: unknown option '-{}'", ch);
                            let _ = out.flush_stdout();
                            sys_exit(1)
                        }
                    }
                }
            }
            _ => {
                let _ = writeln!(out, "uname: unexpected operand '{}'", tok);
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        }
    }
    if !(s_f || r_f || v_f || m_f || p_f || i_f || o_f) {
        s_f = true;
    }

    let mut buf = [0u8; VersionInfoWire::SIZE];
    let (rel, ver, plat) = if call_read_struct(CAP_SYSINFO, OP_SYS_VERSION, &mut buf, [0; 4]) == 0 {
        if let Some(v) = VersionInfoWire::from_bytes(&buf) {
            let (vp, pp) = match v.target {
                0 => ("kernel.a1278", "MacBookPro9,2"),
                1 => ("kernel.a1425", "MacBookPro10,2"),
                2 => ("kernel.a1502", "MacBookPro12,1"),
                3 => ("kernel.a1708", "MacBookPro14,1"),
                4 => ("kernel.a1181", "MacBook5,2"),
                _ => ("kernel.generic", "x86_64-pc"),
            };
            (v, vp, pp)
        } else {
            let _ = writeln!(out, "[UNAME] VersionInfoWire decode failed");
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    } else {
        let _ = writeln!(out, "[UNAME] SysInfoReadOnly unavailable");
        let _ = out.flush_stdout();
        sys_exit(1)
    };

    let sysname = "ϜerrumΩΣ";
    let release = rel.version_str();
    let machine = "x86_64";
    let processor = "x86_64";
    let os = "ϜerrumΩΣ";

    if labeled {
        let _ = writeln!(out, "System    : {}", sysname);
        let _ = writeln!(out, "Release   : {}", release);
        let _ = writeln!(out, "Version   : {}", ver);
        let _ = writeln!(out, "Machine   : {}", machine);
        let _ = writeln!(out, "Processor : {}", processor);
        let _ = writeln!(out, "Platform  : {}", plat);
        let _ = writeln!(out, "OS        : {}", os);
    } else {
        let fields = [
            (s_f, sysname),
            (r_f, release),
            (v_f, ver),
            (m_f, machine),
            (p_f, processor),
            (i_f, plat),
            (o_f, os),
        ];
        let mut first = true;
        for (en, val) in fields {
            if !en {
                continue;
            }
            if !first {
                let _ = write!(out, " ");
            }
            let _ = write!(out, "{}", val);
            first = false;
        }
        let _ = writeln!(out);
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
