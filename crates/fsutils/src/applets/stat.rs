//! Applet `stat`: zeigt Typ, Größe und Attribute eines Pfads.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi_wire::VFS_KIND_DIR;

use crate::common::{fs_err_str, vfs_stat};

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
