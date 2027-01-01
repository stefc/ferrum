#!/usr/bin/env python3
"""Read-Only Rust-AST-MCP-Server fuer FerrumOS (`tree-sitter-rust`).

Zweck:
  Liefert beim Ticket-Refinement (`/refine`), bei `/research`, Tech-Debt-Audits und
  Milestone-Kickoffs kompakte Struktur-Skelette, Symboldefinitionen, Aufrufstellen und
  Ferrum-Invarianten-Scans ueber alle 29 Crates und alle `#[cfg(...)]`-Zweige hinweg
  (`efi32`, `efi64`, `target_os = "none"`, `a1181`..`a1502`, `#[cfg(test)]`).

Start (via uv, ohne Aenderung an `rust-toolchain.toml` oder `.cargo/config.toml`):
  uv run --quiet --with mcp --with tree-sitter --with tree-sitter-rust \
    python3 scripts/mcp-rust-analyzer.py

Selbsttest:
  uv run --quiet --with mcp --with tree-sitter --with tree-sitter-rust \
    python3 scripts/mcp-rust-analyzer.py --self-test
"""

from __future__ import annotations

import argparse
import asyncio
import os
import re
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import tree_sitter_rust as tsrust
try:
    from mcp.server.mcpserver import MCPServer
except ImportError:
    from mcp.server.fastmcp import FastMCP as MCPServer
from tree_sitter import Language, Node, Parser

DEFAULT_WORKSPACE = Path(__file__).resolve().parents[1]
IGNORED_DIRS = {".git", ".worktrees", "target", "dist", "node_modules", "__pycache__"}

RUST_LANGUAGE = Language(tsrust.language())
PARSER = Parser(RUST_LANGUAGE)

IMPORTANT_ATTR_RE = re.compile(
    r"^\s*#\[\s*(cfg|cfg_attr|repr|no_mangle|export_name|link_section|target_feature)\b"
)

ITEM_KINDS = {
    "function_item": "fn",
    "function_signature_item": "fn",
    "struct_item": "struct",
    "enum_item": "enum",
    "union_item": "union",
    "trait_item": "trait",
    "type_item": "type",
    "const_item": "const",
    "static_item": "static",
    "mod_item": "mod",
    "macro_definition": "macro",
    "impl_item": "impl",
}

mcp = MCPServer("ferrum-rust-analyzer")


@dataclass
class ParsedFile:
    mtime_ns: int
    source: bytes
    text: str
    lines: list[str]
    tree: Any


_AST_CACHE: dict[Path, ParsedFile] = {}


def _resolve_workspace(workspace_root: str | None) -> Path:
    if workspace_root:
        return Path(workspace_root).expanduser().resolve()
    return DEFAULT_WORKSPACE


def _safe_rel(path: Path, root: Path) -> str:
    try:
        return path.resolve().relative_to(root).as_posix()
    except ValueError:
        return path.as_posix()


def _parse_file(path: Path) -> ParsedFile:
    resolved = path.resolve()
    stat = resolved.stat()
    cached = _AST_CACHE.get(resolved)
    if cached is not None and cached.mtime_ns == stat.st_mtime_ns:
        return cached
    source = resolved.read_bytes()
    text = source.decode("utf-8", errors="replace")
    lines = text.splitlines()
    tree = PARSER.parse(source)
    parsed = ParsedFile(stat.st_mtime_ns, source, text, lines, tree)
    _AST_CACHE[resolved] = parsed
    return parsed


def _node_text(parsed: ParsedFile, node: Node | None) -> str:
    if node is None:
        return ""
    return parsed.source[node.start_byte : node.end_byte].decode("utf-8", errors="replace")


def _leading_attrs_and_docs(parsed: ParsedFile, node: Node) -> tuple[list[str], int]:
    """Sammelt direkt vorangestellte `#[...]`-Attribute und ermittelt die Startzeile (1-basiert)."""
    attrs: list[str] = []
    start_row = node.start_point[0]
    cur = node.prev_sibling
    while cur is not None:
        if cur.type == "attribute_item":
            attr_text = _node_text(parsed, cur).strip()
            if IMPORTANT_ATTR_RE.match(attr_text):
                attrs.append(attr_text)
            start_row = cur.start_point[0]
            cur = cur.prev_sibling
        elif cur.type in {"line_comment", "block_comment"}:
            comment = _node_text(parsed, cur).strip()
            if comment.startswith(("///", "//!", "/**")):
                start_row = cur.start_point[0]
                cur = cur.prev_sibling
            else:
                break
        else:
            break
    attrs.reverse()
    return attrs, start_row + 1


def _extract_name(parsed: ParsedFile, node: Node) -> str:
    if node.type == "impl_item":
        trait_node = node.child_by_field_name("trait")
        type_node = node.child_by_field_name("type")
        if trait_node is not None and type_node is not None:
            return f"{_node_text(parsed, trait_node)} for {_node_text(parsed, type_node)}"
        if type_node is not None:
            return _node_text(parsed, type_node)
        return ""
    name_node = node.child_by_field_name("name")
    if name_node is not None:
        return _node_text(parsed, name_node)
    for child in node.children:
        if child.type in {"identifier", "type_identifier"}:
            return _node_text(parsed, child)
    return ""


def _is_public(parsed: ParsedFile, node: Node) -> bool:
    for child in node.children:
        if child.type == "visibility_modifier":
            return _node_text(parsed, child).startswith("pub")
    return False


def _signature_line(parsed: ParsedFile, node: Node) -> str:
    """Gibt die kompakte Signatur eines AST-Items ohne Funktionsrumpf zurueck."""
    body = node.child_by_field_name("body")
    if body is not None:
        raw = parsed.source[node.start_byte : body.start_byte].decode("utf-8", errors="replace")
    else:
        raw = _node_text(parsed, node)
    compact = re.sub(r"\s+", " ", raw).strip().rstrip("{").strip()
    if len(compact) > 180:
        compact = compact[:177] + "..."
    return compact


def _load_workspace_crates(root: Path) -> list[dict[str, Any]]:
    manifest = root / "Cargo.toml"
    if not manifest.is_file():
        return []
    data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    members = data.get("workspace", {}).get("members", [])
    crates: list[dict[str, Any]] = []
    for rel in members:
        crate_dir = root / rel
        cargo_toml = crate_dir / "Cargo.toml"
        if not cargo_toml.is_file():
            continue
        cdata = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
        pkg = cdata.get("package", {})
        name = pkg.get("name", Path(rel).name)
        deps = set()
        for section in ("dependencies", "dev-dependencies", "build-dependencies"):
            for dep_name in cdata.get(section, {}).keys():
                if dep_name.startswith("ferrum-"):
                    deps.add(dep_name)
        if name == "ferrum-boot":
            layer = "boot"
        elif name == "ferrum-kernel":
            layer = "kernel"
        elif name.endswith("-drv") or name == "ferrum-vfs-server":
            layer = "ring3-drv"
        elif name.endswith("utils") or name == "ferrum-install-util":
            layer = "ring3-util"
        elif name.startswith("ferrum-hal"):
            layer = "hal"
        else:
            layer = "shared"
        rs_files = _iter_rs_files(crate_dir)
        total_loc = 0
        largest: list[tuple[int, str]] = []
        for rs in rs_files:
            loc = len(rs.read_text(encoding="utf-8", errors="replace").splitlines())
            total_loc += loc
            largest.append((loc, _safe_rel(rs, root)))
        largest.sort(reverse=True)
        crates.append(
            {
                "name": name,
                "path": rel,
                "layer": layer,
                "deps": sorted(deps),
                "loc": total_loc,
                "largest": largest[:3],
            }
        )
    return crates


def _iter_rs_files(base: Path) -> list[Path]:
    if base.is_file():
        return [base] if base.suffix == ".rs" else []
    results: list[Path] = []
    if not base.exists():
        return results
    for dirpath, dirnames, filenames in os.walk(base):
        dirnames[:] = sorted(d for d in dirnames if d not in IGNORED_DIRS)
        for fname in sorted(filenames):
            if fname.endswith(".rs"):
                results.append(Path(dirpath) / fname)
    return results


def _crate_dir_filter(root: Path, crate_filter: str | None) -> Path:
    if not crate_filter:
        return root / "crates" if (root / "crates").is_dir() else root
    candidate = root / crate_filter
    if candidate.exists():
        return candidate
    if (root / "crates" / crate_filter).exists():
        return root / "crates" / crate_filter
    short = crate_filter.removeprefix("ferrum-")
    if (root / "crates" / short).exists():
        return root / "crates" / short
    return root / crate_filter


def _enclosing_label(parsed: ParsedFile, node: Node) -> str:
    parts: list[str] = []
    cur = node.parent
    while cur is not None:
        if cur.type == "function_item":
            parts.append(f"fn {_extract_name(parsed, cur)}")
        elif cur.type == "impl_item":
            parts.append(f"impl {_extract_name(parsed, cur)}")
        elif cur.type == "mod_item":
            parts.append(f"mod {_extract_name(parsed, cur)}")
        cur = cur.parent
    if not parts:
        return "top-level"
    parts.reverse()
    return "::".join(parts[-2:])


@mcp.tool()
def rust_workspace_map(workspace_root: str | None = None) -> str:
    """Kompakte Uebersicht aller Crates, Schichten, internen Dependencies und LOC-Hotspots."""
    root = _resolve_workspace(workspace_root)
    crates = _load_workspace_crates(root)
    if not crates:
        return f"Keine Workspace-Crates in {root / 'Cargo.toml'} gefunden."
    total_loc = sum(c["loc"] for c in crates)
    lines = [f"Workspace: {root.name} ({len(crates)} Crates, {total_loc} LOC)"]
    for layer in ("boot", "kernel", "hal", "shared", "ring3-drv", "ring3-util"):
        group = [c for c in crates if c["layer"] == layer]
        if not group:
            continue
        lines.append(f"\n[{layer}]")
        for c in group:
            deps = ",".join(d.removeprefix("ferrum-") for d in c["deps"]) or "-"
            top = ", ".join(f"{Path(p).name}:{n}" for n, p in c["largest"])
            lines.append(f"- {c['name']} ({c['path']}, {c['loc']} LOC) deps=[{deps}] top=[{top}]")
    return "\n".join(lines)


@mcp.tool()
def rust_file_outline(
    path: str,
    include_private: bool = True,
    workspace_root: str | None = None,
) -> str:
    """Liefert das Struktur-Skelett einer `.rs`-Datei (Signaturen, #[cfg]/#[repr], Zeilenbereiche ohne Bodies)."""
    root = _resolve_workspace(workspace_root)
    target = Path(path)
    if not target.is_absolute():
        target = root / path
    if not target.is_file():
        return f"Datei nicht gefunden: {path}"
    parsed = _parse_file(target)
    rel = _safe_rel(target, root)
    out = [f"{rel} ({len(parsed.lines)} LOC)"]

    def walk(node: Node, indent: int) -> None:
        prefix = "  " * indent
        for child in node.children:
            kind = ITEM_KINDS.get(child.type)
            if kind is None:
                continue
            if not include_private and kind not in {"impl", "mod"} and not _is_public(parsed, child):
                continue
            attrs, start_line = _leading_attrs_and_docs(parsed, child)
            end_line = child.end_point[0] + 1
            attr_str = f" {' '.join(attrs)}" if attrs else ""
            if kind == "struct":
                sig = _signature_line(parsed, child)
                out.append(f"{prefix}[L{start_line}-L{end_line}]{attr_str} {sig}")
                body = child.child_by_field_name("body")
                if body is not None and body.type == "field_declaration_list":
                    for field in body.children:
                        if field.type == "field_declaration":
                            f_text = re.sub(r"\s+", " ", _node_text(parsed, field)).strip().rstrip(",")
                            out.append(f"{prefix}  . {f_text}")
            elif kind == "enum":
                sig = _signature_line(parsed, child)
                out.append(f"{prefix}[L{start_line}-L{end_line}]{attr_str} {sig}")
                body = child.child_by_field_name("body")
                if body is not None:
                    variants = []
                    for v in body.children:
                        if v.type == "enum_variant":
                            v_name = _extract_name(parsed, v)
                            if v_name:
                                variants.append(v_name)
                    if variants:
                        shown = ", ".join(variants[:20])
                        if len(variants) > 20:
                            shown += f", ... (+{len(variants) - 20})"
                        out.append(f"{prefix}  variants: {shown}")
            elif kind in {"impl", "trait", "mod"}:
                sig = _signature_line(parsed, child)
                out.append(f"{prefix}[L{start_line}-L{end_line}]{attr_str} {sig}")
                body = child.child_by_field_name("body")
                if body is not None:
                    walk(body, indent + 1)
            else:
                sig = _signature_line(parsed, child)
                out.append(f"{prefix}[L{start_line}-L{end_line}]{attr_str} {sig}")

    walk(parsed.tree.root_node, 0)
    return "\n".join(out)


@mcp.tool()
def rust_find_symbol(
    query: str,
    kind: str | None = None,
    crate_filter: str | None = None,
    exact: bool = False,
    max_results: int = 40,
    workspace_root: str | None = None,
) -> str:
    """Sucht Rust-Symboldefinitionen ueber alle Crates und #[cfg]-Zweige (ohne Kommentare/Strings)."""
    root = _resolve_workspace(workspace_root)
    search_base = _crate_dir_filter(root, crate_filter)
    q_low = query.lower()
    hits: list[str] = []

    def visit(parsed: ParsedFile, rel: str, node: Node, impl_ctx: str | None) -> None:
        if len(hits) >= max_results:
            return
        for child in node.children:
            if len(hits) >= max_results:
                return
            k = ITEM_KINDS.get(child.type)
            if k is None:
                continue
            name = _extract_name(parsed, child)
            match = (name == query) if exact else (q_low in name.lower())
            if match and (kind is None or k == kind):
                attrs, start_line = _leading_attrs_and_docs(parsed, child)
                end_line = child.end_point[0] + 1
                attr_str = f" {' '.join(attrs)}" if attrs else ""
                ctx_str = f" [in impl {impl_ctx}]" if impl_ctx else ""
                sig = _signature_line(parsed, child)
                hits.append(f"{rel}:L{start_line}-L{end_line} ({k}){ctx_str}{attr_str} {sig}")
            if k in {"impl", "trait", "mod"}:
                body = child.child_by_field_name("body")
                if body is not None:
                    next_ctx = name if k == "impl" else impl_ctx
                    visit(parsed, rel, body, next_ctx)

    for rs in _iter_rs_files(search_base):
        if len(hits) >= max_results:
            break
        parsed = _parse_file(rs)
        visit(parsed, _safe_rel(rs, root), parsed.tree.root_node, None)

    if not hits:
        return f"Keine Definitionen fuer '{query}' gefunden (Basis: {_safe_rel(search_base, root)})."
    header = f"Treffer fuer '{query}' ({len(hits)}{'+' if len(hits) >= max_results else ''}):"
    return "\n".join([header, *hits])


@mcp.tool()
def rust_read_symbol(
    path: str,
    symbol: str,
    impl_type: str | None = None,
    max_lines: int = 160,
    workspace_root: str | None = None,
) -> str:
    """Liest exakt ein Rust-Item (inkl. Doc-Kommentar & Attributen) aus einer Datei."""
    root = _resolve_workspace(workspace_root)
    target = Path(path)
    if not target.is_absolute():
        target = root / path
    if not target.is_file():
        return f"Datei nicht gefunden: {path}"
    parsed = _parse_file(target)
    rel = _safe_rel(target, root)
    matches: list[tuple[int, int, str]] = []

    def visit(node: Node, cur_impl: str | None) -> None:
        for child in node.children:
            k = ITEM_KINDS.get(child.type)
            if k is None:
                continue
            name = _extract_name(parsed, child)
            impl_ok = True
            if impl_type is not None:
                impl_ok = cur_impl is not None and impl_type in cur_impl
            if name == symbol and impl_ok:
                _, start_line = _leading_attrs_and_docs(parsed, child)
                end_line = child.end_point[0] + 1
                matches.append((start_line, end_line, k))
            if k in {"impl", "trait", "mod"}:
                body = child.child_by_field_name("body")
                if body is not None:
                    visit(body, name if k == "impl" else cur_impl)

    visit(parsed.tree.root_node, None)
    if not matches:
        return f"Symbol '{symbol}' nicht gefunden in {rel}."
    start_line, end_line, kind = matches[0]
    slice_end = min(end_line, start_line + max_lines - 1)
    header = f"{rel}:L{start_line}-L{end_line} ({kind} {symbol})"
    numbered = [f"{ln:>4}: {parsed.lines[ln - 1]}" for ln in range(start_line, slice_end + 1)]
    if slice_end < end_line:
        numbered.append(f"... ({end_line - slice_end} weitere Zeilen abgeschnitten; max_lines={max_lines})")
    return "\n".join([header, *numbered])


@mcp.tool()
def rust_find_usages(
    symbol: str,
    crate_filter: str | None = None,
    max_results: int = 50,
    workspace_root: str | None = None,
) -> str:
    """AST-gefilterte Referenzsuche (ohne Kommentare/Strings) mit umgebendem Funktionskontext."""
    root = _resolve_workspace(workspace_root)
    search_base = _crate_dir_filter(root, crate_filter)
    hits: list[str] = []
    seen_lines: set[tuple[str, int]] = set()
    target_bytes = symbol.encode("utf-8")

    def walk(parsed: ParsedFile, rel: str, node: Node) -> None:
        if len(hits) >= max_results:
            return
        stack = [node]
        while stack and len(hits) < max_results:
            cur = stack.pop()
            if cur.type in {"identifier", "type_identifier", "field_identifier"}:
                if parsed.source[cur.start_byte : cur.end_byte] == target_bytes:
                    line_no = cur.start_point[0] + 1
                    key = (rel, line_no)
                    if key not in seen_lines:
                        seen_lines.add(key)
                        ctx = _enclosing_label(parsed, cur)
                        snippet = parsed.lines[line_no - 1].strip()
                        if len(snippet) > 120:
                            snippet = snippet[:117] + "..."
                        hits.append(f"{rel}:{line_no} [{ctx}] {snippet}")
                continue
            if cur.type in {"line_comment", "block_comment", "string_literal", "raw_string_literal"}:
                continue
            for child in reversed(cur.children):
                stack.append(child)

    for rs in _iter_rs_files(search_base):
        if len(hits) >= max_results:
            break
        raw = rs.read_text(encoding="utf-8", errors="replace")
        if symbol not in raw:
            continue
        parsed = _parse_file(rs)
        walk(parsed, _safe_rel(rs, root), parsed.tree.root_node)

    if not hits:
        return f"Keine Verwendungen fuer '{symbol}' gefunden."
    header = f"Verwendungen von '{symbol}' ({len(hits)}{'+' if len(hits) >= max_results else ''}):"
    return "\n".join([header, *hits])


@mcp.tool()
def rust_ferrum_audit(scope: str | None = None, workspace_root: str | None = None) -> str:
    """Ferrum-Invarianten-Scanner: >800 LOC, #[repr(C)], unsafe fn, global_asm!, alloc_zeroed, static mut."""
    root = _resolve_workspace(workspace_root)
    base = _crate_dir_filter(root, scope)
    large_files: list[str] = []
    repr_c: list[str] = []
    unsafe_fns: list[str] = []
    asm_hits: list[str] = []
    alloc_zeroed: list[str] = []
    static_muts: list[str] = []

    for rs in _iter_rs_files(base):
        rel = _safe_rel(rs, root)
        parsed = _parse_file(rs)
        if len(parsed.lines) > 800:
            large_files.append(f"{rel} ({len(parsed.lines)} LOC)")
        for idx, line in enumerate(parsed.lines, 1):
            stripped = line.strip()
            if stripped.startswith("//"):
                continue
            if "alloc_zeroed" in stripped:
                alloc_zeroed.append(f"{rel}:{idx}")
            if "global_asm!" in stripped or "core::arch::asm!" in stripped:
                asm_hits.append(f"{rel}:{idx}")
            if "static mut " in stripped:
                static_muts.append(f"{rel}:{idx} {stripped[:80]}")

        def scan(node: Node) -> None:
            for child in node.children:
                k = ITEM_KINDS.get(child.type)
                if k in {"struct", "enum", "union"}:
                    attrs, start_line = _leading_attrs_and_docs(parsed, child)
                    if any("repr(" in a and "C" in a for a in attrs):
                        repr_c.append(f"{rel}:{start_line} {_extract_name(parsed, child)}")
                elif k == "fn":
                    sig = _signature_line(parsed, child)
                    if "unsafe fn " in sig:
                        unsafe_fns.append(f"{rel}:{child.start_point[0] + 1} {_extract_name(parsed, child)}")
                if k in {"impl", "trait", "mod"}:
                    body = child.child_by_field_name("body")
                    if body is not None:
                        scan(body)

        scan(parsed.tree.root_node)

    def fmt(title: str, items: list[str], limit: int = 25) -> list[str]:
        shown = items[:limit]
        suffix = f" ... (+{len(items) - limit} weitere)" if len(items) > limit else ""
        return [f"\n{title} ({len(items)}){suffix}:", *[f"- {i}" for i in shown]]

    out = [f"Ferrum-Audit: {_safe_rel(base, root)}"]
    out.extend(fmt("Dateien > 800 LOC", large_files))
    out.extend(fmt("#[repr(C*)]-Typen", repr_c))
    out.extend(fmt("unsafe fn", unsafe_fns))
    out.extend(fmt("global_asm!/asm!", asm_hits))
    out.extend(fmt("alloc_zeroed", alloc_zeroed))
    out.extend(fmt("static mut", static_muts))
    return "\n".join(out)


async def _run_self_test() -> int:
    from mcp import ClientSession, StdioServerParameters
    from mcp.client.stdio import stdio_client

    params = StdioServerParameters(
        command=sys.executable,
        args=[str(Path(__file__).resolve())],
    )
    async with stdio_client(params) as (read, write):
        async with ClientSession(read, write) as session:
            await session.initialize()
            tools = await session.list_tools()
            tool_names = {t.name for t in tools.tools}
            expected = {
                "rust_workspace_map",
                "rust_file_outline",
                "rust_find_symbol",
                "rust_read_symbol",
                "rust_find_usages",
                "rust_ferrum_audit",
            }
            assert expected.issubset(tool_names), f"Fehlende Tools: {expected - tool_names}"

            wmap = (await session.call_tool("rust_workspace_map", {})).content[0].text
            assert "ferrum-kernel" in wmap and "ferrum-boot" in wmap, wmap

            splash_raw = (DEFAULT_WORKSPACE / "crates/common/src/splash.rs").read_text(encoding="utf-8")
            outline = (
                await session.call_tool("rust_file_outline", {"path": "crates/common/src/splash.rs"})
            ).content[0].text
            ratio = len(outline) / max(1, len(splash_raw))
            assert "BootScreenRenderer" in outline, "BootScreenRenderer fehlt im splash.rs-Outline"
            print(
                f"OK: splash.rs Outline {len(outline)} B vs. {len(splash_raw)} B "
                f"({(1.0 - ratio) * 100:.1f}% Ersparnis)"
            )

            bootinfo = (
                await session.call_tool("rust_read_symbol", {"path": "crates/common/src/lib.rs", "symbol": "BootInfo"})
            ).content[0].text
            assert "struct BootInfo" in bootinfo, bootinfo

            tramp = (
                await session.call_tool("rust_file_outline", {"path": "crates/boot/src/trampoline32.rs"})
            ).content[0].text
            assert "LOC" in tramp, tramp

            usages = (
                await session.call_tool("rust_find_usages", {"symbol": "route_device_irq"})
            ).content[0].text
            assert "route_device_irq" in usages, usages

            audit = (await session.call_tool("rust_ferrum_audit", {"scope": "crates/kernel"})).content[0].text
            assert "Ferrum-Audit:" in audit, audit

            print("OK: Alle 6 MCP-Tools & stdio-Handshake erfolgreich verifiziert.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="FerrumOS Read-Only Rust-AST-MCP-Server")
    parser.add_argument("--self-test", action="store_true", help="Fuehrt einen stdio-MCP-Selbsttest aus")
    args = parser.parse_args()
    if args.self_test:
        return asyncio.run(_run_self_test())
    mcp.run(transport="stdio")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
