//! Heap-freier PCI-/PCIe-Topologie-Scanner mit geschütztem BAR-Sizing.
//!
//! **Hardware-Sicherheitsinvariante:**
//! Auf aktiven Display-Controllern (`class == 0x03`) und laufenden Audio-DMA-
//! Controllern (via [`ProtectedBdfs`]) darf `PCI_COMMAND.MSE`/`IOSE` niemals
//! abgeschaltet werden. Ihre BARs werden ausschließlich read-only ausgelesen
//! (`bar_sizing_skipped = true`, `size = 0`).

use ferrum_common::PciConfigBus;

use crate::bus::pci::{pci_read_u16, pci_read_u8, pci_write_u16};

/// Harte Obergrenze für Capability-Kettensprünge (Endlosschleifen-Schutz).
pub const MAX_CAP_HOPS: usize = 48;
/// Harte Obergrenze für gescannte PCI-Funktionen pro Hierarchie-Lauf.
pub const MAX_SCANNED_FUNCTIONS: usize = 128;
/// Maximale Anzahl explizit geschützter BDFs (z. B. Audio-DMA, Display).
pub const MAX_PROTECTED_BDFS: usize = 16;

const PCI_CMD_IO_MEMORY_MASK: u16 = 0x0003;

/// Vollständige PCI-Adresse `(segment, bus, device, function)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PciBdf {
    pub seg: u16,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
}

impl PciBdf {
    /// Erzeugt eine neue PCI-BDF-Adresse.
    #[inline]
    pub const fn new(seg: u16, bus: u8, dev: u8, func: u8) -> Self {
        Self {
            seg,
            bus,
            dev,
            func,
        }
    }

    /// Vergleicht Bus/Device/Function (segmentunabhängig).
    #[inline]
    pub const fn matches_bdf(&self, bus: u8, dev: u8, func: u8) -> bool {
        self.bus == bus && self.dev == dev && self.func == func
    }
}

/// Dekodierte PCI-Base-Address-Register (`BAR0..BAR5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PciBar {
    #[default]
    None,
    Io {
        base: u32,
        size: u32,
    },
    Mem32 {
        base: u32,
        size: u32,
        prefetchable: bool,
    },
    Mem64 {
        base: u64,
        size: u64,
        prefetchable: bool,
    },
}

impl PciBar {
    /// Liefert die physische Basisadresse als `u64` (`0` bei `None`).
    #[inline]
    pub const fn base_u64(&self) -> u64 {
        match *self {
            Self::None => 0,
            Self::Io { base, .. } => base as u64,
            Self::Mem32 { base, .. } => base as u64,
            Self::Mem64 { base, .. } => base,
        }
    }

    /// Liefert die ermittelte Fenstergröße in Bytes (`0` bei `None` oder übersprungenem Sizing).
    #[inline]
    pub const fn size_u64(&self) -> u64 {
        match *self {
            Self::None => 0,
            Self::Io { size, .. } => size as u64,
            Self::Mem32 { size, .. } => size as u64,
            Self::Mem64 { size, .. } => size,
        }
    }
}

/// Power-Management-Capability (`0x01`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PmCap {
    pub offset: u8,
    pub version: u8,
    pub pmcsr: u16,
}

/// Message-Signaled-Interrupts-Capability (`0x05`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsiCap {
    pub offset: u8,
    pub msg_ctrl: u16,
    pub is_64bit: bool,
    pub per_vector_masking: bool,
    pub multi_msg_capable: u8,
}

/// MSI-X-Capability (`0x11`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsixCap {
    pub offset: u8,
    pub msg_ctrl: u16,
    pub table_size: u16,
    pub table_bir: u8,
    pub table_offset: u32,
    pub pba_bir: u8,
    pub pba_offset: u32,
}

/// PCI-Express-Capability (`0x10`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcieCap {
    pub offset: u8,
    pub device_port_type: u8,
    pub link_speed: u8,
    pub link_width: u8,
}

impl PcieCap {
    /// Gibt die dekodierte PCIe-Link-Geschwindigkeit als Kurztext zurück.
    #[inline]
    pub const fn link_speed_label(&self) -> &'static str {
        match self.link_speed {
            1 => "2.5 GT/s",
            2 => "5.0 GT/s",
            3 => "8.0 GT/s",
            4 => "16.0 GT/s",
            _ => "?",
        }
    }
}

/// Zusammengefasste Standard-Capabilities einer PCI-Funktion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PciCapabilities {
    pub pm: Option<PmCap>,
    pub msi: Option<MsiCap>,
    pub msix: Option<MsixCap>,
    pub pcie: Option<PcieCap>,
}

/// Vollständige Bestandsaufnahme einer erkannten PCI-/PCIe-Funktion.
#[derive(Clone, Copy, Debug, Default)]
pub struct PciDeviceInfo {
    pub bdf: PciBdf,
    pub vendor_id: u16,
    pub device_id: u16,
    pub subsys_vendor: u16,
    pub subsys_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub revision: u8,
    pub header_type: u8,
    pub command: u16,
    pub irq_pin: u8,
    pub irq_line: u8,
    pub bars: [PciBar; 6],
    pub bar_sizing_skipped: bool,
    pub caps: PciCapabilities,
}

/// Liste von BDFs, deren BARs niemals per `MSE = 0` vermessen werden dürfen
/// (z. B. aktiver HDA-Audio-DMA-Controller oder GOP-Display).
#[derive(Clone, Copy, Debug)]
pub struct ProtectedBdfs {
    entries: [(u8, u8, u8); MAX_PROTECTED_BDFS],
    count: usize,
}

impl ProtectedBdfs {
    /// Erzeugt eine leere Schutzliste.
    pub const fn new() -> Self {
        Self {
            entries: [(0, 0, 0); MAX_PROTECTED_BDFS],
            count: 0,
        }
    }

    /// Fügt eine `(bus, dev, func)`-Adresse zur Schutzliste hinzu.
    pub fn push(&mut self, bus: u8, dev: u8, func: u8) -> bool {
        if self.contains(bus, dev, func) {
            return true;
        }
        if self.count >= MAX_PROTECTED_BDFS {
            return false;
        }
        self.entries[self.count] = (bus, dev, func);
        self.count += 1;
        true
    }

    /// Prüft, ob `(bus, dev, func)` geschützt ist.
    #[inline]
    pub fn contains(&self, bus: u8, dev: u8, func: u8) -> bool {
        self.entries[..self.count]
            .iter()
            .any(|&(b, d, f)| b == bus && d == dev && f == func)
    }

    /// Anzahl der Einträge in der Schutzliste.
    #[inline]
    pub fn len(&self) -> usize {
        self.count
    }

    /// Gibt `true` zurück, wenn die Schutzliste leer ist.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

impl Default for ProtectedBdfs {
    fn default() -> Self {
        Self::new()
    }
}

/// Durchsucht Bus `0` sowie alle rekursiv über PCI-to-PCI-Bridges erreichbaren
/// Sekundärbusse (mit Zyklusschutz) und schreibt die Ergebnisse in `out`.
///
/// Geschützte BDFs (`protected`) sowie sämtliche Display-Controller (`class == 0x03`)
/// werden **strikt read-only** behandelt (kein einziger `write_u32`-Aufruf).
///
/// Gibt die Anzahl der eingetragenen Funktionen zurück (max. [`MAX_SCANNED_FUNCTIONS`]).
pub fn scan_bus_hierarchy(
    pci: &mut impl PciConfigBus,
    seg: u16,
    protected: &ProtectedBdfs,
    out: &mut [PciDeviceInfo],
) -> usize {
    let limit = out.len().min(MAX_SCANNED_FUNCTIONS);
    if limit == 0 {
        return 0;
    }

    let mut visited = [false; 256];
    let mut queue = [0u8; 256];
    let mut q_head = 0usize;
    let mut q_tail = 1usize;
    queue[0] = 0;
    visited[0] = true;

    let mut written = 0usize;

    while q_head < q_tail && written < limit {
        let bus = queue[q_head];
        q_head += 1;

        for dev in 0..32u8 {
            if written >= limit {
                break;
            }
            let id0 = pci.read_u32(bus, dev, 0, 0x00);
            let vid0 = (id0 & 0xFFFF) as u16;
            if vid0 == 0xFFFF {
                continue;
            }

            let hdr0 = pci_read_u8(pci, bus, dev, 0, 0x0E);
            let func_limit = if (hdr0 & 0x80) != 0 { 8u8 } else { 1u8 };

            for func in 0..func_limit {
                if written >= limit {
                    break;
                }
                let id = if func == 0 {
                    id0
                } else {
                    pci.read_u32(bus, dev, func, 0x00)
                };
                let vendor_id = (id & 0xFFFF) as u16;
                if vendor_id == 0xFFFF {
                    continue;
                }
                let device_id = (id >> 16) as u16;

                let cmd_status = pci.read_u32(bus, dev, func, 0x04);
                let command = (cmd_status & 0xFFFF) as u16;
                let status = ((cmd_status >> 16) & 0xFFFF) as u16;

                let class_rev = pci.read_u32(bus, dev, func, 0x08);
                let revision = (class_rev & 0xFF) as u8;
                let prog_if = ((class_rev >> 8) & 0xFF) as u8;
                let subclass = ((class_rev >> 16) & 0xFF) as u8;
                let class = ((class_rev >> 24) & 0xFF) as u8;

                let header_type = pci_read_u8(pci, bus, dev, func, 0x0E) & 0x7F;
                let irq_word = pci.read_u32(bus, dev, func, 0x3C);
                let irq_line = (irq_word & 0xFF) as u8;
                let irq_pin = ((irq_word >> 8) & 0xFF) as u8;

                let (subsys_vendor, subsys_id) = if header_type == 0x00 {
                    let subsys = pci.read_u32(bus, dev, func, 0x2C);
                    ((subsys & 0xFFFF) as u16, (subsys >> 16) as u16)
                } else {
                    (0, 0)
                };

                // Display-Controller (class 0x03) sind automatisch immer geschützt!
                let is_protected = protected.contains(bus, dev, func) || class == 0x03;

                let bar_count = match header_type {
                    0x00 => 6,
                    0x01 => 2,
                    _ => 0,
                };
                let bars =
                    read_and_size_bars(pci, bus, dev, func, bar_count, command, is_protected);
                let caps = parse_capabilities(pci, bus, dev, func, status);

                // PCI-to-PCI-Bridge: Sekundärbus mit Zyklusschutz einreihen.
                if header_type == 0x01 {
                    let secondary_bus = pci_read_u8(pci, bus, dev, func, 0x19);
                    if secondary_bus != 0 && !visited[secondary_bus as usize] && q_tail < 256 {
                        visited[secondary_bus as usize] = true;
                        queue[q_tail] = secondary_bus;
                        q_tail += 1;
                    }
                }

                out[written] = PciDeviceInfo {
                    bdf: PciBdf::new(seg, bus, dev, func),
                    vendor_id,
                    device_id,
                    subsys_vendor,
                    subsys_id,
                    class,
                    subclass,
                    prog_if,
                    revision,
                    header_type,
                    command,
                    irq_pin,
                    irq_line,
                    bars,
                    bar_sizing_skipped: is_protected,
                    caps,
                };
                written += 1;
            }
        }
    }

    written
}

/// Liest `BAR0..bar_count` und ermittelt bei ungeschützten Geräten die Fenstergröße.
/// Auf geschützten Geräten erfolgt garantiert kein `write_u32`-Aufruf.
fn read_and_size_bars(
    pci: &mut impl PciConfigBus,
    bus: u8,
    dev: u8,
    func: u8,
    bar_count: usize,
    orig_cmd: u16,
    is_protected: bool,
) -> [PciBar; 6] {
    let mut bars = [PciBar::None; 6];
    if bar_count == 0 {
        return bars;
    }

    let mut cmd_disabled = false;
    let mut idx = 0usize;
    while idx < bar_count {
        let reg = 0x10u8 + (idx as u8) * 4;
        let orig_lo = pci.read_u32(bus, dev, func, reg);

        if is_protected {
            if orig_lo == 0 {
                idx += 1;
                continue;
            }
            if (orig_lo & 1) != 0 {
                bars[idx] = PciBar::Io {
                    base: orig_lo & 0xFFFF_FFFC,
                    size: 0,
                };
                idx += 1;
            } else {
                let prefetchable = (orig_lo & 0x08) != 0;
                let mem_type = (orig_lo >> 1) & 0x03;
                if mem_type == 0x02 && idx + 1 < bar_count {
                    let orig_hi = pci.read_u32(bus, dev, func, reg + 4);
                    let base = ((orig_hi as u64) << 32) | ((orig_lo & 0xFFFF_FFF0) as u64);
                    bars[idx] = PciBar::Mem64 {
                        base,
                        size: 0,
                        prefetchable,
                    };
                    idx += 2;
                } else {
                    bars[idx] = PciBar::Mem32 {
                        base: orig_lo & 0xFFFF_FFF0,
                        size: 0,
                        prefetchable,
                    };
                    idx += 1;
                }
            }
            continue;
        }

        // Ungeschütztes Gerät: einmalig IOSE|MSE für das Sizing abschalten.
        if !cmd_disabled {
            pci_write_u16(
                pci,
                bus,
                dev,
                func,
                0x04,
                orig_cmd & !PCI_CMD_IO_MEMORY_MASK,
            );
            cmd_disabled = true;
        }

        if (orig_lo & 1) != 0 {
            pci.write_u32(bus, dev, func, reg, 0xFFFF_FFFF);
            let mask = pci.read_u32(bus, dev, func, reg) & 0xFFFF_FFFC;
            pci.write_u32(bus, dev, func, reg, orig_lo);
            let size = if mask != 0 {
                (!mask).wrapping_add(1)
            } else {
                0
            };
            if orig_lo != 0 || size != 0 {
                bars[idx] = PciBar::Io {
                    base: orig_lo & 0xFFFF_FFFC,
                    size,
                };
            }
            idx += 1;
        } else {
            let prefetchable = (orig_lo & 0x08) != 0;
            let mem_type = (orig_lo >> 1) & 0x03;
            if mem_type == 0x02 && idx + 1 < bar_count {
                let reg_hi = reg + 4;
                let orig_hi = pci.read_u32(bus, dev, func, reg_hi);
                pci.write_u32(bus, dev, func, reg, 0xFFFF_FFFF);
                pci.write_u32(bus, dev, func, reg_hi, 0xFFFF_FFFF);
                let mask_lo = pci.read_u32(bus, dev, func, reg) & 0xFFFF_FFF0;
                let mask_hi = pci.read_u32(bus, dev, func, reg_hi);
                pci.write_u32(bus, dev, func, reg, orig_lo);
                pci.write_u32(bus, dev, func, reg_hi, orig_hi);

                let mask = ((mask_hi as u64) << 32) | (mask_lo as u64);
                let size = if mask != 0 {
                    (!mask).wrapping_add(1)
                } else {
                    0
                };
                let base = ((orig_hi as u64) << 32) | ((orig_lo & 0xFFFF_FFF0) as u64);
                if base != 0 || size != 0 {
                    bars[idx] = PciBar::Mem64 {
                        base,
                        size,
                        prefetchable,
                    };
                }
                idx += 2;
            } else {
                pci.write_u32(bus, dev, func, reg, 0xFFFF_FFFF);
                let mask = pci.read_u32(bus, dev, func, reg) & 0xFFFF_FFF0;
                pci.write_u32(bus, dev, func, reg, orig_lo);
                let size = if mask != 0 {
                    (!mask).wrapping_add(1)
                } else {
                    0
                };
                let base = orig_lo & 0xFFFF_FFF0;
                if base != 0 || size != 0 {
                    bars[idx] = PciBar::Mem32 {
                        base,
                        size,
                        prefetchable,
                    };
                }
                idx += 1;
            }
        }
    }

    if cmd_disabled {
        pci_write_u16(pci, bus, dev, func, 0x04, orig_cmd);
    }

    bars
}

/// Parst die Standard-PCI-Capability-Kette (max. [`MAX_CAP_HOPS`] Schritte, mit Zyklusschutz).
fn parse_capabilities(
    pci: &impl PciConfigBus,
    bus: u8,
    dev: u8,
    func: u8,
    status: u16,
) -> PciCapabilities {
    let mut caps = PciCapabilities::default();
    if (status & (1 << 4)) == 0 {
        return caps;
    }

    let mut seen_offsets = [false; 64]; // 256 / 4 = 64 Dwords
    let mut ptr = pci_read_u8(pci, bus, dev, func, 0x34) & 0xFC;

    for _ in 0..MAX_CAP_HOPS {
        if ptr < 0x40 || ptr == 0xFC {
            break;
        }
        let slot = (ptr as usize) >> 2;
        if seen_offsets[slot] {
            break;
        }
        seen_offsets[slot] = true;

        let hdr = pci.read_u32(bus, dev, func, ptr);
        let cap_id = (hdr & 0xFF) as u8;
        let next_ptr = ((hdr >> 8) & 0xFC) as u8;
        let cap_flags = ((hdr >> 16) & 0xFFFF) as u16;

        match cap_id {
            0x01 if caps.pm.is_none() => {
                let pmcsr = pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(4));
                caps.pm = Some(PmCap {
                    offset: ptr,
                    version: (cap_flags & 0x07) as u8,
                    pmcsr,
                });
            }
            0x05 if caps.msi.is_none() => {
                caps.msi = Some(MsiCap {
                    offset: ptr,
                    msg_ctrl: cap_flags,
                    is_64bit: (cap_flags & (1 << 7)) != 0,
                    per_vector_masking: (cap_flags & (1 << 8)) != 0,
                    multi_msg_capable: ((cap_flags >> 1) & 0x07) as u8,
                });
            }
            0x10 if caps.pcie.is_none() => {
                let lnksta = pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(0x12));
                caps.pcie = Some(PcieCap {
                    offset: ptr,
                    device_port_type: ((cap_flags >> 4) & 0x0F) as u8,
                    link_speed: (lnksta & 0x0F) as u8,
                    link_width: ((lnksta >> 4) & 0x3F) as u8,
                });
            }
            0x11 if caps.msix.is_none() => {
                let table_dword = pci.read_u32(bus, dev, func, ptr.wrapping_add(4));
                let pba_dword = pci.read_u32(bus, dev, func, ptr.wrapping_add(8));
                caps.msix = Some(MsixCap {
                    offset: ptr,
                    msg_ctrl: cap_flags,
                    table_size: (cap_flags & 0x07FF) + 1,
                    table_bir: (table_dword & 0x07) as u8,
                    table_offset: table_dword & 0xFFFF_FFF8,
                    pba_bir: (pba_dword & 0x07) as u8,
                    pba_offset: pba_dword & 0xFFFF_FFF8,
                });
            }
            _ => {}
        }

        ptr = next_ptr;
    }

    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockDev {
        bus: u8,
        dev: u8,
        func: u8,
        regs: [u32; 64],
        bar_masks: [u32; 6],
        write_count: usize,
    }

    impl MockDev {
        fn new(bus: u8, dev: u8, func: u8, vid: u16, did: u16) -> Self {
            let mut regs = [0xFFFF_FFFFu32; 64];
            for r in &mut regs[..16] {
                *r = 0;
            }
            regs[0] = (vid as u32) | ((did as u32) << 16);
            Self {
                bus,
                dev,
                func,
                regs,
                bar_masks: [0; 6],
                write_count: 0,
            }
        }

        fn set_u8(&mut self, offset: u8, val: u8) {
            let idx = (offset as usize) / 4;
            let shift = ((offset & 3) * 8) as u32;
            self.regs[idx] = (self.regs[idx] & !(0xFF << shift)) | ((val as u32) << shift);
        }

        fn set_u16(&mut self, offset: u8, val: u16) {
            let idx = (offset as usize) / 4;
            let shift = ((offset & 2) * 8) as u32;
            self.regs[idx] = (self.regs[idx] & !(0xFFFF << shift)) | ((val as u32) << shift);
        }

        fn set_u32(&mut self, offset: u8, val: u32) {
            self.regs[(offset as usize) / 4] = val;
        }
    }

    struct MockPciBus {
        devs: std::vec::Vec<MockDev>,
    }

    impl MockPciBus {
        fn new() -> Self {
            Self {
                devs: std::vec::Vec::new(),
            }
        }

        fn find(&self, bus: u8, dev: u8, func: u8) -> Option<&MockDev> {
            self.devs
                .iter()
                .find(|d| d.bus == bus && d.dev == dev && d.func == func)
        }

        fn find_mut(&mut self, bus: u8, dev: u8, func: u8) -> Option<&mut MockDev> {
            self.devs
                .iter_mut()
                .find(|d| d.bus == bus && d.dev == dev && d.func == func)
        }
    }

    impl PciConfigBus for MockPciBus {
        fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
            self.find(bus, dev, func)
                .map(|d| d.regs[(offset as usize / 4) & 63])
                .unwrap_or(0xFFFF_FFFF)
        }

        fn write_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u8, val: u32) {
            if let Some(d) = self.find_mut(bus, dev, func) {
                d.write_count += 1;
                let idx = (offset as usize / 4) & 63;
                if (0x10..=0x24).contains(&offset) && val == 0xFFFF_FFFF {
                    let bar_i = ((offset - 0x10) / 4) as usize;
                    let flags = d.regs[idx] & 0x0F;
                    d.regs[idx] = d.bar_masks[bar_i] | flags;
                } else {
                    d.regs[idx] = val;
                }
            }
        }
    }

    fn empty_info() -> PciDeviceInfo {
        PciDeviceInfo {
            bdf: PciBdf::default(),
            vendor_id: 0,
            device_id: 0,
            subsys_vendor: 0,
            subsys_id: 0,
            class: 0,
            subclass: 0,
            prog_if: 0,
            revision: 0,
            header_type: 0,
            command: 0,
            irq_pin: 0,
            irq_line: 0,
            bars: [PciBar::None; 6],
            bar_sizing_skipped: false,
            caps: PciCapabilities::default(),
        }
    }

    #[test]
    fn enumerates_multifunction_and_pci_bridges() {
        let mut bus = MockPciBus::new();

        // Host Bridge 00:00.0
        let mut host = MockDev::new(0, 0, 0, 0x8086, 0x29C0);
        host.set_u32(0x08, 0x0600_0000);
        bus.devs.push(host);

        // PCI-PCI Bridge 00:1C.0 -> Secondary Bus 1
        let mut bridge = MockDev::new(0, 0x1C, 0, 0x8086, 0x1E10);
        bridge.set_u32(0x08, 0x0604_0000);
        bridge.set_u8(0x0E, 0x01);
        bridge.set_u8(0x19, 1);
        bus.devs.push(bridge);

        // Multi-Function 00:1F.0..2 (LPC, SATA, SMBus)
        let mut lpc = MockDev::new(0, 0x1F, 0, 0x8086, 0x2918);
        lpc.set_u32(0x08, 0x0601_0000);
        lpc.set_u8(0x0E, 0x80); // Multi-Function Bit
        bus.devs.push(lpc);

        let mut sata = MockDev::new(0, 0x1F, 2, 0x8086, 0x2922);
        sata.set_u32(0x08, 0x0106_0100);
        bus.devs.push(sata);

        let mut smbus = MockDev::new(0, 0x1F, 3, 0x8086, 0x2930);
        smbus.set_u32(0x08, 0x0C05_0000);
        bus.devs.push(smbus);

        // Zyklische Bridge auf Bus 1 -> zeigt zurück auf Bus 0
        let mut back_bridge = MockDev::new(1, 0, 0, 0x8086, 0x1E12);
        back_bridge.set_u32(0x08, 0x0604_0000);
        back_bridge.set_u8(0x0E, 0x01);
        back_bridge.set_u8(0x19, 0);
        bus.devs.push(back_bridge);

        // Wi-Fi auf Bus 1
        let mut wifi = MockDev::new(1, 1, 0, 0x14E4, 0x4331);
        wifi.set_u32(0x08, 0x0280_0000);
        bus.devs.push(wifi);

        let mut out = [empty_info(); 16];
        let count = scan_bus_hierarchy(&mut bus, 0, &ProtectedBdfs::new(), &mut out);
        assert_eq!(count, 7);
        assert!(out[..count]
            .iter()
            .any(|d| d.bdf.matches_bdf(1, 1, 0) && d.vendor_id == 0x14E4));
    }

    #[test]
    fn sizes_32bit_and_64bit_bars_and_protects_active_gpu_audio() {
        let mut bus = MockPciBus::new();

        // Geschützte GPU (class 0x03) an 00:02.0
        let mut gpu = MockDev::new(0, 2, 0, 0x8086, 0x0166);
        gpu.set_u32(0x08, 0x0300_0000);
        gpu.set_u16(0x04, 0x0007);
        gpu.set_u32(0x10, 0xE000_000C); // 64-bit prefetchable
        gpu.set_u32(0x14, 0x0000_0000);
        gpu.bar_masks[0] = 0xF000_0000;
        gpu.bar_masks[1] = 0xFFFF_FFFF;
        bus.devs.push(gpu);

        // Geschützter HDA-Audio-Controller an 00:1B.0
        let mut hda = MockDev::new(0, 0x1B, 0, 0x8086, 0x1E20);
        hda.set_u32(0x08, 0x0403_0000);
        hda.set_u16(0x04, 0x0006);
        hda.set_u32(0x10, 0xF7D0_0004); // 64-bit
        hda.set_u32(0x14, 0x0000_0000);
        hda.bar_masks[0] = 0xFFFF_C000;
        hda.bar_masks[1] = 0xFFFF_FFFF;
        bus.devs.push(hda);

        // Ungeschützter xHCI-Controller an 00:14.0 mit 64-KiB 64-Bit-BAR0 + 32-Bit-BAR2
        let mut xhci = MockDev::new(0, 0x14, 0, 0x1B36, 0x000D);
        xhci.set_u32(0x08, 0x0C03_3000);
        xhci.set_u16(0x04, 0x0006);
        xhci.set_u32(0x10, 0xFE00_0004);
        xhci.set_u32(0x14, 0x0000_0001);
        xhci.bar_masks[0] = 0xFFFF_0000;
        xhci.bar_masks[1] = 0xFFFF_FFFF;
        xhci.set_u32(0x18, 0xFE10_0000);
        xhci.bar_masks[2] = 0xFFFF_F000;
        bus.devs.push(xhci);

        let mut protected = ProtectedBdfs::new();
        protected.push(0, 0x1B, 0);

        let mut out = [empty_info(); 8];
        let count = scan_bus_hierarchy(&mut bus, 0, &protected, &mut out);
        assert_eq!(count, 3);

        // GPU & HDA: absolut NULL Schreibzugriffe!
        assert_eq!(bus.find(0, 2, 0).unwrap().write_count, 0);
        assert_eq!(bus.find(0, 0x1B, 0).unwrap().write_count, 0);

        let gpu_info = out[..count].iter().find(|d| d.bdf.dev == 2).unwrap();
        assert!(gpu_info.bar_sizing_skipped);
        assert_eq!(
            gpu_info.bars[0],
            PciBar::Mem64 {
                base: 0xE000_0000,
                size: 0,
                prefetchable: true
            }
        );

        let hda_info = out[..count].iter().find(|d| d.bdf.dev == 0x1B).unwrap();
        assert!(hda_info.bar_sizing_skipped);
        assert_eq!(hda_info.bars[0].base_u64(), 0xF7D0_0000);
        assert_eq!(hda_info.bars[0].size_u64(), 0);

        let xhci_info = out[..count].iter().find(|d| d.bdf.dev == 0x14).unwrap();
        assert!(!xhci_info.bar_sizing_skipped);
        assert_eq!(
            xhci_info.bars[0],
            PciBar::Mem64 {
                base: 0x0000_0001_FE00_0000,
                size: 0x1_0000,
                prefetchable: false
            }
        );
        assert_eq!(
            xhci_info.bars[2],
            PciBar::Mem32 {
                base: 0xFE10_0000,
                size: 0x1000,
                prefetchable: false
            }
        );
        // Original-Command wurde sauber wiederhergestellt.
        assert_eq!(bus.find(0, 0x14, 0).unwrap().regs[1] & 0xFFFF, 0x0006);
    }

    #[test]
    fn parses_pm_msi_msix_and_pcie_capabilities() {
        let mut bus = MockPciBus::new();
        let mut dev = MockDev::new(0, 0x14, 0, 0x1B36, 0x000D);
        dev.set_u32(0x08, 0x0C03_3000);
        dev.set_u16(0x06, 1 << 4); // Capabilities List
        dev.set_u8(0x34, 0x40);

        // 0x40: PM Cap (next 0x50, version 3, PMCSR = 0x0003 D3hot)
        dev.set_u32(0x40, 0x0003_5001);
        dev.set_u16(0x44, 0x0003);

        // 0x50: MSI Cap (next 0x68, 64-bit + PVM + 2^3=8 msgs -> ctrl 0x0186)
        dev.set_u32(0x50, 0x0186_6805);

        // 0x68: MSI-X Cap (next 0x80, table_size = 4 (3+1), BIR 0 offset 0x2000, PBA BIR 0 offset 0x3000)
        dev.set_u32(0x68, 0x0003_8011);
        dev.set_u32(0x6C, 0x0000_2000);
        dev.set_u32(0x70, 0x0000_3000);

        // 0x80: PCIe Cap (next 0x00, device_port_type = 0, LNKSTA = 5.0 GT/s (2) x4 (0x0042))
        dev.set_u32(0x80, 0x0002_0010);
        dev.set_u16(0x92, 0x0042);

        bus.devs.push(dev);

        let mut out = [empty_info(); 4];
        let count = scan_bus_hierarchy(&mut bus, 0, &ProtectedBdfs::new(), &mut out);
        assert_eq!(count, 1);

        let caps = out[0].caps;
        assert_eq!(
            caps.pm,
            Some(PmCap {
                offset: 0x40,
                version: 3,
                pmcsr: 0x0003
            })
        );
        assert_eq!(
            caps.msi,
            Some(MsiCap {
                offset: 0x50,
                msg_ctrl: 0x0186,
                is_64bit: true,
                per_vector_masking: true,
                multi_msg_capable: 3
            })
        );
        assert_eq!(
            caps.msix,
            Some(MsixCap {
                offset: 0x68,
                msg_ctrl: 0x0003,
                table_size: 4,
                table_bir: 0,
                table_offset: 0x2000,
                pba_bir: 0,
                pba_offset: 0x3000
            })
        );
        assert_eq!(
            caps.pcie,
            Some(PcieCap {
                offset: 0x80,
                device_port_type: 0,
                link_speed: 2,
                link_width: 4
            })
        );
        assert_eq!(caps.pcie.unwrap().link_speed_label(), "5.0 GT/s");
    }
}
