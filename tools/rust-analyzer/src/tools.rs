//! Implementierung der sechs Read-Only-Rust-AST-MCP-Werkzeuge mit Ausgabeparität zu
//! `scripts/mcp-rust-analyzer.py`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use tree_sitter::Node;

use crate::ast::{
    collapse_ws, enclosing_label, extract_name, is_public, item_kind, leading_attrs_and_docs,
    node_text, signature_line, truncate_chars,
};
use crate::cache::{AstCache, ParsedFile};
use crate::workspace::{
    crate_dir_filter, iter_rs_files, load_workspace_crates, resolve_workspace, safe_rel,
};

#[derive(Debug, Default, Deserialize)]
pub struct WorkspaceMapParams {
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FileOutlineParams {
    pub path: String,
    #[serde(default)]
    pub include_private: Option<bool>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FindSymbolParams {
    pub query: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub crate_filter: Option<String>,
    #[serde(default)]
    pub exact: Option<bool>,
    #[serde(default)]
    pub max_results: Option<usize>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ReadSymbolParams {
    pub path: String,
    pub symbol: String,
    #[serde(default)]
    pub impl_type: Option<String>,
    #[serde(default)]
    pub max_lines: Option<usize>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FindUsagesParams {
    pub symbol: String,
    #[serde(default)]
    pub crate_filter: Option<String>,
    #[serde(default)]
    pub max_results: Option<usize>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct FerrumAuditParams {
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

/// Kompakte Übersicht aller Crates, Schichten, internen Dependencies und LOC-Hotspots.
pub fn run_workspace_map(
    default_workspace: &Path,
    params: WorkspaceMapParams,
) -> Result<String, String> {
    let root = resolve_workspace(default_workspace, params.workspace_root.as_deref());
    let crates = load_workspace_crates(&root)?;
    if crates.is_empty() {
        return Ok(format!(
            "Keine Workspace-Crates in {} gefunden.",
            root.join("Cargo.toml").display()
        ));
    }

    let total_loc: usize = crates.iter().map(|c| c.loc).sum();
    let ws_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    let mut lines = vec![format!(
        "Workspace: {ws_name} ({} Crates, {total_loc} LOC)",
        crates.len()
    )];

    for layer in ["boot", "kernel", "hal", "shared", "ring3-drv", "ring3-util"] {
        let group: Vec<_> = crates.iter().filter(|c| c.layer == layer).collect();
        if group.is_empty() {
            continue;
        }
        lines.push(format!("\n[{layer}]"));
        for c in group {
            let deps = if c.deps.is_empty() {
                "-".to_string()
            } else {
                c.deps
                    .iter()
                    .map(|d| d.strip_prefix("ferrum-").unwrap_or(d.as_str()))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            let top = c
                .largest
                .iter()
                .map(|(n, p)| {
                    let fname = Path::new(p)
                        .file_name()
                        .and_then(|f| f.to_str())
                        .unwrap_or(p.as_str());
                    format!("{fname}:{n}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!(
                "- {} ({}, {} LOC) deps=[{deps}] top=[{top}]",
                c.name, c.path, c.loc
            ));
        }
    }

    Ok(lines.join("\n"))
}

/// Liefert das Struktur-Skelett einer `.rs`-Datei (Signaturen, `#[cfg]`/`#[repr]`, Zeilenbereiche ohne Bodies).
pub fn run_file_outline(
    default_workspace: &Path,
    cache: &AstCache,
    params: FileOutlineParams,
) -> Result<String, String> {
    let root = resolve_workspace(default_workspace, params.workspace_root.as_deref());
    let include_private = params.include_private.unwrap_or(true);
    let target = resolve_target_file(&root, &params.path);
    if !target.is_file() {
        return Ok(format!("Datei nicht gefunden: {}", params.path));
    }

    let parsed = cache.parse_file(&target)?;
    let rel = safe_rel(&target, &root);
    let mut out = vec![format!("{rel} ({} LOC)", parsed.lines.len())];

    walk_outline(
        &parsed,
        parsed.tree.root_node(),
        0,
        include_private,
        &mut out,
    );
    Ok(out.join("\n"))
}

fn walk_outline(
    parsed: &ParsedFile,
    node: Node<'_>,
    indent: usize,
    include_private: bool,
    out: &mut Vec<String>,
) {
    let prefix = "  ".repeat(indent);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let Some(kind) = item_kind(child.kind()) else {
            continue;
        };
        if !include_private && !matches!(kind, "impl" | "mod") && !is_public(parsed, child) {
            continue;
        }
        let (attrs, start_line) = leading_attrs_and_docs(parsed, child);
        let end_line = child.end_position().row + 1;
        let attr_str = if attrs.is_empty() {
            String::new()
        } else {
            format!(" {}", attrs.join(" "))
        };
        let sig = signature_line(parsed, child);
        out.push(format!(
            "{prefix}[L{start_line}-L{end_line}]{attr_str} {sig}"
        ));

        match kind {
            "struct" => {
                if let Some(body) = child.child_by_field_name("body") {
                    if body.kind() == "field_declaration_list" {
                        let mut fcur = body.walk();
                        for field in body.children(&mut fcur) {
                            if field.kind() == "field_declaration" {
                                let f_text = collapse_ws(&node_text(parsed, field));
                                let f_clean = f_text.trim().trim_end_matches(',');
                                out.push(format!("{prefix}  . {f_clean}"));
                            }
                        }
                    }
                }
            }
            "enum" => {
                if let Some(body) = child.child_by_field_name("body") {
                    let mut variants = Vec::new();
                    let mut vcur = body.walk();
                    for v in body.children(&mut vcur) {
                        if v.kind() == "enum_variant" {
                            let v_name = extract_name(parsed, v);
                            if !v_name.is_empty() {
                                variants.push(v_name);
                            }
                        }
                    }
                    if !variants.is_empty() {
                        let shown_count = variants.len().min(20);
                        let mut shown = variants[..shown_count].join(", ");
                        if variants.len() > 20 {
                            shown.push_str(&format!(", ... (+{})", variants.len() - 20));
                        }
                        out.push(format!("{prefix}  variants: {shown}"));
                    }
                }
            }
            "impl" | "trait" | "mod" => {
                if let Some(body) = child.child_by_field_name("body") {
                    walk_outline(parsed, body, indent + 1, include_private, out);
                }
            }
            _ => {}
        }
    }
}

/// Sucht Rust-Symboldefinitionen über alle Crates und `#[cfg]`-Zweige (ohne Kommentare/Strings).
pub fn run_find_symbol(
    default_workspace: &Path,
    cache: &AstCache,
    params: FindSymbolParams,
) -> Result<String, String> {
    let root = resolve_workspace(default_workspace, params.workspace_root.as_deref());
    let search_base = crate_dir_filter(&root, params.crate_filter.as_deref());
    let exact = params.exact.unwrap_or(false);
    let max_results = params.max_results.unwrap_or(40);
    let q_low = params.query.to_lowercase();
    let kind_filter = params.kind.as_deref().filter(|s| !s.is_empty());

    let mut hits = Vec::new();

    for rs in iter_rs_files(&search_base) {
        if hits.len() >= max_results {
            break;
        }
        let parsed = cache.parse_file(&rs)?;
        let rel = safe_rel(&rs, &root);
        visit_find_symbol(
            &parsed,
            &rel,
            parsed.tree.root_node(),
            None,
            &params.query,
            &q_low,
            exact,
            kind_filter,
            max_results,
            &mut hits,
        );
    }

    if hits.is_empty() {
        return Ok(format!(
            "Keine Definitionen fuer '{}' gefunden (Basis: {}).",
            params.query,
            safe_rel(&search_base, &root)
        ));
    }

    let plus = if hits.len() >= max_results { "+" } else { "" };
    let header = format!("Treffer fuer '{}' ({}{}):", params.query, hits.len(), plus);
    let mut out = Vec::with_capacity(hits.len() + 1);
    out.push(header);
    out.extend(hits);
    Ok(out.join("\n"))
}

#[allow(clippy::too_many_arguments)]
fn visit_find_symbol(
    parsed: &ParsedFile,
    rel: &str,
    node: Node<'_>,
    impl_ctx: Option<&str>,
    query: &str,
    q_low: &str,
    exact: bool,
    kind_filter: Option<&str>,
    max_results: usize,
    hits: &mut Vec<String>,
) {
    if hits.len() >= max_results {
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if hits.len() >= max_results {
            return;
        }
        let Some(k) = item_kind(child.kind()) else {
            continue;
        };
        let name = extract_name(parsed, child);
        let is_match = if exact {
            name == query
        } else {
            name.to_lowercase().contains(q_low)
        };
        if is_match && kind_filter.is_none_or(|kf| kf == k) {
            let (attrs, start_line) = leading_attrs_and_docs(parsed, child);
            let end_line = child.end_position().row + 1;
            let attr_str = if attrs.is_empty() {
                String::new()
            } else {
                format!(" {}", attrs.join(" "))
            };
            let ctx_str = match impl_ctx {
                Some(ctx) => format!(" [in impl {ctx}]"),
                None => String::new(),
            };
            let sig = signature_line(parsed, child);
            hits.push(format!(
                "{rel}:L{start_line}-L{end_line} ({k}){ctx_str}{attr_str} {sig}"
            ));
        }
        if matches!(k, "impl" | "trait" | "mod") {
            if let Some(body) = child.child_by_field_name("body") {
                let next_ctx = if k == "impl" {
                    Some(name.as_str())
                } else {
                    impl_ctx
                };
                visit_find_symbol(
                    parsed,
                    rel,
                    body,
                    next_ctx,
                    query,
                    q_low,
                    exact,
                    kind_filter,
                    max_results,
                    hits,
                );
            }
        }
    }
}

/// Liest exakt ein Rust-Item (inkl. Doc-Kommentar & Attributen) aus einer Datei.
pub fn run_read_symbol(
    default_workspace: &Path,
    cache: &AstCache,
    params: ReadSymbolParams,
) -> Result<String, String> {
    let root = resolve_workspace(default_workspace, params.workspace_root.as_deref());
    let max_lines = params.max_lines.unwrap_or(160).max(1);
    let target = resolve_target_file(&root, &params.path);
    if !target.is_file() {
        return Ok(format!("Datei nicht gefunden: {}", params.path));
    }

    let parsed = cache.parse_file(&target)?;
    let rel = safe_rel(&target, &root);
    let mut matches: Vec<(usize, usize, &'static str)> = Vec::new();
    let impl_filter = params.impl_type.as_deref().filter(|s| !s.is_empty());

    visit_read_symbol(
        &parsed,
        parsed.tree.root_node(),
        None,
        &params.symbol,
        impl_filter,
        &mut matches,
    );

    let Some(&(start_line, end_line, kind)) = matches.first() else {
        return Ok(format!(
            "Symbol '{}' nicht gefunden in {rel}.",
            params.symbol
        ));
    };

    let clamped_end = end_line.min(parsed.lines.len());
    let slice_end = clamped_end.min(start_line + max_lines - 1);
    let header = format!("{rel}:L{start_line}-L{end_line} ({kind} {})", params.symbol);

    let mut out = vec![header];
    for ln in start_line..=slice_end {
        if let Some(line) = parsed.lines.get(ln - 1) {
            out.push(format!("{ln:>4}: {line}"));
        }
    }
    if slice_end < clamped_end {
        out.push(format!(
            "... ({} weitere Zeilen abgeschnitten; max_lines={max_lines})",
            clamped_end - slice_end
        ));
    }
    Ok(out.join("\n"))
}

fn visit_read_symbol(
    parsed: &ParsedFile,
    node: Node<'_>,
    cur_impl: Option<&str>,
    symbol: &str,
    impl_type: Option<&str>,
    matches: &mut Vec<(usize, usize, &'static str)>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let Some(k) = item_kind(child.kind()) else {
            continue;
        };
        let name = extract_name(parsed, child);
        let impl_ok = match impl_type {
            Some(wanted) => cur_impl.is_some_and(|c| c.contains(wanted)),
            None => true,
        };
        if name == symbol && impl_ok {
            let (_, start_line) = leading_attrs_and_docs(parsed, child);
            let end_line = child.end_position().row + 1;
            matches.push((start_line, end_line, k));
        }
        if matches!(k, "impl" | "trait" | "mod") {
            if let Some(body) = child.child_by_field_name("body") {
                let next_impl = if k == "impl" {
                    Some(name.as_str())
                } else {
                    cur_impl
                };
                visit_read_symbol(parsed, body, next_impl, symbol, impl_type, matches);
            }
        }
    }
}

/// AST-gefilterte Referenzsuche (ohne Kommentare/Strings) mit umgebendem Funktionskontext.
pub fn run_find_usages(
    default_workspace: &Path,
    cache: &AstCache,
    params: FindUsagesParams,
) -> Result<String, String> {
    let root = resolve_workspace(default_workspace, params.workspace_root.as_deref());
    let search_base = crate_dir_filter(&root, params.crate_filter.as_deref());
    let max_results = params.max_results.unwrap_or(50);
    let target_bytes = params.symbol.as_bytes();

    let mut hits: Vec<String> = Vec::new();
    let mut seen_lines: HashSet<(String, usize)> = HashSet::new();

    for rs in iter_rs_files(&search_base) {
        if hits.len() >= max_results {
            break;
        }
        // Schneller Text-Vorfilter vermeidet unnötiges Parsen von Dateien ohne Vorkommen.
        let Ok(raw_bytes) = fs::read(&rs) else {
            continue;
        };
        let raw_text = String::from_utf8_lossy(&raw_bytes);
        if !raw_text.contains(&params.symbol) {
            continue;
        }

        let parsed = cache.parse_file(&rs)?;
        let rel = safe_rel(&rs, &root);

        // Iterativer AST-Walk ohne Rekursion (sicher gegen Stack-Overflow bei tiefen Ausdrücken).
        let mut stack = vec![parsed.tree.root_node()];
        while let Some(cur) = stack.pop() {
            if hits.len() >= max_results {
                break;
            }
            let kind = cur.kind();
            if matches!(kind, "identifier" | "type_identifier" | "field_identifier") {
                if &parsed.source[cur.start_byte()..cur.end_byte()] == target_bytes {
                    let line_no = cur.start_position().row + 1;
                    let key = (rel.clone(), line_no);
                    if seen_lines.insert(key) {
                        let ctx = enclosing_label(&parsed, cur);
                        let raw_line = parsed
                            .lines
                            .get(line_no.saturating_sub(1))
                            .map(String::as_str)
                            .unwrap_or("")
                            .trim();
                        let snippet = truncate_chars(raw_line, 120);
                        hits.push(format!("{rel}:{line_no} [{ctx}] {snippet}"));
                    }
                }
                continue;
            }
            if matches!(
                kind,
                "line_comment" | "block_comment" | "string_literal" | "raw_string_literal"
            ) {
                continue;
            }
            let count = cur.child_count();
            for i in (0..count).rev() {
                if let Some(ch) = cur.child(i) {
                    stack.push(ch);
                }
            }
        }
    }

    if hits.is_empty() {
        return Ok(format!(
            "Keine Verwendungen fuer '{}' gefunden.",
            params.symbol
        ));
    }

    let plus = if hits.len() >= max_results { "+" } else { "" };
    let header = format!(
        "Verwendungen von '{}' ({}{}):",
        params.symbol,
        hits.len(),
        plus
    );
    let mut out = Vec::with_capacity(hits.len() + 1);
    out.push(header);
    out.extend(hits);
    Ok(out.join("\n"))
}

/// Ferrum-Invarianten-Scanner: >800 LOC, `#[repr(C)]`, `unsafe fn`, `global_asm!`, `alloc_zeroed`, `static mut`.
pub fn run_ferrum_audit(
    default_workspace: &Path,
    cache: &AstCache,
    params: FerrumAuditParams,
) -> Result<String, String> {
    let root = resolve_workspace(default_workspace, params.workspace_root.as_deref());
    let base = crate_dir_filter(&root, params.scope.as_deref());

    let mut large_files = Vec::new();
    let mut repr_c = Vec::new();
    let mut unsafe_fns = Vec::new();
    let mut asm_hits = Vec::new();
    let mut alloc_zeroed = Vec::new();
    let mut static_muts = Vec::new();

    for rs in iter_rs_files(&base) {
        let rel = safe_rel(&rs, &root);
        let parsed = cache.parse_file(&rs)?;

        if parsed.lines.len() > 800 {
            large_files.push(format!("{rel} ({} LOC)", parsed.lines.len()));
        }

        for (idx, line) in parsed.lines.iter().enumerate() {
            let line_no = idx + 1;
            let stripped = line.trim();
            if stripped.starts_with("//") {
                continue;
            }
            if stripped.contains("alloc_zeroed") {
                alloc_zeroed.push(format!("{rel}:{line_no}"));
            }
            if stripped.contains("global_asm!") || stripped.contains("core::arch::asm!") {
                asm_hits.push(format!("{rel}:{line_no}"));
            }
            if stripped.contains("static mut ") {
                let preview: String = stripped.chars().take(80).collect();
                static_muts.push(format!("{rel}:{line_no} {preview}"));
            }
        }

        scan_audit_ast(
            &parsed,
            &rel,
            parsed.tree.root_node(),
            &mut repr_c,
            &mut unsafe_fns,
        );
    }

    let mut out = vec![format!("Ferrum-Audit: {}", safe_rel(&base, &root))];
    append_audit_section(&mut out, "Dateien > 800 LOC", &large_files, 25);
    append_audit_section(&mut out, "#[repr(C*)]-Typen", &repr_c, 25);
    append_audit_section(&mut out, "unsafe fn", &unsafe_fns, 25);
    append_audit_section(&mut out, "global_asm!/asm!", &asm_hits, 25);
    append_audit_section(&mut out, "alloc_zeroed", &alloc_zeroed, 25);
    append_audit_section(&mut out, "static mut", &static_muts, 25);
    Ok(out.join("\n"))
}

fn scan_audit_ast(
    parsed: &ParsedFile,
    rel: &str,
    node: Node<'_>,
    repr_c: &mut Vec<String>,
    unsafe_fns: &mut Vec<String>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let Some(k) = item_kind(child.kind()) else {
            continue;
        };
        if matches!(k, "struct" | "enum" | "union") {
            let (attrs, start_line) = leading_attrs_and_docs(parsed, child);
            if attrs.iter().any(|a| a.contains("repr(") && a.contains('C')) {
                repr_c.push(format!(
                    "{rel}:{start_line} {}",
                    extract_name(parsed, child)
                ));
            }
        } else if k == "fn" {
            let sig = signature_line(parsed, child);
            if sig.contains("unsafe fn ") {
                let line_no = child.start_position().row + 1;
                unsafe_fns.push(format!("{rel}:{line_no} {}", extract_name(parsed, child)));
            }
        }
        if matches!(k, "impl" | "trait" | "mod") {
            if let Some(body) = child.child_by_field_name("body") {
                scan_audit_ast(parsed, rel, body, repr_c, unsafe_fns);
            }
        }
    }
}

fn append_audit_section(out: &mut Vec<String>, title: &str, items: &[String], limit: usize) {
    let shown = items.len().min(limit);
    let suffix = if items.len() > limit {
        format!(" ... (+{} weitere)", items.len() - limit)
    } else {
        String::new()
    };
    out.push(format!("\n{title} ({}){suffix}:", items.len()));
    for item in &items[..shown] {
        out.push(format!("- {item}"));
    }
}

fn resolve_target_file(root: &Path, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{write_selftest_workspace, TempDirGuard};

    #[test]
    fn all_six_tools_work_on_synthetic_workspace() {
        let dir = std::env::temp_dir().join(format!("ferrum_ra_tools_{}", std::process::id()));
        let _guard = TempDirGuard::new(dir.clone());
        write_selftest_workspace(&dir).unwrap();
        let cache = AstCache::new().unwrap();

        let wmap = run_workspace_map(&dir, WorkspaceMapParams::default()).unwrap();
        assert!(wmap.contains("ferrum-kernel"), "{wmap}");
        assert!(wmap.contains("[kernel]"), "{wmap}");
        assert!(wmap.contains("[hal]"), "{wmap}");
        assert!(wmap.contains("deps=[hal-demo]"), "{wmap}");

        let outline = run_file_outline(
            &dir,
            &cache,
            FileOutlineParams {
                path: "crates/kernel/src/lib.rs".to_string(),
                include_private: Some(true),
                workspace_root: None,
            },
        )
        .unwrap();
        assert!(outline.contains("pub struct DemoBootInfo"), "{outline}");
        assert!(outline.contains("#[repr(C)]"), "{outline}");
        assert!(outline.contains("variants: V01, V02"), "{outline}");
        assert!(outline.contains("(+2)"), "{outline}");

        let pub_only = run_file_outline(
            &dir,
            &cache,
            FileOutlineParams {
                path: "crates/kernel/src/lib.rs".to_string(),
                include_private: Some(false),
                workspace_root: None,
            },
        )
        .unwrap();
        assert!(!pub_only.contains("fn private_helper"), "{pub_only}");

        let found = run_find_symbol(
            &dir,
            &cache,
            FindSymbolParams {
                query: "route_irq".to_string(),
                kind: Some("fn".to_string()),
                crate_filter: Some("ferrum-kernel".to_string()),
                exact: Some(true),
                max_results: Some(10),
                workspace_root: None,
            },
        )
        .unwrap();
        assert!(found.contains("crates/kernel/src/lib.rs:L"), "{found}");
        assert!(found.contains("route_irq"), "{found}");

        let read_sym = run_read_symbol(
            &dir,
            &cache,
            ReadSymbolParams {
                path: "crates/kernel/src/lib.rs".to_string(),
                symbol: "DemoBootInfo".to_string(),
                impl_type: None,
                max_lines: Some(40),
                workspace_root: None,
            },
        )
        .unwrap();
        assert!(read_sym.contains("pub struct DemoBootInfo"), "{read_sym}");
        assert!(read_sym.contains("#[repr(C)]"), "{read_sym}");

        // Kommentar- und String-Vorkommen von `route_irq` müssen herausgefiltert werden.
        let usages = run_find_usages(
            &dir,
            &cache,
            FindUsagesParams {
                symbol: "route_irq".to_string(),
                crate_filter: None,
                max_results: Some(20),
                workspace_root: None,
            },
        )
        .unwrap();
        assert!(usages.contains("fn caller"), "{usages}");
        assert!(!usages.contains("Nur ein Kommentar"), "{usages}");
        assert!(!usages.contains("String-Literal"), "{usages}");

        let audit = run_ferrum_audit(
            &dir,
            &cache,
            FerrumAuditParams {
                scope: Some("crates/kernel".to_string()),
                workspace_root: None,
            },
        )
        .unwrap();
        assert!(audit.contains("DemoBootInfo"), "{audit}");
        assert!(audit.contains("unsafe fn (1):"), "{audit}");
        assert!(audit.contains("global_asm!/asm! (1):"), "{audit}");
        assert!(audit.contains("alloc_zeroed (1):"), "{audit}");
        assert!(audit.contains("static mut (1):"), "{audit}");
    }
}
