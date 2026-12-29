//! Kompakter `#![no_std]`-Fixpunkt-SDF- & Scanline-Coverage-Rasterizer für `FGF v1.0`.
//!
//! - `rasterize_segments_sdf_q4`: Rein ganzzahliger `1/16 px`-SDF-Rasterizer für [`BootFgfDecoder`]
//!   (`0 B` Heap, `0` `f32`).
//! - `rasterize_edges_winding`: Non-Zero-Winding- & Stroke-Rasterizer für [`KernelFgfDecoder`]
//!   (`4×` vertikales Subpixel-Anti-Aliasing).

#![forbid(unsafe_code)]

use super::tier1::SegQ4;
#[cfg(any(feature = "tier2", test))]
use super::tier3::FgfEdgeF32;

/// Berechnet den quadrierten Abstand `(1/16 px)²` eines Punkts `(px, py)` zum Segment `seg`.
#[inline]
pub fn dist_sq_seg_q4(px: i32, py: i32, seg: SegQ4) -> u32 {
    let pax = (px - seg.ax) as i64;
    let pay = (py - seg.ay) as i64;
    let bax = (seg.bx - seg.ax) as i64;
    let bay = (seg.by - seg.ay) as i64;
    let len_sq = bax * bax + bay * bay;
    let (ex, ey) = if len_sq == 0 {
        (pax, pay)
    } else {
        let dot = pax * bax + pay * bay;
        if dot <= 0 {
            (pax, pay)
        } else if dot >= len_sq {
            (pax - bax, pay - bay)
        } else {
            let t_q8 = ((dot << 8) / len_sq).clamp(0, 256);
            (pax - ((bax * t_q8) >> 8), pay - ((bay * t_q8) >> 8))
        }
    };
    let d2 = ex * ex + ey * ey;
    if d2 > u32::MAX as i64 {
        u32::MAX
    } else {
        d2 as u32
    }
}

/// Rastert `SegQ4`-Segmente in einen 8-Bit-Alpha-Puffer (`width * height`) in reiner
/// Integer-Fixpunkt-Arithmetik (`0 B` Heap, `0` `f32`).
pub fn rasterize_segments_sdf_q4(
    segs: &[SegQ4],
    stroke_r_q4: i32,
    width: usize,
    height: usize,
    out_alpha: &mut [u8],
) -> usize {
    if segs.is_empty() || width == 0 || height == 0 || out_alpha.len() < width * height {
        return 0;
    }
    let inner_r = stroke_r_q4.max(4);
    let outer_r = inner_r + 16; // 1.0 px AA-Kante
    let inner_sq = (inner_r as i64 * inner_r as i64) as u32;
    let outer_sq = (outer_r as i64 * outer_r as i64) as u32;
    let mut covered = 0usize;

    for y in 0..height {
        let py = (y as i32) * 16 + 8;
        let row_off = y * width;
        for x in 0..width {
            let px = (x as i32) * 16 + 8;
            let mut min_d2 = u32::MAX;
            for &seg in segs {
                let d2 = dist_sq_seg_q4(px, py, seg);
                if d2 < min_d2 {
                    min_d2 = d2;
                    if min_d2 <= inner_sq {
                        break;
                    }
                }
            }
            let a = if min_d2 <= inner_sq {
                255u8
            } else if min_d2 >= outer_sq {
                0u8
            } else {
                let num = (outer_sq - min_d2) as u64 * 255;
                let den = (outer_sq - inner_sq).max(1) as u64;
                (num / den).min(255) as u8
            };
            if a > 0 {
                covered += 1;
                if a > out_alpha[row_off + x] {
                    out_alpha[row_off + x] = a;
                }
            }
        }
    }
    covered
}

/// Rastert geschlossene `FgfEdgeF32`-Konturen (Non-Zero Winding) und optionale `stroke_r > 0`-Kanten
/// mit `4×`-Subpixel-AA in einen 8-Bit-Coverage-Puffer (`width * height`).
#[cfg(any(feature = "tier2", test))]
#[allow(clippy::too_many_arguments)]
pub fn rasterize_edges_winding(
    edges: &[FgfEdgeF32],
    scale: f32,
    tx: f32,
    ty: f32,
    y_axis_down: bool,
    width: usize,
    height: usize,
    out_alpha: &mut [u8],
) -> usize {
    if edges.is_empty() || width == 0 || height == 0 || out_alpha.len() < width * height {
        return 0;
    }
    let h_f = height as f32;
    let map_y = |vy: f32| -> f32 {
        if y_axis_down {
            vy * scale + ty
        } else {
            h_f - (vy * scale + ty)
        }
    };

    let mut covered = 0usize;
    for y in 0..height {
        let row_off = y * width;
        for x in 0..width {
            let mut hits = 0u32;
            let px = x as f32 + 0.5;
            for sub in 0..4 {
                let py = y as f32 + (sub as f32 + 0.5) * 0.25;
                let mut winding = 0i32;
                let mut stroke_hit = false;
                for e in edges {
                    let ax = e.x0 * scale + tx;
                    let ay = map_y(e.y0);
                    let bx = e.x1 * scale + tx;
                    let by = map_y(e.y1);
                    if e.stroke_r > 0.0 {
                        let r = (e.stroke_r * scale).max(0.55);
                        let dx = bx - ax;
                        let dy = by - ay;
                        let lsq = dx * dx + dy * dy;
                        let t = if lsq > 1e-6 {
                            (((px - ax) * dx + (py - ay) * dy) / lsq).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let ex = px - (ax + dx * t);
                        let ey = py - (ay + dy * t);
                        if ex * ex + ey * ey <= r * r {
                            stroke_hit = true;
                            break;
                        }
                    } else if (ay <= py && by > py) || (by <= py && ay > py) {
                        let t = (py - ay) / (by - ay);
                        let ix = ax + t * (bx - ax);
                        if ix < px {
                            if by > ay {
                                winding += 1;
                            } else {
                                winding -= 1;
                            }
                        }
                    }
                }
                if stroke_hit || winding != 0 {
                    hits += 1;
                }
            }
            if hits > 0 {
                let a = ((hits * 255) / 4) as u8;
                if a > out_alpha[row_off + x] {
                    out_alpha[row_off + x] = a;
                }
                covered += 1;
            }
        }
    }
    covered
}
