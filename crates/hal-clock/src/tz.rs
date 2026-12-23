//! `#![no_std]`-Zeitzonen- und Sommer-/Winterzeit-Engine (`DST`) auf Basis von
//! `CMOS RTC` (`UTC`) und dem H3-Res-6-Zellzentrum (`GeoPosition`).
//!
//! Die Regelauflösung erfolgt deterministisch in `O(1)` ohne Dateisystem oder Heap.
//! Für Koordinaten außerhalb explizit modellierter Regionen greift ein nautischer
//! Längengrad-Fallback (`UTC-12`..`UTC+14`).

use crate::cmos::{calc_weekday, UtcDateTime};

/// Gesetzliche Sommer-/Winterzeitregel einer Zeitzone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DstRule {
    None,
    Eu,
    NorthAmerica,
}

impl DstRule {
    /// Kurzer Bezeichner für Diagnoseausgaben (`COM1`-Shell).
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Eu => "EU",
            Self::NorthAmerica => "NA",
        }
    }
}

/// Lokale Uhrzeit samt UTC-Offset, DST-Status und Zonen-Abkürzung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub local: UtcDateTime,
    pub utc_offset_minutes: i16,
    pub is_dst: bool,
    pub tz_abbr: &'static str,
    pub rule: DstRule,
}

/// Prüft, ob `year` ein gregorianisches Schaltjahr ist.
pub const fn is_leap_year(year: u16) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

/// Liefert die Anzahl der Tage im Monat `month` (`1..=12`) des Jahres `year`.
pub const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Liefert den Tag des letzten Sonntags im Monat `month` (`1..=12`) des Jahres `year`.
pub const fn last_sunday_of_month(year: u16, month: u8) -> u8 {
    let last_day = days_in_month(year, month);
    let weekday = calc_weekday(year, month, last_day);
    last_day - weekday
}

/// Liefert den Tag des `nth`-ten Sonntags (`1`-basiert) im Monat `month` (`1..=12`).
pub const fn nth_sunday_of_month(year: u16, month: u8, nth: u8) -> u8 {
    let first_weekday = calc_weekday(year, month, 1);
    let first_sunday = 1 + ((7 - first_weekday) % 7);
    let n = if nth == 0 { 1 } else { nth };
    first_sunday + (n - 1) * 7
}

/// Verschiebt einen `UtcDateTime`-Zeitstempel exakt um `offset_minutes` (`-720..=+840`).
///
/// Behandelt Tag-, Monats- und Jahresüberträge vorwärts wie rückwärts (inkl. Schaltjahre)
/// und berechnet den Wochentag neu.
pub const fn apply_utc_offset(utc: UtcDateTime, offset_minutes: i16) -> UtcDateTime {
    let mut year = utc.year;
    let mut month = utc.month;
    let mut day = utc.day;

    let total_min = (utc.hour as i32) * 60 + (utc.minute as i32) + (offset_minutes as i32);
    let mut day_shift: i32 = 0;
    let mut adj_min = total_min;

    while adj_min < 0 {
        adj_min += 1440;
        day_shift -= 1;
    }
    while adj_min >= 1440 {
        adj_min -= 1440;
        day_shift += 1;
    }

    while day_shift > 0 {
        let dim = days_in_month(year, month);
        if day < dim {
            day += 1;
        } else {
            day = 1;
            if month < 12 {
                month += 1;
            } else {
                month = 1;
                year = year.saturating_add(1);
            }
        }
        day_shift -= 1;
    }

    while day_shift < 0 {
        if day > 1 {
            day -= 1;
        } else {
            if month > 1 {
                month -= 1;
            } else {
                month = 12;
                year = year.saturating_sub(1);
            }
            day = days_in_month(year, month);
        }
        day_shift += 1;
    }

    let hour = (adj_min / 60) as u8;
    let minute = (adj_min % 60) as u8;
    UtcDateTime {
        year,
        month,
        day,
        weekday: calc_weekday(year, month, day),
        hour,
        minute,
        second: utc.second,
    }
}

/// Prüft, ob zum Zeitpunkt `utc` in der EU/EWR Sommerzeit (`DST`) gilt.
///
/// Einheitliche EU-Regel: Umschaltung am letzten Sonntag im März und Oktober jeweils
/// um `01:00 UTC`.
pub const fn is_eu_dst(utc: UtcDateTime) -> bool {
    match utc.month {
        4..=9 => true,
        3 => {
            let last_sun = last_sunday_of_month(utc.year, 3);
            (utc.day > last_sun) || (utc.day == last_sun && utc.hour >= 1)
        }
        10 => {
            let last_sun = last_sunday_of_month(utc.year, 10);
            (utc.day < last_sun) || (utc.day == last_sun && utc.hour < 1)
        }
        _ => false,
    }
}

/// Prüft, ob zum Zeitpunkt `utc` in Nordamerika (`std_offset_hours` z. B. `-5` für EST)
/// Sommerzeit (`DST`) gilt.
///
/// Start: 2. Sonntag im März um `02:00` lokaler Standardzeit.
/// Ende: 1. Sonntag im November um `02:00` lokaler Sommerzeit.
pub const fn is_us_dst(utc: UtcDateTime, std_offset_hours: i8) -> bool {
    match utc.month {
        4..=10 => true,
        3 => {
            let start_sun = nth_sunday_of_month(utc.year, 3, 2);
            let start_utc_hour = (2 - std_offset_hours) as u8;
            (utc.day > start_sun) || (utc.day == start_sun && utc.hour >= start_utc_hour)
        }
        11 => {
            let end_sun = nth_sunday_of_month(utc.year, 11, 1);
            let end_utc_hour = (2 - (std_offset_hours + 1)) as u8;
            (utc.day < end_sun) || (utc.day == end_sun && utc.hour < end_utc_hour)
        }
        _ => false,
    }
}

const fn fallback_utc_abbr(hours: i16) -> &'static str {
    match hours {
        -12 => "UTC-12",
        -11 => "UTC-11",
        -10 => "UTC-10",
        -9 => "UTC-9",
        -8 => "UTC-8",
        -7 => "UTC-7",
        -6 => "UTC-6",
        -5 => "UTC-5",
        -4 => "UTC-4",
        -3 => "UTC-3",
        -2 => "UTC-2",
        -1 => "UTC-1",
        0 => "UTC",
        1 => "UTC+1",
        2 => "UTC+2",
        3 => "UTC+3",
        4 => "UTC+4",
        5 => "UTC+5",
        6 => "UTC+6",
        7 => "UTC+7",
        8 => "UTC+8",
        9 => "UTC+9",
        10 => "UTC+10",
        11 => "UTC+11",
        12 => "UTC+12",
        13 => "UTC+13",
        14 => "UTC+14",
        _ => "UTC",
    }
}

/// Löst eine `UtcDateTime` anhand optionaler `(lat_deg, lng_deg)`-Koordinaten in die
/// zugehörige lokale Uhrzeit inkl. DST-Status und Zonen-Abkürzung auf.
pub fn resolve_local_time(utc: UtcDateTime, coord: Option<(f64, f64)>) -> LocalDateTime {
    let Some((lat, lng)) = coord else {
        return LocalDateTime {
            local: utc,
            utc_offset_minutes: 0,
            is_dst: false,
            tz_abbr: "UTC",
            rule: DstRule::None,
        };
    };

    // Europa & Nordatlantik (inkl. Island, GB/IE/PT, Mitteleuropa, Osteuropa, TR/W-RU).
    if (35.0..=72.0).contains(&lat) && (-25.0..=40.0).contains(&lng) {
        if lat >= 63.0 && lng < -12.0 {
            return LocalDateTime {
                local: utc,
                utc_offset_minutes: 0,
                is_dst: false,
                tz_abbr: "GMT",
                rule: DstRule::None,
            };
        }
        let is_west_eu =
            lng < -5.5 || ((50.0..=61.0).contains(&lat) && lng < 1.8 && !(lat < 51.1 && lng > 1.3));
        if is_west_eu {
            let dst = is_eu_dst(utc);
            let off = if dst { 60 } else { 0 };
            let abbr = if dst { "WEST" } else { "WET" };
            return LocalDateTime {
                local: apply_utc_offset(utc, off),
                utc_offset_minutes: off,
                is_dst: dst,
                tz_abbr: abbr,
                rule: DstRule::Eu,
            };
        }
        if lng <= 20.0 || (lat >= 55.0 && lng <= 24.5) {
            let dst = is_eu_dst(utc);
            let off = if dst { 120 } else { 60 };
            let abbr = if dst { "CEST" } else { "CET" };
            return LocalDateTime {
                local: apply_utc_offset(utc, off),
                utc_offset_minutes: off,
                is_dst: dst,
                tz_abbr: abbr,
                rule: DstRule::Eu,
            };
        }
        if lng <= 31.5 {
            let dst = is_eu_dst(utc);
            let off = if dst { 180 } else { 120 };
            let abbr = if dst { "EEST" } else { "EET" };
            return LocalDateTime {
                local: apply_utc_offset(utc, off),
                utc_offset_minutes: off,
                is_dst: dst,
                tz_abbr: abbr,
                rule: DstRule::Eu,
            };
        }
        return LocalDateTime {
            local: apply_utc_offset(utc, 180),
            utc_offset_minutes: 180,
            is_dst: false,
            tz_abbr: "UTC+3",
            rule: DstRule::None,
        };
    }

    // Nordamerika (EST/EDT, CST/CDT, MST/MDT, PST/PDT).
    if (24.0..=72.0).contains(&lat) && (-130.0..=-52.0).contains(&lng) {
        let (std_h, std_abbr, dst_abbr) = if lng >= -82.5 {
            (-5i8, "EST", "EDT")
        } else if lng >= -97.5 {
            (-6i8, "CST", "CDT")
        } else if lng >= -112.5 {
            (-7i8, "MST", "MDT")
        } else {
            (-8i8, "PST", "PDT")
        };
        let dst = is_us_dst(utc, std_h);
        let off = (std_h as i16 + if dst { 1 } else { 0 }) * 60;
        let abbr = if dst { dst_abbr } else { std_abbr };
        return LocalDateTime {
            local: apply_utc_offset(utc, off),
            utc_offset_minutes: off,
            is_dst: dst,
            tz_abbr: abbr,
            rule: DstRule::NorthAmerica,
        };
    }

    // Wichtige feste Zonen ohne DST (Indien vor China wegen überlappender Längengrade).
    if (6.0..=36.0).contains(&lat) && (68.0..=97.5).contains(&lng) {
        return LocalDateTime {
            local: apply_utc_offset(utc, 330),
            utc_offset_minutes: 330,
            is_dst: false,
            tz_abbr: "IST",
            rule: DstRule::None,
        };
    }
    if (24.0..=46.0).contains(&lat) && (129.0..=146.0).contains(&lng) {
        return LocalDateTime {
            local: apply_utc_offset(utc, 540),
            utc_offset_minutes: 540,
            is_dst: false,
            tz_abbr: "JST",
            rule: DstRule::None,
        };
    }
    if (18.0..=53.5).contains(&lat) && (73.5..=135.0).contains(&lng) {
        return LocalDateTime {
            local: apply_utc_offset(utc, 480),
            utc_offset_minutes: 480,
            is_dst: false,
            tz_abbr: "CST",
            rule: DstRule::None,
        };
    }

    // Globaler nautischer Längengrad-Fallback (`UTC-12`..`UTC+14`).
    let hours = (libm::round(lng / 15.0) as i16).clamp(-12, 14);
    let off = hours * 60;
    LocalDateTime {
        local: apply_utc_offset(utc, off),
        utc_offset_minutes: off,
        is_dst: false,
        tz_abbr: fallback_utc_abbr(hours),
        rule: DstRule::None,
    }
}

/// Formatiert eine UTC-Minutenzahl (`0..1440`) mit `offset_minutes` als lokale `HH:MM`-Bytes.
pub const fn format_hhmm_local(utc_minutes: u16, offset_minutes: i16) -> [u8; 5] {
    let shifted = (utc_minutes as i32 + offset_minutes as i32).rem_euclid(1440) as u16;
    let hh = (shifted / 60) as u8;
    let mm = (shifted % 60) as u8;
    [
        b'0' + (hh / 10),
        b'0' + (hh % 10),
        b':',
        b'0' + (mm / 10),
        b'0' + (mm % 10),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_utc(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> UtcDateTime {
        UtcDateTime {
            year,
            month,
            day,
            weekday: calc_weekday(year, month, day),
            hour,
            minute,
            second,
        }
    }

    #[test]
    fn hamburg_berlin_munich_winter_is_cet_and_summer_is_cest() {
        let cities = [
            ("Hamburg", (53.55, 9.99)),
            ("Berlin", (52.52, 13.40)),
            ("Muenchen", (48.14, 11.58)),
        ];
        let winter = mk_utc(2026, 12, 23, 21, 54, 30);
        let summer = mk_utc(2026, 7, 15, 12, 0, 0);

        for (name, coord) in cities {
            let w = resolve_local_time(winter, Some(coord));
            assert_eq!(w.utc_offset_minutes, 60, "{name} winter offset");
            assert_eq!(w.tz_abbr, "CET", "{name} winter abbr");
            assert!(!w.is_dst, "{name} winter dst");
            assert_eq!(w.rule, DstRule::Eu);
            assert_eq!((w.local.hour, w.local.minute), (22, 54));

            let s = resolve_local_time(summer, Some(coord));
            assert_eq!(s.utc_offset_minutes, 120, "{name} summer offset");
            assert_eq!(s.tz_abbr, "CEST", "{name} summer abbr");
            assert!(s.is_dst, "{name} summer dst");
            assert_eq!(s.rule, DstRule::Eu);
            assert_eq!((s.local.hour, s.local.minute), (14, 0));
        }
    }

    #[test]
    fn eu_dst_exact_boundary_transitions_2026() {
        let hamburg = Some((53.55, 9.99));

        // Letzter Sonntag im März 2026 ist der 29.03.2026.
        assert_eq!(last_sunday_of_month(2026, 3), 29);
        let before_spring = resolve_local_time(mk_utc(2026, 3, 29, 0, 59, 59), hamburg);
        assert_eq!(before_spring.tz_abbr, "CET");
        assert!(!before_spring.is_dst);
        assert_eq!(
            (
                before_spring.local.hour,
                before_spring.local.minute,
                before_spring.local.second
            ),
            (1, 59, 59)
        );

        let after_spring = resolve_local_time(mk_utc(2026, 3, 29, 1, 0, 0), hamburg);
        assert_eq!(after_spring.tz_abbr, "CEST");
        assert!(after_spring.is_dst);
        assert_eq!(
            (
                after_spring.local.hour,
                after_spring.local.minute,
                after_spring.local.second
            ),
            (3, 0, 0)
        );

        // Letzter Sonntag im Oktober 2026 ist der 25.10.2026.
        assert_eq!(last_sunday_of_month(2026, 10), 25);
        let before_fall = resolve_local_time(mk_utc(2026, 10, 25, 0, 59, 59), hamburg);
        assert_eq!(before_fall.tz_abbr, "CEST");
        assert!(before_fall.is_dst);
        assert_eq!(
            (
                before_fall.local.hour,
                before_fall.local.minute,
                before_fall.local.second
            ),
            (2, 59, 59)
        );

        let after_fall = resolve_local_time(mk_utc(2026, 10, 25, 1, 0, 0), hamburg);
        assert_eq!(after_fall.tz_abbr, "CET");
        assert!(!after_fall.is_dst);
        assert_eq!(
            (
                after_fall.local.hour,
                after_fall.local.minute,
                after_fall.local.second
            ),
            (2, 0, 0)
        );
    }

    #[test]
    fn date_rollover_across_midnight_month_and_leap_year() {
        // Vorwärts-Übertrag über Mitternacht, Monat und Jahr.
        let new_year = apply_utc_offset(mk_utc(2026, 12, 31, 23, 30, 0), 60);
        assert_eq!(
            (
                new_year.year,
                new_year.month,
                new_year.day,
                new_year.hour,
                new_year.minute
            ),
            (2027, 1, 1, 0, 30)
        );
        assert_eq!(new_year.weekday_short(), "Fri");

        // Rückwärts-Übertrag in den Schalttag 29.02.2024.
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        let leap_back = apply_utc_offset(mk_utc(2024, 3, 1, 2, 0, 0), -300);
        assert_eq!(
            (
                leap_back.year,
                leap_back.month,
                leap_back.day,
                leap_back.hour,
                leap_back.minute
            ),
            (2024, 2, 29, 21, 0)
        );
        assert_eq!(leap_back.weekday_short(), "Thu");

        // format_hhmm_local über Mitternacht vor- und rückwärts.
        assert_eq!(&format_hhmm_local(7 * 60 + 35, 60), b"08:35");
        assert_eq!(&format_hhmm_local(30, -60), b"23:30");
    }

    #[test]
    fn missing_geo_falls_back_to_utc() {
        let utc = mk_utc(2026, 12, 23, 21, 54, 30);
        let loc = resolve_local_time(utc, None);
        assert_eq!(loc.local, utc);
        assert_eq!(loc.utc_offset_minutes, 0);
        assert!(!loc.is_dst);
        assert_eq!(loc.tz_abbr, "UTC");
        assert_eq!(loc.rule, DstRule::None);
    }

    #[test]
    fn india_half_hour_offset_ist() {
        let utc = mk_utc(2026, 6, 15, 10, 0, 0);
        let mumbai = resolve_local_time(utc, Some((19.07, 72.88)));
        assert_eq!(mumbai.tz_abbr, "IST");
        assert_eq!(mumbai.utc_offset_minutes, 330);
        assert!(!mumbai.is_dst);
        assert_eq!(mumbai.rule, DstRule::None);
        assert_eq!((mumbai.local.hour, mumbai.local.minute), (15, 30));
    }
}
