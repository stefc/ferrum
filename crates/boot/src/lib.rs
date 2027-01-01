//! Host-testbare Bibliothekskomponenten von `ferrum-boot` (`ELF64`-Loader & Hardware-YAML-Dump).

#![cfg_attr(not(test), no_std)]

pub mod elf64;
#[cfg(not(target_os = "uefi"))]
pub mod hw_dump;
pub mod uefi;
