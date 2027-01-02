//! Synchroner Line-delimited JSON-RPC-2.0-MCP-Server auf `stdin`/`stdout`.

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{json, Value};

use crate::cache::AstCache;
use crate::tools::{
    run_ferrum_audit, run_file_outline, run_find_symbol, run_find_usages, run_read_symbol,
    run_workspace_map, FerrumAuditParams, FileOutlineParams, FindSymbolParams, FindUsagesParams,
    ReadSymbolParams, WorkspaceMapParams,
};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Startet die synchrone JSON-RPC-2.0-Schleife über `stdin`/`stdout`.
/// Alle Diagnosemeldungen gehen strikt nach `stderr`.
pub fn serve_stdio(default_workspace: &Path) -> Result<(), String> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let cache = AstCache::new()?;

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
pub fn handle_jsonrpc_line(raw: &str, default_workspace: &Path, cache: &AstCache) -> Option<Value> {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[ferrum-rust-analyzer] Parse error: {e}");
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
            eprintln!("[ferrum-rust-analyzer] Ignored notification: {method}");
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
                "name": "ferrum-rust-analyzer",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
    )
}

fn handle_tools_call(
    id: Value,
    params: &Value,
    default_workspace: &Path,
    cache: &AstCache,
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
        "rust_workspace_map" => serde_json::from_value::<WorkspaceMapParams>(args)
            .map_err(|e| format!("Ungültige Argumente für rust_workspace_map: {e}"))
            .and_then(|p| run_workspace_map(default_workspace, p)),
        "rust_file_outline" => serde_json::from_value::<FileOutlineParams>(args)
            .map_err(|e| format!("Ungültige Argumente für rust_file_outline: {e}"))
            .and_then(|p| run_file_outline(default_workspace, cache, p)),
        "rust_find_symbol" => serde_json::from_value::<FindSymbolParams>(args)
            .map_err(|e| format!("Ungültige Argumente für rust_find_symbol: {e}"))
            .and_then(|p| run_find_symbol(default_workspace, cache, p)),
        "rust_read_symbol" => serde_json::from_value::<ReadSymbolParams>(args)
            .map_err(|e| format!("Ungültige Argumente für rust_read_symbol: {e}"))
            .and_then(|p| run_read_symbol(default_workspace, cache, p)),
        "rust_find_usages" => serde_json::from_value::<FindUsagesParams>(args)
            .map_err(|e| format!("Ungültige Argumente für rust_find_usages: {e}"))
            .and_then(|p| run_find_usages(default_workspace, cache, p)),
        "rust_ferrum_audit" => serde_json::from_value::<FerrumAuditParams>(args)
            .map_err(|e| format!("Ungültige Argumente für rust_ferrum_audit: {e}"))
            .and_then(|p| run_ferrum_audit(default_workspace, cache, p)),
        unknown => Err(format!("Unbekanntes Tool '{unknown}'")),
    };

    match outcome {
        Ok(text) => jsonrpc_ok(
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
            "name": "rust_workspace_map",
            "description": "Kompakte Übersicht aller Crates, Schichten, internen Dependencies und LOC-Hotspots.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_root": {
                        "type": ["string", "null"],
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                }
            }
        },
        {
            "name": "rust_file_outline",
            "description": "Liefert das Struktur-Skelett einer `.rs`-Datei (Signaturen, #[cfg]/#[repr], Zeilenbereiche ohne Bodies).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relativer oder absoluter Pfad zur `.rs`-Datei."
                    },
                    "include_private": {
                        "type": ["boolean", "null"],
                        "description": "Ob auch private Items ausgegeben werden (Standard: true)."
                    },
                    "workspace_root": {
                        "type": ["string", "null"],
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "rust_find_symbol",
            "description": "Sucht Rust-Symboldefinitionen über alle Crates und #[cfg]-Zweige (ohne Kommentare/Strings).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Gesuchter Symbolname oder Teilstring."
                    },
                    "kind": {
                        "type": ["string", "null"],
                        "description": "Optionaler Item-Typ (fn, struct, enum, union, trait, type, const, static, mod, macro, impl)."
                    },
                    "crate_filter": {
                        "type": ["string", "null"],
                        "description": "Optionaler Crate-Name oder Unterverzeichnis-Filter (z. B. 'ferrum-kernel' oder 'crates/boot')."
                    },
                    "exact": {
                        "type": ["boolean", "null"],
                        "description": "Exakter Namensvergleich statt Teilstring-Suche (Standard: false)."
                    },
                    "max_results": {
                        "type": ["integer", "null"],
                        "minimum": 1,
                        "description": "Maximale Anzahl Treffer (Standard: 40)."
                    },
                    "workspace_root": {
                        "type": ["string", "null"],
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                },
                "required": ["query"]
            }
        },
        {
            "name": "rust_read_symbol",
            "description": "Liest exakt ein Rust-Item (inkl. Doc-Kommentar & Attributen) aus einer Datei.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relativer oder absoluter Pfad zur `.rs`-Datei."
                    },
                    "symbol": {
                        "type": "string",
                        "description": "Exakter Name des gesuchten Rust-Items."
                    },
                    "impl_type": {
                        "type": ["string", "null"],
                        "description": "Optionaler Teilstring-Filter für den umgebenden `impl`-Typ."
                    },
                    "max_lines": {
                        "type": ["integer", "null"],
                        "minimum": 1,
                        "description": "Maximale Zeilenzahl vor Kürzung (Standard: 160)."
                    },
                    "workspace_root": {
                        "type": ["string", "null"],
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                },
                "required": ["path", "symbol"]
            }
        },
        {
            "name": "rust_find_usages",
            "description": "AST-gefilterte Referenzsuche (ohne Kommentare/Strings) mit umgebendem Funktionskontext.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": {
                        "type": "string",
                        "description": "Exakter Bezeichner für die Referenzsuche."
                    },
                    "crate_filter": {
                        "type": ["string", "null"],
                        "description": "Optionaler Crate-Name oder Unterverzeichnis-Filter."
                    },
                    "max_results": {
                        "type": ["integer", "null"],
                        "minimum": 1,
                        "description": "Maximale Anzahl Fundstellen (Standard: 50)."
                    },
                    "workspace_root": {
                        "type": ["string", "null"],
                        "description": "Optionaler alternativer Workspace-Pfad (z. B. für Git-Worktrees)."
                    }
                },
                "required": ["symbol"]
            }
        },
        {
            "name": "rust_ferrum_audit",
            "description": "Ferrum-Invarianten-Scanner: >800 LOC, #[repr(C)], unsafe fn, global_asm!, alloc_zeroed, static mut.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": {
                        "type": ["string", "null"],
                        "description": "Optionaler Crate-Name oder Unterverzeichnis-Filter (Standard: 'crates')."
                    },
                    "workspace_root": {
                        "type": ["string", "null"],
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
    fn jsonrpc_handles_initialize_notifications_null_params_and_errors() {
        let ws = Path::new(".");
        let cache = AstCache::new().unwrap();

        let init = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "ferrum-rust-analyzer");

        // Notification darf keine Antwort erzeugen
        assert!(handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            ws,
            &cache,
        )
        .is_none());

        let ping =
            handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#, ws, &cache).unwrap();
        assert!(ping.get("error").is_none());

        let list = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 6);

        let missing = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"unknown/method"}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(missing["error"]["code"], -32601);

        let bad_json = handle_jsonrpc_line("{not-json", ws, &cache).unwrap();
        assert_eq!(bad_json["error"]["code"], -32700);

        let bad_tool = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(bad_tool["result"]["isError"], true);

        // Explizites `null` für optionale Parameter muss sauber akzeptiert werden.
        let null_args = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"rust_file_outline","arguments":{"path":"nicht-da.rs","include_private":null,"workspace_root":null}}}"#,
            ws,
            &cache,
        )
        .unwrap();
        assert_eq!(null_args["result"]["isError"], false);
    }
}
