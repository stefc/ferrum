//! Interaktiver Diagnose-Befehlsinterpreter für das Rex-TTY-Backend (Stufe 8 + M4-KPIs).
//!
//! Unterstützt Eingaben über `COM1` (und später USB-HID-Tastatur über M6/M7):
//! - `help`, `sys`, `mem`, `mem --top`, `heap`, `heap --bench`, `idt`, `audio`, `tty`, `clear`
//! - `gpu`, `gpu slide`, `gpu plane status`, `gpu --test-gen7`
//! - `light`, `light time HH:MM`, `light auto`, `nvram`, `date` (`tz` / `clock`)
//! - `trap bp` (blau), `trap panic` (gelb), `trap gp` / `trap pf` (lila)

use core::fmt::Write;

use ferrum_common::BootInfo;
use ferrum_hal::clock::{
    format_hhmm_local, format_hhmm_utc, LocalDateTime, SolarDayState, UtcDateTime,
};
#[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
use ferrum_hal::gpu::Gen7BatchValidator;
use ferrum_hal::gpu::{GpuProbeInfo, LightingRig};
use ferrum_hal::nvram::{
    boot_time_code, chime_muted, chime_volume, decode_boot_time_ms, fmt_hex_u8_or_na,
    geo::fmt_hex_geo_or_na, get_chime, GeoReadResult,
};

use crate::graphics::diag::{fmt_u64_commas, read_control_regs, MemoryMapSummary};
use crate::mm::buddy::{BuddyStats, NUM_ORDERS};

/// Einstellbarer Ziel-Bildratenmodus des Kernel-Deadline-Pacers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpsPacingMode {
    Hz60,
    Hz120,
    Hz240,
    Uncapped,
}

impl FpsPacingMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hz60 => "60",
            Self::Hz120 => "120",
            Self::Hz240 => "240",
            Self::Uncapped => "max",
        }
    }

    pub const fn target_us(self) -> u64 {
        match self {
            Self::Hz60 => 16_667,
            Self::Hz120 => 8_333,
            Self::Hz240 => 4_167,
            Self::Uncapped => 0,
        }
    }
}

/// Aktion, die der Hauptloop nach einem Diagnose-Befehl ausführen soll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellAction {
    None,
    /// Wiederholt live den physikalischen Magnet-Slide-In.
    ReplaySlide,
    /// Setzt eine feste Tageszeit (`Some((h, m))`) oder kehrt zu CMOS-RTC zurück (`None`).
    SetLightOverride(Option<(u8, u8)>),
    /// Schaltet das Frame-Pacing der Hauptschleife um.
    SetFpsMode(FpsPacingMode),
    /// Leert den unteren Log-Bereich / zeichnet KPI-Split-Card neu.
    Clear,
    /// Zeichnet die Split-Card mit aktualisierten Live-KPIs neu.
    RefreshPanel,
}

struct CmdBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> CmdBuf<N> {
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

impl<const N: usize> Write for CmdBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let b = s.as_bytes();
        let n = b.len().min(N.saturating_sub(self.len));
        self.buf[self.len..self.len + n].copy_from_slice(&b[..n]);
        self.len += n;
        Ok(())
    }
}

fn parse_hh_mm(s: &str) -> Option<(u8, u8)> {
    let b = s.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return None;
    }
    let digit = |c: u8| -> Option<u8> {
        if c.is_ascii_digit() {
            Some(c - b'0')
        } else {
            None
        }
    };
    let h = digit(b[0])? * 10 + digit(b[1])?;
    let m = digit(b[3])? * 10 + digit(b[4])?;
    if h < 24 && m < 60 {
        Some((h, m))
    } else {
        None
    }
}

/// Führt eine Befehlszeile aus und gibt die Ausgabe über `serial_write_str` (ASCII `FerrumOS`) aus.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn execute_command<F: FnMut(&str)>(
    raw_line: &str,
    boot_info: &BootInfo,
    gpu_info: &GpuProbeInfo,
    memmap: &MemoryMapSummary,
    pipe_state: &ferrum_hal::gpu::DisplayPipeState,
    rtc_now: UtcDateTime,
    local_now: LocalDateTime,
    geo_info: &GeoReadResult,
    solar_state: Option<SolarDayState>,
    boot_duration_raw_ms: u64,
    boot_duration_5ms: u64,
    nvram_commit_msg: &str,
    light_override: Option<(u8, u8)>,
    fps_mode: FpsPacingMode,
    current_fps: u32,
    current_frame_us: u64,
    mut serial_write_str: F,
) -> ShellAction {
    let cmd = raw_line.trim();
    if cmd.is_empty() {
        return ShellAction::None;
    }
    let mut out = CmdBuf::<1024>::new();

    match cmd {
        "help" => {
            serial_write_str(
                "FerrumOS Diagnostic Shell (Ring 0):\n  help | sys | mem | mem --top | heap | heap --bench | idt | audio | tty | clear\n  fps | fps 60 | fps 120 | fps 240 | fps max\n  gpu | gpu slide | gpu plane status | gpu --test-gen7\n  nvram | date | tz | clock | light | light time HH:MM | light auto\n  trap bp (blue) | trap panic (yellow) | trap gp | trap pf (purple)\n",
            );
            ShellAction::None
        }
        "fps" => {
            let _ = writeln!(
                out,
                "[FPS] mode={} ({} us budget) | live={} fps | work={} us",
                fps_mode.label(),
                fps_mode.target_us(),
                current_fps,
                current_frame_us
            );
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "fps 60" => {
            serial_write_str("[FPS] mode=60 (16667 us deadline)\n");
            ShellAction::SetFpsMode(FpsPacingMode::Hz60)
        }
        "fps 120" => {
            serial_write_str("[FPS] mode=120 (8333 us deadline)\n");
            ShellAction::SetFpsMode(FpsPacingMode::Hz120)
        }
        "fps 240" => {
            serial_write_str("[FPS] mode=240 (4167 us deadline)\n");
            ShellAction::SetFpsMode(FpsPacingMode::Hz240)
        }
        "fps max" => {
            serial_write_str("[FPS] mode=max (uncapped)\n");
            ShellAction::SetFpsMode(FpsPacingMode::Uncapped)
        }
        "nvram" => {
            let mut hx_bc = [0u8; 4];
            let mut hx_vol = [0u8; 4];
            let mut hx_geo = [0u8; 14];
            let bc = boot_info.nvram.boot_config;
            let vol = boot_info.nvram.chime_volume;
            let _ = writeln!(
                out,
                "[NVRAM] BootConfig={} ({}, q={}, est={:?}ms) | ChimeVolume={} ({}, Vol={}/127)",
                fmt_hex_u8_or_na(boot_info.nvram.boot_config_status, bc, &mut hx_bc),
                get_chime(bc).label(),
                boot_time_code(bc),
                decode_boot_time_ms(bc),
                fmt_hex_u8_or_na(boot_info.nvram.chime_volume_status, vol, &mut hx_vol),
                if chime_muted(vol) { "muted" } else { "active" },
                chime_volume(vol),
            );
            let _ = writeln!(
                out,
                "[NVRAM] GeoPosition={} | boot={}ms (ui={}ms) | {}",
                fmt_hex_geo_or_na(geo_info.status, geo_info.raw_bytes, &mut hx_geo),
                boot_duration_raw_ms,
                boot_duration_5ms,
                nvram_commit_msg
            );
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "date" | "tz" | "clock" => {
            let off = local_now.utc_offset_minutes;
            let sign = if off < 0 { '-' } else { '+' };
            let abs_off = off.unsigned_abs();
            let off_h = abs_off / 60;
            let off_m = abs_off % 60;
            let _ = writeln!(
                out,
                "UTC      : {:04}-{:02}-{:02} {} {:02}:{:02}:{:02} UTC",
                rtc_now.year,
                rtc_now.month,
                rtc_now.day,
                rtc_now.weekday_short(),
                rtc_now.hour,
                rtc_now.minute,
                rtc_now.second,
            );
            let _ = writeln!(
                out,
                "Local    : {:04}-{:02}-{:02} {} {:02}:{:02}:{:02} {} (UTC{}{:02}:{:02}, DST={}, rule={})",
                local_now.local.year,
                local_now.local.month,
                local_now.local.day,
                local_now.local.weekday_short(),
                local_now.local.hour,
                local_now.local.minute,
                local_now.local.second,
                local_now.tz_abbr,
                sign,
                off_h,
                off_m,
                if local_now.is_dst { "on" } else { "off" },
                local_now.rule.label(),
            );
            if let Some(c) = geo_info.coord {
                let mut hx_geo = [0u8; 14];
                let lat_ns = if c.lat_deg >= 0.0 { 'N' } else { 'S' };
                let lng_ew = if c.lng_deg >= 0.0 { 'E' } else { 'W' };
                let _ = writeln!(
                    out,
                    "Geo (H3) : {:.2}{}, {:.2}{} (raw={})",
                    c.lat_deg.abs(),
                    lat_ns,
                    c.lng_deg.abs(),
                    lng_ew,
                    fmt_hex_geo_or_na(geo_info.status, geo_info.raw_bytes, &mut hx_geo),
                );
            } else {
                let _ = writeln!(out, "Geo (H3) : n/a -> UTC fallback");
            }
            let light = if let Some((h, m)) = light_override {
                LightingRig::from_hm(h, m)
            } else {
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
            };
            match solar_state {
                Some(SolarDayState::Regular {
                    sunrise_utc_min,
                    sunset_utc_min,
                    ..
                }) => {
                    let mut u1 = [0u8; 5];
                    let mut u2 = [0u8; 5];
                    let sr_l = format_hhmm_local((sunrise_utc_min + 0.5) as u16, off);
                    let ss_l = format_hhmm_local((sunset_utc_min + 0.5) as u16, off);
                    let _ = writeln!(
                        out,
                        "Solar    : sunrise {} {} ({} UTC) | sunset {} {} ({} UTC) | mode={}",
                        core::str::from_utf8(&sr_l).unwrap_or("??:??"),
                        local_now.tz_abbr,
                        format_hhmm_utc(sunrise_utc_min, &mut u1),
                        core::str::from_utf8(&ss_l).unwrap_or("??:??"),
                        local_now.tz_abbr,
                        format_hhmm_utc(sunset_utc_min, &mut u2),
                        light.mode_label(),
                    );
                }
                Some(SolarDayState::PolarDay { solar_noon_utc_min }) => {
                    let mut u = [0u8; 5];
                    let _ = writeln!(
                        out,
                        "Solar    : polar day (noon={} UTC) | mode={}",
                        format_hhmm_utc(solar_noon_utc_min, &mut u),
                        light.mode_label(),
                    );
                }
                Some(SolarDayState::PolarNight) => {
                    let _ = writeln!(out, "Solar    : polar night | mode={}", light.mode_label());
                }
                None => {
                    let _ = writeln!(
                        out,
                        "Solar    : fallback 06:00-18:00 UTC | mode={}",
                        light.mode_label()
                    );
                }
            }
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "sys" => {
            let (cr0, cr4, xcr0) = read_control_regs();
            let kpi = crate::mm::kpi_snapshot();
            let _ = writeln!(
                out,
                "[SYS] CR0=0x{:X} CR3=0x{:X} CR4=0x{:X} XCR0=0x{:X} MAXPHY={}b RSDP=0x{:X} SMBIOS=0x{:X}",
                cr0,
                kpi.paging.cr3,
                cr4,
                xcr0,
                kpi.paging.max_phys_bits,
                boot_info.rsdp_addr,
                boot_info.smbios_addr
            );
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "mem" | "mem --top" => {
            let kpi = crate::mm::kpi_snapshot();
            let mut b1 = [0u8; 32];
            let mut b2 = [0u8; 32];
            let mut b3 = [0u8; 32];
            let mut b4 = [0u8; 32];
            let mut b5 = [0u8; 32];
            let _ = writeln!(
                out,
                "[MEM] uefi_total={} MiB usable={} MiB bootsrv={} MiB ({} desc)",
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.total_pages), &mut b1),
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.usable_pages), &mut b2),
                fmt_u64_commas(
                    MemoryMapSummary::pages_to_mib(memmap.boot_services_pages),
                    &mut b3
                ),
                memmap.descriptors
            );
            let _ = writeln!(
                out,
                "[BUDDY] free={}/{} MiB | DMA32={}/{} MiB | NORM={}/{} MiB | bitmap={} KiB splits={} merges={}",
                fmt_u64_commas(BuddyStats::pages_to_mib(kpi.buddy.free_pages()), &mut b1),
                fmt_u64_commas(BuddyStats::pages_to_mib(kpi.buddy.total_pages()), &mut b2),
                fmt_u64_commas(BuddyStats::pages_to_mib(kpi.buddy.dma32_free_pages), &mut b3),
                fmt_u64_commas(BuddyStats::pages_to_mib(kpi.buddy.dma32_total_pages), &mut b4),
                fmt_u64_commas(BuddyStats::pages_to_mib(kpi.buddy.normal_free_pages), &mut b5),
                BuddyStats::pages_to_mib(kpi.buddy.normal_total_pages),
                kpi.buddy.bitmap_bytes / 1024,
                kpi.buddy.splits,
                kpi.buddy.merges
            );
            let _ = write!(out, "[ORDERS]");
            for (o, cnt) in kpi
                .buddy
                .order_free_blocks
                .iter()
                .enumerate()
                .take(NUM_ORDERS)
            {
                let _ = write!(out, " O{}={}", o, cnt);
            }
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "[PAGING] active={} CR3=0x{:X} 2M={} 4K={} pt_frames={} FB_PAT_WC={} W^X={} null_guard={} stack_guard={}",
                kpi.paging.active,
                kpi.paging.cr3,
                kpi.paging.mapped_2m_pages,
                kpi.paging.mapped_4k_pages,
                kpi.paging.pt_frames_used,
                kpi.paging.fb_pat_wc_active,
                kpi.paging.wx_active,
                kpi.paging.null_guard_unmapped,
                kpi.paging.stack_guard_unmapped
            );
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "heap" => {
            let kpi = crate::mm::kpi_snapshot();
            let s = &kpi.slub;
            let _ = writeln!(
                out,
                "[HEAP] SLUB used={} B res={} B large={} B peak={} B | alloc={} free={} O(1)={}% frag={}% avg={} cyc (~{} ns) selftest={}",
                s.allocated_bytes,
                s.slub_reserved_bytes,
                s.large_alloc_bytes,
                s.peak_allocated_bytes,
                s.alloc_count,
                s.free_count,
                s.fast_hit_pct(),
                s.frag_pct(),
                s.avg_alloc_cycles,
                kpi.avg_alloc_ns(),
                kpi.selftest_ok
            );
            for c in &s.classes {
                let _ = writeln!(
                    out,
                    "  class {:>4} B: slabs={} used={}/{}",
                    c.size, c.active_slabs, c.used_slots, c.total_slots
                );
            }
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "heap --bench" => {
            let res = crate::mm::run_heap_bench(1000);
            let _ = writeln!(
                out,
                "[HEAP-BENCH] iters={} ops={} total={} cyc | avg={} cyc/op (~{} ns/op) csum=0x{:X}",
                res.iterations,
                res.iterations as u64 * 3,
                res.total_cycles,
                res.avg_cycles_per_op,
                res.avg_ns_per_op,
                res.checksum
            );
            serial_write_str(out.as_str());
            ShellAction::RefreshPanel
        }
        "idt" => {
            serial_write_str(
                "[IDT] 256 gates loaded | IST1=32KiB (DF/NMI/MC/PF/GP) | GDT/TSS active\n",
            );
            ShellAction::None
        }
        "audio" => {
            serial_write_str("[AUDIO] HDA one-shot handoff ready (ur=0)\n");
            ShellAction::None
        }
        "tty" => {
            serial_write_str("[TTY] Rex session server active | clients: ForgeGlass, COM1\n");
            ShellAction::None
        }
        "clear" => ShellAction::Clear,
        "gpu" | "gpu plane status" => {
            let _ = writeln!(
                out,
                "[GPU] {:04X}:{:04X} ({}) | primary={} sprite={} ({}x{} @ {},{}) cursor={:?} ({},{})",
                gpu_info.vendor_id,
                gpu_info.device_id,
                gpu_info.kind.as_str(),
                pipe_state.primary_enabled,
                pipe_state.sprite.enabled,
                pipe_state.sprite.width,
                pipe_state.sprite.height,
                pipe_state.sprite.pos_x,
                pipe_state.sprite.pos_y,
                pipe_state.cursor.mode,
                pipe_state.cursor.pos_x,
                pipe_state.cursor.pos_y
            );
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "gpu slide" => {
            serial_write_str("[GPU] Replaying magnetic slide-in...\n");
            ShellAction::ReplaySlide
        }
        "gpu --test-gen7" => {
            #[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
            {
                let rep = Gen7BatchValidator::validate_3plane_state(
                    pipe_state,
                    0x0400_0000,
                    0x0440_0000,
                    32 * 1024,
                );
                let _ = writeln!(
                    out,
                    "[GPU] gen7-3plane-dry-run: {} (ggtt={} rcs={} spr={} cur={})",
                    if rep.passed { "PASS" } else { "FAIL" },
                    rep.ggtt_ok,
                    rep.rcs_ring_ok,
                    rep.sprite_plane_ok,
                    rep.cursor_plane_ok
                );
                serial_write_str(out.as_str());
            }
            #[cfg(not(any(feature = "target-a1278", feature = "target-a1425")))]
            {
                serial_write_str("[GPU] gen7-3plane-dry-run: n/a on Broadwell target\n");
            }
            ShellAction::None
        }
        "light" => {
            let (l, src) = if let Some((h, m)) = light_override {
                (LightingRig::from_hm(h, m), "override")
            } else {
                let now_m = rtc_now.minutes_of_day();
                match solar_state {
                    Some(SolarDayState::Regular {
                        sunrise_utc_min,
                        sunset_utc_min,
                        ..
                    }) => (
                        LightingRig::from_solar_window(now_m, sunrise_utc_min, sunset_utc_min),
                        "geo-solar",
                    ),
                    Some(SolarDayState::PolarDay { solar_noon_utc_min }) => (
                        LightingRig::polar_day(now_m, solar_noon_utc_min),
                        "polar-day",
                    ),
                    Some(SolarDayState::PolarNight) => (LightingRig::polar_night(), "polar-night"),
                    None => (
                        LightingRig::from_hm(rtc_now.hour, rtc_now.minute),
                        "fallback-utc",
                    ),
                }
            };
            let _ = writeln!(
                out,
                "[LIGHT] {:02}:{:02} UTC src={} mode={} dir=({:.2},{:.2},{:.2})",
                rtc_now.hour,
                rtc_now.minute,
                src,
                l.mode_label(),
                l.dir[0],
                l.dir[1],
                l.dir[2]
            );
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "light auto" => {
            serial_write_str("[LIGHT] auto (CMOS-RTC)\n");
            ShellAction::SetLightOverride(None)
        }
        "trap bp" => {
            serial_write_str("[TRAP] Triggering #BP (blue 256x256 cursor crab)...\n");
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            unsafe {
                core::arch::asm!("int3", options(nomem, nostack));
            }
            ShellAction::None
        }
        "trap panic" => {
            serial_write_str("[TRAP] Triggering panic! (yellow 256x256 cursor crab)...\n");
            panic!("Manueller TTY-Befehl: trap panic");
        }
        "trap gp" => {
            serial_write_str("[TRAP] Triggering #GP (purple 256x256 cursor crab)...\n");
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            unsafe {
                let bad_ptr = 0xDEAD_BEEF_0000_0000u64 as *const u64;
                let _ = core::ptr::read_volatile(bad_ptr);
            }
            ShellAction::None
        }
        "trap pf" => {
            serial_write_str("[TRAP] Triggering #PF NULL-GUARD (purple 256x256 cursor crab)...\n");
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            unsafe {
                let null_ptr = core::ptr::null::<u64>();
                let _ = core::ptr::read_volatile(null_ptr);
            }
            ShellAction::None
        }
        _ => {
            if let Some(arg) = cmd.strip_prefix("light time ") {
                if let Some((h, m)) = parse_hh_mm(arg.trim()) {
                    let _ = writeln!(out, "[LIGHT] override {:02}:{:02}", h, m);
                    serial_write_str(out.as_str());
                    return ShellAction::SetLightOverride(Some((h, m)));
                }
            }
            let _ = writeln!(out, "[ERR] Unknown command: '{}' (try 'help')", cmd);
            serial_write_str(out.as_str());
            ShellAction::None
        }
    }
}
