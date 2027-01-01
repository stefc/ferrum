//! `#![no_std]`-Implementierung von [`ferrum_common::HalPlatform`] für Ring-3-Treiber (`Phase B`).
//!
//! - `stall_us(us)` läuft komplett Zero-Syscall über die `ClockPage` (`lfence; rdtsc`).
//! - `mmio_virt(bar_phys)` übersetzt ausschließlich registrierte `DeviceMmio`-BAR-Fenster und
//!   weist Out-of-Bounds-Zugriffe strikt ab (`0`).
//! - `alloc_dma_region(pages)` / `free_dma_region` nutzen das `DmaPool`-Handle (`OP_DMA_ALLOC` /
//!   `OP_DMA_FREE`) kombiniert mit `sys_mem_map(DmaMem)` in `ZoneDma32` (`VT-d`-isoliert).

use ferrum_common::uabi::{OP_DMA_ALLOC_MAPPED, OP_DMA_FREE_BY_ID};
use ferrum_common::{DmaAllocation, HalPlatform};

use crate::clock::{read_tsc_serialized, ClockPageReader};
use crate::syscall::{
    sys_call_words, sys_mem_map, CAP_CLOCK_PAGE, MEM_MAP_FLAG_UNMAP, MEM_MAP_FLAG_WRITE,
};

/// Maximale Anzahl gemappter MMIO-BAR-Fenster pro Ring-3-Treiber.
pub const MAX_USER_MMIO_BARS: usize = 12;

/// Maximale Anzahl gleichzeitig verfolgter `DmaAllocation`s pro Ring-3-Treiber.
pub const MAX_USER_DMA_TRACKED: usize = 192;

/// Registriertes MMIO-BAR-Fenster (`bar_phys -> user_virt`, strikt begrenzt auf `byte_len`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserMmioBar {
    pub phys_base: u64,
    pub user_virt: usize,
    pub byte_len: u64,
    pub mmio_handle: u32,
    pub active: bool,
}

const EMPTY_BAR: UserMmioBar = UserMmioBar {
    phys_base: 0,
    user_virt: 0,
    byte_len: 0,
    mmio_handle: u32::MAX,
    active: false,
};

/// Verfolgte DMA-Allokation (verknüpft `user_virt`, `dma_phys` und `dma_id` für `free`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TrackedDma {
    user_virt: usize,
    dma_phys: u64,
    pages: usize,
    dma_id: u32,
    active: bool,
}

const EMPTY_DMA: TrackedDma = TrackedDma {
    user_virt: 0,
    dma_phys: 0,
    pages: 0,
    dma_id: 0,
    active: false,
};

/// Ring-3-Plattform-Implementierung für `ferrum-hal-{usb,storage,audio}`.
pub struct UserHalPlatform {
    dma_pool_handle: u32,
    clock: Option<ClockPageReader>,
    fallback_tsc_hz: u64,
    bars: [UserMmioBar; MAX_USER_MMIO_BARS],
    dmas: [TrackedDma; MAX_USER_DMA_TRACKED],
}

impl UserHalPlatform {
    /// Erzeugt eine neue Ring-3-Plattform mit optionaler `ClockPage`-Bindung und `DmaPool`-Handle.
    pub fn new(dma_pool_handle: u32, fallback_tsc_hz: u64) -> Self {
        let clock = ClockPageReader::map_from_handle(CAP_CLOCK_PAGE);
        Self {
            dma_pool_handle,
            clock,
            fallback_tsc_hz: fallback_tsc_hz.max(1_000_000_000),
            bars: [EMPTY_BAR; MAX_USER_MMIO_BARS],
            dmas: [EMPTY_DMA; MAX_USER_DMA_TRACKED],
        }
    }

    /// Registriert ein bereits per `sys_mem_map(DeviceMmio)` eingeblendetes BAR-Fenster.
    pub fn register_mmio_bar(&mut self, phys_base: u64, user_virt: usize, byte_len: u64) -> bool {
        self.register_mmio_bar_with_handle(phys_base, user_virt, byte_len, u32::MAX)
    }

    fn register_mmio_bar_with_handle(
        &mut self,
        phys_base: u64,
        user_virt: usize,
        byte_len: u64,
        mmio_handle: u32,
    ) -> bool {
        if phys_base == 0 || user_virt == 0 || byte_len == 0 {
            return false;
        }
        let Some(slot) = self.bars.iter_mut().find(|b| !b.active) else {
            return false;
        };
        *slot = UserMmioBar {
            phys_base,
            user_virt,
            byte_len,
            mmio_handle,
            active: true,
        };
        true
    }

    /// Registriert einen bereits vorab gemappten physischen Puffer (z. B. Audio-Handoff-Ring/Song)
    /// für `phys_to_virt`-Übersetzungen ohne `OP_DMA_FREE` beim Aufräumen.
    pub fn register_pre_mapped_dma(
        &mut self,
        dma_phys: u64,
        user_virt: usize,
        pages: usize,
    ) -> bool {
        if dma_phys == 0 || user_virt == 0 || pages == 0 {
            return false;
        }
        let Some(slot) = self.dmas.iter_mut().find(|d| !d.active) else {
            return false;
        };
        *slot = TrackedDma {
            user_virt,
            dma_phys,
            pages,
            dma_id: 0,
            active: true,
        };
        true
    }

    /// Mappt ein `DeviceMmio`-Handle via `sys_mem_map` und registriert das BAR-Fenster direkt.
    ///
    /// Bereits aktiv gemappte BARs mit identischem `(phys_base, byte_len)` werden wiederverwendet;
    /// bei Abweichung (`byte_len` oder `mmio_handle` mit anderer Region) wird der alte BAR zuvor
    /// sauber entmappt.
    pub fn map_and_register_mmio_bar(
        &mut self,
        mmio_handle: u32,
        phys_base: u64,
        byte_len: u64,
    ) -> Option<usize> {
        self.map_and_register_mmio_bar_with(
            mmio_handle,
            phys_base,
            byte_len,
            |h| sys_mem_map(h, 0, MEM_MAP_FLAG_WRITE),
            |h, va| {
                let _ = sys_mem_map(h, va, MEM_MAP_FLAG_UNMAP);
            },
        )
    }

    /// Testbare Kernlogik für [`Self::map_and_register_mmio_bar`].
    pub fn map_and_register_mmio_bar_with<FMap, FUnmap>(
        &mut self,
        mmio_handle: u32,
        phys_base: u64,
        byte_len: u64,
        mut map_fn: FMap,
        mut unmap_fn: FUnmap,
    ) -> Option<usize>
    where
        FMap: FnMut(u32) -> i64,
        FUnmap: FnMut(u32, u64),
    {
        if phys_base == 0 || byte_len == 0 {
            return None;
        }
        let mut exact_va: Option<usize> = None;
        for bar in &mut self.bars {
            if !bar.active {
                continue;
            }
            // Mehrere Geräte können sich eine physische 4-KiB-Seite teilen (A1278: EHCI `00:1A.0`
            // @ `0xA0816C00` und `00:1D.0` @ `0xA0816800`). Ein fremdes Handle auf derselben Seite
            // darf daher niemals entmappt werden, sonst greift der erste Controller ins Leere (#PF).
            let same_device = mmio_handle == u32::MAX
                || bar.mmio_handle == u32::MAX
                || bar.mmio_handle == mmio_handle;
            if same_device && bar.phys_base == phys_base && bar.byte_len == byte_len {
                if bar.mmio_handle == u32::MAX && mmio_handle != u32::MAX {
                    bar.mmio_handle = mmio_handle;
                }
                exact_va = Some(bar.user_virt);
                break;
            }
            let stale_same_handle = mmio_handle != u32::MAX && bar.mmio_handle == mmio_handle;
            let stale_untracked = mmio_handle == u32::MAX
                && bar.mmio_handle == u32::MAX
                && bar.phys_base == phys_base;
            if stale_same_handle || stale_untracked {
                if bar.mmio_handle != u32::MAX {
                    unmap_fn(bar.mmio_handle, bar.user_virt as u64);
                }
                *bar = EMPTY_BAR;
            }
        }
        if let Some(va) = exact_va {
            return Some(va);
        }

        let va_raw = map_fn(mmio_handle);
        if va_raw <= 0 {
            return None;
        }
        let va = va_raw as usize;
        if !self.register_mmio_bar_with_handle(phys_base, va, byte_len, mmio_handle) {
            unmap_fn(mmio_handle, va as u64);
            return None;
        }
        Some(va)
    }

    /// Entmappt das für `phys_base` (und optional `mmio_handle`, `u32::MAX` = beliebig) registrierte
    /// MMIO-BAR-Fenster und gibt den Slot frei.
    pub fn unmap_mmio_bar(&mut self, phys_base: u64, mmio_handle: u32) -> bool {
        self.unmap_mmio_bar_with(phys_base, mmio_handle, |h, va| {
            let _ = sys_mem_map(h, va, MEM_MAP_FLAG_UNMAP);
        })
    }

    /// Testbare Kernlogik für [`Self::unmap_mmio_bar`].
    pub fn unmap_mmio_bar_with<FUnmap>(
        &mut self,
        phys_base: u64,
        mmio_handle: u32,
        mut unmap_fn: FUnmap,
    ) -> bool
    where
        FUnmap: FnMut(u32, u64),
    {
        if phys_base == 0 {
            return false;
        }
        let mut removed = false;
        for bar in &mut self.bars {
            if bar.active
                && bar.phys_base == phys_base
                && (mmio_handle == u32::MAX || bar.mmio_handle == mmio_handle)
            {
                if bar.mmio_handle != u32::MAX {
                    unmap_fn(bar.mmio_handle, bar.user_virt as u64);
                }
                *bar = EMPTY_BAR;
                removed = true;
            }
        }
        removed
    }

    /// Anzahl aktuell aktiver MMIO-BAR-Slots.
    pub fn active_mmio_bar_count(&self) -> usize {
        self.bars.iter().filter(|b| b.active).count()
    }

    /// Anzahl aktuell getrackter DMA-Einträge (inkl. Pre-Mapped).
    pub fn active_dma_count(&self) -> usize {
        self.dmas.iter().filter(|d| d.active).count()
    }

    /// Anzahl selbst allozierter (`dma_id != 0`) DMA-Einträge.
    pub fn active_owned_dma_count(&self) -> usize {
        self.dmas
            .iter()
            .filter(|d| d.active && d.dma_id != 0)
            .count()
    }

    /// Alloziert und mappt einen DMA-Puffer über den übergebenen `DmaPool`-Callback.
    pub fn alloc_dma_buffer_with<FAlloc>(
        &mut self,
        pages: usize,
        mut alloc_fn: FAlloc,
    ) -> Option<(u64, u64)>
    where
        FAlloc: FnMut(u32, usize) -> (i64, u32, u64, u64),
    {
        if pages == 0 || self.dma_pool_handle == u32::MAX {
            return None;
        }
        let slot_idx = self.dmas.iter().position(|d| !d.active)?;
        let (status, dma_id, dma_phys, user_va) = alloc_fn(self.dma_pool_handle, pages);
        if status != 0 || dma_id == 0 || dma_phys == 0 || user_va == 0 {
            return None;
        }
        self.dmas[slot_idx] = TrackedDma {
            user_virt: user_va as usize,
            dma_phys,
            pages,
            dma_id,
            active: true,
        };
        Some((user_va, dma_phys))
    }

    /// Gibt eine einzelne DMA-Allokation über den übergebenen Callback frei (`dma_id != 0`).
    pub fn free_dma_buffer_with<FFree>(&mut self, cpu_addr: u64, dma_addr: u64, mut free_fn: FFree)
    where
        FFree: FnMut(u32, u32),
    {
        if cpu_addr == 0 && dma_addr == 0 {
            return;
        }
        if let Some(slot) = self.dmas.iter_mut().find(|d| {
            d.active
                && ((dma_addr != 0 && d.dma_phys == dma_addr)
                    || (cpu_addr != 0 && d.user_virt as u64 == cpu_addr))
        }) {
            let dma_id = slot.dma_id;
            *slot = EMPTY_DMA;
            if dma_id != 0 && self.dma_pool_handle != u32::MAX {
                free_fn(self.dma_pool_handle, dma_id);
            }
        }
    }

    /// Gibt alle vom Treiber selbst allozierten DMA-Puffer (`dma_id != 0`) frei; vorab
    /// registrierte `register_pre_mapped_dma`-Einträge (`dma_id == 0`) bleiben unberührt.
    pub fn free_all_owned_dma(&mut self) -> usize {
        self.free_all_owned_dma_with(|pool, dma_id| {
            let _ = sys_call_words(pool, OP_DMA_FREE_BY_ID, [dma_id as u64, 0, 0, 0, 0]);
        })
    }

    /// Testbare Kernlogik für [`Self::free_all_owned_dma`].
    pub fn free_all_owned_dma_with<FFree>(&mut self, mut free_fn: FFree) -> usize
    where
        FFree: FnMut(u32, u32),
    {
        let mut freed = 0usize;
        for slot in &mut self.dmas {
            if slot.active && slot.dma_id != 0 {
                let dma_id = slot.dma_id;
                *slot = EMPTY_DMA;
                if self.dma_pool_handle != u32::MAX {
                    free_fn(self.dma_pool_handle, dma_id);
                }
                freed += 1;
            }
        }
        freed
    }

    /// Übersetzt eine physische BAR-Adresse streng grenzengeprüft in die User-Virt-Adresse.
    /// Gibt `None` zurück, wenn `phys` außerhalb aller registrierten BAR-Fenster liegt!
    pub fn translate_mmio_checked(&self, phys: u64) -> Option<usize> {
        for bar in &self.bars {
            if !bar.active {
                continue;
            }
            if let Some(off) = phys.checked_sub(bar.phys_base) {
                if off < bar.byte_len {
                    return bar.user_virt.checked_add(off as usize);
                }
            }
        }
        None
    }

    /// Übersetzt eine bekannte `dma_phys`-Adresse aus aktiven `DmaAllocation`s in `cpu_virt`.
    pub fn translate_dma_checked(&self, phys: u64) -> Option<usize> {
        for d in &self.dmas {
            if !d.active {
                continue;
            }
            let span = (d.pages as u64).saturating_mul(4096);
            if let Some(off) = phys.checked_sub(d.dma_phys) {
                if off < span {
                    return d.user_virt.checked_add(off as usize);
                }
            }
        }
        None
    }

    #[inline]
    fn tsc_hz(&self) -> u64 {
        self.clock
            .as_ref()
            .map(|c| c.tsc_hz())
            .filter(|&hz| hz > 0)
            .unwrap_or(self.fallback_tsc_hz)
    }
}

impl HalPlatform for UserHalPlatform {
    fn stall_us(&mut self, us: u64) {
        if us == 0 {
            return;
        }
        let hz = self.tsc_hz();
        let wait_ticks = ((hz as u128).saturating_mul(us as u128) / 1_000_000) as u64;
        let t0 = read_tsc_serialized();
        while read_tsc_serialized().wrapping_sub(t0) < wait_ticks {
            core::hint::spin_loop();
        }
    }

    fn alloc_dma_pages(&mut self, pages: usize) -> Option<u64> {
        self.alloc_dma_region(pages).map(|a| a.dma_phys)
    }

    fn alloc_pages(&mut self, pages: usize) -> Option<u64> {
        self.alloc_dma_pages(pages)
    }

    fn free_pages(&mut self, phys: u64, pages: usize) {
        if let Some(va) = self.translate_dma_checked(phys) {
            self.free_dma_buffer(va as u64, phys, pages);
        }
    }

    fn phys_to_virt(&self, phys: u64) -> usize {
        self.translate_dma_checked(phys)
            .or_else(|| self.translate_mmio_checked(phys))
            .unwrap_or(0)
    }

    fn mmio_virt(&self, phys: u64) -> usize {
        self.translate_mmio_checked(phys).unwrap_or(0)
    }

    fn alloc_dma_buffer(&mut self, pages: usize) -> Option<(u64, u64)> {
        self.alloc_dma_buffer_with(pages, |pool, pgs| {
            let rep = sys_call_words(pool, OP_DMA_ALLOC_MAPPED, [pgs as u64, 0, 0, 0, 0]);
            (rep.status, rep.words[0] as u32, rep.words[1], rep.words[2])
        })
    }

    fn alloc_dma_region(&mut self, pages: usize) -> Option<DmaAllocation> {
        let (cpu_addr, dma_phys) = self.alloc_dma_buffer(pages)?;
        Some(DmaAllocation {
            cpu_virt: cpu_addr as usize,
            dma_phys,
            pages,
        })
    }

    fn free_dma_buffer(&mut self, cpu_addr: u64, dma_addr: u64, _pages: usize) {
        self.free_dma_buffer_with(cpu_addr, dma_addr, |pool, dma_id| {
            let _ = sys_call_words(pool, OP_DMA_FREE_BY_ID, [dma_id as u64, 0, 0, 0, 0]);
        });
    }

    fn read_tsc(&self) -> u64 {
        read_tsc_serialized()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_offset_translation_rejects_out_of_bounds_mmio_ranges() {
        let mut plat = UserHalPlatform::new(u32::MAX, 2_000_000_000);
        assert!(plat.register_mmio_bar(0xFEA0_0000, 0x0000_4000_0000_0000, 0x1_0000));

        // Gültige Offsets innerhalb `[0xFEA0_0000, 0xFEA1_0000)`.
        assert_eq!(
            plat.translate_mmio_checked(0xFEA0_0000),
            Some(0x0000_4000_0000_0000)
        );
        assert_eq!(
            plat.translate_mmio_checked(0xFEA0_FFFC),
            Some(0x0000_4000_0000_FFFC)
        );

        // Exakte obere Grenze und Adressen unterhalb/oberhalb müssen abgelehnt werden!
        assert_eq!(plat.translate_mmio_checked(0xFEA1_0000), None);
        assert_eq!(plat.translate_mmio_checked(0xFE9F_FFFC), None);
        assert_eq!(plat.translate_mmio_checked(0x0000_0000), None);
        assert_eq!(plat.mmio_virt(0xFEA1_0000), 0);
    }

    #[test]
    fn mmio_bar_deduplicates_exact_and_unmaps_on_deviation_or_explicit_unmap() {
        let mut plat = UserHalPlatform::new(u32::MAX, 2_000_000_000);
        let mut map_calls = 0usize;
        let mut unmapped: [(u32, u64); 8] = [(0, 0); 8];
        let mut unmap_calls = 0usize;
        let mut next_va = 0x0000_4000_0000_0000i64;

        // 1. Erstes Mapping belegt Slot 0; 20 Wiederholungen mit identischem `(phys_base, byte_len)`
        //    dürfen weder `map_fn` erneut aufrufen noch die 12-Slot-Tabelle erschöpfen.
        let va1 = plat
            .map_and_register_mmio_bar_with(
                10,
                0xFEA0_0000,
                0x1_0000,
                |_| {
                    map_calls += 1;
                    let cur = next_va;
                    next_va += 0x10_0000;
                    cur
                },
                |h, va| {
                    unmapped[unmap_calls] = (h, va);
                    unmap_calls += 1;
                },
            )
            .expect("initial BAR map");
        assert_eq!(map_calls, 1);
        assert_eq!(plat.active_mmio_bar_count(), 1);

        for _ in 0..20 {
            let va_dup = plat
                .map_and_register_mmio_bar_with(
                    10,
                    0xFEA0_0000,
                    0x1_0000,
                    |_| {
                        map_calls += 1;
                        0x0000_4FFF_0000_0000
                    },
                    |h, va| {
                        unmapped[unmap_calls] = (h, va);
                        unmap_calls += 1;
                    },
                )
                .expect("dedup BAR map");
            assert_eq!(va_dup, va1);
        }
        assert_eq!(map_calls, 1);
        assert_eq!(unmap_calls, 0);
        assert_eq!(plat.active_mmio_bar_count(), 1);

        // 2. Abweichende `byte_len` bei gleicher `phys_base` und GLEICHEM Handle muss das alte
        //    Mapping entmappen und den Slot sauber mit dem neuen Mapping ersetzen.
        let va2 = plat
            .map_and_register_mmio_bar_with(
                10,
                0xFEA0_0000,
                0x2_0000,
                |_| {
                    map_calls += 1;
                    let cur = next_va;
                    next_va += 0x10_0000;
                    cur
                },
                |h, va| {
                    unmapped[unmap_calls] = (h, va);
                    unmap_calls += 1;
                },
            )
            .expect("remap on byte_len change");
        assert_ne!(va2, va1);
        assert_eq!(map_calls, 2);
        assert_eq!(unmap_calls, 1);
        assert_eq!(unmapped[0], (10, va1 as u64));
        assert_eq!(plat.active_mmio_bar_count(), 1);
        assert_eq!(
            plat.translate_mmio_checked(0xFEA1_FFFC),
            Some(va2 + 0x1_FFFC)
        );

        // 3. Explizites `unmap_mmio_bar_with` gibt Slot und Mapping mit gespeichertem Handle `10` frei.
        assert!(plat.unmap_mmio_bar_with(0xFEA0_0000, u32::MAX, |h, va| {
            unmapped[unmap_calls] = (h, va);
            unmap_calls += 1;
        }));
        assert_eq!(unmap_calls, 2);
        assert_eq!(unmapped[1], (10, va2 as u64));
        assert_eq!(plat.active_mmio_bar_count(), 0);
        assert_eq!(plat.translate_mmio_checked(0xFEA0_0000), None);
    }

    #[test]
    fn shared_bar_page_of_two_devices_keeps_both_mappings() {
        // A1278: EHCI `00:1A.0` (`0xA0816C00`) und `00:1D.0` (`0xA0816800`) liegen auf derselben
        // 4-KiB-Seite `0xA0816000`, aber mit unterschiedlichen Handles und Längen.
        let mut plat = UserHalPlatform::new(u32::MAX, 2_000_000_000);
        let mut unmaps = 0usize;
        let mut next_va = 0x0000_4000_0005_D000i64;
        let va1 = plat
            .map_and_register_mmio_bar_with(
                20,
                0xA081_6000,
                0x4C00,
                |_| {
                    let cur = next_va;
                    next_va += 0x10_0000;
                    cur
                },
                |_, _| unmaps += 1,
            )
            .expect("EHCI #1");
        let va2 = plat
            .map_and_register_mmio_bar_with(
                21,
                0xA081_6000,
                0x4800,
                |_| {
                    let cur = next_va;
                    next_va += 0x10_0000;
                    cur
                },
                |_, _| unmaps += 1,
            )
            .expect("EHCI #2");
        assert_ne!(va1, va2);
        assert_eq!(
            unmaps, 0,
            "fremdes Handle auf geteilter Seite darf nicht entmappt werden"
        );
        assert_eq!(plat.active_mmio_bar_count(), 2);

        // Entmappen von EHCI #2 (Handle 21) lässt EHCI #1 (Handle 20) unangetastet.
        assert!(plat.unmap_mmio_bar_with(0xA081_6000, 21, |h, _| {
            assert_eq!(h, 21);
            unmaps += 1;
        }));
        assert_eq!(unmaps, 1);
        assert_eq!(plat.active_mmio_bar_count(), 1);
    }

    #[test]
    fn free_dma_skips_premapped_and_free_all_owned_dma_cleans_owned_entries() {
        let mut plat = UserHalPlatform::new(7, 2_000_000_000);
        // Pre-Mapped-Region (`dma_id == 0`) registrieren.
        assert!(plat.register_pre_mapped_dma(0x1000_0000, 0x0000_5000_0000_0000, 2));

        // Zwei eigene DMA-Allokationen (`dma_id != 0`) registrieren.
        let mut next_id = 100u32;
        let (cpu1, dma1) = plat
            .alloc_dma_buffer_with(1, |pool, pgs| {
                assert_eq!(pool, 7);
                assert_eq!(pgs, 1);
                let id = next_id;
                next_id += 1;
                (0, id, 0x2000_0000, 0x0000_5100_0000_0000)
            })
            .expect("dma1");
        let (_cpu2, _dma2) = plat
            .alloc_dma_buffer_with(2, |pool, pgs| {
                assert_eq!(pool, 7);
                assert_eq!(pgs, 2);
                let id = next_id;
                next_id += 1;
                (0, id, 0x2001_0000, 0x0000_5200_0000_0000)
            })
            .expect("dma2");

        assert_eq!(plat.active_dma_count(), 3);
        assert_eq!(plat.active_owned_dma_count(), 2);

        // `free_dma_buffer_with` auf Pre-Mapped darf KEIN `OP_DMA_FREE_BY_ID` auslösen!
        let mut freed_ids = [0u32; 4];
        let mut freed_len = 0usize;
        plat.free_dma_buffer_with(0x0000_5000_0000_0000, 0x1000_0000, |_, id| {
            freed_ids[freed_len] = id;
            freed_len += 1;
        });
        assert_eq!(freed_len, 0);
        assert_eq!(plat.active_dma_count(), 2);
        assert_eq!(plat.active_owned_dma_count(), 2);

        // Ein weiteres Pre-Mapped-Objekt wieder einhängen und danach `free_all_owned_dma_with` rufen:
        // Pre-Mapped muss bleiben, beide owned IDs (`100`, `101`) müssen exakt einmal freigegeben werden.
        assert!(plat.register_pre_mapped_dma(0x1000_0000, 0x0000_5000_0000_0000, 2));
        assert_eq!(plat.active_dma_count(), 3);

        let freed_count = plat.free_all_owned_dma_with(|pool, id| {
            assert_eq!(pool, 7);
            freed_ids[freed_len] = id;
            freed_len += 1;
        });
        assert_eq!(freed_count, 2);
        assert_eq!(freed_len, 2);
        assert_eq!(&freed_ids[..2], &[100, 101]);
        assert_eq!(plat.active_owned_dma_count(), 0);
        assert_eq!(plat.active_dma_count(), 1);
        assert_eq!(
            plat.translate_dma_checked(0x1000_0000),
            Some(0x0000_5000_0000_0000)
        );
        assert_eq!(plat.translate_dma_checked(dma1), None);
        assert_eq!(cpu1, 0x0000_5100_0000_0000);
    }
}
