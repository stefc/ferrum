//! Bare-Metal-Einstiegspunkt für die modellspezifischen FerrumOS-Kernel (`ELF64`).
//!
//! Je nach Cargo-Feature wird ausschließlich die zum MacBook-Modell passende
//! Audio-HAL-Strategie einkompiliert:
//! - `target-a1278`: Intel HDA (`CS4206`/`CS4207` + QEMU `ICH9`/`ICH6`)
//! - `target-a1425`: Intel HDA (`CS4206`/`CS4207`)
//! - `target-a1502`: Cirrus Logic (`CS4208` + LP-PCH-Quirks)

#![no_std]
#![no_main]

mod arch;
mod panic;
mod platform;

use core::ffi::c_void;
use core::fmt::Write;
use core::panic::PanicInfo;

#[cfg(any(
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::audio_dt::Song;
use ferrum_common::{
    BootInfo, BootMode, HalPlatform, HardwareTarget, FERRUM_BOOT_DURATION_VAR_UTF16,
    FERRUM_BOOT_RATIO_VAR_UTF16, FERRUM_NVRAM_GUID_RAW,
};
use ferrum_hal::video::splash::BootScreenRenderer;
use platform::{read_tsc, serial_write_byte, serial_write_str, KernelHalPlatform};

#[cfg(any(
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::audio::AudioOutput;
#[cfg(any(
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
    } else {
        "generic"
    }
}

/// Geplante Kernel-Bootstufen (7.–15.) mit realistischen Zeitschätzungen (ms).
const KERNEL_STAGES: [(&str, &str, u64); 9] = [
    (
        "7. CPU protection & exceptions (arch, M3)",
        "Loading GDT, TSS (IST1) and IDT handlers...",
        800,
    ),
    (
        "8. Memory management (mm, M4)",
        "Building frame allocator, paging and heap...",
        1_200,
    ),
    (
        "9. ACPI, interrupts & timer (arch, M5)",
        "Parsing MADT/FADT, starting APIC and timer...",
        1_000,
    ),
    (
        "10. PCI & USB foundation (drivers, M6)",
        "Enumerating PCI devices and EHCI controllers...",
        1_400,
    ),
    (
        "11. Input & keyboard (drivers, M7)",
        "Probing internal USB hubs and HID keyboard...",
        1_100,
    ),
    (
        "12. Storage & GPT (drivers/fs, M8)",
        "Initializing AHCI/SATA and reading GPT...",
        1_500,
    ),
    (
        "13. Filesystem (fs, M9)",
        "Mounting FAT32 volume for fonts and audio...",
        1_000,
    ),
    (
        "14. Audio & boot sound (audio, M10-M11)",
        "HDA ring-DMA active, WAV stream ready...",
        900,
    ),
    (
        "15. Terminal & shell (terminal/shell, M12-M14)",
        "Preparing font rasterizer, VTE and shell...",
        1_200,
    ),
];

/// Dauer der sanften Ausblend-Transition nach Stufe 15 (ms).
const FADE_OUT_DURATION_MS: u64 = 1_500;

/// UEFI-GUID-Layout passend zu `EFI_RUNTIME_SERVICES::SetVariable`.
#[repr(C)]
struct EfiGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

/// Speichert die gemessene Gesamtbootdauer (`u64` ms) und die Bootloader-Quote
/// (`f32`, `0.02..=0.95`) in den NVRAM-Variablen `"ferrum_boot_duration"` und
/// `"ferrum_boot_ratio"` über `EFI_RUNTIME_SERVICES::SetVariable`.
unsafe fn save_boot_metrics_nvram(
    set_variable_addr: u64,
    duration_ms: u64,
    boot_ratio: f32,
) -> Option<(usize, usize)> {
    if set_variable_addr == 0 {
        return None;
    }
    type SetVariableFn =
        extern "efiapi" fn(*const u16, *const EfiGuid, u32, usize, *const c_void) -> usize;
    let set_var: SetVariableFn = unsafe { core::mem::transmute(set_variable_addr as usize) };
    let guid = EfiGuid {
        data1: FERRUM_NVRAM_GUID_RAW.0,
        data2: FERRUM_NVRAM_GUID_RAW.1,
        data3: FERRUM_NVRAM_GUID_RAW.2,
        data4: FERRUM_NVRAM_GUID_RAW.3,
    };
    let clamped_ms = duration_ms.clamp(500, 600_000);
    let clamped_ratio = if boot_ratio.is_finite() {
        boot_ratio.clamp(0.02, 0.95)
    } else {
        ferrum_common::DEFAULT_BOOT_RATIO
    };
    // EFI_VARIABLE_NON_VOLATILE | BOOTSERVICE_ACCESS | RUNTIME_ACCESS
    const ATTRS: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;
    let st_dur = set_var(
        FERRUM_BOOT_DURATION_VAR_UTF16.as_ptr(),
        &guid,
        ATTRS,
        core::mem::size_of::<u64>(),
        (&clamped_ms as *const u64) as *const c_void,
    );
    let st_ratio = set_var(
        FERRUM_BOOT_RATIO_VAR_UTF16.as_ptr(),
        &guid,
        ATTRS,
        core::mem::size_of::<f32>(),
        (&clamped_ratio as *const f32) as *const c_void,
    );
    Some((st_dur, st_ratio))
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

/// Zentraler ELF64-Einstiegspunkt nach `ExitBootServices()`.
///
/// # Safety
/// Darf nur vom Bootloader mit einem gültigen, dauerhaft gemappten `BootInfo`-Zeiger
/// aufgerufen werden.
#[no_mangle]
#[link_section = ".text.entry"]
pub unsafe extern "sysv64" fn kernel_entry(boot_info_ptr: *const BootInfo) -> ! {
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

    // BootInfo ist geprüft: Crash-Kontext registrieren und GDT/TSS(IST1)/IDT aktivieren.
    unsafe {
        panic::register_context(boot_info);
        arch::init_protection(panic::handle_exception);
    }
    serial_write_str("[KERNEL] GDT/TSS(IST1)/IDT aktiv\n");

    // Option-A-Fault-Tests (F8 -> #BP blau, F9 -> panic! gelb, Del/Backspace -> #PF/#GP lila).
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

    // Audio- und Grafik-Handoff starten unmittelbar danach.

    serial_write_str(" FerrumOS Kernel aktiv: ");
    serial_write_str(kernel_profile_name());
    serial_write_str(" (target=");
    serial_write_str(target_name(boot_info.target));
    serial_write_str(")\n");

    let tsc_hz = if boot_info.anim.tsc_hz != 0 {
        boot_info.anim.tsc_hz
    } else {
        boot_info.audio.tsc_hz
    };
    let mut plat = KernelHalPlatform::new(tsc_hz);

    // Laufenden Audio-Ring-DMA-Stream samt `Song`-Instanz nahtlos übernehmen.
    #[cfg(any(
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

    // Gemeinsamen Bootscreen-Renderer aus `BootAnimState` rekonstruieren.
    let mut anim_state = boot_info.anim;
    let handoff_tsc = read_tsc();
    let expected_ms = anim_state.expected_duration_ms.max(1);
    let handoff_elapsed_ms = anim_state.elapsed_ms(handoff_tsc).unwrap_or(0);

    let mut renderer = if boot_info.has_framebuffer {
        unsafe {
            BootScreenRenderer::from_shared_state(
                &anim_state,
                &boot_info.framebuffer,
                concat!("v", env!("CARGO_PKG_VERSION")),
            )
        }
    } else {
        None
    };

    if renderer.is_some() {
        serial_write_str("[KERNEL] Grafik-Handoff aktiv (BootScreenRenderer)\n");
    }

    let fb_ptr = boot_info.framebuffer.base as *mut u32;
    let stride = boot_info.framebuffer.stride;
    let mut status_buf = StackBuf::<80>::new();
    let mut fallback_ms: u64 = 0;

    // Zeitbasis für die Kernel-Bootstufen 7.–15. und die anschließende Ausblend-Transition.
    let mut total_stage_ms: u64 = 0;
    for &(_, _, dur_ms) in &KERNEL_STAGES {
        total_stage_ms = total_stage_ms.saturating_add(dur_ms);
    }
    let stage_start_tsc = handoff_tsc;
    let mut last_stage_logged: usize = 0;
    let mut saved_boot_duration = false;
    let mut logged_fade_start = false;
    let mut logged_ambient_start = false;
    // Trackt das Song-Ende, damit der Boot-Sound im Kernel nur genau einmal durchläuft.
    #[cfg(any(
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut prev_song_pos: usize = audio_ctx
        .as_ref()
        .map(|&(_, s)| unsafe { (*s).position() })
        .unwrap_or(0);
    #[cfg(any(
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut song_drain_left_ms: Option<u64> = None;

    // Hauptschleife: Audio-DMA weiterfüttern, Bootstufen 7.–15. durchlaufen,
    // Vordergrund sanft ausblenden und Funken/Swirls im Hintergrund weiterlaufen lassen.
    loop {
        #[cfg(any(
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        let mut stop_audio_now = false;
        #[cfg(any(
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
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        if stop_audio_now {
            audio_ctx = None;
        }

        let now_tsc = read_tsc();
        let stage_elapsed_ms = if tsc_hz > 0 {
            let ticks = now_tsc.wrapping_sub(stage_start_tsc);
            ((ticks as u128).saturating_mul(1_000) / tsc_hz as u128) as u64
        } else {
            fallback_ms
        };

        if let Some(ref mut r) = renderer {
            if stage_elapsed_ms < total_stage_ms {
                // Phase A: Bootstufen 7.–15. nacheinander mit realistischer Wartezeit anzeigen.
                let mut acc: u64 = 0;
                let mut idx = KERNEL_STAGES.len() - 1;
                for (i, &(_, _, dur_ms)) in KERNEL_STAGES.iter().enumerate() {
                    if stage_elapsed_ms < acc.saturating_add(dur_ms) {
                        idx = i;
                        break;
                    }
                    acc = acc.saturating_add(dur_ms);
                }
                let (header, detail, _) = KERNEL_STAGES[idx];
                if idx + 1 > last_stage_logged {
                    last_stage_logged = idx + 1;
                    serial_write_str("[STAGE] ");
                    serial_write_str(header);
                    serial_write_str("\n");
                }
                // Realistischer Gesamtfortschritt gegen die im NVRAM gespeicherte Bootdauer.
                let total_elapsed_ms = anim_state
                    .elapsed_ms(now_tsc)
                    .unwrap_or(handoff_elapsed_ms.saturating_add(stage_elapsed_ms));
                anim_state.progress =
                    (total_elapsed_ms as f32 / expected_ms as f32).clamp(0.0, 1.0);

                status_buf.clear();
                #[cfg(any(
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))]
                if let Some((ref audio_out, _)) = audio_ctx {
                    let _ = write!(
                        status_buf,
                        "{} | ctl=0x{:X} rf={}",
                        detail,
                        audio_out.sd_ctl(),
                        audio_out.refills()
                    );
                } else {
                    let _ = write!(status_buf, "{}", detail);
                }
                #[cfg(not(any(
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                )))]
                {
                    let _ = write!(status_buf, "{}", detail);
                }

                // SAFETY: Framebuffer wurde vom Bootloader validiert.
                unsafe {
                    r.tick(
                        fb_ptr,
                        stride,
                        &mut anim_state,
                        now_tsc,
                        header,
                        status_buf.as_str(),
                    );
                }
            } else if stage_elapsed_ms < total_stage_ms.saturating_add(FADE_OUT_DURATION_MS) {
                // Phase B: Sanftes Ausblenden von Text, FerrumOS, Ladebalken und zentralem Logo.
                if !saved_boot_duration {
                    saved_boot_duration = true;
                    let total_boot_ms = anim_state
                        .elapsed_ms(now_tsc)
                        .unwrap_or(handoff_elapsed_ms.saturating_add(total_stage_ms));
                    let boot_ratio =
                        (handoff_elapsed_ms as f32 / total_boot_ms.max(1) as f32).clamp(0.02, 0.95);
                    let ratio_pct = (boot_ratio * 100.0 + 0.5) as u32;
                    let mut nv_msg = StackBuf::<96>::new();
                    match unsafe {
                        save_boot_metrics_nvram(
                            boot_info.set_variable_addr,
                            total_boot_ms,
                            boot_ratio,
                        )
                    } {
                        Some((0, 0)) => {
                            let _ = writeln!(
                                nv_msg,
                                "[NVRAM] duration={} ms ratio={}% gespeichert",
                                total_boot_ms, ratio_pct
                            );
                        }
                        Some((e1, e2)) => {
                            let _ = writeln!(
                                nv_msg,
                                "[NVRAM] duration={} ms ratio={}% status=(0x{:X}, 0x{:X})",
                                total_boot_ms, ratio_pct, e1, e2
                            );
                        }
                        None => {
                            let _ = writeln!(
                                nv_msg,
                                "[NVRAM] set_variable n/v (duration={} ms ratio={}%)",
                                total_boot_ms, ratio_pct
                            );
                        }
                    }
                    serial_write_str(nv_msg.as_str());
                }
                if !logged_fade_start {
                    logged_fade_start = true;
                    serial_write_str(
                        "[KERNEL] Alle Stufen abgeschlossen – blende Vordergrund aus\n",
                    );
                }
                let fade_ms = stage_elapsed_ms - total_stage_ms;
                let rem = 1.0 - (fade_ms as f32 / FADE_OUT_DURATION_MS.max(1) as f32);
                // Sanfter Smoothstep-Abfall (`255 -> 0`).
                let eased = (rem * rem * (3.0 - 2.0 * rem)).clamp(0.0, 1.0);
                let fg_alpha = (eased * 255.0) as u8;
                let (last_h, last_d, _) = KERNEL_STAGES[KERNEL_STAGES.len() - 1];
                unsafe {
                    r.tick_fade_out(
                        fb_ptr,
                        stride,
                        &mut anim_state,
                        now_tsc,
                        fg_alpha,
                        last_h,
                        last_d,
                    );
                }
            } else {
                // Phase C: Nur noch Funken und Swirls laufen im Hintergrund weiter.
                if !logged_ambient_start {
                    logged_ambient_start = true;
                    serial_write_str("[KERNEL] Hintergrund-Animation aktiv (Funken & Swirls)\n");
                }
                unsafe { r.tick_background_only(fb_ptr, stride, &mut anim_state, now_tsc) };
            }
        }

        plat.stall_us(16_000);
        fallback_ms = fallback_ms.saturating_add(16);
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
