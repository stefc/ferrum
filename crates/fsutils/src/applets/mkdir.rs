//! Applet `mkdir`: legt Verzeichnisse an (`-p` rekursive Elternanlage, `-v`, Multi-Pfad).

use core::fmt::Write;

use ferrum_fsutils::{for_each_mkdir_prefix, parse_dir_op_args, MAX_CLI_PATHS};
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi_wire::VFS_KIND_DIR;

use crate::common::{fs_err_str, vfs_mkdir, vfs_stat};

/// Applet `11 = "mkdir"`: legt ein oder mehrere Verzeichnisse an (`-p`, `-v`).
#[no_mangle]
pub extern "C" fn applet_mkdir() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut paths = [""; MAX_CLI_PATHS];
    let (opts, count) = parse_dir_op_args(args.args(), &mut paths);
    let mut out = BufWriter::<256>::new();
    if count == 0 {
        let _ = writeln!(out, "[FS] usage: mkdir [-p] [-v] <dir>...");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut ok = true;
    for &path in &paths[..count] {
        if opts.parents {
            let mut failed = false;
            for_each_mkdir_prefix(path, |prefix| {
                match vfs_mkdir(prefix) {
                    Ok(()) => {
                        if opts.verbose {
                            let _ = writeln!(out, "[FS] mkdir ok: {}", prefix);
                        }
                        true
                    }
                    Err(5) => {
                        // AlreadyExists: unter `-p` nur dann OK, wenn es ein Verzeichnis ist.
                        if vfs_stat(prefix)
                            .map(|m| m.kind == VFS_KIND_DIR)
                            .unwrap_or(false)
                        {
                            true
                        } else {
                            let _ = writeln!(out, "[FS] mkdir {}: not a directory", prefix);
                            failed = true;
                            false
                        }
                    }
                    Err(code) => {
                        let _ = writeln!(out, "[FS] mkdir {}: {}", prefix, fs_err_str(code));
                        failed = true;
                        false
                    }
                }
            });
            if failed {
                ok = false;
            }
        } else {
            match vfs_mkdir(path) {
                Ok(()) => {
                    let _ = writeln!(out, "[FS] mkdir ok: {}", path);
                }
                Err(code) => {
                    let _ = writeln!(out, "[FS] mkdir {}: {}", path, fs_err_str(code));
                    ok = false;
                }
            }
        }
    }
    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
