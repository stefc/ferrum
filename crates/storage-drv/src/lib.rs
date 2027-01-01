//! Gemeinsame Logik, Host-testbare Hilfsfunktionen und doppelte `WriteProtectPolicy` (`WPROT`)
//! für `storage-drv.elf`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use core::fmt::Write;

pub mod usb_bot;
pub mod wprot;

/// Eindeutige Generationen-ID eines registrierten Blockgeräts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskId {
    pub slot: u16,
    pub generation: u16,
}

impl DiskId {
    pub const fn pack(self) -> u32 {
        (self.slot as u32) | ((self.generation as u32) << 16)
    }

    pub const fn unpack(v: u32) -> Self {
        Self {
            slot: (v & 0xFFFF) as u16,
            generation: (v >> 16) as u16,
        }
    }
}

/// Zerlegt einen Partitionsnamen wie `"usb0p2"` in `("usb0", 1)` (0-basierter Partitionsindex).
pub fn parse_part_spec(spec: &str) -> Option<(&str, usize)> {
    let p_pos = spec.rfind('p')?;
    let base = &spec[..p_pos];
    if base.is_empty() {
        return None;
    }
    let pnum = spec[p_pos + 1..].parse::<usize>().ok()?;
    if pnum >= 1 {
        Some((base, pnum - 1))
    } else {
        None
    }
}

/// Formatiert eine Byte-Größe kompakt (`K`, `M`, `G`) in einen festen Stack-Puffer.
pub fn fmt_size_human(bytes: u64, buf: &mut [u8; 16]) -> &str {
    struct W<'a> {
        b: &'a mut [u8],
        n: usize,
    }
    impl Write for W<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let src = s.as_bytes();
            let k = src.len().min(self.b.len().saturating_sub(self.n));
            self.b[self.n..self.n + k].copy_from_slice(&src[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut w = W { b: buf, n: 0 };
    if bytes >= 1024 * 1024 * 1024 {
        let tenths = (bytes as u128 * 10) / (1024 * 1024 * 1024);
        let _ = write!(w, "{}.{}G", tenths / 10, tenths % 10);
    } else if bytes >= 1024 * 1024 {
        let tenths = (bytes as u128 * 10) / (1024 * 1024);
        let _ = write!(w, "{}.{}M", tenths / 10, tenths % 10);
    } else {
        let _ = write!(w, "{}K", bytes / 1024);
    }
    let n = w.n;
    core::str::from_utf8(&buf[..n]).unwrap_or("?")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_id_pack_unpack_roundtrip() {
        let id = DiskId {
            slot: 7,
            generation: 42,
        };
        assert_eq!(DiskId::unpack(id.pack()), id);
    }

    #[test]
    fn parse_part_spec_handles_valid_and_invalid_specs() {
        assert_eq!(parse_part_spec("usb0p1"), Some(("usb0", 0)));
        assert_eq!(parse_part_spec("nvme0n1p3"), Some(("nvme0n1", 2)));
        assert_eq!(parse_part_spec("sata0"), None);
        assert_eq!(parse_part_spec("usb0p0"), None);
        assert_eq!(parse_part_spec("p1"), None);
    }

    #[test]
    fn fmt_size_human_formats_k_m_g() {
        let mut buf = [0u8; 16];
        assert_eq!(fmt_size_human(512 * 1024, &mut buf), "512K");
        assert_eq!(fmt_size_human(64 * 1024 * 1024, &mut buf), "64.0M");
        assert_eq!(fmt_size_human(3 * 1024 * 1024 * 1024 / 2, &mut buf), "1.5G");
    }
}
