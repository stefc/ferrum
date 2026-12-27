//! AHCI-Hardware-Deskriptoren (`Command Header`, `FIS`, `PRDT`) & `IDENTIFY`-Parser.

use crate::block::BlockDeviceInfo;

/// ATA-Kommandos (Single-Slot LBA48 DMA, bewusst ohne NCQ).
pub const ATA_CMD_READ_DMA_EXT: u8 = 0x25;
pub const ATA_CMD_WRITE_DMA_EXT: u8 = 0x35;
pub const ATA_CMD_FLUSH_CACHE_EXT: u8 = 0xEA;
pub const ATA_CMD_IDENTIFY: u8 = 0xEC;

/// FIS-Typ: Register Host-to-Device (`0x27`).
pub const FIS_TYPE_REG_H2D: u8 = 0x27;

/// `HbaCmdHeader` (`32 Bytes`, AHCI 1.3.1 §4.2.2).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct HbaCmdHeader {
    /// Bits `4:0` = CFL (Dwords), Bit `6` = Write, Bits `31:16` = PRDTL.
    pub flags_cfl_prdtl: u32,
    pub prdbc: u32,
    pub ctba: u32,
    pub ctbau: u32,
    pub rsvd: [u32; 4],
}

const _: () = assert!(core::mem::size_of::<HbaCmdHeader>() == 32);

/// `FisRegH2D` (`20 Bytes`, SATA §10.3.4).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FisRegH2D {
    pub fis_type: u8,
    pub pm_c: u8,
    pub command: u8,
    pub feature_lo: u8,
    pub lba0: u8,
    pub lba1: u8,
    pub lba2: u8,
    pub device: u8,
    pub lba3: u8,
    pub lba4: u8,
    pub lba5: u8,
    pub feature_hi: u8,
    pub count_lo: u8,
    pub count_hi: u8,
    pub icc: u8,
    pub control: u8,
    pub rsvd: [u8; 4],
}

const _: () = assert!(core::mem::size_of::<FisRegH2D>() == 20);

impl FisRegH2D {
    /// Erzeugt einen `Register H2D`-Command-FIS für `LBA48`-Zugriffe (`Device = 0x40`).
    pub const fn lba48(command: u8, lba: u64, count: u16) -> Self {
        Self {
            fis_type: FIS_TYPE_REG_H2D,
            pm_c: 0x80, // C=1 (Command)
            command,
            feature_lo: 0,
            lba0: (lba & 0xFF) as u8,
            lba1: ((lba >> 8) & 0xFF) as u8,
            lba2: ((lba >> 16) & 0xFF) as u8,
            device: 0x40, // LBA mode
            lba3: ((lba >> 24) & 0xFF) as u8,
            lba4: ((lba >> 32) & 0xFF) as u8,
            lba5: ((lba >> 40) & 0xFF) as u8,
            feature_hi: 0,
            count_lo: (count & 0xFF) as u8,
            count_hi: ((count >> 8) & 0xFF) as u8,
            icc: 0,
            control: 0,
            rsvd: [0; 4],
        }
    }

    /// Erzeugt einen `Register H2D`-Command-FIS ohne LBA (z. B. `IDENTIFY` / `FLUSH CACHE EXT`).
    pub const fn simple(command: u8) -> Self {
        Self {
            fis_type: FIS_TYPE_REG_H2D,
            pm_c: 0x80,
            command,
            feature_lo: 0,
            lba0: 0,
            lba1: 0,
            lba2: 0,
            device: 0x00,
            lba3: 0,
            lba4: 0,
            lba5: 0,
            feature_hi: 0,
            count_lo: 0,
            count_hi: 0,
            icc: 0,
            control: 0,
            rsvd: [0; 4],
        }
    }
}

/// `HbaPrdtEntry` (`16 Bytes`, AHCI 1.3.1 §4.2.3.3).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct HbaPrdtEntry {
    pub dba: u32,
    pub dbau: u32,
    pub rsvd: u32,
    /// Bits `21:0` = `(byte_count - 1)`, Bit `31` = Interrupt on Completion.
    pub dbc_i: u32,
}

const _: () = assert!(core::mem::size_of::<HbaPrdtEntry>() == 16);

impl HbaPrdtEntry {
    /// Baut einen `PRDT`-Eintrag mit voller 64-Bit-Adresse (`CAP.S64A`).
    pub const fn new(phys: u64, byte_len: u32, interrupt: bool) -> Self {
        let dbc = byte_len.saturating_sub(1) & 0x003F_FFFF;
        Self {
            dba: phys as u32,
            dbau: (phys >> 32) as u32,
            rsvd: 0,
            dbc_i: if interrupt { dbc | (1 << 31) } else { dbc },
        }
    }
}

/// Aus `IDENTIFY DEVICE (0xEC)` extrahierte Laufwerksdaten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtaIdentifyInfo {
    pub total_blocks: u64,
    pub logical_block_size: u32,
    pub physical_block_size: u32,
    pub model: [u8; 40],
    pub model_len: u8,
    pub serial: [u8; 20],
    pub serial_len: u8,
}

fn decode_ata_string<const N: usize>(words: &[u16], dst: &mut [u8; N]) -> u8 {
    let mut tmp = [0u8; 40];
    let mut pos = 0usize;
    for &w in words {
        if pos + 2 > tmp.len() || pos + 2 > N {
            break;
        }
        tmp[pos] = (w >> 8) as u8;
        tmp[pos + 1] = (w & 0xFF) as u8;
        pos += 2;
    }
    BlockDeviceInfo::copy_trimmed_ascii(&tmp[..pos], dst)
}

/// Parst einen 512-Byte-`IDENTIFY DEVICE`-Block (`256 × u16`).
pub fn parse_ata_identify(words: &[u16; 256]) -> AtaIdentifyInfo {
    let mut serial = [0u8; 20];
    let serial_len = decode_ata_string(&words[10..20], &mut serial);
    let mut model = [0u8; 40];
    let model_len = decode_ata_string(&words[27..47], &mut model);

    let lba48_supported = (words[83] & (1 << 10)) != 0;
    let total_blocks = if lba48_supported {
        (words[100] as u64)
            | ((words[101] as u64) << 16)
            | ((words[102] as u64) << 32)
            | ((words[103] as u64) << 48)
    } else {
        (words[60] as u64) | ((words[61] as u64) << 16)
    };

    let w106 = words[106];
    let (logical_block_size, physical_block_size) = if (w106 & 0xC000) == 0x4000 {
        let logical = if (w106 & (1 << 12)) != 0 {
            let lw = (words[117] as u32) | ((words[118] as u32) << 16);
            lw.saturating_mul(2)
        } else {
            512
        };
        let logical_clean: u32 = if logical == 4096 { 4096 } else { 512 };
        let phys = if (w106 & (1 << 13)) != 0 {
            let shift = (w106 & 0x0F) as u32;
            logical_clean.saturating_mul(1u32 << shift.min(4))
        } else {
            logical_clean
        };
        (logical_clean, if phys >= 4096 { 4096 } else { 512 })
    } else {
        (512, 512)
    };

    AtaIdentifyInfo {
        total_blocks,
        logical_block_size,
        physical_block_size,
        model,
        model_len,
        serial,
        serial_len,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_sizes_and_lba48_fis_encoding() {
        let fis = FisRegH2D::lba48(ATA_CMD_READ_DMA_EXT, 0x0001_2345_6789, 128);
        assert_eq!(fis.fis_type, 0x27);
        assert_eq!(fis.pm_c, 0x80);
        assert_eq!(fis.command, ATA_CMD_READ_DMA_EXT);
        assert_eq!(fis.device, 0x40);
        assert_eq!(fis.lba0, 0x89);
        assert_eq!(fis.lba1, 0x67);
        assert_eq!(fis.lba2, 0x45);
        assert_eq!(fis.lba3, 0x23);
        assert_eq!(fis.lba4, 0x01);
        assert_eq!(fis.lba5, 0x00);
        assert_eq!(fis.count_lo, 128);
        assert_eq!(fis.count_hi, 0);

        let prdt = HbaPrdtEntry::new(0x0000_0001_2345_6000, 4096, true);
        assert_eq!(prdt.dba, 0x2345_6000);
        assert_eq!(prdt.dbau, 0x0000_0001);
        assert_eq!(prdt.dbc_i, 4095 | (1 << 31));
    }

    #[test]
    fn parses_ata_identify_byte_swapped_strings_and_4kn_sector_size() {
        let mut w = [0u16; 256];
        let model_ascii = b"Samsung SSD 860 EVO                     ";
        for i in 0..20 {
            w[27 + i] = ((model_ascii[i * 2] as u16) << 8) | (model_ascii[i * 2 + 1] as u16);
        }
        w[83] = 1 << 10; // LBA48
        w[100] = 0x5678;
        w[101] = 0x1234;
        w[102] = 0x0002;
        w[106] = 0x4000 | (1 << 12); // Logical sector size valid & > 256 words
        w[117] = 2048; // 2048 words * 2 = 4096 B

        let info = parse_ata_identify(&w);
        assert_eq!(
            core::str::from_utf8(&info.model[..info.model_len as usize]).unwrap(),
            "Samsung SSD 860 EVO"
        );
        assert_eq!(info.total_blocks, 0x0000_0002_1234_5678);
        assert_eq!(info.logical_block_size, 4096);
        assert_eq!(info.physical_block_size, 4096);
    }
}
