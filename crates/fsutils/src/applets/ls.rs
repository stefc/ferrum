//! Applet `ls`: listet Verzeichnisse (`-l`, `-a`, `-la`) inkl. In-Place-Shellsort in Ring 3.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::OP_VFS_READDIR;
use ferrum_user_rt::uabi_wire::{VfsEntryWire, VFS_KIND_DIR};

use crate::common::{fmt_bytes_short, fmt_bytes_short_buf, fs_err_str, vfs_stat};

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
