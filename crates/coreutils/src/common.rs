//! Gemeinsame RPC- und Formatier-Helfer für `coreutils`.

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, LeaseDesc, CAP_SYSINFO, LEASE_WRITE};

pub fn call_read_struct(handle: u32, op: u16, buf: &mut [u8], words: [u64; 4]) -> i64 {
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len() as u32,
        flags: LEASE_WRITE,
    }];
    sys_call_leases(handle, op, &lease, words).status
}

pub fn fmt_commas(mut v: u64, buf: &mut [u8; 32]) -> &str {
    if v == 0 {
        buf[31] = b'0';
        return core::str::from_utf8(&buf[31..]).unwrap_or("0");
    }
    let mut idx = 32usize;
    let mut digits = 0usize;
    while v > 0 && idx > 0 {
        if digits > 0 && digits % 3 == 0 {
            idx -= 1;
            buf[idx] = b',';
        }
        idx -= 1;
        buf[idx] = b'0' + (v % 10) as u8;
        v /= 10;
        digits += 1;
    }
    core::str::from_utf8(&buf[idx..]).unwrap_or("0")
}

pub fn weekday_short_from_unix(unix_secs: i64) -> &'static str {
    // 1970-01-01 war Donnerstag (index 4 bei Sun=0)
    let days = unix_secs.div_euclid(86_400);
    match (days + 4).rem_euclid(7) {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    }
}

pub fn fmt_hm_local(utc_min: u16, off_min: i16) -> (u16, u16) {
    let m = (utc_min as i32 + off_min as i32).rem_euclid(1440) as u16;
    (m / 60, m % 60)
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
