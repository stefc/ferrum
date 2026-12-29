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
    pub active: bool,
}

/// Verfolgte DMA-Allokation (verknüpft `user_virt`, `dma_phys` und `dma_id` für `free`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TrackedDma {
    user_virt: usize,
    dma_phys: u64,
    pages: usize,
    dma_id: u32,
    active: bool,
}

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
            bars: [UserMmioBar {
                phys_base: 0,
                user_virt: 0,
                byte_len: 0,
                active: false,
            }; MAX_USER_MMIO_BARS],
            dmas: [TrackedDma {
                user_virt: 0,
                dma_phys: 0,
                pages: 0,
                dma_id: 0,
                active: false,
            }; MAX_USER_DMA_TRACKED],
        }
    }

    /// Registriert ein bereits per `sys_mem_map(DeviceMmio)` eingeblendetes BAR-Fenster.
    pub fn register_mmio_bar(&mut self, phys_base: u64, user_virt: usize, byte_len: u64) -> bool {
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
    pub fn map_and_register_mmio_bar(
        &mut self,
        mmio_handle: u32,
        phys_base: u64,
        byte_len: u64,
    ) -> Option<usize> {
        let va_raw = sys_mem_map(mmio_handle, 0, MEM_MAP_FLAG_WRITE);
        if va_raw <= 0 {
            return None;
        }
        let va = va_raw as usize;
        if !self.register_mmio_bar(phys_base, va, byte_len) {
            let _ = sys_mem_map(mmio_handle, va as u64, MEM_MAP_FLAG_UNMAP);
            return None;
        }
        Some(va)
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
        if pages == 0 || self.dma_pool_handle == u32::MAX {
            return None;
        }
        let slot_idx = self.dmas.iter().position(|d| !d.active)?;
        let rep = sys_call_words(
            self.dma_pool_handle,
            OP_DMA_ALLOC_MAPPED,
            [pages as u64, 0, 0, 0, 0],
        );
        if rep.status != 0 {
            return None;
        }
        let dma_id = rep.words[0] as u32;
        let dma_phys = rep.words[1];
        let user_va = rep.words[2];
        if dma_id == 0 || dma_phys == 0 || user_va == 0 {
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

    fn alloc_dma_region(&mut self, pages: usize) -> Option<DmaAllocation> {
        let (cpu_addr, dma_phys) = self.alloc_dma_buffer(pages)?;
        Some(DmaAllocation {
            cpu_virt: cpu_addr as usize,
            dma_phys,
            pages,
        })
    }

    fn free_dma_buffer(&mut self, cpu_addr: u64, dma_addr: u64, _pages: usize) {
        if let Some(slot) = self
            .dmas
            .iter_mut()
            .find(|d| d.active && (d.dma_phys == dma_addr || d.user_virt as u64 == cpu_addr))
        {
            let dma_id = slot.dma_id;
            slot.active = false;
            let _ = sys_call_words(
                self.dma_pool_handle,
                OP_DMA_FREE_BY_ID,
                [dma_id as u64, 0, 0, 0, 0],
            );
        }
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
}
