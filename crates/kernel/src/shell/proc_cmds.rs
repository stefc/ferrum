//! Microkernel-Introspektion (`run`, `ps`, `capls`, `ipctrace`, `ipcbench`) sowie
//! Boot-Time-Verifikation & Ring-3-Selbsttest von `/boot/efi/EFI/FERRUM/coreutils.elf`.

use alloc::string::String;
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use ferrum_common::uabi::{
    CAP_BIT_BENCH, CAP_BIT_CLOCK_PAGE, CAP_BIT_CPU_RO, CAP_BIT_DISCOVERY, CAP_BIT_HUD_CTRL,
    CAP_BIT_HUD_RO, CAP_BIT_HW_CTRL, CAP_BIT_HW_RO, CAP_BIT_KBD_CTRL, CAP_BIT_KBD_RO,
    CAP_BIT_MEM_RO, CAP_BIT_POWER_CTRL, CAP_BIT_PROC_CTRL, CAP_BIT_PROC_RO,
    CAP_BIT_STORAGE_INSTALL, CAP_BIT_SYSINFO_RO, CAP_BIT_TTY_CTRL, CAP_BIT_TTY_OUT,
    CAP_BIT_VFS_ADMIN, CAP_BIT_VFS_CHDIR, CAP_BIT_VFS_RO, CAP_BIT_VFS_RW, CAP_CLOCK_PAGE,
    CAP_CPU_INSPECT, CAP_DISCOVERY, CAP_HUD, CAP_HW, CAP_KBD, CAP_MEM_RO, CAP_POWER, CAP_PROC,
    CAP_SESSION_CTRL, CAP_STDIO, CAP_SYSINFO, CAP_VFS, CAP_VFS_ADMIN, CAP_VFS_CHDIR,
    DISCOVER_APPLET_NAME,
};

use crate::ipc::services::{
    IpcTraceEvent, IpcTraceKind, PendingShellAction, ACTIVE_DISCOVERY_STATE, ACTIVE_EXEC_STATE,
    USER_TTY_CAPTURE,
};
use crate::proc::elf_cache::{lookup_verified_elf, ElfObjectId, KernelFrameBackend};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use crate::proc::elf_cache::{verify_and_cache_elf, ElfCacheError};
use crate::proc::handle::{
    HandleEntry, HandleTable, KernelPageKind, KernelServiceKind, ProcessId, RIGHT_CALL,
    RIGHT_DELEGATE, RIGHT_EXEC, RIGHT_PULSE, RIGHT_READ, RIGHT_WRITE,
};
use crate::proc::sched_proc::{run_process_sync, Ring3RunOutcome, PROCESS_TABLE};
use crate::proc::table::{ProcessSummary, SpawnRequest};
use crate::shell::registry::{RegisteredCommand, RegisteredUtility, COMMAND_REGISTRY};

/// Standardverzeichnis signierter Multi-Entry-Ring-3-Utilities auf der Boot-ESP.
/// Primärer SSD-Installationspfad für signierte Ring-3-Utilities (`[UX-14]`).
pub const FERRUM_UTILS_SSD_ESP_DIR: &str = "/boot/efi/EFI/FerrumOS";
/// Fallback-USB-Pfad für signierte Ring-3-Utilities.
pub const FERRUM_UTILS_ESP_DIR: &str = "/boot/efi/EFI/FERRUM";

/// Standardpfad von `coreutils.elf` (für Kompatibilitäts-Abfragen).
#[allow(dead_code)]
pub const COREUTILS_ESP_PATH: &str = "/boot/efi/EFI/FERRUM/coreutils.elf";

/// Gecachte [`ElfObjectId`] von `coreutils.elf` (`0` = noch nicht geladen).
static COREUTILS_ELF_ID: AtomicU32 = AtomicU32::new(0);

/// Liefert die gecachte `ElfObjectId` von `coreutils.elf`, falls beim Boot verifiziert.
pub fn coreutils_elf_id() -> Option<ElfObjectId> {
    let raw = COREUTILS_ELF_ID.load(Ordering::Acquire);
    if raw == 0 {
        None
    } else {
        Some(ElfObjectId(raw))
    }
}

/// Formatiert eine `Rights`-Bitmaske kompakt als 6-Zeichen-Code (`CPRWDX`).
pub fn format_rights(rights: u16) -> [u8; 6] {
    [
        if (rights & RIGHT_CALL) != 0 {
            b'C'
        } else {
            b'-'
        },
        if (rights & RIGHT_PULSE) != 0 {
            b'P'
        } else {
            b'-'
        },
        if (rights & RIGHT_READ) != 0 {
            b'R'
        } else {
            b'-'
        },
        if (rights & RIGHT_WRITE) != 0 {
            b'W'
        } else {
            b'-'
        },
        if (rights & RIGHT_DELEGATE) != 0 {
            b'D'
        } else {
            b'-'
        },
        if (rights & RIGHT_EXEC) != 0 {
            b'X'
        } else {
            b'-'
        },
    ]
}

/// Formatiert die `ps`-Prozesstabelle rein funktional (unit-testbar ohne Hardware).
pub fn format_ps_table(
    summaries: &[ProcessSummary],
    total_spawns: u64,
    total_exits: u64,
    total_faults: u64,
    parked_rebirths: u64,
    out: &mut String,
) {
    let _ = writeln!(
        out,
        "[PS] PID:GEN   STATE     PRIO  PCID  CAPS   MEM    APPLET"
    );
    if summaries.is_empty() {
        let _ = writeln!(out, "     (keine aktiven oder geparkten Ring-3-Prozesse)");
    } else {
        for s in summaries {
            let name_len = s
                .applet_name
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(s.applet_name.len());
            let name = core::str::from_utf8(&s.applet_name[..name_len]).unwrap_or("?");
            let _ = writeln!(
                out,
                "     {:>3}:{:<4}  {:<8}  {:>2}/{:<2} {:>4}  {:>4}  {:>4}K  {}",
                s.id.slot,
                s.id.generation,
                s.state.as_str(),
                s.base_priority,
                s.effective_priority,
                s.pcid,
                s.handle_count,
                s.private_kib,
                name
            );
        }
    }
    let _ = writeln!(
        out,
        "  stats: spawns={} exits={} faults={} parked_rebirths={}",
        total_spawns, total_exits, total_faults, parked_rebirths
    );
}

/// Formatiert die `capls`-Capability-Liste eines Prozesses rein funktional.
pub fn format_capls_entries(pid: ProcessId, entries: &[(u32, HandleEntry)], out: &mut String) {
    let _ = writeln!(
        out,
        "[CAPLS] PID {}:{} ({} Capabilities)",
        pid.slot,
        pid.generation,
        entries.len()
    );
    if entries.is_empty() {
        let _ = writeln!(out, "        (keine offenen Handles)");
        return;
    }
    for &(slot, entry) in entries {
        let rbytes = format_rights(entry.rights());
        let rstr = core::str::from_utf8(&rbytes).unwrap_or("------");
        match entry {
            HandleEntry::Endpoint { target, .. } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> PID {}:{}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    target.slot,
                    target.generation
                );
            }
            HandleEntry::KernelService { kind, .. } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> {}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    kind.as_str()
                );
            }
            HandleEntry::ReadOnlyKernelPage { kind, .. } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> {}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    kind.as_str()
                );
            }
            HandleEntry::SharedMem { mem_id, .. } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> shmem#{}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    mem_id.0
                );
            }
            HandleEntry::VerifiedElf { elf_id, .. } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> elf#{}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    elf_id.0
                );
            }
            HandleEntry::ProcessControl { target } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> child {}:{}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    target.slot,
                    target.generation
                );
            }
            HandleEntry::ReplyCap { client, token } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> client {}:{} tok={}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    client.slot,
                    client.generation,
                    token
                );
            }
            HandleEntry::DeviceMmio {
                bdf,
                bar_idx,
                cache_wc,
                base_phys,
                page_count,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> bdf=0x{:04x} bar{} 0x{:X} ({}pg {})",
                    slot,
                    entry.kind_label(),
                    rstr,
                    bdf,
                    bar_idx,
                    base_phys,
                    page_count,
                    if cache_wc { "WC" } else { "UC" }
                );
            }
            HandleEntry::PciDevice {
                bdf,
                class_code,
                allowed_bars_mask,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> bdf=0x{:04x} class=0x{:06x} bars=0x{:02x}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    bdf,
                    class_code,
                    allowed_bars_mask
                );
            }
            HandleEntry::IrqControl {
                vector,
                bdf,
                level_triggered,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> vec=0x{:02x} bdf=0x{:04x} {}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    vector,
                    bdf,
                    if level_triggered { "level" } else { "edge" }
                );
            }
            HandleEntry::DmaPool {
                domain_id,
                bdf,
                max_pages,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> dom={} bdf=0x{:04x} max={}pg",
                    slot,
                    entry.kind_label(),
                    rstr,
                    domain_id,
                    bdf,
                    max_pages
                );
            }
            HandleEntry::DmaMem { dma_id, .. } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> dma#{}",
                    slot,
                    entry.kind_label(),
                    rstr,
                    dma_id
                );
            }
            HandleEntry::HeapPool { max_pages, .. } => {
                let _ = writeln!(
                    out,
                    "        [{:>2}] {:<13} [{}] -> max={}pg",
                    slot,
                    entry.kind_label(),
                    rstr,
                    max_pages
                );
            }
            HandleEntry::Empty => {}
        }
    }
}

/// Formatiert die `ipctrace`-Ringpuffer-Ansicht rein funktional.
pub fn format_ipctrace_ring(
    enabled: bool,
    events: &[Option<IpcTraceEvent>],
    count: usize,
    total_events: u64,
    tsc_hz: u64,
    out: &mut String,
) {
    let _ = writeln!(
        out,
        "[IPCTRACE] state={} shown={}/{} total={}",
        if enabled { "on" } else { "off" },
        count,
        crate::ipc::services::IPC_TRACE_CAP,
        total_events
    );
    if count == 0 {
        let _ = writeln!(out, "           (keine IPC-Ereignisse im Ringpuffer)");
        return;
    }
    for (idx, ev_opt) in events.iter().take(count).enumerate() {
        let Some(ev) = ev_opt else { continue };
        let ns = if tsc_hz > 0 {
            ((ev.duration_ticks as u128).saturating_mul(1_000_000_000) / tsc_hz as u128) as u64
        } else {
            0
        };
        let _ = writeln!(
            out,
            "  #{:<2} {:<5} caller={}:{} dst=0x{:X} op=0x{:X} rc={} dt={}ns ({} cyc)",
            idx,
            ev.kind.label(),
            ev.caller.slot,
            ev.caller.generation,
            ev.target_tag,
            ev.op_code,
            ev.status,
            ns,
            ev.duration_ticks
        );
    }
}

/// Installiert strikt minimale Capabilities in `handles` allein anhand der kryptografisch
/// signierten `CAP_BIT_*`-Bitmaske (`No Ambient Authority`, feste Slots aus `uabi.rs`).
pub fn install_caps_from_mask(handles: &mut HandleTable, caps_mask: u32) {
    if (caps_mask & CAP_BIT_TTY_OUT) != 0 {
        let _ = handles.insert_at(
            CAP_STDIO,
            HandleEntry::KernelService {
                kind: KernelServiceKind::TtyWriteOnly,
                rights: RIGHT_CALL | RIGHT_READ | RIGHT_WRITE,
            },
        );
    }
    if (caps_mask & CAP_BIT_MEM_RO) != 0 {
        let mut r = RIGHT_CALL | RIGHT_READ;
        if (caps_mask & CAP_BIT_BENCH) != 0 {
            r |= RIGHT_WRITE;
        }
        let _ = handles.insert_at(
            CAP_MEM_RO,
            HandleEntry::KernelService {
                kind: KernelServiceKind::HeapStatsReadOnly,
                rights: r,
            },
        );
    }
    if (caps_mask & CAP_BIT_CLOCK_PAGE) != 0 {
        let _ = handles.insert_at(
            CAP_CLOCK_PAGE,
            HandleEntry::ReadOnlyKernelPage {
                kind: KernelPageKind::ClockPage,
                rights: RIGHT_READ,
            },
        );
    }
    if (caps_mask & CAP_BIT_SYSINFO_RO) != 0 {
        let _ = handles.insert_at(
            CAP_SYSINFO,
            HandleEntry::KernelService {
                kind: KernelServiceKind::SysInfoReadOnly,
                rights: RIGHT_CALL | RIGHT_READ,
            },
        );
    }
    if (caps_mask & CAP_BIT_TTY_CTRL) != 0 {
        let _ = handles.insert_at(
            CAP_SESSION_CTRL,
            HandleEntry::KernelService {
                kind: KernelServiceKind::SessionControl,
                rights: RIGHT_CALL | RIGHT_WRITE,
            },
        );
    }
    if (caps_mask & (CAP_BIT_VFS_RO | CAP_BIT_VFS_RW)) != 0 {
        let mut r = RIGHT_CALL | RIGHT_READ;
        if (caps_mask & CAP_BIT_VFS_RW) != 0 {
            r |= RIGHT_WRITE;
        }
        let _ = handles.insert_at(
            CAP_VFS,
            HandleEntry::KernelService {
                kind: KernelServiceKind::VfsGateway,
                rights: r,
            },
        );
    }
    if (caps_mask & CAP_BIT_VFS_CHDIR) != 0 {
        let _ = handles.insert_at(
            CAP_VFS_CHDIR,
            HandleEntry::KernelService {
                kind: KernelServiceKind::VfsChdir,
                rights: RIGHT_CALL | RIGHT_WRITE,
            },
        );
    }
    if (caps_mask & CAP_BIT_VFS_ADMIN) != 0 {
        let _ = handles.insert_at(
            CAP_VFS_ADMIN,
            HandleEntry::KernelService {
                kind: KernelServiceKind::VfsAdmin,
                rights: RIGHT_CALL | RIGHT_WRITE,
            },
        );
    }
    if (caps_mask & (CAP_BIT_KBD_RO | CAP_BIT_KBD_CTRL)) != 0 {
        let mut r = RIGHT_CALL | RIGHT_READ;
        if (caps_mask & CAP_BIT_KBD_CTRL) != 0 {
            r |= RIGHT_WRITE;
        }
        let _ = handles.insert_at(
            CAP_KBD,
            HandleEntry::KernelService {
                kind: KernelServiceKind::KbdGateway,
                rights: r,
            },
        );
    }
    if (caps_mask & (CAP_BIT_HUD_RO | CAP_BIT_HUD_CTRL)) != 0 {
        let mut r = RIGHT_CALL | RIGHT_READ;
        if (caps_mask & CAP_BIT_HUD_CTRL) != 0 {
            r |= RIGHT_WRITE;
        }
        let _ = handles.insert_at(
            CAP_HUD,
            HandleEntry::KernelService {
                kind: KernelServiceKind::HudGateway,
                rights: r,
            },
        );
    }
    if (caps_mask & CAP_BIT_POWER_CTRL) != 0 {
        let _ = handles.insert_at(
            CAP_POWER,
            HandleEntry::KernelService {
                kind: KernelServiceKind::PowerControl,
                rights: RIGHT_CALL | RIGHT_WRITE,
            },
        );
    }
    if (caps_mask & CAP_BIT_DISCOVERY) != 0 {
        let _ = handles.insert_at(
            CAP_DISCOVERY,
            HandleEntry::KernelService {
                kind: KernelServiceKind::DiscoveryRegister,
                rights: RIGHT_CALL | RIGHT_WRITE,
            },
        );
    }
    if (caps_mask & (CAP_BIT_PROC_RO | CAP_BIT_PROC_CTRL)) != 0 {
        let mut r = RIGHT_CALL | RIGHT_READ;
        if (caps_mask & CAP_BIT_PROC_CTRL) != 0 {
            r |= RIGHT_WRITE;
        }
        let _ = handles.insert_at(
            CAP_PROC,
            HandleEntry::KernelService {
                kind: KernelServiceKind::ProcGateway,
                rights: r,
            },
        );
    }
    if (caps_mask & (CAP_BIT_HW_RO | CAP_BIT_HW_CTRL | CAP_BIT_STORAGE_INSTALL)) != 0 {
        let mut r = RIGHT_CALL | RIGHT_READ;
        if (caps_mask & CAP_BIT_HW_CTRL) != 0 {
            r |= RIGHT_WRITE;
        }
        if (caps_mask & CAP_BIT_STORAGE_INSTALL) != 0 {
            r |= crate::proc::handle::RIGHT_INSTALL;
            let _ = handles.insert_at(
                ferrum_common::uabi::CAP_DRV_HEAP_POOL,
                HandleEntry::HeapPool {
                    max_pages: 4096,
                    rights: RIGHT_CALL | RIGHT_READ | RIGHT_WRITE,
                },
            );
        }
        let _ = handles.insert_at(
            CAP_HW,
            HandleEntry::KernelService {
                kind: KernelServiceKind::HwGateway,
                rights: r,
            },
        );
    }
    if (caps_mask & CAP_BIT_CPU_RO) != 0 {
        let _ = handles.insert_at(
            CAP_CPU_INSPECT,
            HandleEntry::KernelService {
                kind: KernelServiceKind::CpuInspectGateway,
                rights: RIGHT_CALL | RIGHT_READ,
            },
        );
    }
}

/// Führt ein einzelnes Applet eines verifizierten Utility-ELFs synchron in Ring 3 aus
/// (ohne Pipe-`stdin`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn run_elf_applet_with_args(
    elf_id: ElfObjectId,
    applet_idx: u16,
    caps_mask: u32,
    verb: &str,
    args: &str,
    cwd: &str,
    capture_only: bool,
    echo_serial: bool,
) -> Result<(Ring3RunOutcome, String, PendingShellAction, u64), &'static str> {
    run_elf_applet_with_stdin(
        elf_id,
        applet_idx,
        caps_mask,
        verb,
        args,
        cwd,
        &[],
        capture_only,
        echo_serial,
    )
}

/// Führt ein einzelnes Applet eines verifizierten Utility-ELFs synchron in Ring 3 mit optionalem
/// Piped-`stdin` aus und liefert `(Ring3RunOutcome, TTY-Ausgabe, PendingShellAction, Ticks)`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn run_elf_applet_with_stdin(
    elf_id: ElfObjectId,
    applet_idx: u16,
    caps_mask: u32,
    verb: &str,
    args: &str,
    cwd: &str,
    stdin_bytes: &[u8],
    capture_only: bool,
    echo_serial: bool,
) -> Result<(Ring3RunOutcome, String, PendingShellAction, u64), &'static str> {
    let elf_obj = lookup_verified_elf(elf_id).ok_or("VerifiedElf nicht im Cache")?;
    if (applet_idx as usize) >= elf_obj.applets.len() {
        return Err("Applet-Index ausserhalb APP1");
    }

    let t0 = crate::platform::read_tsc();
    // Äußeren Exec-/TTY-Kontext sichern, damit geschachtelte Aufrufe (z. B. `ipcbench` aus `procutils`)
    // `verb`/`args`/`cwd`/`stdin`/`capture_only` und gepufferte Ausgaben nicht überschreiben.
    let saved_exec = core::mem::take(&mut *ACTIVE_EXEC_STATE.lock());
    let saved_cap = core::mem::take(&mut *USER_TTY_CAPTURE.lock());
    ACTIVE_EXEC_STATE
        .lock()
        .set_with_stdin(verb, args, cwd, stdin_bytes);
    {
        let mut cap = USER_TTY_CAPTURE.lock();
        cap.clear();
        cap.set_echo_serial(echo_serial);
        cap.set_capture_only(capture_only);
    }

    let pid = {
        let mut tbl = PROCESS_TABLE.lock();
        let mut backend = KernelFrameBackend;
        let pid = match tbl.spawn(
            SpawnRequest {
                elf: elf_obj,
                applet_idx,
                base_priority: 5,
                stack_pages_override: None,
                supervisor: None,
                has_supervisor_ctrl: false,
            },
            &mut backend,
        ) {
            Ok(pid) => pid,
            Err(e) => {
                drop(tbl);
                *ACTIVE_EXEC_STATE.lock() = saved_exec;
                *USER_TTY_CAPTURE.lock() = saved_cap;
                return Err(e.as_str());
            }
        };

        if let Some(p) = tbl.get_mut(pid) {
            install_caps_from_mask(&mut p.handles, caps_mask);
        }
        pid
    };

    crate::ipc::services::record_trace(
        IpcTraceKind::Spawn,
        pid,
        applet_idx as u32,
        0,
        0,
        crate::platform::read_tsc().wrapping_sub(t0),
    );

    let outcome = run_process_sync(pid);
    let dt = crate::platform::read_tsc().wrapping_sub(t0);
    let captured = {
        let mut cap = USER_TTY_CAPTURE.lock();
        let text = cap.take_string();
        *cap = saved_cap;
        text
    };
    let pending_action = {
        let mut st = ACTIVE_EXEC_STATE.lock();
        let act = st.take_action();
        *st = saved_exec;
        act
    };

    match outcome {
        Ring3RunOutcome::Exited(code) => {
            crate::ipc::services::record_trace(IpcTraceKind::Exit, pid, 0, 0, code, dt);
        }
        Ring3RunOutcome::Faulted(fi) => {
            crate::ipc::services::record_trace(
                IpcTraceKind::Fault,
                pid,
                fi.vector as u32,
                0,
                fi.cr2 as i64,
                dt,
            );
        }
        Ring3RunOutcome::NotRunnable => {}
    }

    Ok((outcome, captured, pending_action, dt))
}

/// Führt das isolierte `__discover`-Applet eines verifizierten Utility-ELFs aus
/// (exklusiv mit `CAP_DISCOVERY`, 0 weitere Rechte) und registriert alle gemeldeten Befehle.
#[inline(never)]
pub fn discover_utility_elf(
    elf_id: ElfObjectId,
    utility_name: &str,
    esp_path: &str,
    file_bytes: usize,
) -> Result<(usize, usize), &'static str> {
    let elf_obj = lookup_verified_elf(elf_id).ok_or("VerifiedElf nicht im Cache")?;
    let applet_count = elf_obj.applets.len();
    let key_id = elf_obj.key_id;
    let discover_idx = elf_obj
        .find_applet_by_name(DISCOVER_APPLET_NAME)
        .map(|(i, _)| i as u16);

    COMMAND_REGISTRY
        .lock()
        .register_utility(RegisteredUtility {
            elf_id,
            name: String::from(utility_name),
            esp_path: String::from(esp_path),
            file_bytes,
            applet_count,
            command_count: 0,
            key_id,
        })?;

    let Some(disc_idx) = discover_idx else {
        return Ok((0, 0));
    };

    ACTIVE_DISCOVERY_STATE.lock().begin(elf_id, utility_name);
    let run_res = run_elf_applet_with_args(
        elf_id,
        disc_idx,
        CAP_BIT_DISCOVERY,
        DISCOVER_APPLET_NAME,
        "",
        "/",
        true,
        false,
    );
    let (registered, rejected) = ACTIVE_DISCOVERY_STATE.lock().finish();
    COMMAND_REGISTRY
        .lock()
        .set_utility_command_count(elf_id, registered);

    match run_res {
        Ok((Ring3RunOutcome::Exited(0), _, _, _)) => Ok((registered, rejected)),
        Ok((Ring3RunOutcome::Exited(_), _, _, _)) => Err("__discover exited non-zero"),
        Ok((Ring3RunOutcome::Faulted(_), _, _, _)) => Err("__discover faulted in ring 3"),
        Ok((Ring3RunOutcome::NotRunnable, _, _, _)) => Err("__discover not runnable"),
        Err(e) => Err(e),
    }
}

/// Spawnt ein `coreutils.elf`-Applet anhand seines Namens mit den signierten `APP1`-Capabilities.
#[inline(never)]
pub fn run_coreutils_applet(
    applet_name: &str,
    echo_serial: bool,
) -> Result<(Ring3RunOutcome, String, u64), &'static str> {
    let elf_id = coreutils_elf_id().ok_or("coreutils.elf nicht verifiziert/geladen")?;
    let elf_obj = lookup_verified_elf(elf_id).ok_or("VerifiedElf nicht im Cache")?;
    let (applet_idx, entry) = elf_obj
        .find_applet_by_name(applet_name)
        .ok_or("unbekanntes Applet in coreutils.elf")?;
    let caps = entry.required_caps & !CAP_BIT_DISCOVERY;
    let (outcome, captured, _act, dt) = run_elf_applet_with_args(
        elf_id,
        applet_idx as u16,
        caps,
        applet_name,
        "",
        "/",
        !echo_serial,
        echo_serial,
    )?;
    Ok((outcome, captured, dt))
}

/// Formatiert die `utils`-Übersicht aller per `__discover` registrierten Ring-3-Utilities.
pub fn format_utils_table(
    utils: &[RegisteredUtility],
    cmds: &[RegisteredCommand],
    out: &mut String,
) {
    let _ = writeln!(
        out,
        "[UTILS] {} Ring-3 Utility-ELFs ({} per __discover registrierte Befehle):",
        utils.len(),
        cmds.len()
    );
    if utils.is_empty() {
        let _ = writeln!(
            out,
            "        (keine signierten Utilities unter /boot/efi/EFI/FERRUM/ geladen)"
        );
        return;
    }
    for u in utils {
        let _ = writeln!(
            out,
            "  {:<10} elf#{:<2} key={} {:>6} B  applets={:<2} cmds={:<2}  {}",
            u.name, u.elf_id.0, u.key_id, u.file_bytes, u.applet_count, u.command_count, u.esp_path
        );
        let mut line = String::new();
        for c in cmds.iter().filter(|c| c.elf_id == u.elf_id) {
            if !line.is_empty() && line.len() + c.name.len() + 2 > 86 {
                let _ = writeln!(out, "             {}", line);
                line.clear();
            }
            if !line.is_empty() {
                line.push_str(", ");
            }
            line.push_str(&c.name);
        }
        if !line.is_empty() {
            let _ = writeln!(out, "             {}", line);
        }
    }
}

/// Lädt beim Boot alle `*.elf`-Utilities aus `/boot/efi/EFI/FERRUM/` in deterministischer
/// Reihenfolge, prüft für jedes Binary die Ed25519-Signatur & `W^X`-Segmente via
/// `VerifiedElfCache`, führt jeweils `__discover` mit exklusivem `CAP_DISCOVERY` aus und
/// startet anschließend den kompakten Ring-3-Boot-Selbsttest (`mem`, `date` kalt + `date` warm).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub fn boot_discover_and_selftest_utilities<F: FnMut(&str)>(
    vfs: &mut crate::fs::VfsState,
    storage: &mut crate::drivers::storage::BlockSubsystem,
    usb: &mut crate::drivers::usb::UsbSubsystem,
    plat: &mut dyn ferrum_common::HalPlatform,
    tsc_hz: u64,
    mut emit: F,
) {
    let mut line = String::new();
    let mut entries = Vec::new();
    let active_dir = if vfs
        .read_dir(FERRUM_UTILS_SSD_ESP_DIR, storage, usb, plat, &mut entries)
        .is_ok()
        && entries.iter().any(|e| {
            e.kind == ferrum_common::uabi_wire::VFS_KIND_FILE
                && e.name_str().to_ascii_lowercase().ends_with(".elf")
        }) {
        FERRUM_UTILS_SSD_ESP_DIR
    } else {
        entries.clear();
        if let Err(e) = vfs.read_dir(FERRUM_UTILS_ESP_DIR, storage, usb, plat, &mut entries) {
            let _ = writeln!(
                line,
                "[PROC-ERR] {} nicht lesbar ({}) — Ring-3-Auto-Discovery uebersprungen",
                FERRUM_UTILS_ESP_DIR,
                e.as_str()
            );
            emit(&line);
            return;
        }
        FERRUM_UTILS_ESP_DIR
    };

    let mut elf_files: Vec<String> = entries
        .into_iter()
        .filter(|e| {
            let name = e.name_str();
            e.kind == ferrum_common::uabi_wire::VFS_KIND_FILE
                && !name.starts_with('.')
                && name.to_ascii_lowercase().ends_with(".elf")
        })
        .map(|e| String::from(e.name_str()))
        .collect();
    // Deterministische Reihenfolge (`coreutils.elf`, `fsutils.elf`, `hudutils.elf`, `kbdutils.elf`),
    // ohne `sort_by_key` (`driftsort_main` = 4 KiB Stack!).
    elf_files.sort_unstable_by_key(|a| a.to_ascii_lowercase());

    if elf_files.is_empty() {
        let _ = writeln!(
            line,
            "[PROC-ERR] Keine *.elf unter {} gefunden — Ring-3-Auto-Discovery leer",
            active_dir
        );
        emit(&line);
        return;
    }

    let mut total_utils = 0usize;
    let mut total_cmds = 0usize;

    for fname in &elf_files {
        let fname_low = fname.to_ascii_lowercase();
        let util_name = fname_low.strip_suffix(".elf").unwrap_or(&fname_low);
        let full_path = alloc::format!("{}/{}", active_dir, fname);

        line.clear();
        let meta = match vfs.stat_path(&full_path, storage, usb, plat) {
            Ok(m) => m,
            Err(e) => {
                let _ = writeln!(
                    line,
                    "[PROC-ERR] {} stat fehlgeschlagen ({})",
                    full_path,
                    e.as_str()
                );
                emit(&line);
                continue;
            }
        };
        if meta.size == 0 || meta.size > 2 * 1024 * 1024 {
            let _ = writeln!(
                line,
                "[PROC-ERR] {} ungueltige Groesse {} B",
                fname_low, meta.size
            );
            emit(&line);
            continue;
        }

        let mut buf = Vec::new();
        if buf.try_reserve_exact(meta.size as usize).is_err() {
            let _ = writeln!(line, "[PROC-ERR] OOM beim Laden von {}", fname_low);
            emit(&line);
            continue;
        }
        buf.resize(meta.size as usize, 0);
        let mut off = 0u64;
        let mut read_err = None;
        // Komplette Datei in einem Multi-Sektor-Burst-Read laden (vermeidet 4-KiB-Chunks + O(N^2)-FAT-Walks!).
        while off < meta.size {
            match vfs.read_file_range(
                &full_path,
                off,
                &mut buf[off as usize..],
                storage,
                usb,
                plat,
            ) {
                Ok(0) => break,
                Ok(n) => off += n as u64,
                Err(e) => {
                    read_err = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = read_err {
            let _ = writeln!(
                line,
                "[PROC-ERR] {} Lesefehler bei off={}: {}",
                fname_low,
                off,
                e.as_str()
            );
            emit(&line);
            continue;
        }
        buf.truncate(off as usize);

        let t0 = crate::platform::read_tsc();
        let elf_id = match verify_and_cache_elf(
            &buf,
            &ferrum_common::EMBEDDED_USER_ELF_SIGNING_PUBKEY,
            ferrum_common::uelf::DEFAULT_USER_ELF_KEY_ID,
        ) {
            Ok(id) => id,
            Err(e) => {
                let reason = match e {
                    ElfCacheError::Verify(ve) => ve.as_str(),
                    ElfCacheError::OutOfMemory => "OutOfMemory",
                    ElfCacheError::CacheFull => "CacheFull",
                    ElfCacheError::InvalidObject => "InvalidObject",
                };
                let _ = writeln!(
                    line,
                    "[PROC-ERR] {} Signatur-/W^X-Verifikation fehlgeschlagen: {} ({} B)",
                    fname_low,
                    reason,
                    buf.len()
                );
                emit(&line);
                continue;
            }
        };
        let verify_us = ticks_to_us(crate::platform::read_tsc().wrapping_sub(t0), tsc_hz);
        if util_name == "coreutils" {
            COREUTILS_ELF_ID.store(elf_id.0, Ordering::Release);
        }

        let (reg_cnt, rej_cnt) =
            match discover_utility_elf(elf_id, util_name, &full_path, buf.len()) {
                Ok(counts) => counts,
                Err(e) => {
                    let _ = writeln!(
                        line,
                        "[PROC-ERR] {} __discover fehlgeschlagen: {}",
                        fname_low, e
                    );
                    emit(&line);
                    continue;
                }
            };

        total_utils += 1;
        total_cmds += reg_cnt;

        let applet_cnt = lookup_verified_elf(elf_id)
            .map(|o| o.applets.len())
            .unwrap_or(0);
        if rej_cnt > 0 {
            let _ = writeln!(
                line,
                "[PROC] {} verified ({} B, {} applets, {} cmds, {} rejected, {} us, key_id={})",
                fname_low,
                buf.len(),
                applet_cnt,
                reg_cnt,
                rej_cnt,
                verify_us,
                ferrum_common::uelf::DEFAULT_USER_ELF_KEY_ID
            );
        } else {
            let _ = writeln!(
                line,
                "[PROC] {} verified ({} B, {} applets, {} cmds, {} us, key_id={})",
                fname_low,
                buf.len(),
                applet_cnt,
                reg_cnt,
                verify_us,
                ferrum_common::uelf::DEFAULT_USER_ELF_KEY_ID
            );
        }
        emit(&line);
    }

    line.clear();
    let _ = writeln!(
        line,
        "[PROC] discovered {} utilities ({} commands) from {}/",
        total_utils, total_cmds, FERRUM_UTILS_ESP_DIR
    );
    emit(&line);

    if coreutils_elf_id().is_none() {
        emit("[PROC-ERR] coreutils.elf nicht geladen — Ring-3-Selbsttest uebersprungen\n");
        return;
    }

    // Ring-3-Boot-Selbsttest: `mem` (kalt), `date` (kalt), `date` (warm aus Parked-Pool!).
    let mem_res = run_coreutils_applet("mem", true);
    let date_cold = run_coreutils_applet("date", true);
    let date_warm = run_coreutils_applet("date", false);

    line.clear();
    match (mem_res, date_cold, date_warm) {
        (
            Ok((Ring3RunOutcome::Exited(0), _, mem_ticks)),
            Ok((Ring3RunOutcome::Exited(0), _, cold_ticks)),
            Ok((Ring3RunOutcome::Exited(0), _, warm_ticks)),
        ) => {
            let rebirths = PROCESS_TABLE.lock().parked_pool().total_rebirths;
            let _ = writeln!(
                line,
                "[PROC] ring3 selftest OK (mem=0 {}us, date_cold=0 {}us, date_warm=0 {}us, parked_rebirths={})",
                ticks_to_us(mem_ticks, tsc_hz),
                ticks_to_us(cold_ticks, tsc_hz),
                ticks_to_us(warm_ticks, tsc_hz),
                rebirths
            );
        }
        (m, dc, dw) => {
            let _ = writeln!(
                line,
                "[PROC-ERR] ring3 selftest failed: mem={:?} date_cold={:?} date_warm={:?}",
                m.map(|(o, _, _)| o),
                dc.map(|(o, _, _)| o),
                dw.map(|(o, _, _)| o)
            );
        }
    }
    emit(&line);
}

/// Führt `run <cmd|util applet> [args...]` mit aktivem `ActiveShellContextGuard` aus
/// (liefert `(formatierter Output, PendingShellAction)`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn execute_run_command(rest: &str, cwd: &str, tsc_hz: u64) -> (String, PendingShellAction) {
    let mut out = String::new();
    if rest.is_empty() {
        let _ = writeln!(out, "[RUN] usage: run <cmd|util applet> [args...]");
        return (out, PendingShellAction::None);
    }
    if rest.trim() == "schedtest" {
        crate::proc::sched::context::run_schedtest(tsc_hz, &mut out);
        return (out, PendingShellAction::None);
    }
    let mut parts = rest.splitn(3, char::is_whitespace);
    let tok0 = parts.next().unwrap_or("").trim();
    let tok1 = parts.next().map(str::trim).unwrap_or("");
    let tok2 = parts.next().map(str::trim).unwrap_or("");

    // Lock-Guard vor dem Ring-3-Aufruf explizit freigeben (sonst Deadlock bei `run help`!).
    let (util_opt, reg_opt) = {
        let reg = COMMAND_REGISTRY.lock();
        (reg.lookup_utility(tok0), reg.lookup(tok0))
    };

    let run_res = if let Some(util) = util_opt {
        if tok1.is_empty() {
            Err("usage: run <utility> <applet> [args...]")
        } else if let Some(elf_obj) = lookup_verified_elf(util.elf_id) {
            if let Some((idx, entry)) = elf_obj.find_applet_by_name(tok1) {
                let caps = entry.required_caps & !CAP_BIT_DISCOVERY;
                run_elf_applet_with_args(
                    util.elf_id,
                    idx as u16,
                    caps,
                    tok1,
                    tok2,
                    cwd,
                    true,
                    false,
                )
            } else {
                Err("unbekanntes Applet im Utility")
            }
        } else {
            Err("Utility-ELF nicht im Cache")
        }
    } else if let Some(reg_cmd) = reg_opt {
        let args_tail = rest.strip_prefix(tok0).unwrap_or("").trim();
        run_elf_applet_with_args(
            reg_cmd.elf_id,
            reg_cmd.applet_idx,
            reg_cmd.effective_caps,
            tok0,
            args_tail,
            cwd,
            true,
            false,
        )
    } else {
        run_coreutils_applet(tok0, false).map(|(o, c, dt)| (o, c, PendingShellAction::None, dt))
    };

    let label = if tok1.is_empty() { tok0 } else { tok1 };
    let mut action = PendingShellAction::None;
    match run_res {
        Ok((Ring3RunOutcome::Exited(code), captured, act, ticks)) => {
            action = act;
            if !captured.is_empty() {
                out.push_str(&captured);
                if !captured.ends_with('\n') {
                    out.push('\n');
                }
            }
            let _ = writeln!(
                out,
                "[PROC] '{}' exited with code={} ({} us)",
                label,
                code,
                ticks_to_us(ticks, tsc_hz)
            );
        }
        Ok((Ring3RunOutcome::Faulted(fi), captured, _, ticks)) => {
            if !captured.is_empty() {
                out.push_str(&captured);
                if !captured.ends_with('\n') {
                    out.push('\n');
                }
            }
            let _ = writeln!(
                out,
                "[PROC] '{}' isolated Ring-3 fault: vec={} err=0x{:X} cr2=0x{:X} rip=0x{:X} ({} us, 0 kernel impact)",
                label,
                fi.vector,
                fi.error_code,
                fi.cr2,
                fi.rip,
                ticks_to_us(ticks, tsc_hz)
            );
        }
        Ok((Ring3RunOutcome::NotRunnable, _, _, _)) => {
            let _ = writeln!(out, "[PROC] '{}' nicht ausfuehrbar", label);
        }
        Err(e) => {
            let _ = writeln!(out, "[PROC] run '{}': {}", rest, e);
        }
    }
    (out, action)
}

#[inline]
fn ticks_to_us(ticks: u64, tsc_hz: u64) -> u64 {
    if tsc_hz == 0 {
        0
    } else {
        ((ticks as u128).saturating_mul(1_000_000) / tsc_hz as u128) as u64
    }
}

#[inline]
fn ticks_to_ns(ticks: u64, tsc_hz: u64) -> u64 {
    if tsc_hz == 0 {
        0
    } else {
        ((ticks as u128).saturating_mul(1_000_000_000) / tsc_hz as u128) as u64
    }
}

/// Ausgabeformat für `ipcbench` (`OP_PROC_IPCBENCH`, `words[1]`).
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcBenchFormat {
    Boxed = 0,
    Json = 1,
    Yaml = 2,
}

impl IpcBenchFormat {
    /// Dekodiert den `words[1]`-Modus-Parameter aus `OP_PROC_IPCBENCH`.
    #[inline]
    pub const fn from_u64(raw: u64) -> Option<Self> {
        match raw {
            0 => Some(Self::Boxed),
            1 => Some(Self::Json),
            2 => Some(Self::Yaml),
            _ => None,
        }
    }
}

/// Einzel-Messpunkt (`µs` + `RDTSC`-Zyklen) für `ipcbench`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpcBenchSample {
    pub us: u64,
    pub cyc: u64,
}

/// Gemittelter Messpunkt (`µs` + `RDTSC`-Zyklen + Stichprobenanzahl) für `ipcbench`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpcBenchWarmSample {
    pub us: u64,
    pub cyc: u64,
    pub avg_over: u64,
}

/// Strukturierte Rohmetriken der `ipcbench`-Suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpcBenchMetrics {
    pub tsc_hz: u64,
    pub clock_page_ns: u64,
    pub clock_page_cyc: u64,
    pub clock_page_sink: u64,
    pub ring3_available: bool,
    pub cold_spawn: Option<IpcBenchSample>,
    pub warm_rebirth: Option<IpcBenchWarmSample>,
    pub mem_rpc: Option<IpcBenchSample>,
}

/// Formatiert eine `u64`-Zahl heapfrei mit Tausendertrennzeichen `sep` (z. B. `2.400.000.000`).
pub(crate) fn fmt_grouped_u64(mut val: u64, sep: char, buf: &mut [u8; 32]) -> &str {
    if val == 0 {
        buf[31] = b'0';
        return core::str::from_utf8(&buf[31..]).unwrap_or("0");
    }
    let mut sep_buf = [0u8; 4];
    let sep_bytes = sep.encode_utf8(&mut sep_buf).as_bytes();
    let mut idx = 32usize;
    let mut digits = 0usize;
    while val > 0 && idx > 0 {
        if digits > 0 && digits.is_multiple_of(3) {
            if idx < sep_bytes.len() {
                break;
            }
            idx -= sep_bytes.len();
            buf[idx..idx + sep_bytes.len()].copy_from_slice(sep_bytes);
        }
        idx -= 1;
        buf[idx] = b'0' + (val % 10) as u8;
        val /= 10;
        digits += 1;
    }
    core::str::from_utf8(&buf[idx..]).unwrap_or("")
}

struct StackFmt<'a, const N: usize> {
    buf: &'a mut [u8; N],
    len: usize,
}

impl<'a, const N: usize> Write for StackFmt<'a, N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if self.len + s.len() <= N {
            self.buf[self.len..self.len + s.len()].copy_from_slice(s.as_bytes());
            self.len += s.len();
        }
        Ok(())
    }
}

#[inline]
const fn ipc_lerp_ch(a: u8, b: u8, num: usize, den: usize) -> u8 {
    let ai = a as i32;
    let bi = b as i32;
    let v = ai + ((bi - ai) * num as i32) / den as i32;
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

#[inline]
const fn ipc_lerp_rgb(c0: (u8, u8, u8), c1: (u8, u8, u8), num: usize, den: usize) -> (u8, u8, u8) {
    (
        ipc_lerp_ch(c0.0, c1.0, num, den),
        ipc_lerp_ch(c0.1, c1.1, num, den),
        ipc_lerp_ch(c0.2, c1.2, num, den),
    )
}

fn write_ipc_boxed_row(
    out: &mut String,
    label: &str,
    primary: &str,
    secondary: &str,
    warn_primary: bool,
) {
    const INNER_W: usize = 88;
    const LABEL_COL_W: usize = 26;
    const PRIM_COL_W: usize = 18;

    let label_vis = label.chars().count();
    let prim_vis = primary.chars().count();
    let _ = write!(
        out,
        "\x1b[38;5;173m│\x1b[0m \x1b[38;2;200;210;226m{}",
        label
    );
    for _ in 0..LABEL_COL_W.saturating_sub(label_vis) {
        out.push(' ');
    }
    if warn_primary {
        let _ = write!(out, "\x1b[38;5;221m{}\x1b[0m", primary);
    } else {
        let _ = write!(out, "\x1b[1;38;2;110;198;242m{}\x1b[0m", primary);
    }

    let mut used_vis = LABEL_COL_W + prim_vis;
    if !secondary.is_empty() {
        let gap = PRIM_COL_W.saturating_sub(prim_vis).max(2);
        for _ in 0..gap {
            out.push(' ');
        }
        let _ = write!(out, "\x1b[38;2;150;162;182m{}\x1b[0m", secondary);
        used_vis += gap + secondary.chars().count();
    }
    for _ in 0..INNER_W.saturating_sub(used_vis) {
        out.push(' ');
    }
    let _ = writeln!(out, " \x1b[38;5;173m│\x1b[0m");
}

/// Formatiert `IpcBenchMetrics` im „Forge Glass“-Rahmen (`[IPC]`-Gradient-Badge, `µs`, gruppierte Zyklen/Hz).
#[inline(never)]
pub(crate) fn format_ipcbench_boxed(m: &IpcBenchMetrics, out: &mut String) {
    const BOX_W: usize = 92;
    const BADGE_C0: (u8, u8, u8) = (0x08, 0x36, 0x6E);
    const BADGE_C1: (u8, u8, u8) = (0x16, 0x7C, 0xC4);
    const BADGE_FG: (u8, u8, u8) = (0xFF, 0xFF, 0xFF);
    const TITLE: &str = "RDTSC Microbenchmarks";

    // Oberkante (`╭─ [IPC] RDTSC Microbenchmarks ─...─╮` -> exakt `BOX_W` Spalten)
    let _ = write!(
        out,
        "\x1b[38;5;173m╭─ \x1b[1;38;2;{};{};{}m",
        BADGE_FG.0, BADGE_FG.1, BADGE_FG.2
    );
    for (k, &ch_b) in b"[IPC]".iter().enumerate() {
        let s0 = ipc_lerp_rgb(BADGE_C0, BADGE_C1, k, 5);
        let s1 = ipc_lerp_rgb(BADGE_C0, BADGE_C1, k + 1, 5);
        let sm = ipc_lerp_rgb(BADGE_C0, BADGE_C1, k * 2 + 1, 10);
        let _ = write!(
            out,
            "\x1b[48;2;{};{};{}m\x1b[48:8:1:{}:{}:{}:{}:{}:{}m{}",
            sm.0, sm.1, sm.2, s0.0, s0.1, s0.2, s1.0, s1.1, s1.2, ch_b as char
        );
    }
    let title_plain_len = 3 + 5 + 1 + TITLE.len() + 1;
    let dash_fill = BOX_W.saturating_sub(title_plain_len + 1);
    let _ = write!(out, "\x1b[0m \x1b[1;38;5;222m{} \x1b[0;38;5;173m", TITLE);
    for _ in 0..dash_fill {
        out.push('─');
    }
    let _ = writeln!(out, "╮\x1b[0m");

    let mut num_buf = [0u8; 32];
    let mut prim_buf = [0u8; 48];
    let mut sec_buf = [0u8; 64];

    // 1. TSC-Frequenz als normale Zeile innerhalb des Rahmens
    {
        let hz_s = fmt_grouped_u64(m.tsc_hz, '.', &mut num_buf);
        let mut pf = StackFmt::<48> {
            buf: &mut prim_buf,
            len: 0,
        };
        let _ = write!(pf, "{} Hz", hz_s);
        let plen = pf.len;
        let prim = core::str::from_utf8(&prim_buf[..plen]).unwrap_or("0 Hz");
        write_ipc_boxed_row(out, "tsc hz", prim, "", false);
    }

    // 2. ClockPage Seqlock read
    {
        let cyc_s = fmt_grouped_u64(m.clock_page_cyc, '.', &mut num_buf);
        let mut pf = StackFmt::<48> {
            buf: &mut prim_buf,
            len: 0,
        };
        let _ = write!(pf, "{} ns/op", m.clock_page_ns);
        let plen = pf.len;
        let mut sf = StackFmt::<64> {
            buf: &mut sec_buf,
            len: 0,
        };
        let _ = write!(sf, "({} cyc, sink=0x{:X})", cyc_s, m.clock_page_sink);
        let slen = sf.len;
        let prim = core::str::from_utf8(&prim_buf[..plen]).unwrap_or("0 ns/op");
        let sec = core::str::from_utf8(&sec_buf[..slen]).unwrap_or("");
        write_ipc_boxed_row(out, "ClockPage Seqlock read", prim, sec, false);
    }

    if !m.ring3_available {
        write_ipc_boxed_row(
            out,
            "Ring-3 Benchmarks",
            "uebersprungen (coreutils.elf nicht geladen)",
            "",
            true,
        );
    } else {
        if let Some(cold) = m.cold_spawn {
            let cyc_s = fmt_grouped_u64(cold.cyc, '.', &mut num_buf);
            let mut pf = StackFmt::<48> {
                buf: &mut prim_buf,
                len: 0,
            };
            let _ = write!(pf, "{} µs", cold.us);
            let plen = pf.len;
            let mut sf = StackFmt::<64> {
                buf: &mut sec_buf,
                len: 0,
            };
            let _ = write!(sf, "({} cyc)", cyc_s);
            let slen = sf.len;
            let prim = core::str::from_utf8(&prim_buf[..plen]).unwrap_or("0 µs");
            let sec = core::str::from_utf8(&sec_buf[..slen]).unwrap_or("");
            write_ipc_boxed_row(out, "Cold spawn->date->park", prim, sec, false);
        }
        if let Some(warm) = m.warm_rebirth {
            let cyc_s = fmt_grouped_u64(warm.cyc, '.', &mut num_buf);
            let mut pf = StackFmt::<48> {
                buf: &mut prim_buf,
                len: 0,
            };
            let _ = write!(pf, "{} µs", warm.us);
            let plen = pf.len;
            let mut sf = StackFmt::<64> {
                buf: &mut sec_buf,
                len: 0,
            };
            let _ = write!(sf, "({} cyc, avg over {})", cyc_s, warm.avg_over);
            let slen = sf.len;
            let prim = core::str::from_utf8(&prim_buf[..plen]).unwrap_or("0 µs");
            let sec = core::str::from_utf8(&sec_buf[..slen]).unwrap_or("");
            write_ipc_boxed_row(out, "Warm rebirth->date->park", prim, sec, false);
        }
        if let Some(mem) = m.mem_rpc {
            let cyc_s = fmt_grouped_u64(mem.cyc, '.', &mut num_buf);
            let mut pf = StackFmt::<48> {
                buf: &mut prim_buf,
                len: 0,
            };
            let _ = write!(pf, "{} µs", mem.us);
            let plen = pf.len;
            let mut sf = StackFmt::<64> {
                buf: &mut sec_buf,
                len: 0,
            };
            let _ = write!(sf, "({} cyc)", cyc_s);
            let slen = sf.len;
            let prim = core::str::from_utf8(&prim_buf[..plen]).unwrap_or("0 µs");
            let sec = core::str::from_utf8(&sec_buf[..slen]).unwrap_or("");
            write_ipc_boxed_row(out, "Ring-3 mem (RPC+Lease)", prim, sec, false);
        }
    }

    // Unterkante (`╰─...─╯` -> exakt `BOX_W` Spalten)
    let _ = write!(out, "\x1b[38;5;173m╰");
    for _ in 0..(BOX_W - 2) {
        out.push('─');
    }
    let _ = writeln!(out, "╯\x1b[0m");
}

fn write_json_opt_sample(out: &mut String, key: &str, sample: Option<IpcBenchSample>, comma: bool) {
    let tail = if comma { "," } else { "" };
    match sample {
        Some(s) => {
            let _ = writeln!(out, "  \"{}\": {{", key);
            let _ = writeln!(out, "    \"us\": {},", s.us);
            let _ = writeln!(out, "    \"cycles\": {}", s.cyc);
            let _ = writeln!(out, "  }}{}", tail);
        }
        None => {
            let _ = writeln!(out, "  \"{}\": null{}", key, tail);
        }
    }
}

/// Formatiert `IpcBenchMetrics` als reines UTF-8-JSON (`schema_version: 1`, unformatierte Zahlen).
#[inline(never)]
pub(crate) fn format_ipcbench_json(m: &IpcBenchMetrics, out: &mut String) {
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"schema_version\": 1,");
    let _ = writeln!(out, "  \"tsc_hz\": {},", m.tsc_hz);
    let _ = writeln!(out, "  \"clock_page\": {{");
    let _ = writeln!(out, "    \"ns_per_op\": {},", m.clock_page_ns);
    let _ = writeln!(out, "    \"cycles\": {},", m.clock_page_cyc);
    let _ = writeln!(out, "    \"sink\": {}", m.clock_page_sink);
    let _ = writeln!(out, "  }},");
    let _ = writeln!(out, "  \"ring3_available\": {},", m.ring3_available);
    write_json_opt_sample(out, "cold_spawn", m.cold_spawn, true);
    match m.warm_rebirth {
        Some(w) => {
            let _ = writeln!(out, "  \"warm_rebirth\": {{");
            let _ = writeln!(out, "    \"us\": {},", w.us);
            let _ = writeln!(out, "    \"cycles\": {},", w.cyc);
            let _ = writeln!(out, "    \"avg_over\": {}", w.avg_over);
            let _ = writeln!(out, "  }},");
        }
        None => {
            let _ = writeln!(out, "  \"warm_rebirth\": null,");
        }
    }
    write_json_opt_sample(out, "mem_rpc", m.mem_rpc, false);
    let _ = writeln!(out, "}}");
}

fn write_yaml_opt_sample(out: &mut String, key: &str, sample: Option<IpcBenchSample>) {
    match sample {
        Some(s) => {
            let _ = writeln!(out, "{}:", key);
            let _ = writeln!(out, "  us: {}", s.us);
            let _ = writeln!(out, "  cycles: {}", s.cyc);
        }
        None => {
            let _ = writeln!(out, "{}: null", key);
        }
    }
}

/// Formatiert `IpcBenchMetrics` als reines YAML (`schema_version: 1`, unformatierte Zahlen).
#[inline(never)]
pub(crate) fn format_ipcbench_yaml(m: &IpcBenchMetrics, out: &mut String) {
    let _ = writeln!(out, "schema_version: 1");
    let _ = writeln!(out, "tsc_hz: {}", m.tsc_hz);
    let _ = writeln!(out, "clock_page:");
    let _ = writeln!(out, "  ns_per_op: {}", m.clock_page_ns);
    let _ = writeln!(out, "  cycles: {}", m.clock_page_cyc);
    let _ = writeln!(out, "  sink: {}", m.clock_page_sink);
    let _ = writeln!(out, "ring3_available: {}", m.ring3_available);
    write_yaml_opt_sample(out, "cold_spawn", m.cold_spawn);
    match m.warm_rebirth {
        Some(w) => {
            let _ = writeln!(out, "warm_rebirth:");
            let _ = writeln!(out, "  us: {}", w.us);
            let _ = writeln!(out, "  cycles: {}", w.cyc);
            let _ = writeln!(out, "  avg_over: {}", w.avg_over);
        }
        None => {
            let _ = writeln!(out, "warm_rebirth: null");
        }
    }
    write_yaml_opt_sample(out, "mem_rpc", m.mem_rpc);
}

/// Führt die `RDTSC`-Mikrobenchmark-Suite aus (`ClockPage`, `Parked`-Warm-Rebirth, Kalt-Spawn)
/// und liefert die gemessenen Rohwerte.
#[inline(never)]
fn collect_ipcbench_metrics(tsc_hz: u64) -> IpcBenchMetrics {
    // 1. Zero-Syscall ClockPage Read (1000 Iterationen)
    let iters = 1000u64;
    let t0 = crate::platform::read_tsc();
    let mut acc = 0u64;
    for _ in 0..iters {
        if let Some((mono, _)) =
            crate::ipc::clock_page::read_global_now(crate::platform::read_tsc())
        {
            acc = acc.wrapping_add(mono);
        }
    }
    let dt_clk = crate::platform::read_tsc().wrapping_sub(t0);
    let clk_cyc = dt_clk / iters;
    let clk_ns = ticks_to_ns(clk_cyc, tsc_hz);

    if coreutils_elf_id().is_none() {
        return IpcBenchMetrics {
            tsc_hz,
            clock_page_ns: clk_ns,
            clock_page_cyc: clk_cyc,
            clock_page_sink: acc & 0xFFFF,
            ring3_available: false,
            cold_spawn: None,
            warm_rebirth: None,
            mem_rpc: None,
        };
    }

    // 2. Kalt-Spawn (`Parked`-Pool vorher leeren, dann `date` kalt ausführen)
    {
        let mut tbl = PROCESS_TABLE.lock();
        let mut backend = KernelFrameBackend;
        while tbl.shrink_parked_oom(&mut backend) {}
    }
    let cold_spawn = run_coreutils_applet("date", false)
        .ok()
        .map(|(_, _, cold_ticks)| IpcBenchSample {
            us: ticks_to_us(cold_ticks, tsc_hz),
            cyc: cold_ticks,
        });

    // 3. Warm-Rebirth aus `Parked`-Pool (5 Durchläufe `date`)
    let mut warm_total = 0u64;
    let mut warm_ok = 0u64;
    for _ in 0..5 {
        if let Ok((Ring3RunOutcome::Exited(0), _, dt)) = run_coreutils_applet("date", false) {
            warm_total = warm_total.saturating_add(dt);
            warm_ok += 1;
        }
    }
    let warm_rebirth = warm_total
        .checked_div(warm_ok)
        .map(|avg| IpcBenchWarmSample {
            us: ticks_to_us(avg, tsc_hz),
            cyc: avg,
            avg_over: warm_ok,
        });

    // 4. Register-RPC (`mem` ruft `HeapStatsReadOnly` + `TtyWriteOnly` Lease auf)
    let mem_rpc = run_coreutils_applet("mem", false)
        .ok()
        .map(|(_, _, mem_ticks)| IpcBenchSample {
            us: ticks_to_us(mem_ticks, tsc_hz),
            cyc: mem_ticks,
        });

    IpcBenchMetrics {
        tsc_hz,
        clock_page_ns: clk_ns,
        clock_page_cyc: clk_cyc,
        clock_page_sink: acc & 0xFFFF,
        ring3_available: true,
        cold_spawn,
        warm_rebirth,
        mem_rpc,
    }
}

/// Führt die `RDTSC`-Mikrobenchmark-Suite aus und formatiert sie als Forge-Glass-Box, JSON oder YAML.
#[inline(never)]
pub(crate) fn run_ipcbench(tsc_hz: u64, format: IpcBenchFormat, out: &mut String) {
    let metrics = collect_ipcbench_metrics(tsc_hz);
    match format {
        IpcBenchFormat::Boxed => format_ipcbench_boxed(&metrics, out),
        IpcBenchFormat::Json => format_ipcbench_json(&metrics, out),
        IpcBenchFormat::Yaml => format_ipcbench_yaml(&metrics, out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::table::ProcessState;
    use crate::shell::completion::{complete_command_word, is_known_command, CompletionOutcome};

    #[test]
    fn formats_ps_capls_and_ipctrace_tables_cleanly() {
        // 1. Tab-Completion & KNOWN_COMMANDS prüfen.
        for cmd in ["run", "ps", "capls", "ipctrace", "ipcbench"] {
            assert!(is_known_command(cmd), "{} fehlt in KNOWN_COMMANDS", cmd);
        }
        assert_eq!(
            complete_command_word("capl", 0, 4),
            CompletionOutcome::Replace {
                start_byte: 0,
                end_byte: 4,
                replacement: String::from("capls "),
            }
        );
        assert_eq!(
            complete_command_word("ipcb", 0, 4),
            CompletionOutcome::Replace {
                start_byte: 0,
                end_byte: 4,
                replacement: String::from("ipcbench "),
            }
        );

        // 2. `ps`-Formatierung prüfen.
        let mut nm = [0u8; 16];
        nm[..4].copy_from_slice(b"date");
        let summaries = [ProcessSummary {
            id: ProcessId::new(0, 3),
            state: ProcessState::Parked,
            base_priority: 5,
            effective_priority: 5,
            pcid: 1,
            applet_idx: 1,
            applet_name: nm,
            private_kib: 40,
            handle_count: 0,
            exit_code: 0,
            fault_vec: None,
        }];
        let mut ps_out = String::new();
        format_ps_table(&summaries, 4, 4, 0, 2, &mut ps_out);
        assert!(ps_out.contains("[PS]"));
        assert!(ps_out.contains("0:3"));
        assert!(ps_out.contains("Parked"));
        assert!(ps_out.contains("date"));
        assert!(ps_out.contains("parked_rebirths=2"));

        // 3. `capls`-Formatierung prüfen.
        let caps = [
            (
                0,
                HandleEntry::KernelService {
                    kind: KernelServiceKind::TtyWriteOnly,
                    rights: RIGHT_CALL | RIGHT_WRITE,
                },
            ),
            (
                1,
                HandleEntry::ReadOnlyKernelPage {
                    kind: KernelPageKind::ClockPage,
                    rights: RIGHT_READ,
                },
            ),
        ];
        let mut cap_out = String::new();
        format_capls_entries(ProcessId::new(0, 3), &caps, &mut cap_out);
        assert!(cap_out.contains("[CAPLS] PID 0:3 (2 Capabilities)"));
        assert!(cap_out.contains("TtySession"));
        assert!(cap_out.contains("C--W--"));
        assert!(cap_out.contains("ClockPage"));
        assert!(cap_out.contains("--R---"));

        // 3b. `install_caps_from_mask` prüft striktes No Ambient Authority!
        let mut htbl = HandleTable::new();
        install_caps_from_mask(&mut htbl, CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO);
        assert!(htbl.get(CAP_STDIO).is_some());
        assert!(htbl.get(CAP_VFS).is_some());
        assert_eq!(htbl.get(CAP_VFS).unwrap().rights(), RIGHT_CALL | RIGHT_READ);
        assert!(htbl.get(CAP_VFS_CHDIR).is_none());
        assert!(htbl.get(CAP_VFS_ADMIN).is_none());
        assert!(htbl.get(CAP_POWER).is_none());
        assert!(htbl.get(CAP_DISCOVERY).is_none());

        let mut disc_tbl = HandleTable::new();
        install_caps_from_mask(&mut disc_tbl, CAP_BIT_DISCOVERY);
        assert_eq!(disc_tbl.used_count(), 1);
        assert!(disc_tbl.get(CAP_DISCOVERY).is_some());
        assert!(disc_tbl.get(CAP_STDIO).is_none());

        // 4. `ipctrace`-Formatierung prüfen.
        let mut events = [None; crate::ipc::services::IPC_TRACE_CAP];
        events[0] = Some(IpcTraceEvent {
            kind: IpcTraceKind::Call,
            caller: ProcessId::new(0, 1),
            target_tag: 1,
            op_code: 1,
            status: 0,
            duration_ticks: 1_500,
        });
        let mut tr_out = String::new();
        format_ipctrace_ring(true, &events, 1, 1, 3_000_000_000, &mut tr_out);
        assert!(tr_out.contains("[IPCTRACE] state=on shown=1/32 total=1"));
        assert!(tr_out.contains("CALL"));
        assert!(tr_out.contains("500ns"));
    }

    fn strip_ansi_sgr(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut in_esc = false;
        for ch in s.chars() {
            if in_esc {
                if ch != '[' && ('@'..='~').contains(&ch) {
                    in_esc = false;
                }
                continue;
            }
            if ch == '\x1b' {
                in_esc = true;
                continue;
            }
            out.push(ch);
        }
        out
    }

    #[test]
    fn fmt_grouped_u64_formats_values_and_separators() {
        let mut buf = [0u8; 32];
        assert_eq!(fmt_grouped_u64(0, '.', &mut buf), "0");
        assert_eq!(fmt_grouped_u64(9, '.', &mut buf), "9");
        assert_eq!(fmt_grouped_u64(999, '.', &mut buf), "999");
        assert_eq!(fmt_grouped_u64(1_000, '.', &mut buf), "1.000");
        assert_eq!(fmt_grouped_u64(12_345, ',', &mut buf), "12,345");
        assert_eq!(
            fmt_grouped_u64(2_400_000_000, '.', &mut buf),
            "2.400.000.000"
        );
        assert_eq!(
            fmt_grouped_u64(u64::MAX, '.', &mut buf),
            "18.446.744.073.709.551.615"
        );
    }

    #[test]
    fn formats_ipcbench_boxed_forge_glass_and_alignment() {
        assert_eq!(IpcBenchFormat::from_u64(0), Some(IpcBenchFormat::Boxed));
        assert_eq!(IpcBenchFormat::from_u64(1), Some(IpcBenchFormat::Json));
        assert_eq!(IpcBenchFormat::from_u64(2), Some(IpcBenchFormat::Yaml));
        assert_eq!(IpcBenchFormat::from_u64(3), None);

        let full = IpcBenchMetrics {
            tsc_hz: 2_400_000_000,
            clock_page_ns: 9,
            clock_page_cyc: 29,
            clock_page_sink: 0x1A2B,
            ring3_available: true,
            cold_spawn: Some(IpcBenchSample {
                us: 26,
                cyc: 78_000,
            }),
            warm_rebirth: Some(IpcBenchWarmSample {
                us: 8,
                cyc: 24_000,
                avg_over: 5,
            }),
            mem_rpc: Some(IpcBenchSample {
                us: 29,
                cyc: 87_000,
            }),
        };

        let mut boxed = String::new();
        format_ipcbench_boxed(&full, &mut boxed);
        assert!(!boxed.contains("FerrumOS"));
        assert!(!boxed.contains("M11"));
        assert!(boxed.contains("\x1b[48;2;"));
        assert!(boxed.contains("\x1b[48:8:1:"));

        let plain = strip_ansi_sgr(&boxed);
        assert!(plain.contains("╭─ [IPC] RDTSC Microbenchmarks"));
        assert!(plain.contains("tsc hz"));
        assert!(plain.contains("2.400.000.000 Hz"));
        assert!(plain.contains("9 ns/op"));
        assert!(plain.contains("(29 cyc, sink=0x1A2B)"));
        assert!(plain.contains("26 µs"));
        assert!(plain.contains("(78.000 cyc)"));
        assert!(plain.contains("8 µs"));
        assert!(plain.contains("(24.000 cyc, avg over 5)"));
        assert!(plain.contains("29 µs"));
        assert!(plain.contains("(87.000 cyc)"));
        for line in plain.lines() {
            assert_eq!(
                line.chars().count(),
                92,
                "Unerwartete Rahmenbreite in Zeile: {}",
                line
            );
        }

        let no_ring3 = IpcBenchMetrics {
            tsc_hz: 3_000_000_000,
            clock_page_ns: 10,
            clock_page_cyc: 30,
            clock_page_sink: 0x0042,
            ring3_available: false,
            cold_spawn: None,
            warm_rebirth: None,
            mem_rpc: None,
        };
        let mut skipped = String::new();
        format_ipcbench_boxed(&no_ring3, &mut skipped);
        let skipped_plain = strip_ansi_sgr(&skipped);
        assert!(skipped_plain.contains("uebersprungen (coreutils.elf nicht geladen)"));
        for line in skipped_plain.lines() {
            assert_eq!(line.chars().count(), 92);
        }
    }

    #[test]
    fn formats_ipcbench_json_and_yaml_valid_with_and_without_ring3() {
        let full = IpcBenchMetrics {
            tsc_hz: 2_400_000_000,
            clock_page_ns: 9,
            clock_page_cyc: 29,
            clock_page_sink: 0x1A2B,
            ring3_available: true,
            cold_spawn: Some(IpcBenchSample {
                us: 26,
                cyc: 78_000,
            }),
            warm_rebirth: Some(IpcBenchWarmSample {
                us: 8,
                cyc: 24_000,
                avg_over: 5,
            }),
            mem_rpc: Some(IpcBenchSample {
                us: 29,
                cyc: 87_000,
            }),
        };

        let mut json = String::new();
        format_ipcbench_json(&full, &mut json);
        assert!(!json.contains('\x1b'));
        assert!(json.contains("\"schema_version\": 1,"));
        assert!(json.contains("\"tsc_hz\": 2400000000,"));
        assert!(json.contains("\"ns_per_op\": 9,"));
        assert!(json.contains("\"ring3_available\": true,"));
        assert!(json.contains("\"cycles\": 78000"));
        assert!(json.contains("\"avg_over\": 5"));
        assert!(json.contains("\"cycles\": 87000"));

        let mut yaml = String::new();
        format_ipcbench_yaml(&full, &mut yaml);
        assert!(!yaml.contains('\x1b'));
        assert!(yaml.contains("schema_version: 1\n"));
        assert!(yaml.contains("tsc_hz: 2400000000\n"));
        assert!(yaml.contains("  ns_per_op: 9\n"));
        assert!(yaml.contains("ring3_available: true\n"));
        assert!(yaml.contains("  cycles: 78000\n"));
        assert!(yaml.contains("  avg_over: 5\n"));
        assert!(yaml.contains("  cycles: 87000\n"));

        let skipped = IpcBenchMetrics {
            tsc_hz: 1_800_000_000,
            clock_page_ns: 20,
            clock_page_cyc: 36,
            clock_page_sink: 7,
            ring3_available: false,
            cold_spawn: None,
            warm_rebirth: None,
            mem_rpc: None,
        };

        let mut json_skip = String::new();
        format_ipcbench_json(&skipped, &mut json_skip);
        assert!(json_skip.contains("\"ring3_available\": false,"));
        assert!(json_skip.contains("\"cold_spawn\": null,"));
        assert!(json_skip.contains("\"warm_rebirth\": null,"));
        assert!(json_skip.contains("\"mem_rpc\": null\n"));

        let mut yaml_skip = String::new();
        format_ipcbench_yaml(&skipped, &mut yaml_skip);
        assert!(yaml_skip.contains("ring3_available: false\n"));
        assert!(yaml_skip.contains("cold_spawn: null\n"));
        assert!(yaml_skip.contains("warm_rebirth: null\n"));
        assert!(yaml_skip.contains("mem_rpc: null\n"));
    }
}
