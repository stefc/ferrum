//! CPUID-geprüfte Sicherheits-, MMU-, Timer- und FPU-Fähigkeiten
//! (`PCID`, `INVPCID`, `SMEP`, `SMAP`, `ARAT`, `TSC-Deadline`, `XSAVE`/`XSAVEOPT`, `x2APIC`)
//! sowie 3-stufiges TLB-Invalidierungs-Dispatch für `A1181`..`A1708`.
//!
//! Hardware-Matrix:
//! - **A1181** (Core 2 Duo / Merom/Penryn): kein `PCID`, kein `INVPCID`, kein `SMEP`/`SMAP`,
//!   kein `ARAT` (Merom), kein `TSC-Deadline`, kein `XSAVE`/`XSAVEOPT` (`FXSAVE` 512 B).
//! - **A1278 / A1425** (Ivy Bridge): `PCID` + `SMEP` + `FSGSBASE` + `ARAT` + `TSC-Deadline`
//!   + `XSAVE`/`XSAVEOPT`, kein `INVPCID`, kein `SMAP`.
//! - **A1502 / A1708** (Broadwell / Kaby Lake): `PCID` + `INVPCID` + `SMEP` + `SMAP`
//!   + `FSGSBASE` + `ARAT` + `TSC-Deadline` + `XSAVE`/`XSAVEOPT` + `x2APIC`-fähig.
//!
//! **ISA-Invariante:** Auf `target-a1181` wird der `INVPCID`-Opcode per `cfg` vollständig
//! ausgeschlossen (und nirgends im Kernel wird `STAC`/`CLAC` emittiert, da User-Speicherzugriffe
//! strikt über PTE-Validierung + Direct Physical Map laufen).

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// `CR4.FSGSBASE` (Bit 16).
pub const CR4_FSGSBASE: u64 = 1 << 16;
/// `CR4.PCIDE` (Bit 17, erfordert `CR3[11:0] == 0` beim Aktivieren!).
pub const CR4_PCIDE: u64 = 1 << 17;
/// `CR4.SMEP` (Bit 20, verbietet Ring-0-Instruction-Fetch auf `PTE_USER`-Seiten).
pub const CR4_SMEP: u64 = 1 << 20;
/// `CR4.SMAP` (Bit 21, verbietet Ring-0-Datenzugriffe auf `PTE_USER`-Seiten bei `AC=0`).
pub const CR4_SMAP: u64 = 1 << 21;

/// `CR3`-Bit 63 (`NOFLUSH` bei aktiviertem `CR4.PCIDE = 1`).
pub const CR3_PCID_NOFLUSH: u64 = 1u64 << 63;

/// TLB-Invalidierungsstrategie in Abhängigkeit der CPUID-Fähigkeiten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlbFlushStrategy {
    /// Klassischer `CR3`-Reload ohne `PCID` (`A1181` Core 2 Duo).
    LegacyCr3Reload,
    /// `PCID` aktiv (`CR4.PCIDE = 1`), aber kein `INVPCID` (`A1278`/`A1425` Ivy Bridge).
    PcidCr3Reload,
    /// `PCID` + `INVPCID` aktiv (`A1502` Broadwell und neuer).
    PcidInvpcid,
}

impl TlbFlushStrategy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LegacyCr3Reload => "legacy-cr3",
            Self::PcidCr3Reload => "pcid-cr3",
            Self::PcidInvpcid => "pcid-invpcid",
        }
    }
}

/// Erkannte CPU-Sicherheits-, MMU-, Timer-, APIC- und FPU-Fähigkeiten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuSecurityCaps {
    pub has_pcid: bool,
    pub has_invpcid: bool,
    pub has_smep: bool,
    pub has_smap: bool,
    pub has_fsgsbase: bool,
    pub has_xsave: bool,
    pub has_xsaveopt: bool,
    pub has_avx: bool,
    pub has_arat: bool,
    pub has_tsc_deadline: bool,
    pub has_invariant_tsc: bool,
    pub has_x2apic: bool,
    pub xsave_area_bytes: u32,
}

impl CpuSecurityCaps {
    /// Minimalprofil ohne moderne Erweiterungen (`A1181` Baseline).
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn baseline() -> Self {
        Self {
            has_pcid: false,
            has_invpcid: false,
            has_smep: false,
            has_smap: false,
            has_fsgsbase: false,
            has_xsave: false,
            has_xsaveopt: false,
            has_avx: false,
            has_arat: false,
            has_tsc_deadline: false,
            has_invariant_tsc: false,
            has_x2apic: false,
            xsave_area_bytes: 512,
        }
    }

    /// Dekodiert die vollständigen CPUID-Rohwerte (`Leaf 1 ECX`, `max_basic_leaf`,
    /// `Leaf 6 EAX`, `Leaf 7.0 EBX`, `Leaf 0x0D.0 EBX`, `Leaf 0x0D.1 EAX`,
    /// `Leaf 0x8000_0007 EDX[8]`) rein funktional (unit-testbar ohne Hardware-CPUID).
    pub const fn from_cpuid_leaves_ex(
        leaf1_ecx: u32,
        max_basic_leaf: u32,
        leaf6_eax: u32,
        leaf7_ebx: u32,
        leaf0d_0_ebx: u32,
        leaf0d_1_eax: u32,
        has_invariant_tsc: bool,
    ) -> Self {
        let has_pcid = (leaf1_ecx & (1 << 17)) != 0;
        let has_x2apic = (leaf1_ecx & (1 << 21)) != 0;
        let has_tsc_deadline = (leaf1_ecx & (1 << 24)) != 0;
        let has_xsave = (leaf1_ecx & (1 << 26)) != 0;
        let has_avx = (leaf1_ecx & (1 << 28)) != 0;

        // CPUID.06H:EAX[2] = ARAT (Always Running APIC Timer).
        let has_arat = max_basic_leaf >= 6 && (leaf6_eax & (1 << 2)) != 0;

        let (has_fsgsbase, has_smep, has_invpcid, has_smap) = if max_basic_leaf >= 7 {
            (
                (leaf7_ebx & (1 << 0)) != 0,
                (leaf7_ebx & (1 << 7)) != 0,
                (leaf7_ebx & (1 << 10)) != 0,
                (leaf7_ebx & (1 << 20)) != 0,
            )
        } else {
            (false, false, false, false)
        };

        // CPUID.0DH.1:EAX[0] = XSAVEOPT verfügbar.
        let has_xsaveopt = has_xsave && max_basic_leaf >= 0x0D && (leaf0d_1_eax & 1) != 0;

        let xsave_area_bytes = if has_xsave && max_basic_leaf >= 0x0D && leaf0d_0_ebx >= 512 {
            leaf0d_0_ebx
        } else if has_xsave && has_avx {
            832
        } else {
            512
        };

        Self {
            has_pcid,
            has_invpcid,
            has_smep,
            has_smap,
            has_fsgsbase,
            has_xsave,
            has_xsaveopt,
            has_avx,
            has_arat,
            has_tsc_deadline,
            has_invariant_tsc,
            has_x2apic,
            xsave_area_bytes,
        }
    }

    /// Kompatibilitäts-Wrapper für die 4 Basis-CPUID-Parameter (`leaf6`/`0D.1`/`inv_tsc` = 0/false).
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn from_cpuid_leaves(
        leaf1_ecx: u32,
        max_basic_leaf: u32,
        leaf7_ebx: u32,
        leaf0d_ebx: u32,
    ) -> Self {
        Self::from_cpuid_leaves_ex(
            leaf1_ecx,
            max_basic_leaf,
            0,
            leaf7_ebx,
            leaf0d_ebx,
            0,
            false,
        )
    }

    /// Bestimmt die 3-stufige TLB-Invalidierungsstrategie anhand der CPU-Fähigkeiten.
    pub const fn tlb_strategy(&self) -> TlbFlushStrategy {
        if self.has_pcid && self.has_invpcid {
            TlbFlushStrategy::PcidInvpcid
        } else if self.has_pcid {
            TlbFlushStrategy::PcidCr3Reload
        } else {
            TlbFlushStrategy::LegacyCr3Reload
        }
    }

    /// Berechnet die zu setzende `CR4`-Bitmaske unter Berücksichtigung von `CR3[11:0] == 0`.
    pub const fn cr4_enable_mask(&self, cr3_pcid_zero: bool) -> u64 {
        let mut mask = 0u64;
        if self.has_fsgsbase {
            mask |= CR4_FSGSBASE;
        }
        if self.has_smep {
            mask |= CR4_SMEP;
        }
        if self.has_smap {
            mask |= CR4_SMAP;
        }
        if self.has_pcid && cr3_pcid_zero {
            mask |= CR4_PCIDE;
        }
        mask
    }
}

static CAPS_PCID: AtomicBool = AtomicBool::new(false);
static CAPS_INVPCID: AtomicBool = AtomicBool::new(false);
static CAPS_SMEP: AtomicBool = AtomicBool::new(false);
static CAPS_SMAP: AtomicBool = AtomicBool::new(false);
static CAPS_FSGSBASE: AtomicBool = AtomicBool::new(false);
static CAPS_XSAVE: AtomicBool = AtomicBool::new(false);
static CAPS_XSAVEOPT: AtomicBool = AtomicBool::new(false);
static CAPS_AVX: AtomicBool = AtomicBool::new(false);
static CAPS_ARAT: AtomicBool = AtomicBool::new(false);
static CAPS_TSC_DEADLINE: AtomicBool = AtomicBool::new(false);
static CAPS_INVARIANT_TSC: AtomicBool = AtomicBool::new(false);
static CAPS_X2APIC: AtomicBool = AtomicBool::new(false);
static CAPS_XSAVE_BYTES: AtomicU32 = AtomicU32::new(512);
static PCIDE_ACTIVE: AtomicBool = AtomicBool::new(false);
static SMEP_ACTIVE: AtomicBool = AtomicBool::new(false);
static SMAP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Liest die realen `CPUID`-Blätter (`0`, `1`, `6`, `7.0`, `0x0D.0/1`, `0x8000_0007`) aus der CPU.
#[cfg(target_arch = "x86_64")]
pub fn detect_from_hardware() -> CpuSecurityCaps {
    let leaf0 = core::arch::x86_64::__cpuid_count(0, 0);
    let max_basic = leaf0.eax;
    let leaf1_ecx = if max_basic >= 1 {
        core::arch::x86_64::__cpuid_count(1, 0).ecx
    } else {
        0
    };
    let leaf6_eax = if max_basic >= 6 {
        core::arch::x86_64::__cpuid_count(6, 0).eax
    } else {
        0
    };
    let leaf7_ebx = if max_basic >= 7 {
        core::arch::x86_64::__cpuid_count(7, 0).ebx
    } else {
        0
    };
    let (leaf0d_0_ebx, leaf0d_1_eax) = if max_basic >= 0x0D && (leaf1_ecx & (1 << 26)) != 0 {
        (
            core::arch::x86_64::__cpuid_count(0x0D, 0).ebx,
            core::arch::x86_64::__cpuid_count(0x0D, 1).eax,
        )
    } else {
        (0, 0)
    };
    let max_ext = core::arch::x86_64::__cpuid_count(0x8000_0000, 0).eax;
    let has_invariant_tsc = if max_ext >= 0x8000_0007 {
        (core::arch::x86_64::__cpuid_count(0x8000_0007, 0).edx & (1 << 8)) != 0
    } else {
        false
    };
    CpuSecurityCaps::from_cpuid_leaves_ex(
        leaf1_ecx,
        max_basic,
        leaf6_eax,
        leaf7_ebx,
        leaf0d_0_ebx,
        leaf0d_1_eax,
        has_invariant_tsc,
    )
}

#[cfg(not(target_arch = "x86_64"))]
pub fn detect_from_hardware() -> CpuSecurityCaps {
    CpuSecurityCaps::baseline()
}

/// Liefert den zuletzt auf dem `BSP` ermittelten [`CpuSecurityCaps`]-Stand.
#[cfg_attr(not(test), allow(dead_code))]
pub fn caps() -> CpuSecurityCaps {
    CpuSecurityCaps {
        has_pcid: CAPS_PCID.load(Ordering::Relaxed),
        has_invpcid: CAPS_INVPCID.load(Ordering::Relaxed),
        has_smep: CAPS_SMEP.load(Ordering::Relaxed),
        has_smap: CAPS_SMAP.load(Ordering::Relaxed),
        has_fsgsbase: CAPS_FSGSBASE.load(Ordering::Relaxed),
        has_xsave: CAPS_XSAVE.load(Ordering::Relaxed),
        has_xsaveopt: CAPS_XSAVEOPT.load(Ordering::Relaxed),
        has_avx: CAPS_AVX.load(Ordering::Relaxed),
        has_arat: CAPS_ARAT.load(Ordering::Relaxed),
        has_tsc_deadline: CAPS_TSC_DEADLINE.load(Ordering::Relaxed),
        has_invariant_tsc: CAPS_INVARIANT_TSC.load(Ordering::Relaxed),
        has_x2apic: CAPS_X2APIC.load(Ordering::Relaxed),
        xsave_area_bytes: CAPS_XSAVE_BYTES.load(Ordering::Relaxed),
    }
}

/// Meldet, ob `CR4.PCIDE` tatsächlich auf der CPU aktiviert wurde.
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn pcide_enabled() -> bool {
    PCIDE_ACTIVE.load(Ordering::Relaxed)
}

/// Meldet, ob `CR4.SMEP` aktiv ist.
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn smep_enabled() -> bool {
    SMEP_ACTIVE.load(Ordering::Relaxed)
}

/// Meldet, ob `CR4.SMAP` aktiv ist.
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn smap_enabled() -> bool {
    SMAP_ACTIVE.load(Ordering::Relaxed)
}

/// Aktiviert erkannte `CR4`-Schutz- und MMU-Features sicher auf dem aktuellen Kern.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
unsafe fn apply_cr4_features(c: &CpuSecurityCaps) -> u64 {
    let cr3: u64;
    let cr4: u64;
    unsafe {
        core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
    }
    let cr3_pcid_zero = (cr3 & 0xFFF) == 0;
    let enable = c.cr4_enable_mask(cr3_pcid_zero);
    let new_cr4 = cr4 | enable;
    if new_cr4 != cr4 {
        unsafe {
            core::arch::asm!("mov cr4, {}", in(reg) new_cr4, options(nomem, nostack, preserves_flags));
        }
    }
    new_cr4
}

/// Erkennt CPU-Sicherheitsfunktionen auf dem `BSP`, aktiviert `CR4.{FSGSBASE,SMEP,SMAP,PCIDE}`
/// (letzteres nur bei `CR3[11:0] == 0`) und cached die Flags global.
///
/// # Safety
/// Darf nur im Ring-0-Kernel-Modus nach `mm::init()` (saubere Supervisor-Seitentabellen
/// ohne `PTE_USER` auf Kernel-/EFI-Seiten) aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_bsp() -> CpuSecurityCaps {
    let c = detect_from_hardware();
    CAPS_PCID.store(c.has_pcid, Ordering::Relaxed);
    CAPS_INVPCID.store(c.has_invpcid, Ordering::Relaxed);
    CAPS_SMEP.store(c.has_smep, Ordering::Relaxed);
    CAPS_SMAP.store(c.has_smap, Ordering::Relaxed);
    CAPS_FSGSBASE.store(c.has_fsgsbase, Ordering::Relaxed);
    CAPS_XSAVE.store(c.has_xsave, Ordering::Relaxed);
    CAPS_XSAVEOPT.store(c.has_xsaveopt, Ordering::Relaxed);
    CAPS_AVX.store(c.has_avx, Ordering::Relaxed);
    CAPS_ARAT.store(c.has_arat, Ordering::Relaxed);
    CAPS_TSC_DEADLINE.store(c.has_tsc_deadline, Ordering::Relaxed);
    CAPS_INVARIANT_TSC.store(c.has_invariant_tsc, Ordering::Relaxed);
    CAPS_X2APIC.store(c.has_x2apic, Ordering::Relaxed);
    CAPS_XSAVE_BYTES.store(c.xsave_area_bytes, Ordering::Relaxed);
    // Boot-Prüfung: XSAVE-Bereichsgröße darf `FPU_AREA_BYTES` nicht überschreiten.
    debug_assert!(crate::proc::fpu::is_xsave_area_supported(
        c.xsave_area_bytes
    ));

    let active_cr4 = unsafe { apply_cr4_features(&c) };
    PCIDE_ACTIVE.store((active_cr4 & CR4_PCIDE) != 0, Ordering::Release);
    SMEP_ACTIVE.store((active_cr4 & CR4_SMEP) != 0, Ordering::Release);
    SMAP_ACTIVE.store((active_cr4 & CR4_SMAP) != 0, Ordering::Release);
    c
}

/// Host-No-Op-Stub für [`init_bsp`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn init_bsp() -> CpuSecurityCaps {
    CpuSecurityCaps::baseline()
}

/// Aktiviert identische `CR4`-Schutz- und MMU-Features auf Kern 1 (`AP1`) nach dem Wechsel
/// auf `KERNEL_MASTER_PML4` (`CR3[11:0] == 0`).
///
/// # Safety
/// Darf ausschließlich auf `AP1` im Ring-0-Modus bei `cli` nach `KERNEL_MASTER_PML4`-Load
/// aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_ap1() {
    let c = detect_from_hardware();
    let _ = unsafe { apply_cr4_features(&c) };
}

/// Host-No-Op-Stub für [`init_ap1`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn init_ap1() {}

/// 128-Bit-Deskriptor für die `INVPCID`-Instruktion (`[11:0] = PCID`, `[127:64] = linear addr`).
#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    not(feature = "target-a1181")
))]
#[repr(C, align(16))]
struct InvpcidDesc {
    pcid: u64,
    vaddr: u64,
}

/// Führt `INVPCID` über explizite Roh-Opcode-Bytes (`66 0F 38 82 01` = `invpcid rax, [rcx]`)
/// aus, damit der `ivy`-Compiler-Target ohne `+invpcid`-Feature sauber baut.
/// Auf `target-a1181` (Core 2 Duo) wird diese Funktion gar nicht erst einkompiliert!
#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    not(feature = "target-a1181")
))]
#[inline(always)]
unsafe fn raw_invpcid(inv_type: u64, pcid: u16, vaddr: u64) {
    let desc = InvpcidDesc {
        pcid: (pcid & 0x0FFF) as u64,
        vaddr,
    };
    unsafe {
        core::arch::asm!(
            ".byte 0x66, 0x0f, 0x38, 0x82, 0x01",
            in("rax") inv_type,
            in("rcx") &desc,
            options(nostack, preserves_flags)
        );
    }
}

/// Wechselt `CR3` unter Nutzung von `PCID` + `NOFLUSH` (Bit 63), sofern `CR4.PCIDE` aktiv ist.
///
/// # Safety
/// `pml4_phys` muss eine gültige, 4-KiB-aligned physische PML4-Adresse mit gültiger
/// Higher-Half-Kernel-Abbildung (`PML4[256..512]`) sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
#[inline]
pub unsafe fn switch_cr3(pml4_phys: u64, pcid: u16, noflush: bool) {
    let base = pml4_phys & !0xFFF;
    let val = if pcide_enabled() {
        let tagged = base | ((pcid & 0x0FFF) as u64);
        if noflush {
            tagged | CR3_PCID_NOFLUSH
        } else {
            tagged
        }
    } else {
        base
    };
    unsafe {
        core::arch::asm!("mov cr3, {}", in(reg) val, options(nostack, preserves_flags));
    }
}

/// Host-No-Op-Stub für [`switch_cr3`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn switch_cr3(_pml4_phys: u64, _pcid: u16, _noflush: bool) {}

/// Invalidiert alle TLB-Einträge einer `PCID` über das 3-stufige Hardware-Dispatch:
/// 1. `INVPCID` Single-Context (`A1502` Broadwell+)
/// 2. `CR3`-PCID-Flush ohne `NOFLUSH`-Bit (`A1278`/`A1425` Ivy Bridge)
/// 3. Klassischer `CR3`-Reload (`A1181` Core 2 Duo)
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub fn tlb_flush_pcid(pcid: u16) {
    let c = caps();
    match c.tlb_strategy() {
        TlbFlushStrategy::PcidInvpcid if pcide_enabled() => {
            #[cfg(not(feature = "target-a1181"))]
            unsafe {
                // Type 1: Single-Context Invalidation für exakt diese PCID.
                raw_invpcid(1, pcid, 0);
            }
            #[cfg(feature = "target-a1181")]
            {
                let _ = pcid;
            }
        }
        TlbFlushStrategy::PcidCr3Reload if pcide_enabled() => {
            let old_cr3: u64;
            unsafe {
                core::arch::asm!("mov {}, cr3", out(reg) old_cr3, options(nomem, nostack, preserves_flags));
            }
            let target_pcid = (pcid & 0x0FFF) as u64;
            if (old_cr3 & 0x0FFF) == target_pcid {
                // Aktive PCID direkt ohne Bit 63 neu laden -> gezielter Flush dieser PCID.
                let flush_val = old_cr3 & !CR3_PCID_NOFLUSH;
                unsafe {
                    core::arch::asm!("mov cr3, {}", in(reg) flush_val, options(nostack, preserves_flags));
                }
            } else {
                // Temporär über KERNEL_MASTER_PML4 + Ziel-PCID ohne Bit 63 flushen,
                // dann ursprünglichen CR3 mit NOFLUSH wiederherstellen.
                let master = crate::mm::kernel_master_pml4_phys() & !0xFFF;
                if master != 0 {
                    let flush_val = master | target_pcid;
                    let restore_val = (old_cr3 & !CR3_PCID_NOFLUSH) | CR3_PCID_NOFLUSH;
                    unsafe {
                        core::arch::asm!(
                            "mov cr3, {flush}",
                            "mov cr3, {restore}",
                            flush = in(reg) flush_val,
                            restore = in(reg) restore_val,
                            options(nostack, preserves_flags)
                        );
                    }
                }
            }
        }
        _ => {
            let cur: u64;
            unsafe {
                core::arch::asm!("mov {}, cr3", out(reg) cur, options(nomem, nostack, preserves_flags));
                core::arch::asm!("mov cr3, {}", in(reg) (cur & !CR3_PCID_NOFLUSH), options(nostack, preserves_flags));
            }
        }
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub fn tlb_flush_pcid(_pcid: u16) {}

/// Invalidiert eine einzelne virtuelle Adresse `vaddr` für `pcid` (3-stufiges Dispatch).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub fn tlb_flush_vaddr(pcid: u16, vaddr: u64) {
    let c = caps();
    match c.tlb_strategy() {
        TlbFlushStrategy::PcidInvpcid if pcide_enabled() => {
            #[cfg(not(feature = "target-a1181"))]
            unsafe {
                // Type 0: Individual-Address Invalidation für `(pcid, vaddr)`.
                raw_invpcid(0, pcid, vaddr);
            }
            #[cfg(feature = "target-a1181")]
            {
                let _ = (pcid, vaddr);
            }
        }
        TlbFlushStrategy::PcidCr3Reload if pcide_enabled() => {
            let old_cr3: u64;
            unsafe {
                core::arch::asm!("mov {}, cr3", out(reg) old_cr3, options(nomem, nostack, preserves_flags));
            }
            if (old_cr3 & 0x0FFF) == ((pcid & 0x0FFF) as u64) {
                unsafe {
                    core::arch::asm!("invlpg [{}]", in(reg) vaddr, options(nostack, preserves_flags));
                }
            } else {
                tlb_flush_pcid(pcid);
            }
        }
        _ => unsafe {
            core::arch::asm!("invlpg [{}]", in(reg) vaddr, options(nostack, preserves_flags));
        },
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub fn tlb_flush_vaddr(_pcid: u16, _vaddr: u64) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tlb_strategy_and_scheduler_caps_matrix_a1181_to_a1708() {
        // A1181 (Core 2 Duo Merom/Penryn): max basic leaf 0x0A, kein PCID/SMEP/SMAP/XSAVE/ARAT/TSC-Deadline.
        let a1181 = CpuSecurityCaps::from_cpuid_leaves_ex(0x0008_E3BD, 0x0A, 0x0, 0, 0, 0, false);
        assert!(!a1181.has_pcid);
        assert!(!a1181.has_invpcid);
        assert!(!a1181.has_smep);
        assert!(!a1181.has_smap);
        assert!(!a1181.has_xsave);
        assert!(!a1181.has_xsaveopt);
        assert!(!a1181.has_arat);
        assert!(!a1181.has_tsc_deadline);
        assert!(!a1181.has_invariant_tsc);
        assert!(!a1181.has_x2apic);
        assert_eq!(a1181.xsave_area_bytes, 512);
        assert_eq!(a1181.tlb_strategy(), TlbFlushStrategy::LegacyCr3Reload);
        assert_eq!(a1181.cr4_enable_mask(true), 0);

        // A1278 / A1425 (Ivy Bridge): PCID + XSAVE/XSAVEOPT + AVX + FSGSBASE + SMEP + ARAT + TSC-Deadline, kein INVPCID/SMAP.
        let ivy_leaf1_ecx = (1 << 17) | (1 << 21) | (1 << 24) | (1 << 26) | (1 << 28);
        let ivy_leaf7_ebx = (1 << 0) | (1 << 7);
        let a1278 = CpuSecurityCaps::from_cpuid_leaves_ex(
            ivy_leaf1_ecx,
            0x0D,
            1 << 2,
            ivy_leaf7_ebx,
            832,
            1,
            true,
        );
        assert!(a1278.has_pcid);
        assert!(!a1278.has_invpcid);
        assert!(a1278.has_smep);
        assert!(!a1278.has_smap);
        assert!(a1278.has_fsgsbase);
        assert!(a1278.has_xsave);
        assert!(a1278.has_xsaveopt);
        assert!(a1278.has_arat);
        assert!(a1278.has_tsc_deadline);
        assert!(a1278.has_invariant_tsc);
        assert!(a1278.has_x2apic);
        assert_eq!(a1278.xsave_area_bytes, 832);
        assert_eq!(a1278.tlb_strategy(), TlbFlushStrategy::PcidCr3Reload);
        assert_eq!(
            a1278.cr4_enable_mask(true),
            CR4_FSGSBASE | CR4_SMEP | CR4_PCIDE
        );
        // Bei CR3[11:0] != 0 darf CR4.PCIDE niemals gesetzt werden (sonst #GP!).
        assert_eq!(a1278.cr4_enable_mask(false), CR4_FSGSBASE | CR4_SMEP);

        // A1502 (Broadwell) & A1708 (Kaby Lake): +INVPCID, +SMAP, +ARAT, +TSC-Deadline, +XSAVEOPT, +x2APIC.
        let bdw_leaf1_ecx = (1 << 17) | (1 << 21) | (1 << 24) | (1 << 26) | (1 << 28);
        let bdw_leaf7_ebx = (1 << 0) | (1 << 7) | (1 << 10) | (1 << 20);
        for max_leaf in [0x14u32, 0x16u32] {
            let cap = CpuSecurityCaps::from_cpuid_leaves_ex(
                bdw_leaf1_ecx,
                max_leaf,
                1 << 2,
                bdw_leaf7_ebx,
                832,
                1,
                true,
            );
            assert!(cap.has_pcid);
            assert!(cap.has_invpcid);
            assert!(cap.has_smep);
            assert!(cap.has_smap);
            assert!(cap.has_xsaveopt);
            assert!(cap.has_arat);
            assert!(cap.has_tsc_deadline);
            assert!(cap.has_invariant_tsc);
            assert!(cap.has_x2apic);
            assert_eq!(cap.tlb_strategy(), TlbFlushStrategy::PcidInvpcid);
            assert_eq!(
                cap.cr4_enable_mask(true),
                CR4_FSGSBASE | CR4_SMEP | CR4_SMAP | CR4_PCIDE
            );
        }

        // XSAVEOPT darf niemals ohne XSAVE oder bei max_basic_leaf < 0x0D gemeldet werden.
        let no_xsaveopt = CpuSecurityCaps::from_cpuid_leaves_ex(0, 0x0D, 0, 0, 0, 1, false);
        assert!(!no_xsaveopt.has_xsaveopt);
        // ARAT darf niemals bei max_basic_leaf < 6 gemeldet werden.
        let no_arat = CpuSecurityCaps::from_cpuid_leaves_ex(0, 5, 1 << 2, 0, 0, 0, false);
        assert!(!no_arat.has_arat);
        // Bestehender 4-Argument-Wrapper bleibt konsistent.
        let legacy = CpuSecurityCaps::from_cpuid_leaves(ivy_leaf1_ecx, 0x0D, ivy_leaf7_ebx, 832);
        assert!(legacy.has_pcid);
        assert!(!legacy.has_arat);
        assert!(!legacy.has_xsaveopt);
    }
}
