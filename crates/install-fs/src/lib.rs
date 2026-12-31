//! Isolierter `#![no_std]`-Crate `ferrum-install-fs` (`[UX-14]` `#62`).
//!
//! Wird **ausschließlich** in `install.elf` eingelinkt (`0 B` in `ferrum-boot`,
//! `ferrum-kernel` oder `vfs-server.elf`!). Kapselt den Cleanroom-FAT32-ESP-Formatter/-Writer
//! (inkl. idempotentem `BOOTX64.EFI` → `BOOTX64.EFI.bak`-Backup) sowie die Kopier-Ausschlussregel
//! für `install.elf`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod fat32_esp;

/// Prüft, ob eine Utility-Datei aus `/EFI/FERRUM/` auf die Ziel-SSD kopiert werden darf.
///
/// **`install.elf` ist strikt USB-exklusiv und wird niemals auf die Ziel-SSD kopiert!**
#[inline]
pub fn should_copy_utility_to_ssd(filename: &str) -> bool {
    let lower = filename.trim();
    !lower.eq_ignore_ascii_case("install.elf")
        && !lower.starts_with('.')
        && lower.len() >= 5
        && lower[lower.len() - 4..].eq_ignore_ascii_case(".elf")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_elf_is_strictly_excluded_from_ssd_copy() {
        assert!(!should_copy_utility_to_ssd("install.elf"));
        assert!(!should_copy_utility_to_ssd("INSTALL.ELF"));
        assert!(!should_copy_utility_to_ssd(".hidden.elf"));
        assert!(should_copy_utility_to_ssd("coreutils.elf"));
        assert!(should_copy_utility_to_ssd("fsutils.elf"));
    }
}
