//! Prozeduraler, auflösungsagnostischer GOP-Bootscreen für FerrumOS (Milestone M2).
//!
//! Rendert ohne externe Bild- oder Font-Dateien in ein normiertes UV-Koordinatensystem
//! (`v ∈ [-1, +1]`, `u ∈ [-aspect, +aspect]`):
//! - Dunkler Anthrazit-zu-Schwarz-Radialverlauf
//! - Deterministische PCB-Leiterbahnen links und rechts mit Vias und orangen Pulsen
//! - Additive Energie-Swirls (Kern-plus-Halo-Glow) mit Funken-Partikeln
//! - Zentrales 3D-beleuchtetes Kupfer-Logo (8-zähniges Zahnrad + symmetrische Krabbe)
//! - Prozedurale Spline-Vektor-Font (`font.rs`, quadratische Bézier-Kurven + Subpixel-SDF)
//!   für Haupttitel (`FERRUM OS`), Subtitel, Versionsnummer und Statuszeilen – ohne Pixelfonts!
//! - Dynamischer Ladebalken (Dirty-Rect-Overlay aus RAM-Backbuffer) + animierte Funken

#![allow(dead_code)]

use super::font::{
    dist_sq_seg_fast, fast_isqrt_u32, lookup_char, measure_glyphs_px, measure_text_px, sin_lut,
    tessellate_glyph, Glyph, SegI32, TITLE_GREEK_GLYPHS, TITLE_IS_GREEK,
};
use super::{
    add_glow_pixel_swar, add_glow_row_sse2, blend_alpha_row_swar, blend_half_row_sse2,
    blit_span_nt, flush_wc,
};
use ferrum_common::{BootAnimState, FramebufferInfo, PixelFormat};

// ---------------------------------------------------------------------------
// Farb- und Pixelformat-Unterstützung
// ---------------------------------------------------------------------------

/// Beschreibung einer GOP-Bitmaske für `PixelFormat::Bitmask`.
#[derive(Clone, Copy, Debug)]
pub struct ColorMasks {
    pub red: u32,
    pub green: u32,
    pub blue: u32,
}

impl ColorMasks {
    pub const DEFAULT_BGR: Self = Self {
        red: 0x00FF_0000,
        green: 0x0000_FF00,
        blue: 0x0000_00FF,
    };

    #[inline]
    fn encode_channel(value: u8, mask: u32) -> u32 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let max_val = mask >> shift;
        let scaled = ((value as u32).saturating_mul(max_val) + 127) / 255;
        (scaled << shift) & mask
    }

    #[inline]
    pub fn pack(self, r: u8, g: u8, b: u8) -> u32 {
        Self::encode_channel(r, self.red)
            | Self::encode_channel(g, self.green)
            | Self::encode_channel(b, self.blue)
    }
}

/// Wandelt RGB (je 0..=255) in das Ziel-Pixelformat des GOP-Framebuffers um.
#[inline]
pub fn pack_pixel(r: u8, g: u8, b: u8, format: PixelFormat, masks: ColorMasks) -> u32 {
    match format {
        PixelFormat::Bgr => ((r as u32) << 16) | ((g as u32) << 8) | (b as u32),
        PixelFormat::Rgb => ((b as u32) << 16) | ((g as u32) << 8) | (r as u32),
        PixelFormat::Bitmask => masks.pack(r, g, b),
    }
}

#[inline]
fn f32_to_u8(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Lineare RGB-Farbe im Bereich `0.0..` (darf für HDR-Glow kurz > 1.0 sein).
#[derive(Clone, Copy)]
struct Rgb {
    r: f32,
    g: f32,
    b: f32,
}

impl Rgb {
    #[inline]
    const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    #[inline]
    fn add(self, other: Self) -> Self {
        Self {
            r: self.r + other.r,
            g: self.g + other.g,
            b: self.b + other.b,
        }
    }

    #[inline]
    fn scale(self, s: f32) -> Self {
        Self {
            r: self.r * s,
            g: self.g * s,
            b: self.b * s,
        }
    }

    #[inline]
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    /// Sanftes Reinhard-ähnliches Tone-Mapping für natürliche HDR-Lichtspitzen.
    #[inline]
    fn tonemap(self) -> Self {
        let map = |c: f32| {
            let v = if c < 0.0 { 0.0 } else { c };
            v / (1.0 + v * 0.28) * 1.12
        };
        Self {
            r: clamp01(map(self.r)),
            g: clamp01(map(self.g)),
            b: clamp01(map(self.b)),
        }
    }
}

// ---------------------------------------------------------------------------
// Kompakte #![no_std]-Mathematik (ohne libm)
// ---------------------------------------------------------------------------

const PI: f32 = core::f32::consts::PI;
const TAU: f32 = core::f32::consts::TAU;

#[inline]
fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

#[inline]
fn clamp01(x: f32) -> f32 {
    clamp(x, 0.0, 1.0)
}

#[inline]
fn abs_f(x: f32) -> f32 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

#[inline]
fn min_f(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

#[inline]
fn max_f(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

#[inline]
fn sqrt_f(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse"
    ))]
    {
        #[cfg(target_arch = "x86")]
        use core::arch::x86::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
        #[cfg(target_arch = "x86_64")]
        use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
        // SAFETY: SSE ist durch `target_feature = "sse"` garantiert.
        unsafe {
            let v = _mm_set_ss(x);
            _mm_cvtss_f32(_mm_sqrt_ss(v))
        }
    }
    #[cfg(not(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse"
    )))]
    {
        let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1FC0_0000);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        0.5 * (y + x / y)
    }
}

#[inline]
fn floor_f(x: f32) -> f32 {
    let i = x as i32;
    if (i as f32) > x {
        (i - 1) as f32
    } else {
        i as f32
    }
}

#[inline]
fn sin_f(mut x: f32) -> f32 {
    // Auf [-PI, PI] falten.
    let turns = floor_f((x + PI) / TAU);
    x -= turns * TAU;
    // Schnelle Parabel-Approximation mit Korrekturterm (Fehler < 0.0011).
    let y = (4.0 / PI) * x - (4.0 / (PI * PI)) * x * abs_f(x);
    0.225 * (y * abs_f(y) - y) + y
}

#[inline]
fn cos_f(x: f32) -> f32 {
    sin_f(x + PI * 0.5)
}

/// Kompakte `atan2`-Approximation (max. Fehler < 0.005 rad).
#[inline]
fn atan2_f(y: f32, x: f32) -> f32 {
    if x == 0.0 && y == 0.0 {
        return 0.0;
    }
    let ax = abs_f(x);
    let ay = abs_f(y);
    let a = min_f(ax, ay) / max_f(ax, ay);
    let s = a * a;
    let mut r = ((-0.046_496_474 * s + 0.159_314_22) * s - 0.327_622_76) * s * a + a;
    if ay > ax {
        r = PI * 0.5 - r;
    }
    if x < 0.0 {
        r = PI - r;
    }
    if y < 0.0 {
        r = -r;
    }
    r
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp01((x - edge0) / (edge1 - edge0));
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = clamp01(0.5 + 0.5 * (b - a) / k);
    b + (a - b) * h - k * h * (1.0 - h)
}

/// Deterministischer `xorshift32`-Zufallsgenerator.
struct Rng(u32);

impl Rng {
    #[inline]
    const fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x6D2B_79F5 } else { seed })
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        (self.next_u32() & 0x00FF_FFFF) as f32 / 16_777_216.0
    }

    #[inline]
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

// ---------------------------------------------------------------------------
// 2D-SDF-Primitive
// ---------------------------------------------------------------------------

#[inline]
fn sd_circle(px: f32, py: f32, cx: f32, cy: f32, r: f32) -> f32 {
    let dx = px - cx;
    let dy = py - cy;
    sqrt_f(dx * dx + dy * dy) - r
}

#[inline]
fn sd_segment_sq(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 1e-9 {
        clamp01((pax * bax + pay * bay) / denom)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    dx * dx + dy * dy
}

#[inline]
fn sd_capsule(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    sqrt_f(sd_segment_sq(px, py, ax, ay, bx, by)) - r
}

#[inline]
fn sd_rounded_box(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = abs_f(px) - (hw - r);
    let qy = abs_f(py) - (hh - r);
    // `sqrt_f`-freier Schnellpfad auf der geraden Mittelstrecke (> 95 % der Balkenbreite).
    if qx <= 0.0 || qy <= 0.0 {
        return max_f(qx, qy) - r;
    }
    sqrt_f(qx * qx + qy * qy) - r
}

/// Exaktes signiertes Dreieck-SDF (für scharfe Krabbenscheren & Mecha-Kanten).
#[inline]
#[allow(clippy::too_many_arguments)]
fn sd_triangle(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> f32 {
    let e0x = bx - ax;
    let e0y = by - ay;
    let e1x = cx - bx;
    let e1y = cy - by;
    let e2x = ax - cx;
    let e2y = ay - cy;

    let d0 = sd_segment_sq(px, py, ax, ay, bx, by);
    let d1 = sd_segment_sq(px, py, bx, by, cx, cy);
    let d2 = sd_segment_sq(px, py, cx, cy, ax, ay);
    let dist = sqrt_f(min_f(min_f(d0, d1), d2));

    let s = if e0x * e1y - e0y * e1x >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let c0 = s * (e0x * (py - ay) - e0y * (px - ax));
    let c1 = s * (e1x * (py - by) - e1y * (px - bx));
    let c2 = s * (e2x * (py - cy) - e2y * (px - cx));
    if c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0 {
        -dist
    } else {
        dist
    }
}

/// Sechseck mit abgeschrägter Ober-/Unterseite (Mecha-Krabbenpanzer).
#[inline]
fn sd_crab_body(px: f32, py: f32) -> f32 {
    let ax = abs_f(px);
    let dy = py;
    // Sechseck über Halbebenen-Schnitt (symmetrisch um x = 0).
    let d_top = -dy - 0.082;
    let d_bot = dy - 0.092;
    let d_ul = (ax * 0.72 + (-dy - 0.01) * 0.70) - 0.116;
    let d_ll = (ax * 0.68 + (dy - 0.01) * 0.73) - 0.118;
    let d_side = ax - 0.155;
    max_f(max_f(max_f(d_top, d_bot), max_f(d_ul, d_ll)), d_side) - 0.008
}

// ---------------------------------------------------------------------------
// Logo-SDF: 8-zähniges Zahnrad + symmetrische Krabbe
// ---------------------------------------------------------------------------

/// Zentrum des Logos im UV-Raum.
const LOGO_CY: f32 = -0.23;

/// Abstandsfeld des äußeren 8-zähnigen Zahnrads (in lokalen Logo-Koordinaten).
fn sd_gear(lx: f32, ly: f32) -> f32 {
    let r = sqrt_f(lx * lx + ly * ly);
    let theta = atan2_f(ly, lx);

    // 8 abgeschrägte Zähne per Winkel-Modulo.
    let teeth = 8.0;
    let sector = TAU / teeth;
    // Offset sodass ein Zahn exakt nach oben zeigt (ly < 0 → -PI/2).
    let shifted = theta + PI * 0.5;
    let folded = abs_f(shifted - sector * floor_f((shifted + sector * 0.5) / sector));
    let ang_norm = folded / (sector * 0.5); // 0 = Zahnmitte, 1 = Lückenmitte

    // Trapezförmiges Zahnprofil (abgeschrägte Flanken).
    let tooth_profile = clamp01((0.52 - ang_norm) / 0.20);
    let outer_r = 0.262 + 0.072 * tooth_profile;
    let inner_r = 0.212;

    let d_ring = max_f(r - outer_r, inner_r - r);

    // Schmale seitliche Lücken nur leicht unterhalb der Mitte, damit die Ring-Optik erhalten bleibt.
    let cut_x = abs_f(lx);
    let side_gap = sd_capsule(cut_x, ly, 0.205, 0.015, 0.340, 0.045, 0.018);
    let leg_slot = sd_capsule(cut_x, ly, 0.140, 0.150, 0.168, 0.250, 0.016);
    max_f(max_f(d_ring, -side_gap), -leg_slot)
}

/// Abstandsfeld der symmetrischen Ferrum-Krabbe (in lokalen Logo-Koordinaten).
fn sd_crab(lx: f32, ly: f32) -> f32 {
    let u = abs_f(lx); // Komplette Symmetrie über die Y-Achse!

    // 1. Sechseckiger Panzerkörper.
    let body = sd_crab_body(u, ly - 0.025);

    // 2. Augenstiele.
    let eye = sd_capsule(u, ly, 0.046, -0.050, 0.062, -0.098, 0.016);

    // 3. Kräftiger Oberarm + Unterarm.
    let arm1 = sd_capsule(u, ly, 0.132, -0.008, 0.184, -0.088, 0.024);
    let arm2 = sd_capsule(u, ly, 0.178, -0.092, 0.146, -0.162, 0.028);

    // 4. Geöffnete Zange / Schere (kräftige keilförmige Finger).
    let claw_outer = sd_triangle(u, ly, 0.180, -0.144, 0.132, -0.184, 0.082, -0.262);
    let claw_inner = sd_triangle(u, ly, 0.136, -0.138, 0.102, -0.174, 0.068, -0.228);
    let claw_palm = sd_circle(u, ly, 0.144, -0.158, 0.036);
    let claw_gap = sd_capsule(u, ly, 0.118, -0.180, 0.070, -0.252, 0.009);
    let claws = max_f(
        min_f(
            min_f(arm1, arm2),
            min_f(claw_palm, min_f(claw_outer, claw_inner)),
        ),
        -claw_gap,
    );

    // 5. Drei Paar markante gebogene Beine (6 Beine insgesamt).
    let l1a = sd_capsule(u, ly, 0.136, 0.042, 0.214, 0.018, 0.017);
    let l1b = sd_triangle(u, ly, 0.206, 0.002, 0.220, 0.030, 0.278, 0.006);

    let l2a = sd_capsule(u, ly, 0.122, 0.080, 0.212, 0.088, 0.017);
    let l2b = sd_triangle(u, ly, 0.202, 0.072, 0.218, 0.104, 0.264, 0.160);

    let l3a = sd_capsule(u, ly, 0.096, 0.106, 0.166, 0.156, 0.016);
    let l3b = sd_triangle(u, ly, 0.154, 0.146, 0.178, 0.166, 0.176, 0.252);

    let legs = min_f(min_f(min_f(l1a, l1b), min_f(l2a, l2b)), min_f(l3a, l3b));

    min_f(smin(body, eye, 0.010), min_f(claws, legs))
}

/// Kombiniertes Logo-SDF (gibt `(gesamt_sdf, ist_krabbe)` zurück).
#[inline]
fn eval_logo(u: f32, v: f32) -> (f32, bool) {
    // Leicht vergrößern für imposante Präsenz im Zentrum.
    let scale = 1.0 / 1.12;
    let lx = u * scale;
    let ly = (v - LOGO_CY) * scale;
    let dg = sd_gear(lx, ly);
    let dc = sd_crab(lx, ly);
    // Dezenter dunkler Trennrand zwischen Krabbe und Zahnrad.
    let dg_spaced = max_f(dg, -(dc - 0.016));
    if dc <= dg_spaced {
        (dc, true)
    } else {
        (dg_spaced, false)
    }
}

/// Deterministisches 2D-Rauschen (`0.0..=1.0`) für authentische Rost-/Oxid-Patina.
#[inline]
fn hash2d(ix: i32, iy: i32) -> f32 {
    let mut h = (ix.wrapping_mul(374_761_393) ^ iy.wrapping_mul(668_265_263)) as u32;
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0xFFFF) as f32 / 65_535.0
}

fn value_noise(x: f32, y: f32) -> f32 {
    let ix = floor_f(x) as i32;
    let iy = floor_f(y) as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2d(ix, iy);
    let b = hash2d(ix + 1, iy);
    let c = hash2d(ix, iy + 1);
    let d = hash2d(ix + 1, iy + 1);
    let ab = a + (b - a) * sx;
    let cd = c + (d - c) * sx;
    ab + (cd - ab) * sy
}

/// Mehrschichtige Rost-Patina (`0.0` = dunkles Oxid/Eisen, `1.0` = warmer Roststaub).
fn rust_patina(u: f32, v: f32) -> f32 {
    let n1 = value_noise(u * 14.0 + 3.1, v * 14.0 + 7.7);
    let n2 = value_noise(u * 31.0 - 5.3, v * 31.0 + 2.9);
    let n3 = value_noise(u * 67.0 + 11.4, v * 67.0 - 4.2);
    n1 * 0.52 + n2 * 0.30 + n3 * 0.18
}

/// Schattiert einen Pixel des 3D-beleuchteten, verwitterten Rost-Logos via Blinn-Phong + Patina.
fn shade_logo(u: f32, v: f32, base: Rgb) -> Rgb {
    let (d, is_crab) = eval_logo(u, v);

    // Gedämpfter glühender Eisenoxid-Schimmer hinter dem Logo (kein helles Gold).
    let glow_d = max_f(d, 0.0);
    let aura_fade = 1.0 - smoothstep(0.0, 0.19, glow_d);
    let aura = (0.0055 / (glow_d * glow_d * 24.0 + 0.022)) * aura_fade * aura_fade;
    let mut color = base.add(Rgb::new(0.62, 0.16, 0.04).scale(aura * 0.48));

    // Antialiasing-Kante.
    let aa = 0.0045;
    if d > aa {
        return color;
    }

    // Normale über Finite-Differenzen des SDF schätzen (für 3D-Bevel-Kanten).
    let eps = 0.0032;
    let d_x1 = if is_crab {
        sd_crab((u + eps) / 1.12, (v - LOGO_CY) / 1.12)
    } else {
        sd_gear((u + eps) / 1.12, (v - LOGO_CY) / 1.12)
    };
    let d_x0 = if is_crab {
        sd_crab((u - eps) / 1.12, (v - LOGO_CY) / 1.12)
    } else {
        sd_gear((u - eps) / 1.12, (v - LOGO_CY) / 1.12)
    };
    let d_y1 = if is_crab {
        sd_crab(u / 1.12, (v + eps - LOGO_CY) / 1.12)
    } else {
        sd_gear(u / 1.12, (v + eps - LOGO_CY) / 1.12)
    };
    let d_y0 = if is_crab {
        sd_crab(u / 1.12, (v - eps - LOGO_CY) / 1.12)
    } else {
        sd_gear(u / 1.12, (v - eps - LOGO_CY) / 1.12)
    };

    let gx = d_x1 - d_x0;
    let gy = d_y1 - d_y0;
    // Bevel-Stärke fällt zur Mitte des Objekts weich ab, bleibt am Rand knackig.
    let bevel_w = 1.0 - smoothstep(-0.026, -0.001, d);
    let nz = 0.0075 + bevel_w * 0.012;
    let inv_len = 1.0 / sqrt_f(gx * gx + gy * gy + nz * nz + 1e-9);
    let nx = gx * inv_len;
    let ny = gy * inv_len;
    let nz_n = nz * inv_len;

    // Lichtquelle oben links.
    let lx = -0.52;
    let ly = -0.66;
    let lz = 0.54;
    let ndotl = max_f(nx * lx + ny * ly + nz_n * lz, 0.0);

    // Zweites schwaches Rim-Licht von rechts unten.
    let rim = max_f(nx * 0.65 + ny * 0.45 + nz_n * 0.60, 0.0);

    // Blinn-Phong-Glanzlicht (View = (0,0,1)).
    let hx = lx;
    let hy = ly;
    let hz = lz + 1.0;
    let h_inv = 1.0 / sqrt_f(hx * hx + hy * hy + hz * hz);
    let ndoth = max_f(nx * hx * h_inv + ny * hy * h_inv + nz_n * hz * h_inv, 0.0);
    let spec2 = ndoth * ndoth;
    let spec4 = spec2 * spec2;
    let spec8 = spec4 * spec4;
    let spec = spec8 * spec4; // ^12

    // Authentische Rost-/Eisenoxid-Farbpalette (Cortenstahl, statt poliertem Gold).
    let patina = rust_patina(u, v);
    let deep_iron = Rgb::new(0.11, 0.040, 0.024); // sehr dunkles Oxidbraun
    let rust_base = if is_crab {
        Rgb::new(0.58, 0.19, 0.072) // sattes Rostrot
    } else {
        Rgb::new(0.45, 0.15, 0.060) // dunkleres verwittertes Eisen
    };
    let rust_orange = Rgb::new(0.76, 0.27, 0.086); // trockener Roststaub
    let rust_pit = Rgb::new(0.18, 0.062, 0.030); // dunkle Korrosionsnarben
    let oxide_hi = Rgb::new(0.74, 0.31, 0.13); // mattes Oxid-Highlight (nicht golden!)

    let mut mid_rust = rust_pit.lerp(rust_base, smoothstep(0.20, 0.58, patina));
    mid_rust = mid_rust.lerp(rust_orange, smoothstep(0.60, 0.88, patina) * 0.72);

    // Subtile Panzer-Facettierung im Krabbenkörper.
    let mut facet = 1.0;
    if is_crab {
        let su = abs_f(u / 1.12);
        let sv = (v - LOGO_CY) / 1.12 - 0.028;
        let inner_body = sd_crab_body(su * 1.38, sv * 1.38);
        if inner_body < 0.008 && inner_body > -0.008 {
            facet = 0.55;
        }
        // Leicht aufgehellte Facette innen, aber weiterhin rau & rostig.
        if inner_body < -0.010 {
            facet = 1.06 - sv * 1.1;
        }
    }

    // Stärkere Rostflecken in Kanten-Vertiefungen und Bevels.
    let bevel_rust = smoothstep(-0.020, -0.003, d);
    mid_rust = mid_rust.lerp(rust_orange, bevel_rust * (patina * 0.42));

    let mut lit = deep_iron.lerp(mid_rust, 0.24 + ndotl * 0.76);
    // Feinkörnige Rauheit reduziert glatte Spiegelungen.
    let rough_mul = 0.84 + patina * 0.30;
    lit = lit.scale(facet * rough_mul);
    // Deutlich matteres Glanzlicht als beim alten Gold-Look.
    let spec_mask = 0.35 + (1.0 - patina) * 0.55;
    lit = lit.add(oxide_hi.scale(spec * 0.18 * spec_mask + rim * rim * 0.09));

    // Dezente verwitterte Bevel-Kante in Rostrot (kein gelber Goldglint).
    let edge_glint = smoothstep(-0.010, -0.002, d) * (1.0 - smoothstep(-0.002, 0.002, d));
    lit = lit.add(Rgb::new(0.70, 0.26, 0.10).scale(edge_glint * (0.14 + ndotl * 0.26)));

    // Dunkle verrostete Außenkontur für klare Trennung vom Swirl.
    let outline = smoothstep(-0.006, 0.0, d);
    lit = lit.lerp(Rgb::new(0.075, 0.024, 0.014), outline * 0.65);

    let alpha = 1.0 - smoothstep(-aa * 0.5, aa, d);
    color = color.lerp(lit, alpha);
    color
}

/// Halbe Ausdehnung der vorgerenderten Parallax-Logo-Sprites im UV-Raum.
const LOGO_HALF_U: f32 = 0.42;
const LOGO_HALF_V: f32 = 0.41;

/// Packt ein RGBA-Sprite-Pixel (gerades Alpha im obersten Byte: `0xAARRGGBB`).
#[inline]
fn pack_sprite_rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

/// Mischt ein RGBA-Sprite-Pixel (`0xAARRGGBB`) mit optionalem Layer-Fade-Alpha `layer_a` (`0..=255`)
/// über einen gepackten Zielpixel.
#[inline]
fn blend_sprite_over(
    dst: u32,
    sprite_rgba: u32,
    layer_a: u32,
    format: PixelFormat,
    masks: ColorMasks,
) -> u32 {
    let sa = (sprite_rgba >> 24) & 0xFF;
    if sa == 0 || layer_a == 0 {
        return dst;
    }
    let eff_a = (sa * layer_a + 127) / 255;
    if eff_a == 0 {
        return dst;
    }
    let sr = ((sprite_rgba >> 16) & 0xFF) as u8;
    let sg = ((sprite_rgba >> 8) & 0xFF) as u8;
    let sb = (sprite_rgba & 0xFF) as u8;
    blend_packed_rgb(dst, [sr, sg, sb], eff_a, format, masks)
}

/// Berechnet ein einzelnes RGBA-Pixel für eine getrennte Logo-Ebene (`gear` oder `crab`),
/// damit beide Ebenen unabhängig und schnell im Parallax-Effekt bewegt werden können.
fn shade_logo_layer_rgba(u: f32, v: f32, is_crab: bool) -> u32 {
    let scale = 1.0 / 1.12;
    let lx = u * scale;
    let ly = (v - LOGO_CY) * scale;
    // Früher `r²`- / AABB-Ausstieg vermeidet `atan2_f` und 14 SDF-Primitive samt
    // 4 Nachbar-Samples im leeren Innenring des Zahnrads und außerhalb der Krabbe.
    if is_crab {
        if abs_f(lx) > 0.30 || ly < -0.28 || ly > 0.28 {
            return 0;
        }
    } else {
        let r2 = lx * lx + ly * ly;
        if r2 < 0.185 * 0.185 || r2 > 0.56 * 0.56 {
            return 0;
        }
    }
    let d = if is_crab {
        sd_crab(lx, ly)
    } else {
        sd_gear(lx, ly)
    };
    let aa = 0.0045;
    // Dezente Eisenoxid-Aura nur auf der hinteren Zahnrad-Ebene.
    let aura_strength = if !is_crab && d > 0.0 {
        let aura_fade = 1.0 - smoothstep(0.0, 0.16, d);
        let aura = (0.0055 / (d * d * 24.0 + 0.022)) * aura_fade * aura_fade;
        clamp01(aura * 0.42)
    } else {
        0.0
    };
    if d > aa {
        if aura_strength > 0.004 {
            return pack_sprite_rgba(158, 42, 10, f32_to_u8(aura_strength));
        }
        return 0;
    }

    let eps = 0.0032;
    let (d_x1, d_x0, d_y1, d_y0) = if is_crab {
        (
            sd_crab((u + eps) * scale, ly),
            sd_crab((u - eps) * scale, ly),
            sd_crab(lx, (v + eps - LOGO_CY) * scale),
            sd_crab(lx, (v - eps - LOGO_CY) * scale),
        )
    } else {
        (
            sd_gear((u + eps) * scale, ly),
            sd_gear((u - eps) * scale, ly),
            sd_gear(lx, (v + eps - LOGO_CY) * scale),
            sd_gear(lx, (v - eps - LOGO_CY) * scale),
        )
    };

    let gx = d_x1 - d_x0;
    let gy = d_y1 - d_y0;
    let bevel_w = 1.0 - smoothstep(-0.026, -0.001, d);
    let nz = 0.0075 + bevel_w * 0.012;
    let inv_len = 1.0 / sqrt_f(gx * gx + gy * gy + nz * nz + 1e-9);
    let nx = gx * inv_len;
    let ny = gy * inv_len;
    let nz_n = nz * inv_len;

    let lx_l = -0.52;
    let ly_l = -0.66;
    let lz_l = 0.54;
    let ndotl = max_f(nx * lx_l + ny * ly_l + nz_n * lz_l, 0.0);
    let rim = max_f(nx * 0.65 + ny * 0.45 + nz_n * 0.60, 0.0);

    let hx = lx_l;
    let hy = ly_l;
    let hz = lz_l + 1.0;
    let h_inv = 1.0 / sqrt_f(hx * hx + hy * hy + hz * hz);
    let ndoth = max_f(nx * hx * h_inv + ny * hy * h_inv + nz_n * hz * h_inv, 0.0);
    let spec2 = ndoth * ndoth;
    let spec4 = spec2 * spec2;
    let spec = spec4 * spec4 * spec4;

    let patina = rust_patina(u, v);
    let deep_iron = Rgb::new(0.11, 0.040, 0.024);
    let rust_base = if is_crab {
        Rgb::new(0.58, 0.19, 0.072)
    } else {
        Rgb::new(0.45, 0.15, 0.060)
    };
    let rust_orange = Rgb::new(0.76, 0.27, 0.086);
    let rust_pit = Rgb::new(0.18, 0.062, 0.030);
    let oxide_hi = Rgb::new(0.74, 0.31, 0.13);

    let mut mid_rust = rust_pit.lerp(rust_base, smoothstep(0.20, 0.58, patina));
    mid_rust = mid_rust.lerp(rust_orange, smoothstep(0.60, 0.88, patina) * 0.72);

    let mut facet = 1.0;
    if is_crab {
        let su = abs_f(lx);
        let sv = ly - 0.028;
        let inner_body = sd_crab_body(su * 1.38, sv * 1.38);
        if inner_body < 0.008 && inner_body > -0.008 {
            facet = 0.55;
        }
        if inner_body < -0.010 {
            facet = 1.06 - sv * 1.1;
        }
    }

    let bevel_rust = smoothstep(-0.020, -0.003, d);
    mid_rust = mid_rust.lerp(rust_orange, bevel_rust * (patina * 0.42));

    let mut lit = deep_iron.lerp(mid_rust, 0.24 + ndotl * 0.76);
    let rough_mul = 0.84 + patina * 0.30;
    lit = lit.scale(facet * rough_mul);
    let spec_mask = 0.35 + (1.0 - patina) * 0.55;
    lit = lit.add(oxide_hi.scale(spec * 0.18 * spec_mask + rim * rim * 0.09));

    let edge_glint = smoothstep(-0.010, -0.002, d) * (1.0 - smoothstep(-0.002, 0.002, d));
    lit = lit.add(Rgb::new(0.70, 0.26, 0.10).scale(edge_glint * (0.14 + ndotl * 0.26)));

    let outline = smoothstep(-0.006, 0.0, d);
    lit = lit.lerp(Rgb::new(0.075, 0.024, 0.014), outline * 0.65);

    let alpha = 1.0 - smoothstep(-aa * 0.5, aa, d);
    pack_sprite_rgba(
        f32_to_u8(clamp01(lit.r)),
        f32_to_u8(clamp01(lit.g)),
        f32_to_u8(clamp01(lit.b)),
        f32_to_u8(alpha),
    )
}

/// Berechnet die Pixel-Größe der vorgerenderten Parallax-Logo-Sprites.
fn compute_logo_sprite_dims(height: usize) -> (usize, usize) {
    let half_h = height as f32 * 0.5;
    let w = ((LOGO_HALF_U * 2.0 * half_h) as usize).max(16);
    let h = ((LOGO_HALF_V * 2.0 * half_h) as usize).max(16);
    (w, h)
}

/// Deterministische 2-Ebenen-Parallax-Versätze `(gear_dx, gear_dy, crab_dx, crab_dy)` in Pixeln
/// über die gemeinsame `RDTSC`-Zeitbasis `t` (Endlos-Loop).
fn logo_parallax_offsets(height: usize, t: f32) -> (i32, i32, i32, i32) {
    let h = height as f32;
    let max_gx = max_f(4.0, h / 110.0);
    let max_gy = max_f(2.0, h / 190.0);
    let max_cx = max_f(7.0, h / 60.0);
    let max_cy = max_f(4.0, h / 110.0);
    let px = t * 0.58;
    let py = t * 0.41;
    let gx = (sin_f(px) * max_gx) as i32;
    let gy = (cos_f(py) * max_gy) as i32;
    let cx = (sin_f(px + 0.22) * max_cx) as i32;
    let cy = (cos_f(py + 0.16) * max_cy) as i32;
    (gx, gy, cx, cy)
}

// ---------------------------------------------------------------------------
// Prozeduraler Spline-Text-Renderer (quadratische Bézier-Kurven + Integer-SDF)
// ---------------------------------------------------------------------------

#[inline]
fn blend_channel(bg: u8, fg: u8, alpha: u32) -> u8 {
    let inv = 255 - alpha;
    ((bg as u32 * inv + fg as u32 * alpha + 127) / 255) as u8
}

#[inline]
fn blend_two_packed(a: u32, b: u32, alpha: u32, format: PixelFormat, masks: ColorMasks) -> u32 {
    if a == b || alpha == 0 {
        return a;
    }
    if alpha >= 255 {
        return b;
    }
    match format {
        PixelFormat::Bgr | PixelFormat::Rgb => {
            let c0 = blend_channel((a & 0xFF) as u8, (b & 0xFF) as u8, alpha) as u32;
            let c1 = blend_channel(((a >> 8) & 0xFF) as u8, ((b >> 8) & 0xFF) as u8, alpha) as u32;
            let c2 =
                blend_channel(((a >> 16) & 0xFF) as u8, ((b >> 16) & 0xFF) as u8, alpha) as u32;
            (c2 << 16) | (c1 << 8) | c0
        }
        PixelFormat::Bitmask => {
            let c0 = blend_channel((a & 0xFF) as u8, (b & 0xFF) as u8, alpha);
            let c1 = blend_channel(((a >> 8) & 0xFF) as u8, ((b >> 8) & 0xFF) as u8, alpha);
            let c2 = blend_channel(((a >> 16) & 0xFF) as u8, ((b >> 16) & 0xFF) as u8, alpha);
            pack_pixel(c2, c1, c0, format, masks)
        }
    }
}

#[inline]
fn blend_packed_rgb(
    bg_px: u32,
    fg: [u8; 3],
    alpha: u32,
    format: PixelFormat,
    masks: ColorMasks,
) -> u32 {
    if alpha == 0 {
        return bg_px;
    }
    let a = alpha.min(255);
    match format {
        PixelFormat::Bgr => {
            let r = blend_channel(((bg_px >> 16) & 0xFF) as u8, fg[0], a);
            let g = blend_channel(((bg_px >> 8) & 0xFF) as u8, fg[1], a);
            let b = blend_channel((bg_px & 0xFF) as u8, fg[2], a);
            ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
        }
        PixelFormat::Rgb => {
            let r = blend_channel((bg_px & 0xFF) as u8, fg[0], a);
            let g = blend_channel(((bg_px >> 8) & 0xFF) as u8, fg[1], a);
            let b = blend_channel(((bg_px >> 16) & 0xFF) as u8, fg[2], a);
            ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
        }
        PixelFormat::Bitmask => {
            let r = blend_channel(((bg_px >> 16) & 0xFF) as u8, fg[0], a);
            let g = blend_channel(((bg_px >> 8) & 0xFF) as u8, fg[1], a);
            let b = blend_channel((bg_px & 0xFF) as u8, fg[2], a);
            pack_pixel(r, g, b, format, masks)
        }
    }
}

#[inline]
fn add_packed_rgb(
    bg_px: u32,
    glow: [u8; 3],
    strength: u32,
    format: PixelFormat,
    masks: ColorMasks,
) -> u32 {
    if strength == 0 {
        return bg_px;
    }
    let ar = (glow[0] as u32 * strength + 127) / 255;
    let ag = (glow[1] as u32 * strength + 127) / 255;
    let ab = (glow[2] as u32 * strength + 127) / 255;
    match format {
        PixelFormat::Bgr => {
            let r = (((bg_px >> 16) & 0xFF) + ar).min(255);
            let g = (((bg_px >> 8) & 0xFF) + ag).min(255);
            let b = ((bg_px & 0xFF) + ab).min(255);
            (r << 16) | (g << 8) | b
        }
        PixelFormat::Rgb => {
            let r = ((bg_px & 0xFF) + ar).min(255);
            let g = (((bg_px >> 8) & 0xFF) + ag).min(255);
            let b = (((bg_px >> 16) & 0xFF) + ab).min(255);
            (b << 16) | (g << 8) | r
        }
        PixelFormat::Bitmask => {
            let r = (((bg_px >> 16) & 0xFF) + ar).min(255) as u8;
            let g = (((bg_px >> 8) & 0xFF) + ag).min(255) as u8;
            let b = ((bg_px & 0xFF) + ab).min(255) as u8;
            pack_pixel(r, g, b, format, masks)
        }
    }
}

/// Parameter für sanftes Bézier-Atmen, wandernden Text-Schimmer und Italic-Schrägstellung.
#[derive(Clone, Copy)]
struct TextAnim {
    morph_phase: u32,
    morph_amp_q4: i32,
    shimmer_x_px: i32,
    shimmer_half_w_px: i32,
    shimmer_strength: u32,
    shimmer_color: [u8; 3],
    slant_q8: i32,
}

/// Rendert eine einzelne zentrierte ASCII-Zeichenkette über quadratische Bézier-Splines.
///
/// # Safety
/// `dst` muss mindestens `height * dst_stride` und `bg` mindestens `height * bg_stride`
/// `u32`-Pixel umfassen.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_spline_text_raw(
    dst: *mut u32,
    dst_stride: usize,
    bg: *const u32,
    bg_stride: usize,
    width: usize,
    height: usize,
    format: PixelFormat,
    masks: ColorMasks,
    text: &str,
    center_y: i32,
    cap_h_px: i32,
    stroke_r_q4: i32,
    glow_r_q4: i32,
    tracking_units: i32,
    quad_steps: usize,
    color_top: [u8; 3],
    color_bot: [u8; 3],
    glow_color: [u8; 3],
    glow_strength: u32,
    highlight_ok: bool,
    anim: TextAnim,
) {
    if text.is_empty() || cap_h_px <= 0 {
        return;
    }
    let total_w = measure_text_px(text, cap_h_px, tracking_units);
    let ok_start = if highlight_ok {
        text.find("[ OK ]").map(|b| text[..b].chars().count())
    } else {
        None
    };
    let mut pen_x_q4 = ((width as i32 - total_w) / 2) * 16;
    let cap_h_q4 = cap_h_px * 16;
    let top_y = center_y - cap_h_px / 2;
    // Platz für Kleinbuchstaben-Unterlängen (`g`, `j`, `p`, `q`, `y` bis `y = 15`).
    let box_h_px = (cap_h_px * 16) / 14;

    for (idx, ch) in text.chars().enumerate() {
        let glyph = lookup_char(ch);
        let is_ok = matches!(ok_start, Some(pos) if idx >= pos + 2 && idx < pos + 4);
        unsafe {
            draw_one_spline_glyph(
                dst,
                dst_stride,
                bg,
                bg_stride,
                width,
                height,
                format,
                masks,
                glyph,
                pen_x_q4,
                top_y,
                cap_h_px,
                box_h_px,
                stroke_r_q4,
                glow_r_q4,
                quad_steps,
                color_top,
                color_bot,
                glow_color,
                glow_strength,
                is_ok,
                true,
                TextAnim {
                    morph_phase: anim.morph_phase.wrapping_add(idx as u32 * 3),
                    ..anim
                },
            );
        }
        pen_x_q4 += ((glyph.advance as i32 + tracking_units) * cap_h_q4) / 14;
    }
}

/// Rendert eine zentrierte Folge aus direkten `Glyph`-Slices (z. B. `ϜerrumΩΣ`).
/// Der Glow-Effekt wird in einem eigenen Pass aus der **Ruheform** gezeichnet und bleibt
/// dadurch vollständig statisch; nur die drei markierten griechischen Buchstaben
/// (`Ϝ`, `Ω`, `Σ`) morphen sehr dezent und **synchron** zwischen bold, normal und italic.
///
/// # Safety
/// `dst` muss mindestens `height * dst_stride` und `bg` mindestens `height * bg_stride`
/// `u32`-Pixel umfassen.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_spline_glyphs_raw(
    dst: *mut u32,
    dst_stride: usize,
    bg: *const u32,
    bg_stride: usize,
    width: usize,
    height: usize,
    format: PixelFormat,
    masks: ColorMasks,
    glyphs: &[Glyph],
    is_greek_anim: &[bool],
    style_phase: u32,
    center_y: i32,
    cap_h_px: i32,
    stroke_r_q4: i32,
    glow_r_q4: i32,
    tracking_units: i32,
    quad_steps: usize,
    color_top: [u8; 3],
    color_bot: [u8; 3],
    glow_color: [u8; 3],
    glow_strength: u32,
    anim: TextAnim,
) {
    if glyphs.is_empty() || cap_h_px <= 0 {
        return;
    }
    let total_w = measure_glyphs_px(glyphs, cap_h_px, tracking_units);
    let start_x_q4 = ((width as i32 - total_w) / 2) * 16;
    let cap_h_q4 = cap_h_px * 16;
    let top_y = center_y - (cap_h_px * 6) / 14;
    let box_h_px = (cap_h_px * 16) / 14;

    // Pass 1: Statischer Glow in exakter Ruheform (keine Bold/Italic-Bewegung im Glow!).
    if glow_r_q4 > 0 && glow_strength > 0 {
        let mut pen_x_q4 = start_x_q4;
        for &glyph in glyphs {
            unsafe {
                draw_one_spline_glyph(
                    dst,
                    dst_stride,
                    bg,
                    bg_stride,
                    width,
                    height,
                    format,
                    masks,
                    glyph,
                    pen_x_q4,
                    top_y,
                    cap_h_px,
                    box_h_px,
                    stroke_r_q4,
                    glow_r_q4,
                    quad_steps,
                    color_top,
                    color_bot,
                    glow_color,
                    glow_strength,
                    false,
                    false,
                    anim,
                );
            }
            pen_x_q4 += ((glyph.advance as i32 + tracking_units) * cap_h_q4) / 14;
        }
    }

    // Pass 2: Glyphenkörper — nur `Ϝ`, `Ω`, `Σ` atmen **synchron** und sehr dezent.
    let bold_wave = sin_lut(style_phase).max(0); // 0..=127
    let italic_wave = sin_lut(style_phase.wrapping_add(10)).max(0); // 0..=127
    let greek_bold_r = stroke_r_q4 + (stroke_r_q4 * 8 * bold_wave) / (127 * 100); // max +8 %
    let greek_slant = (italic_wave * 12) / 127; // 0..~2.7° sehr dezentes Italic

    let mut pen_x_q4 = start_x_q4;
    for (idx, &glyph) in glyphs.iter().enumerate() {
        let animate_style = is_greek_anim.get(idx).copied().unwrap_or(false);
        let (eff_stroke_r, eff_slant_q8) = if animate_style {
            (greek_bold_r, greek_slant)
        } else {
            (stroke_r_q4, anim.slant_q8)
        };

        unsafe {
            draw_one_spline_glyph(
                dst,
                dst_stride,
                bg,
                bg_stride,
                width,
                height,
                format,
                masks,
                glyph,
                pen_x_q4,
                top_y,
                cap_h_px,
                box_h_px,
                eff_stroke_r,
                0,
                quad_steps,
                color_top,
                color_bot,
                glow_color,
                0,
                false,
                true,
                TextAnim {
                    slant_q8: eff_slant_q8,
                    ..anim
                },
            );
        }
        pen_x_q4 += ((glyph.advance as i32 + tracking_units) * cap_h_q4) / 14;
    }
}

/// Rastert eine einzelne Spline-Glyphe mit Subpixel-SDF-Anti-Aliasing, optionalem Glow,
/// Bézier-Kontrollpunkt-Variation und wanderndem Schimmer.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_one_spline_glyph(
    dst: *mut u32,
    dst_stride: usize,
    bg: *const u32,
    bg_stride: usize,
    width: usize,
    height: usize,
    format: PixelFormat,
    masks: ColorMasks,
    glyph: Glyph,
    pen_x_q4: i32,
    top_y: i32,
    cap_h_px: i32,
    box_h_px: i32,
    stroke_r_q4: i32,
    glow_r_q4: i32,
    quad_steps: usize,
    color_top: [u8; 3],
    color_bot: [u8; 3],
    glow_color: [u8; 3],
    glow_strength: u32,
    is_ok: bool,
    draw_fill: bool,
    anim: TextAnim,
) {
    if glyph.ops.is_empty() {
        return;
    }
    let cap_h_q4 = cap_h_px * 16;
    let origin_y_q4 = top_y * 16;
    let mut segs = [SegI32::default(); 64];
    let n_segs = tessellate_glyph(
        glyph,
        pen_x_q4,
        origin_y_q4,
        cap_h_q4,
        quad_steps,
        anim.morph_phase,
        anim.morph_amp_q4,
        anim.slant_q8,
        &mut segs,
    );
    if n_segs == 0 {
        return;
    }

    let aa_half_q4 = 8;
    let outer_edge_q4 = stroke_r_q4 + aa_half_q4;
    let inner_edge_q4 = (stroke_r_q4 - aa_half_q4).max(0);
    let inner_sq = (inner_edge_q4 as u32).saturating_mul(inner_edge_q4 as u32);
    let outer_sq = (outer_edge_q4 as u32).saturating_mul(outer_edge_q4 as u32);
    let max_reach_q4 = outer_edge_q4.max(stroke_r_q4 + glow_r_q4);
    let max_reach_sq = (max_reach_q4 as u64).saturating_mul(max_reach_q4 as u64);
    let slant_pad_px = ((cap_h_px * anim.slant_q8.abs()) >> 8) + 2;
    let pad_px = (max_reach_q4 + 15) / 16 + ((anim.morph_amp_q4 + 15) / 16) + 2;

    let glyph_w_px = (glyph.advance as i32 * cap_h_px + 13) / 14;
    let gx0 = (pen_x_q4 / 16 - pad_px - 2).max(0) as usize;
    let gy0 = (top_y - pad_px).max(0) as usize;
    let gx1 = (pen_x_q4 / 16 + glyph_w_px + pad_px + slant_pad_px + 1)
        .min(width as i32)
        .max(gx0 as i32) as usize;
    let gy1 = (top_y + box_h_px + pad_px + 2)
        .min(height as i32)
        .max(gy0 as i32) as usize;

    let ok_color = [255u8, 184u8, 72u8];
    let hw = anim.shimmer_half_w_px.max(1) as u32;
    let mut row_segs = [SegI32::default(); 64];

    for y in gy0..gy1 {
        let py_q4 = y as i32 * 16 + 8;
        // Scanline-Y-Pruning: nur Segmente testen, deren Y-Intervall die Zeile berührt.
        let mut n_row_segs = 0usize;
        let mut row_min_x = i32::MAX;
        let mut row_max_x = i32::MIN;
        for seg in &segs[..n_segs] {
            if py_q4 >= seg.min_y - max_reach_q4 && py_q4 <= seg.max_y + max_reach_q4 {
                row_segs[n_row_segs] = *seg;
                n_row_segs += 1;
                if seg.min_x < row_min_x {
                    row_min_x = seg.min_x;
                }
                if seg.max_x > row_max_x {
                    row_max_x = seg.max_x;
                }
            }
        }
        if n_row_segs == 0 {
            continue;
        }
        let rx0 = ((row_min_x - max_reach_q4) / 16 - 1).max(gx0 as i32) as usize;
        let rx1 = ((row_max_x + max_reach_q4) / 16 + 2)
            .min(gx1 as i32)
            .max(rx0 as i32) as usize;

        let gt = ((y as i32 - top_y).clamp(0, box_h_px) as u32 * 255) / box_h_px.max(1) as u32;
        let base_fill = if is_ok {
            ok_color
        } else {
            [
                blend_channel(color_top[0], color_bot[0], gt),
                blend_channel(color_top[1], color_bot[1], gt),
                blend_channel(color_top[2], color_bot[2], gt),
            ]
        };

        for x in rx0..rx1 {
            let px_q4 = x as i32 * 16 + 8;
            let mut min_d2 = u32::MAX;
            for seg in &row_segs[..n_row_segs] {
                let d2 = dist_sq_seg_fast(px_q4, py_q4, *seg);
                if d2 < min_d2 {
                    min_d2 = d2;
                }
            }
            if (min_d2 as u64) > max_reach_sq {
                continue;
            }

            let mut px = unsafe { *bg.add(y * bg_stride + x) };
            let cur_dst = unsafe { *dst.add(y * dst_stride + x) };
            // Falls bei großem Glow mehrere Glyphen überlappen, vorhandenen Glow erhalten.
            if cur_dst != px {
                px = cur_dst;
            }

            let shimmer = if draw_fill && anim.shimmer_strength > 0 {
                let dx = (x as i32 - anim.shimmer_x_px).unsigned_abs();
                if dx < hw {
                    let norm = ((hw - dx) * 255) / hw;
                    (((norm * norm) / 255) * anim.shimmer_strength) / 255
                } else {
                    0
                }
            } else {
                0
            };

            // Statischer Outer-Glow (läuft exakt gegen 0 bei `glow_r_q4` -> keine Box-Kante).
            if glow_r_q4 > 0 && min_d2 > inner_sq {
                let d = fast_isqrt_u32(min_d2) as i32;
                let glow_d = (d - stroke_r_q4).max(0);
                if glow_d < glow_r_q4 {
                    let rem = (glow_r_q4 - glow_d) as u32;
                    let norm = (rem * 255) / glow_r_q4 as u32;
                    let falloff = (norm * norm) / 255;
                    let s = (falloff * glow_strength) / 255;
                    px = add_packed_rgb(px, glow_color, s, format, masks);
                }
            }

            if draw_fill && min_d2 <= outer_sq {
                let d = fast_isqrt_u32(min_d2) as i32;
                let alpha = if d <= inner_edge_q4 {
                    255
                } else {
                    (((outer_edge_q4 - d) * 255) / (outer_edge_q4 - inner_edge_q4).max(1)) as u32
                };
                let fill = if shimmer > 0 {
                    [
                        blend_channel(base_fill[0], anim.shimmer_color[0], shimmer),
                        blend_channel(base_fill[1], anim.shimmer_color[1], shimmer),
                        blend_channel(base_fill[2], anim.shimmer_color[2], shimmer),
                    ]
                } else {
                    base_fill
                };
                px = blend_packed_rgb(px, fill, alpha, format, masks);
            }

            unsafe { *dst.add(y * dst_stride + x) = px };
        }
    }
}

// ---------------------------------------------------------------------------
// Statischer Hintergrund-Renderer (in den RAM-Backbuffer)
// ---------------------------------------------------------------------------

/// Koordinaten-Transformationshelfer für schnelles UV ↔ Pixel.
struct Canvas<'a> {
    buf: &'a mut [u32],
    width: usize,
    height: usize,
    half_w: f32,
    half_h: f32,
    inv_half_h: f32,
    aspect: f32,
    format: PixelFormat,
    masks: ColorMasks,
}

impl<'a> Canvas<'a> {
    fn new(
        buf: &'a mut [u32],
        width: usize,
        height: usize,
        format: PixelFormat,
        masks: ColorMasks,
    ) -> Self {
        let half_w = width as f32 * 0.5;
        let half_h = height as f32 * 0.5;
        let inv_half_h = if half_h > 0.0 { 1.0 / half_h } else { 1.0 };
        let aspect = half_w * inv_half_h;
        Self {
            buf,
            width,
            height,
            half_w,
            half_h,
            inv_half_h,
            aspect,
            format,
            masks,
        }
    }

    #[inline]
    fn uv_to_px(&self, u: f32, v: f32) -> (i32, i32) {
        (
            (u * self.half_h + self.half_w) as i32,
            (v * self.half_h + self.half_h) as i32,
        )
    }

    #[inline]
    fn unpack(&self, px: u32) -> Rgb {
        match self.format {
            PixelFormat::Bgr => Rgb::new(
                ((px >> 16) & 0xFF) as f32 / 255.0,
                ((px >> 8) & 0xFF) as f32 / 255.0,
                (px & 0xFF) as f32 / 255.0,
            ),
            PixelFormat::Rgb => Rgb::new(
                (px & 0xFF) as f32 / 255.0,
                ((px >> 8) & 0xFF) as f32 / 255.0,
                ((px >> 16) & 0xFF) as f32 / 255.0,
            ),
            PixelFormat::Bitmask => Rgb::new(
                ((px >> 16) & 0xFF) as f32 / 255.0,
                ((px >> 8) & 0xFF) as f32 / 255.0,
                (px & 0xFF) as f32 / 255.0,
            ),
        }
    }

    fn add_pixel_u8(&mut self, x: usize, y: usize, ar: u32, ag: u32, ab: u32) {
        if x >= self.width || y >= self.height || (ar | ag | ab) == 0 {
            return;
        }
        let idx = y * self.width + x;
        let px = self.buf[idx];
        self.buf[idx] = match self.format {
            PixelFormat::Bgr => {
                let r = (((px >> 16) & 0xFF) + ar).min(255);
                let g = (((px >> 8) & 0xFF) + ag).min(255);
                let b = ((px & 0xFF) + ab).min(255);
                (r << 16) | (g << 8) | b
            }
            PixelFormat::Rgb => {
                let r = ((px & 0xFF) + ar).min(255);
                let g = (((px >> 8) & 0xFF) + ag).min(255);
                let b = (((px >> 16) & 0xFF) + ab).min(255);
                (b << 16) | (g << 8) | r
            }
            PixelFormat::Bitmask => {
                let cur = self.unpack(px);
                pack_pixel(
                    f32_to_u8(cur.r + ar as f32 / 255.0),
                    f32_to_u8(cur.g + ag as f32 / 255.0),
                    f32_to_u8(cur.b + ab as f32 / 255.0),
                    self.format,
                    self.masks,
                )
            }
        };
    }

    #[inline]
    fn add_pixel(&mut self, x: usize, y: usize, add: Rgb) {
        self.add_pixel_u8(
            x,
            y,
            f32_to_u8(add.r) as u32,
            f32_to_u8(add.g) as u32,
            f32_to_u8(add.b) as u32,
        );
    }

    #[inline]
    fn set_pixel(&mut self, x: usize, y: usize, c: Rgb) {
        if x >= self.width || y >= self.height {
            return;
        }
        // Kein globales *1.12-Scaling, damit Bounding-Boxen absolut unsichtbar bleiben!
        self.buf[y * self.width + x] = pack_pixel(
            f32_to_u8(clamp01(c.r)),
            f32_to_u8(clamp01(c.g)),
            f32_to_u8(clamp01(c.b)),
            self.format,
            self.masks,
        );
    }

    /// Rendert ein leuchtendes Liniensegment additiv nur innerhalb seiner engen Bounding-Box.
    #[allow(clippy::too_many_arguments)]
    fn add_glow_segment(
        &mut self,
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        radius_uv: f32,
        core_col: Rgb,
        halo_col: Rgb,
        intensity: f32,
        core_k: f32,
        halo_k: f32,
    ) {
        let u_min = min_f(ax, bx) - radius_uv;
        let u_max = max_f(ax, bx) + radius_uv;
        let v_min = min_f(ay, by) - radius_uv;
        let v_max = max_f(ay, by) + radius_uv;

        let (x0, y0) = self.uv_to_px(u_min, v_min);
        let (x1, y1) = self.uv_to_px(u_max, v_max);
        let xi0 = x0.max(0) as usize;
        let yi0 = y0.max(0) as usize;
        let xi1 = (x1 + 1).min(self.width as i32).max(0) as usize;
        let yi1 = (y1 + 1).min(self.height as i32).max(0) as usize;

        let r_sq = radius_uv * radius_uv;
        let inv_r_sq = 1.0 / r_sq;
        let halo_r = halo_col.r * halo_k * intensity;
        let halo_g = halo_col.g * halo_k * intensity;
        let halo_b = halo_col.b * halo_k * intensity;
        let core_r = core_col.r * core_k * intensity;
        let core_g = core_col.g * core_k * intensity;
        let core_b = core_col.b * core_k * intensity;

        for y in yi0..yi1 {
            let v = (y as f32 - self.half_h) * self.inv_half_h;
            for x in xi0..xi1 {
                let u = (x as f32 - self.half_w) * self.inv_half_h;
                let d_sq = sd_segment_sq(u, v, ax, ay, bx, by);
                if d_sq >= r_sq {
                    continue;
                }
                let fade = 1.0 - d_sq * inv_r_sq;
                let halo = fade / (d_sq + 0.000_45);
                let core = fade / (d_sq + 0.000_045);
                self.add_pixel_u8(
                    x,
                    y,
                    f32_to_u8(halo_r * halo + core_r * core) as u32,
                    f32_to_u8(halo_g * halo + core_g * core) as u32,
                    f32_to_u8(halo_b * halo + core_b * core) as u32,
                );
            }
        }
    }

    /// Rendert einen einzelnen Funken/Lichtpunkt (additive Kern-plus-Halo-Kugel).
    fn add_spark(&mut self, cx: f32, cy: f32, radius_uv: f32, color: Rgb, intensity: f32) {
        let (x0, y0) = self.uv_to_px(cx - radius_uv, cy - radius_uv);
        let (x1, y1) = self.uv_to_px(cx + radius_uv, cy + radius_uv);
        let xi0 = x0.max(0) as usize;
        let yi0 = y0.max(0) as usize;
        let xi1 = (x1 + 1).min(self.width as i32).max(0) as usize;
        let yi1 = (y1 + 1).min(self.height as i32).max(0) as usize;
        let r_sq = radius_uv * radius_uv;
        let inv_r_sq = 1.0 / r_sq;
        let cr = color.r * intensity;
        let cg = color.g * intensity;
        let cb = color.b * intensity;

        for y in yi0..yi1 {
            let v = (y as f32 - self.half_h) * self.inv_half_h;
            let dy = v - cy;
            let dy_sq = dy * dy;
            for x in xi0..xi1 {
                let u = (x as f32 - self.half_w) * self.inv_half_h;
                let dx = u - cx;
                let d_sq = dx * dx + dy_sq;
                if d_sq >= r_sq {
                    continue;
                }
                let t = 1.0 - d_sq * inv_r_sq;
                let glow = t * t * t;
                self.add_pixel_u8(
                    x,
                    y,
                    f32_to_u8(cr * glow) as u32,
                    f32_to_u8(cg * glow) as u32,
                    f32_to_u8(cb * glow) as u32,
                );
            }
        }
    }

    /// Zeichnet ein scharfes PCB-Leiterbahnsegment (inkl. dunkler Metalllinie + optionalem Pulse).
    #[allow(clippy::too_many_arguments)]
    fn draw_pcb_segment(
        &mut self,
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        line_r: f32,
        pulse_pos: f32,
        has_pulse: bool,
    ) {
        let pad = if has_pulse {
            line_r * 5.0
        } else {
            line_r * 2.2
        };
        let (x0, y0) = self.uv_to_px(min_f(ax, bx) - pad, min_f(ay, by) - pad);
        let (x1, y1) = self.uv_to_px(max_f(ax, bx) + pad, max_f(ay, by) + pad);
        let xi0 = x0.max(0) as usize;
        let yi0 = y0.max(0) as usize;
        let xi1 = (x1 + 1).min(self.width as i32).max(0) as usize;
        let yi1 = (y1 + 1).min(self.height as i32).max(0) as usize;

        let px_pulse = ax + (bx - ax) * pulse_pos;
        let py_pulse = ay + (by - ay) * pulse_pos;
        let trace_col = Rgb::new(0.10, 0.088, 0.082);
        let glow_col = Rgb::new(1.0, 0.44, 0.10);

        let line_lim = line_r * 1.9;
        let line_lim_sq = line_lim * line_lim;
        let pad_sq = pad * pad;

        for y in yi0..yi1 {
            let v = (y as f32 - self.half_h) * self.inv_half_h;
            for x in xi0..xi1 {
                let u = (x as f32 - self.half_w) * self.inv_half_h;
                let d_sq = sd_segment_sq(u, v, ax, ay, bx, by);
                if d_sq > pad_sq {
                    continue;
                }
                if d_sq < line_lim_sq {
                    let d = sqrt_f(d_sq);
                    let line_a = 1.0 - smoothstep(line_r * 0.4, line_r * 1.8, d);
                    let center_fade = smoothstep(0.32, 0.72, abs_f(u));
                    self.add_pixel(x, y, trace_col.scale(line_a * center_fade));
                }
                if has_pulse {
                    let d = sqrt_f(d_sq);
                    let pd_x = u - px_pulse;
                    let pd_y = v - py_pulse;
                    let along = pd_x * pd_x + pd_y * pd_y;
                    let energy = 0.000_26 / (d_sq * 4.5 + along * 0.55 + 0.000_45);
                    let fade = smoothstep(pad, 0.0, d);
                    self.add_pixel(x, y, glow_col.scale(energy * fade * 0.75));
                }
            }
        }
    }

    /// Zeichnet ein kleines PCB-Via (Ring + Loch).
    fn draw_pcb_via(&mut self, cx: f32, cy: f32, outer_r: f32) {
        let pad = outer_r * 2.2;
        let (x0, y0) = self.uv_to_px(cx - pad, cy - pad);
        let (x1, y1) = self.uv_to_px(cx + pad, cy + pad);
        let xi0 = x0.max(0) as usize;
        let yi0 = y0.max(0) as usize;
        let xi1 = (x1 + 1).min(self.width as i32).max(0) as usize;
        let yi1 = (y1 + 1).min(self.height as i32).max(0) as usize;

        for y in yi0..yi1 {
            let v = (y as f32 - self.half_h) * self.inv_half_h;
            for x in xi0..xi1 {
                let u = (x as f32 - self.half_w) * self.inv_half_h;
                let r = sqrt_f((u - cx) * (u - cx) + (v - cy) * (v - cy));
                let ring = abs_f(r - outer_r);
                if ring < outer_r * 0.75 {
                    let a = 1.0 - smoothstep(outer_r * 0.12, outer_r * 0.70, ring);
                    self.add_pixel(x, y, Rgb::new(0.24, 0.17, 0.14).scale(a));
                }
            }
        }
    }

    /// Rendert einen einzelnen Interlace-Pass (jede `step`-te Zeile ab `offset`)
    /// vom Backbuffer in den GOP-Framebuffer.
    ///
    /// # Safety
    /// `fb_ptr` muss mindestens `height * stride` `u32`-Pixel umfassen.
    unsafe fn blit_interlaced(&self, fb_ptr: *mut u32, stride: usize, offset: usize, step: usize) {
        if fb_ptr.is_null() || stride < self.width || step == 0 {
            return;
        }
        let mut y = offset;
        while y < self.height {
            unsafe {
                let src = self.buf.as_ptr().add(y * self.width);
                let dst = fb_ptr.add(y * stride);
                core::ptr::copy_nonoverlapping(src, dst, self.width);
            }
            y += step;
        }
    }

    /// Pass 1: Radialer Hintergrundverlauf (tiefes Anthrazit -> Schwarz) in den Backbuffer.
    /// Auf Retina-Auflösungen (`height >= 1200`, z. B. A1502/A1425 `2560×1600`) wird mit
    /// 2×2-Upscaling gerendert (4× weniger Pixel-Berechnungen ohne Qualitätsverlust beim Verlauf).
    fn render_background(&mut self, on_pump: &mut impl FnMut()) {
        let center_col = Rgb::new(0.072, 0.088, 0.112);
        let edge_col = Rgb::new(0.018, 0.021, 0.028);
        let inv_diag = 1.0 / sqrt_f(self.aspect * self.aspect + 1.0);
        let step = if self.height >= 1200 { 2 } else { 1 };

        let half_x_limit = self.width.div_ceil(2);
        let mut y = 0;
        while y < self.height {
            if y % 64 == 0 {
                on_pump();
            }
            let v = (y as f32 - self.half_h) * self.inv_half_h;
            let v2 = v * v;
            let row_off = y * self.width;
            let has_y1 = step == 2 && y + 1 < self.height;
            let row_off1 = (y + 1) * self.width;
            let mut x = 0;
            // Nutzt die `u²`-Achsensymmetrie (`col(-u, v) == col(+u, v)`) -> halbiert Rechenzeit!
            while x < half_x_limit {
                let u = (x as f32 - self.half_w) * self.inv_half_h;
                let u2 = u * u;
                let r = sqrt_f(u2 * 0.62 + v2) * inv_diag * 1.42;
                let t = smoothstep(0.0, 1.0, r);
                let mut col = center_col.lerp(edge_col, t);
                let warm_d = u2 * 0.75 + (v + 0.10) * (v + 0.10);
                let warm = 0.028 / (warm_d + 0.24);
                col = col.add(Rgb::new(0.14, 0.055, 0.018).scale(warm));
                let px = pack_pixel(
                    f32_to_u8(col.r),
                    f32_to_u8(col.g),
                    f32_to_u8(col.b),
                    self.format,
                    self.masks,
                );
                let mx = self.width.saturating_sub(1).saturating_sub(x);
                self.buf[row_off + x] = px;
                self.buf[row_off + mx] = px;
                if step == 2 {
                    let has_x1 = x + 1 < self.width;
                    let mx1 = self.width.saturating_sub(1).saturating_sub(x + 1);
                    if has_x1 {
                        self.buf[row_off + x + 1] = px;
                        self.buf[row_off + mx1] = px;
                    }
                    if has_y1 {
                        self.buf[row_off1 + x] = px;
                        self.buf[row_off1 + mx] = px;
                        if has_x1 {
                            self.buf[row_off1 + x + 1] = px;
                            self.buf[row_off1 + mx1] = px;
                        }
                    }
                }
                x += step;
            }
            y += step;
        }
    }

    /// Pass 2: Deterministische PCB-Leiterbahnen links und rechts.
    fn render_pcb(&mut self, on_pump: &mut impl FnMut()) {
        let mut rng = Rng::new(0xF388_0522);
        let line_r = max_f(0.0032, 2.2 * self.inv_half_h);
        for side in [-1.0_f32, 1.0_f32] {
            for i in 0..13 {
                if i % 3 == 0 {
                    on_pump();
                }
                let y_start = -0.68 + (i as f32) * 0.115 + rng.range(-0.025, 0.025);
                let x_outer = side * (self.aspect + 0.04);
                let x_bend1 = side * rng.range(self.aspect * 0.60, self.aspect * 0.88);
                let diag_dx = rng.range(0.08, 0.22);
                let diag_dir = if (i % 2 == 0) ^ (side > 0.0) {
                    1.0
                } else {
                    -1.0
                };
                let x_bend2 = x_bend1 - side * diag_dx;
                let y_end = y_start + diag_dir * diag_dx;
                let x_end = x_bend2 - side * rng.range(0.12, 0.34);

                let pulse_a = i == 3 || i == 6 || i == 9;
                let pulse_b = i == 2 || i == 7 || i == 10;

                self.draw_pcb_segment(
                    x_outer,
                    y_start,
                    x_bend1,
                    y_start,
                    line_r,
                    rng.range(0.15, 0.85),
                    pulse_a,
                );
                self.draw_pcb_segment(x_bend1, y_start, x_bend2, y_end, line_r, 0.5, false);
                self.draw_pcb_segment(
                    x_bend2,
                    y_end,
                    x_end,
                    y_end,
                    line_r,
                    rng.range(0.20, 0.80),
                    pulse_b,
                );
                self.draw_pcb_via(x_end, y_end, line_r * 3.2);
            }
        }
    }

    /// Pass 3: Energie-Swirls, Funken & dunkle Zentrum-Vignette.
    fn render_swirls_and_sparks(&mut self, on_pump: &mut impl FnMut()) {
        let aspect = self.aspect;
        let orange = Rgb::new(0.95, 0.38, 0.07);
        let white_gold = Rgb::new(1.0, 0.88, 0.62);

        struct SwirlCurve {
            p0: (f32, f32),
            p1: (f32, f32),
            p2: (f32, f32),
            p3: (f32, f32),
            intensity: f32,
            radius: f32,
            core_k: f32,
            halo_k: f32,
        }

        let curves = [
            SwirlCurve {
                p0: (-aspect - 0.18, 1.06),
                p1: (-aspect * 0.50, 0.22),
                p2: (aspect * 0.48, 0.20),
                p3: (aspect * 0.86, -1.06),
                intensity: 1.45,
                radius: 0.18,
                core_k: 0.000_038,
                halo_k: 0.000_52,
            },
            SwirlCurve {
                p0: (-aspect * 1.02, 1.10),
                p1: (-aspect * 0.78, 0.20),
                p2: (-aspect * 0.14, 0.06),
                p3: (aspect * 0.28, -0.02),
                intensity: 1.25,
                radius: 0.13,
                core_k: 0.000_032,
                halo_k: 0.000_36,
            },
            SwirlCurve {
                p0: (aspect * 0.06, -0.02),
                p1: (aspect * 0.68, -0.18),
                p2: (aspect * 0.84, -0.58),
                p3: (aspect + 0.14, -1.02),
                intensity: 1.65,
                radius: 0.165,
                core_k: 0.000_046,
                halo_k: 0.000_56,
            },
            SwirlCurve {
                p0: (-aspect * 0.66, 1.12),
                p1: (-aspect * 0.58, 0.44),
                p2: (-aspect * 0.42, 0.04),
                p3: (-aspect * 0.24, -0.22),
                intensity: 0.95,
                radius: 0.078,
                core_k: 0.000_022,
                halo_k: 0.000_18,
            },
            SwirlCurve {
                p0: (-aspect * 0.88, 1.12),
                p1: (-aspect * 0.60, 0.34),
                p2: (-aspect * 0.22, -0.04),
                p3: (aspect * 0.10, -0.20),
                intensity: 0.82,
                radius: 0.085,
                core_k: 0.000_018,
                halo_k: 0.000_17,
            },
            SwirlCurve {
                p0: (aspect * 0.20, -0.24),
                p1: (aspect * 0.56, -0.44),
                p2: (aspect * 0.62, -0.82),
                p3: (aspect * 0.44, -1.12),
                intensity: 1.05,
                radius: 0.082,
                core_k: 0.000_024,
                halo_k: 0.000_20,
            },
            SwirlCurve {
                p0: (aspect * 0.28, -0.08),
                p1: (aspect * 0.72, -0.34),
                p2: (aspect * 0.94, -0.72),
                p3: (aspect * 1.15, -0.68),
                intensity: 1.15,
                radius: 0.098,
                core_k: 0.000_028,
                halo_k: 0.000_25,
            },
            SwirlCurve {
                p0: (aspect * 0.16, 0.04),
                p1: (aspect * 0.78, -0.14),
                p2: (aspect * 0.96, -0.52),
                p3: (aspect + 0.22, -0.88),
                intensity: 0.90,
                radius: 0.11,
                core_k: 0.000_020,
                halo_k: 0.000_24,
            },
        ];

        let mut spark_rng = Rng::new(0xA127_8B00);
        for c in &curves {
            let steps = 18usize;
            let mut prev = c.p0;
            for s in 1..=steps {
                let t = s as f32 / steps as f32;
                let omt = 1.0 - t;
                let b0 = omt * omt * omt;
                let b1 = 3.0 * omt * omt * t;
                let b2 = 3.0 * omt * t * t;
                let b3 = t * t * t;
                let px = b0 * c.p0.0 + b1 * c.p1.0 + b2 * c.p2.0 + b3 * c.p3.0;
                let py = b0 * c.p0.1 + b1 * c.p1.1 + b2 * c.p2.1 + b3 * c.p3.1;

                let env = sin_f(t * PI) * 0.72 + 0.28;
                self.add_glow_segment(
                    prev.0,
                    prev.1,
                    px,
                    py,
                    c.radius * 0.62 * (0.72 + 0.28 * env),
                    white_gold,
                    orange,
                    c.intensity * env * 0.28,
                    c.core_k,
                    c.halo_k,
                );

                for _ in 0..6 {
                    if spark_rng.next_f32() < 0.36 {
                        let sx = px + spark_rng.range(-0.18, 0.18);
                        let sy = py + spark_rng.range(-0.14, 0.14);
                        let sr = spark_rng.range(0.006, 0.022);
                        let sc = orange.lerp(white_gold, spark_rng.range(0.2, 0.95));
                        self.add_spark(sx, sy, sr, sc, spark_rng.range(0.35, 1.05));
                    }
                }
                if s % 3 == 0 {
                    on_pump();
                }
                prev = (px, py);
            }
            on_pump();
        }

        // Schwebende Ambient-Funken (Zentrum sauber freihalten).
        for _ in 0..48 {
            let sx = spark_rng.range(-aspect * 0.95, aspect * 0.95);
            let sy = spark_rng.range(-0.92, 0.92);
            if abs_f(sx) < 0.50 && sy > -0.58 && sy < 0.50 {
                continue;
            }
            let sr = spark_rng.range(0.005, 0.017);
            let sc = orange.lerp(white_gold, spark_rng.range(0.15, 0.85));
            self.add_spark(sx, sy, sr, sc, spark_rng.range(0.18, 0.58));
        }

        // Sanfte dunkle Vignette hinter dem Zentrum für knackigen Kontrast von Logo & Text.
        let (lx0, ly0) = self.uv_to_px(-0.82, -0.66);
        let (lx1, ly1) = self.uv_to_px(0.82, 0.52);
        for y in ly0.max(0) as usize..(ly1 + 1).min(self.height as i32) as usize {
            let v = (y as f32 - self.half_h) * self.inv_half_h;
            for x in lx0.max(0) as usize..(lx1 + 1).min(self.width as i32) as usize {
                let u = (x as f32 - self.half_w) * self.inv_half_h;
                let d_ell = sqrt_f(u * u * 1.45 + (v + 0.08) * (v + 0.08) * 2.1);
                if d_ell < 0.94 {
                    let dim = 0.28 + 0.72 * smoothstep(0.30, 0.94, d_ell);
                    let idx = y * self.width + x;
                    let cur = self.unpack(self.buf[idx]).scale(dim);
                    self.buf[idx] = pack_pixel(
                        f32_to_u8(cur.r),
                        f32_to_u8(cur.g),
                        f32_to_u8(cur.b),
                        self.format,
                        self.masks,
                    );
                }
            }
        }
    }

    /// Pass 4: Zentrales 3D-beleuchtetes Rost-Logo (Zahnrad + Krabbe).
    fn render_logo(&mut self) {
        let (gx0, gy0) = self.uv_to_px(-0.48, LOGO_CY - 0.46);
        let (gx1, gy1) = self.uv_to_px(0.48, LOGO_CY + 0.46);
        for y in gy0.max(0) as usize..(gy1 + 1).min(self.height as i32) as usize {
            let v = (y as f32 - self.half_h) * self.inv_half_h;
            for x in gx0.max(0) as usize..(gx1 + 1).min(self.width as i32) as usize {
                let u = (x as f32 - self.half_w) * self.inv_half_h;
                let base = self.unpack(self.buf[y * self.width + x]);
                let shaded = shade_logo(u, v, base);
                self.set_pixel(x, y, shaded);
            }
        }
    }

    /// Rendert alle statischen Hintergrund-Phasen auf einmal (z. B. für Host-Previews).
    fn render_static(&mut self) {
        let mut noop = || {};
        self.render_background(&mut noop);
        self.render_pcb(&mut noop);
        self.render_swirls_and_sparks(&mut noop);
        self.render_logo();
    }
}

// ---------------------------------------------------------------------------
// Dynamisches Overlay (Ladebalken, Status-Texte, schwebende Partikel, Swirl-Pulse)
// ---------------------------------------------------------------------------

/// Geometrie eines rechteckigen Pixelbereichs (`Dirty Rect`).
#[derive(Clone, Copy)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    #[inline]
    fn overlaps(&self, other: &Rect) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

/// Ein leichtgewichtiges animiertes Funken-Partikel im Overlay.
#[derive(Clone, Copy)]
struct LiveSpark {
    u: f32,
    v: f32,
    vu: f32,
    vv: f32,
    phase: f32,
    radius_px: i32,
    warm: f32,
}

/// Animierter Energie-Impuls entlang einer der geschwungenen Haupt-Swirl-Kurven.
#[derive(Clone, Copy)]
struct SwirlCurveAnim {
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
}

#[inline]
fn eval_cubic(c: &SwirlCurveAnim, t: f32) -> (f32, f32) {
    let omt = 1.0 - t;
    let b0 = omt * omt * omt;
    let b1 = 3.0 * omt * omt * t;
    let b2 = 3.0 * omt * t * t;
    let b3 = t * t * t;
    (
        b0 * c.p0.0 + b1 * c.p1.0 + b2 * c.p2.0 + b3 * c.p3.0,
        b0 * c.p0.1 + b1 * c.p1.1 + b2 * c.p2.1 + b3 * c.p3.1,
    )
}

/// Berechnet einen Funken rein deterministisch aus Partikel-ID `i` und Zeit `t` (Sekunden).
/// Dadurch benötigt der Shared State keine Partikel-Arrays für den Übergang in den Kernel.
#[derive(Clone, Copy)]
struct SparkSample {
    rect: Rect,
    px: i32,
    py: i32,
    rad: i32,
    twinkle: f32,
    warm: f32,
}

/// Berechnet einen Swirl-Energie-Impuls rein deterministisch aus Kurve, Puls-ID, Schweif und Zeit `t`.
#[derive(Clone, Copy)]
struct PulseSample {
    rect: Rect,
    px: i32,
    py: i32,
    rad: i32,
    env: f32,
}

/// Minimales Frame-Pacing-Intervall (`0.0` = wird zentral vom Kernel-Deadline-Pacer gesteuert).
const MIN_FRAME_DT_S: f32 = 0.0;
/// Geschwindigkeit der synchronen `Ϝ`/`Ω`/`Σ`-Welle (LUT-Schritte pro Sekunde; 32 = 1 Periode).
const HERO_PHASE_HZ: f32 = 8.0;

#[inline]
fn wrap_unit(x: f32) -> f32 {
    x - floor_f(x)
}

/// Zustandslose Hash-Funktion für deterministische Startparameter eines Funkens `i`.
#[inline]
fn spark_seed_f32(i: usize, salt: u32) -> f32 {
    let mut h = (i as u32)
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(0x55AA_1278 ^ salt);
    h = (h ^ (h >> 16)).wrapping_mul(0x7FEB_352D);
    h = (h ^ (h >> 15)).wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h & 0x00FF_FFFF) as f32 / 16_777_216.0
}

/// Zustand des prozeduralen Bootscreens über Backbuffer, Scratch-Puffer,
/// getrennte Parallax-Logo-Sprites und Shared State.
pub struct BootScreenRenderer<'a> {
    backbuffer: &'a mut [u32],
    /// RAM-Zwischenpuffer für flackerfreies Kompositing (Hero-, Status- & Logo-Band).
    hero_scratch: &'a mut [u32],
    /// Vorgerendertes Zahnrad-Sprite (RGBA `0xAARRGGBB`, hintere Parallax-Ebene).
    logo_gear: &'a mut [u32],
    /// Vorgerendertes Krabben-Sprite (RGBA `0xAARRGGBB`, vordere Parallax-Ebene).
    logo_crab: &'a mut [u32],
    logo_sprite_w: usize,
    logo_sprite_h: usize,
    logo_origin_x: i32,
    logo_origin_y: i32,
    logo_union_rect: Rect,
    logo_alpha: u32,
    width: usize,
    height: usize,
    format: PixelFormat,
    masks: ColorMasks,
    hero_rect: Rect,
    /// Harte Schutz-Zone um `ϜerrumΩΣ`, Subtitel & Versionsnummer (keine Funken/Pulse darin!).
    hero_guard: Rect,
    bar_rect: Rect,
    text_rect: Rect,
    bar_cx: f32,
    bar_cy: f32,
    bar_hw: f32,
    bar_hh: f32,
    bar_r: f32,
    version_buf: [u8; 24],
    version_len: usize,
    last_line1: [u8; 80],
    last_line1_len: usize,
    last_line2: [u8; 80],
    last_line2_len: usize,
    status_drawn: bool,
    /// Zone 3 (`ϜerrumΩΣ` + Logo-Überlapp) und Zone 4 (statischer Subtitel + Versionsnummer).
    title_rect: Rect,
    sub_ver_rect: Rect,
    /// Optionaler Cache für den statischen Glow aller 8 Titel-Glyphen (`0x00RRGGBB`, additiv).
    title_glow_cache: Option<&'a mut [u32]>,
    /// Optionaler Cache für die statischen `errum`-Fills (`0xAARRGGBB`, Alpha-Blend).
    title_static_cache: Option<&'a mut [u32]>,
    /// Optionaler Phasen-Cache für die zuletzt gerasterte Phase von `Ϝ`, `Ω`, `Σ` (`0xAARRGGBB`).
    greek_phase_cache: Option<&'a mut [u32]>,
    /// Zuletzt in `greek_phase_cache` gerasterte diskrete Phase (`style_phase & 31`).
    greek_phase_key: Option<u32>,
    /// Aktive X-Spannen `(x0, x1)` der drei gecachten Glyphen `[Ϝ, Ω, Σ]` in `title_rect`.
    greek_cache_spans: [(usize, usize); 3],
    /// Vertikaler Bereich `(y0, y1)` der gecachten Glyphen in `title_rect`.
    greek_cache_y: (usize, usize),
    last_bar_key: Option<(u32, i32)>,
    swirl_curves: [SwirlCurveAnim; 4],
    last_hero_phase: Option<u32>,
    last_logo_offsets: Option<(i32, i32, i32, i32)>,
    /// Performance-Diagnose für `tick()` (TSC-Zyklen).
    tick_count: u64,
    tick_total_cycles: u64,
    tick_max_cycles: u64,
}

/// Berechnet die 8-Pixel-ausgerichtete, X-gecroppte Zone 3 (`ϜerrumΩΣ` + Logo-Überlapp).
fn compute_title_rect(width: usize, height: usize) -> Rect {
    let half_w = width as f32 * 0.5;
    let half_h = height as f32 * 0.5;
    let (logo_sprite_w, logo_sprite_h) = compute_logo_sprite_dims(height);
    let logo_origin_x = (half_w - LOGO_HALF_U * half_h) as i32;
    let logo_origin_y = (half_h + (LOGO_CY - LOGO_HALF_V) * half_h) as i32;
    let pad_x = ((height / 60).max(7)) as i32 + 2;
    let pad_y = ((height / 110).max(4)) as i32 + 2;
    let ux0 = (logo_origin_x - pad_x).max(0) as usize;
    let ux1 = (logo_origin_x + logo_sprite_w as i32 + pad_x)
        .min(width as i32)
        .max(ux0 as i32) as usize;
    let uy1 = (logo_origin_y + logo_sprite_h as i32 + pad_y)
        .min(height as i32)
        .max(0) as usize;

    let title_cap_h = (height as i32 * 100) / 1000;
    let title_cy = (half_h + 0.205 * half_h) as i32;
    let title_pad = (title_cap_h * 52) / 100 + 16;
    let ty0 = (title_cy - (title_cap_h * 6) / 14 - title_pad).max(0) as usize;
    let ver_cap_h = (height as i32 / 60).max(8);
    let ver_cy = (half_h + 0.480 * half_h) as i32;
    let ver_pad = ver_cap_h / 2 + 8;
    let vy1 = (ver_cy + (ver_cap_h * 10) / 14 + ver_pad)
        .min(height as i32)
        .max(ty0 as i32) as usize;
    let sub_cap_h = (height as i32 / 54).max(9);
    let sub_cy = (half_h + 0.422 * half_h) as i32;
    let sub_top = (sub_cy - sub_cap_h / 2 - 4).max(ty0 as i32).min(vy1 as i32) as usize;
    let title_y1 = sub_top.max(uy1.min(vy1));

    // Horizontale Vereinigung aus Titel-Box (inkl. Glow & Slant) und `logo_union_rect`,
    // symmetrisch um die Bildmitte und auf 8 Pixel ausgerichtet (optimal für `vmovntdq`).
    let total_w = measure_glyphs_px(TITLE_GREEK_GLYPHS, title_cap_h, 2);
    let title_half_span = total_w / 2 + title_pad + (title_cap_h / 4) + 16;
    let logo_half_span =
        ((width as i32 / 2 - ux0 as i32).max(ux1 as i32 - width as i32 / 2)).max(0);
    let half_span = title_half_span.max(logo_half_span);
    let center = width as i32 / 2;
    let tx0 = ((center - half_span).max(0) as usize) & !7;
    let tx1 = (((center + half_span + 7).min(width as i32).max(tx0 as i32)) as usize) & !7;
    let tx1 = tx1.max(tx0).min(width);
    Rect {
        x: tx0,
        y: ty0,
        w: tx1.saturating_sub(tx0),
        h: title_y1.saturating_sub(ty0),
    }
}

impl<'a> BootScreenRenderer<'a> {
    /// Liefert `(breite, hoehe, gesamt_pixel)` für ein einzelnes Parallax-Logo-Sprite.
    pub fn logo_sprite_dims(height: usize) -> (usize, usize, usize) {
        let (w, h) = compute_logo_sprite_dims(height);
        (w, h, w.saturating_mul(h))
    }

    /// Liefert die benötigte Pixelanzahl für die Zone-3-Caches (`title_glow` & `title_static`).
    pub fn title_cache_pixels(width: usize, height: usize) -> usize {
        let tr = compute_title_rect(width, height);
        tr.w.saturating_mul(tr.h)
    }

    /// Anzahl der bisher gemessenen `tick()`-Aufrufe.
    pub fn tick_count(&self) -> u64 {
        self.tick_count
    }

    /// Durchschnittliche Framezeit (`us`) aller bisherigen `tick()`-Aufrufe.
    pub fn avg_tick_us(&self, tsc_hz: u64) -> u64 {
        if self.tick_count == 0 || tsc_hz == 0 {
            return 0;
        }
        let avg_cycles = self.tick_total_cycles / self.tick_count;
        ((avg_cycles as u128 * 1_000_000) / tsc_hz as u128) as u64
    }

    /// Maximale Framezeit (`us`) aller bisherigen `tick()`-Aufrufe.
    pub fn max_tick_us(&self, tsc_hz: u64) -> u64 {
        if tsc_hz == 0 {
            return 0;
        }
        ((self.tick_max_cycles as u128 * 1_000_000) / tsc_hz as u128) as u64
    }

    /// Befüllt die Zone-3-Caches einmalig mit dem statischen Glow aller 8 Glyphen (`ϜerrumΩΣ`)
    /// sowie den statischen `errum`-Fills (`0xAARRGGBB`). Im Live-Loop müssen danach nur noch
    /// die 3 animierten Glyphen `Ϝ`, `Ω`, `Σ` ohne Glow gerastert werden.
    pub fn enable_title_cache(
        &mut self,
        glow_buf: &'a mut [u32],
        static_buf: &'a mut [u32],
        on_pump: &mut impl FnMut(),
    ) {
        let tr = self.title_rect;
        let band_px = tr.w.saturating_mul(tr.h);
        if band_px == 0 || glow_buf.len() < band_px || static_buf.len() < band_px {
            return;
        }
        glow_buf[..band_px].fill(0);
        static_buf[..band_px].fill(0);

        let half_h = self.height as f32 * 0.5;
        let title_cap_h = (self.height as i32 * 100) / 1000;
        let title_cy = (half_h + 0.205 * half_h) as i32 - tr.y as i32;
        let stroke_r_q4 = (title_cap_h * 16) / 15;
        let glow_r_q4 = (title_cap_h * 16) * 8 / 18;
        let tracking_units = 2;
        let quad_steps = 5;
        let color_top = [255u8, 244, 232];
        let color_bot = [238u8, 198, 166];
        let glow_color = [245u8, 98, 24];
        let glow_strength = 142u32;

        let total_w = measure_glyphs_px(TITLE_GREEK_GLYPHS, title_cap_h, tracking_units);
        let start_x_q4 = ((tr.w as i32 - total_w) / 2) * 16;
        let cap_h_q4 = title_cap_h * 16;
        let top_y = title_cy - (title_cap_h * 6) / 14;
        let box_h_px = (title_cap_h * 16) / 14;
        let static_anim = TextAnim {
            morph_phase: 0,
            morph_amp_q4: 0,
            shimmer_x_px: 0,
            shimmer_half_w_px: (self.width as i32 / 6).max(80),
            shimmer_strength: 0,
            shimmer_color: [255, 248, 224],
            slant_q8: 0,
        };

        // 1. Statischen Glow aller 8 Glyphen als `0x00RRGGBB` in `glow_buf` rendern.
        let glow_ptr = glow_buf.as_mut_ptr();
        let mut pen_x_q4 = start_x_q4;
        for &glyph in TITLE_GREEK_GLYPHS {
            on_pump();
            unsafe {
                draw_one_spline_glyph(
                    glow_ptr,
                    tr.w,
                    glow_ptr as *const u32,
                    tr.w,
                    tr.w,
                    tr.h,
                    PixelFormat::Bgr,
                    ColorMasks::DEFAULT_BGR,
                    glyph,
                    pen_x_q4,
                    top_y,
                    title_cap_h,
                    box_h_px,
                    stroke_r_q4,
                    glow_r_q4,
                    quad_steps,
                    color_top,
                    color_bot,
                    glow_color,
                    glow_strength,
                    false,
                    false,
                    static_anim,
                );
            }
            pen_x_q4 += ((glyph.advance as i32 + tracking_units) * cap_h_q4) / 14;
        }

        // 2. Statische `errum`-Fills als `0xAARRGGBB` in `static_buf` rendern.
        let aa_half_q4 = 8;
        let outer_edge_q4 = stroke_r_q4 + aa_half_q4;
        let inner_edge_q4 = (stroke_r_q4 - aa_half_q4).max(0);
        let outer_sq = (outer_edge_q4 as u32).saturating_mul(outer_edge_q4 as u32);
        let pad_px = (outer_edge_q4 + 15) / 16 + 2;
        let origin_y_q4 = top_y * 16;

        let mut pen_x_q4 = start_x_q4;
        for (idx, &glyph) in TITLE_GREEK_GLYPHS.iter().enumerate() {
            if !TITLE_IS_GREEK[idx] && !glyph.ops.is_empty() {
                on_pump();
                let mut segs = [SegI32::default(); 64];
                let n_segs = tessellate_glyph(
                    glyph,
                    pen_x_q4,
                    origin_y_q4,
                    cap_h_q4,
                    quad_steps,
                    0,
                    0,
                    0,
                    &mut segs,
                );
                if n_segs > 0 {
                    let glyph_w_px = (glyph.advance as i32 * title_cap_h + 13) / 14;
                    let gx0 = (pen_x_q4 / 16 - pad_px - 2).max(0) as usize;
                    let gy0 = (top_y - pad_px).max(0) as usize;
                    let gx1 = (pen_x_q4 / 16 + glyph_w_px + pad_px + 1)
                        .min(tr.w as i32)
                        .max(gx0 as i32) as usize;
                    let gy1 = (top_y + box_h_px + pad_px + 2)
                        .min(tr.h as i32)
                        .max(gy0 as i32) as usize;
                    for y in gy0..gy1 {
                        let py_q4 = y as i32 * 16 + 8;
                        let gt = ((y as i32 - top_y).clamp(0, box_h_px) as u32 * 255)
                            / box_h_px.max(1) as u32;
                        let r = blend_channel(color_top[0], color_bot[0], gt) as u32;
                        let g = blend_channel(color_top[1], color_bot[1], gt) as u32;
                        let b = blend_channel(color_top[2], color_bot[2], gt) as u32;
                        let row_off = y * tr.w;
                        for x in gx0..gx1 {
                            let px_q4 = x as i32 * 16 + 8;
                            let mut min_d2 = u32::MAX;
                            for seg in &segs[..n_segs] {
                                let d2 = dist_sq_seg_fast(px_q4, py_q4, *seg);
                                if d2 < min_d2 {
                                    min_d2 = d2;
                                }
                            }
                            if min_d2 <= outer_sq {
                                let d = fast_isqrt_u32(min_d2) as i32;
                                let alpha = if d <= inner_edge_q4 {
                                    255u32
                                } else {
                                    (((outer_edge_q4 - d) * 255)
                                        / (outer_edge_q4 - inner_edge_q4).max(1))
                                        as u32
                                };
                                if alpha > (static_buf[row_off + x] >> 24) {
                                    static_buf[row_off + x] =
                                        (alpha << 24) | (r << 16) | (g << 8) | b;
                                }
                            }
                        }
                    }
                }
            }
            pen_x_q4 += ((glyph.advance as i32 + tracking_units) * cap_h_q4) / 14;
        }

        self.title_glow_cache = Some(&mut glow_buf[..band_px]);
        self.title_static_cache = Some(&mut static_buf[..band_px]);
    }

    /// Aktiviert den optionalen Phasen-Cache für die drei animierten Titel-Glyphen `Ϝ`, `Ω`, `Σ`.
    /// Ändert sich in einem Frame nur der Logo-Parallax-Versatz, nicht aber `(style_phase & 31)`,
    /// werden `Ϝ`, `Ω`, `Σ` ohne Tessellierung und ohne Segment-Distanztests direkt geblendet.
    pub fn enable_greek_cache(&mut self, greek_buf: &'a mut [u32]) {
        let tr = self.title_rect;
        let band_px = tr.w.saturating_mul(tr.h);
        if band_px == 0 || greek_buf.len() < band_px {
            return;
        }
        greek_buf[..band_px].fill(0);
        self.greek_phase_cache = Some(&mut greek_buf[..band_px]);
        self.greek_phase_key = None;
        self.greek_cache_spans = [(0, 0); 3];
        self.greek_cache_y = (0, 0);
    }

    /// Berechnet die benötigte Pixelanzahl für den flackerfreien RAM-Scratch-Puffer.
    pub fn hero_scratch_pixels(width: usize, height: usize) -> usize {
        let half_h = height as f32 * 0.5;
        let title_cap_h = (height as i32 * 100) / 1000;
        let title_cy = (half_h + 0.205 * half_h) as i32;
        let title_pad = (title_cap_h * 52) / 100 + 16;
        let ty0 = (title_cy - (title_cap_h * 6) / 14 - title_pad).max(0) as usize;
        let ver_cap_h = (height as i32 / 60).max(8);
        let ver_cy = (half_h + 0.480 * half_h) as i32;
        let ver_pad = ver_cap_h / 2 + 8;
        let vy1 = (ver_cy + (ver_cap_h * 10) / 14 + ver_pad).min(height as i32) as usize;
        let hero_h = vy1.saturating_sub(ty0);

        let status_cap_h = (height / 54).max(9);
        let status_h = status_cap_h * 21 / 10 * 2 + status_cap_h + 8;
        let (lw, lh) = compute_logo_sprite_dims(height);
        let pad_x = ((height / 60).max(7)) + 2;
        let pad_y = ((height / 110).max(4)) + 2;
        let logo_band = (lw + pad_x * 2).saturating_mul(lh + pad_y * 2);
        width.saturating_mul(hero_h.max(status_h)).max(logo_band)
    }

    /// Rendert Zahnrad- und Krabben-Ebene einmalig in die RAM-Sprites.
    /// Auf Retina-Auflösungen (`height >= 1200`, z. B. A1502/A1425 `2560×1600`) wird mit
    /// 2×2-Upscaling gerechnet (4× weniger SDF-/Noise-/Blinn-Phong-Berechnungen).
    fn render_logo_sprites(&mut self, on_pump: &mut impl FnMut()) {
        let half_h = self.height as f32 * 0.5;
        let inv_half_h = if half_h > 0.0 { 1.0 / half_h } else { 1.0 };
        let sw = self.logo_sprite_w;
        let sh = self.logo_sprite_h;
        let half_w = self.width as f32 * 0.5;
        let step = if self.height >= 1200 { 2 } else { 1 };
        let mut sy = 0;
        while sy < sh {
            if sy % 16 == 0 {
                on_pump();
            }
            let y = self.logo_origin_y + sy as i32;
            let v = (y as f32 - half_h) * inv_half_h;
            let row = sy * sw;
            let has_y1 = step == 2 && sy + 1 < sh;
            let row1 = (sy + 1) * sw;
            let mut sx = 0;
            while sx < sw {
                let x = self.logo_origin_x + sx as i32;
                let u = (x as f32 - half_w) * inv_half_h;
                let gear_px = shade_logo_layer_rgba(u, v, false);
                let crab_px = shade_logo_layer_rgba(u, v, true);
                self.logo_gear[row + sx] = gear_px;
                self.logo_crab[row + sx] = crab_px;
                if step == 2 {
                    let has_x1 = sx + 1 < sw;
                    if has_x1 {
                        self.logo_gear[row + sx + 1] = gear_px;
                        self.logo_crab[row + sx + 1] = crab_px;
                    }
                    if has_y1 {
                        self.logo_gear[row1 + sx] = gear_px;
                        self.logo_crab[row1 + sx] = crab_px;
                        if has_x1 {
                            self.logo_gear[row1 + sx + 1] = gear_px;
                            self.logo_crab[row1 + sx + 1] = crab_px;
                        }
                    }
                }
                sx += step;
            }
            sy += step;
        }
    }

    /// Mischt die beiden Parallax-Sprites an `(gx, gy)` und `(cx, cy)` über `base_px`.
    #[inline]
    fn composite_logo_at(
        &self,
        mut px: u32,
        x: usize,
        y: usize,
        offsets: (i32, i32, i32, i32),
    ) -> u32 {
        if self.logo_alpha == 0 {
            return px;
        }
        let (gx, gy, cx, cy) = offsets;
        let sw = self.logo_sprite_w as i32;
        let sh = self.logo_sprite_h as i32;

        let gs_x = x as i32 - self.logo_origin_x - gx;
        let gs_y = y as i32 - self.logo_origin_y - gy;
        if gs_x >= 0 && gs_x < sw && gs_y >= 0 && gs_y < sh {
            let sp = self.logo_gear[gs_y as usize * self.logo_sprite_w + gs_x as usize];
            px = blend_sprite_over(px, sp, self.logo_alpha, self.format, self.masks);
        }

        let cs_x = x as i32 - self.logo_origin_x - cx;
        let cs_y = y as i32 - self.logo_origin_y - cy;
        if cs_x >= 0 && cs_x < sw && cs_y >= 0 && cs_y < sh {
            let sp = self.logo_crab[cs_y as usize * self.logo_sprite_w + cs_x as usize];
            px = blend_sprite_over(px, sp, self.logo_alpha, self.format, self.masks);
        }
        px
    }

    /// Zeichnet den Bereich `logo_union_rect` oberhalb von `hero_rect` atomar über `hero_scratch`.
    /// Der untere Überlappungsstreifen (`y >= hero_rect.y`) wird sauber im Hero-Compositing gezeichnet.
    unsafe fn blit_logo_upper(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        offsets: (i32, i32, i32, i32),
        fade: Option<(u32, &[u32])>,
    ) {
        let lr = self.logo_union_rect;
        let y_end = (lr.y + lr.h).min(self.hero_rect.y);
        if y_end <= lr.y || lr.w == 0 {
            return;
        }
        let uh = y_end - lr.y;
        let band_px = lr.w.saturating_mul(uh);
        if self.hero_scratch.len() < band_px {
            return;
        }
        for row in 0..uh {
            let y = lr.y + row;
            let bb_row = y * self.width;
            let sc_row = row * lr.w;
            for col in 0..lr.w {
                let x = lr.x + col;
                let bg = match fade {
                    Some((alpha, prev_bg)) => blend_two_packed(
                        prev_bg[bb_row + x],
                        self.backbuffer[bb_row + x],
                        alpha,
                        self.format,
                        self.masks,
                    ),
                    None => self.backbuffer[bb_row + x],
                };
                self.hero_scratch[sc_row + col] = self.composite_logo_at(bg, x, y, offsets);
            }
        }
        for row in 0..uh {
            let y = lr.y + row;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.hero_scratch.as_ptr().add(row * lr.w),
                    fb_ptr.add(y * stride + lr.x),
                    lr.w,
                );
            }
        }
    }

    /// Blendet alle geänderten Pixel zwischen `prev` und `self.backbuffer` weich über
    /// 4 Alpha-Stufen per **RAM-Zeilen-Burst** (`copy_nonoverlapping`) in den GOP-Framebuffer ein.
    /// `on_pump` wird währenddessen kooperativ aufgerufen (ohne künstlichen Stall), damit
    /// Intel-HDA-Ring-DMA selbst auf Retina-Auflösungen (2560×1600) niemals abreißt.
    unsafe fn fade_layer_in(
        &mut self,
        prev: &mut [u32],
        fb_ptr: *mut u32,
        stride: usize,
        bar_progress: f32,
        on_step: &mut impl FnMut(),
        on_pump: &mut impl FnMut(),
    ) {
        let pixels = self.width.saturating_mul(self.height);
        let hr = self.hero_rect;
        let br = self.bar_rect;
        let tr = self.text_rect;
        let lr = self.logo_union_rect;
        let logo_y0 = lr.y;
        let logo_y1 = (lr.y + lr.h).min(hr.y);
        let mut l1_buf = [0u8; 80];
        let l1_len = self.last_line1_len;
        l1_buf[..l1_len].copy_from_slice(&self.last_line1[..l1_len]);
        let mut l2_buf = [0u8; 80];
        let l2_len = self.last_line2_len;
        l2_buf[..l2_len].copy_from_slice(&self.last_line2[..l2_len]);
        let line1 = core::str::from_utf8(&l1_buf[..l1_len]).unwrap_or("");
        let line2 = core::str::from_utf8(&l2_buf[..l2_len]).unwrap_or("");

        // Auf Non-Retina und Retina 2 Alpha-Stufen (`[128, 255]` mit schnellem SSE2-`pavgb`)
        // → halbiert den langsamen UC-VRAM-Traffic im UEFI-Bootloader.
        let alphas: &[u32] = &[128u32, 255];
        for &alpha in alphas {
            unsafe { self.fade_rows(prev, fb_ptr, stride, 0, logo_y0, alpha, on_pump) };
            for y in logo_y0..logo_y1 {
                if (y - logo_y0) % 32 == 0 {
                    on_pump();
                }
                unsafe { self.fade_span_burst(prev, fb_ptr, stride, y, 0, lr.x, alpha) };
                unsafe {
                    self.fade_span_burst(prev, fb_ptr, stride, y, lr.x + lr.w, self.width, alpha)
                };
            }
            unsafe { self.blit_logo_upper(fb_ptr, stride, (0, 0, 0, 0), Some((alpha, prev))) };
            on_pump();
            unsafe { self.fade_rows(prev, fb_ptr, stride, logo_y1, hr.y, alpha, on_pump) };
            unsafe { self.draw_animated_hero_text_alpha(fb_ptr, stride, 0, alpha, prev) };
            on_pump();
            unsafe { self.fade_rows(prev, fb_ptr, stride, hr.y + hr.h, br.y, alpha, on_pump) };
            for y in br.y..br.y + br.h {
                unsafe { self.fade_span_burst(prev, fb_ptr, stride, y, 0, br.x, alpha) };
                unsafe {
                    self.fade_span_burst(prev, fb_ptr, stride, y, br.x + br.w, self.width, alpha)
                };
            }
            unsafe { self.draw_progress_bar_alpha(fb_ptr, stride, bar_progress, 0.0, alpha, prev) };
            on_pump();
            unsafe { self.fade_rows(prev, fb_ptr, stride, br.y + br.h, tr.y, alpha, on_pump) };
            unsafe { self.draw_status_text_alpha(fb_ptr, stride, line1, line2, alpha, prev) };
            on_pump();
            unsafe {
                self.fade_rows(
                    prev,
                    fb_ptr,
                    stride,
                    tr.y + tr.h,
                    self.height,
                    alpha,
                    on_pump,
                )
            };
            on_step();
        }
        prev[..pixels].copy_from_slice(&self.backbuffer[..pixels]);
    }

    /// Überblendet einen horizontalen Pixelbereich `[x0, x1)` erst im RAM (`hero_scratch`)
    /// und kopiert ihn dann als einen einzigen Burst in den GOP-Framebuffer.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    unsafe fn fade_span_burst(
        &mut self,
        prev: &[u32],
        fb_ptr: *mut u32,
        stride: usize,
        y: usize,
        x0: usize,
        x1: usize,
        alpha: u32,
    ) {
        let len = x1.saturating_sub(x0);
        if len == 0 || len > self.hero_scratch.len() {
            return;
        }
        let row_off = y * self.width + x0;
        let bg_slice = &prev[row_off..row_off + len];
        let fg_slice = &self.backbuffer[row_off..row_off + len];
        // Unveränderte Zeilen/Spans auf langsamem UC-VRAM komplett überspringen.
        if bg_slice == fg_slice {
            return;
        }
        let dst_ptr = unsafe { fb_ptr.add(y * stride + x0) };
        // Direktes Non-Temporal-Streaming bei voller Deckkraft (`alpha == 255`).
        if alpha >= 255 {
            unsafe {
                blit_span_nt(dst_ptr, fg_slice.as_ptr(), len);
            }
            return;
        }
        // Schneller SSE2-/SWAR-Blend-Pfad im RAM (`hero_scratch`) -> danach `vmovntdq`-Burst.
        let bg_ptr = bg_slice.as_ptr();
        let fg_ptr = fg_slice.as_ptr();
        let out_ptr = self.hero_scratch.as_mut_ptr();
        if alpha == 128 {
            unsafe { blend_half_row_sse2(out_ptr, bg_ptr, fg_ptr, len) };
        } else {
            unsafe { blend_alpha_row_swar(out_ptr, bg_ptr, fg_ptr, len, alpha) };
        }
        unsafe { blit_span_nt(dst_ptr, out_ptr, len) };
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    unsafe fn fade_rows(
        &mut self,
        prev: &[u32],
        fb_ptr: *mut u32,
        stride: usize,
        y0: usize,
        y1: usize,
        alpha: u32,
        on_pump: &mut impl FnMut(),
    ) {
        let start = y0.min(self.height);
        let end = y1.min(self.height);
        for y in start..end {
            if (y - start) % 32 == 0 {
                on_pump();
            }
            unsafe { self.fade_span_burst(prev, fb_ptr, stride, y, 0, self.width, alpha) };
        }
    }

    /// Speichert die aktuellen Statuszeilen und zeichnet sie statisch/flackerfrei.
    unsafe fn set_status_text(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        line1: &str,
        line2: &str,
    ) {
        let b1 = line1.as_bytes();
        let b2 = line2.as_bytes();
        let n1 = b1.len().min(self.last_line1.len());
        let n2 = b2.len().min(self.last_line2.len());
        self.last_line1[..n1].copy_from_slice(&b1[..n1]);
        self.last_line1_len = n1;
        self.last_line2[..n2].copy_from_slice(&b2[..n2]);
        self.last_line2_len = n2;
        self.status_drawn = true;
        unsafe { self.draw_status_text_cached(fb_ptr, stride, line1, line2) };
    }

    /// Blendet den initialen Layer 0 (Titel `ϜerrumΩΣ`, Subtitel, Version, Ladebalken & Status)
    /// sanft aus der dunklen Anthrazit-Basis ein.
    unsafe fn fade_hero_from_base(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        base_px: u32,
        mut on_step: impl FnMut(),
    ) {
        let hr = self.hero_rect;
        let band_px = hr.w.saturating_mul(hr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        self.hero_scratch[..band_px].fill(base_px);
        unsafe { self.compose_hero_into_scratch(0, (0, 0, 0, 0)) };

        let mut chunk_buf = [0u32; 256];
        for alpha in [96u32, 192, 255] {
            for row in 0..hr.h {
                let dst_row = unsafe { fb_ptr.add((hr.y + row) * stride) };
                let src_row = row * hr.w;
                let mut x = 0usize;
                while x < hr.w {
                    let n = (hr.w - x).min(chunk_buf.len());
                    if alpha >= 255 {
                        unsafe {
                            blit_span_nt(
                                dst_row.add(x),
                                self.hero_scratch.as_ptr().add(src_row + x),
                                n,
                            );
                        }
                    } else {
                        for i in 0..n {
                            let fg = self.hero_scratch[src_row + x + i];
                            chunk_buf[i] = if fg == base_px {
                                base_px
                            } else {
                                blend_two_packed(base_px, fg, alpha, self.format, self.masks)
                            };
                        }
                        unsafe {
                            blit_span_nt(dst_row.add(x), chunk_buf.as_ptr(), n);
                        }
                    }
                    x += n;
                }
            }
            on_step();
        }
    }

    /// Initialisiert den Renderer vom **schnellsten zum aufwendigsten Layer** und blendet
    /// jeden Layer smooth (Alpha-Fade-In) ein. `backbuffer` bleibt logo-frei, damit die
    /// getrennten Parallax-Sprites (`logo_gear`, `logo_crab`) ruckelfrei bewegt werden können.
    ///
    /// # Safety
    /// `fb_ptr` muss mindestens `height * stride` `u32`-Pixel umfassen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn init_layered(
        backbuffer: &'a mut [u32],
        prev_buffer: &mut [u32],
        hero_scratch: &'a mut [u32],
        logo_gear: &'a mut [u32],
        logo_crab: &'a mut [u32],
        fb_ptr: *mut u32,
        stride: usize,
        width: usize,
        height: usize,
        format: PixelFormat,
        masks: ColorMasks,
        version: &str,
        stage_msgs: &[(&str, &str); 5],
        boot_ratio: f32,
        mut on_step: impl FnMut(),
        mut on_pump: impl FnMut(),
    ) -> Self {
        let ratio = boot_ratio.clamp(0.02, 0.95);
        let mut renderer = Self::new_layout(
            backbuffer,
            hero_scratch,
            logo_gear,
            logo_crab,
            width,
            height,
            format,
            masks,
            version,
        );
        let pixels = width.saturating_mul(height);

        // Layer 0 (sofort): Dunkle Anthrazit-Basis per RAM-Zeilen-Burst schreiben.
        let base_px = pack_pixel(11, 14, 19, format, masks);
        renderer.hero_scratch[..width].fill(base_px);
        for y in 0..height {
            if y % 64 == 0 {
                on_pump();
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    renderer.hero_scratch.as_ptr(),
                    fb_ptr.add(y * stride),
                    width,
                );
            }
        }
        renderer.backbuffer[..pixels].fill(base_px);
        prev_buffer[..pixels].fill(base_px);

        unsafe {
            renderer.fade_hero_from_base(fb_ptr, stride, base_px, &mut on_step);
            renderer.draw_progress_bar(fb_ptr, stride, 0.08, 0.0);
            renderer.set_status_text(fb_ptr, stride, stage_msgs[0].0, stage_msgs[0].1);
        }

        // Layer 1+2 kombiniert im schnellen Write-Back-RAM: Radialer Verlauf + PCB-Leiterbahnen
        // → nur ein gemeinsamer UC-VRAM-Fade statt zweier Vollbild-Überblendungen.
        {
            let mut canvas = Canvas::new(
                &mut renderer.backbuffer[..pixels],
                width,
                height,
                format,
                masks,
            );
            canvas.render_background(&mut on_pump);
            canvas.render_pcb(&mut on_pump);
        }
        unsafe {
            renderer.fade_layer_in(
                prev_buffer,
                fb_ptr,
                stride,
                0.50 * ratio,
                &mut on_step,
                &mut on_pump,
            )
        };
        unsafe {
            renderer.set_status_text(fb_ptr, stride, stage_msgs[2].0, stage_msgs[2].1);
        }

        // Layer 3 (aufwendiger): 2 getrennte Rost-Logo-Sprites (Zahnrad + Krabbe) einblenden.
        renderer.render_logo_sprites(&mut on_pump);
        // 2 Alpha-Stufen → halbiert UC-VRAM-Traffic im UEFI-Bootloader.
        let alphas: &[u32] = &[128u32, 255];
        for &alpha in alphas {
            renderer.logo_alpha = alpha;
            unsafe { renderer.blit_logo_upper(fb_ptr, stride, (0, 0, 0, 0), None) };
            unsafe { renderer.draw_animated_hero_text(fb_ptr, stride, 0, (0, 0, 0, 0)) };
            on_step();
        }
        renderer.logo_alpha = 255;
        unsafe {
            renderer.set_status_text(fb_ptr, stride, stage_msgs[3].0, stage_msgs[3].1);
        }

        // Layer 4 (am aufwendigsten): Energie-Swirls & Funken (ohne das Logo in den Backbuffer zu brennen).
        {
            let mut canvas = Canvas::new(
                &mut renderer.backbuffer[..pixels],
                width,
                height,
                format,
                masks,
            );
            canvas.render_swirls_and_sparks(&mut on_pump);
        }
        unsafe {
            renderer.fade_layer_in(
                prev_buffer,
                fb_ptr,
                stride,
                0.90 * ratio,
                &mut on_step,
                &mut on_pump,
            )
        };
        unsafe {
            renderer.set_status_text(fb_ptr, stride, stage_msgs[4].0, stage_msgs[4].1);
        }
        renderer.status_drawn = false;
        renderer
    }

    /// Initialisiert den Renderer synchron (z. B. für Host-Previews).
    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    pub fn init(
        backbuffer: &'a mut [u32],
        hero_scratch: &'a mut [u32],
        logo_gear: &'a mut [u32],
        logo_crab: &'a mut [u32],
        width: usize,
        height: usize,
        format: PixelFormat,
        masks: ColorMasks,
        version: &str,
    ) -> Self {
        let mut renderer = Self::new_layout(
            backbuffer,
            hero_scratch,
            logo_gear,
            logo_crab,
            width,
            height,
            format,
            masks,
            version,
        );
        let pixels = width.saturating_mul(height);
        let mut canvas = Canvas::new(
            &mut renderer.backbuffer[..pixels],
            width,
            height,
            format,
            masks,
        );
        canvas.render_background(&mut || {});
        canvas.render_pcb(&mut || {});
        canvas.render_swirls_and_sparks(&mut || {});
        renderer.render_logo_sprites(&mut || {});
        renderer.logo_alpha = 255;
        renderer
    }

    #[allow(clippy::too_many_arguments)]
    fn new_layout(
        backbuffer: &'a mut [u32],
        hero_scratch: &'a mut [u32],
        logo_gear: &'a mut [u32],
        logo_crab: &'a mut [u32],
        width: usize,
        height: usize,
        format: PixelFormat,
        masks: ColorMasks,
        version: &str,
    ) -> Self {
        let half_w = width as f32 * 0.5;
        let half_h = height as f32 * 0.5;
        let (logo_sprite_w, logo_sprite_h) = compute_logo_sprite_dims(height);
        let logo_origin_x = (half_w - LOGO_HALF_U * half_h) as i32;
        let logo_origin_y = (half_h + (LOGO_CY - LOGO_HALF_V) * half_h) as i32;
        let pad_x = ((height / 60).max(7)) as i32 + 2;
        let pad_y = ((height / 110).max(4)) as i32 + 2;
        let ux0 = (logo_origin_x - pad_x).max(0) as usize;
        let uy0 = (logo_origin_y - pad_y).max(0) as usize;
        let ux1 = (logo_origin_x + logo_sprite_w as i32 + pad_x)
            .min(width as i32)
            .max(ux0 as i32) as usize;
        let uy1 = (logo_origin_y + logo_sprite_h as i32 + pad_y)
            .min(height as i32)
            .max(uy0 as i32) as usize;
        let logo_union_rect = Rect {
            x: ux0,
            y: uy0,
            w: ux1 - ux0,
            h: uy1 - uy0,
        };

        // Ein gemeinsames Dirty-Rect für Titel (`ϜerrumΩΣ`), Subtitel und Version.
        let title_cap_h = (height as i32 * 100) / 1000;
        let title_cy = (half_h + 0.205 * half_h) as i32;
        let title_pad = (title_cap_h * 52) / 100 + 16;
        let ty0 = (title_cy - (title_cap_h * 6) / 14 - title_pad).max(0) as usize;

        let ver_cap_h = (height as i32 / 60).max(8);
        let ver_cy = (half_h + 0.480 * half_h) as i32;
        let ver_pad = ver_cap_h / 2 + 8;
        let vy1 = (ver_cy + (ver_cap_h * 10) / 14 + ver_pad)
            .min(height as i32)
            .max(ty0 as i32) as usize;

        let hero_rect = Rect {
            x: 0,
            y: ty0,
            w: width,
            h: vy1.saturating_sub(ty0),
        };
        let title_rect = compute_title_rect(width, height);
        let title_y1 = title_rect.y + title_rect.h;
        let sub_ver_rect = Rect {
            x: 0,
            y: title_y1,
            w: width,
            h: vy1.saturating_sub(title_y1),
        };

        let mut version_buf = [0u8; 24];
        let v_bytes = version.as_bytes();
        let version_len = v_bytes.len().min(version_buf.len());
        version_buf[..version_len].copy_from_slice(&v_bytes[..version_len]);

        // Ladebalken-Geometrie im normierten UV-Raum (sauber unter `hero_rect` getrennt).
        let bar_cy = 0.615;
        let bar_hw = 0.44;
        let bar_hh = 0.018;
        let bar_r = bar_hh;

        let bx0 = ((half_w + (-bar_hw - 0.045) * half_h) as i32).max(0) as usize;
        let by0 = ((half_h + (bar_cy - bar_hh - 0.036) * half_h) as i32)
            .max(vy1 as i32 + 2)
            .max(0) as usize;
        let bx1 = ((half_w + (bar_hw + 0.045) * half_h) as i32 + 1)
            .min(width as i32)
            .max(bx0 as i32) as usize;
        let by1 = ((half_h + (bar_cy + bar_hh + 0.040) * half_h) as i32 + 1)
            .min(height as i32)
            .max(by0 as i32) as usize;

        let status_cap_h = (height / 54).max(9);
        let line_h = status_cap_h * 21 / 10;
        let text_top = ((half_h + (bar_cy + 0.068) * half_h) as usize)
            .max(by1 + 2)
            .min(height);
        let text_h = (line_h * 2 + status_cap_h + 6).min(height.saturating_sub(text_top));
        let text_w = width;
        let text_x = 0;

        let aspect = half_w / half_h.max(1.0);

        // Harte Schutz-Zone um den gesamten `ϜerrumΩΣ`-Block (+14 px Puffer).
        let guard_pad = 14usize;
        let guard_y0 = ty0.saturating_sub(guard_pad);
        let guard_y1 = (vy1 + guard_pad).min(height);
        let hero_guard = Rect {
            x: 0,
            y: guard_y0,
            w: width,
            h: guard_y1.saturating_sub(guard_y0),
        };

        // Die 4 markanten Haupt-Swirl-Kurven für fließende Energie-Pulse.
        let swirl_curves = [
            SwirlCurveAnim {
                p0: (-aspect - 0.18, 1.06),
                p1: (-aspect * 0.50, 0.22),
                p2: (aspect * 0.48, 0.20),
                p3: (aspect * 0.86, -1.06),
            },
            SwirlCurveAnim {
                p0: (-aspect * 1.02, 1.10),
                p1: (-aspect * 0.78, 0.20),
                p2: (-aspect * 0.14, 0.06),
                p3: (aspect * 0.28, -0.02),
            },
            SwirlCurveAnim {
                p0: (aspect * 0.06, -0.02),
                p1: (aspect * 0.68, -0.18),
                p2: (aspect * 0.84, -0.58),
                p3: (aspect + 0.14, -1.02),
            },
            SwirlCurveAnim {
                p0: (aspect * 0.28, -0.08),
                p1: (aspect * 0.72, -0.34),
                p2: (aspect * 0.94, -0.72),
                p3: (aspect * 1.15, -0.68),
            },
        ];

        Self {
            backbuffer,
            hero_scratch,
            logo_gear,
            logo_crab,
            logo_sprite_w,
            logo_sprite_h,
            logo_origin_x,
            logo_origin_y,
            logo_union_rect,
            logo_alpha: 0,
            width,
            height,
            format,
            masks,
            hero_rect,
            hero_guard,
            bar_rect: Rect {
                x: bx0,
                y: by0,
                w: bx1 - bx0,
                h: by1 - by0,
            },
            text_rect: Rect {
                x: text_x,
                y: text_top,
                w: text_w,
                h: text_h,
            },
            bar_cx: 0.0,
            bar_cy,
            bar_hw,
            bar_hh,
            bar_r,
            version_buf,
            version_len,
            last_line1: [0u8; 80],
            last_line1_len: 0,
            last_line2: [0u8; 80],
            last_line2_len: 0,
            status_drawn: false,
            title_rect,
            sub_ver_rect,
            title_glow_cache: None,
            title_static_cache: None,
            greek_phase_cache: None,
            greek_phase_key: None,
            greek_cache_spans: [(0, 0); 3],
            greek_cache_y: (0, 0),
            last_bar_key: None,
            swirl_curves,
            last_hero_phase: None,
            last_logo_offsets: None,
            tick_count: 0,
            tick_total_cycles: 0,
            tick_max_cycles: 0,
        }
    }

    /// Erzeugt den `#[repr(C)]` Shared State (`BootAnimState`) für die spätere
    /// nahtlose Übergabe über `ExitBootServices()` hinweg.
    pub fn initial_anim_state(
        &self,
        boot_start_tsc: u64,
        tsc_hz: u64,
        expected_duration_ms: u64,
    ) -> BootAnimState {
        BootAnimState {
            backbuffer_addr: self.backbuffer.as_ptr() as u64,
            backbuffer_bytes: core::mem::size_of_val(self.backbuffer) as u64,
            scratch_addr: self.hero_scratch.as_ptr() as u64,
            scratch_bytes: core::mem::size_of_val(self.hero_scratch) as u64,
            logo_gear_addr: self.logo_gear.as_ptr() as u64,
            logo_crab_addr: self.logo_crab.as_ptr() as u64,
            logo_sprite_w: self.logo_sprite_w as u32,
            logo_sprite_h: self.logo_sprite_h as u32,
            boot_start_tsc,
            tsc_hz,
            expected_duration_ms,
            last_t: -1.0,
            progress: 0.0,
            active: true,
            _pad: [0; 7],
        }
    }

    /// Rekonstruiert den Renderer allein aus `BootAnimState` und `FramebufferInfo`
    /// (exakt das Muster, das der Kernel nach `ExitBootServices()` verwendet).
    ///
    /// # Safety
    /// `state.backbuffer_addr`, `state.scratch_addr`, `state.logo_gear_addr` und
    /// `state.logo_crab_addr` müssen auf gültige, exklusiv nutzbare RAM-Bereiche zeigen.
    pub unsafe fn from_shared_state(
        state: &BootAnimState,
        fb: &FramebufferInfo,
        version: &str,
    ) -> Option<Self> {
        if !state.active
            || state.backbuffer_addr == 0
            || state.scratch_addr == 0
            || state.logo_gear_addr == 0
            || state.logo_crab_addr == 0
        {
            return None;
        }
        let fb_w = fb.width as usize;
        let fb_h = fb.height as usize;
        let pixels = fb_w.checked_mul(fb_h)?;
        if state.backbuffer_bytes < (pixels.checked_mul(4)? as u64) {
            return None;
        }
        let scratch_min = Self::hero_scratch_pixels(fb_w, fb_h);
        if state.scratch_bytes < (scratch_min.checked_mul(4)? as u64) {
            return None;
        }
        let (lw, lh, lpx) = Self::logo_sprite_dims(fb_h);
        if state.logo_sprite_w as usize != lw || state.logo_sprite_h as usize != lh {
            return None;
        }
        let backbuffer =
            unsafe { core::slice::from_raw_parts_mut(state.backbuffer_addr as *mut u32, pixels) };
        let hero_scratch =
            unsafe { core::slice::from_raw_parts_mut(state.scratch_addr as *mut u32, scratch_min) };
        let logo_gear =
            unsafe { core::slice::from_raw_parts_mut(state.logo_gear_addr as *mut u32, lpx) };
        let logo_crab =
            unsafe { core::slice::from_raw_parts_mut(state.logo_crab_addr as *mut u32, lpx) };
        let masks = ColorMasks {
            red: fb.red_mask,
            green: fb.green_mask,
            blue: fb.blue_mask,
        };
        let mut r = Self::new_layout(
            backbuffer,
            hero_scratch,
            logo_gear,
            logo_crab,
            fb_w,
            fb_h,
            fb.format,
            masks,
            version,
        );
        r.logo_alpha = 255;
        Some(r)
    }

    /// Deterministische Position und Helligkeit des `i`-ten Funkens zum Zeitpunkt `t` (Sekunden).
    fn spark_sample(&self, i: usize, t: f32) -> Option<SparkSample> {
        let half_w = self.width as f32 * 0.5;
        let half_h = self.height as f32 * 0.5;
        let aspect = half_w / half_h.max(1.0);
        let right_cluster = i % 2 == 0;

        let u_base = if right_cluster {
            aspect * (0.22 + spark_seed_f32(i, 1) * 0.74)
        } else {
            -aspect * (0.22 + spark_seed_f32(i, 1) * 0.74)
        };
        let v_span = if right_cluster { 1.02 } else { 1.00 };
        let v_start = if right_cluster { 0.06 } else { 0.92 };
        let v_speed = 0.055 + spark_seed_f32(i, 2) * 0.11;
        let u_speed =
            (0.012 + spark_seed_f32(i, 3) * 0.032) * if right_cluster { 1.0 } else { -0.55 };
        let phase = spark_seed_f32(i, 4) * TAU;
        let warm = 0.20 + spark_seed_f32(i, 5) * 0.80;
        let life_seed = spark_seed_f32(i, 6);

        let cycle = wrap_unit(life_seed + t * v_speed);
        let su = u_base + u_speed * (cycle - 0.5) * 4.0 + sin_f(t * 1.45 + phase) * 0.014;
        let sv = v_start - cycle * v_span + cos_f(t * 1.05 + phase * 1.3) * 0.010;
        if sv < -0.96 || abs_f(su) > aspect * 0.98 {
            return None;
        }

        let radius_px = if i % 4 == 0 {
            (self.height / 230).max(2) as i32
        } else {
            (self.height / 350).max(1) as i32
        };
        let rad = radius_px + 2;
        let px = (half_w + su * half_h) as i32;
        let py = (half_h + sv * half_h) as i32;
        let x0 = (px - rad).max(0) as usize;
        let y0 = (py - rad).max(0) as usize;
        let x1 = (px + rad + 1).min(self.width as i32).max(x0 as i32) as usize;
        let y1 = (py + rad + 1).min(self.height as i32).max(y0 as i32) as usize;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let rect = Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };
        if rect.overlaps(&self.hero_guard)
            || rect.overlaps(&self.logo_union_rect)
            || rect.overlaps(&self.bar_rect)
            || rect.overlaps(&self.text_rect)
        {
            return None;
        }
        let twinkle = 0.45 + 0.55 * sin_f(t * 4.2 + phase);
        Some(SparkSample {
            rect,
            px,
            py,
            rad,
            twinkle,
            warm,
        })
    }

    /// Deterministische Position eines Energie-Pulses entlang einer Swirl-Kurve zum Zeitpunkt `t`.
    fn pulse_sample(&self, ci: usize, pi: usize, tail: usize, t: f32) -> Option<PulseSample> {
        let half_w = self.width as f32 * 0.5;
        let half_h = self.height as f32 * 0.5;
        let curve = self.swirl_curves[ci];
        let speed = 0.21 + (ci as f32) * 0.04;
        let base_t = wrap_unit(t * speed + pi as f32 * 0.5 + ci as f32 * 0.17);
        let tt = base_t - tail as f32 * 0.022;
        if tt <= 0.02 || tt >= 0.98 {
            return None;
        }
        let (u, v) = eval_cubic(&curve, tt);
        let px = (half_w + u * half_h) as i32;
        let py = (half_h + v * half_h) as i32;
        let rad = ((self.height / 130).max(5) as i32) - tail as i32;
        let x0 = (px - rad).max(0) as usize;
        let y0 = (py - rad).max(0) as usize;
        let x1 = (px + rad + 1).min(self.width as i32).max(x0 as i32) as usize;
        let y1 = (py + rad + 1).min(self.height as i32).max(y0 as i32) as usize;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let rect = Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };
        if rect.overlaps(&self.hero_guard)
            || rect.overlaps(&self.logo_union_rect)
            || rect.overlaps(&self.bar_rect)
            || rect.overlaps(&self.text_rect)
        {
            return None;
        }
        let env = sin_f(tt * PI) * (1.0 - tail as f32 * 0.28) * 0.55;
        Some(PulseSample {
            rect,
            px,
            py,
            rad,
            env,
        })
    }

    /// Kopiert den kompletten statischen Backbuffer einmalig in den GOP-Framebuffer.
    ///
    /// # Safety
    /// `fb_ptr` muss auf einen gültigen, beschreibbaren Framebuffer mit mindestens
    /// `height * stride` `u32`-Pixeln zeigen.
    pub unsafe fn present_full(&self, fb_ptr: *mut u32, stride: usize) {
        if fb_ptr.is_null() || stride < self.width {
            return;
        }
        if stride == self.width {
            let count = self.width.saturating_mul(self.height);
            // SAFETY: Backbuffer hat `count` Einträge, Aufrufer garantiert gültigen Framebuffer.
            unsafe {
                core::ptr::copy_nonoverlapping(self.backbuffer.as_ptr(), fb_ptr, count);
            }
        } else {
            for y in 0..self.height {
                // SAFETY: Zeile liegt innerhalb `0..self.height` und `stride >= width`.
                unsafe {
                    let src = self.backbuffer.as_ptr().add(y * self.width);
                    let dst = fb_ptr.add(y * stride);
                    core::ptr::copy_nonoverlapping(src, dst, self.width);
                }
            }
        }
    }

    /// Aktualisiert die dynamische Bootscreen-Animation über den gemeinsamen `RDTSC`-Zeitstempel.
    ///
    /// Nutzt den `last_t`-Trick: Alle vorherigen Funken- und Swirl-Pulse-Rechtecke werden
    /// exakt aus `state.last_t` neu berechnet und ausschließlich aus dem RAM-`backbuffer`
    /// restauriert (niemals VRAM-Read!). Danach werden die neuen Positionen für `t_now`
    /// gezeichnet und `state.last_t = t_now` gespeichert.
    ///
    /// # Safety
    /// `fb_ptr` muss auf einen gültigen, beschreibbaren Framebuffer mit mindestens
    /// `height * stride` `u32`-Pixeln zeigen.
    pub unsafe fn tick(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        state: &mut BootAnimState,
        now_tsc: u64,
        line1: &str,
        line2: &str,
    ) {
        if !state.active || fb_ptr.is_null() || stride < self.width {
            return;
        }
        let t_now = state.elapsed_s(now_tsc);
        // 1. Frame-Pacing (~60 FPS).
        if state.has_prev_frame() && (t_now - state.last_t) < MIN_FRAME_DT_S {
            return;
        }
        let p = clamp01(state.progress);
        #[cfg(target_arch = "x86_64")]
        let tick_t0 = unsafe { core::arch::x86_64::_rdtsc() };
        #[cfg(target_arch = "x86")]
        let tick_t0 = unsafe { core::arch::x86::_rdtsc() };
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        let tick_t0 = 0u64;

        // 2. Alte Rechtecke aus `state.last_t` deterministisch rekonstruieren und restaurieren.
        if state.has_prev_frame() {
            let t_prev = state.last_t;
            for i in 0..36usize {
                if let Some(sp) = self.spark_sample(i, t_prev) {
                    unsafe { self.restore_rect(fb_ptr, stride, sp.rect) };
                }
            }
            for ci in 0..self.swirl_curves.len() {
                for pi in 0..2usize {
                    for tail in 0..3usize {
                        if let Some(ps) = self.pulse_sample(ci, pi, tail, t_prev) {
                            unsafe { self.restore_rect(fb_ptr, stride, ps.rect) };
                        }
                    }
                }
            }
        }

        // 3a. Neue Swirl-Energie-Pulse für `t_now` über RAM-Patch-Bursts zeichnen (0 Einzelpixel-VRAM-Writes).
        let pulse_col = Rgb::new(1.0, 0.68, 0.28);
        let mut patch_buf = [0u32; 48 * 48];
        for ci in 0..self.swirl_curves.len() {
            for pi in 0..2usize {
                for tail in 0..3usize {
                    let Some(ps) = self.pulse_sample(ci, pi, tail, t_now) else {
                        continue;
                    };
                    unsafe {
                        self.draw_glow_patch_nt(
                            fb_ptr,
                            stride,
                            &mut patch_buf,
                            ps.rect,
                            ps.px,
                            ps.py,
                            ps.rad,
                            pulse_col,
                            ps.env,
                        );
                    }
                }
            }
        }

        // 3b. Neue Funken für `t_now` über RAM-Patch-Bursts zeichnen.
        for i in 0..36usize {
            let Some(sp) = self.spark_sample(i, t_now) else {
                continue;
            };
            let col = Rgb::new(1.0, 0.45 + sp.warm * 0.45, 0.12 + sp.warm * 0.48);
            unsafe {
                self.draw_glow_patch_nt(
                    fb_ptr,
                    stride,
                    &mut patch_buf,
                    sp.rect,
                    sp.px,
                    sp.py,
                    sp.rad,
                    col,
                    sp.twinkle * 0.78,
                );
            }
        }

        // 3c. Endloser 2-Ebenen-Parallax-Effekt des Rost-Logos (Zahnrad hinten, Krabbe vorne).
        let logo_offsets = logo_parallax_offsets(self.height, t_now);
        let logo_moved = self.last_logo_offsets != Some(logo_offsets);
        if logo_moved {
            self.last_logo_offsets = Some(logo_offsets);
            unsafe { self.blit_logo_upper(fb_ptr, stride, logo_offsets, None) };
        }

        // 4. `Ϝ`, `Ω`, `Σ` über gemeinsame `RDTSC`-Phase synchron & dezent animieren.
        //    Im Live-Loop wird nur Zone 3 (`title_rect`) aktualisiert — Zone 4 (Subtitel & Version)
        //    bleibt unangetastet im Framebuffer!
        let hero_phase = (t_now * HERO_PHASE_HZ) as u32;
        if logo_moved || self.last_hero_phase != Some(hero_phase) {
            self.last_hero_phase = Some(hero_phase);
            unsafe { self.draw_animated_title_zone(fb_ptr, stride, hero_phase, logo_offsets) };
        }

        // 5. Ladebalken-Zone nur bei echter Änderung (Fortschritt oder Schimmer-Schritt) aktualisieren.
        let bar_p_key = (p * 1000.0) as u32;
        let shimmer_key = ((t_now * 2.0 * 0.14) % 1.0 * 64.0) as i32;
        let bar_key = (bar_p_key, shimmer_key);
        if self.last_bar_key != Some(bar_key) {
            self.last_bar_key = Some(bar_key);
            unsafe { self.draw_progress_bar(fb_ptr, stride, p, t_now * 2.0) };
        }

        // 6. Status-Textzeilen nur bei tatsächlicher Änderung neu zeichnen.
        let b1 = line1.as_bytes();
        let b2 = line2.as_bytes();
        let n1 = b1.len().min(self.last_line1.len());
        let n2 = b2.len().min(self.last_line2.len());
        let changed = !self.status_drawn
            || n1 != self.last_line1_len
            || n2 != self.last_line2_len
            || self.last_line1[..n1] != b1[..n1]
            || self.last_line2[..n2] != b2[..n2];
        if changed {
            self.last_line1[..n1].copy_from_slice(&b1[..n1]);
            self.last_line1_len = n1;
            self.last_line2[..n2].copy_from_slice(&b2[..n2]);
            self.last_line2_len = n2;
            self.status_drawn = true;
            unsafe { self.draw_status_text_cached(fb_ptr, stride, line1, line2) };
        }

        // 7. Write-Combining-Stores sichtbar abschließen & Shared State fortschreiben.
        flush_wc();
        #[cfg(target_arch = "x86_64")]
        let tick_dt = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(tick_t0);
        #[cfg(target_arch = "x86")]
        let tick_dt = unsafe { core::arch::x86::_rdtsc() }.wrapping_sub(tick_t0);
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        let tick_dt = 0u64;
        self.tick_count = self.tick_count.saturating_add(1);
        self.tick_total_cycles = self.tick_total_cycles.saturating_add(tick_dt);
        if tick_dt > self.tick_max_cycles {
            self.tick_max_cycles = tick_dt;
        }
        state.last_t = t_now;
    }

    /// Aktualisiert Funken & Swirl-Pulse und blendet gleichzeitig den gesamten
    /// Vordergrund (zentrales Logo, `ϜerrumΩΣ`, Subtitel/Version, Ladebalken und
    /// Statuszeilen) mit `fg_alpha` (`255` = voll sichtbar, `0` = ausgeblendet)
    /// sanft gegen den RAM-Backbuffer aus.
    ///
    /// # Safety
    /// `fb_ptr` muss auf einen gültigen, beschreibbaren Framebuffer mit mindestens
    /// `height * stride` `u32`-Pixeln zeigen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn tick_fade_out(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        state: &mut BootAnimState,
        now_tsc: u64,
        fg_alpha: u8,
        line1: &str,
        line2: &str,
    ) {
        if !state.active || fb_ptr.is_null() || stride < self.width {
            return;
        }
        let t_now = state.elapsed_s(now_tsc);
        if state.has_prev_frame() && (t_now - state.last_t) < MIN_FRAME_DT_S {
            return;
        }

        // 1. Hintergrund-Funken & Swirl-Pulse unverändert weiterlaufen lassen.
        unsafe { self.step_ambient_particles(fb_ptr, stride, state, t_now) };

        // 2. Vordergrund-Ebenen per Alpha gegen den RAM-Backbuffer ausblenden.
        let alpha = fg_alpha as u32;
        let logo_offsets = logo_parallax_offsets(self.height, t_now);
        let hero_phase = (t_now * HERO_PHASE_HZ) as u32;
        self.logo_alpha = alpha;
        if alpha == 0 {
            unsafe {
                self.restore_rect(fb_ptr, stride, self.logo_union_rect);
                self.restore_rect(fb_ptr, stride, self.hero_rect);
                self.restore_rect(fb_ptr, stride, self.bar_rect);
                self.restore_rect(fb_ptr, stride, self.text_rect);
            }
            self.status_drawn = false;
        } else {
            unsafe {
                self.blit_logo_upper(fb_ptr, stride, logo_offsets, None);
                self.draw_hero_foreground_fade(fb_ptr, stride, hero_phase, logo_offsets, alpha);
                self.draw_status_text_fade(fb_ptr, stride, line1, line2, alpha);
                if alpha <= 16 {
                    self.restore_rect(fb_ptr, stride, self.bar_rect);
                } else {
                    self.draw_progress_bar(fb_ptr, stride, 1.0, t_now * 2.0);
                    self.fade_rect_over_backbuffer(fb_ptr, stride, self.bar_rect, alpha);
                }
            }
        }

        flush_wc();
        state.last_t = t_now;
    }

    /// Reiner Hintergrund-Modus nach dem Ausblenden des Vordergrunds:
    /// Stellt alle Vordergrund-Zonen einmalig aus dem Backbuffer her und animiert
    /// anschließend nur noch die Funken und Energie-Swirls endlos weiter.
    ///
    /// # Safety
    /// `fb_ptr` muss auf einen gültigen, beschreibbaren Framebuffer mit mindestens
    /// `height * stride` `u32`-Pixeln zeigen.
    pub unsafe fn tick_background_only(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        state: &mut BootAnimState,
        now_tsc: u64,
    ) {
        if !state.active || fb_ptr.is_null() || stride < self.width {
            return;
        }
        let t_now = state.elapsed_s(now_tsc);
        if state.has_prev_frame() && (t_now - state.last_t) < MIN_FRAME_DT_S {
            return;
        }

        if self.logo_alpha != 0 || self.status_drawn {
            self.logo_alpha = 0;
            self.status_drawn = false;
            unsafe {
                self.restore_rect(fb_ptr, stride, self.logo_union_rect);
                self.restore_rect(fb_ptr, stride, self.hero_rect);
                self.restore_rect(fb_ptr, stride, self.bar_rect);
                self.restore_rect(fb_ptr, stride, self.text_rect);
            }
        }

        unsafe { self.step_ambient_particles(fb_ptr, stride, state, t_now) };
        flush_wc();
        state.last_t = t_now;
    }

    /// Aktualisiert die Hintergrund-Funken/Swirls **ausschließlich außerhalb** des
    /// angegebenen Rechtecks `(ex, ey, ew, eh)`, sodass ein darüberliegendes Fenster
    /// (`SpriteOverlay`) zu 0 Pixeln überschrieben wird und absolut flackerfrei bleibt.
    ///
    /// # Safety
    /// `fb_ptr` muss auf einen gültigen, beschreibbaren Framebuffer mit mindestens
    /// `height * stride` `u32`-Pixeln zeigen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn tick_background_outside_rect(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        state: &mut BootAnimState,
        now_tsc: u64,
        ex: usize,
        ey: usize,
        ew: usize,
        eh: usize,
    ) {
        if !state.active || fb_ptr.is_null() || stride < self.width {
            return;
        }
        let t_now = state.elapsed_s(now_tsc);
        if state.has_prev_frame() && (t_now - state.last_t) < MIN_FRAME_DT_S {
            return;
        }

        if self.logo_alpha != 0 || self.status_drawn {
            self.logo_alpha = 0;
            self.status_drawn = false;
            unsafe {
                self.restore_rect(fb_ptr, stride, self.logo_union_rect);
                self.restore_rect(fb_ptr, stride, self.hero_rect);
                self.restore_rect(fb_ptr, stride, self.bar_rect);
                self.restore_rect(fb_ptr, stride, self.text_rect);
            }
        }

        let overlaps = |r: Rect| -> bool {
            r.w > 0 && r.h > 0 && r.x < ex + ew && r.x + r.w > ex && r.y < ey + eh && r.y + r.h > ey
        };

        if state.has_prev_frame() {
            let t_prev = state.last_t;
            for i in 0..36usize {
                if let Some(sp) = self.spark_sample(i, t_prev) {
                    if !overlaps(sp.rect) {
                        unsafe { self.restore_rect(fb_ptr, stride, sp.rect) };
                    }
                }
            }
            for ci in 0..self.swirl_curves.len() {
                for pi in 0..2usize {
                    for tail in 0..3usize {
                        if let Some(ps) = self.pulse_sample(ci, pi, tail, t_prev) {
                            if !overlaps(ps.rect) {
                                unsafe { self.restore_rect(fb_ptr, stride, ps.rect) };
                            }
                        }
                    }
                }
            }
        }

        let pulse_col = Rgb::new(1.0, 0.68, 0.28);
        let mut patch_buf = [0u32; 48 * 48];
        for ci in 0..self.swirl_curves.len() {
            for pi in 0..2usize {
                for tail in 0..3usize {
                    let Some(ps) = self.pulse_sample(ci, pi, tail, t_now) else {
                        continue;
                    };
                    if overlaps(ps.rect) {
                        continue;
                    }
                    unsafe {
                        self.draw_glow_patch_nt(
                            fb_ptr,
                            stride,
                            &mut patch_buf,
                            ps.rect,
                            ps.px,
                            ps.py,
                            ps.rad,
                            pulse_col,
                            ps.env,
                        );
                    }
                }
            }
        }
        for i in 0..36usize {
            let Some(sp) = self.spark_sample(i, t_now) else {
                continue;
            };
            if overlaps(sp.rect) {
                continue;
            }
            let col = Rgb::new(1.0, 0.45 + sp.warm * 0.45, 0.12 + sp.warm * 0.48);
            unsafe {
                self.draw_glow_patch_nt(
                    fb_ptr,
                    stride,
                    &mut patch_buf,
                    sp.rect,
                    sp.px,
                    sp.py,
                    sp.rad,
                    col,
                    sp.twinkle * 0.78,
                );
            }
        }

        flush_wc();
        state.last_t = t_now;
    }

    /// Aktualisiert alle Funken und Swirl-Pulse **hinter** einem durchscheinenden
    /// `SpriteOverlay`-Panel (`16–22 %` Rauchglas-Durchscheinen) in einem einzigen
    /// RAM-Patch-Durchlauf (**0 VRAM-Reads, 0 Doppel-Löschen des Panels**).
    ///
    /// # Safety
    /// `fb_ptr` muss auf einen gültigen, beschreibbaren Framebuffer mit mindestens
    /// `height * stride` `u32`-Pixeln zeigen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn tick_background_through_sprite(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        state: &mut BootAnimState,
        now_tsc: u64,
        panel_x: usize,
        panel_y: usize,
        panel_w: usize,
        panel_h: usize,
        sprite_buf: &[u32],
        sprite_stride_px: usize,
        color_key_rgb: u32,
        glass_translucency: f32,
    ) {
        if !state.active || fb_ptr.is_null() || stride < self.width {
            return;
        }
        let t_now = state.elapsed_s(now_tsc);
        if state.has_prev_frame() && (t_now - state.last_t) < MIN_FRAME_DT_S {
            return;
        }

        let key = color_key_rgb & 0x00FF_FFFF;
        let sample_base = |x: usize, y: usize| -> (u32, bool) {
            if x >= panel_x && x < panel_x + panel_w && y >= panel_y && y < panel_y + panel_h {
                let sidx = (y - panel_y) * sprite_stride_px + (x - panel_x);
                if sidx < sprite_buf.len() {
                    let sp = sprite_buf[sidx] & 0x00FF_FFFF;
                    if sp != key {
                        let px = pack_pixel(
                            ((sp >> 16) & 0xFF) as u8,
                            ((sp >> 8) & 0xFF) as u8,
                            (sp & 0xFF) as u8,
                            self.format,
                            self.masks,
                        );
                        return (px, true);
                    }
                }
            }
            (self.backbuffer[y * self.width + x], false)
        };

        let mut patch_buf = [0u32; 48 * 48];
        let restore_sprite_rect = |r: Rect, patch: &mut [u32; 48 * 48]| {
            if r.w == 0 || r.h == 0 || r.w > 48 || r.h > 48 {
                return;
            }
            for row in 0..r.h {
                let y = r.y + row;
                let dst_row = row * r.w;
                for col_i in 0..r.w {
                    let x = r.x + col_i;
                    patch[dst_row + col_i] = sample_base(x, y).0;
                }
                unsafe {
                    let dst = fb_ptr.add(y * stride + r.x);
                    blit_span_nt(dst, patch.as_ptr().add(dst_row), r.w);
                }
            }
        };

        if state.has_prev_frame() {
            let t_prev = state.last_t;
            for i in 0..36usize {
                if let Some(sp) = self.spark_sample(i, t_prev) {
                    restore_sprite_rect(sp.rect, &mut patch_buf);
                }
            }
            for ci in 0..self.swirl_curves.len() {
                for pi in 0..2usize {
                    for tail in 0..3usize {
                        if let Some(ps) = self.pulse_sample(ci, pi, tail, t_prev) {
                            restore_sprite_rect(ps.rect, &mut patch_buf);
                        }
                    }
                }
            }
        }

        let draw_sprite_glow = |r: Rect,
                                cx: i32,
                                cy: i32,
                                rad: i32,
                                color: Rgb,
                                intensity: f32,
                                patch: &mut [u32; 48 * 48]| {
            if r.w == 0 || r.h == 0 || r.w > 48 || r.h > 48 {
                return;
            }
            let inv_r2 = 1.0 / (rad as f32 * rad as f32).max(1.0);
            for row in 0..r.h {
                let y = r.y + row;
                let dy = (y as i32 - cy) as f32;
                let dst_row = row * r.w;
                for col_i in 0..r.w {
                    let x = r.x + col_i;
                    let dx = (x as i32 - cx) as f32;
                    let d2 = (dx * dx + dy * dy) * inv_r2;
                    let (base_px, in_glass) = sample_base(x, y);
                    patch[dst_row + col_i] = if d2 < 1.0 {
                        let scale = if in_glass { glass_translucency } else { 1.0 };
                        let glow = (1.0 - d2) * (1.0 - d2) * intensity * scale;
                        let add_px = pack_pixel(
                            f32_to_u8(color.r * glow),
                            f32_to_u8(color.g * glow),
                            f32_to_u8(color.b * glow),
                            self.format,
                            self.masks,
                        );
                        add_glow_pixel_swar(base_px, add_px)
                    } else {
                        base_px
                    };
                }
                unsafe {
                    let dst = fb_ptr.add(y * stride + r.x);
                    blit_span_nt(dst, patch.as_ptr().add(dst_row), r.w);
                }
            }
        };

        let pulse_col = Rgb::new(1.0, 0.68, 0.28);
        for ci in 0..self.swirl_curves.len() {
            for pi in 0..2usize {
                for tail in 0..3usize {
                    let Some(ps) = self.pulse_sample(ci, pi, tail, t_now) else {
                        continue;
                    };
                    draw_sprite_glow(
                        ps.rect,
                        ps.px,
                        ps.py,
                        ps.rad,
                        pulse_col,
                        ps.env,
                        &mut patch_buf,
                    );
                }
            }
        }
        for i in 0..36usize {
            let Some(sp) = self.spark_sample(i, t_now) else {
                continue;
            };
            let col = Rgb::new(1.0, 0.45 + sp.warm * 0.45, 0.12 + sp.warm * 0.48);
            draw_sprite_glow(
                sp.rect,
                sp.px,
                sp.py,
                sp.rad,
                col,
                sp.twinkle * 0.78,
                &mut patch_buf,
            );
        }

        flush_wc();
        state.last_t = t_now;
    }

    /// Einmaliges Entfernen der ausgeblendeten Bootscreen-Elemente (Logo, Titel, Balken, Text).
    ///
    /// # Safety
    /// `fb_ptr` muss auf einen gültigen, beschreibbaren Framebuffer zeigen.
    pub unsafe fn clear_foreground_once(&mut self, fb_ptr: *mut u32, stride: usize) {
        if self.logo_alpha != 0 || self.status_drawn {
            self.logo_alpha = 0;
            self.status_drawn = false;
            unsafe {
                self.restore_rect(fb_ptr, stride, self.logo_union_rect);
                self.restore_rect(fb_ptr, stride, self.hero_rect);
                self.restore_rect(fb_ptr, stride, self.bar_rect);
                self.restore_rect(fb_ptr, stride, self.text_rect);
            }
            flush_wc();
        }
    }

    /// Restauriert und zeichnet alle deterministischen Funken und Swirl-Pulse.
    unsafe fn step_ambient_particles(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        state: &BootAnimState,
        t_now: f32,
    ) {
        if state.has_prev_frame() {
            let t_prev = state.last_t;
            for i in 0..36usize {
                if let Some(sp) = self.spark_sample(i, t_prev) {
                    unsafe { self.restore_rect(fb_ptr, stride, sp.rect) };
                }
            }
            for ci in 0..self.swirl_curves.len() {
                for pi in 0..2usize {
                    for tail in 0..3usize {
                        if let Some(ps) = self.pulse_sample(ci, pi, tail, t_prev) {
                            unsafe { self.restore_rect(fb_ptr, stride, ps.rect) };
                        }
                    }
                }
            }
        }

        let pulse_col = Rgb::new(1.0, 0.68, 0.28);
        let mut patch_buf = [0u32; 48 * 48];
        for ci in 0..self.swirl_curves.len() {
            for pi in 0..2usize {
                for tail in 0..3usize {
                    let Some(ps) = self.pulse_sample(ci, pi, tail, t_now) else {
                        continue;
                    };
                    unsafe {
                        self.draw_glow_patch_nt(
                            fb_ptr,
                            stride,
                            &mut patch_buf,
                            ps.rect,
                            ps.px,
                            ps.py,
                            ps.rad,
                            pulse_col,
                            ps.env,
                        );
                    }
                }
            }
        }
        for i in 0..36usize {
            let Some(sp) = self.spark_sample(i, t_now) else {
                continue;
            };
            let col = Rgb::new(1.0, 0.45 + sp.warm * 0.45, 0.12 + sp.warm * 0.48);
            unsafe {
                self.draw_glow_patch_nt(
                    fb_ptr,
                    stride,
                    &mut patch_buf,
                    sp.rect,
                    sp.px,
                    sp.py,
                    sp.rad,
                    col,
                    sp.twinkle * 0.78,
                );
            }
        }
    }

    /// Rendert `hero_rect` (Logo-Überlapp + `ϜerrumΩΣ` + Subtitel/Version) in den
    /// `hero_scratch` und blendet ihn per `fg_alpha` gegen den sauberen RAM-Backbuffer.
    unsafe fn draw_hero_foreground_fade(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        style_phase: u32,
        logo_offsets: (i32, i32, i32, i32),
        fg_alpha: u32,
    ) {
        let hr = self.hero_rect;
        let band_px = hr.w.saturating_mul(hr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        let src_start = hr.y * self.width;
        self.hero_scratch[..band_px]
            .copy_from_slice(&self.backbuffer[src_start..src_start + band_px]);
        unsafe { self.compose_hero_into_scratch(style_phase, logo_offsets) };
        if fg_alpha < 255 {
            for i in 0..band_px {
                self.hero_scratch[i] = blend_two_packed(
                    self.backbuffer[src_start + i],
                    self.hero_scratch[i],
                    fg_alpha,
                    self.format,
                    self.masks,
                );
            }
        }
        unsafe { self.blit_hero_scratch(fb_ptr, stride) };
    }

    /// Überblendet `text_rect` (Statuszeilen) per `fg_alpha` gegen den RAM-Backbuffer.
    unsafe fn draw_status_text_fade(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        line1: &str,
        line2: &str,
        fg_alpha: u32,
    ) {
        let tr = self.text_rect;
        let band_px = tr.w.saturating_mul(tr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        let src_start = tr.y * self.width;
        self.hero_scratch[..band_px]
            .copy_from_slice(&self.backbuffer[src_start..src_start + band_px]);
        unsafe { self.compose_and_blit_status(fb_ptr, stride, line1, line2) };
        if fg_alpha < 255 {
            for i in 0..band_px {
                self.hero_scratch[i] = blend_two_packed(
                    self.backbuffer[src_start + i],
                    self.hero_scratch[i],
                    fg_alpha,
                    self.format,
                    self.masks,
                );
            }
            if stride == tr.w && tr.x == 0 {
                unsafe {
                    blit_span_nt(
                        fb_ptr.add(tr.y * stride),
                        self.hero_scratch.as_ptr(),
                        band_px,
                    );
                }
            } else {
                for row in 0..tr.h {
                    unsafe {
                        blit_span_nt(
                            fb_ptr.add((tr.y + row) * stride + tr.x),
                            self.hero_scratch.as_ptr().add(row * tr.w),
                            tr.w,
                        );
                    }
                }
            }
        }
    }

    /// Dimmt ein rechteckiges Band nach dem Zeichnen per `fg_alpha` weich in den Backbuffer.
    unsafe fn fade_rect_over_backbuffer(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        r: Rect,
        fg_alpha: u32,
    ) {
        if r.w == 0 || r.h == 0 || self.hero_scratch.len() < r.w {
            return;
        }
        for row in 0..r.h {
            let y = r.y + row;
            let bb_row = y * self.width + r.x;
            let alpha_inv = 255u32.saturating_sub(fg_alpha);
            for col in 0..r.w {
                let bg = self.backbuffer[bb_row + col];
                // Lineare Gewichtung des dunklen Backbuffer-Hintergrunds für weiches Verschwinden.
                let px = blend_two_packed(bg, bg, alpha_inv, self.format, self.masks);
                self.hero_scratch[col] = px;
            }
            if alpha_inv > 200 {
                unsafe {
                    blit_span_nt(
                        fb_ptr.add(y * stride + r.x),
                        self.hero_scratch.as_ptr(),
                        r.w,
                    );
                }
            }
        }
    }

    /// Rendert einen einzelnen Funken- oder Swirl-Puls über einen kompakten RAM-Patch
    /// mit reinem Integer-Glow (`add_glow_pixel_swar`) und streamt ihn zeilenweise
    /// per `blit_span_nt` ins VRAM (0 Einzelpixel-VRAM-Writes).
    #[allow(clippy::too_many_arguments)]
    #[inline]
    unsafe fn draw_glow_patch_nt(
        &self,
        fb_ptr: *mut u32,
        stride: usize,
        patch_buf: &mut [u32; 48 * 48],
        r: Rect,
        cx: i32,
        cy: i32,
        rad: i32,
        color: Rgb,
        intensity: f32,
    ) {
        if r.w == 0 || r.h == 0 {
            return;
        }
        let inv_r2 = 1.0 / (rad as f32 * rad as f32).max(1.0);
        let fits_patch = r.w <= 48 && r.h <= 48;
        if fits_patch {
            for row in 0..r.h {
                let y = r.y + row;
                let dy = (y as i32 - cy) as f32;
                let bb_row = y * self.width + r.x;
                let dst_row = row * r.w;
                for col_i in 0..r.w {
                    let x = r.x + col_i;
                    let dx = (x as i32 - cx) as f32;
                    let d2 = (dx * dx + dy * dy) * inv_r2;
                    let bb_px = self.backbuffer[bb_row + col_i];
                    patch_buf[dst_row + col_i] = if d2 < 1.0 {
                        let glow = (1.0 - d2) * (1.0 - d2) * intensity;
                        let add_px = pack_pixel(
                            f32_to_u8(color.r * glow),
                            f32_to_u8(color.g * glow),
                            f32_to_u8(color.b * glow),
                            self.format,
                            self.masks,
                        );
                        add_glow_pixel_swar(bb_px, add_px)
                    } else {
                        bb_px
                    };
                }
                unsafe {
                    blit_span_nt(
                        fb_ptr.add(y * stride + r.x),
                        patch_buf.as_ptr().add(dst_row),
                        r.w,
                    );
                }
            }
        } else {
            for row in 0..r.h {
                let y = r.y + row;
                let dy = (y as i32 - cy) as f32;
                let bb_row = y * self.width + r.x;
                let mut x_off = 0usize;
                while x_off < r.w {
                    let chunk = (r.w - x_off).min(patch_buf.len());
                    for col_i in 0..chunk {
                        let x = r.x + x_off + col_i;
                        let dx = (x as i32 - cx) as f32;
                        let d2 = (dx * dx + dy * dy) * inv_r2;
                        let bb_px = self.backbuffer[bb_row + x_off + col_i];
                        patch_buf[col_i] = if d2 < 1.0 {
                            let glow = (1.0 - d2) * (1.0 - d2) * intensity;
                            let add_px = pack_pixel(
                                f32_to_u8(color.r * glow),
                                f32_to_u8(color.g * glow),
                                f32_to_u8(color.b * glow),
                                self.format,
                                self.masks,
                            );
                            add_glow_pixel_swar(bb_px, add_px)
                        } else {
                            bb_px
                        };
                    }
                    unsafe {
                        blit_span_nt(
                            fb_ptr.add(y * stride + r.x + x_off),
                            patch_buf.as_ptr(),
                            chunk,
                        );
                    }
                    x_off += chunk;
                }
            }
        }
    }

    /// Rendert im Live-Loop ausschließlich **Zone 3** (`title_rect`: Logo-Überlapp + `ϜerrumΩΣ`)
    /// und lässt die statische Zone 4 (Subtitel + Versionsnummer) komplett unberührt.
    unsafe fn draw_animated_title_zone(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        style_phase: u32,
        logo_offsets: (i32, i32, i32, i32),
    ) {
        let tr = self.title_rect;
        let band_px = tr.w.saturating_mul(tr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        // Zeilenweise aus dem Backbuffer kopieren (unterstützt X-gecroppte Zone 3).
        if tr.x == 0 && tr.w == self.width {
            let src_start = tr.y * self.width;
            self.hero_scratch[..band_px]
                .copy_from_slice(&self.backbuffer[src_start..src_start + band_px]);
        } else {
            for row in 0..tr.h {
                let src_off = (tr.y + row) * self.width + tr.x;
                let dst_off = row * tr.w;
                self.hero_scratch[dst_off..dst_off + tr.w]
                    .copy_from_slice(&self.backbuffer[src_off..src_off + tr.w]);
            }
        }

        // Logo-Überlapp direkt hinter `ϜerrumΩΣ` einmischen.
        if self.logo_alpha > 0 {
            let lr = self.logo_union_rect;
            let oy0 = tr.y.max(lr.y);
            let oy1 = (tr.y + tr.h).min(lr.y + lr.h);
            let ox0 = tr.x.max(lr.x);
            let ox1 = (tr.x + tr.w).min(lr.x + lr.w);
            for y in oy0..oy1 {
                let row_off = (y - tr.y) * tr.w;
                for x in ox0..ox1 {
                    let idx = row_off + (x - tr.x);
                    let bg = self.hero_scratch[idx];
                    self.hero_scratch[idx] = self.composite_logo_at(bg, x, y, logo_offsets);
                }
            }
        }

        let half_h = self.height as f32 * 0.5;
        let w = self.width as i32;
        let title_cap_h = (self.height as i32 * 100) / 1000;
        let title_cy = (half_h + 0.205 * half_h) as i32 - tr.y as i32;
        let stroke_r_q4 = (title_cap_h * 16) / 15;
        let static_anim = TextAnim {
            morph_phase: 0,
            morph_amp_q4: 0,
            shimmer_x_px: 0,
            shimmer_half_w_px: (w / 6).max(80),
            shimmer_strength: 0,
            shimmer_color: [255, 248, 224],
            slant_q8: 0,
        };
        let scratch_ptr = self.hero_scratch.as_mut_ptr();

        // Schneller Pfad: statischer Glow (SSE2 `paddusb` bei BGR) + statische `errum`-Fills
        // aus dem Zone-3-Cache, danach werden `Ϝ`, `Ω`, `Σ` aus dem Phasen-Cache geblendet
        // (bzw. nur bei Wechsel von `style_phase & 31` einmalig ohne Glow neu gerastert).
        if let (Some(glow_cache), Some(static_cache)) = (
            self.title_glow_cache.as_deref(),
            self.title_static_cache.as_deref(),
        ) {
            if self.format == PixelFormat::Bgr {
                unsafe {
                    add_glow_row_sse2(scratch_ptr, glow_cache.as_ptr(), band_px);
                }
            } else {
                for i in 0..band_px {
                    let g = glow_cache[i];
                    if g != 0 {
                        self.hero_scratch[i] = add_packed_rgb(
                            self.hero_scratch[i],
                            [(g >> 16) as u8, (g >> 8) as u8, g as u8],
                            255,
                            self.format,
                            self.masks,
                        );
                    }
                }
            }
            for (dst_px, &f) in self.hero_scratch[..band_px]
                .iter_mut()
                .zip(static_cache[..band_px].iter())
            {
                if f != 0 {
                    *dst_px = blend_sprite_over(*dst_px, f, 255, self.format, self.masks);
                }
            }

            let total_w = measure_glyphs_px(TITLE_GREEK_GLYPHS, title_cap_h, 2);
            let start_x_q4 = ((tr.w as i32 - total_w) / 2) * 16;
            let cap_h_q4 = title_cap_h * 16;
            let top_y = title_cy - (title_cap_h * 6) / 14;
            let box_h_px = (title_cap_h * 16) / 14;
            let cache_phase = style_phase & 31;
            let bold_wave = sin_lut(cache_phase).max(0);
            let italic_wave = sin_lut(cache_phase.wrapping_add(10)).max(0);
            let greek_bold_r = stroke_r_q4 + (stroke_r_q4 * 8 * bold_wave) / (127 * 100);
            let greek_slant = (italic_wave * 12) / 127;

            if let Some(greek_cache) = self.greek_phase_cache.as_deref_mut() {
                if self.greek_phase_key != Some(cache_phase) {
                    // Vorherige 3 Glyphen-Boxen gezielt löschen (kein `fill(0)` über ganzes Band).
                    let (oy0, oy1) = self.greek_cache_y;
                    for &(sx0, sx1) in &self.greek_cache_spans {
                        if sx1 > sx0 {
                            for y in oy0..oy1 {
                                let row_off = y * tr.w;
                                greek_cache[row_off + sx0..row_off + sx1].fill(0);
                            }
                        }
                    }

                    let aa_half_q4 = 8;
                    let outer_edge_q4 = greek_bold_r + aa_half_q4;
                    let inner_edge_q4 = (greek_bold_r - aa_half_q4).max(0);
                    let outer_sq = (outer_edge_q4 as u32).saturating_mul(outer_edge_q4 as u32);
                    let max_reach_q4 = outer_edge_q4;
                    let slant_pad_px = ((title_cap_h * greek_slant.abs()) >> 8) + 2;
                    let pad_px = (max_reach_q4 + 15) / 16 + 2;
                    let origin_y_q4 = top_y * 16;
                    let color_top = [255u8, 244, 232];
                    let color_bot = [238u8, 198, 166];

                    let mut new_spans = [(0usize, 0usize); 3];
                    let mut new_y0 = tr.h;
                    let mut new_y1 = 0usize;
                    let mut g_slot = 0usize;
                    let mut pen_x_q4 = start_x_q4;
                    for (idx, &glyph) in TITLE_GREEK_GLYPHS.iter().enumerate() {
                        if TITLE_IS_GREEK[idx] && g_slot < 3 && !glyph.ops.is_empty() {
                            let mut segs = [SegI32::default(); 64];
                            let n_segs = tessellate_glyph(
                                glyph,
                                pen_x_q4,
                                origin_y_q4,
                                cap_h_q4,
                                5,
                                0,
                                0,
                                greek_slant,
                                &mut segs,
                            );
                            if n_segs > 0 {
                                let glyph_w_px = (glyph.advance as i32 * title_cap_h + 13) / 14;
                                let gx0 = (pen_x_q4 / 16 - pad_px - 2).max(0) as usize;
                                let gy0 = (top_y - pad_px).max(0) as usize;
                                let gx1 = (pen_x_q4 / 16 + glyph_w_px + pad_px + slant_pad_px + 1)
                                    .min(tr.w as i32)
                                    .max(gx0 as i32)
                                    as usize;
                                let gy1 = (top_y + box_h_px + pad_px + 2)
                                    .min(tr.h as i32)
                                    .max(gy0 as i32)
                                    as usize;
                                new_spans[g_slot] = (gx0, gx1);
                                new_y0 = new_y0.min(gy0);
                                new_y1 = new_y1.max(gy1);
                                let mut row_segs = [SegI32::default(); 64];
                                for y in gy0..gy1 {
                                    let py_q4 = y as i32 * 16 + 8;
                                    let mut n_row = 0usize;
                                    let mut rmin_x = i32::MAX;
                                    let mut rmax_x = i32::MIN;
                                    for seg in &segs[..n_segs] {
                                        if py_q4 >= seg.min_y - max_reach_q4
                                            && py_q4 <= seg.max_y + max_reach_q4
                                        {
                                            row_segs[n_row] = *seg;
                                            n_row += 1;
                                            if seg.min_x < rmin_x {
                                                rmin_x = seg.min_x;
                                            }
                                            if seg.max_x > rmax_x {
                                                rmax_x = seg.max_x;
                                            }
                                        }
                                    }
                                    if n_row == 0 {
                                        continue;
                                    }
                                    let rx0 =
                                        ((rmin_x - max_reach_q4) / 16 - 1).max(gx0 as i32) as usize;
                                    let rx1 = ((rmax_x + max_reach_q4) / 16 + 2)
                                        .min(gx1 as i32)
                                        .max(rx0 as i32)
                                        as usize;
                                    let gt = ((y as i32 - top_y).clamp(0, box_h_px) as u32 * 255)
                                        / box_h_px.max(1) as u32;
                                    let r = blend_channel(color_top[0], color_bot[0], gt) as u32;
                                    let g = blend_channel(color_top[1], color_bot[1], gt) as u32;
                                    let b = blend_channel(color_top[2], color_bot[2], gt) as u32;
                                    let row_off = y * tr.w;
                                    for x in rx0..rx1 {
                                        let px_q4 = x as i32 * 16 + 8;
                                        let mut min_d2 = u32::MAX;
                                        for seg in &row_segs[..n_row] {
                                            let d2 = dist_sq_seg_fast(px_q4, py_q4, *seg);
                                            if d2 < min_d2 {
                                                min_d2 = d2;
                                            }
                                        }
                                        if min_d2 <= outer_sq {
                                            let d = fast_isqrt_u32(min_d2) as i32;
                                            let alpha = if d <= inner_edge_q4 {
                                                255u32
                                            } else {
                                                (((outer_edge_q4 - d) * 255)
                                                    / (outer_edge_q4 - inner_edge_q4).max(1))
                                                    as u32
                                            };
                                            if alpha > (greek_cache[row_off + x] >> 24) {
                                                greek_cache[row_off + x] =
                                                    (alpha << 24) | (r << 16) | (g << 8) | b;
                                            }
                                        }
                                    }
                                }
                            }
                            g_slot += 1;
                        }
                        pen_x_q4 += ((glyph.advance as i32 + 2) * cap_h_q4) / 14;
                    }
                    self.greek_cache_spans = new_spans;
                    self.greek_cache_y = if new_y1 > new_y0 {
                        (new_y0, new_y1)
                    } else {
                        (0, 0)
                    };
                    self.greek_phase_key = Some(cache_phase);
                }

                // Schnelles Blenden nur der 3 kompakten Glyphen-Boxen (0 Tessellierung!).
                let (cy0, cy1) = self.greek_cache_y;
                for &(sx0, sx1) in &self.greek_cache_spans {
                    if sx1 <= sx0 {
                        continue;
                    }
                    for y in cy0..cy1 {
                        let row_off = y * tr.w;
                        for x in sx0..sx1 {
                            let f = greek_cache[row_off + x];
                            if f != 0 {
                                self.hero_scratch[row_off + x] = blend_sprite_over(
                                    self.hero_scratch[row_off + x],
                                    f,
                                    255,
                                    self.format,
                                    self.masks,
                                );
                            }
                        }
                    }
                }
            } else {
                let mut pen_x_q4 = start_x_q4;
                for (idx, &glyph) in TITLE_GREEK_GLYPHS.iter().enumerate() {
                    if TITLE_IS_GREEK[idx] {
                        unsafe {
                            draw_one_spline_glyph(
                                scratch_ptr,
                                tr.w,
                                scratch_ptr as *const u32,
                                tr.w,
                                tr.w,
                                tr.h,
                                self.format,
                                self.masks,
                                glyph,
                                pen_x_q4,
                                top_y,
                                title_cap_h,
                                box_h_px,
                                greek_bold_r,
                                0,
                                5,
                                [255, 244, 232],
                                [238, 198, 166],
                                [245, 98, 24],
                                0,
                                false,
                                true,
                                TextAnim {
                                    slant_q8: greek_slant,
                                    ..static_anim
                                },
                            );
                        }
                    }
                    pen_x_q4 += ((glyph.advance as i32 + 2) * cap_h_q4) / 14;
                }
            }
        } else {
            unsafe {
                draw_spline_glyphs_raw(
                    scratch_ptr,
                    tr.w,
                    scratch_ptr as *const u32,
                    tr.w,
                    tr.w,
                    tr.h,
                    self.format,
                    self.masks,
                    TITLE_GREEK_GLYPHS,
                    &TITLE_IS_GREEK,
                    style_phase,
                    title_cy,
                    title_cap_h,
                    stroke_r_q4,
                    (title_cap_h * 16) * 8 / 18,
                    2,
                    5,
                    [255, 244, 232],
                    [238, 198, 166],
                    [245, 98, 24],
                    142,
                    static_anim,
                );
            }
        }

        if stride == tr.w && tr.x == 0 {
            unsafe {
                blit_span_nt(
                    fb_ptr.add(tr.y * stride),
                    self.hero_scratch.as_ptr(),
                    band_px,
                );
            }
        } else {
            for row in 0..tr.h {
                unsafe {
                    blit_span_nt(
                        fb_ptr.add((tr.y + row) * stride + tr.x),
                        self.hero_scratch.as_ptr().add(row * tr.w),
                        tr.w,
                    );
                }
            }
        }
    }

    /// Rendert den Hero-Überlapp des Parallax-Logos sowie `ϜerrumΩΣ`, Subtitel und Version
    /// flackerfrei in den RAM-Scratch-Puffer und blittet das Band atomar in den Framebuffer.
    /// Der Glow ist bewusst statisch; nur `Ϝ`, `Ω`, `Σ` animieren synchron und sehr dezent.
    unsafe fn draw_animated_hero_text(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        style_phase: u32,
        logo_offsets: (i32, i32, i32, i32),
    ) {
        let hr = self.hero_rect;
        let band_px = hr.w.saturating_mul(hr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        let src_start = hr.y * self.width;
        self.hero_scratch[..band_px]
            .copy_from_slice(&self.backbuffer[src_start..src_start + band_px]);
        unsafe { self.compose_hero_into_scratch(style_phase, logo_offsets) };
        unsafe { self.blit_hero_scratch(fb_ptr, stride) };
    }

    /// Überblendet das Hero-Band beim Layer-Fade-In smooth zwischen `prev_bg` und `backbuffer`.
    unsafe fn draw_animated_hero_text_alpha(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        style_phase: u32,
        alpha: u32,
        prev_bg: &[u32],
    ) {
        let hr = self.hero_rect;
        let band_px = hr.w.saturating_mul(hr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        let src_start = hr.y * self.width;
        for i in 0..band_px {
            self.hero_scratch[i] = blend_two_packed(
                prev_bg[src_start + i],
                self.backbuffer[src_start + i],
                alpha,
                self.format,
                self.masks,
            );
        }
        unsafe { self.compose_hero_into_scratch(style_phase, (0, 0, 0, 0)) };
        unsafe { self.blit_hero_scratch(fb_ptr, stride) };
    }

    unsafe fn compose_hero_into_scratch(
        &mut self,
        style_phase: u32,
        logo_offsets: (i32, i32, i32, i32),
    ) {
        let hr = self.hero_rect;
        // Unteren Überlappungsstreifen des Parallax-Logos sauber hinter Titel & Glow mischen.
        if self.logo_alpha > 0 {
            let lr = self.logo_union_rect;
            let oy0 = hr.y.max(lr.y);
            let oy1 = (hr.y + hr.h).min(lr.y + lr.h);
            for y in oy0..oy1 {
                let row_off = (y - hr.y) * hr.w;
                for x in lr.x..lr.x + lr.w {
                    let bg = self.hero_scratch[row_off + x];
                    self.hero_scratch[row_off + x] = self.composite_logo_at(bg, x, y, logo_offsets);
                }
            }
        }
        let half_h = self.height as f32 * 0.5;
        let w = self.width as i32;
        let scratch_ptr = self.hero_scratch.as_mut_ptr();
        let scratch_h = hr.h;
        let y_off = hr.y as i32;

        // 1. Haupttitel (`ϜerrumΩΣ`): statischer Glow, nur `Ϝ`, `Ω`, `Σ` synchron & dezent animiert.
        let title_cap_h = (self.height as i32 * 100) / 1000;
        let title_cy = (half_h + 0.205 * half_h) as i32 - y_off;
        let static_anim = TextAnim {
            morph_phase: 0,
            morph_amp_q4: 0,
            shimmer_x_px: 0,
            shimmer_half_w_px: (w / 6).max(80),
            shimmer_strength: 0,
            shimmer_color: [255, 248, 224],
            slant_q8: 0,
        };
        unsafe {
            draw_spline_glyphs_raw(
                scratch_ptr,
                hr.w,
                scratch_ptr as *const u32,
                hr.w,
                hr.w,
                scratch_h,
                self.format,
                self.masks,
                TITLE_GREEK_GLYPHS,
                &TITLE_IS_GREEK,
                style_phase,
                title_cy,
                title_cap_h,
                (title_cap_h * 16) / 15,
                (title_cap_h * 16) * 8 / 18,
                2,
                5,
                [255, 244, 232],
                [238, 198, 166],
                [245, 98, 24],
                142, // konstanter, statischer Glow
                static_anim,
            );
        }

        // 2. Subtitel ruhig & statisch (kein Wackeln, kein Glow).
        let sub_cap_h = (self.height as i32 / 54).max(9);
        let sub_cy = (half_h + 0.422 * half_h) as i32 - y_off;
        unsafe {
            draw_spline_text_raw(
                scratch_ptr,
                hr.w,
                scratch_ptr as *const u32,
                hr.w,
                hr.w,
                scratch_h,
                self.format,
                self.masks,
                "The Rust Powered Operating System",
                sub_cy,
                sub_cap_h,
                (sub_cap_h * 16) / 18 + 3,
                0,
                1,
                4,
                [202, 190, 178],
                [168, 156, 146],
                [0, 0, 0],
                0,
                false,
                static_anim,
            );
        }

        // 3. Versionsnummer (aus `CARGO_PKG_VERSION`) mit statischem Rost-Glow.
        if self.version_len > 0 {
            let ver = core::str::from_utf8(&self.version_buf[..self.version_len]).unwrap_or("");
            let ver_cap_h = (self.height as i32 / 60).max(8);
            let ver_cy = (half_h + 0.480 * half_h) as i32 - y_off;
            unsafe {
                draw_spline_text_raw(
                    scratch_ptr,
                    hr.w,
                    scratch_ptr as *const u32,
                    hr.w,
                    hr.w,
                    scratch_h,
                    self.format,
                    self.masks,
                    ver,
                    ver_cy,
                    ver_cap_h,
                    (ver_cap_h * 16) / 15 + 3,
                    (ver_cap_h * 16) / 2,
                    1,
                    4,
                    [236, 144, 82],
                    [176, 78, 36],
                    [210, 82, 24],
                    68, // statischer Glow
                    false,
                    static_anim,
                );
            }
        }
    }

    unsafe fn blit_hero_scratch(&self, fb_ptr: *mut u32, stride: usize) {
        let hr = self.hero_rect;
        let band_px = hr.w.saturating_mul(hr.h);
        if stride == hr.w {
            unsafe {
                blit_span_nt(
                    fb_ptr.add(hr.y * stride),
                    self.hero_scratch.as_ptr(),
                    band_px,
                );
            }
        } else {
            for row in 0..hr.h {
                unsafe {
                    blit_span_nt(
                        fb_ptr.add((hr.y + row) * stride),
                        self.hero_scratch.as_ptr().add(row * hr.w),
                        hr.w,
                    );
                }
            }
        }
    }

    #[inline]
    unsafe fn restore_rect(&self, fb_ptr: *mut u32, stride: usize, r: Rect) {
        if r.w == 0 || r.h == 0 {
            return;
        }
        for row in 0..r.h {
            let y = r.y + row;
            unsafe {
                let src = self.backbuffer.as_ptr().add(y * self.width + r.x);
                let dst = fb_ptr.add(y * stride + r.x);
                blit_span_nt(dst, src, r.w);
            }
        }
    }

    #[inline]
    fn unpack_u32(&self, px: u32) -> Rgb {
        match self.format {
            PixelFormat::Bgr | PixelFormat::Bitmask => Rgb::new(
                ((px >> 16) & 0xFF) as f32 / 255.0,
                ((px >> 8) & 0xFF) as f32 / 255.0,
                (px & 0xFF) as f32 / 255.0,
            ),
            PixelFormat::Rgb => Rgb::new(
                (px & 0xFF) as f32 / 255.0,
                ((px >> 8) & 0xFF) as f32 / 255.0,
                ((px >> 16) & 0xFF) as f32 / 255.0,
            ),
        }
    }

    #[inline]
    fn add_packed(&self, bg: u32, add: Rgb) -> u32 {
        let cur = self.unpack_u32(bg);
        let r = f32_to_u8(clamp01(cur.r + add.r));
        let g = f32_to_u8(clamp01(cur.g + add.g));
        let b = f32_to_u8(clamp01(cur.b + add.b));
        pack_pixel(r, g, b, self.format, self.masks)
    }

    unsafe fn draw_progress_bar(&mut self, fb_ptr: *mut u32, stride: usize, progress: f32, t: f32) {
        unsafe { self.draw_progress_bar_impl(fb_ptr, stride, progress, t, None) };
    }

    unsafe fn draw_progress_bar_alpha(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        progress: f32,
        t: f32,
        alpha: u32,
        prev_bg: &[u32],
    ) {
        unsafe { self.draw_progress_bar_impl(fb_ptr, stride, progress, t, Some((alpha, prev_bg))) };
    }

    unsafe fn draw_progress_bar_impl(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        progress: f32,
        t: f32,
        blend: Option<(u32, &[u32])>,
    ) {
        let half_w = self.width as f32 * 0.5;
        let half_h = self.height as f32 * 0.5;
        let inv_half_h = if half_h > 0.0 { 1.0 / half_h } else { 1.0 };

        let progress = clamp01(progress);
        let fill_left = self.bar_cx - self.bar_hw + 0.004;
        let fill_max_w = (self.bar_hw - 0.004) * 2.0;
        let fill_right = fill_left + fill_max_w * progress;
        let shimmer_u = fill_left + ((t * 0.14) % 1.0) * fill_max_w;

        let track_col = Rgb::new(0.055, 0.062, 0.075);
        let border_col = Rgb::new(0.36, 0.24, 0.18);
        let fill_start = Rgb::new(0.78, 0.22, 0.06);
        let fill_mid = Rgb::new(1.0, 0.45, 0.12);
        let fill_end = Rgb::new(1.0, 0.84, 0.46);
        let tip_glow = Rgb::new(1.0, 0.72, 0.34);

        let r = self.bar_rect;
        const MAX_BAR_COLS: usize = 1024;
        #[derive(Clone, Copy)]
        struct BarColEntry {
            u: f32,
            qx: f32,
            fill_r: f32,
            fill_g: f32,
            fill_b: f32,
            fill_aa: f32,
        }
        let mut col_lut = [BarColEntry {
            u: 0.0,
            qx: 0.0,
            fill_r: 0.0,
            fill_g: 0.0,
            fill_b: 0.0,
            fill_aa: 0.0,
        }; MAX_BAR_COLS];
        let use_lut = r.w <= MAX_BAR_COLS;
        let hw_m_r = self.bar_hw - self.bar_r;
        let hh_m_r = self.bar_hh - self.bar_r;
        let inv_fill_max_w = 1.0 / fill_max_w.max(1e-4);
        let draw_tip_bloom = progress > 0.01 && progress < 0.999;

        if use_lut {
            for (col_i, entry) in col_lut[..r.w].iter_mut().enumerate() {
                let x = r.x + col_i;
                let u = (x as f32 - half_w) * inv_half_h;
                let qx = abs_f(u - self.bar_cx) - hw_m_r;
                if u <= fill_right && progress > 0.002 {
                    let frac = clamp01((u - fill_left) * inv_fill_max_w);
                    let mut fcol = if frac < 0.55 {
                        fill_start.lerp(fill_mid, frac / 0.55)
                    } else {
                        fill_mid.lerp(fill_end, (frac - 0.55) / 0.45)
                    };
                    // Wanderndes Highlight (rein spaltenabhängig).
                    let sd = abs_f(u - shimmer_u);
                    if sd < 0.09 {
                        let s = (1.0 - sd / 0.09) * 0.22;
                        fcol = fcol.add(Rgb::new(1.0, 0.85, 0.55).scale(s));
                    }
                    // Helle Kante ganz rechts an der Fortschrittsspitze.
                    if progress < 0.999 {
                        let tip_d = abs_f(u - fill_right);
                        if tip_d < 0.024 {
                            fcol = fcol
                                .add(Rgb::new(1.0, 0.95, 0.78).scale((1.0 - tip_d / 0.024) * 0.75));
                        }
                    }
                    let fill_aa = 1.0 - smoothstep(-0.002, 0.002, u - fill_right);
                    *entry = BarColEntry {
                        u,
                        qx,
                        fill_r: fcol.r,
                        fill_g: fcol.g,
                        fill_b: fcol.b,
                        fill_aa,
                    };
                } else {
                    *entry = BarColEntry {
                        u,
                        qx,
                        fill_r: 0.0,
                        fill_g: 0.0,
                        fill_b: 0.0,
                        fill_aa: 0.0,
                    };
                }
            }
        }

        for row in 0..r.h {
            let y = r.y + row;
            let v = (y as f32 - half_h) * inv_half_h;
            let dy_bar = v - self.bar_cy;
            let dy_bar2 = dy_bar * dy_bar;
            let qy = abs_f(dy_bar) - hh_m_r;
            // Vertikale Glanzrundung ist für alle Spalten derselben Zeile konstant.
            let vy = dy_bar / self.bar_hh;
            let bevel = 1.0 - vy * vy * 0.35 + (if vy < 0.0 { -vy * 0.25 } else { 0.0 });

            for col_i in 0..r.w {
                let x = r.x + col_i;
                let (u, qx, pre_fill_rgb, pre_fill_aa) = if use_lut {
                    let e = col_lut[col_i];
                    (e.u, e.qx, Rgb::new(e.fill_r, e.fill_g, e.fill_b), e.fill_aa)
                } else {
                    let u = (x as f32 - half_w) * inv_half_h;
                    let qx = abs_f(u - self.bar_cx) - hw_m_r;
                    let aa = if u <= fill_right && progress > 0.002 {
                        1.0 - smoothstep(-0.002, 0.002, u - fill_right)
                    } else {
                        0.0
                    };
                    (u, qx, Rgb::new(0.0, 0.0, 0.0), aa)
                };

                // `sqrt_f`-freier Schnellpfad auf der geraden Mittelstrecke (> 95 % der Balkenbreite).
                let d = if qx <= 0.0 || qy <= 0.0 {
                    max_f(qx, qy) - self.bar_r
                } else {
                    sqrt_f(qx * qx + qy * qy) - self.bar_r
                };
                let bg_packed = match blend {
                    Some((alpha, prev_bg)) => blend_two_packed(
                        prev_bg[y * self.width + x],
                        self.backbuffer[y * self.width + x],
                        alpha,
                        self.format,
                        self.masks,
                    ),
                    None => self.backbuffer[y * self.width + x],
                };
                let bg = self.unpack_u32(bg_packed);
                let mut col = bg;

                // Subtiler Energie-Bloom rund um die aktuelle Fortschrittsspitze.
                if draw_tip_bloom {
                    let dx = u - fill_right;
                    let d2 = dx * dx + dy_bar2;
                    if d2 < 0.0042 {
                        let bloom = 0.000_24 / (d2 + 0.000_32);
                        let fade = 1.0 - d2 / 0.0042;
                        col = col.add(tip_glow.scale(bloom * fade));
                    }
                }

                // Füllungs-Schimmer / äußerer Orangeschein unter dem gefüllten Bereich.
                if d > 0.0 && u >= fill_left && u <= fill_right && d < 0.04 {
                    let outer = 0.000_18 / (d * d * 2.5 + 0.000_75);
                    col = col.add(Rgb::new(0.95, 0.36, 0.08).scale(outer * (1.0 - d / 0.04)));
                }

                if d <= 0.003 {
                    let box_aa = 1.0 - smoothstep(-0.0025, 0.0025, d);
                    let mut inside = track_col;

                    // Füllung innerhalb der abgerundeten Schiene (Farbe kommt aus Spalten-LUT).
                    if pre_fill_aa > 0.0 {
                        let fcol = if use_lut {
                            pre_fill_rgb.scale(bevel)
                        } else {
                            let frac = clamp01((u - fill_left) * inv_fill_max_w);
                            let mut c = if frac < 0.55 {
                                fill_start.lerp(fill_mid, frac / 0.55)
                            } else {
                                fill_mid.lerp(fill_end, (frac - 0.55) / 0.45)
                            };
                            let sd = abs_f(u - shimmer_u);
                            if sd < 0.09 {
                                let s = (1.0 - sd / 0.09) * 0.22;
                                c = c.add(Rgb::new(1.0, 0.85, 0.55).scale(s));
                            }
                            if progress < 0.999 {
                                let tip_d = abs_f(u - fill_right);
                                if tip_d < 0.024 {
                                    c = c.add(
                                        Rgb::new(1.0, 0.95, 0.78)
                                            .scale((1.0 - tip_d / 0.024) * 0.75),
                                    );
                                }
                            }
                            c.scale(bevel)
                        };
                        inside = inside.lerp(fcol, pre_fill_aa);
                    }

                    // Feine Metall-/Bronze-Outline.
                    let rim =
                        smoothstep(-0.0055, -0.0025, d) * (1.0 - smoothstep(-0.002, 0.002, d));
                    inside = inside.lerp(border_col, rim * 0.92);
                    col = col.lerp(inside, box_aa);
                }

                let packed = pack_pixel(
                    f32_to_u8(clamp01(col.r)),
                    f32_to_u8(clamp01(col.g)),
                    f32_to_u8(clamp01(col.b)),
                    self.format,
                    self.masks,
                );
                if col_i < self.hero_scratch.len() {
                    self.hero_scratch[col_i] = packed;
                }
            }
            if r.w <= self.hero_scratch.len() {
                unsafe {
                    blit_span_nt(
                        fb_ptr.add(y * stride + r.x),
                        self.hero_scratch.as_ptr(),
                        r.w,
                    );
                }
            }
        }
    }

    /// Zeichnet die beiden Statuszeilen statisch und flackerfrei über den RAM-Scratch-Puffer.
    /// Wird nur bei tatsächlicher Textänderung aufgerufen.
    unsafe fn draw_status_text_cached(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        line1: &str,
        line2: &str,
    ) {
        let tr = self.text_rect;
        let band_px = tr.w.saturating_mul(tr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        let src_start = tr.y * self.width;
        self.hero_scratch[..band_px]
            .copy_from_slice(&self.backbuffer[src_start..src_start + band_px]);
        unsafe { self.compose_and_blit_status(fb_ptr, stride, line1, line2) };
    }

    /// Überblendet das Status-Band während des Layer-Fade-Ins nahtlos zwischen `prev_bg`
    /// und `self.backbuffer`.
    unsafe fn draw_status_text_alpha(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        line1: &str,
        line2: &str,
        alpha: u32,
        prev_bg: &[u32],
    ) {
        let tr = self.text_rect;
        let band_px = tr.w.saturating_mul(tr.h);
        if band_px == 0 || self.hero_scratch.len() < band_px {
            return;
        }
        let src_start = tr.y * self.width;
        for i in 0..band_px {
            self.hero_scratch[i] = blend_two_packed(
                prev_bg[src_start + i],
                self.backbuffer[src_start + i],
                alpha,
                self.format,
                self.masks,
            );
        }
        unsafe { self.compose_and_blit_status(fb_ptr, stride, line1, line2) };
    }

    unsafe fn compose_and_blit_status(
        &mut self,
        fb_ptr: *mut u32,
        stride: usize,
        line1: &str,
        line2: &str,
    ) {
        let tr = self.text_rect;
        let band_px = tr.w.saturating_mul(tr.h);

        let cap_h = (self.height as i32 / 54).max(9);
        let line_h = cap_h * 21 / 10;
        let cy1 = cap_h / 2 + 3;
        let cy2 = cy1 + line_h;
        let stroke_r = (cap_h * 16) / 18 + 3;
        let scratch_ptr = self.hero_scratch.as_mut_ptr();
        let static_anim = TextAnim {
            morph_phase: 0,
            morph_amp_q4: 0,
            shimmer_x_px: 0,
            shimmer_half_w_px: 1,
            shimmer_strength: 0,
            shimmer_color: [0, 0, 0],
            slant_q8: 0,
        };
        unsafe {
            draw_spline_text_raw(
                scratch_ptr,
                tr.w,
                scratch_ptr as *const u32,
                tr.w,
                tr.w,
                tr.h,
                self.format,
                self.masks,
                line1,
                cy1,
                cap_h,
                stroke_r,
                0,
                1,
                4,
                [226, 214, 202],
                [198, 186, 174],
                [0, 0, 0],
                0,
                true,
                static_anim,
            );
            draw_spline_text_raw(
                scratch_ptr,
                tr.w,
                scratch_ptr as *const u32,
                tr.w,
                tr.w,
                tr.h,
                self.format,
                self.masks,
                line2,
                cy2,
                cap_h,
                stroke_r,
                0,
                1,
                4,
                [172, 162, 152],
                [146, 136, 128],
                [0, 0, 0],
                0,
                false,
                static_anim,
            );
        }

        if stride == tr.w && tr.x == 0 {
            unsafe {
                blit_span_nt(
                    fb_ptr.add(tr.y * stride),
                    self.hero_scratch.as_ptr(),
                    band_px,
                );
            }
        } else {
            for row in 0..tr.h {
                unsafe {
                    blit_span_nt(
                        fb_ptr.add((tr.y + row) * stride + tr.x),
                        self.hero_scratch.as_ptr().add(row * tr.w),
                        tr.w,
                    );
                }
            }
        }
    }
}

/// Packt `(r, g, b)` passend zum GOP-[`PixelFormat`] in ein 32-Bit-Pixel.
#[inline]
fn pack_rgb_for_fb(fb: &FramebufferInfo, r: u8, g: u8, b: u8) -> u32 {
    let masks = ColorMasks {
        red: fb.red_mask,
        green: fb.green_mask,
        blue: fb.blue_mask,
    };
    pack_pixel(r, g, b, fb.format, masks)
}

/// Zeichnet die FerrumOS-Krabbe als kompakten Erfolgs-Indikator oben links (`x = 16, y = 16`).
///
/// Nutzt bevorzugt das vom Bootloader vorgerenderte RGBA-Sprite aus
/// `anim.logo_crab_addr` (`48×48 px`, auf Retina `height >= 1200` `96×96 px`) mit
/// Alpha-Blending gegen den RAM-Backbuffer (niemals VRAM-Reads). Ohne Sprite wird
/// ein kleines, prozedurales Integer-Krabben-Emblem gerendert.
///
/// # Safety
/// `fb.base` muss auf einen gültigen, beschreibbaren GOP-Framebuffer mit
/// `fb.stride * fb.height * 4 <= fb.size` zeigen. Falls `anim.logo_crab_addr != 0`,
/// muss sie auf ein gültiges `u32`-Sprite der Größe `logo_sprite_w * logo_sprite_h`
/// zeigen.
pub unsafe fn draw_crab_sprite_top_left(fb: &FramebufferInfo, anim: &BootAnimState) {
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let fb_stride = fb.stride as usize;
    if fb.base == 0 || fb_w < 64 || fb_h < 64 || fb_stride < fb_w {
        return;
    }
    let scale = if fb_h >= 1200 { 2usize } else { 1usize };
    let size = 48 * scale;
    let ox = 16usize;
    let oy = 16usize;
    if ox + size > fb_w || oy + size > fb_h {
        return;
    }

    let fb_ptr = fb.base as *mut u32;
    let bb_ptr = if anim.backbuffer_addr != 0
        && anim.backbuffer_bytes >= (fb_w.saturating_mul(fb_h).saturating_mul(4) as u64)
    {
        anim.backbuffer_addr as *const u32
    } else {
        core::ptr::null()
    };

    let sw = anim.logo_sprite_w as usize;
    let sh = anim.logo_sprite_h as usize;
    if anim.logo_crab_addr != 0 && sw > 0 && sh > 0 {
        let crab_ptr = anim.logo_crab_addr as *const u32;
        for dy in 0..size {
            let sy = (dy * sh) / size;
            let dst_y = oy + dy;
            for dx in 0..size {
                let sx = (dx * sw) / size;
                // SAFETY: `sy < sh` und `sx < sw`.
                let sp = unsafe { *crab_ptr.add(sy * sw + sx) };
                let a = (sp >> 24) & 0xFF;
                if a == 0 {
                    continue;
                }
                let dst_x = ox + dx;
                let sr = (sp >> 16) & 0xFF;
                let sg = (sp >> 8) & 0xFF;
                let sb = sp & 0xFF;
                let out_px = if a >= 250 || bb_ptr.is_null() {
                    pack_rgb_for_fb(fb, sr as u8, sg as u8, sb as u8)
                } else {
                    // Hintergrundpixel ausschließlich aus dem RAM-Backbuffer lesen.
                    let bg = unsafe { *bb_ptr.add(dst_y * fb_w + dst_x) };
                    let (br, bg_g, bb) = match fb.format {
                        PixelFormat::Rgb => (bg & 0xFF, (bg >> 8) & 0xFF, (bg >> 16) & 0xFF),
                        _ => ((bg >> 16) & 0xFF, (bg >> 8) & 0xFF, bg & 0xFF),
                    };
                    let inv = 255 - a;
                    let r = ((sr * a + br * inv) / 255) as u8;
                    let g = ((sg * a + bg_g * inv) / 255) as u8;
                    let b = ((sb * a + bb * inv) / 255) as u8;
                    pack_rgb_for_fb(fb, r, g, b)
                };
                // SAFETY: `dst_y < fb_h` und `dst_x < fb_w <= fb_stride`.
                unsafe { core::ptr::write_volatile(fb_ptr.add(dst_y * fb_stride + dst_x), out_px) };
            }
        }
        flush_wc();
        return;
    }

    // Kompakter Integer-Fallback (12×9 Pixel-Krabbe, skaliert), falls kein Sprite übergeben wurde.
    const CRAB_BITS: [u16; 9] = [
        0b0010_0000_0100, // Scheren oben
        0b0110_0000_0110,
        0b0101_1111_1010,
        0b0011_0110_1100, // Augen
        0b1111_1111_1111, // Körper
        0b1011_1111_1101,
        0b1010_0000_0101, // Beine
        0b0001_0000_1000,
        0b0000_0000_0000,
    ];
    let cell = 4 * scale;
    let body_px = pack_rgb_for_fb(fb, 0xE8, 0x6A, 0x2C);
    let highlight_px = pack_rgb_for_fb(fb, 0xFF, 0xB8, 0x4D);
    for (row, &bits) in CRAB_BITS.iter().enumerate() {
        for col in 0..12 {
            if (bits & (1u16 << (11 - col))) == 0 {
                continue;
            }
            let px = if row <= 1 { highlight_px } else { body_px };
            for sy in 0..cell {
                let dst_y = oy + row * cell + sy;
                if dst_y >= fb_h {
                    continue;
                }
                for sx in 0..cell {
                    let dst_x = ox + col * cell + sx;
                    if dst_x < fb_w {
                        unsafe {
                            core::ptr::write_volatile(fb_ptr.add(dst_y * fb_stride + dst_x), px);
                        }
                    }
                }
            }
        }
    }
    flush_wc();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_crab_fallback_writes_top_left_only() {
        let w = 160usize;
        let h = 120usize;
        let mut buf = vec![0u32; w * h];
        let fb = FramebufferInfo {
            base: buf.as_mut_ptr() as u64,
            size: (buf.len() * 4) as u64,
            width: w as u32,
            height: h as u32,
            stride: w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        let anim = BootAnimState::empty();
        unsafe { draw_crab_sprite_top_left(&fb, &anim) };

        let mut inside = 0usize;
        let mut outside = 0usize;
        for y in 0..h {
            for x in 0..w {
                if buf[y * w + x] != 0 {
                    if (16..64).contains(&x) && (16..64).contains(&y) {
                        inside += 1;
                    } else {
                        outside += 1;
                    }
                }
            }
        }
        assert!(inside > 0);
        assert_eq!(outside, 0);
    }

    #[test]
    fn draw_crab_sprite_blends_into_top_left() {
        let w = 160usize;
        let h = 120usize;
        let mut buf = vec![0u32; w * h];
        let mut bb = vec![0x0010_2030u32; w * h];
        let mut sprite = vec![0x80FF_8020u32; 16 * 16];
        sprite[0] = 0x0000_0000; // transparent
        let fb = FramebufferInfo {
            base: buf.as_mut_ptr() as u64,
            size: (buf.len() * 4) as u64,
            width: w as u32,
            height: h as u32,
            stride: w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        let mut anim = BootAnimState::empty();
        anim.backbuffer_addr = bb.as_mut_ptr() as u64;
        anim.backbuffer_bytes = (bb.len() * 4) as u64;
        anim.logo_crab_addr = sprite.as_mut_ptr() as u64;
        anim.logo_sprite_w = 16;
        anim.logo_sprite_h = 16;

        unsafe { draw_crab_sprite_top_left(&fb, &anim) };
        assert_eq!(buf[16 * w + 16], 0); // transparent pixel skipped
        assert_ne!(buf[20 * w + 20], 0); // blended pixel written
        assert_eq!(buf[100 * w + 100], 0); // outside quadrant untouched
    }
}
