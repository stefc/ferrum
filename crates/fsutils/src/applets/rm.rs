//! Applet `rm`: löscht Dateien und Verzeichnisse (`-r`/`-R`, `-f`, `-v`, Multi-Pfad).

use core::fmt::Write;

use ferrum_fsutils::{
    join_path_buf, parse_mut_op_args, MutOpOpts, MAX_CLI_PATHS, MAX_RECURSION_DEPTH,
};
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi_wire::{VfsEntryWire, VFS_KIND_DIR};

use crate::common::{fs_err_str, vfs_readdir_batch, vfs_rm, vfs_rmdir, vfs_stat};

fn rm_recursive(path: &str, opts: MutOpOpts, depth: usize, out: &mut BufWriter<256>) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        let _ = writeln!(out, "[FS] rm {}: max recursion depth exceeded", path);
        return false;
    }
    let meta = match vfs_stat(path) {
        Ok(m) => m,
        Err(1) if opts.force => return true,
        Err(code) => {
            let _ = writeln!(out, "[FS] rm {}: {}", path, fs_err_str(code));
            return false;
        }
    };

    if meta.kind != VFS_KIND_DIR {
        return match vfs_rm(path) {
            Ok(()) => {
                if opts.verbose {
                    let _ = writeln!(out, "[FS] rm ok: {}", path);
                }
                true
            }
            Err(1) if opts.force => true,
            Err(code) => {
                let _ = writeln!(out, "[FS] rm {}: {}", path, fs_err_str(code));
                false
            }
        };
    }

    if !opts.recursive {
        let _ = writeln!(out, "[FS] rm {}: is a directory (use -r)", path);
        return false;
    }

    // Immer ab Offset 0 lesen, da wir gelöschte Einträge entfernen (bei Fehler vorrücken).
    let mut raw = [0u8; 8 * VfsEntryWire::SIZE];
    let mut child_buf = [0u8; 256];
    let mut ok = true;
    let mut start = 0usize;
    loop {
        let (got, total) = match vfs_readdir_batch(path, start, &mut raw) {
            Ok(v) => v,
            Err(code) => {
                let _ = writeln!(out, "[FS] rm {}: {}", path, fs_err_str(code));
                return false;
            }
        };
        if got == 0 {
            break;
        }
        let mut deleted_any = false;
        for i in 0..got {
            let Some(e) = VfsEntryWire::from_bytes(&raw[i * VfsEntryWire::SIZE..]) else {
                continue;
            };
            let name = e.name_str();
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }
            let Some(child_path) = join_path_buf(path, name, &mut child_buf) else {
                let _ = writeln!(out, "[FS] rm {}/{}: path too long", path, name);
                ok = false;
                continue;
            };
            if rm_recursive(child_path, opts, depth + 1, out) {
                deleted_any = true;
            } else {
                ok = false;
            }
        }
        if !deleted_any {
            start += got;
            if start >= total {
                break;
            }
        }
    }

    match vfs_rmdir(path) {
        Ok(()) => {
            if opts.verbose {
                let _ = writeln!(out, "[FS] rm ok: {}/", path);
            }
            ok
        }
        Err(code) => {
            let _ = writeln!(out, "[FS] rm {}: {}", path, fs_err_str(code));
            false
        }
    }
}

/// Applet `14 = "rm"`: löscht Dateien und Verzeichnisse (`-r`/`-R`, `-f`, `-v`, Multi-Pfad).
#[no_mangle]
pub extern "C" fn applet_rm() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut paths = [""; MAX_CLI_PATHS];
    let (opts, count) = parse_mut_op_args(args.args(), &mut paths);
    let mut out = BufWriter::<256>::new();
    if count == 0 {
        if opts.force {
            sys_exit(0)
        }
        let _ = writeln!(out, "[FS] usage: rm [-r|-R] [-f] [-v] <path>...");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut ok = true;
    for &p in &paths[..count] {
        if !rm_recursive(p, opts, 0, &mut out) {
            ok = false;
        } else if !opts.verbose && count == 1 && !opts.recursive {
            let _ = writeln!(out, "[FS] rm ok: {}", p);
        }
    }
    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
