//! Zentraler Exception- und Panic-Handler (ohne Heap, mit prozeduraler Spline-Font).
//!
//! Bei einer CPU-Exception oder einem Rust-`panic!` wird:
//! 1. Die **zentrale Krabbe** (`logo_crab`-Sprite aus `BootAnimState`) per
//!    helligkeitserhaltendem Tint umgefärbt (**blau** = leicht/diagnostisch,
//!    **gelb** = Warnung/`panic!`, **lila** = kritisch/fatal wie `#PF`/`#GP`/`#DF`).
//! 2. Im unteren Bildschirmbereich ein großer, scharfer Exception-/Panic-Text
//!    über die vorhandene prozedurale Spline-Font (`ferrum_common::font`) gerendert.
//! 3. Ein vollständiger Diagnose-Dump auf `COM1` (`0x3F8`) ausgegeben.
//! 4. Ein laufender Intel-HDA-Stream (`SDCTL.RUN = 0`) sauber gestoppt.
//! 5. Die CPU dauerhaft angehalten (`cli; hlt`).

use core::fmt::Write;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

use ferrum_common::font::{
    dist_sq_seg_compact, fast_isqrt_u32, lookup_glyph, measure_text_px, tessellate_glyph_compact,
    SegCompact,
};
use ferrum_common::pixel::{pack_rgb, unpack_rgb};
use ferrum_common::{BootInfo, FrameSink, FramebufferInfo, PixelFormat};
use ferrum_hal::framebuf::{flush_wc, LinearFramebuffer};

use crate::arch::exceptions::{exception_name, exception_severity, ErrorSeverity, ExceptionFrame};
use crate::platform::{read_tsc, serial_write_str};

/// Globaler, heap-freier Crash-Kontext (einmalig in `kernel_entry` registriert).
#[derive(Clone, Copy)]
struct CrashContext {
    framebuffer: FramebufferInfo,
    has_framebuffer: bool,
    backbuffer_addr: u64,
    logo_crab_addr: u64,
    logo_sprite_w: usize,
    logo_sprite_h: usize,
    kernel_load_start: u64,
    kernel_load_end: u64,
    boot_start_tsc: u64,
    tsc_hz: u64,
    audio_sd_base: u64,
}

impl CrashContext {
    const fn empty() -> Self {
        Self {
            framebuffer: FramebufferInfo {
                base: 0,
                size: 0,
                width: 0,
                height: 0,
                stride: 0,
                format: PixelFormat::Bgr,
                red_mask: 0,
                green_mask: 0,
                blue_mask: 0,
                _pad: 0,
            },
            has_framebuffer: false,
            backbuffer_addr: 0,
            logo_crab_addr: 0,
            logo_sprite_w: 0,
            logo_sprite_h: 0,
            kernel_load_start: 0,
            kernel_load_end: 0,
            boot_start_tsc: 0,
            tsc_hz: 0,
            audio_sd_base: 0,
        }
    }
}

static mut CRASH_CTX: CrashContext = CrashContext::empty();
static IN_PANIC: AtomicBool = AtomicBool::new(false);

/// Registriert den globalen Crash-Kontext aus dem geprüften [`BootInfo`].
///
/// # Safety
/// Darf nur einmalig beim frühen Kernel-Start vor Auftreten von Exceptions/Panics
/// aufgerufen werden.
pub unsafe fn register_context(boot_info: &BootInfo) {
    let tsc_hz = if boot_info.anim.tsc_hz != 0 {
        boot_info.anim.tsc_hz
    } else {
        boot_info.audio.tsc_hz
    };
    unsafe {
        let lift = |p: u64| {
            if p != 0 {
                crate::mm::phys_to_virt_if_low(p) as u64
            } else {
                0
            }
        };
        CRASH_CTX = CrashContext {
            framebuffer: crate::mm::fb_info_virt(&boot_info.framebuffer),
            has_framebuffer: boot_info.has_framebuffer,
            backbuffer_addr: lift(boot_info.anim.backbuffer_addr),
            logo_crab_addr: lift(boot_info.anim.logo_crab_addr),
            logo_sprite_w: boot_info.anim.logo_sprite_w as usize,
            logo_sprite_h: boot_info.anim.logo_sprite_h as usize,
            kernel_load_start: boot_info
                .kernel_load_start
                .wrapping_add(crate::mm::KERNEL_VIRT_OFFSET),
            kernel_load_end: boot_info
                .kernel_load_end
                .wrapping_add(crate::mm::KERNEL_VIRT_OFFSET),
            boot_start_tsc: boot_info.anim.boot_start_tsc,
            tsc_hz,
            audio_sd_base: if boot_info.audio.active {
                lift(boot_info.audio.sd_base)
            } else {
                0
            },
        };
    }
}

/// Kleiner Stack-Textpuffer für `no_std`-Formatierung.
struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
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

impl<const N: usize> Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

/// Füllt ein dunkles Banner-Band im unteren Bildschirmbereich als lesbaren Hintergrund
/// für den großen Spline-Fehlertext (überdeckt den alten Titel-/Statusbereich).
fn clear_banner_band(fb: &FramebufferInfo, y0: usize, y1: usize, bg_rgb: (u8, u8, u8)) {
    let Some(mut fb_sink) = (unsafe { LinearFramebuffer::from_info(*fb) }) else {
        return;
    };
    let fb_w = fb_sink.width();
    let fb_h = fb_sink.height();
    if y0 >= fb_h {
        return;
    }
    let ye = y1.min(fb_h);
    let color = pack_rgb(fb, bg_rgb.0, bg_rgb.1, bg_rgb.2);
    fb_sink.fill_rect_nt(0, y0, fb_w, ye - y0, color);
    fb_sink.flush();
}

/// Zeichnet eine horizontal zentrierte Textzeile mit der prozeduralen Spline-Font
/// (anti-aliased, frei skalierbar, ohne Heap).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_spline_line_centered(
    fb: &FramebufferInfo,
    text: &str,
    center_y: i32,
    cap_h_px: i32,
    stroke_r_q4: i32,
    tracking_units: i32,
    fg_rgb: (u8, u8, u8),
    bg_rgb: (u8, u8, u8),
) {
    if fb.base == 0 || text.is_empty() || cap_h_px <= 0 {
        return;
    }
    let total_w = measure_text_px(text, cap_h_px, tracking_units);
    let cap_h_q4 = cap_h_px << 4;
    let origin_y_q4 = (center_y - cap_h_px / 2) << 4;
    let mut pen_x_q4 = ((fb.width as i32 - total_w) / 2) << 4;
    let aa_q4 = 14i32;
    let outer_q4 = stroke_r_q4 + aa_q4;
    let outer_sq = (outer_q4 as u32) * (outer_q4 as u32);
    let pad_px = (outer_q4 >> 4) + 2;
    let ptr = fb.base as *mut u32;
    // Kompaktes 20-B-Segmentarray (1.280 B statt 2.816 B Stack-Belegung).
    let mut segs: [SegCompact; 64] = [SegCompact::default(); 64];

    for &b in text.as_bytes() {
        let glyph = lookup_glyph(b);
        let n_segs = tessellate_glyph_compact(
            glyph,
            pen_x_q4,
            origin_y_q4,
            cap_h_q4,
            4,
            0,
            0,
            0,
            &mut segs,
        );
        if n_segs > 0 {
            let mut min_x = i32::MAX;
            let mut max_x = i32::MIN;
            let mut min_y = i32::MAX;
            let mut max_y = i32::MIN;
            for seg in &segs[..n_segs] {
                min_x = min_x.min(seg.ax.min(seg.bx));
                max_x = max_x.max(seg.ax.max(seg.bx));
                min_y = min_y.min(seg.ay.min(seg.by));
                max_y = max_y.max(seg.ay.max(seg.by));
            }
            let x0 = ((min_x >> 4) - pad_px).max(0);
            let x1 = ((max_x >> 4) + pad_px).min(fb.width as i32 - 1);
            let y0 = ((min_y >> 4) - pad_px).max(0);
            let y1 = ((max_y >> 4) + pad_px).min(fb.height as i32 - 1);
            for py in y0..=y1 {
                let py_q4 = (py << 4) + 8;
                let row = py as usize * (fb.stride as usize);
                for px in x0..=x1 {
                    let px_q4 = (px << 4) + 8;
                    let mut best = u32::MAX;
                    for seg in &segs[..n_segs] {
                        let d2 = dist_sq_seg_compact(px_q4, py_q4, *seg);
                        if d2 < best {
                            best = d2;
                        }
                    }
                    if best > outer_sq {
                        continue;
                    }
                    let d = fast_isqrt_u32(best) as i32;
                    let alpha = if d <= stroke_r_q4 {
                        255u32
                    } else {
                        let rem = outer_q4 - d;
                        ((rem.max(0) as u32) * 255 / aa_q4 as u32).min(255)
                    };
                    if alpha == 0 {
                        continue;
                    }
                    let inv = 255 - alpha;
                    let r = ((fg_rgb.0 as u32 * alpha + bg_rgb.0 as u32 * inv) / 255) as u8;
                    let g = ((fg_rgb.1 as u32 * alpha + bg_rgb.1 as u32 * inv) / 255) as u8;
                    let bl = ((fg_rgb.2 as u32 * alpha + bg_rgb.2 as u32 * inv) / 255) as u8;
                    unsafe { *ptr.add(row + px as usize) = pack_rgb(fb, r, g, bl) };
                }
            }
        }
        pen_x_q4 += ((glyph.advance as i32 + tracking_units) * cap_h_q4) / 14;
    }
}

/// 2-Plane-Exception-Modus (`SPRCTL_A = 0` + `256×256` zentrierte Fehler-Krabbe):
/// 1. Restauriert den sauberen dunklen Hintergrund auf `Primary Plane` (`DSPASURF`),
///    sodass das Terminal-Fenster augenblicklich verschwindet.
/// 2. Skaliert und tönt `logo_crab` in der Schweregrad-Farbe (**blau**, **gelb**, **lila**)
///    als `256×256`-`ARGB8888`-Cursor exakt in die Bildschirmmitte
///    `((width - 256) / 2, (height - 256) / 2)`.
/// 3. Loggt `[EXC-PLANE] spr_enabled=false cur_mode=256x256_ARGB cur_pos=(x,y)` auf `COM1`.
fn tint_central_crab(ctx: &CrashContext, severity: ErrorSeverity) {
    if !ctx.has_framebuffer || ctx.framebuffer.base == 0 {
        return;
    }
    let fb = &ctx.framebuffer;
    let dst = fb.base as *mut u32;

    // 1. Primary Plane sauber auf den dunklen Hintergrund zurücksetzen (Sprite aus!).
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let bb_slice = if ctx.backbuffer_addr != 0 {
        // SAFETY: `backbuffer_addr` zeigt auf den statischen RAM-Backbuffer mit `fb_w * fb_h` Pixeln.
        Some(unsafe { core::slice::from_raw_parts(ctx.backbuffer_addr as *const u32, fb_w * fb_h) })
    } else {
        None
    };
    if let (Some(mut fb_sink), Some(bb)) = (unsafe { LinearFramebuffer::from_info(*fb) }, bb_slice)
    {
        fb_sink.restore_from_backbuffer_nt(bb, 0, 0, fb_w, fb_h);
        fb_sink.flush();
    } else {
        clear_banner_band(fb, 0, fb_h, (0x08, 0x09, 0x0E));
    }

    // 2. Zentrale 256×256-Cursor-Krabbe (0 Überlapp mit dem unteren Fehler-Banner ab y >= 67 %).
    const CUR_SZ: usize = 256;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let fb_stride = fb.stride as usize;
    let cur_x = (fb_w as isize - CUR_SZ as isize) / 2;
    let cur_y = (fb_h as isize - CUR_SZ as isize) / 2;

    if ctx.logo_crab_addr != 0 && ctx.logo_sprite_w > 0 && ctx.logo_sprite_h > 0 {
        let (tr, tg, tb) = severity.tint_rgb();
        let src = ctx.logo_crab_addr as *const u32;

        for cy in 0..CUR_SZ {
            let py = cur_y + cy as isize;
            if py < 0 || py as usize >= fb_h {
                continue;
            }
            let sy = (cy * ctx.logo_sprite_h) / CUR_SZ;
            let srow = sy * ctx.logo_sprite_w;
            let drow = py as usize * fb_stride;

            for cx in 0..CUR_SZ {
                let px = cur_x + cx as isize;
                if px < 0 || px as usize >= fb_w {
                    continue;
                }
                let sx = (cx * ctx.logo_sprite_w) / CUR_SZ;
                // SAFETY: Alle Grenzen geprüft.
                let sp = unsafe { *src.add(srow + sx) };
                let a = (sp >> 24) & 0xFF;
                if a == 0 {
                    continue;
                }
                let sr = (sp >> 16) & 0xFF;
                let sg = (sp >> 8) & 0xFF;
                let sb = sp & 0xFF;
                let lum = (sr * 77 + sg * 150 + sb * 29) >> 8;
                let boost = (lum + 64).min(255);
                let nr = ((tr as u32 * boost) / 255).min(255);
                let ng = ((tg as u32 * boost) / 255).min(255);
                let nb = ((tb as u32 * boost) / 255).min(255);

                if a >= 250 {
                    unsafe {
                        *dst.add(drow + px as usize) = pack_rgb(fb, nr as u8, ng as u8, nb as u8);
                    }
                } else {
                    // Zero-VRAM-Read: Hintergrund ausschließlich aus dem RAM-Backbuffer lesen.
                    let (br, bg_g, bb) = match bb_slice {
                        Some(bb_ram) => {
                            let (r, g, b) =
                                unpack_rgb(fb, bb_ram[py as usize * fb_w + px as usize]);
                            (r as u32, g as u32, b as u32)
                        }
                        None => (0x08u32, 0x09u32, 0x0Eu32),
                    };
                    let inv = 255 - a;
                    let r = ((nr * a + br * inv) / 255) as u8;
                    let g = ((ng * a + bg_g * inv) / 255) as u8;
                    let b = ((nb * a + bb * inv) / 255) as u8;
                    unsafe { *dst.add(drow + px as usize) = pack_rgb(fb, r, g, b) };
                }
            }
        }
        flush_wc();
    }

    let mut msg = StackBuf::<96>::new();
    let _ = writeln!(
        msg,
        "[EXC-PLANE] spr_enabled=false cur_mode=256x256_ARGB cur_pos=({},{})",
        cur_x, cur_y
    );
    serial_write_str(msg.as_str());
}

/// Zeichnet den großen Exception-/Panic-Banner unterhalb der zentralen `256×256`-Cursor-Krabbe
/// (`y >= 67 %`, 0 px Überlappung auf `1280×800` & `2560×1600`).
fn render_crash_banner(
    ctx: &CrashContext,
    severity: ErrorSeverity,
    headline: &str,
    line2: &str,
    line3: &str,
) {
    if !ctx.has_framebuffer || ctx.framebuffer.base == 0 {
        return;
    }
    let fb = &ctx.framebuffer;
    let h = fb.height as usize;
    let bg = (0x08, 0x09, 0x0E);
    let accent = severity.tint_rgb();
    let band_y0 = h * 67 / 100;
    clear_banner_band(fb, band_y0, h, bg);

    // Feine farbige Trennlinie am oberen Rand des Fehler-Banners.
    let bar_h = (h / 200).max(2);
    let bar_color = pack_rgb(fb, accent.0, accent.1, accent.2);
    if let Some(mut fb_sink) = unsafe { LinearFramebuffer::from_info(*fb) } {
        fb_sink.fill_rect_nt(0, band_y0, fb_sink.width(), bar_h, bar_color);
        fb_sink.flush();
    }

    let head_h = (h as i32 * 85 / 1000).max(24);
    let head_stroke = (head_h * 16 * 6 / 100).max(26);
    let mid_h = (h as i32 * 30 / 1000).max(12);
    let mid_stroke = (mid_h * 16 * 6 / 100).max(15);
    let sub_h = (h as i32 * 22 / 1000).max(11);
    let sub_stroke = (sub_h * 16 * 5 / 100).max(12);

    let y_head = (h * 75 / 100) as i32;
    let y_mid = (h * 85 / 100) as i32;
    let y_sub = (h * 93 / 100) as i32;

    draw_spline_line_centered(fb, headline, y_head, head_h, head_stroke, 2, accent, bg);
    if !line2.is_empty() {
        draw_spline_line_centered(
            fb,
            line2,
            y_mid,
            mid_h,
            mid_stroke,
            1,
            (0xEE, 0xF1, 0xF6),
            bg,
        );
    }
    if !line3.is_empty() {
        draw_spline_line_centered(
            fb,
            line3,
            y_sub,
            sub_h,
            sub_stroke,
            1,
            (0xA6, 0xAF, 0xBD),
            bg,
        );
    }
}

/// Kurze, markante Überschrift für den großen Exception-Banner.
const fn short_exception_title(vector: u64) -> &'static str {
    match vector {
        0 => "DE DIVIDE ERROR",
        1 => "DB DEBUG",
        2 => "NMI INTERRUPT",
        3 => "BP BREAKPOINT",
        4 => "OF OVERFLOW",
        5 => "BR BOUND RANGE",
        6 => "UD INVALID OPCODE",
        7 => "NM NO FPU",
        8 => "DF DOUBLE FAULT",
        10 => "TS INVALID TSS",
        11 => "NP NOT PRESENT",
        12 => "SS STACK FAULT",
        13 => "GP FAULT",
        14 => "PF PAGE FAULT",
        16 => "MF X87 FAULT",
        17 => "AC ALIGNMENT",
        18 => "MC MACHINE CHECK",
        19 => "XM SIMD FAULT",
        _ => "CPU EXCEPTION",
    }
}

/// Stoppt einen laufenden Intel-HDA-Stream (`SDCTL.RUN = 0`), damit bei einem Absturz
/// kein Endlos-Sound stehen bleibt.
fn stop_hda_stream(ctx: &CrashContext) {
    if ctx.audio_sd_base == 0 {
        return;
    }
    let sd_ctl = ctx.audio_sd_base as *mut u32;
    unsafe {
        let cur = core::ptr::read_volatile(sd_ctl);
        core::ptr::write_volatile(sd_ctl, cur & !0x02);
    }
}

fn uptime_ms(ctx: &CrashContext) -> u64 {
    if ctx.tsc_hz == 0 {
        return 0;
    }
    let delta = read_tsc().wrapping_sub(ctx.boot_start_tsc);
    ((delta as u128).saturating_mul(1_000) / ctx.tsc_hz as u128) as u64
}

fn halt_forever() -> ! {
    loop {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
        }
        #[cfg(not(target_arch = "x86_64"))]
        core::hint::spin_loop();
    }
}

/// Behandelt jede unbehandelte Ring-0-CPU-Exception (`0..=31`): Krabbe einfärben, großer
/// Spline-Text, Serial-Dump, HDA-Stop, Halt.
///
/// Ring-3-Prozess-Faults (`CS & 3 == 3`) werden vorab in
/// [`crate::arch::exceptions::rust_exception_dispatch`] abgefangen und lösen weder
/// `IN_EXCEPTION` noch diesen 2-Plane-Crash-Screen aus.
pub fn handle_exception(frame: &ExceptionFrame, cr2: u64) -> ! {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
    }
    if crate::arch::exceptions::is_user_mode_cs(frame.cs) {
        serial_write_str(
            "[USER-FAULT-UNHANDLED] Ring-3-Exception ohne aktiven UserFaultHandler!\n",
        );
    }
    crate::arch::apic::stop_on_crash();
    crate::media_worker::MEDIA_CHANNEL.trigger_crash_freeze();
    crate::arch::apic::broadcast_crash_stop_others();
    let ctx = unsafe { CRASH_CTX };
    let severity = exception_severity(frame.vector);
    stop_hda_stream(&ctx);
    tint_central_crab(&ctx, severity);

    let mut line2 = StackBuf::<80>::new();
    let _ = write!(
        line2,
        "RIP 0x{:X}  ERR 0x{:X}  VEC {}",
        frame.rip, frame.error_code, frame.vector
    );
    let mut line3 = StackBuf::<80>::new();
    if frame.vector == 14 {
        let _ = write!(line3, "CR2 0x{:X} - System halted", cr2);
    } else {
        let _ = write!(line3, "System halted (COM1 dump complete)");
    }
    render_crash_banner(
        &ctx,
        severity,
        short_exception_title(frame.vector),
        line2.as_str(),
        line3.as_str(),
    );

    let in_kernel = frame.rip >= ctx.kernel_load_start
        && ctx.kernel_load_end > ctx.kernel_load_start
        && frame.rip < ctx.kernel_load_end;

    let mut out = StackBuf::<1024>::new();
    let _ = writeln!(out, "\n========================================");
    let _ = writeln!(
        out,
        "[KERNEL EXCEPTION] {} (vec={}, err=0x{:X}, {})",
        exception_name(frame.vector),
        frame.vector,
        frame.error_code,
        severity.label()
    );
    let _ = writeln!(
        out,
        "RIP=0x{:016X} (in_kernel={}) CS=0x{:X} RFLAGS=0x{:X}",
        frame.rip, in_kernel, frame.cs, frame.rflags
    );
    let _ = writeln!(
        out,
        "RSP=0x{:016X} SS=0x{:X} uptime={} ms",
        frame.rsp,
        frame.ss,
        uptime_ms(&ctx)
    );
    if frame.vector == 14 {
        let e = frame.error_code;
        let cr3 = crate::mm::paging::read_cr3();
        let (sg_start, sg_end) = crate::mm::stack_guard_range();
        let guard_tag = if cr2 < 0x1000 {
            "NULL-GUARD"
        } else if sg_start != 0 && cr2 >= sg_start && cr2 < sg_end {
            "STACK-GUARD"
        } else {
            "none"
        };
        let _ = writeln!(
            out,
            "CR2=0x{:016X} CR3=0x{:016X} guard={} [P={} W/R={} U/S={} RSVD={} I/D={}]",
            cr2,
            cr3,
            guard_tag,
            e & 1,
            (e >> 1) & 1,
            (e >> 2) & 1,
            (e >> 3) & 1,
            (e >> 4) & 1
        );
    }
    let _ = writeln!(
        out,
        "RAX={:016X} RBX={:016X} RCX={:016X} RDX={:016X}",
        frame.rax, frame.rbx, frame.rcx, frame.rdx
    );
    let _ = writeln!(
        out,
        "RSI={:016X} RDI={:016X} RBP={:016X} R8 ={:016X}",
        frame.rsi, frame.rdi, frame.rbp, frame.r8
    );
    let _ = writeln!(
        out,
        "R9 ={:016X} R10={:016X} R11={:016X} R12={:016X}",
        frame.r9, frame.r10, frame.r11, frame.r12
    );
    let _ = writeln!(
        out,
        "R13={:016X} R14={:016X} R15={:016X}",
        frame.r13, frame.r14, frame.r15
    );
    let _ = writeln!(
        out,
        "System halted.\n========================================"
    );
    serial_write_str(out.as_str());
    halt_forever()
}

/// Behandelt Rust-`panic!` (gelbe Krabbe, großer Spline-Text, Serial-Dump, HDA-Stop, Halt).
pub fn handle_panic(info: &PanicInfo) -> ! {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
    }
    crate::arch::apic::stop_on_crash();
    crate::media_worker::MEDIA_CHANNEL.trigger_crash_freeze();
    crate::arch::apic::broadcast_crash_stop_others();
    if IN_PANIC.swap(true, Ordering::SeqCst) {
        halt_forever();
    }
    let ctx = unsafe { CRASH_CTX };
    let severity = ErrorSeverity::WarnYellow;
    stop_hda_stream(&ctx);
    tint_central_crab(&ctx, severity);

    let mut line2 = StackBuf::<72>::new();
    let _ = write!(line2, "{}", info.message());
    let mut line3 = StackBuf::<72>::new();
    if let Some(loc) = info.location() {
        let _ = write!(line3, "{}:{}:{}", loc.file(), loc.line(), loc.column());
    } else {
        let _ = write!(line3, "System halted");
    }
    render_crash_banner(
        &ctx,
        severity,
        "KERNEL PANIC",
        line2.as_str(),
        line3.as_str(),
    );

    let mut out = StackBuf::<512>::new();
    let _ = writeln!(out, "\n========================================");
    let _ = writeln!(out, "[KERNEL PANIC] ({})", severity.label());
    let _ = writeln!(out, "Message: {}", info.message());
    if let Some(loc) = info.location() {
        let _ = writeln!(
            out,
            "Location: {}:{}:{}",
            loc.file(),
            loc.line(),
            loc.column()
        );
    }
    let _ = writeln!(out, "uptime={} ms | System halted.", uptime_ms(&ctx));
    let _ = writeln!(out, "========================================");
    serial_write_str(out.as_str());
    halt_forever()
}
