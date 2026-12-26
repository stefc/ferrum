#!/usr/bin/env python3
"""Deterministischer Referenz-Encoder, Bitstream-VM-Decoder und RGBA-PNG-Renderer für FGF v1.0.

Implementiert das Ferrum Glyph Format (FGF v1.0, `.fgf`) ausschließlich mit der
Python-3-Standardbibliothek:
- MSB-First-Bitstream-Packing mit dynamischer Opcode-Bitbreite `w_op = ceil(log2(K))`
- 64-Byte-Header (`\x89FGF`, Version `1.0`, `feature_mask`, `active_opcode_mask`, Style-Synthese)
- Alle 16 kanonischen Opcodes (`0..15`: `M, L, HV, Z, Q, RQ, A, EA, CIRC, LP, CR, CLOTHOID,
  WAVE, SYM, CALL, STROKE`) über alle 5 Conformance-Tiers (`Basic` bis `Extra Large`)
- Diedrische Symmetriegruppen (`VERT, HORIZ, DIAG_MAIN, DIAG_ANTI, POINT_C2, BIAXIAL_D2,
  OCTAGONAL_D4`), `SUBR`-Pfadwiederverwendung und 2-Byte-`KIND_DERIVED`-Referenzen (`²`, `³`, `₂`)
- Single-File-Synthese für `Light`/`Regular`/`Bold` und `Italic`-Skewing sowie `EXT_*`-TLV-Chunks
- `512x512`-8-Bit-RGBA-PNG-Rasterizer (`color_type = 6`, 16x-Subpixel-Anti-Aliasing)

Aufrufe:
    python3 scripts/fgf-encoder.py --check
    python3 scripts/fgf-encoder.py --out-dir target/fgf-showcases
    python3 scripts/fgf-encoder.py --verify-spec <pfad/zur/spezifikation.md>
"""

from __future__ import annotations

import argparse
import math
import os
import re
import struct
import sys
import zlib
from dataclasses import dataclass, field

# Kanonische Opcode-IDs gemäß FGF-SPEC-1.0 Abschnitt 6.2
OP_M = 0
OP_L = 1
OP_HV = 2
OP_Z = 3
OP_Q = 4
OP_RQ = 5
OP_A = 6
OP_EA = 7
OP_CIRC = 8
OP_LP = 9
OP_CR = 10
OP_CLOTHOID = 11
OP_WAVE = 12
OP_SYM = 13
OP_CALL = 14
OP_STROKE = 15

# Natürliches 64-Byte-Header-Layout (Little-Endian, 0 Padding-Bytes)
HDR_FMT = "<4sBBBBIHHhhHHHBBbBBbBbHIHHB19s"
assert struct.calcsize(HDR_FMT) == 64

COORD_BITS = {0: 4, 1: 6, 2: 8, 3: 8, 4: 12, 5: 16}


# =============================================================================
# 1. MSB-FIRST-BITSTREAM-WRITER & -READER
# =============================================================================

class BitWriter:
    """Schreibt vorzeichenlose und Zweierkomplement-Bitfelder in MSB-First-Ordnung."""

    def __init__(self) -> None:
        self.bits: list[int] = []

    def write_u(self, val: int, nbits: int) -> None:
        if not (0 <= val < (1 << nbits)):
            raise ValueError(f"u{nbits}-Überlauf: {val}")
        for s in range(nbits - 1, -1, -1):
            self.bits.append((val >> s) & 1)

    def write_i(self, val: int, nbits: int) -> None:
        lo, hi = -(1 << (nbits - 1)), (1 << (nbits - 1)) - 1
        if not (lo <= val <= hi):
            raise ValueError(f"i{nbits}-Überlauf: {val}")
        self.write_u(val & ((1 << nbits) - 1), nbits)

    def write_c(self, val: int, coord_fmt: int) -> None:
        wc = COORD_BITS[coord_fmt]
        if coord_fmt <= 2:
            self.write_u(val, wc)
        else:
            self.write_i(val, wc)

    def bit_len(self) -> int:
        return len(self.bits)

    def to_bytes(self) -> bytes:
        rem = (-len(self.bits)) & 7
        padded = self.bits + [0] * rem
        out = bytearray()
        for i in range(0, len(padded), 8):
            b = 0
            for k in range(8):
                b = (b << 1) | padded[i + k]
            out.append(b)
        return bytes(out)


class BitReader:
    """Liest MSB-First-Bitstreams bis exakt `bit_len` und prüft Null-Padding-Bits."""

    def __init__(self, data: bytes, bit_len: int) -> None:
        self.data = data
        self.bit_len = bit_len
        self.pos = 0
        total_bits = len(data) * 8
        if bit_len > total_bits:
            raise ValueError("ERR_TRUNCATED_STREAM")
        for p in range(bit_len, total_bits):
            byte_i, bit_i = p >> 3, 7 - (p & 7)
            if (data[byte_i] >> bit_i) & 1:
                raise ValueError("ERR_NONZERO_PAD_BITS")

    def rem(self) -> int:
        return self.bit_len - self.pos

    def read_u(self, nbits: int) -> int:
        if self.pos + nbits > self.bit_len:
            raise ValueError("ERR_TRUNCATED_STREAM")
        val = 0
        for _ in range(nbits):
            byte_i, bit_i = self.pos >> 3, 7 - (self.pos & 7)
            val = (val << 1) | ((self.data[byte_i] >> bit_i) & 1)
            self.pos += 1
        return val

    def read_i(self, nbits: int) -> int:
        u = self.read_u(nbits)
        if u >= (1 << (nbits - 1)):
            u -= 1 << nbits
        return u

    def read_c(self, coord_fmt: int) -> int:
        wc = COORD_BITS[coord_fmt]
        return self.read_u(wc) if coord_fmt <= 2 else self.read_i(wc)


def opcode_mapping(mask: int) -> tuple[int, list[int], dict[int, int]]:
    """Leitet `w_op`, `opcode_lut` und die Encoder-Inversabbildung aus `active_opcode_mask` ab."""
    lut = [i for i in range(32) if (mask >> i) & 1]
    k = len(lut)
    if k == 0:
        return 0, [], {}
    w = 1 if k <= 2 else math.ceil(math.log2(k))
    return w, lut, {op: idx for idx, op in enumerate(lut)}


# =============================================================================
# 2. ANALYTISCHE KURVEN-AUSWERTUNG
# =============================================================================

@dataclass
class StrokeSeg:
    x0: float
    y0: float
    x1: float
    y1: float
    r0: float
    r1: float
    cap: int  # 0=Round, 1=Butt, 2=Square


@dataclass
class SubPath:
    pts: list[tuple[float, float]] = field(default_factory=list)
    closed: bool = False
    strokes: list[StrokeSeg] = field(default_factory=list)
    is_stroked: bool = False


def sample_quad(p0: tuple[float, float], c: tuple[float, float], p1: tuple[float, float], steps: int = 40) -> list[tuple[float, float]]:
    out = []
    for s in range(1, steps + 1):
        t = s / steps
        mt = 1.0 - t
        out.append((mt * mt * p0[0] + 2 * mt * t * c[0] + t * t * p1[0], mt * mt * p0[1] + 2 * mt * t * c[1] + t * t * p1[1]))
    return out


def sample_rational_conic(p0: tuple[float, float], c: tuple[float, float], p1: tuple[float, float], w: float, steps: int = 48) -> list[tuple[float, float]]:
    if w <= 0.0:
        raise ValueError("ERR_INVALID_CONIC_WEIGHT")
    out = []
    for s in range(1, steps + 1):
        t = s / steps
        mt = 1.0 - t
        b0, b1, b2 = mt * mt, 2.0 * w * mt * t, t * t
        den = b0 + b1 + b2
        out.append(((b0 * p0[0] + b1 * c[0] + b2 * p1[0]) / den, (b0 * p0[1] + b1 * c[1] + b2 * p1[1]) / den))
    return out


def sample_circular_arc(p0: tuple[float, float], p1: tuple[float, float], sweep_i8: int, steps: int = 56) -> list[tuple[float, float]]:
    dx, dy = p1[0] - p0[0], p1[1] - p0[1]
    chord = math.hypot(dx, dy)
    if sweep_i8 == 0 or chord < 1e-7:
        return [p1]
    dtheta = sweep_i8 * math.pi / 64.0
    half = dtheta * 0.5
    r = chord / (2.0 * abs(math.sin(half)))
    nx, ny = -dy / chord, dx / chord
    cot_half = 0.0 if abs(abs(half) - math.pi * 0.5) < 1e-7 else (1.0 / math.tan(half))
    off = 0.5 * chord * cot_half
    cx = 0.5 * (p0[0] + p1[0]) + off * nx
    cy = 0.5 * (p0[1] + p1[1]) + off * ny
    th0 = math.atan2(p0[1] - cy, p0[0] - cx)
    out = []
    for s in range(1, steps + 1):
        th = th0 + dtheta * (s / steps)
        out.append((cx + r * math.cos(th), cy + r * math.sin(th)))
    out[-1] = p1
    return out


def sample_elliptical_arc(p0: tuple[float, float], rx: float, ry: float, rot_u6: int, large: int, sweep: int, p1: tuple[float, float], steps: int = 64) -> list[tuple[float, float]]:
    if rx <= 1e-6 or ry <= 1e-6 or (abs(p0[0] - p1[0]) < 1e-7 and abs(p0[1] - p1[1]) < 1e-7):
        return [p1]
    phi = rot_u6 * math.pi / 64.0
    cphi, sphi = math.cos(phi), math.sin(phi)
    dx2, dy2 = (p0[0] - p1[0]) * 0.5, (p0[1] - p1[1]) * 0.5
    x1p = cphi * dx2 + sphi * dy2
    y1p = -sphi * dx2 + cphi * dy2
    lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry)
    if lam > 1.0:
        s_l = math.sqrt(lam)
        rx *= s_l
        ry *= s_l
    num = max(0.0, rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p)
    den = rx * rx * y1p * y1p + ry * ry * x1p * x1p
    sq = math.sqrt(num / den) if den > 1e-12 else 0.0
    if large == sweep:
        sq = -sq
    cxp = sq * (rx * y1p / ry)
    cyp = sq * (-ry * x1p / rx)
    cx = cphi * cxp - sphi * cyp + (p0[0] + p1[0]) * 0.5
    cy = sphi * cxp + cphi * cyp + (p0[1] + p1[1]) * 0.5

    def vec_ang(ux: float, uy: float, vx: float, vy: float) -> float:
        return math.atan2(ux * vy - uy * vx, ux * vx + uy * vy)

    ux, uy = (x1p - cxp) / rx, (y1p - cyp) / ry
    vx, vy = (-x1p - cxp) / rx, (-y1p - cyp) / ry
    th1 = vec_ang(1.0, 0.0, ux, uy)
    dth = vec_ang(ux, uy, vx, vy)
    if sweep == 0 and dth > 0:
        dth -= 2.0 * math.pi
    elif sweep == 1 and dth < 0:
        dth += 2.0 * math.pi
    out = []
    for s in range(1, steps + 1):
        th = th1 + dth * (s / steps)
        ct, st = math.cos(th), math.sin(th)
        out.append((cx + cphi * rx * ct - sphi * ry * st, cy + sphi * rx * ct + cphi * ry * st))
    out[-1] = p1
    return out


def sample_superellipse_closed(cx: float, cy: float, a: float, b: float, n: float, ccw: bool, steps: int = 128) -> list[tuple[float, float]]:
    p = 2.0 / n
    pts = []
    for s in range(steps):
        th = (2.0 * math.pi * s / steps) * (1.0 if ccw else -1.0)
        ct, st = math.cos(th), math.sin(th)
        x = cx + a * math.copysign(abs(ct) ** p, ct)
        y = cy + b * math.copysign(abs(st) ** p, st)
        pts.append((x, y))
    return pts


def sample_catmull_rom(knots: list[tuple[float, float]], alpha_code: int, closed: bool, seg_steps: int = 32) -> list[tuple[float, float]]:
    alpha = {0: 0.0, 1: 0.5, 2: 1.0, 3: 0.5}[alpha_code]
    tension = 0.75 if alpha_code == 3 else 0.0
    if closed:
        pts = [knots[-1]] + list(knots) + [knots[0], knots[1]]
    else:
        k_pre = (2 * knots[0][0] - knots[1][0], 2 * knots[0][1] - knots[1][1])
        k_post = (2 * knots[-1][0] - knots[-2][0], 2 * knots[-1][1] - knots[-2][1])
        pts = [k_pre] + list(knots) + [k_post]

    out = []
    for i in range(len(pts) - 3):
        p0, p1, p2, p3 = pts[i], pts[i + 1], pts[i + 2], pts[i + 3]

        def tj(ti: float, pa: tuple[float, float], pb: tuple[float, float]) -> float:
            d = max(1e-5, math.hypot(pb[0] - pa[0], pb[1] - pa[1]))
            return ti + (d ** alpha)

        t0 = 0.0
        t1 = tj(t0, p0, p1)
        t2 = tj(t1, p1, p2)
        t3 = tj(t2, p2, p3)
        for s in range(1, seg_steps + 1):
            t = t1 + (t2 - t1) * (s / seg_steps)
            a1 = ((t1 - t) / (t1 - t0) * p0[0] + (t - t0) / (t1 - t0) * p1[0], (t1 - t) / (t1 - t0) * p0[1] + (t - t0) / (t1 - t0) * p1[1])
            a2 = ((t2 - t) / (t2 - t1) * p1[0] + (t - t1) / (t2 - t1) * p2[0], (t2 - t) / (t2 - t1) * p1[1] + (t - t1) / (t2 - t1) * p2[1])
            a3 = ((t3 - t) / (t3 - t2) * p2[0] + (t - t2) / (t3 - t2) * p3[0], (t3 - t) / (t3 - t2) * p2[1] + (t - t2) / (t3 - t2) * p3[1])
            b1 = ((t2 - t) / (t2 - t0) * a1[0] + (t - t0) / (t2 - t0) * a2[0], (t2 - t) / (t2 - t0) * a1[1] + (t - t0) / (t2 - t0) * a2[1])
            b2 = ((t3 - t) / (t3 - t1) * a2[0] + (t - t1) / (t3 - t1) * a3[0], (t3 - t) / (t3 - t1) * a2[1] + (t - t1) / (t3 - t1) * a3[1])
            cx = (t2 - t) / (t2 - t1) * b1[0] + (t - t1) / (t2 - t1) * b2[0]
            cy = (t2 - t) / (t2 - t1) * b1[1] + (t - t1) / (t2 - t1) * b2[1]
            if tension > 0.0:
                u = s / seg_steps
                lx, ly = (1 - u) * p1[0] + u * p2[0], (1 - u) * p1[1] + u * p2[1]
                cx = (1 - tension) * cx + tension * lx
                cy = (1 - tension) * cy + tension * ly
            out.append((cx, cy))
    return out


def sample_clothoid(p0: tuple[float, float], p1: tuple[float, float], th0_i8: int, th1_i8: int, steps: int = 64) -> list[tuple[float, float]]:
    """Wertet eine G2-krümmungslineare Euler-Spirale (Klothoide) zwischen P0 und P1 aus."""
    dx, dy = p1[0] - p0[0], p1[1] - p0[1]
    chord = math.hypot(dx, dy)
    if chord < 1e-7:
        return [p1]
    phi0 = th0_i8 * math.pi / 128.0
    phi1 = th1_i8 * math.pi / 128.0
    c_mid = -0.5 * (phi0 + phi1)
    for _ in range(28):
        sy = 0.0
        dsy = 0.0
        for s in range(steps):
            u = (s + 0.5) / steps
            mu = 1.0 - u
            ang = phi0 * mu * mu + 2.0 * c_mid * u * mu + phi1 * u * u
            sy += math.sin(ang)
            dsy += 2.0 * u * mu * math.cos(ang)
        if abs(dsy) < 1e-9:
            break
        c_mid -= sy / dsy

    raw_pts = [(0.0, 0.0)]
    ix = iy = 0.0
    dt = 1.0 / steps
    for s in range(steps):
        u = (s + 0.5) * dt
        mu = 1.0 - u
        ang = phi0 * mu * mu + 2.0 * c_mid * u * mu + phi1 * u * u
        ix += math.cos(ang) * dt
        iy += math.sin(ang) * dt
        raw_pts.append((ix, iy))
    ex, ey = raw_pts[-1]
    elen = max(1e-8, math.hypot(ex, ey))
    chord_ang = math.atan2(dy, dx) - math.atan2(ey, ex)
    sc = chord / elen
    ca, sa = math.cos(chord_ang) * sc, math.sin(chord_ang) * sc
    out = [(p0[0] + ca * ux - sa * uy, p0[1] + sa * ux + ca * uy) for (ux, uy) in raw_pts[1:]]
    out[-1] = p1
    return out


def sample_wave(p0: tuple[float, float], p1: tuple[float, float], amp: float, half_cycles: int, phase_u2: int, steps: int = 80) -> list[tuple[float, float]]:
    dx, dy = p1[0] - p0[0], p1[1] - p0[1]
    chord = math.hypot(dx, dy)
    if chord < 1e-7:
        return [p1]
    nx, ny = -dy / chord, dx / chord
    phi0 = phase_u2 * (math.pi * 0.5)
    out = []
    for s in range(1, steps + 1):
        t = s / steps
        off = amp * math.sin(math.pi * half_cycles * t + phi0)
        out.append((p0[0] + dx * t + nx * off, p0[1] + dy * t + ny * off))
    return out


# =============================================================================
# 3. DIEDRISCHE SYMMETRIE-EXPANSION (VERT, HORIZ, DIAG, C2, D2, D4)
# =============================================================================

def reflect_point(pt: tuple[float, float], mode: int, ax: float, ay: float) -> tuple[float, float]:
    x, y = pt
    if mode == 1:
        return (2.0 * ax - x, y)
    if mode == 2:
        return (x, 2.0 * ay - y)
    if mode == 3:
        return (ax + (y - ay), ay + (x - ax))
    if mode == 4:
        return (ax - (y - ay), ay - (x - ax))
    if mode == 5:
        return (2.0 * ax - x, 2.0 * ay - y)
    return pt


def apply_single_symmetry(subpaths: list[SubPath], mode: int, join: int, ax: float, ay: float, rev_orient: bool) -> list[SubPath]:
    out: list[SubPath] = []
    for sp in subpaths:
        if sp.is_stroked:
            out.append(sp)
            mir_strokes = []
            for sg in sp.strokes:
                p0r = reflect_point((sg.x0, sg.y0), mode, ax, ay)
                p1r = reflect_point((sg.x1, sg.y1), mode, ax, ay)
                if abs(p0r[0] - sg.x0) < 1e-6 and abs(p0r[1] - sg.y0) < 1e-6 and abs(p1r[0] - sg.x1) < 1e-6 and abs(p1r[1] - sg.y1) < 1e-6:
                    continue
                mir_strokes.append(StrokeSeg(p0r[0], p0r[1], p1r[0], p1r[1], sg.r0, sg.r1, sg.cap))
            if mir_strokes:
                out.append(SubPath(strokes=mir_strokes, is_stroked=True))
            continue

        if join == 1 and not sp.closed and len(sp.pts) >= 2:
            mir = [reflect_point(p, mode, ax, ay) for p in reversed(sp.pts)]
            combined = list(sp.pts)
            if math.hypot(combined[-1][0] - mir[0][0], combined[-1][1] - mir[0][1]) < 1e-5:
                combined.extend(mir[1:])
            else:
                combined.extend(mir)
            is_cl = math.hypot(combined[0][0] - combined[-1][0], combined[0][1] - combined[-1][1]) < 1e-4
            out.append(SubPath(pts=combined, closed=is_cl))
        else:
            out.append(sp)
            if not sp.closed and len(sp.pts) == 2:
                p0r = reflect_point(sp.pts[0], mode, ax, ay)
                p1r = reflect_point(sp.pts[1], mode, ax, ay)
                if (math.hypot(p0r[0] - sp.pts[0][0], p0r[1] - sp.pts[0][1]) < 1e-5 and math.hypot(p1r[0] - sp.pts[1][0], p1r[1] - sp.pts[1][1]) < 1e-5) or (
                    math.hypot(p0r[0] - sp.pts[1][0], p0r[1] - sp.pts[1][1]) < 1e-5 and math.hypot(p1r[0] - sp.pts[0][0], p1r[1] - sp.pts[0][1]) < 1e-5
                ):
                    continue
            mir_pts = [reflect_point(p, mode, ax, ay) for p in sp.pts]
            if sp.closed and rev_orient:
                mir_pts.reverse()
            out.append(SubPath(pts=mir_pts, closed=sp.closed))
    return out


def expand_symmetry(subpaths: list[SubPath], mode: int, join: int, ax: float, ay: float) -> list[SubPath]:
    if mode == 0:
        return subpaths
    if mode in (1, 2, 3, 4):
        return apply_single_symmetry(subpaths, mode, join, ax, ay, rev_orient=True)
    if mode == 5:
        return apply_single_symmetry(subpaths, 5, join, ax, ay, rev_orient=False)
    if mode == 6:
        s1 = apply_single_symmetry(subpaths, 1, join, ax, ay, rev_orient=True)
        return apply_single_symmetry(s1, 2, join, ax, ay, rev_orient=True)
    if mode == 7:
        out: list[SubPath] = []
        for sp in subpaths:
            if not sp.closed and join == 1 and len(sp.pts) >= 2:
                mir45 = [reflect_point(p, 3, ax, ay) for p in reversed(sp.pts)]
                quad = list(sp.pts) + (mir45[1:] if math.hypot(sp.pts[-1][0] - mir45[0][0], sp.pts[-1][1] - mir45[0][1]) < 1e-4 else mir45)
                ring: list[tuple[float, float]] = []
                for k in range(4):
                    ang = k * (math.pi * 0.5)
                    ca, sa = round(math.cos(ang)), round(math.sin(ang))
                    rpts = [(ax + ca * (px - ax) - sa * (py - ay), ay + sa * (px - ax) + ca * (py - ay)) for (px, py) in quad]
                    if ring and math.hypot(ring[-1][0] - rpts[0][0], ring[-1][1] - rpts[0][1]) < 1e-4:
                        ring.extend(rpts[1:])
                    else:
                        ring.extend(rpts)
                out.append(SubPath(pts=ring, closed=True))
            else:
                if sp.closed:
                    mx = sum(p[0] for p in sp.pts) / len(sp.pts)
                    my = sum(p[1] for p in sp.pts) / len(sp.pts)
                    if math.hypot(mx - ax, my - ay) < 1e-3:
                        out.append(sp)
                        continue
                s1 = apply_single_symmetry([sp], 3, 0, ax, ay, rev_orient=True)
                s2 = apply_single_symmetry(s1, 1, 0, ax, ay, rev_orient=True)
                s3 = apply_single_symmetry(s2, 2, 0, ax, ay, rev_orient=True)
                out.extend(s3)
        return out
    return subpaths


# =============================================================================
# 4. FGF-v1.0-CONTAINER-ENCODER & BITSTREAM-VM-DECODER
# =============================================================================

@dataclass
class EvaluatedGlyph:
    advance: float
    subpaths: list[SubPath]
    color_layers: list[tuple["EvaluatedGlyph", tuple[int, int, int, int], tuple[int, int, int, int] | None]] | None = None


def dilate_polygon(pts: list[tuple[float, float]], dv: float, dh: float) -> list[tuple[float, float]]:
    """Anisotrope Kontur-Normalenverschiebung für Single-File-Weight-Synthese (Light..Bold)."""
    clean = list(pts)
    if len(clean) > 2 and math.hypot(clean[0][0] - clean[-1][0], clean[0][1] - clean[-1][1]) < 1e-5:
        clean.pop()
    n = len(clean)
    if n < 3:
        return pts
    out = []
    for i in range(n):
        p_prev = clean[(i - 1) % n]
        p_cur = clean[i]
        p_next = clean[(i + 1) % n]
        dx1, dy1 = p_cur[0] - p_prev[0], p_cur[1] - p_prev[1]
        dx2, dy2 = p_next[0] - p_cur[0], p_next[1] - p_cur[1]
        l1, l2 = max(1e-7, math.hypot(dx1, dy1)), max(1e-7, math.hypot(dx2, dy2))
        n1x, n1y = dy1 / l1, -dx1 / l1
        n2x, n2y = dy2 / l2, -dx2 / l2
        bx, by = n1x + n2x, n1y + n2y
        bl = math.hypot(bx, by)
        if bl < 1e-5:
            nx, ny, miter = n1x, n1y, 1.0
        else:
            nx, ny = bx / bl, by / bl
            miter = min(1.65, 1.0 / max(0.35, nx * n1x + ny * n1y))
        out.append((p_cur[0] + dv * nx * miter, p_cur[1] + dh * ny * miter))
    return out


class FgfFontDecoder:
    """Referenz-Decoder und Geometrie-VM für FGF v1.0 inkl. CRC-32- und Bounds-Prüfung."""

    def __init__(self, raw: bytes) -> None:
        if len(raw) < 68:
            raise ValueError("FGF-Datei zu kurz (< 68 Bytes)")
        body, crc_bytes = raw[:-4], raw[-4:]
        expected_crc = struct.unpack("<I", crc_bytes)[0]
        actual_crc = zlib.crc32(body) & 0xFFFFFFFF
        if actual_crc != expected_crc:
            raise ValueError(f"CRC-32-Fehler: erwartet 0x{expected_crc:08X}, berechnet 0x{actual_crc:08X}")

        fields = struct.unpack(HDR_FMT, body[:64])
        if fields[0] != b"\x89FGF" or fields[1] != 1 or fields[2] != 0:
            raise ValueError("Ungültiger FGF-v1.0-Header (Magic/Version)")

        self.coord_prec = fields[3]
        self.coord_fmt = self.coord_prec & 0x0F
        self.y_down = bool((self.coord_prec >> 4) & 1)
        self.delta_mode = bool((self.coord_prec >> 5) & 1)
        self.align_shift = (self.coord_prec >> 6) & 3
        self.tier_flags = fields[4]
        self.min_tier = self.tier_flags & 7
        self.max_tier = (self.tier_flags >> 3) & 7
        self.is_mono = bool((self.tier_flags >> 6) & 1)
        self.synth_styles = bool((self.tier_flags >> 7) & 1)
        self.op_mask = fields[5]
        self.feat_mask = fields[6]
        self.em = fields[7]
        self.ascender = fields[8]
        self.descender = fields[9]
        self.cap_height = fields[10]
        self.x_height = fields[11]
        self.default_advance = fields[12]
        self.base_weight = fields[13] * 10
        self.weight_gain = fields[14]
        self.italic_slope_q1_7 = fields[15]
        self.opt_and_lower = fields[16]
        self.super_scale = fields[17] / 64.0
        self.super_rise_pct = fields[18]
        self.sub_scale = fields[19] / 64.0
        self.sub_drop_pct = fields[20]
        self.glyph_count = fields[21]
        self.payload_size = fields[22]
        self.subr_count = fields[23]
        self.ext_words = fields[24]
        name_len = fields[25]
        self.name = fields[26][:name_len].decode("utf-8")
        self.w_op, self.op_lut, _ = opcode_mapping(self.op_mask)

        off = 64
        ext_len = self.ext_words * 4
        self.ext_raw = body[off : off + ext_len]
        off += ext_len

        self.glyph_dir: list[tuple[int, int, int, int, int, int, int, int, int]] = []
        prev_cp = -1
        for i in range(self.glyph_count):
            w0, w1 = struct.unpack_from("<II", body, off + i * 8)
            cp = w0 & 0x1FFFFF
            if cp <= prev_cp:
                raise ValueError("ERR_UNSORTED_DIRECTORY")
            prev_cp = cp
            kind = (w0 >> 21) & 3
            smode = (w0 >> 23) & 7
            sjoin = (w0 >> 26) & 1
            cadv = (w0 >> 27) & 1
            rtier = (w0 >> 28) & 7
            hlsb = (w0 >> 31) & 1
            poff = (w1 & 0xFFFFF) << (2 * self.align_shift)
            blen = (w1 >> 20) & 0xFFF
            self.glyph_dir.append((cp, kind, smode, sjoin, cadv, rtier, hlsb, poff, blen))
        off += self.glyph_count * 8

        self.subr_dir: list[tuple[int, int]] = []
        for i in range(self.subr_count):
            sw = struct.unpack_from("<I", body, off + i * 4)[0]
            self.subr_dir.append(((sw & 0xFFFFF) << (2 * self.align_shift), (sw >> 20) & 0xFFF))
        off += self.subr_count * 4

        self.payload = body[off : off + self.payload_size]
        if off + self.payload_size != len(body):
            raise ValueError("Container-Größenabweichung im Payload-Pool")

        self.anchors: dict[tuple[int, int, int], tuple[float, float]] = {}
        self.colr_palettes: list[list[tuple[int, int, int, int]]] = []
        self.colr_glyphs: dict[int, list[tuple[int, int, int, int]]] = {}
        self.math_assemblies: dict[int, tuple[int, list[tuple[int, int, int]]]] = {}
        self._parse_ext_chunks()

    def _parse_ext_chunks(self) -> None:
        p = 0
        n = len(self.ext_raw)
        while p + 4 <= n:
            tag, _rtier, words = struct.unpack_from("<BBH", self.ext_raw, p)
            chunk = self.ext_raw[p + 4 : p + 4 + words * 4]
            p += 4 + words * 4
            if tag == 0x04:
                cnt, _ = struct.unpack_from("<HH", chunk, 0)
                for i in range(cnt):
                    gid, cid, is_mk, ax, ay = struct.unpack_from("<HBBhh", chunk, 4 + i * 8)
                    self.anchors[(gid, cid, is_mk)] = (float(ax), float(ay))
            elif tag == 0x06:
                p_cnt, c_per, g_cnt = struct.unpack_from("<BBH", chunk, 0)
                q = 4
                for _ in range(p_cnt):
                    pal = []
                    for _ in range(c_per):
                        r, g, b, a = chunk[q : q + 4]
                        pal.append((r, g, b, a))
                        q += 4
                    self.colr_palettes.append(pal)
                for _ in range(g_cnt):
                    bgid, lcnt, _ = struct.unpack_from("<HBB", chunk, q)
                    q += 4
                    layers = []
                    for _ in range(lcnt):
                        lgid, pmode, cidx = struct.unpack_from("<HBB", chunk, q)
                        q += 4
                        cidx2 = cidx
                        if pmode > 0:
                            cidx2 = chunk[q]
                            q += 4
                        layers.append((lgid, pmode, cidx, cidx2))
                    self.colr_glyphs[bgid] = layers
            elif tag == 0x09:
                _ax_h, _r_th, asm_cnt, _cut_cnt = struct.unpack_from("<hhHH", chunk, 0)
                q = 8
                for _ in range(asm_cnt):
                    bgid, is_v, pcnt = struct.unpack_from("<HBB", chunk, q)
                    q += 4
                    parts = []
                    for _ in range(pcnt):
                        pgid, is_ext, ovl = struct.unpack_from("<HBB", chunk, q)
                        q += 4
                        parts.append((pgid, is_ext, ovl))
                    self.math_assemblies[bgid] = (is_v, parts)

    def _exec_stream(
        self,
        br: BitReader,
        xform_fn=lambda x, y: (x, y),
        parity_flip: bool = False,
        scale_stroke: float = 1.0,
        call_depth: int = 0,
    ) -> list[SubPath]:
        if call_depth > 4:
            raise ValueError("ERR_CALL_DEPTH_EXCEEDED")
        wc = COORD_BITS[self.coord_fmt]
        subpaths: list[SubPath] = []
        cur_sp: SubPath | None = None
        cx, cy = 0.0, 0.0
        sx, sy = 0.0, 0.0
        stroke_r = 0.0
        stroke_cap = 0
        sym_stack: list[tuple[int, int, float, float, int]] = []

        def emit_line_or_stroke(nx: float, ny: float) -> None:
            nonlocal cur_sp, cx, cy
            if cur_sp is None:
                cur_sp = SubPath(pts=[(cx, cy)], is_stroked=(stroke_r > 0))
                subpaths.append(cur_sp)
            if stroke_r > 0:
                cur_sp.is_stroked = True
                cur_sp.strokes.append(StrokeSeg(cx, cy, nx, ny, stroke_r, stroke_r, stroke_cap))
            else:
                cur_sp.pts.append((nx, ny))
            cx, cy = nx, ny

        def emit_poly(pts_seq: list[tuple[float, float]]) -> None:
            for px, py in pts_seq:
                emit_line_or_stroke(px, py)

        while br.rem() > 0:
            op_idx = br.read_u(self.w_op)
            if op_idx >= len(self.op_lut):
                raise ValueError("ERR_INVALID_OPCODE_INDEX")
            op = self.op_lut[op_idx]
            if op == OP_M:
                rx, ry = br.read_c(self.coord_fmt), br.read_c(self.coord_fmt)
                cx, cy = xform_fn(float(rx), float(ry))
                sx, sy = cx, cy
                cur_sp = SubPath(pts=[(cx, cy)], is_stroked=(stroke_r > 0))
                subpaths.append(cur_sp)
            elif op == OP_L:
                rx, ry = br.read_c(self.coord_fmt), br.read_c(self.coord_fmt)
                nx, ny = xform_fn(float(rx), float(ry))
                emit_line_or_stroke(nx, ny)
            elif op == OP_HV:
                is_v = br.read_u(1)
                v = float(br.read_c(self.coord_fmt))
                if is_v == 0:
                    nx_t, _ = xform_fn(v, 0.0)
                    emit_line_or_stroke(nx_t, cy)
                else:
                    _, ny_t = xform_fn(0.0, v)
                    emit_line_or_stroke(cx, ny_t)
            elif op == OP_Z:
                if cur_sp is not None and not cur_sp.is_stroked:
                    if math.hypot(cx - sx, cy - sy) > 1e-6:
                        cur_sp.pts.append((sx, sy))
                    cur_sp.closed = True
                    cx, cy = sx, sy
            elif op == OP_Q:
                qcx, qcy = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                qx, qy = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                emit_poly(sample_quad((cx, cy), (qcx, qcy), (qx, qy)))
            elif op == OP_RQ:
                qcx, qcy = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                qx, qy = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                w = br.read_u(8) / 64.0
                emit_poly(sample_rational_conic((cx, cy), (qcx, qcy), (qx, qy), w))
            elif op == OP_A:
                ax_p, ay_p = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                sw = br.read_i(8)
                if parity_flip:
                    sw = -sw
                emit_poly(sample_circular_arc((cx, cy), (ax_p, ay_p), sw))
            elif op == OP_EA:
                rx, ry = float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt))
                rot = br.read_u(6)
                lg = br.read_u(1)
                sw = br.read_u(1) ^ (1 if parity_flip else 0)
                ex, ey = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                emit_poly(sample_elliptical_arc((cx, cy), rx, ry, rot, lg, sw, (ex, ey)))
            elif op == OP_CIRC:
                ccx, ccy = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                cr = float(br.read_c(self.coord_fmt)) * scale_stroke
                ccw = bool(br.read_u(1)) ^ parity_flip
                if stroke_r > 0:
                    pts = sample_superellipse_closed(ccx, ccy, cr, cr, 2.0, True, 96)
                    pts.append(pts[0])
                    sp_c = SubPath(is_stroked=True)
                    for k in range(len(pts) - 1):
                        sp_c.strokes.append(StrokeSeg(pts[k][0], pts[k][1], pts[k + 1][0], pts[k + 1][1], stroke_r, stroke_r, 0))
                    subpaths.append(sp_c)
                else:
                    pts = sample_superellipse_closed(ccx, ccy, cr, cr, 2.0, ccw, 96)
                    subpaths.append(SubPath(pts=pts, closed=True))
            elif op == OP_LP:
                mode = br.read_u(2)
                n_exp = br.read_u(6) / 8.0
                a = float(br.read_c(self.coord_fmt)) * scale_stroke
                b = float(br.read_c(self.coord_fmt)) * scale_stroke
                lx, ly = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                if mode in (0, 1):
                    ccw = (mode == 0) ^ parity_flip
                    pts = sample_superellipse_closed(lx, ly, a, b, n_exp, ccw, 128)
                    subpaths.append(SubPath(pts=pts, closed=True))
            elif op == OP_CR:
                alpha_c = br.read_u(2)
                closed = bool(br.read_u(1))
                n_pts = br.read_u(5) + 2
                knots = [(cx, cy)]
                for _ in range(n_pts):
                    knots.append(xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt))))
                emit_poly(sample_catmull_rom(knots, alpha_c, closed))
                if closed and cur_sp is not None and not cur_sp.is_stroked:
                    cur_sp.closed = True
            elif op == OP_CLOTHOID:
                ex, ey = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                th0 = br.read_i(8) * (-1 if parity_flip else 1)
                th1 = br.read_i(8) * (-1 if parity_flip else 1)
                emit_poly(sample_clothoid((cx, cy), (ex, ey), th0, th1))
            elif op == OP_WAVE:
                ex, ey = xform_fn(float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt)))
                amp_raw = br.read_i(8)
                amp = (amp_raw * 0.25 if self.coord_fmt <= 1 else float(amp_raw)) * (-1.0 if parity_flip else 1.0)
                hcyc = br.read_u(6)
                ph = br.read_u(2)
                emit_poly(sample_wave((cx, cy), (ex, ey), amp, hcyc, ph))
            elif op == OP_SYM:
                act = br.read_u(1)
                if act == 1:
                    sm = br.read_u(3)
                    sj = br.read_u(1)
                    ax_f = (br.read_u(wc + 1) if self.coord_fmt <= 2 else br.read_i(wc + 1)) * 0.5
                    ay_f = ax_f
                    if sm >= 3:
                        ay_f = (br.read_u(wc + 1) if self.coord_fmt <= 2 else br.read_i(wc + 1)) * 0.5
                    elif sm == 2:
                        ay_f, ax_f = ax_f, 0.0
                    sym_stack.append((sm, sj, ax_f, ay_f, len(subpaths)))
                    cur_sp = None
                else:
                    sm, sj, ax_f, ay_f, idx0 = sym_stack.pop()
                    scoped = subpaths[idx0:]
                    subpaths[idx0:] = expand_symmetry(scoped, sm, sj, ax_f, ay_f)
                    cur_sp = None
            elif op == OP_CALL:
                wide = br.read_u(1)
                sid = br.read_u(15 if wide else 7)
                if sid >= len(self.subr_dir):
                    raise ValueError("ERR_INVALID_SUBR_ID")
                xf = br.read_u(3)
                anc = br.read_u(2)
                tx, ty, sc = 0.0, 0.0, 1.0
                if anc == 1:
                    tx, ty = cx, cy
                elif anc == 2:
                    tx, ty = float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt))
                elif anc == 3:
                    tx, ty = float(br.read_c(self.coord_fmt)), float(br.read_c(self.coord_fmt))
                    sc = br.read_u(8) / 64.0
                soff, sblen = self.subr_dir[sid]
                sbr = BitReader(self.payload[soff : soff + ((sblen + 7) >> 3)], sblen)
                flip_x = bool(xf & 1)
                flip_y = bool(xf & 2)
                swap_xy = bool(xf & 4)
                p_sub = parity_flip ^ flip_x ^ flip_y ^ swap_xy

                def sub_xf(u: float, v: float) -> tuple[float, float]:
                    if swap_xy:
                        u, v = v, u
                    if flip_x:
                        u = -u
                    if flip_y:
                        v = -v
                    return xform_fn(u * sc + tx, v * sc + ty)

                child_sps = self._exec_stream(sbr, sub_xf, p_sub, scale_stroke * sc, call_depth + 1)
                if flip_x ^ flip_y ^ swap_xy:
                    for csp in child_sps:
                        if csp.closed:
                            csp.pts.reverse()
                subpaths.extend(child_sps)
                cur_sp = None
            elif op == OP_STROKE:
                stroke_cap = br.read_u(2)
                _join = br.read_u(2)
                stroke_r = (br.read_u(8) / 16.0) * scale_stroke
                cur_sp = None
        return subpaths

    def eval_glyph(self, gid: int, weight: int | None = None, italic: bool = False, derive_depth: int = 0) -> EvaluatedGlyph:
        if derive_depth > 2:
            raise ValueError("ERR_DERIVE_CYCLE")
        _cp, kind, smode, sjoin, cadv, _rtier, hlsb, poff, blen = self.glyph_dir[gid]
        wc = COORD_BITS[self.coord_fmt]

        if derive_depth == 0 and gid in self.colr_glyphs and self.colr_palettes:
            pal = self.colr_palettes[1 if len(self.colr_palettes) > 1 else 0]
            layers_out = []
            adv = float(self.default_advance)
            for lgid, pmode, c0, c1 in self.colr_glyphs[gid]:
                eg = self.eval_glyph(lgid, weight=weight, italic=italic, derive_depth=1)
                adv = eg.advance
                col0 = pal[c0] if c0 < len(pal) else (224, 90, 43, 255)
                col1 = pal[c1] if (pmode > 0 and c1 < len(pal)) else None
                layers_out.append((eg, col0, col1))
            return EvaluatedGlyph(advance=adv, subpaths=[], color_layers=layers_out)

        if kind == 0:
            return EvaluatedGlyph(advance=float(self.default_advance), subpaths=[])

        if kind == 2:
            rec = self.payload[poff : poff + blen]
            ctl = rec[0]
            preset = ctl & 0x0F
            wide_t = bool((ctl >> 4) & 1)
            no_opt = bool((ctl >> 7) & 1)
            base_gid = struct.unpack_from("<H", rec, 1)[0] if wide_t else rec[1]
            base_g = self.eval_glyph(base_gid, weight=None, italic=False, derive_depth=derive_depth + 1)

            ch = float(self.cap_height)
            xh = float(self.x_height)
            low_sx = (48 + (self.opt_and_lower & 0x0F)) / 64.0
            gamma = 0.0 if no_opt else ((self.opt_and_lower >> 4) / 16.0)

            if preset == 0x1:
                sx, sy = low_sx, xh / ch
                dx, dy = 0.0, (ch - xh) if self.y_down else 0.0
            elif preset == 0x2:
                sx = sy = self.super_scale
                rise = (self.super_rise_pct / 100.0) * ch
                dx = 0.0
                dy = (ch * (1.0 - sy) - rise) if self.y_down else rise
            elif preset == 0x3:
                sx = sy = self.sub_scale
                drop = (self.sub_drop_pct / 100.0) * ch
                dx = 0.0
                dy = (ch * (1.0 - sy) - drop) if self.y_down else drop
            elif preset == 0x6:
                sx, sy, dx, dy = -1.0, 1.0, base_g.advance, 0.0
            else:
                sx, sy, dx, dy = 1.0, 1.0, 0.0, 0.0

            s_mean = 0.5 * (abs(sx) + abs(sy))
            opt_boost = (s_mean ** (-gamma)) if (gamma > 0 and 0 < s_mean < 1.0) else 1.0

            out_sps: list[SubPath] = []
            for sp in base_g.subpaths:
                if sp.is_stroked:
                    ns = [
                        StrokeSeg(
                            sg.x0 * sx + dx, sg.y0 * sy + dy,
                            sg.x1 * sx + dx, sg.y1 * sy + dy,
                            sg.r0 * s_mean * opt_boost, sg.r1 * s_mean * opt_boost, sg.cap,
                        )
                        for sg in sp.strokes
                    ]
                    out_sps.append(SubPath(strokes=ns, is_stroked=True))
                else:
                    pts_scaled = [(px * sx + dx, py * sy + dy) for (px, py) in sp.pts]
                    if sp.closed and opt_boost > 1.01:
                        ref_stem = 0.11 * float(self.em)
                        dil = 0.5 * ref_stem * (opt_boost - 1.0) * s_mean
                        pts_scaled = dilate_polygon(pts_scaled, dil, dil)
                    if sx * sy < 0 and sp.closed:
                        pts_scaled.reverse()
                    out_sps.append(SubPath(pts=pts_scaled, closed=sp.closed))
            eg = EvaluatedGlyph(advance=base_g.advance * abs(sx), subpaths=out_sps)
            return self._apply_style_synthesis(eg, weight, italic) if derive_depth == 0 else eg

        nbytes = (blen + 7) >> 3
        br = BitReader(self.payload[poff : poff + nbytes], blen)
        adv = float(br.read_u(wc)) if cadv else float(self.default_advance)
        lsb = float(br.read_i(wc)) if hlsb else 0.0
        ax_s, ay_s = 0.0, 0.0
        if smode in (1, 2):
            v = (br.read_u(wc + 1) if self.coord_fmt <= 2 else br.read_i(wc + 1)) * 0.5
            if smode == 1:
                ax_s = v
            else:
                ay_s = v
        elif smode >= 3:
            ax_s = (br.read_u(wc + 1) if self.coord_fmt <= 2 else br.read_i(wc + 1)) * 0.5
            ay_s = (br.read_u(wc + 1) if self.coord_fmt <= 2 else br.read_i(wc + 1)) * 0.5

        sps = self._exec_stream(br, xform_fn=lambda x, y: (x + lsb, y))
        sps = expand_symmetry(sps, smode, sjoin, ax_s + lsb, ay_s)
        eg = EvaluatedGlyph(advance=adv, subpaths=sps)
        return self._apply_style_synthesis(eg, weight, italic) if derive_depth == 0 else eg

    def _apply_style_synthesis(self, eg: EvaluatedGlyph, weight: int | None, italic: bool) -> EvaluatedGlyph:
        if not self.synth_styles:
            return eg
        sps = eg.subpaths
        if weight is not None and weight != self.base_weight:
            gv = (self.weight_gain >> 4) & 0x0F
            rh = (self.weight_gain & 0x0F) / 16.0
            dv = ((weight - self.base_weight) / 300.0) * (gv * float(self.em) / 256.0)
            dh = rh * dv
            new_sps: list[SubPath] = []
            for sp in sps:
                if sp.is_stroked:
                    ns = []
                    for sg in sp.strokes:
                        dx, dy = sg.x1 - sg.x0, sg.y1 - sg.y0
                        lsq = dx * dx + dy * dy
                        if lsq > 1e-9:
                            tx2, ty2 = (dx * dx) / lsq, (dy * dy) / lsq
                            dr = dv * ty2 + dh * tx2
                        else:
                            dr = dv
                        ns.append(StrokeSeg(sg.x0, sg.y0, sg.x1, sg.y1, max(0.4, sg.r0 + dr), max(0.4, sg.r1 + dr), sg.cap))
                    new_sps.append(SubPath(strokes=ns, is_stroked=True))
                elif sp.closed and len(sp.pts) >= 3:
                    new_sps.append(SubPath(pts=dilate_polygon(sp.pts, dv, dh), closed=True))
                else:
                    new_sps.append(sp)
            sps = new_sps

        if italic and self.italic_slope_q1_7 != 0:
            sigma = self.italic_slope_q1_7 / 128.0
            y_base = float(self.cap_height) if self.y_down else 0.0
            dx_opt = -sigma * (float(self.x_height) * 0.5)

            def skew_pt(px: float, py: float) -> tuple[float, float]:
                h = (y_base - py) if self.y_down else py
                return (px + sigma * h + dx_opt, py)

            sk_sps: list[SubPath] = []
            for sp in sps:
                if sp.is_stroked:
                    ns = [StrokeSeg(*skew_pt(s.x0, s.y0), *skew_pt(s.x1, s.y1), s.r0, s.r1, s.cap) for s in sp.strokes]
                    sk_sps.append(SubPath(strokes=ns, is_stroked=True))
                else:
                    sk_sps.append(SubPath(pts=[skew_pt(x, y) for (x, y) in sp.pts], closed=sp.closed))
            sps = sk_sps

        return EvaluatedGlyph(advance=eg.advance, subpaths=sps, color_layers=eg.color_layers)


def build_fgf_file(
    name: str,
    coord_fmt: int,
    y_down: bool,
    op_list: list[int],
    feat_mask: int,
    em: int,
    cap_h: int,
    x_h: int,
    def_adv: int,
    glyphs: list[tuple[int, int, int, int, int, int, bytes, int]],
    subrs: list[tuple[bytes, int]] | None = None,
    ext_chunks: bytes = b"",
    monospace: bool = False,
    synth_styles: bool = True,
    weight_gain: int = 0x8B,
    italic_slope: int = 22,
) -> bytes:
    """Baut eine vollständige FGF-v1.0-Binärdatei inkl. sortiertem Directory und IEEE-CRC-32."""
    subrs = subrs or []
    op_mask = 0
    for op in op_list:
        op_mask |= 1 << op
    min_t = min(g[5] for g in glyphs)
    max_t = max(g[5] for g in glyphs)
    if ext_chunks:
        p = 0
        while p + 4 <= len(ext_chunks):
            _, ct, words = struct.unpack_from("<BBH", ext_chunks, p)
            max_t = max(max_t, ct)
            p += 4 + words * 4

    coord_prec = (coord_fmt & 0x0F) | ((1 if y_down else 0) << 4)
    tier_flags = (min_t & 7) | ((max_t & 7) << 3) | ((1 if monospace else 0) << 6) | ((1 if synth_styles else 0) << 7)

    payload = bytearray()
    subr_dir = bytearray()
    for sblob, sblen in subrs:
        soff = len(payload)
        payload.extend(sblob)
        subr_dir.extend(struct.pack("<I", ((sblen & 0xFFF) << 20) | (soff & 0xFFFFF)))

    glyphs_sorted = sorted(glyphs, key=lambda g: g[0])
    g_dir = bytearray()
    for cp, kind, smode, sjoin, cadv, rtier, blob, blen in glyphs_sorted:
        poff = 0 if kind == 0 else len(payload)
        if kind != 0:
            payload.extend(blob)
        w0 = (
            (cp & 0x1FFFFF)
            | ((kind & 3) << 21)
            | ((smode & 7) << 23)
            | ((sjoin & 1) << 26)
            | ((cadv & 1) << 27)
            | ((rtier & 7) << 28)
        )
        w1 = (poff & 0xFFFFF) | ((blen & 0xFFF) << 20)
        g_dir.extend(struct.pack("<II", w0, w1))

    if len(ext_chunks) % 4 != 0:
        raise ValueError("EXT-Chunks müssen auf 4 Bytes ausgerichtet sein")
    nb = name.encode("utf-8")[:19]
    hdr = struct.pack(
        HDR_FMT,
        b"\x89FGF", 1, 0,
        coord_prec, tier_flags, op_mask, feat_mask,
        em, cap_h, -(em - cap_h), cap_h, x_h, def_adv,
        40, weight_gain, italic_slope, 0x8A, 38, 45, 38, -18,
        len(glyphs_sorted), len(payload), len(subrs), len(ext_chunks) // 4,
        len(nb), nb + b"\x00" * (19 - len(nb)),
    )
    body = hdr + ext_chunks + bytes(g_dir) + bytes(subr_dir) + bytes(payload)
    crc = zlib.crc32(body) & 0xFFFFFFFF
    return body + struct.pack("<I", crc)


# =============================================================================
# 5. 512x512-8-BIT-RGBA-PNG-RASTERIZER (16x-SUBPIXEL-ANTI-ALIASING)
# =============================================================================

def write_rgba_png(path: str, width: int, height: int, rgba_bytes: bytearray | bytes) -> None:
    """Schreibt ein standardkonformes 8-Bit-RGBA-PNG (`color_type = 6`) ohne Zusatzpakete."""
    assert len(rgba_bytes) == width * height * 4

    def png_chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw_rows = bytearray()
    stride = width * 4
    for y in range(height):
        raw_rows.append(0)
        raw_rows.extend(rgba_bytes[y * stride : (y + 1) * stride])

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw_rows), level=9)
    png = b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", ihdr) + png_chunk(b"IDAT", idat) + png_chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def compute_scene_bbox(items: list[tuple[EvaluatedGlyph, float, float]]) -> tuple[float, float, float, float]:
    xmin, ymin, xmax, ymax = 1e9, 1e9, -1e9, -1e9

    def visit(eg: EvaluatedGlyph, ox: float, oy: float) -> None:
        nonlocal xmin, ymin, xmax, ymax
        if eg.color_layers:
            for leg, _, _ in eg.color_layers:
                visit(leg, ox, oy)
        for sp in eg.subpaths:
            if sp.is_stroked:
                for sg in sp.strokes:
                    pad0 = sg.r0 * (1.42 if sg.cap == 2 else 1.0)
                    pad1 = sg.r1 * (1.42 if sg.cap == 2 else 1.0)
                    xmin = min(xmin, sg.x0 + ox - pad0, sg.x1 + ox - pad1)
                    xmax = max(xmax, sg.x0 + ox + pad0, sg.x1 + ox + pad1)
                    ymin = min(ymin, sg.y0 + oy - pad0, sg.y1 + oy - pad1)
                    ymax = max(ymax, sg.y0 + oy + pad0, sg.y1 + oy + pad1)
            else:
                for px, py in sp.pts:
                    xmin = min(xmin, px + ox)
                    xmax = max(xmax, px + ox)
                    ymin = min(ymin, py + oy)
                    ymax = max(ymax, py + oy)

    for eg, ox, oy in items:
        visit(eg, ox, oy)
    return xmin, ymin, xmax, ymax


def rasterize_coverage_512(
    subpaths: list[SubPath],
    ox: float,
    oy: float,
    scale: float,
    tx: float,
    ty: float,
    y_down: bool,
    width: int = 512,
    height: int = 512,
) -> list[float]:
    cov = [0.0] * (width * height)

    def map_pt(px: float, py: float) -> tuple[float, float]:
        sx = (px + ox) * scale + tx
        sy = ((py + oy) * scale + ty) if y_down else (height - ((py + oy) * scale + ty))
        return sx, sy

    edges: list[tuple[float, float, float, float, int]] = []
    for sp in subpaths:
        if sp.is_stroked or len(sp.pts) < 3:
            continue
        mpts = [map_pt(x, y) for (x, y) in sp.pts]
        n = len(mpts)
        for i in range(n):
            x0, y0 = mpts[i]
            x1, y1 = mpts[(i + 1) % n]
            if abs(y1 - y0) < 1e-8:
                continue
            if y0 < y1:
                edges.append((y0, y1, x0, (x1 - x0) / (y1 - y0), +1))
            else:
                edges.append((y1, y0, x1, (x0 - x1) / (y0 - y1), -1))

    if edges:
        ss_y = 16
        inv_ss = 1.0 / ss_y
        for py in range(height):
            y_top, y_bot = float(py), float(py + 1)
            row_edges = [e for e in edges if e[1] > y_top and e[0] < y_bot]
            if not row_edges:
                continue
            row_acc = [0.0] * width
            row_diff = [0] * (width + 1)
            for s in range(ss_y):
                ys = py + (s + 0.5) * inv_ss
                hits: list[tuple[float, int]] = []
                for ymin, ymax, x_ymin, slope, wdir in row_edges:
                    if ymin <= ys < ymax:
                        hits.append((x_ymin + (ys - ymin) * slope, wdir))
                if len(hits) < 2:
                    continue
                hits.sort(key=lambda h: h[0])
                winding = 0
                seg_start = 0.0
                for xh, wd in hits:
                    prev_w = winding
                    winding += wd
                    if prev_w == 0 and winding != 0:
                        seg_start = xh
                    elif prev_w != 0 and winding == 0:
                        xa = max(0.0, min(float(width), seg_start))
                        xb = max(0.0, min(float(width), xh))
                        if xb > xa:
                            ia, ib = int(xa), int(xb)
                            if ia == ib:
                                if ia < width:
                                    row_acc[ia] += xb - xa
                            else:
                                if ia < width:
                                    row_acc[ia] += (ia + 1) - xa
                                if ia + 1 < ib:
                                    row_diff[ia + 1] += 1
                                    row_diff[min(width, ib)] -= 1
                                if ib < width:
                                    row_acc[ib] += xb - ib
            run = 0
            base = py * width
            for px in range(width):
                run += row_diff[px]
                v = (row_acc[px] + run) * inv_ss
                if v > 0.0:
                    cov[base + px] = min(1.0, v)

    for sp in subpaths:
        if not sp.is_stroked:
            continue
        for sg in sp.strokes:
            ax, ay = map_pt(sg.x0, sg.y0)
            bx, by = map_pt(sg.x1, sg.y1)
            r0, r1 = sg.r0 * scale, sg.r1 * scale
            rmax = max(r0, r1) * (1.45 if sg.cap == 2 else 1.0) + 1.5
            x0_i = max(0, int(math.floor(min(ax, bx) - rmax)))
            x1_i = min(width - 1, int(math.ceil(max(ax, bx) + rmax)))
            y0_i = max(0, int(math.floor(min(ay, by) - rmax)))
            y1_i = min(height - 1, int(math.ceil(max(ay, by) + rmax)))
            vx, vy = bx - ax, by - ay
            lsq = vx * vx + vy * vy
            slen = math.sqrt(lsq) if lsq > 1e-9 else 0.0
            ux, uy = (vx / slen, vy / slen) if slen > 1e-9 else (1.0, 0.0)

            for py in range(y0_i, y1_i + 1):
                pyc = py + 0.5
                base = py * width
                for px in range(x0_i, x1_i + 1):
                    pxc = px + 0.5
                    dx, dy = pxc - ax, pyc - ay
                    if sg.cap == 0:
                        t = max(0.0, min(1.0, (dx * vx + dy * vy) / lsq)) if lsq > 1e-9 else 0.0
                        r_loc = r0 + (r1 - r0) * t
                        dist = math.hypot(dx - t * vx, dy - t * vy) - r_loc
                    else:
                        along = dx * ux + dy * uy
                        perp = abs(-dx * uy + dy * ux)
                        t = max(0.0, min(1.0, along / slen)) if slen > 1e-9 else 0.0
                        r_loc = r0 + (r1 - r0) * t
                        ext = r_loc if sg.cap == 2 else 0.0
                        d_along = max(-ext - along, along - (slen + ext))
                        d_perp = perp - r_loc
                        dist = math.hypot(max(0.0, d_along), max(0.0, d_perp)) + min(0.0, max(d_along, d_perp))
                    alpha = max(0.0, min(1.0, 0.5 - dist))
                    if alpha > cov[base + px]:
                        cov[base + px] = alpha
    return cov


def render_scene_to_png(
    out_png: str,
    items: list[tuple[EvaluatedGlyph, float, float]],
    y_down: bool,
    width: int = 512,
    height: int = 512,
    margin: float = 12.0,
) -> None:
    """Rendert 1–2 dekodierte Glyphen in maximal möglicher Größe als 512x512-RGBA-PNG."""
    xmin, ymin, xmax, ymax = compute_scene_bbox(items)
    bw = max(1e-3, xmax - xmin)
    bh = max(1e-3, ymax - ymin)
    usable = width - 2.0 * margin
    scale = min(usable / bw, usable / bh)
    cx_mid, cy_mid = 0.5 * (xmin + xmax), 0.5 * (ymin + ymax)
    tx = width * 0.5 - cx_mid * scale
    ty = height * 0.5 - cy_mid * scale

    pm_r = [0.0] * (width * height)
    pm_g = [0.0] * (width * height)
    pm_b = [0.0] * (width * height)
    pm_a = [0.0] * (width * height)

    def composite_layer(cov: list[float], col_top: tuple[int, int, int, int], col_bot: tuple[int, int, int, int]) -> None:
        for y in range(height):
            t_grad = y / max(1, height - 1)
            cr = (col_top[0] * (1.0 - t_grad) + col_bot[0] * t_grad) / 255.0
            cg = (col_top[1] * (1.0 - t_grad) + col_bot[1] * t_grad) / 255.0
            cb = (col_top[2] * (1.0 - t_grad) + col_bot[2] * t_grad) / 255.0
            ca_base = (col_top[3] * (1.0 - t_grad) + col_bot[3] * t_grad) / 255.0
            base = y * width
            for x in range(width):
                c = cov[base + x]
                if c <= 0.0:
                    continue
                sa = c * ca_base
                inv = 1.0 - sa
                idx = base + x
                pm_r[idx] = cr * sa + pm_r[idx] * inv
                pm_g[idx] = cg * sa + pm_g[idx] * inv
                pm_b[idx] = cb * sa + pm_b[idx] * inv
                pm_a[idx] = sa + pm_a[idx] * inv

    default_top = (244, 122, 62, 255)
    default_bot = (198, 66, 26, 255)

    for eg, ox, oy in items:
        if eg.color_layers:
            for leg, col0, col1 in eg.color_layers:
                cov = rasterize_coverage_512(leg.subpaths, ox, oy, scale, tx, ty, y_down, width, height)
                composite_layer(cov, col0, col1 if col1 is not None else col0)
        else:
            cov = rasterize_coverage_512(eg.subpaths, ox, oy, scale, tx, ty, y_down, width, height)
            composite_layer(cov, default_top, default_bot)

    rgba = bytearray(width * height * 4)
    for i in range(width * height):
        a = pm_a[i]
        if a <= 1e-5:
            continue
        ia = min(255, max(1, int(round(a * 255.0))))
        ir = min(255, max(0, int(round((pm_r[i] / a) * 255.0))))
        ig = min(255, max(0, int(round((pm_g[i] / a) * 255.0))))
        ib = min(255, max(0, int(round((pm_b[i] / a) * 255.0))))
        j = i * 4
        rgba[j], rgba[j + 1], rgba[j + 2], rgba[j + 3] = ir, ig, ib, ia

    write_rgba_png(out_png, width, height, rgba)


# =============================================================================
# 6. NORMATIVE REFERENZ-TESTVEKTOREN (B.1..B.14 & C.1..C.5)
# =============================================================================

@dataclass
class ShowcaseVector:
    code: str
    slug: str
    fgf_bytes: bytes
    scene: list[tuple[EvaluatedGlyph, float, float]]
    y_down: bool


def build_reference_vectors() -> list[ShowcaseVector]:
    """Erzeugt und dekodiert alle 19 normativen FGF-v1.0-Referenz-Testdateien."""
    vecs: list[ShowcaseVector] = []

    # B.1: M, L, Z ('A')
    ops = [OP_M, OP_L, OP_Z]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    outer_a = [(128, 12), (236, 240), (186, 240), (162, 184), (94, 184), (70, 240), (20, 240)]
    bw.write_u(m[OP_M], w); bw.write_c(outer_a[0][0], 2); bw.write_c(outer_a[0][1], 2)
    for px, py in outer_a[1:]:
        bw.write_u(m[OP_L], w); bw.write_c(px, 2); bw.write_c(py, 2)
    bw.write_u(m[OP_Z], w)
    inner_a = [(128, 76), (106, 146), (150, 146)]
    bw.write_u(m[OP_M], w); bw.write_c(inner_a[0][0], 2); bw.write_c(inner_a[0][1], 2)
    for px, py in inner_a[1:]:
        bw.write_u(m[OP_L], w); bw.write_c(px, 2); bw.write_c(py, 2)
    bw.write_u(m[OP_Z], w)
    fgf = build_fgf_file("FGF B1 MLZ", 2, True, ops, 0x0000, 256, 240, 160, 256, [(0x0041, 1, 0, 0, 0, 0, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.1", "fgf_b01_mlz_A", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.2: HV ('Ϝ')
    ops = [OP_M, OP_HV, OP_Z]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_M], w); bw.write_c(1, 0); bw.write_c(0, 0)
    for is_v, val in [(0, 13), (1, 4), (0, 11), (1, 2), (0, 5), (1, 6), (0, 10), (1, 8), (0, 5), (1, 13), (0, 7), (1, 15), (0, 1), (1, 13), (0, 2), (1, 2), (0, 1)]:
        bw.write_u(m[OP_HV], w); bw.write_u(is_v, 1); bw.write_c(val, 0)
    bw.write_u(m[OP_Z], w)
    fgf = build_fgf_file("FGF B2 HV", 0, True, ops, 0x0000, 15, 15, 10, 14, [(0x03DC, 1, 0, 0, 0, 0, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.2", "fgf_b02_hv_digamma", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.3: Q ('G')
    ops = [OP_M, OP_L, OP_Z, OP_Q]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_M], w); bw.write_c(222, 2); bw.write_c(74, 2)
    bw.write_u(m[OP_L], w); bw.write_c(184, 2); bw.write_c(92, 2)
    for cx, cy, x, y in [(166, 52, 130, 52), (66, 52, 66, 128), (66, 204, 132, 204), (182, 204, 188, 156)]:
        bw.write_u(m[OP_Q], w); bw.write_c(cx, 2); bw.write_c(cy, 2); bw.write_c(x, 2); bw.write_c(y, 2)
    for x, y in [(132, 156), (132, 120), (232, 120), (232, 142)]:
        bw.write_u(m[OP_L], w); bw.write_c(x, 2); bw.write_c(y, 2)
    for cx, cy, x, y in [(232, 242, 132, 242), (22, 242, 22, 128), (22, 14, 130, 14), (196, 14, 222, 74)]:
        bw.write_u(m[OP_Q], w); bw.write_c(cx, 2); bw.write_c(cy, 2); bw.write_c(x, 2); bw.write_c(y, 2)
    bw.write_u(m[OP_Z], w)
    fgf = build_fgf_file("FGF B3 QUAD", 2, True, ops, 0x0000, 256, 242, 160, 256, [(0x0047, 1, 0, 0, 0, 0, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.3", "fgf_b03_quad_G", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.4: A + SYM_VERT ('Ω')
    ops = [OP_M, OP_HV, OP_A]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(256, 9)
    bw.write_u(m[OP_M], w); bw.write_c(128, 2); bw.write_c(16, 2)
    bw.write_u(m[OP_A], w); bw.write_c(64, 2); bw.write_c(196, 2); bw.write_i(-49, 8)
    for is_v, val in [(0, 20), (1, 236), (0, 102), (1, 192)]:
        bw.write_u(m[OP_HV], w); bw.write_u(is_v, 1); bw.write_c(val, 2)
    bw.write_u(m[OP_A], w); bw.write_c(128, 2); bw.write_c(52, 2); bw.write_i(51, 8)
    fgf = build_fgf_file("FGF B4 OMEGA", 2, True, ops, 0x0001, 256, 236, 160, 256, [(0x03A9, 1, 1, 1, 0, 1, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.4", "fgf_b04_arc_vert_omega", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.5: CIRC + SYM_DIAG_ANTI ('%')
    ops = [OP_M, OP_L, OP_Z, OP_CIRC]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(256, 9); bw.write_u(256, 9)
    slash_rect = [(206, 22), (234, 50), (50, 234), (22, 206)]
    bw.write_u(m[OP_M], w); bw.write_c(slash_rect[0][0], 2); bw.write_c(slash_rect[0][1], 2)
    for px, py in slash_rect[1:]:
        bw.write_u(m[OP_L], w); bw.write_c(px, 2); bw.write_c(py, 2)
    bw.write_u(m[OP_Z], w)
    bw.write_u(m[OP_CIRC], w); bw.write_c(68, 2); bw.write_c(68, 2); bw.write_c(48, 2); bw.write_u(1, 1)
    bw.write_u(m[OP_CIRC], w); bw.write_c(68, 2); bw.write_c(68, 2); bw.write_c(23, 2); bw.write_u(0, 1)
    fgf = build_fgf_file("FGF B5 CIRC", 2, True, ops, 0x0001, 256, 240, 160, 256, [(0x0025, 1, 4, 0, 0, 1, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.5", "fgf_b05_circ_diag_percent", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # C.1: SYM_OCTAGONAL_D4 ('⚙')
    ops = [OP_M, OP_L, OP_A, OP_CIRC]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(256, 9); bw.write_u(256, 9)
    bw.write_u(m[OP_M], w); bw.write_c(242, 2); bw.write_c(128, 2)
    bw.write_u(m[OP_L], w); bw.write_c(241, 2); bw.write_c(146, 2)
    bw.write_u(m[OP_L], w); bw.write_c(211, 2); bw.write_c(149, 2)
    bw.write_u(m[OP_A], w); bw.write_c(202, 2); bw.write_c(172, 2); bw.write_i(6, 8)
    bw.write_u(m[OP_L], w); bw.write_c(220, 2); bw.write_c(195, 2)
    bw.write_u(m[OP_L], w); bw.write_c(209, 2); bw.write_c(209, 2)
    bw.write_u(m[OP_CIRC], w); bw.write_c(128, 2); bw.write_c(128, 2); bw.write_c(44, 2); bw.write_u(0, 1)
    fgf = build_fgf_file("FGF B6 D4 GEAR", 2, True, ops, 0x0001, 256, 240, 160, 256, [(0x2699, 1, 7, 1, 0, 1, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("C.1", "fgf_b06_sym_d4_gear", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # C.2: KIND_DERIVED ('2²')
    ops = [OP_M, OP_L, OP_HV, OP_Z, OP_A]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_c(196, 2)
    bw.write_u(m[OP_M], w); bw.write_c(24, 2); bw.write_c(84, 2)
    bw.write_u(m[OP_A], w); bw.write_c(176, 2); bw.write_c(86, 2); bw.write_i(62, 8)
    bw.write_u(m[OP_A], w); bw.write_c(142, 2); bw.write_c(146, 2); bw.write_i(22, 8)
    bw.write_u(m[OP_L], w); bw.write_c(76, 2); bw.write_c(198, 2)
    for is_v, val in [(0, 180), (1, 234), (0, 20), (1, 200)]:
        bw.write_u(m[OP_HV], w); bw.write_u(is_v, 1); bw.write_c(val, 2)
    bw.write_u(m[OP_L], w); bw.write_c(114, 2); bw.write_c(124, 2)
    bw.write_u(m[OP_A], w); bw.write_c(136, 2); bw.write_c(86, 2); bw.write_i(-18, 8)
    bw.write_u(m[OP_A], w); bw.write_c(62, 2); bw.write_c(86, 2); bw.write_i(-60, 8)
    bw.write_u(m[OP_Z], w)
    fgf = build_fgf_file(
        "FGF B7 DERIVE", 2, True, ops, 0x0002, 256, 234, 156, 196,
        [(0x0032, 1, 0, 0, 1, 1, bw.to_bytes(), bw.bit_len()), (0x00B2, 2, 0, 0, 0, 1, bytes([0x02, 0x00]), 2)],
    )
    dec = FgfFontDecoder(fgf)
    eg2, egs2 = dec.eval_glyph(0), dec.eval_glyph(1)
    vecs.append(ShowcaseVector("C.2", "fgf_b07_derived_2_sq", fgf, [(eg2, 0.0, 0.0), (egs2, eg2.advance + 6.0, 0.0)], True))

    # B.6: EA ('θ')
    ops = [OP_M, OP_L, OP_Z, OP_EA]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_M], w); bw.write_c(184, 2); bw.write_c(24, 2)
    bw.write_u(m[OP_EA], w); bw.write_c(82, 2); bw.write_c(118, 2); bw.write_u(10, 6); bw.write_u(0, 1); bw.write_u(1, 1); bw.write_c(72, 2); bw.write_c(232, 2)
    bw.write_u(m[OP_EA], w); bw.write_c(82, 2); bw.write_c(118, 2); bw.write_u(10, 6); bw.write_u(0, 1); bw.write_u(1, 1); bw.write_c(184, 2); bw.write_c(24, 2)
    bw.write_u(m[OP_Z], w)
    bw.write_u(m[OP_M], w); bw.write_c(88, 2); bw.write_c(98, 2)
    bw.write_u(m[OP_L], w); bw.write_c(182, 2); bw.write_c(148, 2)
    bw.write_u(m[OP_EA], w); bw.write_c(52, 2); bw.write_c(88, 2); bw.write_u(10, 6); bw.write_u(0, 1); bw.write_u(0, 1); bw.write_c(88, 2); bw.write_c(98, 2)
    bw.write_u(m[OP_Z], w)
    bw.write_u(m[OP_M], w); bw.write_c(168, 2); bw.write_c(158, 2)
    bw.write_u(m[OP_L], w); bw.write_c(74, 2); bw.write_c(108, 2)
    bw.write_u(m[OP_EA], w); bw.write_c(52, 2); bw.write_c(88, 2); bw.write_u(10, 6); bw.write_u(0, 1); bw.write_u(0, 1); bw.write_c(168, 2); bw.write_c(158, 2)
    bw.write_u(m[OP_Z], w)
    fgf = build_fgf_file("FGF B8 EA", 2, True, ops, 0x0000, 256, 240, 160, 256, [(0x03B8, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.6", "fgf_b08_ea_theta", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.7: LP ('0')
    ops = [OP_CIRC, OP_LP]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_LP], w); bw.write_u(0, 2); bw.write_u(32, 6); bw.write_c(92, 2); bw.write_c(118, 2); bw.write_c(128, 2); bw.write_c(128, 2)
    bw.write_u(m[OP_LP], w); bw.write_u(1, 2); bw.write_u(28, 6); bw.write_c(56, 2); bw.write_c(84, 2); bw.write_c(128, 2); bw.write_c(128, 2)
    bw.write_u(m[OP_CIRC], w); bw.write_c(128, 2); bw.write_c(128, 2); bw.write_c(20, 2); bw.write_u(1, 1)
    fgf = build_fgf_file("FGF B9 LP", 2, True, ops, 0x0000, 256, 244, 160, 256, [(0x0030, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.7", "fgf_b09_lp_zero", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.8: CR ('&')
    ops = [OP_M, OP_CR, OP_STROKE]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_STROKE], w); bw.write_u(0, 2); bw.write_u(0, 2); bw.write_u(232, 8)
    bw.write_u(m[OP_M], w); bw.write_c(222, 2); bw.write_c(224, 2)
    knots_amp = [(118, 128), (74, 72), (104, 26), (156, 36), (150, 84), (72, 148), (62, 206), (126, 232), (218, 152)]
    bw.write_u(m[OP_CR], w); bw.write_u(1, 2); bw.write_u(0, 1); bw.write_u(len(knots_amp) - 2, 5)
    for kx, ky in knots_amp:
        bw.write_c(kx, 2); bw.write_c(ky, 2)
    fgf = build_fgf_file("FGF B10 CR", 2, True, ops, 0x0000, 256, 240, 160, 256, [(0x0026, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.8", "fgf_b10_cr_ampersand", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.9: SYM ('Q')
    ops = [OP_M, OP_L, OP_Z, OP_A, OP_SYM]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_SYM], w); bw.write_u(1, 1); bw.write_u(6, 3); bw.write_u(1, 1); bw.write_u(240, 9); bw.write_u(236, 9)
    bw.write_u(m[OP_M], w); bw.write_c(120, 2); bw.write_c(14, 2)
    bw.write_u(m[OP_A], w); bw.write_c(210, 2); bw.write_c(118, 2); bw.write_i(32, 8)
    bw.write_u(m[OP_M], w); bw.write_c(174, 2); bw.write_c(118, 2)
    bw.write_u(m[OP_A], w); bw.write_c(120, 2); bw.write_c(50, 2); bw.write_i(-32, 8)
    bw.write_u(m[OP_SYM], w); bw.write_u(0, 1)
    bw.write_u(m[OP_M], w); bw.write_c(144, 2); bw.write_c(172, 2)
    bw.write_u(m[OP_A], w); bw.write_c(238, 2); bw.write_c(230, 2); bw.write_i(-18, 8)
    bw.write_u(m[OP_L], w); bw.write_c(222, 2); bw.write_c(250, 2)
    bw.write_u(m[OP_A], w); bw.write_c(118, 2); bw.write_c(196, 2); bw.write_i(18, 8)
    bw.write_u(m[OP_Z], w)
    fgf = build_fgf_file("FGF B11 SYM", 2, True, ops, 0x0001, 256, 230, 156, 256, [(0x0051, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.9", "fgf_b11_sym_scope_Q", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.10: CALL ('bd')
    ops = [OP_M, OP_HV, OP_Z, OP_A, OP_CIRC, OP_CALL]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bws = BitWriter()
    bws.write_u(m[OP_M], w); bws.write_c(16, 2); bws.write_c(12, 2)
    bws.write_u(m[OP_HV], w); bws.write_u(0, 1); bws.write_c(50, 2)
    bws.write_u(m[OP_HV], w); bws.write_u(1, 1); bws.write_c(98, 2)
    bws.write_u(m[OP_A], w); bws.write_c(50, 2); bws.write_c(216, 2); bws.write_i(82, 8)
    bws.write_u(m[OP_HV], w); bws.write_u(1, 1); bws.write_c(232, 2)
    bws.write_u(m[OP_HV], w); bws.write_u(0, 1); bws.write_c(16, 2)
    bws.write_u(m[OP_Z], w)
    bws.write_u(m[OP_CIRC], w); bws.write_c(96, 2); bws.write_c(157, 2); bws.write_c(43, 2); bws.write_u(0, 1)
    bwb = BitWriter(); bwb.write_c(192, 2); bwb.write_u(m[OP_CALL], w); bwb.write_u(0, 1); bwb.write_u(0, 7); bwb.write_u(0, 3); bwb.write_u(0, 2)
    bwd = BitWriter(); bwd.write_c(192, 2); bwd.write_u(m[OP_CALL], w); bwd.write_u(0, 1); bwd.write_u(0, 7); bwd.write_u(1, 3); bwd.write_u(2, 2); bwd.write_c(190, 2); bwd.write_c(0, 2)
    fgf = build_fgf_file(
        "FGF B12 CALL", 2, True, ops, 0x0004, 256, 232, 156, 192,
        [(0x0062, 1, 0, 0, 1, 2, bwb.to_bytes(), bwb.bit_len()), (0x0064, 1, 0, 0, 1, 2, bwd.to_bytes(), bwd.bit_len())],
        subrs=[(bws.to_bytes(), bws.bit_len())],
    )
    dec = FgfFontDecoder(fgf)
    eg_b, eg_d = dec.eval_glyph(0), dec.eval_glyph(1)
    vecs.append(ShowcaseVector("B.10", "fgf_b12_call_subr_bd", fgf, [(eg_b, 0.0, 0.0), (eg_d, eg_b.advance + 8.0, 0.0)], True))

    # B.11: STROKE ('Φ')
    ops = [OP_M, OP_HV, OP_CIRC, OP_STROKE]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_STROKE], w); bw.write_u(1, 2); bw.write_u(0, 2); bw.write_u(248, 8)
    bw.write_u(m[OP_M], w); bw.write_c(128, 2); bw.write_c(24, 2)
    bw.write_u(m[OP_HV], w); bw.write_u(1, 1); bw.write_c(232, 2)
    bw.write_u(m[OP_STROKE], w); bw.write_u(2, 2); bw.write_u(0, 2); bw.write_u(128, 8)
    bw.write_u(m[OP_M], w); bw.write_c(84, 2); bw.write_c(24, 2)
    bw.write_u(m[OP_HV], w); bw.write_u(0, 1); bw.write_c(172, 2)
    bw.write_u(m[OP_M], w); bw.write_c(84, 2); bw.write_c(232, 2)
    bw.write_u(m[OP_HV], w); bw.write_u(0, 1); bw.write_c(172, 2)
    bw.write_u(m[OP_STROKE], w); bw.write_u(0, 2); bw.write_u(0, 2); bw.write_u(200, 8)
    bw.write_u(m[OP_CIRC], w); bw.write_c(128, 2); bw.write_c(128, 2); bw.write_c(82, 2); bw.write_u(1, 1)
    fgf = build_fgf_file("FGF B13 STROKE", 2, True, ops, 0x0000, 256, 232, 160, 256, [(0x03A6, 1, 0, 0, 0, 2, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.11", "fgf_b13_stroke_phi", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.12: RQ ('☾')
    ops = [OP_M, OP_Z, OP_RQ]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_M], w); bw.write_c(196, 2); bw.write_c(24, 2)
    bw.write_u(m[OP_RQ], w); bw.write_c(24, 2); bw.write_c(24, 2); bw.write_c(24, 2); bw.write_c(128, 2); bw.write_u(45, 8)
    bw.write_u(m[OP_RQ], w); bw.write_c(24, 2); bw.write_c(232, 2); bw.write_c(196, 2); bw.write_c(232, 2); bw.write_u(45, 8)
    bw.write_u(m[OP_RQ], w); bw.write_c(68, 2); bw.write_c(128, 2); bw.write_c(196, 2); bw.write_c(24, 2); bw.write_u(112, 8)
    bw.write_u(m[OP_Z], w)
    fgf = build_fgf_file("FGF B14 RQ", 2, True, ops, 0x0000, 256, 232, 160, 256, [(0x263E, 1, 0, 0, 0, 3, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.12", "fgf_b14_rq_crescent", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.13: CLOTHOID ('∂')
    ops = [OP_M, OP_CLOTHOID, OP_STROKE]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_STROKE], w); bw.write_u(0, 2); bw.write_u(0, 2); bw.write_u(15 * 16, 8)
    bw.write_u(m[OP_M], w); bw.write_c(74, 2); bw.write_c(54, 2)
    bw.write_u(m[OP_CLOTHOID], w); bw.write_c(186, 2); bw.write_c(176, 2); bw.write_i(-62, 8); bw.write_i(46, 8)
    bw.write_u(m[OP_CLOTHOID], w); bw.write_c(64, 2); bw.write_c(162, 2); bw.write_i(56, 8); bw.write_i(58, 8)
    bw.write_u(m[OP_CLOTHOID], w); bw.write_c(194, 2); bw.write_c(146, 2); bw.write_i(-52, 8); bw.write_i(48, 8)
    fgf = build_fgf_file("FGF B15 EULER", 2, True, ops, 0x0000, 256, 240, 160, 256, [(0x2202, 1, 0, 0, 0, 3, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.13", "fgf_b15_clothoid_partial", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # B.14: WAVE ('≈')
    ops = [OP_M, OP_WAVE, OP_STROKE]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_u(m[OP_STROKE], w); bw.write_u(0, 2); bw.write_u(0, 2); bw.write_u(15 * 16, 8)
    bw.write_u(m[OP_M], w); bw.write_c(26, 2); bw.write_c(92, 2)
    bw.write_u(m[OP_WAVE], w); bw.write_c(230, 2); bw.write_c(92, 2); bw.write_i(-26, 8); bw.write_u(2, 6); bw.write_u(0, 2)
    bw.write_u(m[OP_M], w); bw.write_c(26, 2); bw.write_c(168, 2)
    bw.write_u(m[OP_WAVE], w); bw.write_c(230, 2); bw.write_c(168, 2); bw.write_i(-26, 8); bw.write_u(2, 6); bw.write_u(0, 2)
    fgf = build_fgf_file("FGF B16 WAVE", 2, True, ops, 0x0000, 256, 240, 160, 256, [(0x2248, 1, 0, 0, 0, 3, bw.to_bytes(), bw.bit_len())], monospace=True)
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("B.14", "fgf_b16_wave_approx", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # C.3: SYNTH_STYLES ('R' Light vs. Bold Italic)
    ops = [OP_M, OP_L, OP_HV, OP_A, OP_STROKE]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw = BitWriter()
    bw.write_c(196, 2)
    bw.write_u(m[OP_STROKE], w); bw.write_u(0, 2); bw.write_u(0, 2); bw.write_u(13 * 16, 8)
    bw.write_u(m[OP_M], w); bw.write_c(38, 2); bw.write_c(228, 2)
    bw.write_u(m[OP_HV], w); bw.write_u(1, 1); bw.write_c(26, 2)
    bw.write_u(m[OP_HV], w); bw.write_u(0, 1); bw.write_c(112, 2)
    bw.write_u(m[OP_A], w); bw.write_c(112, 2); bw.write_c(126, 2); bw.write_i(64, 8)
    bw.write_u(m[OP_HV], w); bw.write_u(0, 1); bw.write_c(38, 2)
    bw.write_u(m[OP_M], w); bw.write_c(108, 2); bw.write_c(126, 2)
    bw.write_u(m[OP_L], w); bw.write_c(166, 2); bw.write_c(228, 2)
    fgf = build_fgf_file("FGF B17 SYNTH", 2, True, ops, 0x0000, 256, 228, 152, 196, [(0x0052, 1, 0, 0, 1, 2, bw.to_bytes(), bw.bit_len())], weight_gain=0xFB, italic_slope=24)
    dec = FgfFontDecoder(fgf)
    eg_l = dec.eval_glyph(0, weight=220, italic=False)
    eg_bi = dec.eval_glyph(0, weight=780, italic=True)
    vecs.append(ShowcaseVector("C.3", "fgf_b17_synth_weight_italic_R", fgf, [(eg_l, 0.0, 0.0), (eg_bi, eg_l.advance + 14.0, 0.0)], True))

    # C.4: EXT_COLR (Multi-Color Forge Emblem)
    ops = [OP_M, OP_L, OP_Z, OP_LP]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    bw1 = BitWriter(); bw1.write_u(m[OP_LP], w); bw1.write_u(0, 2); bw1.write_u(32, 6); bw1.write_c(116, 2); bw1.write_c(116, 2); bw1.write_c(128, 2); bw1.write_c(128, 2)
    bw2 = BitWriter()
    bw2.write_u(m[OP_LP], w); bw2.write_u(0, 2); bw2.write_u(32, 6); bw2.write_c(86, 2); bw2.write_c(86, 2); bw2.write_c(128, 2); bw2.write_c(128, 2)
    bw2.write_u(m[OP_LP], w); bw2.write_u(1, 2); bw2.write_u(32, 6); bw2.write_c(54, 2); bw2.write_c(54, 2); bw2.write_c(128, 2); bw2.write_c(128, 2)
    bw3 = BitWriter()
    star = [(128, 84), (144, 112), (172, 128), (144, 144), (128, 172), (112, 144), (84, 128), (112, 112)]
    bw3.write_u(m[OP_M], w); bw3.write_c(star[0][0], 2); bw3.write_c(star[0][1], 2)
    for px, py in star[1:]:
        bw3.write_u(m[OP_L], w); bw3.write_c(px, 2); bw3.write_c(py, 2)
    bw3.write_u(m[OP_Z], w)
    pal_rgba = bytes([0x22, 0x2A, 0x3A, 0xFF, 0xF4, 0x60, 0x24, 0xFF, 0xFF, 0xC8, 0x45, 0xFF, 0xFF, 0xF3, 0xD6, 0xFF])
    colr_body = struct.pack("<BBH", 1, 4, 1) + pal_rgba + struct.pack("<HBB", 0, 3, 0) + struct.pack("<HBB", 1, 0, 0) + struct.pack("<HBBBBBB", 2, 1, 2, 1, 0, 0, 0) + struct.pack("<HBB", 3, 0, 3)
    pad_colr = colr_body + b"\x00" * ((-len(colr_body)) & 3)
    ext_colr = struct.pack("<BBH", 0x06, 3, len(pad_colr) // 4) + pad_colr
    fgf = build_fgf_file(
        "FGF B18 COLR", 2, True, ops, 0x0100, 256, 244, 160, 256,
        [(0x00E000, 0, 0, 0, 0, 3, b"", 0), (0x110001, 1, 0, 0, 0, 2, bw1.to_bytes(), bw1.bit_len()), (0x110002, 1, 0, 0, 0, 2, bw2.to_bytes(), bw2.bit_len()), (0x110003, 1, 0, 0, 0, 0, bw3.to_bytes(), bw3.bit_len())],
        ext_chunks=ext_colr, monospace=True,
    )
    dec = FgfFontDecoder(fgf)
    vecs.append(ShowcaseVector("C.4", "fgf_b18_ext_colr_emblem", fgf, [(dec.eval_glyph(0), 0.0, 0.0)], True))

    # C.5: EXT_ANCHOR + EXT_MATH ('{x̂')
    ops = [OP_M, OP_L, OP_HV, OP_A, OP_STROKE]
    w, _, m = opcode_mapping(sum(1 << o for o in ops))
    p_top = BitWriter(); p_top.write_u(m[OP_STROKE], w); p_top.write_u(0, 2); p_top.write_u(0, 2); p_top.write_u(9 * 16, 8); p_top.write_u(m[OP_M], w); p_top.write_c(92, 2); p_top.write_c(12, 2); p_top.write_u(m[OP_A], w); p_top.write_c(56, 2); p_top.write_c(48, 2); p_top.write_i(-32, 8)
    p_ext = BitWriter(); p_ext.write_u(m[OP_STROKE], w); p_ext.write_u(0, 2); p_ext.write_u(0, 2); p_top_r = 9 * 16; p_ext.write_u(p_top_r, 8); p_ext.write_u(m[OP_M], w); p_ext.write_c(56, 2); p_ext.write_c(48, 2); p_ext.write_u(m[OP_HV], w); p_ext.write_u(1, 1); p_ext.write_c(84, 2)
    p_mid = BitWriter(); p_mid.write_u(m[OP_STROKE], w); p_mid.write_u(0, 2); p_mid.write_u(0, 2); p_mid.write_u(9 * 16, 8); p_mid.write_u(m[OP_M], w); p_mid.write_c(56, 2); p_mid.write_c(84, 2); p_mid.write_u(m[OP_A], w); p_mid.write_c(24, 2); p_mid.write_c(120, 2); p_mid.write_i(32, 8); p_mid.write_u(m[OP_A], w); p_mid.write_c(56, 2); p_mid.write_c(156, 2); p_mid.write_i(-32, 8)
    p_bot = BitWriter(); p_bot.write_u(m[OP_STROKE], w); p_bot.write_u(0, 2); p_bot.write_u(0, 2); p_bot.write_u(9 * 16, 8); p_bot.write_u(m[OP_M], w); p_bot.write_c(56, 2); p_bot.write_c(192, 2); p_bot.write_u(m[OP_A], w); p_bot.write_c(92, 2); p_bot.write_c(228, 2); p_bot.write_i(-32, 8)
    p_x = BitWriter(); p_x.write_c(140, 2); p_x.write_u(m[OP_STROKE], w); p_x.write_u(0, 2); p_x.write_u(0, 2); p_x.write_u(11 * 16, 8); p_x.write_u(m[OP_M], w); p_x.write_c(24, 2); p_x.write_c(96, 2); p_x.write_u(m[OP_L], w); p_x.write_c(116, 2); p_x.write_c(204, 2); p_x.write_u(m[OP_M], w); p_x.write_c(116, 2); p_x.write_c(96, 2); p_x.write_u(m[OP_L], w); p_x.write_c(24, 2); p_x.write_c(204, 2)
    p_hat = BitWriter(); p_hat.write_u(m[OP_STROKE], w); p_hat.write_u(0, 2); p_hat.write_u(0, 2); p_hat.write_u(9 * 16, 8); p_hat.write_u(m[OP_M], w); p_hat.write_c(32, 2); p_hat.write_c(68, 2); p_hat.write_u(m[OP_L], w); p_hat.write_c(70, 2); p_hat.write_c(34, 2); p_hat.write_u(m[OP_L], w); p_hat.write_c(108, 2); p_hat.write_c(68, 2)
    anc_pay = struct.pack("<HH", 2, 0) + struct.pack("<HBBhh", 0, 0, 0, 70, 74) + struct.pack("<HBBhh", 2, 0, 1, 70, 76)
    ext_anc = struct.pack("<BBH", 0x04, 3, len(anc_pay) // 4) + anc_pay
    math_pay = struct.pack("<hhHH", 120, 8, 1, 0) + struct.pack("<HBB", 1, 1, 5) + struct.pack("<HBB", 3, 0, 0) + struct.pack("<HBB", 4, 1, 2) + struct.pack("<HBB", 5, 0, 0) + struct.pack("<HBB", 4, 1, 2) + struct.pack("<HBB", 6, 0, 0)
    ext_math = struct.pack("<BBH", 0x09, 4, len(math_pay) // 4) + math_pay
    fgf = build_fgf_file(
        "FGF B19 MATH", 2, True, ops, 0x0840, 256, 232, 148, 120,
        [(0x000078, 1, 0, 0, 1, 2, p_x.to_bytes(), p_x.bit_len()), (0x00007B, 0, 0, 0, 0, 4, b"", 0), (0x000302, 1, 0, 0, 0, 2, p_hat.to_bytes(), p_hat.bit_len()), (0x110001, 1, 0, 0, 0, 2, p_top.to_bytes(), p_top.bit_len()), (0x110002, 1, 0, 0, 0, 2, p_ext.to_bytes(), p_ext.bit_len()), (0x110003, 1, 0, 0, 0, 2, p_mid.to_bytes(), p_mid.bit_len()), (0x110004, 1, 0, 0, 0, 2, p_bot.to_bytes(), p_bot.bit_len())],
        ext_chunks=ext_anc + ext_math,
    )
    dec = FgfFontDecoder(fgf)
    _, parts = dec.math_assemblies[1]
    brace_items: list[tuple[EvaluatedGlyph, float, float]] = []
    cur_y = 0.0
    for pgid, is_ext, _ in parts:
        reps = 2 if is_ext else 1
        eg_p = dec.eval_glyph(pgid)
        core_h = 36.0 if pgid in (3, 4, 6) else 72.0
        base_y0 = 12.0 if pgid == 3 else (48.0 if pgid == 4 else (84.0 if pgid == 5 else 192.0))
        for _ in range(reps):
            brace_items.append((eg_p, 0.0, cur_y - base_y0))
            cur_y += core_h
    eg_x, eg_hat = dec.eval_glyph(0), dec.eval_glyph(2)
    bx, by = dec.anchors[(0, 0, 0)]
    mx, my = dec.anchors[(2, 0, 1)]
    brace_items.append((eg_x, 108.0, 32.0))
    brace_items.append((eg_hat, 108.0 + (bx - mx), 32.0 + (by - my)))
    vecs.append(ShowcaseVector("C.5", "fgf_b19_anchor_math_brace", fgf, brace_items, True))

    return vecs


def verify_markdown_hex_dumps(md_path: str) -> int:
    """Extrahiert alle `0x0000: 89 46 47 46 ...`-Hex-Blöcke einer Spec und validiert sie über `FgfFontDecoder`."""
    with open(md_path, "r", encoding="utf-8") as f:
        txt = f.read()
    blocks = re.findall(r"```text\n(0x0000:\s+89 46 47 46.*?)```", txt, re.DOTALL)
    if not blocks:
        print(f"Keine FGF-Hex-Dumps in {md_path} gefunden.", file=sys.stderr)
        return 1
    for idx, blk in enumerate(blocks, 1):
        raw = bytearray()
        for line in blk.strip().splitlines():
            hex_col = line.split(":", 1)[1].split("|", 1)[0]
            for tok in hex_col.strip().split():
                if re.fullmatch(r"[0-9A-Fa-f]{2}", tok):
                    raw.append(int(tok, 16))
        dec = FgfFontDecoder(bytes(raw))
        for gid in range(dec.glyph_count):
            dec.eval_glyph(gid)
        print(f"  [OK] Spec-Hex-Dump #{idx:02d}: '{dec.name}' ({len(raw)} B, {dec.glyph_count} Glyphe(n), CRC-32 gültig)")
    print(f"OK: Alle {len(blocks)} FGF-v1.0-Hex-Dumps in {os.path.basename(md_path)} erfolgreich dekodiert und verifiziert.")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="FGF v1.0 Referenz-Encoder, VM-Decoder und RGBA-PNG-Generator")
    ap.add_argument("--check", action="store_true", help="Führt den In-Memory-Roundtrip-Self-Check aller 19 Referenz-Fonts aus")
    ap.add_argument("--out-dir", help="Schreibt alle .fgf-Dateien und 512x512-RGBA-PNGs in das angegebene Zielverzeichnis")
    ap.add_argument("--verify-spec", help="Validiert alle FGF-Hex-Dumps innerhalb einer Markdown-Spezifikation")
    args = ap.parse_args()

    if not (args.check or args.out_dir or args.verify_spec):
        args.check = True

    if args.check or args.out_dir:
        vecs = build_reference_vectors()
        if args.out_dir:
            os.makedirs(args.out_dir, exist_ok=True)
            for v in vecs:
                fgf_p = os.path.join(args.out_dir, f"{v.slug}.fgf")
                png_p = os.path.join(args.out_dir, f"{v.slug}.png")
                with open(fgf_p, "wb") as f:
                    f.write(v.fgf_bytes)
                render_scene_to_png(png_p, v.scene, v.y_down)
            print(f"OK: {len(vecs)} .fgf-Dateien und 512x512-RGBA-PNGs nach {args.out_dir} geschrieben.")
        if args.check:
            total_b = sum(len(v.fgf_bytes) for v in vecs)
            print(f"OK: {len(vecs)} normative FGF-v1.0-Referenz-Testvektoren ({total_b} Bytes gesamt) fehlerfrei encodiert & VM-verifiziert.")

    if args.verify_spec:
        rc = verify_markdown_hex_dumps(args.verify_spec)
        if rc != 0:
            return rc

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
