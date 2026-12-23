//! UEFI-Implementierung von [`ferrum_hal::HalPlatform`] für `ferrum-boot`.

use ferrum_hal::HalPlatform;

use crate::uefi::{
    allocate_dma_pages, allocate_pages_any, allocate_pci_dma_buffer, free_dma_pages,
    free_pci_dma_buffer, locate_pci_io_for_bdf, stall_us, BootServices, PciDmaBuffer,
    PciIoProtocol,
};

const MAX_DMA_MAPPINGS: usize = 4;

/// Bindet die `ferrum-hal`-Basisoperationen an `EFI_BOOT_SERVICES` und
/// optional an `EFI_PCI_IO_PROTOCOL` für IOMMU-/VT-d-konformes DMA-Mapping.
#[derive(Clone, Copy)]
pub struct UefiHalPlatform {
    boot_services: *mut BootServices,
    pci_io: *mut PciIoProtocol,
    mappings: [Option<PciDmaBuffer>; MAX_DMA_MAPPINGS],
    prefer_direct_dma: bool,
    last_used_pci_io: bool,
    pub pci_io_found: bool,
    pub last_alloc_status: usize,
    pub last_map_status: usize,
    pub pci_io_ok_count: u8,
}

impl UefiHalPlatform {
    /// Erzeugt eine neue Plattform-Instanz vor `ExitBootServices()`.
    ///
    /// Bei `prefer_direct_dma == true` (Ivy Bridge: A1278/A1425) wird direktes
    /// `< 4 GiB` `EfiLoaderData`-DMA bevorzugt (`cpu_addr == dma_addr`, geschützt
    /// vor `EfiBootServicesData`-Teardown/Bounce-Buffers beim `ExitBootServices()`).
    ///
    /// # Safety
    /// `boot_services` muss ein gültiger Zeiger auf die aktive
    /// `EFI_BOOT_SERVICES`-Tabelle sein.
    #[inline]
    pub const unsafe fn new(boot_services: *mut BootServices, prefer_direct_dma: bool) -> Self {
        Self {
            boot_services,
            pci_io: core::ptr::null_mut(),
            mappings: [None; MAX_DMA_MAPPINGS],
            prefer_direct_dma,
            last_used_pci_io: false,
            pci_io_found: false,
            last_alloc_status: 0,
            last_map_status: 0,
            pci_io_ok_count: 0,
        }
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

    fn set_dma_device(&mut self, seg: u16, bus: u8, dev: u8, func: u8) {
        self.pci_io = unsafe { locate_pci_io_for_bdf(self.boot_services, seg, bus, dev, func) }
            .unwrap_or(core::ptr::null_mut());
        self.pci_io_found = !self.pci_io.is_null();
    }

    fn alloc_dma_buffer(&mut self, pages: usize) -> Option<(u64, u64)> {
        if !self.prefer_direct_dma && !self.pci_io.is_null() {
            if let Some(slot) = self.mappings.iter_mut().find(|m| m.is_none()) {
                match unsafe { allocate_pci_dma_buffer(self.pci_io, pages) } {
                    Ok(buf) => {
                        *slot = Some(buf);
                        self.last_used_pci_io = true;
                        self.pci_io_ok_count = self.pci_io_ok_count.saturating_add(1);
                        return Some((buf.cpu_addr, buf.dma_addr));
                    }
                    Err((a_st, m_st)) => {
                        self.last_alloc_status = a_st;
                        self.last_map_status = m_st;
                    }
                }
            }
        }
        self.last_used_pci_io = false;
        let phys = self.alloc_dma_pages(pages)?;
        Some((phys, phys))
    }

    fn free_dma_buffer(&mut self, cpu_addr: u64, _dma_addr: u64, pages: usize) {
        for slot in &mut self.mappings {
            if let Some(buf) = *slot {
                if buf.cpu_addr == cpu_addr {
                    unsafe { free_pci_dma_buffer(buf) };
                    *slot = None;
                    return;
                }
            }
        }
        self.free_pages(cpu_addr, pages);
    }

    #[inline]
    fn dma_used_pci_io(&self) -> bool {
        self.last_used_pci_io
    }

    #[inline]
    fn read_tsc(&self) -> u64 {
        #[cfg(target_arch = "x86_64")]
        {
            unsafe { core::arch::x86_64::_rdtsc() }
        }
        #[cfg(target_arch = "x86")]
        {
            unsafe { core::arch::x86::_rdtsc() }
        }
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        {
            0
        }
    }
}
