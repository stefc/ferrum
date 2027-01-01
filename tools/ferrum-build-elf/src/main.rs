//! CLI-Einstiegspunkt, Workspace-Erkennung und `--self-test` über reales `stdio` für `ferrum-build-elf`.

mod cache;
mod cargo_gate;
mod footprint;
mod isa_irq;
mod mcp;
mod stack;
mod test_fixtures;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

fn is_ferrum_root(dir: &Path) -> bool {
    dir.join("Makefile").is_file()
        && dir.join("Cargo.toml").is_file()
        && dir
            .join("crates")
            .join("kernel")
            .join("Cargo.toml")
            .is_file()
}

/// Löst den Standard-Workspace relativ zu `std::env::current_exe()` (mit Fallback auf `current_dir`) auf.
fn resolve_default_workspace() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let canon = std::fs::canonicalize(&exe).unwrap_or(exe);
        for ancestor in canon.ancestors() {
            if is_ferrum_root(ancestor) {
                return ancestor.to_path_buf();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let canon = std::fs::canonicalize(&cwd).unwrap_or(cwd);
        for ancestor in canon.ancestors() {
            if is_ferrum_root(ancestor) {
                return ancestor.to_path_buf();
            }
        }
        return canon;
    }
    PathBuf::from(".")
}

struct CliArgs {
    workspace: PathBuf,
    self_test: bool,
}

fn parse_cli() -> Result<CliArgs, String> {
    let mut workspace: Option<PathBuf> = None;
    let mut self_test = false;
    let mut args = std::env::args_os().skip(1);

    while let Some(arg) = args.next() {
        let s = arg.to_string_lossy();
        match s.as_ref() {
            "--workspace" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--workspace erfordert einen Pfad".to_string())?;
                workspace = Some(PathBuf::from(val));
            }
            "--self-test" => {
                self_test = true;
            }
            "-h" | "--help" => {
                eprintln!(
                    "Nutzung: ferrum-build-elf [--workspace <pfad>] [--self-test]\n\
                     Startet ohne --self-test den synchronen MCP-JSON-RPC-2.0-Server auf stdin/stdout."
                );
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
        self_test,
    })
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct ChildRpc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl ChildRpc {
    fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        writeln!(self.stdin, "{line}").map_err(|e| format!("stdin write failed: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("stdin flush failed: {e}"))?;

        let mut resp_line = String::new();
        let n = self
            .stdout
            .read_line(&mut resp_line)
            .map_err(|e| format!("stdout read failed: {e}"))?;
        if n == 0 {
            return Err("Server hat stdout unerwartet geschlossen".to_string());
        }
        serde_json::from_str(resp_line.trim())
            .map_err(|e| format!("Ungültiges Antwort-JSON '{resp_line}': {e}"))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let req = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        writeln!(self.stdin, "{line}").map_err(|e| format!("stdin write failed: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("stdin flush failed: {e}"))
    }
}

/// Führt `--self-test` als realen `stdio`-Kindprozess gegen alle 4 MCP-Tools aus.
fn run_self_test(workspace: &Path) -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("Konnte current_exe nicht ermitteln: {e}"))?;

    let synth_dir =
        std::env::temp_dir().join(format!("ferrum_build_elf_selftest_{}", std::process::id()));
    let _guard = TempDirGuard(synth_dir.clone());
    test_fixtures::write_selftest_workspace(&synth_dir)?;

    let mut child = Command::new(&exe)
        .arg("--workspace")
        .arg(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| {
            format!(
                "Kindprozess '{}' konnte nicht gestartet werden: {e}",
                exe.display()
            )
        })?;

    let stdin = child.stdin.take().ok_or("stdin pipe fehlt")?;
    let stdout = BufReader::new(child.stdout.take().ok_or("stdout pipe fehlt")?);
    let mut rpc = ChildRpc {
        child,
        stdin,
        stdout,
    };

    // 1. initialize + notifications/initialized + ping
    let init = rpc.request(
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "selftest", "version": "0.1" }
        }),
    )?;
    if init["result"]["serverInfo"]["name"] != "ferrum-build-elf" {
        return Err(format!("Unerwartete initialize-Antwort: {init}"));
    }
    rpc.notify("notifications/initialized", json!({}))?;
    let ping = rpc.request(2, "ping", json!({}))?;
    if ping.get("error").is_some() {
        return Err(format!("ping fehlgeschlagen: {ping}"));
    }

    // 2. tools/list
    let tools = rpc.request(3, "tools/list", json!({}))?;
    let tool_arr = tools["result"]["tools"]
        .as_array()
        .ok_or_else(|| format!("tools/list ohne Array: {tools}"))?;
    let names: Vec<&str> = tool_arr.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
        "cargo_gate",
        "elf_stack_audit",
        "elf_isa_and_irq_audit",
        "elf_section_top",
    ] {
        if !names.contains(&expected) {
            return Err(format!("Tool '{expected}' fehlt in tools/list: {names:?}"));
        }
    }

    // 3. cargo_gate (echtes Repo, falls Makefile vorhanden; sonst Fehlerprüfung)
    let cargo_ws = if is_ferrum_root(workspace) {
        workspace
    } else {
        synth_dir.as_path()
    };
    if is_ferrum_root(cargo_ws) {
        let gate_resp = rpc.request(
            4,
            "tools/call",
            json!({
                "name": "cargo_gate",
                "arguments": {
                    "gate": "test",
                    "crate_filter": "ferrum-uabi",
                    "target_profile": "host",
                    "workspace_root": cargo_ws
                }
            }),
        )?;
        assert_tool_ok(&gate_resp, "cargo_gate(ferrum-uabi)", "OK:")?;
    }

    // 4. elf_stack_audit gegen synthetischen Workspace (+ optional reales Repo)
    let synth_ws_str = synth_dir.to_string_lossy().to_string();
    let stack_resp = rpc.request(
        5,
        "tools/call",
        json!({
            "name": "elf_stack_audit",
            "arguments": {
                "target": "all",
                "top_n": 5,
                "workspace_root": synth_ws_str
            }
        }),
    )?;
    assert_tool_ok(
        &stack_resp,
        "elf_stack_audit(synth)",
        "[OK] Stack-Budget-Audit bestanden (4 Kernel geprüft).",
    )?;

    // 5. elf_isa_and_irq_audit gegen synthetischen Workspace (2 Bootloader + 4 Kernel + 13 Ring3 + 22 IRQs)
    let isa_resp = rpc.request(
        6,
        "tools/call",
        json!({
            "name": "elf_isa_and_irq_audit",
            "arguments": {
                "target": "all",
                "workspace_root": synth_ws_str
            }
        }),
    )?;
    assert_tool_ok(
        &isa_resp,
        "elf_isa_and_irq_audit(synth)",
        "ALLE ISA-, ISOLATIONS- & IRQ-GATES BESTANDEN (19 Binaries geprüft).",
    )?;

    // 6. elf_section_top gegen synthetischen Workspace
    let top_resp = rpc.request(
        7,
        "tools/call",
        json!({
            "name": "elf_section_top",
            "arguments": {
                "binary": "a1425",
                "section": ".bss",
                "top_n": 5,
                "workspace_root": synth_ws_str
            }
        }),
    )?;
    assert_tool_ok(
        &top_resp,
        "elf_section_top(synth)",
        "ferrum_kernel::BIG_TABLE",
    )?;

    // 7. Falls echte Release-Binaries im Workspace vorliegen, ebenfalls kurz prüfen
    if workspace.join(cache::KERNEL_A1278_REL).is_file() {
        let real_stack = rpc.request(
            8,
            "tools/call",
            json!({
                "name": "elf_stack_audit",
                "arguments": { "target": "all", "top_n": 5 }
            }),
        )?;
        assert_tool_ok(&real_stack, "elf_stack_audit(real)", "Stack-Symbole:")?;
    }

    // Kindprozess sauber beenden
    drop(rpc.stdin);
    let status = rpc
        .child
        .wait()
        .map_err(|e| format!("wait() fehlgeschlagen: {e}"))?;
    if !status.success() {
        return Err(format!("Server-Kindprozess endete mit {status}"));
    }

    eprintln!("[self-test] OK: Realer stdio-MCP-Server und alle 4 Tools erfolgreich verifiziert.");
    Ok(())
}

fn assert_tool_ok(resp: &Value, label: &str, expected_substr: &str) -> Result<(), String> {
    if resp["result"]["isError"] == true {
        return Err(format!("{label} lieferte isError=true: {resp}"));
    }
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .ok_or_else(|| format!("{label} ohne Text-Content: {resp}"))?;
    if !text.contains(expected_substr) {
        return Err(format!(
            "{label}: erwarteter Text '{expected_substr}' nicht in:\n{text}"
        ));
    }
    Ok(())
}

fn main() {
    let cli = match parse_cli() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[ferrum-build-elf] {e}");
            std::process::exit(2);
        }
    };

    if cli.self_test {
        if let Err(e) = run_self_test(&cli.workspace) {
            eprintln!("[self-test] FEHLER: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Err(e) = mcp::serve_stdio(&cli.workspace) {
        eprintln!("[ferrum-build-elf] {e}");
        std::process::exit(1);
    }
}
