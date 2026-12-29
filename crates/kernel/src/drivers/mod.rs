//! Hardware-Treiber-Subsystem (ab Milestone M6).
//!
//! - Sprint 6 (M6): PCI-/PCIe-Topologie, Interrupt-Routing & USB-Host-Controller
//!   (`xHCI`, `EHCI`, `OHCI`) bis zur `EP0`-Geräte-Enumeration.
//! - Sprint 7 (M7): USB-Hubs & HID-Tastatur/Trackpad.
//! - Sprint 8 (M8): AHCI (SATA) & USB-Mass-Storage.

pub mod audio_client;
pub mod smc;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub mod storage;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub mod usb;
