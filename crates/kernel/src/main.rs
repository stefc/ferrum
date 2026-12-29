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
mod drivers;
mod fs;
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
mod hud;
#[cfg_attr(
    all(target_arch = "x86_64", target_os = "none"),
    allow(dead_code, unused_imports)
)]
mod input;
#[allow(dead_code)]
mod ipc;
mod media_worker;
mod mm;
mod panic;
mod platform;
#[allow(dead_code)]
mod proc;
mod runtime;
#[cfg_attr(all(target_arch = "x86_64", target_os = "none"), allow(dead_code))]
mod sched;
mod services;
mod shell;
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
use ferrum_common::{BootAnimState, BootInfo, BootMode};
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
use ferrum_hal::framebuf::{reconstruct_splash_buffers_with_offset, LinearFramebuffer};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::gpu::probe_display_adapter;
use ferrum_hal::nvram::compute_boot_progress;

use platform::{read_tsc, serial_write_byte, serial_write_str, KernelHalPlatform};
use runtime::{
    alloc_kernel_runtime_state, kernel_profile_name, log_acpi_and_irq_init, log_mm_init_report,
    log_rtc_nvram_and_mtrr, target_name, KernelRuntimeState, StackBuf, TTY_SERVER,
};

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

/// Gebündelte Timing-Basis für frühe Bootstep-Fortschrittsmeldungen.
#[derive(Clone, Copy)]
struct StepTiming {
    tsc_hz: u64,
    handoff_tsc: u64,
    handoff_elapsed_ms: u64,
    splash_target_ms: u64,
}

/// Meldet einen echten Bootstep auf COM1 und aktualisiert den Splash-Fortschrittsbalken.
#[inline(never)]
fn report_boot_step(
    header: &str,
    detail: &str,
    frac: f32,
    timing: StepTiming,
    anim_state: &mut BootAnimState,
    renderer: &mut Option<BootScreenRenderer>,
    fb_sink: &mut Option<LinearFramebuffer>,
) {
    let now = read_tsc();
    let step_ms = if timing.tsc_hz > 0 {
        ((now.wrapping_sub(timing.handoff_tsc) as u128).saturating_mul(1_000)
            / timing.tsc_hz as u128) as u64
    } else {
        0
    };
    let mut line = StackBuf::<160>::new();
    let _ = writeln!(line, "[STAGE] {} ({} ms)", header, step_ms);
    serial_write_str(line.as_str());
    if let (Some(ref mut ren), Some(ref mut sink)) = (renderer, fb_sink.as_mut()) {
        let total_ms = anim_state
            .elapsed_ms(now)
            .unwrap_or(timing.handoff_elapsed_ms.saturating_add(step_ms));
        let est = compute_boot_progress(total_ms, timing.splash_target_ms);
        let target = est.max(frac.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        anim_state.progress = anim_state.progress.max(target).clamp(0.0, 1.0);
        ren.tick(*sink, anim_state, now, header, detail);
    }
}

/// Führt optionale Boot-Fault-Tests (`F8` `#BP`, `F9` `panic!`, `Del` `#GP`) aus.
#[cold]
#[inline(never)]
fn maybe_run_fault_test(mode: BootMode) {
    match mode {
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
}

/// Rekonstruiert den `BootScreenRenderer` nach `mm::init()` direkt auf dem Heap.
#[inline(never)]
fn build_renderer_boxed(
    boot_info: &BootInfo,
    anim_state: &BootAnimState,
) -> Option<alloc::boxed::Box<BootScreenRenderer<'static>>> {
    if !boot_info.has_framebuffer || !anim_state.active {
        return None;
    }
    let bufs = unsafe {
        reconstruct_splash_buffers_with_offset(
            anim_state,
            &boot_info.framebuffer,
            mm::phys_offset(),
        )
    }?;
    let r = BootScreenRenderer::from_handoff_slices(
        bufs.backbuffer,
        bufs.scratch,
        bufs.logo_gear,
        bufs.logo_crab,
        &boot_info.framebuffer,
        ferrum_common::FERRUM_VERSION_LABEL,
    )?;
    Some(alloc::boxed::Box::new(r))
}

/// Übernimmt den laufenden Audio-Ring-DMA-Stream samt `Song`-Instanz vom Bootloader.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
fn resume_audio_handoff(
    boot_info: &BootInfo,
    plat: &mut KernelHalPlatform,
) -> Option<(AudioOutput, *mut Song)> {
    let now_tsc = read_tsc();
    let mut handoff = boot_info.audio;
    if handoff.sd_base != 0 {
        handoff.sd_base = mm::phys_to_virt(handoff.sd_base) as u64;
    }
    if handoff.pcm_phys != 0 {
        handoff.pcm_phys = mm::phys_to_virt(handoff.pcm_phys) as u64;
    }
    let song_ptr = if boot_info.audio.song_addr != 0 {
        mm::phys_to_virt(boot_info.audio.song_addr) as *mut Song
    } else {
        core::ptr::null_mut()
    };
    let out = AudioOutput::resume_from_handoff(&handoff, now_tsc)?;
    if song_ptr.is_null() {
        return None;
    }
    let mut pci = X86PortPciBus;
    if out.ensure_pci_mmio_ready(&mut pci, plat) {
        serial_write_str("[KERNEL] Audio PCI/MMIO/SD_CTL.RUN reaktiviert!\n");
    }
    serial_write_str("[KERNEL] Audio-Handoff aktiv (Ring-DMA + Song uebernommen)\n");
    Some((out, song_ptr))
}

/// Ergebnis der Vor-Heap-Bootsteps (`6..7`), kompakt für die Übergabe an M5.
struct PreMmResult {
    anim_state: BootAnimState,
    fb_pat_wc_active: bool,
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    gpu_probe_early: ferrum_hal::gpu::GpuProbeInfo,
}

/// Protokolliert die beim Boot aktivierten CPUID-/CR4-Sicherheits-Features (eigenes Stack-Frame).
#[inline(never)]
fn log_cpu_security_caps(
    cpu_caps: &arch::cpu_caps::CpuSecurityCaps,
    tty_srv: &mut tty::TtySessionServer,
) {
    let mut cmsg = StackBuf::<160>::new();
    let _ = writeln!(
        cmsg,
        "[CPU] security: PCID={} INVPCID={} SMEP={} SMAP={} XSAVE={}B tlb={} SYSCALL=on",
        if arch::cpu_caps::pcide_enabled() {
            "on"
        } else {
            "off"
        },
        if cpu_caps.has_invpcid { "yes" } else { "no" },
        if arch::cpu_caps::smep_enabled() {
            "on"
        } else {
            "off"
        },
        if arch::cpu_caps::smap_enabled() {
            "on"
        } else {
            "off"
        },
        cpu_caps.xsave_area_bytes,
        cpu_caps.tlb_strategy().as_str(),
    );
    serial_write_str(cmsg.as_str());
    tty_srv.push_log_str(cmsg.as_str());
}

/// Führt Bootsteps 6..7 (CPU-Schutz, GDT/TSS/IDT, `mm::init()`) aus, solange noch kein Heap existiert.
#[inline(never)]
fn run_pre_mm_steps(
    boot_info: &BootInfo,
    timing: StepTiming,
    fb_sink: &mut Option<LinearFramebuffer>,
    tty_srv: &mut tty::TtySessionServer,
) -> PreMmResult {
    let mut anim_state = boot_info.anim;
    let mut early_renderer = if boot_info.has_framebuffer && anim_state.active {
        unsafe {
            reconstruct_splash_buffers_with_offset(
                &anim_state,
                &boot_info.framebuffer,
                mm::phys_offset(),
            )
        }
        .and_then(|bufs| {
            BootScreenRenderer::from_handoff_slices(
                bufs.backbuffer,
                bufs.scratch,
                bufs.logo_gear,
                bufs.logo_crab,
                &boot_info.framebuffer,
                ferrum_common::FERRUM_VERSION_LABEL,
            )
        })
    } else {
        None
    };

    // ---- Bootstep 6 (M3): CPU-Schutz, GDT/TSS(IST1)/IDT ----
    report_boot_step(
        "6. CPU protection & exception gates (M3)",
        "Loading GDT, TSS (IST1) and IDT handlers...",
        0.35,
        timing,
        &mut anim_state,
        &mut early_renderer,
        fb_sink,
    );
    unsafe {
        panic::register_context(boot_info);
        arch::init_protection(panic::handle_exception);
        mm::stack_probe::init_bsp_stack_sentinel();
        mm::stack_probe::init_ist1_stack_sentinel();
    }
    services::BOOT_STAGE_TIMELINE
        .lock()
        .record(services::BootStage::Protection, read_tsc());
    serial_write_str("[KERNEL] GDT/TSS(IST1)/IDT aktiv (16-KiB-Stack + Guard + Sentinel)\n");

    // ---- Bootstep 7 (M4): Buddy, 4-Level-Paging (PAT-WC) & SLUB-Heap ----
    report_boot_step(
        "7. Memory, PAT-WC paging & SLUB heap (M4)",
        "Building zoned buddy, CR3/PAT-WC and SLUB...",
        0.55,
        timing,
        &mut anim_state,
        &mut early_renderer,
        fb_sink,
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

    let mm_report = unsafe { mm::init(boot_info, timing.tsc_hz, gpu_bar0_early) };
    let cpu_caps = unsafe { arch::cpu_caps::init_bsp() };
    services::BOOT_STAGE_TIMELINE
        .lock()
        .record(services::BootStage::MemoryPatWc, read_tsc());
    log_mm_init_report(&mm_report, tty_srv);
    log_cpu_security_caps(&cpu_caps, tty_srv);

    // Eigene Zwischenstufe vor ACPI/APIC/AP1-Bring-up, damit Hardware-Stalls ohne `COM1`
    // eindeutig zwischen `mm::init()` (7) und `ACPI/APIC/SMP` (7b) unterscheidbar sind.
    report_boot_step(
        "7b. ACPI, APIC/SMP & runtime state (M5/M10)",
        "Starting APIC timer, AP1 core & runtime heap...",
        0.66,
        timing,
        &mut anim_state,
        &mut early_renderer,
        fb_sink,
    );

    PreMmResult {
        anim_state,
        fb_pat_wc_active: mm_report.kpi.paging.fb_pat_wc_active,
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        gpu_probe_early,
    }
}

/// Protokolliert den SMP-/SMT-Bring-up-Status in einem eigenen Stack-Frame.
#[inline(never)]
fn log_smp_status(ap1_online: bool, online_cpus: u32) {
    if ap1_online {
        let topo = arch::topology::topology();
        let mut smsg = StackBuf::<160>::new();
        let _ = writeln!(
            smsg,
            "[SMP] AP1 online – online_cpus={}/{} (cores={} smt={} leaf0b={}) paralleles GLYPH_ATLAS-Prebake gestartet",
            online_cpus,
            topo.logical_count,
            topo.phys_core_count,
            u8::from(topo.smt_enabled),
            u8::from(topo.used_leaf_0b),
        );
        serial_write_str(smsg.as_str());
    } else {
        serial_write_str("[SMP] Single-Core-Modus (AP1 nicht verfuegbar)\n");
    }
}

/// Protokolliert den Stufe-A-BootCode-Reclaim in einem eigenen Stack-Frame (`[TD-33]`).
#[inline(never)]
fn log_stage_a_boot_code_reclaim(reclaimed_code_pages: u64, tty_srv: &mut tty::TtySessionServer) {
    let mut rmsg = StackBuf::<128>::new();
    let _ = writeln!(
        rmsg,
        "[MM] stage-a boot_code reclaim: +{} pg (+{} KiB from EfiLoaderCode; BootServicesCode reserved)",
        reclaimed_code_pages,
        reclaimed_code_pages.saturating_mul(4)
    );
    serial_write_str(rmsg.as_str());
    tty_srv.push_log_str(rmsg.as_str());
}

/// Protokolliert den Intel-`VT-d`-Initialisierungsstatus in einem eigenen Stack-Frame (`Phase 3`).
#[inline(never)]
fn log_vtd_init_status(vtd: &mm::vtd::VtdSummary, tty_srv: &mut tty::TtySessionServer) {
    let mut vmsg = StackBuf::<160>::new();
    match vtd.mode {
        mm::vtd::VtdMode::ActiveDomains => {
            let _ = writeln!(
                vmsg,
                "[VTD] active drhd=0x{:X} ver=0x{:X} gsts=0x{:08X} sl={}L coherent={} cm={} rmrr={}",
                vtd.drhd_phys,
                vtd.version,
                vtd.gsts,
                vtd.levels,
                u8::from(vtd.coherent),
                u8::from(vtd.caching_mode),
                vtd.rmrr_count,
            );
        }
        mm::vtd::VtdMode::BypassDirectDma32 => {
            let _ = writeln!(
                vmsg,
                "[VTD] mode=bypass (no DMAR table, ZoneDma32 direct DMA)"
            );
        }
    }
    serial_write_str(vmsg.as_str());
    tty_srv.push_log_str(vmsg.as_str());
}

/// Legt `AcpiInfo` direkt auf dem Heap ab, um das Stack-Frame von `init_acpi_and_runtime`
/// deutlich unter `1.400 B` zu halten (`[TD-33]`).
#[inline(never)]
fn init_acpi_boxed(rsdp_addr: u64) -> alloc::boxed::Box<arch::acpi::AcpiInfo> {
    let raw = unsafe {
        alloc::alloc::alloc_zeroed(core::alloc::Layout::new::<arch::acpi::AcpiInfo>())
            as *mut arch::acpi::AcpiInfo
    };
    assert!(!raw.is_null(), "OOM allocating AcpiInfo");
    let mut boxed = unsafe { alloc::boxed::Box::from_raw(raw) };
    arch::acpi::init_into(rsdp_addr, &mut boxed);
    boxed
}

/// Führt nach `mm::init()` die ACPI-/APIC-/Timer-Initialisierung und die Heap-Allokation
/// von `KernelRuntimeState` in einem eigenen, schlanken Stack-Frame aus (`<= 1.400 B`).
#[inline(never)]
fn init_acpi_and_runtime(
    boot_info: &BootInfo,
    pre: PreMmResult,
    tsc_hz: u64,
    handoff_elapsed_ms: u64,
    tty_srv: &mut tty::TtySessionServer,
) -> alloc::boxed::Box<KernelRuntimeState> {
    // ---- M5: ACPI-Parser, ACPI-Reclaim, Stufe-A BootCode-Reclaim, PIC/APIC/I/O-APIC & 1000-Hz-Timer ----
    let acpi_info_box = init_acpi_boxed(boot_info.rsdp_addr);
    let reclaimed_acpi_pages = mm::reclaim_acpi_memory(boot_info);
    let reclaimed_code_pages = mm::reclaim_boot_code_memory(boot_info);
    log_stage_a_boot_code_reclaim(reclaimed_code_pages, tty_srv);
    let irq_init = unsafe { arch::init_interrupts_and_timer(&acpi_info_box, tsc_hz) };
    let irq_start_tsc = read_tsc();
    let boot_irq_offset_ms = boot_info
        .anim
        .elapsed_ms(irq_start_tsc)
        .unwrap_or(handoff_elapsed_ms);
    unsafe { arch::enable_interrupts() };
    services::BOOT_STAGE_TIMELINE
        .lock()
        .record(services::BootStage::AcpiIrq, read_tsc());
    if irq_init.ap1_online {
        let scale = if boot_info.framebuffer.height >= 1200 {
            2.0f32
        } else {
            1.0f32
        };
        media_worker::MEDIA_CHANNEL.request_atlas_prebake(scale);
    }
    log_smp_status(irq_init.ap1_online, irq_init.online_cpus);
    let irq_if_flag = if arch::interrupts_enabled() { 1 } else { 0 };
    proc::init();
    log_acpi_and_irq_init(
        &acpi_info_box,
        reclaimed_acpi_pages,
        &irq_init,
        irq_if_flag,
        tty_srv,
    );
    let vtd_summary = mm::vtd::init(&acpi_info_box);
    log_vtd_init_status(&vtd_summary, tty_srv);
    let _boot_mods = proc::supervisor::ingest_boot_modules(boot_info);
    drop(acpi_info_box);

    let serial_client = tty::SerialTtyClient::probe();
    let mut rt = alloc_kernel_runtime_state(
        boot_info,
        pre.anim_state,
        tsc_hz,
        handoff_elapsed_ms,
        reclaimed_acpi_pages,
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        pre.gpu_probe_early,
        tty_srv,
    );
    rt.irq_start_tsc = irq_start_tsc;
    rt.boot_irq_offset_ms = boot_irq_offset_ms;
    rt.serial_present = serial_client.present;
    ipc::init(boot_info.anim.boot_start_tsc, tsc_hz, rt.rtc_now);
    rt.fb_is_wc = log_rtc_nvram_and_mtrr(
        serial_client.present,
        rt.rtc_now,
        &rt.geo_info,
        boot_info,
        pre.fb_pat_wc_active,
        tty_srv,
    );
    rt
}

/// Führt Bootsteps 6..7 und M5 sequenziell mit getrennten Stack-Frames aus.
#[inline(never)]
fn run_early_boot(
    boot_info: &BootInfo,
    timing: StepTiming,
    fb_sink: &mut Option<LinearFramebuffer>,
    tty_srv: &mut tty::TtySessionServer,
) -> alloc::boxed::Box<KernelRuntimeState> {
    let pre = run_pre_mm_steps(boot_info, timing, fb_sink, tty_srv);
    init_acpi_and_runtime(
        boot_info,
        pre,
        timing.tsc_hz,
        timing.handoff_elapsed_ms,
        tty_srv,
    )
}

/// Meldet einen Bootstep über den bereits heap-allozierten `BootScreenRenderer`.
#[inline(never)]
fn report_boxed_step(
    header: &str,
    detail: &str,
    frac: f32,
    timing: StepTiming,
    rt: &mut KernelRuntimeState,
    renderer: &mut Option<alloc::boxed::Box<BootScreenRenderer<'static>>>,
    fb_sink: &mut Option<LinearFramebuffer>,
) {
    let now = read_tsc();
    let step_ms = if rt.tsc_hz > 0 {
        ((now.wrapping_sub(timing.handoff_tsc) as u128).saturating_mul(1_000) / rt.tsc_hz as u128)
            as u64
    } else {
        0
    };
    let mut line = StackBuf::<160>::new();
    let _ = writeln!(line, "[STAGE] {} ({} ms)", header, step_ms);
    serial_write_str(line.as_str());
    if let (Some(ref mut ren), Some(ref mut sink)) = (renderer, fb_sink.as_mut()) {
        let total_ms = rt
            .anim_state
            .elapsed_ms(now)
            .unwrap_or(rt.handoff_elapsed_ms.saturating_add(step_ms));
        let est = compute_boot_progress(total_ms, timing.splash_target_ms);
        let target = est.max(frac.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        rt.anim_state.progress = rt.anim_state.progress.max(target).clamp(0.0, 1.0);
        ren.tick(*sink, &mut rt.anim_state, now, header, detail);
    }
}

/// Zentraler Rust-Einstiegspunkt nach Stack-Wechsel in `_kernel_start`.
///
/// # Safety
/// Darf nur von `_kernel_start` mit einem gültigen, dauerhaft gemappten
/// `BootInfo`-Zeiger aufgerufen werden.
#[no_mangle]
pub unsafe extern "sysv64" fn kernel_main(boot_info_ptr: *const BootInfo) -> ! {
    serial_write_byte(b'K');

    // Direct Physical Map (`0xFFFF_8000_0000_0000`) sofort aktivieren, bevor
    // `BootInfo` oder irgendein Handoff-/MMIO-Zeiger dereferenziert wird.
    mm::set_phys_offset(mm::DIRECT_PHYS_MAP_OFFSET);

    if boot_info_ptr.is_null() {
        serial_write_str(" [ERR] boot_info=null\n");
        halt_forever();
    }

    let boot_info = unsafe { &*(mm::phys_to_virt_if_low(boot_info_ptr as u64) as *const BootInfo) };
    if !boot_info.is_valid() {
        serial_write_str(" [ERR] BootInfo ABI mismatch\n");
        halt_forever();
    }

    let tsc_hz = if boot_info.anim.tsc_hz != 0 {
        boot_info.anim.tsc_hz
    } else {
        boot_info.audio.tsc_hz
    };
    let handoff_tsc = read_tsc();
    {
        let mut tl = services::BOOT_STAGE_TIMELINE.lock();
        tl.init(boot_info.anim.boot_start_tsc, tsc_hz);
        tl.record(services::BootStage::KernelEntry, handoff_tsc);
    }
    let expected_ms = boot_info.anim.expected_duration_ms.max(1);
    let splash_target_ms = expected_ms.saturating_sub(1_050).max(250);
    let handoff_elapsed_ms = boot_info.anim.elapsed_ms(handoff_tsc).unwrap_or(0);

    let timing = StepTiming {
        tsc_hz,
        handoff_tsc,
        handoff_elapsed_ms,
        splash_target_ms,
    };

    let mut fb_sink = if boot_info.has_framebuffer {
        unsafe { LinearFramebuffer::from_info(mm::fb_info_virt(&boot_info.framebuffer)) }
    } else {
        None
    };
    let tty_srv = unsafe { &mut *core::ptr::addr_of_mut!(TTY_SERVER) };

    let mut rt = run_early_boot(boot_info, timing, &mut fb_sink, tty_srv);

    maybe_run_fault_test(boot_info.boot_mode);

    let mut renderer = build_renderer_boxed(boot_info, &rt.anim_state);

    // ---- Bootstep 8 (M2/M3/M6): Audio-DMA-Handoff, PCIe-Scan & USB-Enumeration ----
    report_boxed_step(
        "8. PCIe fabric & USB bus enumeration (M6)",
        "Resuming HDA stream, scanning PCI & USB...",
        0.78,
        timing,
        &mut rt,
        &mut renderer,
        &mut fb_sink,
    );

    serial_write_str(" FerrumOS Kernel aktiv: ");
    serial_write_str(kernel_profile_name());
    serial_write_str(" (target=");
    serial_write_str(target_name(boot_info.target));
    serial_write_str(")\n");

    let mut plat = KernelHalPlatform::new(tsc_hz);

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    let mut audio_ctx = resume_audio_handoff(boot_info, &mut plat);

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    {
        runtime::init_pci_and_usb(
            boot_info,
            &mut rt,
            &mut plat,
            &mut audio_ctx,
            tty_srv,
            |anim_state, now| {
                if let (Some(ref mut ren), Some(ref mut sink)) = (&mut renderer, fb_sink.as_mut()) {
                    let total_ms = anim_state
                        .elapsed_ms(now)
                        .unwrap_or(timing.handoff_elapsed_ms);
                    let est = compute_boot_progress(total_ms, timing.splash_target_ms).min(0.97);
                    anim_state.progress = anim_state.progress.max(est).clamp(0.0, 0.97);
                    ren.tick(
                        *sink,
                        anim_state,
                        now,
                        "8. PCIe fabric & USB bus enumeration (M6)",
                        "Resuming HDA stream, scanning PCI & USB...",
                    );
                }
            },
        );
        if let Some(north) = rt.sessions.get_mut(tty::CompassDir::North) {
            north.server.append_from(tty_srv);
        }
    }

    if renderer.is_some() {
        serial_write_str("[KERNEL] Grafik-Handoff aktiv (BootScreenRenderer)\n");
    }

    services::BOOT_STAGE_TIMELINE
        .lock()
        .record(services::BootStage::KernelReady, read_tsc());

    // Exklusive Framebuffer- & GLYPH_ATLAS-Besitzübergabe von AP1 zurück an BSP vor HUD-Start.
    media_worker::wait_handover_to_bsp_with_pump(tsc_hz, || {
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
    });

    // ---- Bootstep 9 (M3/M4): Forge Glass Console & Echtzeit-Übergang ----
    report_boxed_step(
        "9. Forge Glass console ready",
        "Starting fade-out to live KPI terminal...",
        1.0,
        timing,
        &mut rt,
        &mut renderer,
        &mut fb_sink,
    );

    hud::loop_tick::run_main_loop(
        boot_info,
        &mut rt,
        renderer,
        fb_sink,
        #[cfg(any(
            feature = "target-a1181",
            feature = "target-a1278",
            feature = "target-a1425",
            feature = "target-a1502"
        ))]
        audio_ctx,
        plat,
    );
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
