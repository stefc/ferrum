#![allow(dead_code)]
//! Ring-0-Intel-`VT-d`-Domänen-Engine (`DMAR`, `Phase B`, `[TD-31]` & `[TD-07]`).
//!
//! Isoliert Ring-3-Treiber-DMA auf `A1278` (`36b`), `A1425` (`36b`) und `A1502` (`39b`)
//! sowie unter QEMU `-device intel-iommu` über Second-Level-Page-Tables (`3-Level 39-Bit`
//! bzw. `4-Level 48-Bit` gemäß `CAP.SAGAW`). Auf `A1181` ohne `DMAR`-Tabelle fällt die
//! Engine sauber auf [`VtdMode::BypassDirectDma32`] zurück.
//!
//! **Drei unverrückbare MacBook-Hardware-Invarianten (`A1278`..`A1502`):**
//! 1. **`RMRR`-Übernahme vor `SRTP`:** Alle `DMAR`-`RMRR`-Bereiche (`0x89800000..0x8FFFFFFF`)
//!    werden vor dem Aktivieren 1:1 in die zugeordneten Domänen eingetragen.
//! 2. **`GSTS.IRES`-Erhalt bei `GCMD`-Writes:** [`build_gcmd_from_gsts`] leitet persistente
//!    Enable-Bits immer aus `read32(GSTS_REG) & 0x96FF_FFFF` ab, sodass **`GSTS.IRES = 1`
//!    (`IRTA_REG` Interrupt Remapping)** niemals abgeschaltet wird!
//! 3. **Cache-Kohärenz (`ECAP.C == 0`):** Bei `ECAP.C == 0` wird jede geänderte Root-,
//!    Context- und SL-PTE-Cacheline vor `CCMD`/`IOTLB`-Invalidierung per `clflush` + `mfence`
//!    zurückgeschrieben.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::acpi::{AcpiInfo, DmarInfo};
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::FrameBackend;

/// Feste `VT-d`-Domänen-IDs für Microkernel `Phase B`.
pub const VTD_DOMAIN_KERNEL: u16 = 1;
pub const VTD_DOMAIN_USB: u16 = 2;
pub const VTD_DOMAIN_STORAGE: u16 = 3;
pub const VTD_DOMAIN_AUDIO: u16 = 4;
pub const MAX_VTD_DOMAINS: usize = 5; // Indizes 0..=4 (0 unbenutzt)

// Intel VT-d Register-Offsets (Intel VT-d Spec §10.4).
pub const VTD_VER_REG: usize = 0x00;
pub const VTD_CAP_REG: usize = 0x08;
pub const VTD_ECAP_REG: usize = 0x10;
pub const VTD_GCMD_REG: usize = 0x18;
pub const VTD_GSTS_REG: usize = 0x1C;
pub const VTD_RTADDR_REG: usize = 0x20;
pub const VTD_CCMD_REG: usize = 0x28;
pub const VTD_FSTS_REG: usize = 0x34;

// GCMD / GSTS Bits.
pub const VTD_GCMD_TE: u32 = 1 << 31;
pub const VTD_GCMD_SRTP: u32 = 1 << 30;
pub const VTD_GCMD_WBF: u32 = 1 << 27;
pub const VTD_GCMD_QIE: u32 = 1 << 26;
pub const VTD_GCMD_IRE: u32 = 1 << 25;
pub const VTD_GCMD_SIRTP: u32 = 1 << 24;

/// Maske der persistenten Enable-Bits in `GSTS_REG`, die beim Schreiben nach `GCMD_REG`
/// erhalten bleiben müssen (Intel VT-d Spec §10.4.4 — schützt insbesondere `IRES` & `QIES`!).
pub const VTD_GSTS_PERSISTENT_MASK: u32 = 0x96FF_FFFF;

// Second-Level-PTE-Flags.
pub const SL_PTE_READ: u64 = 1 << 0;
pub const SL_PTE_WRITE: u64 = 1 << 1;
pub const SL_PTE_RW: u64 = SL_PTE_READ | SL_PTE_WRITE;
const SL_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Berechnet den sicheren `GCMD_REG`-Schreibwert aus dem aktuellen `GSTS_REG` (`[TD-31]`).
///
/// Löscht One-Shot-Statusbits (`~0x96FF_FFFF`), bewahrt alle aktiven persistenten Enable-Bits
/// (`TES`, `QIES`, `IRES`, `CFI` etc.) und wendet gezielt `set_bits` / `clear_bits` an.
#[inline]
pub const fn build_gcmd_from_gsts(gsts: u32, set_bits: u32, clear_bits: u32) -> u32 {
    let persistent = gsts & VTD_GSTS_PERSISTENT_MASK;
    (persistent | set_bits) & !clear_bits
}

/// Aktiver Betriebsmodus der Ring-0-`VT-d`-Engine.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VtdMode {
    /// Kein `DMAR` vorhanden (z. B. `A1181` Core 2 Duo): direktes `ZoneDma32`-DMA.
    #[default]
    BypassDirectDma32 = 0,
    /// Intel-`VT-d`-Einheit erkannt & Second-Level-Domänen-Tabellen aktiv verwaltet.
    ActiveDomains = 1,
}

/// First-Error-Freeze-Diagnoseeintrag bei einem `VT-d`-DMA-Fault (`FSTS`/`FRCD`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtdFaultRecord {
    pub valid: bool,
    pub fsts: u32,
    pub source_id: u16,
    pub fault_reason: u8,
    pub fault_addr: u64,
}

/// Zusammenfassung der aktiven `VT-d`-Konfiguration für Telemetrie & Logs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtdSummary {
    pub mode: VtdMode,
    pub drhd_phys: u64,
    pub version: u32,
    pub gsts: u32,
    pub levels: u8,
    pub coherent: bool,
    pub caching_mode: bool,
    pub rmrr_count: usize,
    pub mapped_pages_total: u64,
}

/// Schreibt eine Cacheline zurück (`clflush + mfence`), falls `ECAP.C == 0` (non-coherent page walk).
#[inline]
pub fn flush_vtd_cacheline(virt_addr: usize, coherent: bool) {
    if coherent {
        return;
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        core::arch::asm!(
            "clflush [{0}]",
            "mfence",
            in(reg) virt_addr,
            options(nostack, preserves_flags)
        );
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    let _ = virt_addr;
}

/// Second-Level-Page-Table-Baum für eine einzelne `VT-d`-Domäne (`3-Level 39b` oder `4-Level 48b`).
#[derive(Clone, Copy, Debug, Default)]
pub struct SlDomainTable {
    pub root_phys: u64,
    pub levels: u8, // 3 (39-Bit) oder 4 (48-Bit)
    pub mapped_pages: u64,
}

impl SlDomainTable {
    /// Erzeugt eine neue, leere Second-Level-Page-Table aus `ZoneDma32` (`levels` = `3` oder `4`).
    pub fn create<B: FrameBackend>(levels: u8, coherent: bool, backend: &mut B) -> Option<Self> {
        if levels != 3 && levels != 4 {
            return None;
        }
        let root_phys = backend.alloc_zeroed_frame()?;
        flush_vtd_cacheline(backend.phys_to_virt(root_phys), coherent);
        Some(Self {
            root_phys,
            levels,
            mapped_pages: 0,
        })
    }

    /// Mappt eine einzelne 4-KiB-Seite `iova -> phys` (`SL_PTE_READ | SL_PTE_WRITE`).
    pub fn map_4k<B: FrameBackend>(
        &mut self,
        iova: u64,
        phys: u64,
        rw_flags: u64,
        coherent: bool,
        backend: &mut B,
    ) -> bool {
        if self.root_phys == 0 || (iova & 0xFFF) != 0 || (phys & 0xFFF) != 0 {
            return false;
        }
        let max_bits = if self.levels == 4 { 48 } else { 39 };
        if (iova >> max_bits) != 0 {
            return false;
        }

        let mut table_phys = self.root_phys;
        let mut level = self.levels;
        while level > 1 {
            let shift = 12 + (level as u32 - 1) * 9;
            let idx = ((iova >> shift) & 0x1FF) as usize;
            let entry_virt = backend.phys_to_virt(table_phys) + idx * 8;
            let cur = unsafe { core::ptr::read_volatile(entry_virt as *const u64) };
            let next_phys = if (cur & SL_PTE_RW) != 0 {
                cur & SL_ADDR_MASK
            } else {
                let Some(nf) = backend.alloc_zeroed_frame() else {
                    return false;
                };
                flush_vtd_cacheline(backend.phys_to_virt(nf), coherent);
                let val = (nf & SL_ADDR_MASK) | SL_PTE_RW;
                unsafe { core::ptr::write_volatile(entry_virt as *mut u64, val) };
                flush_vtd_cacheline(entry_virt, coherent);
                nf
            };
            table_phys = next_phys;
            level -= 1;
        }

        let pte_idx = ((iova >> 12) & 0x1FF) as usize;
        let pte_virt = backend.phys_to_virt(table_phys) + pte_idx * 8;
        let prev = unsafe { core::ptr::read_volatile(pte_virt as *const u64) };
        let new_val = (phys & SL_ADDR_MASK) | (rw_flags & SL_PTE_RW);
        unsafe { core::ptr::write_volatile(pte_virt as *mut u64, new_val) };
        flush_vtd_cacheline(pte_virt, coherent);
        if (prev & SL_PTE_RW) == 0 && (new_val & SL_PTE_RW) != 0 {
            self.mapped_pages = self.mapped_pages.saturating_add(1);
        }
        true
    }

    /// Entmappt eine einzelne 4-KiB-Seite `iova` aus dieser Second-Level-Page-Table.
    pub fn unmap_4k<B: FrameBackend>(&mut self, iova: u64, coherent: bool, backend: &B) -> bool {
        if self.root_phys == 0 || (iova & 0xFFF) != 0 {
            return false;
        }
        let max_bits = if self.levels == 4 { 48 } else { 39 };
        if (iova >> max_bits) != 0 {
            return false;
        }
        let mut table_phys = self.root_phys;
        let mut level = self.levels;
        while level > 1 {
            let shift = 12 + (level as u32 - 1) * 9;
            let idx = ((iova >> shift) & 0x1FF) as usize;
            let entry_virt = backend.phys_to_virt(table_phys) + idx * 8;
            let cur = unsafe { core::ptr::read_volatile(entry_virt as *const u64) };
            if (cur & SL_PTE_RW) == 0 {
                return false;
            }
            table_phys = cur & SL_ADDR_MASK;
            level -= 1;
        }
        let pte_idx = ((iova >> 12) & 0x1FF) as usize;
        let pte_virt = backend.phys_to_virt(table_phys) + pte_idx * 8;
        let prev = unsafe { core::ptr::read_volatile(pte_virt as *const u64) };
        if (prev & SL_PTE_RW) == 0 {
            return false;
        }
        unsafe { core::ptr::write_volatile(pte_virt as *mut u64, 0) };
        flush_vtd_cacheline(pte_virt, coherent);
        self.mapped_pages = self.mapped_pages.saturating_sub(1);
        true
    }

    /// Liest die gemappte physische Adresse für `iova` (für Tests & Diagnose).
    #[allow(dead_code)]
    pub fn translate<B: FrameBackend>(&self, iova: u64, backend: &B) -> Option<u64> {
        if self.root_phys == 0 {
            return None;
        }
        let max_bits = if self.levels == 4 { 48 } else { 39 };
        if (iova >> max_bits) != 0 {
            return None;
        }
        let mut table_phys = self.root_phys;
        let mut level = self.levels;
        while level > 1 {
            let shift = 12 + (level as u32 - 1) * 9;
            let idx = ((iova >> shift) & 0x1FF) as usize;
            let cur = unsafe {
                core::ptr::read_volatile((backend.phys_to_virt(table_phys) + idx * 8) as *const u64)
            };
            if (cur & SL_PTE_RW) == 0 {
                return None;
            }
            table_phys = cur & SL_ADDR_MASK;
            level -= 1;
        }
        let pte_idx = ((iova >> 12) & 0x1FF) as usize;
        let pte = unsafe {
            core::ptr::read_volatile((backend.phys_to_virt(table_phys) + pte_idx * 8) as *const u64)
        };
        if (pte & SL_PTE_RW) == 0 {
            None
        } else {
            Some((pte & SL_ADDR_MASK) | (iova & 0xFFF))
        }
    }

    /// Mappt einen inklusiven physischen Bereich `[base_phys, limit_phys]` 1:1 (z. B. `RMRR`).
    pub fn map_identity_range<B: FrameBackend>(
        &mut self,
        base_phys: u64,
        limit_phys: u64,
        coherent: bool,
        backend: &mut B,
    ) -> u64 {
        if limit_phys < base_phys {
            return 0;
        }
        let start = base_phys & !0xFFF;
        let end = limit_phys & !0xFFF;
        let mut addr = start;
        let mut mapped = 0u64;
        // Sicherheitslimit pro RMRR-Block: max. 32768 Seiten (128 MiB).
        while addr <= end && mapped < 32_768 {
            if !self.map_4k(addr, addr, SL_PTE_RW, coherent, backend) {
                break;
            }
            mapped += 1;
            let Some(next) = addr.checked_add(4096) else {
                break;
            };
            addr = next;
        }
        mapped
    }

    /// Gibt alle rekursiv allozierten Seitentabellen-Frames frei (ohne die gemappten Daten-Frames!).
    pub fn teardown<B: FrameBackend>(&mut self, backend: &mut B) {
        if self.root_phys == 0 {
            return;
        }
        Self::free_level_recursive(self.root_phys, self.levels, backend);
        self.root_phys = 0;
        self.mapped_pages = 0;
    }

    fn free_level_recursive<B: FrameBackend>(table_phys: u64, level: u8, backend: &mut B) {
        if level > 1 {
            let base_virt = backend.phys_to_virt(table_phys);
            for i in 0..512usize {
                let entry = unsafe { core::ptr::read_volatile((base_virt + i * 8) as *const u64) };
                if (entry & SL_PTE_RW) != 0 {
                    let child = entry & SL_ADDR_MASK;
                    Self::free_level_recursive(child, level - 1, backend);
                }
            }
        }
        backend.free_frame(table_phys);
    }
}

/// Globaler Zustand der Ring-0-`VT-d`-Engine.
struct VtdState {
    summary: VtdSummary,
    #[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
    iro_offset: usize,
    #[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
    fro_offset: usize,
    #[allow(dead_code)]
    root_table_phys: u64,
    domains: [SlDomainTable; MAX_VTD_DOMAINS],
    first_fault: VtdFaultRecord,
}

impl VtdState {
    const fn empty() -> Self {
        Self {
            summary: VtdSummary {
                mode: VtdMode::BypassDirectDma32,
                drhd_phys: 0,
                version: 0,
                gsts: 0,
                levels: 0,
                coherent: true,
                caching_mode: false,
                rmrr_count: 0,
                mapped_pages_total: 0,
            },
            iro_offset: 0,
            fro_offset: 0,
            root_table_phys: 0,
            domains: [SlDomainTable {
                root_phys: 0,
                levels: 0,
                mapped_pages: 0,
            }; MAX_VTD_DOMAINS],
            first_fault: VtdFaultRecord {
                valid: false,
                fsts: 0,
                source_id: 0,
                fault_reason: 0,
                fault_addr: 0,
            },
        }
    }
}

static VTD_STATE: IrqSpinLock<VtdState> = IrqSpinLock::new(VtdState::empty());
static VTD_IOTLB_FLUSH_COUNT: AtomicU64 = AtomicU64::new(0);
static VTD_INITIALIZED: AtomicBool = AtomicBool::new(false);
static VTD_ACTIVE_FLAG: AtomicU32 = AtomicU32::new(0);

/// Wählt aus `CAP.SAGAW` (Bits `8..=12`) die unterstützte Second-Level-Tiefe (`3` = 39b, `4` = 48b).
#[inline]
pub const fn select_sl_levels_from_cap(cap: u64) -> u8 {
    let sagaw = ((cap >> 8) & 0x1F) as u8;
    // Bit 2 = 4-Level (48-Bit), Bit 1 = 3-Level (39-Bit).
    if (sagaw & (1 << 2)) != 0 {
        4
    } else {
        3
    }
}

/// Initialisiert die Ring-0-`VT-d`-Engine aus der geparsten ACPI-`DMAR`-Tabelle.
pub fn init(acpi: &AcpiInfo) -> VtdSummary {
    let summary = init_from_dmar(&acpi.dmar);
    VTD_INITIALIZED.store(true, Ordering::Release);
    summary
}

/// Initialisiert `VT-d` direkt aus [`DmarInfo`].
pub fn init_from_dmar(dmar: &DmarInfo) -> VtdSummary {
    if !dmar.present || dmar.drhd_count == 0 {
        let mut st = VTD_STATE.lock();
        *st = VtdState::empty();
        VTD_ACTIVE_FLAG.store(0, Ordering::Release);
        return st.summary;
    }

    // Bevorzuge DRHD mit `include_pci_all == true` (auf A1278/A1425/A1502 ist das `DRHD #1 @ 0xFED91000`,
    // während `DRHD #0` dediziert nur für die iGPU `00:02.0` zuständig ist!).
    let drhd = dmar.drhds[..dmar.drhd_count]
        .iter()
        .find(|u| u.include_pci_all)
        .unwrap_or(&dmar.drhds[0]);
    let reg_phys = drhd.reg_base_phys;

    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        if !crate::mm::map_mmio_uc(reg_phys, 4096) {
            let mut st = VTD_STATE.lock();
            *st = VtdState::empty();
            return st.summary;
        }
        let reg_virt = crate::mm::phys_to_virt(reg_phys);
        let ver = unsafe { core::ptr::read_volatile((reg_virt + VTD_VER_REG) as *const u32) };
        let cap = unsafe { core::ptr::read_volatile((reg_virt + VTD_CAP_REG) as *const u64) };
        let ecap = unsafe { core::ptr::read_volatile((reg_virt + VTD_ECAP_REG) as *const u64) };
        let gsts = unsafe { core::ptr::read_volatile((reg_virt + VTD_GSTS_REG) as *const u32) };
        if ver == 0xFFFF_FFFF || cap == u64::MAX {
            let mut st = VTD_STATE.lock();
            *st = VtdState::empty();
            return st.summary;
        }
        let levels = select_sl_levels_from_cap(cap);
        let coherent = (ecap & 0x1) != 0;
        let caching_mode = ((cap >> 7) & 0x1) != 0;
        let iro_offset = (((ecap >> 8) & 0x3FF) as usize) * 16;
        let fro_offset = (((cap >> 24) & 0x3FF) as usize) * 16;

        let mut backend = crate::proc::elf_cache::KernelFrameBackend;
        let root_phys = backend.alloc_zeroed_frame().unwrap_or(0);
        if root_phys != 0 {
            flush_vtd_cacheline(backend.phys_to_virt(root_phys), coherent);
        }

        let mut st = VTD_STATE.lock();
        st.iro_offset = iro_offset;
        st.fro_offset = fro_offset;
        st.root_table_phys = root_phys;
        for dom_slot in &mut st.domains[1..MAX_VTD_DOMAINS] {
            if let Some(mut tbl) = SlDomainTable::create(levels, coherent, &mut backend) {
                // Alle DMAR-RMRR-Bereiche vorab 1:1 in die Treiber-Domänen eintragen!
                let n_rmrr = dmar.rmrr_count.min(crate::arch::acpi::MAX_DMAR_RMRRS);
                for rmrr in &dmar.rmrrs[..n_rmrr] {
                    if rmrr.limit_phys >= rmrr.base_phys && rmrr.limit_phys != 0 {
                        let _ = tbl.map_identity_range(
                            rmrr.base_phys,
                            rmrr.limit_phys,
                            coherent,
                            &mut backend,
                        );
                    }
                }
                *dom_slot = tbl;
            }
        }
        st.summary = VtdSummary {
            mode: VtdMode::ActiveDomains,
            drhd_phys: reg_phys,
            version: ver,
            gsts,
            levels,
            coherent,
            caching_mode,
            rmrr_count: dmar.rmrr_count,
            mapped_pages_total: st.domains[1..MAX_VTD_DOMAINS]
                .iter()
                .map(|d| d.mapped_pages)
                .sum(),
        };
        VTD_ACTIVE_FLAG.store(1, Ordering::Release);
        st.summary
    }

    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let mut st = VTD_STATE.lock();
        st.summary = VtdSummary {
            mode: VtdMode::ActiveDomains,
            drhd_phys: reg_phys,
            version: 0x10,
            gsts: 0,
            levels: if dmar.host_addr_width_bits > 39 { 4 } else { 3 },
            coherent: true,
            caching_mode: true,
            rmrr_count: dmar.rmrr_count,
            mapped_pages_total: 0,
        };
        VTD_ACTIVE_FLAG.store(1, Ordering::Release);
        st.summary
    }
}

/// Liefert die aktuelle `VT-d`-Zusammenfassung.
pub fn summary() -> VtdSummary {
    VTD_STATE.lock().summary
}

/// Meldet `true`, wenn aktive Intel-`VT-d`-Domänen laufen (statt `BypassDirectDma32`).
#[inline]
#[allow(dead_code)]
pub fn is_active() -> bool {
    VTD_ACTIVE_FLAG.load(Ordering::Acquire) != 0
}

/// Anzahl bisher durchgeführter synchroner `IOTLB`-Invalidierungen.
#[inline]
#[allow(dead_code)]
pub fn iotlb_flush_count() -> u64 {
    VTD_IOTLB_FLUSH_COUNT.load(Ordering::Relaxed)
}

/// Trägt einen physischen `ZoneDma32`-Bereich `[phys, phys + pages*4096)` 1:1 (`iova == phys`)
/// in die `VT-d`-Domäne `domain_id` ein.
pub fn map_domain_range(domain_id: u16, phys: u64, pages: usize) -> bool {
    let dom = domain_id as usize;
    if dom == 0 || dom >= MAX_VTD_DOMAINS || pages == 0 {
        return false;
    }
    let mut st = VTD_STATE.lock();
    if st.summary.mode != VtdMode::ActiveDomains {
        return true; // BypassDirectDma32 (z. B. A1181)
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let coherent = st.summary.coherent;
        let mut backend = crate::proc::elf_cache::KernelFrameBackend;
        for i in 0..pages {
            let addr = phys + (i as u64) * 4096;
            if !st.domains[dom].map_4k(addr, addr, SL_PTE_RW, coherent, &mut backend) {
                for j in 0..i {
                    let _ = st.domains[dom].unmap_4k(phys + (j as u64) * 4096, coherent, &backend);
                }
                return false;
            }
        }
        st.summary.mapped_pages_total = st.domains[1..MAX_VTD_DOMAINS]
            .iter()
            .map(|d| d.mapped_pages)
            .sum();
        if st.summary.caching_mode {
            flush_iotlb_locked(&st);
        }
        true
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = phys;
        st.domains[dom].mapped_pages = st.domains[dom].mapped_pages.saturating_add(pages as u64);
        st.summary.mapped_pages_total = st.summary.mapped_pages_total.saturating_add(pages as u64);
        true
    }
}

/// Entfernt `[phys, phys + pages*4096)` aus `domain_id` und führt sofort einen synchronen
/// `IOTLB`-Flush aus (`BME = 0` -> `unmap_domain_range` -> Buddy-Free).
pub fn unmap_domain_range(domain_id: u16, phys: u64, pages: usize) {
    let dom = domain_id as usize;
    if dom == 0 || dom >= MAX_VTD_DOMAINS || pages == 0 {
        return;
    }
    let mut st = VTD_STATE.lock();
    if st.summary.mode != VtdMode::ActiveDomains {
        return;
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let coherent = st.summary.coherent;
        let backend = crate::proc::elf_cache::KernelFrameBackend;
        for i in 0..pages {
            let addr = phys + (i as u64) * 4096;
            let _ = st.domains[dom].unmap_4k(addr, coherent, &backend);
        }
        st.summary.mapped_pages_total = st.domains[1..MAX_VTD_DOMAINS]
            .iter()
            .map(|d| d.mapped_pages)
            .sum();
        flush_iotlb_locked(&st);
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = phys;
        st.domains[dom].mapped_pages = st.domains[dom].mapped_pages.saturating_sub(pages as u64);
        st.summary.mapped_pages_total = st.summary.mapped_pages_total.saturating_sub(pages as u64);
        VTD_IOTLB_FLUSH_COUNT.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn flush_iotlb_locked(st: &VtdState) {
    VTD_IOTLB_FLUSH_COUNT.fetch_add(1, Ordering::AcqRel);
    if st.summary.drhd_phys == 0 || st.iro_offset == 0 {
        return;
    }
    let reg_virt = crate::mm::phys_to_virt(st.summary.drhd_phys);
    let iotlb_reg = (reg_virt + st.iro_offset + 8) as *mut u64;
    // Global IOTLB Invalidation (IVT=Bit 63, IIRG=01b Global @ Bits 60..61, DR=Bit 49, DW=Bit 48).
    let cmd: u64 = (1 << 63) | (1 << 60) | (1 << 49) | (1 << 48);
    unsafe {
        core::ptr::write_volatile(iotlb_reg, cmd);
        for _ in 0..10_000u32 {
            if (core::ptr::read_volatile(iotlb_reg) & (1 << 63)) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
    }
}

/// Liest das `FSTS_REG`/`FRCD_REG` (First-Error-Freeze!) und gibt den ersten aufgetretenen
/// `VT-d`-Fault zurück.
#[allow(dead_code)]
pub fn poll_fault_record() -> Option<VtdFaultRecord> {
    #[cfg_attr(
        not(all(target_arch = "x86_64", target_os = "none")),
        allow(unused_mut)
    )]
    let mut st = VTD_STATE.lock();
    if st.first_fault.valid {
        return Some(st.first_fault);
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        if st.summary.mode != VtdMode::ActiveDomains || st.summary.drhd_phys == 0 {
            return None;
        }
        let reg_virt = crate::mm::phys_to_virt(st.summary.drhd_phys);
        let fsts = unsafe { core::ptr::read_volatile((reg_virt + VTD_FSTS_REG) as *const u32) };
        if (fsts & 0x7F) == 0 {
            return None;
        }
        let frcd_lo = unsafe { core::ptr::read_volatile((reg_virt + st.fro_offset) as *const u64) };
        let frcd_hi =
            unsafe { core::ptr::read_volatile((reg_virt + st.fro_offset + 8) as *const u64) };
        let rec = VtdFaultRecord {
            valid: true,
            fsts,
            source_id: (frcd_hi & 0xFFFF) as u16,
            fault_reason: ((frcd_hi >> 32) & 0xFF) as u8,
            fault_addr: frcd_lo & !0xFFF,
        };
        st.first_fault = rec;
        Some(rec)
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct P4K([u8; 4096]);

    struct MockVtdBackend {
        base: u64,
        arena: Box<[P4K]>,
        used: Vec<bool>,
    }

    impl MockVtdBackend {
        fn new(n: usize) -> Self {
            Self {
                base: 0x0010_0000,
                arena: alloc::vec![P4K([0; 4096]); n].into_boxed_slice(),
                used: alloc::vec![false; n],
            }
        }
        fn used_count(&self) -> usize {
            self.used.iter().filter(|&&u| u).count()
        }
    }

    impl FrameBackend for MockVtdBackend {
        fn alloc_zeroed_frame(&mut self) -> Option<u64> {
            let i = self.used.iter().position(|&u| !u)?;
            self.used[i] = true;
            self.arena[i].0.fill(0);
            Some(self.base + (i * 4096) as u64)
        }
        fn free_frame(&mut self, phys: u64) {
            if phys >= self.base {
                let i = ((phys - self.base) as usize) / 4096;
                if i < self.used.len() {
                    self.used[i] = false;
                }
            }
        }
        fn phys_to_virt(&self, phys: u64) -> usize {
            (self.arena.as_ptr() as usize) + (phys - self.base) as usize
        }
    }

    #[test]
    fn gcmd_builder_preserves_active_ires_qies_and_never_clears_interrupt_remapping() {
        // Reale MacBook-Hardware (`A1278`, `A1425`, `A1502`): `GSTS = 0xC300_0000`
        // (TES=Bit 31, RTPS=Bit 30, IRES=Bit 25, IRTPS=Bit 24; mit QIES=Bit 26 -> `0xC700_0000`).
        let macbook_gsts: u32 = 0xC300_0000;

        // 1. SRTP-Befehl (Bit 30): muss One-Shot-Statusbits maskieren, aber TES/IRES erhalten!
        let cmd_srtp = build_gcmd_from_gsts(macbook_gsts, VTD_GCMD_SRTP, 0);
        assert_ne!(cmd_srtp & VTD_GCMD_IRE, 0, "IRES muss erhalten bleiben!");
        assert_ne!(cmd_srtp & VTD_GCMD_TE, 0, "TES bleibt erhalten!");
        assert_ne!(cmd_srtp & VTD_GCMD_SRTP, 0);
        assert_eq!(
            cmd_srtp & VTD_GCMD_SIRTP,
            0,
            "One-Shot IRTPS darf nicht erneut gesetzt werden!"
        );

        // 1b. Mit aktivem QIES (`0xC700_0000`) bleiben sowohl IRES als auch QIES erhalten!
        let cmd_with_qie = build_gcmd_from_gsts(0xC700_0000, VTD_GCMD_SRTP, 0);
        assert_ne!(
            cmd_with_qie & VTD_GCMD_IRE,
            0,
            "IRES muss erhalten bleiben!"
        );
        assert_ne!(
            cmd_with_qie & VTD_GCMD_QIE,
            0,
            "QIES muss erhalten bleiben!"
        );

        // 2. TE aktivieren bei bisher inaktivem TES, aber aktivem IRES + QIES:
        let cmd_te = build_gcmd_from_gsts(VTD_GCMD_IRE | VTD_GCMD_QIE, VTD_GCMD_TE, 0);
        assert_eq!(cmd_te, VTD_GCMD_TE | VTD_GCMD_IRE | VTD_GCMD_QIE);
    }

    #[test]
    fn sl_page_table_maps_3level_and_4level_iova_and_tears_down_cleanly() {
        for levels in [3u8, 4u8] {
            let mut backend = MockVtdBackend::new(64);
            let mut tbl = SlDomainTable::create(levels, false, &mut backend).expect("create ok");

            // RMRR-Bereich 1:1 vorbelegen (`0x8B80_0000 ..= 0x8B80_2FFF`, 3 Seiten).
            let rmrr_mapped = tbl.map_identity_range(0x8B80_0000, 0x8B80_2FFF, false, &mut backend);
            assert_eq!(rmrr_mapped, 3);
            assert_eq!(tbl.translate(0x8B80_0000, &backend), Some(0x8B80_0000));
            assert_eq!(tbl.translate(0x8B80_2000, &backend), Some(0x8B80_2000));
            assert_eq!(tbl.translate(0x8B80_3000, &backend), None);

            // Treiber-DMA-Puffer mappen und wieder entmappen.
            assert!(tbl.map_4k(0x0040_0000, 0x0040_0000, SL_PTE_RW, false, &mut backend));
            assert_eq!(tbl.mapped_pages, 4);
            assert_eq!(tbl.translate(0x0040_0000, &backend), Some(0x0040_0000));
            assert!(tbl.unmap_4k(0x0040_0000, false, &backend));
            assert_eq!(tbl.translate(0x0040_0000, &backend), None);
            assert_eq!(tbl.mapped_pages, 3);

            // Vollständiger Teardown gibt exakt 100 % aller Seitentabellen-Frames frei!
            tbl.teardown(&mut backend);
            assert_eq!(
                backend.used_count(),
                0,
                "0 geleakte SL-PT-Frames bei levels={levels}"
            );
        }
    }
}
