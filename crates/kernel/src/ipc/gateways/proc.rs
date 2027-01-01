//! Ring-0-Prozess- & IPC-Gateway („Pseudo-Inbox“, `ProcGateway`, Slot `12`) für `procutils.elf`:
//! - `RIGHT_READ` (`CAP_BIT_PROC_RO`): `OP_PROC_PS`, `OP_PROC_CAPLS`, `OP_PROC_IPCTRACE`
//! - `RIGHT_WRITE` (`CAP_BIT_PROC_CTRL`): `OP_PROC_IPCTRACE_CTRL`, `OP_PROC_IPCBENCH`

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::Ordering;

use ferrum_common::uabi::{
    OP_PROC_CAPLS, OP_PROC_DRVKILL, OP_PROC_IPCBENCH, OP_PROC_IPCTRACE, OP_PROC_IPCTRACE_CTRL,
    OP_PROC_PS,
};

use crate::ipc::gateways::write_text_chunk_to_lease;
use crate::ipc::services::{IPC_TRACE_ENABLED, IPC_TRACE_RING};
use crate::mm::sync::IrqSpinLock;
use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ, RIGHT_WRITE};
use crate::proc::sched_proc::PROCESS_TABLE;
use crate::proc::table::LeaseDesc;
use crate::shell::proc_cmds::{
    format_capls_entries, format_ipctrace_ring, format_ps_table, run_ipcbench, IpcBenchFormat,
};

/// Zwischenspeicher für den letzten `ipcbench`-Report (verhindert Mehrfach-Ausführung beim Chunk-Lesen).
static LAST_IPCBENCH_REPORT: IrqSpinLock<String> = IrqSpinLock::new(String::new());

/// Bedient `ProcGateway` (`Slot 12`).
#[inline(never)]
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    if kind != KernelServiceKind::ProcGateway {
        return Err(Errno::InvalidArgs);
    }
    match op_code {
        OP_PROC_PS => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let (summaries, spawns, exits, faults, rebirths) = {
                let tbl = PROCESS_TABLE.lock();
                (
                    tbl.snapshot_summaries(),
                    tbl.total_spawns,
                    tbl.total_exits,
                    tbl.total_faults,
                    tbl.parked_pool().total_rebirths,
                )
            };
            let mut out = String::new();
            format_ps_table(&summaries, spawns, exits, faults, rebirths, &mut out);
            write_text_chunk_to_lease(&out, words[0] as usize, client_pml4, leases)
        }
        OP_PROC_CAPLS => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let filter_slot = if words[0] != 0 {
                Some(words[1] as usize)
            } else {
                None
            };
            let byte_offset = words[2] as usize;
            let mut out = String::new();
            let mut shown = 0usize;
            {
                let tbl = PROCESS_TABLE.lock();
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
                        format_capls_entries(p.id, &entries, &mut out);
                        shown += 1;
                    }
                }
            }
            if shown == 0 {
                let _ = writeln!(out, "[CAPLS] kein passender Prozess-Slot belegt");
            }
            write_text_chunk_to_lease(&out, byte_offset, client_pml4, leases)
        }
        OP_PROC_IPCTRACE => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let enabled = IPC_TRACE_ENABLED.load(Ordering::Relaxed);
            let (snap, total) = {
                let ring = IPC_TRACE_RING.lock();
                (ring.snapshot_vec(), ring.total_events)
            };
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            let tsc_hz =
                crate::ipc::gateways::with_active_shell_ctx(|ctx| Ok(ctx.tsc_hz)).unwrap_or(0);
            #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
            let tsc_hz = 0u64;
            let mut out = String::new();
            format_ipctrace_ring(enabled, &snap, snap.len(), total, tsc_hz, &mut out);
            write_text_chunk_to_lease(&out, words[0] as usize, client_pml4, leases)
        }
        OP_PROC_IPCTRACE_CTRL => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            match words[0] {
                0 => {
                    IPC_TRACE_ENABLED.store(false, Ordering::Relaxed);
                    Ok([0; 5])
                }
                1 => {
                    IPC_TRACE_ENABLED.store(true, Ordering::Relaxed);
                    Ok([0; 5])
                }
                2 => {
                    IPC_TRACE_RING.lock().clear();
                    Ok([0; 5])
                }
                _ => Err(Errno::InvalidArgs),
            }
        }
        OP_PROC_IPCBENCH => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let format = IpcBenchFormat::from_u64(words[1]).ok_or(Errno::InvalidArgs)?;
            let byte_offset = words[0] as usize;
            if byte_offset == 0 {
                #[cfg(all(target_arch = "x86_64", target_os = "none"))]
                let tsc_hz =
                    crate::ipc::gateways::with_active_shell_ctx(|ctx| Ok(ctx.tsc_hz)).unwrap_or(0);
                #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
                let tsc_hz = 0u64;
                let mut report = String::new();
                run_ipcbench(tsc_hz, format, &mut report);
                *LAST_IPCBENCH_REPORT.lock() = report;
            }
            let text = LAST_IPCBENCH_REPORT.lock().clone();
            write_text_chunk_to_lease(&text, byte_offset, client_pml4, leases)
        }
        OP_PROC_DRVKILL => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let svc = match words[0] {
                0 => crate::proc::supervisor::ServiceId::Usb,
                1 => crate::proc::supervisor::ServiceId::Storage,
                2 => crate::proc::supervisor::ServiceId::Vfs,
                3 => crate::proc::supervisor::ServiceId::Audio,
                _ => return Err(Errno::InvalidArgs),
            };
            let byte_offset = words[1] as usize;
            let mut out = String::new();
            if byte_offset == 0 {
                let now_ms = crate::arch::irq::timer_ticks_ms().max(1);
                match crate::proc::supervisor::inject_driver_fault_and_recover(svc, now_ms) {
                    crate::proc::supervisor::RecoveryOutcome::Respawned {
                        service,
                        old_pid,
                        new_pid,
                        restart_count,
                    } => {
                        let _ = writeln!(
                            out,
                            "[SUPV-RESTART] {} faulted (#PF) -> DMA/IRQ teardown -> PeerDead -> respawned (pid {}:{} -> {}:{}, restarts={})",
                            service.name(),
                            old_pid.slot,
                            old_pid.generation,
                            new_pid.slot,
                            new_pid.generation,
                            restart_count,
                        );
                    }
                    crate::proc::supervisor::RecoveryOutcome::CrashLoopHalted {
                        service,
                        old_pid,
                    } => {
                        let _ = writeln!(
                            out,
                            "[SUPV-HALT] {} (pid {}:{}) crash-loop brake tripped",
                            service.name(),
                            old_pid.slot,
                            old_pid.generation,
                        );
                    }
                    crate::proc::supervisor::RecoveryOutcome::NotSupervised => {
                        let _ = writeln!(
                            out,
                            "[DRVKILL] service '{}' not loaded in supervisor",
                            svc.name()
                        );
                    }
                }
            }
            write_text_chunk_to_lease(&out, byte_offset, client_pml4, leases)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::handle::RIGHT_CALL;

    #[test]
    fn proc_gateway_isolates_ro_and_ctrl_rights() {
        for ctrl_op in [OP_PROC_IPCTRACE_CTRL, OP_PROC_IPCBENCH, OP_PROC_DRVKILL] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::ProcGateway,
                    RIGHT_CALL | RIGHT_READ,
                    ctrl_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle),
                "ProcGateway ctrl op 0x{:X} muss ohne RIGHT_WRITE scheitern",
                ctrl_op
            );
        }
        for ro_op in [OP_PROC_PS, OP_PROC_CAPLS, OP_PROC_IPCTRACE] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::ProcGateway,
                    RIGHT_CALL | RIGHT_WRITE,
                    ro_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle)
            );
        }
        assert_eq!(
            dispatch(
                KernelServiceKind::ProcGateway,
                RIGHT_CALL | RIGHT_WRITE,
                OP_PROC_IPCBENCH,
                [0, 3, 0, 0, 0],
                0,
                &[],
            ),
            Err(Errno::InvalidArgs)
        );
    }
}
