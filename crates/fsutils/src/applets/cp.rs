//! Applet `cp`: kopiert Dateien und Verzeichnisbäume (`-r`/`-R`, `-f`, `-v`, Zielverzeichnis).

use core::fmt::Write;

use ferrum_fsutils::{
    basename, join_path_buf, parse_mut_op_args, MutOpOpts, MAX_CLI_PATHS, MAX_RECURSION_DEPTH,
};
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi_wire::{VfsEntryWire, VFS_KIND_DIR};

use crate::common::{fs_err_str, vfs_copy_move, vfs_mkdir, vfs_readdir_batch, vfs_stat};

fn cp_recursive(
    src: &str,
    dst: &str,
    opts: MutOpOpts,
    depth: usize,
    out: &mut BufWriter<256>,
) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        let _ = writeln!(out, "[FS] cp {}: max recursion depth exceeded", src);
        return false;
    }
    let meta = match vfs_stat(src) {
        Ok(m) => m,
        Err(code) => {
            let _ = writeln!(out, "[FS] cp {}: {}", src, fs_err_str(code));
            return false;
        }
    };

    if meta.kind != VFS_KIND_DIR {
        return match vfs_copy_move(src, dst, false) {
            Ok(bytes) => {
                if opts.verbose || depth == 0 {
                    let _ = writeln!(out, "[FS] cp ok: {} -> {} ({} B)", src, dst, bytes);
                }
                true
            }
            Err(code) => {
                let _ = writeln!(out, "[FS] cp {} -> {}: {}", src, dst, fs_err_str(code));
                false
            }
        };
    }

    if !opts.recursive {
        let _ = writeln!(out, "[FS] cp {}: is a directory (use -r)", src);
        return false;
    }

    if let Err(code) = vfs_mkdir(dst) {
        if code != 5 {
            let _ = writeln!(out, "[FS] cp mkdir {}: {}", dst, fs_err_str(code));
            return false;
        }
    }

    let mut raw = [0u8; 8 * VfsEntryWire::SIZE];
    let mut src_buf = [0u8; 256];
    let mut dst_buf = [0u8; 256];
    let mut start = 0usize;
    let mut ok = true;
    loop {
        let (got, total) = match vfs_readdir_batch(src, start, &mut raw) {
            Ok(v) => v,
            Err(code) => {
                let _ = writeln!(out, "[FS] cp {}: {}", src, fs_err_str(code));
                return false;
            }
        };
        for i in 0..got {
            let Some(e) = VfsEntryWire::from_bytes(&raw[i * VfsEntryWire::SIZE..]) else {
                continue;
            };
            let name = e.name_str();
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }
            let Some(c_src) = join_path_buf(src, name, &mut src_buf) else {
                ok = false;
                continue;
            };
            let Some(c_dst) = join_path_buf(dst, name, &mut dst_buf) else {
                ok = false;
                continue;
            };
            if !cp_recursive(c_src, c_dst, opts, depth + 1, out) {
                ok = false;
            }
        }
        start += got;
        if got == 0 || start >= total {
            break;
        }
    }
    ok
}

/// Applet `9 = "cp"`: kopiert Dateien oder Verzeichnisse unter `WriteProtectPolicy`.
#[no_mangle]
pub extern "C" fn applet_cp() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut paths = [""; MAX_CLI_PATHS];
    let (opts, count) = parse_mut_op_args(args.args(), &mut paths);
    let mut out = BufWriter::<256>::new();
    if count < 2 {
        let _ = writeln!(out, "[FS] usage: cp [-r|-R] [-f] [-v] <src>... <dst>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let dst_arg = paths[count - 1];
    let srcs = &paths[..count - 1];
    let dst_is_dir = vfs_stat(dst_arg)
        .map(|m| m.kind == VFS_KIND_DIR)
        .unwrap_or(false);
    if srcs.len() > 1 && !dst_is_dir {
        let _ = writeln!(out, "[FS] cp: target '{}' is not a directory", dst_arg);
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
                    let _ = writeln!(out, "[FS] cp {}: target path too long", src);
                    ok = false;
                    continue;
                }
            }
        } else {
            dst_arg
        };
        if !cp_recursive(src, target, opts, 0, &mut out) {
            ok = false;
        }
    }
    let _ = out.flush_stdout();
    sys_exit(if ok { 0 } else { 1 })
}
