//! Tageszeit-Lichtmodell (`LightingRig`) aus Abschnitt 4.4.1 von `docs/terminal-console-plan.md`.
//!
//! - **Tag-Modus (`06:00–18:00`):** Sonnenbogen von links-oben (`4200 K`) über den
//!   hohen Mittag (`5800 K`) nach rechts-unten (`3400 K`).
//! - **Abend/Nacht-Modus (`18:30–05:30`):** Fixe warmweiße Lichtquelle (`~2900 K`)
//!   von oben hinter dem Benutzer: `norm(0.0, -0.42, +0.91)`.
//! - **30-Minuten-Dämmerungs-Smoothstep:** `18:00..18:30` und `05:30..06:00`.

use crate::math::{clamp_f32, max_f32, sqrt_f32};

/// Normierter 3D-Lichtzustand für alle GPU-/Software-Shader (`UBO`).
#[derive(Clone, Copy, Debug)]
pub struct LightingRig {
    /// Normierter Einheitsvektor **zur Lichtquelle** (`+X` rechts, `+Y` unten, `+Z` zum Betrachter).
    pub dir: [f32; 3],
    /// Lichtfarbe in linear-nahem sRGB (`0.0..=1.0`).
    pub rgb: [f32; 3],
    /// `true` im Tag-Sonnenbogen, `false` im warmweißen Nachtmodus.
    pub is_day: bool,
    /// Dämmerungsfaktor (`0.0` = volle Nacht, `1.0` = voller Tag).
    pub day_factor: f32,
}

/// Sehr genaue `sin(pi * s)`-Approximation für `s ∈ [0, 1]` ohne `std`.
#[inline]
fn sin_pi_01(s: f32) -> f32 {
    // Bhaskara-I-Approximation (Fehler < 0.0016 über [0, 1], branch-arm & no_std).
    let x = clamp_f32(s, 0.0, 1.0);
    let p = x * (1.0 - x);
    (16.0 * p) / (5.0 - 4.0 * p)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp_f32((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn normalize3(x: f32, y: f32, z: f32) -> [f32; 3] {
    let len = max_f32(sqrt_f32(x * x + y * y + z * z), 1.0e-5);
    [x / len, y / len, z / len]
}

impl LightingRig {
    /// Berechnet den Tageslicht-Vektor & -Farbton für Minuten seit Mitternacht (`0..1440`).
    pub fn from_minutes(minutes_of_day: f32) -> Self {
        let mut m = minutes_of_day;
        while m < 0.0 {
            m += 1440.0;
        }
        while m >= 1440.0 {
            m -= 1440.0;
        }

        // Nachtlicht: fixe warmweiße Lichtquelle von oben hinter dem Benutzer (~2900 K).
        let n_dir = normalize3(0.0, -0.42, 0.91);
        let n_rgb = [1.00, 0.91, 0.78];

        // Tagesfaktor mit 30-Minuten-Dämmerungs-Smoothstep (05:30..06:00 & 18:00..18:30).
        let day_factor = if (330.0..360.0).contains(&m) {
            smoothstep(330.0, 360.0, m)
        } else if (360.0..=1080.0).contains(&m) {
            1.0
        } else if (1080.0..1110.0).contains(&m) {
            1.0 - smoothstep(1080.0, 1110.0, m)
        } else {
            0.0
        };

        if day_factor <= 0.001 {
            return Self {
                dir: n_dir,
                rgb: n_rgb,
                is_day: false,
                day_factor: 0.0,
            };
        }

        // Sonnenbogen-Fortschritt s ∈ [0, 1] für 06:00..18:00.
        let s = clamp_f32((m - 360.0) / 720.0, 0.0, 1.0);
        let arc = sin_pi_01(s);
        let lx = lerp(-0.75, 0.75, s) + 0.18 * arc;
        let ly = lerp(-0.65, 0.55, s) - 0.42 * arc;
        let lz = 0.42 + 0.38 * arc;
        let d_dir = normalize3(lx, ly, lz);

        // Farbverlauf: 4200 K Morgen-Gold (#FFE3B8) -> 5800 K Mittag (#FFFDF8) -> 3400 K Abend-Amber (#FFD199).
        let d_rgb = if s <= 0.5 {
            let t = s * 2.0;
            [
                lerp(1.00, 1.00, t),
                lerp(0.89, 0.99, t),
                lerp(0.72, 0.97, t),
            ]
        } else {
            let t = (s - 0.5) * 2.0;
            [
                lerp(1.00, 1.00, t),
                lerp(0.99, 0.82, t),
                lerp(0.97, 0.60, t),
            ]
        };

        let dir = normalize3(
            lerp(n_dir[0], d_dir[0], day_factor),
            lerp(n_dir[1], d_dir[1], day_factor),
            lerp(n_dir[2], d_dir[2], day_factor),
        );
        let rgb = [
            lerp(n_rgb[0], d_rgb[0], day_factor),
            lerp(n_rgb[1], d_rgb[1], day_factor),
            lerp(n_rgb[2], d_rgb[2], day_factor),
        ];

        Self {
            dir,
            rgb,
            is_day: day_factor >= 0.5,
            day_factor,
        }
    }

    /// Berechnet den Tageslicht-Vektor & -Farbton aus einem realen astronomischen
    /// Sonnenfenster (`sunrise_utc_min`, `sunset_utc_min` in `[0, 1440)`), inklusive
    /// 30-Minuten-Dämmerungs-Smoothstep und zyklischem Datums-Wraparound über `00:00 UTC`.
    pub fn from_solar_window(now_utc_min: f32, sunrise_utc_min: f32, sunset_utc_min: f32) -> Self {
        let wrap = |mut m: f32| {
            while m < 0.0 {
                m += 1440.0;
            }
            while m >= 1440.0 {
                m -= 1440.0;
            }
            m
        };
        let now = wrap(now_utc_min);
        let rise = wrap(sunrise_utc_min);
        let set = wrap(sunset_utc_min);
        let day_len = wrap(set - rise).max(1.0);
        let since_rise = wrap(now - rise);
        let until_rise = 1440.0 - since_rise;

        let n_dir = normalize3(0.0, -0.42, 0.91);
        let n_rgb = [1.00, 0.91, 0.78];

        let day_factor = if since_rise <= day_len {
            1.0
        } else if until_rise <= 30.0 {
            smoothstep(30.0, 0.0, until_rise)
        } else if since_rise <= day_len + 30.0 {
            1.0 - smoothstep(day_len, day_len + 30.0, since_rise)
        } else {
            0.0
        };

        if day_factor <= 0.001 {
            return Self {
                dir: n_dir,
                rgb: n_rgb,
                is_day: false,
                day_factor: 0.0,
            };
        }

        let s = clamp_f32(since_rise / day_len, 0.0, 1.0);
        let arc = sin_pi_01(s);
        let lx = lerp(-0.75, 0.75, s) + 0.18 * arc;
        let ly = lerp(-0.65, 0.55, s) - 0.42 * arc;
        let lz = 0.42 + 0.38 * arc;
        let d_dir = normalize3(lx, ly, lz);

        let d_rgb = if s <= 0.5 {
            let t = s * 2.0;
            [1.00, lerp(0.89, 0.99, t), lerp(0.72, 0.97, t)]
        } else {
            let t = (s - 0.5) * 2.0;
            [1.00, lerp(0.99, 0.82, t), lerp(0.97, 0.60, t)]
        };

        Self {
            dir: normalize3(
                lerp(n_dir[0], d_dir[0], day_factor),
                lerp(n_dir[1], d_dir[1], day_factor),
                lerp(n_dir[2], d_dir[2], day_factor),
            ),
            rgb: [
                lerp(n_rgb[0], d_rgb[0], day_factor),
                lerp(n_rgb[1], d_rgb[1], day_factor),
                lerp(n_rgb[2], d_rgb[2], day_factor),
            ],
            is_day: day_factor >= 0.5,
            day_factor,
        }
    }

    /// Beleuchtung bei Polartag / Mitternachtssonne.
    pub fn polar_day(now_utc_min: f32, solar_noon_utc_min: f32) -> Self {
        let mut diff = now_utc_min - solar_noon_utc_min;
        while diff < -720.0 {
            diff += 1440.0;
        }
        while diff > 720.0 {
            diff -= 1440.0;
        }
        let s = clamp_f32((diff + 720.0) / 1440.0, 0.0, 1.0);
        let arc = sin_pi_01(s);
        Self {
            dir: normalize3(
                lerp(-0.65, 0.65, s),
                lerp(-0.55, -0.25, arc),
                0.55 + 0.25 * arc,
            ),
            rgb: [1.00, 0.96, 0.88],
            is_day: true,
            day_factor: 1.0,
        }
    }

    /// Beleuchtung bei Polarnacht.
    pub fn polar_night() -> Self {
        Self {
            dir: normalize3(0.0, -0.42, 0.91),
            rgb: [1.00, 0.91, 0.78],
            is_day: false,
            day_factor: 0.0,
        }
    }

    /// Bequemer Konstruktor aus CMOS-RTC `(hour, minute)`.
    pub fn from_hm(hour: u8, minute: u8) -> Self {
        Self::from_minutes((hour as f32) * 60.0 + (minute as f32))
    }

    /// Kurzes Label für `COM1` und Telemetrie.
    pub const fn mode_label(self) -> &'static str {
        if self.is_day {
            "SUN"
        } else {
            "NIGHT"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solar_arc_moves_top_left_to_bottom_right_and_night_is_fixed() {
        let morning = LightingRig::from_hm(6, 0);
        let noon = LightingRig::from_hm(12, 0);
        let evening = LightingRig::from_hm(18, 0);
        let night = LightingRig::from_hm(23, 0);

        // 06:00: links-oben (-X, -Y)
        assert!(morning.is_day && morning.dir[0] < -0.5 && morning.dir[1] < -0.4);
        // 12:00: hohe Elevation (+Z groß)
        assert!(noon.is_day && noon.dir[2] > morning.dir[2] && noon.dir[2] > evening.dir[2]);
        // 18:00: rechts-unten (+X, +Y)
        assert!(evening.is_day && evening.dir[0] > 0.5 && evening.dir[1] > 0.3);
        // 23:00: Nachtmodus, oben hinter dem Benutzer (~0, -0.42, +0.91)
        assert!(!night.is_day);
        assert!(night.dir[0].abs() < 0.01 && night.dir[1] < -0.35 && night.dir[2] > 0.85);
    }
}
