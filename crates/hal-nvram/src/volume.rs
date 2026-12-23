//! `ChimeVolume` (1 Byte): Mute-Flag (Bit 7) und lineare Lautstärke (Bits 0..6, `0..=127`).

use crate::boot_config::{get_chime, Chime};

/// Bitmaske für das Mute-Flag (Bit 7).
pub const MUTE_MASK: u8 = 0x80;
/// Bitmaske für die Lautstärke (`0..=127`).
pub const VOLUME_MASK: u8 = 0x7F;
/// Standardwert: unmuted, Lautstärke `64 / 127`.
pub const VOLUME_DEFAULT: u8 = 0x40;

/// Liest die gespeicherte Lautstärke (`0..=127`).
#[inline]
pub const fn chime_volume(byte: u8) -> u8 {
    byte & VOLUME_MASK
}

/// Liefert `true`, wenn das Mute-Bit (Bit 7) gesetzt ist.
#[inline]
pub const fn chime_muted(byte: u8) -> bool {
    (byte & MUTE_MASK) != 0
}

/// Prüft gemäß Spec §4.1, ob ein Boot-Sound prinzipiell abgespielt werden soll.
#[inline]
pub const fn should_play(boot_byte: u8, volume_byte: u8) -> bool {
    !matches!(get_chime(boot_byte), Chime::Off)
        && !chime_muted(volume_byte)
        && chime_volume(volume_byte) != 0
}

/// Prüft zusätzlich, ob für den gewählten Chime aktuell ein Audio-Asset belegt ist
/// (`Chime 1` = `D.T.` / AC/DC; `Chime 2` & `Chime 3` = Reserve → stumm).
#[inline]
pub const fn should_play_available_asset(boot_byte: u8, volume_byte: u8) -> bool {
    should_play(boot_byte, volume_byte) && get_chime(boot_byte).is_asset_available()
}

/// Rechnet `ChimeVolume` (`0..=127`, Bit 7 = Mute) über eine wahrnehmungsgerechte
/// dB-Kurve (`-45 dB .. 0 dB`) in einen Q15-Skalierungsfaktor (`0..=32768`) um.
///
/// Da der Song `audio_dt` bereits seinen Referenz-Headroom mitbringt, wird `127`
/// auf `32768` (`1.0`, keine digitale Übersteuerung) abgebildet.
pub fn volume_to_gain_q15(volume_byte: u8) -> u16 {
    if chime_muted(volume_byte) {
        return 0;
    }
    let vol = chime_volume(volume_byte);
    if vol == 0 {
        return 0;
    }
    if vol == 127 {
        return 32_768;
    }
    let norm = (vol as f64 - 1.0) / 126.0;
    let db = -45.0 * (1.0 - norm);
    let gain = libm::pow(10.0, db / 20.0);
    let q15 = libm::round(gain * 32_768.0);
    q15.clamp(1.0, 32_768.0) as u16
}

/// Ändert die Lautstärke (Bits 0..6) unter Erhalt des Mute-Bits.
#[cfg(feature = "write")]
#[inline]
pub const fn with_volume(byte: u8, volume: u8) -> u8 {
    (byte & MUTE_MASK) | (volume & VOLUME_MASK)
}

/// Ändert das Mute-Bit (Bit 7) unter Erhalt der gespeicherten Lautstärke.
#[cfg(feature = "write")]
#[inline]
pub const fn with_mute(byte: u8, muted: bool) -> u8 {
    if muted {
        byte | MUTE_MASK
    } else {
        byte & !MUTE_MASK
    }
}

/// Debouncer für `ChimeVolume`-Schreibzugriffe (Spec §4.3: erst nach 1 s Ruhezeit schreiben).
#[cfg(feature = "write")]
#[derive(Clone, Copy, Debug)]
pub struct VolumeDebouncer {
    persisted: u8,
    pending: Option<(u8, u64)>,
}

#[cfg(feature = "write")]
impl VolumeDebouncer {
    /// Mindestruhezeit vor dem Persistieren ins NVRAM in Millisekunden.
    pub const QUIET_PERIOD_MS: u64 = 1_000;

    /// Initialisiert den Debouncer mit dem aktuell persistierten Byte.
    pub const fn new(persisted: u8) -> Self {
        Self {
            persisted,
            pending: None,
        }
    }

    /// Registriert eine neue gewünschte Lautstärke zum Zeitpunkt `now_ms`.
    pub fn schedule(&mut self, value: u8, now_ms: u64) {
        if value == self.persisted {
            self.pending = None;
        } else {
            self.pending = Some((value, now_ms));
        }
    }

    /// Liefert `Some(value)`, sobald die Ruhezeit abgelaufen ist.
    pub fn poll_ready(&mut self, now_ms: u64) -> Option<u8> {
        let (val, changed_at) = self.pending?;
        if now_ms.saturating_sub(changed_at) >= Self::QUIET_PERIOD_MS {
            self.pending = None;
            if val != self.persisted {
                return Some(val);
            }
        }
        None
    }

    /// Erzwingt das sofortige Ausliefern einer ausstehenden Änderung (z. B. beim Shutdown).
    pub fn flush(&mut self) -> Option<u8> {
        let (val, _) = self.pending.take()?;
        if val != self.persisted {
            Some(val)
        } else {
            None
        }
    }

    /// Markiert einen Wert nach erfolgreichem `SetVariable` als persistiert.
    pub fn mark_persisted(&mut self, value: u8) {
        self.persisted = value;
        if let Some((pending, _)) = self.pending {
            if pending == value {
                self.pending = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_8_2_play_and_gain_curve() {
        assert!(should_play(0x40, 0x40));
        assert!(should_play_available_asset(0x40, 0x40));
        // Chime 0 (Off).
        assert!(!should_play(0x00, 0x40));
        assert!(!should_play_available_asset(0x00, 0x40));
        // Reserve Chime 2 & 3 -> stumm ohne Fehler.
        assert!(should_play(0x80, 0x40));
        assert!(!should_play_available_asset(0x80, 0x40));
        assert!(!should_play_available_asset(0xC0, 0x40));
        // Muted oder Vol=0.
        assert!(!should_play(0x40, 0xC0));
        assert!(!should_play(0x40, 0x00));

        assert_eq!(volume_to_gain_q15(0x00), 0);
        assert_eq!(volume_to_gain_q15(0xC0), 0);
        assert_eq!(volume_to_gain_q15(127), 32_768);
        let mut prev = 0u16;
        for v in 1u8..=127 {
            let g = volume_to_gain_q15(v);
            assert!(g >= prev && g <= 32_768);
            prev = g;
        }
    }

    #[cfg(feature = "write")]
    #[test]
    fn volume_helpers_and_debouncer() {
        assert_eq!(with_mute(0x40, true), 0xC0);
        assert_eq!(with_mute(0xC0, false), 0x40);
        assert_eq!(with_volume(0xC0, 80), 0xD0);

        let mut d = VolumeDebouncer::new(0x40);
        d.schedule(0x50, 1_000);
        assert_eq!(d.poll_ready(1_500), None);
        assert_eq!(d.poll_ready(2_000), Some(0x50));
        d.mark_persisted(0x50);
        assert_eq!(d.flush(), None);
    }
}
