#!/usr/bin/env python3
"""Packt ein ELF64-Kernel-Image in einen `FRLZ4K`-Container (`v1` Dev/CI, `v2` Release).

Ohne `FERRUM_SIGNING_KEY` / `--sign` wird deterministisch ein unsignierter
`FRLZ4K v1`-Container (24-Byte-Header + Raw-LZ4-Block) erzeugt:
  0x00 ( 8 B): magic = b"FRLZ4K\\x00\\x01"
  0x08 ( 4 B): uncompressed_size (u32 LE)
  0x0C ( 4 B): compressed_size (u32 LE)
  0x10 ( 4 B): uncompressed_crc32 (IEEE 802.3, u32 LE)
  0x14 ( 4 B): flags = 0 (u32 LE)
  0x18 (...): Raw-LZ4-Block

Mit `FERRUM_SIGNING_KEY` oder `--sign` wird ein Ed25519-signierter
`FRLZ4K v2`-Container (88-Byte-Header + Raw-LZ4-Block) erzeugt:
  0x00 ( 8 B): magic = b"FRLZ4K\\x00\\x02"
  0x08 ( 4 B): uncompressed_size (u32 LE)
  0x0C ( 4 B): compressed_size (u32 LE)
  0x10 ( 4 B): uncompressed_crc32 (IEEE 802.3, u32 LE)
  0x14 ( 4 B): flags (u32 LE; Bits 0..7 = KernelTargetId, Bits 8..31 = 0)
  0x18 (64 B): ed25519_signature (R || S gemäß RFC 8032)
  0x58 (...): Raw-LZ4-Block

Signierte Nachricht (`v2`):
  b"FerrumOS-Kernel-v2\\x00" || header[0x00..0x18] || lz4_payload

Verwendet ausschließlich die Python-3-Standardbibliothek und führt vor dem
atomaren `os.replace` einen LZ4-Decompress-Roundtrip inkl. CRC-32-Check
(sowie bei `v2` einen Ed25519-Self-Verify) durch.
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import struct
import sys
import zlib

MAGIC_V1 = b"FRLZ4K\x00\x01"
MAGIC_V2 = b"FRLZ4K\x00\x02"
SIGN_DOMAIN = b"FerrumOS-Kernel-v2\x00"
HEADER_V1_FMT = "<8sIIII"
HEADER_V1_SIZE = struct.calcsize(HEADER_V1_FMT)
HEADER_PREFIX_FMT = "<8sIIII"
HEADER_V2_FMT = "<8sIIII64s"
HEADER_V2_SIZE = struct.calcsize(HEADER_V2_FMT)
MAX_KERNEL_RAW_BYTES = 32 * 1024 * 1024

TARGET_IDS = {
    "any": 0,
    "a1181": 1,
    "a1278": 2,
    "a1425": 3,
    "a1502": 4,
}
TARGET_NAMES = {v: k for k, v in TARGET_IDS.items()}


def _resolve_pubkey_bytes(ed_mod, pubkey_arg: str | None) -> bytes:
    if pubkey_arg:
        cleaned = pubkey_arg.strip()
        if len(cleaned) == 64 and all(c in "0123456789abcdefABCDEF" for c in cleaned):
            return bytes.fromhex(cleaned)
        return ed_mod.load_key_bytes(cleaned, 32)
    default_pub = os.path.normpath(
        os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "config", "kernel-signing.pub")
    )
    return ed_mod.load_key_bytes(default_pub, 32)


def verify_packed_kernel(
    container_path: str,
    pubkey_arg: str | None = None,
    allow_unsigned_v1: bool = False,
) -> dict:
    """Prüft einen gepackten FRLZ4K-Kernel (Ed25519-Signatur, LZ4, CRC-32 & ELF64-W^X)."""
    with open(container_path, "rb") as fh:
        data = fh.read()
    if len(data) < HEADER_V1_SIZE:
        raise ValueError("Datei zu kurz fuer einen FRLZ4K-Header.")

    magic = data[:8]
    ed_mod = _load_ed25519_module()
    pubkey = _resolve_pubkey_bytes(ed_mod, pubkey_arg)

    if magic == MAGIC_V2:
        if len(data) < HEADER_V2_SIZE:
            raise ValueError("Abgeschnittener FRLZ4K-v2-Header.")
        _m, raw_len, comp_len, expected_crc, flags, signature = struct.unpack_from(
            HEADER_V2_FMT, data, 0
        )
        if flags & ~0xFF:
            raise ValueError(f"Unbekannte FRLZ4K-v2-Flags: 0x{flags:08X}")
        target_id = flags & 0xFF
        target_name = TARGET_NAMES.get(target_id, f"unknown({target_id})")
        payload = data[HEADER_V2_SIZE:]
        if len(payload) != comp_len:
            raise ValueError(
                f"FRLZ4K-v2-Payload-Laenge ({len(payload)}) != Header ({comp_len})."
            )
        signed_msg = SIGN_DOMAIN + data[:HEADER_V1_SIZE] + payload
        if not ed_mod.ed25519_verify(pubkey, signed_msg, signature):
            raise ValueError("Ed25519-Signaturpruefung fuer FRLZ4K v2 fehlgeschlagen!")
        version = 2
        signed = True
    elif magic == MAGIC_V1:
        if not allow_unsigned_v1:
            raise ValueError(
                "Unsignierter FRLZ4K-v1-Container (Dev/CI) — fuer Release-Verifikation abgelehnt "
                "(nutze --allow-unsigned-dev fuer Dev-Builds)."
            )
        _m, raw_len, comp_len, expected_crc, flags = struct.unpack_from(HEADER_V1_FMT, data, 0)
        if flags != 0:
            raise ValueError(f"Unerwartete FRLZ4K-v1-Flags: 0x{flags:08X}")
        target_id = 0
        target_name = "any"
        payload = data[HEADER_V1_SIZE:]
        if len(payload) != comp_len:
            raise ValueError(
                f"FRLZ4K-v1-Payload-Laenge ({len(payload)}) != Header ({comp_len})."
            )
        version = 1
        signed = False
    else:
        raise ValueError(f"Unbekannter FRLZ4K-Header: {magic!r}")

    if raw_len == 0 or raw_len > MAX_KERNEL_RAW_BYTES:
        raise ValueError(f"Ungueltige unkomprimierte Groesse: {raw_len}")

    elf_bytes = lz4_decompress_block(payload, raw_len)
    actual_crc = zlib.crc32(elf_bytes) & 0xFFFF_FFFF
    if actual_crc != expected_crc:
        raise ValueError(
            f"CRC-32-Abweichung nach LZ4-Entpacken: 0x{actual_crc:08X} != 0x{expected_crc:08X}"
        )
    validate_elf64_x86_64(elf_bytes)

    # PT_LOAD W^X-Check auf dem entpackten ELF64-Kernel
    e_entry, e_phoff = struct.unpack_from("<QQ", elf_bytes, 24)
    e_phentsize, e_phnum = struct.unpack_from("<HH", elf_bytes, 54)
    load_count = 0
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        p_type, p_flags, _poff, p_vaddr, _ppaddr, _pfsz, _pmsz, _palign = struct.unpack_from(
            "<IIQQQQQQ", elf_bytes, off
        )
        if p_type == 1:  # PT_LOAD
            load_count += 1
            if (p_flags & 0x3) == 0x3:  # PF_X (1) | PF_W (2)
                raise ValueError(f"W^X-Verstoss im entpackten Kernel-ELF64 @ 0x{p_vaddr:x}")

    has_user_pubkey = pubkey in elf_bytes
    return {
        "version": version,
        "signed": signed,
        "target_id": target_id,
        "target_name": target_name,
        "compressed_bytes": len(data),
        "uncompressed_bytes": raw_len,
        "crc32": actual_crc,
        "entry": e_entry,
        "loads": load_count,
        "embeds_user_pubkey": has_user_pubkey,
        "pubkey_hex": pubkey.hex(),
    }


def _load_ed25519_module():
    script_dir = os.path.dirname(os.path.abspath(__file__))
    mod_path = os.path.join(script_dir, "gen-dev-signing-key.py")
    spec = importlib.util.spec_from_file_location("ferrum_gen_dev_signing_key", mod_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Konnte {mod_path} nicht laden.")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def infer_target_id(out_path: str, explicit: str | None) -> tuple[str, int]:
    if explicit is not None:
        key = explicit.strip().lower()
        if key not in TARGET_IDS:
            raise ValueError(
                f"Unbekanntes Target '{explicit}' (erlaubt: {', '.join(TARGET_IDS)})."
            )
        return key, TARGET_IDS[key]

    base = os.path.basename(out_path).lower()
    for name, tid in TARGET_IDS.items():
        if name != "any" and base == f"kernel.{name}":
            return name, tid
    raise ValueError(
        f"Kann KernelTargetId nicht aus Dateinamen '{base}' ableiten; bitte --target angeben."
    )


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


def _resolve_signing_seed(ed_mod, force_sign: bool) -> bytes | None:
    env_key = os.environ.get("FERRUM_SIGNING_KEY", "").strip()
    if env_key:
        return ed_mod.load_key_bytes(env_key, 32)
    if force_sign:
        raise RuntimeError(
            "--sign angegeben, aber Umgebungsvariable FERRUM_SIGNING_KEY ist nicht gesetzt."
        )
    return None


def pack_kernel(
    in_path: str,
    out_path: str,
    target_arg: str | None = None,
    force_sign: bool = False,
) -> None:
    with open(in_path, "rb") as fh:
        raw = fh.read()
    validate_elf64_x86_64(raw)

    crc = zlib.crc32(raw) & 0xFFFF_FFFF
    payload = lz4_compress_block(raw)

    # Sofortiger Roundtrip-Self-Check für LZ4 + CRC-32
    unpacked = lz4_decompress_block(payload, len(raw))
    if unpacked != raw or (zlib.crc32(unpacked) & 0xFFFF_FFFF) != crc:
        raise RuntimeError("LZ4-Self-Check fehlgeschlagen!")

    env_key = os.environ.get("FERRUM_SIGNING_KEY", "").strip()
    if force_sign or env_key:
        target_name, target_id = infer_target_id(out_path, target_arg)
        ed_mod = _load_ed25519_module()
        seed = _resolve_signing_seed(ed_mod, force_sign)
        assert seed is not None
        pubkey = ed_mod.ed25519_pubkey(seed)

        header_prefix = struct.pack(
            HEADER_PREFIX_FMT, MAGIC_V2, len(raw), len(payload), crc, target_id
        )
        signed_msg = SIGN_DOMAIN + header_prefix + payload
        signature = ed_mod.ed25519_sign(seed, signed_msg)
        if not ed_mod.ed25519_verify(pubkey, signed_msg, signature):
            raise RuntimeError("Ed25519-Self-Verify fehlgeschlagen!")

        header = struct.pack(
            HEADER_V2_FMT, MAGIC_V2, len(raw), len(payload), crc, target_id, signature
        )
        assert len(header) == HEADER_V2_SIZE
        container = header + payload
        mode_desc = f"FRLZ4K v2, target={target_name}, pubkey={pubkey.hex()[:8]}..."
    else:
        header = struct.pack(HEADER_V1_FMT, MAGIC_V1, len(raw), len(payload), crc, 0)
        assert len(header) == HEADER_V1_SIZE
        container = header + payload
        mode_desc = "FRLZ4K v1 (unsigned dev/ci)"

    out_dir = os.path.dirname(os.path.abspath(out_path))
    os.makedirs(out_dir, exist_ok=True)
    tmp_path = f"{out_path}.tmp"
    with open(tmp_path, "wb") as fh:
        fh.write(container)
    os.replace(tmp_path, out_path)

    ratio = 100.0 * len(container) / len(raw)
    if QUIET:
        return
    print(
        f"{os.path.basename(out_path)}: {len(raw)} -> {len(container)} B "
        f"({ratio:.1f}%, crc32=0x{crc:08X}, {mode_desc})"
    )


QUIET = False


def main() -> int:
    global QUIET
    parser = argparse.ArgumentParser(
        description="Packt oder verifiziert einen FerrumOS-ELF64-Kernel (FRLZ4K v1 Dev/CI oder v2 Ed25519-signiert)."
    )
    parser.add_argument("--target", help="Explizite KernelTargetId (any|a1181|a1278|a1425|a1502)")
    parser.add_argument(
        "--sign",
        action="store_true",
        help="Erzwingt Ed25519-Signierung als FRLZ4K v2 über FERRUM_SIGNING_KEY",
    )
    parser.add_argument(
        "--verify",
        metavar="KERNEL_IMG",
        help="Prüft einen gepackten FRLZ4K-Kernel-Container (Ed25519-Signatur, LZ4, CRC-32 & ELF64-W^X)",
    )
    parser.add_argument(
        "--pubkey",
        help="Pfad zur Public-Key-Datei oder 64-stelliger Hex-String (Default: config/kernel-signing.pub)",
    )
    parser.add_argument(
        "--allow-unsigned-dev",
        action="store_true",
        help="Erlaubt beim --verify auch unsignierte FRLZ4K-v1-Container aus Dev/CI-Builds",
    )
    parser.add_argument("-q", "--quiet", action="store_true", help="Keine Erfolgsausgabe (Fehler bleiben sichtbar)")
    parser.add_argument("input_elf", nargs="?", help="Pfad zum unkomprimierten ELF64-Kernel")
    parser.add_argument("output_img", nargs="?", help="Zielpfad (z. B. kernel.a1278)")
    args = parser.parse_args()
    QUIET = args.quiet

    if args.verify:
        info = verify_packed_kernel(
            args.verify,
            pubkey_arg=args.pubkey,
            allow_unsigned_v1=args.allow_unsigned_dev,
        )
        sig_state = (
            f"Ed25519 OK (pubkey={info['pubkey_hex'][:16]}...)"
            if info["signed"]
            else "UNSIGNED (FRLZ4K v1 dev/ci)"
        )
        if not QUIET:
            print(
                f"VERIFY OK: {args.verify} (FRLZ4K v{info['version']}, target={info['target_name']}, "
                f"{info['compressed_bytes']} -> {info['uncompressed_bytes']} B, "
                f"crc32=0x{info['crc32']:08X}, entry=0x{info['entry']:X}, "
                f"loads={info['loads']}, W^X=OK, {sig_state})"
            )
        return 0

    if not args.input_elf or not args.output_img:
        parser.error("Beim Packen müssen input_elf und output_img angegeben werden.")
    pack_kernel(args.input_elf, args.output_img, args.target, force_sign=args.sign)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
