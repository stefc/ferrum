//! Komprimierter Wrapper für FerrumOS Cargo- und Makefile-Gates (`cargo_gate`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde::Deserialize;

use crate::cache::resolve_workspace;

const USERUTIL_CRATES: &[&str] = &[
    "ferrum-coreutils",
    "ferrum-shellutils",
    "ferrum-procutils",
    "ferrum-fsutils",
    "ferrum-hwutils",
    "ferrum-cpuutils",
    "ferrum-kbdutils",
    "ferrum-hudutils",
];

const DRIVER_AND_INSTALL_CRATES: &[&str] = &[
    "ferrum-usb-drv",
    "ferrum-storage-drv",
    "ferrum-vfs-server",
    "ferrum-audio-drv",
    "ferrum-install-util",
];

const HOST_LIB_ONLY_CRATES: &[&str] = &[
    "ferrum-kernel",
    "ferrum-boot",
    "ferrum-usb-drv",
    "ferrum-storage-drv",
    "ferrum-vfs-server",
    "ferrum-audio-drv",
    "ferrum-coreutils",
    "ferrum-shellutils",
    "ferrum-procutils",
    "ferrum-fsutils",
    "ferrum-hwutils",
    "ferrum-cpuutils",
    "ferrum-kbdutils",
    "ferrum-hudutils",
    "ferrum-install-util",
];

const BUILD_STD_FULL: &[&str] = &[
    "-Z",
    "json-target-spec",
    "-Z",
    "build-std=core,alloc,compiler_builtins",
    "-Z",
    "build-std-features=compiler-builtins-mem",
];

const BUILD_STD_USER: &[&str] = &[
    "-Z",
    "json-target-spec",
    "-Z",
    "build-std=core,compiler_builtins",
    "-Z",
    "build-std-features=compiler-builtins-mem",
];

/// Eingabeparameter für `cargo_gate`.
#[derive(Debug, Deserialize)]
pub struct CargoGateParams {
    pub gate: String,
    #[serde(default)]
    pub crate_filter: Option<String>,
    #[serde(default)]
    pub target_profile: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

/// Eindeutiger Diagnoseschlüssel zur Deduplizierung über mehrere Targets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DiagKey {
    level: String,
    code: String,
    span: String,
    message: String,
}

#[derive(Debug, Default)]
struct DiagEntry {
    targets: BTreeSet<String>,
}

#[derive(Debug)]
struct CommandSpec {
    label: String,
    program: String,
    args: Vec<String>,
    is_json_cargo: bool,
}

/// Führt `cargo_gate` aus und liefert den kompakt formatierten Bericht.
pub fn run_cargo_gate(
    default_workspace: &Path,
    params: CargoGateParams,
) -> Result<(String, bool), String> {
    let ws = resolve_workspace(default_workspace, params.workspace_root.as_deref())?;
    let gate = params.gate.trim();
    let crate_filter = params
        .crate_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target_profile = params
        .target_profile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let specs = build_command_specs(gate, crate_filter, target_profile)?;
    let path_env = build_runtime_nightly_path(
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("PATH").as_deref(),
    );

    let start = Instant::now();
    let mut diags: BTreeMap<DiagKey, DiagEntry> = BTreeMap::new();
    let mut test_totals = TestTotals::default();
    let mut make_failures: Vec<String> = Vec::new();
    let mut all_ok = true;
    let mut mode_make = false;

    for spec in &specs {
        let mut cmd = Command::new(&spec.program);
        cmd.current_dir(&ws).args(&spec.args);
        if let Some(ref p) = path_env {
            cmd.env("PATH", p);
        }
        let output = cmd.output().map_err(|e| {
            format!(
                "Konnte '{}' ({:?}) nicht starten: {e}",
                spec.program, spec.args
            )
        })?;

        let stdout_str = String::from_utf8_lossy(&output.stdout);
        let stderr_str = String::from_utf8_lossy(&output.stderr);

        if spec.is_json_cargo {
            let ok = output.status.success();
            if !ok {
                all_ok = false;
            }
            parse_cargo_json_output(
                &spec.label,
                &stdout_str,
                &stderr_str,
                &mut diags,
                &mut test_totals,
                &mut make_failures,
            );
        } else {
            mode_make = true;
            if !output.status.success() {
                all_ok = false;
                compress_non_json_lines(&spec.label, &stdout_str, &stderr_str, &mut make_failures);
            } else {
                collect_test_summaries(&stdout_str, &mut test_totals);
            }
        }
    }

    let elapsed = start.elapsed().as_secs_f64();
    let report = format_gate_report(
        gate,
        crate_filter,
        target_profile,
        elapsed,
        all_ok,
        mode_make,
        &diags,
        &test_totals,
        &make_failures,
    );
    Ok((report, all_ok))
}

#[derive(Debug, Default)]
struct TestTotals {
    suites: u64,
    passed: u64,
    failed: u64,
    ignored: u64,
    python_ok: u64,
}

fn build_command_specs(
    gate: &str,
    crate_filter: Option<&str>,
    target_profile: Option<&str>,
) -> Result<Vec<CommandSpec>, String> {
    let valid_gates = [
        "fmt",
        "check",
        "test",
        "clippy",
        "kernels-release",
        "esp-release",
        "image-release",
        "stack-check",
        "driver-isolation-check",
        "isa-check",
    ];
    if !valid_gates.contains(&gate) {
        return Err(format!(
            "Unbekanntes gate '{gate}' (erlaubt: {})",
            valid_gates.join(", ")
        ));
    }

    if gate == "fmt" {
        let mut args = vec!["fmt".to_string()];
        if let Some(c) = crate_filter {
            args.push("-p".to_string());
            args.push(c.to_string());
        } else {
            args.push("--all".to_string());
        }
        args.push("--".to_string());
        args.push("--check".to_string());
        return Ok(vec![CommandSpec {
            label: "fmt".to_string(),
            program: "cargo".to_string(),
            args,
            is_json_cargo: false,
        }]);
    }

    // Reine Makefile-Ziele ohne Crate-/Target-Filter
    if crate_filter.is_none() && target_profile.is_none() {
        return Ok(vec![CommandSpec {
            label: format!("make {gate}"),
            program: "make".to_string(),
            args: vec![gate.to_string()],
            is_json_cargo: false,
        }]);
    }

    // Gezielte Cargo-Läufe mit `--message-format=json`
    if !matches!(gate, "check" | "test" | "clippy") {
        return Err(format!(
            "gate '{gate}' unterstützt keine crate_filter/target_profile-Einschränkung"
        ));
    }

    let profile = target_profile.unwrap_or("host");
    if gate == "test" && profile != "host" {
        return Err(format!(
            "gate='test' läuft nur auf target_profile='host' (nicht '{profile}')"
        ));
    }

    match profile {
        "host" => {
            let krate = crate_filter.ok_or_else(|| {
                "target_profile='host' erfordert ein crate_filter (oder target_profile weglassen für 'make')"
                    .to_string()
            })?;
            Ok(vec![build_host_cargo_spec(gate, krate)])
        }
        "a1181" | "a1278" | "a1425" | "a1502" => {
            let krate = crate_filter.unwrap_or("ferrum-kernel");
            Ok(vec![build_kernel_cargo_spec(gate, profile, krate)])
        }
        "uefi64" | "uefi32" => {
            let krate = crate_filter.unwrap_or("ferrum-boot");
            Ok(vec![build_uefi_cargo_spec(gate, profile, krate)])
        }
        "ring3" => Ok(build_ring3_cargo_specs(gate, crate_filter)?),
        other => Err(format!(
            "Unbekanntes target_profile '{other}' (erlaubt: host, a1181, a1278, a1425, a1502, uefi64, uefi32, ring3)"
        )),
    }
}

fn build_host_cargo_spec(gate: &str, krate: &str) -> CommandSpec {
    let mut args = vec![
        gate.to_string(),
        "--message-format=json".to_string(),
        "-p".to_string(),
        krate.to_string(),
    ];
    if HOST_LIB_ONLY_CRATES.contains(&krate) {
        args.push("--lib".to_string());
    }
    if gate == "clippy" {
        args.extend(["--".to_string(), "-D".to_string(), "warnings".to_string()]);
    }
    CommandSpec {
        label: format!("host:{krate}"),
        program: "cargo".to_string(),
        args,
        is_json_cargo: true,
    }
}

fn build_kernel_cargo_spec(gate: &str, profile: &str, krate: &str) -> CommandSpec {
    let (target_json, feat) = match profile {
        "a1181" => ("targets/x86_64-unknown-none-core2.json", "target-a1181"),
        "a1278" => ("targets/x86_64-unknown-none-ivy.json", "target-a1278"),
        "a1425" => ("targets/x86_64-unknown-none-ivy.json", "target-a1425"),
        "a1502" => ("targets/x86_64-unknown-none-broadwell.json", "target-a1502"),
        _ => unreachable!(),
    };
    let mut args = vec![
        gate.to_string(),
        "--message-format=json".to_string(),
        "-p".to_string(),
        krate.to_string(),
    ];
    if krate == "ferrum-kernel" {
        args.extend(["--bin".to_string(), "ferrum-kernel".to_string()]);
    }
    args.extend(["--target".to_string(), target_json.to_string()]);
    if profile == "a1425" {
        args.extend([
            "--target-dir".to_string(),
            "target/kernel-a1425".to_string(),
        ]);
    }
    args.extend(BUILD_STD_FULL.iter().map(|s| (*s).to_string()));
    if krate == "ferrum-kernel" {
        args.extend([
            "--no-default-features".to_string(),
            "--features".to_string(),
            feat.to_string(),
        ]);
    }
    if gate == "clippy" {
        args.extend(["--".to_string(), "-D".to_string(), "warnings".to_string()]);
    }
    CommandSpec {
        label: profile.to_string(),
        program: "cargo".to_string(),
        args,
        is_json_cargo: true,
    }
}

fn build_uefi_cargo_spec(gate: &str, profile: &str, krate: &str) -> CommandSpec {
    let target_json = match profile {
        "uefi64" => "targets/x86_64-unknown-uefi-sse2.json",
        "uefi32" => "targets/i686-unknown-uefi-sse2.json",
        _ => unreachable!(),
    };
    let mut args = vec![
        gate.to_string(),
        "--message-format=json".to_string(),
        "-p".to_string(),
        krate.to_string(),
        "--target".to_string(),
        target_json.to_string(),
    ];
    args.extend(BUILD_STD_FULL.iter().map(|s| (*s).to_string()));
    if gate == "clippy" {
        args.extend(["--".to_string(), "-D".to_string(), "warnings".to_string()]);
    }
    CommandSpec {
        label: profile.to_string(),
        program: "cargo".to_string(),
        args,
        is_json_cargo: true,
    }
}

fn build_ring3_cargo_specs(
    gate: &str,
    crate_filter: Option<&str>,
) -> Result<Vec<CommandSpec>, String> {
    let targets: Vec<&str> = match crate_filter {
        Some(c) => vec![c],
        None => USERUTIL_CRATES
            .iter()
            .chain(DRIVER_AND_INSTALL_CRATES.iter())
            .copied()
            .collect(),
    };
    let mut specs = Vec::with_capacity(targets.len());
    for krate in targets {
        let bin_name = krate.strip_prefix("ferrum-").unwrap_or(krate).to_string();
        let build_std = if DRIVER_AND_INSTALL_CRATES.contains(&krate) {
            BUILD_STD_FULL
        } else {
            BUILD_STD_USER
        };
        let mut args = vec![
            gate.to_string(),
            "--message-format=json".to_string(),
            "-p".to_string(),
            krate.to_string(),
            "--bin".to_string(),
            bin_name,
            "--target".to_string(),
            "targets/x86_64-unknown-none-user-sse2.json".to_string(),
        ];
        args.extend(build_std.iter().map(|s| (*s).to_string()));
        if gate == "clippy" {
            args.extend(["--".to_string(), "-D".to_string(), "warnings".to_string()]);
        }
        specs.push(CommandSpec {
            label: format!("ring3:{krate}"),
            program: "cargo".to_string(),
            args,
            is_json_cargo: true,
        });
    }
    Ok(specs)
}

/// Ermittelt den laufzeitbasierten Nightly-`bin`-Ordner unter `$HOME/.rustup/toolchains/`
/// und stellt ihn dem `PATH` voran, sofern er noch nicht enthalten ist.
pub fn build_runtime_nightly_path(
    home: Option<&std::ffi::OsStr>,
    current_path: Option<&std::ffi::OsStr>,
) -> Option<OsString> {
    let home_path = PathBuf::from(home?);
    let toolchains_dir = home_path.join(".rustup").join("toolchains");
    let preferred_name = format!("nightly-{}", host_triple_guess());
    let preferred = toolchains_dir.join(preferred_name).join("bin");

    let nightly_bin = if preferred.join("rustc").is_file() {
        Some(preferred)
    } else {
        find_any_nightly_bin(&toolchains_dir)
    }?;

    let mut new_entries = Vec::new();
    let existing: Vec<PathBuf> = current_path
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    if !existing.iter().any(|p| p == &nightly_bin) {
        new_entries.push(nightly_bin);
    } else {
        return None;
    }
    new_entries.extend(existing);
    std::env::join_paths(new_entries).ok()
}

fn host_triple_guess() -> &'static str {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu",
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu",
        ("x86_64", "macos") => "x86_64-apple-darwin",
        ("aarch64", "macos") => "aarch64-apple-darwin",
        _ => "x86_64-unknown-linux-gnu",
    }
}

fn find_any_nightly_bin(toolchains_dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(toolchains_dir).ok()?;
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("nightly-"))
        })
        .collect();
    dirs.sort();
    for d in dirs {
        let bin = d.join("bin");
        if bin.join("rustc").is_file() {
            return Some(bin);
        }
    }
    None
}

#[derive(Debug, Deserialize)]
struct CargoJsonRecord {
    reason: String,
    #[serde(default)]
    message: Option<CompilerMessage>,
}

#[derive(Debug, Deserialize)]
struct CompilerMessage {
    level: String,
    message: String,
    #[serde(default)]
    code: Option<DiagnosticCode>,
    #[serde(default)]
    spans: Vec<DiagnosticSpan>,
}

#[derive(Debug, Deserialize)]
struct DiagnosticCode {
    code: String,
}

#[derive(Debug, Deserialize)]
struct DiagnosticSpan {
    file_name: String,
    line_start: u32,
    column_start: u32,
    #[serde(default)]
    is_primary: bool,
}

fn parse_cargo_json_output(
    target_label: &str,
    stdout: &str,
    stderr: &str,
    diags: &mut BTreeMap<DiagKey, DiagEntry>,
    totals: &mut TestTotals,
    other_errors: &mut Vec<String>,
) {
    for raw_line in stdout.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('{') {
            if let Ok(rec) = serde_json::from_str::<CargoJsonRecord>(trimmed) {
                if rec.reason == "compiler-message" {
                    if let Some(msg) = rec.message {
                        if matches!(msg.level.as_str(), "error" | "warning")
                            && !msg.message.starts_with("aborting due to")
                            && !msg.message.ends_with("warning emitted")
                            && !msg.message.ends_with("warnings emitted")
                        {
                            let span = msg
                                .spans
                                .iter()
                                .find(|s| s.is_primary)
                                .or_else(|| msg.spans.first())
                                .map(|s| {
                                    format!("{}:{}:{}", s.file_name, s.line_start, s.column_start)
                                })
                                .unwrap_or_else(|| "-".to_string());
                            let code = msg
                                .code
                                .as_ref()
                                .map(|c| c.code.clone())
                                .unwrap_or_default();
                            let key = DiagKey {
                                level: msg.level,
                                code,
                                span,
                                message: msg.message,
                            };
                            diags
                                .entry(key)
                                .or_default()
                                .targets
                                .insert(target_label.to_string());
                        }
                    }
                }
                continue;
            }
        }
        collect_line_test_summary(trimmed, totals);
        if is_test_failure_line(trimmed) {
            push_unique_line(other_errors, format!("[{target_label}] {trimmed}"));
        }
    }

    for raw_line in stderr.lines() {
        let trimmed = raw_line.trim();
        if is_important_stderr_line(trimmed) {
            push_unique_line(other_errors, format!("[{target_label}] {trimmed}"));
        }
    }
}

fn collect_test_summaries(stdout: &str, totals: &mut TestTotals) {
    for line in stdout.lines() {
        collect_line_test_summary(line.trim(), totals);
    }
}

fn collect_line_test_summary(line: &str, totals: &mut TestTotals) {
    if line.starts_with("test result:") {
        totals.suites += 1;
        totals.passed += extract_count_before(line, "passed").unwrap_or(0);
        totals.failed += extract_count_before(line, "failed").unwrap_or(0);
        totals.ignored += extract_count_before(line, "ignored").unwrap_or(0);
    } else if line.contains("test_build_fgf_fonts")
        || (line.starts_with("OK (") && line.contains("test"))
    {
        totals.python_ok += 1;
    } else if line.starts_with("Ran ") && line.contains(" tests in ") {
        if let Some(n) = line
            .strip_prefix("Ran ")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|w| w.parse::<u64>().ok())
        {
            totals.suites += 1;
            totals.passed += n;
        }
    }
}

fn extract_count_before(line: &str, keyword: &str) -> Option<u64> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    for pair in tokens.windows(2) {
        let kw_clean = pair[1].trim_end_matches([';', ',', '.']);
        if kw_clean == keyword {
            if let Ok(n) = pair[0].parse::<u64>() {
                return Some(n);
            }
        }
    }
    None
}

fn compress_non_json_lines(
    target_label: &str,
    stdout: &str,
    stderr: &str,
    failures: &mut Vec<String>,
) {
    let mut all_lines: Vec<&str> = stdout.lines().chain(stderr.lines()).collect();
    if all_lines.len() > 2000 {
        // Sicherstellen, dass bei riesigen Logs trotzdem alle relevanten Fehlerzeilen gescannt werden.
        all_lines.retain(|l| is_failure_or_diag_line(l.trim()));
    }
    for raw in all_lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_failure_or_diag_line(trimmed) {
            push_unique_line(failures, format!("[{target_label}] {trimmed}"));
        }
    }
    if failures.is_empty() {
        for raw in stderr
            .lines()
            .chain(stdout.lines())
            .rev()
            .filter(|l| !l.trim().is_empty())
            .take(12)
        {
            push_unique_line(failures, format!("[{target_label}] {}", raw.trim()));
        }
    }
}

fn is_test_failure_line(line: &str) -> bool {
    line.starts_with("FAILED")
        || line.ends_with("... FAILED")
        || line.contains("panicked at")
        || line.starts_with("AssertionError")
        || line.starts_with("FAIL:")
}

fn is_important_stderr_line(line: &str) -> bool {
    line.starts_with("error:")
        || line.starts_with("error[")
        || line.contains("could not compile")
        || line.contains("test failed")
        || line.contains("panicked at")
}

fn is_failure_or_diag_line(line: &str) -> bool {
    line.starts_with("error:")
        || line.starts_with("error[")
        || line.starts_with("warning:")
        || line.starts_with("--> ")
        || line.starts_with("Diff in ")
        || line.starts_with("[FEHLER]")
        || line.starts_with("FEHLER:")
        || line.starts_with("FAIL ")
        || line.starts_with("FAIL:")
        || line.starts_with("FAILED")
        || line.ends_with("... FAILED")
        || line.contains("panicked at")
        || line.starts_with("AssertionError")
        || line.starts_with("make: ***")
        || line.contains("Traceback (most recent call last)")
        || line.contains("STRICT DRIVER-ISOLATION GATE FAILED")
        || line.contains("verbotene ISA-Instruktion")
}

fn push_unique_line(vec: &mut Vec<String>, line: String) {
    if !vec.contains(&line) {
        vec.push(line);
    }
}

#[allow(clippy::too_many_arguments)]
fn format_gate_report(
    gate: &str,
    crate_filter: Option<&str>,
    target_profile: Option<&str>,
    elapsed_secs: f64,
    passed: bool,
    mode_make: bool,
    diags: &BTreeMap<DiagKey, DiagEntry>,
    totals: &TestTotals,
    failures: &[String],
) -> String {
    let scope = match (crate_filter, target_profile) {
        (Some(c), Some(t)) => format!("{gate} ({c}, {t})"),
        (Some(c), None) => format!("{gate} ({c})"),
        (None, Some(t)) => format!("{gate} ({t})"),
        (None, None) => {
            if gate == "fmt" {
                "cargo fmt --all -- --check".to_string()
            } else {
                format!("make {gate}")
            }
        }
    };

    if passed && diags.is_empty() {
        let extra = if totals.suites > 0 {
            format!(
                ", {} Suites / {} passed / {} failed / {} ignored",
                totals.suites, totals.passed, totals.failed, totals.ignored
            )
        } else {
            String::new()
        };
        return format!("OK: {scope} ({elapsed_secs:.2}s{extra})");
    }

    let mut lines = Vec::new();
    let status = if passed { "WARN" } else { "FAIL" };
    lines.push(format!("{status}: {scope} ({elapsed_secs:.2}s)"));

    if totals.suites > 0 {
        lines.push(format!(
            "Tests: {} Suites, {} passed, {} failed, {} ignored",
            totals.suites, totals.passed, totals.failed, totals.ignored
        ));
    }

    if !diags.is_empty() {
        lines.push(format!("Diagnosen (dedupliziert: {}):", diags.len()));
        for (key, entry) in diags.iter().take(80) {
            let code_part = if key.code.is_empty() {
                String::new()
            } else {
                format!("[{}]", key.code)
            };
            let seen_in: Vec<&str> = entry.targets.iter().map(String::as_str).collect();
            let target_suffix = if seen_in.len() > 1 {
                format!(" (seen in {})", seen_in.join(", "))
            } else if seen_in.len() == 1 {
                format!(" ({})", seen_in[0])
            } else {
                String::new()
            };
            lines.push(format!(
                "  {}{} @ {}: {}{}",
                key.level, code_part, key.span, key.message, target_suffix
            ));
        }
        if diags.len() > 80 {
            lines.push(format!(
                "  ... ({} weitere Diagnosen gekürzt)",
                diags.len() - 80
            ));
        }
    }

    if !failures.is_empty() {
        let heading = if mode_make {
            "Komprimierte Gate-Meldungen:"
        } else {
            "Zusätzliche Fehlerzeilen:"
        };
        lines.push(heading.to_string());
        for line in failures.iter().take(60) {
            lines.push(format!("  {line}"));
        }
        if failures.len() > 60 {
            lines.push(format!(
                "  ... ({} weitere Zeilen gekürzt)",
                failures.len() - 60
            ));
        }
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_identical_diagnostics_across_four_kernel_targets() {
        let sample = r#"{"reason":"compiler-message","message":{"level":"error","code":{"code":"E0308"},"message":"mismatched types","spans":[{"file_name":"crates/kernel/src/main.rs","line_start":42,"column_start":5,"is_primary":true}]}}"#;
        let mut diags = BTreeMap::new();
        let mut totals = TestTotals::default();
        let mut others = Vec::new();
        for tgt in ["a1181", "a1278", "a1425", "a1502"] {
            parse_cargo_json_output(tgt, sample, "", &mut diags, &mut totals, &mut others);
        }
        assert_eq!(diags.len(), 1);
        let report = format_gate_report(
            "check",
            Some("ferrum-kernel"),
            None,
            0.42,
            false,
            false,
            &diags,
            &totals,
            &others,
        );
        assert!(report.contains("seen in a1181, a1278, a1425, a1502"));
        assert!(report.contains("error[E0308] @ crates/kernel/src/main.rs:42:5: mismatched types"));
    }

    #[test]
    fn deduplicates_repeated_warnings() {
        let sample = concat!(
            r#"{"reason":"compiler-message","message":{"level":"warning","code":{"code":"dead_code"},"message":"unused fn foo","spans":[{"file_name":"src/lib.rs","line_start":10,"column_start":4,"is_primary":true}]}}"#,
            "\n",
            r#"{"reason":"compiler-message","message":{"level":"warning","code":{"code":"dead_code"},"message":"unused fn foo","spans":[{"file_name":"src/lib.rs","line_start":10,"column_start":4,"is_primary":true}]}}"#,
            "\n",
            r#"{"reason":"compiler-message","message":{"level":"warning","code":null,"message":"1 warning emitted","spans":[]}}"#,
        );
        let mut diags = BTreeMap::new();
        let mut totals = TestTotals::default();
        let mut others = Vec::new();
        parse_cargo_json_output(
            "host:ferrum-uabi",
            sample,
            "",
            &mut diags,
            &mut totals,
            &mut others,
        );
        assert_eq!(diags.len(), 1);
    }

    #[test]
    fn compresses_make_test_failure_including_python_output() {
        let stdout = "\
running 3 tests
test foo::bar ... ok
test foo::baz ... FAILED
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out
Traceback (most recent call last):
  File \"scripts/test_build_fgf_fonts.py\", line 14, in <module>
AssertionError: glyph count mismatch
";
        let mut failures = Vec::new();
        compress_non_json_lines("make test", stdout, "", &mut failures);
        let mut totals = TestTotals::default();
        collect_test_summaries(stdout, &mut totals);
        assert_eq!(totals.suites, 2);
        assert_eq!(totals.passed, 13);
        assert_eq!(totals.failed, 1);

        let report = format_gate_report(
            "test",
            None,
            None,
            1.25,
            false,
            true,
            &BTreeMap::new(),
            &totals,
            &failures,
        );
        assert!(report.contains("FAIL: make test"));
        assert!(report.contains("test foo::baz ... FAILED"));
        assert!(report.contains("AssertionError: glyph count mismatch"));
        assert!(!report.contains("test foo::bar ... ok"));
    }

    #[test]
    fn runtime_nightly_path_prepends_only_once() {
        let tmp =
            std::env::temp_dir().join(format!("ferrum_nightly_path_test_{}", std::process::id()));
        let triple = host_triple_guess();
        let bin = tmp.join(format!(".rustup/toolchains/nightly-{triple}/bin"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("rustc"), b"").unwrap();

        let base_path = OsString::from("/usr/bin:/bin");
        let updated = build_runtime_nightly_path(Some(tmp.as_os_str()), Some(&base_path)).unwrap();
        let parts: Vec<PathBuf> = std::env::split_paths(&updated).collect();
        assert_eq!(parts[0], bin);

        // Zweiter Aufruf mit bereits enthaltenem Pfad liefert None (keine Duplizierung).
        assert!(build_runtime_nightly_path(Some(tmp.as_os_str()), Some(&updated)).is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
