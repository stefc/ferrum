//! AHCI-1.3.1-Registerdefinitionen und reine `RW1C`-Masken-Builder (`#![no_std]`).
//!
//! Alle Status-Löschvorgänge auf `GHC.IS`, `PxIS` und `PxSERR` erfolgen strikt über
//! reine `const fn`-Maskenfunktionen (niemals rohes `read | bit`).

/// HBA-Globalregister (Offsets ab `ABAR = BAR5`).
pub const HBA_CAP: u64 = 0x00;
pub const HBA_GHC: u64 = 0x04;
pub const HBA_IS: u64 = 0x08;
pub const HBA_PI: u64 = 0x0C;
pub const HBA_VS: u64 = 0x10;
pub const HBA_CAP2: u64 = 0x24;
pub const HBA_BOHC: u64 = 0x28;

/// `HBA_CAP`-Bits.
pub const CAP_S64A: u32 = 1 << 31;

/// `HBA_GHC`-Bits.
pub const GHC_HR: u32 = 1 << 0;
pub const GHC_IE: u32 = 1 << 1;
pub const GHC_AE: u32 = 1 << 31;

/// `HBA_CAP2`-Bits.
pub const CAP2_BOH: u32 = 1 << 0;

/// `HBA_BOHC`-Bits (BIOS/OS Handoff Control).
pub const BOHC_BOS: u32 = 1 << 0;
pub const BOHC_OOS: u32 = 1 << 1;
pub const BOHC_BB: u32 = 1 << 4;

/// Port-Register-Offsets ab `port_base(port) = 0x100 + port * 0x80`.
pub const PX_CLB: u64 = 0x00;
pub const PX_CLBU: u64 = 0x04;
pub const PX_FB: u64 = 0x08;
pub const PX_FBU: u64 = 0x0C;
pub const PX_IS: u64 = 0x10;
pub const PX_IE: u64 = 0x14;
pub const PX_CMD: u64 = 0x18;
pub const PX_TFD: u64 = 0x20;
pub const PX_SIG: u64 = 0x24;
pub const PX_SSTS: u64 = 0x28;
pub const PX_SERR: u64 = 0x30;
pub const PX_CI: u64 = 0x38;

/// `PxCMD`-Bits.
pub const PX_CMD_ST: u32 = 1 << 0;
pub const PX_CMD_FRE: u32 = 1 << 4;
pub const PX_CMD_FR: u32 = 1 << 14;
pub const PX_CMD_CR: u32 = 1 << 15;

/// `PxTFD`-Status-Bits.
pub const PX_TFD_ERR: u32 = 1 << 0;
pub const PX_TFD_DRQ: u32 = 1 << 3;
pub const PX_TFD_BSY: u32 = 1 << 7;

/// `PxIS`-Bits (definierte `RW1C`-Bits; reservierte Bits bleiben `0`).
pub const PX_IS_DHRS: u32 = 1 << 0;
pub const PX_IS_PSS: u32 = 1 << 1;
pub const PX_IS_DSS: u32 = 1 << 2;
pub const PX_IS_SDBS: u32 = 1 << 3;
pub const PX_IS_TFES: u32 = 1 << 30;
pub const PX_IS_RW1C_MASK: u32 = 0xFDC0_00FF;

/// `PxSERR`-Maske für alle definierten `RW1C`-ERR/DIAG-Bits.
pub const PX_SERR_RW1C_ALL: u32 = 0x07FF_0F03;

/// `PxSIG`-Signaturen.
pub const SATA_SIG_ATA: u32 = 0x0000_0101;
pub const SATA_SIG_ATAPI: u32 = 0xEB14_0101;
pub const SATA_SIG_SEMB: u32 = 0xC33C_0101;
pub const SATA_SIG_PM: u32 = 0x9669_0101;

/// `PxSSTS`-Masken (`DET == 3` Device Present & Phy Comm, `IPM == 1` Active).
pub const SSTS_DET_PRESENT: u32 = 0x03;
pub const SSTS_IPM_ACTIVE: u32 = 0x01;

/// Berechnet die MMIO-Basisadresse eines AHCI-Ports (`0..32`).
#[inline]
pub const fn port_base(abar: u64, port: u8) -> u64 {
    abar + 0x100 + (port as u64) * 0x80
}

/// Aktiviert `GHC.AE` (`Bit 31`), stellt aber sicher, dass `GHC.HR` (`Bit 0`) niemals gesetzt wird.
#[inline]
pub const fn build_ghc_enable_ahci(cur_ghc: u32) -> u32 {
    (cur_ghc | GHC_AE) & !GHC_HR
}

/// Erzeugt die `RW1C`-Quittungsmaske für einen einzelnen Port in `GHC.IS`.
#[inline]
pub const fn build_ghc_port_irq_ack(port: u8) -> u32 {
    if port < 32 {
        1u32 << port
    } else {
        0
    }
}

/// Maskiert gelesene `PxIS`-Bits für einen sicheren `RW1C`-Clear (`RsvdZ = 0`).
#[inline]
pub const fn build_pxis_clear_mask(observed_pxis: u32) -> u32 {
    observed_pxis & PX_IS_RW1C_MASK
}

/// Liefert die vollständige `RW1C`-Maske zum Löschen von `PxSERR`.
#[inline]
pub const fn build_pxserr_clear_all() -> u32 {
    PX_SERR_RW1C_ALL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rw1c_builders_never_set_ghc_hr_or_reserved_bits() {
        assert_eq!(build_ghc_enable_ahci(GHC_HR), GHC_AE);
        assert_eq!(build_ghc_enable_ahci(GHC_IE), GHC_AE | GHC_IE);
        assert_eq!(build_ghc_port_irq_ack(0), 1);
        assert_eq!(build_ghc_port_irq_ack(5), 1 << 5);
        assert_eq!(build_ghc_port_irq_ack(32), 0);
        assert_eq!(build_pxis_clear_mask(0xFFFF_FFFF), PX_IS_RW1C_MASK);
        assert_eq!(build_pxis_clear_mask(0x0000_0F00), 0);
        assert_eq!(build_pxserr_clear_all(), 0x07FF_0F03);
    }
}
