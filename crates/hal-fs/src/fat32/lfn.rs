//! Read-Only-Dekoder für `8.3`-Kurznamen, `NTRes`-Kleinbuchstaben & `VFAT-LFN`-Sequenzen.

use alloc::string::String;
use alloc::vec::Vec;

/// Berechnet die offizielle 8-Bit-VFAT-LFN-Prüfsumme über den 11-Byte-`8.3`-Eintrag.
pub fn short_name_checksum(short11: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short11 {
        sum = ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(b);
    }
    sum
}

/// Sammelpuffer für eine rückwärts gespeicherte `VFAT-LFN`-Kette (`attr == 0x0F`).
pub struct LfnAccumulator {
    active: bool,
    expected_ord: u8,
    checksum: u8,
    // Bis zu 20 × 13 = 260 UTF-16-Code-Units, indexiert per `(ord - 1) * 13`.
    units: [u16; 260],
    max_units: usize,
}

impl Default for LfnAccumulator {
    fn default() -> Self {
        Self::new()
    }
}

impl LfnAccumulator {
    pub const fn new() -> Self {
        Self {
            active: false,
            expected_ord: 0,
            checksum: 0,
            units: [0; 260],
            max_units: 0,
        }
    }

    pub fn reset(&mut self) {
        self.active = false;
        self.expected_ord = 0;
        self.checksum = 0;
        self.max_units = 0;
    }

    /// Verarbeitet einen `32-Byte`-LFN-Eintrag (`entry[11] == 0x0F`).
    pub fn push_lfn_entry(&mut self, entry: &[u8; 32]) {
        let ord_raw = entry[0];
        let is_last = (ord_raw & 0x40) != 0;
        let ord = ord_raw & 0x3F;
        if ord == 0 || ord > 20 || entry[12] != 0 {
            self.reset();
            return;
        }
        let chksum = entry[13];
        if is_last {
            self.reset();
            self.active = true;
            self.checksum = chksum;
            self.expected_ord = ord;
            self.max_units = (ord as usize) * 13;
        } else if !self.active || ord != self.expected_ord || chksum != self.checksum {
            self.reset();
            return;
        }

        let base = ((ord - 1) as usize) * 13;
        for (out_i, off) in [1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]
            .into_iter()
            .enumerate()
        {
            let u = u16::from_le_bytes([entry[off], entry[off + 1]]);
            self.units[base + out_i] = u;
        }
        self.expected_ord = ord - 1;
    }

    /// Löst bei passender `8.3`-Prüfsumme den vollständigen UTF-8-Dateinamen auf.
    pub fn finish_for_short(&mut self, short11: &[u8; 11]) -> Option<String> {
        let ok =
            self.active && self.expected_ord == 0 && short_name_checksum(short11) == self.checksum;
        let res = if ok {
            let mut slice = &self.units[..self.max_units];
            if let Some(nul_pos) = slice.iter().position(|&u| u == 0x0000) {
                slice = &slice[..nul_pos];
            }
            let decoded: Vec<char> = core::char::decode_utf16(slice.iter().copied())
                .map(|r| r.unwrap_or('\u{FFFD}'))
                .collect();
            let mut s = String::with_capacity(decoded.len());
            for ch in decoded {
                s.push(ch);
            }
            Some(s)
        } else {
            None
        };
        self.reset();
        res
    }
}

/// Dekodiert einen reinen `8.3`-Eintrag unter Beachtung der `NTRes`-Kleinbuchstaben-Flags
/// (`0x08` = Basisname klein, `0x10` = Endung klein; z. B. `boot.efi` statt `BOOT.EFI`).
pub fn decode_short_name(short11: &[u8; 11], nt_res: u8) -> String {
    let lower_base = (nt_res & 0x08) != 0;
    let lower_ext = (nt_res & 0x10) != 0;

    let mut base_end = 8;
    while base_end > 0 && short11[base_end - 1] == b' ' {
        base_end -= 1;
    }
    let mut ext_end = 3;
    while ext_end > 0 && short11[8 + ext_end - 1] == b' ' {
        ext_end -= 1;
    }

    let mut out = String::with_capacity(base_end + ext_end + 1);
    for (i, &raw) in short11[..base_end].iter().enumerate() {
        let b = if i == 0 && raw == 0x05 { 0xE5 } else { raw };
        let ch = if matches!(b, 0x20..=0x7E) {
            let c = b as char;
            if lower_base {
                c.to_ascii_lowercase()
            } else {
                c
            }
        } else {
            '?'
        };
        out.push(ch);
    }
    if ext_end > 0 {
        out.push('.');
        for &raw in &short11[8..8 + ext_end] {
            let ch = if matches!(raw, 0x20..=0x7E) {
                let c = raw as char;
                if lower_ext {
                    c.to_ascii_lowercase()
                } else {
                    c
                }
            } else {
                '?'
            };
            out.push(ch);
        }
    }
    out
}
