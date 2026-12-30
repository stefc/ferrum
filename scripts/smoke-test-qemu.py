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
            if any(bad in text for bad in bad_markers):
                return False, f"Fatal/forbidden marker detected:\n{tail_lines(text, 20)}"
            if all(m in text for m in boot_markers):
                boot_ok = True
                break
            if proc.poll() is not None:
                break
            time.sleep(0.05)
        if not boot_ok:
            text = pump_output()
            missing = [m for m in boot_markers if m not in text]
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
            cmd_deadline = time.monotonic() + 5.0
            cmd_ok = False
            while time.monotonic() < cmd_deadline:
                text = pump_output()
                segment = text[offset:]
                if any(bad in segment for bad in bad_markers):
                    return False, (
                        f"Fatal/forbidden marker during '{cmd_line}':\n{tail_lines(segment, 20)}"
                    )
                if "ferrum> " in segment and all(m in segment for m in expect_markers):
                    cmd_ok = True
                    break
                if proc.poll() is not None:
                    break
                time.sleep(0.03)
            if not cmd_ok:
                text = pump_output()
                segment = text[offset:]
                missing = [m for m in expect_markers if m not in segment]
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
            "[PROC] kbdutils.elf verified",
            "[PROC] procutils.elf verified",
            "[PROC] shellutils.elf verified",
            "[PROC] discovered 8 utilities",
            "[RING3 mem]",
            "[RING3 date]",
            "[PROC] ring3 selftest OK",
        ]

        interactive_ring3_cmds: list[tuple[str, list[str]]] = [
            ("version", ["FerrumOS v0.13.", "kernel.a1278", "BootInfo ABI v8"]),
            (
                "utils",
                [
                    "[UTILS] 8 Ring-3 Utility-ELFs",
                    "coreutils",
                    "cpuutils",
                    "fsutils",
                    "hudutils",
                    "hwutils",
                    "kbdutils",
                    "procutils",
                    "shellutils",
                ],
            ),
            ("help | head 5", ["FerrumOS Shell"]),
            ("tty", ["[TTY] Rex session server active"]),
            ("pwd", ["/"]),
            ("ls -l /boot/efi/EFI/FERRUM | grep hwutils | wc", ["     1"]),
            ("cat /boot/efi/FERRUM.TXT | tail 2", ["UserUtils: 8"]),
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
                ["Bootloader", "HUD/Atlas-Bake", "UI-Settled", "0,0 s"],
            ),
            (
                "bootchart --ascii",
                ["[BOO]", "Bootloader", "Kernel-Ready", "HUD/Atlas-Bake", "UI-Settled", "0,0 s"],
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
                    "[IPCBENCH]",
                    "ClockPage Seqlock read",
                    "Cold spawn->date->park",
                    "Warm rebirth->date->park",
                    "Ring-3 mem (RPC+Lease)",
                ],
            ),
            (
                "ipcbench",
                [
                    "[IPCBENCH]",
                    "ClockPage Seqlock read",
                    "Cold spawn->date->park",
                    "Warm rebirth->date->park",
                    "Ring-3 mem (RPC+Lease)",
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
                    "[IPCBENCH]",
                    "ClockPage Seqlock read",
                    "Cold spawn->date->park",
                    "Warm rebirth->date->park",
                    "Ring-3 mem (RPC+Lease)",
                ],
            ),
            ("version", ["FerrumOS v0.13.", "kernel.a1278"]),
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
        drvkill_cmds: list[tuple[str, list[str]]] = [
            ("drvkill usb", ["[SUPV-RESTART] usb-drv", "restarts=1"]),
            ("drvkill storage", ["[SUPV-RESTART] storage-drv", "restarts=1"]),
            ("drvkill vfs", ["[SUPV-RESTART] vfs-server", "restarts=1"]),
            ("drvkill audio", ["[SUPV-RESTART] audio-drv", "restarts=1"]),
            ("ls /boot/efi", ["EFI", "FERRUM"]),
            ("lsblk", ["SATA-AHCI", "USB-BOT", "EFI-SYS"]),
            ("usb", ["xHCI"]),
            ("ps", ["[PS]"]),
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

        failed = 0
        for name, cmd, markers, to_s, forbidden, interactive in cases:
            ok, msg = run_case(name, cmd, markers, to_s, forbidden, interactive)
            status = "PASS" if ok else "FAIL"
            print(f"[{status}] {name}: {msg}")
            results.append((name, ok, msg))
            if not ok:
                failed += 1

    print(f"\nErgebnis: {len(results) - failed}/{len(results)} Smoke-Cases bestanden.")
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
