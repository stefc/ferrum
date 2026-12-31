//! 3-stufiges Capability-IPC (`Phase A`), `ClockPage` & Ring-0-`KernelService`-Gateways (M11).
//!
//! - `sync_rpc`: Stufe 1 (`sys_call`, `sys_recv`, `sys_reply`, Direct Handoff, Priority Inheritance)
//! - `lease`: Stufe 2 (`sys_lease_io`, `100 %` `SMAP`-sicher über Direct Physical Map)
//! - `pulse`: Stufe 3a (`sys_pulse`, `O(1)` 64-Bit-Koaleszierung)
//! - `shmem`: Stufe 3b (`sys_mem_map`, RAM-`SharedMem` & `ReadOnlyKernelPage`)
//! - `clock_page`: Zero-Syscall-`ClockPage` (`Seqlock` + `lfence; rdtsc`)
//! - `services`: `HeapStatsReadOnly`, `TtyWriteOnly` & `ipctrace`-Ringpuffer

pub mod clock_page;
pub mod dma_mem;
pub mod driver_rpc;
pub mod gateways;
pub mod irq_ctrl;
pub mod lease;
pub mod pci_cap;
pub mod pipe_stream;
pub mod pulse;
pub mod services;
pub mod shmem;
pub mod sync_rpc;

use ferrum_hal::clock::UtcDateTime;

use crate::arch::syscall::{SyscallFrame, SyscallReturnMode};
use crate::proc::elf_cache::KernelFrameBackend;
use crate::proc::handle::{Errno, HandleEntry, ProcessId};
use crate::proc::sched_proc::{
    copy_from_user_smap_safe, register_ipc_hook, switch_active_user_process, PROCESS_TABLE,
    SYS_CALL, SYS_LEASE_IO, SYS_MEM_MAP, SYS_PULSE, SYS_RECV, SYS_REPLY,
};
use crate::proc::table::LeaseDesc;

/// Initialisiert die globale `ClockPage` und verdrahtet alle IPC-Syscalls (`2..=6`, `8`)
/// sowie die domänenspezifischen `Phase-A`-`KernelService`-Gateways („Pseudo-Inboxes“).
pub fn init(boot_start_tsc: u64, tsc_hz: u64, rtc_utc: UtcDateTime) {
    let _ = clock_page::init_global(boot_start_tsc, tsc_hz, rtc_utc);
    services::register_extended_gateway_hook(gateways::dispatch);
    register_ipc_hook(ipc_syscall_dispatch);
}

/// Aktualisiert im `1-Hz`-RTC-Tick die `ClockPage` und prüft IPC-Timeouts.
pub fn on_1hz_rtc_tick(now_tsc: u64, now_ms: u64, rtc_utc: UtcDateTime) {
    clock_page::update_global_1hz(now_tsc, rtc_utc);
    let _ = sync_rpc::sweep_ipc_timeouts(&mut PROCESS_TABLE.lock(), now_ms);
}

/// Zentraler Syscall-Hook für `SYS_CALL`, `SYS_RECV`, `SYS_REPLY`, `SYS_PULSE`,
/// `SYS_LEASE_IO` und `SYS_MEM_MAP`.
fn ipc_syscall_dispatch(caller: ProcessId, frame: &mut SyscallFrame) -> Option<SyscallReturnMode> {
    let t0 = crate::platform::read_tsc();
    match frame.rax {
        SYS_CALL => Some(dispatch_sys_call(caller, frame, t0)),
        SYS_RECV => Some(dispatch_sys_recv(caller, frame, t0)),
        SYS_REPLY => Some(dispatch_sys_reply(caller, frame, t0)),
        SYS_PULSE => {
            let handle = frame.rdi as u32;
            let bits = frame.rsi;
            let res =
                pulse::send_pulse_with_wakeup(&mut PROCESS_TABLE.lock(), caller, handle, bits);
            let status = match res {
                Ok(wakeup) => {
                    if let Some((woken_pid, prio, last_cpu)) = wakeup.woken {
                        let _ = crate::proc::sched::context::enqueue_ready_process(
                            woken_pid,
                            prio,
                            Some(last_cpu as usize),
                        );
                    }
                    0i64
                }
                Err(e) => e as i64,
            };
            frame.rax = status as u64;
            services::record_trace(
                services::IpcTraceKind::Pulse,
                caller,
                handle,
                0,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            Some(SyscallReturnMode::SysretUser)
        }
        SYS_LEASE_IO => {
            let reply_handle = frame.rdi as u32;
            let lease_idx = frame.rsi as usize;
            let offset = frame.rdx as u32;
            let server_buf = frame.r10;
            let len = frame.r8 as u32;
            let dir = frame.r9;
            let max_pa = crate::mm::paging::detect_max_phys_bits();
            let backend = KernelFrameBackend;
            let res = lease::handle_sys_lease_io(
                &PROCESS_TABLE.lock(),
                caller,
                reply_handle,
                lease_idx,
                offset,
                server_buf,
                len,
                dir,
                max_pa,
                &backend,
            );
            let status = match res {
                Ok(n) => n as i64,
                Err(e) => e as i64,
            };
            frame.rax = status as u64;
            services::record_trace(
                services::IpcTraceKind::LeaseIo,
                caller,
                reply_handle,
                lease_idx as u16,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            Some(SyscallReturnMode::SysretUser)
        }
        SYS_MEM_MAP => {
            let handle = frame.rdi as u32;
            let hint_vaddr = frame.rsi;
            let flags = frame.rdx;
            let max_pa = crate::mm::paging::detect_max_phys_bits();
            let mut backend = KernelFrameBackend;
            let res = shmem::handle_sys_mem_map(
                &mut PROCESS_TABLE.lock(),
                &shmem::SHMEM_TABLE.lock(),
                caller,
                handle,
                hint_vaddr,
                flags,
                clock_page::global_phys(),
                max_pa,
                &mut backend,
            );
            let status = match res {
                Ok(va) => {
                    frame.rax = va;
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::MemMap,
                caller,
                handle,
                flags as u16,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            Some(SyscallReturnMode::SysretUser)
        }
        _ => None,
    }
}

fn dispatch_sys_call(caller: ProcessId, frame: &mut SyscallFrame, t0: u64) -> SyscallReturnMode {
    let packed = sync_rpc::PackedCallArg::unpack(frame.rdi);
    if packed.lease_count > 4 {
        frame.rax = Errno::InvalidArgs.as_u64();
        return SyscallReturnMode::SysretUser;
    }

    let (entry, client_pml4) = {
        let tbl = PROCESS_TABLE.lock();
        let Some(p) = tbl.get(caller) else {
            frame.rax = Errno::InvalidHandle.as_u64();
            return SyscallReturnMode::SysretUser;
        };
        let Some(e) = p.handles.get(packed.target_handle).copied() else {
            frame.rax = Errno::InvalidHandle.as_u64();
            return SyscallReturnMode::SysretUser;
        };
        (e, p.pml4_phys)
    };

    // Optionale LeaseDesc-Tabelle (1..=4 Einträge) SMAP-sicher aus Ring 3 lesen.
    let mut leases = [LeaseDesc::default(); 4];
    if packed.lease_count > 0 {
        let byte_len = (packed.lease_count as usize) * core::mem::size_of::<LeaseDesc>();
        let max_pa = crate::mm::paging::detect_max_phys_bits();
        let backend = KernelFrameBackend;
        let dst =
            unsafe { core::slice::from_raw_parts_mut(leases.as_mut_ptr() as *mut u8, byte_len) };
        if let Err(e) = copy_from_user_smap_safe(client_pml4, frame.r9, dst, max_pa, &backend) {
            frame.rax = e.as_u64();
            return SyscallReturnMode::SysretUser;
        }
    }

    let words = [frame.rsi, frame.rdx, frame.r10, frame.r8, frame.r9];

    match entry {
        HandleEntry::KernelService { kind, rights } => {
            let res = services::dispatch_kernel_service(
                kind,
                rights,
                packed.op_code,
                words,
                client_pml4,
                &leases[..packed.lease_count as usize],
            );
            let status = match res {
                Ok(rep) => {
                    frame.rax = 0;
                    frame.rsi = rep[0];
                    frame.rdx = rep[1];
                    frame.r10 = rep[2];
                    frame.r8 = rep[3];
                    frame.r9 = rep[4];
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::Call,
                caller,
                kind as u32,
                packed.op_code,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        HandleEntry::ProcessControl { target } => {
            let mut backend = KernelFrameBackend;
            let res =
                PROCESS_TABLE
                    .lock()
                    .handle_process_control(target, packed.op_code, &mut backend);
            let status = match res {
                Ok(rep) => {
                    frame.rax = 0;
                    frame.rsi = rep[0];
                    frame.rdx = rep[1];
                    frame.r10 = rep[2];
                    frame.r8 = rep[3];
                    frame.r9 = rep[4];
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::Call,
                caller,
                target.pack(),
                packed.op_code,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        HandleEntry::Endpoint { .. } => {
            let now_ms = crate::arch::irq::timer_ticks_ms();
            let outcome = {
                let mut tbl = PROCESS_TABLE.lock();
                if let Some(p) = tbl.get_mut(caller) {
                    p.saved_frame = *frame;
                }
                sync_rpc::call_endpoint(
                    &mut tbl,
                    caller,
                    packed.target_handle,
                    packed.op_code,
                    packed.lease_count,
                    packed.flags,
                    words,
                    leases,
                    now_ms,
                    0,
                )
            };
            match outcome {
                Ok(sync_rpc::CallOutcome::DirectHandoff { server, .. }) => {
                    services::record_trace(
                        services::IpcTraceKind::Call,
                        caller,
                        server.pack(),
                        packed.op_code,
                        0,
                        crate::platform::read_tsc().wrapping_sub(t0),
                    );
                    switch_active_user_process(caller, server, frame)
                        .unwrap_or(SyscallReturnMode::SysretUser)
                }
                Ok(sync_rpc::CallOutcome::BlockedSend) => {
                    let cpu = crate::arch::syscall::current_cpu_id();
                    let next = crate::proc::sched::context::dequeue_next_ready_for_cpu(cpu)
                        .or_else(|| PROCESS_TABLE.lock().pick_next_ready());
                    if let Some(next_pid) = next {
                        switch_active_user_process(caller, next_pid, frame)
                            .unwrap_or(SyscallReturnMode::SysretUser)
                    } else {
                        frame.rax = Errno::WouldDeadlock.as_u64();
                        SyscallReturnMode::SysretUser
                    }
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    SyscallReturnMode::SysretUser
                }
            }
        }
        HandleEntry::PciDevice {
            bdf,
            class_code,
            allowed_bars_mask,
            rights,
        } => {
            let res = pci_cap::dispatch_pci_device_kernel(
                bdf,
                class_code,
                allowed_bars_mask,
                rights,
                packed.op_code,
                words,
            );
            let status = match res {
                Ok(rep) => {
                    frame.rax = 0;
                    frame.rsi = rep[0];
                    frame.rdx = rep[1];
                    frame.r10 = rep[2];
                    frame.r8 = rep[3];
                    frame.r9 = rep[4];
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::Call,
                caller,
                bdf as u32,
                packed.op_code,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        HandleEntry::IrqControl {
            vector,
            level_triggered,
            rights,
            ..
        } => {
            let res = irq_ctrl::dispatch_irq_control(
                caller,
                vector,
                level_triggered,
                rights,
                packed.op_code,
                words,
            );
            let status = match res {
                Ok(rep) => {
                    frame.rax = 0;
                    frame.rsi = rep[0];
                    frame.rdx = rep[1];
                    frame.r10 = rep[2];
                    frame.r8 = rep[3];
                    frame.r9 = rep[4];
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::Call,
                caller,
                vector as u32,
                packed.op_code,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        HandleEntry::DmaPool {
            domain_id,
            bdf,
            max_pages,
            rights,
        } => {
            let res = dma_mem::dispatch_dma_pool(
                caller,
                domain_id,
                bdf,
                max_pages,
                rights,
                packed.op_code,
                words,
            );
            let status = match res {
                Ok(rep) => {
                    frame.rax = 0;
                    frame.rsi = rep[0];
                    frame.rdx = rep[1];
                    frame.r10 = rep[2];
                    frame.r8 = rep[3];
                    frame.r9 = rep[4];
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::Call,
                caller,
                domain_id as u32,
                packed.op_code,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        HandleEntry::DmaMem { dma_id, rights } => {
            let res = dma_mem::dispatch_dma_mem(dma_id, rights, packed.op_code);
            let status = match res {
                Ok(rep) => {
                    frame.rax = 0;
                    frame.rsi = rep[0];
                    frame.rdx = rep[1];
                    frame.r10 = rep[2];
                    frame.r8 = rep[3];
                    frame.r9 = rep[4];
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::Call,
                caller,
                dma_id,
                packed.op_code,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        HandleEntry::HeapPool { max_pages, rights } => {
            let res = if packed.op_code == ferrum_common::uabi::OP_HEAP_ALLOC_PAGES {
                let max_pa = crate::mm::paging::detect_max_phys_bits();
                let mut backend = KernelFrameBackend;
                shmem::handle_heap_alloc_pages(
                    &mut PROCESS_TABLE.lock(),
                    caller,
                    max_pages,
                    rights,
                    words[0] as usize,
                    max_pa,
                    &mut backend,
                )
            } else {
                Err(Errno::InvalidArgs)
            };
            let status = match res {
                Ok(rep) => {
                    frame.rax = 0;
                    frame.rsi = rep[0];
                    frame.rdx = rep[1];
                    frame.r10 = rep[2];
                    frame.r8 = rep[3];
                    frame.r9 = rep[4];
                    0i64
                }
                Err(e) => {
                    frame.rax = e.as_u64();
                    e as i64
                }
            };
            services::record_trace(
                services::IpcTraceKind::Call,
                caller,
                max_pages,
                packed.op_code,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        _ => {
            frame.rax = Errno::InvalidHandle.as_u64();
            SyscallReturnMode::SysretUser
        }
    }
}

fn dispatch_sys_recv(caller: ProcessId, frame: &mut SyscallFrame, t0: u64) -> SyscallReturnMode {
    let pulse_mask = frame.rdi;
    let flags = frame.rsi as u8;
    let outcome = {
        let mut tbl = PROCESS_TABLE.lock();
        if let Some(p) = tbl.get_mut(caller) {
            p.saved_frame = *frame;
        }
        sync_rpc::recv_message(&mut tbl, caller, pulse_mask, flags)
    };
    match outcome {
        Ok(sync_rpc::RecvOutcome::Pulse(bits)) => {
            frame.rax = 0;
            frame.rdi = bits;
            services::record_trace(
                services::IpcTraceKind::Recv,
                caller,
                0,
                0,
                0,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        Ok(sync_rpc::RecvOutcome::Message {
            reply_handle,
            op_code,
            lease_count,
            flags,
            words,
            ..
        }) => {
            frame.rax = 0;
            frame.rdi = sync_rpc::PackedCallArg {
                target_handle: reply_handle,
                op_code,
                lease_count,
                flags,
            }
            .pack();
            frame.rsi = words[0];
            frame.rdx = words[1];
            frame.r10 = words[2];
            frame.r8 = words[3];
            frame.r9 = words[4];
            services::record_trace(
                services::IpcTraceKind::Recv,
                caller,
                reply_handle,
                op_code,
                0,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            SyscallReturnMode::SysretUser
        }
        Ok(sync_rpc::RecvOutcome::Blocked) => {
            let cpu = crate::arch::syscall::current_cpu_id();
            let is_daemon = PROCESS_TABLE
                .lock()
                .get(caller)
                .map(|p| p.is_daemon())
                .unwrap_or(false);
            let next = crate::proc::sched::context::dequeue_next_ready_for_cpu(cpu)
                .or_else(|| PROCESS_TABLE.lock().pick_next_ready());
            if let Some(next_pid) = next {
                switch_active_user_process(caller, next_pid, frame)
                    .unwrap_or(SyscallReturnMode::SysretUser)
            } else if is_daemon {
                // Dauerhafter Daemon bleibt `RecvBlocked`, sichert FPU und gibt diese CPU frei!
                crate::proc::sched_proc::save_current_user_fpu();
                crate::proc::sched_proc::restore_kernel_address_space();
                crate::proc::sched_proc::populate_ring0_return_frame(frame, 0)
            } else {
                frame.rax = Errno::Timeout.as_u64();
                SyscallReturnMode::SysretUser
            }
        }
        Err(e) => {
            frame.rax = e.as_u64();
            SyscallReturnMode::SysretUser
        }
    }
}

fn dispatch_sys_reply(caller: ProcessId, frame: &mut SyscallFrame, t0: u64) -> SyscallReturnMode {
    let reply_handle = frame.rdi as u32;
    let status = frame.rsi as i64;
    let words = [frame.rdx, frame.r10, frame.r8, frame.r9, 0];

    // Fastpath: Antwort auf ein synchrones Ring-0-Treiber-RPC (`ProcessId::KERNEL_RPC`).
    // Der Server läuft danach direkt weiter bis zu seinem nächsten `sys_recv`, damit er
    // sauber in `RecvBlocked` parkt und ggf. noch `Ready` Subserver zu Ende laufen lässt.
    let is_kernel_rpc = {
        let mut tbl = PROCESS_TABLE.lock();
        if let Some(srv) = tbl.get_mut(caller) {
            if matches!(
                srv.handles.get(reply_handle),
                Some(HandleEntry::ReplyCap { client, .. }) if *client == ProcessId::KERNEL_RPC
            ) {
                let _ = srv.handles.take(reply_handle);
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if is_kernel_rpc {
        crate::proc::sched_proc::store_kernel_rpc_reply(
            status,
            [words[0], words[1], words[2], words[3], words[4]],
        );
        services::record_trace(
            services::IpcTraceKind::Reply,
            caller,
            ProcessId::KERNEL_RPC.pack(),
            0,
            status,
            crate::platform::read_tsc().wrapping_sub(t0),
        );
        frame.rax = 0;
        return SyscallReturnMode::SysretUser;
    }

    let res = {
        let mut tbl = PROCESS_TABLE.lock();
        if let Some(p) = tbl.get_mut(caller) {
            p.saved_frame = *frame;
            p.saved_frame.rax = 0;
        }
        sync_rpc::reply_message(&mut tbl, caller, reply_handle, status, words)
    };
    match res {
        Ok(client_pid) => {
            services::record_trace(
                services::IpcTraceKind::Reply,
                caller,
                client_pid.pack(),
                0,
                status,
                crate::platform::read_tsc().wrapping_sub(t0),
            );
            // Direct Handoff zurück an den aufgeweckten Client, falls höhere Priorität.
            let switch_to_client = {
                let tbl = PROCESS_TABLE.lock();
                match (tbl.get(caller), tbl.get(client_pid)) {
                    (Some(s), Some(c)) => c.effective_priority >= s.effective_priority,
                    _ => false,
                }
            };
            if switch_to_client {
                if let Some(s) = PROCESS_TABLE.lock().get_mut(caller) {
                    s.state = crate::proc::table::ProcessState::Ready;
                }
                switch_active_user_process(caller, client_pid, frame)
                    .unwrap_or(SyscallReturnMode::SysretUser)
            } else {
                frame.rax = 0;
                SyscallReturnMode::SysretUser
            }
        }
        Err(e) => {
            frame.rax = e.as_u64();
            SyscallReturnMode::SysretUser
        }
    }
}
