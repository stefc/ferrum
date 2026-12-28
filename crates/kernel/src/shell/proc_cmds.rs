//! Microkernel-Introspektion (`run`, `ps`, `capls`, `ipctrace`, `ipcbench`) sowie
//! Boot-Time-Verifikation & Ring-3-Selbsttest von `/boot/efi/EFI/FERRUM/coreutils.elf`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::ipc::services::{
    IpcTraceEvent, IpcTraceKind, IPC_TRACE_ENABLED, IPC_TRACE_RING, USER_TTY_CAPTURE,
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
    HandleEntry, KernelPageKind, KernelServiceKind, ProcessId, RIGHT_CALL, RIGHT_DELEGATE,
    RIGHT_EXEC, RIGHT_PULSE, RIGHT_READ, RIGHT_WRITE,
};
use crate::proc::sched_proc::{run_process_sync, Ring3RunOutcome, PROCESS_TABLE};
use crate::proc::table::{ProcessSummary, SpawnRequest};

/// Standardpfad des signierten Multi-Entry-Ring-3-Binaries auf der Boot-ESP.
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

/// Spawnt ein `coreutils.elf`-Applet mit minimalen Capabilities (`No Ambient Authority`),
/// führt es synchron in Ring 3 aus und gibt `(Ring3RunOutcome, erfasste TTY-Ausgabe, Dauer in Ticks)` zurück.
#[inline(never)]
pub fn run_coreutils_applet(
    applet_name: &str,
    echo_serial: bool,
) -> Result<(Ring3RunOutcome, String, u64), &'static str> {
    let elf_id = coreutils_elf_id().ok_or("coreutils.elf nicht verifiziert/geladen")?;
    let elf_obj = lookup_verified_elf(elf_id).ok_or("VerifiedElf nicht im Cache")?;
    let (applet_idx, _entry) = elf_obj
        .find_applet_by_name(applet_name)
        .ok_or("unbekanntes Applet (erlaubt: mem, date, faulttest)")?;

    let t0 = crate::platform::read_tsc();
    {
        let mut cap = USER_TTY_CAPTURE.lock();
        cap.clear();
        cap.set_echo_serial(echo_serial);
    }

    let pid = {
        let mut tbl = PROCESS_TABLE.lock();
        let mut backend = KernelFrameBackend;
        let pid = tbl
            .spawn(
                SpawnRequest {
                    elf: elf_obj,
                    applet_idx: applet_idx as u16,
                    base_priority: 5,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .map_err(|e| e.as_str())?;

        // Strikt minimale Capabilities pro Applet (`No Ambient Authority`!):
        // Slot 0 = TtyWriteOnly (alle Applets)
        // Slot 1 = HeapStatsReadOnly (NUR `mem`) bzw. ReadOnlyKernelPage(ClockPage) (NUR `date`)
        if let Some(p) = tbl.get_mut(pid) {
            let _ = p.handles.insert_at(
                0,
                HandleEntry::KernelService {
                    kind: KernelServiceKind::TtyWriteOnly,
                    rights: RIGHT_CALL | RIGHT_WRITE,
                },
            );
            match applet_name {
                "mem" => {
                    let _ = p.handles.insert_at(
                        1,
                        HandleEntry::KernelService {
                            kind: KernelServiceKind::HeapStatsReadOnly,
                            rights: RIGHT_CALL | RIGHT_READ,
                        },
                    );
                }
                "date" => {
                    let _ = p.handles.insert_at(
                        1,
                        HandleEntry::ReadOnlyKernelPage {
                            kind: KernelPageKind::ClockPage,
                            rights: RIGHT_READ,
                        },
                    );
                }
                _ => {}
            }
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
        cap.set_echo_serial(true);
        cap.take_string()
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

    Ok((outcome, captured, dt))
}

/// Lädt `/boot/efi/EFI/FERRUM/coreutils.elf` einmalig beim Boot, prüft die Ed25519-Signatur
/// via `VerifiedElfCache` und führt den Ring-3-Boot-Selbsttest (`mem`, `date` kalt + `date` warm) aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
pub fn boot_load_and_selftest_coreutils<F: FnMut(&str)>(
    vfs: &mut crate::fs::VfsState,
    storage: &mut crate::drivers::storage::BlockSubsystem,
    usb: &mut crate::drivers::usb::UsbSubsystem,
    plat: &mut dyn ferrum_common::HalPlatform,
    tsc_hz: u64,
    mut emit: F,
) {
    let mut line = String::new();
    let meta = match vfs.stat_path(COREUTILS_ESP_PATH, storage, usb, plat) {
        Ok(m) => m,
        Err(e) => {
            let _ = writeln!(
                line,
                "[PROC-ERR] coreutils.elf fehlt unter {} ({}) — Ring-3-Boot-Selbsttest uebersprungen",
                COREUTILS_ESP_PATH,
                e.as_str()
            );
            emit(&line);
            return;
        }
    };
    if meta.size == 0 || meta.size > 2 * 1024 * 1024 {
        let _ = writeln!(
            line,
            "[PROC-ERR] coreutils.elf ungueltige Groesse {} B",
            meta.size
        );
        emit(&line);
        return;
    }

    let mut buf = Vec::new();
    if buf.try_reserve_exact(meta.size as usize).is_err() {
        emit("[PROC-ERR] OOM beim Laden von coreutils.elf\n");
        return;
    }
    buf.resize(meta.size as usize, 0);
    let mut off = 0u64;
    while off < meta.size {
        let want = (meta.size - off).min(4096) as usize;
        match vfs.read_file_range(
            COREUTILS_ESP_PATH,
            off,
            &mut buf[off as usize..off as usize + want],
            storage,
            usb,
            plat,
        ) {
            Ok(0) => break,
            Ok(n) => off += n as u64,
            Err(e) => {
                let _ = writeln!(
                    line,
                    "[PROC-ERR] coreutils.elf Lesefehler bei off={}: {}",
                    off,
                    e.as_str()
                );
                emit(&line);
                return;
            }
        }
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
                "[PROC-ERR] coreutils.elf Signatur-/W^X-Verifikation fehlgeschlagen: {} ({} B)",
                reason,
                buf.len()
            );
            emit(&line);
            return;
        }
    };
    let verify_us = ticks_to_us(crate::platform::read_tsc().wrapping_sub(t0), tsc_hz);
    COREUTILS_ELF_ID.store(elf_id.0, Ordering::Release);

    let applet_cnt = lookup_verified_elf(elf_id)
        .map(|o| o.applets.len())
        .unwrap_or(0);
    let _ = writeln!(
        line,
        "[PROC] coreutils.elf verified ({} B, {} applets, {} us, key_id={})",
        buf.len(),
        applet_cnt,
        verify_us,
        ferrum_common::uelf::DEFAULT_USER_ELF_KEY_ID
    );
    emit(&line);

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

/// Führt die M11-Shell-Befehle (`run`, `ps`, `capls`, `ipctrace`, `ipcbench`) aus.
/// Ausgelagert als `#[inline(never)]`, um das Stack-Frame von `execute_command` schlank zu halten.
#[inline(never)]
pub fn try_execute_proc_command(cmd: &str, tsc_hz: u64, out: &mut String) -> bool {
    if cmd == "ps" {
        let tbl = PROCESS_TABLE.lock();
        let summaries = tbl.snapshot_summaries();
        let spawns = tbl.total_spawns;
        let exits = tbl.total_exits;
        let faults = tbl.total_faults;
        let rebirths = tbl.parked_pool().total_rebirths;
        drop(tbl);
        format_ps_table(&summaries, spawns, exits, faults, rebirths, out);
        return true;
    }

    if cmd == "capls" || cmd.starts_with("capls ") {
        let arg = cmd.strip_prefix("capls").unwrap_or("").trim();
        let filter_slot = if arg.is_empty() {
            None
        } else {
            arg.split(':').next().and_then(|s| s.parse::<usize>().ok())
        };
        let tbl = PROCESS_TABLE.lock();
        let mut shown = 0usize;
        for slot_idx in 0..crate::proc::table::MAX_PROCESSES {
            if let Some(f) = filter_slot {
                if slot_idx != f {
                    continue;
                }
            }
            if let Some(p) = tbl.slot_ref(slot_idx) {
                let mut entries = Vec::new();
                for (i, e) in p.handles.slots.iter().enumerate() {
                    if !e.is_empty() {
                        entries.push((i as u32, *e));
                    }
                }
                format_capls_entries(p.id, &entries, out);
                shown += 1;
            }
        }
        drop(tbl);
        if shown == 0 {
            let _ = writeln!(out, "[CAPLS] kein passender Prozess-Slot belegt");
        }
        return true;
    }

    if cmd == "ipctrace" || cmd.starts_with("ipctrace ") {
        let arg = cmd.strip_prefix("ipctrace").unwrap_or("").trim();
        match arg {
            "on" => {
                IPC_TRACE_ENABLED.store(true, Ordering::Relaxed);
                let _ = writeln!(out, "[IPCTRACE] aktiviert");
            }
            "off" => {
                IPC_TRACE_ENABLED.store(false, Ordering::Relaxed);
                let _ = writeln!(out, "[IPCTRACE] deaktiviert");
            }
            "clear" => {
                IPC_TRACE_RING.lock().clear();
                let _ = writeln!(out, "[IPCTRACE] Ringpuffer geleert");
            }
            _ => {
                let enabled = IPC_TRACE_ENABLED.load(Ordering::Relaxed);
                let (snap, total) = {
                    let ring = IPC_TRACE_RING.lock();
                    (ring.snapshot_vec(), ring.total_events)
                };
                format_ipctrace_ring(enabled, &snap, snap.len(), total, tsc_hz, out);
            }
        }
        return true;
    }

    if cmd == "run" || cmd.starts_with("run ") {
        let applet = cmd.strip_prefix("run").unwrap_or("").trim();
        if applet.is_empty() {
            let _ = writeln!(out, "[RUN] usage: run <mem|date|faulttest>");
            return true;
        }
        match run_coreutils_applet(applet, false) {
            Ok((Ring3RunOutcome::Exited(code), captured, ticks)) => {
                if !captured.is_empty() {
                    out.push_str(&captured);
                    if !captured.ends_with('\n') {
                        out.push('\n');
                    }
                }
                let _ = writeln!(
                    out,
                    "[PROC] '{}' exited with code={} ({} us)",
                    applet,
                    code,
                    ticks_to_us(ticks, tsc_hz)
                );
            }
            Ok((Ring3RunOutcome::Faulted(fi), captured, ticks)) => {
                if !captured.is_empty() {
                    out.push_str(&captured);
                    if !captured.ends_with('\n') {
                        out.push('\n');
                    }
                }
                let _ = writeln!(
                    out,
                    "[PROC] '{}' isolated Ring-3 fault: vec={} err=0x{:X} cr2=0x{:X} rip=0x{:X} ({} us, 0 kernel impact)",
                    applet,
                    fi.vector,
                    fi.error_code,
                    fi.cr2,
                    fi.rip,
                    ticks_to_us(ticks, tsc_hz)
                );
            }
            Ok((Ring3RunOutcome::NotRunnable, _, _)) => {
                let _ = writeln!(out, "[PROC] '{}' nicht ausfuehrbar", applet);
            }
            Err(e) => {
                let _ = writeln!(out, "[PROC] run '{}': {}", applet, e);
            }
        }
        return true;
    }

    if cmd == "ipcbench" {
        run_ipcbench(tsc_hz, out);
        return true;
    }

    false
}

/// Führt die M11-`RDTSC`-Mikrobenchmark-Suite aus (`ClockPage`, `Parked`-Warm-Rebirth, Kalt-Spawn).
#[inline(never)]
fn run_ipcbench(tsc_hz: u64, out: &mut String) {
    let _ = writeln!(
        out,
        "[IPCBENCH] FerrumOS M11 RDTSC Microbenchmarks (tsc_hz={})",
        tsc_hz
    );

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
    let _ = writeln!(
        out,
        "  ClockPage Seqlock read  : {} ns/op ({} cyc, sink=0x{:X})",
        clk_ns,
        clk_cyc,
        acc & 0xFFFF
    );

    if coreutils_elf_id().is_none() {
        let _ = writeln!(
            out,
            "  Ring-3 Benchmarks       : uebersprungen (coreutils.elf nicht geladen)"
        );
        return;
    }

    // 2. Kalt-Spawn (`Parked`-Pool vorher leeren, dann `date` kalt ausführen)
    {
        let mut tbl = PROCESS_TABLE.lock();
        let mut backend = KernelFrameBackend;
        while tbl.shrink_parked_oom(&mut backend) {}
    }
    if let Ok((_, _, cold_ticks)) = run_coreutils_applet("date", false) {
        let _ = writeln!(
            out,
            "  Cold spawn->date->park  : {} us ({} cyc)",
            ticks_to_us(cold_ticks, tsc_hz),
            cold_ticks
        );
    }

    // 3. Warm-Rebirth aus `Parked`-Pool (5 Durchläufe `date`)
    let mut warm_total = 0u64;
    let mut warm_ok = 0u64;
    for _ in 0..5 {
        if let Ok((Ring3RunOutcome::Exited(0), _, dt)) = run_coreutils_applet("date", false) {
            warm_total = warm_total.saturating_add(dt);
            warm_ok += 1;
        }
    }
    if let Some(avg) = warm_total.checked_div(warm_ok) {
        let _ = writeln!(
            out,
            "  Warm rebirth->date->park: {} us ({} cyc, avg over {})",
            ticks_to_us(avg, tsc_hz),
            avg,
            warm_ok
        );
    }

    // 4. Register-RPC (`mem` ruft `HeapStatsReadOnly` + `TtyWriteOnly` Lease auf)
    if let Ok((_, _, mem_ticks)) = run_coreutils_applet("mem", false) {
        let _ = writeln!(
            out,
            "  Ring-3 mem (RPC+Lease)  : {} us ({} cyc)",
            ticks_to_us(mem_ticks, tsc_hz),
            mem_ticks
        );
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
        assert!(cap_out.contains("TtyWriteOnly"));
        assert!(cap_out.contains("C--W--"));
        assert!(cap_out.contains("ClockPage"));
        assert!(cap_out.contains("--R---"));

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
}
