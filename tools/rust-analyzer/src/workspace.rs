//! Workspace-Auflösung, `.rs`-Dateisammlung und Crate-Metadaten aus `Cargo.toml`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Verzeichnisse, die bei der rekursiven Suche nach `.rs`-Dateien ignoriert werden.
pub const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".worktrees",
    "target",
    "dist",
    "node_modules",
    "__pycache__",
];

/// Beschreibt ein Crate im FerrumOS-Cargo-Workspace.
#[derive(Debug, Clone)]
pub struct WorkspaceCrate {
    pub name: String,
    pub path: String,
    pub layer: &'static str,
    pub deps: Vec<String>,
    pub loc: usize,
    pub largest: Vec<(usize, String)>,
}

/// Prüft, ob `dir` wie das Root-Verzeichnis eines FerrumOS-Workspaces aussieht.
pub fn is_ferrum_root(dir: &Path) -> bool {
    dir.join("Makefile").is_file()
        && dir.join("Cargo.toml").is_file()
        && dir
            .join("crates")
            .join("kernel")
            .join("Cargo.toml")
            .is_file()
}

/// Löst den Standard-Workspace relativ zu `current_exe()` (mit Fallback auf `current_dir()`) auf.
pub fn resolve_default_workspace() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let canon = fs::canonicalize(&exe).unwrap_or(exe);
        for ancestor in canon.ancestors() {
            if is_ferrum_root(ancestor) {
                return ancestor.to_path_buf();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let canon = fs::canonicalize(&cwd).unwrap_or(cwd);
        for ancestor in canon.ancestors() {
            if is_ferrum_root(ancestor) {
                return ancestor.to_path_buf();
            }
        }
        return canon;
    }
    PathBuf::from(".")
}

/// Löst ein optionales `workspace_root`-Argument gegen den Standard-Workspace auf.
pub fn resolve_workspace(default_workspace: &Path, workspace_root: Option<&str>) -> PathBuf {
    let Some(raw) = workspace_root.map(str::trim).filter(|s| !s.is_empty()) else {
        return fs::canonicalize(default_workspace)
            .unwrap_or_else(|_| default_workspace.to_path_buf());
    };

    let expanded = expand_tilde(raw);
    fs::canonicalize(&expanded).unwrap_or(expanded)
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

/// Gibt `path` relativ zu `root` im POSIX-Format (`/`-getrennt) zurück.
pub fn safe_rel(path: &Path, root: &Path) -> String {
    let canon_path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if let Ok(rel) = canon_path.strip_prefix(&canon_root) {
        return to_posix(rel);
    }
    if let Ok(rel) = path.strip_prefix(root) {
        return to_posix(rel);
    }
    to_posix(path)
}

fn to_posix(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.is_empty() {
        ".".to_string()
    } else {
        s
    }
}

/// Sammelt alle `.rs`-Dateien unter `base` deterministisch sortiert (ohne `IGNORED_DIRS`).
pub fn iter_rs_files(base: &Path) -> Vec<PathBuf> {
    if base.is_file() {
        if base.extension().and_then(|e| e.to_str()) == Some("rs") {
            return vec![base.to_path_buf()];
        }
        return Vec::new();
    }
    if !base.exists() {
        return Vec::new();
    }

    let mut results = Vec::new();
    collect_rs_files_rec(base, &mut results);
    results
}

fn collect_rs_files_rec(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
    let mut files: Vec<(String, PathBuf)> = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if !IGNORED_DIRS.contains(&name.as_str()) {
                subdirs.push((name, path));
            }
        } else if ft.is_file() && name.ends_with(".rs") {
            files.push((name, path));
        }
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    subdirs.sort_by(|a, b| a.0.cmp(&b.0));

    for (_, f) in files {
        out.push(f);
    }
    for (_, sub) in subdirs {
        collect_rs_files_rec(&sub, out);
    }
}

/// Löst einen optionalen Crate- oder Pfad-Filter relativ zu `root` auf.
pub fn crate_dir_filter(root: &Path, crate_filter: Option<&str>) -> PathBuf {
    let Some(filter) = crate_filter.map(str::trim).filter(|s| !s.is_empty()) else {
        let crates_dir = root.join("crates");
        return if crates_dir.is_dir() {
            crates_dir
        } else {
            root.to_path_buf()
        };
    };

    let candidate = root.join(filter);
    if candidate.exists() {
        return candidate;
    }
    let in_crates = root.join("crates").join(filter);
    if in_crates.exists() {
        return in_crates;
    }
    let short = filter.strip_prefix("ferrum-").unwrap_or(filter);
    let in_crates_short = root.join("crates").join(short);
    if in_crates_short.exists() {
        return in_crates_short;
    }
    candidate
}

/// Lädt alle Workspace-Members aus `root/Cargo.toml` inklusive Layer, internen Dependencies und LOC.
pub fn load_workspace_crates(root: &Path) -> Result<Vec<WorkspaceCrate>, String> {
    let manifest = root.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(Vec::new());
    }

    let manifest_text = fs::read_to_string(&manifest)
        .map_err(|e| format!("Fehler beim Lesen von '{}': {e}", manifest.display()))?;
    let data: toml::Value = toml::from_str(&manifest_text)
        .map_err(|e| format!("Fehler beim Parsen von '{}': {e}", manifest.display()))?;

    let Some(members) = data
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(toml::Value::as_array)
    else {
        return Ok(Vec::new());
    };

    let mut crates = Vec::new();
    for member in members {
        let Some(rel) = member.as_str() else {
            continue;
        };
        let crate_dir = root.join(rel);
        let cargo_toml = crate_dir.join("Cargo.toml");
        if !cargo_toml.is_file() {
            continue;
        }
        let ctext = fs::read_to_string(&cargo_toml)
            .map_err(|e| format!("Fehler beim Lesen von '{}': {e}", cargo_toml.display()))?;
        let cdata: toml::Value = toml::from_str(&ctext)
            .map_err(|e| format!("Fehler beim Parsen von '{}': {e}", cargo_toml.display()))?;

        let fallback_name = Path::new(rel)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(rel);
        let name = cdata
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(toml::Value::as_str)
            .unwrap_or(fallback_name)
            .to_string();

        let mut deps = BTreeSet::new();
        for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(table) = cdata.get(section).and_then(toml::Value::as_table) {
                for dep_name in table.keys() {
                    if dep_name.starts_with("ferrum-") {
                        deps.insert(dep_name.clone());
                    }
                }
            }
        }

        let layer = classify_layer(&name);
        let rs_files = iter_rs_files(&crate_dir);
        let mut total_loc = 0usize;
        let mut largest: Vec<(usize, String)> = Vec::new();
        for rs in rs_files {
            let bytes = fs::read(&rs).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            let loc = text.lines().count();
            total_loc += loc;
            largest.push((loc, safe_rel(&rs, root)));
        }
        largest.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        largest.truncate(3);

        crates.push(WorkspaceCrate {
            name,
            path: rel.to_string(),
            layer,
            deps: deps.into_iter().collect(),
            loc: total_loc,
            largest,
        });
    }

    Ok(crates)
}

fn classify_layer(name: &str) -> &'static str {
    if name == "ferrum-boot" {
        "boot"
    } else if name == "ferrum-kernel" {
        "kernel"
    } else if name.ends_with("-drv") || name == "ferrum-vfs-server" {
        "ring3-drv"
    } else if name.ends_with("utils") || name == "ferrum-install-util" {
        "ring3-util"
    } else if name.starts_with("ferrum-hal") {
        "hal"
    } else {
        "shared"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{write_selftest_workspace, TempDirGuard};

    #[test]
    fn crate_dir_filter_resolves_short_and_prefixed_names() {
        let dir = std::env::temp_dir().join(format!("ferrum_ra_ws_filter_{}", std::process::id()));
        let _guard = TempDirGuard::new(dir.clone());
        write_selftest_workspace(&dir).unwrap();

        assert_eq!(crate_dir_filter(&dir, None), dir.join("crates"));
        assert_eq!(
            crate_dir_filter(&dir, Some("crates/kernel")),
            dir.join("crates/kernel")
        );
        assert_eq!(
            crate_dir_filter(&dir, Some("kernel")),
            dir.join("crates/kernel")
        );
        assert_eq!(
            crate_dir_filter(&dir, Some("ferrum-kernel")),
            dir.join("crates/kernel")
        );
        assert_eq!(
            crate_dir_filter(&dir, Some("ferrum-hal-demo")),
            dir.join("crates/hal-demo")
        );
    }

    #[test]
    fn iter_rs_files_skips_ignored_dirs_and_sorts() {
        let dir = std::env::temp_dir().join(format!("ferrum_ra_ws_iter_{}", std::process::id()));
        let _guard = TempDirGuard::new(dir.clone());
        write_selftest_workspace(&dir).unwrap();
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::write(dir.join("target/debug/ignored.rs"), "fn nope() {}\n").unwrap();

        let files = iter_rs_files(&dir);
        let rels: Vec<String> = files.iter().map(|p| safe_rel(p, &dir)).collect();
        assert!(!rels.iter().any(|r| r.contains("target/")));
        assert!(rels.iter().any(|r| r == "crates/kernel/src/lib.rs"));
        assert!(rels.iter().any(|r| r == "crates/hal-demo/src/lib.rs"));
    }
}
