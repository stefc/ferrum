//! 120-Hz-Subpixel-Scroll-Physik für den „Forge Glass“-Konsolen-Viewport (`#![forbid(unsafe_code)]`).
//!
//! Verhalten:
//! - **Kurzes Antippen (`Shift+Up`/`Shift+Down`):** Gleitet sanft exakt `1,0` visuelle Zeile
//!   (kein abrupter Ganzzeilen-Sprung).
//! - **Gedrückthalten (`Shift+Up`/`Shift+Down`):** Geht nach einer kurzen Ansprechzeit (`160 ms`)
//!   nahtlos in eine beschleunigende Bewegung über — von `1,4 Zeilen/s` kontinuierlich steigend
//!   bis maximal **`5,0 Zeilen/s`**.
//! - **Loslassen nach Halten:** Bremst nicht abrupt ab, sondern läuft über exponentielle Trägheit
//!   sanft nach (`~0,5–1,2 Zeilen` je nach Tempo) und rastet am Ende gestochen scharf auf einer
//!   ganzen Zeile ein.

#![forbid(unsafe_code)]

/// Maximale kontinuierliche Scroll-Geschwindigkeit beim Gedrückthalten (Zeilen/Sekunde).
pub const MAX_HOLD_SPEED_LPS: f32 = 5.0;

/// Sanfte Startgeschwindigkeit beim Übergang vom Tap in den Dauer-Hold (Zeilen/Sekunde).
pub const START_HOLD_SPEED_LPS: f32 = 1.4;

/// Haltedauer (s), ab der das gedrückte `Shift+Up`/`Shift+Down` in Dauer-Beschleunigung übergeht.
pub const HOLD_ENGAGE_DELAY_S: f32 = 0.16;

/// Rampenzeit (s) zum Beschleunigen von [`START_HOLD_SPEED_LPS`] bis [`MAX_HOLD_SPEED_LPS`].
pub const HOLD_RAMP_DURATION_S: f32 = 1.25;

/// Exponentielle Reibungskonstante (1/s) für den sanften Trägheits-Nachlauf nach dem Loslassen.
pub const COAST_FRICTION_PER_S: f32 = 4.2;

/// Nachführ-Steifigkeit (1/s) für Einzelschritte (`Tap`, `PageUp`/`PageDown`, Raster-Snap).
const TARGET_FOLLOW_RATE: f32 = 16.0;

/// Geschwindigkeits-Nachführ-Steifigkeit (1/s) im Hold-Antrieb (glättet Richtungs-/Rampenwechsel).
const VELOCITY_TRACK_RATE: f32 = 8.5;

/// Schwellwert (Zeilen/s), unterhalb dessen der Nachlauf weich auf die nächste ganze Zeile einrastet.
const SNAP_VELOCITY_EPS: f32 = 0.25;

/// Positions-Ruheschwelle (Zeilen), ab der ein Target als exakt erreicht gilt.
const POS_SETTLE_EPS: f32 = 0.004;

/// Schnelle `#![no_std]`-Approximation für `exp(-x)` (`x >= 0`), monoton fallend in `(0, 1]`.
#[inline]
fn exp_neg_approx(x: f32) -> f32 {
    if x <= 0.0 {
        return 1.0;
    }
    if x >= 12.0 {
        return 0.0;
    }
    // 4-fach halbierter (1 + y + y^2/2 + y^3/6)^-1 bzw. Padé-(2,2)-Ansatz über 4 Teilintervalle:
    // Für x ∈ [0, 12] ist y = x / 8 ∈ [0, 1.5]; (1 - y/2 + y^2/12) / (1 + y/2 + y^2/12) -> ^8.
    let y = x * 0.125;
    let y2 = y * y;
    let num = 1.0 - 0.5 * y + (1.0 / 12.0) * y2;
    let den = 1.0 + 0.5 * y + (1.0 / 12.0) * y2;
    let mut r = (num / den).clamp(0.0, 1.0);
    r *= r; // ^2
    r *= r; // ^4
    r *= r; // ^8
    r
}

#[inline]
fn round_nonneg(v: f32) -> f32 {
    if v <= 0.0 {
        0.0
    } else {
        (v + 0.5) as usize as f32
    }
}

#[inline]
fn abs_f32(v: f32) -> f32 {
    if v < 0.0 {
        -v
    } else {
        v
    }
}

/// Kontinuierlicher Subpixel-Scroll-Zustand des aktiven Konsolen-Viewports.
#[derive(Clone, Copy, Debug)]
pub struct SmoothScrollPhysics {
    /// Aktuelle visuelle Scroll-Position in Zeilen (`0.0` = ganz unten live).
    pos: f32,
    /// Aktuelle Geschwindigkeit in Zeilen/Sekunde (`> 0` = nach oben, `< 0` = nach unten).
    vel: f32,
    /// Optionales Ziel für Einzeltaps, `PageUp`/`PageDown`, Vim-Sprünge oder End-Snap.
    target: Option<f32>,
    /// Physisch gehaltene Richtung (`+1` = hoch, `-1` = runter, `0` = losgelassen).
    hold_dir: i8,
    /// Dauer (s), seit der `hold_dir != 0` ununterbrochen gehalten wird.
    hold_elapsed_s: f32,
    /// `true`, sobald der aktuelle Hold in den kontinuierlichen Geschwindigkeitsmodus gewechselt hat.
    hold_engaged: bool,
}

impl Default for SmoothScrollPhysics {
    fn default() -> Self {
        Self::new()
    }
}

impl SmoothScrollPhysics {
    /// Erstellt einen ruhenden Scroll-Zustand am unteren Ende (`0.0`).
    pub const fn new() -> Self {
        Self {
            pos: 0.0,
            vel: 0.0,
            target: None,
            hold_dir: 0,
            hold_elapsed_s: 0.0,
            hold_engaged: false,
        }
    }

    /// Aktuelle fließende Scroll-Position in visuellen Zeilen (`>= 0.0`).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn pos(&self) -> f32 {
        self.pos
    }

    /// Aktuelle Scroll-Geschwindigkeit in visuellen Zeilen pro Sekunde.
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn velocity(&self) -> f32 {
        self.vel
    }

    /// `true`, solange noch Bewegung, Nachlauf oder Halten aktiv ist.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.hold_dir != 0 || abs_f32(self.vel) > 0.005 || self.target.is_some()
    }

    /// Gerundeter Ganzzeilen-Scroll-Versatz (für `[-NL]`-Badge & `TtySessionServer`-Sync).
    #[inline]
    pub fn rounded_rows(&self) -> usize {
        if self.pos <= 0.0 {
            0
        } else {
            (self.pos + 0.5) as usize
        }
    }

    /// Gesamter gerundeter Pixel-Scroll-Versatz (für `Dirty`-Erkennung bei 120 Hz).
    #[inline]
    pub fn total_scroll_px(&self, cell_h: usize) -> usize {
        if self.pos <= 0.0 || cell_h == 0 {
            0
        } else {
            (self.pos * cell_h as f32 + 0.5) as usize
        }
    }

    /// Zerlegt [`Self::pos`] lückenlos in `(base_row, sub_px)` mit `sub_px ∈ [0, cell_h)`.
    ///
    /// An jeder Ganzzahl-Grenze gilt: `(r, cell_h - 1)` → `(r + 1, 0)` ohne Sprung!
    #[inline]
    pub fn visual_row_and_sub_px(&self, cell_h: usize) -> (usize, i32) {
        if self.pos <= 0.0 || cell_h == 0 {
            return (0, 0);
        }
        let total_px = self.total_scroll_px(cell_h);
        (total_px / cell_h, (total_px % cell_h) as i32)
    }

    /// Relativer sanfter Scroll-Schritt (z. B. `Shift+Up` Tap = `+1.0`, `PageUp` = `+page`).
    pub fn nudge_lines(&mut self, delta: f32, max_scroll: f32) {
        let max_s = if max_scroll > 0.0 { max_scroll } else { 0.0 };
        let base = self.target.unwrap_or(self.pos);
        let next = (base + delta).clamp(0.0, max_s);
        self.target = Some(next);
        self.vel = 0.0;
        self.hold_engaged = false;
    }

    /// Gleitet sanft zu einer absoluten Scroll-Position (`0.0` = ganz unten, `max_scroll` = ganz oben).
    pub fn scroll_to(&mut self, target_pos: f32, max_scroll: f32) {
        let max_s = if max_scroll > 0.0 { max_scroll } else { 0.0 };
        self.target = Some(target_pos.clamp(0.0, max_s));
        self.vel = 0.0;
        self.hold_dir = 0;
        self.hold_elapsed_s = 0.0;
        self.hold_engaged = false;
    }

    /// Setzt die Position unmittelbar auf einen Ganzzeilen-Offset (z. B. beim Session-Wechsel).
    pub fn sync_from_offset(&mut self, offset: usize) {
        self.pos = offset as f32;
        self.vel = 0.0;
        self.target = None;
        self.hold_dir = 0;
        self.hold_elapsed_s = 0.0;
        self.hold_engaged = false;
    }

    /// Springt sofort ans untere Ende (`0.0`, z. B. bei `clear`).
    pub fn jump_to_bottom(&mut self) {
        self.sync_from_offset(0);
    }

    /// Aktualisiert den physischen Hold-Zustand (`+1` = `Shift+Up`, `-1` = `Shift+Down`, `0` = losgelassen).
    pub fn set_hold_dir(&mut self, dir: i8) {
        let clamped = dir.clamp(-1, 1);
        if clamped == self.hold_dir {
            return;
        }
        if clamped == 0 {
            // Losgelassen: War der kontinuierliche Hold aktiv, bleibt `self.vel` erhalten
            // für den sanften Trägheits-Nachlauf! Bei kurzem Tap bleibt `self.target` aktiv.
            self.hold_dir = 0;
            self.hold_elapsed_s = 0.0;
            self.hold_engaged = false;
        } else {
            self.hold_dir = clamped;
            self.hold_elapsed_s = 0.0;
            self.hold_engaged = false;
        }
    }

    /// Berechnet die gewünschte Hold-Geschwindigkeit (Zeilen/s) für die bisherige Haltedauer.
    #[inline]
    fn desired_hold_speed(hold_after_engage_s: f32) -> f32 {
        let t = (hold_after_engage_s / HOLD_RAMP_DURATION_S).clamp(0.0, 1.0);
        // Sanfte Ease-In-Out-Rampe von START_HOLD_SPEED_LPS bis exakt MAX_HOLD_SPEED_LPS (5.0).
        let smooth = t * t * (3.0 - 2.0 * t);
        let speed = START_HOLD_SPEED_LPS + (MAX_HOLD_SPEED_LPS - START_HOLD_SPEED_LPS) * smooth;
        speed.min(MAX_HOLD_SPEED_LPS)
    }

    /// Schreitet die Scroll-Physik um `dt_s` Sekunden weiter (frame-unabhängig, 120-Hz-optimiert).
    pub fn step(&mut self, dt_s: f32, max_scroll: f32) {
        let max_s = if max_scroll > 0.0 { max_scroll } else { 0.0 };
        let dt = dt_s.clamp(0.0005, 0.05);

        if max_s <= 0.0 {
            self.pos = 0.0;
            self.vel = 0.0;
            self.target = None;
            return;
        }

        if self.pos > max_s {
            self.pos = max_s;
            if self.vel > 0.0 {
                self.vel = 0.0;
            }
            if let Some(t) = self.target {
                self.target = Some(t.min(max_s));
            }
        }

        // 1. Aktives Gedrückthalten (`Shift+Up` / `Shift+Down`):
        if self.hold_dir != 0 {
            self.hold_elapsed_s += dt;
            if self.hold_elapsed_s >= HOLD_ENGAGE_DELAY_S {
                if !self.hold_engaged {
                    self.hold_engaged = true;
                    self.target = None;
                    let dir_f = self.hold_dir as f32;
                    // Nahtloses Übernehmen ohne Geschwindigkeits-Delle.
                    if self.vel * dir_f < START_HOLD_SPEED_LPS {
                        self.vel = dir_f * START_HOLD_SPEED_LPS;
                    }
                }
                let ramp_t = self.hold_elapsed_s - HOLD_ENGAGE_DELAY_S;
                let desired = (self.hold_dir as f32) * Self::desired_hold_speed(ramp_t);
                let alpha = 1.0 - exp_neg_approx(VELOCITY_TRACK_RATE * dt);
                self.vel += (desired - self.vel) * alpha;
                self.vel = self.vel.clamp(-MAX_HOLD_SPEED_LPS, MAX_HOLD_SPEED_LPS);
                self.pos += self.vel * dt;
                self.clamp_bounds(max_s);
                return;
            }
        }

        // 2. Ziel-Nachführung (kurzer 1-Zeilen-Tap, PageUp/PageDown, Vim-Sprung oder End-Snap):
        if let Some(tgt) = self.target {
            let clamped_tgt = tgt.clamp(0.0, max_s);
            let diff = clamped_tgt - self.pos;
            if abs_f32(diff) <= POS_SETTLE_EPS {
                self.pos = clamped_tgt;
                self.vel = 0.0;
                self.target = None;
            } else {
                let alpha = 1.0 - exp_neg_approx(TARGET_FOLLOW_RATE * dt);
                let step_delta = diff * alpha;
                self.pos += step_delta;
                self.vel = step_delta / dt;
            }
            self.clamp_bounds(max_s);
            return;
        }

        // 3. Sanfter Trägheits-Nachlauf (Inertia) nach dem Loslassen:
        if abs_f32(self.vel) > 0.0 {
            self.pos += self.vel * dt;
            let decay = exp_neg_approx(COAST_FRICTION_PER_S * dt);
            self.vel *= decay;

            if abs_f32(self.vel) < SNAP_VELOCITY_EPS {
                // Weich in die nächste ganze Zeile (leicht in Bewegungsrichtung) einrasten.
                let bias = if self.vel > 0.0 {
                    0.20
                } else if self.vel < 0.0 {
                    -0.20
                } else {
                    0.0
                };
                let snap = round_nonneg((self.pos + bias).clamp(0.0, max_s)).clamp(0.0, max_s);
                self.vel = 0.0;
                self.target = Some(snap);
            }
            self.clamp_bounds(max_s);
        }
    }

    #[inline]
    fn clamp_bounds(&mut self, max_s: f32) {
        if self.pos <= 0.0 {
            self.pos = 0.0;
            if self.vel < 0.0 {
                self.vel = 0.0;
            }
            if self.target.is_some_and(|t| t <= 0.0) {
                self.target = None;
            }
        } else if self.pos >= max_s {
            self.pos = max_s;
            if self.vel > 0.0 {
                self.vel = 0.0;
            }
            if self.target.is_some_and(|t| t >= max_s) {
                self.target = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_tap_glides_smoothly_to_exact_one_line() {
        let mut s = SmoothScrollPhysics::new();
        s.nudge_lines(1.0, 50.0);
        // Nach 1 Frame (8,3 ms @ 120 Hz) bewegt sich die Position nur einen Bruchteil (kein Sprung!).
        s.step(1.0 / 120.0, 50.0);
        assert!(s.pos() > 0.05 && s.pos() < 0.35, "pos={}", s.pos());
        assert!(s.is_animating());

        // Nach ~500 ms (60 Frames @ 120 Hz) sauber auf exakt 1,0 eingerastet.
        for _ in 0..80 {
            s.step(1.0 / 120.0, 50.0);
        }
        assert_eq!(s.visual_row_and_sub_px(26), (1, 0));
        assert!(!s.is_animating());
    }

    #[test]
    fn holding_accelerates_smoothly_up_to_5_lines_per_sec_and_coasts_after_release() {
        let mut s = SmoothScrollPhysics::new();
        let dt = 1.0 / 120.0;

        // Taste gedrückt: 1-Zeilen-Tap + Hold starten.
        s.nudge_lines(1.0, 100.0);
        s.set_hold_dir(1);

        // 0,35 s halten -> Geschwindigkeit noch moderat unterhalb des Maximums.
        for _ in 0..42 {
            s.step(dt, 100.0);
        }
        let v_early = s.velocity();
        assert!(
            v_early > 1.2 && v_early < 3.5,
            "Fruehe Hold-Geschwindigkeit sollte moderat sein, got {v_early}"
        );

        // Weitere 1,5 s halten -> beschleunigt bis exakt <= 5,0 Zeilen/s.
        let mut max_seen_v = 0.0f32;
        for _ in 0..180 {
            s.step(dt, 100.0);
            if s.velocity() > max_seen_v {
                max_seen_v = s.velocity();
            }
        }
        assert!(
            max_seen_v <= MAX_HOLD_SPEED_LPS + 0.01,
            "Maximalgeschwindigkeit 5.0 lps ueberschritten: {max_seen_v}"
        );
        assert!(
            s.velocity() > 4.7,
            "Sollte nach 1,8 s nahe 5.0 lps laufen, got {}",
            s.velocity()
        );
        let pos_at_release = s.pos();

        // Jetzt loslassen -> darf NICHT sofort stehenbleiben, sondern weich nachscrollen!
        s.set_hold_dir(0);
        s.step(dt, 100.0);
        assert!(
            s.velocity() > 4.0,
            "Darf direkt nach Loslassen nicht sofort 0 sein, got {}",
            s.velocity()
        );

        // 1,0 s auslaufen lassen.
        for _ in 0..120 {
            s.step(dt, 100.0);
        }
        let coast_dist = s.pos() - pos_at_release;
        assert!(
            coast_dist > 0.4 && coast_dist < 2.2,
            "Sanfter Nachlauf erwartet (0.4..2.2 Zeilen), got {coast_dist}"
        );
        assert!(!s.is_animating(), "Muss nach Nachlauf ruhig stehen");
        assert_eq!(
            s.visual_row_and_sub_px(26).1,
            0,
            "Muss am Ende sauber im Zeilenraster einrasten"
        );
    }

    #[test]
    fn subpixel_decomposition_is_continuous_across_integer_row_boundary() {
        let mut s = SmoothScrollPhysics::new();
        let cell_h = 26usize;
        s.pos = 0.99;
        assert_eq!(s.visual_row_and_sub_px(cell_h), (1, 0));
        s.pos = 0.96;
        assert_eq!(s.visual_row_and_sub_px(cell_h), (0, 25));
        s.pos = 1.00;
        assert_eq!(s.visual_row_and_sub_px(cell_h), (1, 0));
        s.pos = 1.04;
        assert_eq!(s.visual_row_and_sub_px(cell_h), (1, 1));
    }
}
