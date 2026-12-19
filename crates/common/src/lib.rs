//! Gemeinsame `no_std`-Typen für Bootloader und Kernel von FerrumOS.
//!
//! Enthält die Datenstrukturen für die Übergabe zwischen UEFI-Bootloader
//! (`ferrum-boot`) und Kernel (`ferrum-kernel`) nach `ExitBootServices`.

#![cfg_attr(not(test), no_std)]

/// Pixelformat eines linearen Framebuffers (UEFI GOP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Rot, Grün, Blau (typisch 32 Bit mit Padding-Byte).
    Rgb,
    /// Blau, Grün, Rot (typisch auf vielen UEFI-Systemen).
    Bgr,
    /// Bitmasken-basiertes Format.
    Bitmask,
}

/// Beschreibung des vom Bootloader übergebenen Framebuffers (Sprint 2 / Sprint 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramebufferInfo {
    /// Physische Basisadresse des Framebuffers.
    pub base: u64,
    /// Gesamtgröße des Framebuffers in Bytes.
    pub size: usize,
    /// Sichtbare Breite in Pixeln.
    pub width: usize,
    /// Sichtbare Höhe in Pixeln.
    pub height: usize,
    /// Anzahl der Pixel pro Zeile (inkl. Padding).
    pub stride: usize,
    /// Anordnung der Farbkanäle.
    pub format: PixelFormat,
}

/// Ziel-Hardware-Familie für spätere Multi-Target-Unterstützung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareTarget {
    /// Primäres Start-Target: MacBook Pro 13" Unibody (2011/2012, MacBookPro8,1 / 9,2).
    A1278,
    /// Geplant: MacBook Pro 13" Retina (Late 2012 / Early 2013).
    A1425,
    /// Geplant: MacBook Pro 13" Retina (Late 2013 – Early 2015).
    A1502,
    /// Geplant: MacBook Pro 13" Non-Touch Bar (2016/2017).
    A1708,
    /// Optional / experimentell: MacBook 13" Polycarbonate (2006–2009).
    A1181,
}

/// Übergabestruktur vom UEFI-Bootloader an den Kernel (Sprint 3).
#[derive(Debug, Clone, Copy)]
pub struct BootInfo {
    /// Optional verfügbarer GOP-Framebuffer.
    pub framebuffer: Option<FramebufferInfo>,
    /// Physische Adresse der ACPI-RSDP-Tabelle (Sprint 5).
    pub rsdp_addr: Option<u64>,
    /// Erkanntes oder konfiguriertes Zielgerät.
    pub target: HardwareTarget,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_framebuffer_metadata() {
        let fb = FramebufferInfo {
            base: 0xE000_0000,
            size: 1280 * 800 * 4,
            width: 1280,
            height: 800,
            stride: 1280,
            format: PixelFormat::Bgr,
        };
        assert_eq!(fb.width, 1280);
        assert_eq!(fb.height, 800);
        assert_eq!(fb.format, PixelFormat::Bgr);
    }
}
