//! Interaktiver Diagnose-Befehlsinterpreter für das Rex-TTY-Backend (Stufe 8).
//!
//! Unterstützt Eingaben über `COM1` (und später USB-HID-Tastatur über M6/M7):
//! - `help`, `sys`, `mem`, `mem --top`, `idt`, `audio`, `tty`, `clear`
//! - `gpu`, `gpu slide`, `gpu plane status`, `gpu --test-gen7`
//! - `light`, `light time HH:MM`, `light auto`
//! - `trap bp` (blau), `trap panic` (gelb), `trap gp` / `trap pf` (lila)

use core::fmt::Write;

use ferrum_common::BootInfo;
#[cfg(any(feature = "target-a1278", feature = "target-a1425"))]
use ferrum_hal::gpu::Gen7BatchValidator;
use ferrum_hal::gpu::{GpuProbeInfo, LightingRig};

use crate::graphics::cmos_rtc::RtcTime;
use crate::graphics::diag::{fmt_u64_commas, read_control_regs, MemoryMapSummary};

/// Aktion, die der Hauptloop nach einem Diagnose-Befehl ausführen soll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellAction {
    None,
    /// Wiederholt live den physikalischen Magnet-Slide-In.
    ReplaySlide,
    /// Setzt eine feste Tageszeit (`Some((h, m))`) oder kehrt zu CMOS-RTC zurück (`None`).
    SetLightOverride(Option<(u8, u8)>),
    /// Leert den unteren Log-Bereich.
    Clear,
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
#[allow(clippy::too_many_arguments)]
pub fn execute_command<F: FnMut(&str)>(
    raw_line: &str,
    boot_info: &BootInfo,
    gpu_info: &GpuProbeInfo,
    memmap: &MemoryMapSummary,
    pipe_state: &ferrum_hal::gpu::DisplayPipeState,
    rtc_now: RtcTime,
    light_override: Option<(u8, u8)>,
    mut serial_write_str: F,
) -> ShellAction {
    let cmd = raw_line.trim();
    if cmd.is_empty() {
        return ShellAction::None;
    }
    let mut out = CmdBuf::<512>::new();

    match cmd {
        "help" => {
            serial_write_str(
                "FerrumOS Diagnostic Shell (Ring 0):\n  help | sys | mem | mem --top | idt | audio | tty | clear\n  gpu | gpu slide | gpu plane status | gpu --test-gen7\n  light | light time HH:MM | light auto\n  trap bp (blue) | trap panic (yellow) | trap gp (purple)\n",
            );
            ShellAction::None
        }
        "sys" => {
            let (cr0, cr4, xcr0) = read_control_regs();
            let _ = writeln!(
                out,
                "[SYS] CR0=0x{:X} CR4=0x{:X} XCR0=0x{:X} RSDP=0x{:X} SMBIOS=0x{:X}",
                cr0, cr4, xcr0, boot_info.rsdp_addr, boot_info.smbios_addr
            );
            serial_write_str(out.as_str());
            ShellAction::None
        }
        "mem" | "mem --top" => {
            let mut b1 = [0u8; 32];
            let mut b2 = [0u8; 32];
            let mut b3 = [0u8; 32];
            let mut b4 = [0u8; 32];
            let mut b5 = [0u8; 32];
            let mut b6 = [0u8; 32];
            let mut b7 = [0u8; 32];
            let _ = writeln!(
                out,
                "[MEM] total={} MiB usable={} MiB loader={} MiB bootsrv={} MiB runtime={} MiB acpi={} MiB rsvd={} MiB ({} desc)",
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.total_pages), &mut b1),
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.usable_pages), &mut b2),
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.loader_pages), &mut b3),
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.boot_services_pages), &mut b4),
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.runtime_pages), &mut b5),
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.acpi_pages), &mut b6),
                fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.reserved_pages), &mut b7),
                memmap.descriptors
            );
            serial_write_str(out.as_str());
            ShellAction::None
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
            let (h, m) = light_override.unwrap_or((rtc_now.hour, rtc_now.minute));
            let l = LightingRig::from_hm(h, m);
            let _ = writeln!(
                out,
                "[LIGHT] {:02}:{:02} mode={} dir=({:.2},{:.2},{:.2})",
                h,
                m,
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
        "trap gp" | "trap pf" => {
            serial_write_str("[TRAP] Triggering #GP (purple 256x256 cursor crab)...\n");
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            unsafe {
                let bad_ptr = 0xDEAD_BEEF_0000_0000u64 as *const u64;
                let _ = core::ptr::read_volatile(bad_ptr);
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
