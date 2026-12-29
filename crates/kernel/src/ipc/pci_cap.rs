//! BDF-isoliertes `PciDevice`-Capability-Gateway (`Phase B`, `[TD-31]`).
//!
//! Erlaubt Ring-3-Treibern ausschließlich kontrollierte PCI-Config-Space-Zugriffe auf ihren
//! per Capability gebundenen BDF (`bus:dev.func`), ohne rohe `0xCF8`/`0xCFC`-I/O-Ports
//! freizugeben. Aktive Display-Controller (`class == 0x03`) sind strikt gegen
//! `COMMAND.MSE`-Abschaltung und destruktives BAR-Sizing geschützt.

use ferrum_common::uabi::{
    OP_PCI_ENABLE_MSI_OR_INTX, OP_PCI_QUERY_BAR, OP_PCI_READ_CFG32, OP_PCI_WRITE_CFG32_DEV,
    OP_PCI_WRITE_CMD_SAFE,
};
use ferrum_common::PciConfigBus;

use crate::proc::handle::{Errno, RIGHT_READ, RIGHT_WRITE};

/// PCI-Klassen-Code für Display-Controller (VGA/Intel iGPU/NVIDIA MCP79) — `MSE` niemals abschalten!
pub const PCI_CLASS_DISPLAY: u8 = 0x03;

/// Erlaubte schreibbare Bits im PCI-`COMMAND`-Register (`Offset 0x04`):
/// `MSE (1<<1)`, `BME (1<<2)`, `INTX_DISABLE (1<<10)`.
pub const PCI_CMD_SAFE_MASK: u16 = (1 << 1) | (1 << 2) | (1 << 10);

/// Dekodiert ein gepacktes 16-Bit-BDF (`(bus << 8) | (dev << 3) | func`).
#[inline]
pub const fn decode_bdf(bdf: u16) -> (u8, u8, u8) {
    let bus = (bdf >> 8) as u8;
    let dev = ((bdf >> 3) & 0x1F) as u8;
    let func = (bdf & 0x07) as u8;
    (bus, dev, func)
}

/// Kodiert `(bus, dev, func)` in ein gepacktes 16-Bit-BDF.
#[inline]
#[allow(dead_code)]
pub const fn encode_bdf(bus: u8, dev: u8, func: u8) -> u16 {
    ((bus as u16) << 8) | (((dev & 0x1F) as u16) << 3) | ((func & 0x07) as u16)
}

/// Führt einen BDF-isolierten `PciDevice`-RPC auf einem abstrakten [`PciConfigBus`] aus (host-testbar).
#[allow(clippy::too_many_arguments)]
pub fn dispatch_pci_device_op<B: PciConfigBus>(
    bus_hw: &mut B,
    bdf: u16,
    class_code: u32,
    allowed_bars_mask: u8,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
) -> Result<[u64; 5], Errno> {
    let (bus, dev, func) = decode_bdf(bdf);
    let base_class = ((class_code >> 16) & 0xFF) as u8;

    match op_code {
        OP_PCI_READ_CFG32 => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let offset = words[0];
            // Strikt 4-Byte-aligned innerhalb 4-KiB PCIe Extended Config Space.
            // Optionale Fremd-BDF-Angabe in words[1] wird bei Abweichung strikt abgewiesen!
            if offset >= 4096 || (offset & 0x3) != 0 {
                return Err(Errno::InvalidArgs);
            }
            if words[1] != 0 && words[1] != bdf as u64 {
                return Err(Errno::InvalidHandle);
            }
            let val = bus_hw.read_ext_u32(bus, dev, func, offset as u16);
            Ok([val as u64, 0, 0, 0, 0])
        }
        OP_PCI_WRITE_CMD_SAFE => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let set_bits = (words[0] & 0xFFFF) as u16;
            let clear_bits = (words[1] & 0xFFFF) as u16;
            if ((set_bits | clear_bits) & !PCI_CMD_SAFE_MASK) != 0 {
                return Err(Errno::InvalidArgs);
            }
            // Aktive Display-Controller (`class == 0x03`): `COMMAND.MSE` (Bit 1) niemals abschalten!
            if base_class == PCI_CLASS_DISPLAY && (clear_bits & (1 << 1)) != 0 {
                return Err(Errno::InvalidArgs);
            }
            let cur_dword = bus_hw.read_u32(bus, dev, func, 0x04);
            let cur_cmd = (cur_dword & 0xFFFF) as u16;
            let new_cmd = (cur_cmd | set_bits) & !clear_bits;
            let new_dword = (cur_dword & 0xFFFF_0000) | (new_cmd as u32);
            bus_hw.write_u32(bus, dev, func, 0x04, new_dword);
            Ok([new_cmd as u64, 0, 0, 0, 0])
        }
        OP_PCI_QUERY_BAR => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let bar_idx = words[0] as u8;
            if bar_idx >= 6 || (allowed_bars_mask & (1u8 << bar_idx)) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let bar_off = 0x10u8 + bar_idx * 4;
            let lo = bus_hw.read_u32(bus, dev, func, bar_off);
            if (lo & 1) != 0 {
                // I/O-Space-BAR (kein MMIO)
                return Ok([(lo & !0x3) as u64, 0, 0, 0, 0]);
            }
            let is_64 = ((lo >> 1) & 0x3) == 0x2;
            let base = if is_64 && bar_idx < 5 {
                let hi = bus_hw.read_u32(bus, dev, func, bar_off + 4) as u64;
                (hi << 32) | ((lo & !0xF) as u64)
            } else {
                (lo & !0xF) as u64
            };
            let prefetch = u64::from((lo & (1 << 3)) != 0);
            Ok([base, u64::from(is_64), prefetch, 0, 0])
        }
        OP_PCI_ENABLE_MSI_OR_INTX => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            // Auf aktiver Hardware delegiert dies an den Ring-0-IRQ-Router;
            // hier sichern wir zumindest sauberes `BME`/`MSE`-Readback ab.
            let cmd = (bus_hw.read_u32(bus, dev, func, 0x04) & 0xFFFF) as u64;
            Ok([cmd, bdf as u64, 0, 0, 0])
        }
        OP_PCI_WRITE_CFG32_DEV => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            // Display-Controller (`class == 0x03`) sind für freie Config-Writes strikt gesperrt!
            if base_class == PCI_CLASS_DISPLAY {
                return Err(Errno::InvalidArgs);
            }
            let offset = words[0];
            let val = words[1] as u32;
            let req_bdf = words[2];
            if req_bdf != 0 && req_bdf != bdf as u64 {
                return Err(Errno::InvalidHandle);
            }
            if offset >= 256 || (offset & 0x3) != 0 {
                return Err(Errno::InvalidArgs);
            }
            let off_u8 = offset as u8;
            // Erlaubt sind Geräte-spezifische Register >= 0x40 (PMCSR, USBLEGSUP, TCSEL,
            // Intel-xHCI-Port-Routing 0xD0/0xD8) sowie BAR0-Restore (0x10/0x14) bei Audio (0x04).
            let allowed =
                off_u8 >= 0x40 || (base_class == 0x04 && (off_u8 == 0x10 || off_u8 == 0x14));
            if !allowed {
                return Err(Errno::InvalidArgs);
            }
            bus_hw.write_u32(bus, dev, func, off_u8, val);
            Ok([val as u64, 0, 0, 0, 0])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

/// Globale ECAM-fähige `HybridPciBus`-Kopie für Ring-3-`PciDevice`-RPCs (inkl. Bus `04` NVMe!).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static KERNEL_PCI_BUS: crate::mm::sync::IrqSpinLock<ferrum_hal::bus::pci::HybridPciBus> =
    crate::mm::sync::IrqSpinLock::new(ferrum_hal::bus::pci::HybridPciBus::new());

/// Registriert die beim PCI-Scan aufgebaute `MCFG-ECAM`-Konfiguration für `PciDevice`-RPCs.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn register_ecam_pci_bus(bus: ferrum_hal::bus::pci::HybridPciBus) {
    *KERNEL_PCI_BUS.lock() = bus;
}

/// Bare-Metal-Einstiegspunkt für `HandleEntry::PciDevice` über den aktiven PCI-/ECAM-Bus.
pub fn dispatch_pci_device_kernel(
    bdf: u16,
    class_code: u32,
    allowed_bars_mask: u8,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
) -> Result<[u64; 5], Errno> {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let mut bus = KERNEL_PCI_BUS.lock();
        dispatch_pci_device_op(
            &mut *bus,
            bdf,
            class_code,
            allowed_bars_mask,
            rights,
            op_code,
            words,
        )
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = (bdf, class_code, allowed_bars_mask, rights, op_code, words);
        Err(Errno::InvalidHandle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockPci {
        regs: [u32; 64],
    }

    impl MockPci {
        fn new() -> Self {
            let mut m = Self { regs: [0; 64] };
            m.regs[0] = 0x1E31_8086; // Intel 7-Series xHCI
            m.regs[1] = 0x0010_0006; // MSE + BME aktiv
            m.regs[4] = 0xFEA0_0004; // BAR0 64-bit MMIO low
            m.regs[5] = 0x0000_0000; // BAR0 high
            m
        }
    }

    impl PciConfigBus for MockPci {
        fn read_u32(&self, _b: u8, _d: u8, _f: u8, off: u8) -> u32 {
            self.regs[(off as usize) / 4]
        }
        fn write_u32(&mut self, _b: u8, _d: u8, _f: u8, off: u8, val: u32) {
            self.regs[(off as usize) / 4] = val;
        }
    }

    #[test]
    fn pci_device_cap_blocks_foreign_bdf_and_protects_active_vga_mse() {
        let mut pci = MockPci::new();
        let xhci_bdf = encode_bdf(0, 20, 0);
        let foreign_bdf = encode_bdf(0, 31, 2);

        // Fremd-BDF-Abfrage wird strikt abgewiesen.
        assert_eq!(
            dispatch_pci_device_op(
                &mut pci,
                xhci_bdf,
                0x0C0330,
                0x01,
                RIGHT_READ | RIGHT_WRITE,
                OP_PCI_READ_CFG32,
                [0x00, foreign_bdf as u64, 0, 0, 0],
            ),
            Err(Errno::InvalidHandle)
        );

        // Eigener BDF liefert Vendor/Device-ID und BAR0.
        let id = dispatch_pci_device_op(
            &mut pci,
            xhci_bdf,
            0x0C0330,
            0x01,
            RIGHT_READ,
            OP_PCI_READ_CFG32,
            [0x00, xhci_bdf as u64, 0, 0, 0],
        )
        .unwrap();
        assert_eq!(id[0], 0x1E31_8086);

        let bar0 = dispatch_pci_device_op(
            &mut pci,
            xhci_bdf,
            0x0C0330,
            0x01,
            RIGHT_READ,
            OP_PCI_QUERY_BAR,
            [0, 0, 0, 0, 0],
        )
        .unwrap();
        assert_eq!(bar0[0], 0xFEA0_0000);
        assert_eq!(bar0[1], 1); // 64-Bit-BAR

        // Nicht freigegebener BAR1 wird abgewiesen.
        assert_eq!(
            dispatch_pci_device_op(
                &mut pci,
                xhci_bdf,
                0x0C0330,
                0x01,
                RIGHT_READ,
                OP_PCI_QUERY_BAR,
                [1, 0, 0, 0, 0],
            ),
            Err(Errno::InvalidHandle)
        );

        // Aktiver Display-Controller (`class == 0x03`): `COMMAND.MSE` (Bit 1) darf NIEMALS abgeschaltet werden!
        let vga_bdf = encode_bdf(0, 2, 0);
        assert_eq!(
            dispatch_pci_device_op(
                &mut pci,
                vga_bdf,
                0x030000,
                0x01,
                RIGHT_READ | RIGHT_WRITE,
                OP_PCI_WRITE_CMD_SAFE,
                [0, 1 << 1, 0, 0, 0],
            ),
            Err(Errno::InvalidArgs)
        );
        // `MSE` blieb unberührt!
        assert_ne!(pci.regs[1] & (1 << 1), 0);

        // Regulärer Controller (xHCI) darf `BME` (Bit 2) gezielt abschalten (z. B. beim Teardown).
        let res = dispatch_pci_device_op(
            &mut pci,
            xhci_bdf,
            0x0C0330,
            0x01,
            RIGHT_READ | RIGHT_WRITE,
            OP_PCI_WRITE_CMD_SAFE,
            [0, 1 << 2, 0, 0, 0],
        )
        .unwrap();
        assert_eq!(res[0] & (1 << 2), 0);
        assert_ne!(res[0] & (1 << 1), 0);
    }
}
