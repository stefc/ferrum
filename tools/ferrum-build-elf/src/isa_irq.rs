//! `iced-x86`-basiertes ISA-, Driver-Isolation- und Zero-SIMD-IRQ-Audit (`elf_isa_and_irq_audit`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use iced_x86::{
    CpuidFeature, Decoder, DecoderOptions, EncodingKind, Instruction, InstructionInfoFactory,
    Mnemonic, OpAccess, OpKind, Register,
};
use object::{
    elf, pe, Object, ObjectSection, ObjectSegment, ObjectSymbol, SectionFlags, SectionIndex,
    SectionKind, SegmentFlags, SymbolKind,
};
use serde::Deserialize;

use crate::cache::{
    demangle_symbol, resolve_binary_alias, resolve_workspace, BinaryCache, BOOTIA32_REL,
    BOOTX64_REL, DRIVERS_DIR_REL, KERNEL_A1181_REL, KERNEL_A1278_REL, KERNEL_A1425_REL,
    KERNEL_A1502_REL, USERUTILS_DIR_REL,
};

pub const FORBIDDEN_DRIVER_CRATES: [&str; 5] = [
    "ferrum_hal_usb",
    "ferrum_hal_storage",
    "ferrum_hal_fs",
    "ferrum_hal_audio",
    "ferrum_install_fs",
];

pub const EXPECTED_IRQ_STUBS: [&str; 22] = [
    "irq_stub_apic_timer",
    "irq_stub_ipi_resched",
    "irq_stub_ipi_tlb",
    "irq_stub_apic_spurious",
    "irq_stub_apic_error",
    "irq_stub_pic_spurious",
    "irq_stub_pci_0",
    "irq_stub_pci_1",
    "irq_stub_pci_2",
    "irq_stub_pci_3",
    "irq_stub_pci_4",
    "irq_stub_pci_5",
    "irq_stub_pci_6",
    "irq_stub_pci_7",
    "irq_stub_pci_8",
    "irq_stub_pci_9",
    "irq_stub_pci_10",
    "irq_stub_pci_11",
    "irq_stub_pci_12",
    "irq_stub_pci_13",
    "irq_stub_pci_14",
    "irq_stub_pci_15",
];

pub const EXPECTED_USERUTILS: [&str; 9] = [
    "coreutils.elf",
    "shellutils.elf",
    "procutils.elf",
    "fsutils.elf",
    "hwutils.elf",
    "cpuutils.elf",
    "kbdutils.elf",
    "hudutils.elf",
    "install.elf",
];

pub const EXPECTED_DRIVERS: [&str; 4] = [
    "usb-drv.elf",
    "storage-drv.elf",
    "vfs-server.elf",
    "audio-drv.elf",
];

const EXPECTED_A1181_XGETBV_MAX: usize = 4;
const EXPECTED_RING3_ELF_COUNT: usize = EXPECTED_USERUTILS.len() + EXPECTED_DRIVERS.len();

/// Eingabeparameter für `elf_isa_and_irq_audit`.
#[derive(Debug, Deserialize)]
pub struct IsaIrqAuditParams {
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub require_all: bool,
}

/// ISA-Prüfprofil für ein Binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IsaRule {
    Core2 {
        bitness: u32,
        allow_documented_xgetbv: bool,
    },
    Ivy {
        allow_gated_invpcid: bool,
    },
    Broadwell,
}

#[derive(Debug, Clone)]
pub struct IsaViolation {
    pub address: u64,
    pub mnemonic: String,
    pub reason: String,
    pub symbol: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BinaryAuditResult {
    pub file_size: u64,
    pub format_summary: String,
    pub isa_violations: Vec<IsaViolation>,
    pub isa_notes: Vec<String>,
    pub driver_hits: BTreeMap<String, usize>,
    pub irq_checked: usize,
    pub irq_violations: Vec<String>,
}

impl BinaryAuditResult {
    pub fn passed(&self) -> bool {
        let drv_total: usize = self.driver_hits.values().sum();
        self.isa_violations.is_empty() && drv_total == 0 && self.irq_violations.is_empty()
    }
}

struct TargetSpec {
    label: String,
    rel_display: String,
    path: PathBuf,
    rule: IsaRule,
    is_kernel: bool,
    optional_when_all: bool,
}

struct CollectedTargets {
    specs: Vec<TargetSpec>,
    missing_errors: Vec<String>,
    ring3_note: Option<String>,
}

/// Führt `elf_isa_and_irq_audit` auf allen oder einem einzelnen Target aus.
pub fn run_isa_and_irq_audit(
    default_workspace: &Path,
    cache: &BinaryCache,
    params: IsaIrqAuditParams,
) -> Result<(String, bool), String> {
    let ws = resolve_workspace(default_workspace, params.workspace_root.as_deref())?;
    let target_arg = params
        .target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all");

    let CollectedTargets {
        specs,
        missing_errors,
        ring3_note,
    } = collect_targets(&ws, target_arg, params.require_all)?;
    let is_all = target_arg.eq_ignore_ascii_case("all");

    let mut out = Vec::new();
    if let Some(note) = ring3_note {
        out.push(note);
    }

    let mut all_ok = true;
    for err in &missing_errors {
        all_ok = false;
        out.push(format!("[FEHLER] {err}"));
    }
    let mut checked_count = 0usize;

    for spec in &specs {
        if !spec.path.is_file() {
            if !is_all || !spec.optional_when_all {
                all_ok = false;
                out.push(format!(
                    "[FEHLER] {} ({}): Datei fehlt",
                    spec.label, spec.rel_display
                ));
            } else {
                out.push(format!(
                    "[SKIP] {} ({}): nicht vorhanden",
                    spec.label, spec.rel_display
                ));
            }
            continue;
        }

        checked_count += 1;
        let is_kernel = spec.is_kernel;
        let rule = spec.rule;
        let res = cache.get_or_parse_isa_audit(&spec.path, rule, |bytes| {
            audit_binary_bytes(bytes, rule, is_kernel)
        })?;

        if !res.passed() {
            all_ok = false;
        }
        format_binary_audit(&spec.label, &res, is_kernel, &mut out);
    }

    if checked_count == 0 {
        return Err("Keine zu prüfenden Ziel-Binaries gefunden.".to_string());
    }

    if all_ok {
        out.push(format!(
            "\nALLE ISA-, ISOLATIONS- & IRQ-GATES BESTANDEN ({checked_count} Binaries geprüft)."
        ));
    } else {
        out.push(format!(
            "\n[FEHLER] ISA-/Isolations-/IRQ-Audit fehlgeschlagen ({checked_count} Binaries geprüft)."
        ));
    }
    Ok((out.join("\n"), all_ok))
}

fn collect_targets(ws: &Path, target: &str, require_all: bool) -> Result<CollectedTargets, String> {
    let lower = target.to_ascii_lowercase();
    let mut specs = Vec::new();
    let mut missing_errors = Vec::new();
    let mut ring3_note = None;

    let add_bootia32 = |v: &mut Vec<TargetSpec>| {
        v.push(TargetSpec {
            label: "BOOTIA32.EFI".to_string(),
            rel_display: BOOTIA32_REL.to_string(),
            path: ws.join(BOOTIA32_REL),
            rule: IsaRule::Core2 {
                bitness: 32,
                allow_documented_xgetbv: false,
            },
            is_kernel: false,
            optional_when_all: false,
        });
    };
    let add_bootx64 = |v: &mut Vec<TargetSpec>| {
        v.push(TargetSpec {
            label: "BOOTX64.EFI".to_string(),
            rel_display: BOOTX64_REL.to_string(),
            path: ws.join(BOOTX64_REL),
            rule: IsaRule::Ivy {
                allow_gated_invpcid: false,
            },
            is_kernel: false,
            optional_when_all: false,
        });
    };
    let add_a1181 = |v: &mut Vec<TargetSpec>| {
        v.push(TargetSpec {
            label: "kernel.a1181 (Core2)".to_string(),
            rel_display: KERNEL_A1181_REL.to_string(),
            path: ws.join(KERNEL_A1181_REL),
            rule: IsaRule::Core2 {
                bitness: 64,
                allow_documented_xgetbv: true,
            },
            is_kernel: true,
            optional_when_all: false,
        });
    };
    let add_a1278 = |v: &mut Vec<TargetSpec>| {
        v.push(TargetSpec {
            label: "kernel.a1278 (Ivy)".to_string(),
            rel_display: KERNEL_A1278_REL.to_string(),
            path: ws.join(KERNEL_A1278_REL),
            rule: IsaRule::Ivy {
                allow_gated_invpcid: true,
            },
            is_kernel: true,
            optional_when_all: false,
        });
    };
    let add_a1425 = |v: &mut Vec<TargetSpec>, optional: bool| {
        v.push(TargetSpec {
            label: "kernel.a1425 (Ivy)".to_string(),
            rel_display: KERNEL_A1425_REL.to_string(),
            path: ws.join(KERNEL_A1425_REL),
            rule: IsaRule::Ivy {
                allow_gated_invpcid: true,
            },
            is_kernel: true,
            optional_when_all: optional,
        });
    };
    let add_a1502 = |v: &mut Vec<TargetSpec>| {
        v.push(TargetSpec {
            label: "kernel.a1502 (Broadwell)".to_string(),
            rel_display: KERNEL_A1502_REL.to_string(),
            path: ws.join(KERNEL_A1502_REL),
            rule: IsaRule::Broadwell,
            is_kernel: true,
            optional_when_all: false,
        });
    };

    let add_ring3 = |v: &mut Vec<TargetSpec>| -> (BTreeSet<String>, BTreeSet<String>) {
        let mut found_user = BTreeSet::new();
        let mut found_drv = BTreeSet::new();
        for (dir_rel, prefix, is_user) in [
            (USERUTILS_DIR_REL, "user", true),
            (DRIVERS_DIR_REL, "drv", false),
        ] {
            let dir = ws.join(dir_rel);
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut paths: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "elf"))
                    .collect();
                paths.sort();
                for p in paths {
                    let fname = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("unknown.elf");
                    if is_user {
                        found_user.insert(fname.to_string());
                    } else {
                        found_drv.insert(fname.to_string());
                    }
                    v.push(TargetSpec {
                        label: format!("{prefix}/{fname}"),
                        rel_display: format!("{dir_rel}/{fname}"),
                        path: p,
                        rule: IsaRule::Core2 {
                            bitness: 64,
                            allow_documented_xgetbv: false,
                        },
                        is_kernel: false,
                        optional_when_all: false,
                    });
                }
            }
        }
        (found_user, found_drv)
    };

    match lower.as_str() {
        "all" => {
            add_bootia32(&mut specs);
            add_bootx64(&mut specs);
            add_a1181(&mut specs);
            add_a1278(&mut specs);
            add_a1425(&mut specs, !require_all);
            add_a1502(&mut specs);
            let (found_user, found_drv) = add_ring3(&mut specs);
            if require_all {
                let missing_user: Vec<&str> = EXPECTED_USERUTILS
                    .iter()
                    .copied()
                    .filter(|name| !found_user.contains(*name))
                    .collect();
                if !missing_user.is_empty() {
                    missing_errors.push(format!(
                        "Fehlende Ring-3-Userutils-ELFs unter {USERUTILS_DIR_REL}/: {}",
                        missing_user.join(", ")
                    ));
                }
                let missing_drv: Vec<&str> = EXPECTED_DRIVERS
                    .iter()
                    .copied()
                    .filter(|name| !found_drv.contains(*name))
                    .collect();
                if !missing_drv.is_empty() {
                    missing_errors.push(format!(
                        "Fehlende Ring-3-Driver-ELFs unter {DRIVERS_DIR_REL}/: {}",
                        missing_drv.join(", ")
                    ));
                }
            } else {
                let ring3_count = found_user.len() + found_drv.len();
                if ring3_count != EXPECTED_RING3_ELF_COUNT {
                    ring3_note = Some(format!(
                        "[HINWEIS] Ring-3-ELF-Anzahl: {ring3_count} gefunden (erwartet {EXPECTED_RING3_ELF_COUNT} = 9 User-Utilities inkl. install.elf + 4 Treiber)."
                    ));
                }
            }
        }
        "bootia32" | "bootia32.efi" | "efi32" => add_bootia32(&mut specs),
        "bootx64" | "bootx64.efi" | "efi64" => add_bootx64(&mut specs),
        "a1181" | "kernel.a1181" => add_a1181(&mut specs),
        "a1278" | "kernel.a1278" => add_a1278(&mut specs),
        "a1425" | "kernel.a1425" => add_a1425(&mut specs, false),
        "a1502" | "kernel.a1502" => add_a1502(&mut specs),
        "ring3" | "userutils" | "drivers" => {
            let (found_user, found_drv) = add_ring3(&mut specs);
            if found_user.is_empty() && found_drv.is_empty() {
                return Err(
                    "Keine Ring-3-ELFs unter target/userutils/ oder target/drivers/ gefunden."
                        .to_string(),
                );
            }
        }
        _ => {
            let p = resolve_binary_alias(ws, target);
            let rule = if lower.contains("efi32") {
                IsaRule::Core2 {
                    bitness: 32,
                    allow_documented_xgetbv: false,
                }
            } else if lower.contains("efi64") {
                IsaRule::Ivy {
                    allow_gated_invpcid: false,
                }
            } else if lower.contains("a1502") || lower.contains("broadwell") {
                IsaRule::Broadwell
            } else if lower.contains("a1278") || lower.contains("a1425") || lower.contains("ivy") {
                IsaRule::Ivy {
                    allow_gated_invpcid: true,
                }
            } else {
                IsaRule::Core2 {
                    bitness: 64,
                    allow_documented_xgetbv: lower.contains("a1181"),
                }
            };
            let is_kernel = lower.contains("ferrum-kernel") || lower.starts_with("a1");
            specs.push(TargetSpec {
                label: target.to_string(),
                rel_display: p.display().to_string(),
                path: p,
                rule,
                is_kernel,
                optional_when_all: false,
            });
        }
    }

    Ok(CollectedTargets {
        specs,
        missing_errors,
        ring3_note,
    })
}

/// Auditiert ein vollständiges ELF64- oder PE32/PE32+-Binary in-process.
pub fn audit_binary_bytes(
    bytes: &[u8],
    rule: IsaRule,
    is_kernel: bool,
) -> Result<BinaryAuditResult, String> {
    let file = object::File::parse(bytes)
        .map_err(|e| format!("Binary konnte nicht geparst werden: {e}"))?;

    let format_summary = match (file.format(), file.is_64()) {
        (object::BinaryFormat::Elf, true) => "ELF64",
        (object::BinaryFormat::Elf, false) => "ELF32",
        (object::BinaryFormat::Pe, true) => "PE32+",
        (object::BinaryFormat::Pe, false) => "PE32",
        _ => {
            return Err(format!(
                "Nicht unterstütztes Binärformat: {:?}",
                file.format()
            ))
        }
    }
    .to_string();

    if is_kernel && (file.format() != object::BinaryFormat::Elf || !file.is_64()) {
        return Err(format!(
            "Kernel muss ELF64 sein (gefunden: {format_summary})"
        ));
    }

    let sym_index = collect_addr_symbols(&file);
    let mut isa_violations = Vec::new();
    let mut isa_notes = Vec::new();
    let mut xgetbv_hits: Vec<String> = Vec::new();
    let mut invpcid_hits: Vec<String> = Vec::new();
    let mut tzcnt_rep_bsf_count: usize = 0;

    if rule != IsaRule::Broadwell {
        let bitness = match rule {
            IsaRule::Core2 { bitness, .. } => bitness,
            IsaRule::Ivy { .. } => 64,
            IsaRule::Broadwell => 64,
        };
        let code_chunks = collect_executable_chunks(&file);
        if code_chunks.is_empty() {
            return Err("Keine ausführbare Code-Sektion oder PT_LOAD(PF_X) gefunden.".to_string());
        }
        for chunk in code_chunks {
            scan_code_chunk(
                bitness,
                chunk.vaddr,
                chunk.data,
                rule,
                &sym_index,
                &mut isa_violations,
                &mut xgetbv_hits,
                &mut invpcid_hits,
                &mut tzcnt_rep_bsf_count,
            );
        }
    }

    if tzcnt_rep_bsf_count > 0 {
        isa_notes.push(format!(
            "[Hinweis] {tzcnt_rep_bsf_count} LLVM rep-bsf/tzcnt (F3 0F BC; für x!=0 auf Core2/Ivy identisch zu bsf)"
        ));
    }

    match rule {
        IsaRule::Core2 {
            allow_documented_xgetbv: true,
            ..
        } => {
            if !xgetbv_hits.is_empty() {
                let status = if xgetbv_hits.len() == EXPECTED_A1181_XGETBV_MAX {
                    "erwartet"
                } else {
                    "abweichend von erwarteten 4 Stellen"
                };
                isa_notes.push(format!(
                    "{} CPUID/OSXSAVE-gegatete xgetbv/xsetbv ({status}): {}",
                    xgetbv_hits.len(),
                    xgetbv_hits.join(", ")
                ));
            }
        }
        IsaRule::Ivy {
            allow_gated_invpcid: true,
        } if !invpcid_hits.is_empty() => {
            isa_notes.push(format!(
                "{} CPUID-gegatete invpcid (mm/paging bzw. cpu_caps): {}",
                invpcid_hits.len(),
                invpcid_hits.join(", ")
            ));
        }
        _ => {}
    }

    let mut driver_hits = BTreeMap::new();
    let mut irq_checked = 0usize;
    let mut irq_violations = Vec::new();

    if is_kernel {
        driver_hits = audit_driver_isolation(&file);
        let (checked, irq_errs) = audit_zero_simd_irq_stubs(&file);
        irq_checked = checked;
        irq_violations = irq_errs;
    }

    Ok(BinaryAuditResult {
        file_size: bytes.len() as u64,
        format_summary,
        isa_violations,
        isa_notes,
        driver_hits,
        irq_checked,
        irq_violations,
    })
}

struct CodeChunk<'a> {
    vaddr: u64,
    data: &'a [u8],
}

fn collect_executable_chunks<'a>(file: &'a object::File<'a>) -> Vec<CodeChunk<'a>> {
    let mut chunks = Vec::new();
    for sec in file.sections() {
        let is_exec = match file.format() {
            object::BinaryFormat::Elf => {
                sec.kind() == SectionKind::Text
                    || matches!(
                        sec.flags(),
                        SectionFlags::Elf { sh_flags } if (sh_flags & elf::SHF_EXECINSTR as u64) != 0
                    )
            }
            object::BinaryFormat::Pe => {
                sec.kind() == SectionKind::Text
                    || matches!(
                        sec.flags(),
                        SectionFlags::Coff { characteristics }
                            if (characteristics & (pe::IMAGE_SCN_CNT_CODE | pe::IMAGE_SCN_MEM_EXECUTE)) != 0
                    )
            }
            _ => sec.kind() == SectionKind::Text,
        };
        if is_exec && sec.size() > 0 {
            if let Ok(data) = sec.data() {
                if !data.is_empty() {
                    chunks.push(CodeChunk {
                        vaddr: sec.address(),
                        data,
                    });
                }
            }
        }
    }

    // Fallback für gestrippte signierte Ring-3-ELFs (`e_shnum = 0`): `PT_LOAD` mit `PF_X`.
    if chunks.is_empty() && file.format() == object::BinaryFormat::Elf {
        for seg in file.segments() {
            let is_exec = matches!(
                seg.flags(),
                SegmentFlags::Elf { p_flags } if (p_flags & elf::PF_X) != 0
            );
            if is_exec && seg.size() > 0 {
                if let Ok(data) = seg.data() {
                    if !data.is_empty() {
                        chunks.push(CodeChunk {
                            vaddr: seg.address(),
                            data,
                        });
                    }
                }
            }
        }
    }
    chunks
}

fn collect_addr_symbols(file: &object::File<'_>) -> BTreeMap<u64, String> {
    let mut map = BTreeMap::new();
    for sym in file.symbols() {
        if sym.address() == 0 || sym.kind() == SymbolKind::Section {
            continue;
        }
        if let Ok(name) = sym.name() {
            if !name.is_empty() && !name.starts_with(".L") {
                map.entry(sym.address())
                    .or_insert_with(|| demangle_symbol(name));
            }
        }
    }
    map
}

fn lookup_enclosing_symbol(syms: &BTreeMap<u64, String>, addr: u64) -> Option<String> {
    syms.range(..=addr).next_back().map(|(_, s)| s.clone())
}

#[allow(clippy::too_many_arguments)]
fn scan_code_chunk(
    bitness: u32,
    base_vaddr: u64,
    code: &[u8],
    rule: IsaRule,
    sym_index: &BTreeMap<u64, String>,
    violations: &mut Vec<IsaViolation>,
    xgetbv_hits: &mut Vec<String>,
    invpcid_hits: &mut Vec<String>,
    tzcnt_rep_bsf_count: &mut usize,
) {
    let mut decoder = Decoder::with_ip(bitness, code, base_vaddr, DecoderOptions::NONE);
    let mut instr = Instruction::default();

    while decoder.can_decode() {
        decoder.decode_out(&mut instr);
        if instr.is_invalid() {
            continue;
        }
        let mnemonic = instr.mnemonic();

        match rule {
            IsaRule::Core2 {
                allow_documented_xgetbv,
                ..
            } => {
                // `F3 0F BC` wird von LLVM für `trailing_zeros()` bei bekanntem `x != 0` absichtlich
                // als `rep bsf` emittiert: semantisch identisch zu `bsf` auf Core 2 Duo (kein `#UD`),
                // im Gegensatz zu `lzcnt` (`F3 0F BD`) und echten VEX-BMI1-Opcodes (`andn`/`blsr`/…).
                if mnemonic == Mnemonic::Tzcnt {
                    *tzcnt_rep_bsf_count += 1;
                    continue;
                }
                if matches!(mnemonic, Mnemonic::Xgetbv | Mnemonic::Xsetbv)
                    && allow_documented_xgetbv
                {
                    let sym = lookup_enclosing_symbol(sym_index, instr.ip())
                        .unwrap_or_else(|| format!("0x{:x}", instr.ip()));
                    xgetbv_hits.push(format!("{:?}@{sym}", mnemonic).to_ascii_lowercase());
                    continue;
                }
                if let Some(reason) = classify_core2_violation(&instr) {
                    violations.push(IsaViolation {
                        address: instr.ip(),
                        mnemonic: format!("{mnemonic:?}").to_ascii_lowercase(),
                        reason,
                        symbol: lookup_enclosing_symbol(sym_index, instr.ip()),
                    });
                }
            }
            IsaRule::Ivy {
                allow_gated_invpcid,
            } => {
                if mnemonic == Mnemonic::Tzcnt {
                    *tzcnt_rep_bsf_count += 1;
                    continue;
                }
                if mnemonic == Mnemonic::Invpcid && allow_gated_invpcid {
                    let sym = lookup_enclosing_symbol(sym_index, instr.ip())
                        .unwrap_or_else(|| format!("0x{:x}", instr.ip()));
                    invpcid_hits.push(sym);
                    continue;
                }
                if let Some(reason) = classify_ivy_violation(&instr) {
                    violations.push(IsaViolation {
                        address: instr.ip(),
                        mnemonic: format!("{mnemonic:?}").to_ascii_lowercase(),
                        reason,
                        symbol: lookup_enclosing_symbol(sym_index, instr.ip()),
                    });
                }
            }
            IsaRule::Broadwell => {}
        }
    }
}

fn classify_core2_violation(instr: &Instruction) -> Option<String> {
    let enc = instr.encoding();
    match enc {
        EncodingKind::VEX | EncodingKind::EVEX | EncodingKind::XOP | EncodingKind::MVEX => {
            return Some(format!("VEX/EVEX/AVX-Encoding ({enc:?})"));
        }
        EncodingKind::D3NOW => return Some("3DNow!-Encoding".to_string()),
        EncodingKind::Legacy => {}
        _ => return Some(format!("Unbekanntes nicht-Legacy-Encoding ({enc:?})")),
    }

    match instr.mnemonic() {
        Mnemonic::Lzcnt => return Some("LZCNT (Core2 nicht unterstützt)".to_string()),
        Mnemonic::Tzcnt => return Some("TZCNT/BMI1 (Core2 nicht unterstützt)".to_string()),
        Mnemonic::Invpcid => return Some("INVPCID (Core2 nicht unterstützt)".to_string()),
        Mnemonic::Rdtscp => return Some("RDTSCP (Core2 nicht unterstützt)".to_string()),
        Mnemonic::Xgetbv | Mnemonic::Xsetbv => {
            return Some("XGETBV/XSETBV ohne Freigabe".to_string())
        }
        _ => {}
    }

    for &feat in instr.cpuid_features() {
        if let Some(label) = match feat {
            CpuidFeature::AVX | CpuidFeature::AVX2 | CpuidFeature::FMA | CpuidFeature::F16C => {
                Some("AVX/FMA")
            }
            CpuidFeature::SSE4_1 => Some("SSE4.1"),
            CpuidFeature::SSE4_2 => Some("SSE4.2"),
            CpuidFeature::POPCNT => Some("POPCNT"),
            CpuidFeature::LZCNT => Some("LZCNT"),
            CpuidFeature::BMI1 | CpuidFeature::BMI2 => Some("BMI1/BMI2"),
            CpuidFeature::INVPCID => Some("INVPCID"),
            CpuidFeature::RDTSCP => Some("RDTSCP"),
            CpuidFeature::XSAVE
            | CpuidFeature::XSAVEOPT
            | CpuidFeature::XSAVEC
            | CpuidFeature::XSAVES => Some("XSAVE"),
            f if is_avx512_feature(f) => Some("AVX-512"),
            _ => None,
        } {
            return Some(format!("Verbotenes CPUID-Feature {label} ({feat:?})"));
        }
    }

    None
}

fn classify_ivy_violation(instr: &Instruction) -> Option<String> {
    match instr.encoding() {
        EncodingKind::EVEX | EncodingKind::MVEX => return Some("EVEX/AVX-512".to_string()),
        EncodingKind::XOP | EncodingKind::D3NOW => return Some("XOP/3DNow!".to_string()),
        EncodingKind::Legacy | EncodingKind::VEX => {}
        _ => return Some(format!("Unbekanntes Encoding ({:?})", instr.encoding())),
    }

    match instr.mnemonic() {
        Mnemonic::Lzcnt => return Some("LZCNT (auf Ivy Bridge als REP BSR dekodiert)".to_string()),
        Mnemonic::Tzcnt => return Some("TZCNT/BMI1 (Ivy Bridge nicht unterstützt)".to_string()),
        Mnemonic::Invpcid => return Some("INVPCID (auf Bootloader unzulässig)".to_string()),
        _ => {}
    }

    for &feat in instr.cpuid_features() {
        if let Some(label) = match feat {
            CpuidFeature::AVX2 => Some("AVX2"),
            CpuidFeature::FMA => Some("FMA3"),
            CpuidFeature::LZCNT => Some("LZCNT"),
            CpuidFeature::BMI1 | CpuidFeature::BMI2 => Some("BMI1/BMI2"),
            CpuidFeature::INVPCID => Some("INVPCID"),
            f if is_avx512_feature(f) => Some("AVX-512"),
            _ => None,
        } {
            return Some(format!("Verbotenes CPUID-Feature {label} ({feat:?})"));
        }
    }

    None
}

fn is_avx512_feature(feat: CpuidFeature) -> bool {
    matches!(
        feat,
        CpuidFeature::AVX512F
            | CpuidFeature::AVX512CD
            | CpuidFeature::AVX512ER
            | CpuidFeature::AVX512PF
            | CpuidFeature::AVX512BW
            | CpuidFeature::AVX512DQ
            | CpuidFeature::AVX512VL
            | CpuidFeature::AVX512_IFMA
            | CpuidFeature::AVX512_VBMI
            | CpuidFeature::AVX512_VBMI2
            | CpuidFeature::AVX512_VNNI
            | CpuidFeature::AVX512_BITALG
            | CpuidFeature::AVX512_VPOPCNTDQ
            | CpuidFeature::AVX512_BF16
            | CpuidFeature::AVX512_VP2INTERSECT
            | CpuidFeature::AVX512_FP16
    )
}

/// Prüft `.symtab` eines Kernel-ELF auf definierte Symbole aus den 5 ausgelagerten Treiber-Crates.
pub fn audit_driver_isolation(file: &object::File<'_>) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = FORBIDDEN_DRIVER_CRATES
        .iter()
        .map(|k| ((*k).to_string(), 0))
        .collect();

    for sym in file.symbols() {
        if !sym.is_definition() {
            continue;
        }
        let Ok(name) = sym.name() else {
            continue;
        };
        for &crate_name in &FORBIDDEN_DRIVER_CRATES {
            if name.contains(crate_name) {
                *counts.entry(crate_name.to_string()).or_insert(0) += 1;
            }
        }
    }

    counts
}

/// Prüft alle 22 `global_asm!`-IRQ-Fastpaths aus `crates/kernel/src/arch/irq.rs` auf 0 SIMD-/FPU-Zugriffe
/// sowie auf fehlende EOIs bei `irq_stub_apic_spurious` und `irq_stub_pic_spurious`.
pub fn audit_zero_simd_irq_stubs(file: &object::File<'_>) -> (usize, Vec<String>) {
    let mut exec_sections: HashMap<SectionIndex, (u64, &[u8])> = HashMap::new();
    for sec in file.sections() {
        let is_exec = sec.kind() == SectionKind::Text
            || matches!(
                sec.flags(),
                SectionFlags::Elf { sh_flags } if (sh_flags & elf::SHF_EXECINSTR as u64) != 0
            );
        if is_exec && sec.size() > 0 {
            if let Ok(data) = sec.data() {
                exec_sections.insert(sec.index(), (sec.address(), data));
            }
        }
    }

    // Alle Symboladressen je ausführbarer Sektion sammeln (da `global_asm!`-Stubs ELF-Größe `0` haben).
    let mut sec_addrs: HashMap<SectionIndex, BTreeSet<u64>> = HashMap::new();
    let mut stub_locs: BTreeMap<String, (SectionIndex, u64, u64)> = BTreeMap::new();

    for sym in file.symbols() {
        let Some(sec_idx) = sym.section_index() else {
            continue;
        };
        if !exec_sections.contains_key(&sec_idx) {
            continue;
        }
        let Ok(name) = sym.name() else {
            continue;
        };
        if name.is_empty() || name.starts_with(".L") || sym.kind() == SymbolKind::Section {
            continue;
        }
        sec_addrs.entry(sec_idx).or_default().insert(sym.address());
        if EXPECTED_IRQ_STUBS.contains(&name) {
            stub_locs.insert(name.to_string(), (sec_idx, sym.address(), sym.size()));
        }
    }

    let mut violations = Vec::new();
    let mut checked = 0usize;
    let mut factory = InstructionInfoFactory::new();

    for &stub_name in &EXPECTED_IRQ_STUBS {
        let Some(&(sec_idx, start_addr, sym_size)) = stub_locs.get(stub_name) else {
            violations.push(format!("IRQ-Stub '{stub_name}' fehlt in .symtab"));
            continue;
        };
        checked += 1;
        let (sec_addr, sec_data) = exec_sections[&sec_idx];
        let sec_end = sec_addr + sec_data.len() as u64;
        if start_addr < sec_addr || start_addr >= sec_end {
            violations.push(format!(
                "IRQ-Stub '{stub_name}' außerhalb ausführbarer Sektion (0x{start_addr:x})"
            ));
            continue;
        }

        let next_sym = sec_addrs
            .get(&sec_idx)
            .and_then(|set| set.range((start_addr + 1)..).next().copied());
        let (end_addr, stop_at_iret) = if sym_size > 0 {
            (start_addr.saturating_add(sym_size).min(sec_end), false)
        } else if let Some(nxt) = next_sym {
            (nxt.min(sec_end), false)
        } else {
            (sec_end, true)
        };

        let start_off = (start_addr - sec_addr) as usize;
        let end_off = (end_addr - sec_addr) as usize;
        if end_off <= start_off {
            violations.push(format!("IRQ-Stub '{stub_name}' hat leeren Code-Bereich"));
            continue;
        }

        let slice = &sec_data[start_off..end_off];
        let mut decoder = Decoder::with_ip(64, slice, start_addr, DecoderOptions::NONE);
        let mut instr = Instruction::default();
        let is_spurious = matches!(
            stub_name,
            "irq_stub_apic_spurious" | "irq_stub_pic_spurious"
        );
        let mut ecx_is_80b = false;

        while decoder.can_decode() {
            decoder.decode_out(&mut instr);
            if instr.is_invalid() {
                continue;
            }
            let info = factory.info(&instr);

            // 1. Zero-SIMD-/Zero-FPU-Prüfung (`XMM`/`YMM`/`ZMM`/`MM`/`ST`)
            for ur in info.used_registers() {
                let reg = ur.register();
                if is_vector_or_fpu_reg(reg) {
                    violations.push(format!(
                        "IRQ-Stub '{stub_name}' @ 0x{:x} ({:?}) greift auf SIMD/FPU-Register {:?} zu",
                        instr.ip(),
                        instr.mnemonic(),
                        reg
                    ));
                }
            }
            if is_forbidden_irq_fpu_opcode(&instr) {
                violations.push(format!(
                    "IRQ-Stub '{stub_name}' @ 0x{:x} nutzt FPU/SIMD-Instruktion {:?}",
                    instr.ip(),
                    instr.mnemonic()
                ));
            }

            // 2. Kein EOI in `irq_stub_apic_spurious` & `irq_stub_pic_spurious`
            if is_spurious {
                if instr.mnemonic() == Mnemonic::Mov
                    && instr.op_count() == 2
                    && instr.op0_kind() == OpKind::Register
                    && matches!(instr.op0_register(), Register::ECX | Register::RCX)
                {
                    if matches!(
                        instr.op1_kind(),
                        OpKind::Immediate8
                            | OpKind::Immediate16
                            | OpKind::Immediate32
                            | OpKind::Immediate64
                            | OpKind::Immediate8to32
                            | OpKind::Immediate8to64
                            | OpKind::Immediate32to64
                    ) {
                        ecx_is_80b = instr.immediate(1) == 0x80B;
                    } else {
                        ecx_is_80b = false;
                    }
                } else if instr.mnemonic() == Mnemonic::Xor
                    && instr.op_count() == 2
                    && instr.op0_kind() == OpKind::Register
                    && matches!(instr.op0_register(), Register::ECX | Register::RCX)
                {
                    ecx_is_80b = false;
                }

                if instr.mnemonic() == Mnemonic::Wrmsr {
                    let detail = if ecx_is_80b {
                        "x2APIC-EOI (WRMSR ECX=0x80B)"
                    } else {
                        "WRMSR"
                    };
                    violations.push(format!(
                        "Spurious-IRQ-Stub '{stub_name}' @ 0x{:x} darf kein {detail} senden",
                        instr.ip()
                    ));
                }
                if instr.mnemonic() == Mnemonic::Out {
                    violations.push(format!(
                        "Spurious-IRQ-Stub '{stub_name}' @ 0x{:x} darf kein PIC-OUT-EOI senden",
                        instr.ip()
                    ));
                }
                for um in info.used_memory() {
                    let is_write = matches!(
                        um.access(),
                        OpAccess::Write | OpAccess::ReadWrite | OpAccess::CondWrite
                    );
                    if is_write && um.displacement() == 0xB0 {
                        violations.push(format!(
                            "Spurious-IRQ-Stub '{stub_name}' @ 0x{:x} darf keinen LAPIC-MMIO-EOI (+0xB0) schreiben",
                            instr.ip()
                        ));
                    }
                }
            }

            if stop_at_iret && instr.mnemonic() == Mnemonic::Iretq {
                break;
            }
        }
    }

    (checked, violations)
}

fn is_vector_or_fpu_reg(reg: Register) -> bool {
    reg.is_xmm()
        || reg.is_ymm()
        || reg.is_zmm()
        || (Register::MM0..=Register::MM7).contains(&reg)
        || (Register::ST0..=Register::ST7).contains(&reg)
}

fn is_forbidden_irq_fpu_opcode(instr: &Instruction) -> bool {
    instr.cpuid_features().iter().any(|f| {
        matches!(
            f,
            CpuidFeature::FPU
                | CpuidFeature::FPU287
                | CpuidFeature::FPU287XL_ONLY
                | CpuidFeature::FPU387
                | CpuidFeature::FPU387SL_ONLY
                | CpuidFeature::MMX
                | CpuidFeature::SSE
                | CpuidFeature::SSE2
                | CpuidFeature::SSE3
                | CpuidFeature::SSSE3
                | CpuidFeature::SSE4_1
                | CpuidFeature::SSE4_2
                | CpuidFeature::AVX
                | CpuidFeature::AVX2
                | CpuidFeature::FMA
                | CpuidFeature::FXSR
                | CpuidFeature::XSAVE
                | CpuidFeature::XSAVEOPT
        )
    })
}

fn format_binary_audit(
    label: &str,
    res: &BinaryAuditResult,
    is_kernel: bool,
    out: &mut Vec<String>,
) {
    if res.passed() {
        let mut extras = Vec::new();
        if is_kernel {
            extras.push(format!(
                "0 HAL-Symbole, {}/22 IRQ-Stubs OK",
                res.irq_checked
            ));
        }
        if !res.isa_notes.is_empty() {
            extras.push(res.isa_notes.join("; "));
        }
        let detail = if extras.is_empty() {
            "0 verbotene Instruktionen".to_string()
        } else {
            extras.join(" | ")
        };
        out.push(format!(
            "OK: {label} ({}, {} B) -> {detail}",
            res.format_summary, res.file_size
        ));
        return;
    }

    out.push(format!(
        "FAIL: {label} ({}, {} B):",
        res.format_summary, res.file_size
    ));
    if !res.isa_violations.is_empty() {
        let mut by_mnemonic: BTreeMap<&str, usize> = BTreeMap::new();
        for v in &res.isa_violations {
            *by_mnemonic.entry(v.mnemonic.as_str()).or_insert(0) += 1;
        }
        let breakdown: Vec<String> = by_mnemonic
            .iter()
            .map(|(m, c)| format!("{m}={c}"))
            .collect();
        out.push(format!(
            "  ISA-Verstöße ({}: {}):",
            res.isa_violations.len(),
            breakdown.join(", ")
        ));
        let mut shown_per_mnemonic: BTreeMap<&str, usize> = BTreeMap::new();
        let mut shown_total = 0usize;
        for v in &res.isa_violations {
            let cnt = shown_per_mnemonic.entry(v.mnemonic.as_str()).or_insert(0);
            if *cnt >= 4 && by_mnemonic.len() > 1 {
                continue;
            }
            *cnt += 1;
            shown_total += 1;
            let sym = v.symbol.as_deref().unwrap_or("?");
            out.push(format!(
                "    0x{:x} ({sym}): {} — {}",
                v.address, v.mnemonic, v.reason
            ));
            if shown_total >= 12 {
                break;
            }
        }
        if res.isa_violations.len() > shown_total {
            out.push(format!(
                "    ... ({} weitere ISA-Verstöße)",
                res.isa_violations.len() - shown_total
            ));
        }
    } else {
        out.push("  ISA-Check: OK (0 verbotene Instruktionen)".to_string());
    }
    for note in &res.isa_notes {
        out.push(format!("  Hinweis: {note}"));
    }
    if is_kernel {
        let drv_total: usize = res.driver_hits.values().sum();
        if drv_total > 0 {
            let breakdown: Vec<String> = res
                .driver_hits
                .iter()
                .filter(|(_, c)| **c > 0)
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            out.push(format!(
                "  Driver-Isolation fehlgeschlagen ({drv_total} Ring-0-HAL-Symbole: {})",
                breakdown.join(", ")
            ));
        } else {
            out.push("  Driver-Isolation: OK (0 HAL-Symbole)".to_string());
        }
        if res.irq_violations.is_empty() {
            out.push(format!(
                "  IRQ-Audit: OK ({}/22 Zero-SIMD-Stubs)",
                res.irq_checked
            ));
        } else {
            for e in res.irq_violations.iter().take(15) {
                out.push(format!("  IRQ-Audit: {e}"));
            }
            if res.irq_violations.len() > 15 {
                out.push(format!(
                    "  ... ({} weitere IRQ-Verstöße)",
                    res.irq_violations.len() - 15
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{build_elf64_x86_64, SynthFunc, SynthSym, STT_FUNC, STT_NOTYPE};

    #[test]
    fn detects_forbidden_and_allows_sse2_opcodes() {
        let bad_core2: &[(&str, &[u8])] = &[
            ("vaddps", &[0xc5, 0xf8, 0x58, 0xc1]),
            ("pinsrd", &[0x66, 0x0f, 0x3a, 0x22, 0xc0, 0x01]),
            ("pextrd", &[0x66, 0x0f, 0x3a, 0x16, 0xc0, 0x01]),
            ("lzcntl", &[0xf3, 0x0f, 0xbd, 0xc0]),
            ("blsr (BMI1)", &[0xc4, 0xe2, 0x78, 0xf3, 0xc8]),
            ("invpcid", &[0x66, 0x0f, 0x38, 0x82, 0x01]),
            ("rdtscp", &[0x0f, 0x01, 0xf9]),
        ];
        for (name, bytes) in bad_core2 {
            let mut v = Vec::new();
            let mut xg = Vec::new();
            let mut iv = Vec::new();
            let mut tz = 0usize;
            scan_code_chunk(
                64,
                0x401000,
                bytes,
                IsaRule::Core2 {
                    bitness: 64,
                    allow_documented_xgetbv: false,
                },
                &BTreeMap::new(),
                &mut v,
                &mut xg,
                &mut iv,
                &mut tz,
            );
            assert_eq!(v.len(), 1, "Core2 hätte {name} erkennen müssen");
        }

        // Erlaubte SSE2-/Basis-Opcodes + LLVM rep-bsf (`tzcnt`, F3 0F BC) als Hinweis
        let good_core2 = [
            0x66, 0x0f, 0xc5, 0xc0, 0x01, // pextrw $1, %xmm0, %eax
            0x66, 0x0f, 0xda, 0xc1, // pminub %xmm1, %xmm0
            0x66, 0x0f, 0xde, 0xc1, // pmaxub %xmm1, %xmm0
            0x0f, 0xbd, 0xc0, // bsrl %eax, %eax
            0x0f, 0xbc, 0xc0, // bsfl %eax, %eax
            0xf3, 0x0f, 0xbc, 0xc0, // rep bsf / tzcntl %eax, %eax (Hinweis)
        ];
        let mut v = Vec::new();
        let mut xg = Vec::new();
        let mut iv = Vec::new();
        let mut tz = 0usize;
        scan_code_chunk(
            64,
            0x401000,
            &good_core2,
            IsaRule::Core2 {
                bitness: 64,
                allow_documented_xgetbv: false,
            },
            &BTreeMap::new(),
            &mut v,
            &mut xg,
            &mut iv,
            &mut tz,
        );
        assert!(v.is_empty(), "Fehlalarm auf SSE2/BSR/BSF/rep-bsf: {v:?}");
        assert_eq!(tz, 1, "LLVM rep-bsf/tzcnt sollte gezählt werden");

        // Ivy-Test: vfmadd231ps, vpermq, lzcnt, blsr (BMI1) verboten; vaddps + rep-bsf erlaubt
        let ivy_bad: &[(&str, &[u8])] = &[
            ("vfmadd231ps", &[0xc4, 0xe2, 0x79, 0xb8, 0xc1]),
            ("vpermq", &[0xc4, 0xe3, 0xfd, 0x00, 0xc0, 0x00]),
            ("lzcnt", &[0xf3, 0x0f, 0xbd, 0xc0]),
            ("blsr (BMI1)", &[0xc4, 0xe2, 0x78, 0xf3, 0xc8]),
        ];
        for (name, bytes) in ivy_bad {
            let mut iv_v = Vec::new();
            let mut iv_tz = 0usize;
            scan_code_chunk(
                64,
                0x401000,
                bytes,
                IsaRule::Ivy {
                    allow_gated_invpcid: true,
                },
                &BTreeMap::new(),
                &mut iv_v,
                &mut Vec::new(),
                &mut Vec::new(),
                &mut iv_tz,
            );
            assert_eq!(iv_v.len(), 1, "Ivy hätte {name} erkennen müssen");
        }
        let mut ivy_good_v = Vec::new();
        let mut ivy_good_tz = 0usize;
        scan_code_chunk(
            64,
            0x401000,
            &[
                0xc5, 0xf8, 0x58, 0xc1, // vaddps
                0xf3, 0x0f, 0xbc, 0xc0, // rep bsf / tzcntl
            ],
            IsaRule::Ivy {
                allow_gated_invpcid: true,
            },
            &BTreeMap::new(),
            &mut ivy_good_v,
            &mut Vec::new(),
            &mut Vec::new(),
            &mut ivy_good_tz,
        );
        assert!(ivy_good_v.is_empty());
        assert_eq!(ivy_good_tz, 1);
    }

    #[test]
    fn irq_stub_size_zero_boundary_detects_xmm_and_spurious_eoi() {
        let clean = [0x50u8, 0x58, 0x48, 0xcf]; // push rax; pop rax; iretq
        let xmm_dirty = [0x0f, 0x29, 0x04, 0x24, 0x48, 0xcf]; // movaps %xmm0, (%rsp); iretq
        let spurious_eoi = [0xb9, 0x0b, 0x08, 0x00, 0x00, 0x0f, 0x30, 0x48, 0xcf]; // mov ecx, 0x80B; wrmsr; iretq

        let mut funcs = vec![
            SynthFunc {
                name: "irq_stub_apic_timer",
                code: &xmm_dirty,
                st_type: STT_NOTYPE,
                explicit_size: Some(0), // Größe 0 wie global_asm!
            },
            SynthFunc {
                name: "irq_stub_ipi_resched",
                code: &clean,
                st_type: STT_NOTYPE,
                explicit_size: Some(0),
            },
            SynthFunc {
                name: "irq_stub_ipi_tlb",
                code: &clean,
                st_type: STT_NOTYPE,
                explicit_size: Some(0),
            },
            SynthFunc {
                name: "irq_stub_apic_spurious",
                code: &spurious_eoi,
                st_type: STT_NOTYPE,
                explicit_size: Some(0),
            },
            SynthFunc {
                name: "irq_stub_apic_error",
                code: &clean,
                st_type: STT_NOTYPE,
                explicit_size: Some(0),
            },
            SynthFunc {
                name: "irq_stub_pic_spurious",
                code: &clean,
                st_type: STT_NOTYPE,
                explicit_size: Some(0),
            },
        ];
        let pci_names = [
            "irq_stub_pci_0",
            "irq_stub_pci_1",
            "irq_stub_pci_2",
            "irq_stub_pci_3",
            "irq_stub_pci_4",
            "irq_stub_pci_5",
            "irq_stub_pci_6",
            "irq_stub_pci_7",
            "irq_stub_pci_8",
            "irq_stub_pci_9",
            "irq_stub_pci_10",
            "irq_stub_pci_11",
            "irq_stub_pci_12",
            "irq_stub_pci_13",
            "irq_stub_pci_14",
            "irq_stub_pci_15",
        ];
        for p in pci_names {
            funcs.push(SynthFunc {
                name: p,
                code: &clean,
                st_type: STT_NOTYPE,
                explicit_size: Some(0),
            });
        }
        let extra = [SynthSym {
            name: "_ZN15ferrum_hal_usb4init17h0000000000000001E",
            section_index: 1,
            value: 0xFFFF_FFFF_8400_1000,
            size: 16,
            st_type: STT_FUNC,
            global: true,
        }];
        let elf = build_elf64_x86_64(&funcs, &extra, &[], &[], 0, None);
        let parsed = object::File::parse(elf.as_slice()).unwrap();
        let drv_hits = audit_driver_isolation(&parsed);
        assert_eq!(drv_hits["ferrum_hal_usb"], 1);

        let (checked, irq_errs) = audit_zero_simd_irq_stubs(&parsed);
        assert_eq!(checked, 22);
        assert!(
            irq_errs
                .iter()
                .any(|e| e.contains("irq_stub_apic_timer") && e.contains("XMM0")),
            "Fehlende XMM-Erkennung: {irq_errs:?}"
        );
        assert!(
            irq_errs
                .iter()
                .any(|e| e.contains("irq_stub_apic_spurious") && e.contains("0x80B")),
            "Fehlende Spurious-EOI-Erkennung: {irq_errs:?}"
        );
    }

    #[test]
    fn stripped_ring3_elf_is_audited_via_pt_load_fallback() {
        let good_elf = crate::test_fixtures::build_stripped_ring3_elf64(&[
            0x66, 0x0f, 0xc5, 0xc0, 0x01, // pextrw
            0x66, 0x0f, 0xda, 0xc1, // pminub
            0x66, 0x0f, 0xde, 0xc1, // pmaxub
            0x0f, 0xbd, 0xc0, // bsrl
            0x0f, 0xbc, 0xc0, // bsfl
            0xf3, 0x0f, 0xbc, 0xc0, // rep bsf / tzcntl (Hinweis)
            0xc3, // ret
        ]);
        let res_ok = audit_binary_bytes(
            &good_elf,
            IsaRule::Core2 {
                bitness: 64,
                allow_documented_xgetbv: false,
            },
            false,
        )
        .unwrap();
        assert!(res_ok.passed(), "Erwartet PASS: {res_ok:?}");
        assert!(
            res_ok.isa_notes.iter().any(|n| n.contains("rep-bsf/tzcnt")),
            "Hinweis für rep-bsf/tzcnt erwartet: {:?}",
            res_ok.isa_notes
        );

        let bad_elf = crate::test_fixtures::build_stripped_ring3_elf64(&[
            0xf3, 0x0f, 0xbd, 0xc0, // lzcntl %eax, %eax
            0xc3,
        ]);
        let res_bad = audit_binary_bytes(
            &bad_elf,
            IsaRule::Core2 {
                bitness: 64,
                allow_documented_xgetbv: false,
            },
            false,
        )
        .unwrap();
        assert!(
            !res_bad.passed(),
            "lzcnt in gestripptem Ring-3-ELF erwartet"
        );
        assert_eq!(res_bad.isa_violations.len(), 1);
    }

    #[test]
    fn require_all_enforces_a1425_and_exact_ring3_lists() {
        let dir = std::env::temp_dir().join(format!(
            "ferrum_build_elf_reqall_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        crate::test_fixtures::write_selftest_workspace(&dir).unwrap();
        let cache = BinaryCache::new();

        // Vollständiger Workspace besteht mit require_all = true
        let (out_full, ok_full) = run_isa_and_irq_audit(
            &dir,
            &cache,
            IsaIrqAuditParams {
                target: Some("all".to_string()),
                workspace_root: None,
                require_all: true,
            },
        )
        .unwrap();
        assert!(
            ok_full,
            "Vollständiger Workspace muss bestehen:\n{out_full}"
        );
        assert!(out_full.contains("(19 Binaries geprüft)"));

        // Fehlendes kernel.a1425: bei require_all=false [SKIP], bei require_all=true [FEHLER]
        std::fs::remove_file(dir.join(KERNEL_A1425_REL)).unwrap();
        let (out_opt, ok_opt) = run_isa_and_irq_audit(
            &dir,
            &cache,
            IsaIrqAuditParams {
                target: Some("all".to_string()),
                workspace_root: None,
                require_all: false,
            },
        )
        .unwrap();
        assert!(ok_opt, "Ohne require_all darf a1425 fehlen:\n{out_opt}");
        assert!(out_opt.contains("[SKIP] kernel.a1425"));

        let (out_strict_a1425, ok_strict_a1425) = run_isa_and_irq_audit(
            &dir,
            &cache,
            IsaIrqAuditParams {
                target: Some("all".to_string()),
                workspace_root: None,
                require_all: true,
            },
        )
        .unwrap();
        assert!(
            !ok_strict_a1425,
            "Mit require_all muss fehlendes a1425 scheitern:\n{out_strict_a1425}"
        );
        assert!(out_strict_a1425.contains("[FEHLER] kernel.a1425"));

        // Fehlendes install.elf + fehlendes audio-drv.elf melden exakte Dateinamen
        std::fs::remove_file(dir.join(USERUTILS_DIR_REL).join("install.elf")).unwrap();
        std::fs::remove_file(dir.join(DRIVERS_DIR_REL).join("audio-drv.elf")).unwrap();
        let (out_missing_elfs, ok_missing_elfs) = run_isa_and_irq_audit(
            &dir,
            &cache,
            IsaIrqAuditParams {
                target: Some("all".to_string()),
                workspace_root: None,
                require_all: true,
            },
        )
        .unwrap();
        assert!(!ok_missing_elfs);
        assert!(out_missing_elfs.contains("install.elf"));
        assert!(out_missing_elfs.contains("audio-drv.elf"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
