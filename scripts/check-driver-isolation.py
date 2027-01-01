#!/usr/bin/env python3
"""Statisches `llvm-nm`-Gate für Microkernel Phase B (`M12` Phase 6).

Prüft alle 4 Bare-Metal-Kernel-ELFs (`a1181`, `a1278`, `a1425`, `a1502`) auf Symbole aus den
ausgelagerten Hardware-Treiber-Crates (`ferrum_hal_usb`, `ferrum_hal_storage`, `ferrum_hal_fs`,
`ferrum_hal_audio`). Mit `--strict` schlägt das Skript fehl, sobald ein Treibersymbol noch in
Ring 0 vorhanden ist.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys

FORBIDDEN_CRATES = (
    "ferrum_hal_usb",
    "ferrum_hal_storage",
    "ferrum_hal_fs",
    "ferrum_hal_audio",
    "ferrum_install_fs",
)

DEFAULT_KERNELS = [
    ("a1181", "target/x86_64-unknown-none-core2/release/ferrum-kernel"),
    ("a1278", "target/x86_64-unknown-none-ivy/release/ferrum-kernel"),
    ("a1425", "target/kernel-a1425/x86_64-unknown-none-ivy/release/ferrum-kernel"),
    ("a1502", "target/x86_64-unknown-none-broadwell/release/ferrum-kernel"),
]


def find_nm() -> str:
    for cand in ("/usr/bin/llvm-nm", shutil.which("llvm-nm"), shutil.which("nm")):
        if cand and os.path.isfile(cand):
            return cand
    raise RuntimeError("Weder llvm-nm noch nm gefunden.")


def main() -> int:
    parser = argparse.ArgumentParser(description="Prüft Ring-0-Kernel-ELFs auf Treiber-HAL-Symbole")
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Exit-Code 1, sobald irgendein verbotenes Treiber-HAL-Symbol gefunden wird",
    )
    parser.add_argument(
        "--require-all",
        action="store_true",
        help="Exit-Code 1, falls eines der 4 erwarteten Kernel-ELFs fehlt",
    )
    args = parser.parse_args()

    nm = find_nm()
    pat = re.compile("|".join(FORBIDDEN_CRATES))
    total_hits = 0
    missing: list[str] = []

    for label, path in DEFAULT_KERNELS:
        if not os.path.isfile(path):
            if args.require_all:
                print(f"[FEHLER] {label}: {path} nicht vorhanden", file=sys.stderr)
                missing.append(f"{label} ({path})")
            else:
                print(f"[SKIP] {label}: {path} nicht vorhanden")
            continue
        out = subprocess.check_output([nm, "--defined-only", path], text=True, errors="replace")
        counts = {c: 0 for c in FORBIDDEN_CRATES}
        for line in out.splitlines():
            m = pat.search(line)
            if m:
                counts[m.group(0)] += 1
        subtotal = sum(counts.values())
        total_hits += subtotal
        detail = ", ".join(f"{k}={v}" for k, v in counts.items())
        print(f"[NM] {label} ({path}): total={subtotal} ({detail})")

    if missing:
        print(
            f"DRIVER-ISOLATION GATE FAILED: fehlende Kernel-ELFs: {', '.join(missing)}.",
            file=sys.stderr,
        )
        return 1
    if args.strict and total_hits > 0:
        print(f"STRICT DRIVER-ISOLATION GATE FAILED: {total_hits} Ring-0-HAL-Symbole verblieben.", file=sys.stderr)
        return 1
    print(f"Driver-Isolation-Audit abgeschlossen (total_ring0_hal_symbols={total_hits}).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
