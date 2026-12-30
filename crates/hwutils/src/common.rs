//! Gemeinsame Hardware-Gateway-Helfer für `hwutils`.

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, LeaseDesc, CAP_HW, LEASE_READ, LEASE_WRITE};

pub fn stream_hw_text(op: u16, prefix: [u64; 3], off_slot: usize) -> i64 {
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
        for (i, &w) in prefix.iter().enumerate() {
            if i < off_slot {
                words[i] = w;
            }
        }
        words[off_slot] = off;
        let rep = sys_call_leases(CAP_HW, op, &lease, words);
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

pub fn stream_hw_text_with_spec(op: u16, spec: &str, prefix: [u64; 2], off_slot: usize) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let leases = [
            LeaseDesc {
                user_vaddr: spec.as_ptr() as u64,
                len: spec.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: chunk.len() as u32,
                flags: LEASE_WRITE,
            },
        ];
        let mut words = [0u64; 4];
        for (i, &w) in prefix.iter().enumerate() {
            if i < off_slot {
                words[i] = w;
            }
        }
        words[off_slot] = off;
        let rep = sys_call_leases(CAP_HW, op, &leases, words);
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
