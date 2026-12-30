#!/usr/bin/env python3
"""Deterministischer Generator für die produktiven FerrumOS-FGF-v1.0-Fonts.

Erzeugt ausschließlich mit der Python-3-Standardbibliothek und `scripts/fgf-encoder.py`:
  1. `target/fonts/boot.fgf` (`FGF v1.0`, Tier 1 Small, `U8`, `y_axis_down=True`,
     proportional, `SYNTH_STYLES=True`, `0` kubische Béziers):
     ASCII `0x20..=0x7E`, Markenglyphen `Ϝ` (`U+03DC`), `Ω` (`U+03A9`), `Σ` (`U+03A3`),
     `·`, `°`, `µ`, `ÄÖÜßäöü€` sowie 2-Byte-`KIND_DERIVED` (`²`, `³`, `₂`).
  2. `target/fonts/jetbrains-mono.fgf` (`FGF v1.0`, Tier 2/3 Medium/Large, `I12_EM`,
     `y_axis_down=False`, monospace `600`, `SYNTH_STYLES=True`):
     Vollständiger JetBrains-Mono-Basiszeichensatz aus `assets/fonts/jetbrains-mono-source.json`,
     Markenglyphen `Ϝ`/`Ω`/`Σ`, `SUBR`-Subroutinen, `EXT_METRICS` (Double-Width),
     `EXT_HINT` (BlueZones & StemSnap), `EXT_KERN_LIGA` (`->`, `=>`, `!=`, `<=`, `>=`, `==`),
     kuratierte Nerd-Font-PUA-Icons (`U+E0A0..`, `U+F000..`, `✓`, `✗`) mit `LP`/`CR`/`EA`/`A`/`CIRC`
     sowie mehrfarbiges `EXT_COLR`-Emblem (`U+E700`).

Aufruf:
    python3 scripts/build-fgf-fonts.py --out-dir target/fonts
    python3 scripts/build-fgf-fonts.py --check
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import math
import os
import re
import struct
import sys

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.normpath(os.path.join(SCRIPT_DIR, ".."))
FONT_RS_PATH = os.path.join(REPO_ROOT, "crates", "common", "src", "font.rs")
JB_JSON_PATH = os.path.join(REPO_ROOT, "assets", "fonts", "jetbrains-mono-source.json")


def _load_fgf_encoder():
    mod_path = os.path.join(SCRIPT_DIR, "fgf-encoder.py")
    spec = importlib.util.spec_from_file_location("ferrum_fgf_encoder", mod_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Konnte {mod_path} nicht laden.")
    mod = importlib.util.module_from_spec(spec)
    sys.modules["ferrum_fgf_encoder"] = mod
    spec.loader.exec_module(mod)
    return mod


def _rdp_simplify(pts: list[tuple[int, int]], eps: float) -> list[tuple[int, int]]:
    """Ramer-Douglas-Peucker-Vereinfachung für geschlossene Polygonkonturen."""
    if len(pts) <= 4:
        return pts

    def perp_dist(p: tuple[int, int], a: tuple[int, int], b: tuple[int, int]) -> float:
        dx, dy = b[0] - a[0], b[1] - a[1]
        if dx == 0 and dy == 0:
            return math.hypot(p[0] - a[0], p[1] - a[1])
        return abs(dx * (a[1] - p[1]) - (a[0] - p[0]) * dy) / math.hypot(dx, dy)

    def rdp(seg: list[tuple[int, int]]) -> list[tuple[int, int]]:
        if len(seg) <= 2:
            return seg
        max_d = -1.0
        idx = 0
        for i in range(1, len(seg) - 1):
            d = perp_dist(seg[i], seg[0], seg[-1])
            if d > max_d:
                max_d = d
                idx = i
        if max_d > eps:
            left = rdp(seg[: idx + 1])
            right = rdp(seg[idx:])
            return left[:-1] + right
        return [seg[0], seg[-1]]

    p0 = pts[0]
    far_i = max(range(1, len(pts)), key=lambda i: (pts[i][0] - p0[0]) ** 2 + (pts[i][1] - p0[1]) ** 2)
    h1 = rdp(pts[: far_i + 1])
    h2 = rdp(pts[far_i:] + [pts[0]])
    merged = h1[:-1] + h2[:-1]
    return merged if len(merged) >= 3 else pts[:3]


def _encode_polygon_contours(
    fgf,
    contours: list[list[tuple[int, int]]],
    coord_fmt: int,
    w_op: int,
    op_inv: dict[int, int],
    cadv: int = 0,
    adv_val: int = 0,
    max_bits: int = 3900,
) -> tuple[bytes, int]:
    """Kodiert geschlossene Polygonkonturen als FGF-Bitstream (`M`/`HV`/`L`/`Z`) innerhalb `max_bits`."""
    wc = fgf.COORD_BITS[coord_fmt]

    def try_encode(cur_contours: list[list[tuple[int, int]]]) -> tuple[bytes, int]:
        bw = fgf.BitWriter()
        if cadv:
            bw.write_u(adv_val, wc)
        for pts in cur_contours:
            if len(pts) < 3:
                continue
            x0, y0 = pts[0]
            bw.write_u(op_inv[fgf.OP_M], w_op)
            bw.write_c(x0, coord_fmt)
            bw.write_c(y0, coord_fmt)
            cx, cy = x0, y0
            for nx, ny in pts[1:]:
                if nx == cx and ny == cy:
                    continue
                if ny == cy and fgf.OP_HV in op_inv:
                    bw.write_u(op_inv[fgf.OP_HV], w_op)
                    bw.write_u(0, 1)
                    bw.write_c(nx, coord_fmt)
                elif nx == cx and fgf.OP_HV in op_inv:
                    bw.write_u(op_inv[fgf.OP_HV], w_op)
                    bw.write_u(1, 1)
                    bw.write_c(ny, coord_fmt)
                else:
                    bw.write_u(op_inv[fgf.OP_L], w_op)
                    bw.write_c(nx, coord_fmt)
                    bw.write_c(ny, coord_fmt)
                cx, cy = nx, ny
            bw.write_u(op_inv[fgf.OP_Z], w_op)
        return bw.to_bytes(), bw.bit_len()

    for eps in (0.0, 2.5, 5.0, 9.0, 15.0, 24.0):
        cand = contours if eps == 0.0 else [_rdp_simplify(c, eps) for c in contours]
        blob, blen = try_encode(cand)
        if blen <= max_bits:
            return blob, blen
    raise ValueError(f"Glyphe überschreitet max_bits={max_bits} trotz Vereinfachung ({blen} Bits)")


def _parse_font_rs_glyphs() -> tuple[dict[str, list[tuple[str, list[tuple[int, int]]]]], dict[int, tuple[int, str]]]:
    """Parst die bestehenden, lizenzreinen Vektor-Glyphen aus `crates/common/src/font.rs`."""
    text = open(FONT_RS_PATH, "r", encoding="utf-8").read()

    const_ops: dict[str, list[tuple[str, list[tuple[int, int]]]]] = {}
    for m in re.finditer(r"const\s+([A-Z0-9_]+)\s*:\s*&\[u8\]\s*=\s*&\[(.*?)\];", text, re.S):
        name = m.group(1)
        body = m.group(2)
        tokens = re.findall(r"\b([MLQ])\b|p\(\s*(\d+)\s*,\s*(\d+)\s*\)", body)
        ops: list[tuple[str, list[tuple[int, int]]]] = []
        i = 0
        while i < len(tokens):
            op = tokens[i][0]
            if op in ("M", "L") and i + 1 < len(tokens) and tokens[i + 1][1]:
                ops.append((op, [(int(tokens[i + 1][1]), int(tokens[i + 1][2]))]))
                i += 2
            elif op == "Q" and i + 2 < len(tokens) and tokens[i + 1][1] and tokens[i + 2][1]:
                ops.append(
                    (
                        "Q",
                        [
                            (int(tokens[i + 1][1]), int(tokens[i + 1][2])),
                            (int(tokens[i + 2][1]), int(tokens[i + 2][2])),
                        ],
                    )
                )
                i += 3
            else:
                i += 1
        const_ops[name] = ops

    cp_map: dict[int, tuple[int, str]] = {}
    for m in re.finditer(
        r"b'((?:\\.|[^'\\]))'\s*=>\s*Glyph\s*\{\s*advance:\s*(\d+)\s*,\s*ops:\s*([A-Z0-9_]+)\s*,?\s*\}",
        text,
    ):
        ch_lit, adv_s, op_name = m.group(1), m.group(2), m.group(3)
        if ch_lit == r"\\":
            cp = ord("\\")
        elif ch_lit == r"\'":
            cp = ord("'")
        else:
            cp = ord(ch_lit)
        cp_map[cp] = (int(adv_s), op_name)

    cp_map[0x03DC] = (12, "TG_DIGAMMA")
    cp_map[0x03A9] = (14, "TG_OMEGA")
    cp_map[0x03A3] = (12, "TG_SIGMA")
    cp_map[0x00B7] = (5, "G_MIDDOT")

    return const_ops, cp_map


def _encode_derived(base_gid: int, preset: int) -> tuple[bytes, int]:
    """Erzeugt einen normativen `KIND_DERIVED`-Record (2 B bei `base_gid < 256`, sonst 3 B)."""
    if base_gid < 256:
        return struct.pack("<BB", preset & 0x0F, base_gid), 2
    return struct.pack("<BH", (preset & 0x0F) | 0x10, base_gid), 3


def build_boot_fgf(fgf) -> bytes:
    """Erzeugt `boot.fgf` (FGF v1.0, Tier 1 Small, `U8`, `y_axis_down=True`, proportional)."""
    const_ops, cp_map = _parse_font_rs_glyphs()

    op_list = [fgf.OP_M, fgf.OP_L, fgf.OP_HV, fgf.OP_Z, fgf.OP_Q, fgf.OP_A, fgf.OP_CIRC]
    w_op, _lut, op_inv = fgf.opcode_mapping(sum(1 << op for op in op_list))
    coord_fmt = 2  # U8_POINT (0..255)

    glyphs: list[tuple[int, int, int, int, int, int, bytes, int]] = []
    SCALE = 10

    def encode_font_rs_ops(
        adv_units: int,
        ops: list[tuple[str, list[tuple[int, int]]]],
        req_tier: int = 0,
    ) -> tuple[int, int, int, int, int, bytes, int]:
        if not ops:
            return (0, 0, 0, 0, req_tier, b"", 0)
        bw = fgf.BitWriter()
        bw.write_u(min(255, adv_units * SCALE), 8)
        cx, cy = 0, 0
        for kind, pts in ops:
            if kind == "M":
                x, y = min(255, pts[0][0] * SCALE), min(255, pts[0][1] * SCALE)
                bw.write_u(op_inv[fgf.OP_M], w_op)
                bw.write_u(x, 8)
                bw.write_u(y, 8)
                cx, cy = x, y
            elif kind == "L":
                x, y = min(255, pts[0][0] * SCALE), min(255, pts[0][1] * SCALE)
                if y == cy:
                    bw.write_u(op_inv[fgf.OP_HV], w_op)
                    bw.write_u(0, 1)
                    bw.write_u(x, 8)
                elif x == cx:
                    bw.write_u(op_inv[fgf.OP_HV], w_op)
                    bw.write_u(1, 1)
                    bw.write_u(y, 8)
                else:
                    bw.write_u(op_inv[fgf.OP_L], w_op)
                    bw.write_u(x, 8)
                    bw.write_u(y, 8)
                cx, cy = x, y
            elif kind == "Q":
                qx, qy = min(255, pts[0][0] * SCALE), min(255, pts[0][1] * SCALE)
                ex, ey = min(255, pts[1][0] * SCALE), min(255, pts[1][1] * SCALE)
                bw.write_u(op_inv[fgf.OP_Q], w_op)
                bw.write_u(qx, 8)
                bw.write_u(qy, 8)
                bw.write_u(ex, 8)
                bw.write_u(ey, 8)
                cx, cy = ex, ey
        return (1, 0, 0, 1, req_tier, bw.to_bytes(), bw.bit_len())

    # 1. `.notdef` (U+0000): Rechteck-Box (Tier 0)
    bw = fgf.BitWriter()
    bw.write_u(100, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(10, 8); bw.write_u(10, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_u(90, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_u(140, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_u(10, 8)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    glyphs.append((0x0000, 1, 0, 0, 1, 0, bw.to_bytes(), bw.bit_len()))

    # 2. Space (U+0020): KIND_EMPTY
    glyphs.append((0x0020, 0, 0, 0, 0, 0, b"", 0))

    # 3. Alle ASCII-Glyphen 0x21..=0x7E + Ϝ + Σ aus `font.rs`
    for cp in list(range(0x21, 0x7F)) + [0x03DC, 0x03A3]:
        if cp in cp_map:
            adv, op_name = cp_map[cp]
            ops = const_ops.get(op_name, [])
            kind, smode, sjoin, cadv, rtier, blob, blen = encode_font_rs_ops(adv, ops, req_tier=0)
            glyphs.append((cp, kind, smode, sjoin, cadv, rtier, blob, blen))

    # 4. `Ω` (U+03A9): Tier 1 mit `SYM_VERT` (sym_mode=1, sym_join=1) + `OP_A` (Kreisbogen)
    bw = fgf.BitWriter()
    bw.write_u(140, 8)  # advance = 140
    bw.write_u(140, 9)  # sym_axis_x = 70.0 (2*x in u9)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(10, 8); bw.write_u(140, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_u(44, 8)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_u(22, 8); bw.write_u(102, 8)
    bw.write_u(op_inv[fgf.OP_A], w_op); bw.write_u(70, 8); bw.write_u(8, 8); bw.write_i(42, 8)
    glyphs.append((0x03A9, 1, 1, 1, 1, 1, bw.to_bytes(), bw.bit_len()))

    # 5. `·` (U+00B7) & `°` (U+00B0): Tier 1 `OP_CIRC` (`cx, cy, r, ccw`)
    for cp, adv, cx, cy, rad in ((0x00B7, 50, 25, 70, 12), (0x00B0, 60, 30, 28, 18)):
        bw = fgf.BitWriter()
        bw.write_u(adv, 8)
        bw.write_u(op_inv[fgf.OP_CIRC], w_op)
        bw.write_u(cx, 8); bw.write_u(cy, 8); bw.write_u(rad, 8); bw.write_u(1, 1)
        glyphs.append((cp, 1, 0, 0, 1, 1, bw.to_bytes(), bw.bit_len()))

    # 6. Deutsche Umlaute (`Ä Ö Ü ä ö ü`) als kompakte Tier-1-Glyphen mit `OP_CIRC`-Punkten
    umlaut_bases = [
        (0x00C4, ord("A"), 28, 72, 12),
        (0x00D6, ord("O"), 30, 70, 12),
        (0x00DC, ord("U"), 30, 70, 12),
        (0x00E4, ord("a"), 25, 65, 32),
        (0x00F6, ord("o"), 28, 72, 32),
        (0x00FC, ord("u"), 28, 72, 32),
    ]
    for cp, base_cp, lx, rx, dot_y in umlaut_bases:
        adv, op_name = cp_map[base_cp]
        ops = const_ops.get(op_name, [])
        bw = fgf.BitWriter()
        bw.write_u(min(255, adv * SCALE), 8)
        for kind, pts in ops:
            if kind == "M":
                x, y = min(255, pts[0][0] * SCALE), min(255, pts[0][1] * SCALE)
                bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(x, 8); bw.write_u(y, 8)
            elif kind == "L":
                x, y = min(255, pts[0][0] * SCALE), min(255, pts[0][1] * SCALE)
                bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_u(x, 8); bw.write_u(y, 8)
            elif kind == "Q":
                qx, qy = min(255, pts[0][0] * SCALE), min(255, pts[0][1] * SCALE)
                ex, ey = min(255, pts[1][0] * SCALE), min(255, pts[1][1] * SCALE)
                bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_u(qx, 8); bw.write_u(qy, 8); bw.write_u(ex, 8); bw.write_u(ey, 8)
        bw.write_u(op_inv[fgf.OP_CIRC], w_op); bw.write_u(lx, 8); bw.write_u(dot_y, 8); bw.write_u(7, 8); bw.write_u(1, 1)
        bw.write_u(op_inv[fgf.OP_CIRC], w_op); bw.write_u(rx, 8); bw.write_u(dot_y, 8); bw.write_u(7, 8); bw.write_u(1, 1)
        glyphs.append((cp, 1, 0, 0, 1, 1, bw.to_bytes(), bw.bit_len()))

    # `µ` (U+00B5), `€` (U+20AC), `ß` (U+00DF)
    bw = fgf.BitWriter()
    bw.write_u(100, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(15, 8); bw.write_u(160, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_u(50, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(15, 8); bw.write_u(115, 8)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_u(45, 8); bw.write_u(145, 8); bw.write_u(80, 8); bw.write_u(115, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(80, 8); bw.write_u(50, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_u(140, 8)
    glyphs.append((0x00B5, 1, 0, 0, 1, 0, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    bw.write_u(110, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(95, 8); bw.write_u(25, 8)
    bw.write_u(op_inv[fgf.OP_A], w_op); bw.write_u(95, 8); bw.write_u(115, 8); bw.write_i(-84, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(8, 8); bw.write_u(55, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_u(78, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(8, 8); bw.write_u(85, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_u(72, 8)
    glyphs.append((0x20AC, 1, 0, 0, 1, 1, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    bw.write_u(100, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_u(15, 8); bw.write_u(140, 8)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_u(30, 8)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_u(15, 8); bw.write_u(5, 8); bw.write_u(55, 8); bw.write_u(5, 8)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_u(85, 8); bw.write_u(5, 8); bw.write_u(85, 8); bw.write_u(35, 8)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_u(85, 8); bw.write_u(62, 8); bw.write_u(50, 8); bw.write_u(68, 8)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_u(92, 8); bw.write_u(76, 8); bw.write_u(92, 8); bw.write_u(108, 8)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_u(92, 8); bw.write_u(140, 8); bw.write_u(50, 8); bw.write_u(140, 8)
    glyphs.append((0x00DF, 1, 0, 0, 1, 0, bw.to_bytes(), bw.bit_len()))

    # 7. 2-Byte-`KIND_DERIVED` (Tier 1, `FEAT_DERIVED`): `²` (preset=0x2), `³` (preset=0x2), `₂` (preset=0x3)
    all_cps_sorted = sorted([g[0] for g in glyphs] + [0x00B2, 0x00B3, 0x2082])
    gid_of = {cp: idx for idx, cp in enumerate(all_cps_sorted)}

    for cp, base_cp, preset in ((0x00B2, ord("2"), 0x2), (0x00B3, ord("3"), 0x2), (0x2082, ord("2"), 0x3)):
        rec, rlen = _encode_derived(gid_of[base_cp], preset)
        glyphs.append((cp, 2, 0, 0, 0, 1, rec, rlen))

    return fgf.build_fgf_file(
        name="FerrumOS Boot",
        coord_fmt=coord_fmt,
        y_down=True,
        op_list=op_list,
        feat_mask=0x0001 | 0x0002,  # FEAT_SYMMETRY | FEAT_DERIVED
        em=160,
        cap_h=140,
        x_h=100,
        def_adv=100,
        glyphs=glyphs,
        monospace=False,
        synth_styles=True,
        weight_gain=0x8B,
        italic_slope=18,
    )


def build_jetbrains_mono_fgf(fgf) -> bytes:
    """Erzeugt `jetbrains-mono.fgf` (FGF v1.0, Tier 2/3 Medium/Large, `I12_EM`, monospace)."""
    with open(JB_JSON_PATH, "r", encoding="utf-8") as fh:
        src = json.load(fh)

    op_list = [
        fgf.OP_M,
        fgf.OP_L,
        fgf.OP_HV,
        fgf.OP_Z,
        fgf.OP_Q,
        fgf.OP_A,
        fgf.OP_EA,
        fgf.OP_CIRC,
        fgf.OP_LP,
        fgf.OP_CR,
        fgf.OP_CALL,
        fgf.OP_STROKE,
    ]
    w_op, _lut, op_inv = fgf.opcode_mapping(sum(1 << op for op in op_list))
    coord_fmt = 4  # I12_EM (-2048..2047)

    # -------------------------------------------------------------------------
    # Section 4: Gemeinsame Subroutinen (`SUBR`)
    # -------------------------------------------------------------------------
    subrs: list[tuple[bytes, int]] = []
    # SUBR 0: Pfeilspitze rechts
    bw = fgf.BitWriter()
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(0, coord_fmt); bw.write_c(140, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(220, coord_fmt); bw.write_c(0, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(0, coord_fmt); bw.write_c(-140, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(55, coord_fmt); bw.write_c(0, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    subrs.append((bw.to_bytes(), bw.bit_len()))

    # SUBR 1: Kleiner Kreis-Akzent / Punkt (Radius 65)
    bw = fgf.BitWriter()
    bw.write_u(op_inv[fgf.OP_CIRC], w_op)
    bw.write_c(0, coord_fmt); bw.write_c(0, coord_fmt); bw.write_c(65, coord_fmt); bw.write_u(1, 1)
    subrs.append((bw.to_bytes(), bw.bit_len()))

    glyphs: list[tuple[int, int, int, int, int, int, bytes, int]] = []

    def add_poly_glyph(cp: int, contours: list[list[tuple[int, int]]], adv: int = 600, rtier: int = 2):
        cadv = 1 if adv != 600 else 0
        blob, blen = _encode_polygon_contours(
            fgf, contours, coord_fmt, w_op, op_inv, cadv=cadv, adv_val=adv
        )
        glyphs.append((cp, 1, 0, 0, cadv, rtier, blob, blen))

    def rect(x0: int, y0: int, x1: int, y1: int) -> list[tuple[int, int]]:
        return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]

    def emit_call(bw, sid: int, tx: int, ty: int, xf: int = 0):
        bw.write_u(op_inv[fgf.OP_CALL], w_op)
        bw.write_u(0, 1)        # wide = 0 (7-Bit sid)
        bw.write_u(sid, 7)
        bw.write_u(xf, 3)       # D4 transform
        bw.write_u(2, 2)        # anc = 2 (explicit tx, ty)
        bw.write_c(tx, coord_fmt)
        bw.write_c(ty, coord_fmt)

    def emit_lp(bw, cx: int, cy: int, a: int, b: int, n_q3: int, mode: int = 0):
        bw.write_u(op_inv[fgf.OP_LP], w_op)
        bw.write_u(mode, 2)
        bw.write_u(n_q3, 6)
        bw.write_c(a, coord_fmt)
        bw.write_c(b, coord_fmt)
        bw.write_c(cx, coord_fmt)
        bw.write_c(cy, coord_fmt)

    def emit_circ(bw, cx: int, cy: int, r: int, ccw: int = 1):
        bw.write_u(op_inv[fgf.OP_CIRC], w_op)
        bw.write_c(cx, coord_fmt)
        bw.write_c(cy, coord_fmt)
        bw.write_c(r, coord_fmt)
        bw.write_u(ccw, 1)

    # 1. `.notdef` (U+0000): saubere Tofu-Box
    add_poly_glyph(
        0x0000,
        [rect(60, 0, 540, 730), list(reversed(rect(130, 70, 470, 660)))],
        adv=600,
        rtier=2,
    )

    # 2. Alle 106 JetBrains-Mono-Glyphen aus `assets/fonts/jetbrains-mono-source.json`
    for hex_cp, raw_contours in src["glyphs"].items():
        cp = int(hex_cp, 16)
        if cp == 0x0020 or not raw_contours:
            glyphs.append((cp, 0, 0, 0, 0, 2, b"", 0))
            continue
        contours = [[(int(pt[0]), int(pt[1])) for pt in c] for c in raw_contours]
        add_poly_glyph(cp, contours, adv=600, rtier=2)

    # 3. Markenglyphen `Ϝ` (U+03DC), `Ω` (U+03A9), `Σ` (U+03A3) im Monospace-Designraum
    add_poly_glyph(
        0x03DC,
        [
            [
                (90, 0), (185, 0), (185, 320), (430, 320), (430, 410),
                (185, 410), (185, 640), (500, 640), (500, 730), (90, 730),
            ]
        ],
    )
    add_poly_glyph(
        0x03A3,
        [
            [
                (70, 0), (530, 0), (530, 90), (205, 90), (385, 365),
                (205, 640), (530, 640), (530, 730), (70, 730), (70, 650),
                (275, 365), (70, 80),
            ]
        ],
    )
    # `Ω` (Omega) als geschlossene Kontur mit `OP_A` (Kreisbögen innen + außen)
    bw = fgf.BitWriter()
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(55, coord_fmt); bw.write_c(0, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(230, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(90, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(175, coord_fmt); bw.write_c(190, coord_fmt)
    bw.write_u(op_inv[fgf.OP_A], w_op); bw.write_c(425, coord_fmt); bw.write_c(190, coord_fmt); bw.write_i(-84, 8)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(370, coord_fmt); bw.write_c(90, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(0, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(545, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(90, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(460, coord_fmt); bw.write_c(90, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(505, coord_fmt); bw.write_c(210, coord_fmt)
    bw.write_u(op_inv[fgf.OP_A], w_op); bw.write_c(95, coord_fmt); bw.write_c(210, coord_fmt); bw.write_i(86, 8)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(140, coord_fmt); bw.write_c(90, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(55, coord_fmt); bw.write_c(90, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    glyphs.append((0x03A9, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    # 4. Typografie- & Terminal-Symbole (`·`, `•`, `●`, `✓`, `✗`, `→`, `⇒`, `≠`, `≤`, `≥`)
    for cp, cy, rad in ((0x00B7, 365, 58), (0x2022, 365, 110), (0x25CF, 365, 220)):
        bw = fgf.BitWriter()
        emit_circ(bw, 300, cy, rad, 1)
        glyphs.append((cp, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    add_poly_glyph(0x2713, [[(60, 320), (130, 390), (240, 250), (490, 680), (555, 625), (250, 110)]])
    add_poly_glyph(
        0x2717,
        [
            [(85, 110), (150, 50), (515, 620), (450, 680)],
            [(450, 50), (515, 110), (150, 680), (85, 620)],
        ],
    )

    bw = fgf.BitWriter()
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(50, coord_fmt); bw.write_c(325, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(380, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(405, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(50, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    emit_call(bw, 0, 330, 365)
    glyphs.append((0x2192, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    for y0, y1 in ((245, 315), (415, 485)):
        bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(50, coord_fmt); bw.write_c(y0, coord_fmt)
        bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(385, coord_fmt)
        bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(y1, coord_fmt)
        bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(50, coord_fmt)
        bw.write_u(op_inv[fgf.OP_Z], w_op)
    emit_call(bw, 0, 340, 365)
    glyphs.append((0x21D2, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    add_poly_glyph(0x2260, [rect(60, 230, 540, 310), rect(60, 420, 540, 500), [(160, 70), (240, 70), (440, 660), (360, 660)]])
    add_poly_glyph(0x2264, [[(520, 610), (520, 520), (190, 385), (520, 250), (520, 160), (70, 345), (70, 425)], rect(70, 50, 520, 130)])
    add_poly_glyph(0x2265, [[(80, 610), (80, 520), (410, 385), (80, 250), (80, 160), (530, 345), (530, 425)], rect(80, 50, 530, 130)])

    # -------------------------------------------------------------------------
    # 5. Kuratierte Nerd-Font-PUA-Icons
    # -------------------------------------------------------------------------
    add_poly_glyph(0xE0B0, [[(0, -180), (580, 365), (0, 800)]])
    add_poly_glyph(0xE0B2, [[(600, -180), (20, 365), (600, 800)]])

    bw = fgf.BitWriter()
    emit_lp(bw, 120, 340, 440, 420, 24)
    glyphs.append((0xE0B4, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    emit_lp(bw, 480, 340, 440, 420, 24)
    glyphs.append((0xE0B6, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    # `U+E0A0` (Git-Branch mit `CALL SUBR 1`)
    bw = fgf.BitWriter()
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(135, coord_fmt); bw.write_c(120, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(205, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(610, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(135, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(205, coord_fmt); bw.write_c(160, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_c(430, coord_fmt); bw.write_c(220, coord_fmt); bw.write_c(430, coord_fmt); bw.write_c(490, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(360, coord_fmt); bw.write_c(490, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Q], w_op); bw.write_c(360, coord_fmt); bw.write_c(270, coord_fmt); bw.write_c(205, coord_fmt); bw.write_c(230, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    for cx, cy in ((170, 620), (170, 110), (395, 510)):
        emit_call(bw, 1, cx, cy)
    glyphs.append((0xE0A0, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    add_poly_glyph(0xF07B, [[(40, 80), (560, 80), (560, 560), (290, 560), (240, 650), (40, 650)]])

    # `U+F023` (RO-Schloss mit `OP_LP` + `OP_STROKE`/`OP_A`)
    bw = fgf.BitWriter()
    emit_lp(bw, 300, 220, 220, 180, 32)
    bw.write_u(op_inv[fgf.OP_STROKE], w_op); bw.write_u(0, 2); bw.write_u(0, 2); bw.write_u(240, 8)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(175, coord_fmt); bw.write_c(400, coord_fmt)
    bw.write_u(op_inv[fgf.OP_A], w_op); bw.write_c(425, coord_fmt); bw.write_c(400, coord_fmt); bw.write_i(-64, 8)
    glyphs.append((0xF023, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    # `U+F2DB` (CPU-Chip mit Superellipse `OP_LP`)
    bw = fgf.BitWriter()
    emit_lp(bw, 300, 365, 210, 210, 36)
    for px in (180, 300, 420):
        for y0, y1 in ((580, 680), (50, 150)):
            bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(px - 22, coord_fmt); bw.write_c(y0, coord_fmt)
            bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(px + 22, coord_fmt)
            bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(y1, coord_fmt)
            bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(px - 22, coord_fmt)
            bw.write_u(op_inv[fgf.OP_Z], w_op)
    glyphs.append((0xF2DB, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    add_poly_glyph(0xF538, [rect(40, 200, 560, 540), rect(100, 110, 170, 200), rect(260, 110, 330, 200), rect(420, 110, 490, 200)])
    add_poly_glyph(0xF0A0, [rect(50, 90, 550, 620), list(reversed(rect(110, 160, 490, 270)))])
    add_poly_glyph(0xF287, [rect(265, 110, 335, 560), [(200, 540), (300, 690), (400, 540)], rect(120, 310, 265, 380), rect(335, 390, 480, 460)])
    add_poly_glyph(0xF471, [rect(80, 60, 520, 680), list(reversed(rect(150, 140, 260, 330))), list(reversed(rect(340, 390, 450, 590)))])

    bw = fgf.BitWriter()
    emit_circ(bw, 300, 365, 250, 1)
    emit_circ(bw, 300, 365, 185, 0)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(280, coord_fmt); bw.write_c(365, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(530, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(320, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(385, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(440, coord_fmt); bw.write_c(330, coord_fmt)
    bw.write_u(op_inv[fgf.OP_L], w_op); bw.write_c(420, coord_fmt); bw.write_c(295, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    glyphs.append((0xF017, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len()))

    add_poly_glyph(0xF240, [rect(40, 180, 500, 550), rect(500, 290, 565, 440), list(reversed(rect(100, 240, 440, 490))), rect(130, 270, 360, 460)])
    add_poly_glyph(0xF09B, [rect(80, 120, 520, 560), [(130, 560), (190, 680), (260, 560)], [(340, 560), (410, 680), (470, 560)]])

    # Double-Width Icons (`advance = 1200`, `CADV = 1`): `U+E7A8`, `U+F179`, `U+E795`
    bw = fgf.BitWriter()
    bw.write_u(1200, 12)
    emit_lp(bw, 600, 365, 340, 300, 28, mode=0)
    emit_circ(bw, 600, 365, 130, ccw=0)
    glyphs.append((0xE7A8, 1, 0, 0, 1, 2, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    bw.write_u(1200, 12)
    cr_pts = [(600, 560), (830, 520), (850, 220), (600, 40), (350, 220), (370, 520)]
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(cr_pts[0][0], coord_fmt); bw.write_c(cr_pts[0][1], coord_fmt)
    bw.write_u(op_inv[fgf.OP_CR], w_op); bw.write_u(1, 2); bw.write_u(1, 1); bw.write_u(len(cr_pts) - 3, 5)
    for x, y in cr_pts[1:]:
        bw.write_c(x, coord_fmt); bw.write_c(y, coord_fmt)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(600, coord_fmt); bw.write_c(600, coord_fmt)
    bw.write_u(op_inv[fgf.OP_EA], w_op)
    bw.write_c(90, coord_fmt); bw.write_c(50, coord_fmt)
    bw.write_u(16, 6); bw.write_u(0, 1); bw.write_u(1, 1)
    bw.write_c(680, coord_fmt); bw.write_c(710, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    glyphs.append((0xF179, 1, 0, 0, 1, 2, bw.to_bytes(), bw.bit_len()))

    add_poly_glyph(
        0xE795,
        [
            rect(80, 60, 1120, 690),
            list(reversed(rect(150, 130, 1050, 620))),
            [(250, 520), (320, 520), (520, 375), (320, 230), (250, 230), (420, 375)],
            rect(580, 210, 920, 290),
        ],
        adv=1200,
    )

    # -------------------------------------------------------------------------
    # 6. `EXT_COLR`-Emblem (`U+E700` + Layer-VGIDs `0x110010`, `0x110011`, Tier 3)
    # -------------------------------------------------------------------------
    bw = fgf.BitWriter()
    bw.write_u(1200, 12)
    emit_lp(bw, 600, 365, 420, 320, 28, mode=0)
    glyphs.append((0xE700, 1, 0, 0, 1, 3, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    bw.write_u(1200, 12)
    emit_lp(bw, 600, 365, 420, 320, 28, mode=0)
    glyphs.append((0x110010, 1, 0, 0, 1, 2, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    bw.write_u(1200, 12)
    emit_circ(bw, 600, 365, 170, ccw=1)
    glyphs.append((0x110011, 1, 0, 0, 1, 2, bw.to_bytes(), bw.bit_len()))

    # -------------------------------------------------------------------------
    # 7. Coding-Ligaturen (`0x110000..=0x110005`, advance=1200)
    # -------------------------------------------------------------------------
    bw = fgf.BitWriter()
    bw.write_u(1200, 12)
    bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(60, coord_fmt); bw.write_c(325, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(920, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(405, coord_fmt)
    bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(60, coord_fmt)
    bw.write_u(op_inv[fgf.OP_Z], w_op)
    emit_call(bw, 0, 880, 365)
    glyphs.append((0x110000, 1, 0, 0, 1, 2, bw.to_bytes(), bw.bit_len()))

    bw = fgf.BitWriter()
    bw.write_u(1200, 12)
    for y0, y1 in ((245, 315), (415, 485)):
        bw.write_u(op_inv[fgf.OP_M], w_op); bw.write_c(60, coord_fmt); bw.write_c(y0, coord_fmt)
        bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(920, coord_fmt)
        bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(1, 1); bw.write_c(y1, coord_fmt)
        bw.write_u(op_inv[fgf.OP_HV], w_op); bw.write_u(0, 1); bw.write_c(60, coord_fmt)
        bw.write_u(op_inv[fgf.OP_Z], w_op)
    emit_call(bw, 0, 890, 365)
    glyphs.append((0x110001, 1, 0, 0, 1, 2, bw.to_bytes(), bw.bit_len()))

    add_poly_glyph(0x110002, [rect(120, 230, 1080, 310), rect(120, 420, 1080, 500), [(420, 60), (510, 60), (780, 670), (690, 670)]], adv=1200)
    add_poly_glyph(0x110003, [[(1060, 620), (1060, 525), (340, 385), (1060, 245), (1060, 150), (140, 340), (140, 430)], rect(140, 40, 1060, 125)], adv=1200)
    add_poly_glyph(0x110004, [[(140, 620), (140, 525), (860, 385), (140, 245), (140, 150), (1060, 340), (1060, 430)], rect(140, 40, 1060, 125)], adv=1200)
    add_poly_glyph(0x110005, [rect(80, 230, 1120, 310), rect(80, 420, 1120, 500)], adv=1200)

    # -------------------------------------------------------------------------
    # 8. `KIND_DERIVED` (`²`, `³`, `₂`, req_tier=2 wegen I12_EM)
    # -------------------------------------------------------------------------
    all_cps_sorted = sorted([g[0] for g in glyphs] + [0x00B2, 0x00B3, 0x2082])
    gid_of = {cp: idx for idx, cp in enumerate(all_cps_sorted)}

    for cp, base_cp, preset in ((0x00B2, ord("2"), 0x2), (0x00B3, ord("3"), 0x2), (0x2082, ord("2"), 0x3)):
        rec, rlen = _encode_derived(gid_of[base_cp], preset)
        glyphs.append((cp, 2, 0, 0, 0, 2, rec, rlen))

    # -------------------------------------------------------------------------
    # 9. Section 2: Extension TLV Chunks (`EXT_METRICS`, `EXT_HINT`, `EXT_KERN_LIGA`, `EXT_COLR`)
    # -------------------------------------------------------------------------
    def pack_tlv(tag: int, req_tier: int, payload: bytes) -> bytes:
        pad = (-len(payload)) & 3
        p = payload + (b"\x00" * pad)
        return struct.pack("<BBH", tag, req_tier, len(p) // 4) + p

    dw_gids = [gid_of[cp] for cp in (0xE700, 0xE795, 0xE7A8, 0xF179, 0x110000, 0x110001, 0x110002, 0x110003, 0x110004, 0x110005)]
    ext_metrics_payload = struct.pack("<hhHH", -120, 60, 290, 60) + struct.pack("<H", len(dw_gids)) + struct.pack(f"<{len(dw_gids)}H", *dw_gids)

    ext_hint_payload = struct.pack(
        "<BBHHhhHHhhHHhhHHHHH",
        3, 2, 0, 0,
        -10, 0, 0, 0,
        550, 562, 0, 0,
        730, 742, 0, 0,
        90, 110, 0,
    )

    ligas = [
        (ord("-"), ord(">"), 0x110000),
        (ord("="), ord(">"), 0x110001),
        (ord("!"), ord("="), 0x110002),
        (ord("<"), ord("="), 0x110003),
        (ord(">"), ord("="), 0x110004),
        (ord("="), ord("="), 0x110005),
    ]
    liga_body = bytearray(struct.pack("<HH", 0, len(ligas)))
    for c0, c1, target_vgid in ligas:
        liga_body.extend(struct.pack("<BBHII", 2, 0, gid_of[target_vgid], c0, c1))

    pal_dark = [
        (255, 118, 42, 255),
        (56, 214, 255, 255),
        (245, 200, 90, 255),
        (235, 240, 248, 255),
    ]
    pal_light = [
        (215, 78, 18, 255),
        (16, 128, 192, 255),
        (186, 122, 16, 255),
        (28, 34, 46, 255),
    ]
    colr_body = bytearray(struct.pack("<BBH", 2, 4, 1))
    for pal in (pal_dark, pal_light):
        for r, g, b, a in pal:
            colr_body.extend(bytes((r, g, b, a)))
    colr_body.extend(struct.pack("<HBB", gid_of[0xE700], 2, 0))
    colr_body.extend(struct.pack("<HBB", gid_of[0x110010], 0, 0))
    colr_body.extend(struct.pack("<HBB", gid_of[0x110011], 0, 1))

    ext_chunks = (
        pack_tlv(0x01, 2, ext_metrics_payload)
        + pack_tlv(0x02, 2, ext_hint_payload)
        + pack_tlv(0x03, 2, bytes(liga_body))
        + pack_tlv(0x06, 3, bytes(colr_body))
    )

    feat_mask = 0x0002 | 0x0004 | 0x0008 | 0x0010 | 0x0020 | 0x0100

    return fgf.build_fgf_file(
        name="JetBrains Mono",
        coord_fmt=coord_fmt,
        y_down=False,
        op_list=op_list,
        feat_mask=feat_mask,
        em=1000,
        cap_h=730,
        x_h=550,
        def_adv=600,
        glyphs=glyphs,
        subrs=subrs,
        ext_chunks=ext_chunks,
        monospace=True,
        synth_styles=True,
        weight_gain=0x6B,
        italic_slope=18,
    )


def verify_generated_fonts(fgf, boot_bytes: bytes, jb_bytes: bytes) -> None:
    """Validiert beide erzeugten `.fgf`-Dateien mit dem Referenz-Decoder (`CRC-32`, Tiers, Glyphen)."""
    boot_dec = fgf.FgfFontDecoder(boot_bytes)
    assert boot_dec.max_tier == 1, f"boot.fgf erwartet max_tier == 1, gefunden {boot_dec.max_tier}"
    assert boot_dec.glyph_count >= 100, f"boot.fgf zu wenige Glyphen: {boot_dec.glyph_count}"
    boot_cps = {g[0] for g in boot_dec.glyph_dir}
    for req_cp in (0x0000, ord("A"), ord("z"), 0x03DC, 0x03A9, 0x03A3, 0x00B2, 0x00B7):
        assert req_cp in boot_cps, f"boot.fgf fehlt Codepoint U+{req_cp:04X}"
    for gid in range(boot_dec.glyph_count):
        eg = boot_dec.eval_glyph(gid)
        assert eg is not None

    jb_dec = fgf.FgfFontDecoder(jb_bytes)
    assert jb_dec.max_tier in (2, 3), f"jetbrains-mono.fgf erwartet max_tier in {{2,3}}, gefunden {jb_dec.max_tier}"
    assert jb_dec.is_mono, "jetbrains-mono.fgf muss MONOSPACE=1 setzen"
    assert jb_dec.glyph_count >= 130, f"jetbrains-mono.fgf zu wenige Glyphen: {jb_dec.glyph_count}"
    jb_cps = {g[0] for g in jb_dec.glyph_dir}
    for req_cp in (
        0x0000, ord("A"), ord("z"), 0x00C4, 0x20AC, 0x03DC, 0x03A9, 0x03A3,
        0xE0A0, 0xE0B0, 0xE700, 0xE7A8, 0xF07B, 0xF023, 0xF179, 0x2713, 0x2717,
        0x110000, 0x110005,
    ):
        assert req_cp in jb_cps, f"jetbrains-mono.fgf fehlt Codepoint U+{req_cp:04X}"
    for gid in range(jb_dec.glyph_count):
        eg = jb_dec.eval_glyph(gid)
        assert eg is not None


def main() -> int:
    parser = argparse.ArgumentParser(description="Erzeugt boot.fgf und jetbrains-mono.fgf (FGF v1.0).")
    parser.add_argument(
        "--out-dir",
        default=os.path.join(REPO_ROOT, "target", "fonts"),
        help="Ausgabeverzeichnis (Default: target/fonts)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Prüft Bit-für-Bit-Determinismus, REQ_TIER_CLOSURE, Glyph-Abdeckung und CRC-32",
    )
    args = parser.parse_args()

    fgf = _load_fgf_encoder()
    boot_1 = build_boot_fgf(fgf)
    jb_1 = build_jetbrains_mono_fgf(fgf)
    verify_generated_fonts(fgf, boot_1, jb_1)

    if args.check:
        boot_2 = build_boot_fgf(fgf)
        jb_2 = build_jetbrains_mono_fgf(fgf)
        assert boot_1 == boot_2, "boot.fgf ist nicht deterministisch!"
        assert jb_1 == jb_2, "jetbrains-mono.fgf ist nicht deterministisch!"
        boot_dec = fgf.FgfFontDecoder(boot_1)
        jb_dec = fgf.FgfFontDecoder(jb_1)
        print(
            f"FGF-CHECK OK: boot.fgf ({len(boot_1)} B, {boot_dec.glyph_count} Glyphen, Tier {boot_dec.max_tier}) | "
            f"jetbrains-mono.fgf ({len(jb_1)} B, {jb_dec.glyph_count} Glyphen, Tier {jb_dec.max_tier})"
        )
        return 0

    os.makedirs(args.out_dir, exist_ok=True)
    boot_path = os.path.join(args.out_dir, "boot.fgf")
    jb_path = os.path.join(args.out_dir, "jetbrains-mono.fgf")
    with open(boot_path, "wb") as f:
        f.write(boot_1)
    with open(jb_path, "wb") as f:
        f.write(jb_1)
    print(f"OK: {boot_path} ({len(boot_1)} B, Tier 1) & {jb_path} ({len(jb_1)} B, Tier 2/3) erzeugt.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
