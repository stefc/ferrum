//! Ring-3-Ausführungs-Trampolin, Syscall-Dispatcher (`0`, `1`, `7`, `9` + Phase-5-IPC-Hooks),
//! Ring-3-Fault-Isolation (`CS & 3 == 3`) und FPU-gesicherte Prozess-Preemption.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::exceptions::{ExceptionFrame, UserFaultInfo};
use crate::arch::syscall::{SyscallFrame, SyscallReturnMode, USER_CANONICAL_LIMIT};
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::{verify_and_cache_elf, ElfObjectId, FrameBackend, KernelFrameBackend};
use crate::proc::fpu;
use crate::proc::handle::{CapDelegationSpec, Errno, HandleEntry, ProcessId, RIGHT_EXEC};
use crate::proc::table::{walk_user_pte, ProcessState, ProcessTable, SpawnRequest};

/// Syscall-Nummern gemäß `docs/spec/PROCESS_IPC_SPEC.md` §7.4.
pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_CALL: u64 = 2;
pub const SYS_RECV: u64 = 3;
pub const SYS_REPLY: u64 = 4;
pub const SYS_PULSE: u64 = 5;
pub const SYS_LEASE_IO: u64 = 6;
pub const SYS_SPAWN: u64 = 7;
pub const SYS_MEM_MAP: u64 = 8;
pub const SYS_ELF_VERIFY: u64 = 9;

/// Rückgabewert von `run_process_sync`, wenn der Ring-3-Prozess durch eine CPU-Exception faultete.
pub const FAULT_RETURN_SENTINEL: i64 = i64::MIN;

/// Maximale Zeitscheibe eines einzelnen Ring-3-Laufs vor kooperativer Rückkehr (`50 ms`).
pub const RING3_SLICE_LIMIT_MS: u64 = 50;

/// Globale, IRQ-sichere Prozesstabelle des Kernels.
pub static PROCESS_TABLE: IrqSpinLock<ProcessTable> = IrqSpinLock::new(ProcessTable::new());

/// Optionale Phase-5-IPC-Dispatcher-Brücke (wird in Phase 5 registriert).
pub type IpcSyscallHookFn = fn(ProcessId, &mut SyscallFrame) -> Option<SyscallReturnMode>;

static IPC_HOOK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Registriert den Phase-5-IPC-Syscall-Hook (`sys_call`/`sys_recv`/`sys_reply`/`sys_pulse`/`sys_lease_io`/`sys_mem_map`).
pub fn register_ipc_hook(hook: IpcSyscallHookFn) {
    IPC_HOOK.store(hook as usize, Ordering::SeqCst);
}

/// Gesicherter Ring-0-Rücksprungkontext für synchrones Ausführen eines Ring-3-Prozesses.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Ring0ReturnCtx {
    pub active: u64,
    pub rip: u64,
    pub rsp: u64,
    pub rflags: u64,
    pub rbx: u64,
    pub rbp: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
}

/// Cacheline-isolierter Per-CPU-Zustand für Ring-0/Ring-3-Übergänge (`[TD-30]`).
///
/// Trennt Rücksprungkontext, Idle-Kernel-Stack (`TSS.rsp0`), Re-Entranz-Tiefe und
/// zuletzt erfasste User-Fault-Diagnose strikt pro logischem Kern (`0..MAX_CPUS`).
#[repr(C, align(64))]
#[derive(Clone, Copy, Debug)]
struct PerCpuRing3Slot {
    ring0_return_ctx: Ring0ReturnCtx,
    idle_kernel_rsp: u64,
    nest_depth: u32,
    last_fault_vec: u32,
    last_fault_err: u64,
    last_fault_cr2: u64,
    last_fault_rip: u64,
    last_fault_valid: bool,
    kernel_rpc_reply_valid: bool,
    kernel_rpc_reply_status: i64,
    kernel_rpc_reply_words: [u64; 4],
}

impl PerCpuRing3Slot {
    const fn new() -> Self {
        Self {
            ring0_return_ctx: Ring0ReturnCtx {
                active: 0,
                rip: 0,
                rsp: 0,
                rflags: 0,
                rbx: 0,
                rbp: 0,
                r12: 0,
                r13: 0,
                r14: 0,
                r15: 0,
            },
            idle_kernel_rsp: 0,
            nest_depth: 0,
            last_fault_vec: 0,
            last_fault_err: 0,
            last_fault_cr2: 0,
            last_fault_rip: 0,
            last_fault_valid: false,
            kernel_rpc_reply_valid: false,
            kernel_rpc_reply_status: 0,
            kernel_rpc_reply_words: [0; 4],
        }
    }
}

static mut PER_CPU_RING3: [PerCpuRing3Slot; crate::proc::sched::MAX_CPUS] =
    [const { PerCpuRing3Slot::new() }; crate::proc::sched::MAX_CPUS];

#[inline]
fn clamp_cpu_idx(cpu_idx: usize) -> usize {
    if cpu_idx < crate::proc::sched::MAX_CPUS {
        cpu_idx
    } else {
        0
    }
}

#[inline]
unsafe fn per_cpu_ring3_mut(cpu_idx: usize) -> &'static mut PerCpuRing3Slot {
    let idx = clamp_cpu_idx(cpu_idx);
    unsafe { &mut (*core::ptr::addr_of_mut!(PER_CPU_RING3))[idx] }
}

#[inline]
unsafe fn per_cpu_ring3_ref(cpu_idx: usize) -> &'static PerCpuRing3Slot {
    let idx = clamp_cpu_idx(cpu_idx);
    unsafe { &(*core::ptr::addr_of!(PER_CPU_RING3))[idx] }
}

/// Registriert den pro-Kern-Idle-Kernel-Stack (`TSS.rsp0`-Rückfallziel für [`restore_kernel_address_space`]).
pub fn set_cpu_idle_kernel_rsp(cpu_idx: usize, rsp: u64) {
    unsafe {
        per_cpu_ring3_mut(cpu_idx).idle_kernel_rsp = rsp & !0xFu64;
    }
}

/// Liest den registrierten Idle-Kernel-Stack für `cpu_idx` (`0` = Fallback auf `BSP`-`__stack_top`).
#[inline]
pub fn cpu_idle_kernel_rsp(cpu_idx: usize) -> u64 {
    unsafe { per_cpu_ring3_ref(cpu_idx).idle_kernel_rsp }
}

/// Aktive FPU-Sicherungsadresse des laufenden Ring-3-Prozesses je logischem Kern.
static CURRENT_FPU_VIRT: [AtomicU64; crate::proc::sched::MAX_CPUS] =
    [const { AtomicU64::new(0) }; crate::proc::sched::MAX_CPUS];

/// Liefert die virtuelle FPU-Sicherungsadresse des auf `cpu_idx` laufenden Ring-3-Prozesses.
#[inline]
pub fn current_fpu_virt_for_cpu(cpu_idx: usize) -> u64 {
    if cpu_idx < CURRENT_FPU_VIRT.len() {
        CURRENT_FPU_VIRT[cpu_idx].load(Ordering::Acquire)
    } else {
        0
    }
}

/// Füllt einen `ExceptionFrame` für die präemptive Rückkehr nach Ring 0 auf der aktuellen CPU.
pub fn populate_ring0_return_exception_frame(frame: &mut ExceptionFrame, ret_val: i64) -> bool {
    let cpu = crate::arch::syscall::current_cpu_id();
    populate_ring0_return_exception_frame_for_cpu(cpu, frame, ret_val)
}

fn populate_ring0_return_exception_frame_for_cpu(
    cpu: usize,
    frame: &mut ExceptionFrame,
    ret_val: i64,
) -> bool {
    let ctx = unsafe { per_cpu_ring3_ref(cpu).ring0_return_ctx };
    if ctx.active == 0 {
        return false;
    }
    unsafe {
        per_cpu_ring3_mut(cpu).ring0_return_ctx.active = 0;
    }
    restore_kernel_address_space_for_cpu(cpu);
    frame.rax = ret_val as u64;
    frame.rip = ctx.rip;
    frame.cs = crate::arch::gdt::KERNEL_CODE_SELECTOR as u64;
    frame.ss = crate::arch::gdt::KERNEL_DATA_SELECTOR as u64;
    frame.rsp = ctx.rsp;
    frame.rflags = ctx.rflags;
    frame.rbx = ctx.rbx;
    frame.rbp = ctx.rbp;
    frame.r12 = ctx.r12;
    frame.r13 = ctx.r13;
    frame.r14 = ctx.r14;
    frame.r15 = ctx.r15;
    true
}

/// 64-Byte-aligned Kernel-FPU-Sicherungsbereich pro logischem Kern (`[TD-30]`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[repr(C, align(64))]
struct KernelFpuArea([u8; fpu::FPU_AREA_BYTES]);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static mut KERNEL_FPU_SAVE: [KernelFpuArea; crate::proc::sched::MAX_CPUS] =
    [const { KernelFpuArea([0; fpu::FPU_AREA_BYTES]) }; crate::proc::sched::MAX_CPUS];

/// Maximale Schachtelungstiefe für synchrone Ring-3-Aufrufe aus Ring-0-Gateways (z. B. `ipcbench`).
#[allow(dead_code)]
pub const MAX_RING3_NEST_DEPTH: u32 = 4;

/// Momentaufnahme aller Per-CPU-Ring-3-Zustände für geschachtelte `run_process_sync`-Aufrufe.
#[cfg(any(test, all(target_arch = "x86_64", target_os = "none")))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LastUserFaultSnapshot {
    valid: bool,
    vector: u32,
    error_code: u64,
    cr2: u64,
    rip: u64,
}

#[cfg(any(test, all(target_arch = "x86_64", target_os = "none")))]
#[derive(Clone, Copy, Debug, Default)]
struct NestedRing3Snapshot {
    cpu: usize,
    pid_raw: u32,
    ctx: Ring0ReturnCtx,
    pml4_phys: u64,
    pcid: u16,
    kernel_stack_top: u64,
    last_fault: LastUserFaultSnapshot,
}

#[cfg(any(test, all(target_arch = "x86_64", target_os = "none")))]
fn capture_last_user_fault_for_cpu(cpu: usize) -> LastUserFaultSnapshot {
    let slot = unsafe { per_cpu_ring3_ref(cpu) };
    LastUserFaultSnapshot {
        valid: slot.last_fault_valid,
        vector: slot.last_fault_vec,
        error_code: slot.last_fault_err,
        cr2: slot.last_fault_cr2,
        rip: slot.last_fault_rip,
    }
}

#[cfg(any(test, all(target_arch = "x86_64", target_os = "none")))]
fn restore_last_user_fault_for_cpu(cpu: usize, snap: LastUserFaultSnapshot) {
    let slot = unsafe { per_cpu_ring3_mut(cpu) };
    slot.last_fault_vec = snap.vector;
    slot.last_fault_err = snap.error_code;
    slot.last_fault_cr2 = snap.cr2;
    slot.last_fault_rip = snap.rip;
    slot.last_fault_valid = snap.valid;
}

#[cfg(any(test, all(target_arch = "x86_64", target_os = "none")))]
fn capture_nested_ring3_snapshot_for_cpu(
    cpu: usize,
    prev_kstack: Option<(u64, u16, u64)>,
) -> NestedRing3Snapshot {
    let (pml4_phys, pcid, kernel_stack_top) = prev_kstack.unwrap_or((0, 0, 0));
    NestedRing3Snapshot {
        cpu: clamp_cpu_idx(cpu),
        pid_raw: crate::arch::syscall::current_pid_raw(),
        ctx: unsafe { per_cpu_ring3_ref(cpu).ring0_return_ctx },
        pml4_phys,
        pcid,
        kernel_stack_top,
        last_fault: capture_last_user_fault_for_cpu(cpu),
    }
}

#[cfg(any(test, all(target_arch = "x86_64", target_os = "none")))]
fn restore_nested_ring3_snapshot(snap: &NestedRing3Snapshot) {
    unsafe {
        per_cpu_ring3_mut(snap.cpu).ring0_return_ctx = snap.ctx;
    }
    if ProcessId::unpack(snap.pid_raw).is_valid() {
        restore_last_user_fault_for_cpu(snap.cpu, snap.last_fault);
        crate::arch::syscall::set_kernel_rsp(snap.kernel_stack_top);
        crate::arch::syscall::set_current_pid_raw(snap.pid_raw);
        unsafe {
            crate::arch::cpu_caps::switch_cr3(snap.pml4_phys, snap.pcid, true);
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn save_outer_kernel_fpu(cpu: usize) -> Option<*mut u8> {
    let idx = clamp_cpu_idx(cpu);
    let layout = core::alloc::Layout::from_size_align(fpu::FPU_AREA_BYTES, 64).ok()?;
    let dst = unsafe { alloc::alloc::alloc(layout) };
    if dst.is_null() {
        return None;
    }
    unsafe {
        let src = core::ptr::addr_of!(KERNEL_FPU_SAVE[idx].0) as *const u8;
        core::ptr::copy_nonoverlapping(src, dst, fpu::FPU_AREA_BYTES);
    }
    Some(dst)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
unsafe fn restore_outer_kernel_fpu(cpu: usize, saved: *mut u8) {
    let idx = clamp_cpu_idx(cpu);
    unsafe {
        let dst = core::ptr::addr_of_mut!(KERNEL_FPU_SAVE[idx].0) as *mut u8;
        core::ptr::copy_nonoverlapping(saved, dst, fpu::FPU_AREA_BYTES);
        let layout = core::alloc::Layout::from_size_align_unchecked(fpu::FPU_AREA_BYTES, 64);
        alloc::alloc::dealloc(saved, layout);
    }
}

/// Ergebnis eines synchronen Ring-3-Prozesslaufs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ring3RunOutcome {
    Exited(i64),
    Faulted(UserFaultInfo),
    NotRunnable,
}

/// Liest die zuletzt isolierte Ring-3-Fault-Diagnose für die angegebene CPU.
pub fn last_user_fault_for_cpu(cpu: usize) -> Option<UserFaultInfo> {
    let slot = unsafe { per_cpu_ring3_ref(cpu) };
    if !slot.last_fault_valid {
        return None;
    }
    Some(UserFaultInfo {
        vector: slot.last_fault_vec as u8,
        _pad: [0; 7],
        error_code: slot.last_fault_err,
        cr2: slot.last_fault_cr2,
        rip: slot.last_fault_rip,
        rsp: 0,
        rflags: 0,
    })
}

/// Liest die zuletzt isolierte Ring-3-Fault-Diagnose auf der aktuellen CPU.
pub fn last_user_fault() -> Option<UserFaultInfo> {
    last_user_fault_for_cpu(crate::arch::syscall::current_cpu_id())
}

/// Registriert den Syscall-Dispatcher und den Ring-3-Fault-Handler im Architektur-Layer.
pub fn init_runtime_hooks() {
    crate::arch::syscall::set_dispatcher(dispatch_syscall);
    crate::arch::exceptions::set_user_fault_handler(handle_user_fault);
}

/// Kopiert `len` Bytes `SMAP`-sicher aus dem User-Adressraum `pml4_phys` in `dst`
/// über PTE-Validierung (`PTE_PRESENT | PTE_USER`) + `phys_to_virt(paddr)`.
pub fn copy_from_user_smap_safe<B: FrameBackend>(
    pml4_phys: u64,
    user_vaddr: u64,
    dst: &mut [u8],
    max_phys_bits: u8,
    backend: &B,
) -> Result<(), Errno> {
    if dst.is_empty() {
        return Ok(());
    }
    let end = user_vaddr
        .checked_add(dst.len() as u64)
        .ok_or(Errno::LeaseBounds)?;
    if user_vaddr >= USER_CANONICAL_LIMIT || end > USER_CANONICAL_LIMIT {
        return Err(Errno::LeaseBounds);
    }
    let mut done = 0usize;
    while done < dst.len() {
        let va = user_vaddr + done as u64;
        let walk =
            walk_user_pte(pml4_phys, va, max_phys_bits, backend).ok_or(Errno::LeaseBounds)?;
        if !walk.user {
            return Err(Errno::LeaseBounds);
        }
        let page_off = (va & 0xFFF) as usize;
        let chunk = (4096 - page_off).min(dst.len() - done);
        let src_ptr = (backend.phys_to_virt(walk.phys_page) + page_off) as *const u8;
        unsafe {
            core::ptr::copy_nonoverlapping(src_ptr, dst.as_mut_ptr().add(done), chunk);
        }
        done += chunk;
    }
    Ok(())
}

/// Schreibt `src` `SMAP`-sicher in den User-Adressraum `pml4_phys` über PTE-Validierung
/// (`PTE_PRESENT | PTE_USER | PTE_WRITABLE`) + `phys_to_virt(paddr)`.
pub fn copy_to_user_smap_safe<B: FrameBackend>(
    pml4_phys: u64,
    user_vaddr: u64,
    src: &[u8],
    max_phys_bits: u8,
    backend: &B,
) -> Result<(), Errno> {
    if src.is_empty() {
        return Ok(());
    }
    let end = user_vaddr
        .checked_add(src.len() as u64)
        .ok_or(Errno::LeaseBounds)?;
    if user_vaddr >= USER_CANONICAL_LIMIT || end > USER_CANONICAL_LIMIT {
        return Err(Errno::LeaseBounds);
    }
    let mut done = 0usize;
    while done < src.len() {
        let va = user_vaddr + done as u64;
        let walk =
            walk_user_pte(pml4_phys, va, max_phys_bits, backend).ok_or(Errno::LeaseBounds)?;
        if !walk.user || !walk.writable {
            return Err(Errno::LeaseBounds);
        }
        let page_off = (va & 0xFFF) as usize;
        let chunk = (4096 - page_off).min(src.len() - done);
        let dst_ptr = (backend.phys_to_virt(walk.phys_page) + page_off) as *mut u8;
        unsafe {
            core::ptr::copy_nonoverlapping(src.as_ptr().add(done), dst_ptr, chunk);
        }
        done += chunk;
    }
    Ok(())
}

/// Stellt `KERNEL_MASTER_PML4` (PCID 0) sowie den eigenen Per-CPU-Idle-Kernel-Stack als `TSS.rsp0` wieder her (`[TD-30]`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn restore_kernel_address_space_for_cpu(cpu: usize) {
    extern "C" {
        static __stack_top: u8;
    }
    let master = crate::mm::kernel_master_pml4_phys();
    if master != 0 {
        unsafe {
            crate::arch::cpu_caps::switch_cr3(master, 0, true);
        }
    }
    let idle_rsp = cpu_idle_kernel_rsp(cpu);
    let target_rsp = if idle_rsp != 0 {
        idle_rsp
    } else {
        (core::ptr::addr_of!(__stack_top) as u64) & !0xFu64
    };
    crate::arch::syscall::set_kernel_rsp(target_rsp);
    crate::arch::syscall::set_current_pid_raw(0);
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn restore_kernel_address_space_for_cpu(cpu: usize) {
    let idle_rsp = cpu_idle_kernel_rsp(cpu);
    if idle_rsp != 0 {
        crate::arch::syscall::set_kernel_rsp(idle_rsp);
    }
    crate::arch::syscall::set_current_pid_raw(0);
}

/// Speichert die Antwort eines Ring-3-Treiber-Servers auf ein synchrones `ProcessId::KERNEL_RPC`.
pub(crate) fn store_kernel_rpc_reply(status: i64, words: [u64; 4]) {
    let cpu = crate::arch::syscall::current_cpu_id();
    unsafe {
        let slot = per_cpu_ring3_mut(cpu);
        slot.kernel_rpc_reply_valid = true;
        slot.kernel_rpc_reply_status = status;
        slot.kernel_rpc_reply_words = words;
    }
}

/// Liest und konsumiert eine abgelegte `ProcessId::KERNEL_RPC`-Antwort auf der aktuellen CPU.
pub(crate) fn take_kernel_rpc_reply() -> Option<(i64, [u64; 4])> {
    let cpu = crate::arch::syscall::current_cpu_id();
    unsafe {
        let slot = per_cpu_ring3_mut(cpu);
        if !slot.kernel_rpc_reply_valid {
            return None;
        }
        slot.kernel_rpc_reply_valid = false;
        Some((slot.kernel_rpc_reply_status, slot.kernel_rpc_reply_words))
    }
}

/// Sichert den FPU/SSE-Zustand des aktuell laufenden Ring-3-Prozesses auf dieser CPU
/// (zwingend vor `ReturnToRing0` bei `RecvBlocked`-Daemons, damit User-`XMM`-Register erhalten bleiben!).
pub(crate) fn save_current_user_fpu() {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let cpu = crate::arch::syscall::current_cpu_id();
        let fpu_virt = CURRENT_FPU_VIRT[cpu].load(Ordering::Acquire);
        if fpu_virt != 0 {
            unsafe { fpu::save_fpu_state(fpu_virt as usize) };
        }
    }
}

pub(crate) fn restore_kernel_address_space() {
    restore_kernel_address_space_for_cpu(crate::arch::syscall::current_cpu_id());
}

/// Füllt `SyscallFrame` für die Rückkehr in den wartenden Ring-0-Supervisor-Kontext dieser CPU.
pub(crate) fn populate_ring0_return_frame(
    frame: &mut SyscallFrame,
    ret_val: i64,
) -> SyscallReturnMode {
    let cpu = crate::arch::syscall::current_cpu_id();
    let ctx = unsafe { per_cpu_ring3_ref(cpu).ring0_return_ctx };
    unsafe {
        per_cpu_ring3_mut(cpu).ring0_return_ctx.active = 0;
    }
    frame.rax = ret_val as u64;
    frame.rcx = ctx.rip;
    frame.user_rsp = ctx.rsp;
    frame.r11 = ctx.rflags;
    frame.rbx = ctx.rbx;
    frame.rbp = ctx.rbp;
    frame.r12 = ctx.r12;
    frame.r13 = ctx.r13;
    frame.r14 = ctx.r14;
    frame.r15 = ctx.r15;
    SyscallReturnMode::ReturnToRing0
}

/// Zentraler Syscall-Dispatcher für `syscall_entry_asm` (`arch/syscall.rs`).
pub fn dispatch_syscall(frame: &mut SyscallFrame) -> SyscallReturnMode {
    let pid = ProcessId::unpack(crate::arch::syscall::current_pid_raw());
    if !pid.is_valid() {
        frame.rax = Errno::InvalidHandle.as_u64();
        return SyscallReturnMode::SysretUser;
    }

    match frame.rax {
        SYS_EXIT => {
            let code = frame.rdi as i64;
            let now_ms = crate::arch::irq::timer_ticks_ms();
            let mut backend = KernelFrameBackend;
            PROCESS_TABLE
                .lock()
                .exit_process(pid, code, now_ms, &mut backend);
            restore_kernel_address_space();
            populate_ring0_return_frame(frame, code)
        }
        SYS_YIELD => {
            // Kooperative Zeitscheiben-Abgabe über `PerCpuRunQueue` (`[TD-30]`):
            // wechselt auf einen anderen Ready-Prozess der aktuellen CPU (bzw. Work-Stealing),
            // sonst bei Daemons Rückkehr in den Scheduler-Loop oder direkte Fortsetzung.
            let cpu = crate::arch::syscall::current_cpu_id();
            let (cur_prio, is_daemon) = {
                let mut tbl = PROCESS_TABLE.lock();
                if let Some(cur) = tbl.get_mut(pid) {
                    cur.saved_frame = *frame;
                    cur.saved_frame.rax = 0;
                    cur.state = ProcessState::Ready;
                    (cur.effective_priority, cur.is_daemon())
                } else {
                    (15, false)
                }
            };
            let next = crate::proc::sched::context::dequeue_next_ready_for_cpu(cpu)
                .or_else(|| PROCESS_TABLE.lock().pick_next_ready());
            if let Some(next_pid) = next {
                if next_pid != pid {
                    let _ = crate::proc::sched::context::enqueue_ready_process(
                        pid,
                        cur_prio,
                        Some(cpu),
                    );
                    if let Some(mode) = switch_active_user_process(pid, next_pid, frame) {
                        return mode;
                    }
                }
            }
            if is_daemon {
                let _ =
                    crate::proc::sched::context::enqueue_ready_process(pid, cur_prio, Some(cpu));
                restore_kernel_address_space();
                return populate_ring0_return_frame(frame, 0);
            }
            if let Some(cur) = PROCESS_TABLE.lock().get_mut(pid) {
                cur.state = ProcessState::Running;
            }
            frame.rax = 0;
            SyscallReturnMode::SysretUser
        }
        SYS_SPAWN => {
            let res = handle_sys_spawn(pid, frame);
            match res {
                Ok(child_ctrl_handle) => frame.rax = child_ctrl_handle as u64,
                Err(e) => frame.rax = e.as_u64(),
            }
            SyscallReturnMode::SysretUser
        }
        SYS_ELF_VERIFY => {
            let res = handle_sys_elf_verify(pid, frame);
            match res {
                Ok(elf_handle) => frame.rax = elf_handle as u64,
                Err(e) => frame.rax = e.as_u64(),
            }
            SyscallReturnMode::SysretUser
        }
        SYS_CALL | SYS_RECV | SYS_REPLY | SYS_PULSE | SYS_LEASE_IO | SYS_MEM_MAP => {
            let hook_ptr = IPC_HOOK.load(Ordering::Acquire);
            if hook_ptr != 0 {
                let hook: IpcSyscallHookFn = unsafe { core::mem::transmute(hook_ptr) };
                if let Some(mode) = hook(pid, frame) {
                    return mode;
                }
            }
            frame.rax = Errno::InvalidArgs.as_u64();
            SyscallReturnMode::SysretUser
        }
        _ => {
            frame.rax = Errno::InvalidArgs.as_u64();
            SyscallReturnMode::SysretUser
        }
    }
}

/// Führt einen Prozess-Kontextwechsel (`from_pid` -> `to_pid`) inkl. `FXSAVE`/`XSAVE`,
/// `CR3`/`PCID`, `TSS.rsp0` und `PerCpuSyscallData` aus.
pub fn switch_active_user_process(
    from_pid: ProcessId,
    to_pid: ProcessId,
    frame: &mut SyscallFrame,
) -> Option<SyscallReturnMode> {
    let (from_fpu, to_fpu, to_pml4, to_pcid, to_kstack, to_frame) = {
        let mut tbl = PROCESS_TABLE.lock();
        let from_fpu = tbl.get(from_pid).map(|p| p.fpu_state_phys).unwrap_or(0);
        let to = tbl.get_mut(to_pid)?;
        to.state = ProcessState::Running;
        (
            from_fpu,
            to.fpu_state_phys,
            to.pml4_phys,
            to.pcid,
            to.kernel_stack_top,
            to.saved_frame,
        )
    };
    if from_fpu != 0 {
        unsafe { fpu::save_fpu_state(crate::mm::phys_to_virt(from_fpu)) };
    }
    if to_fpu != 0 {
        let cpu = crate::arch::syscall::current_cpu_id();
        let to_fpu_virt = crate::mm::phys_to_virt(to_fpu);
        unsafe { fpu::restore_fpu_state(to_fpu_virt) };
        CURRENT_FPU_VIRT[cpu].store(to_fpu_virt as u64, Ordering::Release);
    }
    if to_pml4 != 0 {
        unsafe { crate::arch::cpu_caps::switch_cr3(to_pml4, to_pcid, true) };
    }
    crate::arch::syscall::set_kernel_rsp(to_kstack);
    crate::arch::syscall::set_current_pid_raw(to_pid.pack());
    *frame = to_frame;
    Some(SyscallReturnMode::IretqUser)
}

/// `sys_spawn(verified_elf_handle, applet_idx, caps_ptr, caps_len, prio_and_stack)` (Nr. `7`).
fn handle_sys_spawn(caller: ProcessId, frame: &SyscallFrame) -> Result<u32, Errno> {
    let elf_handle = frame.rdi as u32;
    let applet_idx = frame.rsi as u16;
    let caps_ptr = frame.rdx;
    let caps_len = (frame.r10 as usize).min(16);
    let prio = (frame.r8 & 0xFF) as u8;
    let stack_override = {
        let sp = ((frame.r8 >> 16) & 0xFFFF) as u16;
        if sp == 0 {
            None
        } else {
            Some(sp)
        }
    };

    let (elf_id, caller_pml4, caller_prio) = {
        let tbl = PROCESS_TABLE.lock();
        let p = tbl.get(caller).ok_or(Errno::InvalidHandle)?;
        let Some(HandleEntry::VerifiedElf { elf_id, rights }) = p.handles.get(elf_handle) else {
            return Err(Errno::InvalidHandle);
        };
        if (*rights & RIGHT_EXEC) == 0 {
            return Err(Errno::InvalidHandle);
        }
        (*elf_id, p.pml4_phys, p.base_priority)
    };

    let elf_arc = crate::proc::elf_cache::lookup_verified_elf(elf_id).ok_or(Errno::InvalidElf)?;
    let mut specs = [CapDelegationSpec::default(); 16];
    if caps_len > 0 {
        let byte_len = caps_len
            .checked_mul(core::mem::size_of::<CapDelegationSpec>())
            .ok_or(Errno::InvalidArgs)?;
        let max_pa = crate::mm::paging::detect_max_phys_bits();
        let backend = KernelFrameBackend;
        let dst_bytes =
            unsafe { core::slice::from_raw_parts_mut(specs.as_mut_ptr() as *mut u8, byte_len) };
        copy_from_user_smap_safe(caller_pml4, caps_ptr, dst_bytes, max_pa, &backend)?;
    }

    let mut tbl = PROCESS_TABLE.lock();
    let mut backend = KernelFrameBackend;
    let child_pid = tbl.spawn(
        SpawnRequest {
            elf: elf_arc,
            applet_idx,
            base_priority: prio.min(caller_prio),
            stack_pages_override: stack_override,
            supervisor: Some(caller),
            has_supervisor_ctrl: true,
        },
        &mut backend,
    )?;

    // Capabilities unter strikter Attenuation-Regel aus Eltern-Tabelle vererben.
    let caller_handles = tbl.get(caller).ok_or(Errno::InvalidHandle)?.handles;
    if let Some(child) = tbl.get_mut(child_pid) {
        for spec in &specs[..caps_len] {
            if child
                .handles
                .delegate_from(
                    &caller_handles,
                    spec.src_handle,
                    spec.rights_mask,
                    Some(spec.dst_slot),
                )
                .is_err()
            {
                tbl.teardown_slot(child_pid.slot as usize, &mut backend);
                return Err(Errno::InvalidArgs);
            }
        }
    }

    let ctrl_handle = tbl
        .get_mut(caller)
        .ok_or(Errno::InvalidHandle)?
        .handles
        .insert(HandleEntry::ProcessControl { target: child_pid })
        .ok_or(Errno::OutOfMemory)?;
    Ok(ctrl_handle)
}

/// `sys_elf_verify(elf_ptr, elf_len)` (Nr. `9`): kopiert ELF `SMAP`-sicher aus Ring 3,
/// prüft Ed25519 + `W^X` und trägt das `VerifiedElf`-Handle im Aufrufer ein.
fn handle_sys_elf_verify(caller: ProcessId, frame: &SyscallFrame) -> Result<u32, Errno> {
    let elf_ptr = frame.rdi;
    let elf_len = frame.rsi as usize;
    if !(64..=4 * 1024 * 1024).contains(&elf_len) {
        return Err(Errno::InvalidElf);
    }
    let caller_pml4 = {
        let tbl = PROCESS_TABLE.lock();
        tbl.get(caller).ok_or(Errno::InvalidHandle)?.pml4_phys
    };
    let mut buf = alloc::vec::Vec::new();
    if buf.try_reserve_exact(elf_len).is_err() {
        return Err(Errno::OutOfMemory);
    }
    buf.resize(elf_len, 0);
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let backend = KernelFrameBackend;
    copy_from_user_smap_safe(caller_pml4, elf_ptr, &mut buf, max_pa, &backend)?;

    let elf_id: ElfObjectId = verify_and_cache_elf(
        &buf,
        &ferrum_common::EMBEDDED_USER_ELF_SIGNING_PUBKEY,
        ferrum_common::uelf::DEFAULT_USER_ELF_KEY_ID,
    )
    .map_err(|e| match e {
        crate::proc::elf_cache::ElfCacheError::Verify(
            ferrum_common::uelf::UserElfError::InvalidSignature
            | ferrum_common::uelf::UserElfError::MissingSignature
            | ferrum_common::uelf::UserElfError::KeyIdMismatch,
        ) => Errno::InvalidSignature,
        crate::proc::elf_cache::ElfCacheError::OutOfMemory
        | crate::proc::elf_cache::ElfCacheError::CacheFull => Errno::OutOfMemory,
        _ => Errno::InvalidElf,
    })?;

    let mut tbl = PROCESS_TABLE.lock();
    let p = tbl.get_mut(caller).ok_or(Errno::InvalidHandle)?;
    p.handles
        .insert(HandleEntry::VerifiedElf {
            elf_id,
            rights: RIGHT_EXEC | crate::proc::handle::RIGHT_DELEGATE,
        })
        .ok_or(Errno::OutOfMemory)
}

/// Isolierter Ring-3-Exception-Handler (`CS & 3 == 3`): friert den Prozess ein,
/// weckt Peers mit `PeerDead` und kehrt ohne Kernel-Panic/Crash-Screen nach Ring 0 zurück!
pub fn handle_user_fault(frame: &mut ExceptionFrame, cr2: u64) -> bool {
    let cpu = crate::arch::syscall::current_cpu_id();
    let pid = ProcessId::unpack(crate::arch::syscall::current_pid_raw());
    let info = UserFaultInfo::from_frame(frame, cr2);

    unsafe {
        let slot = per_cpu_ring3_mut(cpu);
        slot.last_fault_vec = info.vector as u32;
        slot.last_fault_err = info.error_code;
        slot.last_fault_cr2 = info.cr2;
        slot.last_fault_rip = info.rip;
        slot.last_fault_valid = true;
    }

    if pid.is_valid() {
        let mut backend = KernelFrameBackend;
        PROCESS_TABLE.lock().mark_faulted(pid, info, &mut backend);
    }
    restore_kernel_address_space_for_cpu(cpu);

    let ctx = unsafe { per_cpu_ring3_ref(cpu).ring0_return_ctx };
    if ctx.active == 0 {
        return false;
    }
    unsafe {
        per_cpu_ring3_mut(cpu).ring0_return_ctx.active = 0;
    }

    // `isr_common` prüft `(frame.cs & 3) == 0` -> kein `swapgs`, direkter Ring-0-`iretq`!
    frame.rax = FAULT_RETURN_SENTINEL as u64;
    frame.rip = ctx.rip;
    frame.cs = crate::arch::gdt::KERNEL_CODE_SELECTOR as u64;
    frame.ss = crate::arch::gdt::KERNEL_DATA_SELECTOR as u64;
    frame.rsp = ctx.rsp;
    frame.rflags = ctx.rflags;
    frame.rbx = ctx.rbx;
    frame.rbp = ctx.rbp;
    frame.r12 = ctx.r12;
    frame.r13 = ctx.r13;
    frame.r14 = ctx.r14;
    frame.r15 = ctx.r15;
    true
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    ".global enter_ring3_trampoline",
    "enter_ring3_trampoline:",
    // rdi = user_rip, rsi = user_rsp, rdx = user_rflags, rcx = *mut Ring0ReturnCtx
    "    mov qword ptr [rcx + 32], rbx",
    "    mov qword ptr [rcx + 40], rbp",
    "    mov qword ptr [rcx + 48], r12",
    "    mov qword ptr [rcx + 56], r13",
    "    mov qword ptr [rcx + 64], r14",
    "    mov qword ptr [rcx + 72], r15",
    "    pushfq",
    "    pop rax",
    "    mov qword ptr [rcx + 24], rax",
    "    mov qword ptr [rcx + 16], rsp",
    "    lea rax, [rip + 1f]",
    "    mov qword ptr [rcx + 8], rax",
    "    mov qword ptr [rcx + 0], 1",
    // IRETQ-Frame nach Ring 3 (SS=0x1B, RSP, RFLAGS, CS=0x23, RIP)
    "    cli",
    "    push 0x1B",
    "    push rsi",
    "    push rdx",
    "    push 0x23",
    "    push rdi",
    // Alle GPRs vor Ring-3-Eintritt nullen (0 Kernel-Daten-Leak!).
    "    xor eax, eax",
    "    xor ebx, ebx",
    "    xor ecx, ecx",
    "    xor edx, edx",
    "    xor esi, esi",
    "    xor edi, edi",
    "    xor ebp, ebp",
    "    xor r8d, r8d",
    "    xor r9d, r9d",
    "    xor r10d, r10d",
    "    xor r11d, r11d",
    "    xor r12d, r12d",
    "    xor r13d, r13d",
    "    xor r14d, r14d",
    "    xor r15d, r15d",
    "    swapgs",
    "    iretq",
    "1:",
    "    ret",
    ".global resume_ring3_trampoline",
    "resume_ring3_trampoline:",
    // rdi = *const SyscallFrame, rsi = *mut Ring0ReturnCtx
    "    mov qword ptr [rsi + 32], rbx",
    "    mov qword ptr [rsi + 40], rbp",
    "    mov qword ptr [rsi + 48], r12",
    "    mov qword ptr [rsi + 56], r13",
    "    mov qword ptr [rsi + 64], r14",
    "    mov qword ptr [rsi + 72], r15",
    "    pushfq",
    "    pop rax",
    "    mov qword ptr [rsi + 24], rax",
    "    mov qword ptr [rsi + 16], rsp",
    "    lea rax, [rip + 2f]",
    "    mov qword ptr [rsi + 8], rax",
    "    mov qword ptr [rsi + 0], 1",
    "    cli",
    "    push 0x1B",
    "    push qword ptr [rdi + 120]",
    "    push qword ptr [rdi + 48]",
    "    push 0x23",
    "    push qword ptr [rdi + 56]",
    "    mov r15, qword ptr [rdi + 0]",
    "    mov r14, qword ptr [rdi + 8]",
    "    mov r13, qword ptr [rdi + 16]",
    "    mov r12, qword ptr [rdi + 24]",
    "    mov rbp, qword ptr [rdi + 32]",
    "    mov rbx, qword ptr [rdi + 40]",
    "    mov r11, qword ptr [rdi + 48]",
    "    mov rcx, qword ptr [rdi + 56]",
    "    mov r9,  qword ptr [rdi + 64]",
    "    mov r8,  qword ptr [rdi + 72]",
    "    mov r10, qword ptr [rdi + 80]",
    "    mov rdx, qword ptr [rdi + 88]",
    "    mov rsi, qword ptr [rdi + 96]",
    "    mov rax, qword ptr [rdi + 112]",
    "    mov rdi, qword ptr [rdi + 104]",
    "    swapgs",
    "    iretq",
    "2:",
    "    ret",
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "sysv64" {
    fn enter_ring3_trampoline(
        user_rip: u64,
        user_rsp: u64,
        user_rflags: u64,
        ctx: *mut Ring0ReturnCtx,
    ) -> i64;
    fn resume_ring3_trampoline(frame: *const SyscallFrame, ctx: *mut Ring0ReturnCtx) -> i64;
}

/// Führt einen vorbereiteten (`Ready`) Ring-3-Prozess synchron bis `sys_exit` oder Ring-3-Fault aus.
///
/// Sichert und restauriert den Ring-0-FPU/SIMD-Zustand sowie `CR3`/`PCID`/`TSS.rsp0`.
/// Unterstützt begrenzte Re-Entranz (z. B. `ProcGateway::OP_PROC_IPCBENCH` -> `run_coreutils_applet`),
/// indem `RING0_RETURN_CTX`, `current_pid_raw`, `CR3`/`PCID`, `TSS.rsp0`, `KERNEL_FPU_SAVE` und
/// `LAST_USER_FAULT_*` eines bereits aktiven äußeren Ring-3-Aufrufers vollständig gesichert und
/// nach Rückkehr restauriert werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn run_process_sync(pid: ProcessId) -> Ring3RunOutcome {
    let cpu = crate::arch::syscall::current_cpu_id();
    let prev_depth = unsafe { per_cpu_ring3_ref(cpu).nest_depth };
    if prev_depth >= MAX_RING3_NEST_DEPTH {
        return Ring3RunOutcome::NotRunnable;
    }

    let prev_pid_raw = crate::arch::syscall::current_pid_raw();
    let prev_pid = ProcessId::unpack(prev_pid_raw);
    if prev_pid.is_valid() && prev_pid == pid {
        return Ring3RunOutcome::NotRunnable;
    }

    let (prev_kstack, pml4, pcid, kstack_top, fpu_phys, mut resume_frame, was_started) = {
        let mut tbl = PROCESS_TABLE.lock();
        let prev_kstack = if prev_pid.is_valid() {
            let Some(prev_p) = tbl.get(prev_pid) else {
                return Ring3RunOutcome::NotRunnable;
            };
            Some((prev_p.pml4_phys, prev_p.pcid, prev_p.kernel_stack_top))
        } else {
            None
        };
        let Some(p) = tbl.get_mut(pid) else {
            return Ring3RunOutcome::NotRunnable;
        };
        if p.state != ProcessState::Ready && p.state != ProcessState::Created {
            return Ring3RunOutcome::NotRunnable;
        }
        p.state = ProcessState::Running;
        p.last_cpu = cpu as u8;
        let started = p.has_started;
        p.has_started = true;
        (
            prev_kstack,
            p.pml4_phys,
            p.pcid,
            p.kernel_stack_top,
            p.fpu_state_phys,
            p.saved_frame,
            started,
        )
    };
    resume_frame.r11 = crate::arch::syscall::sanitize_user_rflags(resume_frame.r11);

    // Bei geschachteltem Aufruf den äußeren Ring-0-FPU-Puffer auf den Heap sichern,
    // bevor `KERNEL_FPU_SAVE[cpu]` mit dem Ring-0-FPU-Zustand des Aufrufers überschrieben wird.
    let saved_outer_fpu = if prev_pid.is_valid() {
        let Some(ptr) = save_outer_kernel_fpu(cpu) else {
            if let Some(p) = PROCESS_TABLE.lock().get_mut(pid) {
                p.state = ProcessState::Ready;
            }
            return Ring3RunOutcome::NotRunnable;
        };
        Some(ptr)
    } else {
        None
    };

    let nested_snap = capture_nested_ring3_snapshot_for_cpu(cpu, prev_kstack);
    unsafe {
        let slot = per_cpu_ring3_mut(cpu);
        slot.nest_depth = prev_depth + 1;
        slot.last_fault_valid = false;
    }

    // Kernel-FPU sichern, sauberen User-FPU-Zustand laden.
    let prev_fpu_virt = CURRENT_FPU_VIRT[cpu].load(Ordering::Acquire);
    let kfpu_virt =
        unsafe { core::ptr::addr_of_mut!(KERNEL_FPU_SAVE[clamp_cpu_idx(cpu)].0) as usize };
    let user_fpu_virt = if fpu_phys != 0 {
        crate::mm::phys_to_virt(fpu_phys) as u64
    } else {
        0
    };
    unsafe {
        fpu::save_fpu_state(kfpu_virt);
        if user_fpu_virt != 0 {
            fpu::restore_fpu_state(user_fpu_virt as usize);
        }
    }

    CURRENT_FPU_VIRT[cpu].store(user_fpu_virt, Ordering::Release);
    let _ = crate::proc::sched::context::note_enter_process(cpu, pid, pml4);
    crate::arch::syscall::arm_preempt_state(cpu, 0, 2, user_fpu_virt);
    crate::arch::syscall::set_kernel_rsp(kstack_top);
    crate::arch::syscall::set_current_pid_raw(pid.pack());
    unsafe {
        crate::arch::cpu_caps::switch_cr3(pml4, pcid, true);
    }

    let ret = unsafe {
        let ctx_ptr = core::ptr::addr_of_mut!(per_cpu_ring3_mut(cpu).ring0_return_ctx);
        if was_started {
            resume_ring3_trampoline(&resume_frame as *const SyscallFrame, ctx_ptr)
        } else {
            enter_ring3_trampoline(
                resume_frame.rcx,
                resume_frame.user_rsp,
                resume_frame.r11,
                ctx_ptr,
            )
        }
    };

    crate::arch::syscall::arm_preempt_state(cpu, 0, 2, prev_fpu_virt);
    CURRENT_FPU_VIRT[cpu].store(prev_fpu_virt, Ordering::Release);

    // Kernel-FPU-Zustand wiederherstellen (CR3 & TSS.rsp0 wurden im Exit/Fault-Pfad restauriert).
    unsafe {
        fpu::restore_fpu_state(kfpu_virt);
    }
    let outcome = if ret == FAULT_RETURN_SENTINEL {
        Ring3RunOutcome::Faulted(last_user_fault_for_cpu(cpu).unwrap_or_default())
    } else {
        Ring3RunOutcome::Exited(ret)
    };
    if let Some(saved_ptr) = saved_outer_fpu {
        unsafe {
            restore_outer_kernel_fpu(cpu, saved_ptr);
        }
    }
    restore_nested_ring3_snapshot(&nested_snap);
    if ProcessId::unpack(nested_snap.pid_raw).is_valid() {
        let _ = crate::proc::sched::context::note_enter_process(
            cpu,
            ProcessId::unpack(nested_snap.pid_raw),
            nested_snap.pml4_phys,
        );
    }
    unsafe {
        per_cpu_ring3_mut(cpu).nest_depth = prev_depth;
    }
    outcome
}

/// Führt eine präemptive Zeitscheibe eines `PROCESS_FLAG_DAEMON`-Prozesses auf `cpu` (`BSP` oder `AP1..AP3`) aus (`[TD-30]`).
///
/// Bewaffnet das MLFQ-Timer-Quantum (`0x30`-Preemption), sodass der Daemon nach Ablauf seiner
/// Zeitscheibe, bei `SYS_YIELD`, bei blockierendem IPC oder bei `Faulted` sauber in den
/// Scheduler-Loop dieser CPU zurückkehrt.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn run_daemon_slice_on_cpu(cpu: usize, pid: ProcessId) -> Ring3RunOutcome {
    let (pml4, pcid, kstack_top, fpu_phys, mut resume_frame, was_started, prio) = {
        let mut tbl = PROCESS_TABLE.lock();
        let Some(p) = tbl.get_mut(pid) else {
            return Ring3RunOutcome::NotRunnable;
        };
        if p.state != ProcessState::Ready && p.state != ProcessState::Created {
            return Ring3RunOutcome::NotRunnable;
        }
        p.state = ProcessState::Running;
        p.last_cpu = cpu as u8;
        p.in_runqueue = false;
        p.total_switches = p.total_switches.saturating_add(1);
        let started = p.has_started;
        p.has_started = true;
        (
            p.pml4_phys,
            p.pcid,
            p.kernel_stack_top,
            p.fpu_state_phys,
            p.saved_frame,
            started,
            p.effective_priority,
        )
    };
    resume_frame.r11 = crate::arch::syscall::sanitize_user_rflags(resume_frame.r11);

    unsafe {
        per_cpu_ring3_mut(cpu).last_fault_valid = false;
    }
    let kfpu_virt =
        unsafe { core::ptr::addr_of_mut!(KERNEL_FPU_SAVE[clamp_cpu_idx(cpu)].0) as usize };
    let user_fpu_virt = if fpu_phys != 0 {
        crate::mm::phys_to_virt(fpu_phys) as u64
    } else {
        0
    };
    unsafe {
        fpu::save_fpu_state(kfpu_virt);
        if user_fpu_virt != 0 {
            fpu::restore_fpu_state(user_fpu_virt as usize);
        }
    }

    let cost = if crate::proc::sched::context::SMT_STATE.is_sibling_idle(cpu) {
        2u32
    } else {
        1u32
    };
    let quantum = crate::proc::sched::mlfq::quantum_subticks_for_prio(prio).max(2) as u32;
    CURRENT_FPU_VIRT[cpu].store(user_fpu_virt, Ordering::Release);
    let _ = crate::proc::sched::context::note_enter_process(cpu, pid, pml4);
    crate::arch::syscall::arm_preempt_state(cpu, quantum, cost, user_fpu_virt);
    crate::arch::syscall::set_kernel_rsp(kstack_top);
    crate::arch::syscall::set_current_pid_raw(pid.pack());
    unsafe {
        crate::arch::cpu_caps::switch_cr3(pml4, pcid, true);
    }

    let ret = unsafe {
        let ctx_ptr = core::ptr::addr_of_mut!(per_cpu_ring3_mut(cpu).ring0_return_ctx);
        if was_started {
            resume_ring3_trampoline(&resume_frame as *const SyscallFrame, ctx_ptr)
        } else {
            enter_ring3_trampoline(
                resume_frame.rcx,
                resume_frame.user_rsp,
                resume_frame.r11,
                ctx_ptr,
            )
        }
    };

    crate::arch::syscall::arm_preempt_state(cpu, 0, 2, 0);
    CURRENT_FPU_VIRT[cpu].store(0, Ordering::Release);
    unsafe {
        fpu::restore_fpu_state(kfpu_virt);
    }

    if ret == FAULT_RETURN_SENTINEL {
        Ring3RunOutcome::Faulted(last_user_fault_for_cpu(cpu).unwrap_or_default())
    } else {
        Ring3RunOutcome::Exited(ret)
    }
}

/// Führt einen minimalen `W^X`-Ring-3-Diagnostik-Stub (`run schedtest`) mit optionalem
/// präemptivem Timer-Quantum aus (`subticks_left > 0` aktiviert `0x30`-Preemption!).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn run_raw_ring3_stub(
    pml4_phys: u64,
    user_rip: u64,
    user_rsp: u64,
    fpu_phys: u64,
    subticks_left: u32,
    sibling_idle_cost: u32,
) -> Ring3RunOutcome {
    let cpu = crate::arch::syscall::current_cpu_id();
    let kfpu_virt =
        unsafe { core::ptr::addr_of_mut!(KERNEL_FPU_SAVE[clamp_cpu_idx(cpu)].0) as usize };
    let user_fpu_virt = if fpu_phys != 0 {
        crate::mm::phys_to_virt(fpu_phys) as u64
    } else {
        0
    };
    let mut backend = KernelFrameBackend;
    let Some((kstack_block, kstack_guard, kstack_top)) =
        crate::proc::spawn::alloc_kernel_syscall_stack(&mut backend)
    else {
        return Ring3RunOutcome::NotRunnable;
    };
    unsafe {
        per_cpu_ring3_mut(cpu).last_fault_valid = false;
    }

    unsafe {
        fpu::save_fpu_state(kfpu_virt);
        if user_fpu_virt != 0 {
            fpu::restore_fpu_state(user_fpu_virt as usize);
        }
    }

    CURRENT_FPU_VIRT[cpu].store(user_fpu_virt, Ordering::Release);
    crate::arch::syscall::set_kernel_rsp(kstack_top);
    crate::arch::syscall::set_current_pid_raw(0);
    crate::arch::syscall::arm_preempt_state(cpu, subticks_left, sibling_idle_cost, user_fpu_virt);
    unsafe {
        crate::arch::cpu_caps::switch_cr3(pml4_phys, 0, false);
    }

    let ret = unsafe {
        enter_ring3_trampoline(
            user_rip,
            user_rsp,
            crate::arch::syscall::DEFAULT_USER_RFLAGS,
            core::ptr::addr_of_mut!(per_cpu_ring3_mut(cpu).ring0_return_ctx),
        )
    };

    crate::arch::syscall::arm_preempt_state(cpu, 0, 2, 0);
    CURRENT_FPU_VIRT[cpu].store(0, Ordering::Release);
    restore_kernel_address_space_for_cpu(cpu);
    crate::proc::spawn::free_kernel_syscall_stack(kstack_block, kstack_guard, &mut backend);
    unsafe {
        fpu::restore_fpu_state(kfpu_virt);
    }

    if ret == FAULT_RETURN_SENTINEL {
        Ring3RunOutcome::Faulted(last_user_fault_for_cpu(cpu).unwrap_or_default())
    } else {
        Ring3RunOutcome::Exited(ret)
    }
}

/// Host-Stub für [`run_process_sync`].
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn run_process_sync(_pid: ProcessId) -> Ring3RunOutcome {
    Ring3RunOutcome::NotRunnable
}

#[cfg(test)]
mod tests {
    use super::*;

    static SCHED_PROC_TEST_GUARD: crate::mm::sync::IrqSpinLock<()> =
        crate::mm::sync::IrqSpinLock::new(());

    #[test]
    fn nested_ring3_snapshot_preserves_outer_context_on_exit_and_fault() {
        let _guard = SCHED_PROC_TEST_GUARD.lock();
        // Äußeren Ring-3-Prozess (`procutils`) simulieren.
        let outer_pid = ProcessId::new(4, 9);
        let outer_ctx = Ring0ReturnCtx {
            active: 1,
            rip: 0xFFFF_FFFF_8400_1234,
            rsp: 0xFFFF_8000_0600_3F00,
            rflags: 0x0002,
            rbx: 0x11,
            rbp: 0x22,
            r12: 0x33,
            r13: 0x44,
            r14: 0x55,
            r15: 0x66,
        };
        unsafe {
            per_cpu_ring3_mut(0).ring0_return_ctx = outer_ctx;
        }
        crate::arch::syscall::set_current_pid_raw(outer_pid.pack());
        crate::arch::syscall::set_kernel_rsp(0xFFFF_8000_0600_4000);
        restore_last_user_fault_for_cpu(
            0,
            LastUserFaultSnapshot {
                valid: true,
                vector: 14,
                error_code: 0x4,
                cr2: 0xDEAD,
                rip: 0x0040_1111,
            },
        );

        let snap =
            capture_nested_ring3_snapshot_for_cpu(0, Some((0x1234_5000, 7, 0xFFFF_8000_0600_4000)));

        // Inneren `SYS_EXIT`/`handle_user_fault`-Ablauf (`restore_kernel_address_space`) simulieren.
        unsafe {
            let s = per_cpu_ring3_mut(0);
            s.last_fault_valid = false;
            s.ring0_return_ctx.active = 0;
            s.ring0_return_ctx.rip = 0;
        }
        crate::arch::syscall::set_current_pid_raw(0);
        crate::arch::syscall::set_kernel_rsp(0xFFFF_FFFF_8401_0000);
        assert_eq!(crate::arch::syscall::current_pid_raw(), 0);
        assert_eq!(unsafe { per_cpu_ring3_ref(0).ring0_return_ctx.active }, 0);

        // Rückkehr aus dem geschachtelten `run_process_sync` muss alles exakt wiederherstellen!
        restore_nested_ring3_snapshot(&snap);
        assert_eq!(crate::arch::syscall::current_pid_raw(), outer_pid.pack());
        assert_eq!(crate::arch::gdt::kernel_rsp0(), 0xFFFF_8000_0600_4000);
        let restored_ctx = unsafe { per_cpu_ring3_ref(0).ring0_return_ctx };
        assert_eq!(restored_ctx.active, 1);
        assert_eq!(restored_ctx.rip, outer_ctx.rip);
        assert_eq!(restored_ctx.rsp, outer_ctx.rsp);
        assert_eq!(restored_ctx.r15, outer_ctx.r15);
        let restored_fault = last_user_fault_for_cpu(0).expect("äußerer Fault-Snapshot erhalten");
        assert_eq!(restored_fault.vector, 14);
        assert_eq!(restored_fault.cr2, 0xDEAD);

        // Globalen Testzustand sauber zurücksetzen.
        unsafe {
            *per_cpu_ring3_mut(0) = PerCpuRing3Slot::new();
        }
        crate::arch::syscall::set_current_pid_raw(0);
        crate::arch::syscall::set_kernel_rsp(0);
    }

    #[test]
    fn per_cpu_ring3_contexts_isolate_concurrent_cores_and_nested_calls() {
        let _guard = SCHED_PROC_TEST_GUARD.lock();
        // Cacheline-Alignment (64 B) garantiert 0 False Sharing zwischen Kernen.
        assert_eq!(core::mem::align_of::<PerCpuRing3Slot>(), 64);

        // 4 parallele Kerne (`cpu 0..3`) erhalten disjunkte Rücksprung-Kontexte, Idle-Stacks & Faults.
        for cpu in 0..4usize {
            let idle_rsp = 0xFFFF_8000_1000_0000u64 + ((cpu as u64 + 1) << 16);
            set_cpu_idle_kernel_rsp(cpu, idle_rsp);
            unsafe {
                let slot = per_cpu_ring3_mut(cpu);
                slot.ring0_return_ctx = Ring0ReturnCtx {
                    active: 1,
                    rip: 0xFFFF_FFFF_8400_0000 + (cpu as u64) * 0x100,
                    rsp: idle_rsp - 0x80,
                    rflags: 0x202,
                    rbx: (cpu as u64) + 1,
                    rbp: (cpu as u64) + 2,
                    r12: (cpu as u64) + 3,
                    r13: (cpu as u64) + 4,
                    r14: (cpu as u64) + 5,
                    r15: (cpu as u64) + 6,
                };
                slot.last_fault_valid = true;
                slot.last_fault_vec = 13 + cpu as u32;
                slot.last_fault_cr2 = 0xDEAD_0000 + cpu as u64;
                slot.last_fault_rip = 0x0040_1000 + (cpu as u64) * 0x10;
            }
        }

        // Fault/Return auf CPU 2 darf CPU 0, 1 und 3 weder im Kontext noch im Fault-Snapshot beeinflussen!
        let mut frame = ExceptionFrame {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rbp: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            vector: 0,
            error_code: 0,
            rip: 0,
            cs: 0,
            rflags: 0,
            rsp: 0,
            ss: 0,
        };
        assert!(populate_ring0_return_exception_frame_for_cpu(
            2, &mut frame, 42
        ));
        assert_eq!(frame.rax, 42);
        assert_eq!(frame.rip, 0xFFFF_FFFF_8400_0200);
        assert_eq!(frame.r15, 8);
        assert_eq!(unsafe { per_cpu_ring3_ref(2).ring0_return_ctx.active }, 0);
        assert_eq!(cpu_idle_kernel_rsp(2), 0xFFFF_8000_1003_0000);

        for other in [0usize, 1, 3] {
            let ctx = unsafe { per_cpu_ring3_ref(other).ring0_return_ctx };
            assert_eq!(
                ctx.active, 1,
                "CPU {other} darf nicht beeintraechtigt werden"
            );
            assert_eq!(ctx.rip, 0xFFFF_FFFF_8400_0000 + (other as u64) * 0x100);
            let f = last_user_fault_for_cpu(other).expect("Fault auf anderer CPU erhalten");
            assert_eq!(f.vector, (13 + other) as u8);
            assert_eq!(f.cr2, 0xDEAD_0000 + other as u64);
        }

        // Aufräumen.
        for cpu in 0..4usize {
            unsafe {
                *per_cpu_ring3_mut(cpu) = PerCpuRing3Slot::new();
            }
        }
        crate::arch::syscall::set_kernel_rsp(0);
    }
}
