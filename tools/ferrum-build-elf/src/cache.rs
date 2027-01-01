//! In-Memory-Cache für geparste ELF64- und PE32/PE32+-Binaries sowie Pfadauflösung.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::footprint::FootprintData;
use crate::isa_irq::{BinaryAuditResult, IsaRule};
use crate::stack::KernelStackData;

/// Kanonische Ziel-Pfade relativ zum FerrumOS-Workspace-Root.
pub const KERNEL_A1181_REL: &str = "target/x86_64-unknown-none-core2/release/ferrum-kernel";
pub const KERNEL_A1278_REL: &str = "target/x86_64-unknown-none-ivy/release/ferrum-kernel";
pub const KERNEL_A1425_REL: &str =
    "target/kernel-a1425/x86_64-unknown-none-ivy/release/ferrum-kernel";
pub const KERNEL_A1502_REL: &str = "target/x86_64-unknown-none-broadwell/release/ferrum-kernel";
pub const BOOTIA32_REL: &str = "target/ferrumOs.efi32";
pub const BOOTX64_REL: &str = "target/ferrumOs.efi64";
pub const USERUTILS_DIR_REL: &str = "target/userutils";
pub const DRIVERS_DIR_REL: &str = "target/drivers";

/// Schlüssel aus Dateipfad und Änderungszeitstempel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub path: PathBuf,
    pub modified: SystemTime,
}

#[cfg(test)]
#[derive(Debug, Default, Clone)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub invalidations: u64,
    pub entries: usize,
}

#[derive(Debug, Clone)]
struct CachedFileRecord {
    key: CacheKey,
    file_len: u64,
    stack: Option<Arc<KernelStackData>>,
    footprint: Option<Arc<FootprintData>>,
    isa_audits: HashMap<IsaRule, Arc<BinaryAuditResult>>,
}

/// Thread-sicherer In-Memory-Cache mit `(PathBuf, SystemTime)`-Schlüssel und
/// automatischer Invalidierung bei Zeitstempel- oder Dateigrößenänderung.
#[derive(Debug, Default)]
pub struct BinaryCache {
    inner: Mutex<CacheState>,
}

#[derive(Debug, Default)]
struct CacheState {
    by_path: HashMap<PathBuf, CachedFileRecord>,
    hits: u64,
    misses: u64,
    invalidations: u64,
}

impl BinaryCache {
    /// Erstellt einen leeren Binary-Cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Liefert Cache-Statistiken für Tests und Diagnose.
    #[cfg(test)]
    pub fn stats(&self) -> CacheStats {
        let guard = self.inner.lock().expect("BinaryCache-Mutex vergiftet");
        CacheStats {
            hits: guard.hits,
            misses: guard.misses,
            invalidations: guard.invalidations,
            entries: guard.by_path.len(),
        }
    }

    /// Liefert den aktuellen Cache-Schlüssel zu einem Pfad, falls vorhanden.
    #[cfg(test)]
    pub fn current_key(&self, path: &Path) -> Option<CacheKey> {
        let norm = normalize_cache_path(path);
        let guard = self.inner.lock().expect("BinaryCache-Mutex vergiftet");
        guard.by_path.get(&norm).map(|rec| rec.key.clone())
    }

    /// Liest oder parst Stack-Daten für ein Kernel-ELF mit Cache-Invalidierung.
    pub fn get_or_parse_stack<F>(
        &self,
        path: &Path,
        parser: F,
    ) -> Result<Arc<KernelStackData>, String>
    where
        F: FnOnce(&[u8]) -> Result<KernelStackData, String>,
    {
        self.get_or_parse_slot(
            path,
            |rec| rec.stack.clone(),
            |rec, val| rec.stack = Some(val),
            parser,
        )
    }

    /// Liest oder parst Section-/Symbol-Footprints für ein ELF/PE-Binary mit Cache-Invalidierung.
    pub fn get_or_parse_footprint<F>(
        &self,
        path: &Path,
        parser: F,
    ) -> Result<Arc<FootprintData>, String>
    where
        F: FnOnce(&[u8]) -> Result<FootprintData, String>,
    {
        self.get_or_parse_slot(
            path,
            |rec| rec.footprint.clone(),
            |rec, val| rec.footprint = Some(val),
            parser,
        )
    }

    /// Liest oder parst ISA-/Treiber-Isolations-/IRQ-Audit-Daten für ein Binary mit Cache-Invalidierung.
    pub fn get_or_parse_isa_audit<F>(
        &self,
        path: &Path,
        rule: IsaRule,
        parser: F,
    ) -> Result<Arc<BinaryAuditResult>, String>
    where
        F: FnOnce(&[u8]) -> Result<BinaryAuditResult, String>,
    {
        self.get_or_parse_slot(
            path,
            |rec| rec.isa_audits.get(&rule).cloned(),
            |rec, val| {
                rec.isa_audits.insert(rule, val);
            },
            parser,
        )
    }

    fn get_or_parse_slot<T, Get, Set, F>(
        &self,
        path: &Path,
        get: Get,
        set: Set,
        parser: F,
    ) -> Result<Arc<T>, String>
    where
        Get: Fn(&CachedFileRecord) -> Option<Arc<T>>,
        Set: FnOnce(&mut CachedFileRecord, Arc<T>),
        F: FnOnce(&[u8]) -> Result<T, String>,
    {
        let (norm, modified, file_len) = read_file_stamp(path)?;
        {
            let mut guard = self.inner.lock().expect("BinaryCache-Mutex vergiftet");
            let state = &mut *guard;
            let hit = match state.by_path.get(&norm) {
                Some(rec) if rec.key.modified == modified && rec.file_len == file_len => get(rec),
                Some(_) => {
                    state.invalidations += 1;
                    state.by_path.remove(&norm);
                    None
                }
                None => None,
            };
            if let Some(cached) = hit {
                state.hits += 1;
                return Ok(cached);
            }
            state.misses += 1;
        }

        let bytes = std::fs::read(&norm)
            .map_err(|e| format!("Konnte Binary '{}' nicht lesen: {e}", norm.display()))?;
        let actual_len = bytes.len() as u64;
        let parsed = Arc::new(parser(&bytes)?);

        let mut guard = self.inner.lock().expect("BinaryCache-Mutex vergiftet");
        let state = &mut *guard;
        let rec = ensure_record(
            &mut state.by_path,
            norm,
            modified,
            actual_len,
            &mut state.invalidations,
        );
        set(rec, Arc::clone(&parsed));
        Ok(parsed)
    }
}

fn ensure_record<'a>(
    by_path: &'a mut HashMap<PathBuf, CachedFileRecord>,
    norm: PathBuf,
    modified: SystemTime,
    file_len: u64,
    invalidations: &mut u64,
) -> &'a mut CachedFileRecord {
    let stale = by_path
        .get(&norm)
        .is_some_and(|rec| rec.key.modified != modified || rec.file_len != file_len);
    if stale {
        *invalidations += 1;
        by_path.remove(&norm);
    }
    by_path
        .entry(norm.clone())
        .or_insert_with(|| CachedFileRecord {
            key: CacheKey {
                path: norm,
                modified,
            },
            file_len,
            stack: None,
            footprint: None,
            isa_audits: HashMap::new(),
        })
}

fn normalize_cache_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn read_file_stamp(path: &Path) -> Result<(PathBuf, SystemTime, u64), String> {
    let norm = normalize_cache_path(path);
    let meta = std::fs::metadata(&norm)
        .map_err(|e| format!("Metadaten für '{}' nicht lesbar: {e}", norm.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "Pfad '{}' ist keine reguläre Datei",
            norm.display()
        ));
    }
    let modified = meta
        .modified()
        .map_err(|e| format!("mtime für '{}' nicht lesbar: {e}", norm.display()))?;
    Ok((norm, modified, meta.len()))
}

/// Demangelt ein Rust-Symbol kompakt (ohne Trailing-Hash) für Lesbarkeit.
pub fn demangle_symbol(raw: &str) -> String {
    let d = rustc_demangle::demangle(raw);
    format!("{d:#}")
}

/// Löst einen optionalen `workspace_root`-Parameter gegen den Standard-Workspace auf.
pub fn resolve_workspace(
    default_workspace: &Path,
    workspace_root: Option<&str>,
) -> Result<PathBuf, String> {
    let candidate = match workspace_root.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let p = Path::new(raw);
            if p.is_relative() {
                default_workspace.join(p)
            } else {
                p.to_path_buf()
            }
        }
        None => default_workspace.to_path_buf(),
    };
    if !candidate.exists() || !candidate.is_dir() {
        return Err(format!(
            "Workspace-Verzeichnis existiert nicht: {}",
            candidate.display()
        ));
    }
    Ok(std::fs::canonicalize(&candidate).unwrap_or(candidate))
}

/// Löst einen Binary-Alias (`a1181`, `a1278`, `a1425`, `a1502`, `bootia32`, `bootx64`, `*.elf`)
/// oder einen expliziten Pfad relativ zum Workspace auf.
pub fn resolve_binary_alias(workspace: &Path, spec: &str) -> PathBuf {
    let trimmed = spec.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "a1181" | "kernel.a1181" | "core2" => workspace.join(KERNEL_A1181_REL),
        "a1278" | "kernel.a1278" | "ivy" => workspace.join(KERNEL_A1278_REL),
        "a1425" | "kernel.a1425" => workspace.join(KERNEL_A1425_REL),
        "a1502" | "kernel.a1502" | "broadwell" => workspace.join(KERNEL_A1502_REL),
        "bootia32" | "bootia32.efi" | "efi32" => workspace.join(BOOTIA32_REL),
        "bootx64" | "bootx64.efi" | "efi64" => workspace.join(BOOTX64_REL),
        _ => {
            let direct = Path::new(trimmed);
            if direct.is_absolute() {
                return direct.to_path_buf();
            }
            let ws_rel = workspace.join(direct);
            if ws_rel.is_file() {
                return ws_rel;
            }
            let user_cand = workspace.join(USERUTILS_DIR_REL).join(trimmed);
            if user_cand.is_file() {
                return user_cand;
            }
            let drv_cand = workspace.join(DRIVERS_DIR_REL).join(trimmed);
            if drv_cand.is_file() {
                return drv_cand;
            }
            ws_rel
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    #[test]
    fn cache_invalidates_on_length_and_mtime_change() {
        let dir = std::env::temp_dir().join(format!(
            "ferrum_build_elf_cache_test_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.bin");
        std::fs::write(&file, b"abcd").unwrap();

        let cache = BinaryCache::new();
        let f1 = cache
            .get_or_parse_footprint(&file, |bytes| {
                Ok(FootprintData {
                    format_label: format!("len={}", bytes.len()),
                    file_size: bytes.len() as u64,
                    stripped_sections: false,
                    sections: Vec::new(),
                    symbols: Vec::new(),
                })
            })
            .unwrap();
        assert_eq!(f1.file_size, 4);
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().hits, 0);
        assert_eq!(cache.stats().entries, 1);

        // Zweiter Zugriff ohne Änderung: Cache-Treffer.
        let f2 = cache
            .get_or_parse_footprint(&file, |_| panic!("darf nicht neu parsen"))
            .unwrap();
        assert_eq!(f2.file_size, 4);
        assert_eq!(cache.stats().hits, 1);

        // Längenänderung invalidiert sofort, selbst bei gleichem Sekunden-Timestamp.
        {
            let mut fh = std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&file)
                .unwrap();
            fh.write_all(b"abcdef").unwrap();
        }
        let f3 = cache
            .get_or_parse_footprint(&file, |bytes| {
                Ok(FootprintData {
                    format_label: format!("len={}", bytes.len()),
                    file_size: bytes.len() as u64,
                    stripped_sections: false,
                    sections: Vec::new(),
                    symbols: Vec::new(),
                })
            })
            .unwrap();
        assert_eq!(f3.file_size, 6);
        assert_eq!(cache.stats().invalidations, 1);

        // Timestamp-Änderung bei identischer Länge invalidiert ebenfalls.
        let prev_key = cache.current_key(&file).unwrap();
        let bumped = prev_key.modified + Duration::from_secs(5);
        let fh = std::fs::File::options().write(true).open(&file).unwrap();
        fh.set_modified(bumped).unwrap();
        drop(fh);

        let _f4 = cache
            .get_or_parse_footprint(&file, |bytes| {
                Ok(FootprintData {
                    format_label: format!("len={}", bytes.len()),
                    file_size: bytes.len() as u64,
                    stripped_sections: false,
                    sections: Vec::new(),
                    symbols: Vec::new(),
                })
            })
            .unwrap();
        assert_eq!(cache.stats().invalidations, 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
