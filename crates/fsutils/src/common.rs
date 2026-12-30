//! Gemeinsame VFS-RPC- und Formatier-Helfer für `fsutils`.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{OP_VFS_COPY_MOVE, OP_VFS_STAT};
use ferrum_user_rt::uabi_wire::VfsEntryWire;

pub fn fs_err_str(code: u64) -> &'static str {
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

pub fn fmt_bytes_short(bytes: u64, out: &mut BufWriter<512>) {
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

pub fn fmt_bytes_short_buf(bytes: u64, buf: &mut [u8; 16]) -> &str {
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

pub fn vfs_stat(path: &str) -> Result<VfsEntryWire, u64> {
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

pub fn run_copy_move(verb: &str, is_move: bool) -> ! {
    let args = ExecArgsBuf::fetch();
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

pub fn single_path_rw_op(op: u16, verb: &str, usage: &str) -> ! {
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
