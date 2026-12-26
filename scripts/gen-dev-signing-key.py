#!/usr/bin/env python3
"""Ed25519-Schlüsselverwaltung (RFC 8032) für FerrumOS `FRLZ4K v2`-Kernel.

Verwendet ausschließlich die Python-3-Standardbibliothek (`hashlib`, `os`, `sys`).
Enthält einen eingebauten RFC-8032-§7.1-Self-Test zur Verifikation der
Kurvenarithmetik.

Aufrufbeispiele:
  gen-dev-signing-key.py --ensure target/dev-keys/kernel-signing
  gen-dev-signing-key.py --derive-pub path/to/signing.key
  gen-dev-signing-key.py --self-test
"""

from __future__ import annotations

import hashlib
import os
import sys

# Ed25519-Parameter gemäß RFC 8032 §5.1
_P = (1 << 255) - 19
_L = (1 << 252) + 27742317777372353535851937790883648493
_D = (-121665 * pow(121666, _P - 2, _P)) % _P
_SQRT_M1 = pow(2, (_P - 1) // 4, _P)

_BY = (4 * pow(5, _P - 2, _P)) % _P
_BX = 15112221349535400772501151409588531511454012693041857206046113283949847762202
_BASE_POINT = (_BX, _BY, 1, (_BX * _BY) % _P)
_IDENTITY = (0, 1, 1, 0)


def _ed_add(
    p1: tuple[int, int, int, int],
    p2: tuple[int, int, int, int],
) -> tuple[int, int, int, int]:
    """Addition zweier erweiterter Edwards-Punkte (a = -1)."""
    x1, y1, z1, t1 = p1
    x2, y2, z2, t2 = p2
    a = ((y1 - x1) * (y2 - x2)) % _P
    b = ((y1 + x1) * (y2 + x2)) % _P
    c = (2 * _D * t1 * t2) % _P
    d = (2 * z1 * z2) % _P
    e = (b - a) % _P
    f = (d - c) % _P
    g = (d + c) % _P
    h = (b + a) % _P
    return ((e * f) % _P, (g * h) % _P, (f * g) % _P, (e * h) % _P)


def _ed_mul(scalar: int, pt: tuple[int, int, int, int]) -> tuple[int, int, int, int]:
    """Skalarmultiplikation (Double-and-Add) auf Ed25519."""
    acc = _IDENTITY
    addend = pt
    k = scalar
    while k > 0:
        if k & 1:
            acc = _ed_add(acc, addend)
        addend = _ed_add(addend, addend)
        k >>= 1
    return acc


def _ed_encode(pt: tuple[int, int, int, int]) -> bytes:
    """Komprimiert einen Punkt (X:Y:Z:T) kanonisch in 32 Bytes."""
    x, y, z, _ = pt
    zi = pow(z, _P - 2, _P)
    ax = (x * zi) % _P
    ay = (y * zi) % _P
    enc = bytearray(ay.to_bytes(32, "little"))
    if ax & 1:
        enc[31] |= 0x80
    return bytes(enc)


def _ed_decode_canonical(data: bytes) -> tuple[int, int, int, int] | None:
    """Dekodiert einen 32-Byte-Ed25519-Punkt mit strenger Kanonizitätsprüfung."""
    if len(data) != 32:
        return None
    y = int.from_bytes(data, "little")
    sign = (y >> 255) & 1
    y &= (1 << 255) - 1
    if y >= _P:
        return None

    y2 = (y * y) % _P
    u = (y2 - 1) % _P
    v = (_D * y2 + 1) % _P
    v3 = (v * v * v) % _P
    v7 = (v3 * v3 * v) % _P
    x = (u * v3 * pow((u * v7) % _P, (_P - 5) // 8, _P)) % _P

    check = (v * x * x) % _P
    if check == u:
        pass
    elif check == (-u) % _P:
        x = (x * _SQRT_M1) % _P
    else:
        return None

    if x == 0 and sign == 1:
        return None
    if (x & 1) != sign:
        x = (_P - x) % _P

    pt = (x, y, 1, (x * y) % _P)
    if _ed_encode(pt) != data:
        return None
    return pt


def _is_small_order(pt: tuple[int, int, int, int]) -> bool:
    """Gibt True zurück, falls [8]pt == O."""
    p2 = _ed_add(pt, pt)
    p4 = _ed_add(p2, p2)
    p8 = _ed_add(p4, p4)
    x, y, z, _ = p8
    return x == 0 and (y - z) % _P == 0


def _clamp_scalar(digest_low: bytes) -> int:
    a = bytearray(digest_low[:32])
    a[0] &= 248
    a[31] &= 127
    a[31] |= 64
    return int.from_bytes(a, "little")


def ed25519_pubkey(seed: bytes) -> bytes:
    """Leitet den 32-Byte-Public-Key aus einem 32-Byte-Ed25519-Seed ab."""
    if len(seed) != 32:
        raise ValueError("Ed25519-Seed muss exakt 32 Bytes lang sein.")
    h = hashlib.sha512(seed).digest()
    a = _clamp_scalar(h[:32])
    return _ed_encode(_ed_mul(a, _BASE_POINT))


def ed25519_sign(seed: bytes, message: bytes) -> bytes:
    """Erzeugt eine deterministische 64-Byte-Ed25519-Signatur nach RFC 8032 §5.1.6."""
    if len(seed) != 32:
        raise ValueError("Ed25519-Seed muss exakt 32 Bytes lang sein.")
    h = hashlib.sha512(seed).digest()
    a = _clamp_scalar(h[:32])
    prefix = h[32:]
    pub = _ed_encode(_ed_mul(a, _BASE_POINT))

    r = int.from_bytes(hashlib.sha512(prefix + message).digest(), "little") % _L
    r_enc = _ed_encode(_ed_mul(r, _BASE_POINT))
    k = int.from_bytes(hashlib.sha512(r_enc + pub + message).digest(), "little") % _L
    s = (r + k * a) % _L
    return r_enc + s.to_bytes(32, "little")


def ed25519_verify(public_key: bytes, message: bytes, signature: bytes) -> bool:
    """Strenge Ed25519-Signaturprüfung gemäß RFC 8032 §5.1.7 / ZIP-215."""
    if len(public_key) != 32 or len(signature) != 64:
        return False

    r_bytes = signature[:32]
    s_bytes = signature[32:]
    s = int.from_bytes(s_bytes, "little")
    if s >= _L:
        return False

    a_pt = _ed_decode_canonical(public_key)
    if a_pt is None or _is_small_order(a_pt):
        return False

    r_pt = _ed_decode_canonical(r_bytes)
    if r_pt is None or _is_small_order(r_pt):
        return False

    k = int.from_bytes(hashlib.sha512(r_bytes + public_key + message).digest(), "little") % _L
    lhs = _ed_mul(8, _ed_mul(s, _BASE_POINT))
    rhs = _ed_mul(8, _ed_add(r_pt, _ed_mul(k, a_pt)))
    return _ed_encode(lhs) == _ed_encode(rhs)


def load_key_bytes(path: str, expected_len: int = 32) -> bytes:
    """Liest einen Raw- oder Hex-kodierten Schlüssel aus `path`."""
    with open(path, "rb") as fh:
        raw = fh.read()
    if len(raw) == expected_len:
        return raw
    text = raw.decode("ascii").strip()
    if len(text) == expected_len * 2:
        return bytes.fromhex(text)
    raise ValueError(
        f"Ungültige Schlüsseldatei '{path}': erwartet {expected_len} Bytes raw "
        f"oder {expected_len * 2} Hex-Zeichen."
    )


def ensure_keypair(prefix: str) -> tuple[str, str]:
    """Stellt `<prefix>.key` (0600) und `<prefix>.pub` bereit, falls noch nicht vorhanden."""
    key_path = f"{prefix}.key"
    pub_path = f"{prefix}.pub"
    parent = os.path.dirname(os.path.abspath(key_path))
    if parent:
        os.makedirs(parent, exist_ok=True)

    if not os.path.exists(key_path):
        seed = os.urandom(32)
        pub = ed25519_pubkey(seed)
        fd = os.open(key_path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        try:
            os.write(fd, (seed.hex() + "\n").encode("ascii"))
        finally:
            os.close(fd)
        with open(pub_path, "wb") as fh:
            fh.write((pub.hex() + "\n").encode("ascii"))
    elif not os.path.exists(pub_path):
        seed = load_key_bytes(key_path, 32)
        pub = ed25519_pubkey(seed)
        with open(pub_path, "wb") as fh:
            fh.write((pub.hex() + "\n").encode("ascii"))

    return key_path, pub_path


def self_test() -> None:
    """Prüft die Implementierung gegen offizielle RFC-8032-§7.1-Testvektoren."""
    vectors = [
        (
            "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155"
            "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ),
        (
            "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            "72",
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da"
            "085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        ),
        (
            "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
            "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
            "af82",
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac"
            "18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        ),
    ]
    for idx, (sk_hex, pk_hex, msg_hex, sig_hex) in enumerate(vectors, start=1):
        sk = bytes.fromhex(sk_hex)
        pk = bytes.fromhex(pk_hex)
        msg = bytes.fromhex(msg_hex)
        sig = bytes.fromhex(sig_hex)
        assert ed25519_pubkey(sk) == pk, f"RFC-8032 Pubkey #{idx} fehlgeschlagen"
        assert ed25519_sign(sk, msg) == sig, f"RFC-8032 Sign #{idx} fehlgeschlagen"
        assert ed25519_verify(pk, msg, sig), f"RFC-8032 Verify #{idx} fehlgeschlagen"
        bad_sig = bytearray(sig)
        bad_sig[0] ^= 0x01
        assert not ed25519_verify(pk, msg, bytes(bad_sig)), f"Bitflip #{idx} akzeptiert"

    # Malleability: S + L muss abgelehnt werden
    pk0 = bytes.fromhex(vectors[0][1])
    sig0 = bytes.fromhex(vectors[0][3])
    s0 = int.from_bytes(sig0[32:], "little")
    bad_s = (s0 + _L).to_bytes(32, "little") if s0 + _L < (1 << 256) else sig0[32:]
    if bad_s != sig0[32:]:
        assert not ed25519_verify(pk0, b"", sig0[:32] + bad_s)
    # Small-order Public Key (Identität) muss abgelehnt werden
    assert not ed25519_verify(_ed_encode(_IDENTITY), b"", sig0)


def main() -> int:
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        self_test()
        print("Ed25519-Self-Test OK (RFC 8032 §7.1 + Negativtests)")
        return 0
    if len(sys.argv) == 3 and sys.argv[1] == "--ensure":
        self_test()
        key_path, pub_path = ensure_keypair(sys.argv[2])
        pub_hex = load_key_bytes(pub_path, 32).hex()
        print(f"Schlüsselpaar bereit: {key_path}, {pub_path} (pubkey={pub_hex[:8]}...)")
        return 0
    if len(sys.argv) == 3 and sys.argv[1] == "--derive-pub":
        seed = load_key_bytes(sys.argv[2], 32)
        print(ed25519_pubkey(seed).hex())
        return 0

    print(
        f"Verwendung:\n"
        f"  {sys.argv[0]} --ensure <prefix>\n"
        f"  {sys.argv[0]} --derive-pub <keyfile>\n"
        f"  {sys.argv[0]} --self-test",
        file=sys.stderr,
    )
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
