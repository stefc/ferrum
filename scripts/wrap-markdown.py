#!/usr/bin/env python3
"""Bricht überlange Zeilen in Markdown-Dateien wortweise um (Standard: 150 Zeichen).

Regeln & Invarianten:
- Fließtext, Listen (`-`, `*`, `+`, `1.`) und Blockquotes/GitHub-Alerts (`> ...`)
  werden unter Beibehaltung der Einrückung bei maximal `--width` Zeichen umgebrochen.
- Markdown-Tabellen (`| ... |`), gefencte Code-/Mermaid-Blöcke (` ``` ` / `~~~`),
  führendes YAML-Frontmatter (`--- ... ---`), Überschriften (`# ...`) sowie
  horizontale Trennlinien bleiben komplett unangetastet.
- Inline-Code (`` `...` ``) und Markdown-Links (`[...](...)`) werden nicht
  innerhalb ihres Tokens getrennt.
- Mit `--check` wird nichts geschrieben; stattdessen endet das Skript mit
  Exit-Code 1, falls umbrechbare Zeilen länger als `--width` gefunden werden.
"""

from __future__ import annotations

import argparse
import os
import re
import sys
from pathlib import Path

# Trennt ausschließlich an Whitespace außerhalb von `[...](...)` und `` `...` ``.
WORD_RE = re.compile(
    r"(?:[^\s`\[]+|\[`[^`]*`\]\([^)]*\)|\[[^\]]*\]\([^)]*\)|`[^`]*`|\[\S*)+"
)
FENCE_RE = re.compile(r"^\s*(`{3,}|~{3,})")
HR_RE = re.compile(r"^\s*(?:-\s*){3,}$|^\s*(?:\*\s*){3,}$|^\s*(?:_\s*){3,}$")


def is_exempt_line(line: str) -> bool:
    """Prüft, ob eine Zeile (außerhalb von Fences) nicht umgebrochen werden darf."""
    stripped = line.lstrip()
    if not stripped:
        return True
    if stripped.startswith("#"):
        return True
    if stripped.startswith("|"):
        return True
    if stripped.startswith("> [!"):
        return True
    if HR_RE.match(line):
        return True
    return False


def wrap_words(
    first_prefix: str, cont_prefix: str, text: str, max_width: int, trailing_br: bool
) -> list[str]:
    """Bricht `text` auf `max_width` um und setzt passende Zeilenpräfixe."""
    words = WORD_RE.findall(text)
    if not words:
        return [first_prefix.rstrip()]

    out: list[str] = []
    cur = first_prefix
    has_word = False
    for word in words:
        sep = "" if not has_word else " "
        if has_word and len(cur) + len(sep) + len(word) > max_width:
            out.append(cur)
            cur = cont_prefix + word
        else:
            cur = cur + sep + word
            has_word = True

    if trailing_br and len(cur) + 2 <= max_width:
        cur += "  "
    out.append(cur)
    return out


def wrap_single_line(line: str, max_width: int) -> list[str]:
    """Bricht eine einzelne überlange Prosa-/Listen-/Blockquote-Zeile um."""
    if len(line) <= max_width or is_exempt_line(line):
        return [line]

    trailing_br = line.endswith("  ")
    work = line[:-2] if trailing_br else line

    m_bq_list = re.match(r"^(>\s+)([-*+]|\d+\.)(\s+)(.+)$", work)
    if m_bq_list:
        fp = m_bq_list.group(1) + m_bq_list.group(2) + m_bq_list.group(3)
        cp = m_bq_list.group(1) + (
            " " * (len(m_bq_list.group(2)) + len(m_bq_list.group(3)))
        )
        return wrap_words(fp, cp, m_bq_list.group(4), max_width, trailing_br)

    m_bq = re.match(r"^(>\s*)(.+)$", work)
    if m_bq:
        q_pre = m_bq.group(1) if m_bq.group(1).endswith(" ") else m_bq.group(1) + " "
        return wrap_words(q_pre, q_pre, m_bq.group(2), max_width, trailing_br)

    m_list = re.match(r"^(\s*)([-*+]|\d+\.)(\s+)(.+)$", work)
    if m_list:
        fp = m_list.group(1) + m_list.group(2) + m_list.group(3)
        cp = m_list.group(1) + (" " * (len(m_list.group(2)) + len(m_list.group(3))))
        return wrap_words(fp, cp, m_list.group(4), max_width, trailing_br)

    m_plain = re.match(r"^(\s*)(.+)$", work)
    if m_plain:
        indent = m_plain.group(1)
        return wrap_words(indent, indent, m_plain.group(2), max_width, trailing_br)

    return [line]


def process_markdown(content: str, max_width: int) -> tuple[str, list[tuple[int, int]]]:
    """Formatiert Markdown-Text und liefert `(neuer_inhalt, verletzungen)`."""
    lines = content.splitlines()
    out_lines: list[str] = []
    violations: list[tuple[int, int]] = []

    in_frontmatter = False
    frontmatter_checked = False
    fence_marker: str | None = None

    for idx, line in enumerate(lines, start=1):
        if not frontmatter_checked:
            frontmatter_checked = True
            if idx == 1 and line.strip() == "---":
                in_frontmatter = True
                out_lines.append(line)
                continue

        if in_frontmatter:
            out_lines.append(line)
            if line.strip() in ("---", "..."):
                in_frontmatter = False
            continue

        m_fence = FENCE_RE.match(line)
        if m_fence:
            token = m_fence.group(1)
            if fence_marker is None:
                fence_marker = token[0] * len(token)
            elif line.lstrip().startswith(fence_marker):
                fence_marker = None
            out_lines.append(line)
            continue

        if fence_marker is not None or is_exempt_line(line):
            out_lines.append(line)
            continue

        wrapped = wrap_single_line(line, max_width)
        if len(wrapped) > 1 or (len(line) > max_width and wrapped == [line]):
            if len(line) > max_width and wrapped != [line]:
                violations.append((idx, len(line)))
        out_lines.extend(wrapped)

    trailing_nl = "\n" if content.endswith("\n") or not content else ""
    return "\n".join(out_lines) + trailing_nl, violations


def collect_markdown_files(targets: list[str]) -> list[Path]:
    """Sammelt Markdown-Dateien aus Datei- oder Verzeichnisargumenten."""
    result: list[Path] = []
    for raw in targets:
        p = Path(raw)
        if p.is_file():
            result.append(p)
        elif p.is_dir():
            for root, dirs, files in os.walk(p):
                dirs[:] = sorted(
                    d for d in dirs if d not in (".git", "target", "dist")
                )
                for fn in sorted(files):
                    if fn.endswith(".md"):
                        result.append(Path(root) / fn)
        else:
            raise FileNotFoundError(f"Pfad nicht gefunden: {raw}")
    return result


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Bricht Markdown-Zeilen außerhalb von Tabellen/Codeblöcken bei 150 Zeichen um."
    )
    parser.add_argument(
        "paths",
        nargs="+",
        help="Zu verarbeitende Markdown-Dateien oder Verzeichnisse.",
    )
    parser.add_argument(
        "-w",
        "--width",
        type=int,
        default=150,
        help="Maximale Zeilenlänge für Fließtext/Listen/Alerts (Standard: 150).",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Nur prüfen, keine Dateien überschreiben (Exit-Code 1 bei Überlänge).",
    )
    args = parser.parse_args()

    try:
        md_files = collect_markdown_files(args.paths)
    except FileNotFoundError as exc:
        print(f"Fehler: {exc}", file=sys.stderr)
        return 2

    any_violation = False
    changed_count = 0

    for md_path in md_files:
        original = md_path.read_text(encoding="utf-8")
        formatted, violations = process_markdown(original, args.width)

        if args.check:
            if violations:
                any_violation = True
                first_ln, first_len = violations[0]
                print(
                    f"FAIL {md_path}: {len(violations)} Zeile(n) > {args.width} Zeichen "
                    f"(erste bei Zeile {first_ln}, Länge {first_len})",
                    file=sys.stderr,
                )
        else:
            if formatted != original:
                md_path.write_text(formatted, encoding="utf-8")
                changed_count += 1
                print(f"formatiert: {md_path}")

    if args.check:
        if any_violation:
            return 1
        print(f"OK: {len(md_files)} Markdown-Datei(en) innerhalb von {args.width} Zeichen.")
        return 0

    print(
        f"Fertig: {len(md_files)} Datei(en) geprüft, {changed_count} Datei(en) angepasst."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
