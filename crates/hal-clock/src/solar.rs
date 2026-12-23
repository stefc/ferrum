//! Astronomischer Sonnenaufgangs- und Sonnenuntergangs-Rechner nach NOAA / Jean Meeus
//! (`#![no_std]`, ohne Heap, scheinbarer Horizont `-0.833°`).

/// Tages-Sonnenzustand für einen Kalendertag an einem geografischen Ort (in UTC-Minuten).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SolarDayState {
    /// Regulärer Tag mit Sonnenaufgang und Sonnenuntergang (`0.0..1440.0` UTC-Minuten).
    Regular {
        sunrise_utc_min: f32,
        sunset_utc_min: f32,
        solar_noon_utc_min: f32,
    },
    /// Polartag / Mitternachtssonne (Sonne bleibt ganztägig über `-0.833°`).
    PolarDay { solar_noon_utc_min: f32 },
    /// Polarnacht (Sonne bleibt ganztägig unter `-0.833°`).
    PolarNight,
}

impl SolarDayState {
    /// Prüft zyklisch auf dem 24-Stunden-Kreis, ob die Sonne bei `now_utc_min` über dem Horizont steht.
    pub fn is_day_at_utc_minutes(self, now_utc_min: f32) -> bool {
        let now = wrap_1440(now_utc_min);
        match self {
            Self::PolarDay { .. } => true,
            Self::PolarNight => false,
            Self::Regular {
                sunrise_utc_min,
                sunset_utc_min,
                ..
            } => {
                let rise = wrap_1440(sunrise_utc_min);
                let set = wrap_1440(sunset_utc_min);
                if rise <= set {
                    now >= rise && now <= set
                } else {
                    // Wraparound über 00:00 UTC (z. B. Tokio oder San Francisco).
                    now >= rise || now <= set
                }
            }
        }
    }
}

#[inline]
fn wrap_1440(m: f32) -> f32 {
    let mut x = m;
    while x < 0.0 {
        x += 1440.0;
    }
    while x >= 1440.0 {
        x -= 1440.0;
    }
    x
}

#[inline]
fn wrap_1440_f64(m: f64) -> f64 {
    let mut x = m;
    while x < 0.0 {
        x += 1440.0;
    }
    while x >= 1440.0 {
        x -= 1440.0;
    }
    x
}

#[inline]
fn is_leap_year(y: u16) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn day_of_year(year: u16, month: u8, day: u8) -> u16 {
    const MDAYS: [u16; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let m = month.clamp(1, 12) as usize;
    let mut doy = 0u16;
    for &md in &MDAYS[..m - 1] {
        doy += md;
    }
    if m > 2 && is_leap_year(year) {
        doy += 1;
    }
    doy + (day.clamp(1, 31) as u16)
}

/// Berechnet Sonnenaufgang, Sonnenhöchststand und Sonnenuntergang in UTC-Minuten
/// nach dem kompakten NOAA-Verfahren (Genauigkeit typ. ±1–2 min).
pub fn compute_solar_day(
    year: u16,
    month: u8,
    day: u8,
    lat_deg: f64,
    lng_deg: f64,
) -> SolarDayState {
    let pi = core::f64::consts::PI;
    let deg2rad = pi / 180.0;
    let rad2deg = 180.0 / pi;

    let n = day_of_year(year, month, day) as f64;
    let days_in_year = if is_leap_year(year) { 366.0 } else { 365.0 };
    // Fractional year (in Radiant) für 12:00 UTC.
    let gamma = (2.0 * pi / days_in_year) * (n - 1.0);

    // Zeitgleichung (Minuten).
    let eqtime = 229.18
        * (0.000_075 + 0.001_868 * libm::cos(gamma)
            - 0.032_077 * libm::sin(gamma)
            - 0.014_615 * libm::cos(2.0 * gamma)
            - 0.040_849 * libm::sin(2.0 * gamma));

    // Sonnendeklination (Radiant).
    let decl = 0.006_918 - 0.399_912 * libm::cos(gamma) + 0.070_257 * libm::sin(gamma)
        - 0.006_758 * libm::cos(2.0 * gamma)
        + 0.000_907 * libm::sin(2.0 * gamma)
        - 0.002_697 * libm::cos(3.0 * gamma)
        + 0.001_48 * libm::sin(3.0 * gamma);

    let solar_noon = wrap_1440_f64(720.0 - 4.0 * lng_deg - eqtime);

    let lat_rad = lat_deg * deg2rad;
    let zenith_rad = 90.833 * deg2rad;
    let denom = libm::cos(lat_rad) * libm::cos(decl);
    if libm::fabs(denom) < 1e-12 {
        return SolarDayState::Regular {
            sunrise_utc_min: wrap_1440((solar_noon - 360.0) as f32),
            sunset_utc_min: wrap_1440((solar_noon + 360.0) as f32),
            solar_noon_utc_min: solar_noon as f32,
        };
    }
    let cos_ha = (libm::cos(zenith_rad) / denom) - libm::tan(lat_rad) * libm::tan(decl);
    if cos_ha < -1.0 {
        return SolarDayState::PolarDay {
            solar_noon_utc_min: solar_noon as f32,
        };
    }
    if cos_ha > 1.0 {
        return SolarDayState::PolarNight;
    }

    let ha_deg = libm::acos(cos_ha) * rad2deg;
    let sunrise = wrap_1440_f64(720.0 - 4.0 * (lng_deg + ha_deg) - eqtime);
    let sunset = wrap_1440_f64(720.0 - 4.0 * (lng_deg - ha_deg) - eqtime);

    SolarDayState::Regular {
        sunrise_utc_min: sunrise as f32,
        sunset_utc_min: sunset as f32,
        solar_noon_utc_min: solar_noon as f32,
    }
}

/// Formatiert Minuten seit Mitternacht als `"HH:MM"`.
pub fn format_hhmm_utc(minutes: f32, out: &mut [u8; 5]) -> &str {
    let total = ((wrap_1440(minutes) + 0.5) as u32) % 1440;
    let hh = total / 60;
    let mm = total % 60;
    out[0] = b'0' + (hh / 10) as u8;
    out[1] = b'0' + (hh % 10) as u8;
    out[2] = b':';
    out[3] = b'0' + (mm / 10) as u8;
    out[4] = b'0' + (mm % 10) as u8;
    core::str::from_utf8(out).unwrap_or("??:??")
}

/// RAM-Cache für den täglichen Sonnenzustand (verhindert unnötige Trigonometrie im 10-Hz-Footer).
#[derive(Clone, Copy, Debug)]
pub struct SolarRamCache {
    last_key: Option<(u16, u8, u8, [u8; 3])>,
    cached: Option<SolarDayState>,
    pub compute_count: u64,
}

impl Default for SolarRamCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SolarRamCache {
    pub const fn new() -> Self {
        Self {
            last_key: None,
            cached: None,
            compute_count: 0,
        }
    }

    /// Liefert den gecachten Sonnenzustand oder berechnet ihn genau einmal pro Tag/Ort neu.
    pub fn get_or_compute(
        &mut self,
        year: u16,
        month: u8,
        day: u8,
        geo_bytes: [u8; 3],
        coord: Option<(f64, f64)>,
    ) -> Option<SolarDayState> {
        let key = (year, month, day, geo_bytes);
        if self.last_key == Some(key) {
            return self.cached;
        }
        let next = coord.map(|(lat, lng)| {
            self.compute_count = self.compute_count.saturating_add(1);
            compute_solar_day(year, month, day, lat, lng)
        });
        self.last_key = Some(key);
        self.cached = next;
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hamburg_winter_and_summer_solstice() {
        // 23.12.2026 Hamburg (~53.55 N, 10.0 E): Aufgang ~07:36 UTC, Untergang ~15:02 UTC.
        let win = compute_solar_day(2026, 12, 23, 53.55, 10.0);
        let SolarDayState::Regular {
            sunrise_utc_min,
            sunset_utc_min,
            ..
        } = win
        else {
            panic!("expected regular day");
        };
        assert!((sunrise_utc_min - (7.0 * 60.0 + 36.0)).abs() < 4.0);
        assert!((sunset_utc_min - (15.0 * 60.0 + 2.0)).abs() < 4.0);
        assert!(!win.is_day_at_utc_minutes(7.0 * 60.0));
        assert!(win.is_day_at_utc_minutes(12.0 * 60.0));

        // 21.06.2026 Hamburg: Aufgang ~02:50 UTC, Untergang ~19:53 UTC.
        let sum = compute_solar_day(2026, 6, 21, 53.55, 10.0);
        let SolarDayState::Regular {
            sunrise_utc_min,
            sunset_utc_min,
            ..
        } = sum
        else {
            panic!("expected regular day");
        };
        assert!((sunrise_utc_min - (2.0 * 60.0 + 50.0)).abs() < 4.0);
        assert!((sunset_utc_min - (19.0 * 60.0 + 53.0)).abs() < 4.0);
    }

    #[test]
    fn polar_and_wraparound_and_cache() {
        assert!(matches!(
            compute_solar_day(2026, 12, 21, 78.22, 15.63),
            SolarDayState::PolarNight
        ));
        assert!(matches!(
            compute_solar_day(2026, 6, 21, 78.22, 15.63),
            SolarDayState::PolarDay { .. }
        ));

        // Tokio (139.69 E): Untergang wickelt über 00:00 UTC.
        let tokyo = compute_solar_day(2026, 12, 23, 35.68, 139.69);
        assert!(tokyo.is_day_at_utc_minutes(2.0 * 60.0)); // 11:00 JST
        assert!(tokyo.is_day_at_utc_minutes(23.0 * 60.0)); // 08:00 JST
        assert!(!tokyo.is_day_at_utc_minutes(14.0 * 60.0)); // 23:00 JST

        let mut cache = SolarRamCache::new();
        let a = cache.get_or_compute(2026, 12, 23, [0x9D, 0x0E, 0x1C], Some((53.55, 10.0)));
        let b = cache.get_or_compute(2026, 12, 23, [0x9D, 0x0E, 0x1C], Some((53.55, 10.0)));
        assert_eq!(a, b);
        assert_eq!(cache.compute_count, 1);

        let mut buf = [0u8; 5];
        assert_eq!(format_hhmm_utc(7.0 * 60.0 + 36.0, &mut buf), "07:36");
    }
}
