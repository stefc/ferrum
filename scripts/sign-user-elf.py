#!/usr/bin/env python3
"""Bettet `NOTE_TYPE_APPLETS1` ("APP1") und `NOTE_TYPE_SIG1` ("SIG1", Ed25519)
als `PT_NOTE`-Segment in ein statisches User-`ELF64`-Image ein und prüft die
Signatur unmittelbar gegen (`docs/spec/PROCESS_IPC_SPEC.md` §3).

Verwendet ausschließlich die Python-3-Standardbibliothek (`scripts/gen-dev-signing-key.py`).

Beispiele:
  sign-user-elf.py target/coreutils.raw -o target/coreutils.elf \\
      --key target/dev-keys/user-signing.key --key-id 1 \\
      --applet mem=applet_mem:0x03:4 --applet date=applet_date:0x05:4

  sign-user-elf.py --verify target/coreutils.elf --pubkey target/dev-keys/user-signing.pub --key-id 1
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import struct
import sys

ELF_SIG_DOMAIN = b"ferrum-elf64-v1\0"
FERRUM_NOTE_NAME = b"FERRUM\0\0"
NOTE_TYPE_SIG1 = 0x5349_4731  # "SIG1"
NOTE_TYPE_APPLETS1 = 0x4150_5031  # "APP1"

PT_LOAD = 1
PT_INTERP = 3
PT_NOTE = 4

PF_X = 1 << 0
PF_W = 1 << 1
PF_R = 1 << 2

ET_EXEC = 2
ET_DYN = 3
EM_X86_64 = 62

USER_ELF_MIN_VADDR = 0x0000_0000_0040_0000
USER_ELF_MAX_VADDR = 0x0000_3FFF_FFFF_FFFF

SHT_SYMTAB = 2


def _load_ed25519_module():
    script_dir = os.path.dirname(os.path.abspath(__file__))
    mod_path = os.path.join(script_dir, "gen-dev-signing-key.py")
    spec = importlib.util.spec_from_file_location("ferrum_gen_dev_signing_key", mod_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Konnte {mod_path} nicht laden.")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _align_up(val: int, align: int) -> int:
    return (val + align - 1) & ~(align - 1)


def parse_elf64_symbols(data: bytes) -> dict[str, int]:
    """Liest Symbolnamen → virtuelle Adressen aus `.symtab`/`.strtab`, falls vorhanden."""
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        return {}
    e_shoff = struct.unpack_from("<Q", data, 40)[0]
    e_shentsize = struct.unpack_from("<H", data, 58)[0]
    e_shnum = struct.unpack_from("<H", data, 60)[0]
    if e_shoff == 0 or e_shnum == 0 or e_shentsize < 64:
        return {}

    sections = []
    for i in range(e_shnum):
        off = e_shoff + i * e_shentsize
        if off + 64 > len(data):
            break
        sh_name, sh_type, _flags, _addr, sh_offset, sh_size, sh_link, _info, _align, sh_entsize = (
            struct.unpack_from("<IIQQQQIIQQ", data, off)
        )
        sections.append((sh_type, sh_offset, sh_size, sh_link, sh_entsize))

    syms: dict[str, int] = {}
    for sh_type, sh_offset, sh_size, sh_link, sh_entsize in sections:
        if sh_type != SHT_SYMTAB or sh_entsize < 24 or sh_link >= len(sections):
            continue
        _, str_off, str_size, _, _ = sections[sh_link]
        if str_off + str_size > len(data):
            continue
        strtab = data[str_off : str_off + str_size]
        count = sh_size // sh_entsize
        for idx in range(count):
            pos = sh_offset + idx * sh_entsize
            if pos + 24 > len(data):
                break
            st_name, _st_info, _st_other, _st_shndx, st_value, _st_size = struct.unpack_from(
                "<IBBHQQ", data, pos
            )
            if st_name == 0 or st_name >= len(strtab):
                continue
            end = strtab.find(b"\x00", st_name)
            if end < 0:
                end = len(strtab)
            name = strtab[st_name:end].decode("utf-8", errors="ignore")
            if name and st_value != 0:
                syms[name] = st_value
    return syms


def parse_program_headers(data: bytes) -> tuple[int, int, list[tuple]]:
    if len(data) < 64 or data[:4] != b"\x7fELF":
        raise ValueError("Kein gueltiges ELF64-Image.")
    if data[4] != 2 or data[5] != 1:
        raise ValueError("Nur ELF64 Little-Endian wird unterstuetzt.")
    e_type, e_machine = struct.unpack_from("<HH", data, 16)
    if e_type not in (ET_EXEC, ET_DYN):
        raise ValueError(f"Unzulaessiger e_type={e_type} (erwartet ET_EXEC/ET_DYN).")
    if e_machine != EM_X86_64:
        raise ValueError(f"Unzulaessige e_machine={e_machine} (erwartet EM_X86_64=62).")
    e_entry, e_phoff = struct.unpack_from("<QQ", data, 24)
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 54)
    if e_phentsize < 56 or e_phnum == 0 or e_phoff + e_phentsize * e_phnum > len(data):
        raise ValueError("Ungueltige Program-Header-Tabelle.")

    phdrs = []
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        ph = struct.unpack_from("<IIQQQQQQ", data, off)
        phdrs.append(ph)
    return e_type, e_entry, phdrs


def pack_applet_entry(name: str, entry_vaddr: int, required_caps: int, stack_pages: int) -> bytes:
    raw_name = name.encode("ascii")
    if len(raw_name) == 0 or len(raw_name) >= 16:
        raise ValueError(f"Applet-Name '{name}' muss 1..15 ASCII-Zeichen haben.")
    name_buf = raw_name.ljust(16, b"\x00")
    return struct.pack("<16sQIHH", name_buf, entry_vaddr, required_caps, stack_pages, 0)


def parse_applet_spec(spec: str, symbols: dict[str, int]) -> tuple[str, int, int, int]:
    """Parst `name=symbol_or_hex[:caps[:stack_pages]]`."""
    if "=" not in spec:
        raise ValueError(f"Ungueltiges --applet-Format '{spec}' (erwartet name=addr[:caps[:stack_pages]]).")
    name, rhs = spec.split("=", 1)
    parts = rhs.split(":")
    addr_tok = parts[0].strip()
    if addr_tok.startswith(("0x", "0X")):
        entry = int(addr_tok, 16)
    elif addr_tok.isdigit():
        entry = int(addr_tok, 10)
    elif addr_tok in symbols:
        entry = symbols[addr_tok]
    else:
        raise ValueError(f"Symbol '{addr_tok}' fuer Applet '{name}' nicht in ELF-Symtab gefunden.")
    caps = int(parts[1], 0) if len(parts) >= 2 and parts[1] else 0
    stack_pages = int(parts[2], 0) if len(parts) >= 3 and parts[2] else 4
    return (name.strip(), entry, caps, stack_pages)


def build_canonical_message(
    e_entry: int,
    version: int,
    flags: int,
    key_id: int,
    applet_blobs: list[bytes] | None,
    load_segs: list[tuple],
    elf_bytes: bytes,
) -> bytes:
    msg = bytearray()
    msg.extend(ELF_SIG_DOMAIN)
    msg.extend(struct.pack("<QHHI", e_entry, version, flags, key_id))
    if applet_blobs is not None:
        msg.extend(struct.pack("<I", len(applet_blobs)))
        for blob in applet_blobs:
            msg.extend(blob)
    for p_type, p_flags, p_offset, p_vaddr, _p_paddr, p_filesz, p_memsz, p_align in load_segs:
        assert p_type == PT_LOAD
        msg.extend(struct.pack("<QQQIQ", p_vaddr, p_memsz, p_filesz, p_flags, p_align))
        msg.extend(elf_bytes[p_offset : p_offset + p_filesz])
    return bytes(msg)


def verify_signed_elf(data: bytes, pubkey: bytes, expected_key_id: int) -> dict:
    ed = _load_ed25519_module()
    _e_type, e_entry, phdrs = parse_program_headers(data)

    load_segs = []
    applets: list[tuple[str, int, int, int]] = []
    applet_blobs: list[bytes] | None = None
    sig_desc: tuple[int, int, int, bytes] | None = None

    for ph in phdrs:
        p_type, p_flags, p_offset, p_vaddr, _p_paddr, p_filesz, p_memsz, p_align = ph
        if p_type == PT_INTERP:
            raise ValueError("PT_INTERP ist unzulaessig.")
        elif p_type == PT_LOAD:
            if (p_flags & (PF_W | PF_X)) == (PF_W | PF_X):
                raise ValueError(f"W^X-Verstoss in PT_LOAD @ 0x{p_vaddr:x}.")
            if p_align < 4096 or (p_offset % 4096) != (p_vaddr % 4096):
                raise ValueError(f"Alignment-Fehler in PT_LOAD @ 0x{p_vaddr:x}.")
            if p_vaddr < USER_ELF_MIN_VADDR or p_vaddr + p_memsz > USER_ELF_MAX_VADDR + 1:
                raise ValueError(f"Adressbereich-Verstoss in PT_LOAD @ 0x{p_vaddr:x}.")
            if p_offset + p_filesz > len(data) or p_filesz > p_memsz:
                raise ValueError(f"Dateigrenzen-Verstoss in PT_LOAD @ 0x{p_vaddr:x}.")
            load_segs.append(ph)
        elif p_type == PT_NOTE:
            cur = p_offset
            end = p_offset + p_filesz
            if end > len(data):
                raise ValueError("PT_NOTE liegt ausserhalb der Datei.")
            while cur < end:
                namesz, descsz, note_type = struct.unpack_from("<III", data, cur)
                n_start = cur + 12
                d_start = n_start + _align_up(namesz, 4)
                nxt = d_start + _align_up(descsz, 4)
                if nxt > end:
                    raise ValueError("PT_NOTE-Eintrag abgeschnitten.")
                name = data[n_start : n_start + namesz]
                desc = data[d_start : d_start + descsz]
                if name == FERRUM_NOTE_NAME:
                    if note_type == NOTE_TYPE_SIG1:
                        if descsz != 72:
                            raise ValueError("SIG1-Note hat nicht exakt 72 Bytes.")
                        ver, fl, kid, sig = struct.unpack("<HHI64s", desc)
                        sig_desc = (ver, fl, kid, sig)
                    elif note_type == NOTE_TYPE_APPLETS1:
                        if descsz == 0 or descsz % 32 != 0:
                            raise ValueError("APP1-Note hat ungueltige Groesse.")
                        applet_blobs = []
                        for i in range(0, descsz, 32):
                            blob = desc[i : i + 32]
                            nm, ev, caps, sp, pad = struct.unpack("<16sQIHH", blob)
                            if pad != 0:
                                raise ValueError("Nicht-Null-Padding in AppletEntry.")
                            aname = nm.split(b"\x00", 1)[0].decode("ascii")
                            applets.append((aname, ev, caps, sp))
                            applet_blobs.append(blob)
                cur = nxt

    def in_rx(addr: int) -> bool:
        return any(
            (s[1] & (PF_R | PF_X)) == (PF_R | PF_X) and s[3] <= addr < s[3] + s[6]
            for s in load_segs
        )

    if not load_segs or not in_rx(e_entry):
        raise ValueError(f"e_entry 0x{e_entry:x} liegt nicht in PF_R|PF_X.")
    for aname, ev, _, _ in applets:
        if not in_rx(ev):
            raise ValueError(f"Applet '{aname}' entry 0x{ev:x} liegt nicht in PF_R|PF_X.")
    if sig_desc is None:
        raise ValueError("Fehlende FERRUM SIG1-Note.")
    ver, fl, kid, sig = sig_desc
    if ver != 1:
        raise ValueError(f"Unbekannte SIG1-Version {ver}.")
    if kid != expected_key_id:
        raise ValueError(f"key_id={kid} stimmt nicht mit erwartetem key_id={expected_key_id} ueberein.")

    msg = build_canonical_message(e_entry, ver, fl, kid, applet_blobs, load_segs, data)
    if not ed.ed25519_verify(pubkey, msg, sig):
        raise ValueError("Ed25519-Signaturpruefung fehlgeschlagen!")

    return {
        "e_entry": e_entry,
        "key_id": kid,
        "flags": fl,
        "load_segments": len(load_segs),
        "applets": applets,
    }


def sign_user_elf(
    src_bytes: bytes,
    seed: bytes,
    key_id: int,
    flags: int,
    applet_specs: list[str],
) -> bytes:
    ed = _load_ed25519_module()
    symbols = parse_elf64_symbols(src_bytes)
    _e_type, e_entry, phdrs = parse_program_headers(src_bytes)

    load_segs = []
    for ph in phdrs:
        p_type, p_flags, p_offset, p_vaddr, _p_paddr, p_filesz, p_memsz, p_align = ph
        if p_type == PT_INTERP:
            raise ValueError("PT_INTERP ist unzulaessig.")
        if p_type == PT_LOAD:
            if (p_flags & (PF_W | PF_X)) == (PF_W | PF_X):
                raise ValueError(f"W^X-Verstoss in PT_LOAD @ 0x{p_vaddr:x}.")
            if p_align < 4096 or (p_offset % 4096) != (p_vaddr % 4096):
                raise ValueError(f"Alignment-Fehler in PT_LOAD @ 0x{p_vaddr:x}.")
            if p_vaddr < USER_ELF_MIN_VADDR or p_vaddr + p_memsz > USER_ELF_MAX_VADDR + 1:
                raise ValueError(f"Adressbereich-Verstoss in PT_LOAD @ 0x{p_vaddr:x}.")
            load_segs.append(ph)

    if not load_segs:
        raise ValueError("Keine PT_LOAD-Segmente im ELF64 gefunden.")

    applet_blobs: list[bytes] | None = None
    if applet_specs:
        applet_blobs = []
        for spec in applet_specs:
            aname, ev, caps, sp = parse_applet_spec(spec, symbols)
            applet_blobs.append(pack_applet_entry(aname, ev, caps, sp))

    # Basis-Nutzlast bis zum Ende des letzten PT_LOAD beibehalten (unveraenderte p_offsets!).
    max_load_end = 64
    for ph in load_segs:
        end = ph[2] + ph[5]
        if end > max_load_end:
            max_load_end = end
    out = bytearray(src_bytes[:max_load_end])

    # Kanonische Ed25519-Signatur berechnen.
    msg = build_canonical_message(e_entry, 1, flags, key_id, applet_blobs, load_segs, src_bytes)
    sig = ed.ed25519_sign(seed, msg)
    pubkey = ed.ed25519_pubkey(seed)

    # PT_NOTE-Payload ab 8-Byte-Grenze anhaengen.
    while len(out) % 8 != 0:
        out.append(0)
    note_off = len(out)
    if applet_blobs is not None:
        descsz = len(applet_blobs) * 32
        out.extend(struct.pack("<III", 8, descsz, NOTE_TYPE_APPLETS1))
        out.extend(FERRUM_NOTE_NAME)
        for blob in applet_blobs:
            out.extend(blob)
    out.extend(struct.pack("<III", 8, 72, NOTE_TYPE_SIG1))
    out.extend(FERRUM_NOTE_NAME)
    out.extend(struct.pack("<HHI64s", 1, flags, key_id, sig))
    note_len = len(out) - note_off

    # Aktualisierte Program-Header-Tabelle (nur PT_LOAD + PT_NOTE) sauber am Dateiende anhaengen.
    while len(out) % 8 != 0:
        out.append(0)
    new_phoff = len(out)
    new_phdrs = list(load_segs) + [(PT_NOTE, PF_R, note_off, 0, 0, note_len, 0, 4)]
    for ph in new_phdrs:
        out.extend(struct.pack("<IIQQQQQQ", *ph))

    # ELF64-Header patchen (gestrippt: e_shoff=0, e_shnum=0, e_shstrndx=0).
    struct.pack_into("<Q", out, 32, new_phoff)  # e_phoff
    struct.pack_into("<Q", out, 40, 0)  # e_shoff
    struct.pack_into("<HHH", out, 54, 56, len(new_phdrs), 0)  # e_phentsize, e_phnum, e_shentsize
    struct.pack_into("<HH", out, 60, 0, 0)  # e_shnum, e_shstrndx

    signed_bytes = bytes(out)
    # Unmittelbare Eigenpruefung vor dem Schreiben!
    verify_signed_elf(signed_bytes, pubkey, key_id)
    return signed_bytes


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Signiert/Verifiziert FerrumOS User-ELF64-Images (PT_NOTE SIG1 + APP1)."
    )
    parser.add_argument("input", help="Pfad zur Eingabe-ELF64-Datei")
    parser.add_argument("-o", "--output", help="Zielpfad fuer das signierte ELF64")
    parser.add_argument("--key", help="Pfad zum 32-Byte-Ed25519-Private-Key (raw oder hex)")
    parser.add_argument("--pubkey", help="Pfad zum 32-Byte-Ed25519-Public-Key (fuer --verify)")
    parser.add_argument("--key-id", type=int, default=1, help="SIG1 key_id (Default: 1)")
    parser.add_argument("--flags", type=int, default=1, help="SIG1 Policy-Flags (Default: 1)")
    parser.add_argument(
        "--applet",
        action="append",
        default=[],
        help="Applet-Spezifikation `name=symbol_or_hex[:caps[:stack_pages]]` (mehrfach erlaubt)",
    )
    parser.add_argument(
        "--manifest",
        help="Textdatei mit einer Applet-Spezifikation pro Zeile (`#` = Kommentar)",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Prueft ein bereits signiertes ELF64 gegen --pubkey und --key-id",
    )
    args = parser.parse_args()

    ed = _load_ed25519_module()
    with open(args.input, "rb") as fh:
        raw = fh.read()

    if args.verify:
        if not args.pubkey:
            print("Fehler: --verify erfordert --pubkey.", file=sys.stderr)
            return 2
        pubkey = ed.load_key_bytes(args.pubkey, 32)
        info = verify_signed_elf(raw, pubkey, args.key_id)
        app_str = ", ".join(f"{n}@0x{ev:x}" for n, ev, _, _ in info["applets"]) or "main"
        print(
            f"VERIFY OK: {args.input} (entry=0x{info['e_entry']:x}, loads={info['load_segments']}, "
            f"key_id={info['key_id']}, applets=[{app_str}])"
        )
        return 0

    if not args.key or not args.output:
        print("Fehler: Signieren erfordert --key und -o/--output.", file=sys.stderr)
        return 2

    applet_specs = list(args.applet)
    if args.manifest:
        with open(args.manifest, "r", encoding="utf-8") as mf:
            for raw_ln in mf:
                ln = raw_ln.split("#", 1)[0].strip()
                if ln:
                    applet_specs.append(ln)

    seed = ed.load_key_bytes(args.key, 32)
    signed = sign_user_elf(raw, seed, args.key_id, args.flags, applet_specs)
    tmp_path = f"{args.output}.tmp.{os.getpid()}"
    parent = os.path.dirname(os.path.abspath(args.output))
    if parent:
        os.makedirs(parent, exist_ok=True)
    with open(tmp_path, "wb") as fh:
        fh.write(signed)
    os.replace(tmp_path, args.output)
    print(
        f"SIGNED OK: {args.output} ({len(raw)} -> {len(signed)} B, key_id={args.key_id}, "
        f"applets={len(applet_specs) or 1})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
