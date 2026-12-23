//! D.T. – prozedurales Instrumental für 48 kHz, Stereo, i16.
//! Keine externen Crates, keine Samples, keine Heap-Allokationen.
//! Eine Instanz von Song behalten und für jeden neuen Block render() aufrufen.

#![allow(dead_code, clippy::all)]

    /// Runtime-Umschalter für AVX 1.0 in `x86_64`-Builds ohne globales `+avx`
    /// (darf erst auf `true` gesetzt werden, nachdem `CR4.OSXSAVE` und `XCR0 |= 0x7` aktiv sind).
    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx")))]
    static RUNTIME_AVX_ENABLED: core::sync::atomic::AtomicBool =
        core::sync::atomic::AtomicBool::new(false);

    /// Aktiviert den Runtime-AVX-Pfad nach erfolgter CPU- und `XCR0`-Prüfung.
    #[inline]
    pub fn set_runtime_avx(enabled: bool) {
        #[cfg(all(target_arch = "x86_64", not(target_feature = "avx")))]
        {
            RUNTIME_AVX_ENABLED.store(enabled, core::sync::atomic::Ordering::Release);
        }
        #[cfg(not(all(target_arch = "x86_64", not(target_feature = "avx"))))]
        {
            let _ = enabled;
        }
    }

    #[inline(always)]
    fn has_runtime_avx() -> bool {
        #[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
        {
            true
        }
        #[cfg(all(target_arch = "x86_64", not(target_feature = "avx")))]
        {
            RUNTIME_AVX_ENABLED.load(core::sync::atomic::Ordering::Acquire)
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            false
        }
    }

pub const SAMPLE_RATE: usize = 48_000;
pub const CHANNELS: usize = 2;
pub const SONG_FRAMES: usize = 173_898 * 48;
/// Startposition für den Boot-Einstieg: 105 ms (4 ms vor dem ersten Schlag bei 109 ms).
pub const BOOT_START_FRAME: usize = 105 * 48;
pub const TRACKS: usize = 9;

// Die beiden alten Konstanten beschreiben weiterhin einen Dreisekundenpuffer.
pub const DURATION_SECS: usize = 3;
pub const TOTAL_SAMPLES: usize = SAMPLE_RATE * DURATION_SECS;

pub const BASS: usize = 0;
pub const LEFT: usize = 1;
pub const RIGHT: usize = 2;
pub const LEAD: usize = 3;
pub const KICK: usize = 4;
pub const SNARE: usize = 5;
pub const TOMS: usize = 6;
pub const HAT: usize = 7;
pub const CRASH: usize = 8;
pub const NAMES: [&str; TRACKS] = [
    "bass", "gitarre_links", "gitarre_rechts", "lead", "kick",
    "snare", "toms", "hihat", "crash",
];

const ONE: usize = 0;
const MAJ: usize = 1;
const POWER: usize = 2;
const SUS: usize = 3;
const TRIAD: usize = 4;
const MIN6: usize = 5;
const SINGLE: usize = 6;
const TIE: usize = 7;
const PEDAL: usize = 8;

// Saitenverhältnisse pro Griff. Eine Null lässt die Saite stumm.
const FRETS: [[f32; 5]; 7] = [
    [1.0, 0.0, 0.0, 0.0, 0.0],
    [1.0, 1.4983, 2.0, 2.51984, 0.0],
    [1.0, 1.4983, 2.0, 0.0, 0.0],
    [1.0, 1.33484, 1.7818, 2.0, 0.0],
    [1.0, 1.25992, 1.4983, 2.0, 0.0],
    [1.0, 1.18921, 1.5874, 2.0, 0.0],
    [1.0, 0.0, 0.0, 0.0, 0.0],
];
const TUNING: [[f32; 5]; 3] = [
    [0.9969, 0.9978, 0.9954, 0.9967, 1.0],
    [1.0045, 1.0061, 1.0053, 1.0036, 1.0],
    [0.9988, 0.9997, 0.9981, 1.0012, 1.0],
];
const WEIGHTS: [f32; 5] = [1.0, 0.84, 0.75, 0.59, 0.45];
const WEIGHTS8: [f32; 8] = [1.0, 0.84, 0.75, 0.59, 0.45, 0.0, 0.0, 0.0];
const BASS_MUL8: [f32; 8] = [1.0, 2.001, 3.006, 4.012, 5.025, 0.0, 0.0, 0.0];

// Vorberechnete Saitenverhältnisse (FRETS * TUNING) für AVX-Vektorisierung.
const fn build_guitar_freq_mul() -> [[[f32; 8]; 7]; 3] {
    let mut out = [[[0.0; 8]; 7]; 3];
    let mut m = 0;
    while m < 3 {
        let mut s = 0;
        while s < 7 {
            let mut j = 0;
            while j < 5 {
                out[m][s][j] = FRETS[s][j] * TUNING[m][j];
                j += 1;
            }
            s += 1;
        }
        m += 1;
    }
    out
}

const fn build_guitar_lag() -> [[f32; 8]; 3] {
    let spreads = [91.0_f32, 117.0_f32, 72.0_f32];
    let mut out = [[0.0; 8]; 3];
    let mut m = 0;
    while m < 3 {
        let mut j = 0;
        while j < 5 {
            out[m][j] = j as f32 * spreads[m];
            j += 1;
        }
        m += 1;
    }
    out
}

const GUITAR_FREQ_MUL: [[[f32; 8]; 7]; 3] = build_guitar_freq_mul();
const GUITAR_LAG: [[f32; 8]; 3] = build_guitar_lag();

// Feste Song-Abschnittsgrenzen für verzweigungsfreies Chunking in `Song::render`.
const SEC_BOOST_1_START: usize = 46_400 * 48;
const SEC_BOOST_1_END: usize = 66_150 * 48;
const SEC_BOOST_2_START: usize = 74_600 * 48;
const SEC_BOOST_2_END: usize = 94_430 * 48;
const SEC_MUFFLED_START: usize = 118_000 * 48;
const SEC_FADE_START: usize = 138_850 * 48;
const SECTION_BOUNDS: [usize; 6] = [
    SEC_BOOST_1_START,
    SEC_BOOST_1_END,
    SEC_BOOST_2_START,
    SEC_BOOST_2_END,
    SEC_MUFFLED_START,
    SEC_FADE_START,
];
const CHUNK_FRAMES: usize = 64;

/// Pro Box sechs Biquads mit `b0, b1, b2, a1, a2` bei 48 kHz.
/// Hochpass, Mittenabsenkung, zwei Präsenzbänder und zwei Tiefpässe.
/// Kann offline über `tools/audio-ddsp/` (Stufe A, RBJ-parametrisiert) optimiert werden.
const CAB: [[[f32; 5]; 6]; 3] = [
    [
        [0.992606396, -1.985212793, 0.992606396, -1.985151350, 0.985274236],
        [0.978120600, -1.897666070, 0.921895548, -1.897666070, 0.900016147],
        [1.073946418, -1.808364669, 0.801539680, -1.808364669, 0.875486097],
        [1.035796009, -1.570896846, 0.739253471, -1.570896846, 0.775049480],
        [0.062178302, 0.124356604, 0.062178302, -1.214411400, 0.463124609],
        [0.088173099, 0.176346199, 0.088173099, -0.974828412, 0.327520810],
    ],
    [
        [0.992575060, -1.985150120, 0.992575060, -1.985079699, 0.985220541],
        [0.971824763, -1.878864505, 0.911071167, -1.878864505, 0.882895930],
        [1.067441792, -1.824739704, 0.797032546, -1.824739704, 0.864474338],
        [1.033879418, -1.769825898, 0.857150275, -1.769825898, 0.891029694],
        [0.057034290, 0.114068581, 0.057034290, -1.284730621, 0.512867782],
        [0.083114038, 0.166228076, 0.083114038, -0.984245296, 0.316701448],
    ],
    [
        [0.988999458, -1.977998917, 0.988999458, -1.977866518, 0.978131315],
        [0.980963668, -1.912855215, 0.934516646, -1.912855215, 0.915480314],
        [1.031670362, -1.858198181, 0.860035124, -1.858198181, 0.891705486],
        [1.062371336, -1.707855618, 0.777348603, -1.707855618, 0.839719939],
        [0.063183176, 0.126366352, 0.063183176, -1.240444558, 0.493177263],
        [0.085655440, 0.171310881, 0.085655440, -0.991288533, 0.333910295],
    ],
];

/// Stufe-A-Preset (offline optimierbar via `tools/audio-ddsp/`) für eine Gitarrenspur.
#[derive(Clone, Copy)]
struct GuitarLanePreset {
    spread: usize,
    vibrato_speed: f32,
    depth: f32,
    drive: f32,
    level: f32,
}

const GUITAR_LANES: [GuitarLanePreset; 3] = [
    GuitarLanePreset {
        spread: 91,
        vibrato_speed: 5.2,
        depth: 0.0015,
        drive: 2.95,
        level: 0.212,
    },
    GuitarLanePreset {
        spread: 117,
        vibrato_speed: 4.65,
        depth: 0.0015,
        drive: 3.16,
        level: 0.212,
    },
    GuitarLanePreset {
        spread: 72,
        vibrato_speed: 6.1,
        depth: 0.0015,
        drive: 3.63,
        level: 0.230,
    },
];

/// Gemeinsame Stufe-A-Klangparameter für `guitar()`.
#[derive(Clone, Copy)]
struct GuitarTonePreset {
    single_depth: f32,
    single_drive: f32,
    single_level: f32,
    edge_pitch: f32,
    ramp_slope: f32,
    bright_base: f32,
    bright_attack: f32,
    h1_gain: f32,
    h2_gain: f32,
    spike_gain: f32,
    h3_gain: f32,
    tri_gain: f32,
    pick_lp: f32,
    pick_gain: f32,
    tight_lp: f32,
    tight_sub: f32,
    tube_base: f32,
    tube_env: f32,
    tube_bias: f32,
    tube_dc: f32,
    mids_lp: f32,
    post_drive: f32,
    post_mids_sub: f32,
    post_tight_mix: f32,
    mid_lp: f32,
    post_presence: f32,
    bend_decay: f32,
    edge_decay: f32,
    attack_decay: f32,
    env_decay: f32,
}

const GUITAR_TONE: GuitarTonePreset = GuitarTonePreset {
    single_depth: 0.011,
    single_drive: 4.5,
    single_level: 0.167,
    edge_pitch: 0.0105,
    ramp_slope: 0.009,
    bright_base: 0.37,
    bright_attack: 0.45,
    h1_gain: 0.68,
    h2_gain: 0.95,
    spike_gain: 0.68,
    h3_gain: 0.65,
    tri_gain: 0.5,
    pick_lp: 0.14,
    pick_gain: 0.37,
    tight_lp: 0.048,
    tight_sub: 0.94,
    tube_base: 0.79,
    tube_env: 0.35,
    tube_bias: 0.115,
    tube_dc: 0.1145,
    mids_lp: 0.42,
    post_drive: 2.5,
    post_mids_sub: 0.73,
    post_tight_mix: 0.24,
    mid_lp: 0.188,
    post_presence: 0.73,
    bend_decay: 0.99986,
    edge_decay: 0.99815,
    attack_decay: 0.99989,
    env_decay: 0.9999915,
};

/// Stufe-A-Preset (offline optimierbar via `tools/audio-ddsp/`) für `bass()`.
#[derive(Clone, Copy)]
struct BassTonePreset {
    edge_pitch: f32,
    sub_normal: f32,
    sub_pedal: f32,
    h2_gain: f32,
    h3_gain: f32,
    h4_gain: f32,
    h5_gain: f32,
    bite_base: f32,
    noise_gain: f32,
    amp_drive: f32,
    clean_lp: f32,
    clean_mix: f32,
    body_mix: f32,
    bite_mix: f32,
    edge_decay: f32,
    attack_decay: f32,
    env_decay: f32,
    level: f32,
}

const BASS_TONE: BassTonePreset = BassTonePreset {
    edge_pitch: 0.014,
    sub_normal: 0.37,
    sub_pedal: 0.076,
    h2_gain: 0.82,
    h3_gain: 0.95,
    h4_gain: 0.43,
    h5_gain: 0.31,
    bite_base: 0.57,
    noise_gain: 0.31,
    amp_drive: 1.09,
    clean_lp: 0.095,
    clean_mix: 0.58,
    body_mix: 0.39,
    bite_mix: 0.32,
    edge_decay: 0.99872,
    attack_decay: 0.99982,
    env_decay: 0.999978,
    level: 0.243,
};

#[derive(Clone, Copy)]
struct Event {
    at: usize,
    lane: usize,
    frames: usize,
    from: f32,
    to: f32,
    velocity: f32,
    shape: usize,
}

const fn play(ms: usize, lane: usize, duration: usize, from: f32, to: f32,
              velocity: f32, shape: usize) -> Event {
    Event { at: ms * 48, lane, frames: duration * 48, from, to, velocity, shape }
}

const fn hit(ms: usize, lane: usize, level: f32, color: f32) -> Event {
    play(ms, lane, 0, color, color, level, ONE)
}

#[inline(always)]
fn mag(x: f32) -> f32 {
    if x < 0.0 { -x } else { x }
}

// Parabolische Sinusnäherung aus dem bisherigen Startklang, phasenrichtig.
#[inline(always)]
fn sine(phase: f32) -> f32 {
    let t = 0.5 - phase;
    let y = 16.0 * t * (0.5 - mag(t));
    y + 0.225 * (y * mag(y) - y)
}

#[inline(always)]
fn advance(p: f32, hz: f32) -> f32 {
    let z = p + hz * (1.0 / 48000.0);
    if z >= 1.0 { z - 1.0 } else { z }
}

#[inline(always)]
fn sat(x: f32) -> f32 {
    let a = x.clamp(-3.0, 3.0);
    a * (27.0 + a * a) / (27.0 + 9.0 * a * a)
}

#[inline(always)]
fn low(state: &mut f32, x: f32, k: f32) -> f32 {
    *state += k * (x - *state);
    *state
}

#[derive(Clone, Copy)]
#[repr(C, align(32))]
struct Phase8([f32; 8]);

#[derive(Clone, Copy)]
struct Voice {
    age: usize,
    left: usize,
    shape: usize,
    freq: f32,
    delta: f32,
    velocity: f32,
    env: f32,
    attack: f32,
    edge: f32,
    bend: f32,
    vibrato: f32,
    phase: Phase8,
    filter: [f32; 10],
    eq: [[f32; 2]; 6],
    last: f32,
    carry: f32,
    seed: u32,
}

const SILENT: Voice = Voice {
    age: 0, left: 0, shape: ONE, freq: 0.0, delta: 0.0,
    velocity: 0.0, env: 0.0, attack: 0.0, edge: 0.0, bend: 0.0,
    vibrato: 0.0, phase: Phase8([0.0; 8]), filter: [0.0; 10], eq: [[0.0; 2]; 6],
    last: 0.0, carry: 0.0, seed: 31943,
};

fn trigger(v: &mut Voice, e: Event) {
    v.left = e.frames;
    v.freq = e.from;
    v.delta = 0.0;
    if e.frames > 0 {
        v.delta = (e.to - e.from) / e.frames as f32;
    }
    v.velocity = e.velocity;
    if e.shape == TIE {
        return;
    }
    v.shape = e.shape;
    v.carry = v.last;
    v.age = 0;
    v.env = 1.0;
    v.attack = 1.0;
    v.edge = 1.0;
    v.bend = 1.0;
    v.seed = (e.at as u32 ^ ((e.lane as u32 + 13) << 19)) | 1;
    v.phase.0 = [0.0; 8];
}

#[inline(always)]
fn noise(v: &mut Voice) -> f32 {
    let mut x = v.seed;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    v.seed = x;
    (x >> 8) as f32 * (1.0 / 8388608.0) - 1.0
}

#[inline(always)]
fn osc(v: &mut Voice, i: usize, hz: f32) -> f32 {
    v.phase.0[i] = advance(v.phase.0[i], hz);
    sine(v.phase.0[i])
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn abs_avx(x: core::arch::x86_64::__m256) -> core::arch::x86_64::__m256 {
    use core::arch::x86_64::*;
    let mask = _mm256_set1_ps(f32::from_bits(0x7FFF_FFFF));
    _mm256_and_ps(x, mask)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn sine_avx(phase: core::arch::x86_64::__m256) -> core::arch::x86_64::__m256 {
    use core::arch::x86_64::*;
    unsafe {
        let half = _mm256_set1_ps(0.5);
        let c16 = _mm256_set1_ps(16.0);
        let c0225 = _mm256_set1_ps(0.225);
        let t = _mm256_sub_ps(half, phase);
        let y = _mm256_mul_ps(_mm256_mul_ps(c16, t), _mm256_sub_ps(half, abs_avx(t)));
        let y_abs = abs_avx(y);
        _mm256_add_ps(y, _mm256_mul_ps(c0225, _mm256_sub_ps(_mm256_mul_ps(y, y_abs), y)))
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn advance_avx(
    p: core::arch::x86_64::__m256,
    hz: core::arch::x86_64::__m256,
) -> core::arch::x86_64::__m256 {
    use core::arch::x86_64::*;
    let inv_sr = _mm256_set1_ps(1.0 / 48000.0);
    let one = _mm256_set1_ps(1.0);
    let z = _mm256_add_ps(p, _mm256_mul_ps(hz, inv_sr));
    let mask = _mm256_cmp_ps(z, one, _CMP_GE_OQ);
    _mm256_sub_ps(z, _mm256_and_ps(mask, one))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn abs_sse(x: core::arch::x86_64::__m128) -> core::arch::x86_64::__m128 {
    use core::arch::x86_64::*;
    let mask = _mm_set1_ps(f32::from_bits(0x7FFF_FFFF));
    _mm_and_ps(x, mask)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn sine_sse(phase: core::arch::x86_64::__m128) -> core::arch::x86_64::__m128 {
    use core::arch::x86_64::*;
    unsafe {
        let half = _mm_set1_ps(0.5);
        let c16 = _mm_set1_ps(16.0);
        let c0225 = _mm_set1_ps(0.225);
        let t = _mm_sub_ps(half, phase);
        let y = _mm_mul_ps(_mm_mul_ps(c16, t), _mm_sub_ps(half, abs_sse(t)));
        let y_abs = abs_sse(y);
        _mm_add_ps(y, _mm_mul_ps(c0225, _mm_sub_ps(_mm_mul_ps(y, y_abs), y)))
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn advance_sse(
    p: core::arch::x86_64::__m128,
    hz: core::arch::x86_64::__m128,
) -> core::arch::x86_64::__m128 {
    use core::arch::x86_64::*;
    let inv_sr = _mm_set1_ps(1.0 / 48000.0);
    let one = _mm_set1_ps(1.0);
    let z = _mm_add_ps(p, _mm_mul_ps(hz, inv_sr));
    let mask = _mm_cmpge_ps(z, one);
    _mm_sub_ps(z, _mm_and_ps(mask, one))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn guitar_sum_avx(v: &mut Voice, model: usize, pitch: f32, t: &GuitarTonePreset) -> f32 {
    use core::arch::x86_64::*;
    unsafe {
        let zero = _mm256_setzero_ps();
        let one = _mm256_set1_ps(1.0);
        let ratio_v = _mm256_loadu_ps(GUITAR_FREQ_MUL[model][v.shape].as_ptr());
        let lag_v = _mm256_loadu_ps(GUITAR_LAG[model].as_ptr());
        let age_v = _mm256_set1_ps(v.age as f32);
        let active_mask = _mm256_and_ps(
            _mm256_cmp_ps(age_v, lag_v, _CMP_GE_OQ),
            _mm256_cmp_ps(ratio_v, zero, _CMP_GT_OQ),
        );
        let p_cur = _mm256_load_ps(v.phase.0.as_ptr());
        let f_v = _mm256_mul_ps(_mm256_set1_ps(pitch), ratio_v);
        let p_next = advance_avx(p_cur, f_v);
        let p = _mm256_blendv_ps(p_cur, p_next, active_mask);
        _mm256_store_ps(v.phase.0.as_mut_ptr(), p);

        let p2_raw = _mm256_add_ps(p, p);
        let p2 = _mm256_sub_ps(p2_raw, _mm256_and_ps(_mm256_cmp_ps(p2_raw, one, _CMP_GE_OQ), one));
        let p3_raw = _mm256_add_ps(p2, p);
        let p3 = _mm256_sub_ps(p3_raw, _mm256_and_ps(_mm256_cmp_ps(p3_raw, one, _CMP_GE_OQ), one));

        let ramp = _mm256_min_ps(
            _mm256_mul_ps(_mm256_sub_ps(age_v, lag_v), _mm256_set1_ps(t.ramp_slope)),
            one,
        );
        let bright = _mm256_set1_ps(t.bright_base + t.bright_attack * v.attack);
        let tri = _mm256_sub_ps(
            one,
            _mm256_mul_ps(_mm256_set1_ps(4.0), abs_avx(_mm256_sub_ps(p, _mm256_set1_ps(0.5)))),
        );
        let spike = _mm256_max_ps(
            _mm256_sub_ps(
                one,
                _mm256_mul_ps(_mm256_set1_ps(20.0), abs_avx(_mm256_sub_ps(p, _mm256_set1_ps(0.23)))),
            ),
            zero,
        );
        let s1 = sine_avx(p);
        let s2 = sine_avx(p2);
        let s3 = sine_avx(p3);
        let high = _mm256_add_ps(
            _mm256_add_ps(
                _mm256_add_ps(_mm256_mul_ps(_mm256_set1_ps(t.h2_gain), s2), _mm256_mul_ps(_mm256_set1_ps(t.spike_gain), spike)),
                _mm256_mul_ps(_mm256_set1_ps(t.h3_gain), s3),
            ),
            _mm256_mul_ps(_mm256_set1_ps(t.tri_gain), tri),
        );
        let string = _mm256_add_ps(
            _mm256_mul_ps(_mm256_set1_ps(t.h1_gain), s1),
            _mm256_mul_ps(bright, high),
        );
        let weights_v = _mm256_loadu_ps(WEIGHTS8.as_ptr());
        let contrib = _mm256_and_ps(
            active_mask,
            _mm256_mul_ps(_mm256_mul_ps(weights_v, ramp), string),
        );
        let mut tmp = [0.0_f32; 8];
        _mm256_storeu_ps(tmp.as_mut_ptr(), contrib);
        (((tmp[0] + tmp[1]) + tmp[2]) + tmp[3]) + tmp[4]
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn bass_osc_avx(v: &mut Voice, f: f32) -> (f32, f32, f32, f32, f32) {
    use core::arch::x86_64::*;
    unsafe {
        let mul = _mm256_loadu_ps(BASS_MUL8.as_ptr());
        let p_cur = _mm256_load_ps(v.phase.0.as_ptr());
        let p_next = advance_avx(p_cur, _mm256_mul_ps(_mm256_set1_ps(f), mul));
        _mm256_store_ps(v.phase.0.as_mut_ptr(), p_next);
        let s = sine_avx(p_next);
        let mut tmp = [0.0_f32; 8];
        _mm256_storeu_ps(tmp.as_mut_ptr(), s);
        (tmp[0], tmp[1], tmp[2], tmp[3], tmp[4])
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[cfg_attr(target_feature = "avx", inline(always))]
unsafe fn drum_osc4_avx(v: &mut Voice, f0: f32, f1: f32, f2: f32, f3: f32) -> (f32, f32, f32, f32) {
    use core::arch::x86_64::*;
    unsafe {
        let p_cur = _mm_loadu_ps(v.phase.0.as_ptr());
        let freqs = _mm_set_ps(f3, f2, f1, f0);
        let p_next = advance_sse(p_cur, freqs);
        _mm_storeu_ps(v.phase.0.as_mut_ptr(), p_next);
        let s = sine_sse(p_next);
        let mut tmp = [0.0_f32; 4];
        _mm_storeu_ps(tmp.as_mut_ptr(), s);
        (tmp[0], tmp[1], tmp[2], tmp[3])
    }
}

#[inline(always)]
fn cabinet(v: &mut Voice, model: usize, input: f32) -> f32 {
    let mut x = input;
    for j in 0..6 {
        let c = CAB[model][j];
        let y = c[0] * x + v.eq[j][0];
        v.eq[j][0] = c[1] * x - c[3] * y + v.eq[j][1];
        v.eq[j][1] = c[2] * x - c[4] * y;
        x = y;
    }
    x
}

// Die Anschlagstärke steuert die Vorstufe. Saiten schwingen leicht
// gegeneinander verstimmt und setzen beim Plektrumanschlag versetzt ein.
fn guitar(v: &mut Voice, lane: usize, n: f32) -> f32 {
    let model = lane - LEFT;
    let lane_p = GUITAR_LANES[model];
    let t = GUITAR_TONE;
    let solo = v.shape == SINGLE;
    let speed = lane_p.vibrato_speed;
    let depth = if solo { t.single_depth } else { lane_p.depth };
    let drive = if solo { t.single_drive } else { lane_p.drive };
    let spread: usize = lane_p.spread;
    v.vibrato = advance(v.vibrato, speed);
    let wobble = depth * (1.0 - v.bend) * sine(v.vibrato);
    let pitch = v.freq * (1.0 + t.edge_pitch * v.edge + wobble);
    let sum;
    #[cfg(target_arch = "x86_64")]
    {
        if has_runtime_avx() {
            let _ = spread;
            sum = unsafe { guitar_sum_avx(v, model, pitch, &t) };
        } else {
            let mut s = 0.0;
            for j in 0..5 {
                let ratio = FRETS[v.shape][j];
                if ratio == 0.0 {
                    break;
                }
                let lag = j * spread;
                if v.age < lag {
                    continue;
                }
                let f = pitch * ratio * TUNING[model][j];
                let p = advance(v.phase.0[j], f);
                v.phase.0[j] = p;
                let mut p2 = p + p;
                if p2 >= 1.0 {
                    p2 -= 1.0;
                }
                let mut p3 = p2 + p;
                if p3 >= 1.0 {
                    p3 -= 1.0;
                }
                let ramp = ((v.age - lag) as f32 * t.ramp_slope).min(1.0);
                let bright = t.bright_base + t.bright_attack * v.attack;
                let tri = 1.0 - 4.0 * mag(p - 0.5);
                // Ein kurzer, abgerundeter Knick liefert die hohen Saitenobertöne.
                let spike = (1.0 - 20.0 * mag(p - 0.23)).max(0.0);
                let string = t.h1_gain * sine(p) + bright * (t.h2_gain * sine(p2) + t.spike_gain * spike
                    + t.h3_gain * sine(p3) + t.tri_gain * tri);
                s += WEIGHTS[j] * ramp * string;
            }
            sum = s;
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut s = 0.0;
        for j in 0..5 {
            let ratio = FRETS[v.shape][j];
            if ratio == 0.0 {
                break;
            }
            let lag = j * spread;
            if v.age < lag {
                continue;
            }
            let f = pitch * ratio * TUNING[model][j];
            let p = advance(v.phase.0[j], f);
            v.phase.0[j] = p;
            let mut p2 = p + p;
            if p2 >= 1.0 {
                p2 -= 1.0;
            }
            let mut p3 = p2 + p;
            if p3 >= 1.0 {
                p3 -= 1.0;
            }
            let ramp = ((v.age - lag) as f32 * t.ramp_slope).min(1.0);
            let bright = t.bright_base + t.bright_attack * v.attack;
            let tri = 1.0 - 4.0 * mag(p - 0.5);
            // Ein kurzer, abgerundeter Knick liefert die hohen Saitenobertöne.
            let spike = (1.0 - 20.0 * mag(p - 0.23)).max(0.0);
            let string = t.h1_gain * sine(p) + bright * (t.h2_gain * sine(p2) + t.spike_gain * spike
                + t.h3_gain * sine(p3) + t.tri_gain * tri);
            s += WEIGHTS[j] * ramp * string;
        }
        sum = s;
    }
    let pick = n - low(&mut v.filter[0], n, t.pick_lp);
    let pre = sum + t.pick_gain * pick * v.edge;
    let tight = pre - t.tight_sub * low(&mut v.filter[1], pre, t.tight_lp);
    let tube = sat(drive * tight * (t.tube_base + t.tube_env * v.env) * v.velocity + t.tube_bias) - t.tube_dc;
    let mids = low(&mut v.filter[2], tube, t.mids_lp);
    let post = sat(t.post_drive * (tube - t.post_mids_sub * mids) + t.post_tight_mix * tight);
    let mid = low(&mut v.filter[3], post, t.mid_lp);
    let sound = cabinet(v, model, post + t.post_presence * (post - mid));
    v.bend *= t.bend_decay;
    v.edge *= t.edge_decay;
    v.attack *= t.attack_decay;
    v.env *= t.env_decay;
    let level = if solo { t.single_level } else { lane_p.level };
    sound * level * v.env * v.velocity
}

fn bass(v: &mut Voice, n: f32) -> f32 {
    let bp = BASS_TONE;
    let f = v.freq * (1.0 + bp.edge_pitch * v.edge);
    let (a, b, c, d, e);
    #[cfg(target_arch = "x86_64")]
    {
        if has_runtime_avx() {
            (a, b, c, d, e) = unsafe { bass_osc_avx(v, f) };
        } else {
            a = osc(v, 0, f);
            b = osc(v, 1, f * 2.001);
            c = osc(v, 2, f * 3.006);
            d = osc(v, 3, f * 4.012);
            e = osc(v, 4, f * 5.025);
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        a = osc(v, 0, f);
        b = osc(v, 1, f * 2.001);
        c = osc(v, 2, f * 3.006);
        d = osc(v, 3, f * 4.012);
        e = osc(v, 4, f * 5.025);
    }
    let sub = if v.shape == PEDAL { bp.sub_pedal } else { bp.sub_normal };
    let body = sub * a + bp.h2_gain * b + bp.h3_gain * c;
    let bite = (bp.h4_gain * d + bp.h5_gain * e) * (bp.bite_base + v.attack) + bp.noise_gain * n * v.edge;
    let amp = sat(bp.amp_drive * (body + bite) * v.velocity);
    let clean = low(&mut v.filter[0], amp, bp.clean_lp);
    v.edge *= bp.edge_decay;
    v.attack *= bp.attack_decay;
    v.env *= bp.env_decay;
    (bp.clean_mix * clean + bp.body_mix * body + bp.bite_mix * bite) * v.env * v.velocity * bp.level
}

#[inline(always)]
fn drum_osc4(v: &mut Voice, f0: f32, f1: f32, f2: f32, f3: f32) -> (f32, f32, f32, f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if has_runtime_avx() {
            return unsafe { drum_osc4_avx(v, f0, f1, f2, f3) };
        }
    }
    (osc(v, 0, f0), osc(v, 1, f1), osc(v, 2, f2), osc(v, 3, f3))
}

// Membranen mit kurzem Tonhöhenabfall, Resonanzen und Anschlaggeräusch.
fn drum(v: &mut Voice, lane: usize, n: f32) -> f32 {
    let low_noise = low(&mut v.filter[0], n, 0.16);
    let wire = low(&mut v.filter[1], n, 0.65) - low_noise;
    let mut sound;
    if lane == KICK {
        let f = v.freq + 39.0 * v.bend + 108.0 * v.edge;
        let (a, b, c, _) = drum_osc4(v, f, f * 1.42, 106.0 + 29.0 * v.edge, 0.0);
        let body = 0.83 * a + 0.43 * b + 0.29 * c * v.attack;
        sound = 0.724 * sat(1.42 * body) * v.env;
        sound += (0.93 * wire + 0.48 * low_noise) * v.edge;
        v.edge *= 0.9968;
        v.bend *= 0.99914;
        v.attack *= 0.9996;
        v.env *= 0.99975;
    } else if lane == SNARE {
        let f = v.freq + 34.0 * v.bend + 107.0 * v.edge;
        let (a, b, c, d) = drum_osc4(v, f, 1.49 * f, 2.25 * f, 2.76 * f);
        let shell = a + 0.40 * b + 0.33 * c + 0.25 * d;
        let buzz = 1.53 * wire + 0.25 * (n - low_noise);
        sound = 0.361 * shell * v.attack + 0.49 * buzz * v.env;
        sound += (0.29 * n + 0.12 * shell) * v.edge;
        v.edge *= 0.9973;
        v.bend *= 0.9987;
        v.attack *= 0.99976;
        v.env *= 0.999817;
    } else if lane == TOMS {
        let f = v.freq * (1.0 + 0.28 * v.bend + 0.67 * v.edge);
        let (a, b, c, _) = drum_osc4(v, f, 1.55 * f, 2.11 * f, 0.0);
        sound = (0.39 * a + 0.19 * b + 0.074 * c) * v.env;
        sound += 0.57 * n * v.edge + 0.14 * wire * v.attack;
        v.edge *= 0.9977;
        v.bend *= 0.99944;
        v.attack *= 0.99957;
        v.env *= 0.999835;
    } else {
        // Inharmonische Metallresonanzen und hochpassgefiltertes Rauschen.
        let high = n - low(&mut v.filter[2], n, 0.52);
        let mut ratio = 1.0;
        if lane == CRASH {
            ratio = 0.67;
        }
        let (a, b, c, d) = drum_osc4(
            v,
            3711.0 * ratio,
            5323.0 * ratio,
            8099.0 * ratio,
            11513.0 * ratio,
        );
        let metal = a * c + 0.66 * b * d + 0.29 * a;
        if lane == HAT {
            sound = (0.286 * high + 0.068 * wire + 0.014 * metal) * v.env;
            sound += 0.17 * high * v.edge;
            v.env *= 0.999712;
            if v.freq > 0.5 {
                v.env *= 0.99945;
            }
        } else {
            sound = (0.186 * high + 0.114 * wire + 0.012 * metal) * v.env;
            sound += 0.112 * high * v.attack;
            v.env *= 0.999926;
            v.attack *= 0.99978;
        }
        v.edge *= 0.9982;
    }
    // Frequenzgang der Mikrofone. Höhen jenseits der Becken werden gedämpft.
    let mut cutoff = 0.6;
    if lane == CRASH || lane == HAT {
        cutoff = 0.68;
    }
    let y1 = low(&mut v.filter[4], sound, cutoff);
    let y2 = low(&mut v.filter[5], y1, cutoff);
    let y3 = low(&mut v.filter[6], y2, cutoff);
    let presence = y3 - low(&mut v.filter[7], y3, 0.32);
    (y3 + 0.34 * presence) * v.velocity
}

fn voice_frame(v: &mut Voice, lane: usize) -> f32 {
    if v.env < 0.00006 {
        v.last = 0.0;
        return 0.0;
    }
    let n = noise(v);
    let mut value;
    if lane < KICK {
        if lane == BASS {
            value = bass(v, n);
        } else {
            value = guitar(v, lane, n);
        }
        if v.left == 0 {
            v.env *= 0.99841;
        } else {
            v.left -= 1;
            v.freq += v.delta;
        }
    } else {
        value = drum(v, lane, n);
    }
    // Kurzer Übergang zum nächsten Anschlag derselben Spur.
    let mut fade = 0.0075;
    if lane >= KICK {
        fade = 0.041;
    }
    let k = (v.age as f32 * fade).min(1.0);
    value = value * k + v.carry * (1.0 - k);
    v.age += 1;
    v.last = value;
    value
}

// Getrennte Reflexionen je Spur. Die kurze Verzögerungsleitung arbeitet
// mit 12 kHz. So bleiben auch stummgeschaltete Spuren unabhängig.
const DELAY: usize = 587;
const PAN: [[f32; 2]; TRACKS] = [
    [0.96, 0.96], [1.0, 0.16], [0.16, 1.0], [0.86, 0.86],
    [0.93, 0.93], [0.89, 0.89], [0.78, 0.94], [0.90, 0.66], [0.75, 0.92],
];
const SEND: [f32; TRACKS] = [0.07, 0.21, 0.21, 0.26, 0.14, 0.42, 0.35, 0.21, 0.35];
const LEVEL: [f32; TRACKS] = [0.92, 1.095, 1.095, 1.04, 1.0, 1.0, 1.0, 2.00, 2.33];

#[derive(Clone, Copy)]
struct Room {
    delay: [i16; DELAY],
    sum: f32,
    lp: f32,
    hp: f32,
    wet_l: f32,
    wet_r: f32,
    goal_l: f32,
    goal_r: f32,
    zero_run: u16,
    active: bool,
}

const DRY: Room = Room {
    delay: [0; DELAY], sum: 0.0, lp: 0.0, hp: 0.0,
    wet_l: 0.0, wet_r: 0.0, goal_l: 0.0, goal_r: 0.0,
    zero_run: 0, active: false,
};

#[inline(always)]
fn wrap_delay_idx(idx: usize) -> usize {
    if idx >= DELAY { idx - DELAY } else { idx }
}

#[inline(always)]
fn spatial_step(
    r: &mut Room,
    lane: usize,
    tick_delay: bool,
    delay_idx: usize,
    boost_lr: bool,
    muffled: bool,
    mut x: f32,
    volume: f32,
) -> [f32; 2] {
    if !r.active {
        if x == 0.0 {
            return [0.0, 0.0];
        }
        r.active = true;
        r.zero_run = 0;
    }
    // In den langen Akkordteilen tragen die beiden Rhythmusgitarren die Melodie.
    if boost_lr && (lane == LEFT || lane == RIGHT) {
        x *= 1.41;
    }
    if muffled && lane != HAT {
        // Gedämpfter Nachsatz. Ab dem letzten Solo öffnet sich die Klangfarbe.
        let mut cut = 0.29;
        let mut gain = 0.36;
        if lane == BASS {
            gain = 0.531;
            cut = 0.18;
        } else if lane == LEAD {
            gain = 0.57;
            cut = 0.55;
        }
        let a = low(&mut r.lp, x, cut);
        x = low(&mut r.hp, a, cut) * gain;
    }
    r.sum += x;
    if tick_delay {
        let i = delay_idx;
        let a = r.delay[i] as f32 * (1.0 / 32768.0);
        let b = r.delay[wrap_delay_idx(i + 184)] as f32 * (1.0 / 32768.0);
        let c = r.delay[wrap_delay_idx(i + 326)] as f32 * (1.0 / 32768.0);
        let d = r.delay[wrap_delay_idx(i + 109)] as f32 * (1.0 / 32768.0);
        let write = r.sum * 0.25 + 0.38 * a - 0.24 * b + 0.196 * c;
        let q = (write * 32768.0).clamp(-32767.0, 32767.0) as i16;
        r.delay[i] = q;
        r.sum = 0.0;
        r.goal_l = c + 0.57 * d - 0.36 * a;
        r.goal_r = b - 0.51 * c + 0.42 * a;
        if q == 0 && x == 0.0 {
            r.zero_run = r.zero_run.saturating_add(1);
            if (r.zero_run as usize) >= DELAY
                && mag(r.wet_l) + mag(r.wet_r) < 1e-7
                && mag(r.goal_l) + mag(r.goal_r) < 1e-7
            {
                r.sum = 0.0;
                r.lp = 0.0;
                r.hp = 0.0;
                r.wet_l = 0.0;
                r.wet_r = 0.0;
                r.goal_l = 0.0;
                r.goal_r = 0.0;
                r.zero_run = 0;
                r.active = false;
                return [0.0, 0.0];
            }
        } else {
            r.zero_run = 0;
        }
    }
    let wl = low(&mut r.wet_l, r.goal_l, 0.39);
    let wr = low(&mut r.wet_r, r.goal_r, 0.39);
    let gain = volume * LEVEL[lane];
    let l = gain * (PAN[lane][0] * x + SEND[lane] * wl);
    let h = gain * (PAN[lane][1] * x + SEND[lane] * wr);
    [l, h]
}

fn fade_out(pos: usize) -> f32 {
    if pos < 138850 * 48 {
        return 1.0;
    }
    let t = (pos - 138850 * 48) as f32 / 48000.0;
    let a = 1.0 / (1.0 + 0.097 * t + 0.0039 * t * t);
    let b = ((SONG_FRAMES - pos) as f32 / (48000.0 * 10.0)).min(1.0);
    a * b * b
}

/// Globale Ausgangslautstärke (5 % des Maximalpegels, dezente Hintergrundmusik, ca. -26 dB).
const MASTER_VOLUME: f32 = 0.05;

#[inline]
pub fn pcm(x: f32) -> i16 {
    // Sanft abfangen, falls mehrere maximal laute Anschläge zusammenfallen.
    let a = mag(x);
    let mut y = x;
    if a > 0.79 {
        let d = a - 0.79;
        y = 0.79 + 0.202 * d / (d + 0.202);
        if x < 0.0 {
            y = -y;
        }
    }
    (y * (32767.0 * MASTER_VOLUME)) as i16
}

/// Alle Spuren benutzen dieselbe Uhr. Ein Frame enthält links und rechts.
pub struct Song {
    pos: usize,
    next: usize,
    delay_idx: u16,
    voices: [Voice; TRACKS],
    rooms: [Room; TRACKS],
    /// 0.0 schaltet die jeweilige Spur stumm. 1.0 ist der Standardpegel.
    pub gains: [f32; TRACKS],
}

impl Default for Song {
    fn default() -> Self {
        Self::new()
    }
}

impl Song {
    pub const fn new() -> Self {
        Self {
            pos: 0,
            next: 0,
            delay_idx: 0,
            voices: [SILENT; TRACKS],
            rooms: [DRY; TRACKS],
            gains: [1.0; TRACKS],
        }
    }

    /// Initialisiert eine `Song`-Instanz direkt im Zielspeicher (ohne ~13 KiB
    /// auf dem UEFI-Stack zu reservieren).
    ///
    /// # Safety
    /// `dst` muss auf einen gültigen, ausreichend ausgerichteten, exklusiven
    /// Speicherbereich der Größe `core::mem::size_of::<Song>()` zeigen.
    pub unsafe fn init_in_place(dst: *mut Self) {
        unsafe {
            core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
            let s = &mut *dst;
            for v in &mut s.voices {
                v.seed = 31943;
            }
            for g in &mut s.gains {
                *g = 1.0;
            }
        }
    }

    pub fn position_frames(&self) -> usize {
        self.pos
    }

    /// Setzt auch Hall, Oszillatoren und Rauschgeneratoren zurück.
    /// Die Einstellungen des Mischpults bleiben erhalten.
    pub fn rewind(&mut self) {
        self.pos = 0;
        self.next = 0;
        self.delay_idx = 0;
        self.voices.fill(SILENT);
        self.rooms.fill(DRY);
    }

    /// Setzt die Startposition für den Boot-Einstieg: 105 ms (4 ms vor dem ersten Schlag bei 109 ms).
    /// Aktuelle Abspielposition in Samples-Frames innerhalb des Songs.
    #[inline]
    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn seek_initial_hit(&mut self) {
        self.rewind();
        self.pos = BOOT_START_FRAME;
        self.delay_idx = ((BOOT_START_FRAME / 4) % DELAY) as u16;
    }

    #[inline(always)]
    fn advance_delay_idx(idx: usize) -> usize {
        if idx + 1 == DELAY { 0 } else { idx + 1 }
    }

    /// Liefert einen gemeinsamen Stereo-Frame aller Instrumente vor dem Master.
    /// Dieser Aufruf bewegt die Zeit um genau einen Frame weiter.
    pub fn next_stems(&mut self) -> [[f32; 2]; TRACKS] {
        while self.next < SCORE.len() && SCORE[self.next].at <= self.pos {
            let e = SCORE[self.next];
            trigger(&mut self.voices[e.lane], e);
            self.next += 1;
        }
        let pos = self.pos;
        let boost_lr = (pos >= SEC_BOOST_1_START && pos < SEC_BOOST_1_END)
            || (pos >= SEC_BOOST_2_START && pos < SEC_BOOST_2_END);
        let muffled = pos >= SEC_MUFFLED_START;
        let tick_delay = (pos & 3) == 3;
        let delay_idx = self.delay_idx as usize;
        let fade = fade_out(pos);
        let mut stems = [[0.0; 2]; TRACKS];
        for lane in 0..TRACKS {
            let x = voice_frame(&mut self.voices[lane], lane);
            stems[lane] = spatial_step(
                &mut self.rooms[lane],
                lane,
                tick_delay,
                delay_idx,
                boost_lr,
                muffled,
                x,
                fade * self.gains[lane],
            );
        }
        if tick_delay {
            self.delay_idx = Self::advance_delay_idx(delay_idx) as u16;
        }
        self.pos += 1;
        if self.pos == SONG_FRAMES {
            self.rewind();
        }
        stems
    }

    /// Beliebig viele vollständige Stereo-Frames erzeugen. Bei ungerader
    /// Pufferlänge wird das letzte einzelne Element auf null gesetzt.
    pub fn render(&mut self, buffer: &mut [i16]) {
        let mut frames_left = buffer.len() / CHANNELS;
        let mut out_off = 0usize;

        while frames_left > 0 {
            while self.next < SCORE.len() && SCORE[self.next].at <= self.pos {
                let e = SCORE[self.next];
                trigger(&mut self.voices[e.lane], e);
                self.next += 1;
            }

            let start_pos = self.pos;
            let mut limit = start_pos + frames_left.min(CHUNK_FRAMES);
            if limit > SONG_FRAMES {
                limit = SONG_FRAMES;
            }
            if self.next < SCORE.len() && SCORE[self.next].at < limit {
                limit = SCORE[self.next].at;
            }
            for &b in &SECTION_BOUNDS {
                if b > start_pos && b < limit {
                    limit = b;
                    break;
                }
            }
            let n = limit - start_pos;
            let boost_lr = (start_pos >= SEC_BOOST_1_START && start_pos < SEC_BOOST_1_END)
                || (start_pos >= SEC_BOOST_2_START && start_pos < SEC_BOOST_2_END);
            let muffled = start_pos >= SEC_MUFFLED_START;
            let has_fade = start_pos >= SEC_FADE_START;

            let mut fades = [1.0_f32; CHUNK_FRAMES];
            if has_fade {
                for i in 0..n {
                    fades[i] = fade_out(start_pos + i);
                }
            }

            let mut mix = [[0.0_f32; 2]; CHUNK_FRAMES];
            let base_delay_idx = self.delay_idx as usize;

            for lane in 0..TRACKS {
                if self.voices[lane].env < 0.00006 && !self.rooms[lane].active {
                    self.voices[lane].last = 0.0;
                    continue;
                }
                let gain = self.gains[lane];
                let v = &mut self.voices[lane];
                let r = &mut self.rooms[lane];
                let mut d_idx = base_delay_idx;
                for i in 0..n {
                    let p = start_pos + i;
                    let tick_delay = (p & 3) == 3;
                    let x = voice_frame(v, lane);
                    let vol = if has_fade { fades[i] * gain } else { gain };
                    let stem = spatial_step(r, lane, tick_delay, d_idx, boost_lr, muffled, x, vol);
                    mix[i][0] += stem[0];
                    mix[i][1] += stem[1];
                    if tick_delay {
                        d_idx = Self::advance_delay_idx(d_idx);
                    }
                }
            }

            let mut d_idx = base_delay_idx;
            for i in 0..n {
                if ((start_pos + i) & 3) == 3 {
                    d_idx = Self::advance_delay_idx(d_idx);
                }
                buffer[out_off] = pcm(mix[i][0]);
                buffer[out_off + 1] = pcm(mix[i][1]);
                out_off += 2;
            }
            self.delay_idx = d_idx as u16;
            self.pos += n;
            frames_left -= n;
            if self.pos == SONG_FRAMES {
                self.rewind();
            }
        }

        if buffer.len() % CHANNELS != 0 {
            buffer[buffer.len() - 1] = 0;
        }
    }
}

/// Kompatibel mit dem ursprünglichen Einmalaufruf. Jeder Aufruf startet
/// wieder am Anfang. Für fortlaufende Blöcke immer Song::render verwenden.
pub fn generate_startup_chime(buffer: &mut [i16]) {
    Song::new().render(buffer);
}

// Partitur in Millisekunden. Jeder Eintrag löst eine Stimme aus.
// play(Beginn, Spur, Dauer, Startfrequenz, Zielfrequenz, Stärke, Griff)
// hit(Beginn, Spur, Stärke, Klangparameter)
// TIE verbindet zwei Abschnitte eines Bendings ohne neuen Anschlag.
static SCORE: &[Event] = &[
    // Schlagzeugeinstieg
    hit(   109, CRASH , 1.00, 1.0),
    hit(   110, KICK  , 1.00, 55.0),
    hit(   556, KICK  , 0.95, 58.0),
    hit(   719, SNARE , 0.98, 171.0),
    hit(  1017, KICK  , 0.98, 56.0),
    hit(  1320, HAT   , 0.91, 0.0),
    hit(  1592, KICK  , 1.00, 59.0),
    hit(  1909, SNARE , 0.99, 172.0),
    hit(  2502, KICK  , 0.98, 57.0),
    hit(  2506, HAT   , 0.81, 0.0),
    hit(  2794, KICK  , 0.91, 55.0),
    hit(  3092, SNARE , 0.94, 173.0),
    hit(  3696, KICK  , 0.96, 58.0),
    hit(  3700, HAT   , 0.90, 0.0),
    hit(  3994, KICK  , 0.93, 56.0),
    hit(  4286, SNARE , 0.96, 174.0),
    hit(  4904, CRASH , 1.00, 1.0),
    hit(  4905, KICK  , 1.00, 59.0),
    hit(  5350, KICK  , 0.95, 57.0),
    hit(  5492, SNARE , 0.98, 175.0),
    hit(  5791, KICK  , 0.98, 55.0),
    hit(  6080, HAT   , 0.91, 0.0),
    hit(  6369, KICK  , 1.00, 58.0),
    hit(  6667, SNARE , 0.99, 176.0),
    hit(  7274, KICK  , 0.98, 56.0),
    hit(  7278, HAT   , 0.81, 0.0),
    hit(  7576, KICK  , 0.91, 59.0),
    hit(  7861, SNARE , 0.94, 171.0),
    hit(  8452, KICK  , 0.96, 57.0),
    hit(  8456, HAT   , 0.90, 0.0),
    hit(  8758, KICK  , 0.93, 55.0),
    hit(  9039, SNARE , 0.96, 172.0),
    // Erste Gitarre
    play(  9551, LEAD  ,  101, 147.0, 147.0, 0.61, SUS),
    play(  9655, LEAD  ,  575, 132.0, 132.0, 0.96, POWER),
    hit(  9657, CRASH , 1.00, 1.0),
    hit(  9658, KICK  , 1.00, 58.0),
    hit( 10102, KICK  , 0.95, 56.0),
    hit( 10244, SNARE , 0.98, 173.0),
    play( 10250, LEAD  ,  277, 176.0, 176.0, 0.83, TRIAD),
    play( 10539, LEAD  ,  333, 132.0, 132.0, 0.93, POWER),
    hit( 10543, KICK  , 0.98, 59.0),
    hit( 10840, HAT   , 0.91, 0.0),
    play( 10971, LEAD  ,  113, 176.0, 176.0, 0.76, SUS),
    play( 11105, LEAD  ,  134, 157.0, 157.0, 0.87, ONE),
    hit( 11122, KICK  , 1.00, 57.0),
    play( 11245, LEAD  ,  185, 197.0, 197.0, 0.88, ONE),
    hit( 11419, SNARE , 0.99, 174.0),
    play( 11465, LEAD  ,  143, 234.0, 234.0, 0.72, ONE),
    play( 11721, LEAD  ,  881, 157.0, 157.0, 1.00, POWER),
    hit( 12026, KICK  , 0.98, 55.0),
    hit( 12030, HAT   , 0.81, 0.0),
    hit( 12328, KICK  , 0.91, 58.0),
    hit( 12613, SNARE , 0.94, 175.0),
    play( 12885, LEAD  ,  875, 117.0, 117.0, 0.92, MAJ),
    hit( 13204, KICK  , 0.96, 56.0),
    hit( 13208, HAT   , 0.90, 0.0),
    hit( 13510, KICK  , 0.93, 59.0),
    hit( 13800, SNARE , 0.96, 176.0),
    play( 13835, LEAD  ,  220, 176.0, 176.0, 0.94, TRIAD),
    play( 14067, LEAD  ,  232, 176.0, 176.0, 0.83, POWER),
    play( 14314, LEAD  ,  101, 147.0, 147.0, 0.61, SUS),
    hit( 14418, CRASH , 1.00, 1.0),
    play( 14418, LEAD  ,  572, 132.0, 132.0, 0.96, POWER),
    hit( 14419, KICK  , 1.00, 57.0),
    hit( 14864, KICK  , 0.95, 55.0),
    hit( 15006, SNARE , 0.98, 171.0),
    play( 15011, LEAD  ,  276, 176.0, 176.0, 0.83, TRIAD),
    play( 15299, LEAD  ,  332, 132.0, 132.0, 0.93, POWER),
    hit( 15305, KICK  , 0.98, 58.0),
    hit( 15610, HAT   , 0.91, 0.0),
    play( 15729, LEAD  ,  113, 176.0, 176.0, 0.76, SUS),
    play( 15862, LEAD  ,  133, 157.0, 157.0, 0.87, ONE),
    hit( 15883, KICK  , 1.00, 56.0),
    play( 16001, LEAD  ,  184, 197.0, 197.0, 0.88, ONE),
    hit( 16180, SNARE , 0.99, 172.0),
    play( 16221, LEAD  ,  142, 234.0, 234.0, 0.72, ONE),
    play( 16476, LEAD  ,  878, 157.0, 157.0, 1.00, POWER),
    hit( 16788, KICK  , 0.98, 59.0),
    hit( 16792, HAT   , 0.81, 0.0),
    hit( 17090, KICK  , 0.91, 57.0),
    hit( 17374, SNARE , 0.94, 173.0),
    play( 17635, LEAD  ,  872, 117.0, 117.0, 0.92, MAJ),
    hit( 17966, KICK  , 0.96, 55.0),
    hit( 17970, HAT   , 0.90, 0.0),
    hit( 18272, KICK  , 0.93, 58.0),
    hit( 18553, SNARE , 0.96, 174.0),
    play( 18581, LEAD  ,  219, 176.0, 176.0, 0.94, TRIAD),
    play( 18812, LEAD  ,  231, 176.0, 176.0, 0.83, POWER),
    // Band und Bass
    play( 19059, LEAD  ,  100, 147.0, 147.0, 0.61, SUS),
    play( 19162, BASS  ,  448,  32.9,  32.9, 1.00, ONE),
    play( 19162, LEAD  ,  569, 132.0, 132.0, 0.96, POWER),
    play( 19162, LEFT  ,  575, 132.0, 132.0, 1.00, MAJ),
    hit( 19166, CRASH , 1.00, 1.0),
    hit( 19167, KICK  , 1.00, 56.0),
    play( 19171, RIGHT ,  567, 132.0, 132.0, 0.98, POWER),
    hit( 19601, KICK  , 0.95, 59.0),
    play( 19622, BASS  ,  401,  32.9,  32.9, 0.97, ONE),
    hit( 19741, SNARE , 0.98, 175.0),
    play( 19751, LEAD  ,  274, 176.0, 176.0, 0.83, TRIAD),
    play( 19751, LEFT  ,  277, 132.0, 132.0, 0.96, SUS),
    play( 19760, RIGHT ,  269, 176.0, 176.0, 0.94, SUS),
    hit( 20031, KICK  , 0.98, 57.0),
    play( 20034, LEFT  ,  360, 132.0, 132.0, 1.00, POWER),
    play( 20037, LEAD  ,  330, 132.0, 132.0, 0.93, POWER),
    play( 20043, RIGHT ,  352, 132.0, 132.0, 0.98, POWER),
    play( 20046, BASS  ,  318,  32.9,  32.9, 1.00, ONE),
    hit( 20330, HAT   , 0.91, 0.0),
    play( 20465, LEAD  ,  112, 176.0, 176.0, 0.76, SUS),
    play( 20597, LEAD  ,  133, 157.0, 157.0, 0.87, ONE),
    hit( 20610, KICK  , 1.00, 55.0),
    play( 20615, LEFT  ,  239,  99.0,  99.0, 0.83, POWER),
    play( 20624, RIGHT ,  231, 176.0, 176.0, 0.81, TRIAD),
    play( 20630, BASS  ,  265,  49.5,  49.5, 0.80, ONE),
    play( 20736, LEAD  ,  183, 197.0, 197.0, 0.88, ONE),
    play( 20901, LEFT  ,  189, 117.0, 117.0, 0.85, POWER),
    hit( 20902, SNARE , 0.99, 176.0),
    play( 20910, RIGHT ,  181, 117.0, 117.0, 0.83, POWER),
    play( 20918, BASS  ,  200,  58.8,  58.8, 0.87, ONE),
    play( 20954, LEAD  ,  141, 234.0, 234.0, 0.72, ONE),
    play( 21207, LEAD  ,  872, 157.0, 157.0, 1.00, POWER),
    play( 21207, LEFT  ,  905, 157.0, 157.0, 1.00, POWER),
    play( 21216, RIGHT ,  897, 117.0, 117.0, 0.98, POWER),
    play( 21219, BASS  ,  878,  39.2,  39.2, 1.00, ONE),
    hit( 21503, KICK  , 0.98, 58.0),
    hit( 21507, HAT   , 0.81, 0.0),
    hit( 21803, KICK  , 0.91, 56.0),
    hit( 22093, SNARE , 0.94, 171.0),
    play( 22357, LEFT  ,  884, 117.0, 117.0, 0.96, MAJ),
    play( 22359, LEAD  ,  866, 117.0, 117.0, 0.92, MAJ),
    play( 22362, BASS  ,  896,  36.9,  36.9, 0.92, ONE),
    play( 22366, RIGHT ,  876, 117.0, 117.0, 0.94, MAJ),
    hit( 22698, KICK  , 0.96, 59.0),
    hit( 22702, HAT   , 0.90, 0.0),
    hit( 22995, KICK  , 0.93, 57.0),
    hit( 23286, SNARE , 0.96, 172.0),
    play( 23294, BASS  ,  227,  55.3,  55.3, 0.90, ONE),
    play( 23300, LEAD  ,  218, 176.0, 176.0, 0.94, TRIAD),
    play( 23308, LEFT  ,  230, 176.0, 176.0, 0.91, TRIAD),
    play( 23317, RIGHT ,  222, 176.0, 176.0, 0.89, TRIAD),
    play( 23529, LEAD  ,  230, 176.0, 176.0, 0.83, POWER),
    play( 23553, BASS  ,  271,  44.0,  44.0, 0.96, ONE),
    play( 23556, LEFT  ,  250,  88.0,  88.0, 0.90, MAJ),
    play( 23565, RIGHT ,  242, 176.0, 176.0, 0.88, POWER),
    play( 23774, LEAD  ,  100, 147.0, 147.0, 0.61, SUS),
    play( 23877, BASS  ,  447,  32.9,  32.9, 1.00, ONE),
    play( 23877, LEAD  ,  568, 132.0, 132.0, 0.96, POWER),
    play( 23877, LEFT  ,  574, 132.0, 132.0, 1.00, MAJ),
    hit( 23882, CRASH , 1.00, 1.0),
    hit( 23883, KICK  , 1.00, 55.0),
    play( 23886, RIGHT ,  566, 132.0, 132.0, 0.98, POWER),
    hit( 24332, KICK  , 0.95, 58.0),
    play( 24336, BASS  ,  400,  32.9,  32.9, 0.97, ONE),
    hit( 24453, SNARE , 0.98, 173.0),
    play( 24466, LEAD  ,  274, 176.0, 176.0, 0.83, TRIAD),
    play( 24466, LEFT  ,  277, 132.0, 132.0, 0.96, SUS),
    play( 24475, RIGHT ,  269, 176.0, 176.0, 0.94, SUS),
    hit( 24748, KICK  , 0.98, 56.0),
    play( 24748, LEFT  ,  359, 132.0, 132.0, 1.00, POWER),
    play( 24751, LEAD  ,  330, 132.0, 132.0, 0.93, POWER),
    play( 24757, RIGHT ,  351, 132.0, 132.0, 0.98, POWER),
    play( 24760, BASS  ,  318,  32.9,  32.9, 1.00, ONE),
    hit( 25050, HAT   , 0.91, 0.0),
    play( 25178, LEAD  ,  112, 176.0, 176.0, 0.76, SUS),
    play( 25311, LEAD  ,  132, 157.0, 157.0, 0.87, ONE),
    play( 25328, LEFT  ,  238,  99.0,  99.0, 0.83, POWER),
    hit( 25334, KICK  , 1.00, 59.0),
    play( 25337, RIGHT ,  230, 176.0, 176.0, 0.81, TRIAD),
    play( 25343, BASS  ,  265,  49.5,  49.5, 0.80, ONE),
    play( 25449, LEAD  ,  183, 197.0, 197.0, 0.88, ONE),
    play( 25614, LEFT  ,  188, 117.0, 117.0, 0.85, POWER),
    play( 25623, RIGHT ,  180, 117.0, 117.0, 0.83, POWER),
    hit( 25624, SNARE , 0.99, 174.0),
    play( 25632, BASS  ,  200,  58.8,  58.8, 0.87, ONE),
    play( 25667, LEAD  ,  141, 234.0, 234.0, 0.72, ONE),
    play( 25920, LEAD  ,  871, 157.0, 157.0, 1.00, POWER),
    play( 25920, LEFT  ,  904, 196.0, 196.0, 1.00, MIN6),
    play( 25929, RIGHT ,  896, 157.0, 157.0, 0.98, POWER),
    play( 25932, BASS  ,  877,  39.2,  39.2, 1.00, ONE),
    hit( 26210, KICK  , 0.98, 57.0),
    hit( 26214, HAT   , 0.81, 0.0),
    hit( 26505, KICK  , 0.91, 55.0),
    hit( 26804, SNARE , 0.94, 175.0),
    play( 27068, LEFT  ,  883, 117.0, 117.0, 0.96, MAJ),
    play( 27071, LEAD  ,  866, 117.0, 117.0, 0.92, MAJ),
    play( 27074, BASS  ,  895,  36.9,  36.9, 0.92, ONE),
    play( 27077, RIGHT ,  875, 117.0, 117.0, 0.94, MAJ),
    hit( 27402, KICK  , 0.96, 58.0),
    hit( 27406, HAT   , 0.90, 0.0),
    hit( 27705, KICK  , 0.93, 56.0),
    hit( 27994, SNARE , 0.96, 176.0),
    play( 28004, BASS  ,  227,  55.3,  55.3, 0.90, ONE),
    play( 28010, LEAD  ,  218, 176.0, 176.0, 0.94, TRIAD),
    play( 28019, LEFT  ,  230, 176.0, 176.0, 0.91, TRIAD),
    play( 28028, RIGHT ,  222, 176.0, 176.0, 0.89, TRIAD),
    play( 28240, LEAD  ,  230, 176.0, 176.0, 0.83, POWER),
    play( 28264, BASS  ,  271,  44.0,  44.0, 0.96, ONE),
    play( 28267, LEFT  ,  250,  88.0,  88.0, 0.90, MAJ),
    play( 28276, RIGHT ,  242, 176.0, 176.0, 0.88, POWER),
    // Riff mit Pausen
    play( 28590, BASS  ,  443,  32.9,  32.9, 1.00, ONE),
    play( 28590, LEAD  ,  563, 132.0, 132.0, 0.96, POWER),
    play( 28590, LEFT  ,  568, 132.0, 132.0, 1.00, MAJ),
    hit( 28593, CRASH , 1.00, 1.0),
    hit( 28594, KICK  , 1.00, 59.0),
    play( 28599, RIGHT ,  560, 132.0, 132.0, 0.98, POWER),
    play( 29045, BASS  ,  396,  32.9,  32.9, 0.97, ONE),
    hit( 29056, KICK  , 0.95, 57.0),
    play( 29173, LEAD  ,  271, 176.0, 176.0, 0.83, TRIAD),
    play( 29173, LEFT  ,  274, 132.0, 132.0, 0.96, SUS),
    hit( 29180, SNARE , 0.98, 171.0),
    play( 29182, RIGHT ,  266, 176.0, 176.0, 0.94, SUS),
    play( 29453, LEFT  ,  496, 132.0, 132.0, 1.00, POWER),
    play( 29456, LEAD  ,  635, 132.0, 132.0, 0.93, POWER),
    play( 29462, RIGHT ,  488, 132.0, 132.0, 0.98, POWER),
    play( 29464, BASS  ,  513,  32.9,  32.9, 1.00, ONE),
    hit( 29483, KICK  , 0.98, 55.0),
    hit( 29760, HAT   , 0.91, 0.0),
    hit( 30053, KICK  , 1.00, 58.0),
    hit( 30341, SNARE , 0.99, 172.0),
    hit( 30939, KICK  , 0.98, 56.0),
    hit( 30943, HAT   , 0.81, 0.0),
    hit( 31534, SNARE , 0.94, 173.0),
    hit( 32127, KICK  , 0.91, 59.0),
    hit( 32131, HAT   , 0.86, 0.0),
    hit( 32420, KICK  , 0.96, 57.0),
    hit( 32720, SNARE , 0.96, 174.0),
    play( 33300, BASS  ,  443,  32.9,  32.9, 1.00, ONE),
    play( 33300, LEAD  ,  563, 132.0, 132.0, 0.96, POWER),
    play( 33300, LEFT  ,  568, 132.0, 132.0, 1.00, MAJ),
    play( 33309, RIGHT ,  560, 132.0, 132.0, 0.98, POWER),
    hit( 33310, CRASH , 1.00, 1.0),
    hit( 33311, KICK  , 0.93, 55.0),
    play( 33755, BASS  ,  396,  32.9,  32.9, 0.97, ONE),
    hit( 33770, KICK  , 1.00, 58.0),
    play( 33883, LEAD  ,  271, 176.0, 176.0, 0.83, TRIAD),
    play( 33883, LEFT  ,  274, 132.0, 132.0, 0.96, SUS),
    hit( 33888, SNARE , 0.98, 175.0),
    play( 33892, RIGHT ,  266, 176.0, 176.0, 0.94, SUS),
    play( 34163, LEFT  ,  496, 132.0, 132.0, 1.00, POWER),
    play( 34166, LEAD  ,  635, 132.0, 132.0, 0.93, POWER),
    play( 34172, RIGHT ,  488, 132.0, 132.0, 0.98, POWER),
    play( 34174, BASS  ,  513,  32.9,  32.9, 1.00, ONE),
    hit( 34184, KICK  , 0.95, 56.0),
    hit( 34450, HAT   , 0.91, 0.0),
    hit( 35028, SNARE , 0.99, 176.0),
    hit( 35623, KICK  , 0.98, 59.0),
    hit( 35627, HAT   , 0.90, 0.0),
    hit( 36216, SNARE , 0.94, 171.0),
    hit( 36819, KICK  , 1.00, 57.0),
    hit( 36823, HAT   , 0.95, 0.0),
    hit( 37112, KICK  , 0.98, 55.0),
    hit( 37418, SNARE , 0.96, 172.0),
    play( 37990, BASS  ,  443,  32.9,  32.9, 1.00, ONE),
    play( 37990, LEAD  ,  563, 132.0, 132.0, 0.96, POWER),
    play( 37990, LEFT  ,  568, 132.0, 132.0, 1.00, MAJ),
    play( 37999, RIGHT ,  560, 132.0, 132.0, 0.98, POWER),
    hit( 38000, CRASH , 1.00, 1.0),
    hit( 38001, KICK  , 0.91, 58.0),
    play( 38445, BASS  ,  396,  32.9,  32.9, 0.97, ONE),
    hit( 38462, KICK  , 0.96, 56.0),
    play( 38573, LEAD  ,  271, 176.0, 176.0, 0.83, TRIAD),
    play( 38573, LEFT  ,  274, 132.0, 132.0, 0.96, SUS),
    play( 38582, RIGHT ,  266, 176.0, 176.0, 0.94, SUS),
    hit( 38585, SNARE , 0.98, 173.0),
    play( 38853, LEFT  ,  641, 132.0, 132.0, 1.00, POWER),
    play( 38856, LEAD  ,  635, 132.0, 132.0, 0.93, POWER),
    play( 38862, RIGHT ,  633, 132.0, 132.0, 0.98, POWER),
    play( 38864, BASS  ,  676,  32.9,  32.9, 1.00, ONE),
    hit( 38880, KICK  , 0.93, 59.0),
    hit( 39140, HAT   , 0.91, 0.0),
    play( 39552, BASS  ,  140,  58.3,  54.8, 0.83, ONE),
    hit( 39722, SNARE , 0.99, 174.0),
    hit( 40306, KICK  , 1.00, 57.0),
    hit( 40310, HAT   , 0.81, 0.0),
    hit( 40900, SNARE , 0.94, 175.0),
    hit( 41487, KICK  , 0.95, 55.0),
    hit( 41491, HAT   , 0.86, 0.0),
    hit( 41785, KICK  , 0.98, 58.0),
    hit( 42100, SNARE , 0.96, 176.0),
    play( 42670, BASS  ,  443,  32.9,  32.9, 1.00, ONE),
    play( 42670, LEAD  ,  563, 132.0, 132.0, 0.96, POWER),
    play( 42670, LEFT  ,  568, 132.0, 132.0, 1.00, MAJ),
    hit( 42673, CRASH , 1.00, 1.0),
    hit( 42674, KICK  , 1.00, 56.0),
    play( 42679, RIGHT ,  560, 132.0, 132.0, 0.98, POWER),
    play( 43125, BASS  ,  396,  32.9,  32.9, 0.97, ONE),
    hit( 43140, KICK  , 0.98, 59.0),
    play( 43253, LEAD  ,  271, 176.0, 176.0, 0.83, TRIAD),
    play( 43253, LEFT  ,  274, 132.0, 132.0, 0.96, SUS),
    hit( 43254, SNARE , 0.98, 171.0),
    play( 43262, RIGHT ,  266, 176.0, 176.0, 0.94, SUS),
    play( 43533, LEFT  ,  496, 132.0, 132.0, 1.00, POWER),
    play( 43536, LEAD  ,  635, 132.0, 132.0, 0.93, POWER),
    play( 43542, RIGHT ,  488, 132.0, 132.0, 0.98, POWER),
    play( 43544, BASS  ,  513,  32.9,  32.9, 1.00, ONE),
    hit( 43564, KICK  , 0.91, 57.0),
    hit( 43840, HAT   , 0.91, 0.0),
    hit( 44135, KICK  , 0.96, 55.0),
    // Fill und erster Akkordteil
    hit( 44415, SNARE , 0.99, 172.0),
    hit( 44710, KICK  , 0.93, 58.0),
    hit( 45002, SNARE , 0.94, 173.0),
    hit( 45290, TOMS  , 0.76, 190.0),
    hit( 45570, TOMS  , 1.00, 126.0),
    hit( 45860, TOMS  , 1.00, 94.0),
    hit( 46160, TOMS  , 0.86, 85.0),
    hit( 46162, KICK  , 1.00, 56.0),
    play( 46445, BASS  ,  280,  49.4,  49.4, 1.00, ONE),
    play( 46445, LEFT  ,  268,  99.0,  99.0, 0.93, POWER),
    hit( 46451, CRASH , 0.89, 2.0),
    play( 46454, RIGHT ,  260,  99.0,  99.0, 0.91, POWER),
    hit( 46456, SNARE , 0.96, 174.0),
    hit( 46742, KICK  , 0.95, 59.0),
    play( 46742, BASS  ,  280,  58.8,  58.8, 1.00, ONE),
    play( 46742, LEFT  ,  268, 117.0, 117.0, 0.93, POWER),
    play( 46751, RIGHT ,  260, 117.0, 117.0, 0.91, POWER),
    play( 47039, BASS  ,  584,  65.9,  65.9, 1.03, ONE),
    play( 47039, LEFT  , 1765, 132.0, 132.0, 0.98, MAJ),
    hit( 47042, CRASH , 0.89, 2.0),
    hit( 47047, SNARE , 0.98, 175.0),
    play( 47048, RIGHT , 1757, 132.0, 132.0, 0.96, POWER),
    hit( 47336, KICK  , 0.98, 57.0),
    play( 47630, BASS  ,  584,  65.9,  65.9, 0.96, ONE),
    hit( 47926, SNARE , 0.99, 176.0),
    play( 48222, BASS  ,  584,  65.9,  65.9, 1.00, ONE),
    hit( 48518, KICK  , 1.00, 55.0),
    hit( 48522, HAT   , 0.95, 0.0),
    play( 48813, BASS  ,  280,  58.8,  58.8, 0.97, ONE),
    play( 48813, LEFT  ,  268, 117.0, 117.0, 0.90, POWER),
    play( 48822, RIGHT ,  260, 117.0, 117.0, 0.88, POWER),
    hit( 48839, KICK  , 0.98, 58.0),
    play( 49108, BASS  ,  280,  49.4,  49.4, 0.97, ONE),
    play( 49108, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    hit( 49117, SNARE , 0.94, 171.0),
    play( 49117, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    play( 49404, BASS  ,  584,  44.0,  44.0, 1.03, ONE),
    play( 49404, LEFT  , 1764,  88.0,  88.0, 0.98, MAJ),
    play( 49413, RIGHT , 1756,  88.0,  88.0, 0.96, MAJ),
    hit( 49704, KICK  , 0.91, 56.0),
    hit( 49708, HAT   , 0.86, 0.0),
    play( 49995, BASS  ,  584,  44.0,  44.0, 0.96, ONE),
    hit( 50296, SNARE , 0.96, 172.0),
    play( 50586, BASS  ,  584,  44.0,  44.0, 1.00, ONE),
    hit( 50892, KICK  , 0.96, 59.0),
    hit( 50896, HAT   , 0.90, 0.0),
    play( 51177, BASS  ,  280,  44.0,  44.0, 0.97, ONE),
    play( 51177, LEFT  ,  267,  88.0,  88.0, 0.90, MAJ),
    play( 51186, RIGHT ,  259,  88.0,  88.0, 0.88, MAJ),
    hit( 51190, KICK  , 0.93, 57.0),
    play( 51473, BASS  ,  280,  49.4,  49.4, 0.97, ONE),
    play( 51473, LEFT  ,  267,  99.0,  99.0, 0.90, POWER),
    play( 51482, RIGHT ,  259,  99.0,  99.0, 0.88, POWER),
    hit( 51484, SNARE , 0.98, 173.0),
    play( 51768, BASS  ,  583,  58.6,  58.6, 1.03, ONE),
    play( 51768, LEFT  , 1763, 117.0, 117.0, 0.98, MAJ),
    play( 51777, RIGHT , 1755, 117.0, 117.0, 0.96, POWER),
    hit( 52070, KICK  , 1.00, 55.0),
    hit( 52074, HAT   , 0.81, 0.0),
    play( 52358, BASS  ,  583,  58.6,  58.6, 0.96, ONE),
    hit( 52666, SNARE , 0.99, 174.0),
    play( 52949, BASS  ,  583,  58.6,  58.6, 1.00, ONE),
    hit( 53263, KICK  , 0.95, 58.0),
    hit( 53267, HAT   , 0.86, 0.0),
    play( 53540, BASS  ,  280,  44.0,  44.0, 0.97, ONE),
    play( 53540, LEFT  ,  267,  88.0,  88.0, 0.90, MAJ),
    play( 53549, RIGHT ,  259,  88.0,  88.0, 0.88, MAJ),
    hit( 53568, KICK  , 0.98, 56.0),
    play( 53835, BASS  ,  280,  49.4,  49.4, 0.97, ONE),
    play( 53835, LEFT  ,  267,  99.0,  99.0, 0.90, POWER),
    play( 53844, RIGHT ,  259,  99.0,  99.0, 0.88, POWER),
    hit( 53854, SNARE , 0.94, 175.0),
    play( 54130, BASS  ,  584,  44.0,  44.0, 1.03, ONE),
    play( 54130, LEFT  , 1766,  88.0,  88.0, 0.98, MAJ),
    play( 54139, RIGHT , 1758,  88.0,  88.0, 0.96, MAJ),
    hit( 54440, KICK  , 1.00, 59.0),
    hit( 54444, HAT   , 0.95, 0.0),
    play( 54722, BASS  ,  584,  44.0,  44.0, 0.96, ONE),
    hit( 55036, SNARE , 0.96, 176.0),
    play( 55314, BASS  ,  584,  44.0,  44.0, 1.00, ONE),
    hit( 55618, KICK  , 0.98, 57.0),
    hit( 55622, HAT   , 0.81, 0.0),
    play( 55905, BASS  ,  280,  49.4,  49.4, 0.97, ONE),
    play( 55905, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    play( 55914, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    hit( 55918, KICK  , 0.91, 55.0),
    play( 56201, BASS  ,  280,  58.8,  58.8, 0.97, ONE),
    play( 56201, LEFT  ,  268, 117.0, 117.0, 0.90, POWER),
    play( 56210, RIGHT ,  260, 117.0, 117.0, 0.88, POWER),
    hit( 56214, SNARE , 0.98, 171.0),
    play( 56497, BASS  ,  585,  65.9,  65.9, 1.03, ONE),
    play( 56497, LEFT  , 1767, 132.0, 132.0, 0.98, MAJ),
    play( 56506, RIGHT , 1759, 132.0, 132.0, 0.96, POWER),
    hit( 56800, KICK  , 0.96, 58.0),
    hit( 56804, HAT   , 0.90, 0.0),
    play( 57089, BASS  ,  585,  65.9,  65.9, 0.96, ONE),
    hit( 57404, SNARE , 0.99, 172.0),
    play( 57681, BASS  ,  585,  65.9,  65.9, 1.00, ONE),
    hit( 57992, KICK  , 0.93, 56.0),
    hit( 57996, HAT   , 0.95, 0.0),
    play( 58273, BASS  ,  281,  58.8,  58.8, 0.97, ONE),
    play( 58273, LEFT  ,  268, 117.0, 117.0, 0.90, POWER),
    play( 58282, RIGHT ,  260, 117.0, 117.0, 0.88, POWER),
    hit( 58292, KICK  , 1.00, 59.0),
    play( 58569, BASS  ,  281,  49.4,  49.4, 0.97, ONE),
    play( 58569, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    play( 58578, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    hit( 58585, SNARE , 0.94, 173.0),
    play( 58865, BASS  ,  586,  44.0,  44.0, 1.03, ONE),
    play( 58865, LEFT  , 1770,  88.0,  88.0, 0.98, MAJ),
    play( 58874, RIGHT , 1762,  88.0,  88.0, 0.96, MAJ),
    hit( 59175, KICK  , 0.95, 57.0),
    hit( 59179, HAT   , 0.86, 0.0),
    play( 59458, BASS  ,  586,  44.0,  44.0, 0.96, ONE),
    hit( 59767, SNARE , 0.96, 174.0),
    play( 60051, BASS  ,  586,  44.0,  44.0, 1.00, ONE),
    hit( 60355, KICK  , 0.98, 55.0),
    hit( 60359, HAT   , 0.90, 0.0),
    play( 60644, BASS  ,  281,  44.0,  44.0, 0.97, ONE),
    play( 60644, LEFT  ,  268,  88.0,  88.0, 0.90, MAJ),
    hit( 60646, KICK  , 1.00, 58.0),
    play( 60653, RIGHT ,  260,  88.0,  88.0, 0.88, MAJ),
    play( 60940, BASS  ,  281,  49.4,  49.4, 0.97, ONE),
    play( 60940, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    hit( 60945, SNARE , 0.98, 175.0),
    play( 60950, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    play( 61237, BASS  ,  586,  58.6,  58.6, 1.03, ONE),
    play( 61237, LEFT  , 1771, 117.0, 117.0, 0.98, MAJ),
    play( 61246, RIGHT , 1763, 117.0, 117.0, 0.96, POWER),
    hit( 61530, KICK  , 0.98, 56.0),
    hit( 61534, HAT   , 0.81, 0.0),
    play( 61830, BASS  ,  586,  58.6,  58.6, 0.96, ONE),
    hit( 62132, SNARE , 0.99, 176.0),
    play( 62424, BASS  ,  586,  58.6,  58.6, 1.00, ONE),
    hit( 62730, KICK  , 0.91, 59.0),
    hit( 62734, HAT   , 0.86, 0.0),
    play( 63017, BASS  ,  281,  44.0,  44.0, 0.97, ONE),
    play( 63017, LEFT  ,  268,  88.0,  88.0, 0.90, MAJ),
    hit( 63024, KICK  , 0.96, 57.0),
    play( 63026, RIGHT ,  260,  88.0,  88.0, 0.88, MAJ),
    play( 63313, BASS  ,  281,  49.4,  49.4, 0.97, ONE),
    play( 63313, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    hit( 63318, SNARE , 0.94, 171.0),
    play( 63322, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    play( 63610, BASS  ,  575,  44.0,  44.0, 1.03, ONE),
    play( 63610, LEFT  , 1739,  88.0,  88.0, 0.98, MAJ),
    play( 63619, RIGHT , 1731,  88.0,  88.0, 0.96, MAJ),
    hit( 63911, KICK  , 0.93, 55.0),
    hit( 63915, HAT   , 0.95, 0.0),
    play( 64192, BASS  ,  575,  44.0,  44.0, 0.96, ONE),
    hit( 64502, SNARE , 0.96, 172.0),
    play( 64775, BASS  ,  575,  44.0,  44.0, 1.00, ONE),
    hit( 65082, KICK  , 1.00, 58.0),
    hit( 65086, HAT   , 0.81, 0.0),
    play( 65358, BASS  ,  276,  49.4,  49.4, 0.97, ONE),
    play( 65358, LEFT  ,  264,  99.0,  99.0, 0.90, POWER),
    play( 65366, RIGHT ,  256,  99.0,  99.0, 0.88, POWER),
    play( 65649, BASS  ,  276,  58.8,  58.8, 0.97, ONE),
    play( 65649, LEFT  ,  264, 117.0, 117.0, 0.90, POWER),
    play( 65658, RIGHT ,  256, 117.0, 117.0, 0.88, POWER),
    hit( 65662, SNARE , 0.98, 173.0),
    hit( 65790, TOMS  , 0.91, 135.0),
    hit( 65930, TOMS  , 1.00, 110.0),
    play( 65930, BASS  ,  287,  55.0,  55.0, 0.98, ONE),
    play( 65930, LEFT  ,  284, 110.0, 110.0, 0.92, POWER),
    play( 65939, RIGHT ,  276, 110.0, 110.0, 0.90, POWER),
    // Stopps
    hit( 66224, CRASH , 0.89, 2.0),
    play( 66225, BASS  ,  443,  32.9,  32.9, 1.00, ONE),
    play( 66225, LEAD  ,  563, 132.0, 132.0, 0.96, POWER),
    play( 66225, LEFT  ,  568, 132.0, 132.0, 1.00, MAJ),
    play( 66234, RIGHT ,  560, 132.0, 132.0, 0.98, POWER),
    hit( 66246, SNARE , 0.99, 174.0),
    hit( 66660, KICK  , 0.95, 56.0),
    play( 66680, BASS  ,  396,  32.9,  32.9, 0.97, ONE),
    hit( 66807, SNARE , 0.94, 175.0),
    play( 66808, LEAD  ,  271, 176.0, 176.0, 0.83, TRIAD),
    play( 66808, LEFT  ,  274, 132.0, 132.0, 0.96, SUS),
    play( 66817, RIGHT ,  266, 176.0, 176.0, 0.94, SUS),
    play( 67088, LEFT  ,  641, 132.0, 132.0, 1.00, POWER),
    play( 67091, LEAD  ,  635, 132.0, 132.0, 0.93, POWER),
    play( 67097, RIGHT ,  633, 132.0, 132.0, 0.98, POWER),
    play( 67099, BASS  ,  676,  32.9,  32.9, 1.00, ONE),
    hit( 67105, KICK  , 0.98, 59.0),
    play( 67787, BASS  ,  140,  58.3,  54.8, 0.83, ONE),
    play( 68600, BASS  ,  443,  32.9,  32.9, 1.00, ONE),
    play( 68600, LEAD  ,  563, 132.0, 132.0, 0.96, POWER),
    play( 68600, LEFT  ,  568, 132.0, 132.0, 1.00, MAJ),
    play( 68609, RIGHT ,  560, 132.0, 132.0, 0.98, POWER),
    hit( 68612, CRASH , 0.89, 2.0),
    hit( 68612, KICK  , 1.00, 57.0),
    hit( 69035, KICK  , 0.98, 55.0),
    play( 69055, BASS  ,  396,  32.9,  32.9, 0.97, ONE),
    play( 69183, LEAD  ,  271, 176.0, 176.0, 0.83, TRIAD),
    play( 69183, LEFT  ,  274, 132.0, 132.0, 0.96, SUS),
    play( 69192, RIGHT ,  266, 176.0, 176.0, 0.94, SUS),
    hit( 69198, SNARE , 0.96, 176.0),
    play( 69463, LEFT  ,  641, 132.0, 132.0, 1.00, POWER),
    play( 69466, LEAD  ,  635, 132.0, 132.0, 0.93, POWER),
    play( 69472, RIGHT ,  633, 132.0, 132.0, 0.98, POWER),
    play( 69474, BASS  ,  676,  32.9,  32.9, 1.00, ONE),
    hit( 69478, KICK  , 0.91, 58.0),
    play( 70162, BASS  ,  140,  58.3,  54.8, 0.83, ONE),
    play( 70935, BASS  ,  443,  32.9,  32.9, 1.00, ONE),
    play( 70935, LEAD  ,  563, 132.0, 132.0, 0.96, POWER),
    play( 70935, LEFT  ,  568, 132.0, 132.0, 1.00, MAJ),
    play( 70944, RIGHT ,  560, 132.0, 132.0, 0.98, POWER),
    hit( 70946, CRASH , 0.89, 2.0),
    hit( 70946, KICK  , 0.96, 56.0),
    play( 71390, BASS  ,  396,  32.9,  32.9, 0.97, ONE),
    hit( 71393, KICK  , 0.93, 59.0),
    play( 71518, LEAD  ,  271, 176.0, 176.0, 0.83, TRIAD),
    play( 71518, LEFT  ,  274, 132.0, 132.0, 0.96, SUS),
    play( 71527, RIGHT ,  266, 176.0, 176.0, 0.94, SUS),
    hit( 71543, SNARE , 0.98, 171.0),
    play( 71798, LEFT  ,  641, 132.0, 132.0, 1.00, POWER),
    play( 71801, LEAD  ,  635, 132.0, 132.0, 0.93, POWER),
    play( 71807, RIGHT ,  633, 132.0, 132.0, 0.98, POWER),
    hit( 71808, KICK  , 1.00, 57.0),
    play( 71810, BASS  ,  676,  32.9,  32.9, 1.00, ONE),
    play( 72497, BASS  ,  140,  58.3,  54.8, 0.83, ONE),
    // Zweiter Akkordteil
    hit( 73873, SNARE , 0.99, 172.0),
    hit( 74160, TOMS  , 1.00, 119.0),
    hit( 74483, SNARE , 0.94, 173.0),
    play( 74760, BASS  ,  280,  49.4,  49.4, 1.00, ONE),
    play( 74760, LEFT  ,  268,  99.0,  99.0, 0.93, POWER),
    hit( 74761, CRASH , 0.89, 2.0),
    hit( 74764, SNARE , 0.96, 174.0),
    play( 74769, RIGHT ,  260,  99.0,  99.0, 0.91, POWER),
    play( 75050, BASS  ,  280,  58.8,  58.8, 1.00, ONE),
    play( 75050, LEFT  ,  268, 117.0, 117.0, 0.93, POWER),
    hit( 75051, KICK  , 0.95, 55.0),
    play( 75059, RIGHT ,  260, 117.0, 117.0, 0.91, POWER),
    play( 75337, BASS  ,  581,  65.9,  65.9, 1.03, ONE),
    play( 75337, LEFT  , 1756, 132.0, 132.0, 0.98, MAJ),
    hit( 75343, CRASH , 0.89, 2.0),
    hit( 75344, SNARE , 0.98, 175.0),
    play( 75346, RIGHT , 1748, 132.0, 132.0, 0.96, POWER),
    hit( 75640, KICK  , 0.98, 58.0),
    hit( 75644, HAT   , 0.90, 0.0),
    play( 75925, BASS  ,  581,  65.9,  65.9, 0.96, ONE),
    hit( 76220, SNARE , 0.99, 176.0),
    play( 76514, BASS  ,  581,  65.9,  65.9, 1.00, ONE),
    hit( 76817, KICK  , 1.00, 56.0),
    hit( 76821, HAT   , 0.95, 0.0),
    play( 77102, BASS  ,  279,  58.8,  58.8, 0.97, ONE),
    play( 77102, LEFT  ,  266, 117.0, 117.0, 0.90, POWER),
    play( 77111, RIGHT ,  258, 117.0, 117.0, 0.88, POWER),
    hit( 77129, KICK  , 0.98, 59.0),
    play( 77396, BASS  ,  279,  49.4,  49.4, 0.97, ONE),
    play( 77396, LEFT  ,  266,  99.0,  99.0, 0.90, POWER),
    hit( 77403, SNARE , 0.94, 171.0),
    play( 77405, RIGHT ,  258,  99.0,  99.0, 0.88, POWER),
    play( 77690, BASS  ,  585,  44.0,  44.0, 1.03, ONE),
    play( 77690, LEFT  , 1769,  88.0,  88.0, 0.98, MAJ),
    play( 77699, RIGHT , 1761,  88.0,  88.0, 0.96, MAJ),
    hit( 77990, KICK  , 0.91, 57.0),
    hit( 77994, HAT   , 0.86, 0.0),
    play( 78282, BASS  ,  585,  44.0,  44.0, 0.96, ONE),
    hit( 78582, SNARE , 0.96, 172.0),
    play( 78875, BASS  ,  585,  44.0,  44.0, 1.00, ONE),
    hit( 79176, KICK  , 0.96, 55.0),
    hit( 79181, HAT   , 0.90, 0.0),
    play( 79468, BASS  ,  281,  44.0,  44.0, 0.97, ONE),
    play( 79468, LEFT  ,  268,  88.0,  88.0, 0.90, MAJ),
    play( 79476, RIGHT ,  260,  88.0,  88.0, 0.88, MAJ),
    hit( 79481, KICK  , 0.93, 58.0),
    play( 79764, BASS  ,  281,  49.4,  49.4, 0.97, ONE),
    play( 79764, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    play( 79773, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    hit( 79775, SNARE , 0.98, 173.0),
    play( 80060, BASS  ,  590,  58.6,  58.6, 1.03, ONE),
    play( 80060, LEFT  , 1784, 117.0, 117.0, 0.98, MAJ),
    play( 80069, RIGHT , 1776, 117.0, 117.0, 0.96, POWER),
    hit( 80367, KICK  , 1.00, 56.0),
    hit( 80371, HAT   , 0.81, 0.0),
    play( 80658, BASS  ,  590,  58.6,  58.6, 0.96, ONE),
    hit( 80968, SNARE , 0.99, 174.0),
    play( 81255, BASS  ,  590,  58.6,  58.6, 1.00, ONE),
    hit( 81556, KICK  , 0.95, 59.0),
    hit( 81560, HAT   , 0.86, 0.0),
    play( 81852, BASS  ,  283,  44.0,  44.0, 0.97, ONE),
    play( 81852, LEFT  ,  270,  88.0,  88.0, 0.90, MAJ),
    play( 81862, RIGHT ,  262,  88.0,  88.0, 0.88, MAJ),
    hit( 81863, KICK  , 0.98, 57.0),
    play( 82151, BASS  ,  283,  49.4,  49.4, 0.97, ONE),
    play( 82151, LEFT  ,  270,  99.0,  99.0, 0.90, POWER),
    play( 82160, RIGHT ,  262,  99.0,  99.0, 0.88, POWER),
    hit( 82161, SNARE , 0.94, 175.0),
    play( 82450, BASS  ,  585,  44.0,  44.0, 1.03, ONE),
    play( 82450, LEFT  , 1769,  88.0,  88.0, 0.98, MAJ),
    play( 82459, RIGHT , 1761,  88.0,  88.0, 0.96, MAJ),
    hit( 82780, KICK  , 1.00, 55.0),
    hit( 82784, HAT   , 0.95, 0.0),
    play( 83042, BASS  ,  585,  44.0,  44.0, 0.96, ONE),
    hit( 83327, SNARE , 0.96, 176.0),
    play( 83635, BASS  ,  585,  44.0,  44.0, 1.00, ONE),
    hit( 83969, KICK  , 0.98, 58.0),
    hit( 83973, HAT   , 0.81, 0.0),
    play( 84227, BASS  ,  281,  49.4,  49.4, 0.97, ONE),
    play( 84227, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    hit( 84233, KICK  , 0.91, 56.0),
    play( 84236, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    play( 84524, BASS  ,  281,  58.8,  58.8, 0.97, ONE),
    play( 84524, LEFT  ,  268, 117.0, 117.0, 0.90, POWER),
    hit( 84525, SNARE , 0.98, 171.0),
    play( 84533, RIGHT ,  260, 117.0, 117.0, 0.88, POWER),
    play( 84820, BASS  ,  587,  65.9,  65.9, 1.03, ONE),
    play( 84820, LEFT  , 1774, 132.0, 132.0, 0.98, MAJ),
    play( 84829, RIGHT , 1766, 132.0, 132.0, 0.96, POWER),
    hit( 85129, KICK  , 0.96, 59.0),
    hit( 85133, HAT   , 0.90, 0.0),
    play( 85414, BASS  ,  587,  65.9,  65.9, 0.96, ONE),
    hit( 85735, SNARE , 0.99, 172.0),
    play( 86008, BASS  ,  587,  65.9,  65.9, 1.00, ONE),
    hit( 86318, KICK  , 0.93, 57.0),
    hit( 86322, HAT   , 0.95, 0.0),
    play( 86603, BASS  ,  282,  58.8,  58.8, 0.97, ONE),
    play( 86603, LEFT  ,  269, 117.0, 117.0, 0.90, POWER),
    play( 86612, RIGHT ,  261, 117.0, 117.0, 0.88, POWER),
    hit( 86620, KICK  , 1.00, 55.0),
    play( 86900, BASS  ,  282,  49.4,  49.4, 0.97, ONE),
    play( 86900, LEFT  ,  269,  99.0,  99.0, 0.90, POWER),
    hit( 86909, SNARE , 0.94, 173.0),
    play( 86909, RIGHT ,  261,  99.0,  99.0, 0.88, POWER),
    play( 87197, BASS  ,  585,  44.0,  44.0, 1.03, ONE),
    play( 87197, LEFT  , 1767,  88.0,  88.0, 0.98, MAJ),
    play( 87206, RIGHT , 1759,  88.0,  88.0, 0.96, MAJ),
    hit( 87508, KICK  , 0.95, 58.0),
    hit( 87512, HAT   , 0.86, 0.0),
    play( 87789, BASS  ,  585,  44.0,  44.0, 0.96, ONE),
    hit( 88115, SNARE , 0.96, 174.0),
    play( 88381, BASS  ,  585,  44.0,  44.0, 1.00, ONE),
    hit( 88693, KICK  , 0.98, 56.0),
    hit( 88697, HAT   , 0.90, 0.0),
    play( 88973, BASS  ,  281,  44.0,  44.0, 0.97, ONE),
    play( 88973, LEFT  ,  268,  88.0,  88.0, 0.90, MAJ),
    play( 88982, RIGHT ,  260,  88.0,  88.0, 0.88, MAJ),
    hit( 88995, KICK  , 1.00, 59.0),
    play( 89269, BASS  ,  281,  49.4,  49.4, 0.97, ONE),
    play( 89269, LEFT  ,  268,  99.0,  99.0, 0.90, POWER),
    play( 89278, RIGHT ,  260,  99.0,  99.0, 0.88, POWER),
    hit( 89290, SNARE , 0.98, 175.0),
    play( 89565, BASS  ,  586,  58.6,  58.6, 1.03, ONE),
    play( 89565, LEFT  , 1772, 117.0, 117.0, 0.98, MAJ),
    play( 89574, RIGHT , 1764, 117.0, 117.0, 0.96, POWER),
    hit( 89877, KICK  , 0.98, 57.0),
    hit( 89881, HAT   , 0.81, 0.0),
    play( 90159, BASS  ,  586,  58.6,  58.6, 0.96, ONE),
    hit( 90465, SNARE , 0.99, 176.0),
    play( 90752, BASS  ,  586,  58.6,  58.6, 1.00, ONE),
    hit( 91061, KICK  , 0.91, 55.0),
    hit( 91065, HAT   , 0.86, 0.0),
    play( 91346, BASS  ,  281,  44.0,  44.0, 0.97, ONE),
    play( 91346, LEFT  ,  269,  88.0,  88.0, 0.90, MAJ),
    play( 91355, RIGHT ,  261,  88.0,  88.0, 0.88, MAJ),
    hit( 91365, KICK  , 0.96, 58.0),
    play( 91643, BASS  ,  281,  49.4,  49.4, 0.97, ONE),
    play( 91643, LEFT  ,  269,  99.0,  99.0, 0.90, POWER),
    hit( 91651, SNARE , 0.94, 171.0),
    play( 91652, RIGHT ,  261,  99.0,  99.0, 0.88, POWER),
    play( 91940, BASS  ,  565,  44.0,  44.0, 1.03, ONE),
    play( 91940, LEFT  , 2245,  88.0,  88.0, 0.98, MAJ),
    play( 91949, RIGHT , 2237,  88.0,  88.0, 0.96, MAJ),
    hit( 92231, KICK  , 0.93, 56.0),
    hit( 92235, HAT   , 0.95, 0.0),
    play( 92512, BASS  ,  565,  44.0,  44.0, 0.96, ONE),
    hit( 92842, SNARE , 0.96, 172.0),
    play( 93084, BASS  ,  565,  44.0,  44.0, 1.00, ONE),
    hit( 93090, TOMS  , 0.97, 132.0),
    hit( 93225, TOMS  , 0.85, 112.0),
    hit( 93391, SNARE , 0.98, 173.0),
    play( 93656, BASS  ,  565,  44.0,  44.0, 0.99, ONE),
    hit( 93672, SNARE , 0.99, 174.0),
    hit( 93960, CRASH , 0.89, 2.0),
    hit( 93964, SNARE , 0.94, 175.0),
    hit( 94262, SNARE , 0.96, 176.0),
    // Solo
    play( 94549, BASS  ,  446,  32.9,  32.9, 1.00, ONE),
    play( 94549, LEFT  ,  572, 132.0, 132.0, 1.00, MAJ),
    hit( 94554, CRASH , 1.00, 1.0),
    hit( 94555, KICK  , 1.00, 59.0),
    play( 94558, RIGHT ,  564, 132.0, 132.0, 0.98, POWER),
    play( 94585, LEAD  ,  135, 468.0, 523.0, 0.99, SINGLE),
    play( 94720, LEAD  ,  180, 523.0, 521.0, 0.99, TIE),
    play( 94900, LEAD  ,  250, 521.0, 524.0, 0.99, TIE),
    play( 95007, BASS  ,  399,  32.9,  32.9, 0.97, ONE),
    hit( 95024, KICK  , 0.95, 57.0),
    play( 95136, LEFT  ,  276, 132.0, 132.0, 0.96, SUS),
    play( 95145, RIGHT ,  268, 176.0, 176.0, 0.94, SUS),
    play( 95150, LEAD  ,  153, 524.0, 524.0, 0.99, TIE),
    hit( 95154, SNARE , 0.98, 171.0),
    play( 95316, LEAD  ,  489, 524.0, 524.0, 1.00, SINGLE),
    play( 95418, LEFT  ,  358, 132.0, 132.0, 1.00, POWER),
    play( 95427, RIGHT ,  350, 132.0, 132.0, 0.98, POWER),
    play( 95430, BASS  ,  317,  32.9,  32.9, 1.00, ONE),
    hit( 95738, KICK  , 0.98, 55.0),
    hit( 95742, HAT   , 0.90, 0.0),
    play( 95814, LEAD  ,  266, 518.0, 524.0, 1.02, SINGLE),
    play( 95996, LEFT  ,  238,  99.0,  99.0, 0.83, POWER),
    play( 96005, RIGHT ,  230, 176.0, 176.0, 0.81, TRIAD),
    play( 96011, BASS  ,  264,  49.5,  49.5, 0.80, ONE),
    play( 96080, LEAD  ,  190, 524.0, 527.0, 1.02, TIE),
    play( 96270, LEAD  ,   50, 527.0, 527.0, 1.02, TIE),
    play( 96281, LEFT  ,  188, 117.0, 117.0, 0.85, POWER),
    play( 96290, RIGHT ,  180, 117.0, 117.0, 0.83, POWER),
    play( 96298, BASS  ,  200,  58.8,  58.8, 0.87, ONE),
    hit( 96317, SNARE , 0.99, 172.0),
    play( 96340, LEAD  ,  140, 539.0, 519.0, 0.88, SINGLE),
    play( 96480, LEAD  ,  250, 519.0, 523.0, 0.88, TIE),
    play( 96586, LEFT  ,  901, 157.0, 157.0, 1.00, POWER),
    play( 96595, RIGHT ,  893, 117.0, 117.0, 0.98, POWER),
    play( 96598, BASS  ,  875,  39.2,  39.2, 1.00, ONE),
    play( 96730, LEAD  ,  190, 523.0, 515.0, 0.88, TIE),
    hit( 96894, KICK  , 1.00, 58.0),
    hit( 96898, HAT   , 0.95, 0.0),
    play( 96920, LEAD  ,  260, 515.0, 515.0, 0.88, TIE),
    play( 97180, LEAD  ,  150, 515.0, 515.0, 0.88, TIE),
    hit( 97194, KICK  , 0.98, 56.0),
    play( 97360, LEAD  ,  160, 520.0, 503.0, 0.81, SINGLE),
    hit( 97480, SNARE , 0.94, 173.0),
    play( 97520, LEAD  ,  180, 503.0, 491.0, 0.81, TIE),
    play( 97700, LEAD  ,  210, 491.0, 492.0, 0.81, TIE),
    play( 97731, LEFT  ,  880, 117.0, 117.0, 0.96, MAJ),
    play( 97736, BASS  ,  892,  36.9,  36.9, 0.92, ONE),
    play( 97740, RIGHT ,  872, 117.0, 117.0, 0.94, MAJ),
    play( 97910, LEAD  ,   50, 492.0, 492.0, 0.81, TIE),
    play( 97982, LEAD  ,  408, 390.0, 390.0, 0.90, SINGLE),
    hit( 98069, KICK  , 0.91, 59.0),
    hit( 98073, HAT   , 0.86, 0.0),
    hit( 98370, KICK  , 0.96, 57.0),
    play( 98390, LEAD  ,  150, 529.0, 393.0, 0.81, SINGLE),
    play( 98540, LEAD  ,  180, 393.0, 390.0, 0.81, TIE),
    hit( 98649, SNARE , 0.96, 174.0),
    play( 98664, BASS  ,  226,  55.3,  55.3, 0.90, ONE),
    play( 98679, LEFT  ,  229, 176.0, 176.0, 0.91, TRIAD),
    play( 98688, RIGHT ,  221, 176.0, 176.0, 0.89, TRIAD),
    play( 98720, LEAD  ,  180, 390.0, 355.0, 0.81, TIE),
    play( 98900, LEAD  ,   40, 355.0, 355.0, 0.81, TIE),
    play( 98922, BASS  ,  270,  44.0,  44.0, 0.96, ONE),
    play( 98925, LEFT  ,  249,  88.0,  88.0, 0.90, MAJ),
    play( 98934, RIGHT ,  241, 176.0, 176.0, 0.88, POWER),
    play( 98992, LEAD  ,  218, 662.0, 734.0, 1.03, SINGLE),
    play( 99210, LEAD  ,  187, 734.0, 734.0, 1.03, TIE),
    play( 99239, BASS  ,  446,  32.9,  32.9, 1.00, ONE),
    play( 99239, LEFT  ,  572, 132.0, 132.0, 1.00, MAJ),
    hit( 99245, CRASH , 1.00, 1.0),
    hit( 99246, KICK  , 0.93, 55.0),
    play( 99248, RIGHT ,  564, 132.0, 132.0, 0.98, POWER),
    play( 99397, LEAD  ,  263, 734.0, 761.0, 1.03, TIE),
    play( 99660, LEAD  ,  190, 761.0, 777.0, 1.03, TIE),
    hit( 99693, KICK  , 1.00, 58.0),
    play( 99697, BASS  ,  399,  32.9,  32.9, 0.97, ONE),
    play( 99826, LEFT  ,  276, 132.0, 132.0, 0.96, SUS),
    hit( 99829, SNARE , 0.98, 175.0),
    play( 99835, RIGHT ,  268, 176.0, 176.0, 0.94, SUS),
    play( 99850, LEAD  ,   22, 777.0, 777.0, 1.03, TIE),
    play( 99878, LEAD  ,  187, 622.0, 619.0, 0.99, SINGLE),
    play(100065, LEAD  ,  155, 619.0, 630.0, 0.99, TIE),
    play(100108, LEFT  ,  358, 132.0, 132.0, 1.00, POWER),
    play(100117, RIGHT ,  350, 132.0, 132.0, 0.98, POWER),
    play(100120, BASS  ,  317,  32.9,  32.9, 1.00, ONE),
    hit(100131, KICK  , 0.95, 56.0),
    play(100220, LEAD  ,  115, 630.0, 703.0, 0.99, TIE),
    play(100335, LEAD  ,  135, 703.0, 703.0, 0.99, TIE),
    hit(100420, HAT   , 0.91, 0.0),
    play(100480, LEAD  ,  180, 541.0, 539.0, 0.95, SINGLE),
    play(100660, LEAD  ,  180, 539.0, 524.0, 0.95, TIE),
    play(100686, LEFT  ,  238,  99.0,  99.0, 0.83, POWER),
    play(100695, RIGHT ,  230, 176.0, 176.0, 0.81, TRIAD),
    play(100701, BASS  ,  264,  49.5,  49.5, 0.80, ONE),
    hit(100716, KICK  , 0.98, 59.0),
    play(100840, LEAD  ,  120, 524.0, 524.0, 0.95, TIE),
    play(100971, LEFT  ,  188, 117.0, 117.0, 0.85, POWER),
    play(100980, RIGHT ,  180, 117.0, 117.0, 0.83, POWER),
    play(100988, BASS  ,  200,  58.8,  58.8, 0.87, ONE),
    hit(101008, SNARE , 0.99, 176.0),
    play(101048, LEAD  ,  212, 493.0, 493.0, 0.68, SINGLE),
    play(101267, LEAD  ,   93, 697.0, 728.0, 1.04, SINGLE),
    play(101276, LEFT  ,  901, 196.0, 196.0, 1.00, MIN6),
    play(101285, RIGHT ,  893, 157.0, 157.0, 0.98, POWER),
    play(101288, BASS  ,  875,  39.2,  39.2, 1.00, ONE),
    play(101360, LEAD  ,  140, 728.0, 778.0, 1.04, TIE),
    play(101500, LEAD  ,  280, 778.0, 778.0, 1.04, TIE),
    hit(101588, KICK  , 1.00, 57.0),
    hit(101592, HAT   , 0.95, 0.0),
    play(101780, LEAD  ,  270, 778.0, 788.0, 1.04, TIE),
    hit(101886, KICK  , 0.98, 55.0),
    play(102050, LEAD  ,  330, 788.0, 785.0, 1.04, TIE),
    hit(102180, SNARE , 0.94, 171.0),
    play(102380, LEAD  ,  190, 785.0, 758.0, 1.04, TIE),
    play(102421, LEFT  ,  880, 117.0, 117.0, 0.96, MAJ),
    play(102426, BASS  ,  892,  36.9,  36.9, 0.92, ONE),
    play(102430, RIGHT ,  872, 117.0, 117.0, 0.94, MAJ),
    play(102570, LEAD  ,  450, 758.0, 777.0, 1.04, TIE),
    hit(102753, KICK  , 0.91, 58.0),
    hit(102757, HAT   , 0.86, 0.0),
    play(103020, LEAD  ,  160, 777.0, 799.0, 1.04, TIE),
    hit(103055, KICK  , 0.96, 56.0),
    play(103180, LEAD  ,  140, 799.0, 732.0, 1.04, TIE),
    play(103320, LEAD  ,  150, 732.0, 732.0, 1.04, TIE),
    hit(103352, SNARE , 0.96, 172.0),
    play(103354, BASS  ,  226,  55.3,  55.3, 0.90, ONE),
    play(103369, LEFT  ,  229, 176.0, 176.0, 0.91, TRIAD),
    play(103378, RIGHT ,  221, 176.0, 176.0, 0.89, TRIAD),
    play(103474, LEAD  ,  156, 525.0, 525.0, 0.74, SINGLE),
    play(103612, BASS  ,  270,  44.0,  44.0, 0.96, ONE),
    play(103615, LEFT  ,  249,  88.0,  88.0, 0.90, MAJ),
    play(103624, RIGHT ,  241, 176.0, 176.0, 0.88, POWER),
    play(103650, LEAD  ,  310, 412.0, 412.0, 0.80, SINGLE),
    play(103940, BASS  ,  446,  32.9,  32.9, 1.00, ONE),
    play(103940, LEFT  ,  572, 132.0, 132.0, 1.00, MAJ),
    hit(103944, CRASH , 1.00, 1.0),
    hit(103945, KICK  , 0.93, 59.0),
    play(103949, RIGHT ,  564, 132.0, 132.0, 0.98, POWER),
    play(104018, LEAD  ,  202, 514.0, 515.0, 1.00, SINGLE),
    play(104220, LEAD  ,  160, 515.0, 583.0, 1.00, TIE),
    play(104380, LEAD  ,  160, 583.0, 584.0, 1.00, TIE),
    hit(104390, KICK  , 1.00, 57.0),
    play(104398, BASS  ,  399,  32.9,  32.9, 0.97, ONE),
    play(104527, LEFT  ,  276, 132.0, 132.0, 0.96, SUS),
    hit(104533, SNARE , 0.98, 173.0),
    play(104536, RIGHT ,  268, 176.0, 176.0, 0.94, SUS),
    play(104540, LEAD  ,  240, 584.0, 619.0, 1.00, TIE),
    play(104780, LEAD  ,  170, 619.0, 625.0, 1.00, TIE),
    play(104809, LEFT  ,  358, 132.0, 132.0, 1.00, POWER),
    play(104818, RIGHT ,  350, 132.0, 132.0, 0.98, POWER),
    play(104820, BASS  ,  317,  32.9,  32.9, 1.00, ONE),
    hit(104830, KICK  , 0.95, 55.0),
    play(104950, LEAD  ,  240, 625.0, 625.0, 1.00, TIE),
    hit(105130, HAT   , 0.91, 0.0),
    play(105195, LEAD  ,  295, 528.0, 518.0, 0.94, SINGLE),
    play(105387, LEFT  ,  238,  99.0,  99.0, 0.83, POWER),
    play(105396, RIGHT ,  230, 176.0, 176.0, 0.81, TRIAD),
    play(105402, BASS  ,  264,  49.5,  49.5, 0.80, ONE),
    hit(105434, KICK  , 0.98, 58.0),
    play(105490, LEAD  ,  220, 518.0, 526.0, 0.94, TIE),
    play(105672, LEFT  ,  188, 117.0, 117.0, 0.85, POWER),
    play(105681, RIGHT ,  180, 117.0, 117.0, 0.83, POWER),
    play(105689, BASS  ,  200,  58.8,  58.8, 0.87, ONE),
    play(105710, LEAD  ,   90, 526.0, 526.0, 0.94, TIE),
    hit(105723, SNARE , 0.99, 174.0),
    play(105800, LEAD  ,  276, 616.0, 616.0, 0.83, SINGLE),
    play(105977, LEFT  ,  901, 196.0, 196.0, 1.00, MIN6),
    play(105986, RIGHT ,  893, 157.0, 157.0, 0.98, POWER),
    play(105989, BASS  ,  875,  39.2,  39.2, 1.00, ONE),
    play(106100, LEAD  ,  220, 521.0, 522.0, 0.90, SINGLE),
    hit(106295, KICK  , 1.00, 56.0),
    hit(106299, HAT   , 0.95, 0.0),
    play(106320, LEAD  ,  230, 522.0, 509.0, 0.90, TIE),
    play(106550, LEAD  ,   10, 509.0, 509.0, 0.90, TIE),
    play(106570, LEAD  ,  290, 468.0, 468.0, 0.78, SINGLE),
    hit(106582, KICK  , 0.98, 59.0),
    play(106865, LEAD  ,  195, 391.0, 391.0, 0.75, SINGLE),
    hit(106883, SNARE , 0.94, 175.0),
    play(107070, LEAD  ,  250, 515.0, 515.0, 0.78, SINGLE),
    play(107122, LEFT  ,  880, 117.0, 117.0, 0.96, MAJ),
    play(107127, BASS  ,  892,  36.9,  36.9, 0.92, ONE),
    play(107131, RIGHT ,  872, 117.0, 117.0, 0.94, MAJ),
    play(107320, LEAD  ,  220, 479.0, 479.0, 0.76, SINGLE),
    hit(107461, KICK  , 0.91, 57.0),
    hit(107465, HAT   , 0.86, 0.0),
    play(107560, LEAD  ,  130, 682.0, 680.0, 0.91, SINGLE),
    play(107690, LEAD  ,  195, 680.0, 795.0, 0.91, TIE),
    hit(107764, KICK  , 0.96, 55.0),
    play(107885, LEAD  ,   85, 795.0, 795.0, 0.91, TIE),
    play(107990, LEAD  ,  185, 703.0, 703.0, 0.94, SINGLE),
    play(108055, BASS  ,  226,  55.3,  55.3, 0.90, ONE),
    hit(108057, SNARE , 0.96, 176.0),
    play(108070, LEFT  ,  229, 176.0, 176.0, 0.91, TRIAD),
    play(108079, RIGHT ,  221, 176.0, 176.0, 0.89, TRIAD),
    play(108186, LEAD  ,  254, 518.0, 524.0, 0.98, SINGLE),
    play(108313, BASS  ,  270,  44.0,  44.0, 0.96, ONE),
    play(108316, LEFT  ,  249,  88.0,  88.0, 0.90, MAJ),
    play(108325, RIGHT ,  241, 176.0, 176.0, 0.88, POWER),
    play(108440, LEAD  ,  320, 524.0, 516.0, 0.98, TIE),
    play(108627, BASS  ,  446,  32.9,  32.9, 1.00, ONE),
    play(108627, LEFT  ,  572, 132.0, 132.0, 1.00, MAJ),
    hit(108631, CRASH , 1.00, 1.0),
    hit(108632, KICK  , 0.93, 58.0),
    play(108636, RIGHT ,  564, 132.0, 132.0, 0.98, POWER),
    play(108760, LEAD  ,  350, 516.0, 515.0, 0.98, TIE),
    play(109085, BASS  ,  399,  32.9,  32.9, 0.97, ONE),
    hit(109107, KICK  , 1.00, 56.0),
    play(109110, LEAD  ,  210, 515.0, 521.0, 0.98, TIE),
    play(109214, LEFT  ,  276, 132.0, 132.0, 0.96, SUS),
    play(109223, RIGHT ,  268, 176.0, 176.0, 0.94, SUS),
    hit(109234, SNARE , 0.98, 171.0),
    play(109320, LEAD  ,   40, 521.0, 521.0, 0.98, TIE),
    play(109366, LEAD  ,  154, 862.0, 940.0, 1.00, SINGLE),
    play(109496, LEFT  ,  358, 132.0, 132.0, 1.00, POWER),
    play(109505, RIGHT ,  350, 132.0, 132.0, 0.98, POWER),
    play(109508, BASS  ,  317,  32.9,  32.9, 1.00, ONE),
    play(109520, LEAD  ,  120, 940.0, 950.0, 1.00, TIE),
    hit(109535, KICK  , 0.95, 59.0),
    play(109640, LEAD  ,  311, 950.0, 953.0, 1.00, TIE),
    hit(109820, HAT   , 0.91, 0.0),
    play(109951, LEAD  ,   61, 953.0, 953.0, 1.00, TIE),
    play(110020, LEAD  ,  166, 800.0, 800.0, 0.93, SINGLE),
    play(110074, LEFT  ,  238,  99.0,  99.0, 0.83, POWER),
    play(110083, RIGHT ,  230, 176.0, 176.0, 0.81, TRIAD),
    play(110089, BASS  ,  264,  49.5,  49.5, 0.80, ONE),
    hit(110161, KICK  , 0.98, 57.0),
    play(110200, LEAD  ,  172, 710.0, 735.0, 0.93, SINGLE),
    play(110359, LEFT  ,  188, 117.0, 117.0, 0.85, POWER),
    play(110368, RIGHT ,  180, 117.0, 117.0, 0.83, POWER),
    play(110372, LEAD  ,   49, 735.0, 735.0, 0.93, TIE),
    play(110376, BASS  ,  200,  58.8,  58.8, 0.87, ONE),
    play(110423, LEAD  ,  256, 635.0, 635.0, 0.92, SINGLE),
    hit(110426, SNARE , 0.99, 172.0),
    play(110664, LEFT  ,  901, 196.0, 196.0, 1.00, MIN6),
    play(110673, RIGHT ,  893, 157.0, 157.0, 0.98, POWER),
    play(110676, BASS  ,  875,  39.2,  39.2, 1.00, ONE),
    play(110690, LEAD  ,  140, 723.0, 782.0, 0.84, SINGLE),
    play(110830, LEAD  ,   37, 782.0, 782.0, 0.84, TIE),
    play(110897, LEAD  ,  140, 723.0, 782.0, 0.84, SINGLE),
    hit(111003, KICK  , 1.00, 55.0),
    hit(111007, HAT   , 0.95, 0.0),
    play(111037, LEAD  ,   37, 782.0, 782.0, 0.84, TIE),
    play(111094, LEAD  ,  140, 723.0, 782.0, 0.84, SINGLE),
    play(111234, LEAD  ,   37, 782.0, 782.0, 0.84, TIE),
    play(111290, LEAD  ,  140, 723.0, 782.0, 0.84, SINGLE),
    hit(111303, KICK  , 0.98, 58.0),
    play(111430, LEAD  ,   37, 782.0, 782.0, 0.84, TIE),
    play(111478, LEAD  ,  140, 723.0, 782.0, 0.84, SINGLE),
    hit(111579, SNARE , 0.94, 173.0),
    play(111618, LEAD  ,   37, 782.0, 782.0, 0.84, TIE),
    play(111680, LEAD  ,  230, 770.0, 794.0, 1.00, SINGLE),
    play(111809, LEFT  ,  880, 117.0, 117.0, 0.96, MAJ),
    play(111814, BASS  ,  892,  36.9,  36.9, 0.92, ONE),
    play(111818, RIGHT ,  872, 117.0, 117.0, 0.94, MAJ),
    hit(111860, KICK  , 0.91, 56.0),
    play(111910, LEAD  ,  200, 794.0, 787.0, 1.00, TIE),
    play(112110, LEAD  ,   50, 787.0, 787.0, 1.00, TIE),
    hit(112156, CRASH , 1.00, 1.0),
    hit(112160, SNARE , 0.96, 174.0),
    play(112165, LEAD  ,  287, 954.0, 954.0, 0.95, SINGLE),
    hit(112448, SNARE , 0.90, 175.0),
    play(112463, LEAD  ,  147, 899.0, 899.0, 0.86, SINGLE),
    hit(112588, SNARE , 0.90, 176.0),
    play(112610, LEAD  ,  120, 954.0, 954.0, 0.88, SINGLE),
    hit(112736, CRASH , 1.00, 1.0),
    hit(112739, SNARE , 0.90, 171.0),
    play(112742, BASS  ,  226,  55.3,  55.3, 0.90, ONE),
    play(112750, LEAD  ,  119, 746.0, 791.0, 1.00, SINGLE),
    play(112757, LEFT  ,  229, 176.0, 176.0, 0.91, TRIAD),
    play(112766, RIGHT ,  221, 176.0, 176.0, 0.89, TRIAD),
    play(112869, LEAD  ,  155, 791.0, 805.0, 1.00, TIE),
    play(113000, BASS  ,  270,  44.0,  44.0, 0.96, ONE),
    play(113003, LEFT  ,  249,  88.0,  88.0, 0.90, MAJ),
    play(113012, RIGHT ,  241, 176.0, 176.0, 0.88, POWER),
    play(113024, LEAD  ,  236, 805.0, 712.0, 1.00, TIE),
    hit(113044, SNARE , 0.90, 172.0),
    play(113260, LEAD  ,    8, 712.0, 712.0, 1.00, TIE),
    // Schlussakzent
    play(113340, BASS  ,  446,  32.9,  32.9, 1.00, ONE),
    play(113340, LEFT  ,  572, 132.0, 132.0, 1.00, MAJ),
    play(113344, LEAD  ,  538, 132.0, 132.0, 0.94, MAJ),
    hit(113346, CRASH , 1.00, 1.0),
    hit(113349, KICK  , 0.96, 59.0),
    play(113349, RIGHT ,  564, 132.0, 132.0, 0.98, POWER),
    hit(113786, KICK  , 0.93, 57.0),
    play(113798, BASS  ,  399,  32.9,  32.9, 0.97, ONE),
    play(113920, LEAD  ,  252, 176.0, 176.0, 0.94, TRIAD),
    play(113927, LEFT  ,  276, 132.0, 132.0, 0.96, SUS),
    play(113936, RIGHT ,  268, 176.0, 176.0, 0.94, SUS),
    hit(113947, SNARE , 0.98, 173.0),
    play(114209, LEFT  ,  646, 132.0, 132.0, 1.00, POWER),
    play(114214, LEAD  ,  640, 132.0, 132.0, 0.94, POWER),
    play(114218, RIGHT ,  638, 132.0, 132.0, 0.98, POWER),
    hit(114219, KICK  , 1.00, 55.0),
    play(114220, BASS  ,  681,  32.9,  32.9, 1.00, ONE),
    play(114913, BASS  ,  140,  58.3,  54.8, 0.83, ONE),
    // Leiser Nachsatz mit Basspedal
    play(118432, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(118432, LEFT  ,  619, 132.0, 132.0, 0.85, MAJ),
    play(118441, RIGHT ,  611, 132.0, 132.0, 0.83, MAJ),
    play(119070, LEFT  ,  297, 132.0, 132.0, 0.85, SUS),
    play(119077, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(119079, RIGHT ,  289, 176.0, 176.0, 0.83, SUS),
    play(119370, LEFT  ,  415, 132.0, 132.0, 0.85, MAJ),
    play(119379, RIGHT ,  407, 132.0, 132.0, 0.83, POWER),
    play(119747, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(119990, LEFT  ,  402, 197.0, 197.0, 0.85, ONE),
    play(119999, RIGHT ,  394, 176.0, 176.0, 0.83, POWER),
    play(120349, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(120660, LEFT  , 1130, 196.0, 196.0, 0.85, MIN6),
    play(120669, RIGHT , 1122, 157.0, 157.0, 0.83, POWER),
    play(121006, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(121624, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(121930, LEFT  ,  977, 117.0, 117.0, 0.85, MAJ),
    play(121939, RIGHT ,  969, 117.0, 117.0, 0.83, POWER),
    play(122276, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(122927, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(122939, LEFT  ,  255, 176.0, 176.0, 0.85, TRIAD),
    play(122948, RIGHT ,  247, 176.0, 176.0, 0.83, TRIAD),
    play(123201, LEFT  ,  300,  88.0,  88.0, 0.85, MAJ),
    play(123210, RIGHT ,  292, 176.0, 176.0, 0.83, POWER),
    play(123539, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(123539, LEFT  ,  619, 132.0, 132.0, 0.85, MAJ),
    play(123548, RIGHT ,  611, 132.0, 132.0, 0.83, MAJ),
    play(124177, LEFT  ,  297, 132.0, 132.0, 0.85, SUS),
    play(124184, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(124186, RIGHT ,  289, 176.0, 176.0, 0.83, SUS),
    play(124477, LEFT  ,  415, 132.0, 132.0, 0.85, MAJ),
    play(124486, RIGHT ,  407, 132.0, 132.0, 0.83, POWER),
    play(124854, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(125097, LEFT  ,  402, 197.0, 197.0, 0.85, ONE),
    play(125106, RIGHT ,  394, 176.0, 176.0, 0.83, POWER),
    play(125456, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(125767, LEFT  , 1130, 196.0, 196.0, 0.85, MIN6),
    play(125776, RIGHT , 1122, 157.0, 157.0, 0.83, POWER),
    play(126114, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(126731, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(127037, LEFT  ,  977, 117.0, 117.0, 0.85, MAJ),
    play(127046, RIGHT ,  969, 117.0, 117.0, 0.83, POWER),
    play(127383, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(128034, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(128046, LEFT  ,  255, 176.0, 176.0, 0.85, TRIAD),
    play(128055, RIGHT ,  247, 176.0, 176.0, 0.83, TRIAD),
    play(128308, LEFT  ,  300,  88.0,  88.0, 0.85, MAJ),
    play(128317, RIGHT ,  292, 176.0, 176.0, 0.83, POWER),
    play(128646, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(128646, LEFT  ,  619, 132.0, 132.0, 0.85, MAJ),
    play(128655, RIGHT ,  611, 132.0, 132.0, 0.83, MAJ),
    play(129284, LEFT  ,  297, 132.0, 132.0, 0.85, SUS),
    play(129291, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(129293, RIGHT ,  289, 176.0, 176.0, 0.83, SUS),
    play(129584, LEFT  ,  415, 132.0, 132.0, 0.85, MAJ),
    play(129593, RIGHT ,  407, 132.0, 132.0, 0.83, POWER),
    play(129961, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(130204, LEFT  ,  402, 197.0, 197.0, 0.85, ONE),
    play(130213, RIGHT ,  394, 176.0, 176.0, 0.83, POWER),
    play(130563, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(130874, LEFT  , 1130, 196.0, 196.0, 0.85, MIN6),
    play(130883, RIGHT , 1122, 157.0, 157.0, 0.83, POWER),
    play(131220, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(131838, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(132144, LEFT  ,  977, 117.0, 117.0, 0.85, MAJ),
    play(132153, RIGHT ,  969, 117.0, 117.0, 0.83, POWER),
    play(132490, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(133141, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(133153, LEFT  ,  255, 176.0, 176.0, 0.85, TRIAD),
    play(133162, RIGHT ,  247, 176.0, 176.0, 0.83, TRIAD),
    play(133415, LEFT  ,  300,  88.0,  88.0, 0.85, MAJ),
    play(133424, RIGHT ,  292, 176.0, 176.0, 0.83, POWER),
    play(133753, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(133753, LEFT  ,  619, 132.0, 132.0, 0.85, MAJ),
    play(133762, RIGHT ,  611, 132.0, 132.0, 0.83, MAJ),
    play(134391, LEFT  ,  297, 132.0, 132.0, 0.85, SUS),
    play(134398, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(134400, RIGHT ,  289, 176.0, 176.0, 0.83, SUS),
    play(134690, LEFT  ,  415, 132.0, 132.0, 0.85, MAJ),
    play(134699, RIGHT ,  407, 132.0, 132.0, 0.83, POWER),
    play(135066, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(135309, LEFT  ,  402, 197.0, 197.0, 0.85, ONE),
    play(135318, RIGHT ,  394, 176.0, 176.0, 0.83, POWER),
    play(135668, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(135979, LEFT  , 1129, 196.0, 196.0, 0.85, MIN6),
    play(135988, RIGHT , 1121, 157.0, 157.0, 0.83, POWER),
    play(136325, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(136942, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(137248, LEFT  ,  976, 117.0, 117.0, 0.85, MAJ),
    play(137257, RIGHT ,  968, 117.0, 117.0, 0.83, POWER),
    play(137594, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(138243, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    play(138256, LEFT  ,  255, 176.0, 176.0, 0.85, TRIAD),
    play(138265, RIGHT ,  247, 176.0, 176.0, 0.83, TRIAD),
    play(138517, LEFT  ,  300,  88.0,  88.0, 0.85, MAJ),
    play(138526, RIGHT ,  292, 176.0, 176.0, 0.83, POWER),
    // Hi-Hat setzt ein
    play(138855, BASS  ,  280,  33.0,  33.0, 0.95, PEDAL),
    play(138855, LEFT  ,  618, 132.0, 132.0, 0.85, MAJ),
    hit(138856, HAT   , 0.69, 1.0),
    play(138864, RIGHT ,  610, 132.0, 132.0, 0.83, MAJ),
    play(139492, LEFT  ,  296, 132.0, 132.0, 0.85, SUS),
    play(139499, BASS  ,  280,  33.0,  33.0, 0.90, PEDAL),
    hit(139500, HAT   , 0.69, 1.0),
    play(139501, RIGHT ,  288, 176.0, 176.0, 0.83, SUS),
    play(139792, LEFT  ,  414, 132.0, 132.0, 0.85, MAJ),
    play(139801, RIGHT ,  406, 132.0, 132.0, 0.83, POWER),
    play(140167, BASS  ,  280,  33.0,  33.0, 0.95, PEDAL),
    hit(140168, HAT   , 0.69, 1.0),
    play(140410, LEFT  ,  401, 197.0, 197.0, 0.85, ONE),
    play(140419, RIGHT ,  393, 176.0, 176.0, 0.83, POWER),
    play(140768, BASS  ,  280,  33.0,  33.0, 0.90, PEDAL),
    hit(140769, HAT   , 0.69, 1.0),
    play(141079, LEFT  , 1128, 196.0, 196.0, 0.85, MIN6),
    play(141088, RIGHT , 1120, 157.0, 157.0, 0.83, POWER),
    play(141424, BASS  ,  280,  33.0,  33.0, 0.95, PEDAL),
    hit(141426, HAT   , 0.69, 1.0),
    play(142041, BASS  ,  280,  33.0,  33.0, 0.90, PEDAL),
    hit(142042, HAT   , 0.69, 1.0),
    play(142346, LEFT  ,  975, 117.0, 117.0, 0.85, MAJ),
    play(142355, RIGHT ,  967, 117.0, 117.0, 0.83, POWER),
    play(142692, BASS  ,  280,  33.0,  33.0, 0.95, PEDAL),
    hit(142693, HAT   , 0.69, 1.0),
    play(143341, BASS  ,  280,  33.0,  33.0, 0.90, PEDAL),
    hit(143342, HAT   , 0.69, 1.0),
    play(143353, LEFT  ,  255, 176.0, 176.0, 0.85, TRIAD),
    play(143362, RIGHT ,  247, 176.0, 176.0, 0.83, TRIAD),
    play(143614, LEFT  ,  299,  88.0,  88.0, 0.85, MAJ),
    play(143623, RIGHT ,  291, 176.0, 176.0, 0.83, POWER),
    play(143952, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    play(143952, LEFT  ,  615, 132.0, 132.0, 0.85, MAJ),
    hit(143953, HAT   , 0.69, 1.0),
    play(143961, RIGHT ,  607, 132.0, 132.0, 0.83, MAJ),
    play(144586, LEFT  ,  295, 132.0, 132.0, 0.85, SUS),
    play(144593, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(144594, HAT   , 0.69, 1.0),
    play(144595, RIGHT ,  287, 176.0, 176.0, 0.83, SUS),
    play(144884, LEFT  ,  412, 132.0, 132.0, 0.85, MAJ),
    play(144893, RIGHT ,  404, 132.0, 132.0, 0.83, POWER),
    play(145259, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    hit(145260, HAT   , 0.69, 1.0),
    play(145500, LEFT  ,  400, 197.0, 197.0, 0.85, ONE),
    play(145509, RIGHT ,  392, 176.0, 176.0, 0.83, POWER),
    play(145857, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(145858, HAT   , 0.69, 1.0),
    play(146166, LEFT  , 1123, 196.0, 196.0, 0.85, MIN6),
    play(146175, RIGHT , 1115, 157.0, 157.0, 0.83, POWER),
    play(146510, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    hit(146511, HAT   , 0.69, 1.0),
    play(147123, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(147124, HAT   , 0.69, 1.0),
    play(147428, LEFT  ,  970, 117.0, 117.0, 0.85, MAJ),
    play(147437, RIGHT ,  962, 117.0, 117.0, 0.83, POWER),
    hit(147772, HAT   , 0.69, 1.0),
    play(147772, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    play(148418, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(148419, HAT   , 0.69, 1.0),
    play(148430, LEFT  ,  254, 176.0, 176.0, 0.85, TRIAD),
    play(148439, RIGHT ,  246, 176.0, 176.0, 0.83, TRIAD),
    play(148690, LEFT  ,  298,  88.0,  88.0, 0.85, MAJ),
    play(148699, RIGHT ,  290, 176.0, 176.0, 0.83, POWER),
    play(149026, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(149026, LEFT  ,  619, 132.0, 132.0, 0.85, MAJ),
    hit(149027, HAT   , 0.69, 1.0),
    play(149035, RIGHT ,  611, 132.0, 132.0, 0.83, MAJ),
    play(149664, LEFT  ,  297, 132.0, 132.0, 0.85, SUS),
    play(149671, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(149672, HAT   , 0.69, 1.0),
    play(149673, RIGHT ,  289, 176.0, 176.0, 0.83, SUS),
    play(149964, LEFT  ,  415, 132.0, 132.0, 0.85, MAJ),
    play(149973, RIGHT ,  407, 132.0, 132.0, 0.83, POWER),
    play(150341, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    hit(150342, HAT   , 0.69, 1.0),
    play(150584, LEFT  ,  402, 197.0, 197.0, 0.85, ONE),
    play(150593, RIGHT ,  394, 176.0, 176.0, 0.83, POWER),
    play(150943, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(150944, HAT   , 0.69, 1.0),
    play(151254, LEFT  , 1130, 196.0, 196.0, 0.85, MIN6),
    play(151263, RIGHT , 1122, 157.0, 157.0, 0.83, POWER),
    play(151600, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    hit(151602, HAT   , 0.69, 1.0),
    play(152218, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(152219, HAT   , 0.69, 1.0),
    play(152524, LEFT  ,  977, 117.0, 117.0, 0.85, MAJ),
    play(152533, RIGHT ,  969, 117.0, 117.0, 0.83, POWER),
    play(152870, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    hit(152871, HAT   , 0.69, 1.0),
    play(153521, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(153522, HAT   , 0.69, 1.0),
    play(153533, LEFT  ,  255, 176.0, 176.0, 0.85, TRIAD),
    play(153542, RIGHT ,  247, 176.0, 176.0, 0.83, TRIAD),
    play(153795, LEFT  ,  300,  88.0,  88.0, 0.85, MAJ),
    play(153804, RIGHT ,  292, 176.0, 176.0, 0.83, POWER),
    play(154133, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    play(154133, LEFT  ,  618, 132.0, 132.0, 0.85, MAJ),
    hit(154134, HAT   , 0.69, 1.0),
    play(154142, RIGHT ,  610, 132.0, 132.0, 0.83, MAJ),
    play(154771, LEFT  ,  296, 132.0, 132.0, 0.85, SUS),
    play(154778, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(154779, HAT   , 0.69, 1.0),
    play(154780, RIGHT ,  288, 176.0, 176.0, 0.83, SUS),
    play(155070, LEFT  ,  414, 132.0, 132.0, 0.85, MAJ),
    play(155079, RIGHT ,  406, 132.0, 132.0, 0.83, POWER),
    play(155446, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    hit(155447, HAT   , 0.69, 1.0),
    play(155689, LEFT  ,  402, 197.0, 197.0, 0.85, ONE),
    play(155698, RIGHT ,  394, 176.0, 176.0, 0.83, POWER),
    play(156048, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(156049, HAT   , 0.69, 1.0),
    play(156358, LEFT  , 1129, 196.0, 196.0, 0.85, MIN6),
    play(156367, RIGHT , 1121, 157.0, 157.0, 0.83, POWER),
    play(156704, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    hit(156706, HAT   , 0.69, 1.0),
    play(157321, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(157322, HAT   , 0.69, 1.0),
    play(157627, LEFT  ,  976, 117.0, 117.0, 0.85, MAJ),
    play(157636, RIGHT ,  968, 117.0, 117.0, 0.83, POWER),
    play(157973, BASS  ,  281,  33.0,  33.0, 0.95, PEDAL),
    hit(157974, HAT   , 0.69, 1.0),
    play(158622, BASS  ,  281,  33.0,  33.0, 0.90, PEDAL),
    hit(158623, HAT   , 0.69, 1.0),
    play(158635, LEFT  ,  255, 176.0, 176.0, 0.85, TRIAD),
    play(158644, RIGHT ,  247, 176.0, 176.0, 0.83, TRIAD),
    play(158896, LEFT  ,  300,  88.0,  88.0, 0.85, MAJ),
    play(158905, RIGHT ,  292, 176.0, 176.0, 0.83, POWER),
    // Letzte Gitarrenphrasen
    play(159123, LEAD  ,  108, 147.0, 147.0, 0.61, SUS),
    play(159234, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    play(159234, LEAD  ,  612, 132.0, 132.0, 0.96, POWER),
    play(159234, LEFT  ,  615, 132.0, 132.0, 0.85, MAJ),
    hit(159235, HAT   , 0.69, 1.0),
    play(159243, RIGHT ,  607, 132.0, 132.0, 0.83, MAJ),
    play(159868, LEAD  ,  295, 176.0, 176.0, 0.83, TRIAD),
    play(159868, LEFT  ,  295, 132.0, 132.0, 0.85, SUS),
    play(159876, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(159877, HAT   , 0.69, 1.0),
    play(159878, RIGHT ,  287, 176.0, 176.0, 0.83, SUS),
    play(160167, LEFT  ,  412, 132.0, 132.0, 0.85, MAJ),
    play(160176, LEAD  ,  355, 132.0, 132.0, 0.93, POWER),
    play(160176, RIGHT ,  404, 132.0, 132.0, 0.83, POWER),
    play(160541, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    hit(160542, HAT   , 0.69, 1.0),
    play(160636, LEAD  ,  121, 176.0, 176.0, 0.76, SUS),
    play(160779, LEAD  ,  143, 157.0, 157.0, 0.87, ONE),
    play(160782, LEFT  ,  400, 197.0, 197.0, 0.85, ONE),
    play(160791, RIGHT ,  392, 176.0, 176.0, 0.83, POWER),
    play(160928, LEAD  ,  197, 197.0, 197.0, 0.88, ONE),
    play(161140, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(161141, HAT   , 0.69, 1.0),
    play(161163, LEAD  ,  152, 234.0, 234.0, 0.72, ONE),
    play(161436, LEAD  ,  939, 157.0, 157.0, 1.00, POWER),
    play(161448, LEFT  , 1123, 196.0, 196.0, 0.85, MIN6),
    play(161457, RIGHT , 1115, 157.0, 157.0, 0.83, POWER),
    play(161793, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    hit(161794, HAT   , 0.69, 1.0),
    play(162406, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(162408, HAT   , 0.69, 1.0),
    play(162676, LEAD  ,  933, 117.0, 117.0, 0.92, MAJ),
    play(162711, LEFT  ,  971, 117.0, 117.0, 0.85, MAJ),
    play(162720, RIGHT ,  963, 117.0, 117.0, 0.83, POWER),
    play(163055, BASS  ,  279,  33.0,  33.0, 0.95, PEDAL),
    hit(163056, HAT   , 0.69, 1.0),
    play(163688, LEAD  ,  235, 176.0, 176.0, 0.94, TRIAD),
    play(163702, BASS  ,  279,  33.0,  33.0, 0.90, PEDAL),
    hit(163703, HAT   , 0.69, 1.0),
    play(163714, LEFT  ,  254, 176.0, 176.0, 0.85, TRIAD),
    play(163723, RIGHT ,  246, 176.0, 176.0, 0.83, TRIAD),
    play(163936, LEAD  ,  247, 176.0, 176.0, 0.83, POWER),
    play(163974, LEFT  ,  298,  88.0,  88.0, 0.85, MAJ),
    play(163983, RIGHT ,  290, 176.0, 176.0, 0.83, POWER),
    play(164202, LEAD  ,  104, 147.0, 147.0, 0.61, SUS),
    play(164310, BASS  ,  270,  33.0,  33.0, 0.95, PEDAL),
    play(164310, LEAD  ,  593, 132.0, 132.0, 0.96, POWER),
    play(164310, LEFT  ,  596, 132.0, 132.0, 0.85, MAJ),
    hit(164311, HAT   , 0.69, 1.0),
    play(164319, RIGHT ,  588, 132.0, 132.0, 0.83, MAJ),
    play(164924, LEAD  ,  286, 176.0, 176.0, 0.83, TRIAD),
    play(164924, LEFT  ,  286, 132.0, 132.0, 0.85, SUS),
    hit(164932, HAT   , 0.69, 1.0),
    play(164932, BASS  ,  270,  33.0,  33.0, 0.90, PEDAL),
    play(164933, RIGHT ,  278, 176.0, 176.0, 0.83, SUS),
    play(165213, LEFT  ,  399, 132.0, 132.0, 0.85, MAJ),
    play(165222, RIGHT ,  391, 132.0, 132.0, 0.83, POWER),
    play(165223, LEAD  ,  344, 132.0, 132.0, 0.93, POWER),
    play(165577, BASS  ,  270,  33.0,  33.0, 0.95, PEDAL),
    hit(165578, HAT   , 0.69, 1.0),
    play(165668, LEAD  ,  117, 176.0, 176.0, 0.76, SUS),
    play(165806, LEAD  ,  138, 157.0, 157.0, 0.87, ONE),
    play(165809, LEFT  ,  387, 197.0, 197.0, 0.85, ONE),
    play(165818, RIGHT ,  379, 176.0, 176.0, 0.83, POWER),
    play(165951, LEAD  ,  190, 197.0, 197.0, 0.88, ONE),
    play(166156, BASS  ,  270,  33.0,  33.0, 0.90, PEDAL),
    hit(166157, HAT   , 0.69, 1.0),
    play(166178, LEAD  ,  147, 234.0, 234.0, 0.72, ONE),
    play(166442, LEAD  ,  909, 157.0, 157.0, 1.00, POWER),
    play(166455, LEFT  , 1088, 196.0, 196.0, 0.85, MIN6),
    play(166464, RIGHT , 1080, 157.0, 157.0, 0.83, POWER),
    play(166789, BASS  ,  270,  33.0,  33.0, 0.95, PEDAL),
    hit(166790, HAT   , 0.69, 1.0),
    play(167382, BASS  ,  270,  33.0,  33.0, 0.90, PEDAL),
    hit(167384, HAT   , 0.69, 1.0),
    play(167644, LEAD  ,  903, 117.0, 117.0, 0.92, MAJ),
    play(167677, LEFT  ,  940, 117.0, 117.0, 0.85, MAJ),
    play(167686, RIGHT ,  932, 117.0, 117.0, 0.83, POWER),
    play(168011, BASS  ,  270,  33.0,  33.0, 0.95, PEDAL),
    hit(168012, HAT   , 0.69, 1.0),
    play(168624, LEAD  ,  227, 176.0, 176.0, 0.94, TRIAD),
    play(168638, BASS  ,  270,  33.0,  33.0, 0.90, PEDAL),
    hit(168639, HAT   , 0.69, 1.0),
    play(168648, LEFT  ,  246, 176.0, 176.0, 0.85, TRIAD),
    play(168657, RIGHT ,  238, 176.0, 176.0, 0.83, TRIAD),
    play(168863, LEAD  ,  240, 176.0, 176.0, 0.83, POWER),
    play(168900, LEFT  ,  289,  88.0,  88.0, 0.85, MAJ),
    play(168909, RIGHT ,  281, 176.0, 176.0, 0.83, POWER),
    play(169119, LEAD  ,  104, 147.0, 147.0, 0.61, SUS),
    play(169226, BASS  ,  269,  33.0,  33.0, 0.95, PEDAL),
    play(169226, LEAD  ,  589, 132.0, 132.0, 0.96, POWER),
    play(169226, LEFT  ,  593, 132.0, 132.0, 0.85, MAJ),
    hit(169227, HAT   , 0.69, 1.0),
    play(169235, RIGHT ,  585, 132.0, 132.0, 0.83, MAJ),
    play(169837, LEAD  ,  284, 176.0, 176.0, 0.83, TRIAD),
    play(169837, LEFT  ,  284, 132.0, 132.0, 0.85, SUS),
    play(169844, BASS  ,  269,  33.0,  33.0, 0.90, PEDAL),
    hit(169845, HAT   , 0.69, 1.0),
    play(169846, RIGHT ,  276, 176.0, 176.0, 0.83, SUS),
    play(170124, LEFT  ,  397, 132.0, 132.0, 0.85, MAJ),
    play(170133, LEAD  ,  342, 132.0, 132.0, 0.93, POWER),
    play(170133, RIGHT ,  389, 132.0, 132.0, 0.83, POWER),
    play(170486, BASS  ,  269,  33.0,  33.0, 0.95, PEDAL),
    hit(170487, HAT   , 0.69, 1.0),
    play(170576, LEAD  ,  116, 176.0, 176.0, 0.76, SUS),
    play(170713, LEAD  ,  137, 157.0, 157.0, 0.87, ONE),
    play(170717, LEFT  ,  385, 197.0, 197.0, 0.85, ONE),
    play(170726, RIGHT ,  377, 176.0, 176.0, 0.83, POWER),
    play(170857, LEAD  ,  189, 197.0, 197.0, 0.88, ONE),
    play(171061, BASS  ,  269,  33.0,  33.0, 0.90, PEDAL),
    hit(171062, HAT   , 0.69, 1.0),
    play(171083, LEAD  ,  147, 234.0, 234.0, 0.72, ONE),
    play(171346, LEAD  ,  904, 157.0, 157.0, 1.00, POWER),
    play(171358, LEFT  , 1081, 196.0, 196.0, 0.85, MIN6),
    play(171367, RIGHT , 1073, 157.0, 157.0, 0.83, POWER),
    play(171690, BASS  ,  269,  33.0,  33.0, 0.95, PEDAL),
    hit(171692, HAT   , 0.69, 1.0),
    play(172280, BASS  ,  269,  33.0,  33.0, 0.90, PEDAL),
    hit(172281, HAT   , 0.69, 1.0),
    play(172540, LEAD  ,  898, 117.0, 117.0, 0.92, MAJ),
    play(172574, LEFT  ,  935, 117.0, 117.0, 0.85, MAJ),
    play(172583, RIGHT ,  927, 117.0, 117.0, 0.83, POWER),
    play(172905, BASS  ,  269,  33.0,  33.0, 0.95, PEDAL),
    hit(172906, HAT   , 0.69, 1.0),
    play(173514, LEAD  ,  226, 176.0, 176.0, 0.94, TRIAD),
    play(173528, BASS  ,  269,  33.0,  33.0, 0.90, PEDAL),
    hit(173529, HAT   , 0.69, 1.0),
    play(173753, LEAD  ,  238, 176.0, 176.0, 0.83, POWER),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_is_in_order_and_complete() {
        let mut used = [false; TRACKS];
        let mut prev = 0;
        for e in SCORE {
            assert!(e.at >= prev && e.at < SONG_FRAMES);
            assert!(e.lane < TRACKS);
            if e.lane < KICK {
                assert!(e.frames > 0 && e.from > 0.0 && e.to > 0.0);
            }
            if e.lane >= LEFT && e.lane <= LEAD {
                assert!(e.shape < FRETS.len() || e.shape == TIE);
            }
            prev = e.at;
            used[e.lane] = true;
        }
        assert!(used.iter().all(|&x| x));
    }

    #[test]
    fn audio_does_not_depend_on_block_size() {
        let mut continuous = Song::new();
        let mut split = Song::new();
        let mut a = [0i16; 512];
        let mut b = [0i16; 512];
        let mut audible = false;
        for _ in 0..320 {
            continuous.render(&mut a);
            split.render(&mut b[..66]);
            split.render(&mut b[66..]);
            assert_eq!(a, b);
            audible |= a.iter().any(|&v| v != 0);
        }
        assert!(audible);
        let mut odd = [1i16; 3];
        let first = split.position_frames();
        split.render(&mut odd);
        assert_eq!(split.position_frames(), first + 1);
        assert_eq!(odd[2], 0);
    }

    #[test]
    fn end_inside_a_block_restarts_with_same_mix() {
        let mut song = Song::new();
        song.gains[CRASH] = 0.0;
        let mut start = [0i16; 12_000];
        song.render(&mut start);
        assert!(start.iter().any(|&x| x != 0));
        song.pos = SONG_FRAMES - 3;
        song.next = SCORE.len();
        let mut crossing = [0i16; 12_006];
        song.render(&mut crossing);
        assert_eq!(&crossing[6..], &start[..]);
        assert_eq!(song.gains[CRASH], 0.0);
        assert_eq!(song.position_frames(), 6000);
    }

    #[test]
    fn one_full_pass() {
        let mut song = Song::new();
        let mut peaks = [0.0_f32; TRACKS];
        for _ in 0..SONG_FRAMES {
            let frame = song.next_stems();
            for lane in 0..TRACKS {
                for value in frame[lane] {
                    assert!(value.is_finite());
                    peaks[lane] = peaks[lane].max(mag(value));
                }
            }
        }
        assert_eq!(song.position_frames(), 0);
        assert!(peaks.iter().all(|&x| x > 0.001));
    }

    #[test]
    fn seek_initial_hit_starts_before_first_hit() {
        let mut song = Song::new();
        song.seek_initial_hit();
        assert_eq!(song.position_frames(), BOOT_START_FRAME);
        assert_eq!(song.delay_idx as usize, (BOOT_START_FRAME / 4) % DELAY);

        // Die ersten 4 ms (192 Frames = 384 i16-Samples) vor hit(109, CRASH) sind still.
        let mut buf = [0i16; 192 * 2];
        song.render(&mut buf);
        assert!(buf.iter().all(|&s| s == 0));

        // Direkt danach setzt der erste Schlag ein.
        let mut hit_buf = [0i16; 256 * 2];
        song.render(&mut hit_buf);
        assert!(hit_buf.iter().any(|&s| s != 0));
    }

    #[test]
    fn render_matches_next_stems_and_silence_gate() {
        let mut via_render = Song::new();
        let mut via_stems = Song::new();
        // Ab ~19,1 s sind viele Spuren gleichzeitig aktiv (Gitarren + Bass + Drums).
        let start = 19_100 * 48;
        via_render.pos = start;
        via_render.delay_idx = ((start / 4) % DELAY) as u16;
        via_stems.pos = start;
        via_stems.delay_idx = ((start / 4) % DELAY) as u16;
        while via_render.next < SCORE.len() && SCORE[via_render.next].at < start {
            via_render.next += 1;
            via_stems.next += 1;
        }

        let mut buf = [0i16; 2 * 4096];
        let mut max_diff = 0i32;
        for _ in 0..8 {
            via_render.render(&mut buf);
            for i in 0..4096 {
                let mut l = 0.0_f32;
                let mut r = 0.0_f32;
                for stem in via_stems.next_stems() {
                    l += stem[0];
                    r += stem[1];
                }
                let ref_l = pcm(l);
                let ref_r = pcm(r);
                max_diff = max_diff.max((buf[i * 2] as i32 - ref_l as i32).abs());
                max_diff = max_diff.max((buf[i * 2 + 1] as i32 - ref_r as i32).abs());
            }
        }
        assert!(max_diff <= 1, "max_diff={max_diff}");
    }

    #[test]
    fn stage_a_presets_fit_under_2kib() {
        let total = core::mem::size_of_val(&CAB)
            + core::mem::size_of_val(&GUITAR_LANES)
            + core::mem::size_of_val(&GUITAR_TONE)
            + core::mem::size_of_val(&BASS_TONE)
            + core::mem::size_of_val(&WEIGHTS8)
            + core::mem::size_of_val(&BASS_MUL8)
            + core::mem::size_of_val(&PAN)
            + core::mem::size_of_val(&SEND)
            + core::mem::size_of_val(&LEVEL);
        assert!(total < 2048, "Stage-A presets too large: {total} bytes");
    }

    #[test]
    fn cab_biquads_are_strictly_stable() {
        for (model, stages) in CAB.iter().enumerate() {
            for (stage_idx, c) in stages.iter().enumerate() {
                let [b0, b1, b2, a1, a2] = *c;
                for val in [b0, b1, b2, a1, a2] {
                    assert!(
                        val.is_finite(),
                        "non-finite coeff in CAB[{model}][{stage_idx}]"
                    );
                }
                // Jury-/Schur-Stabilitätsbedingung für z^2 + a1*z + a2:
                // Pole liegen strikt im Einheitskreis genau dann, wenn:
                assert!(
                    a2.abs() < 1.0,
                    "unstable a2={a2} in CAB[{model}][{stage_idx}]"
                );
                assert!(
                    1.0 + a1 + a2 > 0.0,
                    "unstable 1+a1+a2 in CAB[{model}][{stage_idx}]"
                );
                assert!(
                    1.0 - a1 + a2 > 0.0,
                    "unstable 1-a1+a2 in CAB[{model}][{stage_idx}]"
                );
                // Explizite Polradius-Prüfung als Sicherheitsnetz
                let disc = a1 * a1 - 4.0 * a2;
                let max_r = if disc < 0.0 {
                    a2.sqrt()
                } else {
                    let s = disc.sqrt();
                    let r1 = ((-a1 + s) * 0.5).abs();
                    let r2 = ((-a1 - s) * 0.5).abs();
                    r1.max(r2)
                };
                assert!(
                    max_r < 0.9999,
                    "pole too close to unit circle: r={max_r} in CAB[{model}][{stage_idx}]"
                );
            }
        }
    }

    #[test]
    fn stage_a_presets_have_valid_ranges() {
        for (i, g) in GUITAR_LANES.iter().enumerate() {
            assert!(g.vibrato_speed > 0.0 && g.vibrato_speed.is_finite(), "lane {i}");
            assert!(g.depth >= 0.0 && g.depth.is_finite(), "lane {i}");
            assert!(g.drive > 0.0 && g.drive.is_finite(), "lane {i}");
            assert!(g.level > 0.0 && g.level.is_finite(), "lane {i}");
        }
        let gt = GUITAR_TONE;
        for d in [gt.bend_decay, gt.edge_decay, gt.attack_decay, gt.env_decay] {
            assert!(d > 0.0 && d < 1.0, "invalid guitar decay {d}");
        }
        let bt = BASS_TONE;
        for d in [bt.edge_decay, bt.attack_decay, bt.env_decay] {
            assert!(d > 0.0 && d < 1.0, "invalid bass decay {d}");
        }
        for &s in &SEND {
            assert!((0.0..=1.0).contains(&s), "invalid send {s}");
        }
        for &l in &LEVEL {
            assert!(l > 0.0 && l.is_finite(), "invalid level {l}");
        }
    }

    #[test]
    fn bench_two_seconds_audio() {
        let mut song = Song::new();
        song.seek_initial_hit();
        let mut buf = vec![0i16; SAMPLE_RATE * CHANNELS * 2];
        let t0 = std::time::Instant::now();
        song.render(&mut buf);
        let elapsed = t0.elapsed();
        let peak = buf.iter().map(|&s| (s as i32).abs()).max().unwrap_or(0);
        println!(
            "audio_dt 2000ms render: {:.3} ms (peak={})",
            elapsed.as_secs_f64() * 1000.0,
            peak
        );
        assert!(peak > 100);
    }
}
