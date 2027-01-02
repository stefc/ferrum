//! Synchroner Line-delimited JSON-RPC-2.0-MCP-Server auf `stdin`/`stdout`.

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{json, Value};

use crate::cache::BinaryCache;
use crate::cargo_gate::{run_cargo_gate, CargoGateParams};
use crate::footprint::{run_section_top, SectionTopParams};
use crate::isa_irq::{run_isa_and_irq_audit, IsaIrqAuditParams};
use crate::stack::{run_stack_audit, StackAuditParams};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Startet die synchrone JSON-RPC-2.0-Schleife über `stdin`/`stdout`.
/// Alle Diagnosemeldungen gehen strikt nach `stderr`.
pub fn serve_stdio(default_workspace: &Path) -> Result<(), String> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let cache = BinaryCache::new();

    for line_res in stdin.lock().lines() {
        let line = line_res.map_err(|e| format!("Fehler beim Lesen von stdin: {e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let resp_opt = handle_jsonrpc_line(trimmed, default_workspace, &cache);
        if let Some(resp) = resp_opt {
            let serialized = serde_json::to_string(&resp)
                .map_err(|e| format!("JSON-Serialisierung fehlgeschlagen: {e}"))?;
            writeln!(out, "{serialized}")
                .map_err(|e| format!("Fehler beim Schreiben auf stdout: {e}"))?;
            out.flush()
                .map_err(|e| format!("Flush auf stdout fehlgeschlagen: {e}"))?;
        }
    }

    Ok(())
}

/// Verarbeitet genau eine JSON-RPC-2.0-Zeile; liefert `None` für Notifications ohne `id`.
pub fn handle_jsonrpc_line(
    raw: &str,
    default_workspace: &Path,
    cache: &BinaryCache,
) -> Option<Value> {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[ferrum-build-elf] Parse error: {e}");
            return Some(jsonrpc_error(
                Value::Null,
                -32700,
                &format!("Parse error: {e}"),
            ));
        }
    };

    let Some(obj) = req.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };

    let id = obj.get("id").cloned();
    let method = match obj.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => {
            return id.map(|i| jsonrpc_error(i, -32600, "Invalid Request: missing method"));
        }
    };
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications (ohne `id`) beantworten wir laut JSON-RPC 2.0 nicht.
    let Some(req_id) = id else {
        if method != "notifications/initialized" && method != "notifications/cancelled" {
            eprintln!("[ferrum-build-elf] Ignored notification: {method}");
        }
        return None;
    };

    match method {
        "initialize" => Some(handle_initialize(req_id, &params)),
        "ping" => Some(jsonrpc_ok(req_id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(req_id, json!({ "tools": tool_definitions() }))),
        "tools/call" => Some(handle_tools_call(req_id, &params, default_workspace, cache)),
        _ => Some(jsonrpc_error(
            req_id,
            -32601,
            &format!("Method not found: {method}"),
        )),
    }
}

fn handle_initialize(id: Value, params: &Value) -> Value {
    let client_ver = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("2024-11-05");
    let chosen = if SUPPORTED_PROTOCOL_VERSIONS.contains(&client_ver) {
        client_ver
    } else {
        "2024-11-05"
    };

    jsonrpc_ok(
        id,
        json!({
            "protocolVersion": chosen,
            "capabilities": {
                "tools": {
                    "listChanged": false
                }
            },
            "serverInfo": {
                "name": "ferrum-build-elf",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
    )
}

fn handle_tools_call(
    id: Value,
    params: &Value,
    default_workspace: &Path,
    cache: &BinaryCache,
) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_ok(
            id,
            tool_error_result("Fehlender Parameter 'name' in tools/call"),
        );
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let outcome = match name {
        "cargo_gate" => serde_json::from_value::<CargoGateParams>(args)
            .map_err(|e| format!("Ungültige Argumente für cargo_gate: {e}"))
            .and_then(|p| run_cargo_gate(default_workspace, p)),
        "elf_stack_audit" => serde_json::from_value::<StackAuditParams>(args)
            .map_err(|e| format!("Ungültige Argumente für elf_stack_audit: {e}"))
            .and_then(|p| run_stack_audit(default_workspace, cache, p)),
        "elf_isa_and_irq_audit" => serde_json::from_value::<IsaIrqAuditParams>(args)
            .map_err(|e| format!("Ungültige Argumente für elf_isa_and_irq_audit: {e}"))
            .and_then(|p| run_isa_and_irq_audit(default_workspace, cache, p)),
        "elf_section_top" => serde_json::from_value::<SectionTopParams>(args)
            .map_err(|e| format!("Ungültige Argumente für elf_section_top: {e}"))
            .and_then(|p| run_section_top(default_workspace, cache, p)),
        unknown => Err(format!("Unbekanntes Tool '{unknown}'")),
    };

    match outcome {
        Ok((text, _passed)) => jsonrpc_ok(
            id,
            json!({
                "content": [{ "type": "text", "text": text }],
                "isError": false
            }),
        ),
        Err(err_msg) => jsonrpc_ok(id, tool_error_result(&err_msg)),
    }
}

fn tool_error_result(msg: &str) -> Value {
    let payload = json!({ "error": msg }).to_string();
    json!({
        "content": [{ "type": "text", "text": payload }],
        "isError": true
    })
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "cargo_gate",
            "description": "Führt FerrumOS Cargo- oder Makefile-Gates mit automatischem Nightly-PATH, JSON-Diagnose-Deduplizierung über Targets und kompakter Statusausgabe aus.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "gate": {
                        "type": "string",
                        "enum": [
                            "fmt",
                            "check",
                            "test",
                            "clippy",
                            "kernels-release",
                            "esp-release",
                            "image-release",
                            "stack-check",
                            "driver-isolation-check",
                            "isa-check"
                        ],
                        "description": "Auszuführendes Build-/Prüf-Gate."
                    },
                    "crate_filter": {
                        "type": "string",
                        "description": "Optionales Einzel-Crate für gezielte JSON-Läufe (z. B. 'ferrum-uabi' oder 'ferrum-kernel')."
                    },
                    "target_profile": {
                        "type": "string",
                        "enum": ["host", "a1181", "a1278", "a1425", "a1502", "uefi64", "uefi32", "ring3"],
                        "description": "Optionales Zielprofil für gezielte Cargo-Läufe."
                    },
                    "workspace_root": {
                        "type": "string",
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                },
                "required": ["gate"]
            }
        },
        {
            "name": "elf_stack_audit",
            "description": "In-Process-Stack-Budget- und statische Call-Chain-Analyse (16-KiB-Stack, 4-KiB-Guard-Page, <=2048 B/Fn, kernel_main <=1536 B) für a1181, a1278, a1425 und a1502.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "enum": ["all", "a1181", "a1278", "a1425", "a1502"],
                        "description": "Zu prüfender Release-Kernel (Standard: 'all')."
                    },
                    "top_n": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Anzahl angezeigter Top-Stack-Frames (Standard: 12)."
                    },
                    "fn_filter": {
                        "type": "string",
                        "description": "Optionaler Teilstring-Filter für Funktionsnamen (demangled oder raw)."
                    },
                    "workspace_root": {
                        "type": "string",
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                }
            }
        },
        {
            "name": "elf_isa_and_irq_audit",
            "description": "Prüft BOOTIA32.EFI, BOOTX64.EFI, alle 4 Kernel (inkl. a1425) und alle 13 Ring-3-ELFs per iced-x86 auf ISA-Grenzen (Core2/Ivy/Broadwell), Treiber-Isolation (5 Crates) und alle 22 Zero-SIMD-IRQ-Fastpaths.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Zielauswahl: 'all' (Standard), 'a1181', 'a1278', 'a1425', 'a1502', 'bootia32', 'bootx64', 'ring3' oder Binary-Pfad."
                    },
                    "workspace_root": {
                        "type": "string",
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    },
                    "require_all": {
                        "type": "boolean",
                        "description": "Erzwingt bei target='all' Existenz von kernel.a1425 sowie aller 13 benannten Ring-3-ELFs (Standard: false)."
                    }
                }
            }
        },
        {
            "name": "elf_section_top",
            "description": "Aggregiert .text/.rodata/.data/.bss-Größen und liefert das Top-N-Symbol-Footprint-Ranking (demangled) für Kernel-ELFs, Ring-3-ELFs und PE32/PE32+-Bootloader.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "binary": {
                        "type": "string",
                        "description": "Binary-Alias ('a1278', 'a1181', 'a1425', 'a1502', 'bootx64', 'bootia32', '*.elf') oder Pfad (Standard: 'a1278')."
                    },
                    "section": {
                        "type": "string",
                        "description": "Optionaler Sektionsfilter (z. B. '.bss', '.rodata', '.text', '.data')."
                    },
                    "top_n": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximale Anzahl Symbole im Ranking (Standard: 15)."
                    },
                    "symbol_filter": {
                        "type": "string",
                        "description": "Optionaler Teilstring-Filter für Symbolnamen."
                    },
                    "workspace_root": {
                        "type": "string",
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonrpc_handles_initialize_notifications_and_unknown_methods() {
        let ws = Path::new(".");
        let cache = BinaryCache::new();

        let init = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "ferrum-build-elf");

        // Notification darf keine Antwort erzeugen
        assert!(handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            ws,
            &cache,
        )
        .is_none());

        let list = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 4);

        let missing = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"unknown/method"}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(missing["error"]["code"], -32601);

        let bad_tool = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(bad_tool["result"]["isError"], true);
    }
}
