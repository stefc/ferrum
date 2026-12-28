//! Interaktiver Diagnose-Befehlsinterpreter für das Rex-TTY-Backend (Stufe 8 + M4-KPIs).
//!
//! Unterstützt Eingaben über `COM1` (und später USB-HID-Tastatur über M6/M7):
//! - `help`, `sys`, `mem`, `mem --top`, `heap`, `heap --bench`, `idt`, `acpi`, `timer` (`irq`/`uptime`), `audio`, `tty`, `clear`
//! - `gpu`, `gpu slide`, `gpu plane status`, `gpu --test-gen7`
//! - `light`, `light time HH:MM`, `light auto`, `nvram`, `date` (`tz` / `clock`)
//! - `reboot`, `poweroff` (`shutdown`)
//! - `trap bp` (blau), `trap panic` (gelb), `trap gp` / `trap pf` (lila)

use alloc::string::String;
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
use crate::tty::ldisc::MAX_HISTORY;
use crate::tty::TtySessionServer;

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
    /// Führt einen Live-Rescan der USB-Root-Ports aus und aktualisiert die HUD-Card.
    RescanUsb,
    /// Synchronisiert VFS & Storage (`FLUSH` + `NVMe CC.SHN`) und startet neu.
    Reboot,
    /// Synchronisiert VFS & Storage (`FLUSH` + `NVMe CC.SHN`) und schaltet per ACPI S5 aus.
    PowerOff,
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

/// Gebündelter Ausführungskontext für die Diagnose-Shell (vermeidet 23 Einzelparameter).
pub struct ShellContext<'a> {
    pub boot_info: &'a BootInfo,
    pub gpu_info: &'a GpuProbeInfo,
    pub memmap: &'a MemoryMapSummary,
    pub pipe_state: &'a ferrum_hal::gpu::DisplayPipeState,
    pub rtc_now: UtcDateTime,
    pub local_now: LocalDateTime,
    pub geo_info: &'a GeoReadResult,
    pub solar_state: Option<SolarDayState>,
    pub boot_duration_raw_ms: u64,
    pub boot_duration_5ms: u64,
    pub reclaimed_acpi_pages: u64,
    pub boot_tsc: u64,
    pub tsc_hz: u64,
    pub nvram_commit_msg: &'a str,
    pub light_override: Option<(u8, u8)>,
    pub fps_mode: FpsPacingMode,
    pub current_fps: u32,
    pub current_frame_us: u64,
    pub pci_devs: &'a [ferrum_hal::bus::pci_scan::PciDeviceInfo],
    pub pci_used_ecam: bool,
    pub pci_bus: &'a crate::mm::sync::IrqSpinLock<ferrum_hal::bus::pci::HybridPciBus>,
    pub smc_snapshot: &'a crate::drivers::smc::SmcSnapshot,
    pub usb_sub: &'a mut crate::drivers::usb::UsbSubsystem,
    pub storage: &'a mut crate::drivers::storage::BlockSubsystem,
    pub vfs: &'a mut crate::fs::VfsState,
    pub plat: &'a mut dyn ferrum_common::HalPlatform,
    pub sched: &'a crate::sched::CoopScheduler,
    pub input_sys: &'a mut crate::input::InputSubsystem,
    pub now_ms: u64,
    pub tty_srv: &'a mut TtySessionServer,
}

/// Ausgelagerter Bare-Metal-Inspektor-Dispatch (schützt den Stack-Frame von `execute_command`).
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_execute_inspect_command(
    cmd: &str,
    pci_bus: &crate::mm::sync::IrqSpinLock<ferrum_hal::bus::pci::HybridPciBus>,
    smc_snapshot: &crate::drivers::smc::SmcSnapshot,
    tsc_hz: u64,
    vfs: &mut crate::fs::VfsState,
    storage: &mut crate::drivers::storage::BlockSubsystem,
    usb_sub: &mut crate::drivers::usb::UsbSubsystem,
    plat: &mut dyn ferrum_common::HalPlatform,
    tty_srv: &mut TtySessionServer,
    emit: &mut impl FnMut(&mut TtySessionServer, &str),
) -> bool {
    let mut out = String::new();
    if crate::shell::proc_cmds::try_execute_proc_command(cmd, tsc_hz, &mut out) {
        emit(tty_srv, &out);
        return true;
    }
    if cmd == "battery" {
        crate::shell::inspect_cmds::format_battery_report(smc_snapshot, &mut out);
        emit(tty_srv, &out);
        return true;
    }
    if cmd == "smc" {
        crate::shell::inspect_cmds::format_smc_report(smc_snapshot, &mut out);
        emit(tty_srv, &out);
        return true;
    }
    if cmd == "cpuid" || cmd.starts_with("cpuid ") {
        let arg = cmd.strip_prefix("cpuid").unwrap_or("").trim();
        crate::shell::inspect_cmds::cmd_cpuid(arg, &mut out);
        emit(tty_srv, &out);
        return true;
    }
    if cmd == "msr" || cmd.starts_with("msr ") {
        let arg = cmd.strip_prefix("msr").unwrap_or("").trim();
        crate::shell::inspect_cmds::cmd_msr(arg, &mut out);
        emit(tty_srv, &out);
        return true;
    }
    if let Some(arg) = cmd.strip_prefix("ptwalk ") {
        crate::shell::inspect_cmds::cmd_ptwalk(arg.trim(), &mut out);
        emit(tty_srv, &out);
        return true;
    }
    if let Some(arg) = cmd.strip_prefix("pci --dump ") {
        let mut parts = arg.split_whitespace();
        let Some(bdf_s) = parts.next() else {
            emit(tty_srv, "[PCI] usage: pci --dump <bb:dd.f> [--ext]\n");
            return true;
        };
        let ext = parts.any(|t| t == "--ext");
        let Some((b, d, f)) = crate::shell::inspect_cmds::parse_bdf(bdf_s) else {
            emit(tty_srv, "[PCI] invalid BDF (expected bb:dd.f)\n");
            return true;
        };
        let guard = pci_bus.lock();
        crate::shell::inspect_cmds::format_pci_config_dump(&*guard, b, d, f, ext, &mut out);
        drop(guard);
        emit(tty_srv, &out);
        return true;
    }
    if let Some(arg) = cmd.strip_prefix("xxd ") {
        let mut parts = arg.split_whitespace();
        let first = parts.next().unwrap_or("");
        if first == "--phys" {
            let Some(addr_s) = parts.next() else {
                emit(tty_srv, "[XXD] usage: xxd --phys <0xADDR> [len]\n");
                return true;
            };
            let Some(addr) = crate::shell::inspect_cmds::parse_hex_or_dec_u64(addr_s) else {
                emit(tty_srv, "[XXD] invalid address\n");
                return true;
            };
            let len = parts
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(128);
            crate::shell::inspect_cmds::cmd_xxd_phys(addr, len, &mut out);
            emit(tty_srv, &out);
            return true;
        }
        let target = vfs.resolve(first);
        let mut buf = alloc::vec![0u8; 512];
        match vfs.read_file_range(&target, 0, &mut buf, storage, usb_sub, plat) {
            Ok(n) => crate::shell::inspect_cmds::format_xxd_colored(0, &buf[..n], &mut out),
            Err(e) => {
                let _ = writeln!(out, "[XXD] {}: {}", target, e.as_str());
            }
        }
        emit(tty_srv, &out);
        return true;
    }
    if let Some(arg) = cmd.strip_prefix("elfinfo ") {
        let target = vfs.resolve(arg.trim());
        let meta = match vfs.stat_path(&target, storage, usb_sub, plat) {
            Ok(m) => m,
            Err(e) => {
                let _ = writeln!(out, "[ELF] {}: {}", target, e.as_str());
                emit(tty_srv, &out);
                return true;
            }
        };
        if meta.size > 4 * 1024 * 1024 {
            emit(tty_srv, "[ELF] file exceeds 4 MiB inspector cap\n");
            return true;
        }
        let mut buf = alloc::vec![0u8; meta.size as usize];
        let mut off = 0u64;
        while off < meta.size {
            let want = (meta.size - off).min(4096) as usize;
            match vfs.read_file_range(
                &target,
                off,
                &mut buf[off as usize..off as usize + want],
                storage,
                usb_sub,
                plat,
            ) {
                Ok(0) => break,
                Ok(n) => off += n as u64,
                Err(e) => {
                    let _ = writeln!(out, "[ELF] read {}: {}", target, e.as_str());
                    emit(tty_srv, &out);
                    return true;
                }
            }
        }
        buf.truncate(off as usize);
        crate::shell::inspect_cmds::format_elfinfo(
            &target,
            &buf,
            &ferrum_common::EMBEDDED_USER_ELF_SIGNING_PUBKEY,
            tsc_hz,
            &mut out,
        );
        emit(tty_srv, &out);
        return true;
    }
    false
}

/// Führt eine Befehlszeile aus und gibt die Ausgabe über `serial_write_str` (ASCII `FerrumOS`) aus.
#[cold]
#[inline(never)]
pub fn execute_command<F: FnMut(&str)>(
    raw_line: &str,
    ctx: &mut ShellContext<'_>,
    mut serial_write_str: F,
) -> ShellAction {
    let ShellContext {
        boot_info,
        gpu_info,
        memmap,
        pipe_state,
        rtc_now,
        local_now,
        geo_info,
        solar_state,
        boot_duration_raw_ms,
        boot_duration_5ms,
        reclaimed_acpi_pages,
        boot_tsc,
        tsc_hz,
        nvram_commit_msg,
        light_override,
        fps_mode,
        current_fps,
        current_frame_us,
        pci_devs,
        pci_used_ecam,
        pci_bus,
        smc_snapshot,
        usb_sub,
        storage,
        vfs,
        plat,
        sched,
        input_sys,
        now_ms,
        tty_srv,
    } = ctx;
    let boot_info = *boot_info;
    let gpu_info = *gpu_info;
    let memmap = *memmap;
    let pipe_state = *pipe_state;
    let rtc_now = *rtc_now;
    let local_now = *local_now;
    let geo_info = *geo_info;
    let solar_state = *solar_state;
    let boot_duration_raw_ms = *boot_duration_raw_ms;
    let boot_duration_5ms = *boot_duration_5ms;
    let reclaimed_acpi_pages = *reclaimed_acpi_pages;
    let boot_tsc = *boot_tsc;
    let tsc_hz = *tsc_hz;
    let nvram_commit_msg = *nvram_commit_msg;
    let light_override = *light_override;
    let fps_mode = *fps_mode;
    let current_fps = *current_fps;
    let current_frame_us = *current_frame_us;
    let pci_devs = *pci_devs;
    let pci_used_ecam = *pci_used_ecam;
    let pci_bus = *pci_bus;
    let smc_snapshot = *smc_snapshot;
    let sched = *sched;
    let input_sys: &mut crate::input::InputSubsystem = input_sys;
    let now_ms = *now_ms;
    let tty_srv: &mut TtySessionServer = tty_srv;
    let cmd = raw_line.trim();
    if cmd.is_empty() {
        return ShellAction::None;
    }
    let mut emit_msg = |srv: &mut TtySessionServer, s: &str| {
        serial_write_str(s);
        srv.push_log_str(s);
    };

    if let Some(refresh_prompt) = crate::shell::fs_cmds::try_execute_fs_command(
        cmd,
        vfs,
        storage,
        usb_sub,
        *plat,
        tty_srv,
        &mut emit_msg,
    ) {
        return if refresh_prompt {
            ShellAction::RefreshPanel
        } else {
            ShellAction::None
        };
    }

    if try_execute_inspect_command(
        cmd,
        pci_bus,
        smc_snapshot,
        tsc_hz,
        vfs,
        storage,
        usb_sub,
        *plat,
        tty_srv,
        &mut emit_msg,
    ) {
        return ShellAction::None;
    }

    let mut out = String::with_capacity(256);
    match cmd {
        "help" => {
            emit_msg(
                tty_srv,
                "\x1b[1;38;5;222mFerrumOS Diagnostic Shell (Ring 0):\x1b[0m\n  \x1b[36mCore:\x1b[0m help | version | sys | mem | mem --top | heap | heap --bench | idt | acpi | timer | irq | uptime | bootchart | dmesg [--save [pfad]] | watch [ms] <cmd> | sched | audio | tty | history | clear (Ctrl+L)\n  \x1b[36mProc:\x1b[0m run <mem|date|faulttest> | ps | capls [pid] | ipctrace [on|off|clear] | ipcbench\n  \x1b[36mInsp:\x1b[0m ptwalk <0xVA> | cpuid [leaf [sub]] | msr [name|0xHEX] | pci --dump <bb:dd.f> [--ext] | xxd <pfad|--phys 0xADDR [len]> | elfinfo <pfad> | battery | smc\n  \x1b[36mFS:\x1b[0m   pwd | cd [path|-] | ls [-l|-a] [path] | cat <file> [-n] [--head N] [--hex] | cp/mv <src> <dst> | stat <path>\n        mount [--ro|--rw] <part> <mp> | umount <mp> | df | mkdir <d> | touch <f> | write <f> <txt> | rm <f> | rmdir <d>\n  \x1b[36mPipe:\x1b[0m <cmd> | grep [-i|-v] <pat> | head [-n] N | tail [-n] N | wc | xxd  |  > / >> /mnt/data/<file>\n  \x1b[36mBus:\x1b[0m  pci | lspci | lspci -v | usb | lsusb | usb --ports | usb --rescan\n        lsblk | disks | gpt <dev> | blk read <dev|part> <lba> [n] | blk unlock-test <part> | blk test-write <dev|part> [lba]\n  \x1b[36mKbd:\x1b[0m  kbd | kbd layout auto|de|mac-de|us | kbd rate <delay> <interval> | kbd --events | Ctrl+R (History)\n  \x1b[36mHUD:\x1b[0m  fps | fps 60 | fps 120 | fps 240 | fps max | gpu | gpu slide | gpu plane status | gpu --test-gen7\n        nvram | date | tz | clock | light | light time HH:MM | light auto | reboot | poweroff | shutdown\n  \x1b[36mNav:\x1b[0m  Cmd+W/E/R/S/D/Y/X/C (Kompass) | Cmd+A (Fullscreen) | Cmd+Q (Close) | PgUp/PgDn (Fn+Up/Down) | Esc (j/k/gg/G /pat n/N yy/p) | Esc+: (q, fs, vs <dir>, only, yank, n..nw)\n  \x1b[33mTrap:\x1b[0m trap bp (blue) | trap panic (yellow) | trap gp | trap pf (purple)\n",
            );
            ShellAction::None
        }
        "version" => {
            let profile = match boot_info.target {
                ferrum_common::HardwareTarget::A1181 => "kernel.a1181 (Core2 SSE2/SSSE3)",
                ferrum_common::HardwareTarget::A1278 => "kernel.a1278 (Ivy AVX 1.0)",
                ferrum_common::HardwareTarget::A1425 => "kernel.a1425 (Ivy AVX 1.0 Retina)",
                ferrum_common::HardwareTarget::A1502 => "kernel.a1502 (Broadwell AVX2/FMA3)",
                _ => "kernel.generic",
            };
            let _ = writeln!(
                out,
                "FerrumOS v{} | {} | BootInfo ABI v{}",
                ferrum_common::FERRUM_VERSION,
                profile,
                ferrum_common::FERRUM_BOOT_ABI_VERSION
            );
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "bootchart" => {
            let tl = *crate::services::BOOT_STAGE_TIMELINE.lock();
            crate::shell::bootchart::format_bootchart(&tl, &mut out);
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "dmesg" => {
            for line in tty_srv.iter_recent_lines(512) {
                let _ = writeln!(out, "{}", line);
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "sched" | "tasks" => {
            let _ = writeln!(
                out,
                "ID  NAME            PRIO  MODE       DUE_IN   RUNS     SKIP   LAST_US  MAX_US"
            );
            for (idx, t) in sched.tasks().iter().enumerate() {
                if !t.active {
                    continue;
                }
                let mode = match t.kind {
                    crate::sched::TaskKind::Periodic { interval_ms } => {
                        alloc::format!("{}ms", interval_ms)
                    }
                    crate::sched::TaskKind::OneShot => String::from("oneshot"),
                };
                let due_in = t.next_due_ms.saturating_sub(now_ms);
                let _ = writeln!(
                    out,
                    "{:02}  {:<15} P{}    {:<10} {:<8} {:<8} {:<6} {:<8} {}",
                    idx,
                    t.name,
                    t.priority as u8,
                    mode,
                    due_in,
                    t.run_count,
                    t.coalesced_skips,
                    t.last_duration_us,
                    t.max_duration_us
                );
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "lsblk" | "disks" => {
            crate::drivers::storage::format_lsblk(storage, &mut out);
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "kbd" | "kbd --status" => {
            let pol = match input_sys.layout_policy {
                crate::input::LayoutPolicy::AutoDe => "auto-de",
                crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::DeIso) => "de",
                crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::MacDeIso) => {
                    "mac-de"
                }
                crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::UsAnsi) => "us",
            };
            let _ = writeln!(
                out,
                "[KBD] {} active | policy={} | repeat={}/{}ms | q_push={} drop={} led=0x{:02X}",
                usb_sub.keyboards.len(),
                pol,
                input_sys.repeat.initial_delay_ms,
                input_sys.repeat.repeat_interval_ms,
                input_sys.queue.total_pushed,
                input_sys.queue.dropped_overflow,
                input_sys.led_mask
            );
            for (ki, k) in usb_sub.keyboards.iter().enumerate() {
                let mut rbuf = [0u8; 24];
                let rpath = crate::drivers::usb::format_route_path(k.route, &mut rbuf);
                let lay = match input_sys.layout_policy.resolve(k.state.is_apple()) {
                    crate::input::KeyboardLayoutKind::DeIso => "de",
                    crate::input::KeyboardLayoutKind::MacDeIso => "mac-de",
                    crate::input::KeyboardLayoutKind::UsAnsi => "us",
                };
                let _ = writeln!(
                    out,
                    "  KBD{} HC{} {:<6} A{} {:04X}:{:04X} ep=0x{:02X}({}B,{}ms) layout={} led=0x{:02X} rpt={} (TT=A{}:P{})",
                    ki,
                    k.controller_idx,
                    rpath,
                    k.dev_addr,
                    k.vendor_id,
                    k.product_id,
                    k.ep_addr,
                    k.max_packet,
                    k.interval_ms,
                    lay,
                    k.led_mask,
                    k.report_count,
                    k.route.tt_hub_addr,
                    k.route.tt_port
                );
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "kbd --events" => {
            let mut entries = [crate::input::RawEventLogEntry {
                usage: 0,
                pressed: false,
                raw_mods: 0,
                is_apple: false,
                timestamp_ms: 0,
            }; crate::input::RECENT_RAW_EVENT_CAP];
            let n = input_sys.recent_raw.copy_chronological(&mut entries);
            let _ = writeln!(
                out,
                "[KBD-EV] showing {} / {} total:",
                n,
                input_sys.recent_raw.total_recorded()
            );
            for e in &entries[..n] {
                let _ = writeln!(
                    out,
                    "  t={}ms usage=0x{:02X} {} mods=0x{:02X} apple={}",
                    e.timestamp_ms,
                    e.usage,
                    if e.pressed { "DN" } else { "UP" },
                    e.raw_mods,
                    e.is_apple
                );
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "pci" | "lspci" => {
            use ferrum_hal::bus::pci_ids::{
                class_short_name, lookup_device_name, vendor_short_name,
            };
            let _ = writeln!(
                out,
                "[PCI] {} functions (bus mode={}):",
                pci_devs.len(),
                if pci_used_ecam {
                    "MCFG-ECAM"
                } else {
                    "Port-0xCF8"
                }
            );
            for d in pci_devs {
                let name = lookup_device_name(d.vendor_id, d.device_id)
                    .unwrap_or_else(|| class_short_name(d.class, d.subclass, d.prog_if));
                let _ = writeln!(
                    out,
                    "  {:04X}:{:02X}:{:02X}.{} {:04X}:{:04X} [{:02X}{:02X}:{:02X}] {} {} (BAR0=0x{:X}{})",
                    d.bdf.seg,
                    d.bdf.bus,
                    d.bdf.dev,
                    d.bdf.func,
                    d.vendor_id,
                    d.device_id,
                    d.class,
                    d.subclass,
                    d.prog_if,
                    vendor_short_name(d.vendor_id),
                    name,
                    d.bars[0].base_u64(),
                    if d.bar_sizing_skipped { ", RO" } else { "" }
                );
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "pci -v" | "lspci -v" => {
            use ferrum_hal::bus::pci_ids::{class_short_name, lookup_device_name};
            use ferrum_hal::bus::pci_scan::PciBar;
            let _ = writeln!(
                out,
                "[PCI -v] {} functions ({}):",
                pci_devs.len(),
                if pci_used_ecam {
                    "MCFG-ECAM"
                } else {
                    "Port-0xCF8"
                }
            );
            for d in pci_devs {
                let name = lookup_device_name(d.vendor_id, d.device_id)
                    .unwrap_or_else(|| class_short_name(d.class, d.subclass, d.prog_if));
                let _ = writeln!(
                    out,
                    "  {:02X}:{:02X}.{} {:04X}:{:04X} {} cmd=0x{:04X} pin={} line={} caps=[PM:{} MSI:{} MSIX:{} PCIe:{}]",
                    d.bdf.bus,
                    d.bdf.dev,
                    d.bdf.func,
                    d.vendor_id,
                    d.device_id,
                    name,
                    d.command,
                    d.irq_pin,
                    d.irq_line,
                    d.caps.pm.map_or("no", |_| "yes"),
                    d.caps.msi.map_or("no", |m| if m.is_64bit { "64b" } else { "32b" }),
                    d.caps.msix.map_or("no", |_| "yes"),
                    d.caps.pcie.map_or("no", |_| "yes"),
                );
                for (bi, bar) in d.bars.iter().enumerate() {
                    match *bar {
                        PciBar::None => {}
                        PciBar::Io { base, size } => {
                            let _ =
                                writeln!(out, "    BAR{}: I/O 0x{:X} (size={} B)", bi, base, size);
                        }
                        PciBar::Mem32 {
                            base,
                            size,
                            prefetchable,
                        } => {
                            let _ = writeln!(
                                out,
                                "    BAR{}: Mem32 0x{:X} (size={} B, pref={})",
                                bi, base, size, prefetchable
                            );
                        }
                        PciBar::Mem64 {
                            base,
                            size,
                            prefetchable,
                        } => {
                            let _ = writeln!(
                                out,
                                "    BAR{}: Mem64 0x{:X} (size={} B, pref={})",
                                bi, base, size, prefetchable
                            );
                        }
                    }
                }
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "usb" | "lsusb" => {
            let _ = writeln!(
                out,
                "[USB] {} controller(s), {} enumerated device(s):",
                usb_sub.controllers.len(),
                usb_sub.total_devices()
            );
            for (ci, hc) in usb_sub.controllers.iter().enumerate() {
                let irq_str = match hc.irq.mode {
                    crate::arch::pci_irq::PciIrqMode::Msi { vector } => {
                        alloc::format!(
                            "MSI 0x{:02X} (hits={})",
                            vector,
                            crate::arch::irq::pci_irq_count(vector)
                        )
                    }
                    crate::arch::pci_irq::PciIrqMode::MsiX { vector } => {
                        alloc::format!(
                            "MSIX 0x{:02X} (hits={})",
                            vector,
                            crate::arch::irq::pci_irq_count(vector)
                        )
                    }
                    crate::arch::pci_irq::PciIrqMode::IoApicGsi { gsi, vector, .. } => {
                        alloc::format!(
                            "GSI {}->0x{:02X} (hits={})",
                            gsi,
                            vector,
                            crate::arch::irq::pci_irq_count(vector)
                        )
                    }
                    crate::arch::pci_irq::PciIrqMode::PolledFallback => {
                        alloc::string::String::from("polled")
                    }
                    crate::arch::pci_irq::PciIrqMode::None => alloc::string::String::from("none"),
                };
                let _ = writeln!(
                    out,
                    "  HC{} {} [{:02X}:{:02X}.{}] {:04X}:{:04X} BAR0=0x{:X} ports={} irq={} (handoffs={} fail={})",
                    ci,
                    hc.kind.as_str(),
                    hc.bdf.bus,
                    hc.bdf.dev,
                    hc.bdf.func,
                    hc.vendor_id,
                    hc.device_id,
                    hc.mmio_base,
                    hc.controller.as_controller().port_count(),
                    irq_str,
                    hc.inventory.companion_handoffs,
                    hc.inventory.failed_ports,
                );
                for d in hc.inventory.as_slice() {
                    let mut rbuf = [0u8; 24];
                    let rpath = crate::drivers::usb::format_route_path(d.route, &mut rbuf);
                    let kbd_tag = if usb_sub.is_bound_keyboard(ci, d.address) {
                        " [KBD]"
                    } else {
                        ""
                    };
                    let _ = writeln!(
                        out,
                        "    {} -> Addr {} [{}] {:04X}:{:04X} {} mps={}{} tt=A{}:P{} | '{}' '{}'",
                        rpath,
                        d.address,
                        d.speed.as_str(),
                        d.vendor_id,
                        d.product_id,
                        d.iface_class.as_str(),
                        d.max_packet0,
                        kbd_tag,
                        d.route.tt_hub_addr,
                        d.route.tt_port,
                        d.manufacturer_str(),
                        d.product_str()
                    );
                }
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "usb --ports" => {
            for (ci, hc) in usb_sub.controllers.iter().enumerate() {
                let c = hc.controller.as_controller();
                let _ = writeln!(
                    out,
                    "[USB] HC{} {} ({} ports):",
                    ci,
                    hc.kind.as_str(),
                    c.port_count()
                );
                for p in 1..=c.port_count() {
                    let st = c.port_status(p);
                    let _ = writeln!(
                        out,
                        "  P{}: conn={} en={} pwr={} rst={} owner_comp={} speed={:?}",
                        p,
                        st.connected,
                        st.enabled,
                        st.powered,
                        st.reset,
                        st.owner_companion,
                        st.speed_hint
                    );
                }
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "usb --rescan" => {
            emit_msg(tty_srv, "[USB] Triggering live root-port rescan...\n");
            ShellAction::RescanUsb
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
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "fps 60" => {
            emit_msg(tty_srv, "[FPS] mode=60 (16667 us deadline)\n");
            ShellAction::SetFpsMode(FpsPacingMode::Hz60)
        }
        "fps 120" => {
            emit_msg(tty_srv, "[FPS] mode=120 (8333 us deadline)\n");
            ShellAction::SetFpsMode(FpsPacingMode::Hz120)
        }
        "fps 240" => {
            emit_msg(tty_srv, "[FPS] mode=240 (4167 us deadline)\n");
            ShellAction::SetFpsMode(FpsPacingMode::Hz240)
        }
        "fps max" => {
            emit_msg(tty_srv, "[FPS] mode=max (uncapped)\n");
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
            emit_msg(tty_srv, out.as_str());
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
            emit_msg(tty_srv, out.as_str());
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
            emit_msg(tty_srv, out.as_str());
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
            let _ = write!(out, "[ORDERS 4K..16M]");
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
                "[PAGING] active={} CR3=0x{:X} 2M={} 4K={} pt_frames={} FB_PAT_WC={} W^X={} RWX:{} null_guard={} stack_guard={} | reclaimed_acpi={} pg ({} KiB)",
                kpi.paging.active,
                kpi.paging.cr3,
                kpi.paging.mapped_2m_pages,
                kpi.paging.mapped_4k_pages,
                kpi.paging.pt_frames_used,
                kpi.paging.fb_pat_wc_active,
                kpi.paging.wx_active,
                kpi.paging.rwx_pages,
                kpi.paging.null_guard_unmapped,
                kpi.paging.stack_guard_unmapped,
                reclaimed_acpi_pages,
                reclaimed_acpi_pages.saturating_mul(4)
            );
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            let (stack_bytes, guard_bytes) = {
                extern "C" {
                    static __stack_guard_page: u8;
                    static __stack_bottom: u8;
                    static __stack_top: u8;
                }
                let guard = core::ptr::addr_of!(__stack_guard_page) as u64;
                let bottom = core::ptr::addr_of!(__stack_bottom) as u64;
                let top = core::ptr::addr_of!(__stack_top) as u64;
                (top.saturating_sub(bottom), bottom.saturating_sub(guard))
            };
            #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
            let (stack_bytes, guard_bytes) = (16 * 1024u64, 4 * 1024u64);
            let _ = writeln!(
                out,
                "[RECLAIM] total={} KiB (acpi={} KiB, boot_code={} KiB, boot_data={} KiB [{}])",
                kpi.reclaim.total_pages().saturating_mul(4),
                kpi.reclaim.acpi_pages.saturating_mul(4),
                kpi.reclaim.boot_code_pages.saturating_mul(4),
                kpi.reclaim.boot_data_pages.saturating_mul(4),
                if kpi.reclaim.boot_data_done {
                    "done"
                } else {
                    "deferred-audio"
                }
            );
            let _ = writeln!(
                out,
                "[STACK] kernel={} KiB ({} B) | guard={} KiB ({} B, unmapped={})",
                stack_bytes / 1024,
                stack_bytes,
                guard_bytes / 1024,
                guard_bytes,
                kpi.paging.stack_guard_unmapped
            );
            if kpi.bsp_stack.valid || kpi.ist1_stack.valid {
                let _ = writeln!(
                    out,
                    "[STACK] BSP={}/{} B (headroom={} B) | IST1={}/{} B (headroom={} B)",
                    kpi.bsp_stack.used_bytes,
                    kpi.bsp_stack.total_bytes,
                    kpi.bsp_stack.free_headroom_bytes,
                    kpi.ist1_stack.used_bytes,
                    kpi.ist1_stack.total_bytes,
                    kpi.ist1_stack.free_headroom_bytes
                );
            }
            emit_msg(tty_srv, out.as_str());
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
            emit_msg(tty_srv, out.as_str());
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
            emit_msg(tty_srv, out.as_str());
            ShellAction::RefreshPanel
        }
        "idt" => {
            emit_msg(tty_srv, "[IDT] 256 gates loaded | IST1=32KiB (DF/NMI/MC/PF/GP) | GDT/TSS active | IRQs: 0x27/0x2F(PIC), 0x30(Timer), 0xFE(Err), 0xFF(Spur)\n");
            ShellAction::None
        }
        "acpi" => {
            let acpi = crate::arch::acpi::info();
            let oem = core::str::from_utf8(&acpi.oem_id)
                .unwrap_or("??????")
                .trim();
            let _ = writeln!(
                out,
                "[ACPI] valid={} rev={} root={} OEM='{}' tables={} reclaimed_acpi={} pg ({} KiB)",
                acpi.valid,
                acpi.rsdp_revision,
                if acpi.used_xsdt { "XSDT" } else { "RSDT" },
                oem,
                acpi.table_count,
                reclaimed_acpi_pages,
                reclaimed_acpi_pages.saturating_mul(4)
            );
            if acpi.table_count > 0 {
                let _ = write!(out, "  tables:");
                for sig in &acpi.table_sigs[..acpi.table_count] {
                    let s = core::str::from_utf8(sig).unwrap_or("????");
                    let _ = write!(out, " {}", s);
                }
                let _ = writeln!(out);
            }
            let _ = write!(
                out,
                "  MADT  : LAPIC=0x{:X} CPUs={}/{}",
                acpi.lapic_phys, acpi.enabled_cpu_count, acpi.cpu_count
            );
            if acpi.cpu_count > 0 {
                let _ = write!(out, " [apic_ids:");
                for c in &acpi.cpus[..acpi.cpu_count] {
                    let _ = write!(out, " {}{}", c.apic_id, if c.enabled { "" } else { "!" });
                }
                let _ = write!(out, "]");
            }
            let _ = writeln!(out);
            for (i, io) in acpi.ioapics[..acpi.ioapic_count].iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  IOAPIC[{}]: id={} mmio=0x{:X} gsi_base={}",
                    i, io.id, io.mmio_phys, io.gsi_base
                );
            }
            if acpi.iso_count > 0 {
                let _ = write!(out, "  ISOs  :");
                for iso in &acpi.isos[..acpi.iso_count] {
                    let _ = write!(
                        out,
                        " IRQ{}->GSI{}(0x{:X})",
                        iso.source_irq, iso.gsi, iso.flags
                    );
                }
                let _ = writeln!(out);
            }
            if acpi.fadt.present {
                let _ = writeln!(
                    out,
                    "  FADT  : rev={} SCI={} PM_TMR=0x{:X}({}b) PM1a=0x{:X} PM1b=0x{:X} S5={:?}/{:?} RST={:?}(0x{:02X})",
                    acpi.fadt.revision,
                    acpi.fadt.sci_irq,
                    acpi.fadt.pm_tmr_port,
                    if acpi.fadt.pm_tmr_32bit { 32 } else { 24 },
                    acpi.fadt.pm1a_cnt_port,
                    acpi.fadt.pm1b_cnt_port,
                    acpi.fadt.s5_slp_typa,
                    acpi.fadt.s5_slp_typb,
                    acpi.fadt.reset_reg.map(|r| (r.space, r.address)),
                    acpi.fadt.reset_value
                );
            }
            if acpi.hpet.present {
                let _ = writeln!(
                    out,
                    "  HPET  : mmio=0x{:X} comps={} 64bit={} min_tick={}",
                    acpi.hpet.mmio_phys,
                    acpi.hpet.comparator_count,
                    acpi.hpet.counter_64bit,
                    acpi.hpet.min_tick
                );
            }
            for (i, seg) in acpi.mcfg[..acpi.mcfg_count].iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  MCFG[{}]: ecam=0x{:X} seg={} bus={}..{}",
                    i, seg.ecam_phys, seg.segment, seg.start_bus, seg.end_bus
                );
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "timer" | "irq" | "uptime" => {
            let t = crate::arch::timer::info();
            let ticks_ms = crate::arch::irq::timer_ticks_ms();
            let rdtsc_ms = if tsc_hz > 0 {
                #[cfg(target_arch = "x86_64")]
                let now_tsc = unsafe { core::arch::x86_64::_rdtsc() };
                #[cfg(not(target_arch = "x86_64"))]
                let now_tsc = 0u64;
                let dt = now_tsc.wrapping_sub(boot_tsc);
                ((dt as u128).saturating_mul(1_000) / tsc_hz as u128) as u64
            } else {
                0
            };
            let if_flag = if crate::arch::interrupts_enabled() {
                1
            } else {
                0
            };
            let _ = writeln!(
                out,
                "[TIMER] src={} HPET={}({} Hz) LAPIC_bus={} Hz ticks_per_ms={} target={} Hz IF={}",
                t.source.label(),
                t.hpet_present,
                t.hpet_freq_hz,
                t.lapic_bus_hz,
                t.lapic_ticks_per_ms,
                t.target_hz,
                if_flag
            );
            let _ = writeln!(
                out,
                "[IRQ  ] timer_ticks_ms={} rdtsc_ms={} apic_spurious={} apic_errors={} pic_spurious={}",
                ticks_ms,
                rdtsc_ms,
                crate::arch::irq::apic_spurious_count(),
                crate::arch::irq::apic_error_count(),
                crate::arch::irq::pic_spurious_count()
            );
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "reboot" => {
            emit_msg(tty_srv, "[POWER] Syncing VFS/storage & rebooting...\n");
            ShellAction::Reboot
        }
        "poweroff" | "shutdown" => {
            emit_msg(
                tty_srv,
                "[POWER] Syncing VFS/storage & ACPI S5 poweroff...\n",
            );
            ShellAction::PowerOff
        }
        "audio" => {
            emit_msg(tty_srv, "[AUDIO] HDA one-shot handoff ready (ur=0)\n");
            ShellAction::None
        }
        "tty" => {
            let _ = writeln!(
                out,
                "[TTY] Rex session server active | clients: ForgeGlass, COM1 | scrollback_lines={} scrollback_bytes={} max_lines={} history_entries={} (max={}) session_state={:?}",
                tty_srv.line_count(),
                tty_srv.buffered_bytes(),
                tty_srv.max_scrollback_lines(),
                tty_srv.ldisc.history_len(),
                MAX_HISTORY,
                tty_srv.session_state(),
            );
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "history" => {
            if tty_srv.ldisc.history_len() == 0 {
                let _ = writeln!(out, "[HISTORY] (empty)");
            } else {
                for (idx, entry) in tty_srv.ldisc.iter_history().enumerate() {
                    let _ = writeln!(out, "  {:>2}: {}", idx + 1, entry);
                }
            }
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "clear" => {
            tty_srv.clear_scrollback();
            serial_write_str("\x1b[2J\x1b[H");
            ShellAction::Clear
        }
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
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "gpu slide" => {
            emit_msg(tty_srv, "[GPU] Replaying magnetic slide-in...\n");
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
                emit_msg(tty_srv, out.as_str());
            }
            #[cfg(not(any(feature = "target-a1278", feature = "target-a1425")))]
            {
                emit_msg(
                    tty_srv,
                    "[GPU] gen7-3plane-dry-run: n/a on Broadwell target\n",
                );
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
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
        "light auto" => {
            emit_msg(tty_srv, "[LIGHT] auto (CMOS-RTC)\n");
            ShellAction::SetLightOverride(None)
        }
        "trap bp" => {
            emit_msg(
                tty_srv,
                "[TRAP] Triggering #BP (blue 256x256 cursor crab)...\n",
            );
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            unsafe {
                core::arch::asm!("int3", options(nomem, nostack));
            }
            ShellAction::None
        }
        "trap panic" => {
            emit_msg(
                tty_srv,
                "[TRAP] Triggering panic! (yellow 256x256 cursor crab)...\n",
            );
            panic!("Manueller TTY-Befehl: trap panic");
        }
        "trap gp" => {
            emit_msg(
                tty_srv,
                "[TRAP] Triggering #GP (purple 256x256 cursor crab)...\n",
            );
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            unsafe {
                let bad_ptr = 0xDEAD_BEEF_0000_0000u64 as *const u64;
                let _ = core::ptr::read_volatile(bad_ptr);
            }
            ShellAction::None
        }
        "trap pf" => {
            emit_msg(
                tty_srv,
                "[TRAP] Triggering #PF NULL-GUARD (purple 256x256 cursor crab)...\n",
            );
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            unsafe {
                let null_ptr = core::ptr::null::<u64>();
                let _ = core::ptr::read_volatile(null_ptr);
            }
            ShellAction::None
        }
        _ => {
            if let Some(arg) = cmd.strip_prefix("gpt ") {
                crate::drivers::storage::format_gpt(storage, arg.trim(), &mut out);
                emit_msg(tty_srv, out.as_str());
                return ShellAction::None;
            }
            if let Some(arg) = cmd.strip_prefix("blk read ") {
                let mut parts = arg.split_whitespace();
                if let (Some(spec), Some(lba_s)) = (parts.next(), parts.next()) {
                    if let Ok(lba) = lba_s.parse::<u64>() {
                        let cnt = parts
                            .next()
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(1);
                        crate::drivers::storage::cmd_read_hex(
                            storage, usb_sub, spec, lba, cnt, *plat, &mut out,
                        );
                        emit_msg(tty_srv, out.as_str());
                        return ShellAction::None;
                    }
                }
            }
            if let Some(arg) = cmd.strip_prefix("blk unlock-test ") {
                crate::drivers::storage::cmd_unlock_test(storage, arg.trim(), &mut out);
                emit_msg(tty_srv, out.as_str());
                return ShellAction::None;
            }
            if let Some(arg) = cmd.strip_prefix("blk test-write ") {
                let mut parts = arg.split_whitespace();
                if let Some(spec) = parts.next() {
                    let lba = parts
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    crate::drivers::storage::cmd_test_write(
                        storage, usb_sub, spec, lba, *plat, &mut out,
                    );
                    emit_msg(tty_srv, out.as_str());
                    return ShellAction::None;
                }
            }
            if let Some(arg) = cmd.strip_prefix("kbd layout ") {
                let pol = match arg.trim() {
                    "auto" | "auto-de" => Some(crate::input::LayoutPolicy::AutoDe),
                    "de" => Some(crate::input::LayoutPolicy::Fixed(
                        crate::input::KeyboardLayoutKind::DeIso,
                    )),
                    "mac-de" | "mac" => Some(crate::input::LayoutPolicy::Fixed(
                        crate::input::KeyboardLayoutKind::MacDeIso,
                    )),
                    "us" => Some(crate::input::LayoutPolicy::Fixed(
                        crate::input::KeyboardLayoutKind::UsAnsi,
                    )),
                    _ => None,
                };
                if let Some(p) = pol {
                    input_sys.layout_policy = p;
                    let _ = writeln!(out, "[KBD] layout set to '{}'", arg.trim());
                    emit_msg(tty_srv, out.as_str());
                    return ShellAction::None;
                }
            }
            if let Some(arg) = cmd.strip_prefix("kbd rate ") {
                let mut parts = arg.split_whitespace();
                if let (Some(ds), Some(is)) = (parts.next(), parts.next()) {
                    if let (Ok(d), Ok(iv)) = (ds.parse::<u32>(), is.parse::<u32>()) {
                        let d = d.clamp(150, 1_000);
                        let iv = iv.clamp(15, 250);
                        input_sys.repeat.set_rates(d, iv);
                        let _ =
                            writeln!(out, "[KBD] repeat set to delay={}ms interval={}ms", d, iv);
                        emit_msg(tty_srv, out.as_str());
                        return ShellAction::None;
                    }
                }
            }
            if let Some(arg) = cmd.strip_prefix("dmesg --save") {
                let target_path = if arg.trim().is_empty() {
                    "/mnt/data/dmesg.log"
                } else {
                    arg.trim()
                };
                let mut log_buf = String::new();
                for line in tty_srv.iter_recent_lines(512) {
                    let _ = writeln!(log_buf, "{}", line);
                }
                #[cfg(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))]
                match crate::shell::bootchart::save_dmesg_to_vfs(
                    target_path,
                    log_buf.as_bytes(),
                    vfs,
                    storage,
                    usb_sub,
                    *plat,
                ) {
                    Ok(bytes) => {
                        let _ = writeln!(out, "[DMESG] saved {} B -> {}", bytes, target_path);
                    }
                    Err(e) => {
                        let _ = writeln!(
                            out,
                            "[DMESG-ERR] save '{}' rejected: {}",
                            target_path,
                            e.as_str()
                        );
                    }
                }
                #[cfg(not(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                )))]
                {
                    let _ = (target_path, log_buf);
                    let _ = writeln!(out, "[DMESG] disabled in featureless build");
                }
                emit_msg(tty_srv, out.as_str());
                return ShellAction::None;
            }
            if let Some(arg) = cmd.strip_prefix("light time ") {
                if let Some((h, m)) = parse_hh_mm(arg.trim()) {
                    let _ = writeln!(out, "[LIGHT] override {:02}:{:02}", h, m);
                    emit_msg(tty_srv, out.as_str());
                    return ShellAction::SetLightOverride(Some((h, m)));
                }
            }
            let _ = writeln!(out, "[ERR] Unknown command: '{}' (try 'help')", cmd);
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
    }
}
