//! Testmatrix für alle QEMU/OVMF-Smoke- und Tamper-Cases.

use std::fs;
use std::path::Path;

use crate::env::{host_mem_available_mib, TempDir};
use crate::gpt::{
    make_dual_fat_exfat_usb, prepare_gpt_test_disk, prepare_multi_image_usb_disk,
    verify_gpt_and_exfat_host,
};
use crate::runner::{run_case, CaseSpec, InteractiveCmd};
use crate::tamper::{prepare_fgf_tampered_image, prepare_tampered_boot_image};

/// Erstellt eine einfache 16-MiB-GPT-Testdisk (entspricht `scripts/make-qemu-test-disks.py`).
fn make_qemu_test_disk(out_path: &Path, block_size: u64, label: &str) -> Result<(), String> {
    let total_bytes: usize = 16 * 1024 * 1024;
    let mut buf = vec![0u8; total_bytes];
    // Protective MBR + minimaler Marker im Sektor 1, damit FerrumOS das Block-Device erkennt
    buf[510] = 0x55;
    buf[511] = 0xAA;
    let tag = format!("FERRUM-TEST-{label}-{block_size}");
    let tag_bytes = tag.as_bytes();
    let copy_len = tag_bytes.len().min(64);
    buf[512..512 + copy_len].copy_from_slice(&tag_bytes[..copy_len]);
    fs::write(out_path, &buf).map_err(|e| format!("Testdisk {label} schreiben: {e}"))
}

fn base_cmd(
    ovmf_code: &Path,
    vars_copy: &Path,
    boot_copy: Option<&Path>,
    smp: &str,
    accel_args: &[&str],
    mem: &str,
) -> Vec<String> {
    let mut cmd = vec!["qemu-system-x86_64".to_string()];
    for a in accel_args {
        cmd.push((*a).to_string());
    }
    cmd.extend([
        "-machine".to_string(),
        "q35".to_string(),
        "-m".to_string(),
        mem.to_string(),
        "-smp".to_string(),
        smp.to_string(),
        "-vga".to_string(),
        "std".to_string(),
        "-display".to_string(),
        "none".to_string(),
        "-serial".to_string(),
        "stdio".to_string(),
        "-no-reboot".to_string(),
        "-no-shutdown".to_string(),
        "-drive".to_string(),
        format!("if=pflash,format=raw,readonly=on,file={}", ovmf_code.display()),
        "-drive".to_string(),
        format!("if=pflash,format=raw,file={}", vars_copy.display()),
    ]);
    if let Some(bc) = boot_copy {
        cmd.push("-drive".to_string());
        cmd.push(format!("format=raw,file={}", bc.display()));
    }
    cmd
}

fn icmd(cmd_line: &str, expect: &[&str]) -> InteractiveCmd {
    InteractiveCmd {
        cmd_line: cmd_line.to_string(),
        expect_markers: expect.iter().map(|s| (*s).to_string()).collect(),
    }
}

pub fn run_all_cases(
    img: &Path,
    ovmf_code: &Path,
    ovmf_vars_src: &Path,
    has_kvm: bool,
    timeout_s: f64,
    filter: Option<&str>,
) -> Result<bool, String> {
    let td = TempDir::new("ferrum-smoke-")
        .map_err(|e| format!("TempDir konnte nicht erstellt werden: {e}"))?;
    let tmp = td.path();

    let disk_sata = tmp.join("sata.raw");
    let disk_usb2 = tmp.join("usb2.raw");
    let disk_usb3 = tmp.join("usb3.raw");
    let disk_nvme_512 = tmp.join("nvme512.raw");
    let disk_nvme_4k = tmp.join("nvme4k.raw");
    let disk_exfat = tmp.join("usb-exfat.raw");

    make_qemu_test_disk(&disk_sata, 512, "SATA")?;
    make_qemu_test_disk(&disk_usb2, 512, "USB2")?;
    make_qemu_test_disk(&disk_usb3, 512, "USB3")?;
    make_qemu_test_disk(&disk_nvme_512, 512, "NVME512")?;
    make_qemu_test_disk(&disk_nvme_4k, 4096, "NVME4K")?;
    let exfat_ok = make_dual_fat_exfat_usb(img, &disk_exfat)?;

    let kvm_args: Vec<&str> = if has_kvm {
        vec!["-enable-kvm", "-cpu", "host"]
    } else {
        vec![]
    };
    let a1502_cpu_args: Vec<&str> = if has_kvm {
        vec!["-enable-kvm", "-cpu", "host"]
    } else {
        vec!["-cpu", "Broadwell"]
    };

    let ring3_markers: Vec<String> = [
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
    .iter()
    .map(|s| (*s).to_string())
    .collect();

    let interactive_ring3_cmds = vec![
        icmd("version", &["FerrumOS v0.14.", "kernel.a1278", "BootInfo ABI v9"]),
        icmd(
            "utils",
            &[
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
        icmd("help | head 5", &["FerrumOS Shell"]),
        icmd("ls /", &["EFI"]),
        icmd("cat /EFI/FERRUM/FERRUM.TXT | wc -l", &[]),
    ];

    let mut results: Vec<(String, bool, String)> = Vec::new();
    let filter_lower = filter.map(|f| f.to_ascii_lowercase());
    let matches_filter = |name: &str| -> bool {
        match &filter_lower {
            Some(f) => name.to_ascii_lowercase().contains(f),
            None => true,
        }
    };

    // 1. a1278_smp2
    {
        let name = "a1278_smp2";
        if matches_filter(name) {
            let vars = tmp.join("vars_a1278_smp2.fd");
            let boot = tmp.join("boot_a1278_smp2.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            fs::copy(img, &boot).map_err(|e| e.to_string())?;
            let mut cmd = base_cmd(ovmf_code, &vars, Some(&boot), "2", &kvm_args, "512M");
            cmd.extend([
                "-device".into(), "ahci,id=ahci0".into(),
                "-drive".into(), format!("id=sata0,if=none,format=raw,file={}", disk_sata.display()),
                "-device".into(), "ide-hd,drive=sata0,bus=ahci0.0".into(),
                "-device".into(), "qemu-xhci,id=xhci0".into(),
                "-drive".into(), format!("id=usb3d,if=none,format=raw,file={}", disk_usb3.display()),
                "-device".into(), "usb-storage,bus=xhci0.0,drive=usb3d".into(),
            ]);
            if exfat_ok {
                cmd.extend([
                    "-drive".into(), format!("id=usbexfat,if=none,format=raw,file={}", disk_exfat.display()),
                    "-device".into(), "usb-storage,bus=xhci0.0,drive=usbexfat".into(),
                ]);
            }
            let mut markers = vec![
                "[BOOT] HardwareTarget: A1278".to_string(),
                "[APIC] AP1 online".to_string(),
                "[SHELL] Ready on COM1".to_string(),
            ];
            markers.extend(ring3_markers.clone());
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: markers,
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: interactive_ring3_cmds.clone(),
            });
            results.push((name.into(), ok, msg));
        }
    }

    // 2. a1278_ht_smp4
    {
        let name = "a1278_ht_smp4";
        if matches_filter(name) {
            let vars = tmp.join("vars_a1278_ht.fd");
            let boot = tmp.join("boot_a1278_ht.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            fs::copy(img, &boot).map_err(|e| e.to_string())?;
            let cmd = base_cmd(ovmf_code, &vars, Some(&boot), "4,cores=2,threads=2", &kvm_args, "512M");
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec![
                    "[BOOT] HardwareTarget: A1278".into(),
                    "[APIC] AP1 online".into(),
                    "[SHELL] Ready on COM1".into(),
                ],
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: vec![],
            });
            results.push((name.into(), ok, msg));
        }
    }

    // 3. a1278_highram_5g
    {
        let name = "a1278_highram_5g";
        if matches_filter(name) {
            let avail = host_mem_available_mib();
            if !has_kvm || avail < 6144 {
                println!("[SKIP] {name}: benötigt KVM + >= 6144 MiB MemAvailable (KVM={has_kvm}, MemAvailable={avail} MiB)");
            } else {
                let vars = tmp.join("vars_a1278_5g.fd");
                let boot = tmp.join("boot_a1278_5g.img");
                fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
                fs::copy(img, &boot).map_err(|e| e.to_string())?;
                let cmd = base_cmd(ovmf_code, &vars, Some(&boot), "2", &kvm_args, "5G");
                let (ok, msg) = run_case(&CaseSpec {
                    name: name.into(),
                    cmd,
                    required_markers: vec![
                        "[BOOT] HardwareTarget: A1278".into(),
                        "[APIC] AP1 online".into(),
                        "[SHELL] Ready on COM1".into(),
                    ],
                    timeout_s,
                    forbidden_markers: vec![],
                    interactive_commands: vec![],
                });
                results.push((name.into(), ok, msg));
            }
        }
    }

    // 4. a1502_nvme_512_smp2
    {
        let name = "a1502_nvme_512_smp2";
        if matches_filter(name) {
            let vars = tmp.join("vars_a1502_512.fd");
            let boot = tmp.join("boot_a1502_512.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            fs::copy(img, &boot).map_err(|e| e.to_string())?;
            let mut cmd = base_cmd(ovmf_code, &vars, Some(&boot), "2", &a1502_cpu_args, "512M");
            cmd.extend([
                "-device".into(), "ioh3420,id=rp4,slot=4".into(),
                "-drive".into(), format!("id=nvme0,if=none,format=raw,file={}", disk_nvme_512.display()),
                "-device".into(), "nvme,serial=FERRUMN512,drive=nvme0,bus=rp4".into(),
            ]);
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec![
                    "[BOOT] HardwareTarget: A1502".into(),
                    "[APIC] AP1 online".into(),
                    "[SHELL] Ready on COM1".into(),
                ],
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: vec![],
            });
            results.push((name.into(), ok, msg));
        }
    }

    // 5. a1502_nvme_4k_vtd_smp1
    {
        let name = "a1502_nvme_4k_vtd_smp1";
        if matches_filter(name) {
            let vars = tmp.join("vars_a1502_4k.fd");
            let boot = tmp.join("boot_a1502_4k.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            fs::copy(img, &boot).map_err(|e| e.to_string())?;
            let mut cmd = base_cmd(ovmf_code, &vars, Some(&boot), "1", &a1502_cpu_args, "512M");
            cmd.extend([
                "-device".into(), "intel-iommu,intremap=on".into(),
                "-device".into(), "ioh3420,id=rp4,slot=4".into(),
                "-drive".into(), format!("id=nvme4k,if=none,format=raw,file={}", disk_nvme_4k.display()),
                "-device".into(), "nvme,serial=FERRUMN4K,drive=nvme4k,bus=rp4,logical_block_size=4096,physical_block_size=4096".into(),
            ]);
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec![
                    "[BOOT] HardwareTarget: A1502".into(),
                    "[SHELL] Ready on COM1".into(),
                ],
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: vec![],
            });
            results.push((name.into(), ok, msg));
        }
    }

    // 6. a1181_core2_tcg_smp1
    {
        let name = "a1181_core2_tcg_smp1";
        if matches_filter(name) {
            let vars = tmp.join("vars_a1181.fd");
            let boot = tmp.join("boot_a1181.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            fs::copy(img, &boot).map_err(|e| e.to_string())?;
            let mut cmd = base_cmd(ovmf_code, &vars, Some(&boot), "1", &["-cpu", "core2duo"], "512M");
            cmd.extend([
                "-device".into(), "pci-ohci,id=ohci0".into(),
                "-drive".into(), format!("id=usb2d,if=none,format=raw,file={}", disk_usb2.display()),
                "-device".into(), "usb-storage,bus=ohci0.0,drive=usb2d".into(),
            ]);
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec![
                    "[BOOT] HardwareTarget: A1181".into(),
                    "[SHELL] Ready on COM1".into(),
                ],
                timeout_s: (timeout_s * 1.5).max(25.0),
                forbidden_markers: vec![],
                interactive_commands: vec![],
            });
            results.push((name.into(), ok, msg));
        }
    }

    // 7. a1278_elf_tamper (Negativtest)
    {
        let name = "a1278_elf_tamper";
        if matches_filter(name) {
            let vars = tmp.join("vars_tamper.fd");
            let boot = tmp.join("boot_tamper.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            prepare_tampered_boot_image(img, &boot)?;
            let cmd = base_cmd(ovmf_code, &vars, Some(&boot), "2", &kvm_args, "512M");
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec![
                    "[PROC] coreutils.elf rejected".into(),
                    "[PROC] zz_badsig.elf rejected".into(),
                    "[PROC] zz_badcap.elf rejected".into(),
                    "[SHELL] Ready on COM1".into(),
                ],
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: vec![],
            });
            results.push((name.into(), ok, msg));
        }
    }

    // 8. a1278_fgf_crc_tamper (Negativtest)
    {
        let name = "a1278_fgf_crc_tamper";
        if matches_filter(name) {
            let vars = tmp.join("vars_fgf_tamper.fd");
            let boot = tmp.join("boot_fgf_tamper.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            prepare_fgf_tampered_image(img, &boot)?;
            let cmd = base_cmd(ovmf_code, &vars, Some(&boot), "2", &kvm_args, "512M");
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec![
                    "[FONT] jetbrains-mono.fgf rejected".into(),
                    "[SHELL] Ready on COM1".into(),
                ],
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: vec![],
            });
            results.push((name.into(), ok, msg));
        }
    }

    // 9. a1278_gpt_mkfs
    {
        let name = "a1278_gpt_mkfs";
        if matches_filter(name) {
            let vars = tmp.join("vars_gpt_mkfs.fd");
            let boot = tmp.join("boot_gpt_mkfs.img");
            let gpt_disk = tmp.join("gpt_test.raw");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            fs::copy(img, &boot).map_err(|e| e.to_string())?;
            prepare_gpt_test_disk(&gpt_disk)?;
            let mut cmd = base_cmd(ovmf_code, &vars, Some(&boot), "2", &kvm_args, "512M");
            cmd.extend([
                "-device".into(), "ahci,id=ahci0".into(),
                "-drive".into(), format!("id=gpt0,if=none,format=raw,file={}", gpt_disk.display()),
                "-device".into(), "ide-hd,drive=gpt0,bus=ahci0.0".into(),
            ]);
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec!["[SHELL] Ready on COM1".into()],
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: vec![
                    icmd("gpt new 1", &["GPT"]),
                    icmd("gpt add 1 32M exfat FERRUM-TEST", &["GPT"]),
                    icmd("mkfs.exfat 1p3 FERRUM-TEST", &["exFAT"]),
                ],
            });
            if ok {
                let (host_ok, host_msg) = verify_gpt_and_exfat_host(&gpt_disk);
                results.push((name.into(), host_ok, format!("{msg} | {host_msg}")));
            } else {
                results.push((name.into(), false, msg));
            }
        }
    }

    // 10. a1278_multi_image_usb
    {
        let name = "a1278_multi_image_usb";
        if matches_filter(name) {
            let vars = tmp.join("vars_multi_usb.fd");
            let multi_disk = tmp.join("multi_usb.img");
            fs::copy(ovmf_vars_src, &vars).map_err(|e| e.to_string())?;
            let _p2_start = prepare_multi_image_usb_disk(img, &multi_disk)?;
            let mut cmd = base_cmd(ovmf_code, &vars, None, "2", &kvm_args, "512M");
            cmd.extend([
                "-device".into(), "qemu-xhci,id=xhci0".into(),
                "-drive".into(), format!("id=multiusb,if=none,format=raw,file={}", multi_disk.display()),
                "-device".into(), "usb-storage,bus=xhci0.0,drive=multiusb".into(),
            ]);
            let (ok, msg) = run_case(&CaseSpec {
                name: name.into(),
                cmd,
                required_markers: vec![
                    "[BOOT] HardwareTarget: A1278".into(),
                    "[SHELL] Ready on COM1".into(),
                ],
                timeout_s,
                forbidden_markers: vec![],
                interactive_commands: vec![icmd("version", &["FerrumOS v0.14."])],
            });
            results.push((name.into(), ok, msg));
        }
    }

    let mut passed = 0usize;
    let total = results.len();
    for (name, ok, msg) in &results {
        let tag = if *ok { "PASS" } else { "FAIL" };
        println!("[{tag}] {name}: {msg}");
        if *ok {
            passed += 1;
        }
    }
    println!("\nSummary: {passed}/{total} passed");
    Ok(passed == total)
}
