//! Minimale Bare-Metal-`HalPlatform`-Implementierung für den FerrumOS-Kernel.
//!
//! Nach `ExitBootServices()` stehen keine UEFI Boot Services mehr zur Verfügung.
//! Zeitmessung und kurze Wartephasen laufen direkt über `RDTSC` und die vom
//! Bootloader kalibrierte `tsc_hz`.

use ferrum_common::HalPlatform;

/// Liest den x86_64 Time-Stamp Counter (`rdtsc`).
#[inline]
pub fn read_tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: `rdtsc` ist auf x86_64 immer verfügbar und verändert keinen Speicher.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

/// Schreibt ein einzelnes Byte direkt auf den seriellen Port `COM1` (`0x3F8`).
#[inline]
pub fn serial_write_byte(byte: u8) {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        // Auf Transmitter Holding Register Empty (Bit 5 in LSR `0x3FD`) warten.
        for _ in 0..10_000 {
            let lsr: u8;
            core::arch::asm!(
                "in al, dx",
                out("al") lsr,
                in("dx") 0x3FDu16,
                options(nomem, nostack, preserves_flags)
            );
            if (lsr & 0x20) != 0 {
                break;
            }
        }
        core::arch::asm!(
            "out dx, al",
            in("dx") 0x3F8u16,
            in("al") byte,
            options(nomem, nostack, preserves_flags)
        );
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = byte;
}

/// Schreibt eine Zeichenkette auf `COM1` (`0x3F8`) mit allokationsfreier
/// ASCII-Transliteration des Markennamens (`ϜerrumΩΣ` -> `FerrumOS`, `#11`).
pub fn serial_write_str(s: &str) {
    crate::shell::uname::transliterate_com1_ascii(s, |b| {
        if b == b'\n' {
            serial_write_byte(b'\r');
        }
        serial_write_byte(b);
    });
}

/// Plattform-Adapter für den Kernel ohne UEFI Boot Services.
pub struct KernelHalPlatform {
    tsc_hz: u64,
}

impl KernelHalPlatform {
    pub const fn new(tsc_hz: u64) -> Self {
        Self { tsc_hz }
    }
}

impl HalPlatform for KernelHalPlatform {
    fn stall_us(&mut self, us: u64) {
        if self.tsc_hz == 0 {
            for _ in 0..us.saturating_mul(200) {
                core::hint::spin_loop();
            }
            return;
        }
        let ticks = ((self.tsc_hz as u128).saturating_mul(us as u128) / 1_000_000) as u64;
        let start = read_tsc();
        while read_tsc().wrapping_sub(start) < ticks {
            core::hint::spin_loop();
        }
    }

    fn alloc_dma_pages(&mut self, pages: usize) -> Option<u64> {
        crate::mm::alloc_dma_pages(pages)
    }

    fn alloc_pages(&mut self, pages: usize) -> Option<u64> {
        crate::mm::alloc_pages(pages)
    }

    fn free_pages(&mut self, phys: u64, pages: usize) {
        crate::mm::free_pages(phys, pages);
    }

    #[inline]
    fn phys_to_virt(&self, phys: u64) -> usize {
        crate::mm::phys_to_virt(phys)
    }

    fn free_dma_buffer(&mut self, cpu_addr: u64, dma_addr: u64, pages: usize) {
        let phys = if dma_addr != 0 { dma_addr } else { cpu_addr };
        self.free_pages(phys, pages);
    }

    fn read_tsc(&self) -> u64 {
        read_tsc()
    }
}
