//! Reiner `#![no_std]`-SCSI-Block-Befehlscodec (`0` `unsafe`) für USB-BOT (`08:06:50`).

/// `TEST UNIT READY` (6 Bytes).
pub const fn cdb_test_unit_ready() -> [u8; 6] {
    [0x00, 0, 0, 0, 0, 0]
}

/// `REQUEST SENSE` (6 Bytes).
pub const fn cdb_request_sense(alloc_len: u8) -> [u8; 6] {
    [0x03, 0, 0, 0, alloc_len, 0]
}

/// `INQUIRY` (6 Bytes).
pub const fn cdb_inquiry(alloc_len: u8) -> [u8; 6] {
    [0x12, 0, 0, 0, alloc_len, 0]
}

/// `READ CAPACITY (10)` (10 Bytes).
pub const fn cdb_read_capacity10() -> [u8; 10] {
    [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

/// `READ CAPACITY (16)` (`SERVICE ACTION IN (16)`, Service Action `0x10`).
pub const fn cdb_read_capacity16(alloc_len: u32) -> [u8; 16] {
    let l = alloc_len.to_be_bytes();
    [
        0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, l[0], l[1], l[2], l[3], 0, 0,
    ]
}

/// `READ (10)` (10 Bytes, Big-Endian).
pub const fn cdb_read10(lba: u32, blocks: u16) -> [u8; 10] {
    let a = lba.to_be_bytes();
    let n = blocks.to_be_bytes();
    [0x28, 0, a[0], a[1], a[2], a[3], 0, n[0], n[1], 0]
}

/// `WRITE (10)` (10 Bytes, Big-Endian).
pub const fn cdb_write10(lba: u32, blocks: u16) -> [u8; 10] {
    let a = lba.to_be_bytes();
    let n = blocks.to_be_bytes();
    [0x2A, 0, a[0], a[1], a[2], a[3], 0, n[0], n[1], 0]
}

/// `READ (16)` (16 Bytes, Big-Endian für Medien `> 2 TiB`).
pub const fn cdb_read16(lba: u64, blocks: u32) -> [u8; 16] {
    let a = lba.to_be_bytes();
    let n = blocks.to_be_bytes();
    [
        0x88, 0, a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], n[0], n[1], n[2], n[3], 0, 0,
    ]
}

/// `WRITE (16)` (16 Bytes, Big-Endian für Medien `> 2 TiB`).
pub const fn cdb_write16(lba: u64, blocks: u32) -> [u8; 16] {
    let a = lba.to_be_bytes();
    let n = blocks.to_be_bytes();
    [
        0x8A, 0, a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], n[0], n[1], n[2], n[3], 0, 0,
    ]
}

/// `SYNCHRONIZE CACHE (10)` (flusht volatilen Schreibcache).
pub const fn cdb_synchronize_cache10() -> [u8; 10] {
    [0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

/// Dekodierte 36-Byte-`INQUIRY`-Antwort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScsiInquiryInfo {
    pub peripheral_type: u8,
    pub removable: bool,
    pub vendor: [u8; 8],
    pub product: [u8; 16],
    pub revision: [u8; 4],
}

/// Dekodiert eine `INQUIRY`-Antwort (mind. `36` Bytes).
pub fn parse_inquiry(buf: &[u8]) -> Option<ScsiInquiryInfo> {
    if buf.len() < 36 {
        return None;
    }
    let mut vendor = [0u8; 8];
    let mut product = [0u8; 16];
    let mut revision = [0u8; 4];
    vendor.copy_from_slice(&buf[8..16]);
    product.copy_from_slice(&buf[16..32]);
    revision.copy_from_slice(&buf[32..36]);
    Some(ScsiInquiryInfo {
        peripheral_type: buf[0] & 0x1F,
        removable: (buf[1] & 0x80) != 0,
        vendor,
        product,
        revision,
    })
}

/// Dekodierte Fixed-Format-`REQUEST SENSE`-Daten (`(sense_key, asc, ascq)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScsiSenseInfo {
    pub sense_key: u8,
    pub asc: u8,
    pub ascq: u8,
}

impl ScsiSenseInfo {
    pub const fn packed(self) -> u32 {
        ((self.sense_key as u32) << 16) | ((self.asc as u32) << 8) | (self.ascq as u32)
    }

    /// `true` bei vorübergehendem Cold-Stick-Zustand (`UNIT ATTENTION` oder `BECOMING READY`).
    pub const fn is_transient(self) -> bool {
        self.sense_key == 0x06 || (self.sense_key == 0x02 && self.asc == 0x04)
    }
}

/// Dekodiert eine `REQUEST SENSE`-Antwort (`Fixed Format 0x70`/`0x71`, mind. `14` Bytes).
pub fn parse_request_sense(buf: &[u8]) -> Option<ScsiSenseInfo> {
    if buf.len() < 14 {
        return None;
    }
    let resp_code = buf[0] & 0x7F;
    if resp_code == 0x70 || resp_code == 0x71 {
        Some(ScsiSenseInfo {
            sense_key: buf[2] & 0x0F,
            asc: buf[12],
            ascq: buf[13],
        })
    } else if resp_code == 0x72 || resp_code == 0x73 {
        Some(ScsiSenseInfo {
            sense_key: buf[1] & 0x0F,
            asc: buf[2],
            ascq: buf[3],
        })
    } else {
        None
    }
}

/// Dekodiert `READ CAPACITY (10)` → `Some((total_blocks_or_none_if_needs_16, block_size))`.
pub fn parse_read_capacity10(buf: &[u8]) -> Option<(Option<u64>, u32)> {
    if buf.len() < 8 {
        return None;
    }
    let last_lba = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let block_size = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if block_size == 0 {
        return None;
    }
    let total = if last_lba == 0xFFFF_FFFF {
        None
    } else {
        Some((last_lba as u64) + 1)
    };
    Some((total, block_size))
}

/// Dekodiert `READ CAPACITY (16)` → `Some((total_blocks, block_size))`.
pub fn parse_read_capacity16(buf: &[u8]) -> Option<(u64, u32)> {
    if buf.len() < 12 {
        return None;
    }
    let last_lba = u64::from_be_bytes([
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
    ]);
    let block_size = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
    if block_size == 0 {
        return None;
    }
    Some((last_lba.saturating_add(1), block_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_big_endian_cdbs_and_decodes_capacity10_and_16() {
        let r10 = cdb_read10(0x0102_0304, 0x0080);
        assert_eq!(r10, [0x28, 0, 0x01, 0x02, 0x03, 0x04, 0, 0x00, 0x80, 0]);

        let w16 = cdb_write16(0x0000_0002_0000_0010, 8);
        assert_eq!(w16[0], 0x8A);
        assert_eq!(&w16[2..10], &0x0000_0002_0000_0010u64.to_be_bytes());
        assert_eq!(&w16[10..14], &8u32.to_be_bytes());

        let cap10_max = [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0x02, 0x00];
        assert_eq!(parse_read_capacity10(&cap10_max), Some((None, 512)));

        let cap10_ok = [0x00, 0x00, 0x03, 0xFF, 0, 0, 0x02, 0x00];
        assert_eq!(parse_read_capacity10(&cap10_ok), Some((Some(1024), 512)));

        let mut cap16 = [0u8; 32];
        cap16[0..8].copy_from_slice(&0x0000_0001_0000_0000u64.to_be_bytes());
        cap16[8..12].copy_from_slice(&4096u32.to_be_bytes());
        assert_eq!(
            parse_read_capacity16(&cap16),
            Some((0x0000_0001_0000_0001, 4096))
        );

        let mut sense = [0u8; 18];
        sense[0] = 0x70;
        sense[2] = 0x06; // UNIT ATTENTION
        sense[12] = 0x28;
        let parsed = parse_request_sense(&sense).expect("sense");
        assert!(parsed.is_transient());
        assert_eq!(parsed.packed(), 0x0006_2800);
    }
}
