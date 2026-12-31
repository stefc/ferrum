//! Applet `ls`: listet Verzeichnisse (`-l`, `-a`, `-h`, `-1`, `-r`, `-S`, Multi-Pfad,
//! Streaming über `MAX_LS` hinaus) inkl. In-Place-Shellsort in Ring 3.

use core::fmt::Write;

use ferrum_fsutils::{compare_ls_entries, parse_ls_args, LsOpts, MAX_CLI_PATHS};
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi_wire::{VfsEntryWire, VFS_KIND_DIR};

use crate::common::{
    fmt_bytes_short, fmt_bytes_short_buf, fs_err_str, vfs_readdir_batch, vfs_stat,
};

fn print_entry_long(e: &VfsEntryWire, human: bool, out: &mut BufWriter<512>) {
    let tchar = if e.kind == VFS_KIND_DIR { 'd' } else { '-' };
    let rchar = if e.read_only != 0 { 'r' } else { 'w' };
    let suf = if e.kind == VFS_KIND_DIR { "/" } else { "" };
    if human {
        let mut sbuf = [0u8; 16];
        let ssz = fmt_bytes_short_buf(e.size, &mut sbuf);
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
    } else if e.has_time != 0 {
        let _ = writeln!(
            out,
            "{}{} {:>9} {:04}-{:02}-{:02} {:02}:{:02} {}{}",
            tchar,
            rchar,
            e.size,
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
            "{}{} {:>9} ---- -- -- --:-- {}{}",
            tchar,
            rchar,
            e.size,
            e.name_str(),
            suf
        );
    }
}

fn list_single_path(
    path_arg: &str,
    opts: LsOpts,
    show_header: bool,
    out: &mut BufWriter<512>,
) -> bool {
    const MAX_LS: usize = 256;
    let mut entries = [VfsEntryWire::default(); MAX_LS];
    let mut count = 0usize;
    let mut raw = [0u8; 32 * VfsEntryWire::SIZE];
    let mut start = 0usize;
    let mut overflow_start: Option<usize> = None;

    loop {
        match vfs_readdir_batch(path_arg, start, &mut raw) {
            Ok((got, total)) => {
                for i in 0..got {
                    if let Some(e) = VfsEntryWire::from_bytes(&raw[i * VfsEntryWire::SIZE..]) {
                        if !opts.show_all && e.name_str().starts_with('.') {
                            continue;
                        }
                        if count < MAX_LS {
                            entries[count] = e;
                            count += 1;
                        } else if overflow_start.is_none() {
                            overflow_start = Some(start + i);
                        }
                    }
                }
                start += got;
                if got == 0 || start >= total || overflow_start.is_some() {
                    break;
                }
            }
            Err(2) => {
                // NotADirectory -> Einzeldatei via stat anzeigen.
                if let Ok(e) = vfs_stat(path_arg) {
                    if opts.long {
                        print_entry_long(&e, opts.human, out);
                    } else if opts.one_per_line {
                        let _ = writeln!(out, "{}", e.name_str());
                    } else {
                        let _ = write!(out, "{} (", e.name_str());
                        fmt_bytes_short(e.size, out);
                        let _ = writeln!(out, ")");
                    }
                    return true;
                }
                let _ = writeln!(out, "[FS] ls {}: {}", path_arg, fs_err_str(2));
                return false;
            }
            Err(code) => {
                let _ = writeln!(out, "[FS] ls {}: {}", path_arg, fs_err_str(code));
                return false;
            }
        }
    }

    if show_header {
        let _ = writeln!(out, "{}:", path_arg);
    }

    // In-Place-Shellsort über die ersten `count <= MAX_LS` Einträge.
    let mut gap = count / 2;
    while gap > 0 {
        for i in gap..count {
            let mut j = i;
            while j >= gap {
                let a = &entries[j - gap];
                let b = &entries[j];
                let ord = compare_ls_entries(
                    a.kind == VFS_KIND_DIR,
                    a.name_str(),
                    a.size,
                    b.kind == VFS_KIND_DIR,
                    b.name_str(),
                    b.size,
                    opts,
                );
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

    if count == 0 && overflow_start.is_none() {
        let _ = writeln!(out, "(empty)");
        return true;
    }

    let mut col = 0usize;
    let emit_entry = |e: &VfsEntryWire, col: &mut usize, out: &mut BufWriter<512>| {
        if opts.long {
            print_entry_long(e, opts.human, out);
        } else if opts.one_per_line {
            let suf = if e.kind == VFS_KIND_DIR { "/" } else { "" };
            let _ = writeln!(out, "{}{}", e.name_str(), suf);
        } else {
            let name = e.name_str();
            let extra = usize::from(e.kind == VFS_KIND_DIR);
            if *col > 0 && *col + name.len() + extra + 2 > 100 {
                let _ = writeln!(out);
                *col = 0;
            }
            if *col > 0 {
                let _ = write!(out, "  ");
                *col += 2;
            }
            let _ = write!(out, "{}", name);
            if extra != 0 {
                let _ = write!(out, "/");
            }
            *col += name.len() + extra;
        }
    };

    for e in &entries[..count] {
        emit_entry(e, &mut col, out);
    }

    // Streaming-Fallback für Verzeichnisse mit > MAX_LS Einträgen.
    if let Some(mut stream_off) = overflow_start {
        loop {
            match vfs_readdir_batch(path_arg, stream_off, &mut raw) {
                Ok((got, total)) => {
                    for i in 0..got {
                        if let Some(e) = VfsEntryWire::from_bytes(&raw[i * VfsEntryWire::SIZE..]) {
                            if opts.show_all || !e.name_str().starts_with('.') {
                                emit_entry(&e, &mut col, out);
                            }
                        }
                    }
                    stream_off += got;
                    if got == 0 || stream_off >= total {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }

    if !opts.long && !opts.one_per_line && col > 0 {
        let _ = writeln!(out);
    }
    true
}

/// Applet `3 = "ls"`: listet Verzeichnisse (`-l`, `-a`, `-h`, `-1`, `-r`, `-S`, Multi-Pfad).
#[no_mangle]
pub extern "C" fn applet_ls() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut paths = [""; MAX_CLI_PATHS];
    let (opts, count) = parse_ls_args(args.args(), &mut paths);
    let mut out = BufWriter::<512>::new();
    let mut ok = true;

    if count == 0 {
        ok = list_single_path("", opts, false, &mut out);
    } else {
        for (idx, &p) in paths[..count].iter().enumerate() {
            if idx > 0 {
                let _ = writeln!(out);
            }
            if !list_single_path(p, opts, count > 1, &mut out) {
                ok = false;
            }
        }
    }

    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
