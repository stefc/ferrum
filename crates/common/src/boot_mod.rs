//! ABI-stabile Boot-Modul-Tabelle für vor `ExitBootServices()` aus `\EFI\FERRUM\DRV\*.elf`
//! vorgeladene, Ed25519-signierte Ring-3-Treiber-ELFs (`BootInfo` ABI v8, M12 Phase 1).
//!
//! Löst das Microkernel-Boot-Henne-Ei-Problem ohne USB-/Storage-/FS-Treibercode im Bootloader:
//! `ferrum-boot` lädt alle Treiber-ELFs rein über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` in einen
//! zusammenhängenden `EfiLoaderData`-Block `< 4 GiB`. Der Kernel verifiziert sie beim Start in
//! den `VerifiedElfCache` und gibt den physischen Block anschließend über `mm::reclaim` frei.

/// Magische Signatur für [`BootModuleTableHeader`] (`"FMOD"` in Little-Endian).
pub const BOOT_MODULE_MAGIC: u32 = 0x444F_4D46;

/// Aktuelle Formatversion der [`BootModuleTableHeader`].
pub const BOOT_MODULE_VERSION: u16 = 2;

/// Maximale Anzahl vorab geladener Boot-Module in einer Tabelle.
pub const MAX_BOOT_MODULES: usize = 16;

/// Flag-Bit für einen Ring-3-Hardware-/System-Treiber (`EFI/FERRUM/DRV/*.elf`).
pub const BOOT_MOD_FLAG_DRIVER: u32 = 1 << 0;

/// Flag-Bit für eine vorab geladene `FGF v1.0`-Font-Datei (`EFI/FERRUM/FONTS/*.fgf`).
pub const BOOT_MOD_FLAG_FONT: u32 = 1 << 1;

/// Kopfeintrag der Boot-Modul-Tabelle am Beginn von `BootInfo::boot_modules_addr` (`40 B`).
///
/// Unmittelbar dahinter folgen `count` Einträge vom Typ [`BootModuleDesc`].
/// Transportiert zusätzlich die vom UEFI-Bootloader ermittelte GPT-`UniquePartitionGUID` und
/// Start-LBA der tatsächlich gebooteten ESP, ohne `BootInfo` (`400 B`) zu verändern.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootModuleTableHeader {
    /// Magische Signatur ([`BOOT_MODULE_MAGIC`]).
    pub magic: u32,
    /// Tabellen-Version ([`BOOT_MODULE_VERSION`]).
    pub version: u16,
    /// Anzahl gültiger [`BootModuleDesc`]-Einträge (`<= MAX_BOOT_MODULES`).
    pub count: u16,
    /// Gesamtgröße des zusammenhängenden `EfiLoaderData`-Blocks (Tabelle + Modul-Bytes) in Bytes.
    pub total_bytes: u64,
    /// GPT-`UniquePartitionGUID` (Mixed-Endian wie im GPT-Header) der gebooteten ESP (`[0; 16]` = unbekannt).
    pub boot_part_guid: [u8; 16],
    /// GPT-Start-LBA der gebooteten ESP als Fallback-Hinweis (`0` = unbekannt).
    pub boot_part_start_lba: u64,
}

impl BootModuleTableHeader {
    /// Prüft Magic, Version und Eintragsgrenze.
    #[inline]
    pub const fn is_valid(&self) -> bool {
        self.magic == BOOT_MODULE_MAGIC
            && self.version == BOOT_MODULE_VERSION
            && (self.count as usize) <= MAX_BOOT_MODULES
            && self.total_bytes >= core::mem::size_of::<Self>() as u64
    }

    /// Liefert `true`, wenn eine nicht-leere GPT-`UniquePartitionGUID` gesetzt wurde.
    #[inline]
    pub const fn has_boot_part_guid(&self) -> bool {
        let g = &self.boot_part_guid;
        (g[0]
            | g[1]
            | g[2]
            | g[3]
            | g[4]
            | g[5]
            | g[6]
            | g[7]
            | g[8]
            | g[9]
            | g[10]
            | g[11]
            | g[12]
            | g[13]
            | g[14]
            | g[15])
            != 0
    }
}

/// Beschreibung eines einzelnen vorab geladenen Boot-Moduls (`40 B`, Cross-Bitness-stabil).
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootModuleDesc {
    /// Null-terminierter ASCII-Dateiname (z. B. `"usb-drv.elf"`).
    pub name: [u8; 24],
    /// Physische Startadresse der rohen ELF64-Bytes (`< 4 GiB`).
    pub data_phys: u64,
    /// Exakte Dateilänge in Bytes.
    pub data_len: u32,
    /// Metadaten-Flags (z. B. [`BOOT_MOD_FLAG_DRIVER`]).
    pub flags: u32,
}

impl BootModuleDesc {
    /// Erzeugt einen neuen [`BootModuleDesc`] aus ASCII-Namen, physischer Adresse und Länge.
    pub fn from_name(name: &str, data_phys: u64, data_len: u32, flags: u32) -> Self {
        let mut buf = [0u8; 24];
        let bytes = name.as_bytes();
        let n = bytes.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&bytes[..n]);
        Self {
            name: buf,
            data_phys,
            data_len,
            flags,
        }
    }

    /// Liefert den Dateinamen als `&str` (bis zum ersten Null-Byte).
    pub fn name_str(&self) -> &str {
        let len = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.name.len());
        core::str::from_utf8(&self.name[..len]).unwrap_or("")
    }
}

// Harte Compile-Time-Garantie für Cross-Bitness-Layout (`i686` & `x86_64`).
const _: () = {
    assert!(core::mem::size_of::<BootModuleTableHeader>() == 40);
    assert!(core::mem::align_of::<BootModuleTableHeader>() == 8);
    assert!(core::mem::offset_of!(BootModuleTableHeader, magic) == 0);
    assert!(core::mem::offset_of!(BootModuleTableHeader, version) == 4);
    assert!(core::mem::offset_of!(BootModuleTableHeader, count) == 6);
    assert!(core::mem::offset_of!(BootModuleTableHeader, total_bytes) == 8);
    assert!(core::mem::offset_of!(BootModuleTableHeader, boot_part_guid) == 16);
    assert!(core::mem::offset_of!(BootModuleTableHeader, boot_part_start_lba) == 32);

    assert!(core::mem::size_of::<BootModuleDesc>() == 40);
    assert!(core::mem::align_of::<BootModuleDesc>() == 8);
    assert!(core::mem::offset_of!(BootModuleDesc, name) == 0);
    assert!(core::mem::offset_of!(BootModuleDesc, data_phys) == 24);
    assert!(core::mem::offset_of!(BootModuleDesc, data_len) == 32);
    assert!(core::mem::offset_of!(BootModuleDesc, flags) == 36);
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BootInfo;

    #[test]
    fn font_and_driver_flags_preserve_400b_bootinfo_v8() {
        assert_eq!(BOOT_MOD_FLAG_DRIVER, 1 << 0);
        assert_eq!(BOOT_MOD_FLAG_FONT, 1 << 1);
        assert_eq!(BOOT_MOD_FLAG_DRIVER & BOOT_MOD_FLAG_FONT, 0);
        assert_eq!(BOOT_MODULE_VERSION, 2);

        assert_eq!(core::mem::size_of::<BootInfo>(), 400);
        assert_eq!(core::mem::offset_of!(BootInfo, boot_modules_addr), 368);
        assert_eq!(core::mem::offset_of!(BootInfo, boot_modules_bytes), 376);
        assert_eq!(core::mem::size_of::<BootModuleTableHeader>(), 40);
        assert_eq!(core::mem::size_of::<BootModuleDesc>(), 40);

        let drv = BootModuleDesc::from_name("usb-drv.elf", 0x1000_0000, 8192, BOOT_MOD_FLAG_DRIVER);
        let font =
            BootModuleDesc::from_name("jetbrains-mono.fgf", 0x1001_0000, 20576, BOOT_MOD_FLAG_FONT);
        assert_eq!(drv.name_str(), "usb-drv.elf");
        assert_eq!(drv.flags, BOOT_MOD_FLAG_DRIVER);
        assert_eq!(font.name_str(), "jetbrains-mono.fgf");
        assert_eq!(font.flags, BOOT_MOD_FLAG_FONT);

        let empty_hdr = BootModuleTableHeader {
            magic: BOOT_MODULE_MAGIC,
            version: BOOT_MODULE_VERSION,
            count: 0,
            total_bytes: 4096,
            boot_part_guid: [0; 16],
            boot_part_start_lba: 0,
        };
        assert!(empty_hdr.is_valid());
        assert!(!empty_hdr.has_boot_part_guid());

        let guid = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE,
            0xFF, 0x01,
        ];
        let hint_hdr = BootModuleTableHeader {
            magic: BOOT_MODULE_MAGIC,
            version: BOOT_MODULE_VERSION,
            count: 2,
            total_bytes: 8192,
            boot_part_guid: guid,
            boot_part_start_lba: 129_024,
        };
        assert!(hint_hdr.is_valid());
        assert!(hint_hdr.has_boot_part_guid());
        assert_eq!(hint_hdr.boot_part_start_lba, 129_024);
    }
}
