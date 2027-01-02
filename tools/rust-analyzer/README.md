# `ferrum-rust-analyzer` – Standalone-Rust-AST-MCP-Server

Eigenständiger, synchroner Read-Only-MCP-Server (JSON-RPC 2.0 über `stdin`/`stdout`) für FerrumOS auf Basis
von `tree-sitter` und `tree-sitter-rust`. Er portiert den bisherigen Python-Server
`scripts/mcp-rust-analyzer.py` funktions- und ausgabeparitätisch nach Rust.

## Architektur & Isolation

- **Workspace-Isolation:** Eigenes Manifest `tools/rust-analyzer/Cargo.toml` mit leerem `[workspace]` und
  `publish = false`. Das Bare-Metal-Root-`Cargo.toml`, Root-`Cargo.lock` und `rust-toolchain.toml` bleiben
  vollständig unberührt.
- **Lizenzen & Abhängigkeiten:** Ausschließlich `MIT OR Apache-2.0`-/`MIT`-kompatible Crates (`serde`,
  `serde_json`, `toml`, `tree-sitter`, `tree-sitter-rust`) ohne `tokio`.
- **Protokoll & Caching:** Line-delimited JSON-RPC 2.0 strikt auf `stdout` (Diagnosemeldungen nur auf
  `stderr`) mit `mtime`- und größenbasiertem In-Process-AST-Cache sowie `workspace_root`-Unterstützung für
  Git-Worktrees (`.worktrees/<name>`).

## Bauen, Testen & Selbsttest

```bash
# Beide Standalone-MCP-Server im Release-Profil bauen (ferrum-build-elf + ferrum-rust-analyzer)
make mcp-tools

# Einzel-Build, Unit-Tests und Clippy für tools/rust-analyzer
cargo test --manifest-path tools/rust-analyzer/Cargo.toml
cargo clippy --manifest-path tools/rust-analyzer/Cargo.toml -- -D warnings
cargo build --release --manifest-path tools/rust-analyzer/Cargo.toml

# Realer stdio-Handshake-Selbsttest (alle 6 Tools gegen synthetische Fixtures & Repo)
./tools/rust-analyzer/target/release/ferrum-rust-analyzer --self-test
```

## Werkzeuge (6 Read-Only-Tools)

| Tool | Zweck | Wichtige Parameter |
|---|---|---|
| `rust_workspace_map` | Übersicht aller Crates, Schichten, internen `ferrum-*`-Dependencies und Top-3-LOC-Hotspots | `workspace_root?` |
| `rust_file_outline` | Struktur-Skelett einer `.rs`-Datei (Signaturen, `#[cfg]`/`#[repr]`, Zeilenbereiche ohne Bodies) | `path`, `include_private?`, `workspace_root?` |
| `rust_find_symbol` | Symboldefinitionen über alle Crates und `#[cfg]`-Zweige | `query`, `kind?`, `crate_filter?`, `exact?`, `max_results?`, `workspace_root?` |
| `rust_read_symbol` | Liest exakt ein Rust-Item inkl. Doc-Kommentaren und Attributen | `path`, `symbol`, `impl_type?`, `max_lines?`, `workspace_root?` |
| `rust_find_usages` | Iterativer, AST-gefilterter Referenz-Scan ohne Kommentare/Strings mit Funktionskontext | `symbol`, `crate_filter?`, `max_results?`, `workspace_root?` |
| `rust_ferrum_audit` | Ferrum-Invarianten-Scanner (`>800 LOC`, `#[repr(C*)]`, `unsafe fn`, `global_asm!`/`asm!`, `alloc_zeroed`, `static mut`) | `scope?`, `workspace_root?` |

Alle Werkzeuge akzeptieren optional `workspace_root`, um gezielt Dateien in isolierten Git-Worktrees
(`.worktrees/<name>`) statt im Haupt-Checkout zu analysieren. Ohne `--workspace` ermittelt der Server das
FerrumOS-Repository relativ zu seinem eigenen Binary-Pfad.

## Einbindung in `mcp_config.json` (Antigravity CLI)

Nach `make mcp-tools` wird das Release-Binary direkt in `~/.gemini/antigravity-cli/mcp_config.json` (und
synchron in `~/.gemini/config/mcp_config.json`) registriert. `<pfad-zum-repo>` durch den absoluten lokalen
Repository-Pfad ersetzen:

```json
{
  "mcpServers": {
    "rust-analyzer": {
      "command": "<pfad-zum-repo>/tools/rust-analyzer/target/release/ferrum-rust-analyzer",
      "args": ["--workspace", "<pfad-zum-repo>"]
    }
  }
}
```

Anschließend in der CLI einmal `/mcp` ausführen (oder die Session neu starten), um die neue Konfiguration zu
laden.

> **Übergang von `scripts/mcp-rust-analyzer.py`:** Das bisherige Python-Skript bleibt vorerst als Fallback im
> Repository, bis alle lokalen `mcp_config.json`-Einträge auf das Rust-Binary umgestellt sind.
