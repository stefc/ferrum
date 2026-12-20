//! UEFI-Bootloader für FerrumOS (`x86_64-unknown-uefi`).
//!
//! Milestone M2 (Sprint 2):
//! - Minimaler, abhängigkeitsfreier UEFI-Start (inkl. Apple-EFI-Console-Control)
//! - Persistentes Offline-Boot-Log (`<timestamp>-boot.log`) auf dem Boot-Volume
//! - Boot-Modus: Default = grafischer Bootscreen (ohne Tastendruck, sofortige
//!   Ausgangsseite mit schrittweisem Layer-Fade-In); `Esc` beim Start = Textkonsolen-Boot
//! - Prozeduraler, endlos animierter GOP-Bootscreen (`ϜerrumΩΣ` mit statischem Glow
//!   und dezenter, synchroner Bold/Normal/Italic-Transformation auf `Ϝ`, `Ω`, `Σ`)
//! - Persistente Speicherung der gemessenen Bootdauer in `"ferrum_boot_duration"`
//! - Gemeinsame `RDTSC`-Zeitbasis + `#[repr(C)]` Shared State (`BootAnimState`) für
//!   späteren nahtlosen Übergang in den Kernel (M3)

#![no_std]
#![no_main]

mod font;
mod hal_platform;
mod splash;
mod sysinfo;
mod uefi;

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_common::audio_dt::Song;
use ferrum_common::{HardwareTarget, PixelFormat};
use ferrum_hal::audio::{codec_description, AudioOutput, AudioStatus};
use ferrum_hal::bus::pci::X86PortPciBus;
use ferrum_hal::HalPlatform;
use hal_platform::UefiHalPlatform;
use splash::{BootScreenRenderer, ColorMasks};
use sysinfo::{read_cpu_info, read_smbios_info};
use uefi::{
    allocate_pages_any, color, ensure_graphics_console, ensure_text_console, locate_gop,
    poll_esc_pressed, query_memory_stats, read_boot_duration_ms, read_efi_time, stall_us,
    write_boot_duration_ms, write_boot_log, BootDurationSource, BootLogStatus, Console,
    ConsoleControlResult, GopFramebuffer, Handle, Status, SystemTable, EFI_SUCCESS,
};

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

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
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

/// Schreibt formatierte Ausgaben gleichzeitig auf die UEFI-Konsole und in den Boot-Log-Puffer.
struct MirrorOut<'a, 'b, const N: usize> {
    console: Option<&'a mut Console<'b>>,
    log: &'a mut StackBuf<N>,
}

impl<const N: usize> Write for MirrorOut<'_, '_, N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if let Some(ref mut con) = self.console {
            let _ = con.write_str(s);
        }
        let _ = self.log.write_str(s);
        Ok(())
    }
}

impl<const N: usize> MirrorOut<'_, '_, N> {
    fn set_attribute(&mut self, attr: usize) {
        if let Some(ref mut con) = self.console {
            con.set_attribute(attr);
        }
    }
}

/// Schreibt eine nullterminierte UTF-16-Zeichenkette auf Konsole (falls aktiv) und als
/// vereinfachtes ASCII/UTF-8 ins Boot-Log.
///
/// # Safety
/// `ptr` muss null oder eine gültige, nullterminierte UTF-16-Zeichenkette sein.
unsafe fn write_utf16_mirrored<const N: usize>(out: &mut MirrorOut<'_, '_, N>, ptr: *const u16) {
    if ptr.is_null() {
        return;
    }
    if let Some(ref mut con) = out.console {
        unsafe { con.write_utf16_cstr(ptr) };
    }
    let mut cur = ptr;
    for _ in 0..128 {
        let unit = unsafe { *cur };
        if unit == 0 {
            break;
        }
        if unit < 0x80 {
            let b = [unit as u8];
            if let Ok(s) = core::str::from_utf8(&b) {
                let _ = out.log.write_str(s);
            }
        } else {
            let _ = out.log.write_str("?");
        }
        cur = unsafe { cur.add(1) };
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
core::arch::global_asm!(
    ".global efi_start",
    "efi_start:",
    // `rcx` (`image_handle`) und `rdx` (`system_table`) über `cpuid`/`xgetbv` retten.
    "mov r8, rcx",
    "mov r9, rdx",
    // Prüfen, ob CPU XSAVE (ECX Bit 26) und AVX (ECX Bit 28) unterstützt.
    "mov eax, 1",
    "cpuid",
    "test ecx, (1 << 26)",
    "jz .Lno_avx",
    "test ecx, (1 << 28)",
    "jz .Lno_avx",
    // CR0: EM (Bit 2) und TS (Bit 3) löschen, MP (Bit 1) setzen.
    "mov rax, cr0",
    "and rax, ~((1 << 2) | (1 << 3))",
    "or rax, (1 << 1)",
    "mov cr0, rax",
    // CR4: OSFXSR (Bit 9), OSXMMEXCPT (Bit 10) und OSXSAVE (Bit 18) setzen.
    "mov rax, cr4",
    "or rax, ((1 << 9) | (1 << 10) | (1 << 18))",
    "mov cr4, rax",
    // XCR0: x87 (Bit 0), SSE (Bit 1) und AVX (Bit 2) freischalten.
    "xor ecx, ecx",
    "xgetbv",
    "or eax, 0x7",
    "xsetbv",
    // Argumente wiederherstellen und direkt in `efi_main` springen (keine AVX-Befehle davor!).
    "mov rcx, r8",
    "mov rdx, r9",
    "jmp efi_main",
    ".Lno_avx:",
    "cli",
    "hlt",
    "jmp .Lno_avx",
);

/// Liest `CR0`, `CR4` und (falls `OSXSAVE` aktiv ist) `XCR0` für die Diagnose im Boot-Log.
#[cfg(target_arch = "x86_64")]
fn read_fp_control_regs() -> (u64, u64, u64) {
    let cr0: u64;
    let cr4: u64;
    let xcr0: u64;
    unsafe {
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        if (cr4 & (1 << 18)) != 0 {
            let lo: u32;
            let hi: u32;
            core::arch::asm!(
                "xgetbv",
                in("ecx") 0u32,
                out("eax") lo,
                out("edx") hi,
                options(nomem, nostack, preserves_flags)
            );
            xcr0 = ((hi as u64) << 32) | (lo as u64);
        } else {
            xcr0 = 0;
        }
    }
    (cr0, cr4, xcr0)
}

#[cfg(not(target_arch = "x86_64"))]
fn read_fp_control_regs() -> (u64, u64, u64) {
    (0, 0, 0)
}

/// Liest den x86_64 Time-Stamp Counter (`rdtsc`).
#[inline]
fn read_tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: `rdtsc` ist auf x86_64 immer verfügbar und verändert keinen Speicher.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

/// Kalibriert die TSC-Frequenz (`Hz`) als Fallback über `BootServices::Stall(10_000)` (10 ms).
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices` gültig sein.
unsafe fn calibrate_tsc_hz(boot_services: *mut uefi::BootServices) -> u64 {
    let t0 = read_tsc();
    unsafe { stall_us(boot_services, 10_000) };
    let t1 = read_tsc();
    let delta = t1.wrapping_sub(t0);
    if delta >= 10_000 {
        delta.saturating_mul(100)
    } else {
        0
    }
}

fn pixel_format_name(format: PixelFormat) -> &'static str {
    match format {
        PixelFormat::Rgb => "RGBR (32-Bit)",
        PixelFormat::Bgr => "BGRR (32-Bit)",
        PixelFormat::Bitmask => "Bitmask (32-Bit)",
    }
}

/// Die 6 Boot-Stages (jeweils erster Satz vor `:` auf Englisch, nummeriert `1.` bis `6.`).
const BOOT_STAGES: [(&str, &str); 6] = [
    (
        "1. Collecting hardware data",
        "Querying GOP framebuffer and ACPI RSDP...",
    ),
    (
        "2. Loading kernel from disk",
        "Reading kernel image and executable segments...",
    ),
    (
        "3. Preparing handoff struct (BootInfo)",
        "Populating repr(C) BootInfo structure...",
    ),
    (
        "4. Fetching final memory map and exiting UEFI",
        "Reserving buffer and calling ExitBootServices...",
    ),
    (
        "5. Jumping to kernel",
        "Transferring control to kernel entry point...",
    ),
    (
        "6. Continuing with memory map in kernel",
        "Initializing frame allocator and paging...",
    ),
];

fn progress_messages(progress: f32) -> (&'static str, &'static str) {
    let idx = ((progress.clamp(0.0, 0.999) * 6.0) as usize).min(BOOT_STAGES.len() - 1);
    BOOT_STAGES[idx]
}

/// Leitet ein kurzes, FAT32-freundliches Modell-Präfix für `<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` ab.
fn model_log_prefix(smbios: Option<&sysinfo::SmbiosInfo>) -> &'static str {
    let Some(smbios) = smbios else {
        return "HOST";
    };
    let prod = smbios.product_name.as_str();
    match prod {
        "MacBookPro8,1" | "MacBookPro9,2" => "A1278",
        "MacBookPro10,2" => "A1425",
        "MacBookPro11,1" | "MacBookPro12,1" => "A1502",
        "MacBookPro14,1" | "MacBookPro14,2" => "A1708",
        _ if smbios.manufacturer.as_str().contains("QEMU") => "QEMU",
        _ if prod.starts_with("MacBookPro") => "MBP",
        _ if prod.starts_with("MacBookAir") => "MBA",
        _ if prod.starts_with("MacBook") => "MB",
        _ => "HOST",
    }
}

/// Formatiert `<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` in ASCII- und UTF-16LE-Puffer.
fn format_log_filename(
    runtime_services: *mut uefi::RuntimeServices,
    smbios: Option<&sysinfo::SmbiosInfo>,
) -> (StackBuf<48>, [u16; 48]) {
    let prefix = model_log_prefix(smbios);
    let mut ascii = StackBuf::<48>::new();
    if let Some(t) = unsafe { read_efi_time(runtime_services) } {
        let _ = write!(
            ascii,
            "{}-{:04}{:02}{:02}-{:02}{:02}{:02}-boot.log",
            prefix, t.year, t.month, t.day, t.hour, t.minute, t.second
        );
    } else {
        let _ = write!(ascii, "{}-00000000-000000-boot.log", prefix);
    }

    let mut utf16 = [0u16; 48];
    for (i, &b) in ascii.as_bytes().iter().enumerate() {
        if i + 1 >= utf16.len() {
            break;
        }
        utf16[i] = b as u16;
    }
    (ascii, utf16)
}

/// Führt den prozeduralen GOP-Bootscreen inkl. Fortschrittsbalken, NVRAM-Messung,
/// `#[repr(C)]` Shared State (`BootAnimState`) und gemeinsamer `RDTSC`-Zeitbasis aus.
///
/// # Safety
/// `st` muss eine gültige `EFI_SYSTEM_TABLE` vor `ExitBootServices` sein.
struct BackgroundAudio {
    output: AudioOutput,
    song: *mut Song,
    platform: UefiHalPlatform,
}

impl BackgroundAudio {
    fn pump(&mut self) {
        // SAFETY: `self.song` wurde in `allocate_pages_any` initialisiert und bleibt leben.
        let song = unsafe { &mut *self.song };
        self.output.pump(song, &self.platform);
    }

    #[inline]
    fn max_render_us(&self) -> u64 {
        self.output.max_render_us
    }

    #[inline]
    fn max_gap_ms(&self) -> u64 {
        self.output.max_gap_ms
    }

    #[inline]
    fn underrun_count(&self) -> u64 {
        self.output.underrun_count
    }
}

unsafe fn start_background_audio(
    boot_services: *mut uefi::BootServices,
    tsc_hz: u64,
) -> (
    ferrum_hal::audio::AudioDiagReport,
    Option<BackgroundAudio>,
    (bool, usize, usize, u8),
) {
    let mut platform = unsafe { UefiHalPlatform::new(boot_services) };
    let mut pci = X86PortPciBus;
    let song_pages = core::mem::size_of::<Song>().div_ceil(4096);
    let Some(song_addr) = platform.alloc_pages(song_pages) else {
        let mut rep = ferrum_hal::audio::AudioDiagReport::empty(tsc_hz);
        rep.status = AudioStatus::DmaAllocFailed;
        return (rep, None, (false, 0, 0, 0));
    };
    let song_ptr = song_addr as *mut Song;
    unsafe {
        Song::init_in_place(song_ptr);
        (*song_ptr).seek_initial_hit();
    }
    let song_ref = unsafe { &mut *song_ptr };
    let (report, maybe_out) = AudioOutput::start(&mut platform, &mut pci, song_ref, tsc_hz);
    let pci_io_diag = (
        platform.pci_io_found,
        platform.last_alloc_status,
        platform.last_map_status,
        platform.pci_io_ok_count,
    );
    let player = maybe_out.map(|output| BackgroundAudio {
        output,
        song: song_ptr,
        platform,
    });
    if player.is_none() {
        platform.free_pages(song_addr, song_pages);
    }
    (report, player, pci_io_diag)
}

#[allow(clippy::too_many_arguments)]
unsafe fn run_gop_bootscreen(
    image_handle: Handle,
    st: &SystemTable,
    gop: GopFramebuffer,
    expected_duration_ms: u64,
    tsc_hz: u64,
    bg_audio: &mut Option<BackgroundAudio>,
    log_name_utf16: &[u16; 48],
    boot_log: &mut StackBuf<2048>,
) -> Option<()> {
    let width = gop.info.width;
    let height = gop.info.height;
    let stride = gop.info.stride;
    let pixels = width.checked_mul(height)?;
    let bb_bytes = pixels.checked_mul(4)?;
    let bb_pages = bb_bytes.div_ceil(4096);

    let bb_addr = unsafe { allocate_pages_any(st.boot_services, bb_pages) }?;
    let prev_addr = unsafe { allocate_pages_any(st.boot_services, bb_pages) }?;
    let hero_pixels = BootScreenRenderer::hero_scratch_pixels(width, height);
    let hero_pages = hero_pixels.checked_mul(4)?.div_ceil(4096);
    let hero_addr = unsafe { allocate_pages_any(st.boot_services, hero_pages) }?;
    let (_, _, logo_pixels) = BootScreenRenderer::logo_sprite_dims(height);
    let logo_pages = logo_pixels.checked_mul(4)?.div_ceil(4096);
    let gear_addr = unsafe { allocate_pages_any(st.boot_services, logo_pages) }?;
    let crab_addr = unsafe { allocate_pages_any(st.boot_services, logo_pages) }?;
    // SAFETY: Alle fünf Puffer wurden exklusiv mit passender Größe alloziert.
    let backbuffer = unsafe { core::slice::from_raw_parts_mut(bb_addr as *mut u32, pixels) };
    let prev_buffer = unsafe { core::slice::from_raw_parts_mut(prev_addr as *mut u32, pixels) };
    let hero_scratch =
        unsafe { core::slice::from_raw_parts_mut(hero_addr as *mut u32, hero_pixels) };
    let logo_gear = unsafe { core::slice::from_raw_parts_mut(gear_addr as *mut u32, logo_pixels) };
    let logo_crab = unsafe { core::slice::from_raw_parts_mut(crab_addr as *mut u32, logo_pixels) };
    let fb_ptr = gop.info.base as *mut u32;

    // Referenzzeitpunkt `t = 0.0` für die gemeinsame `RDTSC`-Zeitbasis.
    let boot_start_tsc = read_tsc();
    let splash_init_t0 = boot_start_tsc;
    let mut fallback_ms: u64 = 0;

    // Apple EFI: in den Grafikmodus wechseln, damit kein Text-Cursor den Framebuffer übermalt.
    let _ = unsafe { ensure_graphics_console(st.boot_services) };

    let masks = ColorMasks {
        red: gop.red_mask,
        green: gop.green_mask,
        blue: gop.blue_mask,
    };

    // Phase 1: Sofortige Ausgangsseite + schrittweises Smooth-Fade-In aller Layer
    // (vom schnellsten zum aufwendigsten), dabei laufen Stages `1.` bis `5.` sichtbar durch.
    // `on_step` (Fade-Pacing) und `on_pump` (Audio-Nachfüttern ohne Stall) sind bewusst getrennt!
    let init_stages = [
        BOOT_STAGES[0],
        BOOT_STAGES[1],
        BOOT_STAGES[2],
        BOOT_STAGES[3],
        BOOT_STAGES[4],
    ];
    let bg_audio_ptr: *mut Option<BackgroundAudio> = bg_audio;
    let mut renderer = unsafe {
        BootScreenRenderer::init_layered(
            backbuffer,
            prev_buffer,
            hero_scratch,
            logo_gear,
            logo_crab,
            fb_ptr,
            stride,
            width,
            height,
            gop.info.format,
            masks,
            concat!("v", env!("CARGO_PKG_VERSION")),
            &init_stages,
            || {
                if let Some(ref mut player) = *bg_audio_ptr {
                    player.pump();
                }
                stall_us(st.boot_services, 6_000);
            },
            || {
                if let Some(ref mut player) = *bg_audio_ptr {
                    player.pump();
                }
            },
        )
    };

    // `prev_buffer` wird nur während `init_layered` benötigt -> sofort wieder freigeben
    // (gibt auf Retina-Displays `2560×1600×4` ≈ `16,38 MiB` RAM frei).
    unsafe {
        if !st.boot_services.is_null() {
            let _ = ((*st.boot_services).free_pages)(prev_addr, bb_pages);
        }
    }
    let splash_init_ms = if tsc_hz > 0 {
        ((read_tsc().wrapping_sub(splash_init_t0) as u128 * 1_000) / tsc_hz as u128) as u64
    } else {
        0
    };
    let prev_freed_kib = (bb_pages.saturating_mul(4096)) / 1024;
    let _ = writeln!(boot_log, "--- Grafik-Perf ---");
    let _ = writeln!(
        boot_log,
        "splash_init_ms: {} ms (prev_buffer {} KiB freigegeben)",
        splash_init_ms, prev_freed_kib
    );
    let _ = unsafe {
        write_boot_log(
            image_handle,
            st.boot_services,
            log_name_utf16.as_ptr(),
            boot_log.as_bytes(),
        )
    };

    // Optionaler Zone-3-Cache (statischer Glow + statische `errum`-Fills) für schnellen Live-Loop.
    let title_cache_px = BootScreenRenderer::title_cache_pixels(width, height);
    if title_cache_px > 0 {
        if let Some(cache_pages) = title_cache_px.checked_mul(4).map(|b| b.div_ceil(4096)) {
            if let (Some(glow_addr), Some(static_addr)) = (
                unsafe { allocate_pages_any(st.boot_services, cache_pages) },
                unsafe { allocate_pages_any(st.boot_services, cache_pages) },
            ) {
                let glow_buf = unsafe {
                    core::slice::from_raw_parts_mut(glow_addr as *mut u32, title_cache_px)
                };
                let static_buf = unsafe {
                    core::slice::from_raw_parts_mut(static_addr as *mut u32, title_cache_px)
                };
                renderer.enable_title_cache(glow_buf, static_buf, &mut || {
                    if let Some(ref mut player) = unsafe { &mut *bg_audio_ptr } {
                        player.pump();
                    }
                });
            }
        }
    }

    // Shared State (`#[repr(C)]`) für nahtlose Übergabe über `ExitBootServices()` (M3).
    let mut anim_state = renderer.initial_anim_state(boot_start_tsc, tsc_hz, expected_duration_ms);
    let denom_ms = expected_duration_ms.max(1);
    let frame_step_us: usize = 16_000;
    let mut saved_nvram = false;
    let mut logged_ticks = false;
    let mut done_msg = StackBuf::<64>::new();

    // Phase 2: Endlose deterministische `RDTSC`-Animation (Funken, Swirl-Pulse,
    // Ladebalken-Schimmer sowie synchrone, dezente Transformation auf `Ϝ`, `Ω`, `Σ`).
    loop {
        if let Some(ref mut player) = bg_audio {
            player.pump();
        }
        let now_tsc = read_tsc();
        let now_ms = anim_state.elapsed_ms(now_tsc).unwrap_or(fallback_ms);
        anim_state.progress = (now_ms as f32 / denom_ms as f32).clamp(0.0, 1.0);

        if !saved_nvram && now_ms >= denom_ms {
            let nvram_status = unsafe { write_boot_duration_ms(st.runtime_services, now_ms) };
            if nvram_status == EFI_SUCCESS {
                let _ = write!(done_msg, "NVRAM ferrum_boot_duration: {} ms saved", now_ms);
            } else {
                let _ = write!(
                    done_msg,
                    "Boot: {} ms (NVRAM error 0x{:X})",
                    now_ms, nvram_status
                );
            }
            saved_nvram = true;
        }

        let (line1, line2) = if saved_nvram {
            done_msg.len = 0;
            let avg_us = renderer.avg_tick_us(tsc_hz);
            let max_us = renderer.max_tick_us(tsc_hz);
            if let Some(ref player) = bg_audio {
                let _ = write!(
                    done_msg,
                    "Init {}ms tick {}/{}us | Audio r={}us gap={}ms ur={}",
                    splash_init_ms,
                    avg_us,
                    max_us,
                    player.max_render_us(),
                    player.max_gap_ms(),
                    player.underrun_count()
                );
            } else {
                let _ = write!(
                    done_msg,
                    "Boot {}ms | Init {}ms tick {}/{}us",
                    now_ms, splash_init_ms, avg_us, max_us
                );
            }
            ("6. Continuing with memory map in kernel", done_msg.as_str())
        } else {
            progress_messages(anim_state.progress)
        };

        // SAFETY: Framebuffer-Größe wurde durch `locate_gop` validiert.
        unsafe { renderer.tick(fb_ptr, stride, &mut anim_state, now_tsc, line1, line2) };
        if !logged_ticks && renderer.tick_count() >= 60 {
            let avg_us = renderer.avg_tick_us(tsc_hz);
            let max_us = renderer.max_tick_us(tsc_hz);
            if let Some(ref player) = bg_audio {
                let _ = writeln!(
                    boot_log,
                    "tick_60: avg={} us max={} us | Audio r={} us gap={} ms ur={}",
                    avg_us,
                    max_us,
                    player.max_render_us(),
                    player.max_gap_ms(),
                    player.underrun_count()
                );
            } else {
                let _ = writeln!(boot_log, "tick_60: avg={} us max={} us", avg_us, max_us);
            }
            let _ = unsafe {
                write_boot_log(
                    image_handle,
                    st.boot_services,
                    log_name_utf16.as_ptr(),
                    boot_log.as_bytes(),
                )
            };
            logged_ticks = true;
        }
        unsafe { stall_us(st.boot_services, frame_step_us) };
        fallback_ms = fallback_ms.saturating_add(16);
    }
}

/// UEFI-Einstiegspunkt (`EFI/BOOT/BOOTX64.EFI`).
///
/// # Safety
/// Darf nur von der UEFI-Firmware mit einem gültigen `EFI_SYSTEM_TABLE`-Zeiger
/// (vor `ExitBootServices`) aufgerufen werden.
#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(
    image_handle: Handle,
    system_table: *mut SystemTable,
) -> Status {
    if system_table.is_null() {
        halt_forever();
    }

    // SAFETY: Die UEFI-Firmware übergibt einen gültigen `EFI_SYSTEM_TABLE`-Pointer.
    let st = unsafe { &*system_table };

    // Früh prüfen, ob der Benutzer `Esc` gedrückt hat (Konsolen-Bootvorgang).
    let mut console_mode = unsafe { poll_esc_pressed(st.con_in) };

    // Sofortiger Start von Intel HDA (Early-DMA + überlappte TSC-Kalibrierung im 10-ms-AFG-Wait).
    // SAFETY: `st.boot_services` ist vor `ExitBootServices` gültig.
    let (chime, mut bg_audio, pci_io_diag) = unsafe { start_background_audio(st.boot_services, 0) };
    let mut tsc_hz = chime.calibrated_tsc_hz;
    if tsc_hz == 0 {
        tsc_hz = unsafe { calibrate_tsc_hz(st.boot_services) };
    }

    // SAFETY: `st.boot_services` stammt aus dem aktiven `EFI_SYSTEM_TABLE` vor `ExitBootServices`.
    let mem_stats = unsafe { query_memory_stats(st.boot_services) };
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
    let cpu = read_cpu_info();
    // SAFETY: `st.configuration_table` und `st.number_of_table_entries` stammen aus dem aktiven `EFI_SYSTEM_TABLE`.
    let smbios = unsafe { read_smbios_info(st.configuration_table, st.number_of_table_entries) };
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
    let gop = unsafe { locate_gop(st.boot_services) };
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
    let (expected_duration_ms, duration_source) =
        unsafe { read_boot_duration_ms(st.runtime_services) };

    // Kooperatives Erkennungsfenster (5 × 25 ms = 125 ms) für `Esc`; parallel dazu füllt
    // `bg_audio.pump()` die Ringblöcke 1..3 auf volle 2.000 ms Pufferreserve auf.
    for _ in 0..5 {
        if let Some(ref mut player) = bg_audio {
            player.pump();
        }
        if console_mode {
            break;
        }
        unsafe { stall_us(st.boot_services, 25_000) };
        if unsafe { poll_esc_pressed(st.con_in) } {
            console_mode = true;
        }
    }

    let mut boot_log = StackBuf::<2048>::new();
    let (log_name, log_name_utf16) = format_log_filename(st.runtime_services, smbios.as_ref());

    // SAFETY: `st.con_out` stammt aus dem aktiven `EFI_SYSTEM_TABLE` vor `ExitBootServices`.
    let mut maybe_console = unsafe { Console::from_raw(st.con_out) };
    // Bei fehlendem GOP automatisch auf Textkonsole zurückfallen.
    if gop.is_none() {
        console_mode = true;
    }

    // Apple EFI: Nur im Konsolenmodus explizit in den Textmodus wechseln.
    let cc_result = if console_mode {
        let cc = unsafe { ensure_text_console(st.boot_services) };
        if let Some(ref mut con) = maybe_console {
            con.reset(false);
            con.set_attribute(color::attribute(color::WHITE, color::BG_BLACK));
            con.clear();
            con.enable_cursor(true);
        }
        cc
    } else {
        ConsoleControlResult::NotPresent
    };

    {
        // Im grafischen Default-Modus werden die Diagnosedaten still ins Boot-Log geschrieben;
        // im `Esc`-Konsolenmodus zusätzlich auf `con_out`.
        let mut out = MirrorOut {
            console: if console_mode {
                maybe_console.as_mut()
            } else {
                None
            },
            log: &mut boot_log,
        };

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(
            out,
            "=== Hello FerrumOS v{} (M2) ===",
            env!("CARGO_PKG_VERSION")
        );
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
        let _ = writeln!(
            out,
            "Target: MacBook Pro {:?} | UEFI 0x{:08X}",
            HardwareTarget::A1278,
            st.hdr.revision
        );
        let _ = write!(out, "Firmware: ");
        // SAFETY: `st.firmware_vendor` ist laut UEFI-Spezifikation nullterminiertes UTF-16.
        unsafe { write_utf16_mirrored(&mut out, st.firmware_vendor) };
        let _ = write!(out, " (0x{:08X}) | CC: ", st.firmware_revision);
        let _ = match cc_result {
            ConsoleControlResult::NotPresent => writeln!(out, "n/v (OK)"),
            ConsoleControlResult::SwitchedToText => writeln!(out, "Textmodus"),
            ConsoleControlResult::SetModeFailed(code) => writeln!(out, "Err 0x{:X}", code),
            ConsoleControlResult::Unavailable => writeln!(out, "BS n/v"),
        };

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "--- Hardware ---");
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        if let Some(ref info) = smbios {
            let _ = writeln!(
                out,
                "Modell: {} | {} | SMBIOS {}.{}",
                if info.product_name.is_empty() {
                    "unbekannt"
                } else {
                    info.product_name.as_str()
                },
                if info.manufacturer.is_empty() {
                    "-"
                } else {
                    info.manufacturer.as_str()
                },
                info.version_major,
                info.version_minor
            );
            if !info.board_product.is_empty() {
                let _ = writeln!(out, "Board:  {}", info.board_product.as_str());
            }
        } else {
            let _ = writeln!(out, "Modell: SMBIOS nicht gefunden");
        }

        let _ = writeln!(
            out,
            "CPU:    {}",
            if !cpu.brand.is_empty() {
                cpu.brand.as_str()
            } else if !cpu.vendor.is_empty() {
                cpu.vendor.as_str()
            } else {
                "unbekannt"
            }
        );

        if let Some(stats) = mem_stats {
            let total_mib = stats.total_usable_bytes / (1024 * 1024);
            let free_mib = stats.conventional_free_bytes / (1024 * 1024);
            let _ = writeln!(out, "RAM:    {} MiB (frei: {} MiB)", total_mib, free_mib);
        } else {
            let _ = writeln!(out, "RAM:    nicht verfuegbar");
        }

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "--- Grafik (GOP) & NVRAM ---");
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        if let Some(fb) = gop {
            let _ = writeln!(
                out,
                "GOP:    {}x{} (Stride {} px) | {} @ 0x{:X}",
                fb.info.width,
                fb.info.height,
                fb.info.stride,
                pixel_format_name(fb.info.format),
                fb.info.base
            );
            let fb_size = (fb.info.stride as u64)
                .saturating_mul(fb.info.height as u64)
                .saturating_mul(4);
            if let Some(cache) =
                ferrum_hal::video::inspect_framebuffer_caching(fb.info.base, fb_size)
            {
                let _ = writeln!(
                    out,
                    "GOP-Cache (MTRR): {} | mtrr={} vcnt={} match={} def={} base=0x{:X} mask=0x{:X}",
                    cache.fb_type.as_str(),
                    if cache.mtrr_enabled { "an" } else { "aus" },
                    cache.vcnt,
                    if cache.matched_var_range { "ja" } else { "nein" },
                    cache.default_type.as_str(),
                    cache.range_base,
                    cache.range_mask
                );
            } else {
                let _ = writeln!(out, "GOP-Cache (MTRR): n/v");
            }
        } else {
            let _ = writeln!(out, "GOP:    nicht verfuegbar");
        }

        let source_label = match duration_source {
            BootDurationSource::Nvram => "NVRAM",
            BootDurationSource::DefaultFirstBoot => "Default, erster Start",
            BootDurationSource::Fallback => "Fallback",
        };
        let _ = writeln!(
            out,
            "Bootdauer-Ziel:   {} ms ({})",
            expected_duration_ms, source_label
        );
        let (cr0, cr4, xcr0) = read_fp_control_regs();
        let fp_label = if cfg!(target_feature = "avx") {
            "AVX (Hardware-FP)"
        } else if cfg!(target_feature = "sse2") {
            "SSE2 (Hardware-FP)"
        } else {
            "Soft-Float"
        };
        let _ = writeln!(
            out,
            "FP-Modus:         {} | CR0=0x{:X} CR4=0x{:X} XCR0=0x{:X}",
            fp_label, cr0, cr4, xcr0
        );
        if tsc_hz > 0 {
            let _ = writeln!(
                out,
                "TSC-Zeitbasis:    {} MHz ({} Hz)",
                tsc_hz / 1_000_000,
                tsc_hz
            );
        } else {
            let _ = writeln!(out, "TSC-Zeitbasis:    Fallback (nicht kalibriert)");
        }

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "--- Audio (Intel HDA) ---");
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        if chime.pci_count > 1 {
            let _ = writeln!(out, "HDA-Scan ({} Controller):", chime.pci_count);
            for dev in chime.all_pci.iter().take(chime.pci_count).flatten() {
                let _ = writeln!(
                    out,
                    "  [{:02X}:{:02X}.{:X}] {:04X}:{:04X} ({})",
                    dev.bus,
                    dev.dev,
                    dev.func,
                    dev.vendor_id,
                    dev.device_id,
                    dev.description()
                );
            }
        }
        if let Some(dev) = chime.pci {
            let _ = writeln!(
                out,
                "PCI:    [{:02X}:{:02X}.{:X}] {:04X}:{:04X} ({})",
                dev.bus,
                dev.dev,
                dev.func,
                dev.vendor_id,
                dev.device_id,
                dev.description()
            );
            if dev.is_known_macbook() {
                let _ = writeln!(out, "MacBook-Treffer: ja (A1278/A1425/A1502)");
            }
        } else {
            let _ = writeln!(out, "PCI:    nicht gefunden");
        }
        if let Some(cad) = chime.codec_addr {
            let _ = writeln!(
                out,
                "Codec:  #{} {:04X}:{:04X} ({})",
                cad,
                (chime.codec_vendor_id >> 16) & 0xFFFF,
                chime.codec_vendor_id & 0xFFFF,
                codec_description(chime.codec_vendor_id)
            );
            let _ = writeln!(
                out,
                "Strategie: {} | SSID={:04X}:{:04X} | CGCTL=0x{:X}->0x{:X} DEVC(cap 0x{:X})=0x{:X}->0x{:X} GPIO=0x{:X} LPIB_2ms={}",
                chime.strategy_name,
                (chime.codec_subsystem_id >> 16) & 0xFFFF,
                chime.codec_subsystem_id & 0xFFFF,
                chime.dbg_cgctl_before,
                chime.dbg_cgctl,
                chime.dbg_pcie_cap,
                chime.dbg_devc_before,
                chime.dbg_devc,
                chime.dbg_gpio_data,
                chime.initial_lpib_2ms
            );
            let _ = writeln!(
                out,
                "DMA:    pci_io={} (found={} ok={} alloc=0x{:X} map=0x{:X}) CTRL=0x{:X} PCM=0x{:X} SD_CTL=0x{:X} SD_STS=0x{:X} STS_preIC=0x{:X}",
                if chime.dma_pci_io { "ja" } else { "nein" },
                if pci_io_diag.0 { "ja" } else { "nein" },
                pci_io_diag.3,
                pci_io_diag.1,
                pci_io_diag.2,
                chime.ctrl_dma_addr,
                chime.pcm_dma_addr,
                chime.dbg_sd_ctl,
                chime.dbg_sd_sts,
                chime.dbg_sts_before_ic
            );
            let _ = writeln!(
                out,
                "Routing: AFG={} DAC={} Pin={} STATESTS=0x{:X}{}",
                chime.afg_nid,
                chime.dac_count,
                chime.pin_count,
                chime.statests,
                if chime.used_immediate {
                    " (via IC)"
                } else {
                    ""
                }
            );
        }
        if chime.pci.is_some()
            && (chime.dac_count == 0 || chime.codec_vendor_id == 0 || chime.used_immediate)
        {
            let bar0 = chime.pci.map(|d| d.bar0).unwrap_or(0);
            let _ = writeln!(
                out,
                "HDA-Dbg: BAR0=0x{:X} CMD=0x{:X} PM=0x{:X} GCTL=0x{:X}",
                bar0, chime.dbg_pci_cmd, chime.dbg_pmcsr, chime.dbg_gctl
            );
            let _ = writeln!(
                out,
                "CORB/RIRB: RP=0x{:X} WP=0x{:X} RWP=0x{:X} CTL=0x{:X}/0x{:X} SZ=0x{:X}/0x{:X} STS=0x{:X} IC=0x{:X}",
                chime.dbg_corb_rp,
                chime.dbg_corb_wp,
                chime.dbg_rirb_wp,
                chime.dbg_corbctl,
                chime.dbg_rirbctl,
                chime.dbg_corbsize,
                chime.dbg_rirbsize,
                chime.dbg_sts,
                chime.dbg_ic_vid
            );
        }
        let _ = write!(out, "Chime:  ");
        let _ = match chime.status {
            AudioStatus::ControllerNotFound => writeln!(out, "uebersprungen (kein HDA)"),
            AudioStatus::InvalidBar => writeln!(out, "Fehler (ungueltige BAR0)"),
            AudioStatus::DmaAllocFailed => writeln!(out, "Fehler (DMA-Allokation)"),
            AudioStatus::ResetFailed => writeln!(out, "Fehler (Controller-Reset)"),
            AudioStatus::NoCodecFound => writeln!(out, "Fehler (kein Codec in STATESTS)"),
            AudioStatus::CorbRirbFailed => writeln!(out, "Fehler (CORB/RIRB-Init)"),
            AudioStatus::NoOutputStream => writeln!(out, "Fehler (kein Output-Stream)"),
            AudioStatus::NoDacConfigured => writeln!(out, "Fehler (kein analoger DAC)"),
            AudioStatus::StreamResetFailed => writeln!(out, "Fehler (Stream-Reset)"),
            AudioStatus::Streaming {
                init_us,
                first_block_us,
            } => writeln!(
                out,
                "D.T. Ring-DMA 4x500ms aktiv (Init {} us, Block0 {} us / 500 ms Audio)",
                init_us, first_block_us
            ),
        };
    }

    // Boot-Log auf dem gebooteten FAT32-Volume ablegen.
    let log_status = unsafe {
        write_boot_log(
            image_handle,
            st.boot_services,
            log_name_utf16.as_ptr(),
            boot_log.as_bytes(),
        )
    };
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }

    // Letzte Chance auf `Esc` direkt vor dem Wechsel in den Grafikmodus.
    if !console_mode && unsafe { poll_esc_pressed(st.con_in) } {
        console_mode = true;
        if let Some(ref mut con) = maybe_console {
            con.reset(false);
            con.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
            con.clear();
            con.enable_cursor(true);
            let _ = con.write_str(boot_log.as_str());
        }
    }

    if console_mode {
        if let Some(ref mut con) = maybe_console {
            let _ = write!(con, "Boot-Log: {} -> ", log_name.as_str());
            let _ = match log_status {
                BootLogStatus::Written => writeln!(con, "gespeichert (OK)"),
                BootLogStatus::LoadedImageFailed(c) => writeln!(con, "LoadedImage Err 0x{:X}", c),
                BootLogStatus::FileSystemFailed(c) => writeln!(con, "SimpleFS Err 0x{:X}", c),
                BootLogStatus::OpenVolumeFailed(c) => writeln!(con, "OpenVolume Err 0x{:X}", c),
                BootLogStatus::OpenFileFailed(c) => writeln!(con, "OpenFile Err 0x{:X}", c),
                BootLogStatus::WriteFailed(c) => writeln!(con, "Write Err 0x{:X}", c),
                BootLogStatus::Unavailable => writeln!(con, "n/v"),
            };
            con.set_attribute(color::attribute(color::WHITE, color::BG_BLACK));
            let _ = writeln!(
                con,
                "Konsolen-Bootmodus aktiv (Esc beim Start erkannt oder kein GOP)."
            );
            con.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
        }
        halt_with_audio(bg_audio);
    }

    // Grafischer Default-Bootvorgang: Cursor sofort abschalten und Layered-Bootscreen starten.
    if let Some(ref mut con) = maybe_console {
        con.enable_cursor(false);
    }

    if let Some(fb) = gop {
        let result = unsafe {
            run_gop_bootscreen(
                image_handle,
                st,
                fb,
                expected_duration_ms,
                tsc_hz,
                &mut bg_audio,
                &log_name_utf16,
                &mut boot_log,
            )
        };
        if result.is_none() {
            let _ = unsafe { ensure_text_console(st.boot_services) };
            if let Some(ref mut con) = maybe_console {
                con.enable_cursor(true);
                let _ = con.write_str(boot_log.as_str());
                let _ = writeln!(con, "Fehler: Backbuffer-Allokation fehlgeschlagen.");
            }
        }
    }

    halt_with_audio(bg_audio)
}

fn halt_with_audio(mut bg_audio: Option<BackgroundAudio>) -> ! {
    loop {
        if let Some(ref mut player) = bg_audio {
            player.pump();
        }
        core::hint::spin_loop();
    }
}

fn halt_forever() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    halt_forever()
}
