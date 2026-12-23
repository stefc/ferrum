//! Physikalisches Slide-In- & Magnet-Rastfeld-Modell (`MagneticSpringDamper`).
//!
//! Zweistufige Starrkörper- & Wirbelstrom-Differentialgleichung aus
//! Abschnitt 4.6 von `docs/terminal-console-plan.md`:
//! 1. Ballistischer Gleit-Einschub vom oberen Bildschirmrand (`y(0) = -H - 10 px`)
//! 2. Trägheits-Overshoot (`~22..24 px` über die Mittelposition hinaus)
//! 3. Magnetischer Snap-Back & Kupfer-Wirbelstrom-Lock auf `y_target`

use crate::math::{abs_f32, clamp_f32, max_f32, round_f32_to_i32, sqrt_f32};

/// Fester Integrations-Substep (`0.5 ms`) für deterministische, jitterfreie Bewegung.
pub const PHYSICS_SUBSTEP_S: f32 = 0.0005;

/// Dauer des Kupfer-Induktionsschimmers nach dem Einrasten (`140 ms`).
pub const LOCK_PULSE_DURATION_S: f32 = 0.140;

/// Zweistufiges Feder-Dämpfer-System mit nichtlinearem Neodym-Magnetfeld.
#[derive(Clone, Copy, Debug)]
pub struct MagneticSpringDamper {
    pub panel_h: f32,
    pub y_target: f32,
    pub scale: f32,
    pub y: f32,
    pub v: f32,
    pub elapsed_s: f32,
    pub settled: bool,
    pub lock_pulse_s: f32,
}

impl MagneticSpringDamper {
    /// Erzeugt einen neuen Slide-In-Regler für `panel_h` nach `y_target`.
    /// `scale` ist `1.0` für Non-Retina (`1280×800`) und `2.0` für Retina (`2560×1600`).
    pub fn new(panel_h: f32, y_target: f32, scale: f32) -> Self {
        let mut s = Self {
            panel_h,
            y_target,
            scale: max_f32(scale, 0.5),
            y: 0.0,
            v: 0.0,
            elapsed_s: 0.0,
            settled: false,
            lock_pulse_s: 0.0,
        };
        s.reset();
        s
    }

    /// Startet den Slide-In erneut vom oberen Bildschirmrand.
    pub fn reset(&mut self) {
        self.y = -self.panel_h - 10.0 * self.scale;
        self.v = 1320.0 * self.scale;
        self.elapsed_s = 0.0;
        self.settled = false;
        self.lock_pulse_s = 0.0;
    }

    /// Integriert die Differentialgleichung um `dt_s` Sekunden und liefert `round(y)`.
    pub fn step_dt(&mut self, dt_s: f32) -> i32 {
        let mut rem = clamp_f32(dt_s, 0.0, 0.100);
        if self.settled {
            if self.lock_pulse_s > 0.0 {
                self.lock_pulse_s = max_f32(0.0, self.lock_pulse_s - rem);
            }
            self.elapsed_s += rem;
            return round_f32_to_i32(self.y_target);
        }

        let k_far = 68.0f32;
        let c_air = 9.5f32;
        let k_mag = 620.0f32;
        let r_mag = 44.0f32 * self.scale;
        let c_eddy = 22.5f32;
        let r_eddy = 18.0f32 * self.scale;

        while rem > 0.0 {
            let h = if rem > PHYSICS_SUBSTEP_S {
                PHYSICS_SUBSTEP_S
            } else {
                rem
            };
            rem -= h;
            self.elapsed_s += h;

            let dy = self.y - self.y_target;
            let f_guide = -k_far * dy - c_air * self.v;

            let g_in = max_f32(0.0, -dy - 12.0 * self.scale) / (30.0 * self.scale);
            let g = 1.0 / (1.0 + g_in * g_in);

            let rm_ratio = dy / r_mag;
            let rm_base = 1.0 + rm_ratio * rm_ratio;
            // (rm_base)^0.75 = sqrt(rm_base * sqrt(rm_base)) ohne `powf`.
            let rm_pow = sqrt_f32(rm_base * sqrt_f32(rm_base));

            let re_ratio = dy / r_eddy;
            let eddy_denom = 1.0 + re_ratio * re_ratio;

            let f_mag = g * (-k_mag * (dy / rm_pow) - c_eddy * (self.v / eddy_denom));
            let acc = f_guide + f_mag;

            // Semi-impliziter Euler (symplektisch, stabil bei steifem Magnet-Nahfeld).
            self.v += acc * h;
            self.y += self.v * h;

            if self.elapsed_s > 0.24
                && abs_f32(self.y - self.y_target) < 0.75 * self.scale
                && abs_f32(self.v) < 6.0 * self.scale
            {
                self.y = self.y_target;
                self.v = 0.0;
                self.settled = true;
                self.lock_pulse_s = LOCK_PULSE_DURATION_S;
                break;
            }
        }

        round_f32_to_i32(self.y)
    }

    /// Normierte Intensität des kurzen Kupfer-Induktionsschimmers (`0.0..=1.0`).
    #[inline]
    pub fn lock_pulse(&self) -> f32 {
        if self.lock_pulse_s <= 0.0 {
            0.0
        } else {
            clamp_f32(self.lock_pulse_s / LOCK_PULSE_DURATION_S, 0.0, 1.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnetic_slide_in_exhibits_overshoot_snapback_and_lock() {
        let panel_h = 728.0f32;
        let y_target = 36.0f32;
        let mut s = MagneticSpringDamper::new(panel_h, y_target, 1.0);

        let mut max_y = s.y;
        let mut min_after_peak = f32::MAX;
        let mut saw_peak = false;
        let mut y_100 = s.y;
        let mut y_700 = s.y;

        for ms in 1..=700 {
            s.step_dt(0.001);
            if ms == 100 {
                y_100 = s.y;
            }
            if s.y > max_y {
                max_y = s.y;
            } else if max_y > y_target + 10.0 {
                saw_peak = true;
            }
            if saw_peak && s.y < min_after_peak {
                min_after_peak = s.y;
            }
            if ms == 700 {
                y_700 = s.y;
            }
        }

        // 1. Bei 100 ms noch klar oberhalb von Scanline 0 (Top-Clipping via SPRLINOFF).
        assert!(y_100 < 0.0, "expected y(100ms) < 0, got {y_100}");
        // 2. Echter Trägheits-Overshoot über die Mitte hinaus, ohne Unten anzustoßen (< 72 px).
        assert!(
            max_y > y_target + 12.0 && max_y < 72.0,
            "unexpected overshoot max_y={max_y} (target={y_target})"
        );
        // 3. Magnetischer Snap-Back & Lock-In bei y_target innerhalb <= 700 ms.
        assert!(
            abs_f32(y_700 - y_target) < 0.8,
            "expected lock at {y_target}, got {y_700}"
        );
        assert!(s.settled);
    }
}
