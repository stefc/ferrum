//! `[E8]` Live-Telemetrie-Footer & pulsierende Session-Status-LED `●`
//! (10-Hz-Partial-Update ausschließlich im unteren Footer-Band).

use core::fmt::Write;

use ferrum_common::pixel::pack_rgb;
use ferrum_common::FramebufferInfo;
use ferrum_hal::framebuf::{blit_span_nt, flush_wc};
use ferrum_hal::gpu::math::{clamp_f32, max_f32, sqrt_f32};
use ferrum_hal::gpu::shaders::{cos_2pi_01, paper_grain_i32};
use ferrum_hal::gpu::LightingRig;

use crate::graphics::atlas::GlyphAtlas;
use crate::tty::{CompassDir, TtySessionState};

/// Kompakter Stack-Textpuffer ohne Heap.
struct FooterBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FooterBuf<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for FooterBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

/// Live-Snapshot für das 10-Hz-Footer-Update.
#[derive(Clone, Copy, Debug)]
pub struct FooterTelemetry {
    pub uptime_ms: u64,
    /// Auf Vielfache von `5 ms` aufgerundete Bootdauer (unten links neben Uptime).
    pub boot_duration_5ms: u64,
    pub tsc_mhz: u64,
    pub free_ram_mib: u64,
    pub heap_used_kib: u64,
    pub fps: u32,
    pub frame_us: u64,
    pub is_wc: bool,
    pub local_weekday: &'static str,
    pub local_hour: u8,
    pub local_min: u8,
    pub tz_abbr: &'static str,
    /// Dekodiertes H3-Zellzentrum `(lat_deg, lng_deg)` (`None` = unbekannt).
    pub geo_coord: Option<(f32, f32)>,
    pub is_day: bool,
    pub hda_playing: bool,
    pub com1_ready: bool,
    pub session_state: TtySessionState,
    /// Aktive Kompass-Session (`North` = voller Telemetrie-Footer + Windrose, sonst nur Windrose).
    pub active_dir: Option<CompassDir>,
    /// Bitmaske belegter Session-Slots (Bit `dir.index()` = 1).
    pub occupied_mask: u8,
    /// Aktuelle Rahmenbreite in Pixeln (`11.5 * scale` normal, `3.0 * scale` fullscreen).
    pub bezel_px: usize,
}

/// Formatiert eine kompakte Koordinate (`53.6N,10.0E`) ohne Vorzeichen dank Hemisphären-Suffix.
/// Gibt leer zurück, wenn keine Koordinate vorliegt (damit kein doppeltes `"UTC UTC"` entsteht).
fn fmt_compact_geo(out: &mut FooterBuf<24>, coord: Option<(f32, f32)>) {
    let Some((lat, lng)) = coord else {
        return;
    };
    let lat_ns = if lat >= 0.0 { 'N' } else { 'S' };
    let lng_ew = if lng >= 0.0 { 'E' } else { 'W' };
    let lat_t = ((if lat < 0.0 { -lat } else { lat }) * 10.0 + 0.5) as u32;
    let lng_t = ((if lng < 0.0 { -lng } else { lng }) * 10.0 + 0.5) as u32;
    let _ = write!(
        out,
        "{}.{}{},{}.{}{}",
        lat_t / 10,
        lat_t % 10,
        lat_ns,
        lng_t / 10,
        lng_t % 10,
        lng_ew
    );
}

fn led_color(state: TtySessionState) -> [f32; 3] {
    match state {
        TtySessionState::Idle => [0.28, 0.91, 0.59],
        TtySessionState::Working => [1.00, 0.72, 0.28],
        TtySessionState::Blocked => [0.42, 0.74, 1.00],
        TtySessionState::Done => [0.55, 1.00, 0.78],
        TtySessionState::Fault => [0.78, 0.44, 1.00],
    }
}

/// Zeichnet eine leuchtende SDF-Status-LED `●` direkt in `footer_rgb`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_status_led(
    buf: &mut [u32],
    stride_px: usize,
    band_h: usize,
    cx: f32,
    cy: f32,
    radius: f32,
    color: [f32; 3],
    pulse: f32,
) {
    let glow_r = radius * 2.6;
    let x0 = max_f32(cx - glow_r, 0.0) as usize;
    let y0 = max_f32(cy - glow_r, 0.0) as usize;
    let x1 = (cx + glow_r + 1.0) as usize;
    let y1 = ((cy + glow_r + 1.0) as usize).min(band_h);
    let gain = 0.72 + 0.28 * pulse;

    for y in y0..y1 {
        let row = y * stride_px;
        let dy = (y as f32 + 0.5) - cy;
        for x in x0..x1 {
            if row + x >= buf.len() {
                break;
            }
            let dx = (x as f32 + 0.5) - cx;
            let dist = sqrt_f32(dx * dx + dy * dy);
            let bg = buf[row + x];
            let mut br = ((bg >> 16) & 0xFF) as f32 / 255.0;
            let mut bg_g = ((bg >> 8) & 0xFF) as f32 / 255.0;
            let mut bb = (bg & 0xFF) as f32 / 255.0;

            if dist <= radius + 0.5 {
                let cov = clamp_f32(radius + 0.5 - dist, 0.0, 1.0);
                let hi = clamp_f32(1.0 - dist / max_f32(radius, 1.0), 0.0, 1.0);
                let cr = clamp_f32(color[0] * gain + hi * 0.28, 0.0, 1.0);
                let cg = clamp_f32(color[1] * gain + hi * 0.28, 0.0, 1.0);
                let cb = clamp_f32(color[2] * gain + hi * 0.28, 0.0, 1.0);
                br = br * (1.0 - cov) + cr * cov;
                bg_g = bg_g * (1.0 - cov) + cg * cov;
                bb = bb * (1.0 - cov) + cb * cov;
            } else if dist < glow_r {
                let t = clamp_f32(1.0 - (dist - radius) / (glow_r - radius), 0.0, 1.0);
                let g = t * t * 0.45 * gain;
                br = clamp_f32(br + color[0] * g, 0.0, 1.0);
                bg_g = clamp_f32(bg_g + color[1] * g, 0.0, 1.0);
                bb = clamp_f32(bb + color[2] * g, 0.0, 1.0);
            }
            let ir = (br * 255.0 + 0.5) as u32;
            let ig = (bg_g * 255.0 + 0.5) as u32;
            let ib = (bb * 255.0 + 0.5) as u32;
            buf[row + x] = (ir << 16) | (ig << 8) | ib;
        }
    }
}

/// Zeichnet ein gestochen scharfes, leuchtendes SDF-Sonnen- oder Mondsichel-Symbol
/// direkt in den Footer-Streifen (ersatzweise für `SUN`/`NIGHT`, da `JetBrainsMono-Regular.ttf`
/// keine Sonnen-/Mond-Glyphen enthält).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_day_night_icon(
    buf: &mut [u32],
    stride_px: usize,
    band_h: usize,
    cx: f32,
    cy: f32,
    is_day: bool,
    scale: f32,
) {
    let r = if is_day { 4.2 * scale } else { 5.4 * scale };
    let pad = (9.5 * scale) as usize;
    let x0 = max_f32(cx - pad as f32, 0.0) as usize;
    let y0 = max_f32(cy - pad as f32, 0.0) as usize;
    let x1 = ((cx + pad as f32 + 1.0) as usize).min(stride_px);
    let y1 = ((cy + pad as f32 + 1.0) as usize).min(band_h);

    for y in y0..y1 {
        let row = y * stride_px;
        let dy = (y as f32 + 0.5) - cy;
        for x in x0..x1 {
            if row + x >= buf.len() {
                break;
            }
            let dx = (x as f32 + 0.5) - cx;
            let dist = sqrt_f32(dx * dx + dy * dy);
            let bg = buf[row + x];
            let mut br = ((bg >> 16) & 0xFF) as f32 / 255.0;
            let mut bg_g = ((bg >> 8) & 0xFF) as f32 / 255.0;
            let mut bb = (bg & 0xFF) as f32 / 255.0;

            if is_day {
                // Warme Sonne (#FFD466): Kernscheibe + 8 dezente Strahlen.
                let core_cov = clamp_f32(r + 0.5 - dist, 0.0, 1.0);
                let mut ray_cov = 0.0f32;
                let ray_inner = r + 1.6 * scale;
                let ray_outer = r + 4.1 * scale;
                if dist >= ray_inner - 0.5 && dist <= ray_outer + 0.5 {
                    let adx = if dx < 0.0 { -dx } else { dx };
                    let ady = if dy < 0.0 { -dy } else { dy };
                    let diag = if (adx - ady) < 0.0 {
                        ady - adx
                    } else {
                        adx - ady
                    } * core::f32::consts::FRAC_1_SQRT_2;
                    let min_axis = adx.min(ady).min(diag);
                    let thick = 0.85 * scale;
                    if min_axis < thick + 0.5 {
                        let rad_fade = clamp_f32(dist - (ray_inner - 0.5), 0.0, 1.0)
                            * clamp_f32((ray_outer + 0.5) - dist, 0.0, 1.0);
                        ray_cov = clamp_f32(thick + 0.5 - min_axis, 0.0, 1.0) * rad_fade;
                    }
                }
                let cov = clamp_f32(core_cov.max(ray_cov), 0.0, 1.0);
                let halo = clamp_f32(1.0 - dist / (ray_outer + 2.0 * scale), 0.0, 1.0);
                let g = halo * halo * 0.24;
                br = clamp_f32(br + 1.00 * g, 0.0, 1.0);
                bg_g = clamp_f32(bg_g + 0.78 * g, 0.0, 1.0);
                bb = clamp_f32(bb + 0.28 * g, 0.0, 1.0);
                if cov > 0.0 {
                    br = br * (1.0 - cov) + 1.00 * cov;
                    bg_g = bg_g * (1.0 - cov) + 0.84 * cov;
                    bb = bb * (1.0 - cov) + 0.36 * cov;
                }
            } else {
                // Kühle, edle Mondsichel (#C8DCFF): äußere Scheibe minus versetzte innere Scheibe.
                let ox = dx - 2.4 * scale;
                let oy = dy + 1.8 * scale;
                let d_cut = sqrt_f32(ox * ox + oy * oy);
                let outer_cov = clamp_f32(r + 0.5 - dist, 0.0, 1.0);
                let cut_cov = clamp_f32(d_cut - (r * 0.80 - 0.5), 0.0, 1.0);
                let cov = outer_cov * cut_cov;
                let halo = clamp_f32(1.0 - dist / (r + 4.0 * scale), 0.0, 1.0);
                let g = halo * halo * 0.16;
                br = clamp_f32(br + 0.72 * g, 0.0, 1.0);
                bg_g = clamp_f32(bg_g + 0.82 * g, 0.0, 1.0);
                bb = clamp_f32(bb + 1.00 * g, 0.0, 1.0);
                if cov > 0.0 {
                    br = br * (1.0 - cov) + 0.84 * cov;
                    bg_g = bg_g * (1.0 - cov) + 0.90 * cov;
                    bb = bb * (1.0 - cov) + 1.00 * cov;
                }
            }

            let ir = (br * 255.0 + 0.5) as u32;
            let ig = (bg_g * 255.0 + 0.5) as u32;
            let ib = (bb * 255.0 + 0.5) as u32;
            buf[row + x] = (ir << 16) | (ig << 8) | ib;
        }
    }
}

/// Zeichnet ein scharfes, anti-aliased `µ`-Zeichen (Mikro-Präfix) direkt in die
/// Footer-Zelle passend zur aktiven Zellgröße (`Normal` vs. `Compact` im Fullscreen).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_micro_symbol(
    buf: &mut [u32],
    stride_px: usize,
    band_h: usize,
    cell_x: usize,
    cell_y: usize,
    cell_w: usize,
    cell_h: usize,
    fg_rgb: (u8, u8, u8),
) {
    let sx = cell_w as f32 / 12.0;
    let sy = cell_h as f32 / 26.0;
    let s_avg = (sx + sy) * 0.5;
    let f_x = cell_x as f32;
    let f_y = cell_y as f32;
    let x_l = f_x + 2.4 * sx;
    let x_r = f_x + 8.6 * sx;
    let y_top = f_y + 9.2 * sy;
    let y_base = f_y + 18.8 * sy;
    let y_desc = f_y + 23.2 * sy;
    let half_w = 0.85 * s_avg;

    let seg_dist = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| -> f32 {
        let vx = bx - ax;
        let vy = by - ay;
        let denom = vx * vx + vy * vy;
        let t = if denom > 0.0 {
            clamp_f32(((px - ax) * vx + (py - ay) * vy) / denom, 0.0, 1.0)
        } else {
            0.0
        };
        let dx = px - (ax + t * vx);
        let dy = py - (ay + t * vy);
        sqrt_f32(dx * dx + dy * dy)
    };

    let x0 = cell_x;
    let y0 = cell_y;
    let x1 = (cell_x + cell_w).min(stride_px);
    let y1 = (cell_y + cell_h).min(band_h);

    for y in y0..y1 {
        let row = y * stride_px;
        let py = y as f32 + 0.5;
        for x in x0..x1 {
            if row + x >= buf.len() {
                break;
            }
            let px = x as f32 + 0.5;
            let d_l = seg_dist(px, py, x_l, y_top, x_l, y_desc);
            let d_r = seg_dist(px, py, x_r, y_top, x_r, y_base);
            let d_b = seg_dist(px, py, x_l + 0.6 * sx, y_base, x_r - 0.5 * sx, y_base);
            let d_foot = seg_dist(px, py, x_r, y_base - 0.4 * sy, x_r + 1.1 * sx, y_base);
            let d = d_l.min(d_r).min(d_b).min(d_foot);
            let cov = clamp_f32((half_w + 0.55) - d, 0.0, 1.0);
            if cov <= 0.01 {
                continue;
            }
            let bg = buf[row + x];
            let inv = 1.0 - cov;
            let r = (fg_rgb.0 as f32 * cov + ((bg >> 16) & 0xFF) as f32 * inv + 0.5) as u32;
            let g = (fg_rgb.1 as f32 * cov + ((bg >> 8) & 0xFF) as f32 * inv + 0.5) as u32;
            let b = (fg_rgb.2 as f32 * cov + (bg & 0xFF) as f32 * inv + 0.5) as u32;
            buf[row + x] = (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
        }
    }
}

/// Zeichnet eine prozedurale Anti-Aliased-SDF-Windrose (8 Kompass-Slots + Status-LED in der Mitte).
///
/// - Aktive Richtung: amberfarbener Strahl + leuchtender Punkt (`#FFC870`).
/// - Belegte (inaktive) Sessions: dezente helle Punkte (`#B8C8DE`).
/// - Leere Slots: dunkle Punkte (`#2A3242`).
/// - Zentrum: `OSC 7501`-Status-LED.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_windrose(
    buf: &mut [u32],
    stride_px: usize,
    band_h: usize,
    cx: f32,
    cy: f32,
    active_dir: Option<CompassDir>,
    occupied_mask: u8,
    session_state: TtySessionState,
    pulse: f32,
    scale: f32,
) {
    let r_ring = 11.2 * scale;
    let r_dot_orbit = 9.0 * scale;
    let ring_half_w = 0.68 * scale;
    let pad = (15.0 * scale) as usize;
    let x0 = max_f32(cx - pad as f32, 0.0) as usize;
    let y0 = max_f32(cy - pad as f32, 0.0) as usize;
    let x1 = ((cx + pad as f32 + 1.0) as usize).min(stride_px);
    let y1 = ((cy + pad as f32 + 1.0) as usize).min(band_h);

    let mut dots = [(0.0f32, 0.0f32, false, false); 8];
    for dir in CompassDir::ALL {
        let (dx, dy) = dir.vector();
        let fx = dx as f32;
        let fy = dy as f32;
        let len = sqrt_f32(fx * fx + fy * fy);
        let nx = fx / len;
        let ny = fy / len;
        let occ = (occupied_mask & (1u8 << dir.index())) != 0;
        let act = active_dir == Some(dir);
        dots[dir.index()] = (cx + nx * r_dot_orbit, cy + ny * r_dot_orbit, occ, act);
    }

    let active_pt = active_dir.map(|d| (dots[d.index()].0, dots[d.index()].1));
    let amber = [1.00f32, 0.784, 0.439]; // #FFC870
    let occ_col = [0.72f32, 0.79, 0.88]; // #B8C8DE
    let empty_col = [0.18f32, 0.22, 0.29]; // #2E384A
    let ring_col = [0.29f32, 0.35, 0.44];
    let ray_half_w = 0.95 * scale;
    let act_r = 2.45 * scale;
    let occ_r = 1.65 * scale;
    let empty_r = 1.15 * scale;

    for y in y0..y1 {
        let row = y * stride_px;
        let py = y as f32 + 0.5;
        let dy_c = py - cy;
        for x in x0..x1 {
            if row + x >= buf.len() {
                break;
            }
            let px = x as f32 + 0.5;
            let dx_c = px - cx;
            let dist_c = sqrt_f32(dx_c * dx_c + dy_c * dy_c);
            let bg = buf[row + x];
            let mut br = ((bg >> 16) & 0xFF) as f32 / 255.0;
            let mut bg_g = ((bg >> 8) & 0xFF) as f32 / 255.0;
            let mut bb = (bg & 0xFF) as f32 / 255.0;

            // 1. Feiner Außenkreis.
            let ring_diff = if dist_c > r_ring {
                dist_c - r_ring
            } else {
                r_ring - dist_c
            };
            let ring_cov = clamp_f32(ring_half_w + 0.55 - ring_diff, 0.0, 1.0) * 0.62;
            if ring_cov > 0.01 {
                br = br * (1.0 - ring_cov) + ring_col[0] * ring_cov;
                bg_g = bg_g * (1.0 - ring_cov) + ring_col[1] * ring_cov;
                bb = bb * (1.0 - ring_cov) + ring_col[2] * ring_cov;
            }

            // 2. Aktiver Zeigerstrahl vom Zentrum zur aktiven Richtung.
            if let Some((ax, ay)) = active_pt {
                let vx = ax - cx;
                let vy = ay - cy;
                let denom = vx * vx + vy * vy;
                let t = if denom > 0.0 {
                    clamp_f32(((px - cx) * vx + (py - cy) * vy) / denom, 0.0, 1.0)
                } else {
                    0.0
                };
                let ddx = px - (cx + t * vx);
                let ddy = py - (cy + t * vy);
                let d_ray = sqrt_f32(ddx * ddx + ddy * ddy);
                let cov = clamp_f32(ray_half_w + 0.55 - d_ray, 0.0, 1.0) * 0.90;
                if cov > 0.01 {
                    br = br * (1.0 - cov) + amber[0] * cov;
                    bg_g = bg_g * (1.0 - cov) + amber[1] * cov;
                    bb = bb * (1.0 - cov) + amber[2] * cov;
                }
            }

            // 3. Alle 8 Kompass-Punkte.
            for &(dx_p, dy_p, occ, act) in &dots {
                let ex = px - dx_p;
                let ey = py - dy_p;
                let d = sqrt_f32(ex * ex + ey * ey);
                if act {
                    let glow_r = act_r * 2.5;
                    if d < glow_r {
                        let t = clamp_f32(1.0 - d / glow_r, 0.0, 1.0);
                        let g = t * t * (0.30 + 0.16 * pulse);
                        br = clamp_f32(br + amber[0] * g, 0.0, 1.0);
                        bg_g = clamp_f32(bg_g + amber[1] * g, 0.0, 1.0);
                        bb = clamp_f32(bb + amber[2] * g, 0.0, 1.0);
                    }
                    let cov = clamp_f32(act_r + 0.5 - d, 0.0, 1.0);
                    if cov > 0.01 {
                        br = br * (1.0 - cov) + amber[0] * cov;
                        bg_g = bg_g * (1.0 - cov) + amber[1] * cov;
                        bb = bb * (1.0 - cov) + amber[2] * cov;
                    }
                } else {
                    let (rad, col, alpha) = if occ {
                        (occ_r, occ_col, 0.90)
                    } else {
                        (empty_r, empty_col, 0.65)
                    };
                    let cov = clamp_f32(rad + 0.5 - d, 0.0, 1.0) * alpha;
                    if cov > 0.01 {
                        br = br * (1.0 - cov) + col[0] * cov;
                        bg_g = bg_g * (1.0 - cov) + col[1] * cov;
                        bb = bb * (1.0 - cov) + col[2] * cov;
                    }
                }
            }

            let ir = (br * 255.0 + 0.5) as u32;
            let ig = (bg_g * 255.0 + 0.5) as u32;
            let ib = (bb * 255.0 + 0.5) as u32;
            buf[row + x] = (ir << 16) | (ig << 8) | ib;
        }
    }

    // 4. Mittelpunkt = OSC 7501 Session-Status-LED.
    draw_status_led(
        buf,
        stride_px,
        band_h,
        cx,
        cy,
        2.5 * scale,
        led_color(session_state),
        pulse,
    );
}

/// Formatiert die kompakte Telemetrie-Zeile in `out` und liefert die Zeichen-Offsets
/// `(mu_char_idx, icon_char_idx)` für das `µ`- und Sonne/Mond-Symbol.
#[inline(never)]
fn format_footer_line(
    tel: &FooterTelemetry,
    compact_sep: bool,
    out: &mut FooterBuf<128>,
) -> (usize, usize) {
    let total_s = tel.uptime_ms / 1000;
    let hh = (total_s / 3600) % 100;
    let mm = (total_s / 60) % 60;
    let ss = total_s % 60;
    let boot_ds = (tel.boot_duration_5ms + 50) / 100;
    let tsc_ghz_t = (tel.tsc_mhz + 50) / 100;
    let mut geo_buf = FooterBuf::<24>::new();
    fmt_compact_geo(&mut geo_buf, tel.geo_coord);
    let sep = if compact_sep { "|" } else { " | " };

    let _ = write!(
        out,
        "{:02}:{:02}:{:02} {}.{}s {}.{}GHz{}{}M H:{}K{}{}fps {}",
        hh,
        mm,
        ss,
        boot_ds / 10,
        boot_ds % 10,
        tsc_ghz_t / 10,
        tsc_ghz_t % 10,
        sep,
        tel.free_ram_mib,
        tel.heap_used_kib,
        sep,
        tel.fps.min(9999),
        tel.frame_us.min(9999),
    );
    let mu_idx = out.len;

    if geo_buf.as_str().is_empty() {
        let _ = write!(
            out,
            " s {}{}{} {:02}:{:02} {} ",
            if tel.is_wc { "WC" } else { "UC" },
            sep,
            tel.local_weekday,
            tel.local_hour,
            tel.local_min,
            tel.tz_abbr,
        );
    } else {
        let _ = write!(
            out,
            " s {}{}{} {:02}:{:02} {} {} ",
            if tel.is_wc { "WC" } else { "UC" },
            sep,
            tel.local_weekday,
            tel.local_hour,
            tel.local_min,
            tel.tz_abbr,
            geo_buf.as_str(),
        );
    }
    let icon_idx = out.len;

    let _ = write!(
        out,
        "   {}HDA:{} {}",
        if compact_sep { "|" } else { "| " },
        if tel.hda_playing { "ON" } else { "0" },
        if tel.com1_ready { "COM1" } else { "TTY0" }
    );
    (mu_idx, icon_idx)
}

/// Berechnet Geometrie und rendert den Footer ausschließlich im RAM-Streifen `band_buf`.
/// Rückgabe: `(x_pad, band_y_rel, band_w, band_h)`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn render_footer_to_buf(
    atlas: &GlyphAtlas,
    panel_w: usize,
    panel_h: usize,
    tel: &FooterTelemetry,
    light: &LightingRig,
    t_now_s: f32,
    scale: f32,
    band_buf: &mut [u32],
    max_width: usize,
) -> (usize, usize, usize, usize) {
    let bezel_px = tel.bezel_px;
    let div_h = if scale >= 1.5 { 3usize } else { 2usize };
    let footer_div_y = panel_h.saturating_sub(bezel_px + (36.0 * scale) as usize);
    let band_y_rel = footer_div_y + div_h;
    let band_h = panel_h
        .saturating_sub(bezel_px)
        .saturating_sub(band_y_rel)
        .min(if scale >= 1.5 { 72 } else { 40 });
    let x_pad = bezel_px + 2;
    let band_w = panel_w.saturating_sub(x_pad * 2).min(max_width);
    if band_w == 0 || band_h == 0 || band_buf.len() < band_w * band_h {
        return (0, 0, 0, 0);
    }

    // 1. Sauberer Obsidian-Papierglas-Grund im Footer-Streifen (RAM, 0 f32).
    for y in 0..band_h {
        let row = y * band_w;
        let gy = band_y_rel + y;
        for x in 0..band_w {
            let grain = (paper_grain_i32(x, gy) * 3) / 5;
            let r = (9 + grain).clamp(0, 255) as u32;
            let g = (12 + grain).clamp(0, 255) as u32;
            let b = (18 + grain).clamp(0, 255) as u32;
            band_buf[row + x] = (r << 16) | (g << 8) | b;
        }
    }

    let cell_w = atlas.cell_w();
    let cell_h = atlas.cell_h();
    let pulse = 0.5 + 0.5 * cos_2pi_01(t_now_s * 0.85);
    let text_y = band_h.saturating_sub(cell_h) / 2;
    let amber_rgb = (0xFF, 0xC8, 0x70);
    let dir_label = tel.active_dir.map_or("", CompassDir::label);
    let label_w = dir_label.len() * cell_w;
    let is_system_footer = matches!(tel.active_dir, Some(CompassDir::North) | None);

    if is_system_footer {
        // 2a. Pulsierende Session-Status-LED links.
        draw_status_led(
            band_buf,
            band_w,
            band_h,
            16.0 * scale,
            band_h as f32 * 0.5,
            4.5 * scale,
            led_color(tel.session_state),
            pulse,
        );

        // 2b. Windrose + Richtungs-Label rechts im Footer.
        let right_margin = (12.0 * scale) as usize;
        let gap_px = (6.0 * scale) as usize;
        let rose_r_px = (12.5 * scale) as usize;
        let label_x = band_w.saturating_sub(right_margin + label_w);
        let rose_cx = label_x.saturating_sub(gap_px + rose_r_px) as f32;
        let windrose_reserve =
            (right_margin + label_w + gap_px + rose_r_px * 2 + (8.0 * scale) as usize).min(band_w);

        // 2c. Kompakte Telemetrie-Zeile (weicht bei schmaler Non-Retina-Breite auf `|` aus).
        let text_x = (32.0 * scale) as usize;
        let max_chars = band_w.saturating_sub(text_x + windrose_reserve) / cell_w;
        let compact_sep = max_chars < 94;
        let mut line = FooterBuf::<128>::new();
        let (mu_idx, icon_idx) = format_footer_line(tel, compact_sep, &mut line);
        let shown = if line.as_str().len() > max_chars {
            &line.as_str()[..max_chars]
        } else {
            line.as_str()
        };
        atlas.draw_text(
            band_buf,
            band_w,
            band_w,
            band_h,
            shown,
            text_x,
            text_y,
            (0xB8, 0xC4, 0xD4),
            false,
            light,
            scale,
        );
        if mu_idx < max_chars {
            draw_micro_symbol(
                band_buf,
                band_w,
                band_h,
                text_x + mu_idx * cell_w,
                text_y,
                cell_w,
                cell_h,
                (0xB8, 0xC4, 0xD4),
            );
        }
        if icon_idx + 2 <= max_chars {
            let icon_cx = (text_x + icon_idx * cell_w) as f32 + (cell_w as f32 * 1.15);
            draw_day_night_icon(
                band_buf,
                band_w,
                band_h,
                icon_cx,
                band_h as f32 * 0.5,
                tel.is_day,
                scale,
            );
        }

        draw_windrose(
            band_buf,
            band_w,
            band_h,
            rose_cx,
            band_h as f32 * 0.5,
            tel.active_dir,
            tel.occupied_mask,
            tel.session_state,
            pulse,
            scale,
        );
        if !dir_label.is_empty() {
            atlas.draw_text(
                band_buf, band_w, band_w, band_h, dir_label, label_x, text_y, amber_rgb, true,
                light, scale,
            );
        }
    } else {
        // Reguläre Kompass-Sessions (NE/E/SE/S/SW/W/NW): ausschließlich zentrierte Windrose + Label.
        let gap_px = (8.0 * scale) as usize;
        let rose_d_px = (25.0 * scale) as usize;
        let total_w = rose_d_px + gap_px + label_w;
        let start_x = band_w.saturating_sub(total_w) / 2;
        let rose_cx = start_x as f32 + rose_d_px as f32 * 0.5;
        draw_windrose(
            band_buf,
            band_w,
            band_h,
            rose_cx,
            band_h as f32 * 0.5,
            tel.active_dir,
            tel.occupied_mask,
            tel.session_state,
            pulse,
            scale,
        );
        if !dir_label.is_empty() {
            atlas.draw_text(
                band_buf,
                band_w,
                band_w,
                band_h,
                dir_label,
                start_x + rose_d_px + gap_px,
                text_y,
                amber_rgb,
                true,
                light,
                scale,
            );
        }
    }

    (x_pad, band_y_rel, band_w, band_h)
}

/// Rendert den Live-Telemetrie-Footer in einen kompakten RAM-Streifen und streamt
/// ihn **einmalig** per `blit_span_nt` in den GOP-Framebuffer (**0 VRAM-Reads, 0 Flackern**).
///
/// # Safety
/// `fb.base` muss gültig sein.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub unsafe fn render_telemetry_footer(
    atlas: &GlyphAtlas,
    fb: &FramebufferInfo,
    panel_x: usize,
    panel_y: usize,
    panel_w: usize,
    panel_h: usize,
    tel: &FooterTelemetry,
    light: &LightingRig,
    t_now_s: f32,
    scale: f32,
    band_buf: &mut [u32],
    row_scratch: &mut [u32],
) {
    if fb.base == 0 {
        return;
    }
    let (x_pad, band_y_rel, band_w, band_h) = render_footer_to_buf(
        atlas,
        panel_w,
        panel_h,
        tel,
        light,
        t_now_s,
        scale,
        band_buf,
        row_scratch.len(),
    );
    if band_w == 0 || band_h == 0 {
        return;
    }

    // Einmalig zeilenweise per `blit_span_nt` in den GOP-Framebuffer streamen.
    let fb_ptr = fb.base as *mut u32;
    let dst_x0 = panel_x + x_pad;
    let dst_y0 = panel_y + band_y_rel;
    let is_bgr = fb.format == ferrum_common::PixelFormat::Bgr;
    for y in 0..band_h {
        let sy = dst_y0 + y;
        if sy >= fb.height as usize {
            break;
        }
        let src_row = y * band_w;
        unsafe {
            let dst = fb_ptr.add(sy * (fb.stride as usize) + dst_x0);
            if is_bgr {
                blit_span_nt(dst, band_buf.as_ptr().add(src_row), band_w);
            } else {
                for x in 0..band_w {
                    let p = band_buf[src_row + x];
                    row_scratch[x] = pack_rgb(
                        fb,
                        ((p >> 16) & 0xFF) as u8,
                        ((p >> 8) & 0xFF) as u8,
                        (p & 0xFF) as u8,
                    );
                }
                blit_span_nt(dst, row_scratch.as_ptr(), band_w);
            }
        }
    }
    flush_wc();
}
