//! NVMe-1.0..1.4-Registerdefinitionen (`BAR0 Mem64`) und `DSTRD`-Helfer (`#![no_std]`).

/// NVMe Controller-Register-Offsets ab `BAR0`.
pub const NVME_CAP: u64 = 0x00; // 64-Bit
pub const NVME_VS: u64 = 0x08; // 32-Bit
pub const NVME_INTMS: u64 = 0x0C; // 32-Bit
pub const NVME_INTMC: u64 = 0x10; // 32-Bit
pub const NVME_CC: u64 = 0x14; // 32-Bit
pub const NVME_CSTS: u64 = 0x1C; // 32-Bit
pub const NVME_AQA: u64 = 0x24; // 32-Bit
pub const NVME_ASQ: u64 = 0x28; // 64-Bit
pub const NVME_ACQ: u64 = 0x30; // 64-Bit

/// `CC`-Bits.
pub const CC_EN: u32 = 1 << 0;
pub const CC_IOSQES_64B: u32 = 6 << 16; // 2^6 = 64 Bytes
pub const CC_IOCQES_16B: u32 = 4 << 20; // 2^4 = 16 Bytes

/// `CSTS`-Bits.
pub const CSTS_RDY: u32 = 1 << 0;
pub const CSTS_CFS: u32 = 1 << 1;

/// Maximale interne Transfergröße pro Kommando (`64 KiB` Bounce-Fenster).
pub const MAX_NVME_BOUNCE_BYTES: usize = 64 * 1024;

/// Berechnet den Byte-Offset der Submission-Queue-Tail-Doorbell für `qid` & `CAP.DSTRD`.
#[inline]
pub const fn doorbell_sq_tail_offset(qid: u16, dstrd: u8) -> usize {
    0x1000 + ((qid as usize) * 2) * (4usize << (dstrd & 0x0F))
}

/// Berechnet den Byte-Offset der Completion-Queue-Head-Doorbell für `qid` & `CAP.DSTRD`.
#[inline]
pub const fn doorbell_cq_head_offset(qid: u16, dstrd: u8) -> usize {
    0x1000 + ((qid as usize) * 2 + 1) * (4usize << (dstrd & 0x0F))
}

/// Extrahiert `CAP.DSTRD` (`Bits 35:32`).
#[inline]
pub const fn decode_cap_dstrd(cap: u64) -> u8 {
    ((cap >> 32) & 0x0F) as u8
}

/// Extrahiert `CAP.MPSMIN` (`Bits 51:48`, Page Size = `2^(12 + mpsmin)`).
#[inline]
pub const fn decode_cap_mpsmin(cap: u64) -> u8 {
    ((cap >> 48) & 0x0F) as u8
}

/// Berechnet das Enable-/Disable-Timeout aus `CAP.TO` (`Bits 31:24`, in `500-ms`-Einheiten).
#[inline]
pub const fn decode_cap_timeout_ms(cap: u64) -> u64 {
    let raw = (cap >> 24) & 0xFF;
    let clamped = if raw < 4 { 4 } else { raw };
    clamped * 500
}

/// Berechnet die zulässige maximale Transfergröße in Bytes aus `IDENTIFY.MDTS`.
#[inline]
pub const fn decode_mdts_max_bytes(mdts: u8, mps_shift: u8) -> usize {
    if mdts == 0 {
        return MAX_NVME_BOUNCE_BYTES;
    }
    let exp = (mdts as u32).saturating_add(mps_shift as u32);
    if exp >= 20 {
        MAX_NVME_BOUNCE_BYTES
    } else {
        let b = 1usize << exp;
        if b > MAX_NVME_BOUNCE_BYTES {
            MAX_NVME_BOUNCE_BYTES
        } else {
            b
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_doorbell_offsets_for_dstrd_0_1_2() {
        assert_eq!(doorbell_sq_tail_offset(0, 0), 0x1000);
        assert_eq!(doorbell_cq_head_offset(0, 0), 0x1004);
        assert_eq!(doorbell_sq_tail_offset(1, 0), 0x1008);
        assert_eq!(doorbell_cq_head_offset(1, 0), 0x100C);

        assert_eq!(doorbell_sq_tail_offset(1, 1), 0x1010);
        assert_eq!(doorbell_cq_head_offset(1, 1), 0x1018);

        assert_eq!(doorbell_sq_tail_offset(1, 2), 0x1020);
        assert_eq!(doorbell_cq_head_offset(1, 2), 0x1030);

        assert_eq!(decode_cap_timeout_ms(0), 2_000);
        assert_eq!(decode_cap_timeout_ms(10u64 << 24), 5_000);
        assert_eq!(decode_mdts_max_bytes(0, 12), 64 * 1024);
        assert_eq!(decode_mdts_max_bytes(3, 12), 32 * 1024);
        assert_eq!(decode_mdts_max_bytes(8, 12), 64 * 1024);
    }
}
