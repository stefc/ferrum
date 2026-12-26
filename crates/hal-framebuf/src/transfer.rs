//! Dual-ISA Non-Temporal-Streaming (WC-VRAM) und gecachte RAM-Transferroutinen.
//!
//! Hardware-Invariante:
//! - Auf `x86_64` mit `+avx` (Compile-Time) oder nach `set_runtime_avx(true)`
//!   (nach `CR4.OSXSAVE` + `XCR0 |= 0x7`): 256-Bit `_mm256_stream_si256` (`vmovntdq`).
//! - Auf `x86` (`BOOTIA32.EFI`) und `x86_64` ohne AVX (`kernel.a1181`):
//!   128-Bit `_mm_stream_si128` (`movntdq`).
//! - **Kein SSE4.1, kein AVX2, kein FMA3.**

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

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn fill_span_nt_avx(mut dst: *mut u32, packed_px: u32, mut len: usize) {
    use core::arch::x86_64::{_mm256_set1_epi32, _mm256_stream_si256};
    // Skalarer Prolog, bis `dst` exakt 32-Byte-aligned ist (sonst `#GP(0)` bei `vmovntdq`).
    while len > 0 && ((dst as usize) & 31) != 0 {
        unsafe {
            dst.write(packed_px);
            dst = dst.add(1);
        }
        len -= 1;
    }

    let v = _mm256_set1_epi32(packed_px as i32);

    // 4× entrollter Streaming-Loop: 32 Pixel = 128 Bytes = 2 Write-Combining-Cachelines.
    while len >= 32 {
        unsafe {
            _mm256_stream_si256(dst as *mut _, v);
            _mm256_stream_si256(dst.add(8) as *mut _, v);
            _mm256_stream_si256(dst.add(16) as *mut _, v);
            _mm256_stream_si256(dst.add(24) as *mut _, v);
            dst = dst.add(32);
        }
        len -= 32;
    }

    while len >= 8 {
        unsafe {
            _mm256_stream_si256(dst as *mut _, v);
            dst = dst.add(8);
        }
        len -= 8;
    }

    while len > 0 {
        unsafe {
            dst.write(packed_px);
            dst = dst.add(1);
        }
        len -= 1;
    }
}

/// Schreibt einen 32-Bit-Pixel-Span (`src`) per Non-Temporal-Streaming ins Framebuffer-Ziel (`dst`).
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
            use core::arch::x86::{__m128i, _mm_loadu_si128, _mm_stream_si128};
            #[cfg(target_arch = "x86_64")]
            use core::arch::x86_64::{__m128i, _mm_loadu_si128, _mm_stream_si128};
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

/// Füllt einen 32-Bit-Pixel-Span (`len`) per Non-Temporal-Streaming mit `packed_px`.
///
/// Nach einer Serie von `fill_span_nt`-Aufrufen sollte einmalig [`flush_wc`] aufgerufen werden.
///
/// # Safety
/// - `dst` muss für mindestens `len` `u32`-Elemente gültig sein.
#[inline]
#[cfg_attr(all(target_arch = "x86_64", target_feature = "avx"), allow(unused_mut))]
pub unsafe fn fill_span_nt(mut dst: *mut u32, packed_px: u32, mut len: usize) {
    if len == 0 {
        return;
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
    {
        unsafe { fill_span_nt_avx(dst, packed_px, len) };
    }

    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx")))]
    {
        #[cfg(target_arch = "x86_64")]
        if RUNTIME_AVX_VIDEO.load(core::sync::atomic::Ordering::Acquire) {
            unsafe { fill_span_nt_avx(dst, packed_px, len) };
            return;
        }

        #[cfg(all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ))]
        {
            #[cfg(target_arch = "x86")]
            use core::arch::x86::{__m128i, _mm_set1_epi32, _mm_stream_si128};
            #[cfg(target_arch = "x86_64")]
            use core::arch::x86_64::{__m128i, _mm_set1_epi32, _mm_stream_si128};
            // Skalarer Prolog, bis `dst` exakt 16-Byte-aligned ist (sonst `#GP(0)` bei `movntdq`).
            while len > 0 && ((dst as usize) & 15) != 0 {
                unsafe {
                    dst.write(packed_px);
                    dst = dst.add(1);
                }
                len -= 1;
            }

            // SAFETY: SSE2 ist durch `target_feature = "sse2"` garantiert.
            let v = unsafe { _mm_set1_epi32(packed_px as i32) };

            // 4× entrollter SSE2-Streaming-Loop: 16 Pixel = 64 Bytes = 1 Cacheline.
            while len >= 16 {
                unsafe {
                    _mm_stream_si128(dst as *mut __m128i, v);
                    _mm_stream_si128(dst.add(4) as *mut __m128i, v);
                    _mm_stream_si128(dst.add(8) as *mut __m128i, v);
                    _mm_stream_si128(dst.add(12) as *mut __m128i, v);
                    dst = dst.add(16);
                }
                len -= 16;
            }

            while len >= 4 {
                unsafe {
                    _mm_stream_si128(dst as *mut __m128i, v);
                    dst = dst.add(4);
                }
                len -= 4;
            }
        }

        // Skalarer Epilog (und Fallback ohne SSE2/AVX).
        while len > 0 {
            unsafe {
                dst.write(packed_px);
                dst = dst.add(1);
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

/// Füllt ein 2D-Rechteck im Framebuffer per Non-Temporal-Streaming mit `packed_px`.
///
/// # Safety
/// - `fb_ptr` muss für alle Zeilen `y..y+height` und Spalten `x..x+width` mit `fb_stride` gültig sein.
#[inline]
pub unsafe fn fill_rect_nt(
    fb_ptr: *mut u32,
    fb_stride: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    packed_px: u32,
) {
    if width == 0 || height == 0 {
        return;
    }
    for row in 0..height {
        let dst_row = unsafe { fb_ptr.add((y + row) * fb_stride + x) };
        unsafe { fill_span_nt(dst_row, packed_px, width) };
    }
}

/// Schließt vorangegangene Non-Temporal-Streaming-Stores (`movntdq`/`vmovntdq`) sichtbar ab.
#[inline]
pub fn flush_wc() {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        use core::arch::x86::_mm_sfence;
        #[cfg(target_arch = "x86_64")]
        use core::arch::x86_64::_mm_sfence;
        // SAFETY: `sfence` ist auf x86_64 und SSE2-x86 immer verfügbar.
        unsafe { _mm_sfence() };
    }
}

/// Kopiert einen 32-Bit-Pixel-Span im normalen Write-Back-RAM (`copy_from_slice`).
#[inline]
pub fn copy_span_cached(dst: &mut [u32], src: &[u32]) {
    let len = dst.len().min(src.len());
    dst[..len].copy_from_slice(&src[..len]);
}

/// Füllt einen 32-Bit-Pixel-Span im normalen Write-Back-RAM (`slice::fill`).
#[inline]
pub fn fill_span_cached(dst: &mut [u32], packed_px: u32) {
    dst.fill(packed_px);
}

/// Kopiert ein 2D-Rechteck zwischen zwei Write-Back-RAM-Puffern (mit Bounds-Clipping).
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn copy_rect_cached(
    dst: &mut [u32],
    dst_stride: usize,
    dst_x: usize,
    dst_y: usize,
    src: &[u32],
    src_stride: usize,
    width: usize,
    height: usize,
) {
    if width == 0 || height == 0 || dst_stride == 0 || src_stride == 0 {
        return;
    }
    for row in 0..height {
        let Some(dst_start) = (dst_y + row)
            .checked_mul(dst_stride)
            .and_then(|o| o.checked_add(dst_x))
        else {
            break;
        };
        let Some(src_start) = row.checked_mul(src_stride) else {
            break;
        };
        if dst_start >= dst.len() || src_start >= src.len() {
            break;
        }
        let max_w = width.min(dst.len() - dst_start).min(src.len() - src_start);
        dst[dst_start..dst_start + max_w].copy_from_slice(&src[src_start..src_start + max_w]);
    }
}

/// Füllt ein 2D-Rechteck in einem Write-Back-RAM-Puffer (mit Bounds-Clipping).
#[inline]
pub fn fill_rect_cached(
    dst: &mut [u32],
    dst_stride: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    packed_px: u32,
) {
    if width == 0 || height == 0 || dst_stride == 0 {
        return;
    }
    for row in 0..height {
        let Some(start) = (y + row)
            .checked_mul(dst_stride)
            .and_then(|o| o.checked_add(x))
        else {
            break;
        };
        if start >= dst.len() {
            break;
        }
        let end = start.saturating_add(width).min(dst.len());
        dst[start..end].fill(packed_px);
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
    fn fill_span_nt_matches_all_alignments_and_lengths() {
        let mut dst = [0xDEAD_BEEFu32; 160];
        let color = 0x00CA_FE42u32;

        for start_off in 0..16 {
            for len in 0..=129 {
                dst.fill(0xDEAD_BEEF);
                unsafe {
                    fill_span_nt(dst.as_mut_ptr().add(start_off), color, len);
                }
                flush_wc();
                assert_eq!(&dst[..start_off], &vec![0xDEAD_BEEFu32; start_off][..]);
                assert!(dst[start_off..start_off + len].iter().all(|&p| p == color));
                if start_off + len < dst.len() {
                    assert_eq!(dst[start_off + len], 0xDEAD_BEEF);
                }
            }
        }
    }
}
