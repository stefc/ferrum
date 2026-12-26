//! Hardwareunabhängige Pixelformat-, Farbmasken- und RAM-Blending-Primitiven (`#![no_std]`).
//!
//! Alle Slice-basierten Mischroutinen arbeiten ausschließlich auf normalem RAM
//! (nicht auf Write-Combining-VRAM) und sind auf `x86`/`x86_64` mit SSE2
//! (Core 2 Duo bis Broadwell, kein SSE4.1/AVX2/FMA3) beschleunigt.

use crate::{FramebufferInfo, PixelFormat};

/// Beschreibung einer GOP-Bitmaske für `PixelFormat::Bitmask`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorMasks {
    /// Rote Kanalmaske.
    pub red: u32,
    /// Grüne Kanalmaske.
    pub green: u32,
    /// Blaue Kanalmaske.
    pub blue: u32,
}

impl ColorMasks {
    /// Standard-BGR-Masken (`XRGB8888`, typisch auf UEFI/GOP).
    pub const DEFAULT_BGR: Self = Self {
        red: 0x00FF_0000,
        green: 0x0000_FF00,
        blue: 0x0000_00FF,
    };

    /// Standard-RGB-Masken (`XBGR8888`).
    pub const DEFAULT_RGB: Self = Self {
        red: 0x0000_00FF,
        green: 0x0000_FF00,
        blue: 0x00FF_0000,
    };

    /// Leitet die effektiven Kanalmasken aus einem [`FramebufferInfo`] ab.
    #[inline]
    pub const fn from_fb(fb: &FramebufferInfo) -> Self {
        match fb.format {
            PixelFormat::Bgr => Self::DEFAULT_BGR,
            PixelFormat::Rgb => Self::DEFAULT_RGB,
            PixelFormat::Bitmask => Self {
                red: fb.red_mask,
                green: fb.green_mask,
                blue: fb.blue_mask,
            },
        }
    }

    #[inline]
    const fn encode_channel(value: u8, mask: u32) -> u32 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let max_val = mask >> shift;
        let scaled = (value as u32).saturating_mul(max_val).saturating_add(127) / 255;
        (scaled << shift) & mask
    }

    #[inline]
    const fn decode_channel(px: u32, mask: u32) -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let max_val = mask >> shift;
        if max_val == 0 {
            return 0;
        }
        let raw = (px & mask) >> shift;
        (raw.saturating_mul(255).saturating_add(max_val / 2) / max_val) as u8
    }

    /// Packt `(r, g, b)` gemäß dieser Bitmasken in ein 32-Bit-Pixel.
    #[inline]
    pub const fn pack(self, r: u8, g: u8, b: u8) -> u32 {
        Self::encode_channel(r, self.red)
            | Self::encode_channel(g, self.green)
            | Self::encode_channel(b, self.blue)
    }

    /// Entpackt ein 32-Bit-Pixel gemäß dieser Bitmasken nach `(r, g, b)`.
    #[inline]
    pub const fn unpack(self, px: u32) -> (u8, u8, u8) {
        (
            Self::decode_channel(px, self.red),
            Self::decode_channel(px, self.green),
            Self::decode_channel(px, self.blue),
        )
    }
}

/// Wandelt RGB (je `0..=255`) in das Ziel-Pixelformat des Framebuffers um.
#[inline]
pub const fn pack_rgb(fb: &FramebufferInfo, r: u8, g: u8, b: u8) -> u32 {
    match fb.format {
        PixelFormat::Bgr => ((r as u32) << 16) | ((g as u32) << 8) | (b as u32),
        PixelFormat::Rgb => ((b as u32) << 16) | ((g as u32) << 8) | (r as u32),
        PixelFormat::Bitmask => ColorMasks::from_fb(fb).pack(r, g, b),
    }
}

/// Entpackt ein Framebuffer-Pixel gemäß Format/Bitmasken nach `(r, g, b)`.
#[inline]
pub const fn unpack_rgb(fb: &FramebufferInfo, px: u32) -> (u8, u8, u8) {
    match fb.format {
        PixelFormat::Bgr => (
            ((px >> 16) & 0xFF) as u8,
            ((px >> 8) & 0xFF) as u8,
            (px & 0xFF) as u8,
        ),
        PixelFormat::Rgb => (
            (px & 0xFF) as u8,
            ((px >> 8) & 0xFF) as u8,
            ((px >> 16) & 0xFF) as u8,
        ),
        PixelFormat::Bitmask => ColorMasks::from_fb(fb).unpack(px),
    }
}

/// Mischt ein pre-multiplied `ARGB8888`-Pixel (`src_argb`) über einen RGB-Hintergrund (`bg_rgb`).
#[inline]
pub fn blend_premul_argb_over(bg_rgb: (u8, u8, u8), src_argb: u32) -> (u8, u8, u8) {
    let a = (src_argb >> 24) & 0xFF;
    if a == 0 {
        return bg_rgb;
    }
    let sr = (src_argb >> 16) & 0xFF;
    let sg = (src_argb >> 8) & 0xFF;
    let sb = src_argb & 0xFF;
    if a == 255 {
        return (sr as u8, sg as u8, sb as u8);
    }
    let inv = 255 - a;
    let r = (sr + ((bg_rgb.0 as u32 * inv + 127) / 255)).min(255) as u8;
    let g = (sg + ((bg_rgb.1 as u32 * inv + 127) / 255)).min(255) as u8;
    let b = (sb + ((bg_rgb.2 as u32 * inv + 127) / 255)).min(255) as u8;
    (r, g, b)
}

/// Divisionsfreies SWAR-Alpha-Blending für beliebige Alpha-Stufen (`0..=255`).
///
/// Mischt `bg` und `fg` kanalweise über `0x00FF_00FF`- und `0x0000_FF00`-Masken
/// mit `>> 8` (100 % ohne Division, Alpha-Byte wird auf `0` gesetzt).
#[inline]
pub fn blend_pixel_swar(bg: u32, fg: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return bg;
    }
    if alpha >= 255 {
        return fg;
    }
    let a = alpha + 1;
    let inv = 256 - a;
    let rb = (((bg & 0x00FF_00FF) * inv + (fg & 0x00FF_00FF) * a) >> 8) & 0x00FF_00FF;
    let g = (((bg & 0x0000_FF00) * inv + (fg & 0x0000_FF00) * a) >> 8) & 0x0000_FF00;
    rb | g
}

/// Sättigende 3-Kanal-Addition (`RGB` gepackt in Bits `0..24`) für einen einzelnen Pixel.
#[inline]
pub fn add_glow_pixel_swar(bg: u32, add_rgb: u32) -> u32 {
    let r = (bg & 0xFF).saturating_add(add_rgb & 0xFF).min(0xFF);
    let g = ((bg >> 8) & 0xFF)
        .saturating_add((add_rgb >> 8) & 0xFF)
        .min(0xFF);
    let b = ((bg >> 16) & 0xFF)
        .saturating_add((add_rgb >> 16) & 0xFF)
        .min(0xFF);
    r | (g << 8) | (b << 16)
}

/// Sättigende kanalweise Byte-Addition (`dst[i] = sat_add_bytes(dst[i], add[i])`).
///
/// Bearbeitet `len = dst.len().min(add.len())` Elemente und nutzt auf `x86`/`x86_64`
/// SSE2 `_mm_adds_epu8` (`paddusb`, 4 Pixel/Takt, 100 % Core2/Ivy-Bridge-sicher).
#[inline]
pub fn add_glow_row(dst: &mut [u32], add: &[u32]) {
    let len = dst.len().min(add.len());
    let mut i = 0;

    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    {
        #[cfg(target_arch = "x86")]
        use core::arch::x86::{__m128i, _mm_adds_epu8, _mm_loadu_si128, _mm_storeu_si128};
        #[cfg(target_arch = "x86_64")]
        use core::arch::x86_64::{__m128i, _mm_adds_epu8, _mm_loadu_si128, _mm_storeu_si128};

        while i + 4 <= len {
            // SAFETY: `i + 4 <= len <= dst.len().min(add.len())`, unaligned Loads/Stores.
            unsafe {
                let d_ptr = dst.as_mut_ptr().add(i) as *mut __m128i;
                let a_ptr = add.as_ptr().add(i) as *const __m128i;
                let dv = _mm_loadu_si128(d_ptr);
                let av = _mm_loadu_si128(a_ptr);
                _mm_storeu_si128(d_ptr, _mm_adds_epu8(dv, av));
            }
            i += 4;
        }
    }

    while i < len {
        let d = dst[i];
        let a = add[i];
        let b0 = (d as u8).saturating_add(a as u8) as u32;
        let b1 = ((d >> 8) as u8).saturating_add((a >> 8) as u8) as u32;
        let b2 = ((d >> 16) as u8).saturating_add((a >> 16) as u8) as u32;
        let b3 = ((d >> 24) as u8).saturating_add((a >> 24) as u8) as u32;
        dst[i] = b0 | (b1 << 8) | (b2 << 16) | (b3 << 24);
        i += 1;
    }
}

/// 50%-Alpha-Mischung zweier Zeilen (`dst[i] = avg_bytes(bg[i], fg[i])`).
///
/// Bearbeitet `len = dst.len().min(bg.len()).min(fg.len())` Elemente und nutzt auf
/// `x86`/`x86_64` SSE2 `_mm_avg_epu8` (`pavgb`) ohne Entpacken und ohne `/ 255`.
#[inline]
pub fn blend_half_row(dst: &mut [u32], bg: &[u32], fg: &[u32]) {
    let len = dst.len().min(bg.len()).min(fg.len());
    let mut i = 0;

    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    {
        #[cfg(target_arch = "x86")]
        use core::arch::x86::{__m128i, _mm_avg_epu8, _mm_loadu_si128, _mm_storeu_si128};
        #[cfg(target_arch = "x86_64")]
        use core::arch::x86_64::{__m128i, _mm_avg_epu8, _mm_loadu_si128, _mm_storeu_si128};

        while i + 4 <= len {
            // SAFETY: `i + 4 <= len <= min(dst, bg, fg)`, unaligned Loads/Stores.
            unsafe {
                let d_ptr = dst.as_mut_ptr().add(i) as *mut __m128i;
                let bv = _mm_loadu_si128(bg.as_ptr().add(i) as *const __m128i);
                let fv = _mm_loadu_si128(fg.as_ptr().add(i) as *const __m128i);
                _mm_storeu_si128(d_ptr, _mm_avg_epu8(bv, fv));
            }
            i += 4;
        }
    }

    while i < len {
        let b = bg[i];
        let f = fg[i];
        let b0 = ((b & 0xFF) + (f & 0xFF) + 1) >> 1;
        let b1 = (((b >> 8) & 0xFF) + ((f >> 8) & 0xFF) + 1) >> 1;
        let b2 = (((b >> 16) & 0xFF) + ((f >> 16) & 0xFF) + 1) >> 1;
        let b3 = (((b >> 24) & 0xFF) + ((f >> 24) & 0xFF) + 1) >> 1;
        dst[i] = b0 | (b1 << 8) | (b2 << 16) | (b3 << 24);
        i += 1;
    }
}

/// Mischt eine Zeile `bg` und `fg` per divisionsfreiem SWAR-Shift-Blending in `dst`.
#[inline]
pub fn blend_alpha_row(dst: &mut [u32], bg: &[u32], fg: &[u32], alpha: u32) {
    let len = dst.len().min(bg.len()).min(fg.len());
    if alpha == 0 {
        dst[..len].copy_from_slice(&bg[..len]);
        return;
    }
    if alpha >= 255 {
        dst[..len].copy_from_slice(&fg[..len]);
        return;
    }
    let a = alpha + 1;
    let inv = 256 - a;
    for i in 0..len {
        let b = bg[i];
        let f = fg[i];
        let rb = (((b & 0x00FF_00FF) * inv + (f & 0x00FF_00FF) * a) >> 8) & 0x00FF_00FF;
        let g = (((b & 0x0000_FF00) * inv + (f & 0x0000_FF00) * a) >> 8) & 0x0000_FF00;
        dst[i] = rb | g;
    }
}

/// Schnelle `f32`-Quadratwurzel über SSE `_mm_sqrt_ss` (mit Software-Newton-Fallback).
#[inline]
pub fn fast_sqrt_f32(x: f32) -> f32 {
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

/// Schnelle ganzzahlige Quadratwurzel (`floor(sqrt(n))`) mit Hardware-SSE2 `_mm_sqrt_ss`
/// für `n < 2^23` (bit-genau durch Korrekturschritt; sonst Software-Fallback).
#[inline]
pub fn fast_isqrt_u32(n: u32) -> u32 {
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    {
        if n < (1 << 23) {
            #[cfg(target_arch = "x86")]
            use core::arch::x86::{_mm_cvtsi32_ss, _mm_cvtss_f32, _mm_setzero_ps, _mm_sqrt_ss};
            #[cfg(target_arch = "x86_64")]
            use core::arch::x86_64::{_mm_cvtsi32_ss, _mm_cvtss_f32, _mm_setzero_ps, _mm_sqrt_ss};
            // SAFETY: SSE2 ist durch `target_feature = "sse2"` garantiert.
            let mut r = unsafe {
                _mm_cvtss_f32(_mm_sqrt_ss(_mm_cvtsi32_ss(_mm_setzero_ps(), n as i32))) as u32
            };
            if r.saturating_mul(r) > n {
                r -= 1;
            }
            return r;
        }
    }
    let mut op = n;
    let mut res = 0u32;
    let mut one = 1u32 << 30;
    while one > op {
        one >>= 2;
    }
    while one != 0 {
        if op >= res + one {
            op -= res + one;
            res = (res >> 1) + one;
        } else {
            res >>= 1;
        }
        one >>= 2;
    }
    res
}

/// Liest den CPU-Zeitstempelzähler (`RDTSC`) auf `x86`/`x86_64` (sonst `0`).
#[inline]
pub fn read_tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: `RDTSC` ist auf jeder x86_64-CPU verfügbar.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(target_arch = "x86")]
    {
        // SAFETY: `RDTSC` ist auf allen unterstützten SSE2-x86-CPUs verfügbar.
        unsafe { core::arch::x86::_rdtsc() }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_fb(format: PixelFormat, r: u32, g: u32, b: u32) -> FramebufferInfo {
        FramebufferInfo {
            base: 0,
            size: 0,
            width: 1,
            height: 1,
            stride: 1,
            format,
            red_mask: r,
            green_mask: g,
            blue_mask: b,
            _pad: 0,
        }
    }

    #[test]
    fn pack_unpack_roundtrip_rgb_bgr() {
        for fmt in [PixelFormat::Bgr, PixelFormat::Rgb] {
            let fb = mk_fb(fmt, 0, 0, 0);
            for (r, g, b) in [
                (0, 0, 0),
                (255, 0, 0),
                (0, 255, 0),
                (0, 0, 255),
                (0x12, 0xAB, 0xEF),
            ] {
                let px = pack_rgb(&fb, r, g, b);
                assert_eq!(unpack_rgb(&fb, px), (r, g, b));
            }
        }
    }

    #[test]
    fn pack_unpack_roundtrip_bitmask_565_and_101010() {
        let fb565 = mk_fb(PixelFormat::Bitmask, 0xF800, 0x07E0, 0x001F);
        let px = pack_rgb(&fb565, 255, 128, 0);
        let (r, g, b) = unpack_rgb(&fb565, px);
        assert_eq!(r, 255);
        assert!(g.abs_diff(128) <= 4);
        assert_eq!(b, 0);

        let fb10 = mk_fb(PixelFormat::Bitmask, 0x3FF0_0000, 0x000F_FC00, 0x0000_03FF);
        for (er, eg, eb) in [(0, 0, 0), (255, 255, 255), (0x18, 0x7A, 0xE2)] {
            let p10 = pack_rgb(&fb10, er, eg, eb);
            assert_eq!(unpack_rgb(&fb10, p10), (er, eg, eb));
        }
    }

    #[test]
    fn blend_premul_argb_over_cases() {
        assert_eq!(
            blend_premul_argb_over((10, 20, 30), 0x00FF_00FF),
            (10, 20, 30)
        );
        assert_eq!(
            blend_premul_argb_over((10, 20, 30), 0xFF80_4020),
            (0x80, 0x40, 0x20)
        );
        let (r, g, b) = blend_premul_argb_over((100, 100, 100), 0x8080_0000);
        assert_eq!(r, 178);
        assert_eq!(g, 50);
        assert_eq!(b, 50);
    }

    #[test]
    fn add_glow_row_matches_scalar_saturating() {
        let mut dst = [0u32; 19];
        let mut add = [0u32; 19];
        let mut expected = [0u32; 19];
        for i in 0..19 {
            dst[i] = ((i * 37) as u32)
                | ((((i * 53) & 0xFF) as u32) << 8)
                | ((((250 - i * 7) & 0xFF) as u32) << 16);
            add[i] = ((i * 19 + 40) as u32 & 0xFF)
                | ((((i * 41 + 80) & 0xFF) as u32) << 8)
                | ((((i * 23 + 30) & 0xFF) as u32) << 16);
            let b0 = (dst[i] as u8).saturating_add(add[i] as u8) as u32;
            let b1 = ((dst[i] >> 8) as u8).saturating_add((add[i] >> 8) as u8) as u32;
            let b2 = ((dst[i] >> 16) as u8).saturating_add((add[i] >> 16) as u8) as u32;
            let b3 = ((dst[i] >> 24) as u8).saturating_add((add[i] >> 24) as u8) as u32;
            expected[i] = b0 | (b1 << 8) | (b2 << 16) | (b3 << 24);
        }
        add_glow_row(&mut dst, &add);
        assert_eq!(dst, expected);
    }

    #[test]
    fn blend_half_row_matches_pavgb_rounding() {
        let bg = [
            0x0010_2030u32,
            0x00FF_00AA,
            0x0012_3456,
            0x00AB_CD01,
            0x007F_8000,
        ];
        let fg = [
            0x0040_6080u32,
            0x0001_FE55,
            0x0033_5577,
            0x0002_03FE,
            0x0080_7F01,
        ];
        let mut out = [0u32; 5];
        blend_half_row(&mut out, &bg, &fg);
        for i in 0..5 {
            for shift in [0, 8, 16, 24] {
                let a = (bg[i] >> shift) & 0xFF;
                let b = (fg[i] >> shift) & 0xFF;
                let exp = (a + b + 1) >> 1;
                assert_eq!((out[i] >> shift) & 0xFF, exp);
            }
        }
    }

    #[test]
    fn blend_alpha_row_close_to_scalar() {
        let bg = [
            0x0010_4080u32,
            0x00FF_8000,
            0x0000_0000,
            0x00FF_FFFF,
            0x0012_3456,
        ];
        let fg = [
            0x00E0_2010u32,
            0x0000_80FF,
            0x00FF_FFFF,
            0x0000_0000,
            0x0098_7654,
        ];
        let mut out = [0u32; 5];
        for alpha in [0u32, 1, 64, 128, 192, 254, 255] {
            blend_alpha_row(&mut out, &bg, &fg, alpha);
            for i in 0..5 {
                for shift in [0, 8, 16] {
                    let b = (bg[i] >> shift) & 0xFF;
                    let f = (fg[i] >> shift) & 0xFF;
                    let exp = (b * (255 - alpha) + f * alpha + 127) / 255;
                    let got = (out[i] >> shift) & 0xFF;
                    assert!(
                        got.abs_diff(exp) <= 1,
                        "alpha={alpha} i={i} shift={shift} got={got} exp={exp}"
                    );
                }
            }
        }
    }

    #[test]
    fn sqrt_helpers_accurate() {
        assert_eq!(fast_sqrt_f32(-1.0), 0.0);
        assert_eq!(fast_sqrt_f32(0.0), 0.0);
        assert!((fast_sqrt_f32(9.0) - 3.0).abs() < 1e-5);
        assert_eq!(fast_isqrt_u32(0), 0);
        assert_eq!(fast_isqrt_u32(15), 3);
        assert_eq!(fast_isqrt_u32(16), 4);
        assert_eq!(fast_isqrt_u32(100_000_000), 10_000);
    }
}
