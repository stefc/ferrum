//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `shellutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Shell-UI-Befehle & Streaming-Pipe-Filter direkt ohne `run`:
//! `help`, `clear`, `tty`, `history`, `utils`, `grep`, `head`, `tail`, `wc`, `xxd`.
//!
//! Pipe-Filter lesen ihren Eingabestrom direkt über `CAP_STDIO::OP_EXEC_READ_STDIN`
//! (mit minimalen Rechten `CAP_BIT_TTY_OUT` ohne VFS-/Hardware-Zugriff!).

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    read_stdin_chunk, sys_call_leases, sys_call_reg, sys_exit, LeaseDesc, CAP_CPU_INSPECT,
    CAP_SESSION_CTRL, CAP_SYSINFO, CAP_VFS, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_CPU_RO, CAP_BIT_SYSINFO_RO,
    CAP_BIT_TTY_CTRL, CAP_BIT_TTY_OUT, CAP_BIT_VFS_RO, CMD_FLAG_ALIAS, OP_CPU_XXD_PHYS,
    OP_SYS_HISTORY, OP_SYS_LIST_COMMANDS, OP_SYS_LIST_UTILITIES, OP_SYS_TTY, OP_TTY_CLEAR,
    OP_VFS_READ_RANGE,
};
use ferrum_user_rt::uabi_wire::{HelpEntryWire, TtyStatusWire};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 11] = [
    applet_discover,
    applet_help,
    applet_clear,
    applet_tty,
    applet_history,
    applet_utils,
    applet_grep,
    applet_head,
    applet_tail,
    applet_wc,
    applet_xxd,
];

const CAPS_TTY_ONLY: u32 = CAP_BIT_TTY_OUT;
const CAPS_TTY_SYS: u32 = CAP_BIT_TTY_OUT | CAP_BIT_SYSINFO_RO;
const CAPS_TTY_CTRL: u32 = CAP_BIT_TTY_OUT | CAP_BIT_TTY_CTRL;
const CAPS_XXD: u32 = CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO | CAP_BIT_CPU_RO;

static SHELL_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "help",
        1,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "help",
        "",
    ),
    CommandDescriptor::new(
        "clear",
        2,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_CTRL,
        "clear (Ctrl+L)",
        "",
    ),
    CommandDescriptor::new(
        "tty",
        3,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "tty",
        "",
    ),
    CommandDescriptor::new(
        "history",
        4,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "history",
        "",
    ),
    CommandDescriptor::new(
        "utils",
        5,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "utils",
        "",
    ),
    CommandDescriptor::new(
        "grep",
        6,
        CommandCategory::Shell,
        CompletionKind::Subcommands,
        0,
        CAPS_TTY_ONLY,
        "grep [-i|-v] <pat>",
        "-i|-v|-iv",
    ),
    CommandDescriptor::new(
        "head",
        7,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_ONLY,
        "head [-n] [N]",
        "",
    ),
    CommandDescriptor::new(
        "tail",
        8,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_ONLY,
        "tail [-n] [N]",
        "",
    ),
    CommandDescriptor::new(
        "wc",
        9,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_ONLY,
        "wc",
        "",
    ),
    CommandDescriptor::new(
        "xxd",
        10,
        CommandCategory::Shell,
        CompletionKind::VfsPath,
        0,
        CAPS_XXD,
        "xxd [path|--phys 0xADDR [len]]",
        "--phys",
    ),
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}

/// Applet `0 = "__discover"`: registriert alle Shell- & Pipe-Filter-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(SHELL_COMMANDS)
}

fn call_read_struct(handle: u32, op: u16, buf: &mut [u8], words: [u64; 4]) -> i64 {
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len() as u32,
        flags: LEASE_WRITE,
    }];
    sys_call_leases(handle, op, &lease, words).status
}

fn stream_text_gateway(handle: u32, op: u16, words_prefix: [u64; 3], off_slot: usize) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let lease = [LeaseDesc {
            user_vaddr: chunk.as_mut_ptr() as u64,
            len: chunk.len() as u32,
            flags: LEASE_WRITE,
        }];
        let mut words = [0u64; 4];
        for (i, &w) in words_prefix.iter().enumerate() {
            if i < off_slot {
                words[i] = w;
            }
        }
        words[off_slot] = off;
        let rep = sys_call_leases(handle, op, &lease, words);
        if rep.status < 0 {
            let _ = out.flush_stdout();
            return 1;
        }
        let written = (rep.words[0] as usize).min(chunk.len());
        let total = rep.words[1];
        if written > 0 {
            out.write_all_bytes(&chunk[..written]);
            off = off.saturating_add(written as u64);
        }
        if written == 0 || off >= total {
            break;
        }
    }
    let _ = out.flush_stdout();
    0
}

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

/// Applet `2 = "clear"`: leert Scrollback über `SessionControl` (`CAP_SESSION_CTRL`).
#[no_mangle]
pub extern "C" fn applet_clear() -> ! {
    let rep = sys_call_reg(CAP_SESSION_CTRL, OP_TTY_CLEAR, [0; 5]);
    sys_exit(if rep.status == 0 { 0 } else { 1 })
}

/// Applet `3 = "tty"`: zeigt Rex-TTY-Session-Status.
#[no_mangle]
pub extern "C" fn applet_tty() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; TtyStatusWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_TTY, &mut buf, [0; 4]) == 0 {
        if let Some(t) = TtyStatusWire::from_bytes(&buf) {
            let _ = writeln!(
                out,
                "[TTY] Rex session server active | clients: ForgeGlass, COM1 | scrollback_lines={} scrollback_bytes={} max_lines={} history_entries={} (max={}) session_state={}",
                t.line_count, t.buffered_bytes, t.max_lines, t.history_len, t.max_history, t.state_str()
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[TTY] unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}

/// Applet `4 = "history"`: listet Befehls-History der aktiven Session.
#[no_mangle]
pub extern "C" fn applet_history() -> ! {
    sys_exit(stream_text_gateway(CAP_SYSINFO, OP_SYS_HISTORY, [0; 3], 0))
}

/// Applet `5 = "utils"`: listet alle per `__discover` geladenen Ring-3-Utility-ELFs.
#[no_mangle]
pub extern "C" fn applet_utils() -> ! {
    sys_exit(stream_text_gateway(
        CAP_SYSINFO,
        OP_SYS_LIST_UTILITIES,
        [0; 3],
        0,
    ))
}

fn strip_ansi_into(src: &[u8], dst: &mut [u8]) -> usize {
    let mut out_len = 0usize;
    let mut in_esc = false;
    for &b in src {
        if in_esc {
            if (b'@'..=b'~').contains(&b) {
                in_esc = false;
            }
            continue;
        }
        if b == 0x1B {
            in_esc = true;
            continue;
        }
        if out_len < dst.len() {
            dst[out_len] = b;
            out_len += 1;
        }
    }
    out_len
}

fn contains_bytes(haystack: &[u8], needle: &[u8], case_insensitive: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let max_start = haystack.len() - needle.len();
    for start in 0..=max_start {
        let mut ok = true;
        for j in 0..needle.len() {
            let a = haystack[start + j];
            let b = needle[j];
            let eq = if case_insensitive {
                a.eq_ignore_ascii_case(&b)
            } else {
                a == b
            };
            if !eq {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

/// Applet `6 = "grep"`: Ring-3-Stream-Filter (`grep [-i|-v|-iv] <pattern>`) über `OP_EXEC_READ_STDIN`.
#[no_mangle]
pub extern "C" fn applet_grep() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut ci = false;
    let mut inv = false;
    let mut pat_buf = [0u8; 256];
    let mut pat_len = 0usize;

    for tok in args.args().split_whitespace() {
        match tok {
            "-i" => ci = true,
            "-v" => inv = true,
            "-iv" | "-vi" => {
                ci = true;
                inv = true;
            }
            other => {
                if pat_len > 0 && pat_len < pat_buf.len() {
                    pat_buf[pat_len] = b' ';
                    pat_len += 1;
                }
                let take = other.len().min(pat_buf.len().saturating_sub(pat_len));
                pat_buf[pat_len..pat_len + take].copy_from_slice(&other.as_bytes()[..take]);
                pat_len += take;
            }
        }
    }

    let mut out = BufWriter::<512>::new();
    if pat_len == 0 {
        let _ = writeln!(out, "[GREP] usage: <cmd> | grep [-i|-v] <pattern>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let pattern = &pat_buf[..pat_len];

    let mut chunk = [0u8; 512];
    let mut line_buf = [0u8; 512];
    let mut plain_buf = [0u8; 512];
    let mut line_len = 0usize;
    let mut off = 0usize;

    let emit_line = |line: &[u8],
                     plain: &mut [u8; 512],
                     pat: &[u8],
                     case_i: bool,
                     invert: bool,
                     w: &mut BufWriter<512>| {
        let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
        let plen = strip_ansi_into(trimmed, plain);
        let matched = contains_bytes(&plain[..plen], pat, case_i);
        if matched != invert {
            w.write_all_bytes(trimmed);
            w.write_all_bytes(b"\n");
        }
    };

    while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
        if got == 0 {
            break;
        }
        for &b in &chunk[..got] {
            if b == b'\n' {
                emit_line(
                    &line_buf[..line_len],
                    &mut plain_buf,
                    pattern,
                    ci,
                    inv,
                    &mut out,
                );
                line_len = 0;
            } else if line_len < line_buf.len() {
                line_buf[line_len] = b;
                line_len += 1;
            }
        }
        off = off.saturating_add(got);
        if off >= total {
            break;
        }
    }
    if line_len > 0 {
        emit_line(
            &line_buf[..line_len],
            &mut plain_buf,
            pattern,
            ci,
            inv,
            &mut out,
        );
    }

    let _ = out.flush_stdout();
    sys_exit(0)
}

fn parse_line_count_arg(arg_str: &str, default_n: usize) -> usize {
    for tok in arg_str.split_whitespace() {
        if tok == "-n" {
            continue;
        }
        if let Ok(v) = tok.trim_start_matches('-').parse::<usize>() {
            return v;
        }
    }
    default_n
}

/// Applet `7 = "head"`: gibt die ersten `N` Zeilen (Default `10`) aus `OP_EXEC_READ_STDIN` aus.
#[no_mangle]
pub extern "C" fn applet_head() -> ! {
    let args = ExecArgsBuf::fetch();
    let limit = parse_line_count_arg(args.args(), 10);
    if limit == 0 {
        sys_exit(0)
    }

    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 512];
    let mut off = 0usize;
    let mut lines_done = 0usize;
    let mut last_was_nl = true;
    let mut saw_any = false;

    'outer: while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
        if got == 0 {
            break;
        }
        let mut emit_end = got;
        for (i, &b) in chunk[..got].iter().enumerate() {
            saw_any = true;
            last_was_nl = b == b'\n';
            if b == b'\n' {
                lines_done += 1;
                if lines_done >= limit {
                    emit_end = i + 1;
                    out.write_all_bytes(&chunk[..emit_end]);
                    break 'outer;
                }
            }
        }
        out.write_all_bytes(&chunk[..emit_end]);
        off = off.saturating_add(got);
        if off >= total {
            break;
        }
    }
    if saw_any && !last_was_nl && lines_done < limit {
        out.write_all_bytes(b"\n");
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `8 = "tail"`: gibt die letzten `N` Zeilen (Default `10`) per Rückwärts-Scan über
/// `OP_EXEC_READ_STDIN` ohne Zeilenlängen- oder Buffer-Limit aus.
#[no_mangle]
pub extern "C" fn applet_tail() -> ! {
    let args = ExecArgsBuf::fetch();
    let limit = parse_line_count_arg(args.args(), 10);
    if limit == 0 {
        sys_exit(0)
    }

    let mut probe = [0u8; 1];
    let Some((_, total)) = read_stdin_chunk(0, &mut probe) else {
        sys_exit(0)
    };
    if total == 0 {
        sys_exit(0)
    }

    let mut last_b = [0u8; 1];
    let last_is_nl = read_stdin_chunk(total - 1, &mut last_b)
        .is_some_and(|(got, _)| got == 1 && last_b[0] == b'\n');
    let mut cursor = if last_is_nl { total - 1 } else { total };

    let mut chunk = [0u8; 1024];
    let mut start_off = 0usize;
    let mut newlines_seen = 0usize;

    'scan: while cursor > 0 {
        let block_start = cursor.saturating_sub(chunk.len());
        let want = cursor - block_start;
        let Some((got, _)) = read_stdin_chunk(block_start, &mut chunk[..want]) else {
            break;
        };
        if got == 0 {
            break;
        }
        for i in (0..got).rev() {
            if chunk[i] == b'\n' {
                newlines_seen += 1;
                if newlines_seen >= limit {
                    start_off = block_start + i + 1;
                    break 'scan;
                }
            }
        }
        cursor = block_start;
    }

    let mut out = BufWriter::<512>::new();
    let mut off = start_off;
    while off < total {
        let Some((got, _)) = read_stdin_chunk(off, &mut chunk) else {
            break;
        };
        if got == 0 {
            break;
        }
        out.write_all_bytes(&chunk[..got]);
        off = off.saturating_add(got);
    }
    if !last_is_nl {
        out.write_all_bytes(b"\n");
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `9 = "wc"`: zählt Zeilen, Wörter und Bytes aus `OP_EXEC_READ_STDIN`.
#[no_mangle]
pub extern "C" fn applet_wc() -> ! {
    let mut chunk = [0u8; 1024];
    let mut off = 0usize;
    let mut lines = 0usize;
    let mut words = 0usize;
    let mut bytes = 0usize;
    let mut in_word = false;
    let mut last_was_nl = true;

    while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
        if got == 0 {
            break;
        }
        for &b in &chunk[..got] {
            bytes += 1;
            if b == b'\n' {
                lines += 1;
                last_was_nl = true;
            } else {
                last_was_nl = false;
            }
            if b.is_ascii_whitespace() {
                in_word = false;
            } else if !in_word {
                words += 1;
                in_word = true;
            }
        }
        off = off.saturating_add(got);
        if off >= total {
            break;
        }
    }
    if bytes > 0 && !last_was_nl {
        lines += 1;
    }

    let mut out = BufWriter::<128>::new();
    let _ = writeln!(out, "{:>6} {:>6} {:>6}", lines, words, bytes);
    let _ = out.flush_stdout();
    sys_exit(0)
}

fn parse_hex_or_dec_u64(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        let mut acc = 0u64;
        let mut any = false;
        for b in hex.bytes() {
            if b == b'_' {
                continue;
            }
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u64,
                b'a'..=b'f' => (b - b'a' + 10) as u64,
                b'A'..=b'F' => (b - b'A' + 10) as u64,
                _ => return None,
            };
            acc = acc.checked_mul(16)?.checked_add(d)?;
            any = true;
        }
        any.then_some(acc)
    } else {
        t.parse::<u64>().ok()
    }
}

fn format_xxd_colored(base_addr: u64, bytes: &[u8], out: &mut BufWriter<512>) {
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let addr = base_addr.wrapping_add((row * 16) as u64);
        let _ = write!(out, "{:08x}: ", addr);
        for i in 0..16 {
            if let Some(&b) = chunk.get(i) {
                let col = if b == 0 {
                    "\x1b[90m"
                } else if (0x20..=0x7E).contains(&b) {
                    "\x1b[32m"
                } else {
                    "\x1b[33m"
                };
                let _ = write!(out, "{}{:02x}\x1b[0m", col, b);
            } else {
                let _ = write!(out, "  ");
            }
            if i % 2 == 1 {
                let _ = write!(out, " ");
            }
        }
        let _ = write!(out, " ");
        for &b in chunk {
            if (0x20..=0x7E).contains(&b) {
                let _ = write!(out, "\x1b[32m{}\x1b[0m", b as char);
            } else {
                let _ = write!(out, "\x1b[90m.\x1b[0m");
            }
        }
        let _ = writeln!(out);
    }
}

fn fs_err_str(code: u64) -> &'static str {
    match code {
        1 => "not found",
        2 => "not a directory",
        3 => "is a directory",
        4 => "already exists",
        5 => "not empty",
        6 => "read-only filesystem",
        7 => "read-only mount",
        8 => "write protected",
        9 => "disk full",
        10 => "invalid filename",
        11 => "out of bounds",
        12 => "I/O error",
        _ => "error",
    }
}

/// Applet `10 = "xxd"`: farbiger Hex+ASCII-Dump für Piped-`stdin`, VFS-Dateien oder `--phys`.
#[no_mangle]
pub extern "C" fn applet_xxd() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    let mut out = BufWriter::<512>::new();

    if trimmed.is_empty() {
        // Pipe-Modus: liest `stdin` in 256-B-Blöcken (16-B-aligned) und dumpt farbig.
        let mut chunk = [0u8; 256];
        let mut off = 0usize;
        let mut any = false;
        while let Some((got, total)) = read_stdin_chunk(off, &mut chunk) {
            if got == 0 {
                break;
            }
            any = true;
            format_xxd_colored(off as u64, &chunk[..got], &mut out);
            off = off.saturating_add(got);
            if off >= total || off >= 16 * 1024 {
                break;
            }
        }
        if !any {
            let _ = writeln!(
                out,
                "[XXD] usage: xxd <path> | xxd --phys <0xADDR> [len] | <cmd> | xxd"
            );
        }
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    let mut parts = trimmed.split_whitespace();
    let first = parts.next().unwrap_or("");
    if first == "--phys" {
        let Some(addr_s) = parts.next() else {
            let _ = writeln!(out, "[XXD] usage: xxd --phys <0xADDR> [len]");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let Some(addr) = parse_hex_or_dec_u64(addr_s) else {
            let _ = writeln!(out, "[XXD] invalid address");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let len = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(128)
            .clamp(1, 512);
        let rc = stream_text_gateway(CAP_CPU_INSPECT, OP_CPU_XXD_PHYS, [addr, len, 0], 2);
        sys_exit(rc)
    }

    // VFS-Datei (bis 512 B) via `CAP_VFS::OP_VFS_READ_RANGE`.
    let mut fbuf = [0u8; 512];
    let leases = [
        LeaseDesc {
            user_vaddr: first.as_ptr() as u64,
            len: first.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: fbuf.as_mut_ptr() as u64,
            len: fbuf.len() as u32,
            flags: LEASE_WRITE,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_READ_RANGE, &leases, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let got = (rep.words[1] as usize).min(fbuf.len());
        format_xxd_colored(0, &fbuf[..got], &mut out);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[XXD] {}: {}", first, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}
