//! Hardware Abstraction Layer (HAL) für FerrumOS (`#![no_std]`).
//!
//! Kapselt plattformneutrale Bus-Primitiven (PCI, MMIO, Cache-Kohärenz) sowie
//! modellspezifische Hardware-Feature-Profile (`hw-a1181`, `hw-a1278`, `hw-a1425`,
//! `hw-a1502`, `hw-all`).

#![cfg_attr(not(test), no_std)]

pub mod bus;

pub use ferrum_hal_framebuf as framebuf;

pub use ferrum_common::{
    AudioHandoffState, AudioStrategyKind, HalPlatform, PciConfigBus, PcmSource,
};

#[cfg(any(
    feature = "audio-intel-hda",
    feature = "audio-cirrus",
    feature = "audio-realtek"
))]
pub use ferrum_hal_audio as audio;

#[cfg(feature = "clock")]
pub use ferrum_hal_clock as clock;

#[cfg(any(
    feature = "gpu-softpipe",
    feature = "gpu-intel-gen7",
    feature = "gpu-virtio"
))]
pub use ferrum_hal_gpu as gpu;

#[cfg(feature = "nvram-read")]
pub use ferrum_hal_nvram as nvram;

#[cfg(feature = "storage-core")]
pub use ferrum_hal_storage as storage;

#[cfg(feature = "fs-core")]
pub use ferrum_hal_fs as fs;

#[cfg(any(feature = "usb-ehci", feature = "usb-xhci", feature = "usb-ohci"))]
pub use ferrum_hal_usb as usb;
