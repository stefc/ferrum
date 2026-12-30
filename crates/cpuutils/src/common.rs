//! Gemeinsame Gateway-Stream- und Parser-Helfer für `cpuutils`.

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, LeaseDesc, CAP_CPU_INSPECT, LEASE_READ, LEASE_WRITE,
};

pub fn parse_hex_or_dec_u64(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        let mut acc = 0u64;
        let mut any = false;
        for b in hex.bytes() {
            if b == b'_' {
                continue;
            }
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u64,
                b'a'..=b'f' => (b - b'a' + 10) as u64,
                b'A'..=b'F' => (b - b'A' + 10) as u64,
                _ => return None,
            };
            acc = acc.checked_mul(16)?.checked_add(d)?;
            any = true;
        }
        any.then_some(acc)
    } else {
        t.parse::<u64>().ok()
    }
}

pub fn stream_cpu_arg_text(op: u16, arg: &str) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let leases = [
            LeaseDesc {
                user_vaddr: arg.as_ptr() as u64,
                len: arg.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: chunk.len() as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_CPU_INSPECT, op, &leases, [off, 0, 0, 0]);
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
