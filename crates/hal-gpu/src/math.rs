//! `#![no_std]`-Mathematik & Apple-Continuous-Curvature-SDF (`L4`-Superellipse).
//!
//! 100 % ohne `std` und Ivy-Bridge-sicher (nur SSE2 `_mm_sqrt_ss` bzw.
//! Newton-Raphson-Fallback).

/// Schnelle, genaue Quadratwurzel für `f32` in `#![no_std]`.
#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let v = core::arch::x86_64::_mm_set_ss(x);
        core::arch::x86_64::_mm_cvtss_f32(core::arch::x86_64::_mm_sqrt_ss(v))
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        // Newton-Raphson-Iteration (6 Schritte reichen für volle `f32`-Präzision).
        let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1FBD_1DF5);
        for _ in 0..6 {
            y = 0.5 * (y + x / y);
        }
        y
    }
}

#[inline]
pub const fn abs_f32(x: f32) -> f32 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

#[inline]
pub const fn max_f32(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

#[inline]
pub const fn min_f32(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

#[inline]
pub const fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// Rundet `x` kaufmännisch auf den nächsten `i32`.
#[inline]
pub const fn round_f32_to_i32(x: f32) -> i32 {
    if x >= 0.0 {
        (x + 0.5) as i32
    } else {
        (x - 0.5) as i32
    }
}

/// Euklid-normierte $G^2$-stetige Apple-Mac-mini-Squircle-SDF (`L4`-Superellipse).
///
/// - `px`, `py`: Koordinate relativ zum Panel-Zentrum.
/// - `half_w`, `half_h`: Halbe Panel-Breite und -Höhe.
/// - `radius`: Eckradius ($R_c = 30\text{ px}$ Non-Retina / $60\text{ px}$ Retina).
/// - Rückgabe: `< 0` innerhalb des Panels, `0` exakt auf der Außenkante, `> 0` außerhalb.
#[inline]
pub fn sdf_apple_squircle_euclid(px: f32, py: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let qx = abs_f32(px) - (half_w - radius);
    let qy = abs_f32(py) - (half_h - radius);

    // Entlang der geraden Seitenflanken exakt `max(qx, qy) - radius`.
    if qx <= 0.0 || qy <= 0.0 {
        return max_f32(qx, qy) - radius;
    }

    // In den vier Außenecken: L4-Norm ohne `pow()` über zwei `sqrt`.
    let qx2 = qx * qx;
    let qy2 = qy * qy;
    let qx4 = qx2 * qx2;
    let qy4 = qy2 * qy2;
    let norm4 = sqrt_f32(sqrt_f32(qx4 + qy4));
    if norm4 < 1.0e-5 {
        return -radius;
    }
    let norm4_3 = norm4 * norm4 * norm4;
    let gx = (qx * qx2) / norm4_3;
    let gy = (qy * qy2) / norm4_3;
    let grad_len = max_f32(sqrt_f32(gx * gx + gy * gy), 1.0e-4);
    (norm4 - radius) / grad_len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_squircle_sdf_sign_and_edges() {
        let hw = 600.0;
        let hh = 364.0;
        let r = 30.0;
        // Zentrum liegt tief im Inneren.
        assert!(sdf_apple_squircle_euclid(0.0, 0.0, hw, hh, r) < -300.0);
        // Mitte der rechten Kante liegt exakt bei 0.
        assert!(abs_f32(sdf_apple_squircle_euclid(hw, 0.0, hw, hh, r)) < 0.01);
        // Äußerste Rechteck-Ecke liegt klar außerhalb (> 0).
        assert!(sdf_apple_squircle_euclid(hw, hh, hw, hh, r) > 5.0);
        // Übergangspunkt zwischen Gerade und L4-Bogen liegt exakt bei 0.
        assert!(abs_f32(sdf_apple_squircle_euclid(hw - r, hh, hw, hh, r)) < 0.01);
    }
}
