//! Minimaler Ring-0-Shell-Befehlsdispatcher (`v0.11.0`, 8 Ring-3-Utilities):
//! - Leitet **sämtliche** per `__discover` registrierten Ring-3-Befehle (`coreutils`, `shellutils`,
//!   `procutils`, `fsutils`, `hwutils`, `cpuutils`, `kbdutils`, `hudutils`) direkt **ohne `run`**
//!   über `ActiveShellContextGuard` + `Phase-A`-`KernelService`-Gateways („Pseudo-Inboxes“) aus.
//! - Behält in Ring 0 ausschließlich `run` und `trap bp|panic|gp|pf` (neben `watch`,
//!   Dateiumleitungen `>`/`>>` und Vim-`:`-Befehlen in `hud/dispatch.rs`) — **ohne** Ring-0-Fallback.

use alloc::string::String;
use core::fmt::Write;

use ferrum_common::BootInfo;
use ferrum_hal::clock::{LocalDateTime, SolarDayState, UtcDateTime};
use ferrum_hal::gpu::GpuProbeInfo;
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
    /// Fragt interaktiv im Shell-Loop `Reboot now? (y/n)` ab (z. B. am Ende von `install`).
    ConfirmReboot,
    /// Synchronisiert VFS & Storage (`FLUSH` + `NVMe CC.SHN`) und schaltet per ACPI S5 aus.
    PowerOff,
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
        PendingShellAction::RescanUsb => ShellAction::RescanUsb,
        PendingShellAction::Reboot => ShellAction::Reboot,
        PendingShellAction::ConfirmReboot => ShellAction::ConfirmReboot,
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

    let (verb, args) = match cmd.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (cmd, ""),
    };

    // 1. Expliziter `run <cmd|util applet> [args...]`-Start mit aktivem `ActiveShellContextGuard`!
    if verb == "run" {
        let cwd = String::from(ctx.vfs.cwd());
        let tsc_hz = ctx.tsc_hz;
        let (out_str, pending_act) = {
            // SAFETY: `ctx` wird erst nach dem Drop von `_guard` wieder berührt.
            let _guard = unsafe { ActiveShellContextGuard::enter(ctx) };
            crate::shell::proc_cmds::execute_run_command(args, &cwd, tsc_hz)
        };
        let act = translate_pending_action(pending_act);
        if matches!(act, ShellAction::Clear) {
            serial_write_str("\x1b[2J\x1b[H");
        }
        if !out_str.is_empty() {
            serial_write_str(&out_str);
            ctx.tty_srv.push_log_str(&out_str);
        }
        return act;
    }

    // 2. Direkter Ring-3-Utility-Dispatch ohne `run` für alle per `__discover` gemeldeten Befehle!
    // Wichtig: Lock-Guard vor dem Ring-3-Aufruf explizit freigeben (sonst Deadlock bei `help`!).
    let reg_cmd = crate::shell::registry::COMMAND_REGISTRY.lock().lookup(verb);
    if let Some(reg_cmd) = reg_cmd {
        return execute_registered_ring3_command(&reg_cmd, verb, args, ctx, &mut serial_write_str);
    }

    // 3. Einziges verbleibendes Ring-0-Hardware-Builtin: Kernel-Traps (`trap bp|panic|gp|pf`).
    let mut emit_msg = |srv: &mut TtySessionServer, s: &str| {
        serial_write_str(s);
        srv.push_log_str(s);
    };

    match cmd {
        "trap bp" => {
            emit_msg(
                ctx.tty_srv,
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
                ctx.tty_srv,
                "[TRAP] Triggering panic! (yellow 256x256 cursor crab)...\n",
            );
            panic!("Manueller TTY-Befehl: trap panic");
        }
        "trap gp" => {
            emit_msg(
                ctx.tty_srv,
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
                ctx.tty_srv,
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
            let mut out = String::with_capacity(cmd.len() + 48);
            let _ = writeln!(
                out,
                "[ERR] Unknown command: '{}' (try 'help' or 'utils')",
                cmd
            );
            emit_msg(ctx.tty_srv, out.as_str());
            ShellAction::None
        }
    }
}
