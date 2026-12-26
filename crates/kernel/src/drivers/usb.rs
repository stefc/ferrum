//! Kernel-USB-Treiber-Orchestrierung (`xHCI` -> `EHCI` -> `OHCI`).
//!
//! Die Initialisierungsreihenfolge ist hardwarekritisch:
//! 1. `xHCI` (`ProgIF 0x30`): Unabhängige USB-3.0/2.0-Controller (`A1278`, `A1425`, `A1502`, QEMU).
//! 2. `EHCI` (`ProgIF 0x20`): **Vor** `OHCI`, damit Nicht-High-Speed-Ports per
//!    `PORTSC.PortOwner = 1` sauber an den Companion-Controller übergeben werden (`A1181`).
//! 3. `OHCI` (`ProgIF 0x10`): Übernimmt alle von `EHCI` freigegebenen Full-/Low-Speed-Ports.

use alloc::boxed::Box;
use alloc::vec::Vec;

use ferrum_common::HalPlatform;
#[cfg(any(
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::PciConfigBus;
use ferrum_hal::bus::pci::{ensure_pci_power_d0, pci_read_u16, pci_write_u16, X86PortPciBus};
use ferrum_hal::bus::pci_scan::{PciBdf, PciDeviceInfo};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425"
))]
use ferrum_hal::usb::ehci::EhciController;
use ferrum_hal::usb::enum_core::{enumerate_root_ports_into, UsbBusInventory};
#[cfg(feature = "target-a1181")]
use ferrum_hal::usb::ohci::OhciController;
#[cfg(any(
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::usb::xhci::XhciController;
use ferrum_hal::usb::{UsbControllerKind, UsbHostController};

use crate::arch::acpi::AcpiInfo;
use crate::arch::pci_irq::{self, PciIrqBinding};

/// PCI-Class für Serial Bus / USB.
const PCI_CLASS_SERIAL_BUS: u8 = 0x0C;
const PCI_SUBCLASS_USB: u8 = 0x03;
const PROGIF_OHCI: u8 = 0x10;
const PROGIF_EHCI: u8 = 0x20;
const PROGIF_XHCI: u8 = 0x30;

/// Konkreter, feature-ge-gateter USB-Host-Controller des Kernels.
pub enum ActiveUsbController {
    #[cfg(any(
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    Xhci(Box<XhciController>),
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425"
    ))]
    Ehci(EhciController),
    #[cfg(feature = "target-a1181")]
    Ohci(OhciController),
}

impl ActiveUsbController {
    /// Gibt eine `&mut dyn UsbHostController`-Referenz für Enumeration/Rescans zurück.
    pub fn as_controller_mut(&mut self) -> &mut dyn UsbHostController {
        match self {
            #[cfg(any(
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            Self::Xhci(c) => c.as_mut(),
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425"
            ))]
            Self::Ehci(c) => c,
            #[cfg(feature = "target-a1181")]
            Self::Ohci(c) => c,
        }
    }

    /// Gibt eine `&dyn UsbHostController`-Referenz für Read-Only-Statusabfragen zurück.
    pub fn as_controller(&self) -> &dyn UsbHostController {
        match self {
            #[cfg(any(
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            Self::Xhci(c) => c.as_ref(),
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425"
            ))]
            Self::Ehci(c) => c,
            #[cfg(feature = "target-a1181")]
            Self::Ohci(c) => c,
        }
    }
}

/// Laufzeit-Eintrag eines initialisierten USB-Host-Controllers inkl. letztem Port-Inventar.
pub struct UsbControllerEntry {
    pub bdf: PciBdf,
    pub vendor_id: u16,
    pub device_id: u16,
    pub kind: UsbControllerKind,
    pub mmio_base: u64,
    pub irq: PciIrqBinding,
    pub controller: ActiveUsbController,
    pub inventory: Box<UsbBusInventory>,
}

/// Gesamtzustand aller aktiven USB-Host-Controller des Kernels (liegt im Heap).
pub struct UsbSubsystem {
    pub controllers: Vec<UsbControllerEntry>,
    pub next_usb_addr: u8,
}

impl UsbSubsystem {
    /// Erzeugt einen leeren USB-Zustand ohne aktive Controller.
    pub const fn empty() -> Self {
        Self {
            controllers: Vec::new(),
            next_usb_addr: 1,
        }
    }

    /// Gesamtanzahl enumerierter USB-Geräte über alle aktiven Controller hinweg.
    pub fn total_devices(&self) -> usize {
        self.controllers.iter().map(|c| c.inventory.count).sum()
    }
}

/// Aktiviert `PCI_COMMAND.MSE | BME` (`Bits 1..=2`) für MMIO- & Bus-Master-DMA.
fn enable_pci_mmio_and_bme(pci: &mut X86PortPciBus, bdf: PciBdf) {
    let cmd = pci_read_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04);
    let want = cmd | 0x0006;
    if want != cmd {
        pci_write_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04, want);
    }
}

/// Filtert alle PCI-USB-Host-Controller (`Class 0x0C / Subclass 0x03`) und sortiert
/// sie strikt in der hardwarekritischen Reihenfolge `xHCI -> EHCI -> OHCI`.
pub(crate) fn sort_usb_controllers(devices: &[PciDeviceInfo]) -> Vec<&PciDeviceInfo> {
    let mut usb_devs: Vec<&PciDeviceInfo> = devices
        .iter()
        .filter(|d| d.class == PCI_CLASS_SERIAL_BUS && d.subclass == PCI_SUBCLASS_USB)
        .collect();

    // Strikte Sortierung: xHCI (0), EHCI (1), OHCI (2) — OHCI MUSS nach EHCI starten!
    usb_devs.sort_unstable_by_key(|d| match d.prog_if {
        PROGIF_XHCI => 0u8,
        PROGIF_EHCI => 1u8,
        PROGIF_OHCI => 2u8,
        _ => 3u8,
    });
    usb_devs
}

/// Initialisiert den PCIe-/PCI-USB-Controller-Stack in der Reihenfolge `xHCI -> EHCI -> OHCI`.
#[inline(never)]
pub fn init_all<P: HalPlatform, F: FnMut()>(
    devices: &[PciDeviceInfo],
    acpi: &AcpiInfo,
    plat: &mut P,
    mut pump_audio: F,
) -> UsbSubsystem {
    let mut sub = UsbSubsystem::empty();
    let mut pci = X86PortPciBus;

    let usb_devs = sort_usb_controllers(devices);

    for dev in usb_devs {
        let supported = match dev.prog_if {
            PROGIF_XHCI => {
                cfg!(any(
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))
            }
            PROGIF_EHCI => {
                cfg!(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425"
                ))
            }
            PROGIF_OHCI => cfg!(feature = "target-a1181"),
            _ => false,
        };
        if !supported {
            continue;
        }

        let bar0 = dev.bars[0].base_u64();
        if bar0 == 0 {
            continue;
        }
        let bar0_len = dev.bars[0].size_u64().clamp(0x4000, 0x10_0000);

        pump_audio();
        let _ = ensure_pci_power_d0(plat, &mut pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
        enable_pci_mmio_and_bme(&mut pci, dev.bdf);

        if !crate::mm::map_mmio_uc(bar0, bar0_len) {
            continue;
        }

        let active = match dev.prog_if {
            #[cfg(any(
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            PROGIF_XHCI => {
                // Intel Panther Point (8086:1E31): SuperSpeed-Routing aktivieren.
                if dev.vendor_id == 0x8086 && dev.device_id == 0x1E31 {
                    let mask = pci.read_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xDC);
                    let cur = pci.read_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xD8);
                    if mask != 0 && (cur & mask) != mask {
                        pci.write_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xD8, cur | mask);
                    }
                }
                unsafe { XhciController::init(bar0, bar0_len, plat) }
                    .ok()
                    .map(|c| ActiveUsbController::Xhci(Box::new(c)))
            }
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425"
            ))]
            PROGIF_EHCI => unsafe { EhciController::init(bar0, plat) }
                .ok()
                .map(ActiveUsbController::Ehci),
            #[cfg(feature = "target-a1181")]
            PROGIF_OHCI => unsafe { OhciController::init(bar0, plat) }
                .ok()
                .map(ActiveUsbController::Ohci),
            _ => None,
        };

        let Some(mut controller) = active else {
            continue;
        };

        // Interrupt-Routing (MSI für xHCI bevorzugt, Legacy INTx -> I/O-APIC für EHCI/OHCI).
        let irq = unsafe {
            pci_irq::route_device_irq(&mut pci, dev, acpi, crate::arch::apic::lapic_id())
        };

        pump_audio();
        let kind = controller.as_controller().kind();
        let mut inventory = {
            let layout = core::alloc::Layout::new::<UsbBusInventory>();
            let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut UsbBusInventory };
            if raw.is_null() {
                alloc::alloc::handle_alloc_error(layout);
            }
            let mut b = unsafe { Box::from_raw(raw) };
            b.reset(kind);
            b
        };
        let mut next_addr = sub.next_usb_addr.clamp(1, 127);
        enumerate_root_ports_into(
            controller.as_controller_mut(),
            &mut next_addr,
            plat,
            &mut inventory,
        );
        sub.next_usb_addr = next_addr;

        // Nach dem Poll anhängige Interrupt-Flags quittieren & Level-INTx ggf. demaskieren.
        let _ = controller.as_controller_mut().ack_interrupts();
        if let pci_irq::PciIrqMode::IoApicGsi { vector, .. } = irq.mode {
            pci_irq::unmask_after_ack(vector);
        }

        sub.controllers.push(UsbControllerEntry {
            bdf: dev.bdf,
            vendor_id: dev.vendor_id,
            device_id: dev.device_id,
            kind,
            mmio_base: bar0,
            irq,
            controller,
            inventory,
        });
        pump_audio();
    }

    sub
}

/// Führt einen Live-Rescan aller Root-Ports über alle aktiven Controller aus (`usb --rescan`).
#[inline(never)]
pub fn rescan_ports(sub: &mut UsbSubsystem, plat: &mut dyn HalPlatform) -> usize {
    let mut next_addr = 1u8;
    for entry in &mut sub.controllers {
        enumerate_root_ports_into(
            entry.controller.as_controller_mut(),
            &mut next_addr,
            plat,
            &mut entry.inventory,
        );
        let _ = entry.controller.as_controller_mut().ack_interrupts();
        if let pci_irq::PciIrqMode::IoApicGsi { vector, .. } = entry.irq.mode {
            pci_irq::unmask_after_ack(vector);
        }
    }
    sub.next_usb_addr = next_addr;
    sub.total_devices()
}

/// Übernimmt ausstehende PCI-Interrupt-Flags (`PCI_IRQ_PENDING`), quittiert alle
/// betroffenen USB-Host-Controller via `ack_interrupts()` und demaskiert Level-getriggerte
/// I/O-APIC-GSIs erst anschließend per [`pci_irq::unmask_after_ack`].
pub fn poll_pending_irqs(sub: &mut UsbSubsystem) -> u32 {
    let mut pending = crate::arch::irq::take_pci_irq_pending();
    if pending == 0 {
        return 0;
    }
    let mut handled = 0u32;
    while pending != 0 {
        let slot = pending.trailing_zeros() as u8;
        pending &= pending - 1;
        let vector = crate::arch::irq::VEC_PCI_BASE.wrapping_add(slot);
        let mut is_level_gsi = false;
        for entry in &mut sub.controllers {
            let matches = match entry.irq.mode {
                pci_irq::PciIrqMode::Msi { vector: v }
                | pci_irq::PciIrqMode::MsiX { vector: v } => v == vector,
                pci_irq::PciIrqMode::IoApicGsi { vector: v, .. } => {
                    if v == vector {
                        is_level_gsi = true;
                        true
                    } else {
                        false
                    }
                }
                pci_irq::PciIrqMode::None | pci_irq::PciIrqMode::PolledFallback => false,
            };
            if matches {
                let _ = entry.controller.as_controller_mut().ack_interrupts();
            }
        }
        if is_level_gsi {
            pci_irq::unmask_after_ack(vector);
        }
        handled += 1;
    }
    handled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_dev(dev: u8, class: u8, subclass: u8, prog_if: u8) -> PciDeviceInfo {
        let mut d = PciDeviceInfo::default();
        d.bdf = PciBdf::new(0, 0, dev, 0);
        d.class = class;
        d.subclass = subclass;
        d.prog_if = prog_if;
        d
    }

    #[test]
    fn usb_controller_sort_order_is_xhci_ehci_ohci() {
        let devices = [
            mk_dev(0x04, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_OHCI),
            mk_dev(0x02, 0x03, 0x00, 0x00), // GPU (kein USB)
            mk_dev(0x1D, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_EHCI),
            mk_dev(0x14, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_XHCI),
            mk_dev(0x06, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_OHCI),
        ];
        let sorted = sort_usb_controllers(&devices);
        assert_eq!(sorted.len(), 4);
        assert_eq!(sorted[0].prog_if, PROGIF_XHCI);
        assert_eq!(sorted[1].prog_if, PROGIF_EHCI);
        assert_eq!(sorted[2].prog_if, PROGIF_OHCI);
        assert_eq!(sorted[3].prog_if, PROGIF_OHCI);
    }
}
