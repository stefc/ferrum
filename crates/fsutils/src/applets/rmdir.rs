//! Applet `rmdir`: löscht leere Verzeichnisse (`-p` leere Eltern mitlöschen, `-v`, Multi-Pfad).

use core::fmt::Write;

use ferrum_fsutils::{parent_path, parse_dir_op_args, MAX_CLI_PATHS};
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;

use crate::common::{fs_err_str, vfs_rmdir};

/// Applet `15 = "rmdir"`: löscht ein oder mehrere leere Verzeichnisse (`-p`, `-v`).
#[no_mangle]
pub extern "C" fn applet_rmdir() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut paths = [""; MAX_CLI_PATHS];
    let (opts, count) = parse_dir_op_args(args.args(), &mut paths);
    let mut out = BufWriter::<256>::new();
    if count == 0 {
        let _ = writeln!(out, "[FS] usage: rmdir [-p] [-v] <dir>...");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut ok = true;
    for &path in &paths[..count] {
        let mut cur = path;
        let mut first = true;
        loop {
            match vfs_rmdir(cur) {
                Ok(()) => {
                    if first || opts.verbose {
                        let _ = writeln!(out, "[FS] rmdir ok: {}", cur);
                    }
                }
                Err(code) => {
                    if first {
                        let _ = writeln!(out, "[FS] rmdir {}: {}", cur, fs_err_str(code));
                        ok = false;
                    }
                    break;
                }
            }
            first = false;
            if !opts.parents {
                break;
            }
            match parent_path(cur) {
                Some(p) => cur = p,
                None => break,
            }
        }
    }
    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
