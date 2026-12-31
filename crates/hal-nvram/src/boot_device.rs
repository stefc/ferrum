//! `#![forbid(unsafe_code)]`-Encoder für Apple-EFI-Boot-Variablen (`efi-boot-device-data`)
//! und UEFI-Standard-`BootXXXX`/`BootNext`-Einträge (`[UX-14]` `#62`).

#![forbid(unsafe_code)]

use crate::EfiGuid;

/// Apple-EFI-Boot-Variable-GUID (`7C436110-AB2A-4BBB-A880-FE41995C9F82`).
pub const APPLE_BOOT_VARIABLE_GUID: EfiGuid = EfiGuid {
    data1: 0x7C43_6110,
    data2: 0xAB2A,
    data3: 0x4BBB,
    data4: [0xA8, 0x80, 0xFE, 0x41, 0x99, 0x5C, 0x9F, 0x82],
};

/// Standard-UEFI-`EFI_GLOBAL_VARIABLE`-GUID (`8BE4DF61-93CA-11D2-AA0D-00E098032B8C`).
pub const EFI_GLOBAL_VARIABLE_GUID: EfiGuid = EfiGuid {
    data1: 0x8BE4_DF61,
    data2: 0x93CA,
    data3: 0x11D2,
    data4: [0xAA, 0x0D, 0x00, 0xE0, 0x98, 0x03, 0x2B, 0x8C],
};

/// UTF-16LE-Name `"efi-boot-device-data"`.
pub const VAR_APPLE_BOOT_DEVICE_DATA_UTF16: [u16; 21] = [
    b'e' as u16,
    b'f' as u16,
    b'i' as u16,
    b'-' as u16,
    b'b' as u16,
    b'o' as u16,
    b'o' as u16,
    b't' as u16,
    b'-' as u16,
    b'd' as u16,
    b'e' as u16,
    b'v' as u16,
    b'i' as u16,
    b'c' as u16,
    b'e' as u16,
    b'-' as u16,
    b'd' as u16,
    b'a' as u16,
    b't' as u16,
    b'a' as u16,
    0,
];

/// UTF-16LE-Name `"efi-boot-device"` (XML-Plist-Eintrag; wird beim Setzen gelöscht, damit
/// Apple EFI nicht an einer veralteten macOS-XML-Referenz hängen bleibt).
pub const VAR_APPLE_BOOT_DEVICE_UTF16: [u16; 16] = [
    b'e' as u16,
    b'f' as u16,
    b'i' as u16,
    b'-' as u16,
    b'b' as u16,
    b'o' as u16,
    b'o' as u16,
    b't' as u16,
    b'-' as u16,
    b'd' as u16,
    b'e' as u16,
    b'v' as u16,
    b'i' as u16,
    b'c' as u16,
    b'e' as u16,
    0,
];

/// UTF-16LE-Name `"BootOrder"` (dauerhafte Standard-Bootreihenfolge für Apple EFI & UEFI).
pub const VAR_BOOT_ORDER_UTF16: [u16; 10] = [
    b'B' as u16,
    b'o' as u16,
    b'o' as u16,
    b't' as u16,
    b'O' as u16,
    b'r' as u16,
    b'd' as u16,
    b'e' as u16,
    b'r' as u16,
    0,
];

/// UTF-16LE-Name `"BootNext"`.
pub const VAR_BOOT_NEXT_UTF16: [u16; 9] = [
    b'B' as u16,
    b'o' as u16,
    b'o' as u16,
    b't' as u16,
    b'N' as u16,
    b'e' as u16,
    b'x' as u16,
    b't' as u16,
    0,
];

/// Standard-Boot-Slot auf Intel-Macs (`Boot0080`).
pub const APPLE_DEFAULT_BOOT_NUM: u16 = 0x0080;

/// Standard-Bootloader-Pfad auf der Ziel-ESP.
pub const DEFAULT_EFI_BOOT_PATH: &str = "\\EFI\\BOOT\\BOOTX64.EFI";

/// Hardware-Präfix für einen vollständigen Apple-EFI-/UEFI-Device-Path (`Acpi(PNP0A03,0)/Pci(...)/Sata|NVMe`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootHwDevicePath {
    /// Short-Form-Device-Path (`HD(...)` + `FilePath(...)`, z. B. USB oder Fallback).
    None,
    /// SATA-AHCI-Disk (`Acpi(PNP0A03,0)` → `Pci(dev,fn)` → `Sata(port, 0xFFFF, 0)`).
    SataAhci {
        pci_chain: [(u8, u8); 2],
        pci_len: u8,
        sata_port: u16,
    },
    /// PCIe-NVMe-Disk (`Acpi(PNP0A03,0)` → `Pci(bridge)` → `Pci(dev,fn)` → `NVMe(nsid, 0)`).
    NvmePcie {
        pci_chain: [(u8, u8); 2],
        pci_len: u8,
        nsid: u32,
    },
}

/// Packt Transport (`1=AHCI, 2=NVMe`), PCI-BDF (`(bus<<8)|(dev<<3)|func`) und Port/NSID in ein `u64`.
#[inline]
pub const fn pack_boot_hw_loc(transport: u8, bdf: u16, port_or_nsid: u32) -> u64 {
    (transport as u64) | ((bdf as u64) << 8) | ((port_or_nsid as u64) << 24)
}

/// Entpackt `(transport, bdf, port_or_nsid)` aus einem per [`pack_boot_hw_loc`] kodierten `u64`.
#[inline]
pub const fn unpack_boot_hw_loc(raw: u64) -> (u8, u16, u32) {
    (
        (raw & 0xFF) as u8,
        ((raw >> 8) & 0xFFFF) as u16,
        ((raw >> 24) & 0xFFFF_FFFF) as u32,
    )
}

/// Kodiert einen UEFI-`EFI_DEVICE_PATH_PROTOCOL`-Blob (Short-Form ohne Hardware-Präfix).
pub fn encode_efi_boot_device_data(
    part_number: u32,
    start_lba: u64,
    size_lba: u64,
    part_unique_guid: &[u8; 16],
    efi_file_path: &str,
    out: &mut [u8],
) -> Option<usize> {
    encode_efi_boot_device_data_full(
        BootHwDevicePath::None,
        part_number,
        start_lba,
        size_lba,
        part_unique_guid,
        efi_file_path,
        out,
    )
}

/// Kodiert einen vollständigen UEFI-`EFI_DEVICE_PATH_PROTOCOL`-Blob inkl. optionalem
/// `Acpi(PNP0A03,0)/Pci(...)/Sata|NVMe`-Hardware-Präfix für sofortigen Apple-EFI-Kaltstart ohne Timeout:
/// 0. Optional: ACPI `PNP0A03` (`12 B`) + `1..2` PCI-Nodes (`6 B` je) + SATA (`10 B`) bzw. NVMe (`16 B`)
/// 1. HardDrive Media Device Path Node (`0x04/0x01`, `42 B`, GPT-Format `0x02`, GUID-Sig `0x02`)
/// 2. FilePath Media Device Path Node (`0x04/0x04`, UTF-16LE + NUL)
/// 3. End of Hardware Device Path Node (`0x7F/0xFF`, `4 B`)
pub fn encode_efi_boot_device_data_full(
    hw: BootHwDevicePath,
    part_number: u32,
    start_lba: u64,
    size_lba: u64,
    part_unique_guid: &[u8; 16],
    efi_file_path: &str,
    out: &mut [u8],
) -> Option<usize> {
    if part_number == 0 || size_lba == 0 || efi_file_path.is_empty() {
        return None;
    }
    let path_chars = efi_file_path.chars().count();
    let fp_node_len = 4usize.checked_add(path_chars.checked_add(1)?.checked_mul(2)?)?;
    if fp_node_len > u16::MAX as usize {
        return None;
    }
    let hw_prefix_len: usize = match hw {
        BootHwDevicePath::None => 0,
        BootHwDevicePath::SataAhci { pci_len, .. } => {
            let n = (pci_len as usize).min(2);
            if n == 0 {
                0
            } else {
                12 + n * 6 + 10
            }
        }
        BootHwDevicePath::NvmePcie { pci_len, .. } => {
            let n = (pci_len as usize).min(2);
            if n == 0 {
                0
            } else {
                12 + n * 6 + 16
            }
        }
    };
    let total = hw_prefix_len
        .checked_add(42)?
        .checked_add(fp_node_len)?
        .checked_add(4)?;
    if out.len() < total {
        return None;
    }

    let mut pos = 0usize;
    if hw_prefix_len > 0 {
        // ACPI Device Path Node: PNP0A03 (PciRoot(0x0)) — 12 Bytes
        out[pos] = 0x02; // ACPI Device Path
        out[pos + 1] = 0x01; // ACPI
        out[pos + 2..pos + 4].copy_from_slice(&12u16.to_le_bytes());
        out[pos + 4..pos + 8].copy_from_slice(&0x0A03_41D0u32.to_le_bytes()); // EISA_PNP_ID(0x0A03)
        out[pos + 8..pos + 12].copy_from_slice(&0u32.to_le_bytes()); // UID = 0
        pos += 12;

        match hw {
            BootHwDevicePath::SataAhci {
                pci_chain,
                pci_len,
                sata_port,
            } => {
                for &(dev, func) in pci_chain.iter().take((pci_len as usize).min(2)) {
                    out[pos] = 0x01; // Hardware Device Path
                    out[pos + 1] = 0x01; // PCI
                    out[pos + 2..pos + 4].copy_from_slice(&6u16.to_le_bytes());
                    out[pos + 4] = func;
                    out[pos + 5] = dev;
                    pos += 6;
                }
                // Messaging SATA Device Path Node (0x03/0x12, 10 Bytes)
                out[pos] = 0x03; // Messaging Device Path
                out[pos + 1] = 0x12; // SATA
                out[pos + 2..pos + 4].copy_from_slice(&10u16.to_le_bytes());
                out[pos + 4..pos + 6].copy_from_slice(&sata_port.to_le_bytes());
                out[pos + 6..pos + 8].copy_from_slice(&0xFFFFu16.to_le_bytes()); // Direct (kein PMP)
                out[pos + 8..pos + 10].copy_from_slice(&0u16.to_le_bytes()); // LUN = 0
                pos += 10;
            }
            BootHwDevicePath::NvmePcie {
                pci_chain,
                pci_len,
                nsid,
            } => {
                for &(dev, func) in pci_chain.iter().take((pci_len as usize).min(2)) {
                    out[pos] = 0x01; // Hardware Device Path
                    out[pos + 1] = 0x01; // PCI
                    out[pos + 2..pos + 4].copy_from_slice(&6u16.to_le_bytes());
                    out[pos + 4] = func;
                    out[pos + 5] = dev;
                    pos += 6;
                }
                // Messaging NVMe Namespace Device Path Node (0x03/0x17, 16 Bytes)
                out[pos] = 0x03; // Messaging Device Path
                out[pos + 1] = 0x17; // NVMe Namespace
                out[pos + 2..pos + 4].copy_from_slice(&16u16.to_le_bytes());
                out[pos + 4..pos + 8].copy_from_slice(&nsid.to_le_bytes());
                out[pos + 8..pos + 16].copy_from_slice(&0u64.to_le_bytes()); // EUI-64 = 0
                pos += 16;
            }
            BootHwDevicePath::None => {}
        }
    }

    // 1. HardDrive Media Device Path Node (42 Bytes)
    out[pos] = 0x04; // Media Device Path
    out[pos + 1] = 0x01; // Hard Drive
    out[pos + 2..pos + 4].copy_from_slice(&42u16.to_le_bytes());
    out[pos + 4..pos + 8].copy_from_slice(&part_number.to_le_bytes());
    out[pos + 8..pos + 16].copy_from_slice(&start_lba.to_le_bytes());
    out[pos + 16..pos + 24].copy_from_slice(&size_lba.to_le_bytes());
    out[pos + 24..pos + 40].copy_from_slice(part_unique_guid);
    out[pos + 40] = 0x02; // GPT Partition Format
    out[pos + 41] = 0x02; // GUID Signature Type
    pos += 42;

    // 2. FilePath Media Device Path Node
    out[pos] = 0x04; // Media Device Path
    out[pos + 1] = 0x04; // File Path
    out[pos + 2..pos + 4].copy_from_slice(&(fp_node_len as u16).to_le_bytes());
    pos += 4;
    for ch in efi_file_path.chars() {
        let cp = ch as u32;
        if cp > 0xFFFF {
            return None;
        }
        out[pos..pos + 2].copy_from_slice(&(cp as u16).to_le_bytes());
        pos += 2;
    }
    out[pos] = 0;
    out[pos + 1] = 0;
    pos += 2;

    // 3. End of Hardware Device Path Node (Entire Device Path)
    out[pos] = 0x7F;
    out[pos + 1] = 0xFF;
    out[pos + 2] = 0x04;
    out[pos + 3] = 0x00;
    pos += 4;

    Some(pos)
}

/// Kodiert eine standardkonforme `EFI_LOAD_OPTION` (für `BootXXXX` + `BootNext` Fallback).
pub fn encode_efi_load_option(
    description: &str,
    device_path: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    if device_path.is_empty() || device_path.len() > u16::MAX as usize {
        return None;
    }
    let desc_bytes = description.chars().count().checked_add(1)?.checked_mul(2)?;
    let total = 6usize
        .checked_add(desc_bytes)?
        .checked_add(device_path.len())?;
    if out.len() < total {
        return None;
    }
    // Attributes = LOAD_OPTION_ACTIVE (1)
    out[0..4].copy_from_slice(&1u32.to_le_bytes());
    // FilePathListLength
    out[4..6].copy_from_slice(&(device_path.len() as u16).to_le_bytes());
    let mut pos = 6usize;
    for ch in description.chars() {
        let cp = ch as u32;
        if cp > 0xFFFF {
            return None;
        }
        out[pos..pos + 2].copy_from_slice(&(cp as u16).to_le_bytes());
        pos += 2;
    }
    out[pos] = 0;
    out[pos + 1] = 0;
    pos += 2;
    out[pos..pos + device_path.len()].copy_from_slice(device_path);
    pos += device_path.len();
    Some(pos)
}

/// Formatiert einen `BootXXXX`-Variablennamen in UTF-16LE (z. B. `0x0042` → `"Boot0042\0"`).
pub fn format_boot_var_utf16(boot_num: u16) -> [u16; 9] {
    let hex = |n: u16| -> u16 {
        let d = (n & 0xF) as u8;
        (if d < 10 { b'0' + d } else { b'A' + (d - 10) }) as u16
    };
    [
        b'B' as u16,
        b'o' as u16,
        b'o' as u16,
        b't' as u16,
        hex(boot_num >> 12),
        hex(boot_num >> 8),
        hex(boot_num >> 4),
        hex(boot_num),
        0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_exact_apple_efi_boot_device_data_and_load_option_layout() {
        let guid = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE,
            0xFF, 0x01,
        ];
        let mut dp = [0u8; 128];
        let n =
            encode_efi_boot_device_data(1, 2048, 131_072, &guid, DEFAULT_EFI_BOOT_PATH, &mut dp)
                .unwrap();
        // 42 (HD) + (4 + 22*2 = 48 FilePath) + 4 (End) = 94 Bytes
        assert_eq!(n, 94);
        assert_eq!(&dp[0..4], &[0x04, 0x01, 42, 0]);
        assert_eq!(u32::from_le_bytes(dp[4..8].try_into().unwrap()), 1);
        assert_eq!(u64::from_le_bytes(dp[8..16].try_into().unwrap()), 2048);
        assert_eq!(u64::from_le_bytes(dp[16..24].try_into().unwrap()), 131_072);
        assert_eq!(&dp[24..40], &guid);
        assert_eq!(dp[40], 0x02);
        assert_eq!(dp[41], 0x02);
        // FilePath Node
        assert_eq!(dp[42], 0x04);
        assert_eq!(dp[43], 0x04);
        assert_eq!(u16::from_le_bytes(dp[44..46].try_into().unwrap()), 48);
        // End Node
        assert_eq!(&dp[90..94], &[0x7F, 0xFF, 0x04, 0x00]);

        let mut lo = [0u8; 256];
        let ln = encode_efi_load_option("FerrumOS", &dp[..n], &mut lo).unwrap();
        assert_eq!(ln, 6 + 18 + 94);
        assert_eq!(u32::from_le_bytes(lo[0..4].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(lo[4..6].try_into().unwrap()), 94);

        let vn = format_boot_var_utf16(APPLE_DEFAULT_BOOT_NUM);
        assert_eq!(
            vn,
            [
                b'B' as u16,
                b'o' as u16,
                b'o' as u16,
                b't' as u16,
                b'0' as u16,
                b'0' as u16,
                b'8' as u16,
                b'0' as u16,
                0
            ]
        );
        assert_eq!(VAR_APPLE_BOOT_DEVICE_UTF16[15], 0);
        assert_eq!(VAR_BOOT_ORDER_UTF16[9], 0);

        // Vollständiger A1278-AHCI-Device-Path: Acpi(12) + Pci(6) + Sata(10) + HD(42) + FP(48) + End(4) = 122 B
        let mut full_dp = [0u8; 256];
        let fn_ahci = encode_efi_boot_device_data_full(
            BootHwDevicePath::SataAhci {
                pci_chain: [(0x1F, 2), (0, 0)],
                pci_len: 1,
                sata_port: 0,
            },
            1,
            40,
            409_600,
            &guid,
            DEFAULT_EFI_BOOT_PATH,
            &mut full_dp,
        )
        .unwrap();
        assert_eq!(fn_ahci, 12 + 6 + 10 + 94);
        assert_eq!(&full_dp[0..4], &[0x02, 0x01, 12, 0]); // ACPI PNP0A03
        assert_eq!(&full_dp[12..18], &[0x01, 0x01, 6, 0, 2, 0x1F]); // Pci(0x1F, 0x2)
        assert_eq!(
            &full_dp[18..28],
            &[0x03, 0x12, 10, 0, 0, 0, 0xFF, 0xFF, 0, 0]
        ); // Sata(0, 0xFFFF, 0)
        assert_eq!(&full_dp[28..32], &[0x04, 0x01, 42, 0]); // HD

        // Vollständiger A1502-NVMe-Device-Path: Acpi(12) + 2*Pci(12) + NVMe(16) + 94 = 134 B
        let fn_nvme = encode_efi_boot_device_data_full(
            BootHwDevicePath::NvmePcie {
                pci_chain: [(0x1C, 4), (0, 0)],
                pci_len: 2,
                nsid: 1,
            },
            1,
            40,
            409_600,
            &guid,
            DEFAULT_EFI_BOOT_PATH,
            &mut full_dp,
        )
        .unwrap();
        assert_eq!(fn_nvme, 12 + 12 + 16 + 94);
        assert_eq!(
            &full_dp[24..40],
            &[0x03, 0x17, 16, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            unpack_boot_hw_loc(pack_boot_hw_loc(1, 0x00FA, 0)),
            (1, 0x00FA, 0)
        );
    }
}
