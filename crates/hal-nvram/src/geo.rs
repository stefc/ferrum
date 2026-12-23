//! `GeoPosition` (3 Bytes): H3-Resolution-6-Zellkodierung (nur Kernel / Feature `geo`).

use core::convert::TryFrom;

use ferrum_common::NvramVarStatus;
use h3o::{CellIndex, LatLng, Resolution};

/// Wert für unbekannte Position (`00 00 00`).
pub const GEO_UNKNOWN: [u8; 3] = [0, 0, 0];
/// Höchster gültiger gepackter Radix-7-Wert (`122 * 7^6 - 1`).
pub const GEO_MAX_PACKED: u32 = 14_353_178;

/// Fehler beim Dekodieren einer 3-Byte-`GeoPosition`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeoError {
    /// Gepackter 24-Bit-Wert überschreitet `14_353_178`.
    OutOfRange,
    /// Rekonstruierter 64-Bit-Wert ist keine gültige H3-Res-6-Zelle (z. B. Pentagon-Pfad).
    InvalidH3Cell,
}

/// Geografisches Zellzentrum einer H3-Resolution-6-Zelle in Grad.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeoCoord {
    pub lat_deg: f64,
    pub lng_deg: f64,
}

/// Dekodiert 3 Bytes (Little-Endian) in eine optionale H3-Resolution-6-Zelle (`None` bei `00 00 00`).
pub fn decode_geo(bytes: [u8; 3]) -> Result<Option<CellIndex>, GeoError> {
    if bytes == GEO_UNKNOWN {
        return Ok(None);
    }
    let packed = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);
    if packed > GEO_MAX_PACKED {
        return Err(GeoError::OutOfRange);
    }
    let mut tmp = packed;
    let mut digits = [0u64; 6];
    for i in (0..6).rev() {
        digits[i] = (tmp % 7) as u64;
        tmp /= 7;
    }
    let base_cell = tmp as u64;
    // Mode = 1 (Index, Bits 59..62), Resolution = 6 (Bits 52..55), Base Cell (Bits 45..51).
    let mut raw: u64 = (1u64 << 59) | (6u64 << 52) | (base_cell << 45);
    for (i, d) in digits.iter().enumerate() {
        let shift = 42 - (i * 3);
        raw |= d << shift;
    }
    // Die 9 unteren 3-Bit-Digits (Bits 0..27) mit 7 (0b111) füllen.
    raw |= 0x07FF_FFFF;
    let cell = CellIndex::try_from(raw).map_err(|_| GeoError::InvalidH3Cell)?;
    if cell.resolution() != Resolution::Six {
        return Err(GeoError::InvalidH3Cell);
    }
    Ok(Some(cell))
}

/// Liefert das geografische Zellzentrum `(lat_deg, lng_deg)`.
pub fn cell_center(cell: CellIndex) -> GeoCoord {
    let ll = LatLng::from(cell);
    GeoCoord {
        lat_deg: ll.lat(),
        lng_deg: ll.lng(),
    }
}

/// Formatiert 3 `GeoPosition`-Bytes hexadezimal (`"0x9D 0x0E 0x1C"`), falls `Valid`, sonst `"n/a"`.
pub fn fmt_hex_geo_or_na(status: NvramVarStatus, bytes: [u8; 3], out: &mut [u8; 14]) -> &str {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if status != NvramVarStatus::Valid {
        return "n/a";
    }
    for (i, b) in bytes.iter().enumerate() {
        let off = i * 5;
        out[off] = b'0';
        out[off + 1] = b'x';
        out[off + 2] = HEX[(b >> 4) as usize];
        out[off + 3] = HEX[(b & 0x0F) as usize];
        if i < 2 {
            out[off + 4] = b' ';
        }
    }
    core::str::from_utf8(out).unwrap_or("n/a")
}

/// Kodiert eine H3-Resolution-6-Zelle in 3 Little-Endian-Bytes.
#[cfg(feature = "write")]
pub fn encode_geo(cell: CellIndex) -> Option<[u8; 3]> {
    if cell.resolution() != Resolution::Six {
        return None;
    }
    let raw: u64 = cell.into();
    let base_cell = (raw >> 45) & 0x7F;
    let mut packed = base_cell as u32;
    for i in 0..6 {
        let shift = 42 - (i * 3);
        let d = ((raw >> shift) & 0x07) as u32;
        if d > 6 {
            return None;
        }
        packed = packed * 7 + d;
    }
    if packed > GEO_MAX_PACKED {
        return None;
    }
    let le = packed.to_le_bytes();
    Some([le[0], le[1], le[2]])
}

/// Kodiert geografische Koordinaten über H3 Resolution 6 in 3 Little-Endian-Bytes.
#[cfg(feature = "write")]
pub fn encode_lat_lng(lat_deg: f64, lng_deg: f64) -> Option<[u8; 3]> {
    let ll = LatLng::new(lat_deg, lng_deg).ok()?;
    encode_geo(ll.to_cell(Resolution::Six))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_8_3_h3_roundtrip_german_cities() {
        assert_eq!(decode_geo([0, 0, 0]), Ok(None));
        assert_eq!(decode_geo([0xFF, 0xFF, 0xFF]), Err(GeoError::OutOfRange));

        let cases: [([u8; 3], u64, f64, f64); 3] = [
            ([0x9C, 0x0E, 0x1C], 0x0861_F15A_D7FF_FFFF, 53.55, 10.0), // Hamburg
            ([0x62, 0x17, 0x1C], 0x0861_F1D4_8FFF_FFFF, 52.52, 13.4), // Berlin
            ([0xE7, 0x87, 0x1C], 0x0861_F8D4_4FFF_FFFF, 48.14, 11.58), // München
        ];
        for (bytes, expected_raw, exp_lat, exp_lng) in cases {
            let cell = decode_geo(bytes).expect("decode").expect("some cell");
            assert_eq!(u64::from(cell), expected_raw);
            let center = cell_center(cell);
            assert!((center.lat_deg - exp_lat).abs() < 0.1);
            assert!((center.lng_deg - exp_lng).abs() < 0.1);
            #[cfg(feature = "write")]
            assert_eq!(encode_geo(cell), Some(bytes));
        }

        let mut buf = [0u8; 14];
        assert_eq!(
            fmt_hex_geo_or_na(NvramVarStatus::Valid, [0x9D, 0x0E, 0x1C], &mut buf),
            "0x9D 0x0E 0x1C"
        );
        assert_eq!(
            fmt_hex_geo_or_na(NvramVarStatus::MissingDefault, [0, 0, 0], &mut buf),
            "n/a"
        );
    }

    #[cfg(feature = "write")]
    #[test]
    fn rejects_wrong_resolution() {
        let ll = LatLng::new(53.55, 10.0).unwrap();
        let res5 = ll.to_cell(Resolution::Five);
        assert_eq!(encode_geo(res5), None);
    }
}
