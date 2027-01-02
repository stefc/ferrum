//! Dreistufiger Auto-Mount-Delegator für `/boot/efi` (`FAT32, ro`) und `/mnt/data` (`exFAT, rw`)
//! an den hardwarefreien Ring-3-Server `vfs-server.elf` (`0` `ferrum-hal-fs` in Ring 0!).

use ferrum_common::HalPlatform;

use crate::drivers::storage::BlockSubsystem;
use crate::drivers::usb::UsbSubsystem;

use super::VfsState;

/// Bewertungsstufe für die Auswahl der echten `FERRUMOS`-Boot-ESP (schützt interne macOS-`EFI`!).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EspMatchTier {
    /// Stufe 3 (QEMU-AHCI/NVMe-Fallback): `!removable`, **nur** wenn Label `FERRUMOS` UND `/FERRUM.TXT`.
    NonRemovableFerrumOs = 1,
    /// Stufe 2 (generischer Boot-USB): `removable`, enthält `/EFI/BOOT/BOOTX64.EFI` oder `BOOTIA32.EFI`.
    RemovableGenericBoot = 2,
    /// Stufe 1 (exakter MacBook-Test-Stick): `removable` + (`LABEL == FERRUMOS` oder `/FERRUM.TXT`).
    RemovableFerrumOs = 3,
    /// Höchste Priorität: exakte `UniquePartitionGUID` der vom UEFI-Bootloader gestarteten ESP.
    ExactBootGuid = 4,
}

/// Reine Bewertungsfunktion für die 3-stufige Boot-ESP-Auswahl (Host-unit-testbar).
#[cfg_attr(not(test), allow(dead_code))]
pub fn classify_esp_candidate(
    removable: bool,
    label: &str,
    has_ferrum_txt: bool,
    has_efi_boot_bin: bool,
) -> Option<EspMatchTier> {
    let is_ferrum_label = label.eq_ignore_ascii_case("FERRUMOS");
    if removable && (is_ferrum_label || has_ferrum_txt) {
        Some(EspMatchTier::RemovableFerrumOs)
    } else if removable && has_efi_boot_bin {
        Some(EspMatchTier::RemovableGenericBoot)
    } else if !removable && is_ferrum_label && has_ferrum_txt {
        Some(EspMatchTier::NonRemovableFerrumOs)
    } else {
        None
    }
}

/// Startet `vfs-server.elf` (`0` Hardware-Capabilities!) und delegiert den kompletten Auto-Mount
/// von `/boot/efi` (`FAT32 ro`) und optional `/mnt/data` (`exFAT rw`) in Ring 3.
#[inline(never)]
pub fn auto_mount_boot_esp<F: FnMut(&str)>(
    vfs: &mut VfsState,
    _storage: &mut BlockSubsystem,
    _usb: &mut UsbSubsystem,
    _plat: &mut dyn HalPlatform,
    emit: F,
) {
    vfs.auto_mount_boot_esp(emit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_tier_esp_matcher_protects_internal_macos_efi() {
        // Interne macOS-ESP (`!removable`, Label "EFI", kein FERRUM.TXT): strikt abgelehnt!
        assert_eq!(classify_esp_candidate(false, "EFI", false, true), None);
        // QEMU-AHCI/NVMe-Image (`!removable`, Label "FERRUMOS" + FERRUM.TXT): Stufe 3
        assert_eq!(
            classify_esp_candidate(false, "FERRUMOS", true, true),
            Some(EspMatchTier::NonRemovableFerrumOs)
        );
        // Generischer USB-Stick mit BOOTX64.EFI: Stufe 2
        assert_eq!(
            classify_esp_candidate(true, "NO NAME", false, true),
            Some(EspMatchTier::RemovableGenericBoot)
        );
        // Echter FerrumOS-USB-Stick: Stufe 1 (höchste Fallback-Priorität)
        assert_eq!(
            classify_esp_candidate(true, "FERRUMOS", true, true),
            Some(EspMatchTier::RemovableFerrumOs)
        );
        assert!(EspMatchTier::ExactBootGuid > EspMatchTier::RemovableFerrumOs);
    }
}
