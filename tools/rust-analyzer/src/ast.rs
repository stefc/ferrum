//! Gemeinsame `tree-sitter-rust`-AST-Helfer für Outlines, Symbolsuche und Audits.

use std::borrow::Cow;

use tree_sitter::Node;

use crate::cache::ParsedFile;

/// Bildet `tree-sitter-rust`-Knotentypen auf kompakte Item-Bezeichner ab.
pub fn item_kind(node_kind: &str) -> Option<&'static str> {
    match node_kind {
        "function_item" | "function_signature_item" => Some("fn"),
        "struct_item" => Some("struct"),
        "enum_item" => Some("enum"),
        "union_item" => Some("union"),
        "trait_item" => Some("trait"),
        "type_item" => Some("type"),
        "const_item" => Some("const"),
        "static_item" => Some("static"),
        "mod_item" => Some("mod"),
        "macro_definition" => Some("macro"),
        "impl_item" => Some("impl"),
        _ => None,
    }
}

/// Liefert den UTF-8-Text eines AST-Knotens (lossy bei ungültigen Bytefolgen).
pub fn node_text<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Cow<'a, str> {
    let slice = &parsed.source[node.start_byte()..node.end_byte()];
    String::from_utf8_lossy(slice)
}

/// Prüft, ob ein Attribut zu den architekturrelevanten Ferrum-Attributen gehört.
pub fn is_important_attr(attr_text: &str) -> bool {
    let trimmed = attr_text.trim_start();
    let Some(after_hash) = trimmed.strip_prefix("#[") else {
        return false;
    };
    let rest = after_hash.trim_start();
    for kw in [
        "cfg",
        "cfg_attr",
        "repr",
        "no_mangle",
        "export_name",
        "link_section",
        "target_feature",
    ] {
        if let Some(after_kw) = rest.strip_prefix(kw) {
            let boundary_ok = match after_kw.chars().next() {
                None => true,
                Some(c) => !(c.is_ascii_alphanumeric() || c == '_'),
            };
            if boundary_ok {
                return true;
            }
        }
    }
    false
}

/// Sammelt direkt vorangestellte `#[...]`-Attribute und ermittelt die Startzeile (1-basiert).
pub fn leading_attrs_and_docs(parsed: &ParsedFile, node: Node<'_>) -> (Vec<String>, usize) {
    let mut attrs = Vec::new();
    let mut start_row = node.start_position().row;
    let mut cur = node.prev_sibling();

    while let Some(sib) = cur {
        match sib.kind() {
            "attribute_item" => {
                let attr_text = node_text(parsed, sib).trim().to_string();
                if is_important_attr(&attr_text) {
                    attrs.push(attr_text);
                }
                start_row = sib.start_position().row;
                cur = sib.prev_sibling();
            }
            "line_comment" | "block_comment" => {
                let comment = node_text(parsed, sib);
                let trimmed = comment.trim();
                if trimmed.starts_with("///")
                    || trimmed.starts_with("//!")
                    || trimmed.starts_with("/**")
                {
                    start_row = sib.start_position().row;
                    cur = sib.prev_sibling();
                } else {
                    break;
                }
            }
            _ => break,
        }
    }

    attrs.reverse();
    (attrs, start_row + 1)
}

/// Extrahiert den Namen eines Rust-AST-Items (bei `impl` inkl. `Trait for Type`).
pub fn extract_name(parsed: &ParsedFile, node: Node<'_>) -> String {
    if node.kind() == "impl_item" {
        let trait_node = node.child_by_field_name("trait");
        let type_node = node.child_by_field_name("type");
        if let (Some(tr), Some(ty)) = (trait_node, type_node) {
            return format!("{} for {}", node_text(parsed, tr), node_text(parsed, ty));
        }
        if let Some(ty) = type_node {
            return node_text(parsed, ty).into_owned();
        }
        return String::new();
    }

    if let Some(name_node) = node.child_by_field_name("name") {
        return node_text(parsed, name_node).into_owned();
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if matches!(child.kind(), "identifier" | "type_identifier") {
            return node_text(parsed, child).into_owned();
        }
    }
    String::new()
}

/// Prüft, ob ein AST-Item eine `pub`-Sichtbarkeit trägt.
pub fn is_public(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "visibility_modifier" {
            return node_text(parsed, child).starts_with("pub");
        }
    }
    false
}

/// Normalisiert alle Whitespace-Sequenzen auf ein einzelnes Leerzeichen.
pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Kürzt einen String UTF-8-sicher auf maximal `max_chars` Zeichen (mit `...`-Suffix).
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 3 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

/// Gibt die kompakte Signatur eines AST-Items ohne Funktions- oder Blockrumpf zurück.
pub fn signature_line(parsed: &ParsedFile, node: Node<'_>) -> String {
    let raw = if let Some(body) = node.child_by_field_name("body") {
        String::from_utf8_lossy(&parsed.source[node.start_byte()..body.start_byte()])
    } else {
        node_text(parsed, node)
    };
    let compact = collapse_ws(&raw);
    let cleaned = compact.trim().trim_end_matches('{').trim();
    truncate_chars(cleaned, 180)
}

/// Bestimmt den umgebenden Kontext (`mod`/`impl`/`fn`, max. 2 Ebenen) für eine Fundstelle.
pub fn enclosing_label(parsed: &ParsedFile, node: Node<'_>) -> String {
    let mut parts = Vec::new();
    let mut cur = node.parent();
    while let Some(parent) = cur {
        match parent.kind() {
            "function_item" => parts.push(format!("fn {}", extract_name(parsed, parent))),
            "impl_item" => parts.push(format!("impl {}", extract_name(parsed, parent))),
            "mod_item" => parts.push(format!("mod {}", extract_name(parsed, parent))),
            _ => {}
        }
        cur = parent.parent();
    }
    if parts.is_empty() {
        return "top-level".to_string();
    }
    parts.reverse();
    let start = parts.len().saturating_sub(2);
    parts[start..].join("::")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::AstCache;
    use crate::test_fixtures::TempDirGuard;
    use std::fs;

    #[test]
    fn signature_and_truncate_are_utf8_safe() {
        let s = "äöüß".repeat(60);
        let truncated = truncate_chars(&s, 20);
        assert_eq!(truncated.chars().count(), 20);
        assert!(truncated.ends_with("..."));
    }

    #[test]
    fn extracts_impl_trait_name_attrs_and_enclosing_label() {
        let dir = std::env::temp_dir().join(format!("ferrum_ra_ast_{}", std::process::id()));
        let _guard = TempDirGuard::new(dir.clone());
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ast_demo.rs");
        fs::write(
            &file,
            r#"mod inner {
    /// Doku für Foo
    #[repr(C)]
    #[cfg(target_os = "none")]
    pub struct Foo {
        pub a: u32,
    }

    impl core::fmt::Debug for Foo {
        fn fmt(&self, _f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            let x = 1;
            let _ = x;
            Ok(())
        }
    }
}
"#,
        )
        .unwrap();

        let cache = AstCache::new().unwrap();
        let parsed = cache.parse_file(&file).unwrap();
        let root = parsed.tree.root_node();

        let mod_node = root.child(0).unwrap();
        assert_eq!(extract_name(&parsed, mod_node), "inner");

        let mod_body = mod_node.child_by_field_name("body").unwrap();
        let mut cursor = mod_body.walk();
        let children: Vec<_> = mod_body.children(&mut cursor).collect();

        let struct_node = children
            .iter()
            .copied()
            .find(|n| n.kind() == "struct_item")
            .unwrap();
        let (attrs, start_line) = leading_attrs_and_docs(&parsed, struct_node);
        assert_eq!(attrs, vec!["#[repr(C)]", "#[cfg(target_os = \"none\")]"]);
        assert_eq!(start_line, 2);
        assert!(is_public(&parsed, struct_node));

        let impl_node = children
            .iter()
            .copied()
            .find(|n| n.kind() == "impl_item")
            .unwrap();
        assert_eq!(extract_name(&parsed, impl_node), "core::fmt::Debug for Foo");

        let impl_body = impl_node.child_by_field_name("body").unwrap();
        let mut ic = impl_body.walk();
        let fn_node = impl_body
            .children(&mut ic)
            .find(|n| n.kind() == "function_item")
            .unwrap();
        let fn_body = fn_node.child_by_field_name("body").unwrap();
        assert_eq!(
            enclosing_label(&parsed, fn_body),
            "impl core::fmt::Debug for Foo::fn fmt"
        );
    }
}
