//! `32-Byte` `alloc_zeroed`-sicheres [`FeTermStyle`] mit `16`/`256`/Truecolor/`RGBA8` & OKLab-Verläufen.
//!
//! Implementiert `FeTerm_SPEC.md` §4 & §6 vollständig `#![no_std]` und `#![forbid(unsafe_code)]`.
//! Verwendet ausschließlich ganzzahlige Tag-Konstanten (`FILL_DEFAULT = 0`), sodass `alloc_zeroed`
//! niemals zu `Option<Enum>`-Niche-UB führt.

#![forbid(unsafe_code)]

/// 32-Bit-RGBA-Farbe (`[R, G, B, A]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[inline]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[inline]
    pub const fn to_rgb_tuple(self) -> (u8, u8, u8) {
        (self.r, self.g, self.b)
    }
}

/// Füll-Typ-Tags (`u8`, `0 = Default` -> 100 % `alloc_zeroed`-sicher!).
pub const FILL_DEFAULT: u8 = 0;
pub const FILL_SOLID_RGB: u8 = 1;
pub const FILL_SOLID_RGBA: u8 = 2;
pub const FILL_GRAD_LINEAR_V: u8 = 3;
pub const FILL_GRAD_LINEAR_H: u8 = 4;
pub const FILL_GRAD_HEX_60: u8 = 5;
pub const FILL_GRAD_HEX_120: u8 = 6;
pub const FILL_GRAD_RADIAL: u8 = 7;
pub const FILL_GRAD_OKLAB: u8 = 8;
pub const FILL_MESH_QUAD: u8 = 9;

/// Stil-Attribut-Bitmaske (`attrs: u16`).
pub const ATTR_BOLD: u16 = 1 << 0;
pub const ATTR_DIM: u16 = 1 << 1;
pub const ATTR_ITALIC: u16 = 1 << 2;
pub const ATTR_UNDERLINE_SOLID: u16 = 1 << 3;
pub const ATTR_UNDERLINE_CURLY: u16 = 1 << 4;
pub const ATTR_INVERSE: u16 = 1 << 5;
pub const ATTR_HIDDEN: u16 = 1 << 6;
pub const ATTR_STRIKE: u16 = 1 << 7;
pub const ATTR_OVERLINE: u16 = 1 << 8;
pub const ATTR_OKLAB: u16 = 1 << 9;

/// Exakt `32-Byte` Zellstil (`FeTerm_SPEC.md` §6, `alloc_zeroed`-sicher).
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeTermStyle {
    pub fg0: Rgba8,       // +0  (4 B)
    pub fg1: Rgba8,       // +4  (4 B)
    pub bg0: Rgba8,       // +8  (4 B)
    pub bg1: Rgba8,       // +12 (4 B)
    pub aux0: Rgba8,      // +16 (4 B) — Underline-/Akzentfarbe 0
    pub aux1: Rgba8,      // +20 (4 B) — Underline-/Akzentfarbe 1
    pub fg_fill: u8,      // +24 (1 B)
    pub bg_fill: u8,      // +25 (1 B)
    pub aux_fill: u8,     // +26 (1 B)
    pub grad_mode: u8,    // +27 (1 B)
    pub attrs: u16,       // +28 (2 B)
    pub block_width: u16, // +30 (2 B) — 0 = intrinsisches L-Centering, >0 = ?7512h Tabellenbreite
}

const _: () = {
    assert!(core::mem::size_of::<FeTermStyle>() == 32);
    assert!(core::mem::align_of::<FeTermStyle>() == 8);
};

impl FeTermStyle {
    #[inline]
    pub const fn reset(&mut self) {
        *self = Self {
            fg0: Rgba8 {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            fg1: Rgba8 {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            bg0: Rgba8 {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            bg1: Rgba8 {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            aux0: Rgba8 {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            aux1: Rgba8 {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            fg_fill: FILL_DEFAULT,
            bg_fill: FILL_DEFAULT,
            aux_fill: FILL_DEFAULT,
            grad_mode: 0,
            attrs: 0,
            block_width: 0,
        };
    }

    #[inline]
    pub const fn effective_fg(&self) -> (u8, u8, u8) {
        let mut rgb = if self.fg_fill == FILL_DEFAULT {
            (232, 226, 218) // Forge Glass Warm-White Default
        } else {
            self.fg0.to_rgb_tuple()
        };
        if (self.attrs & ATTR_DIM) != 0 {
            rgb = (
                (rgb.0 as u16 * 165 / 255) as u8,
                (rgb.1 as u16 * 165 / 255) as u8,
                (rgb.2 as u16 * 165 / 255) as u8,
            );
        }
        rgb
    }

    #[inline]
    pub const fn effective_bg(&self) -> Option<(u8, u8, u8)> {
        if self.bg_fill == FILL_DEFAULT {
            None
        } else {
            Some(self.bg0.to_rgb_tuple())
        }
    }
}

/// 16-Farben Forge-Glass-Standardpalette (`ANSI 0..=15`).
pub const FORGE_ANSI16: [(u8, u8, u8); 16] = [
    (20, 24, 32),    // 0 Black
    (228, 86, 73),   // 1 Red (Ember)
    (102, 217, 142), // 2 Green
    (238, 190, 96),  // 3 Yellow (Amber)
    (96, 174, 242),  // 4 Blue
    (198, 128, 232), // 5 Magenta
    (76, 206, 224),  // 6 Cyan
    (216, 212, 206), // 7 White
    (108, 114, 126), // 8 Bright Black
    (255, 112, 92),  // 9 Bright Red
    (132, 242, 168), // 10 Bright Green
    (255, 216, 122), // 11 Bright Yellow
    (130, 198, 255), // 12 Bright Blue
    (220, 156, 255), // 13 Bright Magenta
    (112, 232, 248), // 14 Bright Cyan
    (248, 245, 240), // 15 Bright White
];

/// Wandelt einen ANSI-256-Farbindex (`0..=255`) in `Rgba8` um.
pub const fn ansi256_to_rgba(idx: u8) -> Rgba8 {
    if idx < 16 {
        let (r, g, b) = FORGE_ANSI16[idx as usize];
        return Rgba8::rgb(r, g, b);
    }
    if idx >= 232 {
        let g = 8u8.saturating_add((idx - 232).saturating_mul(10));
        return Rgba8::rgb(g, g, g);
    }
    let n = idx - 16;
    let r = n / 36;
    let g = (n % 36) / 6;
    let b = n % 6;
    const fn cube_level(v: u8) -> u8 {
        if v == 0 {
            0
        } else {
            55 + v * 40
        }
    }
    Rgba8::rgb(cube_level(r), cube_level(g), cube_level(b))
}

/// Schnelle `Q8.8`-sRGB-Interpolation (`t_q8 ∈ 0..=256`).
#[inline]
pub const fn lerp_srgb_q8(a: Rgba8, b: Rgba8, t_q8: u16) -> Rgba8 {
    let t = if t_q8 > 256 { 256 } else { t_q8 } as u32;
    let inv = 256 - t;
    Rgba8 {
        r: ((a.r as u32 * inv + b.r as u32 * t + 128) >> 8) as u8,
        g: ((a.g as u32 * inv + b.g as u32 * t + 128) >> 8) as u8,
        b: ((a.b as u32 * inv + b.b as u32 * t + 128) >> 8) as u8,
        a: ((a.a as u32 * inv + b.a as u32 * t + 128) >> 8) as u8,
    }
}

/// `#![no_std]` Kubikwurzel für OKLab (`x >= 0.0`, 4 Newton-Schritte).
fn cbrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let bits = x.to_bits();
    let mut y = f32::from_bits(bits / 3 + 0x2A51_1CD0);
    for _ in 0..4 {
        y = (2.0 * y + x / (y * y)) * (1.0 / 3.0);
    }
    y
}

#[inline]
fn srgb_u8_to_linear(v: u8) -> f32 {
    let s = v as f32 * (1.0 / 255.0);
    // Schnelle, glatte sRGB-Näherung (`s^2.2` ≈ `s * (s * (0.3053 * s + 0.6822) + 0.0125)`)
    s * (s * (0.305_306 * s + 0.682_171) + 0.012_523)
}

#[inline]
fn linear_to_srgb_u8(x: f32) -> u8 {
    let c = x.clamp(0.0, 1.0);
    // Newton-Wurzel für `c^(1/2.2)` ≈ `1.055 * c^(1/2.4) - 0.055`
    let s1 = sqrt_f32(c);
    let s2 = sqrt_f32(s1);
    let s3 = sqrt_f32(s2);
    let srgb = (0.585_122 * s1 + 0.783_140 * s2 - 0.368_262 * s3).clamp(0.0, 1.0);
    (srgb * 255.0 + 0.5) as u8
}

#[inline]
fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1FC0_0000);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y
}

fn srgb_to_oklab(c: Rgba8) -> (f32, f32, f32) {
    let r = srgb_u8_to_linear(c.r);
    let g = srgb_u8_to_linear(c.g);
    let b = srgb_u8_to_linear(c.b);

    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;

    let l_ = cbrt_f32(l);
    let m_ = cbrt_f32(m);
    let s_ = cbrt_f32(s);

    (
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    )
}

fn oklab_to_srgb(l_in: f32, a_in: f32, b_in: f32, alpha: u8) -> Rgba8 {
    let l_ = l_in + 0.396_337_78 * a_in + 0.215_803_76 * b_in;
    let m_ = l_in - 0.105_561_346 * a_in - 0.063_854_17 * b_in;
    let s_ = l_in - 0.089_484_18 * a_in - 1.291_485_5 * b_in;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;

    Rgba8 {
        r: linear_to_srgb_u8(r),
        g: linear_to_srgb_u8(g),
        b: linear_to_srgb_u8(b),
        a: alpha,
    }
}

/// Wahrnehmungstreue **OKLab**-Interpolation zwischen `a` und `b` (`t ∈ 0.0..=1.0`).
/// Verhindert den trüben Grau-Kollaps bei Komplementärfarben (z. B. Rot -> Cyan oder Blau -> Gelb).
pub fn lerp_oklab_rgba(a: Rgba8, b: Rgba8, t: f32) -> Rgba8 {
    let tc = t.clamp(0.0, 1.0);
    let (l0, a0, b0) = srgb_to_oklab(a);
    let (l1, a1, b1) = srgb_to_oklab(b);
    let al = (a.a as f32 + (b.a as f32 - a.a as f32) * tc + 0.5) as u8;
    oklab_to_srgb(
        l0 + (l1 - l0) * tc,
        a0 + (a1 - a0) * tc,
        b0 + (b1 - b0) * tc,
        al,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_32b_alloc_zeroed_safe_and_oklab_gradient_midpoint() {
        assert_eq!(core::mem::size_of::<FeTermStyle>(), 32);
        assert_eq!(core::mem::align_of::<FeTermStyle>(), 8);

        // Zero-Initialisierung entspricht exakt FILL_DEFAULT ohne Enum-Niche-UB
        let zeroed = FeTermStyle::default();
        assert_eq!(zeroed.fg_fill, FILL_DEFAULT);
        assert_eq!(zeroed.bg_fill, FILL_DEFAULT);
        assert_eq!(zeroed.aux_fill, FILL_DEFAULT);
        assert_eq!(zeroed.attrs, 0);
        assert_eq!(zeroed.block_width, 0);

        // OKLab-Mittelpunkt zwischen sattem Rot und sattem Cyan bleibt lebendig (kein dunkler Grau-Kollaps!)
        let red = Rgba8::rgb(245, 70, 42);
        let cyan = Rgba8::rgb(42, 220, 245);
        let mid_ok = lerp_oklab_rgba(red, cyan, 0.5);
        let mid_srgb = lerp_srgb_q8(red, cyan, 128);
        let ok_lum = (mid_ok.r as u32 + mid_ok.g as u32 + mid_ok.b as u32) / 3;
        let srgb_lum = (mid_srgb.r as u32 + mid_srgb.g as u32 + mid_srgb.b as u32) / 3;
        assert!(
            ok_lum >= srgb_lum,
            "OKLab-Mittelpunkt ({:?}, lum={}) sollte heller/lebendiger als sRGB ({:?}, lum={}) sein",
            mid_ok,
            ok_lum,
            mid_srgb,
            srgb_lum
        );

        // 256-Farben-Mapping Stichproben
        assert_eq!(ansi256_to_rgba(0), Rgba8::rgb(20, 24, 32));
        assert_eq!(ansi256_to_rgba(232), Rgba8::rgb(8, 8, 8));
        assert_eq!(ansi256_to_rgba(255), Rgba8::rgb(238, 238, 238));
    }
}
