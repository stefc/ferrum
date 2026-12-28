//! Schlanker Shell-Befehlsdispatcher (`v0.11.0`):
//! - Leitet sämtliche per `__discover` registrierten Ring-3-Befehle (`coreutils`, `fsutils`,
//!   `kbdutils`, `hudutils`) direkt **ohne `run`** über `ActiveShellContextGuard` +
//!   `Phase-A`-`KernelService`-Gateways („Pseudo-Inboxes“) in Ring 3 aus.
//! - Behält ausschließlich privilegierte Ring-0-Builtins, Bus-/Hardware-Inspektoren und
//!   Kernel-Traps (`utils`, `run`, `ps`, `capls`, `ipctrace`, `ipcbench`, `pci`, `usb`,
//!   `lsblk`, `gpt`, `blk`, `ptwalk`, `cpuid`, `msr`, `xxd`, `elfinfo`, `battery`, `smc`, `trap`).

use alloc::string::String;
use core::fmt::Write;

use ferrum_common::BootInfo;
use ferrum_hal::clock::{LocalDateTime, SolarDayState, UtcDateTime};
#[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
use ferrum_hal::gpu::Gen7BatchValidator;
use ferrum_hal::gpu::{GpuProbeInfo, LightingRig};
use ferrum_hal::nvram::GeoReadResult;

use crate::graphics::diag::MemoryMapSummary;
use crate::ipc::gateways::ActiveShellContextGuard;
use crate::ipc::services::PendingShellAction;
use crate::proc::sched_proc::Ring3RunOutcome;
use crate::shell::registry::RegisteredCommand;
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

/// Aktion, die der Hauptloop nach einem Shell-Befehl ausführen soll.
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

/// Gebündelter Ausführungskontext für die Diagnose-Shell & Ring-0-Pseudo-Inboxes.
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

fn translate_pending_action(act: PendingShellAction) -> ShellAction {
    match act {
        PendingShellAction::None => ShellAction::None,
        PendingShellAction::ReplaySlide => ShellAction::ReplaySlide,
        PendingShellAction::SetLightOverride(ov) => ShellAction::SetLightOverride(ov),
        PendingShellAction::SetFpsMode(0) => ShellAction::SetFpsMode(FpsPacingMode::Hz60),
        PendingShellAction::SetFpsMode(1) => ShellAction::SetFpsMode(FpsPacingMode::Hz120),
        PendingShellAction::SetFpsMode(2) => ShellAction::SetFpsMode(FpsPacingMode::Hz240),
        PendingShellAction::SetFpsMode(_) => ShellAction::SetFpsMode(FpsPacingMode::Uncapped),
        PendingShellAction::Clear => ShellAction::Clear,
        PendingShellAction::RefreshPanel => ShellAction::RefreshPanel,
        PendingShellAction::Reboot => ShellAction::Reboot,
        PendingShellAction::PowerOff => ShellAction::PowerOff,
    }
}

/// Führt einen dynamisch über `__discover` registrierten Ring-3-Befehl direkt ohne `run` aus.
#[inline(never)]
fn execute_registered_ring3_command<F: FnMut(&str)>(
    reg_cmd: &RegisteredCommand,
    verb: &str,
    args: &str,
    ctx: &mut ShellContext<'_>,
    serial_write_str: &mut F,
) -> ShellAction {
    let cwd = String::from(ctx.vfs.cwd());
    let tsc_hz = ctx.tsc_hz;

    let run_res = {
        // SAFETY: `ctx` wird erst nach dem Drop von `_guard` wieder berührt.
        let _guard = unsafe { ActiveShellContextGuard::enter(ctx) };
        crate::shell::proc_cmds::run_elf_applet_with_args(
            reg_cmd.elf_id,
            reg_cmd.applet_idx,
            reg_cmd.effective_caps,
            verb,
            args,
            &cwd,
            true,
            false,
        )
    };

    match run_res {
        Ok((Ring3RunOutcome::Exited(_code), captured, pending_act, _ticks)) => {
            let act = translate_pending_action(pending_act);
            if matches!(act, ShellAction::Clear) {
                serial_write_str("\x1b[2J\x1b[H");
            }
            if !captured.is_empty() {
                serial_write_str(&captured);
                ctx.tty_srv.push_log_str(&captured);
            }
            act
        }
        Ok((Ring3RunOutcome::Faulted(fi), captured, _act, ticks)) => {
            if !captured.is_empty() {
                serial_write_str(&captured);
                ctx.tty_srv.push_log_str(&captured);
            }
            let us = if tsc_hz > 0 {
                ((ticks as u128).saturating_mul(1_000_000) / tsc_hz as u128) as u64
            } else {
                0
            };
            let mut msg = String::new();
            let _ = writeln!(
                msg,
                "[PROC] '{}' isolated Ring-3 fault: vec={} err=0x{:X} cr2=0x{:X} rip=0x{:X} ({} us, 0 kernel impact)",
                verb, fi.vector, fi.error_code, fi.cr2, fi.rip, us
            );
            serial_write_str(&msg);
            ctx.tty_srv.push_log_str(&msg);
            ShellAction::None
        }
        Ok((Ring3RunOutcome::NotRunnable, _, _, _)) => {
            let mut msg = String::new();
            let _ = writeln!(msg, "[PROC] '{}' nicht ausfuehrbar", verb);
            serial_write_str(&msg);
            ctx.tty_srv.push_log_str(&msg);
            ShellAction::None
        }
        Err(e) => {
            let mut msg = String::new();
            let _ = writeln!(msg, "[PROC] '{}': {}", verb, e);
            serial_write_str(&msg);
            ctx.tty_srv.push_log_str(&msg);
            ShellAction::None
        }
    }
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
    let cmd = raw_line.trim();
    if cmd.is_empty() {
        return ShellAction::None;
    }

    // 1. Direkter Ring-3-Utility-Dispatch ohne `run` für alle per `__discover` gemeldeten Befehle!
    let (verb, args) = match cmd.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (cmd, ""),
    };
    if let Some(reg_cmd) = crate::shell::registry::COMMAND_REGISTRY.lock().lookup(verb) {
        return execute_registered_ring3_command(&reg_cmd, verb, args, ctx, &mut serial_write_str);
    }

    let ShellContext {
        gpu_info,
        pipe_state,
        rtc_now,
        solar_state,
        tsc_hz,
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
        input_sys,
        tty_srv,
        ..
    } = ctx;
    let gpu_info = *gpu_info;
    let pipe_state = *pipe_state;
    let rtc_now = *rtc_now;
    let solar_state = *solar_state;
    let tsc_hz = *tsc_hz;
    let light_override = *light_override;
    let fps_mode = *fps_mode;
    let current_fps = *current_fps;
    let current_frame_us = *current_frame_us;
    let pci_devs = *pci_devs;
    let pci_used_ecam = *pci_used_ecam;
    let pci_bus = *pci_bus;
    let smc_snapshot = *smc_snapshot;
    let input_sys: &mut crate::input::InputSubsystem = input_sys;
    let tty_srv: &mut TtySessionServer = tty_srv;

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
            if let Some(arg) = cmd.strip_prefix("light time ") {
                if let Some((h, m)) = parse_hh_mm(arg.trim()) {
                    let _ = writeln!(out, "[LIGHT] override {:02}:{:02}", h, m);
                    emit_msg(tty_srv, out.as_str());
                    return ShellAction::SetLightOverride(Some((h, m)));
                }
            }
            let _ = writeln!(
                out,
                "[ERR] Unknown command: '{}' (try 'help' or 'utils')",
                cmd
            );
            emit_msg(tty_srv, out.as_str());
            ShellAction::None
        }
    }
}
