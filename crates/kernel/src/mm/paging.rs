//! 4-Level-Paging (`PML4 -> PDPT -> PD -> PT`), `IA32_PAT` Write-Combining (`WC`)
//! und `W^X`-Speicherschutz für `ferrum-kernel`.
//!
//! Hardware-Besonderheiten unserer Zielgeräte:
//! - **A1278 / A1425 (Ivy Bridge):** `MAXPHYADDR = 36` Bit (`CPUID.80000008H:EAX[7:0]`).
//!   Bits `36..51` in Page-Table-Einträgen müssen `0` bleiben (`#PF RSVD`).
//! - **A1502 (Broadwell):** `MAXPHYADDR = 39` Bit.
//! - **2-MiB-HugePages:** Architektonisch immer verfügbar (`PDE.PS = 1`), reduziert
//!   den Seitentabellenbedarf für 16 GiB RAM auf ~64 KiB.
//! - **GOP-Framebuffer `UC -> WC`:** Auf allen drei MacBooks und in QEMU ist der
//!   Framebuffer per MTRR als `UC` markiert. `IA32_PAT` Eintrag `PA4 = WC (0x01)`
//!   überschreibt `MTRR = UC` effektiv zu **`Write-Combining (WC)`** (Intel SDM
//!   Vol. 3A, Tab. 11-7). Achtung: `PAT` liegt bei 4-KiB-PTEs auf **Bit 7**, bei
//!   2-MiB-PDEs jedoch auf **Bit 12**!

use crate::mm::buddy::{PhysRegion, PAGE_SIZE};

pub const HUGE_PAGE_2M: u64 = 2 * 1024 * 1024;

/// Basis der Higher-Half Direct Physical Map (`PML4[256]`, deckt `0..512 GiB` RAM/MMIO ab).
pub const DIRECT_PHYS_MAP_OFFSET: u64 = 0xFFFF_8000_0000_0000;
/// Virtueller Basis-Offset des Higher-Half-Kernels (`PML4[511]`, `code-model = "kernel"`).
pub const KERNEL_VIRT_OFFSET: u64 = 0xFFFF_FFFF_8000_0000;

/// Rechnet eine virtuelle Higher-Half-Kernel-Adresse (`>= KERNEL_VIRT_OFFSET`)
/// zurück in ihre physische Ladeadresse (`AT(ADDR(...) - KERNEL_VIRT_OFFSET)`).
#[inline]
pub const fn kernel_virt_to_phys(vaddr: u64) -> u64 {
    if vaddr >= KERNEL_VIRT_OFFSET {
        vaddr.wrapping_sub(KERNEL_VIRT_OFFSET)
    } else {
        vaddr
    }
}

// x86_64 Page-Table-Flags.
pub const PTE_PRESENT: u64 = 1 << 0;
pub const PTE_WRITABLE: u64 = 1 << 1;
/// Erlaubt Ring-3-Zugriff (erforderlich auf allen Ebenen `PML4 -> PDPT -> PD -> PT`).
#[allow(dead_code)]
pub const PTE_USER: u64 = 1 << 2;
pub const PTE_PWT: u64 = 1 << 3;
pub const PTE_PCD: u64 = 1 << 4;
/// Bei 4-KiB-PTE: PAT-Index Bit 2. Bei 2-MiB-PDE: `PS` (HugePage).
pub const PTE_PAT_4K: u64 = 1 << 7;
pub const PDE_PS_2M: u64 = 1 << 7;
pub const PTE_GLOBAL: u64 = 1 << 8;
/// Bei 2-MiB-PDE: PAT-Index Bit 2 (`PS` belegt Bit 7!).
pub const PDE_PAT_2M: u64 = 1 << 12;
pub const PTE_NX: u64 = 1 << 63;

/// `IA32_PAT` (`MSR 0x277`) Konfiguration:
/// `PA0=WB(06)`, `PA1=WT(04)`, `PA2=UC-(07)`, `PA3=UC(00)`,
/// `PA4=WC(01)`, `PA5=WP(05)`, `PA6=UC-(07)`, `PA7=UC(00)`.
pub const PAT_MSR_VALUE: u64 = 0x0007_0501_0007_0406;

/// Abstrahierte Caching-Attribute (werden für 4-KiB- und 2-MiB-Einträge korrekt kodiert).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheMode {
    /// `PA0`: Write-Back (`PAT=0, PCD=0, PWT=0`).
    Wb,
    /// `PA3`: Strong Uncacheable (`PAT=0, PCD=1, PWT=1`) für MMIO-Register.
    Uc,
    /// `PA4`: Write-Combining (`PAT=1, PCD=0, PWT=0`) für den GOP-Framebuffer.
    Wc,
}

impl CacheMode {
    #[inline]
    pub const fn to_4k_flags(self) -> u64 {
        match self {
            Self::Wb => 0,
            Self::Uc => PTE_PWT | PTE_PCD,
            Self::Wc => PTE_PAT_4K,
        }
    }

    #[inline]
    pub const fn to_2m_flags(self) -> u64 {
        match self {
            Self::Wb => 0,
            Self::Uc => PTE_PWT | PTE_PCD,
            Self::Wc => PDE_PAT_2M,
        }
    }

    /// Übersetzt die Cache-Bits eines 2-MiB-PDE beim Split in 4-KiB-PTE-Bits.
    #[inline]
    pub const fn translate_2m_to_4k(pde: u64) -> u64 {
        let mut out = pde & (PTE_PWT | PTE_PCD);
        if (pde & PDE_PAT_2M) != 0 {
            out |= PTE_PAT_4K;
        }
        out
    }
}

/// Berechnet die gültige physische Adressmaske (`MAXPHYADDR..51` = `0`).
#[inline]
pub const fn phys_addr_mask(max_phys_bits: u8) -> u64 {
    let bits = if max_phys_bits < 36 {
        36
    } else if max_phys_bits > 52 {
        52
    } else {
        max_phys_bits
    };
    if bits >= 52 {
        0x000F_FFFF_FFFF_F000
    } else {
        ((1u64 << bits) - 1) & !0xFFF
    }
}

/// Ermittelt `MAXPHYADDR` über `CPUID.80000008H:EAX[7:0]` (Fallback `36`).
pub fn detect_max_phys_bits() -> u8 {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let max_ext = core::arch::x86_64::__cpuid(0x8000_0000).eax;
        if max_ext >= 0x8000_0008 {
            let bits = (core::arch::x86_64::__cpuid(0x8000_0008).eax & 0xFF) as u8;
            if (36..=52).contains(&bits) {
                return bits;
            }
        }
        36
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        36
    }
}

/// Statistik des aktivierten 4-Level-Paging-Setups.
#[derive(Clone, Copy, Debug, Default)]
pub struct PagingStats {
    pub active: bool,
    pub cr3: u64,
    pub max_phys_bits: u8,
    pub mapped_2m_pages: u64,
    pub mapped_4k_pages: u64,
    pub pt_frames_used: u64,
    pub fb_pat_wc_active: bool,
    pub wx_active: bool,
    pub rwx_pages: u64,
    pub null_guard_unmapped: bool,
    pub stack_guard_unmapped: bool,
}

/// Ein 4-KiB-Seitenrahmen als Array aus 512 64-Bit-Einträgen.
#[repr(C, align(4096))]
struct PageTable {
    entries: [u64; 512],
}

/// Beschreibt eine Kernel-ELF-Sektion für W^X-Paging.
#[derive(Clone, Copy, Debug, Default)]
pub struct KernelLayout {
    pub text: PhysRegion,
    pub rodata: PhysRegion,
    pub data_bss: PhysRegion,
    pub stack_guard: PhysRegion,
}

/// Minimaler 4-Level-Page-Table-Builder (testbar auf Host und Bare-Metal).
pub struct PageTableBuilder<F> {
    pml4_phys: u64,
    virt_base: usize,
    addr_mask: u64,
    alloc_frame: F,
    pub mapped_2m_pages: u64,
    pub mapped_4k_pages: u64,
    pub pt_frames_used: u64,
}

impl<F: FnMut() -> Option<u64>> PageTableBuilder<F> {
    /// Erzeugt einen neuen `PageTableBuilder` mit einer bereits allozierten Root-`PML4`.
    ///
    /// Nützlich, um die Root-`PML4` (`CR3`) gezielt aus `ZoneDma32` (`< 4 GiB`) zu beziehen
    /// (erforderlich für das 32-Bit-`AP1`-Trampolin `mov cr3, eax`), während Untertabellen
    /// weiterhin aus `ZoneNormal` stammen dürfen.
    pub fn new_with_pml4(
        pml4_phys: u64,
        virt_base: usize,
        max_phys_bits: u8,
        alloc_frame: F,
    ) -> Self {
        let ptr = virt_base.wrapping_add(pml4_phys as usize) as *mut u8;
        unsafe { core::ptr::write_bytes(ptr, 0, PAGE_SIZE) };
        Self {
            pml4_phys,
            virt_base,
            addr_mask: phys_addr_mask(max_phys_bits),
            alloc_frame,
            mapped_2m_pages: 0,
            mapped_4k_pages: 0,
            pt_frames_used: 1,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(virt_base: usize, max_phys_bits: u8, mut alloc_frame: F) -> Option<Self> {
        let pml4_phys = alloc_frame()?;
        Some(Self::new_with_pml4(
            pml4_phys,
            virt_base,
            max_phys_bits,
            alloc_frame,
        ))
    }

    /// Öffnet eine bereits aktive 4-Level-Seitentabelle (`cr3_phys`) für Live-Nachmappings.
    pub fn from_existing(
        pml4_phys: u64,
        virt_base: usize,
        max_phys_bits: u8,
        alloc_frame: F,
    ) -> Self {
        let addr_mask = phys_addr_mask(max_phys_bits);
        Self {
            pml4_phys: pml4_phys & addr_mask,
            virt_base,
            addr_mask,
            alloc_frame,
            mapped_2m_pages: 0,
            mapped_4k_pages: 0,
            pt_frames_used: 0,
        }
    }

    /// Prüft, ob eine virtuelle 4-KiB-Seite bereits mit `PTE_PRESENT` (4K oder 2M) gemappt ist.
    #[inline]
    pub fn is_page_mapped(&self, vaddr: u64) -> bool {
        self.lookup(vaddr & !0xFFF).is_some()
    }

    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn pml4_phys(&self) -> u64 {
        self.pml4_phys
    }

    /// Liest einen rohen Eintrag aus der Root-`PML4`.
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn pml4_entry(&self, idx: usize) -> u64 {
        self.table_ref(self.pml4_phys).entries[idx]
    }

    /// Schreibt einen rohen Eintrag in die Root-`PML4`.
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_pml4_entry(&mut self, idx: usize, val: u64) {
        self.table_mut(self.pml4_phys).entries[idx] = val;
    }

    /// Kopiert alle Kernel-/Direct-PhysMap-Einträge (`PML4[256..512]`) aus einer
    /// Master-`PML4`, damit sie physisch dieselben Oberhälften-Untertabellen teilen.
    pub fn copy_upper_half_from(&mut self, src_pml4_phys: u64) {
        let mut upper = [0u64; 256];
        {
            let src = self.table_ref(src_pml4_phys);
            upper.copy_from_slice(&src.entries[256..512]);
        }
        let dst = self.table_mut(self.pml4_phys);
        dst.entries[256..512].copy_from_slice(&upper);
    }

    /// Prüft, ob die komplette Lower Half (`PML4[0..256]`) ungemappt (`0`) ist.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn lower_half_is_empty(&self) -> bool {
        self.table_ref(self.pml4_phys).entries[..256]
            .iter()
            .all(|&e| e == 0)
    }

    #[inline]
    fn table_ref(&self, phys: u64) -> &PageTable {
        let p = self
            .virt_base
            .wrapping_add((phys & self.addr_mask) as usize) as *const PageTable;
        unsafe { &*p }
    }

    #[inline]
    fn table_mut(&mut self, phys: u64) -> &mut PageTable {
        let p = self
            .virt_base
            .wrapping_add((phys & self.addr_mask) as usize) as *mut PageTable;
        unsafe { &mut *p }
    }

    fn alloc_zero_table(&mut self) -> Option<u64> {
        let f = (self.alloc_frame)()?;
        let ptr = self.virt_base.wrapping_add(f as usize) as *mut u8;
        unsafe { core::ptr::write_bytes(ptr, 0, PAGE_SIZE) };
        self.pt_frames_used = self.pt_frames_used.saturating_add(1);
        Some(f)
    }

    fn ensure_next_table(
        &mut self,
        parent_phys: u64,
        idx: usize,
        propagate_user: bool,
    ) -> Option<u64> {
        let mut entry = self.table_mut(parent_phys).entries[idx];
        if (entry & PTE_PRESENT) != 0 {
            if propagate_user && (entry & PTE_USER) == 0 {
                entry |= PTE_USER;
                self.table_mut(parent_phys).entries[idx] = entry;
            }
            return Some(entry & self.addr_mask);
        }
        let next = self.alloc_zero_table()?;
        let user_bit = if propagate_user { PTE_USER } else { 0 };
        // Zwischenebenen sind RW + Present ohne NX, damit Blatteinträge die Rechte genau steuern.
        self.table_mut(parent_phys).entries[idx] =
            (next & self.addr_mask) | PTE_PRESENT | PTE_WRITABLE | user_bit;
        Some(next)
    }

    fn ensure_pt_for_4k(
        &mut self,
        pd_phys: u64,
        pd_idx: usize,
        propagate_user: bool,
    ) -> Option<u64> {
        let mut entry = self.table_mut(pd_phys).entries[pd_idx];
        let user_bit = if propagate_user { PTE_USER } else { 0 };
        if (entry & PTE_PRESENT) == 0 {
            let pt = self.alloc_zero_table()?;
            self.table_mut(pd_phys).entries[pd_idx] =
                (pt & self.addr_mask) | PTE_PRESENT | PTE_WRITABLE | user_bit;
            return Some(pt);
        }
        if (entry & PDE_PS_2M) == 0 {
            if propagate_user && (entry & PTE_USER) == 0 {
                entry |= PTE_USER;
                self.table_mut(pd_phys).entries[pd_idx] = entry;
            }
            return Some(entry & self.addr_mask);
        }
        // Bestehende 2-MiB-HugePage exakt in 512 × 4-KiB-PTEs splitten (inkl. PAT-Bit 12 -> 7!).
        let pt = self.alloc_zero_table()?;
        let base_phys = entry & self.addr_mask & !(HUGE_PAGE_2M - 1);
        let kept_flags = entry & (PTE_PRESENT | PTE_WRITABLE | PTE_USER | PTE_GLOBAL | PTE_NX);
        let cache_4k = CacheMode::translate_2m_to_4k(entry);
        let pt_tbl = self.table_mut(pt);
        for (i, slot) in pt_tbl.entries.iter_mut().enumerate() {
            *slot = (base_phys + (i as u64) * PAGE_SIZE as u64) | kept_flags | cache_4k;
        }
        let pd_user = (entry & PTE_USER) | user_bit;
        self.table_mut(pd_phys).entries[pd_idx] =
            (pt & self.addr_mask) | PTE_PRESENT | PTE_WRITABLE | pd_user;
        if self.mapped_2m_pages > 0 {
            self.mapped_2m_pages -= 1;
            self.mapped_4k_pages = self.mapped_4k_pages.saturating_add(512);
        }
        Some(pt)
    }

    /// Mappt eine einzelne 4-KiB-Seite an eine beliebige virtuelle Adresse `vaddr -> paddr`.
    pub fn map_4k_at(
        &mut self,
        vaddr: u64,
        paddr: u64,
        base_flags: u64,
        cache: CacheMode,
    ) -> Option<()> {
        let va = vaddr & !0xFFF;
        let pa = paddr & !0xFFF;
        let i4 = ((va >> 39) & 0x1FF) as usize;
        let i3 = ((va >> 30) & 0x1FF) as usize;
        let i2 = ((va >> 21) & 0x1FF) as usize;
        let i1 = ((va >> 12) & 0x1FF) as usize;
        let prop_user = (base_flags & PTE_USER) != 0;

        let pdpt = self.ensure_next_table(self.pml4_phys, i4, prop_user)?;
        let pd = self.ensure_next_table(pdpt, i3, prop_user)?;
        let pt = self.ensure_pt_for_4k(pd, i2, prop_user)?;
        let old = self.table_mut(pt).entries[i1];
        self.table_mut(pt).entries[i1] = (pa & self.addr_mask) | base_flags | cache.to_4k_flags();
        if (old & PTE_PRESENT) == 0 {
            self.mapped_4k_pages = self.mapped_4k_pages.saturating_add(1);
        }
        Some(())
    }

    /// Mappt eine einzelne 2-MiB-HugePage an eine beliebige virtuelle Adresse `vaddr -> paddr`.
    pub fn map_2m_at(
        &mut self,
        vaddr: u64,
        paddr: u64,
        base_flags: u64,
        cache: CacheMode,
    ) -> Option<()> {
        let va = vaddr & !(HUGE_PAGE_2M - 1);
        let pa = paddr & !(HUGE_PAGE_2M - 1);
        let i4 = ((va >> 39) & 0x1FF) as usize;
        let i3 = ((va >> 30) & 0x1FF) as usize;
        let i2 = ((va >> 21) & 0x1FF) as usize;
        let prop_user = (base_flags & PTE_USER) != 0;

        let pdpt = self.ensure_next_table(self.pml4_phys, i4, prop_user)?;
        let pd = self.ensure_next_table(pdpt, i3, prop_user)?;
        let old = self.table_mut(pd).entries[i2];
        // Prüfen, ob schon eine 4-KiB-Untertabelle existiert → dann fein granular aktualisieren.
        if (old & PTE_PRESENT) != 0 && (old & PDE_PS_2M) == 0 {
            for k in 0..512 {
                self.map_4k_at(
                    va.wrapping_add(k * PAGE_SIZE as u64),
                    pa + k * PAGE_SIZE as u64,
                    base_flags,
                    cache,
                )?;
            }
            return Some(());
        }
        self.table_mut(pd).entries[i2] =
            (pa & self.addr_mask) | base_flags | PDE_PS_2M | cache.to_2m_flags();
        if (old & PTE_PRESENT) == 0 {
            self.mapped_2m_pages = self.mapped_2m_pages.saturating_add(1);
        }
        Some(())
    }

    /// Mappt ein physisches Intervall `phys_region` ab virtueller Basis `virt_start`
    /// (automatische `2-MiB`-HugePages sobald sowohl `vaddr` als auch `paddr` 2-MiB-aligned sind).
    pub fn map_range_at(
        &mut self,
        virt_start: u64,
        phys_region: PhysRegion,
        base_flags: u64,
        cache: CacheMode,
    ) -> Option<()> {
        let aligned_phys = phys_region.align_outward_page();
        if aligned_phys.is_empty() {
            return Some(());
        }
        let delta = phys_region.start.wrapping_sub(aligned_phys.start);
        let mut cur_v = virt_start.wrapping_sub(delta) & !0xFFF;
        let mut cur_p = aligned_phys.start;
        while cur_p < aligned_phys.end {
            let rem = aligned_phys.end - cur_p;
            if (cur_v & (HUGE_PAGE_2M - 1)) == 0
                && (cur_p & (HUGE_PAGE_2M - 1)) == 0
                && rem >= HUGE_PAGE_2M
            {
                self.map_2m_at(cur_v, cur_p, base_flags, cache)?;
                cur_v = cur_v.wrapping_add(HUGE_PAGE_2M);
                cur_p += HUGE_PAGE_2M;
            } else {
                self.map_4k_at(cur_v, cur_p, base_flags, cache)?;
                cur_v = cur_v.wrapping_add(PAGE_SIZE as u64);
                cur_p += PAGE_SIZE as u64;
            }
        }
        Some(())
    }

    /// Mappt eine einzelne 4-KiB-Seite `1:1` (`virt == phys`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn map_4k(&mut self, phys: u64, base_flags: u64, cache: CacheMode) -> Option<()> {
        self.map_4k_at(phys, phys, base_flags, cache)
    }

    /// Mappt eine einzelne 2-MiB-HugePage `1:1` (`virt == phys`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn map_2m(&mut self, phys: u64, base_flags: u64, cache: CacheMode) -> Option<()> {
        self.map_2m_at(phys, phys, base_flags, cache)
    }

    /// Mappt ein beliebiges Intervall `[start, end)` `1:1` mit automatischen 2-MiB-HugePages.
    pub fn map_range(
        &mut self,
        region: PhysRegion,
        base_flags: u64,
        cache: CacheMode,
    ) -> Option<()> {
        self.map_range_at(region.start, region, base_flags, cache)
    }

    /// Entmappt explizit eine virtuelle 4-KiB-Seite (z. B. Null-Guard-Page oder Stack-Guard-Page).
    pub fn unmap_4k(&mut self, vaddr: u64) -> Option<()> {
        let addr = vaddr & !0xFFF;
        let i4 = ((addr >> 39) & 0x1FF) as usize;
        let i3 = ((addr >> 30) & 0x1FF) as usize;
        let i2 = ((addr >> 21) & 0x1FF) as usize;
        let i1 = ((addr >> 12) & 0x1FF) as usize;

        let e4 = self.table_mut(self.pml4_phys).entries[i4];
        if (e4 & PTE_PRESENT) == 0 {
            return Some(());
        }
        let pdpt = e4 & self.addr_mask;
        let e3 = self.table_mut(pdpt).entries[i3];
        if (e3 & PTE_PRESENT) == 0 {
            return Some(());
        }
        let pd = e3 & self.addr_mask;
        let e2 = self.table_mut(pd).entries[i2];
        if (e2 & PTE_PRESENT) == 0 {
            return Some(());
        }
        let pt = self.ensure_pt_for_4k(pd, i2, false)?;
        self.table_mut(pt).entries[i1] = 0;
        Some(())
    }

    /// Liest den effektiven Leaf-Eintrag einer Adresse (`(entry, is_2m)`), nützlich für Verifikation & Tests.
    pub fn lookup(&self, addr: u64) -> Option<(u64, bool)> {
        let i4 = ((addr >> 39) & 0x1FF) as usize;
        let i3 = ((addr >> 30) & 0x1FF) as usize;
        let i2 = ((addr >> 21) & 0x1FF) as usize;
        let i1 = ((addr >> 12) & 0x1FF) as usize;

        let e4 = self.table_ref(self.pml4_phys).entries[i4];
        if (e4 & PTE_PRESENT) == 0 {
            return None;
        }
        let e3 = self.table_ref(e4 & self.addr_mask).entries[i3];
        if (e3 & PTE_PRESENT) == 0 {
            return None;
        }
        let e2 = self.table_ref(e3 & self.addr_mask).entries[i2];
        if (e2 & PTE_PRESENT) == 0 {
            return None;
        }
        if (e2 & PDE_PS_2M) != 0 {
            return Some((e2, true));
        }
        let e1 = self.table_ref(e2 & self.addr_mask).entries[i1];
        if (e1 & PTE_PRESENT) == 0 {
            None
        } else {
            Some((e1, false))
        }
    }

    /// Zählt alle effektiv `RWX`-gemappten Leaf-Pages (in 4-KiB-Seitenäquivalenten:
    /// `1` je 4-KiB-PTE, `512` je 2-MiB-PDE).
    ///
    /// Eine Seite ist auf `x86_64` genau dann effektiv `RWX`, wenn entlang des gesamten
    /// Pfads `PML4 -> PDPT -> PD [-> PT]` `PTE_PRESENT` und `PTE_WRITABLE` gesetzt sind
    /// und keine Ebene `PTE_NX` gesetzt hat.
    pub fn count_rwx_leaf_pages(&self) -> u64 {
        let mut rwx_4k_pages = 0u64;
        let pml4 = self.table_ref(self.pml4_phys);
        for &e4 in &pml4.entries {
            if (e4 & PTE_PRESENT) == 0 || (e4 & PTE_WRITABLE) == 0 || (e4 & PTE_NX) != 0 {
                continue;
            }
            let pdpt = self.table_ref(e4 & self.addr_mask);
            for &e3 in &pdpt.entries {
                if (e3 & PTE_PRESENT) == 0 || (e3 & PTE_WRITABLE) == 0 || (e3 & PTE_NX) != 0 {
                    continue;
                }
                if (e3 & PDE_PS_2M) != 0 {
                    // 1-GiB-Page (wird von diesem Builder nicht erzeugt, der Vollständigkeit halber gezählt).
                    rwx_4k_pages = rwx_4k_pages.saturating_add(512 * 512);
                    continue;
                }
                let pd = self.table_ref(e3 & self.addr_mask);
                for &e2 in &pd.entries {
                    if (e2 & PTE_PRESENT) == 0 || (e2 & PTE_WRITABLE) == 0 || (e2 & PTE_NX) != 0 {
                        continue;
                    }
                    if (e2 & PDE_PS_2M) != 0 {
                        rwx_4k_pages = rwx_4k_pages.saturating_add(512);
                        continue;
                    }
                    let pt = self.table_ref(e2 & self.addr_mask);
                    for &e1 in &pt.entries {
                        if (e1 & PTE_PRESENT) != 0 && (e1 & PTE_WRITABLE) != 0 && (e1 & PTE_NX) == 0
                        {
                            rwx_4k_pages = rwx_4k_pages.saturating_add(1);
                        }
                    }
                }
            }
        }
        rwx_4k_pages
    }
}

/// Statistik des leckfreien Lower-Half-Page-Table-Teardowns (`PML4[0..256]`).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserPtTeardownStats {
    /// Anzahl der an den Allokator zurückgegebenen privaten 4-KiB-Leaf-Frames.
    pub reclaimed_data_frames: u64,
    /// Anzahl der übersprungenen geteilten RO- oder Kernel-Frames.
    pub skipped_shared_frames: u64,
    /// Anzahl der freigegebenen Seitentabellen-Frames (`PT`, `PD`, `PDPT`, `PML4`).
    pub reclaimed_table_frames: u64,
    /// Anzahl der übersprungenen `2-MiB`-HugePage-Einträge.
    pub skipped_huge_entries: u64,
}

/// Baut eine User-PML4 in der unteren Adresshälfte (`PML4[0..256]`) rekursiv ab,
/// ohne Kernel-Einträge (`PML4[256..512]`) anzutasten.
///
/// Geteilte `VerifiedElf`-RO-Code-Frames oder `ReadOnlyKernelPage`-Frames werden über
/// `is_shared_ro_frame(frame_phys)` geschützt und niemals doppelt freigegeben.
#[allow(dead_code)]
pub fn free_user_pagetables<S, F>(
    pml4_phys: u64,
    virt_base: usize,
    max_phys_bits: u8,
    mut is_shared_ro_frame: S,
    mut free_frame: F,
) -> UserPtTeardownStats
where
    S: FnMut(u64) -> bool,
    F: FnMut(u64),
{
    let mask = phys_addr_mask(max_phys_bits);
    let mut stats = UserPtTeardownStats::default();
    let root_phys = pml4_phys & mask;
    if root_phys == 0 && virt_base == 0 {
        return stats;
    }

    let pml4_ptr = virt_base.wrapping_add(root_phys as usize) as *mut PageTable;
    // Ausschließlich Lower-Half `PML4[0..256]` bereinigen; `256..512` gehört dem Kernel!
    for i4 in 0..256usize {
        let e4 = unsafe { (*pml4_ptr).entries[i4] };
        if (e4 & PTE_PRESENT) == 0 {
            continue;
        }
        unsafe { (*pml4_ptr).entries[i4] = 0 };
        let pdpt_phys = e4 & mask;
        let pdpt_ptr = virt_base.wrapping_add(pdpt_phys as usize) as *mut PageTable;

        for i3 in 0..512usize {
            let e3 = unsafe { (*pdpt_ptr).entries[i3] };
            if (e3 & PTE_PRESENT) == 0 {
                continue;
            }
            if (e3 & PDE_PS_2M) != 0 {
                stats.skipped_huge_entries = stats.skipped_huge_entries.saturating_add(1);
                continue;
            }
            let pd_phys = e3 & mask;
            let pd_ptr = virt_base.wrapping_add(pd_phys as usize) as *mut PageTable;

            for i2 in 0..512usize {
                let e2 = unsafe { (*pd_ptr).entries[i2] };
                if (e2 & PTE_PRESENT) == 0 {
                    continue;
                }
                if (e2 & PDE_PS_2M) != 0 {
                    stats.skipped_huge_entries = stats.skipped_huge_entries.saturating_add(1);
                    continue;
                }
                let pt_phys = e2 & mask;
                let pt_ptr = virt_base.wrapping_add(pt_phys as usize) as *mut PageTable;

                for i1 in 0..512usize {
                    let e1 = unsafe { (*pt_ptr).entries[i1] };
                    if (e1 & PTE_PRESENT) == 0 {
                        continue;
                    }
                    let frame_phys = e1 & mask;
                    if is_shared_ro_frame(frame_phys) {
                        stats.skipped_shared_frames = stats.skipped_shared_frames.saturating_add(1);
                    } else {
                        free_frame(frame_phys);
                        stats.reclaimed_data_frames = stats.reclaimed_data_frames.saturating_add(1);
                    }
                }
                free_frame(pt_phys);
                stats.reclaimed_table_frames = stats.reclaimed_table_frames.saturating_add(1);
            }
            free_frame(pd_phys);
            stats.reclaimed_table_frames = stats.reclaimed_table_frames.saturating_add(1);
        }
        free_frame(pdpt_phys);
        stats.reclaimed_table_frames = stats.reclaimed_table_frames.saturating_add(1);
    }

    free_frame(root_phys);
    stats.reclaimed_table_frames = stats.reclaimed_table_frames.saturating_add(1);
    stats
}

/// Prüft, ob die CPU `NX` (`CPUID.80000001H:EDX[20]`) unterstützt und versucht auf
/// älteren Intel-EFIs (z. B. A1181 Core 2 Duo) ggf. `IA32_MISC_ENABLE.XD_BIT_DISABLE`
/// (Bit 34 in `MSR 0x1A0`) freizugeben.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn ensure_nx_available() -> bool {
    const IA32_MISC_ENABLE: u32 = 0x01A0;
    const XD_DISABLE_BIT: u32 = 1 << 2; // Bit 34 insgesamt = Bit 2 im oberen 32-Bit-Wort

    let max_ext = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    if max_ext < 0x8000_0001 {
        return false;
    }
    if (core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 20)) != 0 {
        return true;
    }
    // Nur auf GenuineIntel versuchen, Bit 34 in IA32_MISC_ENABLE zu löschen.
    let v = core::arch::x86_64::__cpuid(0);
    let is_intel = v.ebx == 0x756E_6547 && v.edx == 0x4965_6E69 && v.ecx == 0x6C65_746E;
    if !is_intel {
        return false;
    }
    unsafe {
        let lo: u32;
        let mut hi: u32;
        core::arch::asm!(
            "rdmsr",
            in("ecx") IA32_MISC_ENABLE,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
        if (hi & XD_DISABLE_BIT) != 0 {
            hi &= !XD_DISABLE_BIT;
            core::arch::asm!(
                "wrmsr",
                in("ecx") IA32_MISC_ENABLE,
                in("eax") lo,
                in("edx") hi,
                options(nomem, nostack, preserves_flags)
            );
        }
    }
    (core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 20)) != 0
}

/// Aktiviert `IA32_EFER.NXE` (falls CPU `NX` unterstützt), programmiert `IA32_PAT` (`PA4 = WC`),
/// lädt `CR3` und setzt `CR0.WP`.
///
/// # Safety
/// `pml4_phys` muss ein vollständiges 1:1-Mapping für den laufenden Code, Stack,
/// alle Daten und MMIO-/Firmware-Zugriffe enthalten.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn activate_paging(pml4_phys: u64) {
    const IA32_EFER: u32 = 0xC000_0080;
    const IA32_PAT: u32 = 0x0277;

    let nx_ok = ensure_nx_available();

    unsafe {
        // 1. EFER.NXE (Bit 11) aktivieren, sofern die CPU NX unterstützt.
        if nx_ok {
            let mut efer_lo: u32;
            let mut efer_hi: u32;
            core::arch::asm!(
                "rdmsr",
                in("ecx") IA32_EFER,
                out("eax") efer_lo,
                out("edx") efer_hi,
                options(nomem, nostack, preserves_flags)
            );
            efer_lo |= 1 << 11;
            core::arch::asm!(
                "wrmsr",
                in("ecx") IA32_EFER,
                in("eax") efer_lo,
                in("edx") efer_hi,
                options(nomem, nostack, preserves_flags)
            );
        }

        // 2. IA32_PAT schreiben (PA4 = 0x01 Write-Combining).
        let pat_lo = PAT_MSR_VALUE as u32;
        let pat_hi = (PAT_MSR_VALUE >> 32) as u32;
        core::arch::asm!(
            "wrmsr",
            in("ecx") IA32_PAT,
            in("eax") pat_lo,
            in("edx") pat_hi,
            options(nomem, nostack, preserves_flags)
        );

        // 3. Neue PML4 in CR3 laden.
        core::arch::asm!(
            "mov cr3, {0}",
            in(reg) pml4_phys,
            options(nostack, preserves_flags)
        );

        // 4. CR0.WP (Bit 16) aktivieren, damit Ring 0 W^X/RO-Seiten respektiert.
        let mut cr0: u64;
        core::arch::asm!("mov {0}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        cr0 |= 1 << 16;
        core::arch::asm!("mov cr0, {0}", in(reg) cr0, options(nostack, preserves_flags));
    }
}

/// Host-Stub für `activate_paging`.
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn activate_paging(_pml4_phys: u64) {}

/// Invalidiert den TLB für jede 4-KiB-Seite im Intervall `[start, start + len)`.
#[inline]
pub fn invlpg_range(start: u64, len: u64) {
    if len == 0 {
        return;
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let first = start & !0xFFF;
        let end = start
            .saturating_add(len)
            .saturating_add(PAGE_SIZE as u64 - 1)
            & !0xFFF;
        let mut addr = first;
        while addr < end {
            unsafe {
                core::arch::asm!(
                    "invlpg [{0}]",
                    in(reg) addr,
                    options(nostack, preserves_flags)
                );
            }
            addr = addr.saturating_add(PAGE_SIZE as u64);
        }
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = (start, len);
    }
}

/// Liest das aktuelle `CR3`-Register.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
pub fn read_cr3() -> u64 {
    let val: u64;
    unsafe {
        core::arch::asm!("mov {0}, cr3", out(reg) val, options(nomem, nostack, preserves_flags));
    }
    val
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[inline]
pub fn read_cr3() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(4096))]
    #[allow(dead_code)]
    struct TableFrame([u8; PAGE_SIZE]);

    #[test]
    fn pat_bits_differ_between_4k_pte_and_2m_pde() {
        assert_eq!(CacheMode::Wc.to_4k_flags(), 1 << 7);
        assert_eq!(CacheMode::Wc.to_2m_flags(), 1 << 12);
        assert_eq!(
            CacheMode::translate_2m_to_4k(PDE_PS_2M | PDE_PAT_2M),
            PTE_PAT_4K
        );
        assert_eq!(phys_addr_mask(36), 0x0000_000F_FFFF_F000);
        assert_eq!(phys_addr_mask(39), 0x0000_007F_FFFF_F000);
        assert_eq!((PAT_MSR_VALUE >> 32) & 0xFF, 0x01); // PA4 == WC
    }

    #[test]
    fn hugepage_split_preserves_wc_pat_and_wx_unmap() {
        let mut frames: alloc::vec::Vec<TableFrame> =
            (0..32).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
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

        // 2-MiB-Framebuffer als WC mappen.
        builder
            .map_range(
                PhysRegion::from_start_len(0x9000_0000, HUGE_PAGE_2M),
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wc,
            )
            .unwrap();
        let (e2, is_2m) = builder.lookup(0x9000_1000).unwrap();
        assert!(is_2m);
        assert_ne!(e2 & PDE_PAT_2M, 0);

        // Eine 4-KiB-Seite darin auf UC ummappen → löst Split auf 4 KiB aus.
        builder
            .map_4k(
                0x9000_0000,
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Uc,
            )
            .unwrap();
        let (uc_leaf, is_2m_uc) = builder.lookup(0x9000_0000).unwrap();
        assert!(!is_2m_uc);
        assert_ne!(uc_leaf & (PTE_PWT | PTE_PCD), 0);
        assert_eq!(uc_leaf & PTE_PAT_4K, 0);

        // Nachbarseite behält WC via PTE_PAT_4K (Bit 7)!
        let (wc_leaf, is_2m_wc) = builder.lookup(0x9000_1000).unwrap();
        assert!(!is_2m_wc);
        assert_ne!(wc_leaf & PTE_PAT_4K, 0);

        // Null-Page explizit entmappen.
        builder
            .map_range(
                PhysRegion::from_start_len(0, HUGE_PAGE_2M),
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        builder.unmap_4k(0).unwrap();
        assert!(builder.lookup(0).is_none());
        assert!(builder.lookup(0x1000).is_some());
    }

    #[test]
    fn live_map_mmio_uc_splits_2m_wb_page() {
        let mut frames: alloc::vec::Vec<TableFrame> =
            (0..32).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
        let base = frames.as_mut_ptr() as usize;
        let mut next = 0usize;

        let pml4 = {
            let mut builder = PageTableBuilder::new(base, 36, || {
                if next >= frames.len() {
                    return None;
                }
                let off = (next * PAGE_SIZE) as u64;
                next += 1;
                Some(off)
            })
            .unwrap();
            builder
                .map_range(
                    PhysRegion::from_start_len(0xFEC0_0000, HUGE_PAGE_2M),
                    PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                    CacheMode::Wb,
                )
                .unwrap();
            builder.pml4_phys()
        };

        let mut live = PageTableBuilder::from_existing(pml4, base, 36, || {
            if next >= frames.len() {
                return None;
            }
            let off = (next * PAGE_SIZE) as u64;
            next += 1;
            Some(off)
        });

        assert!(live.is_page_mapped(0xFEC0_0000));
        assert!(live.is_page_mapped(0xFEC0_1000));
        assert!(!live.is_page_mapped(0xFEE0_0000));

        // Eine 4-KiB-Seite mitten in der 2-MiB-WB-HugePage als UC nachmappen.
        live.map_4k(
            0xFEC0_1000,
            PTE_PRESENT | PTE_WRITABLE | PTE_NX,
            CacheMode::Uc,
        )
        .unwrap();
        invlpg_range(0xFEC0_1000, PAGE_SIZE as u64);

        let (uc_entry, uc_is_2m) = live.lookup(0xFEC0_1000).unwrap();
        assert!(!uc_is_2m);
        assert_eq!(uc_entry & (PTE_PCD | PTE_PWT), PTE_PCD | PTE_PWT);
        assert_eq!(uc_entry & PTE_PAT_4K, 0);

        // Nachbarseiten müssen 4 KiB WB bleiben (weder PCD/PWT noch PAT gesetzt).
        for neighbor in [0xFEC0_0000u64, 0xFEC0_2000u64] {
            let (entry, is_2m) = live.lookup(neighbor).unwrap();
            assert!(!is_2m);
            assert_eq!(entry & (PTE_PCD | PTE_PWT | PTE_PAT_4K), 0);
        }
    }

    #[test]
    fn rwx_audit_counts_4k_and_2m_rwx_leaves() {
        let mut frames: alloc::vec::Vec<TableFrame> =
            (0..32).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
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

        // Saubere W^X-Mappings: R+X (Code) und RW+NX (Daten).
        builder
            .map_4k(0x0400_0000, PTE_PRESENT, CacheMode::Wb)
            .unwrap();
        builder
            .map_2m(
                0x0420_0000,
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        assert_eq!(builder.count_rwx_leaf_pages(), 0);

        // Eine 4-KiB-RWX-Seite verletzt W^X -> Count == 1.
        builder
            .map_4k(0x0400_1000, PTE_PRESENT | PTE_WRITABLE, CacheMode::Wb)
            .unwrap();
        assert_eq!(builder.count_rwx_leaf_pages(), 1);

        // Eine 2-MiB-RWX-Seite addiert 512 4-KiB-Äquivalente -> Count == 513.
        builder
            .map_2m(0x0440_0000, PTE_PRESENT | PTE_WRITABLE, CacheMode::Wb)
            .unwrap();
        assert_eq!(builder.count_rwx_leaf_pages(), 513);

        // Korrektur zurück auf R+X bzw. RW+NX bringt den Audit wieder auf 0.
        builder
            .map_4k(0x0400_1000, PTE_PRESENT, CacheMode::Wb)
            .unwrap();
        builder
            .map_2m(
                0x0440_0000,
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        assert_eq!(builder.count_rwx_leaf_pages(), 0);
    }

    #[test]
    fn pagetable_builder_works_with_nonzero_higher_half_virt_base() {
        let mut frames: alloc::vec::Vec<TableFrame> =
            (0..32).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
        let fake_phys_start = 0x0010_0000u64;
        let virt_base = (frames.as_mut_ptr() as usize).wrapping_sub(fake_phys_start as usize);
        let mut next = 0usize;

        let mut builder = PageTableBuilder::new(virt_base, 39, || {
            if next >= frames.len() {
                return None;
            }
            let p = fake_phys_start + (next * PAGE_SIZE) as u64;
            next += 1;
            Some(p)
        })
        .unwrap();

        builder
            .map_4k(0x0040_0000, PTE_PRESENT | PTE_USER, CacheMode::Wb)
            .unwrap();
        builder
            .map_4k(
                0x0040_1000,
                PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        builder
            .map_4k(0xFFFF_FFFF_8000_0000, PTE_PRESENT, CacheMode::Wb)
            .unwrap();

        let (u_code, is_2m_c) = builder.lookup(0x0040_0000).unwrap();
        assert!(!is_2m_c);
        assert_ne!(u_code & PTE_USER, 0);
        assert_eq!(u_code & PTE_WRITABLE, 0);

        let (u_data, _) = builder.lookup(0x0040_1000).unwrap();
        assert_ne!(u_data & (PTE_USER | PTE_WRITABLE | PTE_NX), 0);

        let (k_code, _) = builder.lookup(0xFFFF_FFFF_8000_0000).unwrap();
        assert_eq!(k_code & PTE_USER, 0);
        assert_eq!(builder.count_rwx_leaf_pages(), 0);
    }

    #[test]
    fn free_user_pagetables_reclaims_lower_half_only_and_preserves_shared_ro() {
        let mut frames: alloc::vec::Vec<TableFrame> =
            (0..32).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
        let fake_phys_start = 0x0020_0000u64;
        let virt_base = (frames.as_mut_ptr() as usize).wrapping_sub(fake_phys_start as usize);
        let mut next = 0usize;

        let mut builder = PageTableBuilder::new(virt_base, 39, || {
            if next >= frames.len() {
                return None;
            }
            let p = fake_phys_start + (next * PAGE_SIZE) as u64;
            next += 1;
            Some(p)
        })
        .unwrap();

        let shared_ro_frame = 0x0040_0000u64;
        let private_rw_frame = 0x0040_1000u64;
        let hh_kernel_frame = 0xFFFF_FFFF_8000_0000u64;

        builder
            .map_4k(shared_ro_frame, PTE_PRESENT | PTE_USER, CacheMode::Wb)
            .unwrap();
        builder
            .map_4k(
                private_rw_frame,
                PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        builder
            .map_4k(hh_kernel_frame, PTE_PRESENT | PTE_GLOBAL, CacheMode::Wb)
            .unwrap();

        let pml4_phys = builder.pml4_phys();
        let hh_entry_before = builder.table_ref(pml4_phys).entries[511];
        assert_ne!(hh_entry_before & PTE_PRESENT, 0);

        let mut freed = alloc::vec::Vec::new();
        let stats = free_user_pagetables(
            pml4_phys,
            virt_base,
            39,
            |phys| phys == shared_ro_frame,
            |phys| freed.push(phys),
        );

        assert_eq!(stats.reclaimed_data_frames, 1);
        assert_eq!(stats.skipped_shared_frames, 1);
        assert_eq!(stats.reclaimed_table_frames, 4);
        assert!(freed.contains(&private_rw_frame));
        assert!(!freed.contains(&shared_ro_frame));
        assert!(freed.contains(&pml4_phys));
        freed.sort_unstable();
        for pair in freed.windows(2) {
            assert_ne!(pair[0], pair[1], "Doppelfreigabe erkannt!");
        }
        assert_eq!(builder.table_ref(pml4_phys).entries[511], hh_entry_before);
    }

    #[test]
    fn higher_half_and_direct_physmap_keep_lower_half_empty_and_rwx_zero() {
        let mut frames: alloc::vec::Vec<TableFrame> =
            (0..64).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
        let fake_phys_start = 0x0010_0000u64;
        let virt_base = (frames.as_mut_ptr() as usize).wrapping_sub(fake_phys_start as usize);
        let mut next = 0usize;

        let mut master = PageTableBuilder::new(virt_base, 39, || {
            if next >= frames.len() {
                return None;
            }
            let p = fake_phys_start + (next * PAGE_SIZE) as u64;
            next += 1;
            Some(p)
        })
        .unwrap();

        // Direct Physical Map: RAM < 4 GiB + High-RAM >= 4 GiB (`0x1_4000_0000`) + GOP FB (PAT-WC).
        let high_ram_phys = 0x0000_0001_4000_0000u64;
        let fb_phys = 0x9000_0000u64;
        master
            .map_range_at(
                DIRECT_PHYS_MAP_OFFSET + 0x0400_0000,
                PhysRegion::from_start_len(0x0400_0000, HUGE_PAGE_2M),
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        master
            .map_range_at(
                DIRECT_PHYS_MAP_OFFSET + high_ram_phys,
                PhysRegion::from_start_len(high_ram_phys, HUGE_PAGE_2M),
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        master
            .map_range_at(
                DIRECT_PHYS_MAP_OFFSET + fb_phys,
                PhysRegion::from_start_len(fb_phys, HUGE_PAGE_2M),
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wc,
            )
            .unwrap();

        // Higher-Half-Kernel @ 0xFFFF_FFFF_8400_0000 -> physisch 0x0400_0000 (strikt W^X).
        let text_v = KERNEL_VIRT_OFFSET + 0x0400_0000;
        let rodata_v = KERNEL_VIRT_OFFSET + 0x0400_2000;
        let data_v = KERNEL_VIRT_OFFSET + 0x0400_4000;
        let guard_v = KERNEL_VIRT_OFFSET + 0x0400_5000;
        master
            .map_range_at(
                text_v,
                PhysRegion::from_start_len(kernel_virt_to_phys(text_v), 0x2000),
                PTE_PRESENT | PTE_GLOBAL,
                CacheMode::Wb,
            )
            .unwrap();
        master
            .map_range_at(
                rodata_v,
                PhysRegion::from_start_len(kernel_virt_to_phys(rodata_v), 0x2000),
                PTE_PRESENT | PTE_GLOBAL | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        master
            .map_range_at(
                data_v,
                PhysRegion::from_start_len(kernel_virt_to_phys(data_v), 0x6000),
                PTE_PRESENT | PTE_WRITABLE | PTE_GLOBAL | PTE_NX,
                CacheMode::Wb,
            )
            .unwrap();
        master.unmap_4k(guard_v).unwrap();

        // 1. Lower Half (`PML4[0..256]`) muss komplett leer sein!
        assert!(master.lower_half_is_empty());
        assert!(master.lookup(0).is_none());
        assert!(master.lookup(0x0400_0000).is_none());

        // 2. Higher-Half-Kernel W^X & Guard-Page prüfen.
        let mask = phys_addr_mask(39);
        let (t_pte, t_2m) = master.lookup(text_v).unwrap();
        assert!(!t_2m);
        assert_eq!(t_pte & mask, 0x0400_0000);
        assert_eq!(t_pte & (PTE_WRITABLE | PTE_NX), 0);
        let (r_pte, _) = master.lookup(rodata_v).unwrap();
        assert_eq!(r_pte & PTE_WRITABLE, 0);
        assert_ne!(r_pte & PTE_NX, 0);
        let (d_pte, _) = master.lookup(data_v).unwrap();
        assert_ne!(d_pte & PTE_WRITABLE, 0);
        assert_ne!(d_pte & PTE_NX, 0);
        assert!(master.lookup(guard_v).is_none());

        // 3. Direct Physical Map inkl. >4 GiB (`0x1_4000_0000`) & PAT-WC GOP prüfen.
        let (hi_pde, hi_2m) = master
            .lookup(DIRECT_PHYS_MAP_OFFSET + high_ram_phys)
            .unwrap();
        assert!(hi_2m);
        assert_eq!(hi_pde & mask, high_ram_phys);
        assert_ne!(hi_pde & PTE_NX, 0);

        let (fb_pde, fb_2m) = master.lookup(DIRECT_PHYS_MAP_OFFSET + fb_phys).unwrap();
        assert!(fb_2m);
        assert_eq!(fb_pde & mask & !(HUGE_PAGE_2M - 1), fb_phys);
        assert_ne!(fb_pde & PDE_PAT_2M, 0);

        // 4. Null RWX-Seiten in der gesamten Hierarchie.
        assert_eq!(master.count_rwx_leaf_pages(), 0);
    }

    #[test]
    fn efi_pml4_shares_higher_half_and_preserves_efi_runtime_rx() {
        let mut frames: alloc::vec::Vec<TableFrame> =
            (0..64).map(|_| TableFrame([0u8; PAGE_SIZE])).collect();
        let fake_phys_start = 0x0020_0000u64;
        let virt_base = (frames.as_mut_ptr() as usize).wrapping_sub(fake_phys_start as usize);
        let mut next = 0usize;
        let mut alloc = || {
            if next >= frames.len() {
                return None;
            }
            let p = fake_phys_start + (next * PAGE_SIZE) as u64;
            next += 1;
            Some(p)
        };

        let master_pml4 = {
            let mut master = PageTableBuilder::new(virt_base, 36, &mut alloc).unwrap();
            master
                .map_range_at(
                    DIRECT_PHYS_MAP_OFFSET + 0x0400_0000,
                    PhysRegion::from_start_len(0x0400_0000, HUGE_PAGE_2M),
                    PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                    CacheMode::Wb,
                )
                .unwrap();
            master
                .map_range_at(
                    KERNEL_VIRT_OFFSET + 0x0400_0000,
                    PhysRegion::from_start_len(0x0400_0000, 0x4000),
                    PTE_PRESENT | PTE_GLOBAL,
                    CacheMode::Wb,
                )
                .unwrap();
            assert!(master.lower_half_is_empty());
            master.pml4_phys()
        };

        let mut efi = PageTableBuilder::new(virt_base, 36, &mut alloc).unwrap();
        efi.copy_upper_half_from(master_pml4);

        // Lower-Half Identity für EfiBootServicesData (Apple-EFI-1.10-Quirk, z. B. A1278 0x8AAF_3020),
        // EfiRuntimeServicesData (Typ 6 = RW+NX), überlappende 2-MiB-Region mit eingebettetem
        // EfiBootServicesCode (Typ 3 = R+X, z. B. A1181 0xBD57_5A3A), EfiRuntimeServicesCode
        // (Typ 5 = R+X, Pass 2) & AP1 0x8000.
        let bs_data_phys = 0x8AAF_3000u64;
        let bs_code_2m_base = 0xBD40_0000u64;
        let bs_code_phys = 0xBD57_5000u64;
        let rt_code_phys = 0x08EE_7000u64;
        let rt_data_phys = 0x7E20_0000u64;
        efi.map_range(
            PhysRegion::from_start_len(bs_data_phys, 0x10_000),
            PTE_PRESENT | PTE_WRITABLE | PTE_NX,
            CacheMode::Wb,
        )
        .unwrap();
        efi.map_range(
            PhysRegion::from_start_len(bs_code_2m_base, HUGE_PAGE_2M),
            PTE_PRESENT | PTE_WRITABLE | PTE_NX,
            CacheMode::Wb,
        )
        .unwrap();
        efi.map_range(
            PhysRegion::from_start_len(rt_data_phys, 0x10_000),
            PTE_PRESENT | PTE_WRITABLE | PTE_NX,
            CacheMode::Wb,
        )
        .unwrap();
        // Pass 2: Typ 3 & Typ 5 splitten ggf. 2-MiB-RW+NX-Seiten sauber auf striktes R+X (0 RWX!).
        efi.map_range(
            PhysRegion::from_start_len(bs_code_phys, 0x4000),
            PTE_PRESENT,
            CacheMode::Wb,
        )
        .unwrap();
        efi.map_range(
            PhysRegion::from_start_len(rt_code_phys, 0x10_000),
            PTE_PRESENT,
            CacheMode::Wb,
        )
        .unwrap();
        efi.map_4k(0x8000, PTE_PRESENT, CacheMode::Wb).unwrap();
        efi.unmap_4k(0).unwrap();

        // Oberhälfte `PML4[256..512]` muss exakt mit `KERNEL_MASTER_PML4` übereinstimmen.
        let master_ro = PageTableBuilder::from_existing(master_pml4, virt_base, 36, || None);
        for idx in 256..512 {
            assert_eq!(efi.pml4_entry(idx), master_ro.pml4_entry(idx));
        }

        // EfiRuntimeServicesCode & EfiBootServicesCode strikt R+X, Nachbarseiten RW+NX, Null unmapped.
        let (rc_pte, _) = efi.lookup(rt_code_phys).unwrap();
        assert_eq!(rc_pte & (PTE_WRITABLE | PTE_NX), 0);
        let (bc_pte, bc_2m) = efi.lookup(0xBD57_5A3A).unwrap();
        assert!(!bc_2m);
        assert_eq!(bc_pte & (PTE_WRITABLE | PTE_NX), 0);
        let (adj_pte, _) = efi.lookup(0xBD57_4000).unwrap();
        assert_ne!(adj_pte & PTE_WRITABLE, 0);
        assert_ne!(adj_pte & PTE_NX, 0);
        let (bs_pte, _) = efi.lookup(bs_data_phys + 0x20).unwrap();
        assert_ne!(bs_pte & PTE_WRITABLE, 0);
        assert_ne!(bs_pte & PTE_NX, 0);
        let (rd_pte, _) = efi.lookup(rt_data_phys).unwrap();
        assert_ne!(rd_pte & PTE_WRITABLE, 0);
        assert_ne!(rd_pte & PTE_NX, 0);
        assert!(efi.lookup(0).is_none());
        assert!(master_ro.lower_half_is_empty());
        assert_eq!(efi.count_rwx_leaf_pages(), 0);
    }
}
