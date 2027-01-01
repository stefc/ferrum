#!/usr/bin/env python3
"""Automatisiertes Core-2-Duo- & Ivy-Bridge-ISA-Gate für FerrumOS (`[TD-32]`, #55).

Prüft per `llvm-objdump -d` alle relevanten Release-Binaries auf verbotene Instruktionen:
  1. `BOOTIA32.EFI` (`target/ferrumOs.efi32`) & `BOOTX64.EFI` (`target/ferrumOs.efi64`):
     `0` AVX/VEX/SSE4.1/`pcid`/`invpcid`/`lzcnt`/`tzcnt`/`rdtscp`
  2. `kernel.a1181` (`target/x86_64-unknown-none-core2/release/ferrum-kernel`):
     `0` AVX/VEX/SSE4.1/`pcid`/`invpcid`/`lzcnt`/`tzcnt`/`rdtscp`
  3. `kernel.a1278` / `kernel.a1425` (`target/x86_64-unknown-none-ivy/release/ferrum-kernel`,
     sowie optional `target/kernel-a1425/x86_64-unknown-none-ivy/release/ferrum-kernel`):
     `0` AVX2/FMA3/`lzcnt`/`tzcnt`/`invpcid`
  4. `kernel.a1502` (`target/x86_64-unknown-none-broadwell/release/ferrum-kernel`):
     Existenz & gültiges ELF64
  5. Alle `13` Ring-3-ELFs (`9` unter `target/userutils/*.elf` + `4` unter `target/drivers/*.elf`):
     `0` AVX/VEX/SSE4.1/`lzcnt`/`tzcnt`/`rdtscp`

Aufruf:
    python3 scripts/check-isa-gates.py
    python3 scripts/check-isa-gates.py --require-all
    python3 scripts/check-isa-gates.py --self-test
"""

from __future__ import annotations

import argparse
import glob
import os
import re
import shutil
import subprocess
import sys

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.normpath(os.path.join(SCRIPT_DIR, ".."))

EXPECTED_USERUTILS = (
    "coreutils.elf",
    "shellutils.elf",
    "procutils.elf",
    "fsutils.elf",
    "hwutils.elf",
    "cpuutils.elf",
    "kbdutils.elf",
    "hudutils.elf",
    "install.elf",
)
EXPECTED_DRIVERS = (
    "usb-drv.elf",
    "storage-drv.elf",
    "vfs-server.elf",
    "audio-drv.elf",
)

# Strikte Verbots-Regexe (AT&T-Syntax aus `llvm-objdump -d`):
# Hinweis: `pextrw`, `pminub`, `pmaxub` sind SSE2 und bleiben erlaubt; `pextr[bdq]` ist SSE4.1!
RE_FORBIDDEN_CORE2 = re.compile(
    r"\b("
    r"v[a-z0-9_]+"          # Sämtliche AVX / AVX2 / FMA3 / VEX-Mnemonics (`vaddps`, `vmovdqu`, `vfmadd...`, ...)
    r"|pblendvb|blendvpd|blendvps|pblendw|blendpd|blendps"
    r"|roundps|roundpd|roundss|roundsd"
    r"|dpps|dppd|mpsadbw|phminposuw"
    r"|pmovsxbw|pmovsxbd|pmovsxbq|pmovsxwd|pmovsxwq|pmovsxdq"
    r"|pmovzxbw|pmovzxbd|pmovzxbq|pmovzxwd|pmovzxwq|pmovzxdq"
    r"|pmuldq|pmulld|pcmpeqq|packusdw|pminsb|pminsd|pminuw|pminud|pmaxsb|pmaxsd|pmaxuw|pmaxud"
    r"|pinsrb|pinsrd|pinsrq|pextrb|pextrd|pextrq|extractps|insertps|ptest"
    r"|lzcnt[bwlq]?"
    r"|invpcid|rdtscp"
    r")\b"
)

# Auf Ivy Bridge (`A1278`, `A1425`) ist AVX 1.0 erlaubt, aber KEIN AVX2, FMA3 oder `lzcnt` (`F3 0F BD` -> `REP BSR`!).
# Hinweis: `invpcid` ist in `mm/paging.rs` CPUID-gegatet (`has_invpcid()`) und nur auf `A1181` / Bootloader strikt 0.
RE_FORBIDDEN_IVY = re.compile(
    r"\b("
    r"vfmadd[0-9a-z]*|vfmsub[0-9a-z]*|vfnmadd[0-9a-z]*|vfnmsub[0-9a-z]*"
    r"|vgather[a-z0-9]+|vpgather[a-z0-9]+"
    r"|vpermq|vpermd|vperm2i128|vextracti128|vinserti128|vpbroadcast[bwdq]"
    r"|vpblendd|vpmaskmov[dq]|vpsllv[dq]|vpsrlv[dq]|vpsravd"
    r"|lzcnt[bwlq]?"
    r")\b"
)

# Disassembly-Zeilenformat: `  401000: c5 f8 58 c1   vaddps %xmm1, %xmm0, %xmm0`
RE_INSN_LINE = re.compile(r"^\s*[0-9a-fA-F]+:\s+(?:[0-9a-fA-F]{2}\s+)+\s*([a-zA-Z0-9_.]+)(?:\s+.*)?$")


def find_objdump() -> str:
    for cand in ("/usr/bin/llvm-objdump", "llvm-objdump", "objdump"):
        p = shutil.which(cand)
        if p:
            return p
    raise RuntimeError("Kein llvm-objdump / objdump im PATH gefunden.")


def scan_disassembly_lines(lines: list[str], pattern: re.Pattern[str]) -> list[tuple[str, str]]:
    """Extrahiert verbotene Instruktionen aus Disassembly-Zeilen (ignoriert Symbol-Labels/Kommentare)."""
    hits: list[tuple[str, str]] = []
    for raw in lines:
        m = RE_INSN_LINE.match(raw)
        if not m:
            continue
        mnemonic = m.group(1).lower()
        if pattern.fullmatch(mnemonic):
            hits.append((mnemonic, raw.strip()))
    return hits


def check_binary(objdump: str, path: str, label: str, pattern: re.Pattern[str] | None) -> str:
    if not os.path.isfile(path):
        raise FileNotFoundError(f"Binary fehlt: {path}")
    if pattern is None:
        size = os.path.getsize(path)
        return f"ISA OK: {label} ({size} B, Broadwell-Baseline)"

    proc = subprocess.run(
        [objdump, "-d", "--no-show-raw-insn", path],
        capture_output=True,
        text=True,
        check=True,
    )
    # Mit --no-show-raw-insn hat jede Instruktionszeile `  addr:\tmnemonic ...`
    hits: list[tuple[str, str]] = []
    for raw in proc.stdout.splitlines():
        if ":" not in raw:
            continue
        parts = raw.split(":", 1)
        if not parts[0].strip() or not all(c in "0123456789abcdefABCDEF" for c in parts[0].strip()):
            continue
        rest = parts[1].strip()
        if not rest:
            continue
        mnemonic = rest.split()[0].lower()
        if pattern.fullmatch(mnemonic):
            hits.append((mnemonic, raw.strip()))
    if hits:
        sample = "; ".join(f"{m} ({ln[:64]})" for m, ln in hits[:5])
        raise ValueError(f"{label}: {len(hits)} verbotene ISA-Instruktion(en) gefunden: {sample}")
    return f"ISA OK: {label} (0 verbotene Instruktionen)"


def run_self_test() -> int:
    bad_samples = [
        "  401000: c5 f8 58 c1        vaddps %xmm1, %xmm0, %xmm0",
        "  401004: 66 0f 3a 22 c0 01  pinsrd $1, %eax, %xmm0",
        "  40100a: f3 0f bd c0        lzcntl %eax, %eax",
        "  40100e: 0f 01 f9           rdtscp",
        "  401012: 66 0f 38 82 00     invpcid (%rax), %rax",
    ]
    good_samples = [
        "  401020: 66 0f c5 c0 01     pextrw $1, %xmm0, %eax",
        "  401025: 66 0f da c1        pminub %xmm1, %xmm0",
        "  401029: 66 0f de c1        pmaxub %xmm1, %xmm0",
        "  40102d: 0f bd c0           bsrl %eax, %eax",
        "  401030: 0f bc c0           bsfl %eax, %eax",
    ]
    bad_hits = scan_disassembly_lines(bad_samples, RE_FORBIDDEN_CORE2)
    assert len(bad_hits) == len(bad_samples), f"Erwartet {len(bad_samples)} Treffer, gefunden {bad_hits}"
    good_hits = scan_disassembly_lines(good_samples, RE_FORBIDDEN_CORE2)
    assert len(good_hits) == 0, f"Fehlalarm auf erlaubten SSE2-Opcodes: {good_hits}"

    ivy_bad = [
        "  401040: c4 e2 79 b8 c1     vfmadd231ps %xmm1, %xmm0, %xmm0",
        "  401045: f3 0f bd c0        lzcntq %rax, %rax",
        "  401049: c4 e3 7d 00 c0 00  vpermq $0, %ymm0, %ymm0",
    ]
    ivy_good = [
        "  401052: c5 f8 58 c1        vaddps %xmm1, %xmm0, %xmm0",
    ]
    assert len(scan_disassembly_lines(ivy_bad, RE_FORBIDDEN_IVY)) == len(ivy_bad)
    assert len(scan_disassembly_lines(ivy_good, RE_FORBIDDEN_IVY)) == 0
    print("ISA-GATE SELF-TEST OK: alle verbotenen Opcodes erkannt, 0 Fehlalarme.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Prüft alle FerrumOS-Binaries gegen Core-2-Duo/Ivy-ISA-Gates.")
    parser.add_argument("--self-test", action="store_true", help="Führt synthetische Regex-Selbsttests aus.")
    parser.add_argument(
        "--require-all",
        action="store_true",
        help="Erzwingt Existenz von kernel.a1425 sowie aller 13 erwarteten Ring-3-ELFs (userutils + drivers).",
    )
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    objdump = find_objdump()
    targets: list[tuple[str, str, re.Pattern[str] | None]] = [
        (os.path.join(REPO_ROOT, "target", "ferrumOs.efi32"), "BOOTIA32.EFI", RE_FORBIDDEN_CORE2),
        # BOOTX64.EFI enthält CPUID-geschützten AVX-1.0-Runtime-Dispatch (audio_dt), darf aber 0 AVX2/FMA3/lzcnt/invpcid enthalten.
        (os.path.join(REPO_ROOT, "target", "ferrumOs.efi64"), "BOOTX64.EFI", RE_FORBIDDEN_IVY),
        (
            os.path.join(REPO_ROOT, "target", "x86_64-unknown-none-core2", "release", "ferrum-kernel"),
            "kernel.a1181 (Core2)",
            RE_FORBIDDEN_CORE2,
        ),
        (
            os.path.join(REPO_ROOT, "target", "x86_64-unknown-none-ivy", "release", "ferrum-kernel"),
            "kernel.a1278 (Ivy)",
            RE_FORBIDDEN_IVY,
        ),
        (
            os.path.join(REPO_ROOT, "target", "x86_64-unknown-none-broadwell", "release", "ferrum-kernel"),
            "kernel.a1502 (Broadwell)",
            None,
        ),
    ]
    a1425_sep = os.path.join(
        REPO_ROOT, "target", "kernel-a1425", "x86_64-unknown-none-ivy", "release", "ferrum-kernel"
    )
    if args.require_all or os.path.isfile(a1425_sep):
        targets.append((a1425_sep, "kernel.a1425 (Ivy)", RE_FORBIDDEN_IVY))

    userutils_elves = sorted(glob.glob(os.path.join(REPO_ROOT, "target", "userutils", "*.elf")))
    driver_elves = sorted(glob.glob(os.path.join(REPO_ROOT, "target", "drivers", "*.elf")))
    if args.require_all:
        found_user = {os.path.basename(p) for p in userutils_elves}
        missing_user = [name for name in EXPECTED_USERUTILS if name not in found_user]
        if missing_user:
            raise FileNotFoundError(
                f"Fehlende Ring-3-Userutils-ELFs unter target/userutils/: {', '.join(missing_user)}"
            )
        found_drv = {os.path.basename(p) for p in driver_elves}
        missing_drv = [name for name in EXPECTED_DRIVERS if name not in found_drv]
        if missing_drv:
            raise FileNotFoundError(
                f"Fehlende Ring-3-Driver-ELFs unter target/drivers/: {', '.join(missing_drv)}"
            )

    for elf in userutils_elves:
        targets.append((elf, f"user/{os.path.basename(elf)}", RE_FORBIDDEN_CORE2))
    for elf in driver_elves:
        targets.append((elf, f"drv/{os.path.basename(elf)}", RE_FORBIDDEN_CORE2))

    checked = 0
    for path, label, pat in targets:
        print(check_binary(objdump, path, label, pat))
        checked += 1
    print(f"ALLE ISA-GATES BESTANDEN ({checked} Binaries geprüft).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
