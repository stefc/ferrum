//! CPUID-geprüfte Sicherheits- und MMU-Fähigkeiten (`PCID`, `INVPCID`, `SMEP`, `SMAP`, `XSAVE`)
//! sowie 3-stufiges TLB-Invalidierungs-Dispatch für `A1181`..`A1502`.
//!
//! Hardware-Matrix:
//! - **A1181** (Core 2 Duo / Penryn): kein `PCID`, kein `INVPCID`, kein `SMEP`/`SMAP`, kein `XSAVE` (`FXSAVE` 512 B).
//! - **A1278 / A1425** (Ivy Bridge): `PCID` + `SMEP` + `FSGSBASE` + `XSAVE`, kein `INVPCID`, kein `SMAP`.
//! - **A1502** (Broadwell): `PCID` + `INVPCID` + `SMEP` + `SMAP` + `FSGSBASE` + `XSAVE`.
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

/// Erkannte CPU-Sicherheits-, MMU- und FPU-Fähigkeiten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuSecurityCaps {
    pub has_pcid: bool,
    pub has_invpcid: bool,
    pub has_smep: bool,
    pub has_smap: bool,
    pub has_fsgsbase: bool,
    pub has_xsave: bool,
    pub has_avx: bool,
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
            has_avx: false,
            xsave_area_bytes: 512,
        }
    }

    /// Dekodiert die CPUID-Rohwerte (`Leaf 1 ECX`, `max_basic_leaf`, `Leaf 7.0 EBX`,
    /// `Leaf 0x0D.0 EBX`) rein funktional (unit-testbar ohne Hardware-CPUID).
    pub const fn from_cpuid_leaves(
        leaf1_ecx: u32,
        max_basic_leaf: u32,
        leaf7_ebx: u32,
        leaf0d_ebx: u32,
    ) -> Self {
        let has_pcid = (leaf1_ecx & (1 << 17)) != 0;
        let has_xsave = (leaf1_ecx & (1 << 26)) != 0;
        let has_avx = (leaf1_ecx & (1 << 28)) != 0;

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

        let xsave_area_bytes = if has_xsave && max_basic_leaf >= 0x0D && leaf0d_ebx >= 512 {
            leaf0d_ebx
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
            has_avx,
            xsave_area_bytes,
        }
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
static CAPS_AVX: AtomicBool = AtomicBool::new(false);
static CAPS_XSAVE_BYTES: AtomicU32 = AtomicU32::new(512);
static PCIDE_ACTIVE: AtomicBool = AtomicBool::new(false);
static SMEP_ACTIVE: AtomicBool = AtomicBool::new(false);
static SMAP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Liest die realen `CPUID`-Blätter (`0`, `1`, `7.0`, `0x0D.0`) aus der CPU.
#[cfg(target_arch = "x86_64")]
pub fn detect_from_hardware() -> CpuSecurityCaps {
    let leaf0 = core::arch::x86_64::__cpuid_count(0, 0);
    let max_basic = leaf0.eax;
    let leaf1_ecx = if max_basic >= 1 {
        core::arch::x86_64::__cpuid_count(1, 0).ecx
    } else {
        0
    };
    let leaf7_ebx = if max_basic >= 7 {
        core::arch::x86_64::__cpuid_count(7, 0).ebx
    } else {
        0
    };
    let leaf0d_ebx = if max_basic >= 0x0D && (leaf1_ecx & (1 << 26)) != 0 {
        core::arch::x86_64::__cpuid_count(0x0D, 0).ebx
    } else {
        0
    };
    CpuSecurityCaps::from_cpuid_leaves(leaf1_ecx, max_basic, leaf7_ebx, leaf0d_ebx)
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
        has_avx: CAPS_AVX.load(Ordering::Relaxed),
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
    CAPS_AVX.store(c.has_avx, Ordering::Relaxed);
    CAPS_XSAVE_BYTES.store(c.xsave_area_bytes, Ordering::Relaxed);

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
    fn tlb_strategy_matches_a1181_ivy_and_broadwell_profiles() {
        // A1181 (Core 2 Duo Penryn): max basic leaf 0x0D nicht unterstützt, kein PCID/SMEP/SMAP/XSAVE.
        let a1181 = CpuSecurityCaps::from_cpuid_leaves(0x0008_E3BD, 0x0A, 0, 0);
        assert!(!a1181.has_pcid);
        assert!(!a1181.has_invpcid);
        assert!(!a1181.has_smep);
        assert!(!a1181.has_smap);
        assert!(!a1181.has_xsave);
        assert_eq!(a1181.xsave_area_bytes, 512);
        assert_eq!(a1181.tlb_strategy(), TlbFlushStrategy::LegacyCr3Reload);
        assert_eq!(a1181.cr4_enable_mask(true), 0);

        // A1278 / A1425 (Ivy Bridge): PCID + XSAVE + AVX + FSGSBASE + SMEP, kein INVPCID, kein SMAP.
        let ivy_leaf1_ecx = (1 << 17) | (1 << 26) | (1 << 28);
        let ivy_leaf7_ebx = (1 << 0) | (1 << 7);
        let a1278 = CpuSecurityCaps::from_cpuid_leaves(ivy_leaf1_ecx, 0x0D, ivy_leaf7_ebx, 832);
        assert!(a1278.has_pcid);
        assert!(!a1278.has_invpcid);
        assert!(a1278.has_smep);
        assert!(!a1278.has_smap);
        assert!(a1278.has_fsgsbase);
        assert!(a1278.has_xsave);
        assert_eq!(a1278.xsave_area_bytes, 832);
        assert_eq!(a1278.tlb_strategy(), TlbFlushStrategy::PcidCr3Reload);
        assert_eq!(
            a1278.cr4_enable_mask(true),
            CR4_FSGSBASE | CR4_SMEP | CR4_PCIDE
        );
        // Bei CR3[11:0] != 0 darf CR4.PCIDE niemals gesetzt werden (sonst #GP!).
        assert_eq!(a1278.cr4_enable_mask(false), CR4_FSGSBASE | CR4_SMEP);

        // A1502 (Broadwell): PCID + INVPCID + SMEP + SMAP + FSGSBASE + XSAVE/AVX.
        let bdw_leaf1_ecx = (1 << 17) | (1 << 26) | (1 << 28);
        let bdw_leaf7_ebx = (1 << 0) | (1 << 7) | (1 << 10) | (1 << 20);
        let a1502 = CpuSecurityCaps::from_cpuid_leaves(bdw_leaf1_ecx, 0x14, bdw_leaf7_ebx, 832);
        assert!(a1502.has_pcid);
        assert!(a1502.has_invpcid);
        assert!(a1502.has_smep);
        assert!(a1502.has_smap);
        assert_eq!(a1502.tlb_strategy(), TlbFlushStrategy::PcidInvpcid);
        assert_eq!(
            a1502.cr4_enable_mask(true),
            CR4_FSGSBASE | CR4_SMEP | CR4_SMAP | CR4_PCIDE
        );
    }
}
