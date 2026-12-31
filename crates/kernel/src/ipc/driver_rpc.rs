//! Synchrone, deadlocksichere Ring-0 → Ring-3-Treiber-RPC-Bridge (`Phase B`).
//!
//! Ermöglicht dem Kernel (Boot-Sequenz, HUD-Loop, `VfsGateway`, `HwGateway`), überwachte
//! Ring-3-Treiber-Server (`usb-drv`, `storage-drv`, `vfs-server`, `audio-drv`) synchron per
//! `ProcessId::KERNEL_RPC` + `64-KiB`-`SharedMem`-Transferfenster aufzurufen:
//! - Funktioniert deterministisch sowohl unter `-smp 1` (Single-Core) als auch unter `-smp 2`/`-smp 4`
//! - Unterstützt volle Ring-3↔Ring-3-Ketten (`vfs-server -> storage-drv -> usb-drv`) via Direct Handoff
//! - Fängt Ring-3-Treiber-Faults (`#PF`/`#GP`/`#UD`) nahtlos ab und triggert sofort den Supervisor-Respawn!

use crate::ipc::shmem::SHMEM_TABLE;
use crate::proc::elf_cache::KernelFrameBackend;
use crate::proc::handle::{Errno, HandleEntry, ProcessId};
use crate::proc::sched_proc::{
    run_process_sync, store_kernel_rpc_reply, take_kernel_rpc_reply, Ring3RunOutcome, PROCESS_TABLE,
};
use crate::proc::supervisor::{ServiceId, SUPERVISOR};
use crate::proc::table::ProcessState;

/// Antwort eines Ring-3-Treiber-Servers auf ein synchrones Kernel-RPC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriverRpcReply {
    pub status: i64,
    pub words: [u64; 5],
}

/// Schreibt Daten direkt in das `SharedMem`-Transferfenster von `svc` (über Direct Physical Map).
pub fn write_service_xfer(svc: ServiceId, offset: usize, data: &[u8]) -> Result<usize, Errno> {
    let mem_id = SUPERVISOR.lock().slot(svc).xfer_shmem;
    if mem_id.0 == 0 {
        return Err(Errno::InvalidHandle);
    }
    let shmem = SHMEM_TABLE.lock();
    let obj = shmem.get(mem_id).ok_or(Errno::InvalidHandle)?;
    let backend = KernelFrameBackend;
    Ok(obj.write_bytes(offset, data, &backend))
}

/// Liest Daten direkt aus dem `SharedMem`-Transferfenster von `svc` (über Direct Physical Map).
pub fn read_service_xfer(svc: ServiceId, offset: usize, dst: &mut [u8]) -> Result<usize, Errno> {
    let mem_id = SUPERVISOR.lock().slot(svc).xfer_shmem;
    if mem_id.0 == 0 {
        return Err(Errno::InvalidHandle);
    }
    let shmem = SHMEM_TABLE.lock();
    let obj = shmem.get(mem_id).ok_or(Errno::InvalidHandle)?;
    let backend = KernelFrameBackend;
    Ok(obj.read_bytes(offset, dst, &backend))
}

/// Führt ein synchrones Ring-0 → Ring-3-RPC gegen den überwachten Treiber-Dienst `svc` aus.
///
/// 1. Optionales Schreiben von `in_bytes` in das `64-KiB`-`SharedMem`-Transferfenster ab Offset `0`.
/// 2. Injiziert eine Einmal-`ReplyCap { client: ProcessId::KERNEL_RPC }` in den `RecvBlocked`-Server
///    und weckt ihn über `run_process_sync`.
/// 3. Falls der Server während des RPCs faultet (`Ring3RunOutcome::Faulted`), wird sofort die
///    Supervisor-Fault-Recovery ausgelöst (`DMA/VT-d/IRQ`-Teardown + Respawn aus `VerifiedElfCache`)
///    und `Err(Errno::PeerDead)` geliefert.
/// 4. Bei Erfolg werden Antwort-Register + optional `out_buf` aus dem `SharedMem`-Fenster gelesen.
pub fn call_service_rpc(
    svc: ServiceId,
    op_code: u16,
    words: [u64; 5],
    in_bytes: &[u8],
    out_buf: Option<&mut [u8]>,
) -> Result<DriverRpcReply, Errno> {
    if !in_bytes.is_empty() {
        let written = write_service_xfer(svc, 0, in_bytes)?;
        if written < in_bytes.len() {
            return Err(Errno::LeaseBounds);
        }
    }

    let srv_pid = SUPERVISOR.lock().slot(svc).current_pid;
    if !srv_pid.is_valid() {
        return Err(Errno::PeerDead);
    }

    // Eventuell bereits zwischengespeicherte äußere Antwort für geschachtelte Calls sichern.
    let saved_outer_reply = take_kernel_rpc_reply();

    // Nachricht + Einmal-`ReplyCap(KERNEL_RPC)` in den `RecvBlocked`-Server einsetzen.
    {
        let mut tbl = PROCESS_TABLE.lock();
        let tok = tbl.next_reply_token();
        let Some(srv) = tbl.get_mut(srv_pid) else {
            if let Some((st, ws)) = saved_outer_reply {
                store_kernel_rpc_reply(st, ws);
            }
            return Err(Errno::PeerDead);
        };
        if srv.state != ProcessState::RecvBlocked {
            if let Some((st, ws)) = saved_outer_reply {
                store_kernel_rpc_reply(st, ws);
            }
            return Err(Errno::WouldDeadlock);
        }
        let Some(reply_handle) = srv.handles.insert(HandleEntry::ReplyCap {
            client: ProcessId::KERNEL_RPC,
            token: tok,
        }) else {
            if let Some((st, ws)) = saved_outer_reply {
                store_kernel_rpc_reply(st, ws);
            }
            return Err(Errno::OutOfMemory);
        };
        srv.state = ProcessState::Ready;
        srv.ipc_deadline_ms = 0;
        srv.ipc_msg_sender = Some(ProcessId::KERNEL_RPC);
        srv.saved_frame.rax = 0;
        srv.saved_frame.rdi = crate::ipc::sync_rpc::PackedCallArg {
            target_handle: reply_handle,
            op_code,
            lease_count: 0,
            flags: 0,
        }
        .pack();
        srv.saved_frame.rsi = words[0];
        srv.saved_frame.rdx = words[1];
        srv.saved_frame.r10 = words[2];
        srv.saved_frame.r8 = words[3];
        srv.saved_frame.r9 = words[4];
    }

    let run_res = run_process_sync(srv_pid);
    let reply = take_kernel_rpc_reply();

    if let Some((st, ws)) = saved_outer_reply {
        store_kernel_rpc_reply(st, ws);
    }

    match run_res {
        Ring3RunOutcome::Faulted(fi) => {
            let now_ms = crate::arch::irq::timer_ticks_ms().max(1);
            let _ = crate::proc::supervisor::recover_faulted_service(
                svc, srv_pid, fi.vector, fi.cr2, now_ms,
            );
            Err(Errno::PeerDead)
        }
        Ring3RunOutcome::NotRunnable => Err(Errno::PeerDead),
        Ring3RunOutcome::Exited(_) => {
            let Some((status, rep_words)) = reply else {
                return Err(Errno::PeerDead);
            };
            if let Some(dst) = out_buf {
                if !dst.is_empty() {
                    let _ = read_service_xfer(svc, 0, dst)?;
                }
            }
            Ok(DriverRpcReply {
                status,
                words: rep_words,
            })
        }
    }
}

/// Führt einen kurzen Register-RPC ohne Payload-Kopien aus (`in_bytes = &[]`, `out_buf = None`).
#[inline]
pub fn call_service_words(
    svc: ServiceId,
    op_code: u16,
    words: [u64; 5],
) -> Result<DriverRpcReply, Errno> {
    call_service_rpc(svc, op_code, words, &[], None)
}
