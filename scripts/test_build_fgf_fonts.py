#!/usr/bin/env python3
"""Python-Unit-Tests für `scripts/build-fgf-fonts.py` (`[TD-45]` `#80`).

Prüft ausschließlich mit der Python-3-Standardbibliothek (`unittest`):
  1. Deterministische Bit-Reproduzierbarkeit von `boot.fgf` und `jetbrains-mono.fgf`.
  2. 64-Byte-FGF-v1.0-Header-Inspektion (`\\x89FGF`, Version `1.0`, Tier 0/1 vs. Tier 2/3,
     Glyph-/Subr-/Ext-Counts, eingebetteter Font-Name).
  3. Trailing-4-Byte-IEEE-`CRC-32` über den gesamten Datei-Body (`raw[:-4]`) sowie
     deterministische Erkennung von 1-Bit-Tamper.
"""

from __future__ import annotations

import os
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.normpath(os.path.join(SCRIPT_DIR, ".."))
BUILD_FGF = os.path.join(SCRIPT_DIR, "build-fgf-fonts.py")

# Kanonisches 64-Byte-Header-Layout gemäß `scripts/fgf-encoder.py` und `FGF_SPEC.md`
FGF_HDR_FMT = "<4sBBBBIHHhhHHHBBbBBbBbHIHHB19s"
FGF_HDR_SIZE = struct.calcsize(FGF_HDR_FMT)
assert FGF_HDR_SIZE == 64


def parse_fgf_file(raw: bytes) -> dict[str, int | bytes | str]:
    if len(raw) < FGF_HDR_SIZE + 4:
        raise ValueError(f"FGF too short: {len(raw)} < {FGF_HDR_SIZE + 4}")
    body, crc_bytes = raw[:-4], raw[-4:]
    expected_crc = struct.unpack("<I", crc_bytes)[0]
    actual_crc = zlib.crc32(body) & 0xFFFF_FFFF
    fields = struct.unpack(FGF_HDR_FMT, body[:FGF_HDR_SIZE])
    tier_flags = fields[4]
    name_len = fields[25]
    return {
        "magic": fields[0],
        "ver_major": fields[1],
        "ver_minor": fields[2],
        "min_tier": tier_flags & 7,
        "max_tier": (tier_flags >> 3) & 7,
        "is_mono": bool((tier_flags >> 6) & 1),
        "glyph_count": fields[21],
        "payload_size": fields[22],
        "subr_count": fields[23],
        "ext_words": fields[24],
        "name": fields[26][:name_len].decode("utf-8"),
        "expected_crc": expected_crc,
        "actual_crc": actual_crc,
    }


def _read_bytes(path: str) -> bytes:
    with open(path, "rb") as f:
        return f.read()


class TestBuildFgfFonts(unittest.TestCase):
    def _run_generator(self, out_dir: str) -> None:
        res = subprocess.run(
            [sys.executable, BUILD_FGF, "--out-dir", out_dir],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(
            res.returncode,
            0,
            f"build-fgf-fonts.py failed (rc={res.returncode}):\n{res.stdout}\n{res.stderr}",
        )

    def test_deterministic_bit_reproducibility(self) -> None:
        with tempfile.TemporaryDirectory() as d1, tempfile.TemporaryDirectory() as d2:
            self._run_generator(d1)
            self._run_generator(d2)
            for fname in ("boot.fgf", "jetbrains-mono.fgf"):
                b1 = _read_bytes(os.path.join(d1, fname))
                b2 = _read_bytes(os.path.join(d2, fname))
                self.assertGreater(len(b1), FGF_HDR_SIZE + 4)
                self.assertEqual(b1, b2, f"{fname} must be bit-for-bit deterministic")

    def test_tier_headers_and_crc32_integrity(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            self._run_generator(d)
            boot_bytes = _read_bytes(os.path.join(d, "boot.fgf"))
            jb_bytes = _read_bytes(os.path.join(d, "jetbrains-mono.fgf"))

            # boot.fgf: Tier 1, 101 Glyphen, 0 Subrs, 0 Ext-Words
            bh = parse_fgf_file(boot_bytes)
            self.assertEqual(bh["magic"], b"\x89FGF")
            self.assertEqual(bh["ver_major"], 1)
            self.assertEqual(bh["ver_minor"], 0)
            self.assertEqual(bh["max_tier"], 1)
            self.assertEqual(bh["glyph_count"], 101)
            self.assertEqual(bh["subr_count"], 0)
            self.assertEqual(bh["ext_words"], 0)
            self.assertEqual(bh["actual_crc"], bh["expected_crc"])

            # jetbrains-mono.fgf: Tier 3, 150 Glyphen, >= 2 Subrs, > 0 Ext-Words, Monospace
            jh = parse_fgf_file(jb_bytes)
            self.assertEqual(jh["magic"], b"\x89FGF")
            self.assertEqual(jh["ver_major"], 1)
            self.assertEqual(jh["ver_minor"], 0)
            self.assertEqual(jh["max_tier"], 3)
            self.assertTrue(jh["is_mono"])
            self.assertEqual(jh["glyph_count"], 150)
            self.assertGreaterEqual(jh["subr_count"], 2)
            self.assertGreater(jh["ext_words"], 0)
            self.assertEqual(jh["actual_crc"], jh["expected_crc"])

            # 1-Bit-Tamper im Payload muss die Trailing-CRC-32-Prüfung verletzen
            tampered = bytearray(jb_bytes)
            tampered[FGF_HDR_SIZE + 16] ^= 0x01
            th = parse_fgf_file(bytes(tampered))
            self.assertNotEqual(th["actual_crc"], th["expected_crc"])


if __name__ == "__main__":
    unittest.main()
