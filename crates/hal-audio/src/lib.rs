//! Erste HAL-Komponente für FerrumOS: Audio-Hardware-Zugriff (`#![no_std]`).
//!
//! Kapselt den PCI-/MMIO-/DMA-Transport sowie ein heapfreies Strategy Pattern
//! ([`strategy::AudioChipStrategy`]) für:
//! - Feature `intel-hda`: Standard-Intel-HDA (A1278, A1425, QEMU)
//! - Feature `cirrus`: MacBook Pro A1502 (`CS4208` + Wildcat/Lynx Point-LP Quirks)
//! - Feature `realtek`: MacBook A1181 `MacBook5,2` (`MCP79` + `ALC885`/`ALC889A`)

#![cfg_attr(not(test), no_std)]

pub mod strategy;
pub mod transport;

pub use strategy::{codec_description, AudioChipStrategy, CodecConfigResult, CodecVerbBus};
pub use transport::{
    find_all_hda_controllers, AudioDiagReport, AudioOutput, AudioStatus, HdaPciDevice,
    MAX_HDA_DEVICES,
};
