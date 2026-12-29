//! Ring-3-Ausführungs-Trampolin, Syscall-Dispatcher (`0`, `1`, `7`, `9` + Phase-5-IPC-Hooks),
//! Ring-3-Fault-Isolation (`CS & 3 == 3`) und FPU-gesicherte Prozess-Preemption.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::exceptions::{ExceptionFrame, UserFaultInfo};
use crate::arch::syscall::{SyscallFrame, SyscallReturnMode, USER_CANONICAL_LIMIT};
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::{verify_and_cache_elf, ElfObjectId, FrameBackend, KernelFrameBackend};
use crate::proc::fpu;
use crate::proc::handle::{CapDelegationSpec, Errno, HandleEntry, ProcessId, RIGHT_EXEC};
use crate::proc::table::{walk_user_pte, ProcessState, ProcessTable, SpawnRequest};

/// Syscall-Nummern gemäß `docs/PROCESS_IPC_SPEC.md` §7.4.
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

static mut RING0_RETURN_CTX: Ring0ReturnCtx = Ring0ReturnCtx {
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
};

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

/// Füllt einen `ExceptionFrame` für die präemptive Rückkehr nach Ring 0 (`RING0_RETURN_CTX`).
pub fn populate_ring0_return_exception_frame(frame: &mut ExceptionFrame, ret_val: i64) -> bool {
    let ctx = unsafe { *core::ptr::addr_of!(RING0_RETURN_CTX) };
    if ctx.active == 0 {
        return false;
    }
    unsafe {
        (*core::ptr::addr_of_mut!(RING0_RETURN_CTX)).active = 0;
    }
    restore_kernel_address_space();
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

/// 64-Byte-aligned Kernel-FPU-Sicherungsbereich für Ring-0-SIMD-Erhalt während Ring-3-Läufen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[repr(C, align(64))]
struct KernelFpuArea([u8; fpu::FPU_AREA_BYTES]);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static mut KERNEL_FPU_SAVE: KernelFpuArea = KernelFpuArea([0; fpu::FPU_AREA_BYTES]);

/// Letzte beobachtete Ring-3-Fault-Information (für `run faulttest` & Diagnose).
static LAST_USER_FAULT_VALID: AtomicBool = AtomicBool::new(false);
static LAST_USER_FAULT_VEC: AtomicU32 = AtomicU32::new(0);
static LAST_USER_FAULT_CR2: AtomicU64 = AtomicU64::new(0);
static LAST_USER_FAULT_RIP: AtomicU64 = AtomicU64::new(0);
static LAST_USER_FAULT_ERR: AtomicU64 = AtomicU64::new(0);

/// Ergebnis eines synchronen Ring-3-Prozesslaufs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ring3RunOutcome {
    Exited(i64),
    Faulted(UserFaultInfo),
    NotRunnable,
}

/// Liest die zuletzt isolierte Ring-3-Fault-Diagnose.
pub fn last_user_fault() -> Option<UserFaultInfo> {
    if !LAST_USER_FAULT_VALID.load(Ordering::Acquire) {
        return None;
    }
    Some(UserFaultInfo {
        vector: LAST_USER_FAULT_VEC.load(Ordering::Relaxed) as u8,
        _pad: [0; 7],
        error_code: LAST_USER_FAULT_ERR.load(Ordering::Relaxed),
        cr2: LAST_USER_FAULT_CR2.load(Ordering::Relaxed),
        rip: LAST_USER_FAULT_RIP.load(Ordering::Relaxed),
        rsp: 0,
        rflags: 0,
    })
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

/// Stellt `KERNEL_MASTER_PML4` (PCID 0) sowie den BSP-Kernel-Stack als `TSS.rsp0` wieder her.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn restore_kernel_address_space() {
    extern "C" {
        static __stack_top: u8;
    }
    let master = crate::mm::kernel_master_pml4_phys();
    if master != 0 {
        unsafe {
            crate::arch::cpu_caps::switch_cr3(master, 0, true);
        }
    }
    let bsp_top = (core::ptr::addr_of!(__stack_top) as u64) & !0xFu64;
    crate::arch::syscall::set_kernel_rsp(bsp_top);
    crate::arch::syscall::set_current_pid_raw(0);
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn restore_kernel_address_space() {
    crate::arch::syscall::set_current_pid_raw(0);
}

/// Füllt `SyscallFrame` für die Rückkehr in den wartenden Ring-0-Supervisor-Kontext.
fn populate_ring0_return_frame(frame: &mut SyscallFrame, ret_val: i64) -> SyscallReturnMode {
    let ctx = unsafe { *core::ptr::addr_of!(RING0_RETURN_CTX) };
    unsafe {
        (*core::ptr::addr_of_mut!(RING0_RETURN_CTX)).active = 0;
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
            // Kooperative Zeitscheiben-Abgabe: wechselt auf einen anderen Ready-Prozess,
            // falls vorhanden (mit FXSAVE/XSAVE + CR3/PCID-Switch), sonst direkte Rückkehr.
            let next = {
                let mut tbl = PROCESS_TABLE.lock();
                if let Some(cur) = tbl.get_mut(pid) {
                    cur.saved_frame = *frame;
                    cur.saved_frame.rax = 0;
                    cur.state = ProcessState::Ready;
                }
                tbl.pick_next_ready()
            };
            if let Some(next_pid) = next {
                if next_pid != pid {
                    if let Some(mode) = switch_active_user_process(pid, next_pid, frame) {
                        return mode;
                    }
                }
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
        unsafe { fpu::restore_fpu_state(crate::mm::phys_to_virt(to_fpu)) };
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
    let pid = ProcessId::unpack(crate::arch::syscall::current_pid_raw());
    let info = UserFaultInfo::from_frame(frame, cr2);

    LAST_USER_FAULT_VEC.store(info.vector as u32, Ordering::Relaxed);
    LAST_USER_FAULT_ERR.store(info.error_code, Ordering::Relaxed);
    LAST_USER_FAULT_CR2.store(info.cr2, Ordering::Relaxed);
    LAST_USER_FAULT_RIP.store(info.rip, Ordering::Relaxed);
    LAST_USER_FAULT_VALID.store(true, Ordering::Release);

    if pid.is_valid() {
        let mut backend = KernelFrameBackend;
        PROCESS_TABLE.lock().mark_faulted(pid, info, &mut backend);
    }
    restore_kernel_address_space();

    let ctx = unsafe { *core::ptr::addr_of!(RING0_RETURN_CTX) };
    if ctx.active == 0 {
        return false;
    }
    unsafe {
        (*core::ptr::addr_of_mut!(RING0_RETURN_CTX)).active = 0;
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
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "sysv64" {
    fn enter_ring3_trampoline(
        user_rip: u64,
        user_rsp: u64,
        user_rflags: u64,
        ctx: *mut Ring0ReturnCtx,
    ) -> i64;
}

/// Führt einen vorbereiteten (`Ready`) Ring-3-Prozess synchron bis `sys_exit` oder Ring-3-Fault aus.
///
/// Sichert und restauriert den Ring-0-FPU/SIMD-Zustand sowie `CR3`/`PCID`/`TSS.rsp0`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn run_process_sync(pid: ProcessId) -> Ring3RunOutcome {
    let (pml4, pcid, kstack_top, fpu_phys, user_rip, user_rsp, user_rflags) = {
        let mut tbl = PROCESS_TABLE.lock();
        let Some(p) = tbl.get_mut(pid) else {
            return Ring3RunOutcome::NotRunnable;
        };
        if p.state != ProcessState::Ready && p.state != ProcessState::Created {
            return Ring3RunOutcome::NotRunnable;
        }
        p.state = ProcessState::Running;
        (
            p.pml4_phys,
            p.pcid,
            p.kernel_stack_top,
            p.fpu_state_phys,
            p.saved_frame.rcx,
            p.saved_frame.user_rsp,
            crate::arch::syscall::sanitize_user_rflags(p.saved_frame.r11),
        )
    };

    LAST_USER_FAULT_VALID.store(false, Ordering::Release);

    // Kernel-FPU sichern, sauberen User-FPU-Zustand laden.
    let cpu = crate::arch::syscall::current_cpu_id();
    let kfpu_virt = unsafe { core::ptr::addr_of_mut!(KERNEL_FPU_SAVE.0) as usize };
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
        enter_ring3_trampoline(
            user_rip,
            user_rsp,
            user_rflags,
            core::ptr::addr_of_mut!(RING0_RETURN_CTX),
        )
    };

    crate::arch::syscall::arm_preempt_state(cpu, 0, 2, 0);
    CURRENT_FPU_VIRT[cpu].store(0, Ordering::Release);

    // Kernel-FPU-Zustand wiederherstellen (CR3 & TSS.rsp0 wurden im Exit/Fault-Pfad restauriert).
    unsafe {
        fpu::restore_fpu_state(kfpu_virt);
    }

    if ret == FAULT_RETURN_SENTINEL {
        Ring3RunOutcome::Faulted(last_user_fault().unwrap_or_default())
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
    let kfpu_virt = unsafe { core::ptr::addr_of_mut!(KERNEL_FPU_SAVE.0) as usize };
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
    LAST_USER_FAULT_VALID.store(false, Ordering::Release);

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
            core::ptr::addr_of_mut!(RING0_RETURN_CTX),
        )
    };

    crate::arch::syscall::arm_preempt_state(cpu, 0, 2, 0);
    CURRENT_FPU_VIRT[cpu].store(0, Ordering::Release);
    restore_kernel_address_space();
    crate::proc::spawn::free_kernel_syscall_stack(kstack_block, kstack_guard, &mut backend);
    unsafe {
        fpu::restore_fpu_state(kfpu_virt);
    }

    if ret == FAULT_RETURN_SENTINEL {
        Ring3RunOutcome::Faulted(last_user_fault().unwrap_or_default())
    } else {
        Ring3RunOutcome::Exited(ret)
    }
}

/// Host-Stub für [`run_process_sync`].
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn run_process_sync(_pid: ProcessId) -> Ring3RunOutcome {
    Ring3RunOutcome::NotRunnable
}
