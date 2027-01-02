//! Standalone-CLI für das Core-2-Duo- & Ivy-Bridge-ISA-, Treiber-Isolations- & Zero-SIMD-IRQ-Gate.

use std::path::{Path, PathBuf};

use ferrum_build_elf::cache::{BinaryCache, KERNEL_A1425_REL, USERUTILS_DIR_REL};
use ferrum_build_elf::isa_irq::{
    audit_binary_bytes, run_isa_and_irq_audit, IsaIrqAuditParams, IsaRule,
};
use ferrum_build_elf::resolve_default_workspace;
use ferrum_build_elf::test_fixtures::{build_stripped_ring3_elf64, write_selftest_workspace};

struct CliArgs {
    workspace: PathBuf,
    target: Option<String>,
    require_all: bool,
    self_test: bool,
}

fn print_help() {
    println!(
        "Nutzung: check-isa-gates [OPTIONEN]\n\
         \n\
         Prüft BOOTIA32.EFI, BOOTX64.EFI, alle 4 Kernel (a1181, a1278, a1425, a1502)\n\
         und alle 13 Ring-3-ELFs In-Process per iced-x86 auf ISA-Grenzen,\n\
         Ring-0-Treiber-Isolation und Zero-SIMD-IRQ-Fastpaths.\n\
         \n\
         Optionen:\n\
           --require-all        Erzwingt Existenz von kernel.a1425 und allen 13 Ring-3-ELFs\n\
           --self-test          Führt synthetische iced-x86-Positiv-/Negativtests aus\n\
           --workspace <pfad>   Expliziter FerrumOS-Workspace-Pfad (Standard: Auto-Erkennung)\n\
           --target <ziel>      Einzelziel ('all', 'a1181', 'a1278', 'a1425', 'a1502', 'bootia32', 'bootx64', 'ring3')\n\
           -h, --help           Zeigt diese Hilfe an"
    );
}

fn parse_cli() -> Result<CliArgs, String> {
    let mut workspace: Option<PathBuf> = None;
    let mut target: Option<String> = None;
    let mut require_all = false;
    let mut self_test = false;
    let mut args = std::env::args_os().skip(1);

    while let Some(arg) = args.next() {
        let s = arg.to_string_lossy();
        match s.as_ref() {
            "--require-all" => {
                require_all = true;
            }
            "--self-test" => {
                self_test = true;
            }
            "--workspace" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--workspace erfordert einen Pfad".to_string())?;
                workspace = Some(PathBuf::from(val));
            }
            "--target" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--target erfordert ein Ziel".to_string())?;
                target = Some(val.to_string_lossy().into_owned());
            }
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            other => {
                return Err(format!("Unbekanntes CLI-Argument: {other}"));
            }
        }
    }

    let ws = match workspace {
        Some(p) => std::fs::canonicalize(&p).unwrap_or(p),
        None => resolve_default_workspace(),
    };

    Ok(CliArgs {
        workspace: ws,
        target,
        require_all,
        self_test,
    })
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_self_test() -> Result<(), String> {
    // 1. Core-2-Duo-Negativtests (verbotene Opcodes auf gestripptem Ring-3-ELF)
    let bad_core2: &[(&str, &[u8])] = &[
        ("vaddps", &[0xc5, 0xf8, 0x58, 0xc1, 0xc3]),
        ("pinsrd", &[0x66, 0x0f, 0x3a, 0x22, 0xc0, 0x01, 0xc3]),
        ("pextrd", &[0x66, 0x0f, 0x3a, 0x16, 0xc0, 0x01, 0xc3]),
        ("lzcntl", &[0xf3, 0x0f, 0xbd, 0xc0, 0xc3]),
        ("blsr (BMI1)", &[0xc4, 0xe2, 0x78, 0xf3, 0xc8, 0xc3]),
        ("invpcid", &[0x66, 0x0f, 0x38, 0x82, 0x01, 0xc3]),
        ("rdtscp", &[0x0f, 0x01, 0xf9, 0xc3]),
    ];
    let core2_rule = IsaRule::Core2 {
        bitness: 64,
        allow_documented_xgetbv: false,
    };
    for (name, code) in bad_core2 {
        let elf = build_stripped_ring3_elf64(code);
        let res = audit_binary_bytes(&elf, core2_rule, false)?;
        if res.isa_violations.len() != 1 {
            return Err(format!(
                "Core2-Self-Test: erwartet 1 Verstoß für {name}, gefunden {}",
                res.isa_violations.len()
            ));
        }
    }

    // 2. Core-2-Duo-Positivtests (erlaubte SSE2-/Basis-Opcodes + LLVM rep-bsf/tzcnt als Hinweis)
    let good_core2 = build_stripped_ring3_elf64(&[
        0x66, 0x0f, 0xc5, 0xc0, 0x01, // pextrw
        0x66, 0x0f, 0xda, 0xc1, // pminub
        0x66, 0x0f, 0xde, 0xc1, // pmaxub
        0x0f, 0xbd, 0xc0, // bsrl
        0x0f, 0xbc, 0xc0, // bsfl
        0xf3, 0x0f, 0xbc, 0xc0, // rep bsf / tzcntl (Hinweis)
        0xc3, // ret
    ]);
    let res_good = audit_binary_bytes(&good_core2, core2_rule, false)?;
    if !res_good.passed()
        || !res_good
            .isa_notes
            .iter()
            .any(|n| n.contains("rep-bsf/tzcnt"))
    {
        return Err(format!(
            "Core2-Self-Test: Fehlalarm oder fehlender rep-bsf-Hinweis: violations={:?}, notes={:?}",
            res_good.isa_violations, res_good.isa_notes
        ));
    }

    // 3. Ivy-Bridge-Negativ- und Positivtests
    let ivy_rule = IsaRule::Ivy {
        allow_gated_invpcid: true,
    };
    let bad_ivy: &[(&str, &[u8])] = &[
        ("vfmadd231ps", &[0xc4, 0xe2, 0x79, 0xb8, 0xc1, 0xc3]),
        ("vpermq", &[0xc4, 0xe3, 0xfd, 0x00, 0xc0, 0x00, 0xc3]),
        ("lzcnt", &[0xf3, 0x0f, 0xbd, 0xc0, 0xc3]),
        ("blsr (BMI1)", &[0xc4, 0xe2, 0x78, 0xf3, 0xc8, 0xc3]),
    ];
    for (name, code) in bad_ivy {
        let elf = build_stripped_ring3_elf64(code);
        let res = audit_binary_bytes(&elf, ivy_rule, false)?;
        if res.isa_violations.len() != 1 {
            return Err(format!(
                "Ivy-Self-Test: erwartet 1 Verstoß für {name}, gefunden {}",
                res.isa_violations.len()
            ));
        }
    }
    let good_ivy = build_stripped_ring3_elf64(&[0xc5, 0xf8, 0x58, 0xc1, 0xc3]); // vaddps; ret
    let res_ivy_good = audit_binary_bytes(&good_ivy, ivy_rule, false)?;
    if !res_ivy_good.passed() {
        return Err(format!(
            "Ivy-Self-Test: Fehlalarm auf AVX-1.0 vaddps: {:?}",
            res_ivy_good.isa_violations
        ));
    }

    // 4. Vollständiger synthetischer Workspace + --require-all-Negativprüfung
    let synth_dir =
        std::env::temp_dir().join(format!("ferrum_check_isa_selftest_{}", std::process::id()));
    let _guard = TempDirGuard(synth_dir.clone());
    write_selftest_workspace(&synth_dir)?;

    let cache = BinaryCache::new();
    let (out_ok, passed_ok) = run_isa_and_irq_audit(
        &synth_dir,
        &cache,
        IsaIrqAuditParams {
            target: Some("all".to_string()),
            workspace_root: None,
            require_all: true,
        },
    )?;
    if !passed_ok || !out_ok.contains("(19 Binaries geprüft)") {
        return Err(format!(
            "Workspace-Self-Test mit --require-all unerwartet fehlgeschlagen:\n{out_ok}"
        ));
    }

    std::fs::remove_file(synth_dir.join(KERNEL_A1425_REL))
        .map_err(|e| format!("Konnte kernel.a1425 im Self-Test nicht entfernen: {e}"))?;
    std::fs::remove_file(synth_dir.join(USERUTILS_DIR_REL).join("install.elf"))
        .map_err(|e| format!("Konnte install.elf im Self-Test nicht entfernen: {e}"))?;

    let (out_fail, passed_fail) = run_isa_and_irq_audit(
        &synth_dir,
        &cache,
        IsaIrqAuditParams {
            target: Some("all".to_string()),
            workspace_root: None,
            require_all: true,
        },
    )?;
    if passed_fail || !out_fail.contains("kernel.a1425") || !out_fail.contains("install.elf") {
        return Err(format!(
            "--require-all-Negativtest hätte fehlendes kernel.a1425 und install.elf melden müssen:\n{out_fail}"
        ));
    }

    println!(
        "ISA-GATE SELF-TEST OK: alle verbotenen Opcodes erkannt, 0 Fehlalarme, --require-all-Prüfungen bestanden."
    );
    Ok(())
}

fn run_audit(workspace: &Path, target: Option<String>, require_all: bool) -> Result<bool, String> {
    let cache = BinaryCache::new();
    let (text, passed) = run_isa_and_irq_audit(
        workspace,
        &cache,
        IsaIrqAuditParams {
            target,
            workspace_root: None,
            require_all,
        },
    )?;
    println!("{text}");
    Ok(passed)
}

fn main() {
    let cli = match parse_cli() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[check-isa-gates] FEHLER: {e}");
            std::process::exit(1);
        }
    };

    if cli.self_test {
        if let Err(e) = run_self_test() {
            eprintln!("[check-isa-gates] SELF-TEST FEHLER: {e}");
            std::process::exit(1);
        }
        return;
    }

    match run_audit(&cli.workspace, cli.target, cli.require_all) {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(e) => {
            eprintln!("[check-isa-gates] FEHLER: {e}");
            std::process::exit(1);
        }
    }
}
