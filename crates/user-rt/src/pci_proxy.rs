//! BDF-isolierter Ring-3-[`ferrum_common::PciConfigBus`]-Proxy über `PciDevice`-Capability (`Phase B`).

use ferrum_common::uabi::{
    OP_PCI_ENABLE_MSI_OR_INTX, OP_PCI_QUERY_BAR, OP_PCI_READ_CFG32, OP_PCI_WRITE_CFG32_DEV,
    OP_PCI_WRITE_CMD_SAFE,
};
use ferrum_common::PciConfigBus;

use crate::syscall::sys_call_words;

/// Implementiert `PciConfigBus` in Ring 3 strikt gebunden an ein `PciDevice`-Handle.
#[derive(Clone, Copy, Debug)]
pub struct UserPciBus {
    pci_handle: u32,
    bdf: u16,
}

impl UserPciBus {
    /// Erzeugt einen neuen `UserPciBus` für `(pci_handle, bdf)`.
    pub const fn new(pci_handle: u32, bdf: u16) -> Self {
        Self { pci_handle, bdf }
    }

    /// Fragt BAR `bar_idx` read-only ab und liefert `(base_phys, is_64bit, prefetchable)`.
    pub fn query_bar(&self, bar_idx: u8) -> Option<(u64, bool, bool)> {
        let rep = sys_call_words(
            self.pci_handle,
            OP_PCI_QUERY_BAR,
            [bar_idx as u64, 0, 0, 0, 0],
        );
        if rep.status != 0 {
            return None;
        }
        Some((rep.words[0], rep.words[1] != 0, rep.words[2] != 0))
    }

    /// Schaltet gezielt sichere `COMMAND`-Bits (`MSE`, `BME`, `INTX_DISABLE`).
    pub fn write_command_safe(&mut self, set_bits: u16, clear_bits: u16) -> Option<u16> {
        let rep = sys_call_words(
            self.pci_handle,
            OP_PCI_WRITE_CMD_SAFE,
            [set_bits as u64, clear_bits as u64, 0, 0, 0],
        );
        if rep.status == 0 {
            Some(rep.words[0] as u16)
        } else {
            None
        }
    }

    /// Aktiviert MSI/MSI-X/INTx über den Ring-0-Router.
    pub fn enable_irq_routing(&mut self) -> bool {
        sys_call_words(self.pci_handle, OP_PCI_ENABLE_MSI_OR_INTX, [0; 5]).status == 0
    }

    /// Liefert das gebundene BDF (`(bus << 8) | (dev << 3) | func`).
    pub const fn bdf(&self) -> u16 {
        self.bdf
    }
}

/// Multi-Controller-`PciConfigBus` für Ring-3-Treiber mit mehreren delegierten `PciDevice`-Handles
/// (z. B. `usb-drv` mit `xHCI` + `EHCI` + `OHCI` oder `storage-drv` mit `AHCI` + `NVMe`).
#[derive(Clone, Copy, Debug)]
pub struct UserPciBusSet {
    entries: [(u16, u32, bool); 8],
}

impl Default for UserPciBusSet {
    fn default() -> Self {
        Self::new()
    }
}

impl UserPciBusSet {
    pub const fn new() -> Self {
        Self {
            entries: [(0, 0, false); 8],
        }
    }

    pub fn add(&mut self, bdf: u16, pci_handle: u32) -> bool {
        if let Some(slot) = self.entries.iter_mut().find(|e| !e.2) {
            *slot = (bdf, pci_handle, true);
            true
        } else {
            false
        }
    }

    fn find_handle(&self, bus: u8, dev: u8, func: u8) -> Option<(u16, u32)> {
        let req = ((bus as u16) << 8) | (((dev & 0x1F) as u16) << 3) | ((func & 7) as u16);
        self.entries
            .iter()
            .find(|&&(b, _, active)| active && b == req)
            .map(|&(b, h, _)| (b, h))
    }
}

impl PciConfigBus for UserPciBusSet {
    fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
        let Some((bdf, h)) = self.find_handle(bus, dev, func) else {
            return 0xFFFF_FFFF;
        };
        UserPciBus::new(h, bdf).read_u32(bus, dev, func, offset)
    }

    fn write_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u8, val: u32) {
        if let Some((bdf, h)) = self.find_handle(bus, dev, func) {
            UserPciBus::new(h, bdf).write_u32(bus, dev, func, offset, val);
        }
    }

    fn read_ext_u32(&self, bus: u8, dev: u8, func: u8, offset: u16) -> u32 {
        let Some((bdf, h)) = self.find_handle(bus, dev, func) else {
            return 0xFFFF_FFFF;
        };
        UserPciBus::new(h, bdf).read_ext_u32(bus, dev, func, offset)
    }
}

impl PciConfigBus for UserPciBus {
    fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
        let req_bdf = ((bus as u16) << 8) | (((dev & 0x1F) as u16) << 3) | ((func & 7) as u16);
        if req_bdf != self.bdf {
            return 0xFFFF_FFFF;
        }
        let rep = sys_call_words(
            self.pci_handle,
            OP_PCI_READ_CFG32,
            [offset as u64, req_bdf as u64, 0, 0, 0],
        );
        if rep.status == 0 {
            rep.words[0] as u32
        } else {
            0xFFFF_FFFF
        }
    }

    fn write_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u8, val: u32) {
        let req_bdf = ((bus as u16) << 8) | (((dev & 0x1F) as u16) << 3) | ((func & 7) as u16);
        if req_bdf != self.bdf {
            return;
        }
        if offset == 0x04 {
            let cur = self.read_u32(bus, dev, func, 0x04) as u16;
            let target = (val & 0xFFFF) as u16;
            let safe = (1 << 1) | (1 << 2) | (1 << 10);
            let set_bits = (target & !cur) & safe;
            let clear_bits = (cur & !target) & safe;
            let _ = self.write_command_safe(set_bits, clear_bits);
            return;
        }
        let _ = sys_call_words(
            self.pci_handle,
            OP_PCI_WRITE_CFG32_DEV,
            [offset as u64, val as u64, req_bdf as u64, 0, 0],
        );
    }

    fn read_ext_u32(&self, bus: u8, dev: u8, func: u8, offset: u16) -> u32 {
        let req_bdf = ((bus as u16) << 8) | (((dev & 0x1F) as u16) << 3) | ((func & 7) as u16);
        if req_bdf != self.bdf {
            return 0xFFFF_FFFF;
        }
        let rep = sys_call_words(
            self.pci_handle,
            OP_PCI_READ_CFG32,
            [offset as u64, req_bdf as u64, 0, 0, 0],
        );
        if rep.status == 0 {
            rep.words[0] as u32
        } else {
            0xFFFF_FFFF
        }
    }
}
