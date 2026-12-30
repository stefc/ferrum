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

/// Kompakte `#![no_std]`-Quadratwurzel (`0` `unsafe`, 3 Newton-Schritte, `f32`-Genauigkeit).
#[cfg(any(feature = "tier2", test))]
#[inline]
fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1FC0_0000);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    0.5 * (y + x / y)
}

/// Berechnet die Auswärtsnormale `(nx, ny)` einer gerichteten Kante `(x0, y0) -> (x1, y1)`.
///
/// Für TrueType-Konturen (`y_axis_down == false`, Außenkontur CW, Loch CCW) zeigt
/// `(-dy, +dx) / L` sowohl bei Außenkonturen als auch bei Innenlöchern ins Material nach außen.
#[cfg(any(feature = "tier2", test))]
#[inline]
fn edge_outward_normal(e: &FgfEdgeF32, y_axis_down: bool) -> (f32, f32) {
    let dx = e.x1 - e.x0;
    let dy = e.y1 - e.y0;
    let len = sqrt_f32(dx * dx + dy * dy);
    if len <= 1e-5 {
        return (0.0, 0.0);
    }
    let inv = 1.0 / len;
    if y_axis_down {
        (dy * inv, -dx * inv)
    } else {
        (-dy * inv, dx * inv)
    }
}

/// Verschiebt einen Vertex zwischen zwei Kanten-Normalen per Miter-Join (mit Miter-Limit `1.6`).
#[cfg(any(feature = "tier2", test))]
#[inline]
fn miter_offset(n_prev: (f32, f32), n_cur: (f32, f32), delta_v: f32, delta_h: f32) -> (f32, f32) {
    let d_prev = delta_v * n_prev.0.abs() + delta_h * n_prev.1.abs();
    let d_cur = delta_v * n_cur.0.abs() + delta_h * n_cur.1.abs();
    let d_avg = 0.5 * (d_prev + d_cur);
    let bx = n_prev.0 + n_cur.0;
    let by = n_prev.1 + n_cur.1;
    let blen = sqrt_f32(bx * bx + by * by);
    if blen <= 1e-4 {
        return (n_cur.0 * d_cur, n_cur.1 * d_cur);
    }
    let dot = (n_prev.0 * n_cur.0 + n_prev.1 * n_cur.1).clamp(-1.0, 1.0);
    let denom = (1.0 + dot).max(0.25);
    let mut scale = d_avg / denom;
    let max_scale = (d_avg * 1.6) / (blen * 0.5).max(0.25);
    if scale > max_scale {
        scale = max_scale;
    }
    (bx * scale, by * scale)
}

/// Analytische Kontur-Normalen-Aufdickung für geschlossene Umrisse (`FGF_SPEC.md` §5.1).
///
/// Verschiebt geschlossene Subpaths (`stroke_r == 0.0`) symmetrisch um `(delta_v, delta_h)`
/// in Design-Einheiten ohne Heap-Allokation (`0 B` Heap) und vergrößert offene `stroke_r`-Kanten
/// proportional. Bewahrt die horizontale Zentrierung und hält Punzen (`e`, `a`, `o`, `8`) sauber offen.
#[cfg(any(feature = "tier2", test))]
#[inline(never)]
pub fn embolden_closed_edges(
    edges: &mut [FgfEdgeF32],
    delta_v: f32,
    delta_h: f32,
    y_axis_down: bool,
) {
    if edges.is_empty() || (delta_v.abs() < 1e-4 && delta_h.abs() < 1e-4) {
        return;
    }
    let mut i = 0usize;
    let n_total = edges.len();
    while i < n_total {
        if edges[i].stroke_r > 0.0 {
            edges[i].stroke_r = (edges[i].stroke_r + delta_v.max(delta_h)).max(1.0);
            i += 1;
            continue;
        }
        // Zusammenhängenden geschlossenen Subpath [start..end) finden
        let start = i;
        let sx = edges[start].x0;
        let sy = edges[start].y0;
        let mut end = start + 1;
        while end < n_total && edges[end].stroke_r <= 0.0 {
            let prev = &edges[end - 1];
            let cur = &edges[end];
            let connected = (prev.x1 - cur.x0).abs() < 0.25 && (prev.y1 - cur.y0).abs() < 0.25;
            if !connected {
                break;
            }
            let closed_prev = (prev.x1 - sx).abs() < 0.25 && (prev.y1 - sy).abs() < 0.25;
            if closed_prev {
                break;
            }
            end += 1;
        }
        let sub_len = end - start;
        let is_closed = sub_len >= 3
            && (edges[end - 1].x1 - sx).abs() < 0.25
            && (edges[end - 1].y1 - sy).abs() < 0.25;
        if is_closed {
            let first_n = edge_outward_normal(&edges[start], y_axis_down);
            let last_n = edge_outward_normal(&edges[end - 1], y_axis_down);
            let (ox0, oy0) = miter_offset(last_n, first_n, delta_v, delta_h);

            let mut prev_n = first_n;
            let mut prev_ox = ox0;
            let mut prev_oy = oy0;

            for k in 0..sub_len {
                let idx = start + k;
                let (next_ox, next_oy, next_n) = if k + 1 < sub_len {
                    let nn = edge_outward_normal(&edges[idx + 1], y_axis_down);
                    let (ox, oy) = miter_offset(prev_n, nn, delta_v, delta_h);
                    (ox, oy, nn)
                } else {
                    (ox0, oy0, first_n)
                };
                edges[idx].x0 += prev_ox;
                edges[idx].y0 += prev_oy;
                edges[idx].x1 += next_ox;
                edges[idx].y1 += next_oy;
                prev_n = next_n;
                prev_ox = next_ox;
                prev_oy = next_oy;
            }
        }
        i = end;
    }
}

/// Rastert geschlossene `FgfEdgeF32`-Konturen (Non-Zero Winding) und optionale `stroke_r > 0`-Kanten
/// per Scanline-vorgefiltertem **`ss × ss` Super-Sampling-Anti-Aliasing** (`4×4` Non-Retina = `17`
/// Graustufen, `2×2` Retina) in einen 8-Bit-Coverage-Puffer (`width * height`).
#[cfg(any(feature = "tier2", test))]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn rasterize_edges_ssaa(
    edges: &[FgfEdgeF32],
    scale: f32,
    tx: f32,
    ty: f32,
    y_axis_down: bool,
    width: usize,
    height: usize,
    ss: usize,
    out_alpha: &mut [u8],
) -> usize {
    if edges.is_empty() || width == 0 || height == 0 || out_alpha.len() < width * height {
        return 0;
    }
    let ss = ss.clamp(1, 4);
    let inv_ss = 1.0 / ss as f32;
    let ss_total = (ss * ss) as u32;
    let h_f = height as f32;
    let map_y = |vy: f32| -> f32 {
        if y_axis_down {
            vy * scale + ty
        } else {
            h_f - (vy * scale + ty)
        }
    };

    let mut has_closed = false;
    let mut has_strokes = false;
    for e in edges {
        if e.stroke_r > 0.0 {
            has_strokes = true;
        } else {
            has_closed = true;
        }
    }

    let mut covered = 0usize;

    // Pass 1: Scanline-vorgefiltertes ss×ss-SSAA (Non-Zero Winding, 0 Divisionen in der X-Schleife).
    if has_closed {
        let mut hits_x = [(0.0f32, 0i8); 64];
        let mut row_hits = [0u8; 64];
        for y in 0..height {
            let row_off = y * width;
            // Chunk-Unterstützung für sehr breite Zellen (> 64 px), Normalfall 1 Durchlauf.
            let mut x_chunk = 0usize;
            while x_chunk < width {
                let chunk_w = (width - x_chunk).min(row_hits.len());
                row_hits[..chunk_w].fill(0);

                for sy in 0..ss {
                    let py = y as f32 + (sy as f32 + 0.5) * inv_ss;
                    let mut n_hits = 0usize;
                    for e in edges {
                        if e.stroke_r > 0.0 {
                            continue;
                        }
                        let ay = map_y(e.y0);
                        let by = map_y(e.y1);
                        if (ay <= py && by > py) || (by <= py && ay > py) {
                            let ax = e.x0 * scale + tx;
                            let bx = e.x1 * scale + tx;
                            let t = (py - ay) / (by - ay);
                            let ix = ax + t * (bx - ax);
                            let dir = if by > ay { 1i8 } else { -1i8 };
                            if n_hits < hits_x.len() {
                                hits_x[n_hits] = (ix, dir);
                                n_hits += 1;
                            }
                        }
                    }
                    if n_hits == 0 {
                        continue;
                    }
                    // Insertion-Sort (stack-sicher, kein driftsort!).
                    for a in 1..n_hits {
                        let key = hits_x[a];
                        let mut b = a;
                        while b > 0 && hits_x[b - 1].0 > key.0 {
                            hits_x[b] = hits_x[b - 1];
                            b -= 1;
                        }
                        hits_x[b] = key;
                    }
                    let mut k = 0usize;
                    let mut winding = 0i32;
                    for (lx, cell_hits) in row_hits.iter_mut().enumerate().take(chunk_w) {
                        let gx = (x_chunk + lx) as f32;
                        for sx in 0..ss {
                            let px = gx + (sx as f32 + 0.5) * inv_ss;
                            while k < n_hits && hits_x[k].0 < px {
                                winding += hits_x[k].1 as i32;
                                k += 1;
                            }
                            if winding != 0 {
                                *cell_hits = cell_hits.saturating_add(1);
                            }
                        }
                    }
                }

                for lx in 0..chunk_w {
                    let h = row_hits[lx] as u32;
                    if h > 0 {
                        let a = ((h * 255 + ss_total / 2) / ss_total).min(255) as u8;
                        let dst = &mut out_alpha[row_off + x_chunk + lx];
                        if a > *dst {
                            *dst = a;
                        }
                        covered += 1;
                    }
                }
                x_chunk += chunk_w;
            }
        }
    }

    // Pass 2: Offene analytische Stroke-Kanten (`stroke_r > 0`) mit linearem 1.0-px-SDF-AA.
    if has_strokes {
        for y in 0..height {
            let py = y as f32 + 0.5;
            let row_off = y * width;
            for x in 0..width {
                let px = x as f32 + 0.5;
                let mut best_a = 0u8;
                for e in edges {
                    if e.stroke_r <= 0.0 {
                        continue;
                    }
                    let ax = e.x0 * scale + tx;
                    let ay = map_y(e.y0);
                    let bx = e.x1 * scale + tx;
                    let by = map_y(e.y1);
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
                    let d = sqrt_f32(ex * ex + ey * ey);
                    let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        let a = (cov * 255.0 + 0.5).min(255.0) as u8;
                        if a > best_a {
                            best_a = a;
                        }
                    }
                }
                if best_a > 0 {
                    let dst = &mut out_alpha[row_off + x];
                    if best_a > *dst {
                        *dst = best_a;
                    }
                    covered += 1;
                }
            }
        }
    }

    covered
}

/// Rastert geschlossene `FgfEdgeF32`-Konturen (Non-Zero Winding) und optionale `stroke_r > 0`-Kanten
/// mit vollem `4×4`-Subpixel-AA in einen 8-Bit-Coverage-Puffer (`width * height`).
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
    rasterize_edges_ssaa(
        edges,
        scale,
        tx,
        ty,
        y_axis_down,
        width,
        height,
        4,
        out_alpha,
    )
}
