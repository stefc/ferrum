//! Gemeinsame Bibliothek für den MCP-Server `ferrum-build-elf` und das CLI-Gate `check-isa-gates`.

pub mod cache;
pub mod cargo_gate;
pub mod footprint;
pub mod isa_irq;
pub mod mcp;
pub mod stack;
pub mod test_fixtures;

use std::path::{Path, PathBuf};

/// Prüft, ob `dir` das Root-Verzeichnis eines FerrumOS-Checkouts oder -Worktrees ist.
pub fn is_ferrum_root(dir: &Path) -> bool {
    dir.join("Makefile").is_file()
        && dir.join("Cargo.toml").is_file()
        && dir
            .join("crates")
            .join("kernel")
            .join("Cargo.toml")
            .is_file()
}

/// Löst den Standard-Workspace relativ zu `std::env::current_exe()` (mit Fallback auf `current_dir`) auf.
pub fn resolve_default_workspace() -> PathBuf {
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
