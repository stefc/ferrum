//! Headless QEMU/OVMF-Smoke-Test-Runner für FerrumOS.

mod cases;
mod env;
mod gpt;
mod runner;
mod tamper;

use std::path::PathBuf;
use std::process::ExitCode;

use crate::env::{find_first, has_kvm, OVMF_CODE_CANDIDATES, OVMF_VARS_CANDIDATES};

struct CliArgs {
    image: PathBuf,
    timeout_s: f64,
    filter: Option<String>,
}

fn print_help() {
    println!(
        "ferrum-smoke-qemu — FerrumOS Multi-Target QEMU Smoke Matrix\n\n\
         USAGE:\n    \
         ferrum-smoke-qemu [OPTIONS]\n\n\
         OPTIONS:\n    \
         --image <PATH>      Pfad zum GPT/FAT32-Image (Default: target/ferrumos.img)\n    \
         --timeout <SECS>    Timeout pro Lauf in Sekunden (Default: 18.0)\n    \
         --filter <TEXT>     Nur Smoke-Cases ausführen, deren Name diesen Substring enthält\n    \
         -h, --help          Diese Hilfe anzeigen"
    );
}

fn parse_args() -> Result<Option<CliArgs>, String> {
    let mut image = PathBuf::from("target/ferrumos.img");
    let mut timeout_s = 18.0f64;
    let mut filter = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "--image" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Fehler: --image erwartet einen Pfad".to_string())?;
                image = PathBuf::from(val);
            }
            "--timeout" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Fehler: --timeout erwartet eine Zahl".to_string())?;
                timeout_s = val
                    .parse::<f64>()
                    .map_err(|_| format!("Fehler: ungültiger --timeout Wert '{val}'"))?;
            }
            "--filter" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Fehler: --filter erwartet einen Suchbegriff".to_string())?;
                filter = Some(val);
            }
            other => {
                return Err(format!("Fehler: unbekanntes Argument '{other}' (--help für Hilfe)"));
            }
        }
    }
    Ok(Some(CliArgs {
        image,
        timeout_s,
        filter,
    }))
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    if !cli.image.is_file() {
        eprintln!(
            "Fehler: {} fehlt. Bitte zuerst 'make image-release' ausführen.",
            cli.image.display()
        );
        return ExitCode::from(1);
    }

    let Some(ovmf_code) = find_first(OVMF_CODE_CANDIDATES) else {
        eprintln!("Fehler: OVMF_CODE nicht gefunden.");
        return ExitCode::from(1);
    };
    let Some(ovmf_vars_src) = find_first(OVMF_VARS_CANDIDATES) else {
        eprintln!("Fehler: OVMF_VARS nicht gefunden.");
        return ExitCode::from(1);
    };

    let kvm = has_kvm();
    match cases::run_all_cases(&cli.image, &ovmf_code, &ovmf_vars_src, kvm, cli.timeout_s, cli.filter.as_deref()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("Fehler: {e}");
            ExitCode::from(1)
        }
    }
}
