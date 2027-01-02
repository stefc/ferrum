use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn is_hr_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if matches!(ch, '-' | '*' | '_') {
            match marker {
                Some(m) if m != ch => return false,
                None => marker = Some(ch),
                _ => {}
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn is_exempt_line(line: &str) -> bool {
    let stripped = line.trim_start();
    stripped.is_empty()
        || stripped.starts_with('#')
        || stripped.starts_with('|')
        || stripped.starts_with("> [!")
        || is_hr_line(line)
}

fn match_fence(line: &str) -> Option<String> {
    let stripped = line.trim_start();
    let first = stripped.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = stripped.chars().take_while(|&c| c == first).count();
    if count >= 3 {
        Some(std::iter::repeat_n(first, count).collect())
    } else {
        None
    }
}

/// Trennt ausschließlich an Whitespace außerhalb von `[...](...)` und `` `...` ``.
fn split_words(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // Whitespace überspringen
        while i < len {
            let ch = text[i..].chars().next().unwrap();
            if ch.is_whitespace() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        if i >= len {
            break;
        }

        let start = i;
        while i < len {
            let rest = &text[i..];
            let ch = rest.chars().next().unwrap();
            if ch.is_whitespace() {
                break;
            }
            if ch == '[' {
                // [`...`](...)
                if let Some(after_open) = rest.strip_prefix("[`") {
                    if let Some(bt_end) = after_open.find('`') {
                        let after_bt = &after_open[bt_end + 1..];
                        if let Some(after_paren) = after_bt.strip_prefix("](") {
                            if let Some(paren_end) = after_paren.find(')') {
                                i += 2 + bt_end + 1 + 2 + paren_end + 1;
                                continue;
                            }
                        }
                    }
                }
                // [...](...)
                if let Some(br_end) = rest[1..].find(']') {
                    let after_br = &rest[1 + br_end + 1..];
                    if let Some(after_paren) = after_br.strip_prefix('(') {
                        if let Some(paren_end) = after_paren.find(')') {
                            i += 1 + br_end + 1 + 1 + paren_end + 1;
                            continue;
                        }
                    }
                }
                // Fallback `\[\S*`: bis zum nächsten Whitespace konsumieren
                while i < len {
                    let c = text[i..].chars().next().unwrap();
                    if c.is_whitespace() {
                        break;
                    }
                    i += c.len_utf8();
                }
                break;
            } else if ch == '`' {
                if let Some(close) = rest[1..].find('`') {
                    i += 1 + close + 1;
                } else {
                    i += 1;
                }
            } else {
                i += ch.len_utf8();
            }
        }
        if i > start {
            words.push(&text[start..i]);
        }
    }

    words
}

fn wrap_words(
    first_prefix: &str,
    cont_prefix: &str,
    text: &str,
    max_width: usize,
    trailing_br: bool,
) -> Vec<String> {
    let words = split_words(text);
    if words.is_empty() {
        return vec![first_prefix.trim_end().to_string()];
    }

    let mut out = Vec::new();
    let mut cur = first_prefix.to_string();
    let mut cur_chars = cur.chars().count();
    let cont_chars = cont_prefix.chars().count();
    let mut has_word = false;

    for word in words {
        let word_chars = word.chars().count();
        let sep_len = if has_word { 1 } else { 0 };
        if has_word && cur_chars + sep_len + word_chars > max_width {
            out.push(cur);
            cur = format!("{cont_prefix}{word}");
            cur_chars = cont_chars + word_chars;
        } else {
            if has_word {
                cur.push(' ');
            }
            cur.push_str(word);
            cur_chars += sep_len + word_chars;
            has_word = true;
        }
    }

    if trailing_br && cur_chars + 2 <= max_width {
        cur.push_str("  ");
    }
    out.push(cur);
    out
}

fn parse_list_marker(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    if b.is_empty() {
        return None;
    }
    let marker_len = if matches!(b[0], b'-' | b'*' | b'+') {
        1
    } else if b[0].is_ascii_digit() {
        let mut d = 1;
        while d < b.len() && b[d].is_ascii_digit() {
            d += 1;
        }
        if d < b.len() && b[d] == b'.' {
            d + 1
        } else {
            return None;
        }
    } else {
        return None;
    };

    let after = &s[marker_len..];
    let ws_len = after.len() - after.trim_start().len();
    if ws_len == 0 || marker_len + ws_len >= s.len() {
        return None;
    }
    Some((marker_len, ws_len))
}

fn wrap_single_line(line: &str, max_width: usize) -> Vec<String> {
    if line.chars().count() <= max_width || is_exempt_line(line) {
        return vec![line.to_string()];
    }

    let trailing_br = line.ends_with("  ");
    let work = if trailing_br {
        &line[..line.len() - 2]
    } else {
        line
    };

    // Blockquote-Liste: ^(>\s+)([-*+]|\d+\.)(\s+)(.+)$
    if let Some(after_gt) = work.strip_prefix('>') {
        let ws_len = after_gt.len() - after_gt.trim_start().len();
        if ws_len > 0 {
            let q_prefix = &work[..1 + ws_len];
            let rest = &work[1 + ws_len..];
            if let Some((marker_len, sep_len)) = parse_list_marker(rest) {
                let fp = format!("{q_prefix}{}", &rest[..marker_len + sep_len]);
                let pad_chars = rest[..marker_len + sep_len].chars().count();
                let cp = format!("{q_prefix}{}", " ".repeat(pad_chars));
                return wrap_words(&fp, &cp, &rest[marker_len + sep_len..], max_width, trailing_br);
            }
        }

        // Blockquote: ^(>\s*)(.+)$
        let trimmed = after_gt.trim_start();
        if !trimmed.is_empty() {
            let ws_len = after_gt.len() - trimmed.len();
            let q_pre = if ws_len > 0 {
                work[..1 + ws_len].to_string()
            } else {
                "> ".to_string()
            };
            return wrap_words(&q_pre, &q_pre, trimmed, max_width, trailing_br);
        }
    }

    // Liste: ^(\s*)([-*+]|\d+\.)(\s+)(.+)$
    let indent_len = work.len() - work.trim_start().len();
    let indent = &work[..indent_len];
    let rest = &work[indent_len..];
    if let Some((marker_len, sep_len)) = parse_list_marker(rest) {
        let fp = format!("{indent}{}", &rest[..marker_len + sep_len]);
        let pad_chars = rest[..marker_len + sep_len].chars().count();
        let cp = format!("{indent}{}", " ".repeat(pad_chars));
        return wrap_words(&fp, &cp, &rest[marker_len + sep_len..], max_width, trailing_br);
    }

    // Fließtext: ^(\s*)(.+)$
    if !rest.is_empty() {
        return wrap_words(indent, indent, rest, max_width, trailing_br);
    }

    vec![line.to_string()]
}

fn process_markdown(content: &str, max_width: usize) -> (String, Vec<(usize, usize)>) {
    let mut out_lines: Vec<String> = Vec::new();
    let mut violations: Vec<(usize, usize)> = Vec::new();

    let mut in_frontmatter = false;
    let mut frontmatter_checked = false;
    let mut fence_marker: Option<String> = None;

    for (idx, line) in content.lines().enumerate().map(|(i, l)| (i + 1, l)) {
        if !frontmatter_checked {
            frontmatter_checked = true;
            if idx == 1 && line.trim() == "---" {
                in_frontmatter = true;
                out_lines.push(line.to_string());
                continue;
            }
        }

        if in_frontmatter {
            out_lines.push(line.to_string());
            let trimmed = line.trim();
            if trimmed == "---" || trimmed == "..." {
                in_frontmatter = false;
            }
            continue;
        }

        if let Some(token) = match_fence(line) {
            if fence_marker.is_none() {
                fence_marker = Some(token);
            } else if let Some(ref marker) = fence_marker {
                if line.trim_start().starts_with(marker.as_str()) {
                    fence_marker = None;
                }
            }
            out_lines.push(line.to_string());
            continue;
        }

        if fence_marker.is_some() || is_exempt_line(line) {
            out_lines.push(line.to_string());
            continue;
        }

        let wrapped = wrap_single_line(line, max_width);
        let line_len = line.chars().count();
        if line_len > max_width && !(wrapped.len() == 1 && wrapped[0] == line) {
            violations.push((idx, line_len));
        }
        out_lines.extend(wrapped);
    }

    let trailing_nl = if content.ends_with('\n') || content.is_empty() {
        "\n"
    } else {
        ""
    };
    (format!("{}{trailing_nl}", out_lines.join("\n")), violations)
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if !matches!(name_str.as_ref(), ".git" | "target" | "dist") {
                dirs.push(path);
            }
        } else if path.is_file() && name_str.ends_with(".md") {
            files.push(path);
        }
    }

    dirs.sort();
    files.sort();
    out.extend(files);
    for d in dirs {
        walk_dir(&d, out)?;
    }
    Ok(())
}

fn collect_markdown_files(targets: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut result = Vec::new();
    for raw in targets {
        let p = Path::new(raw);
        if p.is_file() {
            result.push(p.to_path_buf());
        } else if p.is_dir() {
            walk_dir(p, &mut result)
                .map_err(|e| format!("Fehler beim Lesen von {raw}: {e}"))?;
        } else {
            return Err(format!("Pfad nicht gefunden: {raw}"));
        }
    }
    Ok(result)
}

fn print_help() {
    println!(
        "Verwendung: wrap-markdown [-w WIDTH | --width WIDTH] [--check] <PFADE>...\n\n\
         Bricht Markdown-Zeilen außerhalb von Tabellen/Codeblöcken wortweise um.\n\n\
         Optionen:\n  \
           -w, --width <N>   Maximale Zeilenlänge (Standard: 150)\n  \
           --check           Nur prüfen, keine Dateien überschreiben (Exit-Code 1 bei Überlänge)\n  \
           -h, --help        Diese Hilfe anzeigen"
    );
}

fn main() -> ExitCode {
    let mut width: usize = 150;
    let mut check = false;
    let mut paths: Vec<String> = Vec::new();

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--check" => check = true,
            "-w" | "--width" => {
                let Some(val) = args.next() else {
                    eprintln!("Fehler: {arg} erwartet eine Zahl.");
                    return ExitCode::from(2);
                };
                match val.parse::<usize>() {
                    Ok(w) if w > 0 => width = w,
                    _ => {
                        eprintln!("Fehler: ungültige Breite '{val}'.");
                        return ExitCode::from(2);
                    }
                }
            }
            _ if arg.starts_with("--width=") => {
                let val = &arg["--width=".len()..];
                match val.parse::<usize>() {
                    Ok(w) if w > 0 => width = w,
                    _ => {
                        eprintln!("Fehler: ungültige Breite '{val}'.");
                        return ExitCode::from(2);
                    }
                }
            }
            _ => paths.push(arg),
        }
    }

    if paths.is_empty() {
        eprintln!("Fehler: mindestens ein Pfad erforderlich.");
        return ExitCode::from(2);
    }

    let md_files = match collect_markdown_files(&paths) {
        Ok(files) => files,
        Err(err) => {
            eprintln!("Fehler: {err}");
            return ExitCode::from(2);
        }
    };

    let mut any_violation = false;
    let mut changed_count = 0usize;

    for md_path in &md_files {
        let original = match fs::read_to_string(md_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Fehler beim Lesen von {}: {e}", md_path.display());
                return ExitCode::from(2);
            }
        };
        let (formatted, violations) = process_markdown(&original, width);

        if check {
            if !violations.is_empty() {
                any_violation = true;
                let (first_ln, first_len) = violations[0];
                eprintln!(
                    "FAIL {}: {} Zeile(n) > {} Zeichen (erste bei Zeile {}, Länge {})",
                    md_path.display(),
                    violations.len(),
                    width,
                    first_ln,
                    first_len
                );
            }
        } else if formatted != original {
            if let Err(e) = fs::write(md_path, formatted) {
                eprintln!("Fehler beim Schreiben von {}: {e}", md_path.display());
                return ExitCode::from(2);
            }
            changed_count += 1;
            println!("formatiert: {}", md_path.display());
        }
    }

    if check {
        if any_violation {
            return ExitCode::from(1);
        }
        println!(
            "OK: {} Markdown-Datei(en) innerhalb von {} Zeichen.",
            md_files.len(),
            width
        );
        return ExitCode::SUCCESS;
    }

    println!(
        "Fertig: {} Datei(en) geprüft, {} Datei(en) angepasst.",
        md_files.len(),
        changed_count
    );
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_plain_prose_and_preserves_links() {
        let input = "Dies ist ein langer Satz mit einem [Markdown Link](https://example.com/very/long/path) und `inline_code_token` drin.\n";
        let (out, violations) = process_markdown(input, 50);
        assert_eq!(violations, vec![(1, 116)]);
        for line in out.lines() {
            if !line.contains("https://") {
                assert!(line.chars().count() <= 50, "line too long: {line}");
            }
        }
        assert!(out.contains("[Markdown Link](https://example.com/very/long/path)"));
        assert!(out.contains("`inline_code_token`"));
    }

    #[test]
    fn exempts_tables_fences_headings_hrs_and_frontmatter() {
        let input = "\
---
title: Sehr langer Frontmatter Titel der nicht umgebrochen werden darf
---

# Sehr lange Überschrift die nicht umgebrochen werden darf

| Spalte A | Spalte B | Sehr lange Tabellenzelle die nicht umgebrochen werden darf |
| --- | --- | --- |

```rust
let very_long_code_line = \"dieser Codeblock darf niemals umgebrochen werden\";
```

> [!NOTE]
> Sehr langer Hinweis im Blockquote der umgebrochen werden soll.

---
";
        let (out, violations) = process_markdown(input, 40);
        assert_eq!(violations, vec![(15, 64)]);
        assert!(out.contains("title: Sehr langer Frontmatter Titel"));
        assert!(out.contains("# Sehr lange Überschrift"));
        assert!(out.contains("| Spalte A | Spalte B |"));
        assert!(out.contains("let very_long_code_line"));
    }

    #[test]
    fn wraps_lists_and_blockquote_lists_with_hanging_indent() {
        let input = "- Erster Listenpunkt mit sehr langem Text der sauber eingerückt umgebrochen wird.\n> 1. Nummerierter Blockquote-Punkt mit sehr langem Text.\n";
        let (out, violations) = process_markdown(input, 40);
        assert_eq!(violations.len(), 2);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("- "));
        assert!(lines[1].starts_with("  "));
        assert!(lines.iter().any(|l| l.starts_with("> 1. ")));
        assert!(lines.iter().any(|l| l.starts_with(">    ")));
    }

    #[test]
    fn counts_unicode_chars_not_bytes() {
        let input = "Ümläute äöüß sind jeweils ein Zeichen.\n";
        let (_, violations) = process_markdown(input, 40);
        assert!(violations.is_empty());
    }
}
