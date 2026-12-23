//! `BootConfig` (1 Byte): Bootdauer-Kodierung (Bits 0..5) und Chime-Auswahl (Bits 6..7).

use ferrum_common::NvramVarStatus;

/// Bitmaske für die logarithmische 6-Bit-Bootdauer (`0..=63`).
pub const TIME_MASK: u8 = 0x3F;
/// Bitmaske für die 2-Bit-Chime-Auswahl (`0..=3`).
pub const CHIME_MASK: u8 = 0xC0;
/// Standardwert: `Chime 1` (`01`), `BootTimeCode = 0` (`Unknown`).
pub const BOOT_DEFAULT: u8 = 0x40;
/// Untere Grenze des logarithmischen Zeitbereichs in Millisekunden (Code `1`).
pub const MIN_MS: f64 = 100.0;
/// Obere Grenze des logarithmischen Zeitbereichs in Millisekunden (Code `63`).
pub const MAX_MS: f64 = 60_000.0;
/// Anzahl der logarithmischen Schritte zwischen Code `1` und Code `63`.
pub const LOG_STEPS: f64 = 62.0;
/// Minimale Stufendifferenz für ein NVRAM-Update (`>= 2` Stufen → Schreibzyklen minimieren).
pub const UPDATE_THRESHOLD: u8 = 2;
/// In-Memory-Schätzdauer beim Erststart ohne persistierten `BootTimeCode` (ms).
pub const DEFAULT_FIRST_BOOT_EST_MS: u64 = 3_500;

/// Auswahl des Boot-Sounds (Spec §3.1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chime {
    /// Kein Boot-Sound (`00`).
    Off = 0,
    /// Aktueller Standard-Song `D.T.` / AC/DC (`01`).
    Chime1 = 1,
    /// Reserve (`10`, derzeit nicht belegt → stummer Boot).
    Chime2 = 2,
    /// Reserve (`11`, derzeit nicht belegt → stummer Boot).
    Chime3 = 3,
}

impl Chime {
    /// Liefert `true`, wenn für diesen Chime aktuell ein Audio-Asset vorhanden ist.
    #[inline]
    pub const fn is_asset_available(self) -> bool {
        matches!(self, Self::Chime1)
    }

    /// Kompaktes ASCII-Label für Logs und Statuszeilen.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Chime1 => "Chime1",
            Self::Chime2 => "Chime2(rsv)",
            Self::Chime3 => "Chime3(rsv)",
        }
    }
}

/// Liest die Chime-Auswahl aus `BootConfig` (Bits 6..7).
#[inline]
pub const fn get_chime(byte: u8) -> Chime {
    match (byte & CHIME_MASK) >> 6 {
        0 => Chime::Off,
        1 => Chime::Chime1,
        2 => Chime::Chime2,
        _ => Chime::Chime3,
    }
}

/// Liest den rohen 6-Bit-`BootTimeCode` (`0..=63`).
#[inline]
pub const fn boot_time_code(byte: u8) -> u8 {
    byte & TIME_MASK
}

/// Dekodiert `BootTimeCode` (`1..=63`) in Millisekunden (`None` bei Code `0`).
#[inline]
pub fn decode_boot_time(byte: u8) -> Option<f64> {
    let q = boot_time_code(byte);
    if q == 0 {
        return None;
    }
    let ratio = MAX_MS / MIN_MS;
    Some(MIN_MS * libm::pow(ratio, (q - 1) as f64 / LOG_STEPS))
}

/// Dekodiert `BootTimeCode` gerundet auf ganze Millisekunden (`None` bei Code `0`).
#[inline]
pub fn decode_boot_time_ms(byte: u8) -> Option<u64> {
    let ms = decode_boot_time(byte)?;
    Some(libm::round(ms) as u64)
}

/// Rundet eine Bootdauer in Millisekunden auf das nächste Vielfache von `5 ms` auf.
#[inline]
pub const fn round_up_5ms(ms: u64) -> u64 {
    if ms == 0 {
        0
    } else {
        ms.div_ceil(5) * 5
    }
}

/// Berechnet den Fortschrittsbalken-Anteil relativ zur Zieldauer.
///
/// **Invariante:** Der Rückgabewert ist immer hart auf `[0.0, 1.0]` (`0 % ..= 100 %`)
/// limitiert, selbst wenn `elapsed_ms > target_ms` rechnerisch über `100 %` ergibt.
#[inline]
pub fn compute_boot_progress(elapsed_ms: u64, target_ms: u64) -> f32 {
    if target_ms == 0 {
        return 1.0;
    }
    let frac = elapsed_ms as f64 / target_ms as f64;
    if !frac.is_finite() || frac <= 0.0 {
        0.0
    } else if frac >= 1.0 {
        1.0
    } else {
        frac as f32
    }
}

/// Formatiert ein NVRAM-Byte hexadezimal (`"0x6E"`), falls `Valid`, sonst `"n/a"`.
pub fn fmt_hex_u8_or_na(status: NvramVarStatus, value: u8, out: &mut [u8; 4]) -> &str {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if status != NvramVarStatus::Valid {
        return "n/a";
    }
    out[0] = b'0';
    out[1] = b'x';
    out[2] = HEX[(value >> 4) as usize];
    out[3] = HEX[(value & 0x0F) as usize];
    core::str::from_utf8(out).unwrap_or("n/a")
}

/// Kodiert eine gemessene Bootdauer (ms) in den 6-Bit-`BootTimeCode` (`0..=63`).
#[cfg(feature = "write")]
pub fn encode_boot_time(ms: u64) -> u8 {
    if ms == 0 {
        return 0;
    }
    let clamped = (ms as f64).clamp(MIN_MS, MAX_MS);
    let log_pos = libm::log(clamped / MIN_MS) / libm::log(MAX_MS / MIN_MS);
    let q = libm::round(log_pos * LOG_STEPS) as u8 + 1;
    q.clamp(1, 63)
}

/// Prüft, ob ein neuer `BootTimeCode` ins NVRAM geschrieben werden soll.
///
/// Schreibt nur bei `new_code != 0` und entweder fehlendem Vorwert (`old_q == 0`)
/// oder einer Abweichung von mindestens `UPDATE_THRESHOLD` (`2` Stufen).
/// Die oberen 2 Chime-Bits bleiben unverändert erhalten.
#[cfg(feature = "write")]
#[inline]
pub const fn update_boot_time(old_byte: u8, new_code: u8) -> Option<u8> {
    if new_code == 0 {
        return None;
    }
    let old_q = old_byte & TIME_MASK;
    let new_q = new_code & TIME_MASK;
    if new_q == 0 {
        return None;
    }
    if old_q != 0 && old_q.abs_diff(new_q) < UPDATE_THRESHOLD {
        return None;
    }
    Some((old_byte & CHIME_MASK) | new_q)
}

/// Setzt die Chime-Bits (6..7) unter Erhalt der unteren 6 Timing-Bits.
#[cfg(feature = "write")]
#[inline]
pub const fn with_chime(byte: u8, chime: Chime) -> u8 {
    (byte & TIME_MASK) | ((chime as u8) << 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_up_5ms_and_progress_cap() {
        assert_eq!(round_up_5ms(0), 0);
        assert_eq!(round_up_5ms(1), 5);
        assert_eq!(round_up_5ms(5), 5);
        assert_eq!(round_up_5ms(841), 845);
        assert_eq!(round_up_5ms(845), 845);
        assert_eq!(round_up_5ms(846), 850);

        assert_eq!(compute_boot_progress(0, 2_000), 0.0);
        assert!((compute_boot_progress(1_000, 2_000) - 0.5).abs() < 1e-6);
        assert_eq!(compute_boot_progress(2_000, 2_000), 1.0);
        assert_eq!(compute_boot_progress(5_000, 2_000), 1.0);
        assert_eq!(compute_boot_progress(10, 0), 1.0);
    }

    #[test]
    fn hex_formatting_or_na() {
        let mut buf = [0u8; 4];
        assert_eq!(
            fmt_hex_u8_or_na(NvramVarStatus::Valid, 0x6E, &mut buf),
            "0x6E"
        );
        assert_eq!(
            fmt_hex_u8_or_na(NvramVarStatus::Valid, 0x00, &mut buf),
            "0x00"
        );
        assert_eq!(
            fmt_hex_u8_or_na(NvramVarStatus::MissingDefault, 0x40, &mut buf),
            "n/a"
        );
        assert_eq!(
            fmt_hex_u8_or_na(NvramVarStatus::Malformed, 0x40, &mut buf),
            "n/a"
        );
        assert_eq!(
            fmt_hex_u8_or_na(NvramVarStatus::ReadError, 0x40, &mut buf),
            "n/a"
        );
    }

    #[test]
    fn decode_spec_values() {
        assert_eq!(get_chime(BOOT_DEFAULT), Chime::Chime1);
        assert!(Chime::Chime1.is_asset_available());
        assert!(!Chime::Off.is_asset_available());
        assert!(!Chime::Chime2.is_asset_available());
        assert!(!Chime::Chime3.is_asset_available());
        assert_eq!(decode_boot_time(0x40), None);
        let ms = decode_boot_time(0x6E).expect("code 46");
        assert!((ms - 10_384.847).abs() < 0.01);
        assert_eq!(decode_boot_time_ms(0x6E), Some(10_385));
    }

    #[cfg(feature = "write")]
    #[test]
    fn spec_8_1_encoding_and_two_step_threshold() {
        assert_eq!(encode_boot_time(0), 0);
        assert_eq!(encode_boot_time(1), 1);
        assert_eq!(encode_boot_time(100), 1);
        assert_eq!(encode_boot_time(10_000), 46);
        assert_eq!(encode_boot_time(60_000), 63);
        assert_eq!(encode_boot_time(90_000), 63);

        // Monotonie prüfen.
        let mut prev = 0u8;
        for ms in (100u64..=60_000).step_by(250) {
            let cur = encode_boot_time(ms);
            assert!(cur >= prev);
            prev = cur;
        }

        // Erstmessung.
        assert_eq!(update_boot_time(0x40, 46), Some(0x6E));
        // 1 Stufe Abweichung -> kein Write.
        assert_eq!(update_boot_time(0x6E, 45), None);
        assert_eq!(update_boot_time(0x6E, 47), None);
        // ±2 Stufen -> Write unter Erhalt der Chime-Bits.
        assert_eq!(update_boot_time(0x6E, 48), Some(0x70));
        assert_eq!(update_boot_time(0x6E, 44), Some(0x6C));
        assert_eq!(update_boot_time(0x6E, 0), None);
        // Chime-Bits ändern ohne Timing-Verlust.
        assert_eq!(with_chime(0x6E, Chime::Off), 0x2E);
        assert_eq!(with_chime(0x2E, Chime::Chime1), 0x6E);
    }
}
