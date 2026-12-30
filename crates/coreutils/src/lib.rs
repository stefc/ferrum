//! Host-testbare reine Formatier- und Zeit-Helfer für `coreutils.elf`.

#![cfg_attr(not(test), no_std)]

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_commas_formats_zero_and_thousands() {
        let mut buf = [0u8; 32];
        assert_eq!(fmt_commas(0, &mut buf), "0");
        assert_eq!(fmt_commas(999, &mut buf), "999");
        assert_eq!(fmt_commas(1_000, &mut buf), "1,000");
        assert_eq!(fmt_commas(16_777_216, &mut buf), "16,777,216");
    }

    #[test]
    fn weekday_and_local_hm_handle_wraparound() {
        assert_eq!(weekday_short_from_unix(0), "Thu");
        assert_eq!(weekday_short_from_unix(86_400), "Fri");
        assert_eq!(fmt_hm_local(23 * 60 + 30, 60), (0, 30));
        assert_eq!(fmt_hm_local(15, -60), (23, 15));
    }
}
