//! Bare-Metal-MMU-, CPU-, MSR-, PCIe-, Speicher- & `ELF64`-Inspektor (`[UX-07]`, `[UX-04]`).
//!
//! Alle Kern-Formatter und Validatoren (`walk_page_tables`, `format_ptwalk`, `format_xxd_colored`,
//! `safe_read_phys_with_check`, `format_battery_report`, `format_smc_report`) sind rein in
//! Host-Unit-Tests prüfbar.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::elf_verify::{verify_elf64_into, VerifiedElfReport, PF_R, PF_W, PF_X};
use ferrum_common::PciConfigBus;

use crate::drivers::smc::{SmcPresent, SmcSnapshot};
#[cfg(any(test, all(target_arch = "x86_64", target_os = "none")))]
use crate::mm::paging::PAT_MSR_VALUE;
use crate::mm::paging::{
    phys_addr_mask, PDE_PAT_2M, PDE_PS_2M, PTE_GLOBAL, PTE_NX, PTE_PAT_4K, PTE_PCD, PTE_PRESENT,
    PTE_PWT, PTE_USER, PTE_WRITABLE,
};

/// Ergebnis eines 4-Level-`CR3`-Walks (`PML4 -> PDPT -> PD -> PT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtWalkResult {
    pub vaddr: u64,
    pub cr3: u64,
    pub pml4_idx: usize,
    pub pml4e: u64,
    pub pdpt_idx: usize,
    pub pdpte: u64,
    pub pd_idx: usize,
    pub pde: u64,
    pub pt_idx: Option<usize>,
    pub pte: Option<u64>,
    pub leaf_present: bool,
    pub is_2m: bool,
    pub phys_addr: Option<u64>,
    pub writable: bool,
    pub executable: bool,
    pub user: bool,
    pub global: bool,
    pub cache_mode: &'static str,
    pub wx_violation: bool,
}

/// Dekodiert den effektiven Caching-Modus aus `PAT`/`PCD`/`PWT` und `IA32_PAT`.
pub fn decode_pat_mode(entry: u64, is_2m: bool, pat_msr: u64) -> &'static str {
    let pwt = ((entry & PTE_PWT) != 0) as usize;
    let pcd = ((entry & PTE_PCD) != 0) as usize;
    let pat_bit = if is_2m {
        ((entry & PDE_PAT_2M) != 0) as usize
    } else {
        ((entry & PTE_PAT_4K) != 0) as usize
    };
    let idx = (pat_bit << 2) | (pcd << 1) | pwt;
    match (pat_msr >> (idx * 8)) & 0xFF {
        0 => "UC",
        1 => "WC",
        4 => "WT",
        5 => "WP",
        6 => "WB",
        7 => "UC-",
        _ => "??",
    }
}

/// Traversiert eine 4-Level-Seitentabelle generisch über `read_u64(phys_addr)`.
pub fn walk_page_tables<F>(
    cr3: u64,
    vaddr: u64,
    max_phys_bits: u8,
    pat_msr: u64,
    read_u64: F,
) -> PtWalkResult
where
    F: Fn(u64) -> u64,
{
    let mask = phys_addr_mask(max_phys_bits);
    let i4 = ((vaddr >> 39) & 0x1FF) as usize;
    let i3 = ((vaddr >> 30) & 0x1FF) as usize;
    let i2 = ((vaddr >> 21) & 0x1FF) as usize;
    let i1 = ((vaddr >> 12) & 0x1FF) as usize;

    let mut res = PtWalkResult {
        vaddr,
        cr3,
        pml4_idx: i4,
        pml4e: 0,
        pdpt_idx: i3,
        pdpte: 0,
        pd_idx: i2,
        pde: 0,
        pt_idx: None,
        pte: None,
        leaf_present: false,
        is_2m: false,
        phys_addr: None,
        writable: false,
        executable: false,
        user: false,
        global: false,
        cache_mode: "--",
        wx_violation: false,
    };

    let pml4_base = cr3 & mask;
    let e4 = read_u64(pml4_base + (i4 as u64) * 8);
    res.pml4e = e4;
    if (e4 & PTE_PRESENT) == 0 {
        return res;
    }

    let e3 = read_u64((e4 & mask) + (i3 as u64) * 8);
    res.pdpte = e3;
    if (e3 & PTE_PRESENT) == 0 {
        return res;
    }

    let e2 = read_u64((e3 & mask) + (i2 as u64) * 8);
    res.pde = e2;
    if (e2 & PTE_PRESENT) == 0 {
        return res;
    }

    if (e2 & PDE_PS_2M) != 0 {
        let base_2m = e2 & mask & !((2 * 1024 * 1024) - 1);
        let eff_w = (e4 & e3 & e2 & PTE_WRITABLE) != 0;
        let eff_u = (e4 & e3 & e2 & PTE_USER) != 0;
        let eff_nx = ((e4 | e3 | e2) & PTE_NX) != 0;
        res.leaf_present = true;
        res.is_2m = true;
        res.phys_addr = Some(base_2m | (vaddr & 0x1F_FFFF));
        res.writable = eff_w;
        res.executable = !eff_nx;
        res.user = eff_u;
        res.global = (e2 & PTE_GLOBAL) != 0;
        res.cache_mode = decode_pat_mode(e2, true, pat_msr);
        res.wx_violation = eff_w && !eff_nx;
        return res;
    }

    let e1 = read_u64((e2 & mask) + (i1 as u64) * 8);
    res.pt_idx = Some(i1);
    res.pte = Some(e1);
    if (e1 & PTE_PRESENT) == 0 {
        return res;
    }

    let eff_w = (e4 & e3 & e2 & e1 & PTE_WRITABLE) != 0;
    let eff_u = (e4 & e3 & e2 & e1 & PTE_USER) != 0;
    let eff_nx = ((e4 | e3 | e2 | e1) & PTE_NX) != 0;
    res.leaf_present = true;
    res.is_2m = false;
    res.phys_addr = Some((e1 & mask) | (vaddr & 0xFFF));
    res.writable = eff_w;
    res.executable = !eff_nx;
    res.user = eff_u;
    res.global = (e1 & PTE_GLOBAL) != 0;
    res.cache_mode = decode_pat_mode(e1, false, pat_msr);
    res.wx_violation = eff_w && !eff_nx;
    res
}

/// Formatiert ein [`PtWalkResult`] kompakt und farbig für `COM1` und `Forge Glass`.
pub fn format_ptwalk(r: &PtWalkResult, out: &mut String) {
    let _ = writeln!(
        out,
        "[PTWALK] vaddr=0x{:016X} CR3=0x{:012X}",
        r.vaddr, r.cr3
    );
    let _ = writeln!(out, "  PML4[{:>3}] = 0x{:016X}", r.pml4_idx, r.pml4e);
    let _ = writeln!(out, "  PDPT[{:>3}] = 0x{:016X}", r.pdpt_idx, r.pdpte);
    let _ = writeln!(out, "  PD  [{:>3}] = 0x{:016X}", r.pd_idx, r.pde);
    if let (Some(ti), Some(te)) = (r.pt_idx, r.pte) {
        let _ = writeln!(out, "  PT  [{:>3}] = 0x{:016X}", ti, te);
    }
    if !r.leaf_present {
        let _ = writeln!(out, "  -> \x1b[31mUNMAPPED (P=0)\x1b[0m");
        return;
    }
    let sz = if r.is_2m { "2M" } else { "4K" };
    let rwx = if r.wx_violation { " RWX!" } else { " W^X" };
    let _ = writeln!(
        out,
        "  -> phys=0x{:012X} [{}] PAT={} {}{}{}{}{}{}",
        r.phys_addr.unwrap_or(0),
        sz,
        r.cache_mode,
        if r.writable { "W" } else { "R" },
        if r.executable { "X" } else { "-" },
        if r.user { " U" } else { " K" },
        if r.global { " G" } else { "" },
        if r.wx_violation {
            " \x1b[31m"
        } else {
            " \x1b[32m"
        },
        rwx
    );
    let _ = write!(out, "\x1b[0m");
}

/// Parst dezimale oder `0x`-hexadezimale 64-Bit-Adressen.
pub fn parse_hex_or_dec_u64(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(hex.replace('_', "").as_str(), 16).ok()
    } else {
        t.parse::<u64>().ok()
    }
}

/// Validiert jede 4-KiB-Seite in `[phys_addr, phys_addr + len)` vor dem Lesen (`[UX-07]`).
pub fn safe_read_phys_range<P, R>(
    phys_addr: u64,
    len: usize,
    is_present: P,
    mut read_byte: R,
) -> Result<Vec<u8>, u64>
where
    P: Fn(u64) -> bool,
    R: FnMut(u64) -> u8,
{
    if len == 0 {
        return Ok(Vec::new());
    }
    let end = phys_addr.checked_add(len as u64).ok_or(phys_addr)?;
    let mut page = phys_addr & !0xFFF;
    while page < end {
        if !is_present(page) {
            return Err(page);
        }
        let Some(next) = page.checked_add(4096) else {
            break;
        };
        page = next;
    }
    let mut out = Vec::with_capacity(len);
    for off in 0..len {
        out.push(read_byte(phys_addr + off as u64));
    }
    Ok(out)
}

/// Formatiert Bytes als farbigen `xxd`-Hex+ASCII-Dump (Nullbytes gedimmt, ASCII grün, Non-ASCII amber).
pub fn format_xxd_colored(base_addr: u64, bytes: &[u8], out: &mut String) {
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let addr = base_addr.wrapping_add((row * 16) as u64);
        let _ = write!(out, "{:08x}: ", addr);
        for i in 0..16 {
            if let Some(&b) = chunk.get(i) {
                let col = if b == 0 {
                    "\x1b[90m"
                } else if (0x20..=0x7E).contains(&b) {
                    "\x1b[32m"
                } else {
                    "\x1b[33m"
                };
                let _ = write!(out, "{}{:02x}\x1b[0m", col, b);
            } else {
                out.push_str("  ");
            }
            if i % 2 == 1 {
                out.push(' ');
            }
        }
        out.push(' ');
        for &b in chunk {
            if (0x20..=0x7E).contains(&b) {
                let _ = write!(out, "\x1b[32m{}\x1b[0m", b as char);
            } else {
                out.push_str("\x1b[90m.\x1b[0m");
            }
        }
        out.push('\n');
    }
}

/// Read-Only-MSR-Whitelist (kein unkontrollierter `rdmsr`-Zugriff auf unbekannte Adressen!).
pub const MSR_WHITELIST: &[(&str, u32, bool)] = &[
    ("IA32_APIC_BASE", 0x001B, false),
    ("IA32_THERM_STATUS", 0x019C, true),
    ("IA32_TEMPERATURE_TARGET", 0x01A2, true),
    ("IA32_PAT", 0x0277, false),
    ("IA32_EFER", 0xC000_0080, false),
    ("IA32_STAR", 0xC000_0081, false),
    ("IA32_LSTAR", 0xC000_0082, false),
    ("IA32_FMASK", 0xC000_0084, false),
    ("IA32_KERNEL_GS_BASE", 0xC000_0102, false),
];

/// Löst einen MSR-Namen oder eine Hex-Adresse strikt gegen [`MSR_WHITELIST`] auf.
pub fn resolve_whitelisted_msr(spec: &str) -> Option<(&'static str, u32, bool)> {
    let t = spec.trim();
    if let Some(val) = parse_hex_or_dec_u64(t) {
        let addr = u32::try_from(val).ok()?;
        return MSR_WHITELIST.iter().copied().find(|&(_, a, _)| a == addr);
    }
    MSR_WHITELIST
        .iter()
        .copied()
        .find(|&(name, _, _)| name.eq_ignore_ascii_case(t))
}

/// Liest die aktuelle `CR3`-Page-Table direkt im Bare-Metal-Kontext.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn read_phys_u64_live(phys: u64) -> u64 {
    let virt = crate::mm::phys_to_virt(phys) as *const u64;
    unsafe { core::ptr::read_volatile(virt) }
}

/// Führt `ptwalk <vaddr>` auf der live aktiven `CR3`-Hierarchie aus.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn cmd_ptwalk(arg: &str, out: &mut String) {
    let Some(vaddr) = parse_hex_or_dec_u64(arg) else {
        let _ = writeln!(out, "[PTWALK] usage: ptwalk <0xVADDR>");
        return;
    };
    let cr3 = crate::mm::paging::read_cr3();
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let pat = read_msr_raw(0x0277);
    let walk = walk_page_tables(cr3, vaddr, max_pa, pat, read_phys_u64_live);
    format_ptwalk(&walk, out);
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn read_msr_raw(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn cpu_has_dts() -> bool {
    core::arch::x86_64::__cpuid(0).eax >= 6 && (core::arch::x86_64::__cpuid(6).eax & 1) != 0
}

/// Gibt die `cpuid`-ISA-/Topologie-Übersicht oder Rohwerte für `[leaf [subleaf]]` aus.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn cmd_cpuid(arg: &str, out: &mut String) {
    let mut parts = arg.split_whitespace();
    if let Some(leaf_s) = parts.next() {
        let Some(leaf) = parse_hex_or_dec_u64(leaf_s).and_then(|v| u32::try_from(v).ok()) else {
            let _ = writeln!(out, "[CPUID] usage: cpuid [leaf [subleaf]]");
            return;
        };
        let sub = parts
            .next()
            .and_then(parse_hex_or_dec_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        let r = core::arch::x86_64::__cpuid_count(leaf, sub);
        let _ = writeln!(
            out,
            "[CPUID] leaf=0x{:08X} sub=0x{:02X}: EAX=0x{:08X} EBX=0x{:08X} ECX=0x{:08X} EDX=0x{:08X}",
            leaf, sub, r.eax, r.ebx, r.ecx, r.edx
        );
        return;
    }
    let l0 = core::arch::x86_64::__cpuid(0);
    let l1 = core::arch::x86_64::__cpuid(1);
    let l7 = if l0.eax >= 7 {
        core::arch::x86_64::__cpuid_count(7, 0)
    } else {
        core::arch::x86_64::CpuidResult {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        }
    };
    let apic_id = (l1.ebx >> 24) & 0xFF;
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let _ = writeln!(
        out,
        "[CPUID] max_leaf=0x{:X} APIC_ID={} MAXPHYADDR={}b DTS={}",
        l0.eax,
        apic_id,
        max_pa,
        cpu_has_dts()
    );
    let _ = writeln!(
        out,
        "  ISA: SSE2={} SSSE3={} SSE4.1={} AVX={} AVX2={} FMA3={} PCID={} INVPCID={} SMEP={} SMAP={}",
        (l1.edx >> 26) & 1,
        (l1.ecx >> 9) & 1,
        (l1.ecx >> 19) & 1,
        (l1.ecx >> 28) & 1,
        (l7.ebx >> 5) & 1,
        (l1.ecx >> 12) & 1,
        (l1.ecx >> 17) & 1,
        (l7.ebx >> 10) & 1,
        (l7.ebx >> 7) & 1,
        (l7.ebx >> 20) & 1,
    );
}

/// Strikt Read-Only-whitelisted `msr`-Inspektor (`CPUID.06H:EAX[0]` vor `0x19C`/`0x1A2`!).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn cmd_msr(arg: &str, out: &mut String) {
    let t = arg.trim();
    if t.is_empty() {
        let _ = writeln!(out, "[MSR] Read-Only whitelist:");
        for &(name, addr, needs_dts) in MSR_WHITELIST {
            if needs_dts && !cpu_has_dts() {
                let _ = writeln!(out, "  {:<24} 0x{:08X} = (no DTS)", name, addr);
                continue;
            }
            let val = read_msr_raw(addr);
            let _ = writeln!(out, "  {:<24} 0x{:08X} = 0x{:016X}", name, addr, val);
        }
        return;
    }
    let Some((name, addr, needs_dts)) = resolve_whitelisted_msr(t) else {
        let _ = writeln!(out, "[MSR-ERR] '{}' not in read-only whitelist", t);
        return;
    };
    if needs_dts && !cpu_has_dts() {
        let _ = writeln!(out, "[MSR] {} (0x{:08X}): DTS unsupported", name, addr);
        return;
    }
    let val = read_msr_raw(addr);
    let _ = writeln!(out, "[MSR] {} (0x{:08X}) = 0x{:016X}", name, addr, val);
    if addr == 0x019C {
        if let Some(tc) = crate::drivers::smc::read_intel_dts_temp_c() {
            let _ = writeln!(out, "  Intel DTS core temp: {} C", tc);
        }
    }
}

/// Parst eine BDF-Angabe `bb:dd.f` (hex).
pub fn parse_bdf(s: &str) -> Option<(u8, u8, u8)> {
    let (bus_s, rest) = s.trim().split_once(':')?;
    let (dev_s, func_s) = rest.split_once('.')?;
    let bus = u8::from_str_radix(bus_s, 16).ok()?;
    let dev = u8::from_str_radix(dev_s, 16).ok()?;
    let func = u8::from_str_radix(func_s, 16).ok()?;
    if dev < 32 && func < 8 {
        Some((bus, dev, func))
    } else {
        None
    }
}

/// Dumpt `256 B` (bzw. `--ext` `4096 B` via ECAM) eines PCI(e)-Config-Space samt Capability-Kette.
pub fn format_pci_config_dump<B: PciConfigBus>(
    bus_io: &B,
    bus: u8,
    dev: u8,
    func: u8,
    extended: bool,
    out: &mut String,
) {
    let id = bus_io.read_u32(bus, dev, func, 0x00);
    if id == 0xFFFF_FFFF {
        let _ = writeln!(out, "[PCI] {:02X}:{:02X}.{} not present", bus, dev, func);
        return;
    }
    let len = if extended { 4096u16 } else { 256u16 };
    let _ = writeln!(
        out,
        "[PCI-DUMP] {:02X}:{:02X}.{} VID:DID={:04X}:{:04X} ({} B)",
        bus,
        dev,
        func,
        id & 0xFFFF,
        id >> 16,
        len
    );
    let mut bytes = Vec::with_capacity(len.min(256) as usize);
    let show = if extended { 256u16 } else { len };
    for off in (0..show).step_by(4) {
        let w = bus_io.read_ext_u32(bus, dev, func, off);
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    format_xxd_colored(0, &bytes, out);
    if extended {
        let ext_hdr = bus_io.read_ext_u32(bus, dev, func, 0x100);
        let _ = writeln!(
            out,
            "  ECAM[0x100] = 0x{:08X} (cap_id=0x{:04X})",
            ext_hdr,
            ext_hdr & 0xFFFF
        );
    }
    // Standard-Capability-Liste (PM, MSI, MSI-X, PCIe).
    let status = (bus_io.read_u32(bus, dev, func, 0x04) >> 16) as u16;
    if (status & (1 << 4)) != 0 {
        let mut ptr = (bus_io.read_u32(bus, dev, func, 0x34) & 0xFC) as u8;
        let mut seen = 0u8;
        let _ = write!(out, "  caps:");
        while ptr >= 0x40 && seen < 16 {
            let hdr = bus_io.read_u32(bus, dev, func, ptr);
            let cid = (hdr & 0xFF) as u8;
            let next = ((hdr >> 8) & 0xFC) as u8;
            let label = match cid {
                0x01 => {
                    let pmcsr = bus_io.read_u32(bus, dev, func, ptr.saturating_add(4));
                    let _ = write!(out, " PM@0x{:02X}(D{})", ptr, pmcsr & 3);
                    ""
                }
                0x05 => "MSI",
                0x11 => "MSI-X",
                0x10 => {
                    let lnk = bus_io.read_u32(bus, dev, func, ptr.saturating_add(0x12) & !3);
                    let spd = lnk & 0x0F;
                    let wid = (lnk >> 4) & 0x3F;
                    let _ = write!(out, " PCIe@0x{:02X}(Gen{} x{})", ptr, spd, wid);
                    ""
                }
                _ => "",
            };
            if !label.is_empty() {
                let _ = write!(out, " {}@0x{:02X}", label, ptr);
            }
            if next == ptr || next == 0 {
                break;
            }
            ptr = next;
            seen += 1;
        }
        let _ = writeln!(out);
    }
}

/// Formatiert `elfinfo <pfad>` inkl. `RDTSC`-Verifikationszeit in `µs` (Heap-Report, `< 1 KiB` Stack).
#[inline(never)]
pub fn format_elfinfo(path: &str, bytes: &[u8], pubkey: &[u8; 32], tsc_hz: u64, out: &mut String) {
    let layout = core::alloc::Layout::new::<VerifiedElfReport>();
    // SAFETY: `VerifiedElfReport` ist non-ZST; `reset()` initialisiert alle Enum-/`Option`-Felder explizit.
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut VerifiedElfReport };
    if raw.is_null() {
        alloc::alloc::handle_alloc_error(layout);
    }
    let mut rep = unsafe {
        core::ptr::addr_of_mut!((*raw).sig1).write(None);
        (*raw).reset();
        alloc::boxed::Box::from_raw(raw)
    };
    let t0 = crate::platform::read_tsc();
    let res = verify_elf64_into(bytes, pubkey, false, &mut rep);
    let dt = crate::platform::read_tsc().wrapping_sub(t0);
    let us = if tsc_hz > 0 {
        ((dt as u128).saturating_mul(1_000_000) / tsc_hz as u128) as u64
    } else {
        0
    };
    match res {
        Ok(()) => {
            let _ = writeln!(
                out,
                "[ELF] {} ({} B) e_type={} entry=0x{:X} W^X={} SIG1={} FRSI={} ({} us)",
                path,
                bytes.len(),
                rep.e_type,
                rep.e_entry,
                rep.wx_clean,
                if rep.has_sig1 {
                    if rep.signature_valid {
                        "VALID"
                    } else {
                        "INVALID"
                    }
                } else {
                    "absent"
                },
                rep.has_kernel_frsi,
                us
            );
            for (i, s) in rep.segments[..rep.segment_count].iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  LOAD[{}] off=0x{:X} va=0x{:X} filesz={} memsz={} flags={}{}{}",
                    i,
                    s.p_offset,
                    s.p_vaddr,
                    s.p_filesz,
                    s.p_memsz,
                    if (s.p_flags & PF_R) != 0 { 'R' } else { '-' },
                    if (s.p_flags & PF_W) != 0 { 'W' } else { '-' },
                    if (s.p_flags & PF_X) != 0 { 'X' } else { '-' },
                );
            }
            for (i, a) in rep.applets[..rep.applet_count].iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  APP1[{}] '{}' entry=0x{:X} caps=0x{:X} stack={}p",
                    i,
                    a.name_str(),
                    a.entry_vaddr,
                    a.required_caps,
                    a.stack_pages
                );
            }
        }
        Err(e) => {
            let _ = writeln!(out, "[ELF-ERR] {}: {} ({} us)", path, e.as_str(), us);
        }
    }
}

/// Formatiert den Batterie-Status (`battery`).
pub fn format_battery_report(snap: &SmcSnapshot, out: &mut String) {
    if snap.present != SmcPresent::Yes {
        let _ = writeln!(out, "[BAT] Apple-SMC absent (AC mode / QEMU)");
        return;
    }
    if !snap.battery_present {
        let _ = writeln!(out, "[BAT] no battery detected (AC={})", snap.ac_online);
        return;
    }
    let _ = writeln!(
        out,
        "[BAT] charge={}% health={}% ac={} charging={} cycles={} V={}mV I={}mA rem={}/{}mAh (design={}mAh)",
        snap.charge_pct.unwrap_or(0),
        snap.health_pct.unwrap_or(0),
        snap.ac_online,
        snap.charging,
        snap.cycles.unwrap_or(0),
        snap.voltage_mv.unwrap_or(0),
        snap.current_ma.unwrap_or(0),
        snap.remaining_mah.unwrap_or(0),
        snap.full_charge_mah.unwrap_or(0),
        snap.design_cap_mah.unwrap_or(0),
    );
}

/// Formatiert den SMC-Temperatur-/Lüfter-Status (`smc`).
pub fn format_smc_report(snap: &SmcSnapshot, out: &mut String) {
    match snap.present {
        SmcPresent::No | SmcPresent::Unknown => {
            let _ = write!(out, "[SMC] absent (read-only no-op)");
            if let Some(dts) = snap.intel_dts_temp_c {
                let _ = write!(out, " | Intel-DTS={} C", dts);
            }
            let _ = writeln!(out);
        }
        SmcPresent::Yes => {
            let tc0p = snap.cpu_temp_c_x10.map_or(String::from("n/a"), |t| {
                alloc::format!("{}.{} C", t / 10, (t % 10).abs())
            });
            let tc0d = snap.cpu_die_temp_c_x10.map_or(String::from("n/a"), |t| {
                alloc::format!("{}.{} C", t / 10, (t % 10).abs())
            });
            let _ = writeln!(
                out,
                "[SMC] read-only OK | TC0P={} TC0D={} Fan0={} RPM AC={} BAT={}",
                tc0p,
                tc0d,
                snap.fan0_rpm.unwrap_or(0),
                snap.ac_online,
                snap.battery_present
            );
        }
    }
}

/// Führt `xxd --phys 0xADDR [len]` sicher mit `CR3`-`PTE_PRESENT`-Prüfung aus.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn cmd_xxd_phys(addr: u64, len: usize, out: &mut String) {
    let cr3 = crate::mm::paging::read_cr3();
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let capped = len.clamp(1, 512);
    let pat = PAT_MSR_VALUE;
    let res = safe_read_phys_range(
        addr,
        capped,
        |page| {
            walk_page_tables(
                cr3,
                crate::mm::phys_to_virt(page) as u64,
                max_pa,
                pat,
                read_phys_u64_live,
            )
            .leaf_present
        },
        |p| unsafe { core::ptr::read_volatile(crate::mm::phys_to_virt(p) as *const u8) },
    );
    match res {
        Ok(bytes) => format_xxd_colored(addr, &bytes, out),
        Err(bad_page) => {
            let _ = writeln!(
                out,
                "[XXD-ERR] unmapped page at 0x{:016X} (refused before read)",
                bad_page
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mm::buddy::{PhysRegion, PAGE_SIZE};
    use crate::mm::paging::{CacheMode, PageTableBuilder, HUGE_PAGE_2M};

    #[repr(align(4096))]
    #[allow(dead_code)]
    struct TableFrame([u8; PAGE_SIZE]);

    #[test]
    fn ptwalk_formats_4k_and_2m_pat_wc_and_wx_flags_accurately() {
        let mut frames: Vec<TableFrame> = (0..16).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
        let base = frames.as_mut_ptr() as usize;
        let mut next = 0usize;
        let mut builder = PageTableBuilder::new(base, 36, || {
            if next >= frames.len() {
                return None;
            }
            let off = (next * PAGE_SIZE) as u64;
            next += 1;
            Some(off)
        })
        .unwrap();

        // 2-MiB-Framebuffer als WC.
        builder
            .map_range(
                PhysRegion::from_start_len(0x9000_0000, HUGE_PAGE_2M),
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wc,
            )
            .unwrap();
        // 4-KiB-User-Code-Seite als W^X-sauberes RX.
        builder
            .map_4k(
                0x0040_1000,
                PTE_PRESENT | PTE_USER | PTE_GLOBAL,
                CacheMode::Wb,
            )
            .unwrap();
        // Absichtliche RWX-Seite zur Warn-Erkennung.
        builder
            .map_4k(0x0040_2000, PTE_PRESENT | PTE_WRITABLE, CacheMode::Wb)
            .unwrap();

        let read_u64 = |phys: u64| -> u64 {
            let p = base.wrapping_add(phys as usize) as *const u64;
            unsafe { core::ptr::read(p) }
        };
        let w2m = walk_page_tables(
            builder.pml4_phys(),
            0x9000_1234,
            36,
            PAT_MSR_VALUE,
            read_u64,
        );
        assert!(w2m.is_2m);
        assert_eq!(w2m.cache_mode, "WC");
        assert!(!w2m.wx_violation);
        assert_eq!(w2m.phys_addr, Some(0x9000_1234));
        let mut s2m = String::new();
        format_ptwalk(&w2m, &mut s2m);
        assert!(s2m.contains("[2M]"));
        assert!(s2m.contains("PAT=WC"));
        assert!(s2m.contains("W^X"));

        let w4k = walk_page_tables(
            builder.pml4_phys(),
            0x0040_1000,
            36,
            PAT_MSR_VALUE,
            read_u64,
        );
        assert!(!w4k.is_2m);
        // `PageTableBuilder` propagiert `PTE_USER` auf alle 4 Ebenen (`PML4->PDPT->PD->PT`),
        // daher ist das Blatt sofort effektiv Ring-3-`U` (`user == true`).
        assert!(w4k.user);
        assert_ne!(w4k.pte.unwrap() & PTE_USER, 0);
        assert!(w4k.global);
        assert!(!w4k.writable);
        assert!(w4k.executable);
        assert!(!w4k.wx_violation);
        let mut s4k = String::new();
        format_ptwalk(&w4k, &mut s4k);
        assert!(s4k.contains("[4K]"));
        assert!(s4k.contains("PAT=WB"));

        // Entfernt man `PTE_USER` auf einer Zwischenebene (`PD`), muss effektives `U` = `false` sein.
        let pd_entry_ptr = base
            .wrapping_add((w4k.pdpte & phys_addr_mask(36)) as usize + w4k.pd_idx * 8)
            as *mut u64;
        unsafe {
            *pd_entry_ptr &= !PTE_USER;
        }
        let w4k_sup = walk_page_tables(
            builder.pml4_phys(),
            0x0040_1000,
            36,
            PAT_MSR_VALUE,
            read_u64,
        );
        assert!(!w4k_sup.user);
        unsafe {
            *pd_entry_ptr |= PTE_USER;
        }

        let wrwx = walk_page_tables(
            builder.pml4_phys(),
            0x0040_2000,
            36,
            PAT_MSR_VALUE,
            read_u64,
        );
        assert!(wrwx.wx_violation);
    }

    #[test]
    fn xxd_phys_refuses_unmapped_guard_pages_without_fault() {
        let mut read_called = 0usize;
        let res = safe_read_phys_range(
            0x0000_0000,
            64,
            |page| page != 0x0,
            |_| {
                read_called += 1;
                0xAA
            },
        );
        assert_eq!(res.unwrap_err(), 0x0);
        assert_eq!(
            read_called, 0,
            "bei ungemappter Seite darf 0x gelesen werden"
        );

        // Guard-Page mitten im Bereich.
        let guard = 0x0415_7000u64;
        let res2 = safe_read_phys_range(
            guard - 16,
            64,
            |page| page != guard,
            |_| {
                read_called += 1;
                0x55
            },
        );
        assert_eq!(res2.unwrap_err(), guard);
        assert_eq!(read_called, 0);

        // Gültiger Lesefall + farbige Ausgabe.
        let ok = safe_read_phys_range(0x1000, 4, |_| true, |a| (a & 0xFF) as u8).unwrap();
        let mut dump = String::new();
        format_xxd_colored(0x1000, &[0x00, b'A', 0xFF], &mut dump);
        assert_eq!(ok.len(), 4);
        assert!(dump.contains("00001000:"));
        assert!(dump.contains("\x1b[90m00"));
        assert!(dump.contains("\x1b[32m41"));
        assert!(dump.contains("\x1b[33mff"));

        // MSR-Whitelist lehnt unbekannte Adressen strikt ab.
        assert!(resolve_whitelisted_msr("0x19C").is_some());
        assert!(resolve_whitelisted_msr("IA32_PAT").is_some());
        assert!(resolve_whitelisted_msr("0xDEAD").is_none());
    }
}
