//! Host-testbare reine Parser- und Filter-Helfer für `shellutils.elf`.

#![cfg_attr(not(test), no_std)]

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

pub fn strip_ansi_into(src: &[u8], dst: &mut [u8]) -> usize {
    let mut out_len = 0usize;
    // 0 = Normal, 1 = nach ESC (0x1B), 2 = in CSI (ESC '[')
    let mut state = 0u8;
    for &b in src {
        match state {
            1 => {
                if b == b'[' {
                    state = 2;
                } else if (b'@'..=b'~').contains(&b) {
                    state = 0;
                }
            }
            2 => {
                if (b'@'..=b'~').contains(&b) {
                    state = 0;
                }
            }
            _ => {
                if b == 0x1B {
                    state = 1;
                } else if out_len < dst.len() {
                    dst[out_len] = b;
                    out_len += 1;
                }
            }
        }
    }
    out_len
}

pub fn contains_bytes(haystack: &[u8], needle: &[u8], case_insensitive: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let max_start = haystack.len() - needle.len();
    for start in 0..=max_start {
        let mut ok = true;
        for j in 0..needle.len() {
            let a = haystack[start + j];
            let b = needle[j];
            let eq = if case_insensitive {
                a.eq_ignore_ascii_case(&b)
            } else {
                a == b
            };
            if !eq {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_line_count_supports_short_and_long_forms() {
        assert_eq!(parse_line_count_arg("", 10), 10);
        assert_eq!(parse_line_count_arg("-n 25", 10), 25);
        assert_eq!(parse_line_count_arg("-5", 10), 5);
        assert_eq!(parse_line_count_arg("42", 10), 42);
    }

    #[test]
    fn strip_ansi_and_contains_bytes_match_clean_text() {
        let mut buf = [0u8; 64];
        let n = strip_ansi_into(b"\x1b[1;36m[USB]\x1b[0m xHCI ready", &mut buf);
        assert_eq!(&buf[..n], b"[USB] xHCI ready");
        assert!(contains_bytes(&buf[..n], b"xhci", true));
        assert!(!contains_bytes(&buf[..n], b"xhci", false));
        assert!(contains_bytes(&buf[..n], b"xHCI", false));
    }

    #[test]
    fn parse_hex_or_dec_handles_underscores_and_invalid_input() {
        assert_eq!(parse_hex_or_dec_u64("0x0400_0000"), Some(0x0400_0000));
        assert_eq!(parse_hex_or_dec_u64("4096"), Some(4096));
        assert_eq!(parse_hex_or_dec_u64("0x"), None);
        assert_eq!(parse_hex_or_dec_u64("0xZZ"), None);
    }
}
