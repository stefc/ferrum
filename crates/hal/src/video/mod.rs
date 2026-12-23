//! HAL-Video-Primitiven für FerrumOS (`#![no_std]`).
//!
//! Bietet UEFI-freie, Ivy-Bridge-sichere Framebuffer-Blitter (AVX 1.0 Non-Temporal
//! Streaming + 128-Bit-SSE2/SWAR-Pixel-Blending) sowie eine x86_64-MTRR-Diagnose
//! zur Prüfung, ob der GOP-Framebuffer als `Write-Combining (WC)` gemappt ist.
//!
//! Wichtige Hardware-Invariante:
//! - **Kein AVX2/FMA3/SSE4.1:** Alle Integer-SIMD-Kerne nutzen ausschließlich
//!   128-Bit-SSE2 (`paddusb`, `pavgb`) sowie 256-Bit-AVX-1.0-Streaming
//!   (`_mm256_stream_si256` / `vmovntdq`).

pub mod font;
pub mod splash;

#[cfg(target_arch = "x86")]
use core::arch::x86::{
    __m128i, _mm_adds_epu8, _mm_avg_epu8, _mm_loadu_si128, _mm_sfence, _mm_storeu_si128,
};
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::{
    __m128i, _mm_adds_epu8, _mm_avg_epu8, _mm_loadu_si128, _mm_sfence, _mm_storeu_si128,
};

/// Runtime-Umschalter für AVX-1.0-Non-Temporal-Streaming in `x86_64`-Builds ohne globales `+avx`
/// (darf erst auf `true` gesetzt werden, nachdem `CR4.OSXSAVE` und `XCR0 |= 0x7` aktiv sind).
#[cfg(all(target_arch = "x86_64", not(target_feature = "avx")))]
static RUNTIME_AVX_VIDEO: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Aktiviert den Runtime-AVX-Streaming-Pfad nach erfolgter CPU- und `XCR0`-Prüfung.
#[inline]
pub fn set_runtime_avx(enabled: bool) {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx")))]
    {
        RUNTIME_AVX_VIDEO.store(enabled, core::sync::atomic::Ordering::Release);
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "avx"))))]
    {
        let _ = enabled;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn blit_span_nt_avx(mut dst: *mut u32, mut src: *const u32, mut len: usize) {
    use core::arch::x86_64::{_mm256_loadu_si256, _mm256_stream_si256};
    // Skalarer Prolog, bis `dst` exakt 32-Byte-aligned ist (sonst `#GP(0)` bei `vmovntdq`).
    while len > 0 && ((dst as usize) & 31) != 0 {
        unsafe {
            dst.write(src.read());
            dst = dst.add(1);
            src = src.add(1);
        }
        len -= 1;
    }

    // 4× entrollter Streaming-Loop: 32 Pixel = 128 Bytes = 2 Write-Combining-Cachelines.
    while len >= 32 {
        unsafe {
            let v0 = _mm256_loadu_si256(src as *const _);
            let v1 = _mm256_loadu_si256(src.add(8) as *const _);
            let v2 = _mm256_loadu_si256(src.add(16) as *const _);
            let v3 = _mm256_loadu_si256(src.add(24) as *const _);
            _mm256_stream_si256(dst as *mut _, v0);
            _mm256_stream_si256(dst.add(8) as *mut _, v1);
            _mm256_stream_si256(dst.add(16) as *mut _, v2);
            _mm256_stream_si256(dst.add(24) as *mut _, v3);
            dst = dst.add(32);
            src = src.add(32);
        }
        len -= 32;
    }

    // Einzelne 32-Byte-Vektoren (8 Pixel).
    while len >= 8 {
        unsafe {
            let v = _mm256_loadu_si256(src as *const _);
            _mm256_stream_si256(dst as *mut _, v);
            dst = dst.add(8);
            src = src.add(8);
        }
        len -= 8;
    }

    while len > 0 {
        unsafe {
            dst.write(src.read());
            dst = dst.add(1);
            src = src.add(1);
        }
        len -= 1;
    }
}

/// Schreibt einen 32-Bit-Pixel-Span (`src`) ins Framebuffer-Ziel (`dst`).
///
/// - Bei aktivem AVX 1.0 (Compile-Time oder Runtime-Freischaltung nach `OSXSAVE`):
///   256-Bit `_mm256_stream_si256` (`vmovntdq`, 4× entrollt = 128 Bytes/Iteration).
/// - Auf Core 2 Duo / SSE2 ohne AVX (`x86` und `x86_64`):
///   128-Bit `_mm_stream_si128` (`movntdq`, 4× entrollt = 64 Bytes/Iteration).
///
/// Nach einer Serie von `blit_span_nt`-Aufrufen sollte einmalig [`flush_wc`] aufgerufen werden.
///
/// # Safety
/// - `dst` und `src` müssen für mindestens `len` `u32`-Elemente gültig sein.
/// - Die Speicherbereiche dürfen sich nicht überlappen.
#[inline]
#[cfg_attr(all(target_arch = "x86_64", target_feature = "avx"), allow(unused_mut))]
pub unsafe fn blit_span_nt(mut dst: *mut u32, mut src: *const u32, mut len: usize) {
    if len == 0 {
        return;
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
    {
        unsafe { blit_span_nt_avx(dst, src, len) };
    }

    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx")))]
    {
        #[cfg(target_arch = "x86_64")]
        if RUNTIME_AVX_VIDEO.load(core::sync::atomic::Ordering::Acquire) {
            unsafe { blit_span_nt_avx(dst, src, len) };
            return;
        }

        #[cfg(all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ))]
        {
            #[cfg(target_arch = "x86")]
            use core::arch::x86::_mm_stream_si128;
            #[cfg(target_arch = "x86_64")]
            use core::arch::x86_64::_mm_stream_si128;
            // Skalarer Prolog, bis `dst` exakt 16-Byte-aligned ist (sonst `#GP(0)` bei `movntdq`).
            while len > 0 && ((dst as usize) & 15) != 0 {
                unsafe {
                    dst.write(src.read());
                    dst = dst.add(1);
                    src = src.add(1);
                }
                len -= 1;
            }

            // 4× entrollter SSE2-Streaming-Loop: 16 Pixel = 64 Bytes = 1 Cacheline.
            while len >= 16 {
                unsafe {
                    let v0 = _mm_loadu_si128(src as *const __m128i);
                    let v1 = _mm_loadu_si128(src.add(4) as *const __m128i);
                    let v2 = _mm_loadu_si128(src.add(8) as *const __m128i);
                    let v3 = _mm_loadu_si128(src.add(12) as *const __m128i);
                    _mm_stream_si128(dst as *mut __m128i, v0);
                    _mm_stream_si128(dst.add(4) as *mut __m128i, v1);
                    _mm_stream_si128(dst.add(8) as *mut __m128i, v2);
                    _mm_stream_si128(dst.add(12) as *mut __m128i, v3);
                    dst = dst.add(16);
                    src = src.add(16);
                }
                len -= 16;
            }

            while len >= 4 {
                unsafe {
                    let v = _mm_loadu_si128(src as *const __m128i);
                    _mm_stream_si128(dst as *mut __m128i, v);
                    dst = dst.add(4);
                    src = src.add(4);
                }
                len -= 4;
            }
        }

        // Skalarer Epilog (und Fallback ohne SSE2/AVX).
        while len > 0 {
            unsafe {
                dst.write(src.read());
                dst = dst.add(1);
                src = src.add(1);
            }
            len -= 1;
        }
    }
}

/// Streamt ein 2D-Rechteck aus einem RAM-Puffer in den Framebuffer.
///
/// # Safety
/// - `fb_ptr` muss für alle Zeilen `y..y+height` und Spalten `x..x+width` mit `fb_stride` gültig sein.
/// - `src` muss für alle Zeilen `0..height` und Spalten `0..width` mit `src_stride` gültig sein.
/// - Die Speicherbereiche dürfen sich nicht überlappen.
#[allow(clippy::too_many_arguments)]
#[inline]
pub unsafe fn blit_rect_nt(
    fb_ptr: *mut u32,
    fb_stride: usize,
    src: *const u32,
    src_stride: usize,
    width: usize,
    height: usize,
    x: usize,
    y: usize,
) {
    if width == 0 || height == 0 {
        return;
    }
    for row in 0..height {
        let dst_row = unsafe { fb_ptr.add((y + row) * fb_stride + x) };
        let src_row = unsafe { src.add(row * src_stride) };
        unsafe { blit_span_nt(dst_row, src_row, width) };
    }
}

/// Schließt vorangegangene Non-Temporal-Streaming-Stores (`movntdq`/`vmovntdq`) sichtbar ab.
#[inline]
pub fn flush_wc() {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        // SAFETY: `sfence` ist auf x86_64 und SSE2-x86 immer verfügbar.
        unsafe { _mm_sfence() };
    }
}

/// Sättigende kanalweise Byte-Addition (`dst[i] = sat_add_bytes(dst[i], add[i])`).
///
/// Nutzt auf `x86`/`x86_64` SSE2 `_mm_adds_epu8` (`paddusb`, 4 Pixel/Takt, 100 % Core2/Ivy-Bridge-sicher).
///
/// # Safety
/// `dst` und `add` müssen für mindestens `len` `u32`-Elemente gültig sein.
#[inline]
pub unsafe fn add_glow_row_sse2(dst: *mut u32, add: *const u32, len: usize) {
    let mut i = 0;
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    {
        while i + 4 <= len {
            unsafe {
                let d_ptr = dst.add(i) as *mut __m128i;
                let a_ptr = add.add(i) as *const __m128i;
                let dv = _mm_loadu_si128(d_ptr);
                let av = _mm_loadu_si128(a_ptr);
                let sum = _mm_adds_epu8(dv, av);
                _mm_storeu_si128(d_ptr, sum);
            }
            i += 4;
        }
    }
    while i < len {
        unsafe {
            let d = dst.add(i).read();
            let a = add.add(i).read();
            let b0 = (d as u8).saturating_add(a as u8) as u32;
            let b1 = ((d >> 8) as u8).saturating_add((a >> 8) as u8) as u32;
            let b2 = ((d >> 16) as u8).saturating_add((a >> 16) as u8) as u32;
            let b3 = ((d >> 24) as u8).saturating_add((a >> 24) as u8) as u32;
            dst.add(i).write(b0 | (b1 << 8) | (b2 << 16) | (b3 << 24));
        }
        i += 1;
    }
}

/// 50%-Alpha-Mischung zweier Zeilen (`dst[i] = avg_bytes(bg[i], fg[i])`).
///
/// Nutzt auf `x86`/`x86_64` SSE2 `_mm_avg_epu8` (`pavgb`) ohne Entpacken und ohne `/ 255`.
///
/// # Safety
/// `dst`, `bg` und `fg` müssen für mindestens `len` `u32`-Elemente gültig sein.
#[inline]
pub unsafe fn blend_half_row_sse2(dst: *mut u32, bg: *const u32, fg: *const u32, len: usize) {
    let mut i = 0;
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse2"
    ))]
    {
        while i + 4 <= len {
            unsafe {
                let d_ptr = dst.add(i) as *mut __m128i;
                let bv = _mm_loadu_si128(bg.add(i) as *const __m128i);
                let fv = _mm_loadu_si128(fg.add(i) as *const __m128i);
                _mm_storeu_si128(d_ptr, _mm_avg_epu8(bv, fv));
            }
            i += 4;
        }
    }
    while i < len {
        unsafe {
            let b = bg.add(i).read();
            let f = fg.add(i).read();
            let b0 = ((b & 0xFF) + (f & 0xFF) + 1) >> 1;
            let b1 = (((b >> 8) & 0xFF) + ((f >> 8) & 0xFF) + 1) >> 1;
            let b2 = (((b >> 16) & 0xFF) + ((f >> 16) & 0xFF) + 1) >> 1;
            let b3 = (((b >> 24) & 0xFF) + ((f >> 24) & 0xFF) + 1) >> 1;
            dst.add(i).write(b0 | (b1 << 8) | (b2 << 16) | (b3 << 24));
        }
        i += 1;
    }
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

/// Mischt eine Zeile `bg` und `fg` per divisionsfreiem SWAR-Shift-Blending in `dst`.
///
/// # Safety
/// `dst`, `bg` und `fg` müssen für mindestens `len` `u32`-Elemente gültig sein.
#[inline]
pub unsafe fn blend_alpha_row_swar(
    dst: *mut u32,
    bg: *const u32,
    fg: *const u32,
    len: usize,
    alpha: u32,
) {
    if alpha == 0 {
        for i in 0..len {
            unsafe { dst.add(i).write(bg.add(i).read()) };
        }
        return;
    }
    if alpha >= 255 {
        for i in 0..len {
            unsafe { dst.add(i).write(fg.add(i).read()) };
        }
        return;
    }
    let a = alpha + 1;
    let inv = 256 - a;
    for i in 0..len {
        unsafe {
            let b = bg.add(i).read();
            let f = fg.add(i).read();
            let rb = (((b & 0x00FF_00FF) * inv + (f & 0x00FF_00FF) * a) >> 8) & 0x00FF_00FF;
            let g = (((b & 0x0000_FF00) * inv + (f & 0x0000_FF00) * a) >> 8) & 0x0000_FF00;
            dst.add(i).write(rb | g);
        }
    }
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

/// MTRR-Speichertypen gemäß Intel SDM Vol. 3A, Kap. 11.11.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MtrrMemType {
    /// Uncacheable (`0x00`) – sehr langsam für Framebuffer.
    Uc,
    /// Write-Combining (`0x01`) – optimal für GOP-Framebuffer.
    Wc,
    /// Write-Through (`0x04`).
    Wt,
    /// Write-Protect (`0x05`).
    Wp,
    /// Write-Back (`0x06`).
    Wb,
    /// Unbekannter / reservierter Typwert.
    Other(u8),
}

impl MtrrMemType {
    /// Wandelt den 8-Bit-MTRR-Typwert in eine lesbare Variante um.
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Uc,
            1 => Self::Wc,
            4 => Self::Wt,
            5 => Self::Wp,
            6 => Self::Wb,
            other => Self::Other(other),
        }
    }

    /// Kurzer Diagnosename für `boot.log`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Uc => "UC (Uncacheable)",
            Self::Wc => "WC (Write-Combining)",
            Self::Wt => "WT (Write-Through)",
            Self::Wp => "WP (Write-Protect)",
            Self::Wb => "WB (Write-Back)",
            Self::Other(_) => "Unbekannt",
        }
    }
}

/// Ergebnis der x86_64-MTRR-Diagnose für den GOP-Framebuffer.
#[derive(Clone, Copy, Debug)]
pub struct FramebufferCacheInfo {
    /// Ob die CPU MTRRs unterstützt und `IA32_MTRR_DEF_TYPE.E` gesetzt ist.
    pub mtrr_enabled: bool,
    /// Anzahl der Variable-Range-MTRRs (`IA32_MTRR_CAP.VCNT`).
    pub vcnt: u8,
    /// Effektiver Default-MTRR-Speichertyp.
    pub default_type: MtrrMemType,
    /// Effektiver Speichertyp für die Framebuffer-Basisadresse.
    pub fb_type: MtrrMemType,
    /// `true`, wenn ein Variable-Range-MTRR den Bereich `fb_base` abdeckt.
    pub matched_var_range: bool,
    /// Basisadresse des passenden Variable-Range-MTRR (falls vorhanden).
    pub range_base: u64,
    /// Maske des passenden Variable-Range-MTRR (falls vorhanden).
    pub range_mask: u64,
}

#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    not(test),
    any(target_os = "uefi", target_os = "none")
))]
#[inline]
unsafe fn read_msr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((high as u64) << 32) | (low as u64)
}

/// Prüft per `CPUID` und `RDMSR`, ob die Firmware den GOP-/UGA-Framebuffer als
/// `Write-Combining (WC)` in den Variable-Range-MTRRs gemappt hat.
///
/// Auf Host-/Test-Targets liefert diese Funktion `None`, da `RDMSR`
/// Ring 0 erfordert.
pub fn inspect_framebuffer_caching(fb_base: u64, _fb_size: u64) -> Option<FramebufferCacheInfo> {
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(test),
        any(target_os = "uefi", target_os = "none")
    ))]
    {
        // Prüfe CPUID.01H:EDX[12] (MTRR-Unterstützung).
        #[cfg(target_arch = "x86_64")]
        let cpuid1 = core::arch::x86_64::__cpuid(1);
        #[cfg(target_arch = "x86")]
        let cpuid1 = core::arch::x86::__cpuid(1);
        if (cpuid1.edx & (1 << 12)) == 0 {
            return None;
        }

        const IA32_MTRR_CAP: u32 = 0xFE;
        const IA32_MTRR_DEF_TYPE: u32 = 0x2FF;
        const IA32_MTRR_PHYSBASE0: u32 = 0x200;

        let cap = unsafe { read_msr(IA32_MTRR_CAP) };
        let vcnt = (cap & 0xFF) as u8;
        let def_type = unsafe { read_msr(IA32_MTRR_DEF_TYPE) };
        let mtrr_enabled = (def_type & (1 << 11)) != 0;
        let default_type = MtrrMemType::from_u8((def_type & 0xFF) as u8);

        if !mtrr_enabled {
            return Some(FramebufferCacheInfo {
                mtrr_enabled: false,
                vcnt,
                default_type,
                fb_type: MtrrMemType::Uc,
                matched_var_range: false,
                range_base: 0,
                range_mask: 0,
            });
        }

        let mut matched = false;
        let mut matched_type = default_type;
        let mut matched_base = 0u64;
        let mut matched_mask = 0u64;

        // Intel SDM Vorrang bei überlappenden MTRRs: UC > WC > WT/WP/WB.
        let mut best_prio = 255u8;
        let type_prio = |t: u8| -> u8 {
            match t {
                0 => 0, // UC hat höchste Priorität
                1 => 1, // WC
                _ => 2,
            }
        };

        let addr_mask = 0x000F_FFFF_FFFF_F000u64;
        for i in 0..vcnt.min(16) as u32 {
            let base = unsafe { read_msr(IA32_MTRR_PHYSBASE0 + i * 2) };
            let mask = unsafe { read_msr(IA32_MTRR_PHYSBASE0 + i * 2 + 1) };
            if (mask & (1 << 11)) == 0 {
                continue;
            }
            let m = mask & addr_mask;
            let b = base & addr_mask;
            if (fb_base & m) == (b & m) {
                let raw_t = (base & 0xFF) as u8;
                let prio = type_prio(raw_t);
                if !matched || prio < best_prio {
                    matched = true;
                    best_prio = prio;
                    matched_type = MtrrMemType::from_u8(raw_t);
                    matched_base = b;
                    matched_mask = m;
                }
            }
        }

        Some(FramebufferCacheInfo {
            mtrr_enabled: true,
            vcnt,
            default_type,
            fb_type: matched_type,
            matched_var_range: matched,
            range_base: matched_base,
            range_mask: matched_mask,
        })
    }
    #[cfg(not(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(test),
        any(target_os = "uefi", target_os = "none")
    )))]
    {
        let _ = fb_base;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_span_nt_matches_all_alignments_and_lengths() {
        let mut src = [0u32; 160];
        for (i, p) in src.iter_mut().enumerate() {
            *p = 0x0011_2233u32.wrapping_add((i as u32) * 0x0103_0507);
        }
        let mut dst = [0xDEAD_BEEFu32; 160];

        for start_off in 0..16 {
            for len in 0..=129 {
                dst.fill(0xDEAD_BEEF);
                unsafe {
                    blit_span_nt(dst.as_mut_ptr().add(start_off), src.as_ptr(), len);
                }
                flush_wc();
                assert_eq!(&dst[..start_off], &vec![0xDEAD_BEEFu32; start_off][..]);
                assert_eq!(&dst[start_off..start_off + len], &src[..len]);
                if start_off + len < dst.len() {
                    assert_eq!(dst[start_off + len], 0xDEAD_BEEF);
                }
            }
        }
    }

    #[test]
    fn add_glow_row_sse2_matches_scalar_saturating() {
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
        unsafe { add_glow_row_sse2(dst.as_mut_ptr(), add.as_ptr(), dst.len()) };
        assert_eq!(dst, expected);
    }

    #[test]
    fn blend_half_row_sse2_matches_pavgb_rounding() {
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
        unsafe { blend_half_row_sse2(out.as_mut_ptr(), bg.as_ptr(), fg.as_ptr(), out.len()) };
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
    fn blend_alpha_row_swar_close_to_scalar() {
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
            unsafe {
                blend_alpha_row_swar(out.as_mut_ptr(), bg.as_ptr(), fg.as_ptr(), out.len(), alpha);
            }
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
}
