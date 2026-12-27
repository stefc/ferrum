//! exFAT-`Up-Case Table` (`EntryType 0x82`), 32-Bit-Table-Checksum & `NameHash` (`u16`).

use alloc::vec::Vec;

/// Kompakte Darstellung der exFAT-`Up-Case Table` (nur Abweichungen `code -> upper`).
pub struct UpCaseTable {
    overrides: Vec<(u16, u16)>,
}

impl Default for UpCaseTable {
    fn default() -> Self {
        Self::ascii_latin1_fallback()
    }
}

impl UpCaseTable {
    /// Speichersparender Fallback (ASCII + Latin-1 `äöüÄÖÜ`, nur falls noch keine Tabelle geladen).
    pub fn ascii_latin1_fallback() -> Self {
        Self {
            overrides: Vec::new(),
        }
    }

    /// Dekodiert eine exFAT-komprimierte `Up-Case Table` (`0xFFFF` Run-Length-Skip)
    /// und prüft optional die `32-Bit`-Table-Checksum.
    pub fn parse(raw: &[u8], expected_checksum: Option<u32>) -> Option<Self> {
        if let Some(want) = expected_checksum {
            if Self::table_checksum(raw) != want {
                return None;
            }
        }
        let mut overrides = Vec::new();
        let mut cp = 0u32;
        let mut i = 0usize;
        while i + 2 <= raw.len() && cp <= 0xFFFF {
            let w = u16::from_le_bytes([raw[i], raw[i + 1]]);
            i += 2;
            if w == 0xFFFF {
                if i + 2 > raw.len() {
                    break;
                }
                let skip = u16::from_le_bytes([raw[i], raw[i + 1]]) as u32;
                i += 2;
                cp = cp.saturating_add(skip);
            } else {
                if w != cp as u16 {
                    overrides.push((cp as u16, w));
                }
                cp += 1;
            }
        }
        overrides.sort_unstable_by_key(|&(k, _)| k);
        Some(Self { overrides })
    }

    /// Berechnet die 32-Bit-exFAT-Prüfsumme über den Rohinhalt der `Up-Case Table`.
    pub fn table_checksum(raw: &[u8]) -> u32 {
        let mut sum = 0u32;
        for &b in raw {
            sum = ((sum & 1) << 31)
                .wrapping_add(sum >> 1)
                .wrapping_add(b as u32);
        }
        sum
    }

    /// Bildet eine UTF-16-Code-Unit auf ihr Großbuchstaben-Äquivalent ab.
    pub fn to_upper(&self, cu: u16) -> u16 {
        if !self.overrides.is_empty() {
            if let Ok(idx) = self.overrides.binary_search_by_key(&cu, |&(k, _)| k) {
                return self.overrides[idx].1;
            }
            return cu;
        }
        if (b'a' as u16..=b'z' as u16).contains(&cu)
            || (0x00E0..=0x00F6).contains(&cu)
            || (0x00F8..=0x00FE).contains(&cu)
        {
            cu - 32
        } else {
            cu
        }
    }

    /// Berechnet den offiziellen `16-Bit`-exFAT-`NameHash` (Stream-Extension Offset `4..6`).
    pub fn name_hash(&self, utf16: &[u16]) -> u16 {
        let mut hash = 0u16;
        for &cu in utf16 {
            let up = self.to_upper(cu);
            for b in up.to_le_bytes() {
                hash = ((hash & 1) << 15)
                    .wrapping_add(hash >> 1)
                    .wrapping_add(b as u16);
            }
        }
        hash
    }

    /// Case-Insensitive-Vergleich zweier UTF-16-Namen gemäß exFAT-`Up-Case Table`.
    pub fn eq_ignore_case(&self, a: &[u16], b: &[u16]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        a.iter()
            .zip(b.iter())
            .all(|(&x, &y)| self.to_upper(x) == self.to_upper(y))
    }
}
