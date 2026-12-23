//! Volatile MMIO-Zugriffe und x86-Cache-Kohärenz-Helfer für DMA.

use core::ptr::{read_volatile, write_volatile};

/// Schlanke, kopierbare Beschreibung einer MMIO-Registerregion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MmioRegion {
    base: usize,
}

impl MmioRegion {
    /// Erzeugt eine neue MMIO-Region an der physischen Basisadresse `base`.
    #[inline]
    pub const fn new(base: usize) -> Self {
        Self { base }
    }

    /// Gibt die Basisadresse zurück.
    #[inline]
    pub const fn base(self) -> usize {
        self.base
    }

    /// Liest ein `u8`-Register an `self.base + offset`.
    ///
    /// # Safety
    /// `self.base + offset` muss eine gültige, lesbare MMIO-Adresse sein.
    #[inline]
    pub unsafe fn read_u8(self, offset: usize) -> u8 {
        unsafe { read_volatile((self.base + offset) as *const u8) }
    }

    /// Schreibt ein `u8`-Register an `self.base + offset`.
    ///
    /// # Safety
    /// `self.base + offset` muss eine gültige, beschreibbare MMIO-Adresse sein.
    #[inline]
    pub unsafe fn write_u8(self, offset: usize, value: u8) {
        unsafe { write_volatile((self.base + offset) as *mut u8, value) };
    }

    /// Liest ein `u16`-Register an `self.base + offset`.
    ///
    /// # Safety
    /// `self.base + offset` muss eine gültige, 2-Byte-aligned MMIO-Adresse sein.
    #[inline]
    pub unsafe fn read_u16(self, offset: usize) -> u16 {
        unsafe { read_volatile((self.base + offset) as *const u16) }
    }

    /// Schreibt ein `u16`-Register an `self.base + offset`.
    ///
    /// # Safety
    /// `self.base + offset` muss eine gültige, 2-Byte-aligned MMIO-Adresse sein.
    #[inline]
    pub unsafe fn write_u16(self, offset: usize, value: u16) {
        unsafe { write_volatile((self.base + offset) as *mut u16, value) };
    }

    /// Liest ein `u32`-Register an `self.base + offset`.
    ///
    /// # Safety
    /// `self.base + offset` muss eine gültige, 4-Byte-aligned MMIO-Adresse sein.
    #[inline]
    pub unsafe fn read_u32(self, offset: usize) -> u32 {
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    /// Schreibt ein `u32`-Register an `self.base + offset`.
    ///
    /// # Safety
    /// `self.base + offset` muss eine gültige, 4-Byte-aligned MMIO-Adresse sein.
    #[inline]
    pub unsafe fn write_u32(self, offset: usize, value: u32) {
        unsafe { write_volatile((self.base + offset) as *mut u32, value) };
    }
}

/// Schreibt Cachelines eines Speicherbereichs per `clflush` + `mfence` in den RAM zurück
/// (erforderlich für DMA-Kohärenz auf realen Intel-PCH-Controllern).
///
/// # Safety
/// Der Bereich `[ptr, ptr + len)` muss für lesenden Cache-Flush gültig gemappt sein.
#[inline]
pub unsafe fn flush_cache_range(ptr: *const u8, len: usize) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        const LINE: usize = 64;
        let start = (ptr as usize) & !(LINE - 1);
        let end = (ptr as usize).saturating_add(len);
        let mut addr = start;
        while addr < end {
            unsafe {
                core::arch::asm!("clflush [{0}]", in(reg) addr, options(nostack, preserves_flags));
            }
            addr = addr.saturating_add(LINE);
        }
        unsafe {
            core::arch::asm!("mfence", options(nostack, preserves_flags));
        }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        let _ = (ptr, len);
    }
}
