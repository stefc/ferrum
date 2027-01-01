#!/usr/bin/env python3
"""Prüft Stack-Layout und Stack-Frame-Größen aller Release-Kernel-ELF64-Binaries.

Anforderungen (M6 Phase 1):
- `__stack_top - __stack_bottom == 16384` (16 KiB Kernel-Stack)
- `__stack_bottom - __stack_guard_page == 4096` (4 KiB Guard-Page)
- Keine Funktion darf `> 2048` Bytes Stack-Frame reservieren
- `kernel_main` darf `<= 1536` Bytes Stack-Frame reservieren

Nutzt ausschließlich die Python-3-Standardbibliothek sowie `llvm-objdump`/`objdump`
und `llvm-nm`/`nm` (automatische Erkennung im Rustup-Sysroot oder System-`PATH`).
"""

from __future__ import annotations

import glob
import os
import re
import shutil
import subprocess
import sys

EXPECTED_STACK_BYTES = 16384
EXPECTED_GUARD_BYTES = 4096
MAX_FN_FRAME_BYTES = 2048
MAX_KERNEL_MAIN_BYTES = 1536
TOP_N = 10

# Beispiel-Ausgaben:
#   llvm-objdump -d:
#     0000000004001234 <kernel_main>:
#     4001240: 48 81 ec d8 03 00 00    subq    $0x3d8, %rsp
#     4001240: 48 81 ec d8 03 00 00    sub     rsp, 0x3d8
#     4001240: 48 83 c4 80             addq    $-0x80, %rsp
#   objdump -d:
#     0000000004001234 <kernel_main>:
#     4001240: 48 81 ec d8 03 00 00    sub    $0x3d8,%rsp
#     4001240: 48 83 c4 80             add    $0xffffffffffffff80,%rsp
RE_FN_HEADER = re.compile(r"^[0-9a-fA-F]+\s+<([^>]+)>:\s*$")
RE_SUB_RSP_ATT = re.compile(r"\bsubq?\s+\$(0x[0-9a-fA-F]+|\d+),\s*%rsp\b")
RE_SUB_RSP_INTEL = re.compile(r"\bsub\s+rsp,\s*(0x[0-9a-fA-F]+|\d+)\b")
RE_ADD_RSP_ATT = re.compile(r"\baddq?\s+\$(-?0x[0-9a-fA-F]+|-?\d+),\s*%rsp\b")
RE_ADD_RSP_INTEL = re.compile(r"\badd\s+rsp,\s*(-?0x[0-9a-fA-F]+|-?\d+)\b")
RE_CALL_TARGET = re.compile(r"\bcallq?\s+(?:0x)?[0-9a-fA-F]+\s+<([^>+]+)>")
RE_NM_LINE = re.compile(r"^([0-9a-fA-F]+)\s+[A-Za-z]\s+(\S+)\s*$")


def find_rustup_llvm_bin() -> str | None:
    """Sucht den `llvm-tools`-bin-Ordner im aktiven Rustup-Sysroot."""
    rustc = shutil.which("rustc")
    if not rustc:
        return None
    try:
        sysroot = subprocess.check_output(
            [rustc, "--print", "sysroot"], text=True, stderr=subprocess.DEVNULL
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return None
    pattern = os.path.join(sysroot, "lib", "rustlib", "*", "bin")
    for candidate in sorted(glob.glob(pattern)):
        if os.path.isdir(candidate):
            return candidate
    return None


def find_tool(candidates: list[str], extra_dir: str | None) -> str | None:
    if extra_dir:
        for name in candidates:
            path = os.path.join(extra_dir, name)
            if os.path.isfile(path) and os.access(path, os.X_OK):
                return path
    for name in candidates:
        path = shutil.which(name)
        if path:
            return path
    return None


def parse_signed_i64(token: str) -> int:
    val = int(token, 0)
    if val >= (1 << 63):
        val -= 1 << 64
    return val


def read_stack_symbols(nm_tool: str, elf_path: str) -> dict[str, int]:
    out = subprocess.check_output([nm_tool, elf_path], text=True)
    syms: dict[str, int] = {}
    targets = {"__stack_guard_page", "__stack_bottom", "__stack_top"}
    for line in out.splitlines():
        m = RE_NM_LINE.match(line.strip())
        if not m:
            continue
        addr_s, name = m.groups()
        if name in targets:
            syms[name] = int(addr_s, 16)
    return syms


def analyze_frames_and_calls(
    objdump_tool: str, elf_path: str
) -> tuple[list[tuple[str, int]], dict[str, set[str]]]:
    out = subprocess.check_output([objdump_tool, "-d", elf_path], text=True)
    frames: dict[str, int] = {}
    calls: dict[str, set[str]] = {}
    cur_fn: str | None = None
    cur_bytes = 0

    for line in out.splitlines():
        m_fn = RE_FN_HEADER.match(line.strip())
        if m_fn:
            if cur_fn is not None:
                frames[cur_fn] = max(frames.get(cur_fn, 0), cur_bytes)
            cur_fn = m_fn.group(1)
            cur_bytes = 0
            calls.setdefault(cur_fn, set())
            continue

        if cur_fn is None:
            continue

        m_call = RE_CALL_TARGET.search(line)
        if m_call:
            callee = m_call.group(1)
            if callee != cur_fn:
                calls.setdefault(cur_fn, set()).add(callee)
            continue

        m_sub = RE_SUB_RSP_ATT.search(line) or RE_SUB_RSP_INTEL.search(line)
        if m_sub:
            amt = int(m_sub.group(1), 0)
            if 0 < amt < (1 << 31):
                cur_bytes += amt
            continue

        m_add = RE_ADD_RSP_ATT.search(line) or RE_ADD_RSP_INTEL.search(line)
        if m_add:
            delta = parse_signed_i64(m_add.group(1))
            if delta < 0:
                cur_bytes += -delta

    if cur_fn is not None:
        frames[cur_fn] = max(frames.get(cur_fn, 0), cur_bytes)

    ranked = sorted(frames.items(), key=lambda kv: (-kv[1], kv[0]))
    return ranked, calls


def compute_heaviest_call_chain(
    root: str,
    frame_map: dict[str, int],
    calls: dict[str, set[str]],
    memo: dict[str, tuple[int, list[str]]],
    visiting: set[str],
) -> tuple[int, list[str], int]:
    """Berechnet die schwerste statische Call-Chain ab `root` (mit Zyklenerkennung)."""
    if root in memo:
        b, p = memo[root]
        return b, p, 0
    if root in visiting:
        return 0, [], 1

    visiting.add(root)
    own = frame_map.get(root, 0) + 8  # +8 B Rücksprungadresse pro Call-Ebene
    best_sub = 0
    best_path: list[str] = []
    cycles = 0
    for callee in sorted(calls.get(root, ())):
        if callee not in frame_map:
            continue
        sub_b, sub_p, c = compute_heaviest_call_chain(
            callee, frame_map, calls, memo, visiting
        )
        cycles += c
        if sub_b > best_sub:
            best_sub = sub_b
            best_path = sub_p
    visiting.remove(root)
    total = own + best_sub
    path = [root] + best_path
    # Memoisierung auch bei beschnittenen Zyklen, um exponentielles Backtracking
    # über Formatierungs-/Panic-Graphen in großen Release-Binaries zu vermeiden.
    memo[root] = (total, path)
    return total, path, cycles


def discover_kernels(args: list[str]) -> list[str]:
    if args:
        return args
    found = sorted(glob.glob("target/x86_64-unknown-none-*/release/ferrum-kernel"))
    a1425_sep = "target/kernel-a1425/x86_64-unknown-none-ivy/release/ferrum-kernel"
    if a1425_sep not in found:
        found.append(a1425_sep)
    return [p for p in found if os.path.isfile(p)]


def check_kernel(elf_path: str, objdump_tool: str, nm_tool: str) -> bool:
    ok = True
    print(f"=== {elf_path} ===")

    syms = read_stack_symbols(nm_tool, elf_path)
    missing = [
        s
        for s in ("__stack_guard_page", "__stack_bottom", "__stack_top")
        if s not in syms
    ]
    if missing:
        print(f"  [FEHLER] Fehlende Stack-Symbole: {', '.join(missing)}")
        ok = False
    else:
        guard = syms["__stack_guard_page"]
        bottom = syms["__stack_bottom"]
        top = syms["__stack_top"]
        guard_size = bottom - guard
        stack_size = top - bottom
        print(
            f"  Stack-Symbole: guard=0x{guard:X} bottom=0x{bottom:X} top=0x{top:X} "
            f"| guard={guard_size} B stack={stack_size} B"
        )
        if guard_size != EXPECTED_GUARD_BYTES:
            print(
                f"  [FEHLER] Guard-Page-Größe {guard_size} B != {EXPECTED_GUARD_BYTES} B"
            )
            ok = False
        if stack_size != EXPECTED_STACK_BYTES:
            print(
                f"  [FEHLER] Kernel-Stack-Größe {stack_size} B != {EXPECTED_STACK_BYTES} B"
            )
            ok = False

    ranked, calls = analyze_frames_and_calls(objdump_tool, elf_path)
    frame_map = dict(ranked)
    print(f"  Top-{TOP_N} Stack-Frames:")
    for name, sz in ranked[:TOP_N]:
        flag = ""
        if sz > MAX_FN_FRAME_BYTES:
            flag = f"  <-- FEHLER (>{MAX_FN_FRAME_BYTES} B)"
        elif name == "kernel_main" and sz > MAX_KERNEL_MAIN_BYTES:
            flag = f"  <-- FEHLER (>{MAX_KERNEL_MAIN_BYTES} B)"
        print(f"    {sz:6d} B  {name}{flag}")

    # Statische Call-Chain-Tiefenanalyse (Entscheidungsbasis für 8-KiB-/16-KiB-Stacks in M11)
    memo: dict[str, tuple[int, list[str]]] = {}
    if "kernel_main" in frame_map:
        km_chain_b, km_chain_p, km_cyc = compute_heaviest_call_chain(
            "kernel_main", frame_map, calls, memo, set()
        )
        print(
            f"  Call-Chain ab kernel_main: {km_chain_b} B (Tiefe={len(km_chain_p)}, "
            f"beschnittene Zyklen={km_cyc})"
        )
        print(f"    Pfad: {' -> '.join(km_chain_p[:6])}" + (" -> ..." if len(km_chain_p) > 6 else ""))
    best_global_b = 0
    best_global_p: list[str] = []
    for name in frame_map:
        b, p, _ = compute_heaviest_call_chain(name, frame_map, calls, memo, set())
        if b > best_global_b:
            best_global_b = b
            best_global_p = p
    if best_global_p:
        print(
            f"  Global schwerste Call-Chain: {best_global_b} B (Tiefe={len(best_global_p)})"
        )
        print(
            f"    Pfad: {' -> '.join(best_global_p[:6])}"
            + (" -> ..." if len(best_global_p) > 6 else "")
        )
        if best_global_b > EXPECTED_STACK_BYTES:
            print(
                f"  [HINWEIS] Statische Worst-Case-Call-Chain ({best_global_b} B) "
                f"überschreitet {EXPECTED_STACK_BYTES} B (Live-Watermark via 'mem' prüfen)."
            )

    for name, sz in ranked:
        if sz > MAX_FN_FRAME_BYTES:
            print(
                f"  [FEHLER] Funktion '{name}' überschreitet Limit: "
                f"{sz} B > {MAX_FN_FRAME_BYTES} B"
            )
            ok = False
        if name == "kernel_main" and sz > MAX_KERNEL_MAIN_BYTES:
            print(
                f"  [FEHLER] 'kernel_main' überschreitet Limit: "
                f"{sz} B > {MAX_KERNEL_MAIN_BYTES} B"
            )
            ok = False

    # Auch wenn kernel_main nicht in den Top-N wäre, explizit prüfen/melden:
    km_bytes = next((sz for n, sz in ranked if n == "kernel_main"), None)
    if km_bytes is None:
        print("  [FEHLER] Symbol 'kernel_main' im Disassembly nicht gefunden")
        ok = False
    elif not any(n == "kernel_main" for n, _ in ranked[:TOP_N]):
        print(f"  kernel_main: {km_bytes:6d} B (Limit <= {MAX_KERNEL_MAIN_BYTES} B)")

    return ok


def main() -> int:
    sys.setrecursionlimit(10000)
    kernels = discover_kernels(sys.argv[1:])
    if not kernels:
        print(
            "[FEHLER] Keine Release-Kernel gefunden "
            "(erwartet: target/x86_64-unknown-none-*/release/ferrum-kernel "
            "oder target/kernel-a1425/x86_64-unknown-none-ivy/release/ferrum-kernel).",
            file=sys.stderr,
        )
        return 1

    extra_dir = find_rustup_llvm_bin()
    objdump_tool = find_tool(["llvm-objdump", "objdump"], extra_dir)
    nm_tool = find_tool(["llvm-nm", "nm"], extra_dir)
    if not objdump_tool or not nm_tool:
        print(
            "[FEHLER] Benötigtes Tool fehlt (llvm-objdump/objdump oder llvm-nm/nm).",
            file=sys.stderr,
        )
        return 1

    print(f"Nutze objdump={objdump_tool}, nm={nm_tool}")
    all_ok = True
    for k in kernels:
        if not check_kernel(k, objdump_tool, nm_tool):
            all_ok = False

    if not all_ok:
        print("\n[FEHLER] Stack-Budget-Prüfung fehlgeschlagen!", file=sys.stderr)
        return 1
    print("\n[OK] Alle Stack-Budget-Prüfungen bestanden.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
