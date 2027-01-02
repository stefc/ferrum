---
name: ferrum-mcp-dev
description: >-
  Use this skill when designing, implementing, testing, or registering local stdio MCP
  servers for FerrumOS (e.g., Rust AST/docs analyzers or standalone Rust tools under
  `tools/<name>/`): covers workspace isolation, `mcp 2.x` (`MCPServer`) vs. pure JSON-RPC
  in Rust, `uv` sandbox caching, `workspace_root` support for git worktrees, `mcp_config.json`
  registration in Antigravity CLI, and mandatory `--self-test` verification.
---

# FerrumOS MCP-Server-Entwicklung & Registrierung (`ferrum-mcp-dev`)

Runbook zum Bauen, Testen und Anbinden lokaler `stdio`-MCP-Server im FerrumOS-Ökosystem.

**Modellwahl (Routine):** Für `--self-test`-Läufe und `mcp_config.json`-Pflege genügt **`Gemini Helium
(Low)`**; neue MCP-Server-Architektur oder komplexe Rust-Parser mit einem stärkeren Modell umsetzen.

## 1. Implementierungswahl: Standalone Rust vs. Python (`uv`)

- **Standalone Rust (`tools/<name>/`)** für performance-, AST- oder binärkritische Server (z. B.
  `tools/ferrum-build-elf/` für ELF-/PE-Analyse & `cargo`-Wrapper sowie `tools/rust-analyzer/` für den
  Read-Only-Rust-AST-Server auf Basis von `tree-sitter-rust`, gemeinsam baubar über `make mcp-tools`):
  - Eigenes Manifest `tools/<name>/Cargo.toml` mit leerem **`[workspace]`** anlegen (trennt den Host-Build
    strikt vom Bare-Metal-Root-`Cargo.toml`, Root-`Cargo.lock` und `rust-toolchain.toml`).
  - Nur **`MIT OR Apache-2.0`**-kompatible Crates verwenden; synchrones `serde_json`-JSON-RPC über
    `stdin`/`stdout` genügt ohne schweren `tokio`-Baum.
  - `/tools/*/target/` in `.gitignore` eintragen.
- **Python (`scripts/mcp-*.py`)** für schnelle Prototypen oder Übergangs-Fallbacks über `uv run --quiet`
  *(z. B. `scripts/mcp-rust-analyzer.py` bis zur vollständigen Umstellung aller lokalen `mcp_config.json` auf
  `tools/rust-analyzer/target/release/ferrum-rust-analyzer`)*:
  - **`mcp 2.x`-Kompatibilität:** `uv` lädt aktuell `mcp 2.x`, in dem `mcp.server.fastmcp.FastMCP` entfernt
    wurde. Immer kompatibel importieren:
    ```python
    try:
        from mcp.server.mcpserver import MCPServer
    except ImportError:
        from mcp.server.fastmcp import FastMCP as MCPServer
    ```
  - **Sandbox-Cache:** Beim erstmaligen `uv run --with ...` einmalig `BypassSandbox: true` nutzen, um
    Wheels in `~/.cache/uv` zu laden; danach laufen Server und `--self-test` komplett offline in der
    Standard-Sandbox.

## 2. Protokoll-, Pfad- & Worktree-Regeln

- **`stdout` rein halten:** Ausschließlich MCP-JSON-RPC-2.0 auf `stdout`; sämtliche Logs/Diagnosen nach
  `stderr`.
- **Keine lokalen Benutzerpfade im Repo:** Niemals absolute Benutzer-Home-Pfade oder Datei-URIs in `scripts/`
  oder `tools/` hartcodieren. Default-Workspace relativ zum Skript/Binary auflösen und optional `--workspace`
  sowie einen `workspace_root`-Parameter je Tool für `.worktrees/<name>` unterstützen.
- **Subagenten mit MCP:** Für rein lesende Subagenten mit MCP-Zugriff `define_subagent` mit
  `EnableWriteTools: false` und `EnableMCPTools: true` nutzen (der eingebaute Typ `research` hat keinen
  MCP-Zugriff).

## 3. Registrierung (`agy` CLI) & Verifikation

1. **Direkte `mcp_config.json` statt Plugin-Bundle:** In `agy` CLI werden Plugin-MCP-Server ohne separaten
   App-Login beim Reload übersprungen (`rpcs_plugin_auth.go`). Lokale `stdio`-Server daher direkt in
   `~/.gemini/antigravity-cli/mcp_config.json` (und synchron in `~/.gemini/config/mcp_config.json`)
   eintragen.
2. **Pflicht-Selbsttest (`--self-test`):** Jeden MCP-Server mit einem `--self-test`-Modus ausliefern, der
   den Server real über `stdio` startet und `initialize`, `tools/list` sowie zentrale `tools/call`-Pfade
   verifiziert (Rust: zusätzlich `cargo test`, `cargo clippy -- -D warnings`, `cargo build --release`).
3. **Aktivierung:** Da Agenten MCP-Server nicht selbst initialisieren können, den Nutzer nach der
   Änderung bitten, einmal `/mcp` im CLI auszuführen (oder die Session neu zu starten).
