//! In-Process-Stack- und Call-Chain-Analyse (`elf_stack_audit`) per `object` + `iced-x86`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use object::{
    elf, Object, ObjectSection, ObjectSymbol, SectionFlags, SectionIndex, SectionKind, SymbolKind,
};
use serde::Deserialize;

use crate::cache::{
    demangle_symbol, resolve_workspace, BinaryCache, KERNEL_A1181_REL, KERNEL_A1278_REL,
    KERNEL_A1425_REL, KERNEL_A1502_REL,
};

pub const EXPECTED_GUARD_BYTES: u64 = 4096;
pub const EXPECTED_STACK_BYTES: u64 = 16384;
pub const MAX_FN_FRAME_BYTES: u64 = 2048;
pub const MAX_KERNEL_MAIN_BYTES: u64 = 1536;
const DEFAULT_TOP_N: usize = 12;

/// Eingabeparameter für `elf_stack_audit`.
#[derive(Debug, Deserialize)]
pub struct StackAuditParams {
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub top_n: Option<usize>,
    #[serde(default)]
    pub fn_filter: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

/// Gecachte Stack-Analyse eines einzelnen Kernel-ELF64.
#[derive(Debug, Clone)]
pub struct KernelStackData {
    pub guard_addr: Option<u64>,
    pub bottom_addr: Option<u64>,
    pub top_addr: Option<u64>,
    pub guard_size: Option<u64>,
    pub stack_size: Option<u64>,
    pub missing_stack_symbols: Vec<&'static str>,
    pub frames: Vec<FunctionFrame>,
    pub kernel_main_bytes: Option<u64>,
    pub kernel_main_chain: Option<CallChainSummary>,
    pub global_heaviest_chain: Option<CallChainSummary>,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FunctionFrame {
    pub raw_name: String,
    pub demangled: String,
    pub address: u64,
    pub frame_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct CallChainSummary {
    pub total_bytes: u64,
    pub depth: usize,
    pub pruned_cycles: usize,
    pub path: Vec<String>,
}

/// Führt `elf_stack_audit` über die angeforderten Kernel-Targets aus.
pub fn run_stack_audit(
    default_workspace: &Path,
    cache: &BinaryCache,
    params: StackAuditParams,
) -> Result<(String, bool), String> {
    let ws = resolve_workspace(default_workspace, params.workspace_root.as_deref())?;
    let target_arg = params
        .target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all");
    let top_n = params.top_n.unwrap_or(DEFAULT_TOP_N);
    let fn_filter = params
        .fn_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let targets = select_kernel_targets(&ws, target_arg)?;
    let explicit_single = target_arg != "all";

    let mut out_lines = Vec::new();
    let mut all_ok = true;
    let mut audited_count = 0usize;

    for (label, rel_path, path) in &targets {
        if !path.is_file() {
            if explicit_single {
                return Err(format!(
                    "Kernel-Binary für '{label}' nicht gefunden: {rel_path}"
                ));
            }
            out_lines.push(format!(
                "=== {label} ({rel_path}) [ÜBERSPRUNGEN: nicht gebaut] ==="
            ));
            continue;
        }
        audited_count += 1;
        let data = cache.get_or_parse_stack(path, analyze_kernel_elf)?;
        if !data.violations.is_empty() {
            all_ok = false;
        }
        format_kernel_report(
            label,
            rel_path,
            &data,
            top_n,
            fn_filter.as_deref(),
            &mut out_lines,
        );
    }

    if audited_count == 0 {
        return Err(
            "Keine Release-Kernel gefunden (z. B. zuerst 'kernels-release' bauen).".to_string(),
        );
    }

    let summary = if all_ok {
        format!("\n[OK] Stack-Budget-Audit bestanden ({audited_count} Kernel geprüft).")
    } else {
        format!("\n[FEHLER] Stack-Budget-Audit fehlgeschlagen ({audited_count} Kernel geprüft).")
    };
    out_lines.push(summary);
    Ok((out_lines.join("\n"), all_ok))
}

fn select_kernel_targets(
    ws: &Path,
    target: &str,
) -> Result<Vec<(&'static str, &'static str, PathBuf)>, String> {
    let all = vec![
        ("a1181", KERNEL_A1181_REL, ws.join(KERNEL_A1181_REL)),
        ("a1278", KERNEL_A1278_REL, ws.join(KERNEL_A1278_REL)),
        ("a1425", KERNEL_A1425_REL, ws.join(KERNEL_A1425_REL)),
        ("a1502", KERNEL_A1502_REL, ws.join(KERNEL_A1502_REL)),
    ];
    match target {
        "all" => Ok(all),
        "a1181" | "a1278" | "a1425" | "a1502" => Ok(all
            .into_iter()
            .filter(|(lbl, _, _)| *lbl == target)
            .collect()),
        other => Err(format!(
            "Unbekanntes target '{other}' (erlaubt: all, a1181, a1278, a1425, a1502)"
        )),
    }
}

/// Parst ein Kernel-ELF64-Binary vollständig in den speicherbaren Stack-Audit-Bericht.
pub fn analyze_kernel_elf(bytes: &[u8]) -> Result<KernelStackData, String> {
    let file = object::File::parse(bytes)
        .map_err(|e| format!("ELF64 konnte nicht geparst werden: {e}"))?;
    if file.format() != object::BinaryFormat::Elf || !file.is_64() {
        return Err("Erwartet wird ein 64-Bit-ELF-Binary.".to_string());
    }

    let mut stack_addrs: HashMap<&'static str, u64> = HashMap::new();
    for sym in file.symbols() {
        if let Ok(name) = sym.name() {
            match name {
                "__stack_guard_page" => {
                    stack_addrs.insert("__stack_guard_page", sym.address());
                }
                "__stack_bottom" => {
                    stack_addrs.insert("__stack_bottom", sym.address());
                }
                "__stack_top" => {
                    stack_addrs.insert("__stack_top", sym.address());
                }
                _ => {}
            }
        }
    }

    let mut missing_stack_symbols = Vec::new();
    for req in ["__stack_guard_page", "__stack_bottom", "__stack_top"] {
        if !stack_addrs.contains_key(req) {
            missing_stack_symbols.push(req);
        }
    }

    let guard_addr = stack_addrs.get("__stack_guard_page").copied();
    let bottom_addr = stack_addrs.get("__stack_bottom").copied();
    let top_addr = stack_addrs.get("__stack_top").copied();
    let guard_size = match (guard_addr, bottom_addr) {
        (Some(g), Some(b)) => b.checked_sub(g),
        _ => None,
    };
    let stack_size = match (bottom_addr, top_addr) {
        (Some(b), Some(t)) => t.checked_sub(b),
        _ => None,
    };

    let mut violations = Vec::new();
    if !missing_stack_symbols.is_empty() {
        violations.push(format!(
            "Fehlende Stack-Symbole: {}",
            missing_stack_symbols.join(", ")
        ));
    } else {
        if guard_size != Some(EXPECTED_GUARD_BYTES) {
            violations.push(format!(
                "Guard-Page-Größe {:?} B != {EXPECTED_GUARD_BYTES} B",
                guard_size
            ));
        }
        if stack_size != Some(EXPECTED_STACK_BYTES) {
            violations.push(format!(
                "Kernel-Stack-Größe {:?} B != {EXPECTED_STACK_BYTES} B",
                stack_size
            ));
        }
    }

    // Ausführbare Sektionen einsammeln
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

    // Funktionssymbole je ausführbarer Sektion sammeln (inkl. `size == 0` `global_asm!`-Labels)
    let mut per_sec_syms: HashMap<SectionIndex, Vec<RawCodeSym>> = HashMap::new();
    for sym in file.symbols() {
        let Some(sec_idx) = sym.section_index() else {
            continue;
        };
        let Some(&(sec_addr, sec_data)) = exec_sections.get(&sec_idx) else {
            continue;
        };
        if sym.kind() == SymbolKind::Section {
            continue;
        }
        let Ok(name) = sym.name() else {
            continue;
        };
        if name.is_empty() || name.starts_with(".L") {
            continue;
        }
        let addr = sym.address();
        let sec_end = sec_addr + sec_data.len() as u64;
        if addr < sec_addr || addr >= sec_end {
            continue;
        }
        per_sec_syms.entry(sec_idx).or_default().push(RawCodeSym {
            raw_name: name.to_string(),
            address: addr,
            size: sym.size(),
            is_func: sym.kind() == SymbolKind::Text,
            is_global: sym.is_global(),
        });
    }

    // Pro Sektion auf disjunkte Funktionsbereiche reduzieren und per `iced-x86` dekodieren
    let mut func_nodes: Vec<FunctionNode> = Vec::new();
    let mut addr_to_node: BTreeMap<u64, usize> = BTreeMap::new();
    let mut call_targets_by_node: Vec<Vec<u64>> = Vec::new();

    for (sec_idx, mut syms) in per_sec_syms {
        let (sec_addr, sec_data) = exec_sections[&sec_idx];
        let sec_end = sec_addr + sec_data.len() as u64;
        let selected = select_disjoint_code_symbols(&mut syms);

        for (i, sym) in selected.iter().enumerate() {
            let next_addr = selected.get(i + 1).map(|s| s.address).unwrap_or(sec_end);
            let start_off = (sym.address - sec_addr) as usize;
            let end_off = (next_addr - sec_addr) as usize;
            if end_off <= start_off || end_off > sec_data.len() {
                continue;
            }
            let code_slice = &sec_data[start_off..end_off];
            let (frame_bytes, callees) = decode_function_frame_and_calls(sym.address, code_slice);
            let idx = func_nodes.len();
            addr_to_node.insert(sym.address, idx);
            func_nodes.push(FunctionNode {
                raw_name: sym.raw_name.clone(),
                demangled: demangle_symbol(&sym.raw_name),
                address: sym.address,
                frame_bytes,
            });
            call_targets_by_node.push(callees);
        }
    }

    // Call-Graph-Kanten auflösen (auf Funktionsstart oder umgebenden Funktionsbereich)
    let mut edges: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); func_nodes.len()];
    for (caller_idx, targets) in call_targets_by_node.iter().enumerate() {
        for &target_addr in targets {
            if let Some(&callee_idx) = addr_to_node.get(&target_addr) {
                if callee_idx != caller_idx {
                    edges[caller_idx].insert(callee_idx);
                }
            }
        }
    }

    let kernel_main_idx = func_nodes.iter().position(|n| n.raw_name == "kernel_main");
    let kernel_main_bytes = kernel_main_idx.map(|i| func_nodes[i].frame_bytes);

    for node in &func_nodes {
        if node.frame_bytes > MAX_FN_FRAME_BYTES {
            violations.push(format!(
                "Funktion '{}' ({}) überschreitet Frame-Limit: {} B > {} B",
                node.demangled, node.raw_name, node.frame_bytes, MAX_FN_FRAME_BYTES
            ));
        }
    }
    match kernel_main_bytes {
        None => violations.push("Symbol 'kernel_main' im Code-Segment nicht gefunden".to_string()),
        Some(kb) if kb > MAX_KERNEL_MAIN_BYTES => violations.push(format!(
            "'kernel_main' überschreitet Limit: {kb} B > {MAX_KERNEL_MAIN_BYTES} B"
        )),
        _ => {}
    }

    // Statische Call-Chains (mit Zyklenerkennung und Memoisierung)
    let mut memo: HashMap<usize, (u64, Vec<usize>)> = HashMap::new();
    let kernel_main_chain = kernel_main_idx.map(|idx| {
        let mut visiting = HashSetLike::default();
        let (total, path, cycles) =
            compute_heaviest_chain(idx, &func_nodes, &edges, &mut memo, &mut visiting);
        CallChainSummary {
            total_bytes: total,
            depth: path.len(),
            pruned_cycles: cycles,
            path: path
                .into_iter()
                .map(|i| func_nodes[i].demangled.clone())
                .collect(),
        }
    });

    let mut best_global: Option<(u64, Vec<usize>, usize)> = None;
    for idx in 0..func_nodes.len() {
        let mut visiting = HashSetLike::default();
        let (total, path, cycles) =
            compute_heaviest_chain(idx, &func_nodes, &edges, &mut memo, &mut visiting);
        let replace = match &best_global {
            None => true,
            Some((best_b, _, _)) => total > *best_b,
        };
        if replace {
            best_global = Some((total, path, cycles));
        }
    }
    let global_heaviest_chain = best_global.map(|(total, path, cycles)| CallChainSummary {
        total_bytes: total,
        depth: path.len(),
        pruned_cycles: cycles,
        path: path
            .into_iter()
            .map(|i| func_nodes[i].demangled.clone())
            .collect(),
    });

    let mut frames: Vec<FunctionFrame> = func_nodes
        .into_iter()
        .map(|n| FunctionFrame {
            raw_name: n.raw_name,
            demangled: n.demangled,
            address: n.address,
            frame_bytes: n.frame_bytes,
        })
        .collect();
    frames.sort_by(|a, b| {
        b.frame_bytes
            .cmp(&a.frame_bytes)
            .then_with(|| a.demangled.cmp(&b.demangled))
            .then_with(|| a.address.cmp(&b.address))
    });

    Ok(KernelStackData {
        guard_addr,
        bottom_addr,
        top_addr,
        guard_size,
        stack_size,
        missing_stack_symbols,
        frames,
        kernel_main_bytes,
        kernel_main_chain,
        global_heaviest_chain,
        violations,
    })
}

#[derive(Debug, Clone)]
struct RawCodeSym {
    raw_name: String,
    address: u64,
    size: u64,
    is_func: bool,
    is_global: bool,
}

#[derive(Debug, Clone)]
struct FunctionNode {
    raw_name: String,
    demangled: String,
    address: u64,
    frame_bytes: u64,
}

fn select_disjoint_code_symbols(syms: &mut [RawCodeSym]) -> Vec<RawCodeSym> {
    syms.sort_by(|a, b| {
        a.address
            .cmp(&b.address)
            .then_with(|| b.is_func.cmp(&a.is_func))
            .then_with(|| b.is_global.cmp(&a.is_global))
            .then_with(|| (a.raw_name != "kernel_main").cmp(&(b.raw_name != "kernel_main")))
            .then_with(|| a.raw_name.cmp(&b.raw_name))
    });

    // Pro Adresse genau ein primäres Symbol wählen.
    let mut unique_by_addr: Vec<RawCodeSym> = Vec::with_capacity(syms.len());
    for s in syms.iter() {
        if unique_by_addr
            .last()
            .is_some_and(|prev| prev.address == s.address)
        {
            continue;
        }
        unique_by_addr.push(s.clone());
    }

    // Nicht-STT_FUNC-Labels innerhalb einer bekannten `STT_FUNC`-Spanne unterdrücken,
    // damit Inline-Asm-Labels eine Rust-Funktion nicht zerschneiden.
    let mut out: Vec<RawCodeSym> = Vec::with_capacity(unique_by_addr.len());
    let mut active_func_end = 0u64;
    for s in unique_by_addr {
        if !s.is_func && s.address < active_func_end {
            continue;
        }
        if s.is_func && s.size > 0 {
            active_func_end = active_func_end.max(s.address.saturating_add(s.size));
        }
        out.push(s);
    }
    out
}

/// Dekodiert eine Funktion mit `iced-x86` (64-Bit) und summiert `sub rsp, imm` (`0 < imm < 2^31`)
/// sowie negatives `add rsp, -imm` + sammelt direkte `call`-Zieladressen.
pub fn decode_function_frame_and_calls(base_ip: u64, code: &[u8]) -> (u64, Vec<u64>) {
    let mut decoder = Decoder::with_ip(64, code, base_ip, DecoderOptions::NONE);
    let mut instr = Instruction::default();
    let mut frame_bytes = 0u64;
    let mut callees = Vec::new();

    while decoder.can_decode() {
        decoder.decode_out(&mut instr);
        if instr.is_invalid() {
            continue;
        }
        match instr.mnemonic() {
            Mnemonic::Call
                if matches!(
                    instr.op0_kind(),
                    OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
                ) =>
            {
                callees.push(instr.near_branch_target());
            }
            Mnemonic::Sub
                if instr.op_count() == 2
                    && instr.op0_kind() == OpKind::Register
                    && instr.op0_register() == Register::RSP
                    && is_immediate_kind(instr.op1_kind()) =>
            {
                let amt = instr.immediate(1);
                if amt > 0 && amt < (1u64 << 31) {
                    frame_bytes = frame_bytes.saturating_add(amt);
                }
            }
            Mnemonic::Add
                if instr.op_count() == 2
                    && instr.op0_kind() == OpKind::Register
                    && instr.op0_register() == Register::RSP
                    && is_immediate_kind(instr.op1_kind()) =>
            {
                let delta = instr.immediate(1) as i64;
                if delta < 0 {
                    let amt = delta.unsigned_abs();
                    if amt > 0 && amt < (1u64 << 31) {
                        frame_bytes = frame_bytes.saturating_add(amt);
                    }
                }
            }
            _ => {}
        }
    }

    (frame_bytes, callees)
}

fn is_immediate_kind(kind: OpKind) -> bool {
    matches!(
        kind,
        OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate64
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::Immediate8to64
            | OpKind::Immediate32to64
    )
}

type HashSetLike = std::collections::HashSet<usize>;

fn compute_heaviest_chain(
    node: usize,
    nodes: &[FunctionNode],
    edges: &[BTreeSet<usize>],
    memo: &mut HashMap<usize, (u64, Vec<usize>)>,
    visiting: &mut HashSetLike,
) -> (u64, Vec<usize>, usize) {
    if let Some((b, p)) = memo.get(&node) {
        return (*b, p.clone(), 0);
    }
    if !visiting.insert(node) {
        return (0, Vec::new(), 1);
    }

    // +8 B Rücksprungadresse pro Call-Ebene (Parität zu `check-stack-sizes.py`)
    let own = nodes[node].frame_bytes.saturating_add(8);
    let mut best_sub = 0u64;
    let mut best_path = Vec::new();
    let mut cycles = 0usize;

    for &callee in &edges[node] {
        let (sub_b, sub_p, c) = compute_heaviest_chain(callee, nodes, edges, memo, visiting);
        cycles += c;
        if sub_b > best_sub {
            best_sub = sub_b;
            best_path = sub_p;
        }
    }

    visiting.remove(&node);
    let total = own.saturating_add(best_sub);
    let mut path = Vec::with_capacity(1 + best_path.len());
    path.push(node);
    path.extend(best_path);
    memo.insert(node, (total, path.clone()));
    (total, path, cycles)
}

fn format_kernel_report(
    label: &str,
    rel_path: &str,
    data: &KernelStackData,
    top_n: usize,
    fn_filter: Option<&str>,
    out: &mut Vec<String>,
) {
    out.push(format!("=== {label} ({rel_path}) ==="));
    if !data.missing_stack_symbols.is_empty() {
        out.push(format!(
            "  [FEHLER] Fehlende Stack-Symbole: {}",
            data.missing_stack_symbols.join(", ")
        ));
    } else {
        out.push(format!(
            "  Stack-Symbole: guard=0x{:X} bottom=0x{:X} top=0x{:X} | guard={} B stack={} B",
            data.guard_addr.unwrap_or(0),
            data.bottom_addr.unwrap_or(0),
            data.top_addr.unwrap_or(0),
            data.guard_size.unwrap_or(0),
            data.stack_size.unwrap_or(0),
        ));
    }

    let filtered: Vec<&FunctionFrame> = data
        .frames
        .iter()
        .filter(|f| match fn_filter {
            Some(q) => {
                f.demangled.to_ascii_lowercase().contains(q)
                    || f.raw_name.to_ascii_lowercase().contains(q)
            }
            None => true,
        })
        .collect();

    out.push(format!(
        "  Top-{} Stack-Frames{}:",
        top_n.min(filtered.len()),
        fn_filter
            .map(|q| format!(" (Filter '{q}')"))
            .unwrap_or_default()
    ));
    for f in filtered.iter().take(top_n) {
        let mut flag = String::new();
        if f.frame_bytes > MAX_FN_FRAME_BYTES {
            flag = format!("  <-- FEHLER (>{MAX_FN_FRAME_BYTES} B)");
        } else if f.raw_name == "kernel_main" && f.frame_bytes > MAX_KERNEL_MAIN_BYTES {
            flag = format!("  <-- FEHLER (>{MAX_KERNEL_MAIN_BYTES} B)");
        }
        out.push(format!(
            "    {:6} B  {}{}",
            f.frame_bytes, f.demangled, flag
        ));
    }

    match data.kernel_main_bytes {
        Some(kb) => out.push(format!(
            "  kernel_main: {kb:6} B (Limit <= {MAX_KERNEL_MAIN_BYTES} B)"
        )),
        None => out.push("  [FEHLER] kernel_main nicht gefunden".to_string()),
    }

    if let Some(km) = &data.kernel_main_chain {
        let preview = km
            .path
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join(" -> ");
        let suffix = if km.path.len() > 6 { " -> ..." } else { "" };
        out.push(format!(
            "  Call-Chain ab kernel_main: {} B (Tiefe={}, beschnittene Zyklen={})",
            km.total_bytes, km.depth, km.pruned_cycles
        ));
        out.push(format!("    Pfad: {preview}{suffix}"));
    }

    if let Some(gl) = &data.global_heaviest_chain {
        let preview = gl
            .path
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join(" -> ");
        let suffix = if gl.path.len() > 6 { " -> ..." } else { "" };
        out.push(format!(
            "  Global schwerste Call-Chain: {} B (Tiefe={})",
            gl.total_bytes, gl.depth
        ));
        out.push(format!("    Pfad: {preview}{suffix}"));
        if gl.total_bytes > EXPECTED_STACK_BYTES {
            out.push(format!(
                "  [HINWEIS] Statische Worst-Case-Call-Chain ({} B) überschreitet {EXPECTED_STACK_BYTES} B.",
                gl.total_bytes
            ));
        }
    }

    for v in &data.violations {
        out.push(format!("  [FEHLER] {v}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{build_elf64_x86_64, SynthFunc, STT_FUNC};

    #[test]
    fn decodes_sub_rsp_imm32_and_negative_add_rsp() {
        // sub rsp, 0x3d8; add rsp, -0x80; ret
        let code = [
            0x48, 0x81, 0xec, 0xd8, 0x03, 0x00, 0x00, // sub rsp, 0x3d8 (984)
            0x48, 0x83, 0xc4, 0x80, // add rsp, -0x80 (+128)
            0x48, 0x83, 0xc4, 0x40, // add rsp, +0x40 (ignoriert!)
            0xc3, // ret
        ];
        let (bytes, calls) = decode_function_frame_and_calls(0x1000, &code);
        assert_eq!(bytes, 984 + 128);
        assert!(calls.is_empty());
    }

    #[test]
    fn computes_call_chain_with_cycle_detection_and_linker_check() {
        // kernel_main @ 0xFFFF_FFFF_8400_1000 (16 B): sub rsp, 0x100 (256); call helper_a; ret
        // helper_a    @ +13                      : sub rsp, 0x200 (512); call helper_b; ret
        // helper_b    @ +13                      : sub rsp, 0x40  (64);  call helper_a (Zyklus!); ret
        // rel32 von kernel_main->helper_a: von next_ip (base + 12) nach base + 13 => +1
        let km_code = [
            0x48, 0x81, 0xec, 0x00, 0x01, 0x00, 0x00, // sub rsp, 0x100 (7B)
            0xe8, 0x01, 0x00, 0x00, 0x00, // call +1 -> 13 (5B, end=12)
            0xc3, // ret (1B, end=13)
        ];
        let ha_code = [
            0x48, 0x81, 0xec, 0x00, 0x02, 0x00, 0x00, // sub rsp, 0x200 (7B)
            0xe8, 0x01, 0x00, 0x00, 0x00, // call +1 -> +13 (5B, end=12)
            0xc3, // ret (1B, end=13)
        ];
        let hb_code = [
            0x48, 0x83, 0xec, 0x40, // sub rsp, 0x40 (4B)
            0xe8, 0xea, 0xff, 0xff,
            0xff, // call -22 -> zurück nach helper_a (start + 4 + 5 - 22 = start - 13)
            0xc3, // ret
        ];
        let elf = build_elf64_x86_64(
            &[
                SynthFunc {
                    name: "kernel_main",
                    code: &km_code,
                    st_type: STT_FUNC,
                    explicit_size: None,
                },
                SynthFunc {
                    name: "helper_a",
                    code: &ha_code,
                    st_type: STT_FUNC,
                    explicit_size: None,
                },
                SynthFunc {
                    name: "helper_b",
                    code: &hb_code,
                    st_type: STT_FUNC,
                    explicit_size: None,
                },
            ],
            &[],
            &[],
            &[],
            0,
            Some((
                0xFFFF_FFFF_8403_0000,
                0xFFFF_FFFF_8403_1000,
                0xFFFF_FFFF_8403_5000,
            )),
        );

        let report = analyze_kernel_elf(&elf).unwrap();
        assert!(
            report.violations.is_empty(),
            "violations: {:?}",
            report.violations
        );
        assert_eq!(report.guard_size, Some(4096));
        assert_eq!(report.stack_size, Some(16384));
        assert_eq!(report.kernel_main_bytes, Some(256));
        let chain = report.kernel_main_chain.unwrap();
        // (256+8) + (512+8) + (64+8) = 856
        assert_eq!(chain.total_bytes, 856);
        assert_eq!(chain.depth, 3);
        assert_eq!(chain.pruned_cycles, 1);
    }

    #[test]
    fn flags_oversized_kernel_main_and_bad_stack_layout() {
        let km_code = [0x48, 0x81, 0xec, 0x20, 0x06, 0x00, 0x00, 0xc3]; // sub rsp, 1568 (>1536)
        let elf = build_elf64_x86_64(
            &[SynthFunc {
                name: "kernel_main",
                code: &km_code,
                st_type: STT_FUNC,
                explicit_size: None,
            }],
            &[],
            &[],
            &[],
            0,
            Some((0x1000, 0x2000, 0x4000)), // stack nur 8192 statt 16384!
        );
        let report = analyze_kernel_elf(&elf).unwrap();
        assert!(report.violations.len() >= 2);
    }
}
