//! `SoftwareDisplayPipeA`: 3-Plane-Scanout-Compositor für QEMU & Fallback.
//!
//! Bildet die Hardware-Pipe-A-Mischreihenfolge 1:1 in Software ab:
//! - `Primary (Z = 0)`: Opaques `BGRX`/`RGBX`
//! - `SpriteOverlay (Z = 1)`: Rechteck @ `(pos_x, pos_y)` mit Source Color Key
//! - `Cursor (Z = 2)`: Quadrat (`64×64`/`128×128`/`256×256`) Premultiplied `ARGB8888`

use ferrum_common::{FramebufferInfo, PixelFormat};
use ferrum_hal_framebuf::{blit_span_nt, flush_wc};

pub use ferrum_common::pixel::{blend_premul_argb_over, pack_rgb, unpack_rgb};

use crate::planes::{CursorMode, DisplayPipeState, PlaneSoloMode};

/// Software-Display-Pipe-A-Compositor für die drei Display-Planes.
pub struct SoftwareDisplayPipeA {
    pub state: DisplayPipeState,
}

impl SoftwareDisplayPipeA {
    /// Erzeugt eine neue Software-Display-Pipe passend zur Framebuffer-Auflösung.
    pub const fn new(screen_width: usize, screen_height: usize) -> Self {
        Self {
            state: DisplayPipeState::new(screen_width, screen_height),
        }
    }

    /// Aktiviert eine Demo-/Selbsttest-Geometrie für Stufe 0:
    /// - `Primary`: Blau
    /// - `SpriteOverlay`: Kupfer (mit transparenten Ecken per Color Key)
    /// - `Cursor`: Bernstein (`64×64` Premultiplied `ARGB8888`)
    pub fn configure_stage0_test_rects(
        &mut self,
        sprite_buf: &mut [u32],
        sprite_stride_px: usize,
        sprite_w: usize,
        sprite_h: usize,
        cursor_buf: &mut [u32],
    ) {
        let key = self.state.sprite.color_key_rgb;
        // Sprite-Rechteck (Kupfer) mit 4 freigestellten Color-Key-Ecken.
        let corner = 16usize;
        for y in 0..sprite_h {
            let row = y * sprite_stride_px;
            for x in 0..sprite_w {
                if row + x >= sprite_buf.len() {
                    break;
                }
                let in_tl = x < corner && y < corner;
                let in_tr = x >= sprite_w.saturating_sub(corner) && y < corner;
                let in_bl = x < corner && y >= sprite_h.saturating_sub(corner);
                let in_br =
                    x >= sprite_w.saturating_sub(corner) && y >= sprite_h.saturating_sub(corner);
                if in_tl || in_tr || in_bl || in_br {
                    sprite_buf[row + x] = key;
                } else {
                    let is_border = x < 4
                        || y < 4
                        || x >= sprite_w.saturating_sub(4)
                        || y >= sprite_h.saturating_sub(4);
                    // Kupfer-Fläche (#8C441E) mit hellem Kupfer-Rand (#E0823E).
                    sprite_buf[row + x] = if is_border { 0x00E0_823E } else { 0x008C_441E };
                }
            }
        }

        // Cursor-Quadrat (64×64, Bernstein Premultiplied ARGB8888).
        let cur_sz = CursorMode::Argb64x64.size_px();
        for y in 0..cur_sz {
            for x in 0..cur_sz {
                let idx = y * cur_sz + x;
                if idx >= cursor_buf.len() {
                    break;
                }
                let dx = x as i32 - (cur_sz as i32 / 2);
                let dy = y as i32 - (cur_sz as i32 / 2);
                let dist_sq = dx * dx + dy * dy;
                if dist_sq <= 18 * 18 {
                    // Heller Bernstein-Kern (#FFD08A, Alpha 255).
                    cursor_buf[idx] = 0xFFFF_D08A;
                } else if dist_sq <= 30 * 30 {
                    // Weicher halbtransparenter Halo (no_std Integer-Quadratwurzel).
                    let mut root = 0i32;
                    while (root + 1) * (root + 1) <= dist_sq {
                        root += 1;
                    }
                    let t = 30 - root;
                    let a = ((t.max(0) * 160) / 12).min(200) as u32;
                    let r = (240 * a) / 255;
                    let g = (150 * a) / 255;
                    let b = (40 * a) / 255;
                    cursor_buf[idx] = (a << 24) | (r << 16) | (g << 8) | b;
                } else {
                    cursor_buf[idx] = 0;
                }
            }
        }

        self.state.primary_enabled = true;
        self.state.sprite.enabled = true;
        self.state.sprite.width = sprite_w;
        self.state.sprite.height = sprite_h;
        self.state.sprite.stride_bytes = sprite_stride_px * 4;
        self.state.sprite.lin_offset_bytes = 0;
        self.state.sprite.pos_x = (self.state.screen_width as i32 - sprite_w as i32) / 2;
        self.state.sprite.pos_y = (self.state.screen_height as i32 - sprite_h as i32) / 2;

        self.state.cursor.mode = CursorMode::Argb64x64;
        // Rechts-unten über dem Rand des Sprite-Rechtecks positionieren,
        // damit Z=2 > Z=1 > Z=0 visuell sofort prüfbar ist.
        self.state.cursor.pos_x = self.state.sprite.pos_x + sprite_w as i32 - 32;
        self.state.cursor.pos_y = self.state.sprite.pos_y + sprite_h as i32 - 32;
    }

    /// Komponiert die sichtbaren Planes (`Z=0` → `Z=1` → `Z=2`) für das Rechteck
    /// `(rx, ry, rw, rh)` über einem bereits in `fb` liegenden `Primary`-Hintergrund.
    ///
    /// # Safety
    /// `fb.base` muss gültig sein und für `fb.stride * fb.height` `u32`-Pixel reichen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn composite_rect_onto_primary(
        &self,
        fb: &FramebufferInfo,
        sprite_buf: &[u32],
        cursor_buf: &[u32],
        rx: usize,
        ry: usize,
        rw: usize,
        rh: usize,
    ) {
        if fb.base == 0 || rw == 0 || rh == 0 {
            return;
        }
        let fb_ptr = fb.base as *mut u32;
        let fb_w = fb.width as usize;
        let fb_h = fb.height as usize;
        let fb_stride = fb.stride as usize;
        let x1 = (rx + rw).min(fb_w);
        let y1 = (ry + rh).min(fb_h);
        let show_sprite = self.state.sprite.enabled
            && matches!(
                self.state.solo_mode,
                PlaneSoloMode::All | PlaneSoloMode::SpriteOnly
            );
        let show_cursor = self.state.cursor.mode != CursorMode::Disabled
            && matches!(
                self.state.solo_mode,
                PlaneSoloMode::All | PlaneSoloMode::CursorOnly
            );
        let cur_sz = self.state.cursor.mode.size_px() as i32;
        let spr_stride_px = self.state.sprite.stride_bytes / 4;
        let spr_off_px = self.state.sprite.lin_offset_bytes / 4;
        let key_rgb = self.state.sprite.color_key_rgb & 0x00FF_FFFF;

        for py in ry..y1 {
            let row = py * fb_stride;
            for px in rx..x1 {
                let dst = unsafe { fb_ptr.add(row + px) };
                let mut rgb = if matches!(
                    self.state.solo_mode,
                    PlaneSoloMode::All | PlaneSoloMode::PrimaryOnly
                ) {
                    unpack_rgb(fb, unsafe { dst.read() })
                } else {
                    (0, 0, 0)
                };

                if show_sprite {
                    let sx = px as i32 - self.state.sprite.pos_x;
                    let sy = py as i32 - self.state.sprite.pos_y;
                    if sx >= 0
                        && sy >= 0
                        && (sx as usize) < self.state.sprite.width
                        && (sy as usize) < self.state.sprite.height
                    {
                        let idx = spr_off_px + (sy as usize) * spr_stride_px + (sx as usize);
                        if idx < sprite_buf.len() {
                            let sp = sprite_buf[idx] & 0x00FF_FFFF;
                            if sp != key_rgb {
                                rgb = (
                                    ((sp >> 16) & 0xFF) as u8,
                                    ((sp >> 8) & 0xFF) as u8,
                                    (sp & 0xFF) as u8,
                                );
                            }
                        }
                    }
                }

                if show_cursor {
                    let cx = px as i32 - self.state.cursor.pos_x;
                    let cy = py as i32 - self.state.cursor.pos_y;
                    if cx >= 0 && cy >= 0 && cx < cur_sz && cy < cur_sz {
                        let idx = (cy as usize) * (cur_sz as usize) + (cx as usize);
                        if idx < cursor_buf.len() {
                            rgb = blend_premul_argb_over(rgb, cursor_buf[idx]);
                        }
                    }
                }

                unsafe { dst.write(pack_rgb(fb, rgb.0, rgb.1, rgb.2)) };
            }
        }
    }

    /// Flackerfreier Zero-VRAM-Read-Blit für das `SpriteOverlay`-Panel (inkl. Top-Clipping
    /// via `lin_offset_bytes` und `pos_y`).
    ///
    /// - Neu freigelegte Zeilen zwischen `prev_vis_y0..prev_vis_y1` und dem aktuellen
    ///   sichtbaren Bereich werden einmalig atomar aus dem RAM-`backbuffer` restauriert.
    /// - Sichtbare Panel-Zeilen werden erst vollständig in `row_scratch` zusammengesetzt
    ///   (Color-Key → `backbuffer`, sonst `sprite_buf`) und **einmalig** je Zeile in den
    ///   Framebuffer geschrieben (**0 VRAM-Reads, 0 Doppel-Writes, 0 Flackern**).
    ///
    /// # Safety
    /// `fb.base` muss gültig sein und für `fb.stride * fb.height` `u32`-Pixel reichen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn blit_sprite_panel_ram(
        &self,
        fb: &FramebufferInfo,
        backbuffer: &[u32],
        sprite_buf: &[u32],
        row_scratch: &mut [u32],
        prev_vis_y0: usize,
        prev_vis_y1: usize,
    ) {
        if fb.base == 0 || !self.state.sprite.enabled {
            return;
        }
        let fb_ptr = fb.base as *mut u32;
        let fb_w = fb.width as usize;
        let fb_h = fb.height as usize;
        let fb_stride = fb.stride as usize;
        let px0 = self.state.sprite.pos_x.max(0) as usize;
        let w = self
            .state
            .sprite
            .width
            .min(fb_w.saturating_sub(px0))
            .min(row_scratch.len());
        if w == 0 {
            return;
        }

        let vis_y0 = self.state.sprite.pos_y.max(0) as usize;
        let vis_y1 = (vis_y0 + self.state.sprite.height).min(fb_h);

        // 1. Vom Panel verlassene Zeilen atomar aus dem RAM-Backbuffer restaurieren (WC-Streaming).
        if prev_vis_y1 > prev_vis_y0 {
            for y in prev_vis_y0.min(fb_h)..prev_vis_y1.min(fb_h) {
                if y >= vis_y0 && y < vis_y1 {
                    continue;
                }
                let bb_row = y * fb_w + px0;
                if bb_row + w <= backbuffer.len() {
                    unsafe {
                        let dst = fb_ptr.add(y * fb_stride + px0);
                        blit_span_nt(dst, backbuffer.as_ptr().add(bb_row), w);
                    }
                }
            }
        }

        // 2. Sichtbare Panel-Zeilen in RAM-Zeilenpuffer mischen & per `movntdq`/`vmovntdq` streamen.
        let spr_stride_px = self.state.sprite.stride_bytes / 4;
        let spr_off_px = self.state.sprite.lin_offset_bytes / 4;
        let key_rgb = self.state.sprite.color_key_rgb & 0x00FF_FFFF;
        let is_bgr = fb.format == PixelFormat::Bgr;

        for (rel_y, y) in (vis_y0..vis_y1).enumerate() {
            let bb_row = y * fb_w + px0;
            let spr_row = spr_off_px + rel_y * spr_stride_px;
            if spr_row + w > sprite_buf.len() || bb_row + w > backbuffer.len() {
                continue;
            }
            let row_out = &mut row_scratch[..w];
            if is_bgr {
                for x in 0..w {
                    let sp = sprite_buf[spr_row + x] & 0x00FF_FFFF;
                    row_out[x] = if sp == key_rgb {
                        backbuffer[bb_row + x]
                    } else {
                        sp
                    };
                }
            } else {
                for x in 0..w {
                    let sp = sprite_buf[spr_row + x] & 0x00FF_FFFF;
                    if sp == key_rgb {
                        row_out[x] = backbuffer[bb_row + x];
                    } else {
                        let r = ((sp >> 16) & 0xFF) as u8;
                        let g = ((sp >> 8) & 0xFF) as u8;
                        let b = (sp & 0xFF) as u8;
                        row_out[x] = pack_rgb(fb, r, g, b);
                    }
                }
            }
            unsafe {
                let dst = fb_ptr.add(y * fb_stride + px0);
                blit_span_nt(dst, row_out.as_ptr(), w);
            }
        }
        flush_wc();
    }

    /// Flackerfreier 2D-Zero-VRAM-Read-Blit für die Single-Buffer-Slide-Transitionen.
    ///
    /// - Unterstützt beliebige positive und negative `(pos_x, pos_y)`-Positionen inkl.
    ///   vollständigem Clipping an allen vier Bildschirmrändern.
    /// - Restauriert ausschließlich die vom vorherigen Frame `prev_rect = (x0, y0, x1, y1)`
    ///   freigegebenen Streifen atomar aus dem RAM-`backbuffer` (keine VRAM-Reads!).
    /// - Bei `!sprite.enabled` wird `prev_rect` komplett restauriert und `(0, 0, 0, 0)` geliefert.
    /// - Rückgabe: das neu sichtbare Bildschirmrechteck `(vx0, vy0, vx1, vy1)`.
    ///
    /// # Safety
    /// `fb.base` muss gültig sein und für `fb.stride * fb.height` `u32`-Pixel reichen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn blit_sprite_rect_2d_ram(
        &self,
        fb: &FramebufferInfo,
        backbuffer: &[u32],
        sprite_buf: &[u32],
        row_scratch: &mut [u32],
        prev_rect: (i32, i32, i32, i32),
    ) -> (i32, i32, i32, i32) {
        if fb.base == 0 {
            return (0, 0, 0, 0);
        }
        let fb_ptr = fb.base as *mut u32;
        let fb_w = fb.width as usize;
        let fb_h = fb.height as usize;
        let fb_stride = fb.stride as usize;

        let px0 = prev_rect.0.clamp(0, fb_w as i32) as usize;
        let py0 = prev_rect.1.clamp(0, fb_h as i32) as usize;
        let px1 = prev_rect.2.clamp(0, fb_w as i32) as usize;
        let py1 = prev_rect.3.clamp(0, fb_h as i32) as usize;

        let (vx0, vy0, vx1, vy1, src_x0, src_y0) = if self.state.sprite.enabled {
            let sx = self.state.sprite.pos_x;
            let sy = self.state.sprite.pos_y;
            let sw = self.state.sprite.width as i32;
            let sh = self.state.sprite.height as i32;
            let cx0 = sx.clamp(0, fb_w as i32) as usize;
            let cy0 = sy.clamp(0, fb_h as i32) as usize;
            let cx1 = (sx.saturating_add(sw)).clamp(0, fb_w as i32) as usize;
            let cy1 = (sy.saturating_add(sh)).clamp(0, fb_h as i32) as usize;
            let ox = (-sx).max(0) as usize;
            let oy = (-sy).max(0) as usize;
            (cx0, cy0, cx1, cy1, ox, oy)
        } else {
            (0, 0, 0, 0, 0, 0)
        };

        // 1. Vom vorherigen Frame verlassene Bereiche aus dem RAM-Backbuffer restaurieren.
        if px1 > px0 && py1 > py0 {
            for y in py0..py1 {
                let bb_row = y * fb_w;
                if y < vy0 || y >= vy1 || vx1 <= vx0 {
                    let w = px1 - px0;
                    if bb_row + px1 <= backbuffer.len() {
                        unsafe {
                            let dst = fb_ptr.add(y * fb_stride + px0);
                            blit_span_nt(dst, backbuffer.as_ptr().add(bb_row + px0), w);
                        }
                    }
                    continue;
                }
                if px0 < vx0 {
                    let end = vx0.min(px1);
                    let w = end.saturating_sub(px0);
                    if w > 0 && bb_row + end <= backbuffer.len() {
                        unsafe {
                            let dst = fb_ptr.add(y * fb_stride + px0);
                            blit_span_nt(dst, backbuffer.as_ptr().add(bb_row + px0), w);
                        }
                    }
                }
                if px1 > vx1 {
                    let start = vx1.max(px0);
                    let w = px1.saturating_sub(start);
                    if w > 0 && bb_row + px1 <= backbuffer.len() {
                        unsafe {
                            let dst = fb_ptr.add(y * fb_stride + start);
                            blit_span_nt(dst, backbuffer.as_ptr().add(bb_row + start), w);
                        }
                    }
                }
            }
        }

        // 2. Sichtbaren Teil des Sprites in `row_scratch` komponieren & streamen.
        let vis_w = vx1.saturating_sub(vx0).min(row_scratch.len());
        if vis_w > 0 && vy1 > vy0 {
            let spr_stride_px = self.state.sprite.stride_bytes / 4;
            let spr_off_px = self.state.sprite.lin_offset_bytes / 4;
            let key_rgb = self.state.sprite.color_key_rgb & 0x00FF_FFFF;
            let is_bgr = fb.format == PixelFormat::Bgr;
            for (rel_y, y) in (vy0..vy1).enumerate() {
                let bb_row = y * fb_w + vx0;
                let spr_row = spr_off_px + (src_y0 + rel_y) * spr_stride_px + src_x0;
                if spr_row + vis_w > sprite_buf.len() || bb_row + vis_w > backbuffer.len() {
                    continue;
                }
                let row_out = &mut row_scratch[..vis_w];
                if is_bgr {
                    for x in 0..vis_w {
                        let sp = sprite_buf[spr_row + x] & 0x00FF_FFFF;
                        row_out[x] = if sp == key_rgb {
                            backbuffer[bb_row + x]
                        } else {
                            sp
                        };
                    }
                } else {
                    for x in 0..vis_w {
                        let sp = sprite_buf[spr_row + x] & 0x00FF_FFFF;
                        if sp == key_rgb {
                            row_out[x] = backbuffer[bb_row + x];
                        } else {
                            row_out[x] = pack_rgb(
                                fb,
                                ((sp >> 16) & 0xFF) as u8,
                                ((sp >> 8) & 0xFF) as u8,
                                (sp & 0xFF) as u8,
                            );
                        }
                    }
                }
                unsafe {
                    let dst = fb_ptr.add(y * fb_stride + vx0);
                    blit_span_nt(dst, row_out.as_ptr(), vis_w);
                }
            }
        }
        flush_wc();

        if vis_w > 0 && vy1 > vy0 {
            (vx0 as i32, vy0 as i32, (vx0 + vis_w) as i32, vy1 as i32)
        } else {
            (0, 0, 0, 0)
        }
    }

    /// Ein-Pass-Compositor ohne VRAM-Reads für nahtlos gekoppelte Slide-Transitionen:
    /// zeichnet das austretende Panel (`from_*`) und das eintretende Panel (`to_*`)
    /// gleichzeitig in einem gemeinsamen Scanline-Stream über dem RAM-`backbuffer`.
    ///
    /// Rückgabe: `(neues_from_rechteck, neues_to_rechteck)` für die Restaurierung im nächsten Frame.
    ///
    /// # Safety
    /// `fb.base` muss gültig sein und für `fb.stride * fb.height` `u32`-Pixel reichen.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub unsafe fn blit_coupled_sprites_2d_ram(
        &self,
        fb: &FramebufferInfo,
        backbuffer: &[u32],
        from_buf: &[u32],
        from_geom: (i32, i32, usize, usize, usize),
        to_buf: &[u32],
        to_geom: (i32, i32, usize, usize, usize),
        row_scratch: &mut [u32],
        prev_from: (i32, i32, i32, i32),
        prev_to: (i32, i32, i32, i32),
    ) -> ((i32, i32, i32, i32), (i32, i32, i32, i32)) {
        if fb.base == 0 {
            return ((0, 0, 0, 0), (0, 0, 0, 0));
        }
        let fb_ptr = fb.base as *mut u32;
        let fb_w = fb.width as usize;
        let fb_h = fb.height as usize;
        let fb_stride = fb.stride as usize;
        let key_rgb = self.state.sprite.color_key_rgb & 0x00FF_FFFF;
        let is_bgr = fb.format == PixelFormat::Bgr;

        let clip_rect = |g: (i32, i32, usize, usize, usize)| -> (usize, usize, usize, usize, usize, usize, usize) {
            let (sx, sy, sw, sh, stride) = g;
            let x0 = sx.clamp(0, fb_w as i32) as usize;
            let y0 = sy.clamp(0, fb_h as i32) as usize;
            let x1 = sx.saturating_add(sw as i32).clamp(0, fb_w as i32) as usize;
            let y1 = sy.saturating_add(sh as i32).clamp(0, fb_h as i32) as usize;
            let ox = (-sx).max(0) as usize;
            let oy = (-sy).max(0) as usize;
            (x0, y0, x1, y1, ox, oy, stride)
        };
        let norm_prev = |r: (i32, i32, i32, i32)| -> (usize, usize, usize, usize) {
            (
                r.0.clamp(0, fb_w as i32) as usize,
                r.1.clamp(0, fb_h as i32) as usize,
                r.2.clamp(0, fb_w as i32) as usize,
                r.3.clamp(0, fb_h as i32) as usize,
            )
        };

        let f = clip_rect(from_geom);
        let t = clip_rect(to_geom);
        let pf = norm_prev(prev_from);
        let pt = norm_prev(prev_to);

        let mut dy0 = fb_h;
        let mut dy1 = 0usize;
        for &(x0, y0, x1, y1) in &[(f.0, f.1, f.2, f.3), (t.0, t.1, t.2, t.3), pf, pt] {
            if x1 > x0 && y1 > y0 {
                dy0 = dy0.min(y0);
                dy1 = dy1.max(y1);
            }
        }

        let overlay_span = |buf: &[u32],
                            clip: (usize, usize, usize, usize, usize, usize, usize),
                            y: usize,
                            rx0: usize,
                            row_out: &mut [u32]| {
            let (cx0, cy0, cx1, cy1, ox, oy, stride) = clip;
            if y < cy0 || y >= cy1 || cx1 <= cx0 {
                return;
            }
            let s_row = (oy + (y - cy0)) * stride + ox;
            let w_vis = cx1 - cx0;
            if s_row + w_vis > buf.len() {
                return;
            }
            let dst_off = cx0.saturating_sub(rx0);
            if is_bgr {
                for i in 0..w_vis {
                    let sp = buf[s_row + i] & 0x00FF_FFFF;
                    if sp != key_rgb && dst_off + i < row_out.len() {
                        row_out[dst_off + i] = sp;
                    }
                }
            } else {
                for i in 0..w_vis {
                    let sp = buf[s_row + i] & 0x00FF_FFFF;
                    if sp != key_rgb && dst_off + i < row_out.len() {
                        row_out[dst_off + i] = pack_rgb(
                            fb,
                            ((sp >> 16) & 0xFF) as u8,
                            ((sp >> 8) & 0xFF) as u8,
                            (sp & 0xFF) as u8,
                        );
                    }
                }
            }
        };

        for y in dy0..dy1 {
            let mut rx0 = fb_w;
            let mut rx1 = 0usize;
            for &(x0, y0, x1, y1) in &[(f.0, f.1, f.2, f.3), (t.0, t.1, t.2, t.3), pf, pt] {
                if y >= y0 && y < y1 && x1 > x0 {
                    rx0 = rx0.min(x0);
                    rx1 = rx1.max(x1);
                }
            }
            let rw = rx1.saturating_sub(rx0).min(row_scratch.len());
            if rw == 0 {
                continue;
            }
            let bb_row = y * fb_w + rx0;
            if bb_row + rw > backbuffer.len() {
                continue;
            }
            let row_out = &mut row_scratch[..rw];
            row_out.copy_from_slice(&backbuffer[bb_row..bb_row + rw]);
            overlay_span(from_buf, f, y, rx0, row_out);
            overlay_span(to_buf, t, y, rx0, row_out);
            unsafe {
                let dst = fb_ptr.add(y * fb_stride + rx0);
                blit_span_nt(dst, row_out.as_ptr(), rw);
            }
        }
        flush_wc();

        let new_from = if f.2 > f.0 && f.3 > f.1 {
            (f.0 as i32, f.1 as i32, f.2 as i32, f.3 as i32)
        } else {
            (0, 0, 0, 0)
        };
        let new_to = if t.2 > t.0 && t.3 > t.1 {
            (t.0 as i32, t.1 as i32, t.2 as i32, t.3 as i32)
        } else {
            (0, 0, 0, 0)
        };
        (new_from, new_to)
    }

    /// Lückenloses Vollbild-Crossfade (`alpha_q8 ∈ 0..=256`, 0 = `from_buf`, 256 = `to_buf`)
    /// komplett ohne VRAM-Reads und ohne Zwischen-Lücke (für Fullscreen-Session-Wechsel).
    ///
    /// # Safety
    /// `fb.base` muss gültig sein und für `fb.stride * fb.height` `u32`-Pixel reichen.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn blit_crossfade_2d_ram(
        &self,
        fb: &FramebufferInfo,
        from_buf: &[u32],
        from_stride: usize,
        from_is_fb_fmt: bool,
        to_buf: &[u32],
        to_stride: usize,
        to_is_fb_fmt: bool,
        w: usize,
        h: usize,
        alpha_q8: u32,
        row_scratch: &mut [u32],
    ) {
        if fb.base == 0 || w == 0 || h == 0 {
            return;
        }
        let fb_ptr = fb.base as *mut u32;
        let fb_w = fb.width as usize;
        let fb_h = fb.height as usize;
        let fb_stride = fb.stride as usize;
        let cw = w.min(fb_w).min(row_scratch.len());
        let ch = h.min(fb_h);
        let a = alpha_q8.min(256);
        let inv = 256 - a;
        let is_bgr = fb.format == PixelFormat::Bgr;
        let to_rgb = |px: u32, is_fb_fmt: bool| -> (u32, u32, u32) {
            if is_fb_fmt && !is_bgr {
                (px & 0xFF, (px >> 8) & 0xFF, (px >> 16) & 0xFF)
            } else {
                ((px >> 16) & 0xFF, (px >> 8) & 0xFF, px & 0xFF)
            }
        };

        for y in 0..ch {
            let frow = y * from_stride;
            let trow = y * to_stride;
            if frow + cw > from_buf.len() || trow + cw > to_buf.len() {
                continue;
            }
            let row_out = &mut row_scratch[..cw];
            if is_bgr && !from_is_fb_fmt && !to_is_fb_fmt {
                for x in 0..cw {
                    let fp = from_buf[frow + x];
                    let tp = to_buf[trow + x];
                    let r = (((fp >> 16) & 0xFF) * inv + ((tp >> 16) & 0xFF) * a + 128) >> 8;
                    let g = (((fp >> 8) & 0xFF) * inv + ((tp >> 8) & 0xFF) * a + 128) >> 8;
                    let b = ((fp & 0xFF) * inv + (tp & 0xFF) * a + 128) >> 8;
                    row_out[x] = (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
                }
            } else {
                for x in 0..cw {
                    let (fr, fg, fb_c) = to_rgb(from_buf[frow + x], from_is_fb_fmt);
                    let (tr, tg, tb) = to_rgb(to_buf[trow + x], to_is_fb_fmt);
                    let r = ((fr * inv + tr * a + 128) >> 8).min(255) as u8;
                    let g = ((fg * inv + tg * a + 128) >> 8).min(255) as u8;
                    let b = ((fb_c * inv + tb * a + 128) >> 8).min(255) as u8;
                    row_out[x] = pack_rgb(fb, r, g, b);
                }
            }
            unsafe {
                let dst = fb_ptr.add(y * fb_stride);
                blit_span_nt(dst, row_out.as_ptr(), cw);
            }
        }
        flush_wc();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn z_order_cursor_over_sprite_over_primary() {
        let fb_w = 128usize;
        let fb_h = 128usize;
        let mut backing = vec![0u32; fb_w * fb_h];
        let fb = FramebufferInfo {
            base: backing.as_mut_ptr() as u64,
            size: (backing.len() * 4) as u64,
            width: fb_w as u32,
            height: fb_h as u32,
            stride: fb_w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        // Primary: Blau (#1848B0).
        let blue = pack_rgb(&fb, 0x18, 0x48, 0xB0);
        backing.fill(blue);

        let mut pipe = SoftwareDisplayPipeA::new(fb_w, fb_h);
        let mut sprite = vec![0u32; 64 * 64];
        let mut cursor = vec![0u32; 64 * 64];
        pipe.configure_stage0_test_rects(&mut sprite, 64, 64, 64, &mut cursor);
        unsafe {
            pipe.composite_rect_onto_primary(&fb, &sprite, &cursor, 0, 0, fb_w, fb_h);
        }

        // Außenbereich bleibt Primary (Blau).
        assert_eq!(backing[2 * fb_w + 2], blue);
        // Ecke des Sprites ist Color-Key -> Primary (Blau) scheint durch.
        let sx = pipe.state.sprite.pos_x as usize;
        let sy = pipe.state.sprite.pos_y as usize;
        assert_eq!(backing[sy * fb_w + sx], blue);
        // Mitte des Sprites ist Kupfer (#8C441E).
        assert_eq!(
            backing[(sy + 32) * fb_w + (sx + 32)],
            pack_rgb(&fb, 0x8C, 0x44, 0x1E)
        );
        // Cursor-Zentrum liegt über Sprite-Ecke und ist Bernstein (#FFD08A).
        let cx = (pipe.state.cursor.pos_x + 32) as usize;
        let cy = (pipe.state.cursor.pos_y + 32) as usize;
        assert_eq!(backing[cy * fb_w + cx], pack_rgb(&fb, 0xFF, 0xD0, 0x8A));
    }

    #[test]
    fn blit_2d_clips_all_edges_and_restores_background() {
        let fb_w = 64usize;
        let fb_h = 48usize;
        let bg = 0x0011_2233u32;
        let fg = 0x00AA_BBCCu32;
        let key = crate::SPRITE_DEFAULT_COLOR_KEY;
        let backbuffer = vec![bg; fb_w * fb_h];
        let mut backing = backbuffer.clone();
        let mut row_scratch = vec![0u32; fb_w];
        let fb = FramebufferInfo {
            base: backing.as_mut_ptr() as u64,
            size: (backing.len() * 4) as u64,
            width: fb_w as u32,
            height: fb_h as u32,
            stride: fb_w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };

        let mut pipe = SoftwareDisplayPipeA::new(fb_w, fb_h);
        let mut sprite = vec![fg; 20 * 16];
        sprite[0] = key; // obere linke Ecke transparent
        pipe.state.sprite.enabled = true;
        pipe.state.sprite.width = 20;
        pipe.state.sprite.height = 16;
        pipe.state.sprite.stride_bytes = 20 * 4;
        pipe.state.sprite.lin_offset_bytes = 0;

        // 1. Diagonal oben links teilweise außerhalb.
        pipe.state.sprite.pos_x = -8;
        pipe.state.sprite.pos_y = -6;
        let r1 = unsafe {
            pipe.blit_sprite_rect_2d_ram(&fb, &backbuffer, &sprite, &mut row_scratch, (0, 0, 0, 0))
        };
        assert_eq!(r1, (0, 0, 12, 10));
        assert_eq!(backing[0], fg);
        assert_eq!(backing[9 * fb_w + 11], fg);
        assert_eq!(backing[10 * fb_w], bg);

        // 2. Diagonal unten rechts: alter Bereich muss komplett restauriert sein.
        pipe.state.sprite.pos_x = 54;
        pipe.state.sprite.pos_y = 40;
        let r2 = unsafe {
            pipe.blit_sprite_rect_2d_ram(&fb, &backbuffer, &sprite, &mut row_scratch, r1)
        };
        assert_eq!(r2, (54, 40, 64, 48));
        assert_eq!(backing[0], bg);
        assert_eq!(backing[40 * fb_w + 54], bg); // Color-Key-Ecke!
        assert_eq!(backing[41 * fb_w + 55], fg);

        // 3. Deaktivieren (Exit fertig) -> gesamtes Bild wieder reiner Backbuffer.
        pipe.state.sprite.enabled = false;
        let r3 = unsafe {
            pipe.blit_sprite_rect_2d_ram(&fb, &backbuffer, &sprite, &mut row_scratch, r2)
        };
        assert_eq!(r3, (0, 0, 0, 0));
        assert!(backing.iter().all(|&p| p == bg));
    }

    #[test]
    fn coupled_blit_draws_both_sprites_simultaneously_and_clears_trails() {
        let fb_w = 80usize;
        let fb_h = 40usize;
        let bg = 0x0010_2030u32;
        let c_from = 0x00AA_4422u32;
        let c_to = 0x0022_AA66u32;
        let backbuffer = vec![bg; fb_w * fb_h];
        let mut backing = backbuffer.clone();
        let mut row_scratch = vec![0u32; fb_w];
        let fb = FramebufferInfo {
            base: backing.as_mut_ptr() as u64,
            size: (backing.len() * 4) as u64,
            width: fb_w as u32,
            height: fb_h as u32,
            stride: fb_w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        let pipe = SoftwareDisplayPipeA::new(fb_w, fb_h);
        let from_buf = vec![c_from; 30 * 20];
        let to_buf = vec![c_to; 30 * 20];

        // Beide Fenster gleichzeitig mit 4 px Abstand sichtbar!
        let (rf, rt) = unsafe {
            pipe.blit_coupled_sprites_2d_ram(
                &fb,
                &backbuffer,
                &from_buf,
                (10, 10, 30, 20, 30),
                &to_buf,
                (44, 10, 30, 20, 30),
                &mut row_scratch,
                (0, 0, 0, 0),
                (0, 0, 0, 0),
            )
        };
        assert_eq!(rf, (10, 10, 40, 30));
        assert_eq!(rt, (44, 10, 74, 30));
        assert_eq!(backing[15 * fb_w + 20], c_from);
        assert_eq!(backing[15 * fb_w + 42], bg); // 4-px-Spalt!
        assert_eq!(backing[15 * fb_w + 55], c_to);

        // Weiterschieben: alter Bereich links von `from` wird wieder sauberer Hintergrund.
        let _ = unsafe {
            pipe.blit_coupled_sprites_2d_ram(
                &fb,
                &backbuffer,
                &from_buf,
                (-20, 10, 30, 20, 30),
                &to_buf,
                (14, 10, 30, 20, 30),
                &mut row_scratch,
                rf,
                rt,
            )
        };
        assert_eq!(backing[15 * fb_w + 5], c_from);
        assert_eq!(backing[15 * fb_w + 12], bg);
        assert_eq!(backing[15 * fb_w + 25], c_to);
        assert_eq!(backing[15 * fb_w + 60], bg);
    }

    #[test]
    fn crossfade_blends_smoothly_without_gap() {
        let fb_w = 16usize;
        let fb_h = 8usize;
        let from = vec![0x0010_2040u32; fb_w * fb_h];
        let to = vec![0x00F0_80C0u32; fb_w * fb_h];
        let mut backing = vec![0u32; fb_w * fb_h];
        let mut scratch = vec![0u32; fb_w];
        let fb = FramebufferInfo {
            base: backing.as_mut_ptr() as u64,
            size: (backing.len() * 4) as u64,
            width: fb_w as u32,
            height: fb_h as u32,
            stride: fb_w as u32,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        let pipe = SoftwareDisplayPipeA::new(fb_w, fb_h);
        unsafe {
            pipe.blit_crossfade_2d_ram(
                &fb,
                &from,
                fb_w,
                false,
                &to,
                fb_w,
                false,
                fb_w,
                fb_h,
                0,
                &mut scratch,
            );
            assert_eq!(backing[0], 0x0010_2040);
            pipe.blit_crossfade_2d_ram(
                &fb,
                &from,
                fb_w,
                false,
                &to,
                fb_w,
                false,
                fb_w,
                fb_h,
                128,
                &mut scratch,
            );
            assert_eq!(backing[0], 0x0080_5080);
            pipe.blit_crossfade_2d_ram(
                &fb,
                &from,
                fb_w,
                false,
                &to,
                fb_w,
                false,
                fb_w,
                fb_h,
                256,
                &mut scratch,
            );
            assert_eq!(backing[0], 0x00F0_80C0);
        }
    }
}
