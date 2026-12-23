//! Hardware-Erkennung für den UEFI-Bootloader (CPU via CPUID, Modell & RAM via SMBIOS).
//!
//! Bewusst `no_std` und ohne Heap-Allokation, damit die Ausgabe auf echten
//! MacBooks (z. B. A1278, A1425, A1502) bereits in Milestone M1 zuverlässig läuft.

use ferrum_common::HardwareTarget;

use crate::uefi::{ConfigurationTable, SMBIOS3_TABLE_GUID, SMBIOS_TABLE_GUID};

/// Fester ASCII-Puffer ohne Heap-Allokation.
#[derive(Clone, Copy)]
pub struct FixedStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FixedStr<N> {
    pub const fn empty() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
        }
    }

    pub fn set_trimmed_ascii(&mut self, bytes: &[u8]) {
        let mut start = 0;
        let mut end = bytes.len();
        while start < end && matches!(bytes[start], b' ' | b'\t' | b'\0') {
            start += 1;
        }
        while end > start && matches!(bytes[end - 1], b' ' | b'\t' | b'\0') {
            end -= 1;
        }
        let copy_len = (end - start).min(N);
        for i in 0..copy_len {
            let b = bytes[start + i];
            self.buf[i] = if (0x20..=0x7E).contains(&b) { b } else { b'?' };
        }
        self.len = copy_len;
    }

    pub fn as_str(&self) -> &str {
        // SAFETY: `self.buf[..self.len]` enthält ausschließlich ASCII-Bytes (0x20..=0x7E).
        unsafe { core::str::from_utf8_unchecked(&self.buf[..self.len]) }
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// CPU-Informationen aus `CPUID`.
pub struct CpuInfo {
    pub vendor: FixedStr<12>,
    pub brand: FixedStr<48>,
}

/// Prüft per `CPUID.80000001H:EDX[29]`, ob die CPU den 64-Bit Long Mode unterstützt
/// (schützt z. B. das 32-Bit-Core-Duo `MacBook1,1`).
pub fn cpu_supports_long_mode() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        true
    }
    #[cfg(target_arch = "x86")]
    {
        use core::arch::x86::__cpuid;
        let ext = __cpuid(0x8000_0000);
        if ext.eax >= 0x8000_0001 {
            (__cpuid(0x8000_0001).edx & (1 << 29)) != 0
        } else {
            false
        }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

/// Prüft per `CPUID.01H:ECX`, ob die CPU sowohl `XSAVE` (Bit 26) als auch `AVX` (Bit 28) unterstützt.
pub fn cpu_supports_avx() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86_64")]
        let res = core::arch::x86_64::__cpuid(1);
        #[cfg(target_arch = "x86")]
        let res = core::arch::x86::__cpuid(1);
        (res.ecx & ((1 << 26) | (1 << 28))) == ((1 << 26) | (1 << 28))
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

/// Liest CPU-Vendor und (falls vorhanden) den vollständigen Brand-String per `CPUID`.
pub fn read_cpu_info() -> CpuInfo {
    let mut vendor = FixedStr::empty();
    let mut brand = FixedStr::empty();

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        use core::arch::x86::__cpuid;
        #[cfg(target_arch = "x86_64")]
        use core::arch::x86_64::__cpuid;

        let basic = __cpuid(0);
        let mut vendor_bytes = [0u8; 12];
        vendor_bytes[0..4].copy_from_slice(&basic.ebx.to_le_bytes());
        vendor_bytes[4..8].copy_from_slice(&basic.edx.to_le_bytes());
        vendor_bytes[8..12].copy_from_slice(&basic.ecx.to_le_bytes());
        vendor.set_trimmed_ascii(&vendor_bytes);

        let ext = __cpuid(0x8000_0000);
        if ext.eax >= 0x8000_0004 {
            let mut brand_bytes = [0u8; 48];
            for (idx, leaf) in [0x8000_0002u32, 0x8000_0003, 0x8000_0004]
                .into_iter()
                .enumerate()
            {
                let res = __cpuid(leaf);
                let base = idx * 16;
                brand_bytes[base..base + 4].copy_from_slice(&res.eax.to_le_bytes());
                brand_bytes[base + 4..base + 8].copy_from_slice(&res.ebx.to_le_bytes());
                brand_bytes[base + 8..base + 12].copy_from_slice(&res.ecx.to_le_bytes());
                brand_bytes[base + 12..base + 16].copy_from_slice(&res.edx.to_le_bytes());
            }
            brand.set_trimmed_ascii(&brand_bytes);
        }
    }

    CpuInfo { vendor, brand }
}

/// Ausgewählte SMBIOS-Angaben (System-, Board- und Speichermodule).
pub struct SmbiosInfo {
    pub version_major: u8,
    pub version_minor: u8,
    pub manufacturer: FixedStr<64>,
    pub product_name: FixedStr<64>,
    pub board_product: FixedStr<64>,
    pub total_ram_mib: u64,
}

/// Sucht die SMBIOS-Tabelle (bevorzugt 3.x, Fallback 2.x) in der
/// UEFI-Konfigurationstabelle und liest Modell, Hersteller, Board-ID und RAM aus.
///
/// # Safety
/// `config_table` muss null oder ein gültiges Array mit `entry_count` Einträgen
/// aus dem aktiven `EFI_SYSTEM_TABLE` (vor `ExitBootServices`) sein.
pub unsafe fn read_smbios_info(
    config_table: *mut ConfigurationTable,
    entry_count: usize,
) -> Option<SmbiosInfo> {
    if config_table.is_null() || entry_count == 0 {
        return None;
    }

    // SAFETY: Aufrufer garantiert gültiges `ConfigurationTable`-Array.
    let entries = unsafe { core::slice::from_raw_parts(config_table, entry_count) };

    let mut smbios3_ptr: *const u8 = core::ptr::null();
    let mut smbios2_ptr: *const u8 = core::ptr::null();

    for entry in entries {
        if entry.vendor_guid == SMBIOS3_TABLE_GUID && !entry.vendor_table.is_null() {
            smbios3_ptr = entry.vendor_table as *const u8;
        } else if entry.vendor_guid == SMBIOS_TABLE_GUID && !entry.vendor_table.is_null() {
            smbios2_ptr = entry.vendor_table as *const u8;
        }
    }

    if !smbios3_ptr.is_null() {
        // SAFETY: Firmware zeigt laut `SMBIOS3_TABLE_GUID` auf einen SMBIOS-3.x-Entry-Point.
        if let Some(info) = unsafe { parse_smbios3(smbios3_ptr) } {
            return Some(info);
        }
    }

    if !smbios2_ptr.is_null() {
        // SAFETY: Firmware zeigt laut `SMBIOS_TABLE_GUID` auf einen SMBIOS-2.x-Entry-Point.
        return unsafe { parse_smbios2(smbios2_ptr) };
    }

    None
}

unsafe fn parse_smbios3(eps: *const u8) -> Option<SmbiosInfo> {
    // SAFETY: SMBIOS-3.x-Entry-Point ist mindestens 24 Bytes groß.
    let header = unsafe { core::slice::from_raw_parts(eps, 24) };
    if &header[0..5] != b"_SM3_" {
        return None;
    }
    let major = header[7];
    let minor = header[8];
    let max_len = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
    let table_addr = u64::from_le_bytes([
        header[16], header[17], header[18], header[19], header[20], header[21], header[22],
        header[23],
    ]);
    if table_addr == 0 || max_len == 0 {
        return None;
    }

    // SAFETY: SMBIOS-Strukturtabellenadresse und -Maximallänge stammen aus dem Entry Point.
    let table = unsafe { core::slice::from_raw_parts(table_addr as *const u8, max_len) };
    Some(parse_smbios_table(table, major, minor))
}

unsafe fn parse_smbios2(eps: *const u8) -> Option<SmbiosInfo> {
    // SAFETY: SMBIOS-2.x-Entry-Point ist mindestens 31 Bytes groß.
    let header = unsafe { core::slice::from_raw_parts(eps, 31) };
    if &header[0..4] != b"_SM_" {
        return None;
    }
    let major = header[6];
    let minor = header[7];
    let table_len = u16::from_le_bytes([header[22], header[23]]) as usize;
    let table_addr = u32::from_le_bytes([header[24], header[25], header[26], header[27]]) as u64;
    if table_addr == 0 || table_len == 0 {
        return None;
    }

    // SAFETY: SMBIOS-Strukturtabellenadresse und -Länge stammen aus dem Entry Point.
    let table = unsafe { core::slice::from_raw_parts(table_addr as *const u8, table_len) };
    Some(parse_smbios_table(table, major, minor))
}

fn parse_smbios_table(table: &[u8], version_major: u8, version_minor: u8) -> SmbiosInfo {
    let mut info = SmbiosInfo {
        version_major,
        version_minor,
        manufacturer: FixedStr::empty(),
        product_name: FixedStr::empty(),
        board_product: FixedStr::empty(),
        total_ram_mib: 0,
    };

    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let s_type = table[pos];
        let s_len = table[pos + 1] as usize;
        if s_len < 4 || pos + s_len > table.len() {
            break;
        }

        let formatted = &table[pos..pos + s_len];
        let strings_start = pos + s_len;

        // Ende des String-Bereichs finden (`0x00 0x00` als Abschluss).
        let mut cursor = strings_start;
        while cursor + 1 < table.len() {
            if table[cursor] == 0 && table[cursor + 1] == 0 {
                break;
            }
            cursor += 1;
        }
        if cursor + 1 >= table.len() {
            break;
        }
        let strings = &table[strings_start..cursor];

        match s_type {
            // Type 1: System Information (Manufacturer = 0x04, Product Name = 0x05)
            1 => {
                if s_len > 4 {
                    info.manufacturer
                        .set_trimmed_ascii(smbios_string(strings, formatted[4]));
                }
                if s_len > 5 {
                    info.product_name
                        .set_trimmed_ascii(smbios_string(strings, formatted[5]));
                }
            }
            // Type 2: Baseboard Information (Product = 0x05, bei Apple die Board-ID)
            2 => {
                if s_len > 5 {
                    info.board_product
                        .set_trimmed_ascii(smbios_string(strings, formatted[5]));
                }
            }
            // Type 17: Memory Device (Size = 0x0C, Extended Size = 0x1C)
            17 => {
                if s_len >= 14 {
                    let raw_size = u16::from_le_bytes([formatted[12], formatted[13]]);
                    if raw_size == 0x7FFF && s_len >= 32 {
                        let ext_mib = u32::from_le_bytes([
                            formatted[28],
                            formatted[29],
                            formatted[30],
                            formatted[31],
                        ]) & 0x7FFF_FFFF;
                        info.total_ram_mib = info.total_ram_mib.saturating_add(ext_mib as u64);
                    } else if raw_size != 0 && raw_size != 0xFFFF {
                        let mib = if (raw_size & 0x8000) != 0 {
                            // Bit 15 gesetzt: Größe in KiB.
                            ((raw_size & 0x7FFF) as u64) / 1024
                        } else {
                            (raw_size & 0x7FFF) as u64
                        };
                        info.total_ram_mib = info.total_ram_mib.saturating_add(mib);
                    }
                }
            }
            // Type 127: End-of-Table
            127 => break,
            _ => {}
        }

        pos = cursor + 2;
    }

    info
}

fn smbios_string(strings: &[u8], index: u8) -> &[u8] {
    if index == 0 {
        return b"";
    }
    let mut current = 1u8;
    let mut start = 0usize;
    while start <= strings.len() {
        let mut end = start;
        while end < strings.len() && strings[end] != 0 {
            end += 1;
        }
        if current == index {
            return &strings[start..end];
        }
        if end >= strings.len() {
            break;
        }
        current = current.saturating_add(1);
        start = end + 1;
    }
    b""
}

/// Bestimmt das [`HardwareTarget`] anhand des SMBIOS-Produktnamens und der CPU-ISA.
///
/// Bei fehlendem AVX (z. B. `MacBook5,2` oder QEMU `-cpu core2duo`) wird sicher auf
/// [`HardwareTarget::A1181`] (`kernel.a1181`, Core 2 Duo SSE2/SSSE3) zurückgefallen;
/// sonst auf [`HardwareTarget::A1278`] (AVX 1.0 + Intel HDA).
pub fn detect_hardware_target(smbios: Option<&SmbiosInfo>) -> HardwareTarget {
    let fallback = if cpu_supports_avx() {
        HardwareTarget::A1278
    } else {
        HardwareTarget::A1181
    };
    let Some(info) = smbios else {
        return fallback;
    };
    match info.product_name.as_str() {
        "MacBook1,1" | "MacBook2,1" | "MacBook3,1" | "MacBook4,1" | "MacBook5,2" => {
            HardwareTarget::A1181
        }
        "MacBookPro8,1" | "MacBookPro9,2" => HardwareTarget::A1278,
        "MacBookPro10,2" => HardwareTarget::A1425,
        "MacBookPro11,1" | "MacBookPro12,1" => HardwareTarget::A1502,
        "MacBookPro14,1" | "MacBookPro14,2" => HardwareTarget::A1708,
        _ => fallback,
    }
}

/// Liefert den Dateinamen des modellspezifischen Kernel-Images im ESP-Dateisystem.
pub fn kernel_filename(target: HardwareTarget) -> &'static str {
    match target {
        HardwareTarget::A1278 => "kernel.a1278",
        HardwareTarget::A1425 => "kernel.a1425",
        HardwareTarget::A1502 => "kernel.a1502",
        HardwareTarget::A1708 => "kernel.a1708",
        HardwareTarget::A1181 => "kernel.a1181",
    }
}
