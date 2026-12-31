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

/// Geparste Optionen für das `uutils`-konforme `echo`-Applet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EchoOpts {
    /// `-n`: kein abschließendes `\n`.
    pub no_newline: bool,
    /// `-e`: Backslash-Escapes auswerten (`-E` deaktiviert sie wieder; Default `false`).
    pub interpret_escapes: bool,
    /// Byte-Offset im ursprünglichen Argument-String, ab dem der auszugebende Text beginnt.
    pub text_start: usize,
}

/// Parst führende `echo`-Flags (`-n`, `-e`, `-E`, kombinierte Formen wie `-ne`, sowie `--`).
///
/// Unbekannte Flags (z. B. `-z`) werden wie in `uutils`/POSIX nicht als Fehler gewertet,
/// sondern beenden das Flag-Parsing und werden als normaler Text ausgegeben.
pub fn parse_echo_args(raw: &str) -> EchoOpts {
    let bytes = raw.as_bytes();
    let mut pos = 0usize;
    let mut no_newline = false;
    let mut interpret_escapes = false;

    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            return EchoOpts {
                no_newline,
                interpret_escapes,
                text_start: bytes.len(),
            };
        }
        let tok_start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let tok = &bytes[tok_start..pos];
        if tok == b"--" {
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            return EchoOpts {
                no_newline,
                interpret_escapes,
                text_start: pos,
            };
        }
        if tok.len() >= 2 && tok[0] == b'-' {
            let mut valid = true;
            let mut n = no_newline;
            let mut e = interpret_escapes;
            for &ch in &tok[1..] {
                match ch {
                    b'n' => n = true,
                    b'e' => e = true,
                    b'E' => e = false,
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                no_newline = n;
                interpret_escapes = e;
                continue;
            }
        }
        return EchoOpts {
            no_newline,
            interpret_escapes,
            text_start: tok_start,
        };
    }

    EchoOpts {
        no_newline,
        interpret_escapes,
        text_start: bytes.len(),
    }
}

#[inline]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Dekodiert einen `echo -e`-String zeichenweise und übergibt jedes erzeugte Byte an `emit`.
///
/// Gibt `true` zurück, wenn `\c` (Abbruch ohne abschließendes Newline) getroffen wurde.
pub fn decode_echo_escapes<F: FnMut(u8)>(text: &str, mut emit: F) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 >= bytes.len() {
            emit(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        match bytes[i] {
            b'\\' => {
                emit(b'\\');
                i += 1;
            }
            b'a' => {
                emit(0x07);
                i += 1;
            }
            b'b' => {
                emit(0x08);
                i += 1;
            }
            b'c' => return true,
            b'e' | b'E' => {
                emit(0x1B);
                i += 1;
            }
            b'f' => {
                emit(0x0C);
                i += 1;
            }
            b'n' => {
                emit(b'\n');
                i += 1;
            }
            b'r' => {
                emit(b'\r');
                i += 1;
            }
            b't' => {
                emit(b'\t');
                i += 1;
            }
            b'v' => {
                emit(0x0B);
                i += 1;
            }
            b'0' => {
                i += 1;
                let mut val = 0u8;
                let mut digits = 0usize;
                while i < bytes.len() && digits < 3 && (b'0'..=b'7').contains(&bytes[i]) {
                    val = val.wrapping_mul(8).wrapping_add(bytes[i] - b'0');
                    i += 1;
                    digits += 1;
                }
                emit(val);
            }
            b'x' => {
                i += 1;
                if i < bytes.len() {
                    if let Some(hi) = hex_nibble(bytes[i]) {
                        i += 1;
                        let val = if i < bytes.len() {
                            if let Some(lo) = hex_nibble(bytes[i]) {
                                i += 1;
                                (hi << 4) | lo
                            } else {
                                hi
                            }
                        } else {
                            hi
                        };
                        emit(val);
                        continue;
                    }
                }
                emit(b'\\');
                emit(b'x');
            }
            other => {
                emit(b'\\');
                emit(other);
                i += 1;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_echo_args_handles_flags_combinations_and_unknown_tokens() {
        let a = parse_echo_args("hello world");
        assert!(!a.no_newline && !a.interpret_escapes);
        assert_eq!(&"hello world"[a.text_start..], "hello world");

        let b = parse_echo_args("-ne \\x1b[31mred\\x1b[0m");
        assert!(b.no_newline && b.interpret_escapes);
        assert_eq!(
            &"-ne \\x1b[31mred\\x1b[0m"[b.text_start..],
            "\\x1b[31mred\\x1b[0m"
        );

        let c = parse_echo_args("-e -E -n text");
        assert!(c.no_newline && !c.interpret_escapes);
        assert_eq!(&"-e -E -n text"[c.text_start..], "text");

        let d = parse_echo_args("-- -n literal");
        assert!(!d.no_newline && !d.interpret_escapes);
        assert_eq!(&"-- -n literal"[d.text_start..], "-n literal");

        let e = parse_echo_args("-z hello");
        assert!(!e.no_newline && !e.interpret_escapes);
        assert_eq!(&"-z hello"[e.text_start..], "-z hello");
    }

    #[test]
    fn decode_echo_escapes_handles_ansi_hex_octal_and_stop() {
        let mut out = [0u8; 64];
        let mut n = 0usize;
        let stopped = decode_echo_escapes(r"\e[31mhi\n\t\\\x41\0", |b| {
            out[n] = b;
            n += 1;
        });
        assert!(!stopped);
        assert_eq!(&out[..n], b"\x1b[31mhi\n\t\\A\0");

        let mut n2 = 0usize;
        let stopped2 = decode_echo_escapes(r"abc\cignored", |b| {
            out[n2] = b;
            n2 += 1;
        });
        assert!(stopped2);
        assert_eq!(&out[..n2], b"abc");
    }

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
