//! Persistente 1-Byte-Tastaturlayout-ID gemäß `docs/spec/NVRAM_SPEC.md` v1.2.

/// Standard-Bytewert für `KeyboardLayout` (`0x00` = `AutoDe`).
pub const KEYBOARD_LAYOUT_DEFAULT: u8 = 0x00;

/// Feste 1-Byte-Layout-IDs für die NVRAM-Variable `KeyboardLayout`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardLayoutId {
    /// `0x00`: Automatisch DE (`MacDeIso` für Apple-Tastaturen, sonst `DeIso`).
    AutoDe = 0x00,
    /// `0x01`: Automatisch US (`MacUsAnsi` für Apple-Tastaturen, sonst `UsAnsi`).
    AutoUs = 0x01,
    /// `0x02`: Festes deutsches ISO-Layout.
    DeIso = 0x02,
    /// `0x03`: Festes Apple-MacBook-DE-ISO-Layout.
    MacDeIso = 0x03,
    /// `0x04`: Festes US-ANSI-Layout.
    UsAnsi = 0x04,
    /// `0x05`: Festes Apple-MacBook-US-ANSI-Layout.
    MacUsAnsi = 0x05,
}

impl KeyboardLayoutId {
    /// Dekodiert ein NVRAM-Byte; reservierte Werte (`0x06..=0xFF`) liefern `None`.
    #[inline]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::AutoDe),
            0x01 => Some(Self::AutoUs),
            0x02 => Some(Self::DeIso),
            0x03 => Some(Self::MacDeIso),
            0x04 => Some(Self::UsAnsi),
            0x05 => Some(Self::MacUsAnsi),
            _ => None,
        }
    }

    /// Kodiert die Layout-ID als einzelnes NVRAM-Byte.
    #[inline]
    pub const fn to_byte(self) -> u8 {
        self as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_valid_ids() {
        let all = [
            (0x00, KeyboardLayoutId::AutoDe),
            (0x01, KeyboardLayoutId::AutoUs),
            (0x02, KeyboardLayoutId::DeIso),
            (0x03, KeyboardLayoutId::MacDeIso),
            (0x04, KeyboardLayoutId::UsAnsi),
            (0x05, KeyboardLayoutId::MacUsAnsi),
        ];
        for (byte, expected) in all {
            let parsed = KeyboardLayoutId::from_byte(byte).expect("valid layout id");
            assert_eq!(parsed, expected);
            assert_eq!(parsed.to_byte(), byte);
        }
    }

    #[test]
    fn reserved_bytes_return_none() {
        for byte in 0x06u8..=0xFF {
            assert_eq!(KeyboardLayoutId::from_byte(byte), None);
        }
    }
}
