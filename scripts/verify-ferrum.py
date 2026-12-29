#!/usr/bin/env python3
"""Einheitliches Verifikationswerkzeug für FerrumOS-Release- und Boot-Artefakte.

Prüft ohne externe Abhängigkeiten (nur Python-3-Standardbibliothek):
  1. UEFI-Bootloader-PE (`BOOTX64.EFI`, `BOOTIA32.EFI`, `boot.efi`, `ferrum-boot.efi`):
     - DOS/PE/COFF-Header (`PE32+` x86_64 `0x8664` bzw. `PE32` i386 `0x014c`)
     - `Subsystem == 10` (`IMAGE_SUBSYSTEM_EFI_APPLICATION`) & Sektionsgrenzen
     - Striktes PE-`W^X` (keine Sektion gleichzeitig `WRITE | EXECUTE`)
     - Verankerung des erwarteten 32-Byte-Ed25519-Public-Keys (`Root of Trust`) in `.rdata`
     - Optionaler SHA-256-Abgleich gegen `SHA256SUMS.txt` (`--sha256sums`)
  2. Kernel-Images (`EFI/BOOT/kernel.a1181`..`kernel.a1502` als `FRLZ4K v2` oder entpacktes `ELF64`):
     - Strenge Ed25519-Signaturprüfung (RFC 8032 / ZIP-215) vor dem Entpacken
     - Raw-LZ4-Dekomprimierung + IEEE-802.3-CRC-32 + `KernelTargetId`-Prüfung
     - `ELF64`-(`EM_X86_64`)-, Higher-Half- und `PT_LOAD`-`W^X`-Prüfung sowie eingebetteter User-ELF-Key
  3. Ring-3-Utilities (`EFI/FERRUM/*.elf`, z. B. `coreutils.elf`..`hudutils.elf`):
     - `ELF64`-Header, Lower-Half-Adressraum, `0` `PT_INTERP`, `4-KiB`-Alignment & `W^X`
     - `PT_NOTE` (`FERRUM`: `APP1`-Applet-Tabelle + `SIG1`-Ed25519-Signatur für `key_id`)
  4. Komplette GPT/FAT32-USB-Images (`ferrumos.img`, benötigt `mtools`/`mcopy`) oder
     gemountete ESP-/USB-Verzeichnisse (z. B. `target/esp` oder `/run/media/.../FERRUMOS`).

Beispiele:
  python3 scripts/verify-ferrum.py dist/ferrum-boot.efi --sha256sums dist/SHA256SUMS.txt
  python3 scripts/verify-ferrum.py target/kernels/kernel.a1278
  python3 scripts/verify-ferrum.py target/userutils/coreutils.elf
  python3 scripts/verify-ferrum.py dist/ferrumos.img --sha256sums dist/SHA256SUMS.txt
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import importlib.util
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
DEFAULT_PUBKEY_PATH = os.path.normpath(
    os.path.join(SCRIPT_DIR, "..", "config", "kernel-signing.pub")
)

PE_MACHINE_AMD64 = 0x8664
PE_MACHINE_I386 = 0x014C
PE_OPT_MAGIC_PE32 = 0x010B
PE_OPT_MAGIC_PE32_PLUS = 0x020B
PE_SUBSYSTEM_EFI_APPLICATION = 10
IMAGE_SCN_MEM_EXECUTE = 0x2000_0000
IMAGE_SCN_MEM_WRITE = 0x8000_0000

HIGHER_HALF_MIN = 0xFFFF_FFFF_8000_0000


def _load_sibling_module(name: str, filename: str):
    mod_path = os.path.join(SCRIPT_DIR, filename)
    spec = importlib.util.spec_from_file_location(name, mod_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Konnte Modul {mod_path} nicht laden.")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def resolve_pubkey(ed_mod, pubkey_arg: str | None) -> bytes:
    if pubkey_arg:
        cleaned = pubkey_arg.strip()
        if len(cleaned) == 64 and all(c in "0123456789abcdefABCDEF" for c in cleaned):
            return bytes.fromhex(cleaned)
        return ed_mod.load_key_bytes(cleaned, 32)
    return ed_mod.load_key_bytes(DEFAULT_PUBKEY_PATH, 32)


def load_sha256sums(path: str | None) -> dict[str, str]:
    if not path:
        return {}
    mapping: dict[str, str] = {}
    with open(path, "r", encoding="utf-8") as fh:
        for line in fh:
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            parts = stripped.split()
            if len(parts) >= 2 and len(parts[0]) == 64:
                fname = os.path.basename(parts[1].lstrip("*"))
                mapping[fname] = parts[0].lower()
    return mapping


def check_sha256_if_listed(path: str, data: bytes, sha_map: dict[str, str]) -> str:
    digest = hashlib.sha256(data).hexdigest()
    if not sha_map:
        return f"sha256={digest[:16]}..."
    base = os.path.basename(path)
    expected = sha_map.get(base)
    if expected is None and base in ("BOOTX64.EFI", "boot.efi") and "ferrum-boot.efi" in sha_map:
        expected = sha_map["ferrum-boot.efi"]
    if expected is None:
        raise ValueError(f"Kein Eintrag fuer '{base}' in SHA256SUMS-Datei gefunden.")
    if digest != expected:
        raise ValueError(
            f"SHA-256-Abweichung fuer '{base}': berechnet={digest}, erwartet={expected}"
        )
    return f"sha256={digest[:16]}... (SHA256SUMS OK)"


def verify_pe_bootloader(
    path: str,
    data: bytes,
    pubkey: bytes,
    sha_map: dict[str, str],
    allow_unsigned_dev: bool = False,
) -> str:
    if len(data) < 0x100 or data[:2] != b"MZ":
        raise ValueError("Kein gueltiger DOS/MZ-Header.")
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_off + 24 > len(data) or data[pe_off : pe_off + 4] != b"PE\x00\x00":
        raise ValueError("Kein gueltiger PE\\0\\0-Signatur-Header.")

    machine, num_sections, _ts, _sym, _nsym, opt_size, _chars = struct.unpack_from(
        "<HHIIIHH", data, pe_off + 4
    )
    if machine == PE_MACHINE_AMD64:
        arch = "PE32+ x86_64"
        expected_magic = PE_OPT_MAGIC_PE32_PLUS
    elif machine == PE_MACHINE_I386:
        arch = "PE32 i386"
        expected_magic = PE_OPT_MAGIC_PE32
    else:
        raise ValueError(f"Unbekannte PE-Machine-ID: 0x{machine:04X}")

    opt_off = pe_off + 24
    if opt_off + opt_size > len(data) or opt_size < 96:
        raise ValueError("Ungueltiger PE-Optional-Header.")
    opt_magic = struct.unpack_from("<H", data, opt_off)[0]
    if opt_magic != expected_magic:
        raise ValueError(
            f"PE-Optional-Magic 0x{opt_magic:04X} passt nicht zu Machine 0x{machine:04X}."
        )

    subsystem = struct.unpack_from("<H", data, opt_off + 68)[0]
    if subsystem != PE_SUBSYSTEM_EFI_APPLICATION:
        raise ValueError(
            f"PE-Subsystem ist {subsystem}, erwartet {PE_SUBSYSTEM_EFI_APPLICATION} (EFI_APPLICATION)."
        )

    sec_table_off = opt_off + opt_size
    if sec_table_off + num_sections * 40 > len(data):
        raise ValueError("PE-Sektionstabelle abgeschnitten.")

    for i in range(num_sections):
        raw_name, _vsz, _vrva, raw_sz, raw_off, *_rest, schars = struct.unpack_from(
            "<8sIIIIIIHHI", data, sec_table_off + i * 40
        )
        sname = raw_name.rstrip(b"\x00").decode("ascii", errors="replace")
        if raw_sz > 0 and raw_off + raw_sz > len(data):
            raise ValueError(f"PE-Sektion '{sname}' ragt ueber Dateiende hinaus.")
        if (schars & IMAGE_SCN_MEM_EXECUTE) and (schars & IMAGE_SCN_MEM_WRITE):
            raise ValueError(f"PE-W^X-Verstoss: Sektion '{sname}' ist gleichzeitig W+X!")

    key_off = data.find(pubkey)
    if key_off < 0:
        if not allow_unsigned_dev:
            raise ValueError(
                f"Erwarteter 32-Byte-Ed25519-Public-Key ({pubkey.hex()[:16]}...) "
                "ist NICHT im Bootloader eingebettet!"
            )
        key_note = "pubkey=DEV/ABWEICHEND (--allow-unsigned-dev)"
    else:
        key_note = f"embedded_pubkey={pubkey.hex()[:16]}...@0x{key_off:X}"

    versions = sorted({m.decode("ascii") for m in re.findall(rb"0\.\d+\.\d+\+[0-9a-f]{7,}", data)})
    ver_str = versions[0] if versions else "unbekannt"
    sha_note = check_sha256_if_listed(path, data, sha_map)
    return (
        f"PE-BOOT OK: {path} ({arch}, EFI_APPLICATION, sections={num_sections}, "
        f"W^X=OK, version={ver_str}, {key_note}, {sha_note})"
    )


def verify_raw_kernel_elf64(
    path: str,
    data: bytes,
    pubkey: bytes,
    allow_unsigned_dev: bool,
) -> str:
    if not allow_unsigned_dev:
        raise ValueError(
            "Entpacktes Rohtarget-Kernel-ELF64 besitzt keinen aeusseren FRLZ4K-v2-Signaturcontainer "
            "(bitte gepacktes kernel.<modell> pruefen oder --allow-unsigned-dev fuer Strukturcheck setzen)."
        )
    e_type, e_machine = struct.unpack_from("<HH", data, 16)
    if e_machine != 62:
        raise ValueError(f"Erwartet EM_X86_64 (62), gefunden: {e_machine}")
    e_entry, e_phoff = struct.unpack_from("<QQ", data, 24)
    if e_entry < HIGHER_HALF_MIN:
        raise ValueError(f"Kernel-Entry 0x{e_entry:X} liegt nicht im Higher-Half.")
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 54)
    loads = 0
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        p_type, p_flags, p_offset, p_vaddr, _pp, p_filesz, p_memsz, _pa = struct.unpack_from(
            "<IIQQQQQQ", data, off
        )
        if p_type == 1:
            loads += 1
            if (p_flags & 0x3) == 0x3:
                raise ValueError(f"W^X-Verstoss in Kernel-PT_LOAD @ 0x{p_vaddr:X}")
            if p_offset + p_filesz > len(data) or p_filesz > p_memsz:
                raise ValueError(f" Ungueltige Segmentgrenzen @ 0x{p_vaddr:X}")
    key_state = (
        f"user_pubkey={pubkey.hex()[:16]}... OK"
        if pubkey in data
        else "user_pubkey=dev-key"
    )
    return (
        f"KERNEL-ELF64 OK (unsigned raw ELF): {path} (e_type={e_type}, entry=0x{e_entry:X}, "
        f"loads={loads}, W^X=OK, {key_state})"
    )


def verify_single_file(
    path: str,
    pubkey: bytes,
    pubkey_arg: str | None,
    key_id: int,
    sha_map: dict[str, str],
    allow_unsigned_dev: bool,
    pack_mod,
    sign_elf_mod,
) -> list[str]:
    with open(path, "rb") as fh:
        head = fh.read(512 + 512)

    # 1. Komplettes GPT-Disk-Image (ferrumos.img: "EFI PART" auf LBA 1 @ Offset 512)
    if len(head) >= 520 and head[512:520] == b"EFI PART":
        return verify_gpt_usb_image(
            path, pubkey, pubkey_arg, key_id, sha_map, allow_unsigned_dev, pack_mod, sign_elf_mod
        )

    with open(path, "rb") as fh:
        data = fh.read()

    # 2. UEFI-Bootloader (PE32 / PE32+)
    if data[:2] == b"MZ":
        return [verify_pe_bootloader(path, data, pubkey, sha_map, allow_unsigned_dev)]

    # 3. Gepackter FRLZ4K-Kernel-Container (v2 signiert / v1 Dev)
    if data[:6] == b"FRLZ4K":
        info = pack_mod.verify_packed_kernel(
            path, pubkey_arg=pubkey_arg, allow_unsigned_v1=allow_unsigned_dev
        )
        sig_state = (
            f"Ed25519 OK (pubkey={info['pubkey_hex'][:16]}...)"
            if info["signed"]
            else "UNSIGNED (FRLZ4K v1 dev/ci)"
        )
        ukey_note = (
            "user_elf_pubkey=OK" if info["embeds_user_pubkey"] else "user_elf_pubkey=abweichend"
        )
        if info["signed"] and not info["embeds_user_pubkey"] and not allow_unsigned_dev:
            raise ValueError(
                f"{path}: Entpackter Kernel enthaelt nicht den erwarteten EMBEDDED_USER_ELF_SIGNING_PUBKEY!"
            )
        return [
            f"KERNEL-FRLZ4K OK: {path} (v{info['version']}, target={info['target_name']}, "
            f"{info['compressed_bytes']} -> {info['uncompressed_bytes']} B, "
            f"crc32=0x{info['crc32']:08X}, entry=0x{info['entry']:X}, "
            f"loads={info['loads']}, W^X=OK, {ukey_note}, {sig_state})"
        ]

    # 4. ELF64-Image (Ring-3-Utility mit PT_NOTE SIG1/APP1 oder entpacktes Higher-Half-Kernel-ELF64)
    if data[:4] == b"\x7fELF":
        if len(data) < 64 or data[4] != 2 or data[5] != 1:
            raise ValueError(f"{path}: Nur 64-Bit-Little-Endian-ELF64 wird unterstuetzt.")
        e_entry = struct.unpack_from("<Q", data, 24)[0]
        if e_entry >= HIGHER_HALF_MIN:
            return [verify_raw_kernel_elf64(path, data, pubkey, allow_unsigned_dev)]
        info = sign_elf_mod.verify_signed_elf(data, pubkey, key_id)
        app_names = ", ".join(a[0] for a in info["applets"]) if info["applets"] else "-"
        return [
            f"USER-ELF64 OK: {path} (entry=0x{info['e_entry']:X}, loads={info['load_segments']}, "
            f"W^X=OK, key_id={info['key_id']}, Ed25519 OK, applets=[{app_names}])"
        ]

    # 5. FGF v1.0 Font-Datei (`\x89FGF`, IEEE-802.3-CRC-32 + Tier-Prüfung)
    if data[:4] == b"\x89FGF":
        if len(data) < 68:
            raise ValueError(f"{path}: FGF-Datei zu kurz ({len(data)} B < 68 B).")
        ver_maj, ver_min, _cprec, tier_flags = struct.unpack_from("<BBBB", data, 4)
        if ver_maj != 1:
            raise ValueError(f"{path}: Erwartet FGF v1.x, gefunden v{ver_maj}.{ver_min}.")
        expected_crc = struct.unpack_from("<I", data, len(data) - 4)[0]
        actual_crc = zlib.crc32(data[:-4]) & 0xFFFFFFFF
        if actual_crc != expected_crc:
            raise ValueError(
                f"{path}: FGF CRC-32-Fehler (erwartet 0x{expected_crc:08X}, berechnet 0x{actual_crc:08X})!"
            )
        min_tier = tier_flags & 7
        max_tier = (tier_flags >> 3) & 7
        glyph_count, payload_size, subr_count, ext_words = struct.unpack_from("<HIHH", data, 0x22)
        base = os.path.basename(path).lower()
        if base == "boot.fgf" and max_tier > 1:
            raise ValueError(f"{path}: boot.fgf darf maximal Tier 1 nutzen (gefunden Tier {max_tier})!")
        if base == "jetbrains-mono.fgf" and max_tier < 2:
            raise ValueError(f"{path}: jetbrains-mono.fgf erwartet Tier >= 2 (gefunden Tier {max_tier})!")
        return [
            f"FONT-FGF OK: {path} (v{ver_maj}.{ver_min}, tier={min_tier}..{max_tier}, "
            f"glyphs={glyph_count}, subrs={subr_count}, ext_words={ext_words}, "
            f"payload={payload_size} B, crc32=0x{actual_crc:08X})"
        ]

    raise ValueError(f"{path}: Unbekanntes Binaerformat (weder PE/MZ, FRLZ4K, ELF64, FGF noch GPT-Image).")


def verify_esp_directory(
    esp_dir: str,
    pubkey: bytes,
    pubkey_arg: str | None,
    key_id: int,
    allow_unsigned_dev: bool,
    pack_mod,
    sign_elf_mod,
) -> list[str]:
    candidates: list[str] = []
    for rel in (
        "EFI/BOOT/BOOTX64.EFI",
        "EFI/BOOT/BOOTIA32.EFI",
        "System/Library/CoreServices/boot.efi",
    ):
        p = os.path.join(esp_dir, rel)
        if os.path.isfile(p):
            candidates.append(p)
    candidates.extend(sorted(glob.glob(os.path.join(esp_dir, "EFI", "BOOT", "kernel.a*"))))
    candidates.extend(sorted(glob.glob(os.path.join(esp_dir, "EFI", "FERRUM", "*.elf"))))
    candidates.extend(sorted(glob.glob(os.path.join(esp_dir, "EFI", "FERRUM", "DRV", "*.elf"))))
    candidates.extend(sorted(glob.glob(os.path.join(esp_dir, "EFI", "FERRUM", "FONTS", "*.fgf"))))
    if not candidates:
        raise ValueError(f"Keine FerrumOS-Boot-/Kernel-/Utility-Artefakte in '{esp_dir}' gefunden.")

    results: list[str] = []
    for c in candidates:
        results.extend(
            verify_single_file(
                c, pubkey, pubkey_arg, key_id, {}, allow_unsigned_dev, pack_mod, sign_elf_mod
            )
        )
    return results


def verify_gpt_usb_image(
    img_path: str,
    pubkey: bytes,
    pubkey_arg: str | None,
    key_id: int,
    sha_map: dict[str, str],
    allow_unsigned_dev: bool,
    pack_mod,
    sign_elf_mod,
) -> list[str]:
    if shutil.which("mcopy") is None or shutil.which("mdir") is None:
        raise RuntimeError("Zum Pruefen eines GPT-Images (ferrumos.img) wird 'mtools' (mcopy/mdir) benoetigt.")

    with open(img_path, "rb") as fh:
        raw_img = fh.read()
    sha_note = check_sha256_if_listed(img_path, raw_img, sha_map)

    # GPT Partition Entry Array LBA lesen -> Start-LBA der 1. Partition (FAT32-ESP)
    part_entry_lba, num_parts, part_entry_sz = struct.unpack_from("<QII", raw_img, 512 + 72)
    if num_parts == 0 or part_entry_sz < 128:
        raise ValueError("Ungueltige GPT-Partitionstabelle.")
    first_lba = struct.unpack_from("<Q", raw_img, part_entry_lba * 512 + 32)[0]
    if first_lba == 0:
        raise ValueError("GPT-Partition 1 ist leer.")
    part_spec = f"{img_path}@@{first_lba * 512}"

    results = [f"GPT-IMAGE OK: {img_path} (esp_lba={first_lba}, {sha_note})"]
    with tempfile.TemporaryDirectory(prefix="ferrum-verify-") as tmp:
        os.makedirs(f"{tmp}/EFI/BOOT", exist_ok=True)
        os.makedirs(f"{tmp}/EFI/FERRUM", exist_ok=True)
        for bfile in (
            "BOOTX64.EFI",
            "BOOTIA32.EFI",
            "kernel.a1181",
            "kernel.a1278",
            "kernel.a1425",
            "kernel.a1502",
        ):
            subprocess.run(
                ["mcopy", "-n", "-i", part_spec, f"::/EFI/BOOT/{bfile}", f"{tmp}/EFI/BOOT/{bfile}"],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        # Optionales Apple-blessed boot.efi extrahieren, falls im Image vorhanden
        cs_dir = f"{tmp}/System/Library/CoreServices"
        os.makedirs(cs_dir, exist_ok=True)
        r_cs = subprocess.run(
            ["mcopy", "-n", "-i", part_spec, "::/System/Library/CoreServices/boot.efi", f"{cs_dir}/boot.efi"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if r_cs.returncode != 0 and os.path.exists(f"{cs_dir}/boot.efi"):
            os.remove(f"{cs_dir}/boot.efi")

        # Alle *.elf aus ::/EFI/FERRUM und ::/EFI/FERRUM/DRV kopieren
        subprocess.run(
            ["mcopy", "-n", "-i", part_spec, "::/EFI/FERRUM/*.elf", f"{tmp}/EFI/FERRUM/"],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        os.makedirs(f"{tmp}/EFI/FERRUM/DRV", exist_ok=True)
        subprocess.run(
            ["mcopy", "-n", "-i", part_spec, "::/EFI/FERRUM/DRV/*.elf", f"{tmp}/EFI/FERRUM/DRV/"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        os.makedirs(f"{tmp}/EFI/FERRUM/FONTS", exist_ok=True)
        subprocess.run(
            ["mcopy", "-n", "-i", part_spec, "::/EFI/FERRUM/FONTS/*.fgf", f"{tmp}/EFI/FERRUM/FONTS/"],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        results.extend(
            verify_esp_directory(
                tmp, pubkey, pubkey_arg, key_id, allow_unsigned_dev, pack_mod, sign_elf_mod
            )
        )
    return results


def main() -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Verifiziert FerrumOS-Bootloader (PE32/PE32+), Kernel (FRLZ4K v2 / ELF64), "
            "Ring-3-Utilities (ELF64 PT_NOTE SIG1) sowie komplette ferrumos.img-Images."
        )
    )
    parser.add_argument(
        "targets",
        nargs="+",
        help="Zu prüfende Dateien (BOOTX64.EFI, kernel.a1278, coreutils.elf, ferrumos.img) oder ESP-Verzeichnis",
    )
    parser.add_argument(
        "--pubkey",
        help="Pfad zu kernel-signing.pub oder 64-stelliger Hex-Public-Key (Default: config/kernel-signing.pub)",
    )
    parser.add_argument(
        "--sha256sums",
        help="Optionale SHA256SUMS.txt aus dem GitHub-Release für zusätzlichen Hash-Abgleich",
    )
    parser.add_argument(
        "--key-id",
        type=int,
        default=1,
        help="Erwartete Ed25519-Key-ID für Ring-3-User-ELFs (Default: 1)",
    )
    parser.add_argument(
        "--allow-unsigned-dev",
        action="store_true",
        help="Erlaubt unsignierte FRLZ4K-v1-Dev-Kernel, rohe Kernel-ELF64-Artefakte und Dev-Keys",
    )
    args = parser.parse_args()

    ed_mod = _load_sibling_module("ferrum_ed25519", "gen-dev-signing-key.py")
    pack_mod = _load_sibling_module("ferrum_pack_kernel", "pack-kernel.py")
    sign_elf_mod = _load_sibling_module("ferrum_sign_user_elf", "sign-user-elf.py")

    try:
        pubkey = resolve_pubkey(ed_mod, args.pubkey)
        sha_map = load_sha256sums(args.sha256sums)
        total = 0
        for target in args.targets:
            if not os.path.exists(target):
                raise FileNotFoundError(f"Pfad existiert nicht: {target}")
            if os.path.isdir(target):
                lines = verify_esp_directory(
                    target,
                    pubkey,
                    args.pubkey,
                    args.key_id,
                    args.allow_unsigned_dev,
                    pack_mod,
                    sign_elf_mod,
                )
            else:
                lines = verify_single_file(
                    target,
                    pubkey,
                    args.pubkey,
                    args.key_id,
                    sha_map,
                    args.allow_unsigned_dev,
                    pack_mod,
                    sign_elf_mod,
                )
            for ln in lines:
                print(ln)
                total += 1
        print(f"ALLE PRÜFUNGEN BESTANDEN ({total} Artefakt(e), pubkey={pubkey.hex()}).")
        return 0
    except Exception as exc:
        print(f"VERIFY FEHLGESCHLAGEN: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
