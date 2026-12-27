#!/usr/bin/env python3
"""Erzeugt deterministische GPT-Test-Images (512 B oder 4096 B / 4Kn) für QEMU-M8-Tests.

Enthält ausschließlich synthetische Testpartitionen (niemals echte Host-/Mac-Volumes):
  p1: EFI System Partition ("EFI")
  p2: Apple APFS Dummy ("Macintosh HD") -> verifiziert den harten Schreibschutz!
  p3: FerrumOS Test ("FERRUM-TEST")     -> verifiziert sicheres Read/Write/Flush/Verify!
"""

import argparse
import os
import struct
import subprocess
import tempfile
import zlib

GUID_EFI_SYSTEM = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")
GUID_APPLE_APFS = bytes.fromhex("ef57347c0000aa11aa1100306543ecac")
GUID_FERRUM_TEST = bytes.fromhex("167819a4ad64164db3aaf80000000001")


def write_entry(buf: bytearray, idx: int, guid: bytes, first_lba: int, last_lba: int, name: str):
    off = idx * 128
    buf[off : off + 16] = guid
    buf[off + 16 : off + 32] = struct.pack("<IIQ", 0xF0000001 + idx, 0, idx + 1)
    struct.pack_into("<QQQ", buf, off + 32, first_lba, last_lba, 0)
    utf16 = name.encode("utf-16le")[:72]
    buf[off + 56 : off + 56 + len(utf16)] = utf16


def build_gpt_image(path: str, block_size: int, size_mib: int, label_prefix: str):
    total_blocks = (size_mib * 1024 * 1024) // block_size
    num_entries = 128
    entry_size = 128
    entries_len = num_entries * entry_size
    entry_blocks = (entries_len + block_size - 1) // block_size

    first_usable = 2 + entry_blocks
    backup_lba = total_blocks - 1
    backup_entry_lba = backup_lba - entry_blocks
    last_usable = backup_entry_lba - 1

    usable_span = last_usable - first_usable + 1
    p1_end = first_usable + max(4, usable_span // 4) - 1
    p2_start = p1_end + 1
    p2_end = p2_start + max(4, usable_span // 4) - 1
    p3_start = p2_end + 1
    p3_end = last_usable

    img = bytearray(total_blocks * block_size)

    # Protective MBR (LBA 0)
    struct.pack_into(
        "<BBBBBBBBII",
        img,
        446,
        0x00, 0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF,
        1, min(0xFFFFFFFF, total_blocks - 1),
    )
    img[510] = 0x55
    img[511] = 0xAA

    entries = bytearray(entries_len)
    write_entry(entries, 0, GUID_EFI_SYSTEM, first_usable, p1_end, f"{label_prefix}-EFI")
    write_entry(entries, 1, GUID_APPLE_APFS, p2_start, p2_end, "Macintosh HD")
    write_entry(entries, 2, GUID_FERRUM_TEST, p3_start, p3_end, "FERRUM-TEST")
    entries_crc = zlib.crc32(entries) & 0xFFFFFFFF

    # Entries primär & backup
    img[2 * block_size : 2 * block_size + entries_len] = entries
    b_off = backup_entry_lba * block_size
    img[b_off : b_off + entries_len] = entries

    # Partition 3 (FERRUM-TEST) als echtes exFAT-Filesystem formatieren (512 B oder 4096 B / 4Kn).
    p3_blocks = p3_end - p3_start + 1
    p3_bytes = p3_blocks * block_size
    p3_off = p3_start * block_size
    try:
        with tempfile.NamedTemporaryFile(suffix=".exfat", delete=False) as tf:
            ex_path = tf.name
            tf.truncate(p3_bytes)
        subprocess.run(
            [
                "mkfs.exfat",
                "-q",
                "-s",
                str(block_size),
                "-L",
                f"FERRUM-{label_prefix}"[:11],
                ex_path,
            ],
            check=True,
        )
        with open(ex_path, "rb") as rf:
            ex_data = rf.read()
        img[p3_off : p3_off + len(ex_data)] = ex_data
    except Exception:
        # Fallback ohne exfatprogs: erkennbares Test-Muster belassen
        magic = f"FERRUM-TEST-{label_prefix}-{block_size}B!".encode("ascii")
        img[p3_off : p3_off + len(magic)] = magic
    finally:
        if "ex_path" in locals() and os.path.exists(ex_path):
            os.unlink(ex_path)

    def write_hdr(my_lba: int, alt_lba: int, ent_lba: int):
        hdr = bytearray(92)
        hdr[0:8] = b"EFI PART"
        struct.pack_into("<III", hdr, 8, 0x00010000, 92, 0)
        struct.pack_into("<QQQQ", hdr, 24, my_lba, alt_lba, first_usable, last_usable)
        hdr[56:72] = struct.pack("<IIQ", 0xA4197816, block_size, size_mib)
        struct.pack_into("<QIII", hdr, 72, ent_lba, num_entries, entry_size, entries_crc)
        hcrc = zlib.crc32(hdr) & 0xFFFFFFFF
        struct.pack_into("<I", hdr, 16, hcrc)
        img[my_lba * block_size : my_lba * block_size + 92] = hdr

    write_hdr(1, backup_lba, 2)
    write_hdr(backup_lba, 1, backup_entry_lba)

    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(img)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("out_path")
    p.add_argument("--block-size", type=int, choices=[512, 4096], default=512)
    p.add_argument("--size-mib", type=int, default=16)
    p.add_argument("--label", default="QEMU")
    args = p.parse_args()
    build_gpt_image(args.out_path, args.block_size, args.size_mib, args.label)


if __name__ == "__main__":
    main()
