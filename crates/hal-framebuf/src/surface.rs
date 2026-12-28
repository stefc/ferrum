//! Sicherer Wrapper um lineare Hardware-Framebuffer (`LinearFramebuffer`, WC-VRAM)
//! und Write-Back-RAM-Oberflächen (`RamSurfaceMut`) sowie Handoff-Puffer-Rekonstruktion.

use crate::transfer::{
    blit_rect_nt, blit_span_nt, copy_span_cached, fill_rect_nt, fill_span_cached, fill_span_nt,
    flush_wc,
};
use ferrum_common::pixel::ColorMasks;
use ferrum_common::{BootAnimState, FrameSink, FramebufferInfo, PixelFormat};

/// Validierter linearer 32-Bit-Hardware-Framebuffer (WC-VRAM).
///
/// **Zero-VRAM-Read-Garantie:** Diese Struktur bietet bewusst **keine**
/// Lese-Methoden auf den zugrundeliegenden VRAM-Zeiger (`info.base`).
pub struct LinearFramebuffer {
    info: FramebufferInfo,
    masks: ColorMasks,
}

impl LinearFramebuffer {
    /// Erzeugt einen validierten [`LinearFramebuffer`] aus den GOP-/UGA-Metadaten.
    ///
    /// Prüft `base != 0`, `width > 0`, `height > 0`, `stride >= width` und
    /// `height * stride * 4 <= size` über überlaufsichere Arithmetik.
    ///
    /// # Safety
    /// - `info.base` muss auf einen gültigen, mindestens `info.size` Bytes großen
    ///   linearen 32-Bit-Framebuffer zeigen, der für die Lebensdauer dieser Instanz
    ///   exklusiv beschreibbar ist.
    #[inline]
    pub unsafe fn from_info(info: FramebufferInfo) -> Option<Self> {
        if info.base == 0 || info.width == 0 || info.height == 0 {
            return None;
        }
        if info.stride < info.width {
            return None;
        }
        let needed = (info.height as u64)
            .checked_mul(info.stride as u64)?
            .checked_mul(4)?;
        if needed > info.size {
            return None;
        }
        let masks = ColorMasks::from_fb(&info);
        Some(Self { info, masks })
    }

    /// Liefert die zugrundeliegenden [`FramebufferInfo`]-Metadaten.
    #[inline]
    pub const fn info(&self) -> &FramebufferInfo {
        &self.info
    }

    /// Wandelt `(r, g, b)` gemäß Format/Bitmasken in ein gepacktes 32-Bit-Pixel um.
    #[inline]
    pub const fn pack_rgb(&self, r: u8, g: u8, b: u8) -> u32 {
        ferrum_common::pixel::pack_rgb(&self.info, r, g, b)
    }

    #[inline]
    fn base_ptr(&mut self) -> *mut u32 {
        self.info.base as usize as *mut u32
    }

    /// Streamt ein 2D-Rechteck aus einem RAM-Puffer (mit vollständigem Bounds-Clipping).
    #[inline]
    pub fn blit_rect_nt(
        &mut self,
        x: usize,
        y: usize,
        src: &[u32],
        src_stride: usize,
        w: usize,
        h: usize,
    ) {
        let fb_w = self.info.width as usize;
        let fb_h = self.info.height as usize;
        let fb_stride = self.info.stride as usize;
        if x >= fb_w || y >= fb_h || w == 0 || h == 0 || src_stride == 0 {
            return;
        }
        let cw = w.min(fb_w - x).min(src_stride);
        let max_src_rows = src.len() / src_stride;
        let ch = h.min(fb_h - y).min(max_src_rows);
        if cw == 0 || ch == 0 {
            return;
        }
        let ptr = self.base_ptr();
        // SAFETY: `x..x+cw <= fb_w <= fb_stride`, `y..y+ch <= fb_h`, und `src` deckt `ch * src_stride` ab.
        unsafe { blit_rect_nt(ptr, fb_stride, src.as_ptr(), src_stride, cw, ch, x, y) };
    }

    /// Füllt ein 2D-Rechteck per Non-Temporal-Streaming (mit vollständigem Bounds-Clipping).
    #[inline]
    pub fn fill_rect_nt(&mut self, x: usize, y: usize, w: usize, h: usize, packed_px: u32) {
        let fb_w = self.info.width as usize;
        let fb_h = self.info.height as usize;
        let fb_stride = self.info.stride as usize;
        if x >= fb_w || y >= fb_h || w == 0 || h == 0 {
            return;
        }
        let cw = w.min(fb_w - x);
        let ch = h.min(fb_h - y);
        let ptr = self.base_ptr();
        // SAFETY: `x..x+cw <= fb_w <= fb_stride`, `y..y+ch <= fb_h`.
        unsafe { fill_rect_nt(ptr, fb_stride, x, y, cw, ch, packed_px) };
    }

    /// Restauriert ein Rechteck ausschließlich aus einem RAM-Backbuffer (`backbuffer` hat
    /// `width * height` Pixel ohne Padding) per Non-Temporal-Streaming in den VRAM.
    #[inline]
    pub fn restore_from_backbuffer_nt(
        &mut self,
        backbuffer: &[u32],
        x: usize,
        y: usize,
        w: usize,
        h: usize,
    ) {
        let fb_w = self.info.width as usize;
        let fb_h = self.info.height as usize;
        let fb_stride = self.info.stride as usize;
        if x >= fb_w || y >= fb_h || w == 0 || h == 0 {
            return;
        }
        let cw = w.min(fb_w - x);
        let ch = h.min(fb_h - y);
        let ptr = self.base_ptr();
        for row in 0..ch {
            let Some(bb_start) = (y + row).checked_mul(fb_w).and_then(|o| o.checked_add(x)) else {
                break;
            };
            if bb_start >= backbuffer.len() {
                break;
            }
            let row_w = cw.min(backbuffer.len() - bb_start);
            if row_w == 0 {
                break;
            }
            // SAFETY: Ziel-Span und Quell-Slice sind jeweils gegen `fb_w`/`fb_h`/`backbuffer.len()` geclippt.
            unsafe {
                let dst = ptr.add((y + row) * fb_stride + x);
                blit_span_nt(dst, backbuffer.as_ptr().add(bb_start), row_w);
            }
        }
    }
}

impl FrameSink for LinearFramebuffer {
    #[inline]
    fn width(&self) -> usize {
        self.info.width as usize
    }

    #[inline]
    fn height(&self) -> usize {
        self.info.height as usize
    }

    #[inline]
    fn format(&self) -> PixelFormat {
        self.info.format
    }

    #[inline]
    fn color_masks(&self) -> ColorMasks {
        self.masks
    }

    #[inline]
    fn write_span(&mut self, x: usize, y: usize, src: &[u32]) {
        let fb_w = self.info.width as usize;
        let fb_h = self.info.height as usize;
        let fb_stride = self.info.stride as usize;
        if y >= fb_h || x >= fb_w || src.is_empty() {
            return;
        }
        let len = src.len().min(fb_w - x);
        let ptr = self.base_ptr();
        // SAFETY: `y < fb_h`, `x + len <= fb_w <= fb_stride`, `len <= src.len()`.
        unsafe { blit_span_nt(ptr.add(y * fb_stride + x), src.as_ptr(), len) };
    }

    #[inline]
    fn fill_span(&mut self, x: usize, y: usize, len: usize, packed_px: u32) {
        let fb_w = self.info.width as usize;
        let fb_h = self.info.height as usize;
        let fb_stride = self.info.stride as usize;
        if y >= fb_h || x >= fb_w || len == 0 {
            return;
        }
        let clamped = len.min(fb_w - x);
        let ptr = self.base_ptr();
        // SAFETY: `y < fb_h`, `x + clamped <= fb_w <= fb_stride`.
        unsafe { fill_span_nt(ptr.add(y * fb_stride + x), packed_px, clamped) };
    }

    #[inline]
    fn flush(&mut self) {
        flush_wc();
    }
}

/// Sicherer Slice-basierter Write-Back-RAM-Adapter (für Offscreen-Rendering und Host-Tests).
pub struct RamSurfaceMut<'a> {
    buf: &'a mut [u32],
    width: usize,
    height: usize,
    stride: usize,
    format: PixelFormat,
    masks: ColorMasks,
}

impl<'a> RamSurfaceMut<'a> {
    /// Erzeugt eine neue RAM-Oberfläche, sofern `buf` groß genug für `height * stride` Pixel ist.
    pub fn new(
        buf: &'a mut [u32],
        width: usize,
        height: usize,
        stride: usize,
        format: PixelFormat,
        masks: ColorMasks,
    ) -> Option<Self> {
        if width == 0 || height == 0 || stride < width {
            return None;
        }
        let needed = height.checked_mul(stride)?;
        if buf.len() < needed {
            return None;
        }
        Some(Self {
            buf,
            width,
            height,
            stride,
            format,
            masks,
        })
    }

    /// Lesezugriff auf den zugrundeliegenden RAM-Puffer.
    #[inline]
    pub fn pixels(&self) -> &[u32] {
        self.buf
    }

    /// Schreibzugriff auf den zugrundeliegenden RAM-Puffer.
    #[inline]
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        self.buf
    }
}

impl FrameSink for RamSurfaceMut<'_> {
    #[inline]
    fn width(&self) -> usize {
        self.width
    }

    #[inline]
    fn height(&self) -> usize {
        self.height
    }

    #[inline]
    fn format(&self) -> PixelFormat {
        self.format
    }

    #[inline]
    fn color_masks(&self) -> ColorMasks {
        self.masks
    }

    #[inline]
    fn write_span(&mut self, x: usize, y: usize, src: &[u32]) {
        if y >= self.height || x >= self.width || src.is_empty() {
            return;
        }
        let len = src.len().min(self.width - x);
        let start = y * self.stride + x;
        copy_span_cached(&mut self.buf[start..start + len], &src[..len]);
    }

    #[inline]
    fn fill_span(&mut self, x: usize, y: usize, len: usize, packed_px: u32) {
        if y >= self.height || x >= self.width || len == 0 {
            return;
        }
        let clamped = len.min(self.width - x);
        let start = y * self.stride + x;
        fill_span_cached(&mut self.buf[start..start + clamped], packed_px);
    }

    #[inline]
    fn flush(&mut self) {}
}

/// Aus [`BootAnimState`] rekonstruierte, typsichere RAM-Puffer-Slices für den Kernel-Handoff.
pub struct SharedSplashBuffers<'a> {
    /// Vorgerenderter statischer Hintergrund (`width * height` Pixel).
    pub backbuffer: &'a mut [u32],
    /// RAM-Scratch-Puffer für flackerfreies Text-/Layer-Compositing.
    pub scratch: &'a mut [u32],
    /// Vorgerendertes Zahnrad-RGBA-Sprite (`logo_sprite_w * logo_sprite_h` Pixel).
    pub logo_gear: &'a mut [u32],
    /// Vorgerendertes Krabben-RGBA-Sprite (`logo_sprite_w * logo_sprite_h` Pixel).
    pub logo_crab: &'a mut [u32],
}

/// Zentralisiert die einmalige `unsafe`-Slice-Rekonstruktion aus [`BootAnimState`]
/// (Identity-Map, `phys_offset = 0`).
///
/// # Safety
/// - Alle in `anim` eingetragenen Adressen müssen gültige, 4-Byte-ausgerichtete,
///   sich nicht überlappende RAM-Bereiche mit den zugehörigen Größen referenzieren,
///   die für `'a` exklusiv nutzbar sind.
pub unsafe fn reconstruct_splash_buffers<'a>(
    anim: &BootAnimState,
    fb: &FramebufferInfo,
) -> Option<SharedSplashBuffers<'a>> {
    unsafe { reconstruct_splash_buffers_with_offset(anim, fb, 0) }
}

/// Rekonstruiert die Splash-Puffer aus [`BootAnimState`] unter Addition des
/// Direct-Physical-Map-Offsets `phys_offset` (`0xFFFF_8000_0000_0000` im Higher-Half-Kernel).
///
/// # Safety
/// - Alle in `anim` eingetragenen physischen Adressen müssen über `phys_offset + addr`
///   gültig, 4-Byte-ausgerichtet, überlappungsfrei und für `'a` exklusiv nutzbar sein.
pub unsafe fn reconstruct_splash_buffers_with_offset<'a>(
    anim: &BootAnimState,
    fb: &FramebufferInfo,
    phys_offset: u64,
) -> Option<SharedSplashBuffers<'a>> {
    if anim.backbuffer_addr == 0
        || anim.scratch_addr == 0
        || anim.logo_gear_addr == 0
        || anim.logo_crab_addr == 0
    {
        return None;
    }
    let fb_pixels = (fb.width as usize).checked_mul(fb.height as usize)?;
    let bb_pixels = (anim.backbuffer_bytes / 4) as usize;
    let sc_pixels = (anim.scratch_bytes / 4) as usize;
    let sprite_pixels = (anim.logo_sprite_w as usize).checked_mul(anim.logo_sprite_h as usize)?;
    if bb_pixels < fb_pixels || sc_pixels == 0 || sprite_pixels == 0 {
        return None;
    }
    // SAFETY: Vorbedingungen werden vom Aufrufer (Kernel-Handoff nach Bootloader-Allokation) garantiert.
    unsafe {
        let backbuffer = core::slice::from_raw_parts_mut(
            anim.backbuffer_addr.wrapping_add(phys_offset) as usize as *mut u32,
            bb_pixels,
        );
        let scratch = core::slice::from_raw_parts_mut(
            anim.scratch_addr.wrapping_add(phys_offset) as usize as *mut u32,
            sc_pixels,
        );
        let logo_gear = core::slice::from_raw_parts_mut(
            anim.logo_gear_addr.wrapping_add(phys_offset) as usize as *mut u32,
            sprite_pixels,
        );
        let logo_crab = core::slice::from_raw_parts_mut(
            anim.logo_crab_addr.wrapping_add(phys_offset) as usize as *mut u32,
            sprite_pixels,
        );
        Some(SharedSplashBuffers {
            backbuffer,
            scratch,
            logo_gear,
            logo_crab,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_fb_rejects_invalid_geometry() {
        let mut backing = vec![0u32; 8 * 8];
        let mut info = FramebufferInfo {
            base: backing.as_mut_ptr() as usize as u64,
            size: (backing.len() * 4) as u64,
            width: 8,
            height: 8,
            stride: 8,
            format: PixelFormat::Bgr,
            red_mask: 0,
            green_mask: 0,
            blue_mask: 0,
            _pad: 0,
        };
        assert!(unsafe { LinearFramebuffer::from_info(info) }.is_some());

        info.stride = 4;
        assert!(unsafe { LinearFramebuffer::from_info(info) }.is_none());

        info.stride = 8;
        info.size = 16;
        assert!(unsafe { LinearFramebuffer::from_info(info) }.is_none());

        info.size = (backing.len() * 4) as u64;
        info.base = 0;
        assert!(unsafe { LinearFramebuffer::from_info(info) }.is_none());
    }

    #[test]
    fn linear_fb_clips_out_of_bounds_writes() {
        let mut backing = vec![0x1111_1111u32; 10 * 6];
        let info = FramebufferInfo {
            base: backing.as_mut_ptr() as usize as u64,
            size: (backing.len() * 4) as u64,
            width: 8,
            height: 6,
            stride: 10,
            format: PixelFormat::Bgr,
            red_mask: 0,
            green_mask: 0,
            blue_mask: 0,
            _pad: 0,
        };
        let mut fb = unsafe { LinearFramebuffer::from_info(info) }.unwrap();
        fb.write_span(6, 2, &[0xAA, 0xBB, 0xCC, 0xDD]);
        fb.write_span(0, 6, &[0xEE]);
        fb.fill_span(5, 3, 20, 0x2222_2222);
        fb.fill_span(9, 1, 5, 0x3333_3333);
        fb.flush();

        assert_eq!(backing[2 * 10 + 6], 0xAA);
        assert_eq!(backing[2 * 10 + 7], 0xBB);
        assert_eq!(backing[2 * 10 + 8], 0x1111_1111); // Padding unberührt
        assert_eq!(backing[3 * 10 + 5], 0x2222_2222);
        assert_eq!(backing[3 * 10 + 7], 0x2222_2222);
        assert_eq!(backing[3 * 10 + 8], 0x1111_1111); // Padding unberührt
    }
}
