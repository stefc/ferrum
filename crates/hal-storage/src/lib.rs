//! Eigenständige Block-Storage-HAL-Komponente für FerrumOS (`#![no_std]`).
//!
//! Hängt nach unten ausschließlich von `ferrum-common` ab und kapselt:
//! - Das einheitliche [`block::BlockDevice`]-Trait, [`block::FirstStorageError`]
//!   sowie die zentrale Schreibschutz-Schranke [`block::WriteProtectPolicy`]
//! - Den bounds- und IEEE-CRC32-geprüften Protective-MBR- & UEFI-GPT-Parser ([`gpt`])
//!   für sowohl `512 B` als auch `4096 B` (`4Kn`) logische Sektorgrößen
//! - Modellspezifisch per Cargo-Feature-Flags aktivierbare Treiber-Module:
//!   - Feature `usb-scsi`: SCSI-Block-Befehlscodec ([`scsi`]) für USB-BOT (`A1181`..`A1708`)
//!   - Feature `ahci`: SATA-AHCI-1.3.1-Treiber (`A1181`, `A1278`, `A1425`)
//!   - Feature `nvme`: PCIe-NVMe-1.0..1.4-Treiber (`A1502`, vorbereitet für `A1708`)

#![cfg_attr(not(test), no_std)]

pub mod block;
pub mod gpt;
pub mod gpt_write;

#[cfg(feature = "usb-scsi")]
pub mod scsi;

#[cfg(feature = "ahci")]
pub mod ahci;

#[cfg(feature = "nvme")]
pub mod nvme;

pub use block::{
    BlockDevice, BlockDeviceInfo, FirstStorageError, StorageError, StorageTransport,
    WriteGuardMode, WriteProtectPolicy,
};
pub use gpt::{GptDiskLayout, GptPartitionEntry, GptPartitionKind, PartitionScheme};
