#!/usr/bin/env python3
"""Deterministischer Python-3-Stdlib-Konverter für JetBrains Mono (Regular & Bold).

Liest die lokalen TTF-Dateien (`head`, `maxp`, `loca`, `glyf`, `cmap` Format 4)
ohne externe Pakete ein und erzeugt `#![no_std]`-Vektorkonturen für den
`RG8Unorm`-Acryl-Glyphen-Atlas (`crates/kernel/src/graphics/jetbrains_mono_data.rs`).

Aufruf:
    python3 scripts/gen-jetbrains-spline-font.py
    python3 scripts/gen-jetbrains-spline-font.py --check
"""

from __future__ import annotations

import argparse
import os
import struct
import sys

REG_DEFAULT = "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf"
BOLD_DEFAULT = "/usr/share/fonts/TTF/JetBrainsMono-Bold.ttf"
OUT_PATH = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "crates",
    "kernel",
    "src",
    "graphics",
    "jetbrains_mono_data.rs",
)

FIRST_CHAR = 0x20
LAST_CHAR = 0x7E
# 11 deutsche/europäische Sonderzeichen (§, °, µ, Ä, Ö, Ü, ß, ä, ö, ü, €).
EXTRA_CODEPOINTS = [
    0x00A7,
    0x00B0,
    0x00B5,
    0x00C4,
    0x00D6,
    0x00DC,
    0x00DF,
    0x00E4,
    0x00F6,
    0x00FC,
    0x20AC,
]
ALL_CODEPOINTS = list(range(FIRST_CHAR, LAST_CHAR + 1)) + EXTRA_CODEPOINTS
# Koordinaten-Skalierung: Font-Einheiten (EM=1000) -> kompakte i16 (x * 1)
FLATTEN_STEPS = 4


class TtfFont:
    def __init__(self, path: str) -> None:
        with open(path, "rb") as f:
            self.data = f.read()
        self.tables: dict[str, tuple[int, int]] = {}
        _, num_tables, _, _, _ = struct.unpack_from(">IHHHH", self.data, 0)
        for i in range(num_tables):
            off = 12 + i * 16
            tag, _, tbl_off, tbl_len = struct.unpack_from(">4sIII", self.data, off)
            self.tables[tag.decode("ascii")] = (tbl_off, tbl_len)

        head_off, _ = self.tables["head"]
        self.units_per_em = struct.unpack_from(">H", self.data, head_off + 18)[0]
        self.index_to_loc_format = struct.unpack_from(">h", self.data, head_off + 50)[0]

        maxp_off, _ = self.tables["maxp"]
        self.num_glyphs = struct.unpack_from(">H", self.data, maxp_off + 4)[0]

        loca_off, _ = self.tables["loca"]
        if self.index_to_loc_format == 0:
            raw = struct.unpack_from(f">{self.num_glyphs + 1}H", self.data, loca_off)
            self.loca = [v * 2 for v in raw]
        else:
            self.loca = list(
                struct.unpack_from(f">{self.num_glyphs + 1}I", self.data, loca_off)
            )

        self.glyf_off, _ = self.tables["glyf"]
        self.cmap = self._parse_cmap_format4()

    def _parse_cmap_format4(self) -> dict[int, int]:
        cmap_off, _ = self.tables["cmap"]
        _, num_sub = struct.unpack_from(">HH", self.data, cmap_off)
        sub_off = None
        for i in range(num_sub):
            pid, eid, rel = struct.unpack_from(">HHI", self.data, cmap_off + 4 + i * 8)
            if (pid == 3 and eid in (1, 10)) or pid == 0:
                fmt = struct.unpack_from(">H", self.data, cmap_off + rel)[0]
                if fmt == 4:
                    sub_off = cmap_off + rel
                    if pid == 3 and eid == 1:
                        break
        if sub_off is None:
            raise RuntimeError("Kein cmap-Format-4-Subtable gefunden")

        _, _, _, seg_count_x2 = struct.unpack_from(">HHHH", self.data, sub_off)
        seg_count = seg_count_x2 // 2
        end_codes = struct.unpack_from(f">{seg_count}H", self.data, sub_off + 14)
        start_codes = struct.unpack_from(
            f">{seg_count}H", self.data, sub_off + 16 + seg_count * 2
        )
        id_deltas = struct.unpack_from(
            f">{seg_count}h", self.data, sub_off + 16 + seg_count * 4
        )
        range_off_base = sub_off + 16 + seg_count * 6
        id_range_offs = struct.unpack_from(f">{seg_count}H", self.data, range_off_base)

        mapping: dict[int, int] = {}
        for i in range(seg_count):
            sc = start_codes[i]
            ec = end_codes[i]
            if sc == 0xFFFF and ec == 0xFFFF:
                break
            delta = id_deltas[i]
            ro = id_range_offs[i]
            for cp in ALL_CODEPOINTS:
                if sc <= cp <= ec:
                    if ro == 0:
                        gid = (cp + delta) & 0xFFFF
                    else:
                        idx_off = range_off_base + i * 2 + ro + (cp - sc) * 2
                        gid = struct.unpack_from(">H", self.data, idx_off)[0]
                        if gid != 0:
                            gid = (gid + delta) & 0xFFFF
                    mapping[cp] = gid
        return mapping

    def get_simple_contours(self, gid: int, depth: int = 0) -> list[list[tuple[float, float]]]:
        if depth > 4 or gid >= self.num_glyphs:
            return []
        start = self.loca[gid]
        end = self.loca[gid + 1]
        if start == end:
            return []
        off = self.glyf_off + start
        num_contours = struct.unpack_from(">h", self.data, off)[0]
        if num_contours == 0:
            return []
        if num_contours < 0:
            return self._get_composite_contours(off + 10, depth + 1)

        end_pts = struct.unpack_from(f">{num_contours}H", self.data, off + 10)
        total_pts = end_pts[-1] + 1
        p = off + 10 + num_contours * 2
        inst_len = struct.unpack_from(">H", self.data, p)[0]
        p += 2 + inst_len

        flags: list[int] = []
        while len(flags) < total_pts:
            fl = self.data[p]
            p += 1
            flags.append(fl)
            if fl & 0x08:  # repeat
                rep = self.data[p]
                p += 1
                flags.extend([fl] * rep)

        xs: list[int] = []
        cur = 0
        for fl in flags:
            if fl & 0x02:
                d = self.data[p]
                p += 1
                cur += d if (fl & 0x10) else -d
            elif not (fl & 0x10):
                d = struct.unpack_from(">h", self.data, p)[0]
                p += 2
                cur += d
            xs.append(cur)

        ys: list[int] = []
        cur = 0
        for fl in flags:
            if fl & 0x04:
                d = self.data[p]
                p += 1
                cur += d if (fl & 0x20) else -d
            elif not (fl & 0x20):
                d = struct.unpack_from(">h", self.data, p)[0]
                p += 2
                cur += d
            ys.append(cur)

        contours: list[list[tuple[float, float]]] = []
        c_start = 0
        for c_end in end_pts:
            pts = [
                (float(xs[i]), float(ys[i]), bool(flags[i] & 0x01))
                for i in range(c_start, c_end + 1)
            ]
            poly = _flatten_tt_contour(pts, FLATTEN_STEPS)
            if len(poly) >= 3:
                contours.append(poly)
            c_start = c_end + 1
        return contours

    def _get_composite_contours(
        self, p: int, depth: int
    ) -> list[list[tuple[float, float]]]:
        out: list[list[tuple[float, float]]] = []
        while True:
            flags, sub_gid = struct.unpack_from(">HH", self.data, p)
            p += 4
            if flags & 0x0001:  # ARG_1_AND_2_ARE_WORDS
                a1, a2 = struct.unpack_from(">hh", self.data, p)
                p += 4
            else:
                a1, a2 = struct.unpack_from(">bb", self.data, p)
                p += 2
            dx, dy = (float(a1), float(a2)) if (flags & 0x0002) else (0.0, 0.0)
            sx, sy = 1.0, 1.0
            if flags & 0x0008:  # SCALE
                sc = struct.unpack_from(">h", self.data, p)[0] / 16384.0
                p += 2
                sx = sy = sc
            elif flags & 0x0040:  # X_AND_Y_SCALE
                sx, sy = struct.unpack_from(">hh", self.data, p)
                p += 4
                sx /= 16384.0
                sy /= 16384.0
            elif flags & 0x0080:  # TWO_BY_TWO
                p += 8

            for poly in self.get_simple_contours(sub_gid, depth):
                out.append([(x * sx + dx, y * sy + dy) for (x, y) in poly])

            if not (flags & 0x0020):  # MORE_COMPONENTS
                break
        return out


def _flatten_tt_contour(
    pts: list[tuple[float, float, bool]], steps: int
) -> list[tuple[float, float]]:
    if not pts:
        return []
    # Geschlossene TrueType-Kontur normalisieren, sodass sie on-curve beginnt.
    expanded: list[tuple[float, float, bool]] = []
    n = len(pts)
    for i in range(n):
        x0, y0, on0 = pts[i]
        x1, y1, on1 = pts[(i + 1) % n]
        expanded.append((x0, y0, on0))
        if not on0 and not on1:
            expanded.append(((x0 + x1) * 0.5, (y0 + y1) * 0.5, True))

    first_on = next((i for i, pt in enumerate(expanded) if pt[2]), -1)
    if first_on == -1:
        return []
    expanded = expanded[first_on:] + expanded[:first_on]

    out: list[tuple[float, float]] = []
    m = len(expanded)
    i = 0
    cur_x, cur_y = expanded[0][0], expanded[0][1]
    out.append((cur_x, cur_y))
    i = 1
    while i < m:
        x, y, on = expanded[i]
        if on:
            out.append((x, y))
            cur_x, cur_y = x, y
            i += 1
        else:
            nx, ny, _ = expanded[(i + 1) % m]
            for s in range(1, steps + 1):
                t = s / steps
                mt = 1.0 - t
                px = mt * mt * cur_x + 2.0 * mt * t * x + t * t * nx
                py = mt * mt * cur_y + 2.0 * mt * t * y + t * t * ny
                out.append((px, py))
            cur_x, cur_y = nx, ny
            i += 2

    # Schlussduplikat entfernen.
    if len(out) > 2 and abs(out[0][0] - out[-1][0]) < 0.5 and abs(out[0][1] - out[-1][1]) < 0.5:
        out.pop()
    return out


def encode_font(font: TtfFont, prefix: str) -> str:
    points: list[tuple[int, int]] = []
    contours: list[tuple[int, int]] = []  # (point_start, point_len)
    glyphs: list[tuple[int, int]] = []  # (contour_start, contour_len)

    for cp in ALL_CODEPOINTS:
        gid = font.cmap.get(cp, 0)
        c_start = len(contours)
        polys = font.get_simple_contours(gid) if gid != 0 else []
        for poly in polys:
            p_start = len(points)
            for (x, y) in poly:
                ix = max(-32767, min(32767, int(round(x))))
                iy = max(-32767, min(32767, int(round(y))))
                points.append((ix, iy))
            contours.append((p_start, len(poly)))
        glyphs.append((c_start, len(contours) - c_start))

    lines: list[str] = []
    lines.append(f"pub const {prefix}_POINTS: &[[i16; 2]] = &[")
    for i in range(0, len(points), 8):
        chunk = ", ".join(f"[{x}, {y}]" for x, y in points[i : i + 8])
        lines.append(f"    {chunk},")
    lines.append("];")

    lines.append(f"pub const {prefix}_CONTOURS: &[[u32; 2]] = &[")
    for i in range(0, len(contours), 8):
        chunk = ", ".join(f"[{s}, {l}]" for s, l in contours[i : i + 8])
        lines.append(f"    {chunk},")
    lines.append("];")

    lines.append(f"pub const {prefix}_GLYPHS: &[[u32; 2]] = &[")
    for i in range(0, len(glyphs), 8):
        chunk = ", ".join(f"[{s}, {l}]" for s, l in glyphs[i : i + 8])
        lines.append(f"    {chunk},")
    lines.append("];")
    return "\n".join(lines)


def generate(reg_path: str, bold_path: str) -> str:
    reg = TtfFont(reg_path)
    bold = TtfFont(bold_path)
    extra_vals = ", ".join(f"0x{cp:04X}" for cp in EXTRA_CODEPOINTS)
    out = [
        "//! Automatisch erzeugt durch `scripts/gen-jetbrains-spline-font.py`.",
        "//! Quelle: JetBrains Mono (SIL Open Font License 1.1, siehe `THIRD_PARTY_NOTICES.md`).",
        "//! ASCII `0x20..=0x7E` + 11 Sonderzeichen (`§°µÄÖÜßäöü€`) in `Regular` und `Bold`.",
        "#![allow(dead_code)]",
        "#![cfg_attr(rustfmt, rustfmt::skip)]",
        "",
        f"pub const JETBRAINS_EM: i32 = {reg.units_per_em};",
        f"pub const JETBRAINS_FIRST_CHAR: u8 = 0x{FIRST_CHAR:02X};",
        f"pub const JETBRAINS_LAST_CHAR: u8 = 0x{LAST_CHAR:02X};",
        f"pub const JETBRAINS_EXTRA_CODEPOINTS: &[u32] = &[{extra_vals}];",
        "",
        encode_font(reg, "JB_REGULAR"),
        "",
        encode_font(bold, "JB_BOLD"),
        "",
    ]
    return "\n".join(out)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--regular", default=REG_DEFAULT)
    ap.add_argument("--bold", default=BOLD_DEFAULT)
    ap.add_argument("--out", default=OUT_PATH)
    ap.add_argument("--check", action="store_true")
    args = ap.parse_args()

    text = generate(args.regular, args.bold)
    if args.check:
        if not os.path.exists(args.out):
            print(f"Fehlt: {args.out}", file=sys.stderr)
            return 1
        with open(args.out, "r", encoding="utf-8") as f:
            cur = f.read()
        if cur != text:
            print(f"Drift erkannt in {args.out}", file=sys.stderr)
            return 1
        print(f"OK: {args.out} ist deterministisch aktuell ({len(text)} Bytes).")
        return 0

    with open(args.out, "w", encoding="utf-8") as f:
        f.write(text)
    print(f"Erzeugt: {args.out} ({len(text)} Bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
