#!/usr/bin/env python3
"""Packt ein ELF64-Kernel-Image in einen FerrumOS-LZ4-Container (`kernel.<modell>`).

Format (24-Byte-Header, Little-Endian + Raw-LZ4-Block):
  0x00 (8 B): magic = b"FRLZ4K\\x00\\x01"
  0x08 (4 B): uncompressed_size (u32 LE)
  0x0C (4 B): compressed_size (u32 LE)
  0x10 (4 B): uncompressed_crc32 (IEEE 802.3, u32 LE)
  0x14 (4 B): flags (u32 LE, 0)
  0x18 (...): Raw-LZ4-Block

Verwendet ausschliesslich die Python-3-Standardbibliothek und fuehrt nach dem
Packen sofort einen vollstaendigen Self-Verify-Decompress inklusive CRC-32-Check
durch.
"""

from __future__ import annotations

import os
import struct
import sys
import zlib

MAGIC = b"FRLZ4K\x00\x01"
HEADER_FMT = "<8sIIII"
HEADER_SIZE = struct.calcsize(HEADER_FMT)
MAX_KERNEL_RAW_BYTES = 32 * 1024 * 1024


def validate_elf64_x86_64(data: bytes) -> None:
    if len(data) < 64 or data[:4] != b"\x7fELF":
        raise ValueError("Eingabedatei ist kein gueltiges ELF-Image.")
    if data[4] != 2 or data[5] != 1:
        raise ValueError("Nur ELF64 Little-Endian wird unterstuetzt.")
    e_machine = struct.unpack_from("<H", data, 18)[0]
    if e_machine != 62:  # EM_X86_64
        raise ValueError(f"Nur EM_X86_64 (62) wird unterstuetzt (gefunden: {e_machine}).")
    if len(data) > MAX_KERNEL_RAW_BYTES:
        raise ValueError(f"Kernel groesser als {MAX_KERNEL_RAW_BYTES} Bytes.")


def _write_extra_len(out: bytearray, extra: int) -> None:
    while extra >= 255:
        out.append(255)
        extra -= 255
    out.append(extra)


def lz4_compress_block(src: bytes) -> bytes:
    """Deterministischer Raw-LZ4-Block-Kompressor (Hash-Table, 64-KiB-Fenster)."""
    n = len(src)
    out = bytearray()
    htab = [-1] * 65536
    anchor = 0
    i = 0
    limit = n - 12  # Sicherheitsrand; letzte >= 5 Bytes bleiben Literals
    mf_limit = n - 5
    mv = memoryview(src)

    while i < limit:
        word = src[i] | (src[i + 1] << 8) | (src[i + 2] << 16) | (src[i + 3] << 24)
        h = ((word * 2654435761) >> 16) & 0xFFFF
        ref = htab[h]
        htab[h] = i
        if ref < 0 or (i - ref) > 65535 or mv[ref : ref + 4] != mv[i : i + 4]:
            i += 1
            continue

        lit_len = i - anchor
        m_len = 4
        max_m = mf_limit - i
        while m_len < max_m and src[ref + m_len] == src[i + m_len]:
            m_len += 1

        token_lit = lit_len if lit_len < 15 else 15
        token_mat = (m_len - 4) if (m_len - 4) < 15 else 15
        out.append((token_lit << 4) | token_mat)
        if lit_len >= 15:
            _write_extra_len(out, lit_len - 15)
        out.extend(mv[anchor:i])

        dist = i - ref
        out.append(dist & 0xFF)
        out.append((dist >> 8) & 0xFF)
        if m_len - 4 >= 15:
            _write_extra_len(out, m_len - 4 - 15)

        i += m_len
        anchor = i

    lit_len = n - anchor
    token_lit = lit_len if lit_len < 15 else 15
    out.append(token_lit << 4)
    if lit_len >= 15:
        _write_extra_len(out, lit_len - 15)
    out.extend(mv[anchor:n])
    return bytes(out)


def lz4_decompress_block(src: bytes, expected_len: int) -> bytes:
    """Referenz-Decoder fuer den Build-Time-Self-Check."""
    out = bytearray()
    s = 0
    src_len = len(src)
    while s < src_len:
        token = src[s]
        s += 1

        lit_len = token >> 4
        if lit_len == 15:
            while True:
                extra = src[s]
                s += 1
                lit_len += extra
                if extra != 255:
                    break
        out.extend(src[s : s + lit_len])
        s += lit_len

        if s == src_len:
            break

        offset = src[s] | (src[s + 1] << 8)
        s += 2
        if offset == 0 or offset > len(out):
            raise ValueError(f"Ungueltiger LZ4-Offset: {offset}")

        match_len = (token & 0x0F) + 4
        if (token & 0x0F) == 15:
            while True:
                extra = src[s]
                s += 1
                match_len += extra
                if extra != 255:
                    break

        src_start = len(out) - offset
        if offset >= match_len:
            out.extend(out[src_start : src_start + match_len])
        else:
            for k in range(match_len):
                out.append(out[src_start + k])

    if len(out) != expected_len:
        raise ValueError(f"Groessenabweichung beim Self-Check: {len(out)} != {expected_len}")
    return bytes(out)


def pack_kernel(in_path: str, out_path: str) -> None:
    with open(in_path, "rb") as fh:
        raw = fh.read()
    validate_elf64_x86_64(raw)

    crc = zlib.crc32(raw) & 0xFFFF_FFFF
    payload = lz4_compress_block(raw)

    # Sofortiger Roundtrip-Self-Check
    unpacked = lz4_decompress_block(payload, len(raw))
    if unpacked != raw or (zlib.crc32(unpacked) & 0xFFFF_FFFF) != crc:
        raise RuntimeError("LZ4-Self-Check fehlgeschlagen!")

    header = struct.pack(HEADER_FMT, MAGIC, len(raw), len(payload), crc, 0)
    container = header + payload

    out_dir = os.path.dirname(os.path.abspath(out_path))
    os.makedirs(out_dir, exist_ok=True)
    tmp_path = f"{out_path}.tmp"
    with open(tmp_path, "wb") as fh:
        fh.write(container)
    os.replace(tmp_path, out_path)

    ratio = 100.0 * len(container) / len(raw)
    print(f"{os.path.basename(out_path)}: {len(raw)} -> {len(container)} B ({ratio:.1f}%, crc32=0x{crc:08X})")


def main() -> int:
    if len(sys.argv) != 3:
        print(f"Verwendung: {sys.argv[0]} <input-elf64> <output-kernel.<modell>>", file=sys.stderr)
        return 2
    pack_kernel(sys.argv[1], sys.argv[2])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
