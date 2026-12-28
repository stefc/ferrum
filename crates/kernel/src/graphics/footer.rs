//! `[E8]` Live-Telemetrie-Footer & pulsierende Session-Status-LED `●`
//! (10-Hz-Partial-Update ausschließlich im unteren Footer-Band).

use core::fmt::Write;

use ferrum_common::pixel::pack_rgb;
use ferrum_common::FramebufferInfo;
use ferrum_hal::framebuf::{blit_span_nt, flush_wc};
use ferrum_hal::gpu::math::{clamp_f32, max_f32, sqrt_f32};
use ferrum_hal::gpu::shaders::{
    cos_2pi_01, panel_interior_row_span, render_polished_copper_footer_bar,
};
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

/// Batterie-/Netzteil-Zustand für das prozedurale Footer-Symbol (`[UX-04]`, Backlog §14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryFooterState {
    /// `true`, wenn ein Akku physisch erkannt wurde (`false` in QEMU / AC-Only).
    pub battery_present: bool,
    /// `true`, wenn MagSafe/Netzteil anliegt.
    pub ac_online: bool,
    /// `true`, wenn der Akku aktuell geladen wird.
    pub charging: bool,
    /// Ladestand in Prozent (`0..=100`).
    pub charge_pct: Option<u8>,
}

impl Default for BatteryFooterState {
    fn default() -> Self {
        Self {
            battery_present: false,
            ac_online: true,
            charging: false,
            charge_pct: None,
        }
    }
}

/// Berechnete rechte Footer-Icon-Geometrie (garantiert überlappungsfrei mit Text & Windrose).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FooterLayoutBounds {
    pub rose_cx: usize,
    pub rose_left: usize,
    pub rose_right: usize,
    pub batt_x0: usize,
    pub batt_w: usize,
    pub batt_right: usize,
    pub windrose_reserve: usize,
}

/// Berechnet die rechte Layout-Reservierung für Windrose + Batterie-/AC-Symbol in allen 8 Sessions.
pub fn compute_footer_right_layout(band_w: usize, scale: f32) -> FooterLayoutBounds {
    let right_margin = (12.0 * scale) as usize;
    let rose_r_px = (14.0 * scale) as usize;
    let gap = (10.0 * scale) as usize;
    let batt_w = (22.0 * scale) as usize;
    let rose_cx = band_w.saturating_sub(right_margin + rose_r_px);
    let rose_left = rose_cx.saturating_sub(rose_r_px);
    let rose_right = rose_cx.saturating_add(rose_r_px);
    let batt_right = rose_left.saturating_sub(gap);
    let batt_x0 = batt_right.saturating_sub(batt_w);
    let windrose_reserve = band_w
        .saturating_sub(batt_x0)
        .saturating_add((8.0 * scale) as usize)
        .min(band_w);
    FooterLayoutBounds {
        rose_cx,
        rose_left,
        rose_right,
        batt_x0,
        batt_w,
        batt_right,
        windrose_reserve,
    }
}

/// Zeichnet ein prozedurales Batterie-/AC-Symbol direkt links neben der Windrose.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_battery_icon(
    buf: &mut [u32],
    stride_px: usize,
    band_h: usize,
    x0: usize,
    cy: usize,
    w: usize,
    state: BatteryFooterState,
    scale: f32,
) {
    let body_h = (11.0 * scale) as usize;
    let cap_w = (2.0 * scale).max(1.0) as usize;
    let body_w = w.saturating_sub(cap_w + 1);
    let y0 = cy.saturating_sub(body_h / 2);
    let y1 = (y0 + body_h).min(band_h);
    let x1 = (x0 + body_w).min(stride_px);
    let border = (1.2 * scale).max(1.0) as usize;
    let rim_col: u32 = 0x00F4_E2C4;
    let well_col: u32 = 0x0018_130E;

    for y in y0..y1 {
        let row = y * stride_px;
        let is_edge_y = y < y0 + border || y + border >= y1;
        for x in x0..x1 {
            if row + x >= buf.len() {
                break;
            }
            let is_edge_x = x < x0 + border || x + border >= x1;
            buf[row + x] = if is_edge_y || is_edge_x {
                rim_col
            } else {
                well_col
            };
        }
        // Kleiner Pluspol-Nippel rechts.
        let cap_y0 = cy.saturating_sub(body_h / 4);
        let cap_y1 = cy.saturating_add(body_h / 4).min(band_h);
        if y >= cap_y0 && y < cap_y1 {
            for cx in x1..(x1 + cap_w).min(stride_px) {
                if row + cx < buf.len() {
                    buf[row + cx] = rim_col;
                }
            }
        }
    }

    // Füllstand oder dezentes AC-Symbol im Inneren.
    let inner_x0 = x0 + border + 1;
    let inner_x1 = x1.saturating_sub(border + 1);
    let inner_y0 = y0 + border + 1;
    let inner_y1 = y1.saturating_sub(border + 1);
    if inner_x1 <= inner_x0 || inner_y1 <= inner_y0 {
        return;
    }
    if state.battery_present {
        let pct = state.charge_pct.unwrap_or(0).min(100) as usize;
        let span = inner_x1 - inner_x0;
        let fill_w = (span * pct) / 100;
        let fill_col: u32 = if pct < 15 {
            0x00E0_483E
        } else if state.charging {
            0x00F6_B84A
        } else {
            0x004C_C87A
        };
        for y in inner_y0..inner_y1 {
            let row = y * stride_px;
            for x in inner_x0..(inner_x0 + fill_w).min(inner_x1) {
                if row + x < buf.len() {
                    buf[row + x] = fill_col;
                }
            }
        }
        // Ladeblitz als vertikaler heller Kernstrich.
        if state.charging {
            let mx = (inner_x0 + inner_x1) / 2;
            for y in inner_y0..inner_y1 {
                let row = y * stride_px;
                let off = if y < cy { 1 } else { 0 };
                let bx = (mx + off).min(stride_px.saturating_sub(1));
                if row + bx < buf.len() {
                    buf[row + bx] = 0x00FF_F6DC;
                }
            }
        }
    } else if state.ac_online {
        // AC-/No-Battery-Balken in ruhigem Kupfer-Elfenbein (QEMU / Desktop).
        let my = (inner_y0 + inner_y1) / 2;
        for x in (inner_x0 + 1)..inner_x1.saturating_sub(1) {
            let row = my * stride_px;
            if row + x < buf.len() {
                buf[row + x] = 0x00C8_9F68;
            }
        }
    }
}

/// Live-Snapshot für das 10-Hz-Footer-Update.
#[derive(Clone, Copy, Debug)]
pub struct FooterTelemetry {
    pub uptime_ms: u64,
    /// Auf Vielfache von `5 ms` aufgerundete Bootdauer (unten links neben Uptime).
    pub boot_duration_5ms: u64,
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
    pub battery: BatteryFooterState,
    pub session_state: TtySessionState,
    /// Aktive Kompass-Session (`North` = voller Telemetrie-Footer + Windrose, sonst nur Windrose).
    pub active_dir: Option<CompassDir>,
    /// Bitmaske belegter Session-Slots (Bit `dir.index()` = 1).
    pub occupied_mask: u8,
    /// Aktuelle Rahmenbreite in Pixeln (`11.5 * scale` normal, `0` fullscreen).
    pub bezel_px: usize,
    /// Äußerer Squircle-Eckenradius (`30 * scale` normal, `0.0` fullscreen).
    pub corner_radius_px: f32,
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

            // Dunkle Instrumentenfassung für kräftigen Kontrast auf Messing.
            let dial_r = radius * 1.48;
            if dist <= dial_r + 0.6 {
                let d_cov = clamp_f32(dial_r + 0.6 - dist, 0.0, 1.0) * 0.88;
                br = br * (1.0 - d_cov) + 0.09 * d_cov;
                bg_g = bg_g * (1.0 - d_cov) + 0.07 * d_cov;
                bb = bb * (1.0 - d_cov) + 0.04 * d_cov;
            }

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

            // Dezente dunkle Instrumenten-Einlage, damit Sonne/Mond auf Messing leuchten.
            let well_r = 8.4 * scale;
            if dist <= well_r + 0.7 {
                let w_cov = clamp_f32(well_r + 0.7 - dist, 0.0, 1.0) * 0.84;
                br = br * (1.0 - w_cov) + 0.11 * w_cov;
                bg_g = bg_g * (1.0 - w_cov) + 0.085 * w_cov;
                bb = bb * (1.0 - w_cov) + 0.055 * w_cov;
            }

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

/// Zeichnet eine nautische, statisch leuchtende 8-Punkt-Kompassrose (kein Pulsieren!)
/// mit 16er-Teilung, Nord-Markierung in Karmesinrot, zweifarbig facettierten Strahlen
/// und kleinem Messing-Mittelzapfen auf dunklem Tiefsee-Zifferblatt.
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
    scale: f32,
) {
    let r_outer_rim = 13.8 * scale;
    let r_dial = 12.1 * scale;
    let r_tick_inner_maj = 9.9 * scale;
    let r_tick_inner_min = 10.9 * scale;
    let r_cardinal = 10.4 * scale;
    let r_inter = 7.4 * scale;
    let r_occ_dot = 11.1 * scale;
    let pad = (15.5 * scale) as usize;
    let x0 = max_f32(cx - pad as f32, 0.0) as usize;
    let y0 = max_f32(cy - pad as f32, 0.0) as usize;
    let x1 = ((cx + pad as f32 + 1.0) as usize).min(stride_px);
    let y1 = ((cy + pad as f32 + 1.0) as usize).min(band_h);

    let mut axes = [(0.0f32, 0.0f32, false, false, false); 8];
    for dir in CompassDir::ALL {
        let (dx, dy) = dir.vector();
        let fx = dx as f32;
        let fy = dy as f32;
        let len = sqrt_f32(fx * fx + fy * fy);
        let is_card = dx == 0 || dy == 0;
        let occ = (occupied_mask & (1u8 << dir.index())) != 0;
        let act = active_dir == Some(dir);
        axes[dir.index()] = (fx / len, fy / len, is_card, occ, act);
    }

    let brass_rim = [0.82f32, 0.62, 0.28];
    let brass_dark = [0.42f32, 0.28, 0.12];
    let dial_bg = [0.047f32, 0.067, 0.106]; // tiefes Nachtmeer #0C111B
    let tick_col = [0.64f32, 0.56, 0.40];
    let north_red = [0.86f32, 0.28, 0.20]; // klassische rote Nord-Spitze
    let act_lit = [1.00f32, 0.84, 0.46]; // statisches warmes Gold-Elfenbein
    let act_shd = [0.64f32, 0.40, 0.14];
    let occ_lit = [0.90f32, 0.80, 0.60];
    let occ_shd = [0.46f32, 0.37, 0.22];
    let idle_lit = [0.48f32, 0.53, 0.62];
    let idle_shd = [0.22f32, 0.26, 0.32];
    let pivot_r = 2.0 * scale;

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
            if dist_c > r_outer_rim + 0.9 {
                continue;
            }

            let bg = buf[row + x];
            let mut br = ((bg >> 16) & 0xFF) as f32 / 255.0;
            let mut bg_g = ((bg >> 8) & 0xFF) as f32 / 255.0;
            let mut bb = (bg & 0xFF) as f32 / 255.0;

            // 1. Gravierte äußere Kompass-Lünette (Kupfer/Gold-Ring) + Tiefsee-Zifferblatt.
            if dist_c <= r_outer_rim + 0.6 {
                let outer_cov = clamp_f32(r_outer_rim + 0.6 - dist_c, 0.0, 1.0);
                let rim_t = clamp_f32(
                    (dist_c - r_dial) / max_f32(r_outer_rim - r_dial, 0.5),
                    0.0,
                    1.0,
                );
                let bevel = 0.55 + 0.45 * (1.0 - (rim_t - 0.45).abs() * 2.0).clamp(0.0, 1.0);
                let rr = brass_dark[0] + (brass_rim[0] - brass_dark[0]) * bevel;
                let rg = brass_dark[1] + (brass_rim[1] - brass_dark[1]) * bevel;
                let rb = brass_dark[2] + (brass_rim[2] - brass_dark[2]) * bevel;
                br = br * (1.0 - outer_cov) + rr * outer_cov;
                bg_g = bg_g * (1.0 - outer_cov) + rg * outer_cov;
                bb = bb * (1.0 - outer_cov) + rb * outer_cov;
            }
            if dist_c <= r_dial + 0.5 {
                let d_cov = clamp_f32(r_dial + 0.5 - dist_c, 0.0, 1.0);
                br = br * (1.0 - d_cov) + dial_bg[0] * d_cov;
                bg_g = bg_g * (1.0 - d_cov) + dial_bg[1] * d_cov;
                bb = bb * (1.0 - d_cov) + dial_bg[2] * d_cov;
            }

            // 2. Feine 8- bzw. 16-Punkt-Gradskala entlang des inneren Rings.
            if dist_c >= r_tick_inner_maj - 0.5 && dist_c <= r_dial + 0.3 {
                let inv_d = 1.0 / max_f32(dist_c, 1.0);
                let ux = dx_c * inv_d;
                let uy = dy_c * inv_d;
                for &(nx, ny, is_card, occ, act) in &axes {
                    let along = dx_c * nx + dy_c * ny;
                    let across = (dx_c * -ny + dy_c * nx).abs();
                    let t_in = if is_card {
                        r_tick_inner_maj
                    } else {
                        r_tick_inner_min
                    };
                    if along >= t_in && along <= r_dial && across <= 0.75 * scale {
                        let cov = clamp_f32(0.75 * scale + 0.45 - across, 0.0, 1.0) * 0.80;
                        let col = if act {
                            act_lit
                        } else if occ {
                            occ_lit
                        } else {
                            tick_col
                        };
                        br = br * (1.0 - cov) + col[0] * cov;
                        bg_g = bg_g * (1.0 - cov) + col[1] * cov;
                        bb = bb * (1.0 - cov) + col[2] * cov;
                    }
                    // Belegte Neben-Sessions erhalten einen kleinen ruhigen Goldpunkt am Ring.
                    if occ && !act {
                        let ex = dx_c - nx * r_occ_dot;
                        let ey = dy_c - ny * r_occ_dot;
                        let ed = sqrt_f32(ex * ex + ey * ey);
                        let ecov = clamp_f32(1.15 * scale + 0.4 - ed, 0.0, 1.0);
                        if ecov > 0.01 {
                            br = br * (1.0 - ecov) + occ_lit[0] * ecov;
                            bg_g = bg_g * (1.0 - ecov) + occ_lit[1] * ecov;
                            bb = bb * (1.0 - ecov) + occ_lit[2] * ecov;
                        }
                    }
                }
                // Klassischer kleiner karmesinroter Nord-Punkt auf 12 Uhr.
                if uy < -0.92 && ux.abs() < 0.24 && dist_c >= r_dial - 1.9 * scale {
                    let nx_d = dx_c.abs();
                    let ny_d = (dy_c + r_dial - 0.6 * scale).abs();
                    let d_n = sqrt_f32(nx_d * nx_d + ny_d * ny_d);
                    let ncov = clamp_f32(1.25 * scale + 0.4 - d_n, 0.0, 1.0);
                    if ncov > 0.01 {
                        br = br * (1.0 - ncov) + north_red[0] * ncov;
                        bg_g = bg_g * (1.0 - ncov) + north_red[1] * ncov;
                        bb = bb * (1.0 - ncov) + north_red[2] * ncov;
                    }
                }
            }

            // 3. Facettierter 8-Zacken-Kompassstern (erst Interkardinal, dann Kardinal, zuletzt aktiv).
            let mut draw_needle =
                |nx: f32, ny: f32, len: f32, base_w: f32, lit: [f32; 3], shd: [f32; 3]| {
                    let along = dx_c * nx + dy_c * ny;
                    if along < -0.4 || along > len + 0.6 {
                        return;
                    }
                    let t = clamp_f32(along / max_f32(len, 1.0), 0.0, 1.0);
                    let half_w = base_w * (1.0 - t);
                    let signed_across = dx_c * -ny + dy_c * nx;
                    let across = signed_across.abs();
                    let cov = clamp_f32(half_w + 0.55 - across, 0.0, 1.0);
                    if cov > 0.01 {
                        let col = if signed_across < 0.0 { lit } else { shd };
                        br = br * (1.0 - cov) + col[0] * cov;
                        bg_g = bg_g * (1.0 - cov) + col[1] * cov;
                        bb = bb * (1.0 - cov) + col[2] * cov;
                    }
                };

            // Erst Nebenzacken (NE, SE, SW, NW)
            for &(nx, ny, is_card, occ, act) in &axes {
                if !is_card && !act {
                    let (lit, shd) = if occ {
                        (occ_lit, occ_shd)
                    } else {
                        (idle_lit, idle_shd)
                    };
                    draw_needle(nx, ny, r_inter, 2.0 * scale, lit, shd);
                }
            }
            // Dann Hauptzacken (N, E, S, W)
            for (idx, &(nx, ny, is_card, occ, act)) in axes.iter().enumerate() {
                if is_card && !act {
                    let (lit, shd) = if idx == CompassDir::North.index() && occ {
                        (north_red, [0.46, 0.14, 0.10])
                    } else if occ {
                        (occ_lit, occ_shd)
                    } else {
                        (idle_lit, idle_shd)
                    };
                    draw_needle(nx, ny, r_cardinal, 2.55 * scale, lit, shd);
                }
            }
            // Zuletzt aktive Nadel (klar hervorgehoben, statisch ohne Pulsieren).
            for &(nx, ny, is_card, _occ, act) in &axes {
                if act {
                    let len = if is_card {
                        r_dial - 0.8 * scale
                    } else {
                        r_cardinal - 0.4 * scale
                    };
                    let bw = if is_card { 2.9 * scale } else { 2.55 * scale };
                    draw_needle(nx, ny, len, bw, act_lit, act_shd);
                }
            }

            // 4. Kleiner ruhiger Messing-Mittelzapfen (kein Pulsieren).
            if dist_c <= pivot_r + 0.55 {
                let pcov = clamp_f32(pivot_r + 0.55 - dist_c, 0.0, 1.0);
                let col = if dist_c <= pivot_r * 0.55 {
                    [0.95, 0.80, 0.48]
                } else {
                    brass_dark
                };
                br = br * (1.0 - pcov) + col[0] * pcov;
                bg_g = bg_g * (1.0 - pcov) + col[1] * pcov;
                bb = bb * (1.0 - pcov) + col[2] * pcov;
            }

            let ir = (br * 255.0 + 0.5) as u32;
            let ig = (bg_g * 255.0 + 0.5) as u32;
            let ib = (bb * 255.0 + 0.5) as u32;
            buf[row + x] = (ir << 16) | (ig << 8) | ib;
        }
    }
}

/// Formatiert die kompakte Telemetrie-Zeile in fixer Breite (ohne GHz, ohne TTY0)
/// und liefert die Zeichen-Offsets `(mu_char_idx, icon_char_idx)`.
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
    let mut geo_buf = FooterBuf::<24>::new();
    fmt_compact_geo(&mut geo_buf, tel.geo_coord);
    let sep = if compact_sep { "|" } else { " | " };

    let _ = write!(
        out,
        "{:02}:{:02}:{:02} {:>2}.{}s{}{:>5}M H:{:>5}K{}{:>3}fps {:>4}",
        hh,
        mm,
        ss,
        boot_ds / 10,
        boot_ds % 10,
        sep,
        tel.free_ram_mib.min(99999),
        tel.heap_used_kib.min(99999),
        sep,
        tel.fps.min(999),
        tel.frame_us.min(9999),
    );
    let mu_idx = out.len;

    let wc_lbl = if tel.is_wc { "WC" } else { "UC" };
    if geo_buf.as_str().is_empty() {
        let _ = write!(
            out,
            " s {:<2}{}{} {:02}:{:02} {} ",
            wc_lbl, sep, tel.local_weekday, tel.local_hour, tel.local_min, tel.tz_abbr,
        );
    } else {
        let _ = write!(
            out,
            " s {:<2}{}{} {:02}:{:02} {} {} ",
            wc_lbl,
            sep,
            tel.local_weekday,
            tel.local_hour,
            tel.local_min,
            tel.tz_abbr,
            geo_buf.as_str(),
        );
    }
    let icon_idx = out.len;

    if tel.hda_playing && tel.com1_ready {
        let _ = write!(
            out,
            "   {}HDA:ON COM1",
            if compact_sep { "|" } else { "| " }
        );
    } else if tel.hda_playing {
        let _ = write!(out, "   {}HDA:ON", if compact_sep { "|" } else { "| " });
    } else if tel.com1_ready {
        let _ = write!(out, "   {}COM1", if compact_sep { "|" } else { "| " });
    } else {
        let _ = write!(out, "   ");
    }
    (mu_idx, icon_idx)
}

/// Berechnet Geometrie und rendert den opaken polierten Kupfer-Footer in `band_buf`.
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
    let footer_h = (36.0 * scale) as usize;
    let band_y_rel = panel_h.saturating_sub(bezel_px + footer_h);
    let band_h = panel_h
        .saturating_sub(bezel_px)
        .saturating_sub(band_y_rel)
        .min(if scale >= 1.5 { 72 } else { 40 });
    let x_pad = if bezel_px == 0 { 0 } else { bezel_px };
    let band_w = panel_w.saturating_sub(x_pad * 2).min(max_width);
    if band_w == 0 || band_h == 0 || band_buf.len() < band_w * band_h {
        return (0, 0, 0, 0);
    }

    // 1. Opaker polierter Kupfer-Hintergrund (wie im Header, ohne Trennlinie).
    render_polished_copper_footer_bar(
        band_buf,
        band_w,
        panel_w,
        panel_h,
        x_pad,
        band_y_rel,
        band_h,
        tel.corner_radius_px,
        bezel_px as f32,
        light,
        scale,
    );

    let cell_w = atlas.cell_w();
    let cell_h = atlas.cell_h();
    let pulse = 0.5 + 0.5 * cos_2pi_01(t_now_s * 0.85);
    let text_y = band_h.saturating_sub(cell_h) / 2;
    let ink_rgb = (0xFF, 0xF0, 0xD8);
    let is_system_footer = matches!(tel.active_dir, Some(CompassDir::North) | None);

    // Windrose + Batterie-/AC-Symbol unten rechts in allen 8 Kompass-Sessions (überlappungsfrei).
    let right_layout = compute_footer_right_layout(band_w, scale);
    let rose_cx = right_layout.rose_cx as f32;
    let windrose_reserve = right_layout.windrose_reserve;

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

        // 2b. Kompakte, fixbreitige Telemetrie-Zeile (warmes Elfenbein auf Kupfer).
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
            band_buf, band_w, band_w, band_h, shown, text_x, text_y, ink_rgb, false, light, scale,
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
                ink_rgb,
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
    }

    draw_battery_icon(
        band_buf,
        band_w,
        band_h,
        right_layout.batt_x0,
        band_h / 2,
        right_layout.batt_w,
        tel.battery,
        scale,
    );

    draw_windrose(
        band_buf,
        band_w,
        band_h,
        rose_cx,
        band_h as f32 * 0.5,
        tel.active_dir,
        tel.occupied_mask,
        scale,
    );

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
) -> (usize, usize, usize, usize) {
    if fb.base == 0 {
        return (0, 0, 0, 0);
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
        return (0, 0, 0, 0);
    }

    // Zeilenweise per `blit_span_nt` innerhalb der abgerundeten Panel-Innenkante streamen.
    let fb_ptr = fb.base as *mut u32;
    let dst_y0 = panel_y + band_y_rel;
    let is_bgr = fb.format == ferrum_common::PixelFormat::Bgr;
    let clip_corners = tel.bezel_px > 0 && tel.corner_radius_px > 0.5;
    for y in 0..band_h {
        let sy = dst_y0 + y;
        if sy >= fb.height as usize {
            break;
        }
        let (ix0, ix1) = if clip_corners {
            panel_interior_row_span(
                band_y_rel + y,
                panel_w,
                panel_h,
                tel.corner_radius_px,
                tel.bezel_px as f32,
            )
        } else {
            (x_pad, x_pad + band_w)
        };
        let lx0 = ix0.saturating_sub(x_pad).min(band_w);
        let lx1 = ix1.saturating_sub(x_pad).min(band_w);
        let copy_w = lx1.saturating_sub(lx0);
        if copy_w == 0 {
            continue;
        }
        let src_row = y * band_w + lx0;
        let dst_x0 = panel_x + x_pad + lx0;
        unsafe {
            let dst = fb_ptr.add(sy * (fb.stride as usize) + dst_x0);
            if is_bgr {
                blit_span_nt(dst, band_buf.as_ptr().add(src_row), copy_w);
            } else {
                for x in 0..copy_w {
                    let p = band_buf[src_row + x];
                    row_scratch[x] = pack_rgb(
                        fb,
                        ((p >> 16) & 0xFF) as u8,
                        ((p >> 8) & 0xFF) as u8,
                        (p & 0xFF) as u8,
                    );
                }
                blit_span_nt(dst, row_scratch.as_ptr(), copy_w);
            }
        }
    }
    flush_wc();
    (x_pad, band_y_rel, band_w, band_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_layout_reserves_non_overlapping_space_for_battery_and_windrose() {
        for (band_w, scale, _label) in [
            (1176usize, 1.0f32, "Non-Retina Normal"),
            (1280usize, 1.0f32, "Non-Retina Fullscreen"),
            (2352usize, 2.0f32, "Retina Normal"),
            (2560usize, 2.0f32, "Retina Fullscreen"),
        ] {
            let l = compute_footer_right_layout(band_w, scale);
            let text_x = (32.0 * scale) as usize;
            let text_right = band_w.saturating_sub(l.windrose_reserve);
            assert!(text_right > text_x + 200, "genug Textbreite");
            assert!(
                text_right < l.batt_x0,
                "Text darf Batterie-Icon nicht überlappen"
            );
            assert!(
                l.batt_right < l.rose_left,
                "Batterie-Icon darf Windrose nicht überlappen"
            );
            assert!(l.rose_right <= band_w, "Windrose bleibt im Band");
        }
    }
}
