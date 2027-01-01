#!/usr/bin/env python3
"""Automatisierte Headless-QEMU/OVMF-Smoke-Matrix für FerrumOS (`[TD-10]`, `[TD-15]`).

Prüft über `COM1` (mit GPT/FAT32-Image, ohne `vvfat`):
- `a1278`: AHCI + xHCI/EHCI + Dual-Partition FAT32/exFAT (`-smp 2`, `-smp 1`, `-smp 4,cores=2,threads=2` HT sowie High-RAM `-m 5G -smp 2` `ZoneNormal + AP1`)
- `a1502`: NVMe 512 B & 4Kn auf Root-Port Bus 04 (`-smp 2` & `-smp 1`)
- `a1181`: `-cpu core2duo` (TCG ohne KVM) + OHCI-Bulk (`-smp 2` & `-smp 1`)
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

OVMF_CODE_CANDIDATES = [
    "/usr/share/edk2/x64/OVMF_CODE.4m.fd",
    "/usr/share/edk2-ovmf/x64/OVMF_CODE.4m.fd",
    "/usr/share/edk2-ovmf/x64/OVMF_CODE.fd",
]
OVMF_VARS_CANDIDATES = [
    "/usr/share/edk2/x64/OVMF_VARS.4m.fd",
    "/usr/share/edk2-ovmf/x64/OVMF_VARS.4m.fd",
    "/usr/share/edk2-ovmf/x64/OVMF_VARS.fd",
]

FATAL_MARKERS = [
    "PANIC",
    "DOUBLE FAULT",
    "PAGE FAULT",
    "GENERAL PROTECTION",
]

ANSI_SGR_RE = re.compile(r"\x1b\[[0-9;:]*m")


def find_first(candidates: list[str]) -> str | None:
    for path in candidates:
        if os.path.isfile(path):
            return path
    return None


def host_mem_available_mib() -> int:
    """Liest `MemAvailable` aus `/proc/meminfo` in MiB (für den 5-GiB-High-RAM-Testfall)."""
    try:
        with open("/proc/meminfo", encoding="ascii", errors="ignore") as f:
            for line in f:
                if line.startswith("MemAvailable:"):
                    parts = line.split()
                    if len(parts) >= 2:
                        return int(parts[1]) // 1024
    except OSError:
        pass
    return 0


def make_dual_fat_exfat_usb(base_img: Path, out_img: Path) -> bool:
    """Erstellt eine GPT-USB-Disk mit FAT32-ESP + 32-MiB-exFAT-Datenpartition ohne Root."""
    mkfs_exfat = shutil.which("mkfs.exfat")
    parted = shutil.which("parted")
    if not mkfs_exfat or not parted:
        return False
    with tempfile.TemporaryDirectory(prefix="ferrum-dual-") as td:
        exfat_raw = Path(td) / "data.exfat"
        with open(exfat_raw, "wb") as f:
            f.truncate(32 * 1024 * 1024)
        subprocess.run(
            [mkfs_exfat, "-L", "FERRUM-DATA", str(exfat_raw)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        # GPT: Sektor 2048..67583 (32 MiB exFAT reicht für Smoke-Probe).
        total_bytes = 36 * 1024 * 1024
        with open(out_img, "wb") as f:
            f.truncate(total_bytes)
        subprocess.run(
            [
                parted,
                "-s",
                str(out_img),
                "mklabel",
                "gpt",
                "mkpart",
                "FERRUM-DATA",
                "2048s",
                "67583s",
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        with open(exfat_raw, "rb") as src, open(out_img, "r+b") as dst:
            dst.seek(2048 * 512)
            shutil.copyfileobj(src, dst)
    return True


def read_gpt_esp_offset(img_path: Path) -> int:
    """Liest den Byte-Offset der ersten GPT-Partition (FAT32-ESP) aus dem Image."""
    with open(img_path, "rb") as f:
        f.seek(512)
        hdr = f.read(92)
        if len(hdr) < 92 or hdr[:8] != b"EFI PART":
            raise RuntimeError(f"Kein gültiger GPT-Header in {img_path}")
        part_lba = struct.unpack_from("<Q", hdr, 72)[0]
        entry_size = struct.unpack_from("<I", hdr, 84)[0]
        if entry_size < 56:
            raise RuntimeError(f"Ungültige GPT-Entry-Größe: {entry_size}")
        f.seek(part_lba * 512)
        entry = f.read(entry_size)
        if len(entry) < 56:
            raise RuntimeError(f"GPT-Partitionseintrag unvollständig in {img_path}")
        first_lba = struct.unpack_from("<Q", entry, 32)[0]
        if first_lba == 0:
            raise RuntimeError(f"GPT-ESP first_lba == 0 in {img_path}")
        return first_lba * 512


def _iter_ferrum_notes(data: bytes) -> list[tuple[int, int, int]]:
    """Liefert `(note_type, desc_off, descsz)` für alle `FERRUM\\0\\0`-Notes in `PT_NOTE`."""
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        raise RuntimeError("Ungültiger ELF64-LE-Header")
    e_phoff = struct.unpack_from("<Q", data, 32)[0]
    e_phentsize = struct.unpack_from("<H", data, 54)[0]
    e_phnum = struct.unpack_from("<H", data, 56)[0]
    notes: list[tuple[int, int, int]] = []
    for i in range(e_phnum):
        ph_off = e_phoff + i * e_phentsize
        p_type, _p_flags, p_offset, _v, _p, p_filesz, _m, _a = struct.unpack_from(
            "<IIQQQQQQ", data, ph_off
        )
        if p_type != 4:  # PT_NOTE
            continue
        pos = p_offset
        end = p_offset + p_filesz
        while pos + 12 <= end:
            namesz, descsz, note_type = struct.unpack_from("<III", data, pos)
            name_off = pos + 12
            desc_off = name_off + ((namesz + 3) & ~3)
            next_pos = desc_off + ((descsz + 3) & ~3)
            if next_pos > end:
                break
            name = data[name_off : name_off + namesz]
            if name == b"FERRUM\x00\x00":
                notes.append((note_type, desc_off, descsz))
            pos = next_pos
    return notes


def tamper_elf_pt_load_mid(data: bytes) -> tuple[bytes, int]:
    """Kippt genau 1 Bit in der Mitte des ersten ausführbaren `PT_LOAD`-Segments."""
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        raise RuntimeError("Ungültiger ELF64-LE-Header")
    e_phoff = struct.unpack_from("<Q", data, 32)[0]
    e_phentsize = struct.unpack_from("<H", data, 54)[0]
    e_phnum = struct.unpack_from("<H", data, 56)[0]
    for i in range(e_phnum):
        ph_off = e_phoff + i * e_phentsize
        p_type, p_flags, p_offset, _v, _p, p_filesz, _m, _a = struct.unpack_from(
            "<IIQQQQQQ", data, ph_off
        )
        if p_type == 1 and (p_flags & 0x5) == 0x5 and p_filesz > 0:
            flip_off = p_offset + (p_filesz // 2)
            buf = bytearray(data)
            buf[flip_off] ^= 0x01
            return bytes(buf), flip_off
    raise RuntimeError("Kein ausführbares PT_LOAD-Segment gefunden")


def tamper_elf_sig1_byte(data: bytes) -> tuple[bytes, int]:
    """Kippt genau 1 Bit im 64-Byte-Ed25519-Signaturfeld der `SIG1`-Note."""
    for note_type, desc_off, descsz in _iter_ferrum_notes(data):
        if note_type == 0x5349_4731 and descsz == 72:  # "SIG1"
            flip_off = desc_off + 8 + 31
            buf = bytearray(data)
            buf[flip_off] ^= 0x01
            return bytes(buf), flip_off
    raise RuntimeError("Keine gültige FERRUM SIG1-Note gefunden")


def tamper_elf_app1_caps(data: bytes) -> tuple[bytes, int]:
    """Eskaliert `required_caps` um `CAP_BIT_POWER_CTRL` (`0x2000`) im ersten regulären `APP1`-Applet."""
    for note_type, desc_off, descsz in _iter_ferrum_notes(data):
        if note_type == 0x4150_5031 and descsz >= 32 and (descsz % 32) == 0:  # "APP1"
            for entry_off in range(desc_off, desc_off + descsz, 32):
                name = data[entry_off : entry_off + 16].split(b"\x00", 1)[0]
                if name != b"__discover":
                    caps_off = entry_off + 24
                    buf = bytearray(data)
                    caps = struct.unpack_from("<I", buf, caps_off)[0]
                    struct.pack_into("<I", buf, caps_off, caps ^ 0x2000)
                    return bytes(buf), caps_off
    raise RuntimeError("Kein reguläres Applet in FERRUM APP1-Note gefunden")


def prepare_tampered_boot_image(src_img: Path, dst_img: Path) -> None:
    """Kopiert `src_img` nach `dst_img` und injiziert 3 gezielte 1-Bit-Tamper in `::/EFI/FERRUM/`."""
    mcopy = shutil.which("mcopy")
    if not mcopy:
        raise RuntimeError("mcopy (mtools) fehlt — Tamper-Negativtest kann nicht ausgeführt werden")
    shutil.copy2(src_img, dst_img)
    esp_off = read_gpt_esp_offset(dst_img)
    part_spec = f"{dst_img}@@{esp_off}"

    with tempfile.TemporaryDirectory(prefix="ferrum-tamper-") as td:
        tdir = Path(td)
        orig_elf = tdir / "coreutils.orig.elf"
        subprocess.run(
            [mcopy, "-n", "-i", part_spec, "::/EFI/FERRUM/coreutils.elf", str(orig_elf)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        raw = orig_elf.read_bytes()
        tampered_code, _ = tamper_elf_pt_load_mid(raw)
        tampered_sig, _ = tamper_elf_sig1_byte(raw)
        tampered_cap, _ = tamper_elf_app1_caps(raw)

        files = [
            (tdir / "coreutils.tampered.elf", tampered_code, "::/EFI/FERRUM/coreutils.elf"),
            (tdir / "zz_badsig.elf", tampered_sig, "::/EFI/FERRUM/zz_badsig.elf"),
            (tdir / "zz_badcap.elf", tampered_cap, "::/EFI/FERRUM/zz_badcap.elf"),
        ]
        for local_path, payload, fat_dest in files:
            local_path.write_bytes(payload)
            subprocess.run(
                [mcopy, "-o", "-i", part_spec, str(local_path), fat_dest],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )


def prepare_fgf_tampered_image(src_img: Path, dst_img: Path) -> None:
    """Kopiert `src_img` nach `dst_img` und kippt 1 Bit in `jetbrains-mono.fgf` (`[TD-45]` `#80`)."""
    mcopy = shutil.which("mcopy")
    if not mcopy:
        raise RuntimeError("mcopy (mtools) fehlt — FGF-Tamper-Negativtest kann nicht ausgeführt werden")
    shutil.copy2(src_img, dst_img)
    esp_off = read_gpt_esp_offset(dst_img)
    part_spec = f"{dst_img}@@{esp_off}"

    with tempfile.TemporaryDirectory(prefix="ferrum-fgf-tamper-") as td:
        tdir = Path(td)
        orig_fgf = tdir / "jetbrains-mono.fgf"
        subprocess.run(
            [
                mcopy,
                "-n",
                "-i",
                part_spec,
                "::/EFI/FERRUM/FONTS/jetbrains-mono.fgf",
                str(orig_fgf),
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        buf = bytearray(orig_fgf.read_bytes())
        if len(buf) < 80:
            raise RuntimeError("jetbrains-mono.fgf zu kurz für 1-Bit-Tamper")
        # 1 Bit mitten im Payload (nach 64-Byte-Header) kippen -> Trailing-CRC-32 ungültig
        buf[72] ^= 0x01
        orig_fgf.write_bytes(bytes(buf))
        subprocess.run(
            [
                mcopy,
                "-o",
                "-i",
                part_spec,
                str(orig_fgf),
                "::/EFI/FERRUM/FONTS/jetbrains-mono.fgf",
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )


def _gpt_guid_bytes(guid_str: str) -> bytes:
    """Konvertiert eine kanonische UUID-Zeichenkette in das 16-Byte-GPT-Mixed-Endian-Format."""
    parts = guid_str.split("-")
    p1 = int(parts[0], 16)
    p2 = int(parts[1], 16)
    p3 = int(parts[2], 16)
    p4 = bytes.fromhex(parts[3] + parts[4])
    return struct.pack("<IHH", p1, p2, p3) + p4


def prepare_gpt_test_disk(out_img: Path) -> None:
    """Erstellt eine 96-MiB-GPT-Testdisk (reines Python) mit `p1` (EFI-SYS) & `p2` (Apple-APFS)."""
    import zlib

    total_sectors = (96 * 1024 * 1024) // 512
    last_lba = total_sectors - 1
    first_usable = 34
    last_usable = total_sectors - 34

    buf = bytearray(total_sectors * 512)

    # Protective MBR (LBA 0)
    struct.pack_into("<BBBBBBBBII", buf, 446, 0x00, 0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF, 1, last_lba)
    buf[510] = 0x55
    buf[511] = 0xAA

    # 128 GPT Entries (128 B je Eintrag = 16 KiB = 32 Sektoren)
    entries = bytearray(128 * 128)
    efi_guid = _gpt_guid_bytes("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")
    apfs_guid = _gpt_guid_bytes("7C3457EF-0000-11AA-AA11-00306543ECAC")

    def write_entry(idx: int, type_guid: bytes, uniq_id: int, start_lba: int, end_lba: int, name: str) -> None:
        off = idx * 128
        entries[off : off + 16] = type_guid
        entries[off + 16 : off + 32] = struct.pack("<QQ", 0x4645_5252_554D_0000 | uniq_id, 0xA127_8000_0000_0000 | uniq_id)
        struct.pack_into("<QQQ", entries, off + 32, start_lba, end_lba, 0)
        name_u16 = name.encode("utf-16le")[:72]
        entries[off + 56 : off + 56 + len(name_u16)] = name_u16

    # p1: 16 MiB EFI-SYS (LBA 2048..34815), p2: 16 MiB Apple-APFS (LBA 34816..67583)
    write_entry(0, efi_guid, 1, 2048, 2048 + 32768 - 1, "EFI System")
    write_entry(1, apfs_guid, 2, 2048 + 32768, 2048 + 65536 - 1, "Apple APFS")
    entries_crc = zlib.crc32(entries) & 0xFFFF_FFFF

    disk_guid = _gpt_guid_bytes("12345678-9ABC-4DEF-8012-3456789ABCDE")

    def make_hdr(cur_lba: int, bak_lba: int, part_lba: int) -> bytes:
        h = bytearray(92)
        struct.pack_into(
            "<8sIIIIQQQQ16sQIII",
            h,
            0,
            b"EFI PART",
            0x0001_0000,
            92,
            0,
            0,
            cur_lba,
            bak_lba,
            first_usable,
            last_usable,
            disk_guid,
            part_lba,
            128,
            128,
            entries_crc,
        )
        hcrc = zlib.crc32(h) & 0xFFFF_FFFF
        struct.pack_into("<I", h, 16, hcrc)
        return bytes(h)

    pri_hdr = make_hdr(1, last_lba, 2)
    bak_hdr = make_hdr(last_lba, 1, last_lba - 32)
    buf[512 : 512 + 92] = pri_hdr
    buf[2 * 512 : 2 * 512 + len(entries)] = entries
    buf[(last_lba - 32) * 512 : (last_lba - 32) * 512 + len(entries)] = entries
    buf[last_lba * 512 : last_lba * 512 + 92] = bak_hdr

    out_img.write_bytes(buf)


def prepare_multi_image_usb_disk(src_img: Path, out_img: Path) -> int:
    """Erstellt eine 3-Partitionen-Multi-Image-GPT-USB-Disk (`p1`=Dummy-ESP, `p2`=FerrumOS, `p3`=exFAT).

    Liefert die erwartete Start-LBA von Partition 2 (`p2_start`).
    """
    import zlib

    mkfs_fat = shutil.which("mkfs.fat")
    mcopy = shutil.which("mcopy")
    mkfs_exfat = shutil.which("mkfs.exfat")
    if not mkfs_fat or not mcopy or not mkfs_exfat:
        raise RuntimeError(
            "mkfs.fat/mcopy/mkfs.exfat fehlen — Multi-Image-USB-Smoke-Case benötigt dosfstools, mtools, exfatprogs"
        )

    with open(src_img, "rb") as sf:
        sf.seek(512)
        src_hdr = sf.read(92)
        if len(src_hdr) < 92 or src_hdr[:8] != b"EFI PART":
            raise RuntimeError(f"Ungültiger GPT-Header in {src_img}")
        src_part_lba = struct.unpack_from("<Q", src_hdr, 72)[0]
        src_entry_sz = struct.unpack_from("<I", src_hdr, 84)[0]
        sf.seek(src_part_lba * 512)
        src_p1 = sf.read(src_entry_sz)
        esp_first_lba, esp_last_lba = struct.unpack_from("<QQ", src_p1, 32)
        esp_blocks = esp_last_lba - esp_first_lba + 1
        sf.seek(esp_first_lba * 512)
        esp_bytes = sf.read(esp_blocks * 512)
        if len(esp_bytes) != esp_blocks * 512:
            raise RuntimeError(f"Unvollständige ESP in {src_img}")

    p1_blocks = 40 * 2048  # 40 MiB (>= 65525 Sektoren für gültiges FAT32)
    p1_start = 2048
    p1_end = p1_start + p1_blocks - 1
    p2_start = ((p1_end + 1 + 2047) // 2048) * 2048
    p2_end = p2_start + esp_blocks - 1
    p3_blocks = 32 * 2048
    p3_start = ((p2_end + 1 + 2047) // 2048) * 2048
    p3_end = p3_start + p3_blocks - 1
    total_sectors = (((p3_end + 1 + 2047) // 2048) + 1) * 2048
    last_lba = total_sectors - 1
    first_usable = 34
    last_usable = total_sectors - 34

    buf = bytearray(total_sectors * 512)
    struct.pack_into(
        "<BBBBBBBBII",
        buf,
        446,
        0x00,
        0x00,
        0x02,
        0x00,
        0xEE,
        0xFF,
        0xFF,
        0xFF,
        1,
        min(0xFFFF_FFFF, last_lba),
    )
    buf[510] = 0x55
    buf[511] = 0xAA

    with tempfile.TemporaryDirectory(prefix="ferrum-multi-smoke-") as td:
        tdir = Path(td)
        p1_img = tdir / "p1-dummy.fat32"
        p1_img.write_bytes(b"\x00" * (p1_blocks * 512))
        subprocess.run(
            [mkfs_fat, "-F", "32", "-s", "1", "-n", "FERRUMOS", str(p1_img)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        dummy_txt = tdir / "FERRUM.TXT"
        dummy_txt.write_text("FerrumOS Version: 0.1.0-dummy\n", encoding="ascii")
        subprocess.run(
            [mcopy, "-o", "-i", str(p1_img), str(dummy_txt), "::/FERRUM.TXT"],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

        p3_img = tdir / "p3-data.exfat"
        p3_img.write_bytes(b"\x00" * (p3_blocks * 512))
        subprocess.run(
            [mkfs_exfat, "-L", "FERRUM-DATA", str(p3_img)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

        buf[p1_start * 512 : (p1_end + 1) * 512] = p1_img.read_bytes()
        buf[p2_start * 512 : (p2_end + 1) * 512] = esp_bytes
        buf[p3_start * 512 : (p3_end + 1) * 512] = p3_img.read_bytes()

    entries = bytearray(128 * 128)
    efi_guid = _gpt_guid_bytes("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")
    ferrum_test_guid = _gpt_guid_bytes("A4197816-64AD-4D16-B3AA-F80000000001")

    def write_entry(
        idx: int, type_guid: bytes, uniq_tag: int, start_lba: int, end_lba: int, name: str
    ) -> None:
        off = idx * 128
        entries[off : off + 16] = type_guid
        entries[off + 16 : off + 32] = struct.pack(
            "<QQ", 0x9090_0000_0000_0000 | uniq_tag, 0xF014_0000_0000_0000 | uniq_tag
        )
        struct.pack_into("<QQQ", entries, off + 32, start_lba, end_lba, 0)
        name_u16 = name.encode("utf-16le")[:72]
        entries[off + 56 : off + 56 + len(name_u16)] = name_u16

    write_entry(0, efi_guid, 1, p1_start, p1_end, "Ferrum-v0.1.0-Dummy")
    write_entry(1, efi_guid, 2, p2_start, p2_end, "Ferrum-v0.14.0")
    write_entry(2, ferrum_test_guid, 3, p3_start, p3_end, "FERRUM-TEST")
    entries_crc = zlib.crc32(entries) & 0xFFFF_FFFF

    disk_guid = _gpt_guid_bytes("A4197816-64AD-4D16-B3AA-F80000000090")

    def make_hdr(cur_lba: int, bak_lba: int, part_lba: int) -> bytes:
        h = bytearray(92)
        struct.pack_into(
            "<8sIIIIQQQQ16sQIII",
            h,
            0,
            b"EFI PART",
            0x0001_0000,
            92,
            0,
            0,
            cur_lba,
            bak_lba,
            first_usable,
            last_usable,
            disk_guid,
            part_lba,
            128,
            128,
            entries_crc,
        )
        hcrc = zlib.crc32(h) & 0xFFFF_FFFF
        struct.pack_into("<I", h, 16, hcrc)
        return bytes(h)

    buf[512 : 512 + 92] = make_hdr(1, last_lba, 2)
    buf[2 * 512 : 2 * 512 + len(entries)] = entries
    buf[(last_lba - 32) * 512 : (last_lba - 32) * 512 + len(entries)] = entries
    buf[last_lba * 512 : last_lba * 512 + 92] = make_hdr(last_lba, 1, last_lba - 32)

    out_img.write_bytes(buf)
    return p2_start


def verify_gpt_and_exfat_host(disk_path: Path) -> tuple[bool, str]:
    """Prüft die von FerrumOS beschriebene GPT-Disk auf dem Host (CRC32 + optional sgdisk + fsck.exfat)."""
    import zlib

    sgdisk = shutil.which("sgdisk")
    fsck_exfat = shutil.which("fsck.exfat")
    if sgdisk:
        res = subprocess.run([sgdisk, "-v", str(disk_path)], capture_output=True, text=True)
        if res.returncode != 0 or "No problems found" not in res.stdout:
            return False, f"sgdisk -v fehlgeschlagen (rc={res.returncode}): {res.stdout.strip()} {res.stderr.strip()}"

    # Primary & Backup GPT CRC32 direkt in Python prüfen + Partition 3 mit fsck.exfat -n testen
    file_size = disk_path.stat().st_size
    last_lba = (file_size // 512) - 1
    with open(disk_path, "rb") as f:
        for label, lba in (("primary", 1), ("backup", last_lba)):
            f.seek(lba * 512)
            hdr = bytearray(f.read(92))
            if len(hdr) < 92 or hdr[:8] != b"EFI PART":
                return False, f"Kein gültiger {label} GPT-Header"
            stored_hcrc = struct.unpack_from("<I", hdr, 16)[0]
            struct.pack_into("<I", hdr, 16, 0)
            calc_hcrc = zlib.crc32(hdr) & 0xFFFF_FFFF
            if stored_hcrc != calc_hcrc:
                return False, f"{label} GPT Header CRC mismatch: 0x{stored_hcrc:08X} != 0x{calc_hcrc:08X}"
            part_lba = struct.unpack_from("<Q", hdr, 72)[0]
            num_entries, entry_size, stored_ecrc = struct.unpack_from("<III", hdr, 80)
            f.seek(part_lba * 512)
            ent_bytes = f.read(num_entries * entry_size)
            calc_ecrc = zlib.crc32(ent_bytes) & 0xFFFF_FFFF
            if stored_ecrc != calc_ecrc:
                return False, f"{label} GPT Entries CRC mismatch: 0x{stored_ecrc:08X} != 0x{calc_ecrc:08X}"

        f.seek(512)
        hdr = f.read(92)
        part_lba = struct.unpack_from("<Q", hdr, 72)[0]
        entry_size = struct.unpack_from("<I", hdr, 84)[0]
        f.seek(part_lba * 512 + 2 * entry_size)
        e3 = f.read(entry_size)
        first_lba, last_lba_p3 = struct.unpack_from("<QQ", e3, 32)
        if first_lba == 0 or last_lba_p3 <= first_lba:
            return False, f"GPT-Partition 3 ungültig ({first_lba}..{last_lba_p3})"
        if fsck_exfat:
            with tempfile.NamedTemporaryFile(prefix="ferrum-p3-", suffix=".exfat") as tf:
                f.seek(first_lba * 512)
                remaining = (last_lba_p3 - first_lba + 1) * 512
                while remaining > 0:
                    chunk = f.read(min(remaining, 1024 * 1024))
                    if not chunk:
                        break
                    tf.write(chunk)
                    remaining -= len(chunk)
                tf.flush()
                res = subprocess.run([fsck_exfat, "-n", tf.name], capture_output=True, text=True)
                if res.returncode != 0:
                    return (
                        False,
                        f"fsck.exfat -n fehlgeschlagen (rc={res.returncode}): "
                        f"{res.stdout.strip()} {res.stderr.strip()}",
                    )
    return True, "Host GPT-CRC32 + fsck.exfat -n OK"


def run_case(
    name: str,
    cmd: list[str],
    required_markers: list[str],
    timeout_s: float,
    forbidden_markers: list[str] | None = None,
    interactive_commands: list[tuple[str, list[str]]] | None = None,
) -> tuple[bool, str]:
    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE if interactive_commands else subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        start_new_session=True,
        bufsize=0,
    )
    deadline = time.monotonic() + timeout_s
    chunks: list[bytes] = []
    bad_markers = FATAL_MARKERS + (forbidden_markers or [])
    assert proc.stdout is not None
    fd = proc.stdout.fileno()
    os.set_blocking(fd, False)

    def pump_output() -> str:
        while True:
            try:
                data = os.read(fd, 8192)
                if not data:
                    break
                chunks.append(data)
            except BlockingIOError:
                break
        return b"".join(chunks).decode("latin1", errors="replace")

    try:
        boot_markers = list(required_markers)
        if interactive_commands and "[SHELL] Ready on COM1" not in boot_markers:
            boot_markers.append("[SHELL] Ready on COM1")

        boot_ok = False
        while time.monotonic() < deadline:
            text = pump_output()
            plain_text = ANSI_SGR_RE.sub("", text)
            if any(bad in text for bad in bad_markers):
                return False, f"Fatal/forbidden marker detected:\n{tail_lines(text, 20)}"
            if all((m in text or m in plain_text) for m in boot_markers):
                boot_ok = True
                break
            if proc.poll() is not None:
                break
            time.sleep(0.05)
        if not boot_ok:
            text = pump_output()
            plain_text = ANSI_SGR_RE.sub("", text)
            missing = [m for m in boot_markers if m not in text and m not in plain_text]
            return False, f"Missing markers {missing} after {timeout_s:.1f}s:\n{tail_lines(text, 20)}"

        if not interactive_commands:
            return True, f"All markers matched ({len(required_markers)})"

        assert proc.stdin is not None
        # Kurz auf initialen Phase-C-Frame warten, bevor der erste COM1-Befehl gesendet wird.
        time.sleep(0.25)
        for cmd_line, expect_markers in interactive_commands:
            text_before = pump_output()
            offset = len(text_before)
            # In 8-B-Chunks mit 15 ms Takt senden, um den 16-B-16550A-RX-FIFO nie zu überlaufen.
            payload = (cmd_line + "\r").encode("ascii")
            for i in range(0, len(payload), 8):
                proc.stdin.write(payload[i : i + 8])
                proc.stdin.flush()
                time.sleep(0.015)
            cmd_timeout = (
                40.0
                if cmd_line.startswith("install ")
                else 12.0 if cmd_line.startswith("mkfs.") else 5.0
            )
            cmd_deadline = time.monotonic() + cmd_timeout
            cmd_ok = False
            while time.monotonic() < cmd_deadline:
                text = pump_output()
                segment = text[offset:]
                plain_segment = ANSI_SGR_RE.sub("", segment)
                if any(bad in segment for bad in bad_markers):
                    return False, (
                        f"Fatal/forbidden marker during '{cmd_line}':\n{tail_lines(segment, 20)}"
                    )
                if "ferrum> " in segment and all(
                    (m in segment or m in plain_segment) for m in expect_markers
                ):
                    cmd_ok = True
                    break
                if proc.poll() is not None:
                    break
                time.sleep(0.03)
            if not cmd_ok:
                text = pump_output()
                segment = text[offset:]
                plain_segment = ANSI_SGR_RE.sub("", segment)
                missing = [
                    m for m in expect_markers if m not in segment and m not in plain_segment
                ]
                if "ferrum> " not in segment:
                    missing.append("ferrum> ")
                return False, (
                    f"Interactive cmd '{cmd_line}' missing {missing}:\n{tail_lines(segment, 20)}"
                )

        return True, (
            f"All markers matched ({len(required_markers)}) + "
            f"{len(interactive_commands)} interactive Ring-3 shell commands OK"
        )
    finally:
        try:
            os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=2.0)
        except Exception:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait(timeout=1.0)
            except Exception:
                pass


def tail_lines(text: str, n: int) -> str:
    lines = [ln.rstrip() for ln in text.splitlines() if ln.strip()]
    return "\n".join(lines[-n:])


def main() -> int:
    parser = argparse.ArgumentParser(description="FerrumOS Multi-Target QEMU Smoke Matrix")
    parser.add_argument("--image", default="target/ferrumos.img", help="Pfad zum GPT/FAT32-Image")
    parser.add_argument("--timeout", type=float, default=18.0, help="Timeout pro Lauf in Sekunden")
    parser.add_argument(
        "--filter",
        default=None,
        help="Nur Smoke-Cases ausführen, deren Name diesen Substring (case-insensitiv) enthält",
    )
    args = parser.parse_args()

    img = Path(args.image)
    if not img.is_file():
        print(f"Fehler: {img} fehlt. Bitte zuerst 'make image-release' ausführen.", file=sys.stderr)
        return 1
    ovmf_code = find_first(OVMF_CODE_CANDIDATES)
    ovmf_vars_src = find_first(OVMF_VARS_CANDIDATES)
    if not ovmf_code or not ovmf_vars_src:
        print("Fehler: OVMF_CODE/OVMF_VARS nicht gefunden.", file=sys.stderr)
        return 1

    has_kvm = os.access("/dev/kvm", os.R_OK | os.W_OK)
    results: list[tuple[str, bool, str]] = []

    with tempfile.TemporaryDirectory(prefix="ferrum-smoke-") as td:
        tmp = Path(td)
        disk_sata = tmp / "sata.raw"
        disk_usb2 = tmp / "usb2.raw"
        disk_usb3 = tmp / "usb3.raw"
        disk_nvme_512 = tmp / "nvme512.raw"
        disk_nvme_4k = tmp / "nvme4k.raw"
        disk_exfat = tmp / "usb-exfat.raw"

        for p, bs, lbl in [
            (disk_sata, "512", "SATA"),
            (disk_usb2, "512", "USB2"),
            (disk_usb3, "512", "USB3"),
            (disk_nvme_512, "512", "NVME512"),
            (disk_nvme_4k, "4096", "NVME4K"),
        ]:
            subprocess.run(
                ["python3", "scripts/make-qemu-test-disks.py", str(p), "--block-size", bs, "--label", lbl],
                check=True,
                stdout=subprocess.DEVNULL,
            )
        exfat_ok = make_dual_fat_exfat_usb(img, disk_exfat)

        def base_cmd(
            vars_copy: Path,
            boot_copy: Path | None,
            smp: int | str,
            accel_args: list[str],
            mem: str = "512M",
        ) -> list[str]:
            cmd = [
                "qemu-system-x86_64",
                *accel_args,
                "-machine",
                "q35",
                "-m",
                mem,
                "-smp",
                str(smp),
                "-vga",
                "std",
                "-display",
                "none",
                "-serial",
                "stdio",
                "-no-reboot",
                "-no-shutdown",
                "-drive",
                f"if=pflash,format=raw,readonly=on,file={ovmf_code}",
                "-drive",
                f"if=pflash,format=raw,file={vars_copy}",
            ]
            if boot_copy is not None:
                cmd += ["-drive", f"format=raw,file={boot_copy}"]
            return cmd

        kvm_args = ["-enable-kvm", "-cpu", "host"] if has_kvm else []
        a1502_cpu_args = ["-enable-kvm", "-cpu", "host"] if has_kvm else ["-cpu", "Broadwell"]
        ring3_markers = [
            "[PROC] coreutils.elf verified",
            "[PROC] cpuutils.elf verified",
            "[PROC] fsutils.elf verified",
            "[PROC] hudutils.elf verified",
            "[PROC] hwutils.elf verified",
            "[PROC] install.elf verified",
            "[PROC] kbdutils.elf verified",
            "[PROC] procutils.elf verified",
            "[PROC] shellutils.elf verified",
            "[PROC] discovered 9 utilities",
            "[RING3 mem]",
            "[RING3 date]",
            "[PROC] ring3 selftest OK",
        ]

        interactive_ring3_cmds: list[tuple[str, list[str]]] = [
            ("version", ["FerrumOS v0.14.", "kernel.a1278", "BootInfo ABI v9"]),
            (
                "utils",
                [
                    "[UTILS] 9 Ring-3 Utility-ELFs",
                    "coreutils",
                    "cpuutils",
                    "fsutils",
                    "hudutils",
                    "hwutils",
                    "install",
                    "kbdutils",
                    "procutils",
                    "shellutils",
                ],
            ),
            ("help | head 5", ["FerrumOS Shell"]),
            ("help echo", ["echo [-n|-e|-E]", "shellutils"]),
            ("echo -e M14\\tECHO_OK", ["M14\tECHO_OK"]),
            ("tty", ["[TTY] Rex session server active"]),
            ("pwd", ["/"]),
            ("ls -l /boot/efi/EFI/FERRUM | grep hwutils | wc", ["     1"]),
            ("ls -1Sr /boot/efi/EFI/FERRUM | head 3", [".elf"]),
            ("cat -b -s /boot/efi/FERRUM.TXT | head 3", ["1:"]),
            ("cat /boot/efi/FERRUM.TXT | tail 2", ["UserUtils: 9"]),
            ("xxd /boot/efi/FERRUM.TXT | head 3", ["00000000:"]),
            ("cat /boot/efi/FERRUM.TXT | xxd | head 2", ["00000000:"]),
            ("cd /boot/efi/EFI/FERRUM", []),
            ("pwd", ["/boot/efi/EFI/FERRUM"]),
            ("cd -", []),
            ("pwd", ["/"]),
            ("ps", ["[PS]", "parked_rebirths="]),
            ("capls", ["[CAPLS]"]),
            ("ipctrace", ["[IPCTRACE]"]),
            ("sched", ["NAME"]),
            ("pci | head 4", ["[PCI]"]),
            ("usb", ["[USB]"]),
            ("lsblk", ["usb"]),
            ("gpt -v usb0", ["[GPT-VERIFY]", "status=OK"]),
            ("mkfs.exfat -L TEST usb0", ["whole disk"]),
            ("install", ["usage: install <disk>"]),
            ("battery", ["[BAT]"]),
            ("smc", ["[SMC]"]),
            ("cpuid", ["[CPUID]", "(native Ring 3)", "ISA: SSE2=1"]),
            ("msr", ["[MSR]", "IA32_PAT"]),
            ("ptwalk 0xFFFFFFFF84000000", ["[PTWALK]", "W^X"]),
            (
                "elfinfo /boot/efi/EFI/FERRUM/cpuutils.elf",
                ["[ELF]", "W^X=true", "SIG1=VALID"],
            ),
            ("kbd", ["[KBD]", "policy=auto-de"]),
            ("kbd layout us", ["[KBD] layout set to 'us'"]),
            ("kbd", ["policy=us"]),
            ("fps", ["[FPS] mode=120"]),
            ("gpu", ["[GPU]"]),
            ("hud", ["[HUD] Forge Glass"]),
            ("light", ["[LIGHT]"]),
            (
                "fonts",
                [
                    "[FGF FONTS]",
                    "errors=0",
                    "jetbrains-mono.fgf",
                    "loaded=true",
                    "tier=3",
                    "glyphs=150",
                    "boot.fgf",
                    "tier=1",
                    "glyphs=101",
                ],
            ),
            ("uname -a", ["FerrumOS", "kernel.a1278", "x86_64"]),
            (
                "uname -A",
                [
                    "System",
                    "FerrumOS",
                    "Release",
                    "Version",
                    "kernel.a1278",
                    "Machine",
                    "Platform",
                    "MacBookPro9,2",
                ],
            ),
            (
                "bootchart",
                ["Bootloader", "HUD/Atlas-Bake", "UI-Settled", "0s"],
            ),
            (
                "bootchart --ascii",
                ["[BOO]", "Bootloader", "Kernel-Ready", "HUD/Atlas-Bake", "UI-Settled", "0s"],
            ),
            (
                "bootchart --json",
                ['"schema_version": 1', '"code": "BOO"', '"name": "Kernel-Ready"'],
            ),
            (
                "bootchart --yaml",
                ["schema_version: 1", "code: BOO", "name: Kernel-Ready"],
            ),
            ("cat /boot/efi/EFI/FERRUM/FONTS/jetbrains-mono.fgf | xxd | head 2", ["00000000:"]),
            ("cat /boot/efi/EFI/BOOT/kernel.a1278 | xxd | head 2", ["00000000:"]),
            (
                "run fsutils stat /boot/efi/FERRUM.TXT",
                ["[FS] /boot/efi/FERRUM.TXT kind=File", "[PROC] 'stat' exited with code=0"],
            ),
            (
                "ipcbench",
                [
                    "[IPC]",
                    "tsc hz",
                    "ClockPage Seqlock read",
                    "Cold spawn->date->park",
                    "Warm rebirth->date->park",
                    "Ring-3 mem (RPC+Lease)",
                    "us",
                ],
            ),
            (
                "ipcbench --json",
                [
                    '"schema_version": 1',
                    '"tsc_hz":',
                    '"clock_page":',
                    '"ring3_available": true',
                    '"cold_spawn":',
                    '"warm_rebirth":',
                    '"mem_rpc":',
                ],
            ),
            (
                "ipcbench --yaml",
                [
                    "schema_version: 1",
                    "tsc_hz:",
                    "clock_page:",
                    "ring3_available: true",
                    "cold_spawn:",
                    "warm_rebirth:",
                    "mem_rpc:",
                ],
            ),
            (
                "ipcbench --help",
                ["Usage: ipcbench [--json|-j | --yaml|-y | --help|-h]"],
            ),
            (
                "ipcbench --json --yaml",
                ["ipcbench: conflicting output flags"],
            ),
            (
                "ipcbench",
                [
                    "[IPC]",
                    "tsc hz",
                    "ClockPage Seqlock read",
                    "Cold spawn->date->park",
                    "Warm rebirth->date->park",
                    "Ring-3 mem (RPC+Lease)",
                    "us",
                ],
            ),
            (
                "faulttest",
                ["[PROC] 'faulttest' isolated Ring-3 fault: vec=14", "0 kernel impact"],
            ),
            (
                "run schedtest",
                [
                    "[SCHED-TEST] topo",
                    "[SCHED-TEST] preempt_loop OK",
                    "[SCHED-TEST] lazy_cr3_ipc OK",
                    "[SCHED-TEST] fault_shootdown OK",
                    "[SCHED-TEST] smp_ipi OK",
                    "[SCHED-TEST] PASS",
                ],
            ),
            (
                "ipcbench",
                [
                    "[IPC]",
                    "tsc hz",
                    "ClockPage Seqlock read",
                    "Cold spawn->date->park",
                    "Warm rebirth->date->park",
                    "Ring-3 mem (RPC+Lease)",
                    "us",
                ],
            ),
            ("version", ["FerrumOS v0.14.", "kernel.a1278"]),
            *[
                ("usb --rescan", ["[USB] rescan: 3 dev(s), 1 kbd(s)"])
                for _ in range(18)
            ],
            ("usb", ["[USB]", "xHCI", "[KBD]"]),
            ("lsblk", ["USB-BOT"]),
        ]

        cases: list[
            tuple[
                str,
                list[str],
                list[str],
                float,
                list[str],
                list[tuple[str, list[str]]] | None,
            ]
        ] = []
        avail_mib = host_mem_available_mib()
        if has_kvm and avail_mib >= 6144:
            v5 = tmp / "vars-a1278-5g-s2.fd"
            b5 = tmp / "boot-a1278-5g-s2.img"
            shutil.copy2(ovmf_vars_src, v5)
            shutil.copy2(img, b5)
            c5 = base_cmd(v5, b5, 2, kvm_args, mem="5G") + [
                "-smbios",
                "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
                "-device",
                "qemu-xhci,id=xhci",
                "-device",
                "usb-kbd,bus=xhci.0,port=1",
            ]
            cases.append(
                (
                    "a1278 (High-RAM 5G ZoneNormal + AP1 + Ring3) -smp 2",
                    c5,
                    ["[KERNEL]", "[MM]", "[SMP] AP1 online", "[USB]", "/boot/efi", *ring3_markers],
                    args.timeout,
                    ["NORM=0 MiB", "[PROC-ERR]"],
                    None,
                )
            )
        else:
            print(
                f"[SKIP] a1278 (High-RAM 5G ZoneNormal + AP1 + Ring3) -smp 2 "
                f"(has_kvm={has_kvm}, MemAvailable={avail_mib} MiB < 6144 MiB)"
            )
        ht_sched_cmds: list[tuple[str, list[str]]] = [
            (
                "run schedtest",
                [
                    "[SCHED-TEST] topo",
                    "online_cpus=4",
                    "bsr_ok=1",
                    "[SCHED-TEST] preempt_loop OK",
                    "[SCHED-TEST] lazy_cr3_ipc OK",
                    "[SCHED-TEST] fault_shootdown OK",
                    "[SCHED-TEST] smp_ipi OK",
                    "tlb_ack_mask=0xe",
                    "[SCHED-TEST] PASS",
                ],
            ),
        ]
        sched_single_cmds: list[tuple[str, list[str]]] = [
            (
                "run schedtest",
                [
                    "[SCHED-TEST] topo",
                    "online_cpus=1",
                    "bsr_ok=1",
                    "[SCHED-TEST] preempt_loop OK",
                    "[SCHED-TEST] lazy_cr3_ipc OK",
                    "[SCHED-TEST] fault_shootdown OK",
                    "[SCHED-TEST] smp_ipi SKIP",
                    "[SCHED-TEST] PASS",
                ],
            ),
        ]

        # Explizite Hyper-Threading-Topologie (2C/4T) auf A1278 inkl. All-AP-Bring-up & schedtest!
        v_ht = tmp / "vars-a1278-ht4.fd"
        b_ht = tmp / "boot-a1278-ht4.img"
        shutil.copy2(ovmf_vars_src, v_ht)
        shutil.copy2(img, b_ht)
        c_ht = base_cmd(v_ht, b_ht, "4,cores=2,threads=2", kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
        ]
        cases.append(
            (
                "a1278 (HT 2C/4T + schedtest) -smp 4,cores=2,threads=2",
                c_ht,
                [
                    "[KERNEL]",
                    "[SMP] AP1 online",
                    "online_cpus=4/4",
                    "[USB]",
                    "/boot/efi",
                    *ring3_markers,
                ],
                args.timeout,
                ["[PROC-ERR]"],
                ht_sched_cmds,
            )
        )

        for smp in (2, 1):
            # 1) A1278: AHCI + xHCI/EHCI + optional exFAT USB + Ring3 coreutils.elf
            v = tmp / f"vars-a1278-s{smp}.fd"
            b = tmp / f"boot-a1278-s{smp}.img"
            shutil.copy2(ovmf_vars_src, v)
            shutil.copy2(img, b)
            c = base_cmd(v, b, smp, kvm_args) + [
                "-smbios",
                "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
                "-device",
                "ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d",
                "-device",
                "qemu-xhci,id=xhci",
                "-device",
                "usb-kbd,bus=xhci.0,port=1",
                "-drive",
                f"if=none,id=satadisk,format=raw,file={disk_sata}",
                "-device",
                "ide-hd,bus=ide.1,drive=satadisk",
                "-drive",
                f"if=none,id=usb2d,format=raw,file={disk_usb2}",
                "-device",
                "usb-storage,bus=ehci.0,port=2,drive=usb2d",
                "-drive",
                f"if=none,id=usb3d,format=raw,file={disk_exfat if exfat_ok else disk_usb3}",
                "-device",
                "usb-storage,bus=xhci.0,port=3,drive=usb3d,removable=on",
            ]
            markers = ["[KERNEL]", "[USB]", "[PCI]", "/boot/efi", *ring3_markers]
            cases.append(
                (
                    f"a1278 (AHCI+xHCI+EHCI+FAT32{'/exFAT' if exfat_ok else ''}+Ring3) -smp {smp}",
                    c,
                    markers,
                    args.timeout,
                    ["[PROC-ERR]"],
                    interactive_ring3_cmds if smp == 2 else sched_single_cmds,
                )
            )

            # 2) A1502: NVMe 512 B & 4Kn auf Bus 04 + USB-ESP-Boot + Ring3 (PCID+INVPCID+SMEP+SMAP)
            for bs, nvme_disk in (("512", disk_nvme_512), ("4096", disk_nvme_4k)):
                v = tmp / f"vars-a1502-{bs}-s{smp}.fd"
                b = tmp / f"boot-a1502-{bs}-s{smp}.img"
                shutil.copy2(ovmf_vars_src, v)
                shutil.copy2(img, b)
                c = base_cmd(v, None, smp, a1502_cpu_args) + [
                    "-smbios",
                    "type=1,manufacturer=Apple Inc.,product=MacBookPro12,,1",
                    "-device",
                    "qemu-xhci,id=xhci",
                    "-device",
                    "usb-kbd,bus=xhci.0,port=1",
                    "-drive",
                    f"if=none,id=bootusb,format=raw,file={b}",
                    "-device",
                    "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
                    "-device",
                    "ioh3420,id=rp1,slot=1",
                    "-device",
                    "ioh3420,id=rp2,slot=2",
                    "-device",
                    "ioh3420,id=rp3,slot=3",
                    "-device",
                    "ioh3420,id=rp4,slot=4",
                    "-drive",
                    f"if=none,id=nvme0,format=raw,file={nvme_disk}",
                    "-device",
                    f"nvme,bus=rp4,serial=FERRUMNVME01,drive=nvme0,logical_block_size={bs},physical_block_size={bs}",
                ]
                markers = ["[KERNEL]", "[PCI]", "[USB]", "/boot/efi", *ring3_markers]
                cases.append(
                    (
                        f"a1502 (NVMe {bs}B Bus04 + Ring3) -smp {smp}",
                        c,
                        markers,
                        args.timeout,
                        ["[PROC-ERR]"],
                        None,
                    )
                )

            # 3) A1181: Core 2 Duo TCG (ohne KVM, ohne PCID/AVX!) + OHCI-Bulk + Ring3
            v = tmp / f"vars-a1181-s{smp}.fd"
            b = tmp / f"boot-a1181-s{smp}.img"
            shutil.copy2(ovmf_vars_src, v)
            shutil.copy2(img, b)
            c = base_cmd(v, b, smp, ["-cpu", "core2duo"]) + [
                "-smbios",
                "type=1,manufacturer=Apple Inc.,product=MacBook5,,2",
                "-device",
                "ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d",
                "-device",
                "pci-ohci,id=ohci",
                "-drive",
                f"if=none,id=usb1d,format=raw,file={disk_usb3}",
                "-device",
                "usb-storage,bus=ohci.0,port=1,drive=usb1d",
            ]
            markers = ["[KERNEL]", "[PCI]", "[USB]", "/boot/efi", *ring3_markers]
            cases.append(
                (
                    f"a1181 (core2duo TCG + OHCI + Ring3) -smp {smp}",
                    c,
                    markers,
                    max(args.timeout, 35.0),
                    ["[PROC-ERR]"],
                    None,
                )
            )

        # 4) A1502 + Intel VT-d (`intel-iommu`, M12 Phase 3): prüft DMAR-Parsing & aktive Ring-0-VT-d-Engine!
        v_vtd = tmp / "vars-a1502-vtd.fd"
        b_vtd = tmp / "boot-a1502-vtd.img"
        shutil.copy2(ovmf_vars_src, v_vtd)
        shutil.copy2(img, b_vtd)
        c_vtd = [
            "qemu-system-x86_64",
            *a1502_cpu_args,
            "-machine",
            "q35,kernel-irqchip=split",
            "-device",
            "intel-iommu,intremap=off,caching-mode=on",
            "-m",
            "512M",
            "-smp",
            "2",
            "-vga",
            "std",
            "-display",
            "none",
            "-serial",
            "stdio",
            "-no-reboot",
            "-no-shutdown",
            "-drive",
            f"if=pflash,format=raw,readonly=on,file={ovmf_code}",
            "-drive",
            f"if=pflash,format=raw,file={v_vtd}",
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro12,,1",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
            "-drive",
            f"if=none,id=bootusb,format=raw,file={b_vtd}",
            "-device",
            "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
            "-drive",
            f"if=none,id=nvme0,format=raw,file={disk_nvme_512}",
            "-device",
            "nvme,serial=FERRUMVTD01,drive=nvme0,logical_block_size=512,physical_block_size=512",
        ]
        vtd_markers = ["[KERNEL]", "[VTD] active", "[PCI]", "[USB]", "/boot/efi", *ring3_markers]
        cases.append(
            (
                "a1502_vtd (Intel VT-d intel-iommu + NVMe + xHCI) -smp 2",
                c_vtd,
                vtd_markers,
                max(args.timeout, 25.0),
                ["[PROC-ERR]", "[VTD-ERR]"],
                None,
            )
        )

        # 5) A1278 Live-Supervisor-Fault-Recovery-Matrix (M12 Phase 6):
        #    Prüft Preload aller 4 Treiber-ELFs (`usb-drv`, `storage-drv`, `vfs-server`, `audio-drv`)
        #    und unterbrechungsfreien Supervisor-Neustart per `drvkill` ohne System-Reboot!
        v_drv = tmp / "vars-a1278-drvkill.fd"
        b_drv = tmp / "boot-a1278-drvkill.img"
        shutil.copy2(ovmf_vars_src, v_drv)
        shutil.copy2(img, b_drv)
        c_drv = base_cmd(v_drv, None, 2, kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-drive",
            f"id=sata0,file={disk_sata},format=raw,if=none",
            "-device",
            "ide-hd,drive=sata0,bus=ide.0",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
            "-drive",
            f"if=none,id=bootusb,format=raw,file={b_drv}",
            "-device",
            "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
        ]
        drv_markers = [
            "[KERNEL]",
            "[BOOTMOD] verified usb-drv.elf",
            "[BOOTMOD] verified storage-drv.elf",
            "[BOOTMOD] verified vfs-server.elf",
            "[BOOTMOD] verified audio-drv.elf",
            "/boot/efi",
            *ring3_markers,
        ]
        has_mkfs_exfat = bool(shutil.which("mkfs.exfat"))
        drvkill_cmds: list[tuple[str, list[str]]] = [
            ("drvkill usb", ["[SUPV-RESTART] usb-drv", "restarts=1"]),
            ("drvkill storage", ["[SUPV-RESTART] storage-drv", "restarts=1"]),
            ("drvkill vfs", ["[SUPV-RESTART] vfs-server", "restarts=1"]),
            ("drvkill audio", ["[SUPV-RESTART] audio-drv", "restarts=1"]),
            ("ls /boot/efi", ["EFI", "FERRUM"]),
            ("lsblk", ["SATA-AHCI", "USB-BOT", "EFI-SYS"]),
            ("usb", ["xHCI"]),
            ("kbd", ["[KBD] 1 active", "usb-drv(R3)"]),
            ("ps", ["[PS]"]),
            *(
                [("mount sata0p3 /mnt/sata", ["[FS] mounted sata0p3 on /mnt/sata"])]
                if has_mkfs_exfat
                else []
            ),
            ("cd /boot/efi/EFI/FERRUM", []),
            ("pwd", ["/boot/efi/EFI/FERRUM"]),
            (
                "usb --rescan",
                [
                    "[USB] Triggering live root-port rescan...",
                    "[USB] rescan:",
                    "detached_msc=1",
                    "umount=1",
                    "[FS] /boot/efi -> usb0p1",
                ],
            ),
            ("pwd", ["/"]),
            ("df", ["/boot/efi", "/mnt/sata"] if has_mkfs_exfat else ["/boot/efi"]),
            ("ls /boot/efi/EFI/FERRUM", ["coreutils.elf", "hwutils.elf"]),
            ("cat /boot/efi/FERRUM.TXT | head 2", ["FerrumOS"]),
        ]
        cases.append(
            (
                "a1278_drvkill (Supervisor Fault-Recovery + 4 Ring-3 Drivers) -smp 2",
                c_drv,
                drv_markers,
                max(args.timeout, 25.0),
                ["[PROC-ERR]", "[SUPV-HALT]"],
                drvkill_cmds,
            )
        )

        # 6) A1278 Ed25519-Tamper-Negativtest (`[TD-27]` / #50):
        #    Prüft auf einer isolierten Image-Kopie 1-Bit-Manipulationen an `PT_LOAD` (`coreutils.elf`),
        #    `SIG1` (`zz_badsig.elf`) und `APP1` (`zz_badcap.elf`) Ende-zu-Ende über den Boot-Stack.
        v_tamper = tmp / "vars-a1278-tamper.fd"
        b_tamper = tmp / "boot-a1278-tamper.img"
        shutil.copy2(ovmf_vars_src, v_tamper)
        tamper_case_name = "a1278_elf_tamper (Ed25519 1-Bit-Tamper PT_LOAD + SIG1 + APP1) -smp 2"
        if args.filter is None or args.filter.lower() in tamper_case_name.lower():
            prepare_tampered_boot_image(img, b_tamper)
        c_tamper = base_cmd(v_tamper, b_tamper, 2, kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
        ]
        tamper_required = [
            "[KERNEL]",
            "[USB]",
            "/boot/efi",
            "[PROC-ERR] coreutils.elf Signatur-/W^X-Verifikation fehlgeschlagen: Ed25519 signature verification failed",
            "[PROC-ERR] zz_badcap.elf Signatur-/W^X-Verifikation fehlgeschlagen: Ed25519 signature verification failed",
            "[PROC-ERR] zz_badsig.elf Signatur-/W^X-Verifikation fehlgeschlagen: Ed25519 signature verification failed",
            "[PROC] cpuutils.elf verified",
            "[PROC] fsutils.elf verified",
            "[PROC] hudutils.elf verified",
            "[PROC] hwutils.elf verified",
            "[PROC] install.elf verified",
            "[PROC] kbdutils.elf verified",
            "[PROC] procutils.elf verified",
            "[PROC] shellutils.elf verified",
            "[PROC] discovered 8 utilities",
            "[PROC-ERR] coreutils.elf nicht geladen",
            "Ring-3-Selbsttest uebersprungen",
            "[SHELL] Ready on COM1",
        ]
        tamper_forbidden = [
            "[PROC] coreutils.elf verified",
            "[PROC] zz_badcap.elf verified",
            "[PROC] zz_badsig.elf verified",
            "[PROC] discovered 9 utilities",
            "[PROC] discovered 10 utilities",
            "[PROC] discovered 11 utilities",
            "[RING3 mem]",
            "[RING3 date]",
            "[PROC] ring3 selftest OK",
            "[PROC-ERR] cpuutils.elf",
            "[PROC-ERR] fsutils.elf",
            "[PROC-ERR] hudutils.elf",
            "[PROC-ERR] hwutils.elf",
            "[PROC-ERR] kbdutils.elf",
            "[PROC-ERR] procutils.elf",
            "[PROC-ERR] shellutils.elf",
        ]
        tamper_cmds: list[tuple[str, list[str]]] = [
            (
                "utils",
                ["[UTILS] 8 Ring-3 Utility-ELFs", "cpuutils", "fsutils", "install", "shellutils"],
            ),
            ("mem", ["[ERR] Unknown command: 'mem'"]),
            ("run mem", ["[PROC] run 'mem': coreutils.elf nicht verifiziert/geladen"]),
            (
                "elfinfo /boot/efi/EFI/FERRUM/coreutils.elf",
                [
                    "[ELF-ERR] /boot/efi/EFI/FERRUM/coreutils.elf: "
                    "Ed25519 signature verification failed"
                ],
            ),
            ("ls /boot/efi/EFI/FERRUM | grep coreutils", ["coreutils.elf"]),
        ]
        cases.append(
            (
                tamper_case_name,
                c_tamper,
                tamper_required,
                args.timeout,
                tamper_forbidden,
                tamper_cmds,
            )
        )

        # 7) A1278 GPT-Write + 5-stufiges WPROT + mkfs.exfat + Host-Verifikation (M14 Phase 2/3/6)
        v_gpt = tmp / "vars-a1278-gpt-mkfs.fd"
        b_gpt = tmp / "boot-a1278-gpt-mkfs.img"
        d_gpt = tmp / "disk-gpt-mkfs.raw"
        shutil.copy2(ovmf_vars_src, v_gpt)
        gpt_case_name = "a1278_gpt_mkfs (GPT-Write + WPROT + mkfs.exfat + sgdisk/fsck) -smp 2"
        if args.filter is None or args.filter.lower() in gpt_case_name.lower():
            shutil.copy2(img, b_gpt)
            prepare_gpt_test_disk(d_gpt)
        c_gpt = base_cmd(v_gpt, None, 2, kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-drive",
            f"id=sata0,file={d_gpt},format=raw,if=none",
            "-device",
            "ide-hd,drive=sata0,bus=ide.0",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
            "-drive",
            f"if=none,id=bootusb,format=raw,file={b_gpt}",
            "-device",
            "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
        ]
        gpt_cmds: list[tuple[str, list[str]]] = [
            ("gpt -p sata0", ["EFI-SYS", "Apple-APFS"]),
            ("gpt -v sata0", ["[GPT-VERIFY]", "status=OK"]),
            (
                "gpt sata0 -d 1 --yes-confirm-disk=sata0",
                ["[GPT-WPROT]", "write-protected"],
            ),
            (
                "gpt sata0 -n 0:0:+32M -t 0700 -c FerrumTest --yes-confirm-disk=sata0",
                ["[GPT-EDIT] OK sata0 p3:"],
            ),
            ("gpt -v sata0", ["[GPT-VERIFY]", "status=OK"]),
            (
                "mkfs.exfat -L X sata0p1 --yes-confirm-part=sata0p1",
                ["[MKFS] sata0p1 failed: read-only filesystem"],
            ),
            (
                "mkfs.exfat -L FerrumOS sata0p3 --yes-confirm-part=sata0p3",
                ["[MKFS] sata0p3 formatted as exFAT label='FerrumOS'"],
            ),
        ]
        cases.append(
            (
                gpt_case_name,
                c_gpt,
                ["[KERNEL]", "[USB]", "/boot/efi", *ring3_markers],
                max(args.timeout, 35.0),
                ["[PROC-ERR]"],
                gpt_cmds,
            )
        )

        # 8) A1278 SSD-Installer (`install.elf`) + Standalone-Boot direkt von Ziel-SSD ohne USB (M14 Phase 4/6)
        v_inst = tmp / "vars-a1278-install.fd"
        b_inst = tmp / "boot-a1278-install.img"
        d_ssd = tmp / "disk-install-ssd.raw"
        shutil.copy2(ovmf_vars_src, v_inst)
        install_case_name = "a1278_install_ssd (USB->SSD install.elf + Standalone-SSD-Boot) -smp 2"
        if args.filter is None or args.filter.lower() in install_case_name.lower():
            shutil.copy2(img, b_inst)
            with open(d_ssd, "wb") as f:
                f.truncate(1200 * 1024 * 1024)
        c_inst = base_cmd(v_inst, None, 2, kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-drive",
            f"id=sata0,file={d_ssd},format=raw,if=none",
            "-device",
            "ide-hd,drive=sata0,bus=ide.0",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
            "-drive",
            f"if=none,id=bootusb,format=raw,file={b_inst}",
            "-device",
            "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
        ]
        inst_cmds: list[tuple[str, list[str]]] = [
            (
                "install sata0 --yes-confirm-disk=sata0 --no-reboot",
                [
                    "[INSTALL] ESP /EFI/FerrumOS/ populated (8 utilities, install.elf excluded)",
                    "[INSTALL] Root partition 'FerrumOS' formatted (exFAT + POSIX skeleton)",
                    "[INSTALL] OK: FerrumOS installed to sata0",
                ],
            ),
        ]
        cases.append(
            (
                install_case_name,
                c_inst,
                ["[KERNEL]", "[USB]", "/boot/efi", *ring3_markers],
                max(args.timeout, 45.0),
                ["[PROC-ERR]"],
                inst_cmds,
            )
        )

        # 9) A1278 FGF-v1.0 1-Bit-CRC-Tamper-Negativtest (`[TD-45]` `#80`)
        v_fgf = tmp / "vars-a1278-fgf-tamper.fd"
        b_fgf = tmp / "boot-a1278-fgf-tamper.img"
        shutil.copy2(ovmf_vars_src, v_fgf)
        fgf_case_name = "a1278_fgf_crc_tamper (FGF-v1.0 1-Bit-CRC-Tamper -> Fallback boot.fgf) -smp 2"
        if args.filter is None or args.filter.lower() in fgf_case_name.lower():
            prepare_fgf_tampered_image(img, b_fgf)
        c_fgf = base_cmd(v_fgf, b_fgf, 2, kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
        ]
        fgf_required = [
            "[KERNEL]",
            "[FGF] loaded boot.fgf",
            "[SHELL] Ready on COM1",
        ]
        fgf_forbidden = [
            "[FGF] loaded jetbrains-mono.fgf",
            "[PROC-ERR]",
            "errors=0",
        ]
        fgf_cmds: list[tuple[str, list[str]]] = [
            (
                "fonts",
                [
                    "[FGF FONTS]",
                    "errors=2",
                    "jetbrains-mono.fgf",
                    "loaded=false",
                    "crc32=0x00000000",
                    "boot.fgf",
                    "loaded=true",
                ],
            ),
        ]
        cases.append(
            (
                fgf_case_name,
                c_fgf,
                fgf_required,
                args.timeout,
                fgf_forbidden,
                fgf_cmds,
            )
        )

        # 10/11) A1278 Multi-Image-USB-Stick (`#90`):
        #        p1 = Dummy-FAT32 (`FERRUMOS`, `/FERRUM.TXT`, ohne `/EFI/FERRUM/*.elf` / `BOOTX64.EFI`)
        #        p2 = aktuelles FerrumOS (`/boot/efi` muss exakt p2 per GUID+LBA wählen!)
        #        p3 = gemeinsame exFAT-Partition (`FERRUM-TEST` / `FERRUM-DATA`, `/mnt/data` rw)
        d_multi_s2 = tmp / "disk-multi-s2.img"
        d_multi_s1 = tmp / "disk-multi-s1.img"
        v_multi_s2 = tmp / "vars-a1278-multi-s2.fd"
        v_multi_s1 = tmp / "vars-a1278-multi-s1.fd"
        multi_s2_name = (
            "a1278_multi_image_usb (GPT p1=Dummy-ESP p2=FerrumOS p3=exFAT + drvkill storage + Persistenz) -smp 2"
        )
        multi_s1_name = (
            "a1278_multi_image_usb (GPT p1=Dummy-ESP p2=FerrumOS p3=exFAT) -smp 1"
        )
        p2_lba = 0
        need_multi_s2 = args.filter is None or args.filter.lower() in multi_s2_name.lower()
        need_multi_s1 = args.filter is None or args.filter.lower() in multi_s1_name.lower()
        if need_multi_s2:
            shutil.copy2(ovmf_vars_src, v_multi_s2)
            p2_lba = prepare_multi_image_usb_disk(img, d_multi_s2)
        if need_multi_s1:
            shutil.copy2(ovmf_vars_src, v_multi_s1)
            if d_multi_s2.is_file():
                shutil.copy2(d_multi_s2, d_multi_s1)
            else:
                p2_lba = prepare_multi_image_usb_disk(img, d_multi_s1)

        c_multi_s2 = base_cmd(v_multi_s2, None, 2, kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
            "-drive",
            f"if=none,id=bootusb,format=raw,file={d_multi_s2}",
            "-device",
            "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
        ]
        multi_required = [
            "[KERNEL]",
            f"[BOOTMOD] boot_part lba={p2_lba}",
            "[FS] /boot/efi -> usb0p2",
            "match=guid+lba",
            "[FS] /mnt/data -> usb0p3",
            *ring3_markers,
        ]
        multi_forbidden = [
            "[PROC-ERR]",
            "[SUPV-HALT]",
            "[FS] /boot/efi -> usb0p1",
        ]
        multi_s2_cmds: list[tuple[str, list[str]]] = [
            ("df", ["/boot/efi", "usb0p2", "fat32", "ro", "/mnt/data", "usb0p3", "exfat", "rw", "FERRUM-DATA"]),
            ("ls /boot/efi/EFI/FERRUM", ["coreutils.elf", "fsutils.elf"]),
            ("ps", ["[PS]"]),
            ("mem", ["[RING3 mem]"]),
            ("write /mnt/data/multi90.txt multi-persist-ok", ["[FS] wrote", "/mnt/data/multi90.txt"]),
            ("cat /mnt/data/multi90.txt", ["multi-persist-ok"]),
            ("drvkill storage", ["[SUPV-RESTART] storage-drv", "restarts=1"]),
            ("df", ["/boot/efi", "usb0p2", "/mnt/data", "usb0p3"]),
            ("ls /boot/efi/EFI/FERRUM", ["coreutils.elf"]),
            ("cat /mnt/data/multi90.txt", ["multi-persist-ok"]),
        ]
        cases.append(
            (
                multi_s2_name,
                c_multi_s2,
                multi_required,
                max(args.timeout, 25.0),
                multi_forbidden,
                multi_s2_cmds,
            )
        )

        c_multi_s1 = base_cmd(v_multi_s1, None, 1, kvm_args) + [
            "-smbios",
            "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
            "-device",
            "qemu-xhci,id=xhci",
            "-device",
            "usb-kbd,bus=xhci.0,port=1",
            "-drive",
            f"if=none,id=bootusb,format=raw,file={d_multi_s1}",
            "-device",
            "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
        ]
        cases.append(
            (
                multi_s1_name,
                c_multi_s1,
                multi_required,
                max(args.timeout, 25.0),
                multi_forbidden,
                [("df", ["/boot/efi", "usb0p2", "/mnt/data", "usb0p3"])],
            )
        )

        if args.filter is not None:
            flt = args.filter.lower()
            cases = [c for c in cases if flt in c[0].lower()]
            if not cases:
                print(f"Fehler: --filter '{args.filter}' traf keinen Smoke-Case.", file=sys.stderr)
                return 1

        failed = 0
        for name, cmd, markers, to_s, forbidden, interactive in cases:
            ok, msg = run_case(name, cmd, markers, to_s, forbidden, interactive)
            if ok and name == gpt_case_name:
                host_ok, host_msg = verify_gpt_and_exfat_host(d_gpt)
                ok = host_ok
                msg = f"{msg} | {host_msg}"
            elif ok and name == multi_s2_name:
                host_ok, host_msg = verify_gpt_and_exfat_host(d_multi_s2)
                if not host_ok:
                    ok = False
                    msg = f"{msg} | {host_msg}"
                else:
                    v_multi_rb = tmp / "vars-a1278-multi-rb.fd"
                    shutil.copy2(ovmf_vars_src, v_multi_rb)
                    c_multi_rb = base_cmd(v_multi_rb, None, 2, kvm_args) + [
                        "-smbios",
                        "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
                        "-device",
                        "qemu-xhci,id=xhci",
                        "-device",
                        "usb-kbd,bus=xhci.0,port=1",
                        "-drive",
                        f"if=none,id=bootusb,format=raw,file={d_multi_s2}",
                        "-device",
                        "usb-storage,bus=xhci.0,port=2,drive=bootusb,removable=on",
                    ]
                    rb_ok, rb_msg = run_case(
                        f"{name} [Reboot-Persistenz]",
                        c_multi_rb,
                        multi_required,
                        max(args.timeout, 25.0),
                        multi_forbidden,
                        [
                            ("df", ["/boot/efi", "usb0p2", "/mnt/data", "usb0p3"]),
                            ("cat /mnt/data/multi90.txt", ["multi-persist-ok"]),
                        ],
                    )
                    ok = rb_ok
                    msg = f"{msg} | {host_msg} | Reboot: {rb_msg}"
            elif ok and name == install_case_name:
                # Schritt 2: Direkt von der neu installierten SSD OHNE USB-Stick booten!
                v_ssd = tmp / "vars-a1278-ssd-boot.fd"
                shutil.copy2(ovmf_vars_src, v_ssd)
                c_ssd = base_cmd(v_ssd, d_ssd, 2, kvm_args) + [
                    "-smbios",
                    "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2",
                    "-device",
                    "qemu-xhci,id=xhci",
                    "-device",
                    "usb-kbd,bus=xhci.0,port=1",
                ]
                ssd_required = [
                    "[KERNEL]",
                    "/boot/efi",
                    "[PROC] discovered 8 utilities",
                    "[PROC] ring3 selftest OK",
                    "[SHELL] Ready on COM1",
                ]
                ssd_forbidden = [
                    "[PROC-ERR]",
                    "[PROC] discovered 9 utilities",
                    "install.elf verified",
                ]
                ssd_cmds: list[tuple[str, list[str]]] = [
                    ("utils", ["[UTILS] 8 Ring-3 Utility-ELFs", "coreutils", "fsutils"]),
                    ("ls /", ["boot", "bin", "etc", "root", "var", "mnt"]),
                    ("install", ["[ERR] Unknown command: 'install'"]),
                ]
                ssd_ok, ssd_msg = run_case(
                    f"{name} [SSD-Boot]",
                    c_ssd,
                    ssd_required,
                    max(args.timeout, 35.0),
                    ssd_forbidden,
                    ssd_cmds,
                )
                ok = ssd_ok
                msg = f"{msg} | SSD-Boot: {ssd_msg}"
            status = "PASS" if ok else "FAIL"
            print(f"[{status}] {name}: {msg}")
            results.append((name, ok, msg))
            if not ok:
                failed += 1

    print(f"\nErgebnis: {len(results) - failed}/{len(results)} Smoke-Cases bestanden.")
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
