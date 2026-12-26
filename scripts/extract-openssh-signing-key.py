#!/usr/bin/env python3
"""Extrahiert Ed25519 Private Key (32-B-Seed) und Public Key aus einem OpenSSH-Key.

Schreibt beide Schlüssel als 64-stellige Kleinbuchstaben-Hex-Zeichenketten:
- Private Key (Seed): Standard `target/dev-keys/kernel-signing.key` (`0600`)
- Public Key:         Standard `config/kernel-signing.pub`

Verwendet ausschließlich die Python-3-Standardbibliothek.
"""

from __future__ import annotations

import argparse
import base64
import os
import struct
import sys


def _read_ssh_string(buf: bytes, pos: int) -> tuple[bytes, int]:
    if pos + 4 > len(buf):
        raise ValueError("Abgeschnittener OpenSSH-Key-Container.")
    length = struct.unpack_from(">I", buf, pos)[0]
    end = pos + 4 + length
    if end > len(buf):
        raise ValueError("Ungültige String-Länge im OpenSSH-Key-Container.")
    return buf[pos + 4 : end], end


def extract_ed25519_from_openssh(key_path: str) -> tuple[bytes, bytes]:
    """Liest `(seed_32b, pub_32b)` aus einer unverschlüsselten OpenSSH-Ed25519-Datei."""
    with open(key_path, "r", encoding="utf-8") as fh:
        lines = [line.strip() for line in fh if not line.startswith("-----")]
    blob = base64.b64decode("".join(lines))

    magic = b"openssh-key-v1\0"
    if not blob.startswith(magic):
        raise ValueError("Eingabedatei ist kein gültiger OpenSSH-Key (openssh-key-v1).")
    pos = len(magic)

    cipher, pos = _read_ssh_string(blob, pos)
    kdf, pos = _read_ssh_string(blob, pos)
    _, pos = _read_ssh_string(blob, pos)
    if cipher != b"none" or kdf != b"none":
        raise ValueError("Schlüssel darf keine Passphrase haben (ssh-keygen mit -N '').")

    pos += 4  # Anzahl Schlüssel
    _, pos = _read_ssh_string(blob, pos)  # Public-Blob überspringen
    priv_blob, _ = _read_ssh_string(blob, pos)

    if len(priv_blob) < 8:
        raise ValueError("Abgeschnittener Private-Key-Block.")
    c1, c2 = struct.unpack_from(">II", priv_blob, 0)
    if c1 != c2:
        raise ValueError("Checkint-Mismatch im Private-Key-Block.")

    p = 8
    ktype, p = _read_ssh_string(priv_blob, p)
    if ktype != b"ssh-ed25519":
        raise ValueError(f"Unerwarteter Schlüsseltyp: {ktype!r} (erwartet b'ssh-ed25519').")
    pub, p = _read_ssh_string(priv_blob, p)
    priv64, _ = _read_ssh_string(priv_blob, p)

    seed = priv64[:32]
    if len(seed) != 32 or len(pub) != 32 or priv64[32:] != pub:
        raise ValueError("Ungültige Ed25519-Key-Länge oder Public-Key-Mismatch.")
    return seed, pub


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Extrahiert Ed25519 Seed & Public Key (je 64 Hex-Zeichen) aus einem OpenSSH-Key."
    )
    parser.add_argument("openssh_key", help="Pfad zur unverschlüsselten OpenSSH-Ed25519-Datei")
    parser.add_argument(
        "--priv-out",
        default="target/dev-keys/kernel-signing.key",
        help="Zielpfad für den Private Key (Standard: target/dev-keys/kernel-signing.key)",
    )
    parser.add_argument(
        "--pub-out",
        default="config/kernel-signing.pub",
        help="Zielpfad für den Public Key (Standard: config/kernel-signing.pub)",
    )
    args = parser.parse_args()

    seed, pub = extract_ed25519_from_openssh(args.openssh_key)

    priv_dir = os.path.dirname(os.path.abspath(args.priv_out))
    if priv_dir:
        os.makedirs(priv_dir, exist_ok=True)
    fd = os.open(args.priv_out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        fh.write(seed.hex() + "\n")

    pub_dir = os.path.dirname(os.path.abspath(args.pub_out))
    if pub_dir:
        os.makedirs(pub_dir, exist_ok=True)
    with open(args.pub_out, "w", encoding="utf-8") as fh:
        fh.write(pub.hex() + "\n")

    print(f"PRIV (64 Hex -> Secret FERRUM_SIGNING_KEY): {seed.hex()}")
    print(f"PUB  (64 Hex -> {args.pub_out}): {pub.hex()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
