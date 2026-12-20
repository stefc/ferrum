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
