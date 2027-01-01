//! Gemeinsame Gateway-Stream-Helfer für `procutils`.

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, LeaseDesc, LEASE_WRITE};

/// Streamt Text aus einem Ring-0-Gateway-Lease (`args` füllt alle Slots außer `off_slot`).
pub fn stream_gateway_text(handle: u32, op: u16, args: [u64; 2], off_slot: usize) -> i64 {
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
        for (i, &w) in args.iter().enumerate() {
            if i != off_slot {
                words[i] = w;
            }
        }
        if off_slot < words.len() {
            words[off_slot] = off;
        }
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
