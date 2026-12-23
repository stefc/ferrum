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
}
