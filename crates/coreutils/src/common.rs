//! Gemeinsame RPC- und Formatier-Helfer für `coreutils`.

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, LeaseDesc, CAP_SYSINFO, LEASE_WRITE};

pub use ferrum_coreutils::{fmt_commas, fmt_hm_local, weekday_short_from_unix};

pub fn call_read_struct(handle: u32, op: u16, buf: &mut [u8], words: [u64; 4]) -> i64 {
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len() as u32,
        flags: LEASE_WRITE,
    }];
    sys_call_leases(handle, op, &lease, words).status
}

pub fn stream_sysinfo_text(op: u16, extra_word: u64) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let lease = [LeaseDesc {
            user_vaddr: chunk.as_mut_ptr() as u64,
            len: chunk.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_SYSINFO, op, &lease, [off, extra_word, 0, 0]);
        if rep.status < 0 {
            let _ = out.flush_stdout();
            return 1;
        }
        let written = (rep.words[0] as usize).min(chunk.len());
        let total = rep.words[1];
        if written > 0 {
            out.write_all_bytes(&chunk[..written]);
            off = off.saturating_add(written as u64);
        }
        if written == 0 || off >= total {
            break;
        }
    }
    let _ = out.flush_stdout();
    0
}
