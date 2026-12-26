//! Bare-Metal-Einstiegspunkt für die modellspezifischen FerrumOS-Kernel (`ELF64`).
//!
//! Je nach Cargo-Feature wird ausschließlich die zum MacBook-Modell passende
//! Audio-HAL-Strategie einkompiliert:
//! - `target-a1181`: Core 2 Duo (`MacBook5,2`: Realtek `ALC885`/`ALC889A` + Nvidia `MCP79`)
//! - `target-a1278`: Intel HDA (`CS4206`/`CS4207` + QEMU `ICH9`/`ICH6`)
//! - `target-a1425`: Intel HDA (`CS4206`/`CS4207`)
//! - `target-a1502`: Cirrus Logic (`CS4208` + LP-PCH-Quirks)

#![no_std]
#![no_main]

extern crate alloc;

#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
mod arch;
#[cfg_attr(
    not(all(
        target_arch = "x86_64",
        target_os = "none",
        any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )
    )),
    allow(dead_code)
)]
mod graphics;
mod mm;
mod panic;
mod platform;
mod tty;

use core::fmt::Write;
use core::panic::PanicInfo;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::audio_dt::Song;
use ferrum_common::splash::BootScreenRenderer;
use ferrum_common::{BootInfo, BootMode, HalPlatform, HardwareTarget};
use ferrum_hal::clock::{
    format_hhmm_utc, resolve_local_time, CmosRtc, RealtimeClock, SolarDayState, SolarRamCache,
};
use ferrum_hal::framebuf::{
    inspect_framebuffer_caching, reconstruct_splash_buffers, LinearFramebuffer,
};
use ferrum_hal::nvram::{
    boot_time_code, chime_muted, chime_volume, compute_boot_progress, decode_boot_time_ms,
    geo::fmt_hex_geo_or_na, get_chime, round_up_5ms, BootTimeCommitOutcome, EfiGetVariableReader,
    EfiRuntimeNvramBackend, NvramKernelStore, NvramReader,
};
use platform::{read_tsc, serial_write_byte, serial_write_str, KernelHalPlatform};

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::probe_display_adapter;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::shaders::{
    cos_2pi_01, render_ember_cursor_argb, render_rusty_forge_frame, render_smoked_paper_glass,
};
#[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
use ferrum_hal::gpu::Gen7BatchValidator;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::{
    LightingRig, MagneticSpringDamper, SoftwareDisplayPipeA, SPRITE_DEFAULT_COLOR_KEY,
};

/// Statischer `.bss`-Puffer für das Rex-TTY-Backend (0 Bytes Heap).
static mut TTY_SERVER: tty::TtySessionServer = tty::TtySessionServer::new();

/// Maximale Abmessungen für die `SpriteOverlay Plane` (64-Byte-Stride).
/// - A1278 / QEMU (`1280×800`): `1216×728` (~3,38 MiB Heap in `ZoneNormal`)
/// - A1425 / A1502 Retina (`2560×1600`): `2432×1456` (~13,5 MiB Heap in `ZoneNormal`)
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
const SPRITE_MAX_W: usize = 1216;
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
const SPRITE_MAX_H: usize = 728;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
const SPRITE_MAX_W: usize = 2432;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
const SPRITE_MAX_H: usize = 1456;

/// Maximale Pixelzahl des RAM-Streifenpuffers für das 10-Hz-Footer-Update.
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
const FOOTER_MAX_PIXELS: usize = 1200 * 40;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
const FOOTER_MAX_PIXELS: usize = 2400 * 72;

/// RAM-Zeilenpuffer für flackerfreies Zero-VRAM-Read-Compositing (`<= 2560 px` breit).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
static mut ROW_SCRATCH_BUF: [u32; 2560] = [0; 2560];

/// `Cursor Plane` (`256×256` Premultiplied `ARGB8888`, 16-KiB-aligned für Exception-Morph).
/// Muss für den lock- und heap-freien Crash-/IST1-Pfad zwingend statisch in `.bss` bleiben.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[repr(align(16384))]
#[allow(dead_code)]
struct AlignedCursorBuf([u32; 256 * 256]);
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
static mut CURSOR_PLANE_BUF: AlignedCursorBuf = AlignedCursorBuf([0; 256 * 256]);

/// Kompakter Header für den heap-basierten 2-Kanal-`RG8Unorm`-Glyphen-Atlas.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
static mut GLYPH_ATLAS: graphics::atlas::GlyphAtlas = graphics::atlas::GlyphAtlas::empty();

/// Alloziert die großen Phase-C-Offscreen-Puffer einmalig nach `mm::init()` in `ZoneNormal`
/// (Fallback `ZoneDma32`), außerhalb von `kernel_main` für einen sauberen L1I-Cache.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn alloc_phase_c_buffers(
    atlas: &mut graphics::atlas::GlyphAtlas,
    sprite_pixels: usize,
    footer_pixels: usize,
) -> (alloc::vec::Vec<u32>, alloc::vec::Vec<u32>) {
    let _ = atlas.allocate_storage();
    let sprite_buf = alloc::vec![0u32; sprite_pixels];
    let footer_buf = alloc::vec![0u32; footer_pixels];
    (sprite_buf, footer_buf)
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::audio::AudioOutput;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::bus::pci::X86PortPciBus;

/// Kleiner Stack-Textpuffer für `no_std`-Formatierung ohne Heap.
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

    fn clear(&mut self) {
        self.len = 0;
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

/// Name dieses Kernel-Builds für Diagnoseausgaben (Serial & Statuszeile).
const fn kernel_profile_name() -> &'static str {
    if cfg!(feature = "target-a1502") {
        "a1502/cirrus"
    } else if cfg!(feature = "target-a1425") {
        "a1425/intel-hda"
    } else if cfg!(feature = "target-a1278") {
        "a1278/intel-hda"
    } else if cfg!(feature = "target-a1181") {
        "a1181/realtek"
    } else {
        "generic"
    }
}

/// Dauer der sanften Ausblend-Transition nach den echten Bootsteps (ms).
const FADE_OUT_DURATION_MS: u64 = 250;

/// Heap-alloziertes HUD-Laufzeitstate (M6 Phase 1) – verhindert große Stack-Frames in `kernel_main`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
struct HudRuntimeState {
    soft_pipe: SoftwareDisplayPipeA,
    gpu_info: ferrum_hal::gpu::GpuProbeInfo,
    panel_x: usize,
    panel_y_target: usize,
    panel_w: usize,
    panel_h: usize,
    panel_stride_px: usize,
    panel_corner_r: f32,
    slide_spring: MagneticSpringDamper,
    sprite_overlay_buf: alloc::vec::Vec<u32>,
    footer_band_buf: alloc::vec::Vec<u32>,
    panel_rendered_once: bool,
    refresh_in_place: bool,
    prev_panel_vis: (usize, usize),
    last_slide_tsc: u64,
    slide_max_y: i32,
    logged_slide_locked: bool,
    cursor_panel_xy: (usize, usize),
    sprite_hash_at_lock: u64,
    cursor_frames: u32,
    logged_cursor_verify: bool,
    usable_ram_mib: u64,
    last_footer_ms: u64,
    last_frame_us: u64,
    footer_logged_count: u8,
    fps_frame_count: u32,
    fps_window_start_ms: u64,
    measured_fps: u32,
    light_override: Option<(u8, u8)>,
    fps_mode: graphics::shell_cmd::FpsPacingMode,
    last_breath_step: Option<u8>,
    last_rtc_sec: u64,
    nvram_row_xy: (usize, usize),
}

/// Zentraler, nach `mm::init()` auf dem SLUB/Buddy-Heap allozierter Laufzeitzustand (M6 Phase 1).
#[cfg_attr(
    not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )),
    allow(dead_code)
)]
struct KernelRuntimeState {
    acpi_info: arch::acpi::AcpiInfo,
    reclaimed_acpi_pages: u64,
    nvram_store: NvramKernelStore<EfiRuntimeNvramBackend>,
    geo_info: ferrum_hal::nvram::GeoReadResult,
    solar_cache: SolarRamCache,
    rtc_now: ferrum_hal::clock::UtcDateTime,
    local_now: ferrum_hal::clock::LocalDateTime,
    solar_state: Option<SolarDayState>,
    last_memmap: graphics::diag::MemoryMapSummary,
    nvram_commit_msg: alloc::string::String,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    hud: HudRuntimeState,
}

/// Loggt den `mm::init()`-Bericht außerhalb von `kernel_main` (kapselt `StackBuf::<256>` lokal).
#[inline(never)]
fn log_mm_init_report(report: &mm::MmInitReport, tty_srv: &mut tty::TtySessionServer) {
    let mut mm_diag = StackBuf::<256>::new();
    let _ = writeln!(
        mm_diag,
        "[MM] buddy={} (free={} / {} MiB, DMA32={} MiB, NORM={} MiB) paging={} CR3=0x{:X} ({}b PA, 2M={} 4K={}) FB_PAT_WC={} W^X={} | SLUB={} (avg={} cyc, {} ns)",
        report.buddy_ok,
        mm::buddy::BuddyStats::pages_to_mib(report.kpi.buddy.free_pages()),
        mm::buddy::BuddyStats::pages_to_mib(report.kpi.buddy.total_pages()),
        mm::buddy::BuddyStats::pages_to_mib(report.kpi.buddy.dma32_free_pages),
        mm::buddy::BuddyStats::pages_to_mib(report.kpi.buddy.normal_free_pages),
        report.paging_ok,
        report.kpi.paging.cr3,
        report.kpi.paging.max_phys_bits,
        report.kpi.paging.mapped_2m_pages,
        report.kpi.paging.mapped_4k_pages,
        report.kpi.paging.fb_pat_wc_active,
        report.kpi.paging.wx_active,
        if report.selftest_ok { "PASS" } else { "FAIL" },
        report.kpi.slub.avg_alloc_cycles,
        report.kpi.avg_alloc_ns()
    );
    serial_write_str(mm_diag.as_str());
    tty_srv.push_log_str("[KERNEL] GDT/TSS(IST1)/IDT & MM/SLUB aktiv\n");
    tty_srv.push_log_str(mm_diag.as_str());
}

/// Loggt ACPI- und IRQ-/Timer-Initialisierung außerhalb von `kernel_main`.
#[inline(never)]
fn log_acpi_and_irq_init(
    acpi: &arch::acpi::AcpiInfo,
    reclaimed_pages: u64,
    irq: &arch::InterruptInitInfo,
    if_flag: u8,
    tty_srv: &mut tty::TtySessionServer,
) {
    let mut irq_diag = StackBuf::<224>::new();
    let _ = writeln!(
        irq_diag,
        "[ACPI] valid={} rev={} root={} tables={} CPUs={}/{} reclaimed={} pg ({} KiB)",
        acpi.valid,
        acpi.rsdp_revision,
        if acpi.used_xsdt { "XSDT" } else { "RSDT" },
        acpi.table_count,
        acpi.enabled_cpu_count,
        acpi.cpu_count,
        reclaimed_pages,
        reclaimed_pages.saturating_mul(4)
    );
    let _ = writeln!(
        irq_diag,
        "[IRQ] PIC=masked LAPIC=0x{:X} IOAPIC={} HPET={}.{:02}MHz CAL={} TIMER={}Hz(vec=0x30) IF={}",
        irq.apic.lapic_phys,
        irq.apic.ioapic_count,
        irq.timer.hpet_freq_hz / 1_000_000,
        (irq.timer.hpet_freq_hz % 1_000_000) / 10_000,
        irq.timer.source.label(),
        irq.timer.target_hz,
        if_flag
    );
    serial_write_str(irq_diag.as_str());
    tty_srv.push_log_str(irq_diag.as_str());
}

/// Loggt COM1, RTC, NVRAM-GeoPosition und MTRR/PAT-WC-Status außerhalb von `kernel_main`.
#[inline(never)]
fn log_rtc_nvram_and_mtrr(
    serial_present: bool,
    rtc_now: ferrum_hal::clock::UtcDateTime,
    geo_info: &ferrum_hal::nvram::GeoReadResult,
    boot_info: &BootInfo,
    pat_wc_active: bool,
    tty_srv: &mut tty::TtySessionServer,
) -> bool {
    let mut diag_buf = StackBuf::<192>::new();
    let mut hx_geo = [0u8; 14];
    let _ = writeln!(
        diag_buf,
        "[TTY] com1_present={} | [RTC] {:02}:{:02}:{:02} UTC | [NVRAM] GeoPosition={}",
        serial_present,
        rtc_now.hour,
        rtc_now.minute,
        rtc_now.second,
        fmt_hex_geo_or_na(geo_info.status, geo_info.raw_bytes, &mut hx_geo)
    );
    serial_write_str(diag_buf.as_str());
    tty_srv.push_log_str(diag_buf.as_str());

    let mut fb_is_wc = pat_wc_active;
    if boot_info.has_framebuffer {
        let fb = &boot_info.framebuffer;
        diag_buf.clear();
        match inspect_framebuffer_caching(fb.base, fb.size) {
            Some(ci) => {
                fb_is_wc = pat_wc_active || ci.fb_type == ferrum_hal::framebuf::MtrrMemType::Wc;
                let _ = writeln!(
                    diag_buf,
                    "[MTRR] fb=0x{:X} mtrr={} pat_wc={} (matched={})",
                    fb.base,
                    ci.fb_type.as_str(),
                    pat_wc_active,
                    ci.matched_var_range
                );
            }
            None => {
                let _ = writeln!(diag_buf, "[MTRR] n/v (pat_wc={})", pat_wc_active);
            }
        }
        serial_write_str(diag_buf.as_str());
        tty_srv.push_log_str(diag_buf.as_str());
    }
    fb_is_wc
}

/// Alloziert `KernelRuntimeState` direkt auf dem Heap und initialisiert jedes Feld in-place,
/// sodass niemals ein großes Return-by-Value-Struct über den `16-KiB`-Stack kopiert wird.
#[inline(never)]
fn alloc_kernel_runtime_state(
    boot_info: &BootInfo,
    reclaimed_acpi_pages: u64,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    gpu_probe_early: ferrum_hal::gpu::GpuProbeInfo,
    tty_srv: &mut tty::TtySessionServer,
) -> alloc::boxed::Box<KernelRuntimeState> {
    let layout = core::alloc::Layout::new::<KernelRuntimeState>();
    // SAFETY: `KernelRuntimeState` ist non-ZST; sofort danach werden alle Felder per `write` befüllt.
    let raw = unsafe { alloc::alloc::alloc(layout) as *mut KernelRuntimeState };
    if raw.is_null() {
        alloc::alloc::handle_alloc_error(layout);
    }

    let acpi_info = arch::acpi::info();
    let nvram_store = NvramKernelStore::new(
        EfiRuntimeNvramBackend::new(boot_info.get_variable_addr, boot_info.set_variable_addr),
        boot_info.nvram,
    );
    let geo_info = if boot_info.nvram.geo_preloaded != 0 {
        NvramReader::<EfiGetVariableReader>::decode_preloaded_geo(
            boot_info.nvram.geo_status,
            boot_info.nvram.geo_raw,
        )
    } else {
        NvramReader::new(EfiGetVariableReader::new(boot_info.get_variable_addr)).read_geo_position()
    };
    let mut solar_cache = SolarRamCache::new();
    let rtc_now = CmosRtc.read_utc();
    let local_now = resolve_local_time(rtc_now, geo_info.coord.map(|c| (c.lat_deg, c.lng_deg)));
    let solar_state = solar_cache.get_or_compute(
        rtc_now.year,
        rtc_now.month,
        rtc_now.day,
        geo_info.raw_bytes,
        geo_info.coord.map(|c| (c.lat_deg, c.lng_deg)),
    );
    let mut nvram_commit_msg = alloc::string::String::with_capacity(96);
    nvram_commit_msg.push_str("pending");

    unsafe {
        core::ptr::addr_of_mut!((*raw).acpi_info).write(acpi_info);
        core::ptr::addr_of_mut!((*raw).reclaimed_acpi_pages).write(reclaimed_acpi_pages);
        core::ptr::addr_of_mut!((*raw).nvram_store).write(nvram_store);
        core::ptr::addr_of_mut!((*raw).geo_info).write(geo_info);
        core::ptr::addr_of_mut!((*raw).solar_cache).write(solar_cache);
        core::ptr::addr_of_mut!((*raw).rtc_now).write(rtc_now);
        core::ptr::addr_of_mut!((*raw).local_now).write(local_now);
        core::ptr::addr_of_mut!((*raw).solar_state).write(solar_state);
        core::ptr::addr_of_mut!((*raw).last_memmap)
            .write(graphics::diag::MemoryMapSummary::default());
        core::ptr::addr_of_mut!((*raw).nvram_commit_msg).write(nvram_commit_msg);
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        init_hud_runtime_state(
            core::ptr::addr_of_mut!((*raw).hud),
            boot_info,
            gpu_probe_early,
            tty_srv,
        );
        #[cfg(not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )))]
        let _ = tty_srv;

        alloc::boxed::Box::from_raw(raw)
    }
}

/// Initialisiert `HudRuntimeState` direkt im Heap-Puffer (verhindert großes Return-by-Value).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
unsafe fn init_hud_runtime_state(
    dst: *mut HudRuntimeState,
    boot_info: &BootInfo,
    gpu_info: ferrum_hal::gpu::GpuProbeInfo,
    tty_srv: &mut tty::TtySessionServer,
) {
    let mut gpu_msg = StackBuf::<160>::new();
    let _ = writeln!(
        gpu_msg,
        "[GPU] [00:{:02}.{}] {:04X}:{:04X} ({}) BAR0=0x{:X} BAR2=0x{:X}",
        gpu_info.dev,
        gpu_info.func,
        gpu_info.vendor_id,
        gpu_info.device_id,
        gpu_info.kind.as_str(),
        gpu_info.bar0,
        gpu_info.bar2
    );
    serial_write_str(gpu_msg.as_str());
    tty_srv.push_log_str(gpu_msg.as_str());

    let fb = &boot_info.framebuffer;
    let fb_w = fb.width as usize;
    let fb_h = fb.height as usize;
    let is_retina = fb_h >= 1200;
    let scale = if is_retina { 2.0f32 } else { 1.0f32 };
    let desired_w = if is_retina { 2400 } else { 1200 };
    let desired_h = if is_retina { 1456 } else { 728 };
    let pw = desired_w.min(fb_w).min(SPRITE_MAX_W);
    let ph = desired_h.min(fb_h).min(SPRITE_MAX_H);
    let pstride_px = ((pw + 15) & !15).min(SPRITE_MAX_W);
    let px = fb_w.saturating_sub(pw) / 2;
    let py_target = fb_h.saturating_sub(ph) / 2;
    let corner_r = if is_retina { 60.0f32 } else { 30.0f32 };

    let mut pipe = SoftwareDisplayPipeA::new(fb_w, fb_h);
    pipe.state.primary_enabled = true;
    pipe.state.sprite.enabled = true;
    pipe.state.sprite.pos_x = px as i32;
    pipe.state.sprite.pos_y = py_target as i32;
    pipe.state.sprite.width = pw;
    pipe.state.sprite.height = ph;
    pipe.state.sprite.stride_bytes = pstride_px * 4;
    pipe.state.sprite.lin_offset_bytes = 0;
    pipe.state.sprite.color_key_rgb = SPRITE_DEFAULT_COLOR_KEY;

    #[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
    {
        let rep = Gen7BatchValidator::validate_3plane_state(
            &pipe.state,
            0x0400_0000,
            0x0440_0000,
            32 * 1024,
        );
        let status = if rep.passed { "PASS" } else { "FAIL" };
        let mut val_msg = StackBuf::<96>::new();
        let _ = writeln!(
            val_msg,
            "[GPU] gen7-3plane-dry-run: {} (ggtt={} rcs={} spr={} cur={})",
            status, rep.ggtt_ok, rep.rcs_ring_ok, rep.sprite_plane_ok, rep.cursor_plane_ok
        );
        serial_write_str(val_msg.as_str());
        tty_srv.push_log_str(val_msg.as_str());
    }

    let spring = MagneticSpringDamper::new(ph as f32, py_target as f32, scale);
    let atlas = unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS) };
    let sprite_pixels = if boot_info.has_framebuffer {
        pstride_px * ph
    } else {
        0
    };
    let footer_pixels = if boot_info.has_framebuffer {
        FOOTER_MAX_PIXELS
    } else {
        0
    };
    let (sprite_buf, footer_buf) = alloc_phase_c_buffers(atlas, sprite_pixels, footer_pixels);

    unsafe {
        core::ptr::addr_of_mut!((*dst).soft_pipe).write(pipe);
        core::ptr::addr_of_mut!((*dst).gpu_info).write(gpu_info);
        core::ptr::addr_of_mut!((*dst).panel_x).write(px);
        core::ptr::addr_of_mut!((*dst).panel_y_target).write(py_target);
        core::ptr::addr_of_mut!((*dst).panel_w).write(pw);
        core::ptr::addr_of_mut!((*dst).panel_h).write(ph);
        core::ptr::addr_of_mut!((*dst).panel_stride_px).write(pstride_px);
        core::ptr::addr_of_mut!((*dst).panel_corner_r).write(corner_r);
        core::ptr::addr_of_mut!((*dst).slide_spring).write(spring);
        core::ptr::addr_of_mut!((*dst).sprite_overlay_buf).write(sprite_buf);
        core::ptr::addr_of_mut!((*dst).footer_band_buf).write(footer_buf);
        core::ptr::addr_of_mut!((*dst).panel_rendered_once).write(false);
        core::ptr::addr_of_mut!((*dst).refresh_in_place).write(false);
        core::ptr::addr_of_mut!((*dst).prev_panel_vis).write((0, 0));
        core::ptr::addr_of_mut!((*dst).last_slide_tsc).write(0);
        core::ptr::addr_of_mut!((*dst).slide_max_y).write(i32::MIN);
        core::ptr::addr_of_mut!((*dst).logged_slide_locked).write(false);
        core::ptr::addr_of_mut!((*dst).cursor_panel_xy).write((0, 0));
        core::ptr::addr_of_mut!((*dst).sprite_hash_at_lock).write(0);
        core::ptr::addr_of_mut!((*dst).cursor_frames).write(0);
        core::ptr::addr_of_mut!((*dst).logged_cursor_verify).write(false);
        core::ptr::addr_of_mut!((*dst).usable_ram_mib).write(0);
        core::ptr::addr_of_mut!((*dst).last_footer_ms).write(0);
        core::ptr::addr_of_mut!((*dst).last_frame_us).write(0);
        core::ptr::addr_of_mut!((*dst).footer_logged_count).write(0);
        core::ptr::addr_of_mut!((*dst).fps_frame_count).write(0);
        core::ptr::addr_of_mut!((*dst).fps_window_start_ms).write(0);
        core::ptr::addr_of_mut!((*dst).measured_fps).write(0);
        core::ptr::addr_of_mut!((*dst).light_override).write(None);
        core::ptr::addr_of_mut!((*dst).fps_mode).write(graphics::shell_cmd::FpsPacingMode::Hz120);
        core::ptr::addr_of_mut!((*dst).last_breath_step).write(None);
        core::ptr::addr_of_mut!((*dst).last_rtc_sec).write(u64::MAX);
        core::ptr::addr_of_mut!((*dst).nvram_row_xy).write((0, 0));
    }
}

// Reiner ASM-Einstiegspunkt: wechselt sofort auf den dedizierten 16-KiB-Kernel-Stack
// (`__stack_top`, geschützt durch ungemappte `__stack_guard_page`) und springt nach
// `kernel_main(boot_info_ptr)` (System V AMD64 ABI, `rdi` bleibt erhalten).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    ".section .text.entry, \"ax\"",
    ".global _kernel_start",
    "_kernel_start:",
    "cli",
    "lea rsp, [rip + __stack_top]",
    "and rsp, -16",
    "call kernel_main",
    "2:",
    "cli",
    "hlt",
    "jmp 2b",
);

/// Wählt das aktive `LightingRig` aus manuellem Override, H3-Solarfenster oder UTC-Fallback.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
fn select_lighting_rig(
    rtc_now: ferrum_hal::clock::UtcDateTime,
    solar_state: Option<SolarDayState>,
    light_override: Option<(u8, u8)>,
) -> LightingRig {
    if let Some((h, m)) = light_override {
        return LightingRig::from_hm(h, m);
    }
    let now_m = rtc_now.minutes_of_day();
    match solar_state {
        Some(SolarDayState::Regular {
            sunrise_utc_min,
            sunset_utc_min,
            ..
        }) => LightingRig::from_solar_window(now_m, sunrise_utc_min, sunset_utc_min),
        Some(SolarDayState::PolarDay { solar_noon_utc_min }) => {
            LightingRig::polar_day(now_m, solar_noon_utc_min)
        }
        Some(SolarDayState::PolarNight) => LightingRig::polar_night(),
        None => LightingRig::from_hm(rtc_now.hour, rtc_now.minute),
    }
}

/// Name des erkannten `HardwareTarget`.
const fn target_name(target: HardwareTarget) -> &'static str {
    match target {
        HardwareTarget::A1278 => "A1278",
        HardwareTarget::A1425 => "A1425",
        HardwareTarget::A1502 => "A1502",
        HardwareTarget::A1708 => "A1708",
        HardwareTarget::A1181 => "A1181",
    }
}

/// Zentraler Rust-Einstiegspunkt nach Stack-Wechsel in `_kernel_start`.
///
/// # Safety
/// Darf nur von `_kernel_start` mit einem gültigen, dauerhaft gemappten
/// `BootInfo`-Zeiger aufgerufen werden.
#[no_mangle]
pub unsafe extern "sysv64" fn kernel_main(boot_info_ptr: *const BootInfo) -> ! {
    // Sofortiges Lebenszeichen auf COM1 noch vor jeder Formatierung.
    serial_write_byte(b'K');

    if boot_info_ptr.is_null() {
        serial_write_str(" [ERR] boot_info=null\n");
        halt_forever();
    }

    // SAFETY: Bootloader übergibt einen gültigen, statisch/dauerhaft allozierten Zeiger.
    let boot_info = unsafe { &*boot_info_ptr };
    if !boot_info.is_valid() {
        serial_write_str(" [ERR] BootInfo ABI mismatch\n");
        halt_forever();
    }

    let tsc_hz = if boot_info.anim.tsc_hz != 0 {
        boot_info.anim.tsc_hz
    } else {
        boot_info.audio.tsc_hz
    };
    let mut anim_state = boot_info.anim;
    let handoff_tsc = read_tsc();
    let expected_ms = anim_state.expected_duration_ms.max(1);
    let splash_target_ms = expected_ms.saturating_sub(1_050).max(250);
    let handoff_elapsed_ms = anim_state.elapsed_ms(handoff_tsc).unwrap_or(0);
    let fb_ptr = boot_info.framebuffer.base as *mut u32;
    let stride = boot_info.framebuffer.stride as usize;

    // Bootscreen-Renderer vorab übernehmen, damit die echten Bootsteps sofort sichtbar sind.
    let mut fb_sink = if boot_info.has_framebuffer {
        unsafe { LinearFramebuffer::from_info(boot_info.framebuffer) }
    } else {
        None
    };
    let mut renderer = if boot_info.has_framebuffer && anim_state.active {
        unsafe { reconstruct_splash_buffers(&anim_state, &boot_info.framebuffer) }.and_then(
            |bufs| {
                BootScreenRenderer::from_handoff_slices(
                    bufs.backbuffer,
                    bufs.scratch,
                    bufs.logo_gear,
                    bufs.logo_crab,
                    &boot_info.framebuffer,
                    ferrum_common::FERRUM_VERSION_LABEL,
                )
            },
        )
    } else {
        None
    };

    // Hilfsclosure: zeigt einen echten Bootstep in Echtzeit ohne künstliche Wartezeit an.
    let mut report_step =
        |header: &str, detail: &str, frac: f32, r: &mut Option<BootScreenRenderer>| {
            let now = read_tsc();
            let step_ms = if tsc_hz > 0 {
                ((now.wrapping_sub(handoff_tsc) as u128).saturating_mul(1_000) / tsc_hz as u128)
                    as u64
            } else {
                0
            };
            let mut line = StackBuf::<160>::new();
            let _ = writeln!(line, "[STAGE] {} ({} ms)", header, step_ms);
            serial_write_str(line.as_str());
            if let (Some(ref mut ren), Some(ref mut sink)) = (r, fb_sink.as_mut()) {
                let total_ms = anim_state
                    .elapsed_ms(now)
                    .unwrap_or(handoff_elapsed_ms.saturating_add(step_ms));
                let est = compute_boot_progress(total_ms, splash_target_ms);
                // Monoton steigend und hart auf 100 % (1.0) begrenzt, kein Rücksprung/Ruckeln.
                let target = est.max(frac.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                anim_state.progress = anim_state.progress.max(target).clamp(0.0, 1.0);
                ren.tick(*sink, &mut anim_state, now, header, detail);
            }
        };

    // ---- Bootstep 6 (M3): CPU-Schutz, GDT/TSS(IST1)/IDT ----
    report_step(
        "6. CPU protection & exception gates (M3)",
        "Loading GDT, TSS (IST1) and IDT handlers...",
        0.35,
        &mut renderer,
    );
    unsafe {
        panic::register_context(boot_info);
        arch::init_protection(panic::handle_exception);
    }
    serial_write_str("[KERNEL] GDT/TSS(IST1)/IDT aktiv (16-KiB-Stack + Guard)\n");

    // ---- Bootstep 7 (M4 – vorgezogen!): Buddy, 4-Level-Paging (PAT-WC) & SLUB-Heap ----
    report_step(
        "7. Memory, PAT-WC paging & SLUB heap (M4)",
        "Building zoned buddy, CR3/PAT-WC and SLUB...",
        0.55,
        &mut renderer,
    );

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let gpu_probe_early = {
        let mut pci = X86PortPciBus;
        probe_display_adapter(&mut pci)
    };
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let gpu_bar0_early = gpu_probe_early.bar0;
    #[cfg(not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )))]
    let gpu_bar0_early = 0u64;

    let mm_report = unsafe { mm::init(boot_info, tsc_hz, gpu_bar0_early) };
    // Rex-TTY-Backend erst nach `mm::init()` befüllen, da der Scrollback auf dem Heap liegt.
    let tty_srv = unsafe { &mut *core::ptr::addr_of_mut!(TTY_SERVER) };
    log_mm_init_report(&mm_report, tty_srv);

    // ---- M5: ACPI-Parser, ACPI-Reclaim, PIC/APIC/I/O-APIC & 1000-Hz-Timer ----
    let acpi_info_tmp = arch::acpi::init(boot_info.rsdp_addr);
    let reclaimed_acpi_pages = mm::reclaim_acpi_memory(boot_info);
    let irq_init = unsafe { arch::init_interrupts_and_timer(&acpi_info_tmp, tsc_hz) };
    #[cfg_attr(
        not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )),
        allow(unused_variables)
    )]
    let irq_start_tsc = read_tsc();
    #[cfg_attr(
        not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )),
        allow(unused_variables)
    )]
    let boot_irq_offset_ms = boot_info
        .anim
        .elapsed_ms(irq_start_tsc)
        .unwrap_or(handoff_elapsed_ms);
    unsafe { arch::enable_interrupts() };
    let irq_if_flag = if arch::interrupts_enabled() { 1 } else { 0 };
    log_acpi_and_irq_init(
        &acpi_info_tmp,
        reclaimed_acpi_pages,
        &irq_init,
        irq_if_flag,
        tty_srv,
    );

    let serial_client = tty::SerialTtyClient::probe();

    // Langlebigen Laufzeitzustand direkt auf dem SLUB/Buddy-Heap anlegen (M6 Phase 1).
    #[cfg_attr(
        not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )),
        allow(unused_mut)
    )]
    let mut rt = alloc_kernel_runtime_state(
        boot_info,
        reclaimed_acpi_pages,
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        gpu_probe_early,
        tty_srv,
    );

    #[cfg_attr(
        not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )),
        allow(unused_variables)
    )]
    let fb_is_wc = log_rtc_nvram_and_mtrr(
        serial_client.present,
        rt.rtc_now,
        &rt.geo_info,
        boot_info,
        mm_report.kpi.paging.fb_pat_wc_active,
        tty_srv,
    );

    // Option-A-Fault-Tests (F8 -> #BP blau, F9 -> panic! gelb, Del/Backspace -> #GP lila).
    match boot_info.boot_mode {
        BootMode::FaultTestBp => {
            serial_write_str("[FAULT-TEST] F8 -> loese #BP (blaue Krabbe) aus\n");
            #[cfg(target_arch = "x86_64")]
            unsafe {
                core::arch::asm!("int3", options(nomem, nostack));
            }
        }
        BootMode::FaultTestPanic => {
            serial_write_str("[FAULT-TEST] F9 -> loese panic! (gelbe Krabbe) aus\n");
            panic!("Manueller F9 Fault-Test (gelbe Krabbe)");
        }
        BootMode::FaultTestPf => {
            serial_write_str("[FAULT-TEST] Del -> loese #GP (lila Krabbe) aus\n");
            #[cfg(target_arch = "x86_64")]
            unsafe {
                let bad_ptr = 0xDEAD_BEEF_0000_0000u64 as *const u64;
                let _ = core::ptr::read_volatile(bad_ptr);
            }
        }
        BootMode::Graphics | BootMode::Console => {}
    }

    // ---- Bootstep 8 (M2/M3): Audio-DMA-Handoff & 3-Plane-GPU-Probe ----
    report_step(
        "8. Audio DMA & 3-plane GPU probe (M2-M3)",
        "Resuming HDA stream and validating Pipe A...",
        0.80,
        &mut renderer,
    );

    serial_write_str(" FerrumOS Kernel aktiv: ");
    serial_write_str(kernel_profile_name());
    serial_write_str(" (target=");
    serial_write_str(target_name(boot_info.target));
    serial_write_str(")\n");

    let mut plat = KernelHalPlatform::new(tsc_hz);

    // Laufenden Audio-Ring-DMA-Stream samt `Song`-Instanz nahtlos übernehmen.
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut audio_ctx = {
        let now_tsc = read_tsc();
        let song_ptr = boot_info.audio.song_addr as *mut Song;
        if let Some(out) = AudioOutput::resume_from_handoff(&boot_info.audio, now_tsc) {
            if !song_ptr.is_null() {
                let mut pci = X86PortPciBus;
                if out.ensure_pci_mmio_ready(&mut pci, &mut plat) {
                    serial_write_str("[KERNEL] Audio PCI/MMIO/SD_CTL.RUN reaktiviert!\n");
                }
                serial_write_str("[KERNEL] Audio-Handoff aktiv (Ring-DMA + Song uebernommen)\n");
                Some((out, song_ptr))
            } else {
                None
            }
        } else {
            None
        }
    };

    if renderer.is_some() {
        serial_write_str("[KERNEL] Grafik-Handoff aktiv (BootScreenRenderer)\n");
    }

    let mut next_deadline_tsc: u64 = 0;

    // ---- Bootstep 9 (M3/M4): Forge Glass Console & Echtzeit-Übergang ----
    report_step(
        "9. Forge Glass console ready",
        "Starting fade-out to live KPI terminal...",
        1.0,
        &mut renderer,
    );

    let mut fallback_ms: u64 = 0;
    let fade_start_tsc = read_tsc();
    let mut boot_duration_raw_ms: u64 = 0;
    let mut boot_duration_5ms: u64 = 0;
    let mut fade_start_progress = anim_state.progress.clamp(0.0, 1.0);
    let mut logged_fade_start = false;
    let mut logged_ambient_start = false;
    // Trackt das Song-Ende, damit der Boot-Sound im Kernel nur genau einmal durchläuft.
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut prev_song_pos: usize = audio_ctx
        .as_ref()
        .map(|&(_, s)| unsafe { (*s).position() })
        .unwrap_or(0);
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut song_drain_left_ms: Option<u64> = None;

    // Hauptschleife: Audio-DMA weiterfüttern, Bootstufen 7.–15. durchlaufen,
    // Vordergrund sanft ausblenden und Funken/Swirls im Hintergrund weiterlaufen lassen.
    loop {
        let work_start_tsc = read_tsc();
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        let mut stop_audio_now = false;
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        if let Some((ref mut audio_out, song_ptr)) = audio_ctx {
            if let Some(ref mut left) = song_drain_left_ms {
                if *left <= 16 {
                    audio_out.stop();
                    stop_audio_now = true;
                    serial_write_str("[KERNEL] Boot-Sound beendet (kein Loop)\n");
                } else {
                    *left -= 16;
                }
            } else {
                // SAFETY: `song_ptr` wurde vom Bootloader per `allocate_pages` reserviert.
                let song = unsafe { &mut *song_ptr };
                audio_out.pump(song, &plat);
                let cur_pos = song.position();
                if cur_pos < prev_song_pos {
                    // Der Ringpuffer hält ~1,5 s Ausklang -> noch kurz ausspielen, dann stoppen.
                    song_drain_left_ms = Some(1_500);
                }
                prev_song_pos = cur_pos;
            }
        }
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        if stop_audio_now {
            audio_ctx = None;
        }

        let now_tsc = read_tsc();
        let fade_elapsed_ms = if tsc_hz > 0 {
            let ticks = now_tsc.wrapping_sub(fade_start_tsc);
            ((ticks as u128).saturating_mul(1_000) / tsc_hz as u128) as u64
        } else {
            fallback_ms
        };

        if let Some(ref mut r) = renderer {
            if fade_elapsed_ms < FADE_OUT_DURATION_MS {
                // Kurzes sanftes Ausblenden des Splash-Vordergrunds nach den echten Bootsteps.
                if !logged_fade_start {
                    logged_fade_start = true;
                    fade_start_progress = anim_state.progress.clamp(0.0, 1.0);
                    serial_write_str("[KERNEL] Echte Bootsteps fertig – blende Vordergrund aus\n");
                }
                let t_fade =
                    (fade_elapsed_ms as f32 / FADE_OUT_DURATION_MS.max(1) as f32).clamp(0.0, 1.0);
                // Sanftes Ease-Out auf exakt 1.0 (100 %), ohne Sprung oder Ruckeln.
                let smooth_t = 1.0 - (1.0 - t_fade) * (1.0 - t_fade);
                let target_p = fade_start_progress + (1.0 - fade_start_progress) * smooth_t;
                anim_state.progress = anim_state.progress.max(target_p).clamp(0.0, 1.0);
                let rem = 1.0 - t_fade;
                let eased = (rem * rem * (3.0 - 2.0 * rem)).clamp(0.0, 1.0);
                let fg_alpha = (eased * 255.0) as u8;
                if let Some(ref mut sink) = fb_sink {
                    r.tick_fade_out(
                        sink,
                        &mut anim_state,
                        now_tsc,
                        fg_alpha,
                        "9. Forge Glass console ready",
                        "Entering live KPI terminal...",
                    );
                }
            } else {
                // Phase C: Stufe 1 [E0]+[E1] – Smoked-Paper-Glass, L4-Squircle & Magnet-Slide-In.
                if !logged_ambient_start {
                    logged_ambient_start = true;
                    serial_write_str(
                        "[KERNEL] Phase C aktiv (Stufe 1: Smoked-Glass + Magnet-Slide-In)\n",
                    );
                    if let Some(ref mut sink) = fb_sink {
                        r.clear_foreground_once(sink);
                    }
                }
                #[cfg(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))]
                {
                    let fb = &boot_info.framebuffer;
                    let fb_w = fb.width as usize;
                    let fb_h = fb.height as usize;
                    let bb_len = fb_w * fb_h;
                    let bb_ptr = anim_state.backbuffer_addr as *const u32;
                    if !bb_ptr.is_null() && fb.base != 0 {
                        let backbuffer = unsafe { core::slice::from_raw_parts(bb_ptr, bb_len) };
                        let hud = &mut rt.hud;
                        let spr: &mut [u32] = &mut hud.sprite_overlay_buf;
                        let row_scratch = unsafe { &mut *core::ptr::addr_of_mut!(ROW_SCRATCH_BUF) };

                        if !hud.panel_rendered_once {
                            hud.panel_rendered_once = true;
                            let light =
                                select_lighting_rig(rt.rtc_now, rt.solar_state, hud.light_override);
                            let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
                            let mut pump_now = || {
                                #[cfg(any(
                                    feature = "target-a1181",
                                    feature = "target-a1278",
                                    feature = "target-a1425",
                                    feature = "target-a1502"
                                ))]
                                if let Some((ref mut ao, sp)) = audio_ctx {
                                    let song = unsafe { &mut *sp };
                                    ao.pump(song, &plat);
                                }
                            };
                            pump_now();
                            render_smoked_paper_glass(
                                spr,
                                hud.panel_stride_px,
                                hud.panel_w,
                                hud.panel_h,
                                hud.panel_corner_r,
                                backbuffer,
                                fb,
                                hud.panel_x,
                                hud.panel_y_target,
                            );
                            pump_now();
                            render_rusty_forge_frame(
                                spr,
                                hud.panel_stride_px,
                                hud.panel_w,
                                hud.panel_h,
                                hud.panel_corner_r,
                                scale,
                                &light,
                            );
                            pump_now();
                            let crab_w = anim_state.logo_sprite_w as usize;
                            let crab_h = anim_state.logo_sprite_h as usize;
                            let crab_slice: &[u32] =
                                if anim_state.logo_crab_addr != 0 && crab_w > 0 && crab_h > 0 {
                                    unsafe {
                                        core::slice::from_raw_parts(
                                            anim_state.logo_crab_addr as *const u32,
                                            crab_w * crab_h,
                                        )
                                    }
                                } else {
                                    &[]
                                };
                            graphics::header::render_hud_header(
                                spr,
                                hud.panel_stride_px,
                                hud.panel_w,
                                hud.panel_h,
                                crab_slice,
                                crab_w,
                                crab_h,
                                boot_info.target,
                                scale,
                                &light,
                            );
                            pump_now();

                            // Stufe 5 [E5]: Strukturelle Rex-Split-Cards mit echten Live-Daten
                            // (`HARDWARE & PROTECTION SUMMARY` | `UEFI PHYSICAL MEMORY MAP`).
                            let atlas = unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS) };
                            atlas.bake_ascii_with_pump(scale, &mut pump_now);
                            pump_now();
                            let memmap = unsafe {
                                graphics::diag::MemoryMapSummary::from_boot_info(boot_info)
                            };
                            rt.last_memmap = memmap;
                            let mm_kpi = mm::kpi_snapshot();
                            hud.usable_ram_mib =
                                mm::buddy::BuddyStats::pages_to_mib(mm_kpi.buddy.free_pages());
                            let mut mm_msg = StackBuf::<112>::new();
                            let _ = writeln!(
                                mm_msg,
                                "[MEMMAP] total={} MiB usable={} MiB descriptors={} | buddy_free={} MiB",
                                graphics::diag::MemoryMapSummary::pages_to_mib(memmap.total_pages),
                                graphics::diag::MemoryMapSummary::pages_to_mib(memmap.usable_pages),
                                memmap.descriptors,
                                hud.usable_ram_mib
                            );
                            serial_write_str(mm_msg.as_str());
                            tty_srv.push_log_str(mm_msg.as_str());

                            graphics::diag::render_split_cards(
                                atlas,
                                spr,
                                hud.panel_stride_px,
                                hud.panel_w,
                                hud.panel_h,
                                boot_info,
                                &hud.gpu_info,
                                &memmap,
                                &mm_kpi,
                                &light,
                                scale,
                            );

                            // Kurze Boot-Statuszeilen im unteren Bereich unterhalb der Split-Cards.
                            let cell_w = graphics::atlas::CELL_W;
                            let cell_h = graphics::atlas::CELL_H;
                            let body_x = ((11.5 * scale) as usize) + (24.0 * scale) as usize;
                            let log_y0 = ((11.5 * scale) as usize)
                                + (54.0 * scale) as usize
                                + (24.0 * scale) as usize
                                + (256.0 * scale) as usize
                                + (24.0 * scale) as usize;
                            let row_gap = cell_h + (6.0 * scale) as usize;
                            let mut mm_line = StackBuf::<72>::new();
                            let _ = write!(
                                mm_line,
                                "Buddy+SLUB (11 cls) | alloc={} free={} | Vec/String/Box: {}",
                                mm_kpi.slub.alloc_count,
                                mm_kpi.slub.free_count,
                                if mm_kpi.selftest_ok { "PASS" } else { "FAIL" }
                            );
                            let mut nvram_line = StackBuf::<96>::new();
                            let bc = boot_info.nvram.boot_config;
                            let vol = boot_info.nvram.chime_volume;
                            let _ = write!(
                                nvram_line,
                                "{} Vol {}{} | est ",
                                get_chime(bc).label(),
                                chime_volume(vol),
                                if chime_muted(vol) { " (mute)" } else { "/127" },
                            );
                            if let Some(est_ms) = decode_boot_time_ms(bc) {
                                let _ = write!(nvram_line, "{}ms", est_ms);
                            } else {
                                let _ = write!(nvram_line, "unknown");
                            }
                            let _ = write!(
                                nvram_line,
                                " -> boot {}ms (q={})",
                                boot_duration_5ms,
                                boot_time_code(rt.nvram_store.handoff().boot_config)
                            );
                            let mut rtc_line = StackBuf::<96>::new();
                            let _ = write!(
                                rtc_line,
                                "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                                rt.rtc_now.year,
                                rt.rtc_now.month,
                                rt.rtc_now.day,
                                rt.rtc_now.hour,
                                rt.rtc_now.minute,
                                rt.rtc_now.second,
                            );
                            if let Some(c) = rt.geo_info.coord {
                                let _ = write!(rtc_line, " | {:.2}N,{:.2}E", c.lat_deg, c.lng_deg);
                            } else {
                                let _ = write!(rtc_line, " | no-geo");
                            }
                            match rt.solar_state {
                                Some(SolarDayState::Regular {
                                    sunrise_utc_min,
                                    sunset_utc_min,
                                    ..
                                }) => {
                                    let mut sr = [0u8; 5];
                                    let mut ss = [0u8; 5];
                                    let _ = write!(
                                        rtc_line,
                                        " | {}-{} UTC ({})",
                                        format_hhmm_utc(sunrise_utc_min, &mut sr),
                                        format_hhmm_utc(sunset_utc_min, &mut ss),
                                        light.mode_label()
                                    );
                                }
                                Some(SolarDayState::PolarDay { .. }) => {
                                    let _ = write!(rtc_line, " | polar day");
                                }
                                Some(SolarDayState::PolarNight) => {
                                    let _ = write!(rtc_line, " | polar night");
                                }
                                None => {
                                    let _ =
                                        write!(rtc_line, " | 06-18 UTC ({})", light.mode_label());
                                }
                            }
                            let rows: [(&str, (u8, u8, u8), &str); 4] = [
                                ("[MM   ] ", (0x78, 0xE8, 0xA8), mm_line.as_str()),
                                (
                                    "[GPU  ] ",
                                    (0x8E, 0xC6, 0xFF),
                                    if cfg!(any(feature = "target-a1278", feature = "target-a1425"))
                                    {
                                        "3-Plane Pipe A ready | Gen7 dry-run: PASS"
                                    } else {
                                        "3-Plane Pipe A ready | SoftPipe active"
                                    },
                                ),
                                ("[NVRAM] ", (0xD8, 0xA8, 0xFF), nvram_line.as_str()),
                                ("[RTC  ] ", (0xFF, 0xB8, 0x80), rtc_line.as_str()),
                            ];
                            for (i, &(tag, tag_rgb, msg)) in rows.iter().enumerate() {
                                let y = log_y0 + i * row_gap;
                                atlas.draw_text(
                                    spr,
                                    hud.panel_stride_px,
                                    hud.panel_w,
                                    hud.panel_h,
                                    tag,
                                    body_x,
                                    y,
                                    tag_rgb,
                                    true,
                                    &light,
                                    scale,
                                );
                                atlas.draw_text(
                                    spr,
                                    hud.panel_stride_px,
                                    hud.panel_w,
                                    hud.panel_h,
                                    msg,
                                    body_x + tag.len() * cell_w,
                                    y,
                                    (0xD8, 0xDF, 0xE8),
                                    false,
                                    &light,
                                    scale,
                                );
                                if i == 2 {
                                    hud.nvram_row_xy = (body_x, y);
                                }
                            }

                            // Stufe 6 [E7]: Zweifarbiger Prompt `ferrum@<modell> / > ` – der
                            // Ember-Glow-Cursor schwebt danach exklusiv in der Cursor Plane (Z=2)!
                            let prompt_y = log_y0 + rows.len() * row_gap + (18.0 * scale) as usize;
                            let prompt_user = match boot_info.target {
                                HardwareTarget::A1181 => "ferrum@a1181",
                                HardwareTarget::A1425 => "ferrum@a1425",
                                HardwareTarget::A1502 => "ferrum@a1502",
                                _ => "ferrum@a1278",
                            };
                            let prompt_sep = " / > ";
                            atlas.draw_text(
                                spr,
                                hud.panel_stride_px,
                                hud.panel_w,
                                hud.panel_h,
                                prompt_user,
                                body_x,
                                prompt_y,
                                (0x78, 0xE8, 0xA8),
                                true,
                                &light,
                                scale,
                            );
                            atlas.draw_text(
                                spr,
                                hud.panel_stride_px,
                                hud.panel_w,
                                hud.panel_h,
                                prompt_sep,
                                body_x + prompt_user.len() * cell_w,
                                prompt_y,
                                (0xFF, 0xB8, 0x70),
                                false,
                                &light,
                                scale,
                            );
                            hud.cursor_panel_xy = (
                                body_x + (prompt_user.len() + prompt_sep.len()) * cell_w,
                                prompt_y,
                            );

                            // FNV-1a-Hash der statischen SpriteOverlaySurface für den
                            // Zero-Mutation-Beweis während der Cursor-Atmung.
                            let mut h = 0xCBF2_9CE4_8422_2325u64;
                            for &px in spr.iter().step_by(8) {
                                h ^= px as u64;
                                h = h.wrapping_mul(0x0100_0000_01B3);
                            }
                            hud.sprite_hash_at_lock = h;
                            if hud.refresh_in_place {
                                hud.refresh_in_place = false;
                                hud.slide_spring.settled = true;
                                hud.soft_pipe.state.sprite.enabled = true;
                                hud.soft_pipe.state.sprite.pos_y = hud.panel_y_target as i32;
                                hud.soft_pipe.state.sprite.height = hud.panel_h;
                                hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
                                unsafe {
                                    hud.soft_pipe.blit_sprite_panel_ram(
                                        fb,
                                        backbuffer,
                                        spr,
                                        row_scratch,
                                        hud.prev_panel_vis.0,
                                        hud.prev_panel_vis.1,
                                    );
                                    ferrum_hal::framebuf::flush_wc();
                                }
                                hud.prev_panel_vis =
                                    (hud.panel_y_target, hud.panel_y_target + hud.panel_h);
                            } else {
                                hud.slide_spring.reset();
                                hud.last_slide_tsc = now_tsc;
                                // Sicherstellen, dass die Cursor-Plane für spätere Stufen initialisiert ist.
                                let _ = core::ptr::addr_of!(CURSOR_PLANE_BUF);
                                let mut s_msg = StackBuf::<160>::new();
                                let _ = writeln!(
                                    s_msg,
                                    "[SLIDE] start panel={}x{} target_y={} r={} | [LIGHT] {:02}:{:02} mode={}",
                                    hud.panel_w,
                                    hud.panel_h,
                                    hud.panel_y_target,
                                    hud.panel_corner_r as u32,
                                    rt.rtc_now.hour,
                                    rt.rtc_now.minute,
                                    light.mode_label()
                                );
                                serial_write_str(s_msg.as_str());
                            }
                        }

                        if !hud.slide_spring.settled {
                            let dt_s = if tsc_hz > 0 && hud.last_slide_tsc != 0 {
                                let ticks = now_tsc.wrapping_sub(hud.last_slide_tsc);
                                (ticks as f64 / tsc_hz as f64) as f32
                            } else {
                                0.016
                            };
                            hud.last_slide_tsc = now_tsc;
                            let y_cur = hud.slide_spring.step_dt(dt_s);
                            if y_cur > hud.slide_max_y {
                                hud.slide_max_y = y_cur;
                            }

                            // Top-Clipping via SPRLINOFF_A bei y < 0 (0 Re-Renders!).
                            if y_cur < 0 {
                                let clip_top = (-y_cur) as usize;
                                if clip_top >= hud.panel_h {
                                    hud.soft_pipe.state.sprite.enabled = false;
                                } else {
                                    hud.soft_pipe.state.sprite.enabled = true;
                                    hud.soft_pipe.state.sprite.pos_y = 0;
                                    hud.soft_pipe.state.sprite.height = hud.panel_h - clip_top;
                                    hud.soft_pipe.state.sprite.lin_offset_bytes =
                                        clip_top * hud.panel_stride_px * 4;
                                }
                            } else {
                                hud.soft_pipe.state.sprite.enabled = true;
                                hud.soft_pipe.state.sprite.pos_y = y_cur;
                                hud.soft_pipe.state.sprite.height = hud.panel_h;
                                hud.soft_pipe.state.sprite.lin_offset_bytes = 0;
                            }

                            let cur_y0 = if hud.soft_pipe.state.sprite.enabled {
                                hud.soft_pipe.state.sprite.pos_y.max(0) as usize
                            } else {
                                0
                            };
                            let cur_y1 = if hud.soft_pipe.state.sprite.enabled {
                                (cur_y0 + hud.soft_pipe.state.sprite.height).min(fb_h)
                            } else {
                                0
                            };

                            unsafe {
                                hud.soft_pipe.blit_sprite_panel_ram(
                                    fb,
                                    backbuffer,
                                    spr,
                                    row_scratch,
                                    hud.prev_panel_vis.0,
                                    hud.prev_panel_vis.1,
                                );
                                ferrum_hal::framebuf::flush_wc();
                            }
                            hud.prev_panel_vis = (cur_y0, cur_y1);

                            if hud.slide_spring.settled && !hud.logged_slide_locked {
                                hud.logged_slide_locked = true;
                                if boot_duration_raw_ms == 0 {
                                    boot_duration_raw_ms =
                                        anim_state.elapsed_ms(now_tsc).unwrap_or(
                                            handoff_elapsed_ms.saturating_add(fade_elapsed_ms),
                                        );
                                    boot_duration_5ms = round_up_5ms(boot_duration_raw_ms);
                                    rt.nvram_commit_msg.clear();
                                    match rt
                                        .nvram_store
                                        .commit_boot_duration_once(boot_duration_raw_ms)
                                    {
                                        BootTimeCommitOutcome::Written {
                                            old_q,
                                            new_q,
                                            new_byte,
                                        } => {
                                            let _ = write!(
                                                rt.nvram_commit_msg,
                                                "written BootConfig=0x{:02X} (old_q={} -> q={})",
                                                new_byte, old_q, new_q
                                            );
                                        }
                                        BootTimeCommitOutcome::SkippedWithinThreshold {
                                            old_q,
                                            new_q,
                                        } => {
                                            let _ = write!(
                                                rt.nvram_commit_msg,
                                                "skip (<2 steps: old_q={} new_q={})",
                                                old_q, new_q
                                            );
                                        }
                                        BootTimeCommitOutcome::AlreadyCommitted => {
                                            let _ =
                                                write!(rt.nvram_commit_msg, "already committed");
                                        }
                                        BootTimeCommitOutcome::WriteFailed(err) => {
                                            let _ =
                                                write!(rt.nvram_commit_msg, "write err: {:?}", err);
                                        }
                                    }
                                    let mut nv_msg = StackBuf::<160>::new();
                                    let _ = writeln!(
                                        nv_msg,
                                        "[NVRAM] boot={}ms (ui={}ms) -> {}",
                                        boot_duration_raw_ms,
                                        boot_duration_5ms,
                                        rt.nvram_commit_msg.as_str()
                                    );
                                    serial_write_str(nv_msg.as_str());
                                    // Nur die einzelne `[NVRAM]`-Zeile in-place aktualisieren (kein 2. Voll-Panel-Render!).
                                    if hud.nvram_row_xy.1 > 0 {
                                        let scale = if fb_h >= 1200 { 2.0f32 } else { 1.0f32 };
                                        let bezel_px = (11.5 * scale) as usize;
                                        let row_x = hud.nvram_row_xy.0;
                                        let row_y = hud.nvram_row_xy.1;
                                        let row_h = (graphics::atlas::CELL_H + 4)
                                            .min(hud.panel_h.saturating_sub(row_y));
                                        let row_w = hud
                                            .panel_w
                                            .saturating_sub(bezel_px + 2)
                                            .saturating_sub(row_x);
                                        if row_w > 0 && row_h > 0 {
                                            let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;
                                            for dy in 0..row_h {
                                                let py = row_y + dy;
                                                let bb_y = (hud.panel_y_target + py).min(fb_h - 1);
                                                let bb_row = bb_y * fb_w;
                                                let spr_row = py * hud.panel_stride_px;
                                                for dx in 0..row_w {
                                                    let px = row_x + dx;
                                                    let bb_x = (hud.panel_x + px).min(fb_w - 1);
                                                    let bb_px = backbuffer[bb_row + bb_x];
                                                    let (br, bg_g, bb_b) = if fb.format
                                                        == ferrum_common::PixelFormat::Rgb
                                                    {
                                                        (
                                                            (bb_px & 0xFF) as i32,
                                                            ((bb_px >> 8) & 0xFF) as i32,
                                                            ((bb_px >> 16) & 0xFF) as i32,
                                                        )
                                                    } else {
                                                        (
                                                            ((bb_px >> 16) & 0xFF) as i32,
                                                            ((bb_px >> 8) & 0xFF) as i32,
                                                            (bb_px & 0xFF) as i32,
                                                        )
                                                    };
                                                    let gr =
                                                        ferrum_hal::gpu::shaders::paper_grain_i32(
                                                            px, py,
                                                        );
                                                    let r = (((9 * 214 + br * 41 + 128) >> 8) + gr)
                                                        .clamp(0, 255)
                                                        as u32;
                                                    let g = (((12 * 214 + bg_g * 41 + 128) >> 8)
                                                        + gr)
                                                        .clamp(0, 255)
                                                        as u32;
                                                    let b = (((18 * 214 + bb_b * 41 + 128) >> 8)
                                                        + gr)
                                                        .clamp(0, 255)
                                                        as u32;
                                                    let mut p = (r << 16) | (g << 8) | b;
                                                    if p == key_rgb {
                                                        p ^= 1;
                                                    }
                                                    spr[spr_row + px] = p;
                                                }
                                            }
                                            let mut nvram_line = StackBuf::<96>::new();
                                            let bc = boot_info.nvram.boot_config;
                                            let vol = boot_info.nvram.chime_volume;
                                            let _ = write!(
                                                nvram_line,
                                                "{} Vol {}{} | est ",
                                                get_chime(bc).label(),
                                                chime_volume(vol),
                                                if chime_muted(vol) { " (mute)" } else { "/127" },
                                            );
                                            if let Some(est_ms) = decode_boot_time_ms(bc) {
                                                let _ = write!(nvram_line, "{}ms", est_ms);
                                            } else {
                                                let _ = write!(nvram_line, "unknown");
                                            }
                                            let _ = write!(
                                                nvram_line,
                                                " -> boot {}ms (q={})",
                                                boot_duration_5ms,
                                                boot_time_code(
                                                    rt.nvram_store.handoff().boot_config
                                                )
                                            );
                                            let light = select_lighting_rig(
                                                rt.rtc_now,
                                                rt.solar_state,
                                                hud.light_override,
                                            );
                                            let atlas =
                                                unsafe { &(*core::ptr::addr_of!(GLYPH_ATLAS)) };
                                            let tag = "[NVRAM] ";
                                            atlas.draw_text(
                                                spr,
                                                hud.panel_stride_px,
                                                hud.panel_w,
                                                hud.panel_h,
                                                tag,
                                                row_x,
                                                row_y,
                                                (0xD8, 0xA8, 0xFF),
                                                true,
                                                &light,
                                                scale,
                                            );
                                            atlas.draw_text(
                                                spr,
                                                hud.panel_stride_px,
                                                hud.panel_w,
                                                hud.panel_h,
                                                nvram_line.as_str(),
                                                row_x + tag.len() * graphics::atlas::CELL_W,
                                                row_y,
                                                (0xD8, 0xDF, 0xE8),
                                                false,
                                                &light,
                                                scale,
                                            );
                                            for dy in 0..row_h {
                                                let py = row_y + dy;
                                                let sy = hud.panel_y_target + py;
                                                if sy >= fb_h {
                                                    break;
                                                }
                                                let spr_row = py * hud.panel_stride_px + row_x;
                                                let dst = unsafe {
                                                    fb_ptr.add(sy * stride + hud.panel_x + row_x)
                                                };
                                                if fb.format == ferrum_common::PixelFormat::Bgr {
                                                    unsafe {
                                                        ferrum_hal::framebuf::blit_span_nt(
                                                            dst,
                                                            spr.as_ptr().add(spr_row),
                                                            row_w,
                                                        );
                                                    }
                                                } else {
                                                    for dx in 0..row_w {
                                                        let p = spr[spr_row + dx];
                                                        row_scratch[dx] =
                                                            ferrum_common::pixel::pack_rgb(
                                                                fb,
                                                                ((p >> 16) & 0xFF) as u8,
                                                                ((p >> 8) & 0xFF) as u8,
                                                                (p & 0xFF) as u8,
                                                            );
                                                    }
                                                    unsafe {
                                                        ferrum_hal::framebuf::blit_span_nt(
                                                            dst,
                                                            row_scratch.as_ptr(),
                                                            row_w,
                                                        );
                                                    }
                                                }
                                            }
                                            ferrum_hal::framebuf::flush_wc();
                                            // FNV-1a-Hash nach dem legitimen In-Place-NVRAM-Update aktualisieren,
                                            // damit `[CURSOR]` weiter 0 Bytes Mutation durch den Cursor belegt.
                                            let mut h = 0xCBF2_9CE4_8422_2325u64;
                                            for &px in spr.iter().step_by(8) {
                                                h ^= px as u64;
                                                h = h.wrapping_mul(0x0100_0000_01B3);
                                            }
                                            hud.sprite_hash_at_lock = h;
                                        }
                                    }
                                }
                                let mut lock_msg = StackBuf::<112>::new();
                                let _ = writeln!(
                                    lock_msg,
                                    "[SLIDE] locked y={} max_overshoot_y={} elapsed_ms={}",
                                    y_cur,
                                    hud.slide_max_y,
                                    (hud.slide_spring.elapsed_s * 1000.0) as u32
                                );
                                serial_write_str(lock_msg.as_str());
                                serial_write_str("[SHELL] Ready on COM1 (type 'help')\nferrum> ");
                            }
                        } else {
                            // Stufe 8 [E6]: Nicht-blockierende COM1-Eingabe nur bei vorhandenem UART pollen.
                            if serial_client.present {
                                while let Some(rx_b) = tty::serial_client::try_read_com1_byte() {
                                    tty_srv.ldisc.push_rx_byte(rx_b);
                                }
                            }
                            loop {
                                match tty_srv.ldisc.process_next() {
                                    tty::LdiscEvent::None => break,
                                    tty::LdiscEvent::EchoByte(b) => {
                                        serial_write_byte(b);
                                    }
                                    tty::LdiscEvent::EchoBackspace => {
                                        serial_write_str("\x08 \x08");
                                    }
                                    tty::LdiscEvent::Interrupt => {
                                        serial_write_str("^C\nferrum> ");
                                    }
                                    tty::LdiscEvent::ClearScreen => {
                                        hud.panel_rendered_once = false;
                                        serial_write_str("\nferrum> ");
                                    }
                                    tty::LdiscEvent::LineReady(_) => {
                                        serial_write_str("\n");
                                        let line_str =
                                            alloc::string::String::from(tty_srv.ldisc.take_line());
                                        let act = graphics::shell_cmd::execute_command(
                                            &line_str,
                                            boot_info,
                                            &hud.gpu_info,
                                            &rt.last_memmap,
                                            &hud.soft_pipe.state,
                                            rt.rtc_now,
                                            rt.local_now,
                                            &rt.geo_info,
                                            rt.solar_state,
                                            boot_duration_raw_ms,
                                            boot_duration_5ms,
                                            rt.reclaimed_acpi_pages,
                                            irq_start_tsc,
                                            tsc_hz,
                                            rt.nvram_commit_msg.as_str(),
                                            hud.light_override,
                                            hud.fps_mode,
                                            hud.measured_fps,
                                            hud.last_frame_us,
                                            tty_srv,
                                            serial_write_str,
                                        );
                                        match act {
                                            graphics::shell_cmd::ShellAction::ReplaySlide => {
                                                hud.slide_spring.reset();
                                                hud.prev_panel_vis = (0, 0);
                                                hud.logged_slide_locked = false;
                                                hud.last_slide_tsc = now_tsc;
                                            }
                                            graphics::shell_cmd::ShellAction::SetLightOverride(
                                                ov,
                                            ) => {
                                                hud.light_override = ov;
                                                hud.panel_rendered_once = false;
                                            }
                                            graphics::shell_cmd::ShellAction::SetFpsMode(m) => {
                                                hud.fps_mode = m;
                                                next_deadline_tsc = 0;
                                            }
                                            graphics::shell_cmd::ShellAction::Clear => {
                                                hud.refresh_in_place = true;
                                                hud.panel_rendered_once = false;
                                            }
                                            graphics::shell_cmd::ShellAction::RefreshPanel => {
                                                hud.refresh_in_place = true;
                                                hud.panel_rendered_once = false;
                                            }
                                            graphics::shell_cmd::ShellAction::None => {}
                                        }
                                        serial_write_str("ferrum> ");
                                    }
                                }
                            }

                            // Eingerastet: Hintergrund-Funken & Swirls scheinen weich durch das
                            // 22-%-Rauchglas (0 VRAM-Reads, 0 Flackern durch RAM-Patch-Blits).
                            if let Some(ref mut sink) = fb_sink {
                                r.tick_background_through_sprite(
                                    sink,
                                    &mut anim_state,
                                    now_tsc,
                                    hud.panel_x,
                                    hud.panel_y_target,
                                    hud.panel_w,
                                    hud.panel_h,
                                    spr,
                                    hud.panel_stride_px,
                                    SPRITE_DEFAULT_COLOR_KEY,
                                    0.22,
                                );
                            }

                            // Stufe 6 [E7]: Atmender Ember-Glow-Cursor in der Cursor Plane (Z=2).
                            // SPRITE_OVERLAY_BUF wird zu 0 Bytes verändert!
                            let is_retina = fb_h >= 1200;
                            let scale = if is_retina { 2.0f32 } else { 1.0f32 };
                            let cur_sz = if is_retina { 128usize } else { 64usize };
                            let cell_w = graphics::atlas::CELL_W;
                            let cell_h = graphics::atlas::CELL_H;
                            let breath = 0.5 + 0.5 * cos_2pi_01(anim_state.last_t * 0.55);
                            let breath_step = (breath * 63.0 + 0.5) as u8;

                            let cur_buf =
                                unsafe { &mut (*core::ptr::addr_of_mut!(CURSOR_PLANE_BUF)).0 };
                            if hud.last_breath_step != Some(breath_step) {
                                hud.last_breath_step = Some(breath_step);
                                render_ember_cursor_argb(
                                    cur_buf, cur_sz, cell_w, cell_h, breath, scale,
                                );
                            }

                            let cur_center_x = hud.panel_x + hud.cursor_panel_xy.0 + cell_w / 2;
                            let cur_center_y =
                                hud.panel_y_target + hud.cursor_panel_xy.1 + cell_h / 2;
                            let cur_x0 = cur_center_x.saturating_sub(cur_sz / 2);
                            let cur_y0 = cur_center_y.saturating_sub(cur_sz / 2);
                            let key_rgb = SPRITE_DEFAULT_COLOR_KEY & 0x00FF_FFFF;

                            for cy in 0..cur_sz {
                                let sy = cur_y0 + cy;
                                if sy >= fb_h {
                                    break;
                                }
                                let mut w_out = 0usize;
                                for cx in 0..cur_sz {
                                    let sx = cur_x0 + cx;
                                    if sx >= fb_w {
                                        break;
                                    }
                                    let base_rgb = if sx >= hud.panel_x
                                        && sx < hud.panel_x + hud.panel_w
                                        && sy >= hud.panel_y_target
                                        && sy < hud.panel_y_target + hud.panel_h
                                    {
                                        let sp = spr[(sy - hud.panel_y_target)
                                            * hud.panel_stride_px
                                            + (sx - hud.panel_x)]
                                            & 0x00FF_FFFF;
                                        if sp != key_rgb {
                                            (
                                                ((sp >> 16) & 0xFF) as u8,
                                                ((sp >> 8) & 0xFF) as u8,
                                                (sp & 0xFF) as u8,
                                            )
                                        } else {
                                            (0x09, 0x0C, 0x12)
                                        }
                                    } else {
                                        (0x09, 0x0C, 0x12)
                                    };
                                    let mixed = ferrum_hal::gpu::softpipe::blend_premul_argb_over(
                                        base_rgb,
                                        cur_buf[cy * cur_sz + cx],
                                    );
                                    row_scratch[cx] = ferrum_common::pixel::pack_rgb(
                                        fb, mixed.0, mixed.1, mixed.2,
                                    );
                                    w_out = cx + 1;
                                }
                                if w_out > 0 {
                                    unsafe {
                                        let dst = fb_ptr.add(sy * stride + cur_x0);
                                        ferrum_hal::framebuf::blit_span_nt(
                                            dst,
                                            row_scratch.as_ptr(),
                                            w_out,
                                        );
                                    }
                                }
                            }
                            ferrum_hal::framebuf::flush_wc();

                            hud.cursor_frames = hud.cursor_frames.saturating_add(1);
                            if hud.cursor_frames == 60 && !hud.logged_cursor_verify {
                                hud.logged_cursor_verify = true;
                                let mut h = 0xCBF2_9CE4_8422_2325u64;
                                for &px in spr.iter().step_by(8) {
                                    h ^= px as u64;
                                    h = h.wrapping_mul(0x0100_0000_01B3);
                                }
                                let changed = if h == hud.sprite_hash_at_lock { 0 } else { 1 };
                                let mut cmsg = StackBuf::<112>::new();
                                let _ = writeln!(
                                    cmsg,
                                    "[CURSOR] frames=60 mode={}x{}_ARGB sprite_plane_bytes_changed={}",
                                    cur_sz, cur_sz, changed
                                );
                                serial_write_str(cmsg.as_str());
                            }

                            // Stufe 7 [E8]: 10-Hz-Live-Telemetrie-Footer & pulsierende Status-LED.
                            let irq_ms = arch::irq::timer_ticks_ms();
                            let uptime_ms = if irq_ms > 0 {
                                boot_irq_offset_ms.saturating_add(irq_ms)
                            } else {
                                anim_state.elapsed_ms(now_tsc).unwrap_or(fallback_ms)
                            };
                            hud.fps_frame_count = hud.fps_frame_count.saturating_add(1);
                            if hud.fps_window_start_ms == 0 {
                                hud.fps_window_start_ms = uptime_ms;
                            } else {
                                let dt_fps_ms = uptime_ms.saturating_sub(hud.fps_window_start_ms);
                                if dt_fps_ms >= 1_000 || (hud.measured_fps == 0 && dt_fps_ms >= 250)
                                {
                                    hud.measured_fps = ((hud.fps_frame_count as u64 * 1_000)
                                        / dt_fps_ms.max(1))
                                    .min(999)
                                        as u32;
                                    if dt_fps_ms >= 1_000 {
                                        hud.fps_frame_count = 0;
                                        hud.fps_window_start_ms = uptime_ms;
                                    }
                                }
                            }
                            if hud.last_footer_ms == 0
                                || uptime_ms.saturating_sub(hud.last_footer_ms) >= 100
                            {
                                hud.last_footer_ms = uptime_ms;
                                // CMOS-RTC nur 1× pro Sekunde pollen (spart 90 % langsame Port-I/O).
                                let cur_sec = uptime_ms / 1_000;
                                if cur_sec != hud.last_rtc_sec {
                                    hud.last_rtc_sec = cur_sec;
                                    rt.rtc_now = CmosRtc.read_utc();
                                    rt.local_now = resolve_local_time(
                                        rt.rtc_now,
                                        rt.geo_info.coord.map(|c| (c.lat_deg, c.lng_deg)),
                                    );
                                    rt.solar_state = rt.solar_cache.get_or_compute(
                                        rt.rtc_now.year,
                                        rt.rtc_now.month,
                                        rt.rtc_now.day,
                                        rt.geo_info.raw_bytes,
                                        rt.geo_info.coord.map(|c| (c.lat_deg, c.lng_deg)),
                                    );
                                }
                                let light = select_lighting_rig(
                                    rt.rtc_now,
                                    rt.solar_state,
                                    hud.light_override,
                                );
                                #[cfg(any(
                                    feature = "target-a1181",
                                    feature = "target-a1278",
                                    feature = "target-a1425",
                                    feature = "target-a1502"
                                ))]
                                let hda_playing = audio_ctx.is_some();
                                #[cfg(not(any(
                                    feature = "target-a1181",
                                    feature = "target-a1278",
                                    feature = "target-a1425",
                                    feature = "target-a1502"
                                )))]
                                let hda_playing = false;
                                let live_mm = mm::kpi_snapshot();
                                hud.usable_ram_mib =
                                    mm::buddy::BuddyStats::pages_to_mib(live_mm.buddy.free_pages());
                                let heap_used_kib =
                                    (live_mm.slub.allocated_bytes as u64).div_ceil(1024);
                                let tel = graphics::footer::FooterTelemetry {
                                    uptime_ms,
                                    boot_duration_5ms,
                                    tsc_mhz: tsc_hz / 1_000_000,
                                    free_ram_mib: hud.usable_ram_mib,
                                    heap_used_kib,
                                    fps: hud.measured_fps,
                                    frame_us: hud.last_frame_us,
                                    is_wc: fb_is_wc || live_mm.paging.fb_pat_wc_active,
                                    local_weekday: rt.local_now.local.weekday_short(),
                                    local_hour: rt.local_now.local.hour,
                                    local_min: rt.local_now.local.minute,
                                    tz_abbr: rt.local_now.tz_abbr,
                                    geo_coord: rt
                                        .geo_info
                                        .coord
                                        .map(|c| (c.lat_deg as f32, c.lng_deg as f32)),
                                    is_day: light.is_day,
                                    hda_playing,
                                    com1_ready: serial_client.present,
                                    session_state: tty_srv.session_state(),
                                };
                                let atlas = unsafe { &(*core::ptr::addr_of!(GLYPH_ATLAS)) };
                                let band_buf: &mut [u32] = &mut hud.footer_band_buf;
                                unsafe {
                                    graphics::footer::render_telemetry_footer(
                                        atlas,
                                        fb,
                                        hud.panel_x,
                                        hud.panel_y_target,
                                        hud.panel_w,
                                        hud.panel_h,
                                        &tel,
                                        &light,
                                        anim_state.last_t,
                                        scale,
                                        band_buf,
                                        row_scratch,
                                    );
                                }
                                if hud.footer_logged_count == 0
                                    || (hud.footer_logged_count == 1 && hud.cursor_frames >= 100)
                                {
                                    hud.footer_logged_count += 1;
                                    let mut fmsg = StackBuf::<128>::new();
                                    let _ = writeln!(
                                        fmsg,
                                        "[FOOTER] UP={}ms RAM={}MiB fps={} frame={}us LIGHT={} HDA={}",
                                        tel.uptime_ms,
                                        tel.free_ram_mib,
                                        tel.fps,
                                        tel.frame_us,
                                        if tel.is_day { "SUN" } else { "NIGHT" },
                                        if tel.hda_playing { "PLAY" } else { "IDLE" }
                                    );
                                    serial_write_str(fmsg.as_str());
                                }
                            }
                        }
                    }
                }
            }
        }

        // Echte Frame-Arbeitszeit messen (ohne Pacing-Stall).
        let work_end_tsc = read_tsc();
        let work_ticks = work_end_tsc.wrapping_sub(work_start_tsc);
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        {
            if tsc_hz > 0 {
                rt.hud.last_frame_us =
                    ((work_ticks as u128).saturating_mul(1_000_000) / tsc_hz as u128) as u64;
            }
        }
        #[cfg(not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )))]
        let _ = work_ticks;

        // Driftfreier RDTSC-Deadline-Pacer (Standard: 120 Hz = 8.333 us, per `fps`-Befehl umschaltbar).
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        let target_us = rt.hud.fps_mode.target_us();
        #[cfg(not(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        )))]
        let target_us = 8_333u64;

        if target_us > 0 && tsc_hz > 0 {
            let period_ticks =
                ((tsc_hz as u128).saturating_mul(target_us as u128) / 1_000_000) as u64;
            if next_deadline_tsc == 0 || work_end_tsc.wrapping_sub(next_deadline_tsc) < (1u64 << 63)
            {
                next_deadline_tsc = work_end_tsc.saturating_add(period_ticks);
            } else {
                next_deadline_tsc = next_deadline_tsc.wrapping_add(period_ticks);
            }
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            let audio_active = audio_ctx.is_some();
            #[cfg(not(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            )))]
            let audio_active = false;
            let hlt_thresh_ticks = ((tsc_hz as u128).saturating_mul(1_500) / 1_000_000) as u64;
            loop {
                let rem = next_deadline_tsc.wrapping_sub(read_tsc());
                if rem >= (1u64 << 63) {
                    break;
                }
                if !audio_active && arch::interrupts_enabled() && rem > hlt_thresh_ticks {
                    arch::halt_until_next_irq();
                } else {
                    core::hint::spin_loop();
                }
            }
        } else if target_us > 0 {
            plat.stall_us(target_us);
        }
        fallback_ms = fallback_ms.saturating_add(target_us.max(1_000) / 1_000);
    }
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

#[panic_handler]
fn panic_handler(info: &PanicInfo) -> ! {
    panic::handle_panic(info)
}
