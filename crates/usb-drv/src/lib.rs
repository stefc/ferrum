//! Host-testbare USB-Hilfslogik für `usb-drv.elf` (Controller-Sortierung, Routen-Formatierung,
//! Diagnostik-Fehlercodes).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod bot;
pub mod hc;
pub mod hid;
pub mod state;

use core::fmt::Write;

use ferrum_hal_usb::{UsbError, UsbRouteInfo};

pub const PROGIF_OHCI: u8 = 0x10;
pub const PROGIF_EHCI: u8 = 0x20;
pub const PROGIF_XHCI: u8 = 0x30;

/// Pulse-Bit für Hardware-PCI-USB-Interrupts (`OP_IRQ_BIND_PULSE` auf `CAP_DRV_SELF_EP`).
pub const PULSE_USB_IRQ: u64 = 1 << 0;
/// `UsbCtrlSpecWire::irq_mode_tag`-Wert für Level-getriggerte I/O-APIC-GSIs.
pub const IRQ_MODE_IOAPIC_GSI: u8 = 4;
/// Maximale Serie leerer Level-Interrupts, bevor Scream-Guard die Leitung maskiert.
pub const LEVEL_IRQ_SCREAM_LIMIT: u8 = 4;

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

/// Berechnet die initiale `last_root_conn_mask` nach der Boot-Enumeration:
/// - Behält die vor der Enumeration beobachteten Ports bei, damit spät nachkommende
///   xHCI-Geräte (z. B. A1502-Topcase, das erst während der Enumeration `CCS=1` erreicht)
///   beim ersten `UsbHotplugCheck` nachgescannt werden.
/// - Entfernt Ports, die während der Enumeration per EHCI-Companion-Handoff (`owner_companion`)
///   an OHCI übergeben wurden (A1181 MCP79), damit kein falscher Hotplug-Rescan ausgelöst wird.
pub const fn compute_initial_root_conn_mask(mask_before: u32, companion_mask_after: u32) -> u32 {
    mask_before & !companion_mask_after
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
    fn initial_root_conn_mask_keeps_late_xhci_and_ignores_ehci_companion_handoffs() {
        // A1502 xHCI: Stick an P1 vor Enum, Topcase an P4 erscheint erst nach Enum (kein Companion).
        let a1502_initial = compute_initial_root_conn_mask(0b0001, 0);
        let a1502_after = 0b1001;
        assert_ne!(a1502_initial, a1502_after);

        // A1181 EHCI: P2/P3 (FS) + P4/P5 (HS) vor Enum; P2/P3 gehen an OHCI-Companion.
        let a1181_initial = compute_initial_root_conn_mask(0b11110, 0b00110);
        let a1181_after = 0b11000;
        assert_eq!(a1181_initial, a1181_after);
    }

    #[test]
    fn usb_error_diag_codes_are_stable() {
        assert_eq!(usb_error_to_diag_code(None), 0);
        assert_eq!(usb_error_to_diag_code(Some(UsbError::Timeout)), 1);
        assert_eq!(usb_error_to_diag_code(Some(UsbError::Stall)), 2);
        assert_eq!(usb_error_to_diag_code(Some(UsbError::Unsupported)), 9);

        let snap = ferrum_common::drv_ipc::UsbDiagSnapshot {
            controller_count: 2,
            device_count: 3,
            keyboard_count: 1,
            bind_fail_count: 1,
            last_bind_err_code: usb_error_to_diag_code(Some(UsbError::Stall)),
            _pad: 0,
            kbd_report_count: 42,
            ctrl_kinds: [1, 2, 0, 0],
            ctrl_devs: [2, 1, 0, 0],
            ctrl_ports: [6, 4, 0, 0],
            _pad2: 0,
        };
        let wire = snap.to_le_bytes();
        assert_eq!(
            ferrum_common::drv_ipc::UsbDiagSnapshot::from_le_bytes(&wire),
            Some(snap)
        );
    }
}
