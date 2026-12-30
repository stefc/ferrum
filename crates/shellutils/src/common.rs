//! Gemeinsame RPC- und Argument-Helfer für `shellutils`.

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, LeaseDesc, LEASE_WRITE};

pub fn call_read_struct(handle: u32, op: u16, buf: &mut [u8], words: [u64; 4]) -> i64 {
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len() as u32,
        flags: LEASE_WRITE,
    }];
    sys_call_leases(handle, op, &lease, words).status
}

pub fn stream_text_gateway(handle: u32, op: u16, words_prefix: [u64; 3], off_slot: usize) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let lease = [LeaseDesc {
            user_vaddr: chunk.as_mut_ptr() as u64,
            len: chunk.len() as u32,
            flags: LEASE_WRITE,
        }];
        let mut words = [0u64; 4];
        for (i, &w) in words_prefix.iter().enumerate() {
            if i < off_slot {
                words[i] = w;
            }
        }
        words[off_slot] = off;
        let rep = sys_call_leases(handle, op, &lease, words);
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

pub fn parse_line_count_arg(arg_str: &str, default_n: usize) -> usize {
    for tok in arg_str.split_whitespace() {
        if tok == "-n" {
            continue;
        }
        if let Ok(v) = tok.trim_start_matches('-').parse::<usize>() {
            return v;
        }
    }
    default_n
}
