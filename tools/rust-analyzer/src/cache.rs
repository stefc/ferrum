//! `mtime`- und größenbasierter In-Process-AST-Cache auf Basis von `tree-sitter-rust`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use tree_sitter::{Parser, Tree};

/// Geparste Rust-Quelldatei inklusive Zeilen-Index und `tree-sitter`-Syntaxbaum.
pub struct ParsedFile {
    pub mtime_ns: u128,
    pub len: u64,
    pub source: Vec<u8>,
    pub lines: Vec<String>,
    pub tree: Tree,
}

/// Synchroner AST-Cache für den Single-Thread-`stdio`-Server.
pub struct AstCache {
    parser: RefCell<Parser>,
    entries: RefCell<HashMap<PathBuf, Arc<ParsedFile>>>,
}

impl AstCache {
    /// Erzeugt einen neuen AST-Cache mit initialisiertem `tree-sitter-rust`-Parser.
    pub fn new() -> Result<Self, String> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .map_err(|e| format!("tree-sitter-rust Sprachinitialisierung fehlgeschlagen: {e}"))?;
        Ok(Self {
            parser: RefCell::new(parser),
            entries: RefCell::new(HashMap::new()),
        })
    }

    /// Parst `path` oder liefert bei unveränderter `mtime` und Dateigröße den Cache-Eintrag.
    pub fn parse_file(&self, path: &Path) -> Result<Arc<ParsedFile>, String> {
        let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let meta = fs::metadata(&resolved)
            .map_err(|e| format!("Konnte Metadaten für '{}' nicht lesen: {e}", path.display()))?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let len = meta.len();

        if let Some(cached) = self.entries.borrow().get(&resolved) {
            if cached.mtime_ns == mtime_ns && cached.len == len {
                return Ok(Arc::clone(cached));
            }
        }

        let source = fs::read(&resolved)
            .map_err(|e| format!("Konnte Datei '{}' nicht lesen: {e}", path.display()))?;
        let text = String::from_utf8_lossy(&source);
        let lines: Vec<String> = text.lines().map(str::to_string).collect();

        let tree = self
            .parser
            .borrow_mut()
            .parse(&source, None)
            .ok_or_else(|| format!("tree-sitter konnte '{}' nicht parsen", path.display()))?;

        let parsed = Arc::new(ParsedFile {
            mtime_ns,
            len,
            source,
            lines,
            tree,
        });
        self.entries
            .borrow_mut()
            .insert(resolved, Arc::clone(&parsed));
        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::TempDirGuard;

    #[test]
    fn ast_cache_hits_and_invalidates_on_change() {
        let dir = std::env::temp_dir().join(format!("ferrum_ra_cache_{}", std::process::id()));
        let _guard = TempDirGuard::new(dir.clone());
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.rs");
        fs::write(&file, "pub fn alpha() {}\n").unwrap();

        let cache = AstCache::new().unwrap();
        let first = cache.parse_file(&file).unwrap();
        let second = cache.parse_file(&file).unwrap();
        assert!(Arc::ptr_eq(&first, &second), "Cache-Hit erwartet");

        // Größenänderung invalidiert den Cache sofort ohne Wartezeit auf mtime-Granularität.
        fs::write(&file, "pub fn alpha() {}\npub fn beta() {}\n").unwrap();
        let third = cache.parse_file(&file).unwrap();
        assert!(!Arc::ptr_eq(&first, &third), "Cache-Invalidierung erwartet");
        assert_eq!(third.lines.len(), 2);
    }
}
