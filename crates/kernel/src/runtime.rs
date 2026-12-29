//! Heap-allozierter Laufzeitzustand (`KernelRuntimeState`, `HudRuntimeState`),
//! statische `.bss`-Puffer für den Crash-/IST1-Pfad sowie PCI-/USB-Initialisierung
//! und Boot-Logger des Kernels.

use core::fmt::Write;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::audio_dt::Song;
use ferrum_common::{BootInfo, HardwareTarget};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::audio::AudioOutput;
use ferrum_hal::clock::{resolve_local_time, CmosRtc, RealtimeClock, SolarDayState, SolarRamCache};
use ferrum_hal::framebuf::inspect_framebuffer_caching;
#[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
use ferrum_hal::gpu::Gen7BatchValidator;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::{
    LightingRig, NormalizedSlideSpring, SoftwareDisplayPipeA, SPRITE_DEFAULT_COLOR_KEY,
};
use ferrum_hal::nvram::{
    geo::fmt_hex_geo_or_na, EfiGetVariableReader, EfiRuntimeNvramBackend, NvramKernelStore,
    NvramReader,
};

use crate::arch;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::drivers;
use crate::graphics;
use crate::mm;
use crate::platform::{serial_write_str, KernelHalPlatform};
use crate::tty;

/// Statischer `.bss`-Puffer für frühe Boot-Logs vor `mm::init()` (wird danach in Session `N` verschoben).
pub(crate) static mut TTY_SERVER: tty::TtySessionServer = tty::TtySessionServer::new();

/// Maximale Abmessungen für die `SpriteOverlay Plane` (volle Framebuffer-Auflösung für Fullscreen).
/// - A1181 / A1278 / QEMU (`1280×800`): `1280×800` (~3,9 MiB Heap, nur 1 Puffer!)
/// - A1425 / A1502 Retina (`2560×1600`): `2560×1600` (~15,6 MiB Heap, nur 1 Puffer!)
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub(crate) const SPRITE_MAX_W: usize = 1280;
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub(crate) const SPRITE_MAX_H: usize = 800;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub(crate) const SPRITE_MAX_W: usize = 2560;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub(crate) const SPRITE_MAX_H: usize = 1600;

/// Maximale Pixelzahl des RAM-Streifenpuffers für das 10-Hz-Footer-Update.
#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]
pub(crate) const FOOTER_MAX_PIXELS: usize = 1280 * 44;
#[cfg(any(feature = "target-a1425", feature = "target-a1502"))]
pub(crate) const FOOTER_MAX_PIXELS: usize = 2560 * 76;

/// RAM-Zeilenpuffer für flackerfreies Zero-VRAM-Read-Compositing (`<= 2560 px` breit).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub(crate) static mut ROW_SCRATCH_BUF: [u32; 2560] = [0; 2560];

/// `Cursor Plane` (`256×256` Premultiplied `ARGB8888`, 16-KiB-aligned für Exception-Morph).
/// Muss für den lock- und heap-freien Crash-/IST1-Pfad zwingend statisch in `.bss` bleiben.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[repr(align(16384))]
pub(crate) struct AlignedCursorBuf(pub(crate) [u32; 256 * 256]);
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub(crate) static mut CURSOR_PLANE_BUF: AlignedCursorBuf = AlignedCursorBuf([0; 256 * 256]);

/// Kompakter Header für den heap-basierten 2-Kanal-`RG8Unorm`-Glyphen-Atlas (`15 pt` Normal).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub(crate) static mut GLYPH_ATLAS: graphics::atlas::GlyphAtlas =
    graphics::atlas::GlyphAtlas::empty();

/// Zweiter, lazy-gebakener `-2 pt`-Atlas für Fullscreen (`Cmd+A` / `:fullscreen`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub(crate) static mut GLYPH_ATLAS_FS: graphics::atlas::GlyphAtlas =
    graphics::atlas::GlyphAtlas::empty_with_metrics(graphics::atlas::AtlasMetrics::COMPACT);

/// Anschlussaktion nach Abschluss einer Exit-Slide-Transition (nur ohne Nachfolge-Session).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[derive(Clone, Copy, Debug)]
pub(crate) enum ExitAfter {
    Hide,
    CloseSession(tty::CompassDir),
}

/// Modus eines lückenlosen Fullscreen-Crossfades (ohne Slide-Bewegung).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[derive(Clone, Copy, Debug)]
pub(crate) enum CrossfadeMode {
    /// Blendet `sprite_prev_buf` direkt in `sprite_overlay_buf` über.
    Switch {
        close_after: Option<tty::CompassDir>,
    },
    /// Blendet `backbuffer` direkt in `sprite_overlay_buf` ein.
    FadeIn,
    /// Blendet `sprite_overlay_buf` direkt in `backbuffer` aus.
    FadeOut(ExitAfter),
}

/// Aktive Phase der gekoppelten magnetischen 2D-Slide-Transitionen bzw. Fullscreen-Crossfades.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[derive(Clone, Copy, Debug)]
pub(crate) enum SlidePhase {
    Idle,
    Exit {
        exit_dx: i8,
        exit_dy: i8,
        elapsed_s: f32,
        after: ExitAfter,
    },
    Enter {
        target: tty::CompassDir,
        enter_dx: i8,
        enter_dy: i8,
        spring: NormalizedSlideSpring,
    },
    Switch {
        target: tty::CompassDir,
        enter_dx: i8,
        enter_dy: i8,
        spring: NormalizedSlideSpring,
        from_geom_base: (i32, i32, usize, usize, usize),
        prev_from_rect: (i32, i32, i32, i32),
        prev_to_rect: (i32, i32, i32, i32),
        close_after: Option<tty::CompassDir>,
    },
    Crossfade {
        target: tty::CompassDir,
        elapsed_s: f32,
        duration_s: f32,
        mode: CrossfadeMode,
    },
    LockPulse {
        spring: NormalizedSlideSpring,
    },
}

/// Kleiner Stack-Textpuffer für `no_std`-Formatierung ohne Heap.
pub(crate) struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    pub(crate) const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    pub(crate) fn as_str(&self) -> &str {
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
pub(crate) const fn kernel_profile_name() -> &'static str {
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

/// Name des erkannten `HardwareTarget`.
pub(crate) const fn target_name(target: HardwareTarget) -> &'static str {
    match target {
        HardwareTarget::A1278 => "A1278",
        HardwareTarget::A1425 => "A1425",
        HardwareTarget::A1502 => "A1502",
        HardwareTarget::A1708 => "A1708",
        HardwareTarget::A1181 => "A1181",
    }
}

/// Wählt das aktive `LightingRig` aus manuellem Override, H3-Solarfenster oder UTC-Fallback.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub(crate) fn select_lighting_rig(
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

/// Heap-alloziertes HUD-Laufzeitstate (M6 Phase 1) – verhindert große Stack-Frames in `kernel_main`.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub(crate) struct HudRuntimeState {
    pub(crate) soft_pipe: SoftwareDisplayPipeA,
    pub(crate) gpu_info: ferrum_hal::gpu::GpuProbeInfo,
    pub(crate) panel_x: usize,
    pub(crate) panel_y_target: usize,
    pub(crate) panel_w: usize,
    pub(crate) panel_h: usize,
    pub(crate) panel_stride_px: usize,
    pub(crate) panel_corner_r: f32,
    pub(crate) bezel_px: usize,
    pub(crate) normal_panel_x: usize,
    pub(crate) normal_panel_y_target: usize,
    pub(crate) normal_panel_w: usize,
    pub(crate) normal_panel_h: usize,
    pub(crate) normal_panel_stride_px: usize,
    pub(crate) normal_panel_corner_r: f32,
    pub(crate) slide_phase: SlidePhase,
    pub(crate) sprite_overlay_buf: alloc::vec::Vec<u32>,
    /// Lazy allozierter zweiter RAM-Puffer für nahtlose gekoppelte Slide-Wechsel.
    pub(crate) sprite_prev_buf: alloc::vec::Vec<u32>,
    pub(crate) footer_band_buf: alloc::vec::Vec<u32>,
    pub(crate) panel_rendered_once: bool,
    pub(crate) refresh_in_place: bool,
    pub(crate) prev_panel_rect: (i32, i32, i32, i32),
    pub(crate) last_slide_tsc: u64,
    pub(crate) slide_max_y: i32,
    pub(crate) logged_slide_locked: bool,
    pub(crate) cursor_panel_xy: (usize, usize),
    pub(crate) sprite_hash_at_lock: u64,
    pub(crate) cursor_frames: u32,
    pub(crate) logged_cursor_verify: bool,
    pub(crate) usable_ram_mib: u64,
    pub(crate) last_footer_ms: u64,
    pub(crate) last_frame_us: u64,
    pub(crate) footer_logged_count: u8,
    pub(crate) fps_frame_count: u32,
    pub(crate) fps_window_start_ms: u64,
    pub(crate) measured_fps: u32,
    pub(crate) light_override: Option<(u8, u8)>,
    pub(crate) fps_mode: crate::shell::FpsPacingMode,
    pub(crate) last_breath_step: Option<u8>,
    pub(crate) last_rtc_sec: u64,
    pub(crate) boot_boxes_emitted: bool,
    pub(crate) console_band_y: usize,
    pub(crate) console_band_h: usize,
    pub(crate) console_cols: usize,
    pub(crate) console_visible_rows: usize,
    pub(crate) prompt_row_xy: (usize, usize),
    pub(crate) prompt_prefix_len: usize,
    pub(crate) last_drawn_dir: Option<tty::CompassDir>,
    pub(crate) last_drawn_fullscreen: bool,
    pub(crate) last_drawn_tty_gen: u64,
    pub(crate) last_drawn_ldisc_rev: u64,
    pub(crate) last_drawn_vim_rev: u64,
    pub(crate) last_drawn_scroll_px: usize,
    pub(crate) max_scroll_rows: usize,
    pub(crate) smooth_scroll: crate::hud::scroll::SmoothScrollPhysics,
    pub(crate) last_scroll_tsc: u64,
    pub(crate) rendered_dir: tty::CompassDir,
    /// Zeitstempel (ms), bis zu dem ein kurzer bernsteinfarbener Hotplug-Pulse im HUD läuft.
    pub(crate) hotplug_pulse_until_ms: u64,
}

/// Zentraler, nach `mm::init()` auf dem SLUB/Buddy-Heap allozierter Laufzeitzustand.
#[cfg_attr(
    not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )),
    allow(dead_code)
)]
/// Wrapper um [`EfiRuntimeNvramBackend`], der jeden `GetVariable`-/`SetVariable`-Aufruf
/// mit [`crate::mm::EfiRuntimeCallGuard`] (`IrqSpinLock` + `KERNEL_EFI_PML4`-`CR3`-Guard) absichert.
pub(crate) struct GuardedEfiNvramBackend(EfiRuntimeNvramBackend);

impl GuardedEfiNvramBackend {
    pub(crate) const fn new(get_variable_addr: u64, set_variable_addr: u64) -> Self {
        Self(EfiRuntimeNvramBackend::new(
            get_variable_addr,
            set_variable_addr,
        ))
    }
}

impl ferrum_hal::nvram::NvramReadBackend for GuardedEfiNvramBackend {
    fn get_var(
        &self,
        name_utf16: *const u16,
        buf: &mut [u8],
    ) -> Result<usize, ferrum_hal::nvram::NvramEfiError> {
        let _guard = crate::mm::EfiRuntimeCallGuard::enter();
        self.0.get_var(name_utf16, buf)
    }
}

impl ferrum_hal::nvram::NvramWriteBackend for GuardedEfiNvramBackend {
    fn set_var(
        &mut self,
        name_utf16: *const u16,
        data: &[u8],
    ) -> Result<(), ferrum_hal::nvram::NvramEfiError> {
        let _guard = crate::mm::EfiRuntimeCallGuard::enter();
        self.0.set_var(name_utf16, data)
    }
}

pub(crate) struct KernelRuntimeState {
    pub(crate) anim_state: ferrum_common::BootAnimState,
    pub(crate) tsc_hz: u64,
    pub(crate) handoff_elapsed_ms: u64,
    pub(crate) irq_start_tsc: u64,
    pub(crate) boot_irq_offset_ms: u64,
    pub(crate) fb_is_wc: bool,
    pub(crate) serial_present: bool,
    pub(crate) fade_start_tsc: u64,
    pub(crate) fade_start_progress: f32,
    pub(crate) logged_fade_start: bool,
    pub(crate) logged_ambient_start: bool,
    pub(crate) boot_duration_raw_ms: u64,
    pub(crate) boot_duration_5ms: u64,
    pub(crate) next_deadline_tsc: u64,
    pub(crate) fallback_ms: u64,
    pub(crate) hlt_timer_unreliable: bool,
    pub(crate) acpi_info: arch::acpi::AcpiInfo,
    pub(crate) reclaimed_acpi_pages: u64,
    pub(crate) nvram_store: NvramKernelStore<GuardedEfiNvramBackend>,
    pub(crate) geo_info: ferrum_hal::nvram::GeoReadResult,
    pub(crate) solar_cache: SolarRamCache,
    pub(crate) rtc_now: ferrum_hal::clock::UtcDateTime,
    pub(crate) local_now: ferrum_hal::clock::LocalDateTime,
    pub(crate) solar_state: Option<SolarDayState>,
    pub(crate) last_memmap: graphics::diag::MemoryMapSummary,
    pub(crate) nvram_commit_msg: alloc::string::String,
    pub(crate) pci_devs: alloc::vec::Vec<ferrum_hal::bus::pci_scan::PciDeviceInfo>,
    pub(crate) pci_used_ecam: bool,
    pub(crate) pci_bus: crate::mm::sync::IrqSpinLock<ferrum_hal::bus::pci::HybridPciBus>,
    pub(crate) dmar_live_tes_mask: u8,
    pub(crate) smc_snapshot: crate::drivers::smc::SmcSnapshot,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    pub(crate) usb: drivers::usb::UsbSubsystem,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    pub(crate) storage: drivers::storage::BlockSubsystem,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    pub(crate) vfs: crate::fs::VfsState,
    pub(crate) sched: crate::sched::CoopScheduler,
    pub(crate) usb_hid_task: Option<crate::sched::TaskHandle>,
    pub(crate) kbd_repeat_task: Option<crate::sched::TaskHandle>,
    pub(crate) usb_hotplug_task: Option<crate::sched::TaskHandle>,
    pub(crate) hud_footer_task: Option<crate::sched::TaskHandle>,
    pub(crate) rtc_solar_task: Option<crate::sched::TaskHandle>,
    pub(crate) input: alloc::boxed::Box<crate::input::InputSubsystem>,
    pub(crate) sessions: tty::SessionManager,
    pub(crate) com1_fallback_ldisc: tty::LineDiscipline,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    pub(crate) hud: HudRuntimeState,
}

impl KernelRuntimeState {
    /// Einheitliche monotone Millisekunden-Zeitbasis (`RDTSC` bevorzugt, danach `LAPIC`-IRQ-Zähler).
    ///
    /// Bleibt selbst auf Firmware mit aktivem `x2APIC` oder im `hlt` gestopptem `LAPIC`-Timer
    /// (`A1502`/`A1708`) garantiert streng monoton für `CoopScheduler`, Input-Repeat und Footer.
    #[inline]
    pub(crate) fn monotonic_ms(&self, now_tsc: u64) -> u64 {
        if let Some(ms) = self.anim_state.elapsed_ms(now_tsc) {
            ms
        } else {
            let irq_ms = arch::irq::timer_ticks_ms();
            if irq_ms > 0 {
                self.boot_irq_offset_ms.saturating_add(irq_ms)
            } else {
                self.fallback_ms
            }
        }
    }
}

/// Loggt den `mm::init()`-Bericht außerhalb von `kernel_main` (kapselt `StackBuf::<256>` lokal).
#[inline(never)]
pub(crate) fn log_mm_init_report(report: &mm::MmInitReport, tty_srv: &mut tty::TtySessionServer) {
    let mut mm_diag = StackBuf::<256>::new();
    let _ = writeln!(
        mm_diag,
        "[MM] buddy={} (free={} / {} MiB, DMA32={} MiB, NORM={} MiB) paging={} CR3=0x{:X} ({}b PA, 2M={} 4K={}) FB_PAT_WC={} W^X={} RWX={} | SLUB={} (avg={} cyc, {} ns)",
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
        report.kpi.paging.rwx_pages,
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
pub(crate) fn log_acpi_and_irq_init(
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
pub(crate) fn log_rtc_nvram_and_mtrr(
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
pub(crate) fn alloc_kernel_runtime_state(
    boot_info: &BootInfo,
    anim_state: ferrum_common::BootAnimState,
    tsc_hz: u64,
    handoff_elapsed_ms: u64,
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
        GuardedEfiNvramBackend::new(boot_info.get_variable_addr, boot_info.set_variable_addr),
        boot_info.nvram,
    );
    let geo_info = if boot_info.nvram.geo_preloaded != 0 {
        NvramReader::<EfiGetVariableReader>::decode_preloaded_geo(
            boot_info.nvram.geo_status,
            boot_info.nvram.geo_raw,
        )
    } else {
        NvramReader::new(GuardedEfiNvramBackend::new(boot_info.get_variable_addr, 0))
            .read_geo_position()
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
        core::ptr::addr_of_mut!((*raw).anim_state).write(anim_state);
        core::ptr::addr_of_mut!((*raw).tsc_hz).write(tsc_hz);
        core::ptr::addr_of_mut!((*raw).handoff_elapsed_ms).write(handoff_elapsed_ms);
        core::ptr::addr_of_mut!((*raw).irq_start_tsc).write(0);
        core::ptr::addr_of_mut!((*raw).boot_irq_offset_ms).write(handoff_elapsed_ms);
        core::ptr::addr_of_mut!((*raw).fb_is_wc).write(false);
        core::ptr::addr_of_mut!((*raw).serial_present).write(false);
        core::ptr::addr_of_mut!((*raw).fade_start_tsc).write(0);
        core::ptr::addr_of_mut!((*raw).fade_start_progress)
            .write(anim_state.progress.clamp(0.0, 1.0));
        core::ptr::addr_of_mut!((*raw).logged_fade_start).write(false);
        core::ptr::addr_of_mut!((*raw).logged_ambient_start).write(false);
        core::ptr::addr_of_mut!((*raw).boot_duration_raw_ms).write(0);
        core::ptr::addr_of_mut!((*raw).boot_duration_5ms).write(0);
        core::ptr::addr_of_mut!((*raw).next_deadline_tsc).write(0);
        core::ptr::addr_of_mut!((*raw).fallback_ms).write(0);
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
        core::ptr::addr_of_mut!((*raw).pci_devs).write(alloc::vec::Vec::new());
        core::ptr::addr_of_mut!((*raw).pci_used_ecam).write(false);
        core::ptr::addr_of_mut!((*raw).pci_bus).write(crate::mm::sync::IrqSpinLock::new(
            ferrum_hal::bus::pci::HybridPciBus::new(),
        ));
        core::ptr::addr_of_mut!((*raw).dmar_live_tes_mask).write(0);
        core::ptr::addr_of_mut!((*raw).smc_snapshot)
            .write(crate::drivers::smc::SmcSnapshot::empty());
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        core::ptr::addr_of_mut!((*raw).usb).write(drivers::usb::UsbSubsystem::empty());
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        core::ptr::addr_of_mut!((*raw).storage).write(drivers::storage::BlockSubsystem::empty());
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        core::ptr::addr_of_mut!((*raw).vfs).write(crate::fs::VfsState::new());
        {
            let sched_ptr = core::ptr::addr_of_mut!((*raw).sched);
            sched_ptr.write_bytes(0, 1);
            (*sched_ptr).reset();
            let now_ms = (*raw)
                .anim_state
                .elapsed_ms(crate::platform::read_tsc())
                .unwrap_or_else(arch::irq::timer_ticks_ms);
            let hid_h = (*sched_ptr).spawn_periodic(
                "usb-hid-poll",
                crate::sched::KernelJob::UsbHidPoll,
                crate::sched::TaskPriority::CriticalInput,
                8,
                now_ms,
            );
            let rep_h = (*sched_ptr).spawn_periodic(
                "kbd-typematic",
                crate::sched::KernelJob::KbdTypematic,
                crate::sched::TaskPriority::CriticalInput,
                16,
                now_ms,
            );
            let ftr_h = (*sched_ptr).spawn_periodic(
                "hud-footer",
                crate::sched::KernelJob::HudFooter10Hz,
                crate::sched::TaskPriority::UiTelemetry,
                100,
                now_ms,
            );
            let hp_h = (*sched_ptr).spawn_periodic(
                "usb-hotplug",
                crate::sched::KernelJob::UsbHotplugCheck,
                crate::sched::TaskPriority::DriverPoll,
                250,
                now_ms,
            );
            let rtc_h = (*sched_ptr).spawn_periodic(
                "rtc-solar",
                crate::sched::KernelJob::RtcSolar1Hz,
                crate::sched::TaskPriority::UiTelemetry,
                1_000,
                now_ms,
            );
            core::ptr::addr_of_mut!((*raw).usb_hid_task).write(hid_h);
            core::ptr::addr_of_mut!((*raw).kbd_repeat_task).write(rep_h);
            core::ptr::addr_of_mut!((*raw).hud_footer_task).write(ftr_h);
            core::ptr::addr_of_mut!((*raw).usb_hotplug_task).write(hp_h);
            core::ptr::addr_of_mut!((*raw).rtc_solar_task).write(rtc_h);
        }
        {
            let layout = core::alloc::Layout::new::<crate::input::InputSubsystem>();
            let in_ptr = alloc::alloc::alloc_zeroed(layout) as *mut crate::input::InputSubsystem;
            if in_ptr.is_null() {
                alloc::alloc::handle_alloc_error(layout);
            }
            (*in_ptr).layout_policy = crate::input::LayoutPolicy::AutoDe;
            (*in_ptr).keymap.reset();
            (*in_ptr).queue.clear();
            (*in_ptr).recent_raw.clear();
            (*in_ptr).repeat.stop();
            (*in_ptr).repeat.initial_delay_ms = crate::input::DEFAULT_INITIAL_DELAY_MS;
            (*in_ptr).repeat.repeat_interval_ms = crate::input::DEFAULT_REPEAT_INTERVAL_MS;
            core::ptr::addr_of_mut!((*raw).input).write(alloc::boxed::Box::from_raw(in_ptr));
        }
        tty::SessionManager::init_in_place(core::ptr::addr_of_mut!((*raw).sessions));
        tty::LineDiscipline::init_in_place(core::ptr::addr_of_mut!((*raw).com1_fallback_ldisc));
        {
            let (north, _) = (*raw).sessions.ensure_session(tty::CompassDir::North, "/");
            north.server.transfer_from(tty_srv);
            (*raw).sessions.set_active_raw(Some(tty::CompassDir::North));
        }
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
            &mut (*raw)
                .sessions
                .get_mut(tty::CompassDir::North)
                .expect("north session")
                .server,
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

    let max_stride_px = ((fb_w.min(SPRITE_MAX_W) + 15) & !15).min(SPRITE_MAX_W);
    let max_h = fb_h.min(SPRITE_MAX_H);
    let bezel_px = (11.5 * scale) as usize;
    let spring = NormalizedSlideSpring::new(scale);
    let atlas = unsafe { &mut *core::ptr::addr_of_mut!(GLYPH_ATLAS) };
    let sprite_pixels = if boot_info.has_framebuffer {
        max_stride_px * max_h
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
        core::ptr::addr_of_mut!((*dst).bezel_px).write(bezel_px);
        core::ptr::addr_of_mut!((*dst).normal_panel_x).write(px);
        core::ptr::addr_of_mut!((*dst).normal_panel_y_target).write(py_target);
        core::ptr::addr_of_mut!((*dst).normal_panel_w).write(pw);
        core::ptr::addr_of_mut!((*dst).normal_panel_h).write(ph);
        core::ptr::addr_of_mut!((*dst).normal_panel_stride_px).write(pstride_px);
        core::ptr::addr_of_mut!((*dst).normal_panel_corner_r).write(corner_r);
        core::ptr::addr_of_mut!((*dst).slide_phase).write(SlidePhase::Enter {
            target: tty::CompassDir::North,
            enter_dx: 0,
            enter_dy: -1,
            spring,
        });
        core::ptr::addr_of_mut!((*dst).sprite_overlay_buf).write(sprite_buf);
        core::ptr::addr_of_mut!((*dst).sprite_prev_buf).write(alloc::vec::Vec::new());
        core::ptr::addr_of_mut!((*dst).footer_band_buf).write(footer_buf);
        core::ptr::addr_of_mut!((*dst).panel_rendered_once).write(false);
        core::ptr::addr_of_mut!((*dst).refresh_in_place).write(false);
        core::ptr::addr_of_mut!((*dst).prev_panel_rect).write((0, 0, 0, 0));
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
        core::ptr::addr_of_mut!((*dst).fps_mode).write(crate::shell::FpsPacingMode::Hz120);
        core::ptr::addr_of_mut!((*dst).last_breath_step).write(None);
        core::ptr::addr_of_mut!((*dst).last_rtc_sec).write(u64::MAX);
        core::ptr::addr_of_mut!((*dst).boot_boxes_emitted).write(false);
        core::ptr::addr_of_mut!((*dst).hotplug_pulse_until_ms).write(0);
        core::ptr::addr_of_mut!((*dst).console_band_y).write(0);
        core::ptr::addr_of_mut!((*dst).console_band_h).write(0);
        core::ptr::addr_of_mut!((*dst).console_cols).write(0);
        core::ptr::addr_of_mut!((*dst).console_visible_rows).write(0);
        core::ptr::addr_of_mut!((*dst).prompt_row_xy).write((0, 0));
        core::ptr::addr_of_mut!((*dst).prompt_prefix_len).write(0);
        core::ptr::addr_of_mut!((*dst).last_drawn_dir).write(None);
        core::ptr::addr_of_mut!((*dst).last_drawn_fullscreen).write(false);
        core::ptr::addr_of_mut!((*dst).last_drawn_tty_gen).write(0);
        core::ptr::addr_of_mut!((*dst).last_drawn_ldisc_rev).write(0);
        core::ptr::addr_of_mut!((*dst).last_drawn_vim_rev).write(0);
        core::ptr::addr_of_mut!((*dst).last_drawn_scroll_px).write(0);
        core::ptr::addr_of_mut!((*dst).max_scroll_rows).write(0);
        core::ptr::addr_of_mut!((*dst).smooth_scroll)
            .write(crate::hud::scroll::SmoothScrollPhysics::new());
        core::ptr::addr_of_mut!((*dst).last_scroll_tsc).write(0);
        core::ptr::addr_of_mut!((*dst).rendered_dir).write(tty::CompassDir::North);
    }
}

/// Scannt die PCI-/PCIe-Topologie (mit striktem Read-Only-Schutz für Display & laufendes
/// Audio-DMA) und initialisiert anschließend alle unterstützten USB-Host-Controller (`xHCI -> EHCI -> OHCI`).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub(crate) fn init_pci_and_usb(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    audio_ctx: &mut Option<(AudioOutput, *mut Song)>,
    tty_srv: &mut tty::TtySessionServer,
    mut on_progress: impl FnMut(&mut ferrum_common::BootAnimState, u64),
) {
    use ferrum_hal::bus::pci::{EcamWindow, HybridPciBus};
    use ferrum_hal::bus::pci_scan::{scan_bus_hierarchy, ProtectedBdfs};

    let mut protected = ProtectedBdfs::new();
    protected.push(0, rt.hud.gpu_info.dev, rt.hud.gpu_info.func);
    if boot_info.audio.pci_bar0 != 0 {
        protected.push(
            boot_info.audio.pci_bus,
            boot_info.audio.pci_dev,
            boot_info.audio.pci_func,
        );
    }

    let mut ecam_bus = HybridPciBus::new();
    let mut used_ecam = false;
    let mut ecam_hi_bus = 0u8;
    for seg in rt.acpi_info.mcfg.iter().take(rt.acpi_info.mcfg_count) {
        if seg.ecam_phys != 0 && seg.end_bus >= seg.start_bus {
            let total_buses = (seg.end_bus - seg.start_bus) as u64 + 1;
            let full_len = total_buses.saturating_mul(1024 * 1024);
            let mapped_buses = if mm::map_mmio_uc(seg.ecam_phys, full_len) {
                total_buses
            } else {
                // Fallback für knappen frühen Page-Pool: mindestens Bus 0..=15 abdecken.
                let fallback_buses = total_buses.min(16);
                if mm::map_mmio_uc(seg.ecam_phys, fallback_buses.saturating_mul(1024 * 1024)) {
                    fallback_buses
                } else {
                    0
                }
            };
            if mapped_buses > 0 {
                let end_bus = seg.start_bus.saturating_add((mapped_buses - 1) as u8);
                let win = EcamWindow {
                    base_addr: mm::phys_to_virt(seg.ecam_phys) as u64,
                    segment: seg.segment,
                    start_bus: seg.start_bus,
                    end_bus,
                };
                if ecam_bus.add_window(win) {
                    used_ecam = true;
                    ecam_hi_bus = ecam_hi_bus.max(end_bus);
                }
            }
        }
    }

    let mut tmp = alloc::vec![
        ferrum_hal::bus::pci_scan::PciDeviceInfo::default();
        ferrum_hal::bus::pci_scan::MAX_SCANNED_FUNCTIONS
    ];
    let n_funcs = scan_bus_hierarchy(&mut ecam_bus, 0, &protected, &mut tmp);
    tmp.truncate(n_funcs);
    rt.pci_devs = tmp;
    rt.pci_used_ecam = used_ecam;
    crate::ipc::pci_cap::register_ecam_pci_bus(ecam_bus.clone());
    *rt.pci_bus.lock() = ecam_bus;
    rt.dmar_live_tes_mask = arch::acpi::probe_dmar_live_tes(&rt.acpi_info.dmar);
    crate::services::BOOT_STAGE_TIMELINE.lock().record(
        crate::services::BootStage::PciScan,
        crate::platform::read_tsc(),
    );

    let mut pci_msg = StackBuf::<192>::new();
    let _ = writeln!(
        pci_msg,
        "[PCI] {} functions scanned (mode={}, end_bus=0x{:02X}, dmar={}, tes=0x{:X})\n",
        rt.pci_devs.len(),
        if used_ecam { "MCFG-ECAM" } else { "Port-0xCF8" },
        ecam_hi_bus,
        if rt.acpi_info.dmar.present {
            "yes"
        } else {
            "no"
        },
        rt.dmar_live_tes_mask
    );
    serial_write_str(pci_msg.as_str());
    tty_srv.push_log_str(pci_msg.as_str());

    let pump_plat = KernelHalPlatform::new(boot_info.anim.tsc_hz.max(boot_info.audio.tsc_hz));
    let anim_state = &mut rt.anim_state;
    let mut last_tick_tsc = crate::platform::read_tsc();
    let tick_gap_ticks = rt.tsc_hz / 80; // max. ~80 Hz GOP-Update während USB-Init
    let mut pump_audio = || {
        if let Some((ref mut ao, sp)) = audio_ctx {
            let song = unsafe { &mut **sp };
            ao.pump(song, &pump_plat);
        }
        let now = crate::platform::read_tsc();
        if tick_gap_ticks == 0 || now.wrapping_sub(last_tick_tsc) >= tick_gap_ticks {
            last_tick_tsc = now;
            on_progress(anim_state, now);
        }
    };
    pump_audio();

    rt.usb = drivers::usb::init_all(
        &rt.pci_devs,
        &rt.acpi_info,
        &rt.pci_bus,
        plat,
        &mut pump_audio,
    );
    crate::services::BOOT_STAGE_TIMELINE.lock().record(
        crate::services::BootStage::UsbEnum,
        crate::platform::read_tsc(),
    );
    rt.storage = drivers::storage::init_all(
        &rt.pci_devs,
        &rt.pci_bus,
        &mut rt.usb,
        plat,
        &mut pump_audio,
    );
    crate::services::BOOT_STAGE_TIMELINE.lock().record(
        crate::services::BootStage::Storage,
        crate::platform::read_tsc(),
    );
    drivers::storage::emit_boot_summary(&rt.storage, |line| {
        serial_write_str(line);
        tty_srv.push_log_str(line);
    });
    pump_audio();
    crate::fs::automount::auto_mount_boot_esp(
        &mut rt.vfs,
        &mut rt.storage,
        &mut rt.usb,
        plat,
        |line| {
            serial_write_str(line);
            tty_srv.push_log_str(line);
        },
    );
    pump_audio();
    crate::services::BOOT_STAGE_TIMELINE.lock().record(
        crate::services::BootStage::AutoMount,
        crate::platform::read_tsc(),
    );
    // M11 Ring-3-Auto-Discovery & Boot-Selbsttest: alle signierten `/boot/efi/EFI/FERRUM/*.elf`
    // einmalig verifizieren (`VerifiedElfCache`), per `__discover` registrieren und `mem` + `date`
    // (kalt & Parked-Warm-Rebirth) ausführen.
    crate::shell::proc_cmds::boot_discover_and_selftest_utilities(
        &mut rt.vfs,
        &mut rt.storage,
        &mut rt.usb,
        plat,
        rt.tsc_hz,
        |line| {
            serial_write_str(line);
            tty_srv.push_log_str(line);
        },
    );
    pump_audio();

    let mut usb_msg = StackBuf::<192>::new();
    let _ = writeln!(
        usb_msg,
        "[USB] {} controller(s) active, {} device(s) enumerated\n",
        rt.usb.controllers.len(),
        rt.usb.total_devices()
    );
    serial_write_str(usb_msg.as_str());
    tty_srv.push_log_str(usb_msg.as_str());

    for (ci, hc) in rt.usb.controllers.iter().enumerate() {
        let mut hline = StackBuf::<160>::new();
        let _ = writeln!(
            hline,
            "[USB]  HC{} {} [{:02X}:{:02X}.{}] ports={} devs={} handoffs={}\n",
            ci,
            hc.kind.as_str(),
            hc.bdf.bus,
            hc.bdf.dev,
            hc.bdf.func,
            hc.controller.as_controller().port_count(),
            hc.inventory.count,
            hc.inventory.companion_handoffs
        );
        serial_write_str(hline.as_str());
        tty_srv.push_log_str(hline.as_str());
        for d in hc.inventory.as_slice() {
            let mut rbuf = [0u8; 24];
            let route_str = drivers::usb::format_route_path(d.route, &mut rbuf);
            let kbd_tag = if rt.usb.is_bound_keyboard(ci, d.address) {
                " [KBD]"
            } else {
                ""
            };
            let mut dline = StackBuf::<160>::new();
            let _ = writeln!(
                dline,
                "[USB]   {}->A{} [{}] {:04X}:{:04X} {} '{}'{} (tt=A{}:P{})\n",
                route_str,
                d.address,
                d.speed.as_str(),
                d.vendor_id,
                d.product_id,
                d.iface_class.as_str(),
                d.product_str(),
                kbd_tag,
                d.route.tt_hub_addr,
                d.route.tt_port
            );
            serial_write_str(dline.as_str());
            tty_srv.push_log_str(dline.as_str());
        }
    }
    if !rt.usb.keyboards.is_empty() {
        let mut kmsg = StackBuf::<160>::new();
        let _ = writeln!(
            kmsg,
            "[KBD] {} USB HID boot keyboard(s) bound (layout=auto-de)\n",
            rt.usb.keyboards.len()
        );
        serial_write_str(kmsg.as_str());
        tty_srv.push_log_str(kmsg.as_str());
    }
}
