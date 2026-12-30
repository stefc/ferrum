//! Host-testbare reine BDF-Parser-Logik für `hwutils.elf`.

#![cfg_attr(not(test), no_std)]

pub fn parse_bdf(s: &str) -> Option<(u8, u8, u8)> {
    let (bus_s, rest) = s.trim().split_once(':')?;
    let (dev_s, func_s) = rest.split_once('.')?;
    let bus = u8::from_str_radix(bus_s, 16).ok()?;
    let dev = u8::from_str_radix(dev_s, 16).ok()?;
    let func = u8::from_str_radix(func_s, 16).ok()?;
    if dev < 32 && func < 8 {
        Some((bus, dev, func))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bdf_accepts_valid_hex_and_rejects_out_of_range() {
        assert_eq!(parse_bdf("00:1f.2"), Some((0x00, 0x1F, 2)));
        assert_eq!(parse_bdf("ff:02.0"), Some((0xFF, 2, 0)));
        assert_eq!(parse_bdf("00:20.0"), None);
        assert_eq!(parse_bdf("00:01.8"), None);
        assert_eq!(parse_bdf("invalid"), None);
    }
}
