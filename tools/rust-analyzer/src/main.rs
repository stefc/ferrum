//! CLI-Einstiegspunkt, Workspace-Erkennung und `--self-test` über reales `stdio`
//! für `ferrum-rust-analyzer`.

mod ast;
mod cache;
mod mcp;
mod test_fixtures;
mod tools;
mod workspace;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

use crate::test_fixtures::{write_selftest_workspace, TempDirGuard};
use crate::workspace::{is_ferrum_root, resolve_default_workspace};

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
                    "Nutzung: ferrum-rust-analyzer [--workspace <pfad>] [--self-test]\n\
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

/// Führt `--self-test` als realen `stdio`-Kindprozess gegen alle 6 MCP-Tools aus.
fn run_self_test(workspace: &Path) -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("Konnte current_exe nicht ermitteln: {e}"))?;

    let synth_dir = std::env::temp_dir().join(format!(
        "ferrum_rust_analyzer_selftest_{}",
        std::process::id()
    ));
    let _guard = TempDirGuard::new(synth_dir.clone());
    write_selftest_workspace(&synth_dir)?;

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
    if init["result"]["serverInfo"]["name"] != "ferrum-rust-analyzer" {
        return Err(format!("Unerwartete initialize-Antwort: {init}"));
    }
    rpc.notify("notifications/initialized", json!({}))?;
    let ping = rpc.request(2, "ping", json!({}))?;
    if ping.get("error").is_some() {
        return Err(format!("ping fehlgeschlagen: {ping}"));
    }

    // 2. tools/list — alle 6 Tools müssen registriert sein
    let tools = rpc.request(3, "tools/list", json!({}))?;
    let tool_arr = tools["result"]["tools"]
        .as_array()
        .ok_or_else(|| format!("tools/list ohne Array: {tools}"))?;
    let names: Vec<&str> = tool_arr.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
        "rust_workspace_map",
        "rust_file_outline",
        "rust_find_symbol",
        "rust_read_symbol",
        "rust_find_usages",
        "rust_ferrum_audit",
    ] {
        if !names.contains(&expected) {
            return Err(format!("Tool '{expected}' fehlt in tools/list: {names:?}"));
        }
    }

    // 3. Alle 6 Tools gegen synthetischen Workspace (`workspace_root`) testen
    let synth_ws = synth_dir.to_string_lossy().to_string();

    let s_map = rpc.request(
        4,
        "tools/call",
        json!({
            "name": "rust_workspace_map",
            "arguments": { "workspace_root": synth_ws }
        }),
    )?;
    assert_tool_ok(&s_map, "rust_workspace_map(synth)", "ferrum-kernel")?;

    let s_out = rpc.request(
        5,
        "tools/call",
        json!({
            "name": "rust_file_outline",
            "arguments": {
                "path": "crates/kernel/src/lib.rs",
                "workspace_root": synth_ws
            }
        }),
    )?;
    assert_tool_ok(&s_out, "rust_file_outline(synth)", "DemoBootInfo")?;

    let s_find = rpc.request(
        6,
        "tools/call",
        json!({
            "name": "rust_find_symbol",
            "arguments": {
                "query": "route_irq",
                "exact": true,
                "workspace_root": synth_ws
            }
        }),
    )?;
    assert_tool_ok(&s_find, "rust_find_symbol(synth)", "route_irq")?;

    let s_read = rpc.request(
        7,
        "tools/call",
        json!({
            "name": "rust_read_symbol",
            "arguments": {
                "path": "crates/kernel/src/lib.rs",
                "symbol": "DemoBootInfo",
                "workspace_root": synth_ws
            }
        }),
    )?;
    assert_tool_ok(
        &s_read,
        "rust_read_symbol(synth)",
        "pub struct DemoBootInfo",
    )?;

    let s_use = rpc.request(
        8,
        "tools/call",
        json!({
            "name": "rust_find_usages",
            "arguments": {
                "symbol": "route_irq",
                "workspace_root": synth_ws
            }
        }),
    )?;
    assert_tool_ok(&s_use, "rust_find_usages(synth)", "fn caller")?;

    let s_audit = rpc.request(
        9,
        "tools/call",
        json!({
            "name": "rust_ferrum_audit",
            "arguments": {
                "scope": "crates/kernel",
                "workspace_root": synth_ws
            }
        }),
    )?;
    assert_tool_ok(&s_audit, "rust_ferrum_audit(synth)", "Ferrum-Audit:")?;

    // 4. Falls ein echtes FerrumOS-Repo vorliegt, alle 6 Tools auch real prüfen
    if is_ferrum_root(workspace) {
        let wmap = rpc.request(
            10,
            "tools/call",
            json!({ "name": "rust_workspace_map", "arguments": {} }),
        )?;
        let wmap_text = assert_tool_ok(&wmap, "rust_workspace_map(real)", "ferrum-kernel")?;
        if !wmap_text.contains("ferrum-boot") {
            return Err(format!(
                "ferrum-boot fehlt in rust_workspace_map: {wmap_text}"
            ));
        }

        let splash_path = workspace.join("crates/common/src/splash.rs");
        if splash_path.is_file() {
            let splash_len = std::fs::read(&splash_path).map(|b| b.len()).unwrap_or(1);
            let outline = rpc.request(
                11,
                "tools/call",
                json!({
                    "name": "rust_file_outline",
                    "arguments": { "path": "crates/common/src/splash.rs" }
                }),
            )?;
            let out_text =
                assert_tool_ok(&outline, "rust_file_outline(splash)", "BootScreenRenderer")?;
            let ratio = out_text.len() as f64 / splash_len.max(1) as f64;
            eprintln!(
                "[self-test] OK: splash.rs Outline {} B vs. {} B ({:.1}% Ersparnis)",
                out_text.len(),
                splash_len,
                (1.0 - ratio) * 100.0
            );
        }

        let bootinfo = rpc.request(
            12,
            "tools/call",
            json!({
                "name": "rust_read_symbol",
                "arguments": {
                    "path": "crates/common/src/lib.rs",
                    "symbol": "BootInfo"
                }
            }),
        )?;
        assert_tool_ok(&bootinfo, "rust_read_symbol(BootInfo)", "struct BootInfo")?;

        let tramp = rpc.request(
            13,
            "tools/call",
            json!({
                "name": "rust_file_outline",
                "arguments": { "path": "crates/boot/src/trampoline32.rs" }
            }),
        )?;
        assert_tool_ok(&tramp, "rust_file_outline(trampoline32)", "LOC")?;

        let usages = rpc.request(
            14,
            "tools/call",
            json!({
                "name": "rust_find_usages",
                "arguments": { "symbol": "route_device_irq" }
            }),
        )?;
        assert_tool_ok(
            &usages,
            "rust_find_usages(route_device_irq)",
            "route_device_irq",
        )?;

        let audit = rpc.request(
            15,
            "tools/call",
            json!({
                "name": "rust_ferrum_audit",
                "arguments": { "scope": "crates/kernel" }
            }),
        )?;
        assert_tool_ok(&audit, "rust_ferrum_audit(crates/kernel)", "Ferrum-Audit:")?;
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

    eprintln!("[self-test] OK: Realer stdio-MCP-Server und alle 6 Tools erfolgreich verifiziert.");
    Ok(())
}

fn assert_tool_ok<'a>(
    resp: &'a Value,
    label: &str,
    expected_substr: &str,
) -> Result<&'a str, String> {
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
    Ok(text)
}

fn main() {
    let cli = match parse_cli() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[ferrum-rust-analyzer] {e}");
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
        eprintln!("[ferrum-rust-analyzer] {e}");
        std::process::exit(1);
    }
}
