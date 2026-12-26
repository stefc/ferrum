//! Hardwarefreie Klangsynthese (`#![no_std]`, 48 kHz, 16-Bit-Stereo-PCM).
//!
//! Enthält den Startup-Chime (F#-Akkord) und den `PcmSource`-Adapter für
//! [`crate::audio_dt::Song`].

use crate::audio_dt::{Song, CHANNELS, SAMPLE_RATE as DT_SAMPLE_RATE};
use crate::PcmSource;

/// Abtastrate der Startup-Chime-Synthese in Hertz.
pub const SAMPLE_RATE: usize = DT_SAMPLE_RATE;
/// Dauer des Startup-Chimes in Sekunden.
pub const DURATION_SECS: usize = 3;
/// Gesamtzahl der Stereo-Frames des Startup-Chimes.
pub const TOTAL_SAMPLES: usize = SAMPLE_RATE * DURATION_SECS;

/// Eine einzelne Stimme (Oszillator).
struct Voice {
    freq: f32,
    amp: f32,
    phase: f32, // 0.0 bis 1.0
}

/// Sehr schnelle, `#![no_std]`-taugliche Sinus-Approximation.
/// Erwartet `x` im Bereich `[0.0, 1.0)` (entspricht `0` bis `2*PI`).
#[inline(always)]
fn fast_sin(x: f32) -> f32 {
    let t = x - 0.5;
    let y = 16.0 * t * (0.5 - abs_f32(t));
    0.225 * (y * abs_f32(y) - y) + y
}

#[inline(always)]
fn abs_f32(x: f32) -> f32 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

/// Füllt einen 16-Bit-PCM-Puffer (Stereo interleaved: `[L, R, L, R, ...]`).
/// `buffer.len()` sollte mindestens `TOTAL_SAMPLES * 2` sein.
pub fn generate_startup_chime(buffer: &mut [i16]) {
    let mut voices = [
        Voice {
            freq: 92.50,
            amp: 0.30,
            phase: 0.0,
        }, // F#2 (tiefes Fundament)
        Voice {
            freq: 138.59,
            amp: 0.22,
            phase: 0.0,
        }, // C#3 (Quinte)
        Voice {
            freq: 185.00,
            amp: 0.20,
            phase: 0.0,
        }, // F#3
        Voice {
            freq: 233.08,
            amp: 0.14,
            phase: 0.0,
        }, // A#3 (große Terz)
        Voice {
            freq: 277.18,
            amp: 0.10,
            phase: 0.0,
        }, // C#4
        Voice {
            freq: 369.99,
            amp: 0.06,
            phase: 0.0,
        }, // F#4 (Glanz)
    ];

    let dt = 1.0 / (SAMPLE_RATE as f32);
    let attack_samples = (0.04 * SAMPLE_RATE as f32) as usize;
    let mut env_decay: f32 = 1.0;
    let decay_factor: f32 = 0.999968;

    let frames = (buffer.len() / CHANNELS).min(TOTAL_SAMPLES);

    for i in 0..frames {
        let attack = if i < attack_samples {
            (i as f32) / (attack_samples as f32)
        } else {
            1.0
        };
        let envelope = attack * env_decay;
        env_decay *= decay_factor;

        let mut sample_f32 = 0.0;
        for v in voices.iter_mut() {
            sample_f32 += fast_sin(v.phase) * v.amp;
            v.phase += v.freq * dt;
            if v.phase >= 1.0 {
                v.phase -= 1.0;
            }
        }

        let out = (sample_f32 * envelope * (26_000.0 / 3.0)).clamp(-32_767.0, 32_767.0) as i16;
        let idx = i * CHANNELS;
        buffer[idx] = out;
        buffer[idx + 1] = out;
    }
}

impl PcmSource for Song {
    fn sample_rate(&self) -> u32 {
        DT_SAMPLE_RATE as u32
    }

    fn channels(&self) -> u16 {
        CHANNELS as u16
    }

    fn render_i16(&mut self, out: &mut [i16]) {
        self.render(out);
    }
}

/// Gesamtdauer des akustischen `Esc`-Boot-Feedbacks in Stereo-Frames (`220 ms` @ `48 kHz`).
pub const ESC_FEEDBACK_FRAMES: usize = (SAMPLE_RATE * 220) / 1000;
/// Umschaltpunkt zwischen erstem Ton (`F#4`) und zweitem Ton (`C#5`) (`90 ms`).
const ESC_FEEDBACK_SPLIT_FRAME: usize = (SAMPLE_RATE * 90) / 1000;
/// Linearer Attack (`5 ms` = `240` Frames) gegen Einschalt-Knackser.
const ESC_FEEDBACK_ATTACK_FRAMES: usize = (SAMPLE_RATE * 5) / 1000;
/// Sanfter Ausklang am Ende (`20 ms` = `960` Frames) bis exakt `0`.
const ESC_FEEDBACK_TAIL_FRAMES: usize = (SAMPLE_RATE * 20) / 1000;
/// Pegelbegrenzung (`~-22 dBFS`) für dezentes Bestätigungsfeedback.
const ESC_FEEDBACK_MASTER_GAIN: f32 = 0.08;

/// Kompakter, allokationsfreier Zwei-Ton-Sägezahn-Chirp (`F#4` -> `C#5`, `220 ms`)
/// für das akustische `Esc`-Boot-Feedback.
///
/// Nutzt ausschließlich skalare `f32`-Arithmetik (Core-2-Duo-sicher, kein AVX/SSE4.1,
/// kein `alloc`).
pub struct EscFeedbackSynth {
    frame: usize,
    phase: f32,
    lp_state: f32,
    env1: f32,
    env2: f32,
}

impl Default for EscFeedbackSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl EscFeedbackSynth {
    /// Erzeugt einen neuen `Esc`-Feedback-Synthesizer ab Frame `0`.
    pub const fn new() -> Self {
        Self {
            frame: 0,
            phase: 0.0,
            lp_state: 0.0,
            env1: 1.0,
            env2: 1.0,
        }
    }

    /// Gibt `true` zurück, sobald alle `10_560` Stereo-Frames (`220 ms`) erzeugt wurden.
    #[inline]
    pub const fn is_finished(&self) -> bool {
        self.frame >= ESC_FEEDBACK_FRAMES
    }
}

impl PcmSource for EscFeedbackSynth {
    fn sample_rate(&self) -> u32 {
        DT_SAMPLE_RATE as u32
    }

    fn channels(&self) -> u16 {
        CHANNELS as u16
    }

    fn render_i16(&mut self, out: &mut [i16]) {
        let frames = out.len() / CHANNELS;
        let dt = 1.0 / (SAMPLE_RATE as f32);
        // Sanfter Einpol-Tiefpass gegen harte Sägezahn-Obertöne.
        const LP_ALPHA: f32 = 0.14;
        // Exponentieller Decay je Phase (~90 ms und ~130 ms).
        const DECAY_PHASE1: f32 = 0.99968;
        const DECAY_PHASE2: f32 = 0.99952;

        for i in 0..frames {
            let idx = i * CHANNELS;
            if self.frame >= ESC_FEEDBACK_FRAMES {
                out[idx] = 0;
                out[idx + 1] = 0;
                continue;
            }

            let (freq, env) = if self.frame < ESC_FEEDBACK_SPLIT_FRAME {
                let attack = if self.frame < ESC_FEEDBACK_ATTACK_FRAMES {
                    (self.frame as f32) / (ESC_FEEDBACK_ATTACK_FRAMES as f32)
                } else {
                    1.0
                };
                let e = attack * self.env1;
                self.env1 *= DECAY_PHASE1;
                (369.99, e) // F#4
            } else {
                let local = self.frame - ESC_FEEDBACK_SPLIT_FRAME;
                let attack = if local < ESC_FEEDBACK_ATTACK_FRAMES {
                    (local as f32) / (ESC_FEEDBACK_ATTACK_FRAMES as f32)
                } else {
                    1.0
                };
                let rem = ESC_FEEDBACK_FRAMES - self.frame;
                let tail = if rem < ESC_FEEDBACK_TAIL_FRAMES {
                    (rem as f32) / (ESC_FEEDBACK_TAIL_FRAMES as f32)
                } else {
                    1.0
                };
                let e = attack * self.env2 * tail;
                self.env2 *= DECAY_PHASE2;
                (554.37, e) // C#5
            };

            let saw = 2.0 * self.phase - 1.0;
            let sine = fast_sin(self.phase);
            let raw = 0.55 * saw + 0.45 * sine;
            self.lp_state += LP_ALPHA * (raw - self.lp_state);

            self.phase += freq * dt;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }

            let sample = (self.lp_state * env * ESC_FEEDBACK_MASTER_GAIN * 32_767.0)
                .clamp(-4096.0, 4096.0) as i16;
            out[idx] = sample;
            out[idx + 1] = sample;
            self.frame += 1;
        }

        // Ungerades Rest-Sample (falls `out.len()` nicht gerade ist) sauber nullen.
        if !out.len().is_multiple_of(CHANNELS) {
            out[out.len() - 1] = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esc_feedback_synth_starts_and_ends_at_zero_without_clipping() {
        let mut synth = EscFeedbackSynth::new();
        assert!(!synth.is_finished());

        let total_frames = ESC_FEEDBACK_FRAMES + 256;
        let mut pcm = vec![0i16; total_frames * CHANNELS];
        synth.render_i16(&mut pcm);
        assert!(synth.is_finished());

        // Kein Einschalt-Knacks.
        assert_eq!(pcm[0], 0);
        assert_eq!(pcm[1], 0);

        // Kein Clipping, Energie in beiden Phasen (`F#4` und `C#5`).
        let mut peak: i16 = 0;
        let mut energy_p1: u64 = 0;
        let mut energy_p2: u64 = 0;
        for f in 0..ESC_FEEDBACK_FRAMES {
            let s = pcm[f * CHANNELS];
            let mag = s.unsigned_abs();
            assert!(mag <= 4096, "Sample {} außerhalb ±4096 bei Frame {}", s, f);
            if mag as i16 > peak {
                peak = mag as i16;
            }
            if f < ESC_FEEDBACK_SPLIT_FRAME {
                energy_p1 += (mag as u64) * (mag as u64);
            } else {
                energy_p2 += (mag as u64) * (mag as u64);
            }
        }
        assert!(peak > 500, "Peak unerwartet leise: {}", peak);
        assert!(energy_p1 > 0, "Phase 1 (F#4) hat keine Energie");
        assert!(energy_p2 > 0, "Phase 2 (C#5) hat keine Energie");

        // Exakte Nullen ab Frame 10_560.
        for f in ESC_FEEDBACK_FRAMES..total_frames {
            assert_eq!(pcm[f * CHANNELS], 0, "Ungleich 0 bei Frame {}", f);
            assert_eq!(pcm[f * CHANNELS + 1], 0, "Ungleich 0 bei Frame {}", f);
        }
    }
}
