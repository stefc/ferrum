//! Applet `help`: gruppierte Hilfe dynamisch aus `COMMAND_REGISTRY` + Ring-0-Builtins.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_SYSINFO, LEASE_WRITE};
use ferrum_user_rt::uabi::{CommandCategory, CMD_FLAG_ALIAS, OP_SYS_LIST_COMMANDS};
use ferrum_user_rt::uabi_wire::HelpEntryWire;

/// Applet `1 = "help"`: gruppierte Hilfe dynamisch aus `COMMAND_REGISTRY` + Ring-0-Builtins.
#[no_mangle]
pub extern "C" fn applet_help() -> ! {
    let mut out = BufWriter::<512>::new();
    let _ = writeln!(
        out,
        "\x1b[1;38;5;222mFerrumOS Shell (8 Ring-3 Utilities via __discover + Ring-0 Core):\x1b[0m"
    );

    const CATS: &[(CommandCategory, &str)] = &[
        (CommandCategory::Shell, "Shl "),
        (CommandCategory::Core, "Core"),
        (CommandCategory::Fs, "FS  "),
        (CommandCategory::Kbd, "Kbd "),
        (CommandCategory::Hud, "HUD "),
        (CommandCategory::Proc, "Proc"),
        (CommandCategory::Hw, "HW  "),
        (CommandCategory::Cpu, "CPU "),
        (CommandCategory::Other, "Sys "),
    ];

    let mut entries = [HelpEntryWire {
        category: 0,
        flags: 0,
        is_builtin: 0,
        utility: [0; 16],
        name: [0; 16],
        usage: [0; 48],
    }; 96];
    let mut total_loaded = 0usize;
    let mut raw = [0u8; 32 * HelpEntryWire::SIZE];
    let mut offset = 0usize;
    loop {
        let lease = [LeaseDesc {
            user_vaddr: raw.as_mut_ptr() as u64,
            len: raw.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(
            CAP_SYSINFO,
            OP_SYS_LIST_COMMANDS,
            &lease,
            [offset as u64, 0, 0, 0],
        );
        if rep.status < 0 {
            break;
        }
        let got = rep.words[0] as usize;
        let total = rep.words[1] as usize;
        for i in 0..got {
            if total_loaded >= entries.len() {
                break;
            }
            if let Some(e) = HelpEntryWire::from_bytes(&raw[i * HelpEntryWire::SIZE..]) {
                entries[total_loaded] = e;
                total_loaded += 1;
            }
        }
        offset += got;
        if got == 0 || offset >= total || total_loaded >= entries.len() {
            break;
        }
    }

    for &(cat, label) in CATS {
        let mut first = true;
        let mut col = 8usize;
        for e in &entries[..total_loaded] {
            if e.category != (cat as u8) || (e.flags & CMD_FLAG_ALIAS) != 0 {
                continue;
            }
            let txt = if e.usage_str().is_empty() {
                e.name_str()
            } else {
                e.usage_str()
            };
            if first {
                let _ = write!(out, "  \x1b[36m{}:\x1b[0m ", label);
                first = false;
            } else if col + txt.len() + 3 > 96 {
                let _ = write!(out, "\n        ");
                col = 8;
            } else {
                let _ = write!(out, " | ");
                col += 3;
            }
            let _ = write!(out, "{}", txt);
            col += txt.len();
        }
        if !first {
            let _ = writeln!(out);
        }
    }
    let _ = writeln!(
        out,
        "  \x1b[36mPipe:\x1b[0m <cmd> | grep [-i|-v] <pat> | head [-n] N | tail [-n] N | wc | xxd  |  > / >> /mnt/data/<file>"
    );
    let _ = writeln!(
        out,
        "  \x1b[36mNav :\x1b[0m Cmd+W/E/R/S/D/Y/X/C (Kompass) | Cmd+A (Fullscreen) | Cmd+Q (Close) | PgUp/PgDn | Shift+Up/Dn | Esc (Vim)"
    );
    let _ = out.flush_stdout();
    sys_exit(0)
}
