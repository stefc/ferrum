//! Alle `hwutils`-Applets (1 Applet = 1 Quelldatei).

pub mod battery;
pub mod blk;
pub mod gpt;
pub mod lsblk;
pub mod pci;
pub mod smc;
pub mod usb;

pub use battery::applet_battery;
pub use blk::applet_blk;
pub use gpt::applet_gpt;
pub use lsblk::applet_lsblk;
pub use pci::applet_pci;
pub use smc::applet_smc;
pub use usb::applet_usb;
