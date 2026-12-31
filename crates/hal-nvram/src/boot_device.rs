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

/// Kodiert einen UEFI-`EFI_DEVICE_PATH_PROTOCOL`-Blob bestehend aus:
/// 1. HardDrive Media Device Path Node (`0x04/0x01`, `42 B`, GPT-Format `0x02`, GUID-Sig `0x02`)
/// 2. FilePath Media Device Path Node (`0x04/0x04`, UTF-16LE + NUL)
/// 3. End of Hardware Device Path Node (`0x7F/0xFF`, `4 B`)
pub fn encode_efi_boot_device_data(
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
    let total = 42usize.checked_add(fp_node_len)?.checked_add(4)?;
    if out.len() < total {
        return None;
    }

    // 1. HardDrive Media Device Path Node (42 Bytes)
    out[0] = 0x04; // Media Device Path
    out[1] = 0x01; // Hard Drive
    out[2..4].copy_from_slice(&42u16.to_le_bytes());
    out[4..8].copy_from_slice(&part_number.to_le_bytes());
    out[8..16].copy_from_slice(&start_lba.to_le_bytes());
    out[16..24].copy_from_slice(&size_lba.to_le_bytes());
    out[24..40].copy_from_slice(part_unique_guid);
    out[40] = 0x02; // GPT Partition Format
    out[41] = 0x02; // GUID Signature Type

    // 2. FilePath Media Device Path Node
    let mut pos = 42usize;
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
    }
}
