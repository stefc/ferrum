//! Pipeline-Parser (`cmd | filter1 | filter2`), Datei-Umleitungen (`>`, `>>`)
//! sowie rechtsbündiger `RPROMPT` (`[UX-06]`).
//!
//! Sämtliche Pipe-Filter (`grep`, `head`, `tail`, `wc`, `xxd`) laufen vollständig
//! isoliert in Ring 3 (`shellutils.elf`) über `CAP_STDIO::OP_EXEC_READ_STDIN` — ohne
//! Ring-0-Notfall-Fallback.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Optionaler Ausgabe-Redirect (`>` überschreibt, `>>` hängt an).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRedirect {
    pub path: String,
    pub append: bool,
}

/// Zerlegte Befehlszeile vor dem Shell- & Ring-3-Pipeline-Dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPipeline {
    pub base_cmd: String,
    /// Rohe Pipe-Stufen (`["grep -i intel", "head 2"]`), die nacheinander in Ring 3 laufen.
    pub stages: Vec<String>,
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
        if !t.is_empty() {
            stages.push(String::from(t));
        }
    }
    ParsedPipeline {
        base_cmd,
        stages,
        redirect,
    }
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
    fn parses_raw_ring3_pipeline_stages_redirects_and_rprompt() {
        let parsed = parse_pipeline("lspci | grep -i intel | head 2 > /mnt/data/intel.txt");
        assert_eq!(parsed.base_cmd, "lspci");
        assert_eq!(
            parsed.stages,
            alloc::vec![String::from("grep -i intel"), String::from("head 2")]
        );
        assert_eq!(
            parsed.redirect,
            Some(FileRedirect {
                path: String::from("/mnt/data/intel.txt"),
                append: false
            })
        );

        let app = parse_pipeline("ls /boot/efi | wc >> /mnt/data/log.txt");
        assert_eq!(app.base_cmd, "ls /boot/efi");
        assert_eq!(app.stages, alloc::vec![String::from("wc")]);
        assert_eq!(
            app.redirect,
            Some(FileRedirect {
                path: String::from("/mnt/data/log.txt"),
                append: true
            })
        );

        let rp = format_rprompt(0, 125_410, 3_000_000_000);
        assert!(rp.contains("OK 0"));
        assert!(rp.contains("41.8 µs"));
        assert!(rp.contains("125,410 cyc"));
    }
}
