//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `fsutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle 15 Dateisystem-Befehle direkt ohne `run`:
//! `pwd`, `cd`, `ls`, `cat`, `cp`, `mv`, `stat`, `mount`, `umount`, `df`,
//! `mkdir`, `touch`, `write`, `rm`, `rmdir`.
//!
//! Sämtliche Zugriffe laufen über die capability-getrennten `Phase-A`-Gateways
//! `VfsGateway` (`RO`/`RW` unter `WriteProtectPolicy`), `VfsChdir` (exklusiv `cd`)
//! und `VfsAdmin` (exklusiv `mount`/`umount`).

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, CAP_VFS_ADMIN, CAP_VFS_CHDIR, LEASE_READ,
    LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_TTY_OUT, CAP_BIT_VFS_ADMIN,
    CAP_BIT_VFS_CHDIR, CAP_BIT_VFS_RO, CAP_BIT_VFS_RW, OP_VFS_CHDIR, OP_VFS_COPY_MOVE,
    OP_VFS_GET_CWD, OP_VFS_LIST_MOUNTS, OP_VFS_MKDIR, OP_VFS_MOUNT, OP_VFS_READDIR,
    OP_VFS_READ_RANGE, OP_VFS_RM, OP_VFS_RMDIR, OP_VFS_STAT, OP_VFS_UMOUNT, OP_VFS_WRITE_FILE,
};
use ferrum_user_rt::uabi_wire::{VfsEntryWire, VfsMountWire, VFS_KIND_DIR};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 16] = [
    applet_discover,
    applet_pwd,
    applet_cd,
    applet_ls,
    applet_cat,
    applet_stat,
    applet_df,
    applet_mount,
    applet_umount,
    applet_cp_mv,
    applet_cp_mv,
    applet_mkdir,
    applet_touch,
    applet_write,
    applet_rm,
    applet_rmdir,
];

const CAPS_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO;
const CAPS_CHDIR: u32 = CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO | CAP_BIT_VFS_CHDIR;
const CAPS_RW: u32 = CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO | CAP_BIT_VFS_RW;
const CAPS_ADMIN: u32 = CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO | CAP_BIT_VFS_ADMIN;

static FS_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "pwd",
        1,
        CommandCategory::Fs,
        CompletionKind::None,
        0,
        CAPS_RO,
        "pwd",
        "",
    ),
    CommandDescriptor::new(
        "cd",
        2,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_CHDIR,
        "cd [path|-]",
        "",
    ),
    CommandDescriptor::new(
        "ls",
        3,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RO,
        "ls [-l|-a] [path]",
        "",
    ),
    CommandDescriptor::new(
        "cat",
        4,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RO,
        "cat <file> [-n] [--head N] [--hex]",
        "",
    ),
    CommandDescriptor::new(
        "stat",
        5,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RO,
        "stat <path>",
        "",
    ),
    CommandDescriptor::new(
        "df",
        6,
        CommandCategory::Fs,
        CompletionKind::None,
        0,
        CAPS_RO,
        "df",
        "",
    ),
    CommandDescriptor::new(
        "mount",
        7,
        CommandCategory::Fs,
        CompletionKind::BlockDevice,
        0,
        CAPS_ADMIN,
        "mount [--ro|--rw] <part> <mp>",
        "",
    ),
    CommandDescriptor::new(
        "umount",
        8,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_ADMIN,
        "umount <mp>",
        "",
    ),
    CommandDescriptor::new(
        "cp",
        9,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RW,
        "cp <src> <dst>",
        "",
    ),
    CommandDescriptor::new(
        "mv",
        10,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RW,
        "mv <src> <dst>",
        "",
    ),
    CommandDescriptor::new(
        "mkdir",
        11,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RW,
        "mkdir <dir>",
        "",
    ),
    CommandDescriptor::new(
        "touch",
        12,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RW,
        "touch <file>",
        "",
    ),
    CommandDescriptor::new(
        "write",
        13,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RW,
        "write <file> <txt>",
        "",
    ),
    CommandDescriptor::new(
        "rm",
        14,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RW,
        "rm <file>",
        "",
    ),
    CommandDescriptor::new(
        "rmdir",
        15,
        CommandCategory::Fs,
        CompletionKind::VfsPath,
        0,
        CAPS_RW,
        "rmdir <dir>",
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
    publish_and_exit(FS_COMMANDS)
}

fn fs_err_str(code: u64) -> &'static str {
    match code {
        1 => "not found",
        2 => "not a directory",
        3 => "is a directory",
        4 => "read-only filesystem",
        5 => "already exists",
        6 => "directory not empty",
        7 => "invalid path",
        8 => "no space left",
        9 => "i/o error",
        _ => "filesystem error",
    }
}

fn fmt_bytes_short(bytes: u64, out: &mut BufWriter<512>) {
    if bytes >= 1024 * 1024 * 1024 {
        let t = (bytes as u128 * 10) / (1024 * 1024 * 1024);
        let _ = write!(out, "{}.{}G", t / 10, t % 10);
    } else if bytes >= 1024 * 1024 {
        let t = (bytes as u128 * 10) / (1024 * 1024);
        let _ = write!(out, "{}.{}M", t / 10, t % 10);
    } else if bytes >= 1024 {
        let t = (bytes as u128 * 10) / 1024;
        let _ = write!(out, "{}.{}K", t / 10, t % 10);
    } else {
        let _ = write!(out, "{}B", bytes);
    }
}

fn fmt_bytes_short_buf(bytes: u64, buf: &mut [u8; 16]) -> &str {
    let mut w = BufWriter::<16>::buffered();
    if bytes >= 1024 * 1024 * 1024 {
        let t = (bytes as u128 * 10) / (1024 * 1024 * 1024);
        let _ = write!(w, "{}.{}G", t / 10, t % 10);
    } else if bytes >= 1024 * 1024 {
        let t = (bytes as u128 * 10) / (1024 * 1024);
        let _ = write!(w, "{}.{}M", t / 10, t % 10);
    } else if bytes >= 1024 {
        let t = (bytes as u128 * 10) / 1024;
        let _ = write!(w, "{}.{}K", t / 10, t % 10);
    } else {
        let _ = write!(w, "{}B", bytes);
    }
    let s = w.as_bytes();
    let n = s.len().min(16);
    buf[..n].copy_from_slice(&s[..n]);
    core::str::from_utf8(&buf[..n]).unwrap_or("0B")
}

fn vfs_stat(path: &str) -> Result<VfsEntryWire, u64> {
    let mut raw = [0u8; VfsEntryWire::SIZE];
    let leases = [
        LeaseDesc {
            user_vaddr: path.as_ptr() as u64,
            len: path.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: raw.as_mut_ptr() as u64,
            len: raw.len() as u32,
            flags: LEASE_WRITE,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_STAT, &leases, [0; 4]);
    if rep.status < 0 {
        return Err(10);
    }
    if rep.words[0] != 0 {
        return Err(rep.words[0]);
    }
    VfsEntryWire::from_bytes(&raw).ok_or(10)
}

/// Applet `1 = "pwd"`: gibt das aktuelle Arbeitsverzeichnis aus.
#[no_mangle]
pub extern "C" fn applet_pwd() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; 256];
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len() as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_GET_CWD, &lease, [0; 4]);
    if rep.status == 0 {
        let n = (rep.words[0] as usize).min(buf.len());
        let s = core::str::from_utf8(&buf[..n]).unwrap_or("/");
        let _ = writeln!(out, "{}", s);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] pwd failed (rc={})", rep.status);
    let _ = out.flush_stdout();
    sys_exit(1)
}

/// Applet `2 = "cd"`: wechselt das Session-Arbeitsverzeichnis in Ring 3 via `CAP_VFS_CHDIR`.
#[no_mangle]
pub extern "C" fn applet_cd() -> ! {
    let args = ExecArgsBuf::fetch();
    let target = args.args().trim();
    let mut out = BufWriter::<256>::new();
    let lease = [LeaseDesc {
        user_vaddr: target.as_ptr() as u64,
        len: target.len() as u32,
        flags: LEASE_READ,
    }];
    let rep = sys_call_leases(CAP_VFS_CHDIR, OP_VFS_CHDIR, &lease, [0; 4]);
    if rep.status < 0 {
        let _ = writeln!(out, "[FS] cd denied (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if rep.words[0] != 0 {
        let _ = writeln!(out, "[FS] cd {}: {}", target, fs_err_str(rep.words[0]));
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(0)
}

/// Applet `3 = "ls"`: listet Verzeichnisse (`-l`, `-a`, `-la`) inkl. In-Place-Shellsort in Ring 3.
#[no_mangle]
pub extern "C" fn applet_ls() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut long = false;
    let mut show_all = false;
    let mut path_arg = "";
    for tok in args.args().split_whitespace() {
        if tok == "-l" {
            long = true;
        } else if tok == "-a" {
            show_all = true;
        } else if tok == "-la" || tok == "-al" {
            long = true;
            show_all = true;
        } else {
            path_arg = tok;
        }
    }

    let mut out = BufWriter::<512>::new();
    const MAX_LS: usize = 128;
    let mut entries = [VfsEntryWire::default(); MAX_LS];
    let mut count = 0usize;
    let mut raw = [0u8; 32 * VfsEntryWire::SIZE];
    let mut start = 0usize;

    loop {
        let leases = [
            LeaseDesc {
                user_vaddr: path_arg.as_ptr() as u64,
                len: path_arg.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: raw.as_mut_ptr() as u64,
                len: raw.len() as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_READDIR, &leases, [start as u64, 0, 0, 0]);
        if rep.status < 0 {
            let _ = writeln!(out, "[FS] ls failed (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let fs_err = rep.words[0];
        if fs_err == 2 {
            // NotADirectory -> Einzeldatei via stat anzeigen.
            if let Ok(e) = vfs_stat(path_arg) {
                let _ = write!(out, "{} (", e.name_str());
                fmt_bytes_short(e.size, &mut out);
                let _ = writeln!(out, ")");
                let _ = out.flush_stdout();
                sys_exit(0)
            }
        }
        if fs_err != 0 {
            let _ = writeln!(out, "[FS] ls {}: {}", path_arg, fs_err_str(fs_err));
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let got = rep.words[1] as usize;
        let total = rep.words[2] as usize;
        for i in 0..got {
            if count >= MAX_LS {
                break;
            }
            if let Some(e) = VfsEntryWire::from_bytes(&raw[i * VfsEntryWire::SIZE..]) {
                if show_all || !e.name_str().starts_with('.') {
                    entries[count] = e;
                    count += 1;
                }
            }
        }
        start += got;
        if got == 0 || start >= total || count >= MAX_LS {
            break;
        }
    }

    // In-Place-Shellsort: Verzeichnisse zuerst, danach alphabetisch.
    let mut gap = count / 2;
    while gap > 0 {
        for i in gap..count {
            let mut j = i;
            while j >= gap {
                let a = &entries[j - gap];
                let b = &entries[j];
                let ord = (a.kind != VFS_KIND_DIR)
                    .cmp(&(b.kind != VFS_KIND_DIR))
                    .then_with(|| a.name_str().cmp(b.name_str()));
                if ord == core::cmp::Ordering::Greater {
                    entries.swap(j - gap, j);
                    j -= gap;
                } else {
                    break;
                }
            }
        }
        gap /= 2;
    }

    if count == 0 {
        let _ = writeln!(out, "(empty)");
    } else if long {
        for e in &entries[..count] {
            let tchar = if e.kind == VFS_KIND_DIR { 'd' } else { '-' };
            let rchar = if e.read_only != 0 { 'r' } else { 'w' };
            let mut sbuf = [0u8; 16];
            let ssz = fmt_bytes_short_buf(e.size, &mut sbuf);
            let suf = if e.kind == VFS_KIND_DIR { "/" } else { "" };
            if e.has_time != 0 {
                let _ = writeln!(
                    out,
                    "{}{} {:>7} {:04}-{:02}-{:02} {:02}:{:02} {}{}",
                    tchar,
                    rchar,
                    ssz,
                    e.year,
                    e.month,
                    e.day,
                    e.hour,
                    e.minute,
                    e.name_str(),
                    suf
                );
            } else {
                let _ = writeln!(
                    out,
                    "{}{} {:>7} ---- -- -- --:-- {}{}",
                    tchar,
                    rchar,
                    ssz,
                    e.name_str(),
                    suf
                );
            }
        }
    } else {
        let mut col = 0usize;
        for e in &entries[..count] {
            let name = e.name_str();
            let extra = usize::from(e.kind == VFS_KIND_DIR);
            if col > 0 && col + name.len() + extra + 2 > 100 {
                let _ = writeln!(out);
                col = 0;
            }
            if col > 0 {
                let _ = write!(out, "  ");
                col += 2;
            }
            let _ = write!(out, "{}", name);
            if extra != 0 {
                let _ = write!(out, "/");
            }
            col += name.len() + extra;
        }
        if col > 0 {
            let _ = writeln!(out);
        }
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

fn is_binary_preview(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(512)];
    if sample.contains(&0x00) {
        return true;
    }
    let ctrl = sample
        .iter()
        .filter(|&&b| b < 0x20 && b != b'\n' && b != b'\r' && b != b'\t')
        .count();
    !sample.is_empty() && ctrl * 8 > sample.len()
}

fn format_hex_dump(bytes: &[u8], out: &mut BufWriter<512>) {
    let show = bytes.len().min(256);
    for row in (0..show).step_by(16) {
        let chunk = &bytes[row..(row + 16).min(show)];
        let _ = write!(out, "  {:04X}:", row);
        for b in chunk {
            let _ = write!(out, " {:02X}", b);
        }
        for _ in chunk.len()..16 {
            let _ = write!(out, "   ");
        }
        let _ = write!(out, "  ");
        for &b in chunk {
            let ch = if matches!(b, 0x20..=0x7E) {
                b as char
            } else {
                '.'
            };
            let _ = write!(out, "{}", ch);
        }
        let _ = writeln!(out);
    }
}

/// Applet `4 = "cat"`: streamt Dateien in `4-KiB`-Chunks aus Ring 3 (`-n`, `--head N`, `--hex`).
#[no_mangle]
pub extern "C" fn applet_cat() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut hex_mode = false;
    let mut number_lines = false;
    let mut head_limit: Option<usize> = None;
    let mut path_arg = "";
    let mut it = args.args().split_whitespace();
    while let Some(tok) = it.next() {
        if tok == "--hex" {
            hex_mode = true;
        } else if tok == "-n" {
            number_lines = true;
        } else if tok == "--head" {
            if let Some(n_str) = it.next() {
                if let Ok(n) = n_str.parse::<usize>() {
                    head_limit = Some(n.max(1));
                }
            } else {
                head_limit = Some(256);
            }
        } else {
            path_arg = tok;
        }
    }

    let mut out = BufWriter::<512>::new();
    if path_arg.is_empty() {
        let _ = writeln!(out, "[FS] usage: cat <file> [-n] [--head N] [--hex]");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let meta = match vfs_stat(path_arg) {
        Ok(m) => m,
        Err(e) => {
            let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(e));
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    };
    if meta.kind == VFS_KIND_DIR {
        let _ = writeln!(out, "[FS] cat {}: is a directory", path_arg);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if hex_mode {
        let mut hbuf = [0u8; 512];
        let want = (meta.size as usize).min(512);
        let leases = [
            LeaseDesc {
                user_vaddr: path_arg.as_ptr() as u64,
                len: path_arg.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: hbuf.as_mut_ptr() as u64,
                len: want as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_READ_RANGE, &leases, [0; 4]);
        if rep.status == 0 && rep.words[0] == 0 {
            let got = (rep.words[1] as usize).min(want);
            let _ = write!(out, "[FS] HEX {} (", path_arg);
            fmt_bytes_short(meta.size, &mut out);
            let _ = writeln!(out, "):");
            format_hex_dump(&hbuf[..got], &mut out);
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(rep.words[0]));
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut chunk = [0u8; 2048];
    let mut offset = 0u64;
    let mut checked_bin = false;
    let mut line_no = 0usize;
    let mut at_line_start = true;
    while offset < meta.size {
        let to_read = (meta.size - offset).min(chunk.len() as u64) as usize;
        let leases = [
            LeaseDesc {
                user_vaddr: path_arg.as_ptr() as u64,
                len: path_arg.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: to_read as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_READ_RANGE, &leases, [offset, 0, 0, 0]);
        if rep.status < 0 || rep.words[0] != 0 {
            let _ = writeln!(out, "[FS] cat {}: {}", path_arg, fs_err_str(rep.words[0]));
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let got = (rep.words[1] as usize).min(to_read);
        if got == 0 {
            break;
        }
        if !checked_bin {
            checked_bin = true;
            if is_binary_preview(&chunk[..got]) {
                let _ = write!(out, "[FS] binary file {} (", path_arg);
                fmt_bytes_short(meta.size, &mut out);
                let _ = writeln!(
                    out,
                    ") - use 'cat --hex {}' or 'xxd {}'",
                    path_arg, path_arg
                );
                let _ = out.flush_stdout();
                sys_exit(0)
            }
        }
        offset += got as u64;
        for &b in &chunk[..got] {
            if b == b'\r' {
                continue;
            }
            if at_line_start {
                line_no += 1;
                if number_lines {
                    let _ = write!(out, "{:>4}: ", line_no);
                }
                at_line_start = false;
            }
            if b == b'\n' {
                let _ = writeln!(out);
                at_line_start = true;
                if let Some(lim) = head_limit {
                    if line_no >= lim {
                        let _ = writeln!(out, "... (stopped at {} lines)", line_no);
                        let _ = out.flush_stdout();
                        sys_exit(0)
                    }
                }
            } else {
                let ch = if b.is_ascii() { b as char } else { '?' };
                let _ = write!(out, "{}", ch);
            }
        }
    }
    if !at_line_start {
        let _ = writeln!(out);
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `5 = "stat"`: zeigt Typ, Größe und Attribute eines Pfads.
#[no_mangle]
pub extern "C" fn applet_stat() -> ! {
    let args = ExecArgsBuf::fetch();
    let path = args.args().trim();
    let mut out = BufWriter::<256>::new();
    if path.is_empty() {
        let _ = writeln!(out, "[FS] usage: stat <path>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    match vfs_stat(path) {
        Ok(e) => {
            let kind_s = if e.kind == VFS_KIND_DIR {
                "Directory"
            } else {
                "File"
            };
            let _ = writeln!(
                out,
                "[FS] {} kind={} size={}B ro={} hidden={}",
                path,
                kind_s,
                e.size,
                e.read_only != 0,
                e.hidden != 0
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        Err(fe) => {
            let _ = writeln!(out, "[FS] stat {}: {}", path, fs_err_str(fe));
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    }
}

/// Applet `6 = "df"`: zeigt alle Mounts inkl. Cluster- und Kapazitätsdaten.
#[no_mangle]
pub extern "C" fn applet_df() -> ! {
    let mut out = BufWriter::<512>::new();
    let mut raw = [0u8; 16 * VfsMountWire::SIZE];
    let lease = [LeaseDesc {
        user_vaddr: raw.as_mut_ptr() as u64,
        len: raw.len() as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_LIST_MOUNTS, &lease, [1, 0, 0, 0]);
    if rep.status < 0 {
        let _ = writeln!(out, "[FS] df failed (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let cnt = (rep.words[0] as usize).min(16);
    let _ = writeln!(
        out,
        "MOUNT        DEV      TYPE   MODE  CLUSTER     TOTAL      FREE LABEL"
    );
    for i in 0..cnt {
        if let Some(m) = VfsMountWire::from_bytes(&raw[i * VfsMountWire::SIZE..]) {
            let mut tot_b = [0u8; 16];
            let mut free_b = [0u8; 16];
            let tot_s = fmt_bytes_short_buf(
                m.total_clusters as u64 * m.cluster_size_bytes as u64,
                &mut tot_b,
            );
            let free_s = if m.free_clusters >= 0 {
                fmt_bytes_short_buf(
                    m.free_clusters as u64 * m.cluster_size_bytes as u64,
                    &mut free_b,
                )
            } else {
                "n/a"
            };
            let _ = writeln!(
                out,
                "{:<12} {:<8} {:<6} {:<5} {:>6}B {:>9} {:>9} {}",
                m.mountpoint_str(),
                m.device_str(),
                m.fs_kind_str(),
                if m.is_rw != 0 { "rw" } else { "ro" },
                m.cluster_size_bytes,
                tot_s,
                free_s,
                m.label_str()
            );
        }
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `7 = "mount"`: listet aktive Mounts oder mountet eine Partition via `CAP_VFS_ADMIN`.
#[no_mangle]
pub extern "C" fn applet_mount() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<512>::new();
    if rest.is_empty() {
        let mut raw = [0u8; 16 * VfsMountWire::SIZE];
        let lease = [LeaseDesc {
            user_vaddr: raw.as_mut_ptr() as u64,
            len: raw.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_VFS, OP_VFS_LIST_MOUNTS, &lease, [0; 4]);
        let cnt = if rep.status == 0 {
            (rep.words[0] as usize).min(16)
        } else {
            0
        };
        if cnt == 0 {
            let _ = writeln!(out, "[FS] no active mounts");
        } else {
            for i in 0..cnt {
                if let Some(m) = VfsMountWire::from_bytes(&raw[i * VfsMountWire::SIZE..]) {
                    let _ = writeln!(
                        out,
                        "{} -> {} ({}, '{}', {})",
                        m.mountpoint_str(),
                        m.device_str(),
                        m.fs_kind_str(),
                        m.label_str(),
                        if m.is_rw != 0 { "rw" } else { "ro" }
                    );
                }
            }
        }
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    let mut mode = 0u64;
    let mut dev = "";
    let mut mp = "";
    let mut pos_cnt = 0usize;
    for tok in rest.split_whitespace() {
        if tok == "--ro" {
            mode = 1;
        } else if tok == "--rw" {
            mode = 2;
        } else {
            if pos_cnt == 0 {
                dev = tok;
            } else if pos_cnt == 1 {
                mp = tok;
            }
            pos_cnt += 1;
        }
    }
    if pos_cnt != 2 {
        let _ = writeln!(out, "[FS] usage: mount [--ro|--rw] <part> <mountpoint>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut mraw = [0u8; VfsMountWire::SIZE];
    let leases = [
        LeaseDesc {
            user_vaddr: dev.as_ptr() as u64,
            len: dev.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: mp.as_ptr() as u64,
            len: mp.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: mraw.as_mut_ptr() as u64,
            len: mraw.len() as u32,
            flags: LEASE_WRITE,
        },
    ];
    let rep = sys_call_leases(CAP_VFS_ADMIN, OP_VFS_MOUNT, &leases, [mode, 0, 0, 0]);
    if rep.status < 0 {
        let _ = writeln!(out, "[FS] mount denied (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if rep.words[0] != 0 {
        let _ = writeln!(
            out,
            "[FS] mount {} -> {} failed: {}",
            dev,
            mp,
            fs_err_str(rep.words[0])
        );
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    if let Some(m) = VfsMountWire::from_bytes(&mraw) {
        let _ = writeln!(
            out,
            "[FS] mounted {} on {} ({}, '{}', {})",
            dev,
            mp,
            m.fs_kind_str(),
            m.label_str(),
            if m.is_rw != 0 { "rw" } else { "ro" }
        );
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `8 = "umount"`: hängt einen Mountpunkt über `CAP_VFS_ADMIN` aus.
#[no_mangle]
pub extern "C" fn applet_umount() -> ! {
    let args = ExecArgsBuf::fetch();
    let mp = args.args().trim();
    let mut out = BufWriter::<256>::new();
    if mp.is_empty() {
        let _ = writeln!(out, "[FS] usage: umount <mountpoint>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let lease = [LeaseDesc {
        user_vaddr: mp.as_ptr() as u64,
        len: mp.len() as u32,
        flags: LEASE_READ,
    }];
    let rep = sys_call_leases(CAP_VFS_ADMIN, OP_VFS_UMOUNT, &lease, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(out, "[FS] unmounted {}", mp);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] umount {}: {}", mp, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}

/// Applets `9/10 = "cp"/"mv"`: kopiert oder verschiebt Dateien unter `WriteProtectPolicy`.
#[no_mangle]
pub extern "C" fn applet_cp_mv() -> ! {
    let args = ExecArgsBuf::fetch();
    let verb = args.verb();
    let is_move = verb == "mv";
    let mut out = BufWriter::<256>::new();
    let mut it = args.args().split_whitespace();
    let (Some(src), Some(dst)) = (it.next(), it.next()) else {
        let _ = writeln!(out, "[FS] usage: {} <src> <dst>", verb);
        let _ = out.flush_stdout();
        sys_exit(1)
    };
    let leases = [
        LeaseDesc {
            user_vaddr: src.as_ptr() as u64,
            len: src.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: dst.as_ptr() as u64,
            len: dst.len() as u32,
            flags: LEASE_READ,
        },
    ];
    let rep = sys_call_leases(
        CAP_VFS,
        OP_VFS_COPY_MOVE,
        &leases,
        [u64::from(is_move), 0, 0, 0],
    );
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(
            out,
            "[FS] {} ok: {} -> {} ({} B)",
            verb, src, dst, rep.words[1]
        );
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(
        out,
        "[FS] {} {} -> {}: {}",
        verb,
        src,
        dst,
        fs_err_str(rep.words[0])
    );
    let _ = out.flush_stdout();
    sys_exit(1)
}

fn single_path_rw_op(op: u16, verb: &str, usage: &str) -> ! {
    let args = ExecArgsBuf::fetch();
    let path = args.args().trim();
    let mut out = BufWriter::<256>::new();
    if path.is_empty() {
        let _ = writeln!(out, "[FS] usage: {}", usage);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let lease = [LeaseDesc {
        user_vaddr: path.as_ptr() as u64,
        len: path.len() as u32,
        flags: LEASE_READ,
    }];
    let rep = sys_call_leases(CAP_VFS, op, &lease, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(out, "[FS] {} ok: {}", verb, path);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] {} {}: {}", verb, path, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}

#[no_mangle]
pub extern "C" fn applet_mkdir() -> ! {
    single_path_rw_op(OP_VFS_MKDIR, "mkdir", "mkdir <dir>")
}

#[no_mangle]
pub extern "C" fn applet_rm() -> ! {
    single_path_rw_op(OP_VFS_RM, "rm", "rm <file>")
}

#[no_mangle]
pub extern "C" fn applet_rmdir() -> ! {
    single_path_rw_op(OP_VFS_RMDIR, "rmdir", "rmdir <dir>")
}

#[no_mangle]
pub extern "C" fn applet_touch() -> ! {
    let args = ExecArgsBuf::fetch();
    let path = args.args().trim();
    let mut out = BufWriter::<256>::new();
    if path.is_empty() {
        let _ = writeln!(out, "[FS] usage: touch <file>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let empty: [u8; 0] = [];
    let leases = [
        LeaseDesc {
            user_vaddr: path.as_ptr() as u64,
            len: path.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: empty.as_ptr() as u64,
            len: 0,
            flags: LEASE_READ,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_WRITE_FILE, &leases, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(out, "[FS] touch ok: {}", path);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] touch {}: {}", path, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}

#[no_mangle]
pub extern "C" fn applet_write() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<256>::new();
    let Some((path_tok, content)) = rest.split_once(char::is_whitespace) else {
        let _ = writeln!(out, "[FS] usage: write <file> <text...>");
        let _ = out.flush_stdout();
        sys_exit(1)
    };
    let clean = content.trim_start();
    let mut payload = [0u8; 512];
    let n = clean.len().min(511);
    payload[..n].copy_from_slice(&clean.as_bytes()[..n]);
    payload[n] = b'\n';
    let plen = n + 1;
    let leases = [
        LeaseDesc {
            user_vaddr: path_tok.as_ptr() as u64,
            len: path_tok.len() as u32,
            flags: LEASE_READ,
        },
        LeaseDesc {
            user_vaddr: payload.as_ptr() as u64,
            len: plen as u32,
            flags: LEASE_READ,
        },
    ];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_WRITE_FILE, &leases, [0; 4]);
    if rep.status == 0 && rep.words[0] == 0 {
        let _ = writeln!(out, "[FS] wrote {} bytes to {}", plen, path_tok);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[FS] write {}: {}", path_tok, fs_err_str(rep.words[0]));
    let _ = out.flush_stdout();
    sys_exit(1)
}
