//! Zweistufiges PCI-/PCIe-Interrupt-Routing (`MSI`/`MSI-X` primär, `I/O-APIC`-GSI Fallback).
//!
//! Verwaltet den Vektorpool `0x40..=0x4F` ([`irq::VEC_PCI_BASE`], [`irq::NUM_PCI_VECTORS`]).
//! Level-getriggerte Legacy-`INTx`-Geräte auf derselben GSI teilen sich einen Vektor
//! und werden im Zero-SIMD-ISR-Stub vor dem `LAPIC EOI` automatisch maskiert.

use ferrum_common::PciConfigBus;
use ferrum_hal::bus::pci::{pci_read_u16, pci_read_u8, pci_write_u16};
use ferrum_hal::bus::pci_scan::{PciBar, PciBdf, PciDeviceInfo};

use crate::arch::acpi::AcpiInfo;
use crate::arch::apic;
use crate::arch::irq::{self, NUM_PCI_VECTORS, VEC_PCI_BASE};
use crate::mm::sync::IrqSpinLock;

const PCI_CMD_MSE: u16 = 1 << 1;
const PCI_CMD_INTX_DISABLE: u16 = 1 << 10;
const MSI_CTRL_ENABLE: u16 = 1 << 0;
const MSI_CTRL_MME_MASK: u16 = 0x07 << 4;
const MSI_ADDR_FIXED_BASE: u32 = 0xFEE0_0000;
const MSIX_CTRL_ENABLE: u16 = 1 << 15;
const MSIX_CTRL_FN_MASK: u16 = 1 << 14;
const MSIX_ENTRY_SIZE: u64 = 16;
const MSIX_VEC_CTRL_MASK: u32 = 1 << 0;

/// Gewählter Interrupt-Modus für eine PCI-Funktion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PciIrqMode {
    #[allow(dead_code)]
    None,
    Msi {
        vector: u8,
    },
    MsiX {
        vector: u8,
    },
    IoApicGsi {
        gsi: u32,
        vector: u8,
        shared: bool,
    },
    PolledFallback,
}

/// Ergebnis der Interrupt-Verdrahtung einer PCI-Funktion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciIrqBinding {
    pub bdf: PciBdf,
    pub mode: PciIrqMode,
    pub ioapic_base: u64,
    pub redtbl_lo_reg: u32,
}

#[derive(Clone, Copy)]
struct VecSlot {
    used: bool,
    gsi: Option<u32>,
    ioapic_base: u64,
    redtbl_lo_reg: u32,
}

impl VecSlot {
    const fn empty() -> Self {
        Self {
            used: false,
            gsi: None,
            ioapic_base: 0,
            redtbl_lo_reg: 0,
        }
    }
}

struct PciIrqAllocator {
    slots: [VecSlot; NUM_PCI_VECTORS],
}

impl PciIrqAllocator {
    const fn new() -> Self {
        Self {
            slots: [VecSlot::empty(); NUM_PCI_VECTORS],
        }
    }

    fn alloc_exclusive(&mut self) -> Option<u8> {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if !slot.used {
                slot.used = true;
                slot.gsi = None;
                slot.ioapic_base = 0;
                slot.redtbl_lo_reg = 0;
                return Some(VEC_PCI_BASE + i as u8);
            }
        }
        None
    }

    fn find_shared_gsi(&self, gsi: u32) -> Option<(u8, u64, u32)> {
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.used && slot.gsi == Some(gsi) {
                return Some((VEC_PCI_BASE + i as u8, slot.ioapic_base, slot.redtbl_lo_reg));
            }
        }
        None
    }

    fn alloc_for_gsi(&mut self, gsi: u32) -> Option<u8> {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if !slot.used {
                slot.used = true;
                slot.gsi = Some(gsi);
                return Some(VEC_PCI_BASE + i as u8);
            }
        }
        None
    }

    fn release(&mut self, vector: u8) {
        let idx = vector.wrapping_sub(VEC_PCI_BASE) as usize;
        if idx < NUM_PCI_VECTORS {
            self.slots[idx] = VecSlot::empty();
        }
    }

    fn record_ioapic(&mut self, vector: u8, ioapic_base: u64, redtbl_lo_reg: u32) {
        let idx = vector.wrapping_sub(VEC_PCI_BASE) as usize;
        if idx < NUM_PCI_VECTORS {
            self.slots[idx].ioapic_base = ioapic_base;
            self.slots[idx].redtbl_lo_reg = redtbl_lo_reg;
        }
    }
}

static ALLOCATOR: IrqSpinLock<PciIrqAllocator> = IrqSpinLock::new(PciIrqAllocator::new());

/// Setzt den PCI-IRQ-Vektorpool zurück (primär für Unit-Tests).
#[allow(dead_code)]
pub fn reset_allocator() {
    let mut alloc = ALLOCATOR.lock();
    *alloc = PciIrqAllocator::new();
    for i in 0..NUM_PCI_VECTORS {
        irq::set_pci_vec_ioapic(VEC_PCI_BASE + i as u8, 0, 0);
    }
}

/// Programmiert `MSI-X` Tabellen-Eintrag `0` (PCI 3.0 §6.8.2 Single-Vector) im
/// zugehörigen Memory-BAR auf `vector` und deaktiviert Legacy-`INTx` sowie `MSI`.
///
/// `map_mmio` ist als Callback abstrahiert (`mm::map_mmio_uc` auf Bare-Metal,
/// lokaler Pufferspeicher in Host-Unit-Tests).
pub fn enable_msix_with_mapper<F: FnMut(u64, u64) -> Option<usize>>(
    pci: &mut impl PciConfigBus,
    dev: &PciDeviceInfo,
    vector: u8,
    dest_apic_id: u8,
    mut map_mmio: F,
) -> bool {
    let Some(msix) = dev.caps.msix else {
        return false;
    };
    let bir = msix.table_bir as usize;
    if bir >= dev.bars.len() {
        return false;
    }
    let bar_base = match dev.bars[bir] {
        PciBar::Mem32 { base, .. } if base != 0 => base as u64,
        PciBar::Mem64 { base, .. } if base != 0 => base,
        _ => return false,
    };
    let Some(table_phys) = bar_base.checked_add(msix.table_offset as u64) else {
        return false;
    };
    let entries = (msix.table_size.min(64) as usize).max(1);
    let map_bytes = (entries as u64) * MSIX_ENTRY_SIZE;

    let (bus, d, f) = (dev.bdf.bus, dev.bdf.dev, dev.bdf.func);

    // Klassisches MSI deaktivieren, da MSI und MSI-X nicht gleichzeitig aktiv sein dürfen.
    if let Some(msi) = dev.caps.msi {
        let msi_ctrl_off = msi.offset.wrapping_add(2);
        let msi_ctrl = pci_read_u16(pci, bus, d, f, msi_ctrl_off);
        if (msi_ctrl & MSI_CTRL_ENABLE) != 0 {
            pci_write_u16(pci, bus, d, f, msi_ctrl_off, msi_ctrl & !MSI_CTRL_ENABLE);
        }
    }

    // Memory-Space-Enable sicherstellen, bevor auf die MSI-X-Tabelle zugegriffen wird.
    let cmd = pci_read_u16(pci, bus, d, f, 0x04);
    if (cmd & PCI_CMD_MSE) == 0 {
        pci_write_u16(pci, bus, d, f, 0x04, cmd | PCI_CMD_MSE);
    }

    // MSI-X global maskiert aktivieren.
    let ctrl_off = msix.offset.wrapping_add(2);
    let ctrl = pci_read_u16(pci, bus, d, f, ctrl_off);
    pci_write_u16(
        pci,
        bus,
        d,
        f,
        ctrl_off,
        ctrl | MSIX_CTRL_ENABLE | MSIX_CTRL_FN_MASK,
    );

    let Some(table_va) = map_mmio(table_phys, map_bytes) else {
        pci_write_u16(pci, bus, d, f, ctrl_off, ctrl & !MSIX_CTRL_ENABLE);
        return false;
    };

    // Einträge 1..entries vorsorglich maskieren.
    for idx in 1..entries {
        let ctrl_ptr = (table_va + idx * (MSIX_ENTRY_SIZE as usize) + 0x0C) as *mut u32;
        unsafe {
            let cur = core::ptr::read_volatile(ctrl_ptr);
            core::ptr::write_volatile(ctrl_ptr, cur | MSIX_VEC_CTRL_MASK);
        }
    }

    // Eintrag 0 auf (dest_apic_id, vector) programmieren und demaskieren.
    let msg_addr_lo = MSI_ADDR_FIXED_BASE | ((dest_apic_id as u32) << 12);
    let e0 = table_va as *mut u32;
    unsafe {
        core::ptr::write_volatile(e0, msg_addr_lo);
        core::ptr::write_volatile(e0.add(1), 0);
        core::ptr::write_volatile(e0.add(2), vector as u32);
        core::ptr::write_volatile(e0.add(3), 0);
    }

    // Legacy-INTx abschalten und MSI-X Function Mask lösen.
    let cur_cmd = pci_read_u16(pci, bus, d, f, 0x04);
    if (cur_cmd & PCI_CMD_INTX_DISABLE) == 0 {
        pci_write_u16(pci, bus, d, f, 0x04, cur_cmd | PCI_CMD_INTX_DISABLE);
    }
    pci_write_u16(
        pci,
        bus,
        d,
        f,
        ctrl_off,
        (ctrl & !MSIX_CTRL_FN_MASK) | MSIX_CTRL_ENABLE,
    );
    true
}

/// Aktiviert `MSI-X` (Eintrag 0) über das Kernel-`UC`-MMIO-Mapping.
pub fn enable_msix(
    pci: &mut impl PciConfigBus,
    dev: &PciDeviceInfo,
    vector: u8,
    dest_apic_id: u8,
) -> bool {
    enable_msix_with_mapper(pci, dev, vector, dest_apic_id, |phys, len| {
        crate::mm::map_mmio_uc(phys, len).then_some(crate::mm::phys_to_virt(phys))
    })
}

/// Aktiviert `MSI` (32-Bit oder 64-Bit, inkl. optionalem Per-Vector-Masking) für `dev`
/// und deaktiviert gleichzeitig Legacy-`INTx` über `PCI_COMMAND.INTX_DISABLE`.
pub fn enable_msi(
    pci: &mut impl PciConfigBus,
    dev: &PciDeviceInfo,
    vector: u8,
    dest_apic_id: u8,
) -> bool {
    let Some(msi) = dev.caps.msi else {
        return false;
    };
    let (bus, d, f) = (dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
    let base = msi.offset;

    let msg_addr_lo = MSI_ADDR_FIXED_BASE | ((dest_apic_id as u32) << 12);
    pci.write_u32(bus, d, f, base.wrapping_add(4), msg_addr_lo);

    let data_off = if msi.is_64bit {
        pci.write_u32(bus, d, f, base.wrapping_add(8), 0);
        base.wrapping_add(12)
    } else {
        base.wrapping_add(8)
    };
    pci_write_u16(pci, bus, d, f, data_off, vector as u16);

    if msi.per_vector_masking {
        let mask_off = if msi.is_64bit {
            base.wrapping_add(16)
        } else {
            base.wrapping_add(12)
        };
        pci.write_u32(bus, d, f, mask_off, 0);
    }

    let ctrl_off = base.wrapping_add(2);
    let ctrl = pci_read_u16(pci, bus, d, f, ctrl_off);
    let next_ctrl = (ctrl & !MSI_CTRL_MME_MASK) | MSI_CTRL_ENABLE;
    pci_write_u16(pci, bus, d, f, ctrl_off, next_ctrl);

    let cmd = pci_read_u16(pci, bus, d, f, 0x04);
    if (cmd & PCI_CMD_INTX_DISABLE) == 0 {
        pci_write_u16(pci, bus, d, f, 0x04, cmd | PCI_CMD_INTX_DISABLE);
    }
    true
}

/// Löst eine Legacy-PCI-`INTx`-Leitung auf die zugehörige `I/O-APIC`-GSI auf.
pub fn resolve_legacy_gsi(
    pci: &impl PciConfigBus,
    dev: &PciDeviceInfo,
    acpi: &AcpiInfo,
) -> Option<u32> {
    if dev.irq_pin == 0 || dev.irq_pin > 4 {
        return None;
    }

    // 1. Intel-LPC-Bridge (00:1f.0): PIRQ[A..H]_ROUT oder native APIC-Swizzling-Regel.
    let lpc_id = pci.read_u32(0, 0x1F, 0, 0x00);
    if (lpc_id & 0xFFFF) == 0x8086 {
        let pin_idx = (dev.irq_pin - 1) as u32;
        let pirq = ((dev.bdf.dev as u32) + pin_idx) & 0x07;
        let rout_off = if pirq < 4 {
            0x60u8 + pirq as u8
        } else {
            0x68u8 + (pirq as u8 - 4)
        };
        let rout = pci_read_u8(pci, 0, 0x1F, 0, rout_off);
        if (rout & 0x80) == 0 && (1..=23).contains(&rout) {
            return Some(apply_madt_iso(rout as u32, acpi));
        }
        return Some(16 + (pirq & 0x03));
    }

    // 2. Nvidia MCP79 / Firmware-Vorbelegung über PCI_INTERRUPT_LINE.
    if (1..=23).contains(&dev.irq_line) && dev.irq_line != 0xFF {
        return Some(apply_madt_iso(dev.irq_line as u32, acpi));
    }

    None
}

fn apply_madt_iso(irq_num: u32, acpi: &AcpiInfo) -> u32 {
    for iso in &acpi.isos[..acpi.iso_count] {
        if iso.bus == 0 && iso.source_irq as u32 == irq_num {
            return iso.gsi;
        }
    }
    irq_num
}

/// Verdrahtet den Interrupt einer PCI-Funktion in der Priorität
/// `1. MSI-X` -> `2. MSI` -> `3. Legacy INTx (I/O-APIC GSI)` -> `4. PolledFallback`.
///
/// # Safety
/// Die Zero-SIMD-IRQ-Stubs (`0x40..=0x4F`) müssen vorher über
/// [`irq::register_irq_handlers`] in der IDT installiert worden sein.
pub unsafe fn route_device_irq(
    pci: &mut impl PciConfigBus,
    dev: &PciDeviceInfo,
    acpi: &AcpiInfo,
    dest_apic_id: u8,
) -> PciIrqBinding {
    // 1. MSI-X primär (flankengetriggert, exklusiver Vektor, kein I/O-APIC-Masking).
    if dev.caps.msix.is_some() {
        let maybe_vec = ALLOCATOR.lock().alloc_exclusive();
        if let Some(vector) = maybe_vec {
            irq::set_pci_vec_ioapic(vector, 0, 0);
            if enable_msix(pci, dev, vector, dest_apic_id) {
                return PciIrqBinding {
                    bdf: dev.bdf,
                    mode: PciIrqMode::MsiX { vector },
                    ioapic_base: 0,
                    redtbl_lo_reg: 0,
                };
            }
            ALLOCATOR.lock().release(vector);
        }
    }

    // 2. MSI (flankengetriggert, kein I/O-APIC-Masking nötig).
    if dev.caps.msi.is_some() {
        let maybe_vec = ALLOCATOR.lock().alloc_exclusive();
        if let Some(vector) = maybe_vec {
            irq::set_pci_vec_ioapic(vector, 0, 0);
            if enable_msi(pci, dev, vector, dest_apic_id) {
                return PciIrqBinding {
                    bdf: dev.bdf,
                    mode: PciIrqMode::Msi { vector },
                    ioapic_base: 0,
                    redtbl_lo_reg: 0,
                };
            }
            ALLOCATOR.lock().release(vector);
        }
    }

    // 3. Fallback: Legacy INTx -> Level-Triggered Active-Low I/O-APIC GSI.
    if let Some(gsi) = resolve_legacy_gsi(pci, dev, acpi) {
        if let Some((vector, ioapic_base, redtbl_lo_reg)) = ALLOCATOR.lock().find_shared_gsi(gsi) {
            return PciIrqBinding {
                bdf: dev.bdf,
                mode: PciIrqMode::IoApicGsi {
                    gsi,
                    vector,
                    shared: true,
                },
                ioapic_base,
                redtbl_lo_reg,
            };
        }

        let maybe_vec = ALLOCATOR.lock().alloc_for_gsi(gsi);
        if let Some(vector) = maybe_vec {
            if let Some((ioapic_base, redtbl_lo_reg)) =
                unsafe { apic::route_gsi_explicit(gsi, vector, dest_apic_id, true, true, acpi) }
            {
                ALLOCATOR
                    .lock()
                    .record_ioapic(vector, ioapic_base, redtbl_lo_reg);
                irq::set_pci_vec_ioapic(vector, ioapic_base, redtbl_lo_reg);
                return PciIrqBinding {
                    bdf: dev.bdf,
                    mode: PciIrqMode::IoApicGsi {
                        gsi,
                        vector,
                        shared: false,
                    },
                    ioapic_base,
                    redtbl_lo_reg,
                };
            }
            return PciIrqBinding {
                bdf: dev.bdf,
                mode: PciIrqMode::PolledFallback,
                ioapic_base: 0,
                redtbl_lo_reg: 0,
            };
        }
    }

    PciIrqBinding {
        bdf: dev.bdf,
        mode: PciIrqMode::PolledFallback,
        ioapic_base: 0,
        redtbl_lo_reg: 0,
    }
}

/// Demaskiert einen Level-getriggerten PCI-`INTx`-I/O-APIC-Eintrag nach dem
/// Löschen des Controller-Statusregisters (`ack_interrupts()`).
pub fn unmask_after_ack(vector: u8) {
    let (ioapic_base, redtbl_lo_reg) = irq::get_pci_vec_ioapic(vector);
    if ioapic_base != 0 {
        unsafe {
            apic::set_ioapic_entry_masked(ioapic_base, redtbl_lo_reg, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_hal::bus::pci_scan::{MsiCap, MsixCap, PciBar, PciCapabilities};

    struct StubPci {
        regs: [u32; 64],
        lpc_vid_did: u32,
        lpc_pirq_a: u8,
    }

    impl StubPci {
        fn new() -> Self {
            Self {
                regs: [0; 64],
                lpc_vid_did: 0xFFFF_FFFF,
                lpc_pirq_a: 0x80,
            }
        }
    }

    impl PciConfigBus for StubPci {
        fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
            if bus == 0 && dev == 0x1F && func == 0 {
                if offset == 0x00 {
                    return self.lpc_vid_did;
                }
                if offset == 0x60 {
                    return self.lpc_pirq_a as u32;
                }
                return 0x8080_8080;
            }
            self.regs[(offset as usize / 4) & 63]
        }

        fn write_u32(&mut self, _bus: u8, _dev: u8, _func: u8, offset: u8, val: u32) {
            self.regs[(offset as usize / 4) & 63] = val;
        }
    }

    fn sample_dev(dev: u8, irq_pin: u8, irq_line: u8, msi: Option<MsiCap>) -> PciDeviceInfo {
        PciDeviceInfo {
            bdf: PciBdf::new(0, 0, dev, 0),
            vendor_id: 0x1B36,
            device_id: 0x000D,
            subsys_vendor: 0,
            subsys_id: 0,
            class: 0x0C,
            subclass: 0x03,
            prog_if: 0x30,
            revision: 0,
            header_type: 0,
            command: 0x0006,
            irq_pin,
            irq_line,
            bars: [PciBar::None; 6],
            bar_sizing_skipped: false,
            caps: PciCapabilities {
                pm: None,
                msi,
                msix: None,
                pcie: None,
            },
        }
    }

    #[test]
    fn enables_64bit_msi_and_disables_legacy_intx() {
        let mut pci = StubPci::new();
        pci.regs[1] = 0x0006; // CMD = MSE | BME
        let msi = MsiCap {
            offset: 0x50,
            msg_ctrl: 0x0186,
            is_64bit: true,
            per_vector_masking: true,
            multi_msg_capable: 3,
        };
        let dev = sample_dev(0x14, 1, 11, Some(msi));
        assert!(enable_msi(&mut pci, &dev, 0x40, 2));
        assert_eq!(pci.regs[0x54 / 4], 0xFEE0_2000);
        assert_eq!(pci.regs[0x58 / 4], 0);
        assert_eq!(pci.regs[0x5C / 4] & 0xFFFF, 0x40);
        assert_eq!(pci.regs[0x60 / 4], 0); // PVM mask cleared
        assert_ne!(pci.regs[1] as u16 & PCI_CMD_INTX_DISABLE, 0);
    }

    #[test]
    fn resolves_intel_lpc_and_firmware_legacy_gsi() {
        let mut pci = StubPci::new();
        let acpi = AcpiInfo::default();
        let dev = sample_dev(0x1D, 1, 10, None);

        // Ohne Intel-LPC: Firmware irq_line
        assert_eq!(resolve_legacy_gsi(&pci, &dev, &acpi), Some(10));

        // Mit Intel-LPC und deaktiviertem PIRQ-Routing: native APIC-Swizzle 16 + ((0x1D + 0) & 3) = 17
        pci.lpc_vid_did = 0x2918_8086;
        assert_eq!(resolve_legacy_gsi(&pci, &dev, &acpi), Some(17));
    }

    #[test]
    fn enables_single_vector_msix_and_masks_other_entries() {
        let mut pci = StubPci::new();
        pci.regs[1] = 0x0004; // BME ohne MSE
        pci.regs[0x50 / 4] = (MSI_CTRL_ENABLE as u32) << 16; // klassisches MSI aktiv
        pci.regs[0x90 / 4] = 0x0003_0011; // MSI-X Cap @ 0x90, 4 Einträge (N-1 = 3)

        let mut dev = sample_dev(
            0x04,
            1,
            10,
            Some(MsiCap {
                offset: 0x50,
                msg_ctrl: MSI_CTRL_ENABLE,
                is_64bit: true,
                per_vector_masking: false,
                multi_msg_capable: 0,
            }),
        );
        dev.bars[0] = PciBar::Mem64 {
            base: 0xFE80_0000,
            size: 0x4000,
            prefetchable: false,
        };
        dev.caps.msix = Some(MsixCap {
            offset: 0x90,
            msg_ctrl: 0x0003,
            table_size: 4,
            table_bir: 0,
            table_offset: 0x3000,
            pba_bir: 0,
            pba_offset: 0x3800,
        });

        let mut table = [0u32; 16]; // 4 Einträge à 16 Bytes
        let mut mapped = (0u64, 0u64);
        let ok = enable_msix_with_mapper(&mut pci, &dev, 0x40, 3, |phys, len| {
            mapped = (phys, len);
            Some(table.as_mut_ptr() as usize)
        });
        assert!(ok);
        assert_eq!(mapped, (0xFE80_3000, 64));
        // Eintrag 0: dest_apic_id=3, vector=0x40, unmasked
        assert_eq!(table[0], 0xFEE0_3000);
        assert_eq!(table[1], 0);
        assert_eq!(table[2], 0x40);
        assert_eq!(table[3], 0);
        // Einträge 1..3 maskiert
        assert_ne!(table[7] & MSIX_VEC_CTRL_MASK, 0);
        assert_ne!(table[11] & MSIX_VEC_CTRL_MASK, 0);
        assert_ne!(table[15] & MSIX_VEC_CTRL_MASK, 0);
        // MSI deaktiviert, MSE + INTX_DISABLE gesetzt, MSI-X Enable gesetzt & FN_MASK gelöscht
        assert_eq!(((pci.regs[0x50 / 4] >> 16) as u16) & MSI_CTRL_ENABLE, 0);
        assert_ne!((pci.regs[1] as u16) & PCI_CMD_MSE, 0);
        assert_ne!((pci.regs[1] as u16) & PCI_CMD_INTX_DISABLE, 0);
        let msix_ctrl = (pci.regs[0x90 / 4] >> 16) as u16;
        assert_ne!(msix_ctrl & MSIX_CTRL_ENABLE, 0);
        assert_eq!(msix_ctrl & MSIX_CTRL_FN_MASK, 0);
    }
}
