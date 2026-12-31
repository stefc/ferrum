//! Applet `mv`: verschiebt Dateien (`-f`, `-v`, Zielverzeichnis, Multi-Quellen) unter `WriteProtectPolicy`.

use core::fmt::Write;

use ferrum_fsutils::{basename, join_path_buf, parse_mut_op_args, MAX_CLI_PATHS};
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi_wire::VFS_KIND_DIR;

use crate::common::{fs_err_str, vfs_copy_move, vfs_stat};

/// Applet `10 = "mv"`: verschiebt eine oder mehrere Dateien unter `WriteProtectPolicy`.
#[no_mangle]
pub extern "C" fn applet_mv() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut paths = [""; MAX_CLI_PATHS];
    let (opts, count) = parse_mut_op_args(args.args(), &mut paths);
    let mut out = BufWriter::<256>::new();
    if count < 2 {
        let _ = writeln!(out, "[FS] usage: mv [-f] [-v] <src>... <dst>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let dst_arg = paths[count - 1];
    let srcs = &paths[..count - 1];
    let dst_is_dir = vfs_stat(dst_arg)
        .map(|m| m.kind == VFS_KIND_DIR)
        .unwrap_or(false);
    if srcs.len() > 1 && !dst_is_dir {
        let _ = writeln!(out, "[FS] mv: target '{}' is not a directory", dst_arg);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut ok = true;
    let mut target_buf = [0u8; 256];
    for &src in srcs {
        let target: &str = if dst_is_dir {
            match join_path_buf(dst_arg, basename(src), &mut target_buf) {
                Some(t) => t,
                None => {
                    let _ = writeln!(out, "[FS] mv {}: target path too long", src);
                    ok = false;
                    continue;
                }
            }
        } else {
            dst_arg
        };
        match vfs_copy_move(src, target, true) {
            Ok(bytes) => {
                if opts.verbose || srcs.len() == 1 {
                    let _ = writeln!(out, "[FS] mv ok: {} -> {} ({} B)", src, target, bytes);
                }
            }
            Err(code) => {
                if !opts.force || code != 1 {
                    let _ = writeln!(out, "[FS] mv {} -> {}: {}", src, target, fs_err_str(code));
                    ok = false;
                }
            }
        }
    }
    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
