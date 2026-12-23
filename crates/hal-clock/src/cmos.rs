//! CMOS-RTC-Reader (`0x70`/`0x71`, MC146818-kompatibel) mit UTC-Zeitdarstellung.

/// Ausgelesene CMOS-RTC-Uhrzeit (24-Stunden-Format, UTC) samt Datum & Wochentag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UtcDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    /// Wochentag (`0 = Sun`, `1 = Mon`, ..., `6 = Sat`).
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl UtcDateTime {
    /// Kurzer englischer Wochentag für Konsole & Footer.
    pub const fn weekday_short(self) -> &'static str {
        match self.weekday {
            0 => "Sun",
            1 => "Mon",
            2 => "Tue",
            3 => "Wed",
            4 => "Thu",
            5 => "Fri",
            6 => "Sat",
            _ => "???",
        }
    }

    /// Minuten seit `00:00 UTC` (inkl. Sekundenbruchteil).
    #[inline]
    pub fn minutes_of_day(self) -> f32 {
        (self.hour as f32) * 60.0 + (self.minute as f32) + (self.second as f32) / 60.0
    }
}

/// Plattformunabhängige Schnittstelle zum Auslesen der UTC-Echtzeituhr.
pub trait RealtimeClock {
    fn read_utc(&self) -> UtcDateTime;
}

/// Ring-0-CMOS-RTC-Implementierung über x86-Ports `0x70`/`0x71`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CmosRtc;

impl RealtimeClock for CmosRtc {
    fn read_utc(&self) -> UtcDateTime {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        {
            let mut s1 = 0u8;
            let mut m1 = 0u8;
            let mut h1 = 0u8;
            let mut d1 = 1u8;
            let mut mon1 = 1u8;
            let mut y1 = 26u8;
            let mut status_b = 0x02u8;

            for _ in 0..8 {
                for _ in 0..10_000 {
                    if unsafe { read_cmos(0x0A) } & 0x80 == 0 {
                        break;
                    }
                }
                s1 = unsafe { read_cmos(0x00) };
                m1 = unsafe { read_cmos(0x02) };
                h1 = unsafe { read_cmos(0x04) };
                d1 = unsafe { read_cmos(0x07) };
                mon1 = unsafe { read_cmos(0x08) };
                y1 = unsafe { read_cmos(0x09) };
                status_b = unsafe { read_cmos(0x0B) };

                let s2 = unsafe { read_cmos(0x00) };
                let m2 = unsafe { read_cmos(0x02) };
                let h2 = unsafe { read_cmos(0x04) };
                let d2 = unsafe { read_cmos(0x07) };
                let mon2 = unsafe { read_cmos(0x08) };
                let y2 = unsafe { read_cmos(0x09) };
                if s1 == s2 && m1 == m2 && h1 == h2 && d1 == d2 && mon1 == mon2 && y1 == y2 {
                    break;
                }
            }

            decode_rtc_datetime(y1, mon1, d1, h1, m1, s1, status_b)
        }
        #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
        {
            UtcDateTime {
                year: 2026,
                month: 12,
                day: 23,
                weekday: calc_weekday(2026, 12, 23),
                hour: 12,
                minute: 0,
                second: 0,
            }
        }
    }
}

/// Feste Mock-Uhr für deterministische Host-Unit-Tests.
#[derive(Clone, Copy, Debug)]
pub struct FixedClock(pub UtcDateTime);

impl RealtimeClock for FixedClock {
    fn read_utc(&self) -> UtcDateTime {
        self.0
    }
}

/// Berechnet den Wochentag (`0 = Sun` .. `6 = Sat`) aus `(year, month, day)`
/// mittels Tomohiko Sakamotos Algorithmus.
pub const fn calc_weekday(year: u16, month: u8, day: u8) -> u8 {
    const T: [u16; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = if month >= 1 && month <= 12 { month } else { 1 };
    let y = if m < 3 { year.saturating_sub(1) } else { year };
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + day as u16) % 7) as u8
}

#[inline]
const fn bcd_to_bin(v: u8) -> u8 {
    ((v >> 4) * 10) + (v & 0x0F)
}

/// Konvertiert rohe RTC-Registerwerte unter Berücksichtigung von `Status B` (`0x0B`).
pub const fn decode_rtc_time(raw_h: u8, raw_m: u8, raw_s: u8, status_b: u8) -> UtcDateTime {
    let is_bcd = (status_b & 0x04) == 0;
    let is_24h = (status_b & 0x02) != 0;

    let second = if is_bcd { bcd_to_bin(raw_s) } else { raw_s };
    let minute = if is_bcd { bcd_to_bin(raw_m) } else { raw_m };
    let pm = (raw_h & 0x80) != 0;
    let h_masked = raw_h & 0x7F;
    let mut hour = if is_bcd {
        bcd_to_bin(h_masked)
    } else {
        h_masked
    };

    if !is_24h {
        if pm && hour < 12 {
            hour += 12;
        } else if !pm && hour == 12 {
            hour = 0;
        }
    }

    UtcDateTime {
        year: 2026,
        month: 1,
        day: 1,
        weekday: calc_weekday(2026, 1, 1),
        hour: hour % 24,
        minute: minute % 60,
        second: second % 60,
    }
}

/// Konvertiert Uhrzeit + Datum aus rohen CMOS-Registern.
pub const fn decode_rtc_datetime(
    raw_y: u8,
    raw_mon: u8,
    raw_d: u8,
    raw_h: u8,
    raw_m: u8,
    raw_s: u8,
    status_b: u8,
) -> UtcDateTime {
    let is_bcd = (status_b & 0x04) == 0;
    let base = decode_rtc_time(raw_h, raw_m, raw_s, status_b);
    let y2 = if is_bcd { bcd_to_bin(raw_y) } else { raw_y } as u16;
    let year = 2000 + y2;
    let month_raw = if is_bcd { bcd_to_bin(raw_mon) } else { raw_mon };
    let month = if month_raw >= 1 && month_raw <= 12 {
        month_raw
    } else {
        1
    };
    let day_raw = if is_bcd { bcd_to_bin(raw_d) } else { raw_d };
    let day = if day_raw >= 1 && day_raw <= 31 {
        day_raw
    } else {
        1
    };
    UtcDateTime {
        year,
        month,
        day,
        weekday: calc_weekday(year, month, day),
        hour: base.hour,
        minute: base.minute,
        second: base.second,
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn read_cmos(reg: u8) -> u8 {
    let val: u8;
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") 0x70u16,
            in("al") reg & 0x7F,
            options(nomem, nostack, preserves_flags)
        );
        core::arch::asm!(
            "in al, dx",
            out("al") val,
            in("dx") 0x71u16,
            options(nomem, nostack, preserves_flags)
        );
    }
    val
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_bcd_24h_12h_and_weekday() {
        assert_eq!(calc_weekday(2026, 12, 21), 1);
        let t1 = decode_rtc_datetime(0x26, 0x12, 0x21, 0x14, 0x35, 0x09, 0x02);
        assert_eq!(t1.year, 2026);
        assert_eq!(t1.month, 12);
        assert_eq!(t1.day, 21);
        assert_eq!(t1.weekday_short(), "Mon");
        assert_eq!(t1.hour, 14);
        assert_eq!(t1.minute, 35);
        assert_eq!(t1.second, 9);

        // 07:15:30 PM BCD 12h -> 19:15:30
        let t2 = decode_rtc_time(0x87, 0x15, 0x30, 0x00);
        assert_eq!((t2.hour, t2.minute, t2.second), (19, 15, 30));

        let fixed = FixedClock(t1);
        assert_eq!(fixed.read_utc(), t1);
    }
}
