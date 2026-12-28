#!/usr/bin/env python3
"""Automatisierte Headless-QEMU/OVMF-Smoke-Matrix für FerrumOS (`[TD-10]`, `[TD-15]`).

Prüft über `COM1` (mit GPT/FAT32-Image, ohne `vvfat`):
- `a1278`: AHCI + xHCI/EHCI + Dual-Partition FAT32/exFAT (`-smp 2` & `-smp 1` sowie High-RAM `-m 5G -smp 2` `ZoneNormal + AP1`)
- `a1502`: NVMe 512 B & 4Kn auf Root-Port Bus 04 (`-smp 2` & `-smp 1`)
- `a1181`: `-cpu core2duo` (TCG ohne KVM) + OHCI-Bulk (`-smp 2` & `-smp 1`)
"""

from __future__ import annotations

import argparse
import os
import shutil
import signal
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


def run_case(
    name: str,
    cmd: list[str],
    required_markers: list[str],
    timeout_s: float,
    forbidden_markers: list[str] | None = None,
) -> tuple[bool, str]:
    proc = subprocess.Popen(
        cmd,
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
    try:
        while time.monotonic() < deadline:
            try:
                data = os.read(fd, 8192)
                if data:
                    chunks.append(data)
            except BlockingIOError:
                pass
            text = b"".join(chunks).decode("latin1", errors="replace")
            if any(bad in text for bad in bad_markers):
                return False, f"Fatal/forbidden marker detected:\n{tail_lines(text, 20)}"
            if all(m in text for m in required_markers):
                return True, f"All markers matched ({len(required_markers)})"
            if proc.poll() is not None:
                break
            time.sleep(0.05)
        text = b"".join(chunks).decode("latin1", errors="replace")
        missing = [m for m in required_markers if m not in text]
        return False, f"Missing markers {missing} after {timeout_s:.1f}s:\n{tail_lines(text, 20)}"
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
            smp: int,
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
            "[RING3 mem]",
            "[RING3 date]",
            "[PROC] ring3 selftest OK",
        ]

        cases: list[tuple[str, list[str], list[str], float, list[str]]] = []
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
                )
            )
        else:
            print(
                f"[SKIP] a1278 (High-RAM 5G ZoneNormal + AP1 + Ring3) -smp 2 "
                f"(has_kvm={has_kvm}, MemAvailable={avail_mib} MiB < 6144 MiB)"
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
            cases.append((f"a1278 (AHCI+xHCI+EHCI+FAT32{'/exFAT' if exfat_ok else ''}+Ring3) -smp {smp}", c, markers, args.timeout, ["[PROC-ERR]"]))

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
                cases.append((f"a1502 (NVMe {bs}B Bus04 + Ring3) -smp {smp}", c, markers, args.timeout, ["[PROC-ERR]"]))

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
            cases.append((f"a1181 (core2duo TCG + OHCI + Ring3) -smp {smp}", c, markers, max(args.timeout, 35.0), ["[PROC-ERR]"]))

        failed = 0
        for name, cmd, markers, to_s, forbidden in cases:
            ok, msg = run_case(name, cmd, markers, to_s, forbidden)
            status = "PASS" if ok else "FAIL"
            print(f"[{status}] {name}: {msg}")
            results.append((name, ok, msg))
            if not ok:
                failed += 1

    print(f"\nErgebnis: {len(results) - failed}/{len(results)} Smoke-Cases bestanden.")
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
