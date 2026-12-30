//! Host-Controller-Abstraktion (`ActiveHc`, `HcEntry`), PCI-D0-Wakeup, Box-In-Place-Init und Routen-Formatierung.

use alloc::boxed::Box;
use core::fmt::Write;

use ferrum_common::drv_ipc::UsbCtrlSpecWire;
use ferrum_common::{HalPlatform, PciConfigBus};
use ferrum_hal_usb::ehci::EhciController;
use ferrum_hal_usb::enum_core::UsbBusInventory;
use ferrum_hal_usb::ohci::OhciController;
use ferrum_hal_usb::xhci::XhciController;
use ferrum_hal_usb::{UsbControllerKind, UsbHostController, UsbRouteInfo};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::pci_proxy::UserPciBus;

pub const PROGIF_OHCI: u8 = 0x10;
pub const PROGIF_EHCI: u8 = 0x20;
pub const PROGIF_XHCI: u8 = 0x30;

pub enum ActiveHc {
    Xhci(Box<XhciController>),
    Ehci(Box<EhciController>),
    Ohci(Box<OhciController>),
}

impl ActiveHc {
    pub fn as_ctrl(&self) -> &dyn UsbHostController {
        match self {
            Self::Xhci(c) => c.as_ref(),
            Self::Ehci(c) => c.as_ref(),
            Self::Ohci(c) => c.as_ref(),
        }
    }

    pub fn as_ctrl_mut(&mut self) -> &mut dyn UsbHostController {
        match self {
            Self::Xhci(c) => c.as_mut(),
            Self::Ehci(c) => c.as_mut(),
            Self::Ohci(c) => c.as_mut(),
        }
    }
}

pub struct HcEntry {
    pub spec: UsbCtrlSpecWire,
    pub kind: UsbControllerKind,
    pub hc: ActiveHc,
    pub inventory: Box<UsbBusInventory>,
    pub last_root_conn_mask: u32,
}

pub fn ensure_pci_d0_user(
    pci: &mut UserPciBus,
    plat: &mut UserHalPlatform,
    bus: u8,
    dev: u8,
    func: u8,
) {
    let status = ((pci.read_u32(bus, dev, func, 0x04) >> 16) & 0xFFFF) as u16;
    if (status & (1 << 4)) == 0 {
        return;
    }
    let mut ptr = (pci.read_u32(bus, dev, func, 0x34) & 0xFC) as u8;
    for _ in 0..32 {
        if ptr < 0x40 || ptr == 0xFC {
            break;
        }
        let hdr = pci.read_u32(bus, dev, func, ptr);
        if (hdr & 0xFF) == 0x01 {
            let pmcsr = pci.read_u32(bus, dev, func, ptr.wrapping_add(4));
            if (pmcsr & 0x03) != 0 {
                pci.write_u32(bus, dev, func, ptr.wrapping_add(4), pmcsr & !0x03);
                plat.stall_us(10_000);
            }
            return;
        }
        ptr = ((hdr >> 8) & 0xFC) as u8;
    }
}

#[inline(never)]
pub fn init_xhci_boxed(bar_va: u64, bar_len: u64, plat: &mut dyn HalPlatform) -> Option<ActiveHc> {
    let layout = core::alloc::Layout::new::<XhciController>();
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut XhciController };
    if raw.is_null() {
        return None;
    }
    match unsafe { XhciController::init_in_place(raw, bar_va, bar_len, plat) } {
        Ok(()) => Some(ActiveHc::Xhci(unsafe { Box::from_raw(raw) })),
        Err(_) => {
            unsafe { alloc::alloc::dealloc(raw as *mut u8, layout) };
            None
        }
    }
}

#[inline(never)]
pub fn alloc_inventory_boxed(kind: UsbControllerKind) -> Box<UsbBusInventory> {
    let layout = core::alloc::Layout::new::<UsbBusInventory>();
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut UsbBusInventory };
    if raw.is_null() {
        alloc::alloc::handle_alloc_error(layout);
    }
    let mut b = unsafe { Box::from_raw(raw) };
    b.reset(kind);
    b
}

pub fn format_route_path(route: UsbRouteInfo, buf: &mut [u8; 24]) -> &str {
    struct Fixed<'a> {
        b: &'a mut [u8],
        n: usize,
    }
    impl Write for Fixed<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let bytes = s.as_bytes();
            let avail = self.b.len().saturating_sub(self.n);
            let k = bytes.len().min(avail);
            self.b[self.n..self.n + k].copy_from_slice(&bytes[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut f = Fixed { b: buf, n: 0 };
    let _ = write!(f, "P{}", route.root_port);
    for tier in 0..route.depth.min(4) {
        let port = ((route.route_string >> (tier * 4)) & 0xF) as u8;
        if port != 0 {
            let _ = write!(f, ".{}", port);
        }
    }
    let written = f.n;
    core::str::from_utf8(&buf[..written]).unwrap_or("P?")
}
