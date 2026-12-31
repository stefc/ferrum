//! Applet `help`: gruppierte Hilfe und Detailhilfe `help <befehl>` aus `COMMAND_REGISTRY`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_SYSINFO, LEASE_WRITE};
use ferrum_user_rt::uabi::{CommandCategory, CMD_FLAG_ALIAS, OP_SYS_LIST_COMMANDS};
use ferrum_user_rt::uabi_wire::HelpEntryWire;

fn cat_label(cat_u8: u8) -> &'static str {
    match cat_u8 {
        x if x == CommandCategory::Fs as u8 => "Dateisystem",
        x if x == CommandCategory::Shell as u8 => "Shell & Filter",
        x if x == CommandCategory::Core as u8 => "System & Speicher",
        x if x == CommandCategory::Hw as u8 => "Hardware & Storage",
        x if x == CommandCategory::Proc as u8 => "Prozesse & IPC",
        x if x == CommandCategory::Hud as u8 => "HUD & Grafik",
        x if x == CommandCategory::Kbd as u8 => "Eingabe & Tastatur",
        x if x == CommandCategory::Cpu as u8 => "CPU & Register",
        _ => "Sonstiges",
    }
}

/// Applet `1 = "help"`: gruppierte Hilfe oder Detailhilfe `help <befehl>`.
#[no_mangle]
pub extern "C" fn applet_help() -> ! {
    let args = ExecArgsBuf::fetch();
    let query = args.args().trim();
    let mut out = BufWriter::<512>::new();

    const CATS: &[(CommandCategory, &str)] = &[
        (CommandCategory::Fs, "Dateisystem       "),
        (CommandCategory::Shell, "Shell & Filter    "),
        (CommandCategory::Core, "System & Speicher "),
        (CommandCategory::Hw, "Hardware & Storage"),
        (CommandCategory::Proc, "Prozesse & IPC    "),
        (CommandCategory::Hud, "HUD & Grafik      "),
        (CommandCategory::Kbd, "Eingabe & Tastatur"),
        (CommandCategory::Cpu, "CPU & Register    "),
        (CommandCategory::Other, "Sonstiges         "),
    ];

    let mut entries = [HelpEntryWire {
        category: 0,
        flags: 0,
        is_builtin: 0,
        utility: [0; 16],
        name: [0; 16],
        usage: [0; 48],
    }; 128];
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

    if !query.is_empty() {
        let needle = query.split_whitespace().next().unwrap_or("");
        for e in &entries[..total_loaded] {
            if e.name_str() == needle {
                let usage = if e.usage_str().is_empty() {
                    e.name_str()
                } else {
                    e.usage_str()
                };
                let origin = if e.is_builtin != 0 {
                    "Ring-0 Builtin"
                } else {
                    e.utility_str()
                };
                let _ = writeln!(out, "\x1b[1;38;5;222m{}\x1b[0m", usage);
                let _ = writeln!(out, "  Kategorie : {}", cat_label(e.category));
                let _ = writeln!(out, "  Quelle    : {}", origin);
                if (e.flags & CMD_FLAG_ALIAS) != 0 {
                    let _ = writeln!(out, "  Typ       : Alias");
                }
                let _ = out.flush_stdout();
                sys_exit(0)
            }
        }
        let _ = writeln!(out, "[HELP] Unbekannter Befehl: {}", needle);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let _ = writeln!(
        out,
        "\x1b[1;38;5;222mFerrumOS Shell (Ring-3 Utilities via __discover + Ring-0 Core; 'help <cmd>' fuer Details):\x1b[0m"
    );

    for &(cat, label) in CATS {
        let mut first = true;
        let mut col = 22usize;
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
            } else if col + txt.len() + 3 > 100 {
                let _ = write!(out, "\n                      ");
                col = 22;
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
        "  \x1b[36mPipes & Umleitung :\x1b[0m <cmd> | grep [-i|-v] <pat> | head [-n] N | tail [-n] N | wc | xxd  |  > / >> <file>"
    );
    let _ = writeln!(
        out,
        "  \x1b[36mNavigation & HUD  :\x1b[0m Cmd+W/E/R/S/D/Y/X/C (Kompass) | Cmd+Space (DE/US) | PgUp/PgDn | Shift+Up/Dn | Esc (Vim)"
    );
    let _ = out.flush_stdout();
    sys_exit(0)
}
