//! UEFI-Implementierung von [`ferrum_hal::HalPlatform`] für `ferrum-boot`.

use ferrum_hal::HalPlatform;

use crate::uefi::{allocate_dma_pages, allocate_pages_any, free_dma_pages, stall_us, BootServices};

/// Bindet die `ferrum-hal`-Basisoperationen an `EFI_BOOT_SERVICES`.
#[derive(Clone, Copy)]
pub struct UefiHalPlatform {
    boot_services: *mut BootServices,
}

impl UefiHalPlatform {
    /// Erzeugt eine neue Plattform-Instanz vor `ExitBootServices()`.
    ///
    /// # Safety
    /// `boot_services` muss ein gültiger Zeiger auf die aktive
    /// `EFI_BOOT_SERVICES`-Tabelle sein.
    #[inline]
    pub const unsafe fn new(boot_services: *mut BootServices) -> Self {
        Self { boot_services }
    }
}

impl HalPlatform for UefiHalPlatform {
    #[inline]
    fn stall_us(&mut self, us: u64) {
        unsafe { stall_us(self.boot_services, us as usize) };
    }

    #[inline]
    fn alloc_dma_pages(&mut self, pages: usize) -> Option<u64> {
        unsafe { allocate_dma_pages(self.boot_services, pages) }
    }

    #[inline]
    fn alloc_pages(&mut self, pages: usize) -> Option<u64> {
        unsafe { allocate_pages_any(self.boot_services, pages) }
    }

    #[inline]
    fn free_pages(&mut self, phys: u64, pages: usize) {
        unsafe { free_dma_pages(self.boot_services, phys, pages) };
    }

    #[inline]
    fn read_tsc(&self) -> u64 {
        #[cfg(target_arch = "x86_64")]
        {
            unsafe { core::arch::x86_64::_rdtsc() }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            0
        }
    }
}
