//! PCI-Konfigurationsraum-Zugriff (`0xCF8`/`0xCFC`), D0-Wakeup und Helfer.

use ferrum_common::{HalPlatform, PciConfigBus};

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
const PCI_CONFIG_ADDR: u16 = 0xCF8;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
const PCI_CONFIG_DATA: u16 = 0xCFC;

/// Berechnet die PCI-Mechanism-1-Konfigurationsadresse.
#[inline]
pub const fn pci_config_addr(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32 & 0x1F) << 11)
        | ((func as u32 & 0x07) << 8)
        | ((offset as u32) & 0xFC)
}

/// Liest ein `u8` aus dem PCI-Konfigurationsraum über [`PciConfigBus`].
#[inline]
pub fn pci_read_u8(bus: &impl PciConfigBus, b: u8, d: u8, f: u8, offset: u8) -> u8 {
    let val = bus.read_u32(b, d, f, offset & 0xFC);
    let shift = ((offset & 3) * 8) as u32;
    ((val >> shift) & 0xFF) as u8
}

/// Schreibt ein `u8` in den PCI-Konfigurationsraum (Read-Modify-Write).
#[inline]
pub fn pci_write_u8(bus: &mut impl PciConfigBus, b: u8, d: u8, f: u8, offset: u8, value: u8) {
    let aligned = offset & 0xFC;
    let shift = ((offset & 3) * 8) as u32;
    let mask = !(0xFFu32 << shift);
    let cur = bus.read_u32(b, d, f, aligned);
    bus.write_u32(b, d, f, aligned, (cur & mask) | ((value as u32) << shift));
}

/// Liest ein `u16` aus dem PCI-Konfigurationsraum über [`PciConfigBus`].
#[inline]
pub fn pci_read_u16(bus: &impl PciConfigBus, b: u8, d: u8, f: u8, offset: u8) -> u16 {
    let val = bus.read_u32(b, d, f, offset & 0xFC);
    let shift = ((offset & 2) * 8) as u32;
    ((val >> shift) & 0xFFFF) as u16
}

/// Schreibt ein `u16` in den PCI-Konfigurationsraum (Read-Modify-Write).
#[inline]
pub fn pci_write_u16(bus: &mut impl PciConfigBus, b: u8, d: u8, f: u8, offset: u8, value: u16) {
    let aligned = offset & 0xFC;
    let shift = ((offset & 2) * 8) as u32;
    let mask = !(0xFFFFu32 << shift);
    let cur = bus.read_u32(b, d, f, aligned);
    bus.write_u32(b, d, f, aligned, (cur & mask) | ((value as u32) << shift));
}

/// Weckt ein PCI-Gerät über die Power-Management-Capability (`0x01`)
/// aus `D1/D2/D3hot` nach `D0` und liefert den aktuellen `PMCSR`-Wert zurück.
pub fn ensure_pci_power_d0(
    platform: &mut (impl HalPlatform + ?Sized),
    pci: &mut impl PciConfigBus,
    bus: u8,
    dev: u8,
    func: u8,
) -> u16 {
    let status = pci_read_u16(pci, bus, dev, func, 0x06);
    if (status & (1 << 4)) == 0 {
        return 0xFFFF;
    }
    let mut ptr = pci_read_u8(pci, bus, dev, func, 0x34) & 0xFC;
    for _ in 0..48 {
        if ptr == 0 || ptr == 0xFC {
            break;
        }
        let cap_id = pci_read_u8(pci, bus, dev, func, ptr);
        if cap_id == 0x01 {
            let pmcsr = pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(4));
            if (pmcsr & 0x03) != 0 {
                pci_write_u16(pci, bus, dev, func, ptr.wrapping_add(4), pmcsr & !0x03);
                platform.stall_us(10_000);
                return pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(4));
            }
            return pmcsr;
        }
        ptr = pci_read_u8(pci, bus, dev, func, ptr.wrapping_add(1)) & 0xFC;
    }
    0xFFFF
}

/// Direkter x86-I/O-Port-Zugriff (`0xCF8`/`0xCFC`) auf den PCI-Konfigurationsraum.
#[derive(Clone, Copy, Debug, Default)]
pub struct X86PortPciBus;

/// Maximale Anzahl gleichzeitig unterstützter PCIe-ECAM-Segmente (`MCFG`).
pub const MAX_ECAM_WINDOWS: usize = 4;

/// Ein gemapptes PCIe-ECAM-Fenster aus der ACPI-`MCFG`-Tabelle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EcamWindow {
    /// CPU-seitige Basisadresse des ECAM-MMIO-Bereichs (`UC` gemappt).
    pub base_addr: u64,
    /// PCI-Segmentgruppennummer (typ. `0`).
    pub segment: u16,
    /// Erster abgedeckter Bus (inklusive).
    pub start_bus: u8,
    /// Letzter abgedeckter Bus (inklusive).
    pub end_bus: u8,
}

impl EcamWindow {
    /// Prüft, ob dieses ECAM-Fenster aktiv ist und `bus` abdeckt.
    #[inline]
    pub const fn covers(&self, bus: u8) -> bool {
        self.base_addr != 0 && bus >= self.start_bus && bus <= self.end_bus
    }

    /// Berechnet den Byte-Offset innerhalb dieses ECAM-Fensters (4-Byte-aligned).
    #[inline]
    pub const fn offset(&self, bus: u8, dev: u8, func: u8, reg: u16) -> Option<usize> {
        if !self.covers(bus) || dev >= 32 || func >= 8 || reg >= 4096 {
            return None;
        }
        let rel_bus = (bus - self.start_bus) as usize;
        Some(
            (rel_bus << 20)
                | ((dev as usize) << 15)
                | ((func as usize) << 12)
                | ((reg as usize) & 0xFFC),
        )
    }
}

/// Hybrider PCI-/PCIe-Konfigurationsbus: nutzt `MCFG`-ECAM (`0..4096 B`) für
/// abgedeckte Busse und fällt nahtlos auf Legacy-Ports `0xCF8`/`0xCFC` zurück.
#[derive(Clone, Debug)]
pub struct HybridPciBus {
    windows: [EcamWindow; MAX_ECAM_WINDOWS],
    window_count: usize,
    fallback: X86PortPciBus,
}

impl HybridPciBus {
    /// Erzeugt einen hybriden Bus ohne ECAM-Fenster (reiner `0xCF8`/`0xCFC`-Fallback).
    pub const fn new() -> Self {
        Self {
            windows: [EcamWindow {
                base_addr: 0,
                segment: 0,
                start_bus: 0,
                end_bus: 0,
            }; MAX_ECAM_WINDOWS],
            window_count: 0,
            fallback: X86PortPciBus,
        }
    }

    /// Erzeugt einen hybriden Bus mit vorab registrierten ECAM-Fenstern.
    pub fn with_windows(windows: &[EcamWindow]) -> Self {
        let mut bus = Self::new();
        for &w in windows {
            if !bus.add_window(w) {
                break;
            }
        }
        bus
    }

    /// Fügt ein weiteres ECAM-Fenster hinzu (max. [`MAX_ECAM_WINDOWS`]).
    pub fn add_window(&mut self, window: EcamWindow) -> bool {
        if window.base_addr == 0 || self.window_count >= MAX_ECAM_WINDOWS {
            return false;
        }
        self.windows[self.window_count] = window;
        self.window_count += 1;
        true
    }

    /// Anzahl der registrierten ECAM-Fenster.
    #[inline]
    pub fn window_count(&self) -> usize {
        self.window_count
    }

    /// Sucht das passende ECAM-Fenster für `bus`.
    #[inline]
    pub fn find_ecam_window(&self, bus: u8) -> Option<&EcamWindow> {
        self.windows[..self.window_count]
            .iter()
            .find(|w| w.covers(bus))
    }

    /// Gibt `true` zurück, wenn `bus` über ECAM angesprochen werden kann.
    #[inline]
    pub fn has_ecam_for_bus(&self, bus: u8) -> bool {
        self.find_ecam_window(bus).is_some()
    }
}

impl Default for HybridPciBus {
    fn default() -> Self {
        Self::new()
    }
}

impl PciConfigBus for HybridPciBus {
    #[inline]
    fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
        self.read_ext_u32(bus, dev, func, offset as u16)
    }

    #[inline]
    fn write_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u8, val: u32) {
        self.write_ext_u32(bus, dev, func, offset as u16, val);
    }

    fn read_ext_u32(&self, bus: u8, dev: u8, func: u8, offset: u16) -> u32 {
        if let Some(win) = self.find_ecam_window(bus) {
            if let Some(rel) = win.offset(bus, dev, func, offset) {
                let addr = win.base_addr.wrapping_add(rel as u64) as usize;
                return unsafe { core::ptr::read_volatile(addr as *const u32) };
            }
            return 0xFFFF_FFFF;
        }
        if offset < 256 {
            self.fallback.read_u32(bus, dev, func, offset as u8)
        } else {
            0xFFFF_FFFF
        }
    }

    fn write_ext_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u16, val: u32) {
        if let Some(win) = self.find_ecam_window(bus) {
            if let Some(rel) = win.offset(bus, dev, func, offset) {
                let addr = win.base_addr.wrapping_add(rel as u64) as usize;
                unsafe { core::ptr::write_volatile(addr as *mut u32, val) };
            }
            return;
        }
        if offset < 256 {
            self.fallback.write_u32(bus, dev, func, offset as u8, val);
        }
    }
}

impl PciConfigBus for X86PortPciBus {
    fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        {
            let addr = pci_config_addr(bus, dev, func, offset);
            unsafe {
                outl(PCI_CONFIG_ADDR, addr);
                inl(PCI_CONFIG_DATA)
            }
        }
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        {
            let _ = (bus, dev, func, offset);
            0xFFFF_FFFF
        }
    }

    fn write_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u8, val: u32) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        {
            let addr = pci_config_addr(bus, dev, func, offset);
            unsafe {
                outl(PCI_CONFIG_ADDR, addr);
                outl(PCI_CONFIG_DATA, val);
            }
        }
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        {
            let _ = (bus, dev, func, offset, val);
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
unsafe fn outl(port: u16, value: u32) {
    unsafe {
        core::arch::asm!(
            "out dx, eax",
            in("dx") port,
            in("eax") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    unsafe {
        core::arch::asm!(
            "in eax, dx",
            out("eax") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockPciBus {
        regs: [u32; 64],
    }

    impl MockPciBus {
        fn new() -> Self {
            Self { regs: [0; 64] }
        }
    }

    impl PciConfigBus for MockPciBus {
        fn read_u32(&self, _bus: u8, _dev: u8, _func: u8, offset: u8) -> u32 {
            self.regs[(offset as usize / 4) & 63]
        }

        fn write_u32(&mut self, _bus: u8, _dev: u8, _func: u8, offset: u8, val: u32) {
            self.regs[(offset as usize / 4) & 63] = val;
        }
    }

    struct MockPlatform {
        stalled_us: u64,
    }

    impl HalPlatform for MockPlatform {
        fn stall_us(&mut self, us: u64) {
            self.stalled_us += us;
        }
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _phys: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    #[test]
    fn pci_wakeup_transitions_d3hot_to_d0() {
        let mut bus = MockPciBus::new();
        let mut plat = MockPlatform { stalled_us: 0 };

        // Status: Capabilities List bit (bit 4) set at 0x06
        pci_write_u16(&mut bus, 0, 0x1B, 0, 0x06, 1 << 4);
        // Capabilities pointer at 0x34 -> 0x50
        pci_write_u8(&mut bus, 0, 0x1B, 0, 0x34, 0x50);
        // Cap ID 0x01 (PM) at 0x50, PMCSR = D3hot (0x0003) at 0x54
        pci_write_u8(&mut bus, 0, 0x1B, 0, 0x50, 0x01);
        pci_write_u16(&mut bus, 0, 0x1B, 0, 0x54, 0x0003);

        let pmcsr = ensure_pci_power_d0(&mut plat, &mut bus, 0, 0x1B, 0);
        assert_eq!(pmcsr & 0x03, 0);
        assert_eq!(plat.stalled_us, 10_000);
    }

    #[test]
    fn ecam_window_covers_high_buses_up_to_255() {
        let win = EcamWindow {
            base_addr: 0xE000_0000,
            segment: 0,
            start_bus: 0,
            end_bus: 255,
        };
        assert_eq!(win.offset(0x00, 0, 0, 0x000), Some(0));
        assert_eq!(win.offset(0x04, 0, 0, 0x100), Some((4 << 20) | 0x100));
        assert_eq!(
            win.offset(0x60, 1, 2, 0xFFC),
            Some((0x60 << 20) | (1 << 15) | (2 << 12) | 0xFFC)
        );
        assert_eq!(
            win.offset(0xFF, 31, 7, 0x100),
            Some((0xFF << 20) | (31 << 15) | (7 << 12) | 0x100)
        );
        assert_eq!(win.offset(0, 0, 0, 4096), None);

        let bus = HybridPciBus::with_windows(&[win]);
        assert_eq!(bus.window_count(), 1);
        assert!(bus.has_ecam_for_bus(0x04));
        assert!(bus.has_ecam_for_bus(0xFF));
    }
}
