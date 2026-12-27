//! Kompakte `#![no_std]`-Datenbank für PCI-Klassen, Hersteller und bekannte Geräte.
//!
//! Abdeckt die wichtigsten FerrumOS-Zielplattformen (`A1181`/`A1278`/`A1425`/`A1502`)
//! sowie QEMU-Q35/ICH9-Standardgeräte.

/// Liefert eine kurze, gut lesbare Bezeichnung für `(class, subclass, prog_if)`.
pub fn class_short_name(class: u8, subclass: u8, prog_if: u8) -> &'static str {
    match (class, subclass, prog_if) {
        (0x00, 0x01, _) => "Legacy VGA",
        (0x00, _, _) => "Legacy Dev",

        (0x01, 0x01, _) => "IDE Ctrl",
        (0x01, 0x04, _) => "RAID Ctrl",
        (0x01, 0x06, 0x01) => "SATA AHCI",
        (0x01, 0x06, _) => "SATA Ctrl",
        (0x01, 0x08, 0x02) => "NVMe",
        (0x01, 0x08, _) => "NVM Ctrl",
        (0x01, _, _) => "Storage",

        (0x02, 0x00, _) => "Ethernet",
        (0x02, 0x80, _) => "Wi-Fi",
        (0x02, _, _) => "Network",

        (0x03, 0x00, _) => "VGA",
        (0x03, 0x01, _) => "XGA",
        (0x03, 0x02, _) => "3D Ctrl",
        (0x03, _, _) => "Display",

        (0x04, 0x01, _) => "Audio",
        (0x04, 0x03, _) => "HD Audio",
        (0x04, _, _) => "Multimedia",

        (0x05, 0x00, _) => "RAM Ctrl",
        (0x05, 0x01, _) => "Flash Ctrl",
        (0x05, _, _) => "Memory",

        (0x06, 0x00, _) => "Host Bridge",
        (0x06, 0x01, _) => "ISA/LPC",
        (0x06, 0x04, _) => "PCI-PCI Br",
        (0x06, 0x07, _) => "CardBus Br",
        (0x06, _, _) => "Bridge",

        (0x07, 0x00, _) => "Serial",
        (0x07, 0x80, _) => "Simple Comm",
        (0x07, _, _) => "Comm",

        (0x08, 0x00, _) => "PIC",
        (0x08, 0x02, _) => "Timer",
        (0x08, 0x03, _) => "RTC",
        (0x08, 0x05, _) => "SD Host",
        (0x08, _, _) => "System",

        (0x0C, 0x00, _) => "FireWire",
        (0x0C, 0x03, 0x00) => "USB UHCI",
        (0x0C, 0x03, 0x10) => "USB OHCI",
        (0x0C, 0x03, 0x20) => "USB EHCI",
        (0x0C, 0x03, 0x30) => "USB xHCI",
        (0x0C, 0x03, _) => "USB Ctrl",
        (0x0C, 0x05, _) => "SMBus",
        (0x0C, _, _) => "Serial Bus",

        (0x0D, _, _) => "Wireless",
        _ => "Unknown",
    }
}

/// Liefert einen kurzen Herstellernamen für eine PCI-Vendor-ID.
pub fn vendor_short_name(vid: u16) -> &'static str {
    match vid {
        0x1002 => "AMD",
        0x1013 => "Cirrus",
        0x104C => "TI",
        0x106B => "Apple",
        0x10DE => "NVIDIA",
        0x10EC => "Realtek",
        0x11AB => "Marvell",
        0x11C1 => "Agere",
        0x1234 => "QEMU",
        0x1344 => "Crucial",
        0x144D => "Samsung",
        0x14E4 => "Broadcom",
        0x15B7 => "WD/SanDisk",
        0x168C => "Atheros",
        0x1987 => "Phison",
        0x1AF4 => "VirtIO",
        0x1B21 => "ASMedia",
        0x1B36 => "RedHat/QEMU",
        0x1CC1 => "ADATA",
        0x1D97 => "Lexar",
        0x8086 => "Intel",
        _ => "Unknown",
    }
}

/// Sucht einen bekannten Kurznamen für eine `(vendor_id, device_id)`-Kombination.
pub fn lookup_device_name(vid: u16, did: u16) -> Option<&'static str> {
    match (vid, did) {
        // QEMU / RedHat
        (0x1B36, 0x000D) => Some("QEMU xHCI"),
        (0x1B36, 0x0010) => Some("QEMU NVMe Ctrl"),
        (0x1234, 0x1111) => Some("QEMU VGA"),
        (0x1013, 0x00B8) => Some("Cirrus GD 5446"),

        // Intel Q35 / ICH9 (QEMU Standard)
        (0x8086, 0x29C0) => Some("Q35 DRAM Ctrl"),
        (0x8086, 0x2918) => Some("ICH9 LPC"),
        (0x8086, 0x2922) => Some("ICH9 SATA AHCI"),
        (0x8086, 0x2930) => Some("ICH9 SMBus"),
        (0x8086, 0x293A) => Some("ICH9 USB2 EHCI"),
        (0x8086, 0x293E) => Some("ICH9 HD Audio"),

        // Intel Sandy Bridge (A1278 2011 / MacBookPro8,1)
        (0x8086, 0x0104) => Some("Sandy Bridge Host"),
        (0x8086, 0x0126) => Some("HD Graphics 3000"),
        (0x8086, 0x1C03) => Some("6 Series SATA AHCI"),
        (0x8086, 0x1C10) => Some("6 Series PCIe RP1"),
        (0x8086, 0x1C12) => Some("6 Series PCIe RP2"),
        (0x8086, 0x1C14) => Some("6 Series PCIe RP3"),
        (0x8086, 0x1C16) => Some("6 Series PCIe RP4"),
        (0x8086, 0x1C20) => Some("6 Series HD Audio"),
        (0x8086, 0x1C22) => Some("6 Series SMBus"),
        (0x8086, 0x1C26) => Some("6 Series USB2 EHCI"),
        (0x8086, 0x1C2D) => Some("6 Series USB2 EHCI"),
        (0x8086, 0x1C3A) => Some("6 Series MEI"),
        (0x8086, 0x1C49) => Some("HM65 LPC"),

        // Intel Ivy Bridge (A1278 2012 / A1425 / MacBookPro9,2 & 10,2)
        (0x8086, 0x0154) => Some("Ivy Bridge Host"),
        (0x8086, 0x0166) => Some("HD Graphics 4000"),
        (0x8086, 0x1E03) => Some("7 Series SATA AHCI"),
        (0x8086, 0x1E10) => Some("7 Series PCIe RP1"),
        (0x8086, 0x1E12) => Some("7 Series PCIe RP2"),
        (0x8086, 0x1E14) => Some("7 Series PCIe RP3"),
        (0x8086, 0x1E20) => Some("7 Series HD Audio"),
        (0x8086, 0x1E22) => Some("7 Series SMBus"),
        (0x8086, 0x1E26) => Some("7 Series USB2 EHCI"),
        (0x8086, 0x1E2D) => Some("7 Series USB2 EHCI"),
        (0x8086, 0x1E31) => Some("7 Series xHCI"),
        (0x8086, 0x1E3A) => Some("7 Series MEI"),
        (0x8086, 0x1E59) => Some("HM77 LPC"),

        // Intel Haswell / Broadwell (A1502 / MacBookPro11,1 & 12,1)
        (0x8086, 0x0A04) => Some("Haswell-ULT Host"),
        (0x8086, 0x0A2E) => Some("Iris Graphics 5100"),
        (0x8086, 0x1604) => Some("Broadwell-U Host"),
        (0x8086, 0x162B) => Some("Iris Graphics 6100"),
        (0x8086, 0x9C20) => Some("8 Series LP HD Audio"),
        (0x8086, 0x9C22) => Some("8 Series LP SMBus"),
        (0x8086, 0x9C26) => Some("8 Series LP EHCI"),
        (0x8086, 0x9C31) => Some("8 Series LP xHCI"),
        (0x8086, 0x9C43) => Some("8 Series LP LPC"),
        (0x8086, 0x9C10..=0x9C1A) => Some("8 Series PCIe RP"),
        (0x8086, 0x9CA0) => Some("9 Series LP HD Audio"),
        (0x8086, 0x9CA2) => Some("9 Series LP SMBus"),
        (0x8086, 0x9CB1) => Some("9 Series LP xHCI"),
        (0x8086, 0x9CC3) => Some("9 Series LP LPC"),
        (0x8086, 0x9C90..=0x9C9A) => Some("9 Series PCIe RP"),

        // NVIDIA MCP79 & GeForce 9400M (A1181 / MacBook5,2)
        (0x10DE, 0x0863) => Some("GeForce 9400M"),
        (0x10DE, 0x0866) => Some("GeForce 9400M"),
        (0x10DE, 0x0867) => Some("GeForce 9400M"),
        (0x10DE, 0x0A80) => Some("MCP79 Host Bridge"),
        (0x10DE, 0x0A98) => Some("MCP79 Memory Ctrl"),
        (0x10DE, 0x0AA0) => Some("MCP79 Host Bridge"),
        (0x10DE, 0x0AA2) => Some("MCP79 SMBus"),
        (0x10DE, 0x0AA3) => Some("MCP79 Co-Processor"),
        (0x10DE, 0x0AA5) => Some("MCP79 OHCI USB"),
        (0x10DE, 0x0AA6) => Some("MCP79 EHCI USB"),
        (0x10DE, 0x0AA9) => Some("MCP79 OHCI USB"),
        (0x10DE, 0x0AAA) => Some("MCP79 EHCI USB"),
        (0x10DE, 0x0AAB) => Some("MCP79 PCI-PCI Bridge"),
        (0x10DE, 0x0AB8) => Some("MCP79 SATA AHCI"),
        (0x10DE, 0x0AB9) => Some("MCP79 SATA AHCI"),
        (0x10DE, 0x0AC0) => Some("MCP79 HD Audio"),

        // Broadcom (Wi-Fi, Ethernet, SDXC)
        (0x14E4, 0x1686) => Some("BCM57766 GbE"),
        (0x14E4, 0x16B4) => Some("BCM57765 GbE"),
        (0x14E4, 0x16BC) => Some("BCM57765 SDXC"),
        (0x14E4, 0x4331) => Some("BCM4331 Wi-Fi"),
        (0x14E4, 0x43A0) => Some("BCM4360 Wi-Fi"),

        // Realtek / Cirrus / Apple / NVMe & PCIe-SSDs
        (0x10EC, 0x8168) => Some("RTL8111/8168 GbE"),
        (0x106B, 0x003F) => Some("Apple KeyLargo/USB"),
        (0x106B, 0x00A1) => Some("Apple SD/USB"),
        (0x106B, 0x2001) => Some("Apple S1X NVMe"),
        (0x106B, 0x2002) => Some("Apple S2X NVMe"),
        (0x106B, 0x2003) => Some("Apple S3X NVMe"),
        (0x106B, 0x2005) => Some("Apple ANS2 NVMe"),
        (0x144D, 0xA800) => Some("XP941 PCIe SSD"),
        (0x144D, 0xA801) => Some("Apple SSUBX PCIe AHCI"),
        (0x144D, 0xA802) => Some("SM951/PM951 NVMe"),
        (0x144D, 0xA804) => Some("SM961/PM961 NVMe"),
        (0x144D, 0xA808) => Some("970 EVO/PRO NVMe"),
        (0x144D, 0xA809) => Some("980 NVMe"),
        (0x144D, 0xA80A) => Some("PM9A1/980 PRO NVMe"),
        (0x11AB, 0x9183) => Some("88SS9183 PCIe AHCI"),

        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_usb_and_storage_classes() {
        assert_eq!(class_short_name(0x0C, 0x03, 0x00), "USB UHCI");
        assert_eq!(class_short_name(0x0C, 0x03, 0x10), "USB OHCI");
        assert_eq!(class_short_name(0x0C, 0x03, 0x20), "USB EHCI");
        assert_eq!(class_short_name(0x0C, 0x03, 0x30), "USB xHCI");
        assert_eq!(class_short_name(0x01, 0x06, 0x01), "SATA AHCI");
        assert_eq!(class_short_name(0x01, 0x08, 0x02), "NVMe");
    }

    #[test]
    fn recognizes_target_vendors_and_qemu_devices() {
        assert_eq!(vendor_short_name(0x8086), "Intel");
        assert_eq!(vendor_short_name(0x10DE), "NVIDIA");
        assert_eq!(vendor_short_name(0x106B), "Apple");
        assert_eq!(vendor_short_name(0x14E4), "Broadcom");
        assert_eq!(vendor_short_name(0x1013), "Cirrus");
        assert_eq!(vendor_short_name(0x10EC), "Realtek");

        assert_eq!(lookup_device_name(0x1B36, 0x000D), Some("QEMU xHCI"));
        assert_eq!(lookup_device_name(0x8086, 0x293A), Some("ICH9 USB2 EHCI"));
        assert_eq!(lookup_device_name(0x8086, 0x2922), Some("ICH9 SATA AHCI"));
        assert_eq!(lookup_device_name(0x10DE, 0x0AC0), Some("MCP79 HD Audio"));
    }

    #[test]
    fn recognizes_nvme_and_apple_storage_ids() {
        assert_eq!(lookup_device_name(0x1B36, 0x0010), Some("QEMU NVMe Ctrl"));
        assert_eq!(
            lookup_device_name(0x144D, 0xA801),
            Some("Apple SSUBX PCIe AHCI")
        );
        assert_eq!(lookup_device_name(0x144D, 0xA802), Some("SM951/PM951 NVMe"));
        assert_eq!(lookup_device_name(0x144D, 0xA808), Some("970 EVO/PRO NVMe"));
        assert_eq!(lookup_device_name(0x106B, 0x2003), Some("Apple S3X NVMe"));
        assert_eq!(vendor_short_name(0x15B7), "WD/SanDisk");
        assert_eq!(vendor_short_name(0x1344), "Crucial");
        assert_eq!(vendor_short_name(0x1987), "Phison");
    }
}
