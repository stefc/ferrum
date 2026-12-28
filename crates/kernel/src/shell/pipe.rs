//! Zero-Fork-Stream-Pipes (`| grep`, `| head`, `| tail`, `| wc`, `| xxd`),
//! Datei-Umleitungen (`>`, `>>`) sowie rechtsbündiger `RPROMPT` (`[UX-06]`).

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Einzelne Filterstufe einer Zero-Fork-Pipe-Kette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PipeStage {
    Grep {
        pattern: String,
        case_insensitive: bool,
        invert: bool,
    },
    Head(usize),
    Tail(usize),
    Wc,
    Xxd,
}

/// Optionaler Ausgabe-Redirect (`>` überschreibt, `>>` hängt an).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRedirect {
    pub path: String,
    pub append: bool,
}

/// Zerlegte Befehlszeile vor dem Shell-Dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPipeline {
    pub base_cmd: String,
    pub stages: Vec<PipeStage>,
    pub redirect: Option<FileRedirect>,
}

/// Parst `cmd | filter1 | filter2 [>|>> /pfad]` ohne Anführungszeichen-Overkill.
pub fn parse_pipeline(raw: &str) -> ParsedPipeline {
    let mut main_part = raw.trim();
    let mut redirect = None;

    if let Some(pos) = main_part.find(">>") {
        let target = main_part[pos + 2..].trim();
        if !target.is_empty() {
            redirect = Some(FileRedirect {
                path: String::from(target),
                append: true,
            });
            main_part = main_part[..pos].trim();
        }
    } else if let Some(pos) = main_part.find('>') {
        let target = main_part[pos + 1..].trim();
        if !target.is_empty() {
            redirect = Some(FileRedirect {
                path: String::from(target),
                append: false,
            });
            main_part = main_part[..pos].trim();
        }
    }

    let mut segs = main_part.split('|');
    let base_cmd = String::from(segs.next().unwrap_or("").trim());
    let mut stages = Vec::new();
    for seg in segs {
        let t = seg.trim();
        if t.is_empty() {
            continue;
        }
        let mut parts = t.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        match name {
            "grep" => {
                let mut ci = false;
                let mut inv = false;
                let mut pat_parts = Vec::new();
                for p in parts {
                    match p {
                        "-i" => ci = true,
                        "-v" => inv = true,
                        "-iv" | "-vi" => {
                            ci = true;
                            inv = true;
                        }
                        other => pat_parts.push(other),
                    }
                }
                let pattern = pat_parts.join(" ");
                stages.push(PipeStage::Grep {
                    pattern,
                    case_insensitive: ci,
                    invert: inv,
                });
            }
            "head" => {
                let mut n = 10usize;
                for p in parts {
                    if p == "-n" {
                        continue;
                    }
                    if let Ok(v) = p.trim_start_matches('-').parse::<usize>() {
                        n = v;
                        break;
                    }
                }
                stages.push(PipeStage::Head(n));
            }
            "tail" => {
                let mut n = 10usize;
                for p in parts {
                    if p == "-n" {
                        continue;
                    }
                    if let Ok(v) = p.trim_start_matches('-').parse::<usize>() {
                        n = v;
                        break;
                    }
                }
                stages.push(PipeStage::Tail(n));
            }
            "wc" => stages.push(PipeStage::Wc),
            "xxd" => stages.push(PipeStage::Xxd),
            _ => {}
        }
    }
    ParsedPipeline {
        base_cmd,
        stages,
        redirect,
    }
}

/// Wendet eine Filterkette zeilen-/stream-orientiert auf `input` an (ohne Fork!).
pub fn apply_pipeline_stages(input: &str, stages: &[PipeStage]) -> String {
    let mut current = String::from(input);
    for stage in stages {
        current = apply_single_stage(&current, stage);
    }
    current
}

fn apply_single_stage(input: &str, stage: &PipeStage) -> String {
    match stage {
        PipeStage::Grep {
            pattern,
            case_insensitive,
            invert,
        } => {
            let mut out = String::new();
            let pat_low: String = pattern.chars().flat_map(char::to_lowercase).collect();
            for line in input.lines() {
                let plain = strip_ansi(line);
                let matched = if *case_insensitive {
                    let hay_low: String = plain.chars().flat_map(char::to_lowercase).collect();
                    hay_low.contains(pat_low.as_str())
                } else {
                    plain.contains(pattern.as_str())
                };
                if matched != *invert {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out
        }
        PipeStage::Head(n) => {
            let mut out = String::new();
            for line in input.lines().take(*n) {
                out.push_str(line);
                out.push('\n');
            }
            out
        }
        PipeStage::Tail(n) => {
            if *n == 0 {
                return String::new();
            }
            let mut ring: VecDeque<&str> = VecDeque::with_capacity((*n).min(64));
            for line in input.lines() {
                if ring.len() == *n {
                    ring.pop_front();
                }
                ring.push_back(line);
            }
            let mut out = String::new();
            for line in ring {
                out.push_str(line);
                out.push('\n');
            }
            out
        }
        PipeStage::Wc => {
            let lines = input.lines().count();
            let words = input.split_whitespace().count();
            let bytes = input.len();
            let mut out = String::new();
            let _ = writeln!(out, "{:>6} {:>6} {:>6}", lines, words, bytes);
            out
        }
        PipeStage::Xxd => {
            let mut out = String::new();
            let bytes = input.as_bytes();
            for (row, chunk) in bytes.chunks(16).enumerate() {
                let _ = write!(out, "{:08x}: ", row * 16);
                for i in 0..16 {
                    if let Some(&b) = chunk.get(i) {
                        let _ = write!(out, "{:02x}", b);
                    } else {
                        out.push_str("  ");
                    }
                    if i % 2 == 1 {
                        out.push(' ');
                    }
                }
                out.push(' ');
                for &b in chunk {
                    let ch = if (0x20..=0x7E).contains(&b) {
                        b as char
                    } else {
                        '.'
                    };
                    out.push(ch);
                }
                out.push('\n');
            }
            out
        }
    }
}

/// Entfernt ANSI-CSI-Sequenzen, damit `grep` sauber über gefärbte Tabellen filtert.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_esc = false;
    for ch in s.chars() {
        if in_esc {
            if ('@'..='~').contains(&ch) {
                in_esc = false;
            }
            continue;
        }
        if ch == '\x1b' {
            in_esc = true;
            continue;
        }
        out.push(ch);
    }
    out
}

/// Formatiert den rechtsbündigen `RPROMPT` (`Exit-Status · µs/ms · RDTSC-Zyklen`).
pub fn format_rprompt(exit_code: i32, elapsed_ticks: u64, tsc_hz: u64) -> String {
    let us_x10 = if tsc_hz > 0 {
        ((elapsed_ticks as u128).saturating_mul(10_000_000) / tsc_hz as u128) as u64
    } else {
        0
    };
    let mut dur = String::new();
    if us_x10 >= 10_000 {
        let ms_whole = us_x10 / 10_000;
        let ms_frac = (us_x10 / 1_000) % 10;
        let _ = write!(dur, "{}.{} ms", ms_whole, ms_frac);
    } else {
        let _ = write!(dur, "{}.{} µs", us_x10 / 10, us_x10 % 10);
    }
    let sym = if exit_code == 0 { "OK" } else { "ERR" };
    let mut cyc_buf = [0u8; 32];
    let cyc = fmt_commas(elapsed_ticks, &mut cyc_buf);
    let mut out = String::with_capacity(48);
    let _ = write!(out, "{} {} · {} · {} cyc", sym, exit_code, dur, cyc);
    out
}

fn fmt_commas(mut v: u64, buf: &mut [u8; 32]) -> &str {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_pipeline_filters_grep_head_wc_and_xxd_without_fork() {
        let parsed = parse_pipeline("lspci | grep -i intel | head 2 > /mnt/data/intel.txt");
        assert_eq!(parsed.base_cmd, "lspci");
        assert_eq!(parsed.stages.len(), 2);
        assert_eq!(
            parsed.redirect,
            Some(FileRedirect {
                path: String::from("/mnt/data/intel.txt"),
                append: false
            })
        );

        let sample = "\x1b[32m00:00.0 Intel Host\x1b[0m\n00:02.0 Apple GPU\n00:14.0 INTEL xHCI\n00:1A.0 Intel EHCI\n";
        let filtered = apply_pipeline_stages(sample, &parsed.stages);
        assert_eq!(filtered.lines().count(), 2);
        assert!(filtered.contains("Intel Host"));
        assert!(filtered.contains("INTEL xHCI"));

        let wc_out = apply_pipeline_stages(&filtered, &[PipeStage::Wc]);
        assert!(wc_out.trim().starts_with('2'));

        let xxd_out = apply_pipeline_stages("AB", &[PipeStage::Xxd]);
        assert!(xxd_out.starts_with("00000000: 4142"));
        assert!(xxd_out.contains("AB"));

        let tail_out = apply_pipeline_stages("a\nb\nc\nd\n", &[PipeStage::Tail(2)]);
        assert_eq!(tail_out, "c\nd\n");

        let inv_out = apply_pipeline_stages(
            "ok\nfail\nok2\n",
            &[PipeStage::Grep {
                pattern: String::from("fail"),
                case_insensitive: false,
                invert: true,
            }],
        );
        assert_eq!(inv_out, "ok\nok2\n");

        let rp = format_rprompt(0, 125_410, 3_000_000_000);
        assert!(rp.contains("OK 0"));
        assert!(rp.contains("41.8 µs"));
        assert!(rp.contains("125,410 cyc"));
    }
}
