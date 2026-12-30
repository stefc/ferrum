//! Host-testbare USB-Hilfslogik für `usb-drv.elf` (Controller-Sortierung, Routen-Formatierung,
//! Diagnostik-Fehlercodes).

#![cfg_attr(not(test), no_std)]

use core::fmt::Write;

use ferrum_hal_usb::{UsbError, UsbRouteInfo};

pub const PROGIF_OHCI: u8 = 0x10;
pub const PROGIF_EHCI: u8 = 0x20;
pub const PROGIF_XHCI: u8 = 0x30;

/// Erzwingt die Hardware-Invariante `xHCI -> EHCI -> OHCI` beim Controller-Init.
pub const fn controller_init_order_key(prog_if: u8) -> u8 {
    match prog_if {
        PROGIF_XHCI => 0,
        PROGIF_EHCI => 1,
        PROGIF_OHCI => 2,
        _ => 3,
    }
}

/// Formatiert eine USB-Geräteroute (Root-Port + bis zu 4 Hub-Tiers) wie `"P2.1.3"`.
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

/// Bildet einen optionalen [`UsbError`] auf den kompakten `UsbDiagSnapshot`-Fehlercode ab.
pub const fn usb_error_to_diag_code(err: Option<UsbError>) -> u8 {
    match err {
        None => 0,
        Some(UsbError::Timeout) => 1,
        Some(UsbError::Stall) => 2,
        Some(UsbError::Babble) => 3,
        Some(UsbError::TransactionError) => 4,
        Some(UsbError::DmaAllocFailed) => 5,
        Some(UsbError::NoSlots) => 6,
        Some(UsbError::ProtocolError) => 7,
        Some(UsbError::ControllerHalted) => 8,
        Some(UsbError::Unsupported) => 9,
        Some(_) => 7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_init_order_enforces_xhci_ehci_ohci() {
        let mut progs = [PROGIF_OHCI, PROGIF_EHCI, PROGIF_XHCI, 0xFF];
        progs.sort_unstable_by_key(|&p| controller_init_order_key(p));
        assert_eq!(progs, [PROGIF_XHCI, PROGIF_EHCI, PROGIF_OHCI, 0xFF]);
    }

    #[test]
    fn format_route_path_handles_root_and_multi_tier_hubs() {
        let mut buf = [0u8; 24];
        let root = UsbRouteInfo::from_root_port(3);
        assert_eq!(format_route_path(root, &mut buf), "P3");

        let mut tiered = UsbRouteInfo::from_root_port(2);
        tiered.depth = 3;
        tiered.route_string = 1 | (4 << 4) | (2 << 8);
        assert_eq!(format_route_path(tiered, &mut buf), "P2.1.4.2");
    }

    #[test]
    fn usb_error_diag_codes_are_stable() {
        assert_eq!(usb_error_to_diag_code(None), 0);
        assert_eq!(usb_error_to_diag_code(Some(UsbError::Timeout)), 1);
        assert_eq!(usb_error_to_diag_code(Some(UsbError::Stall)), 2);
        assert_eq!(usb_error_to_diag_code(Some(UsbError::Unsupported)), 9);
    }
}
