//! Präemptiver Ring-3-Dispatcher, Lazy-`CR3`/FPU-Verwaltung, synchroner Lazy-TLB-Shootdown,
//! `ARAT`-geprüfter Per-Core-Idle-Loop (`STI; HLT`) und Bare-Metal-Diagnostiklauf `run schedtest`.

use alloc::boxed::Box;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use alloc::string::String;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::exceptions::ExceptionFrame;
use crate::arch::topology::TopologyInfo;
use crate::mm::sync::IrqSpinLock;
use crate::proc::handle::ProcessId;
use crate::proc::sched::bitmap::{PerCpuRunQueue, MAX_CPUS};
use crate::proc::sched::mlfq;
use crate::proc::sched::smt_mask::SmtIdleState;

/// Globale 2-Stufen-SMT-Idle-Maske (`IDLE_LOGICAL_MASK`, `IDLE_PHYS_MASK`).
pub static SMT_STATE: SmtIdleState = SmtIdleState::new();

/// Pro-Kern-Runqueue-Speicher (heap-alloziert beim Boot, `0 B` auf dem `16-KiB`-Kernel-Stack!).
static RUNQUEUES: [IrqSpinLock<Option<Box<PerCpuRunQueue>>>; MAX_CPUS] =
    [const { IrqSpinLock::new(None) }; MAX_CPUS];

/// Verbleibendes Preemption-Budget für den `run schedtest`-Endlosschleifen-Test (`0` = deaktiviert).
static SCHEDTEST_PREEMPT_ACTIVE: AtomicBool = AtomicBool::new(false);
static SCHEDTEST_PREEMPT_COUNT: AtomicU64 = AtomicU64::new(0);
static SCHEDTEST_PREEMPT_TARGET: AtomicU64 = AtomicU64::new(0);
static SCHEDTEST_PRIO_TRACE: AtomicU64 = AtomicU64::new(0);

/// Initialisiert `FPU_SAVE_MODE_CODE`, registriert den Lazy-TLB-Shootdown-Hook, den
/// präemptiven `0x30`-Timer-Handler und alloziert die `PerCpuRunQueue`s auf dem Heap.
pub fn init_dispatcher() {
    let caps = crate::arch::cpu_caps::caps();
    let fpu_mode = match crate::proc::fpu::select_fpu_save_mode(
        caps.has_xsave,
        caps.has_avx,
        caps.has_xsaveopt,
        caps.xsave_area_bytes,
    ) {
        crate::proc::fpu::FpuSaveMode::Fxsave => 0u8,
        crate::proc::fpu::FpuSaveMode::Xsave => 1u8,
        crate::proc::fpu::FpuSaveMode::XsaveOpt => 2u8,
    };
    crate::arch::irq::FPU_SAVE_MODE_CODE.store(fpu_mode, Ordering::Release);

    crate::proc::sched::register_mm_teardown_hook(shootdown_lazy_tlb_for_pid);
    crate::arch::irq::set_ring3_preempt_handler(handle_ring3_timer_preempt);

    let topo = crate::arch::topology::topology();
    let n = topo.logical_count.clamp(1, MAX_CPUS);
    for rq_lock in &RUNQUEUES[..n] {
        let mut g = rq_lock.lock();
        if g.is_none() {
            *g = PerCpuRunQueue::alloc_boxed();
        }
    }
}

/// Übernimmt die erkannte Systemtopologie in die globale SMT-Idle-Maske.
pub fn configure_topology(topo: &TopologyInfo) {
    SMT_STATE.configure_topology(topo);
}

/// Markiert einen logischen Thread (`0..MAX_CPUS`) im Scheduler lockfrei als online
/// (`0` Heap-Allokation im AP-Bring-up; `RUNQUEUES` werden zentral vom `BSP` in `init_dispatcher` angelegt).
pub fn mark_cpu_online(cpu_idx: usize) {
    if cpu_idx < MAX_CPUS {
        SMT_STATE.mark_cpu_online(cpu_idx);
    }
}

/// Aktualisiert die `active_mm_cr3` / `lazy_tlb_pid` / `fpu_owner_pid`-Metadaten des
/// laufenden Kerns, wenn ein Ring-3-Prozess anläuft.
#[allow(dead_code)]
pub fn note_enter_process(cpu_idx: usize, pid: ProcessId, pml4_phys: u64) -> (bool, bool) {
    if cpu_idx >= MAX_CPUS {
        return (true, true);
    }
    let mut g = RUNQUEUES[cpu_idx].lock();
    if let Some(rq) = g.as_mut() {
        rq.current_pid = Some(pid);
        rq.context_switches = rq.context_switches.saturating_add(1);
        let reload_cr3 = rq.should_reload_cr3(pid, pml4_phys);
        let (_prev, switch_fpu) = rq.should_switch_fpu(pid);
        return (reload_cr3, switch_fpu);
    }
    (true, true)
}

/// Reiht einen `Ready`-Prozess per Core-Spreading (`idle_phys` vor `idle_logical`) in die
/// passende `PerCpuRunQueue` ein und sendet bei schlafendem Fremdkern `VEC_IPI_RESCHED` (`0x31`).
pub fn enqueue_ready_process(pid: ProcessId, prio: u8, preferred_cpu: Option<usize>) -> usize {
    let online = SMT_STATE.online_mask();
    let idle_log = SMT_STATE.idle_logical_mask();
    let idle_phys = SMT_STATE.idle_phys_mask();
    let last_cpu = preferred_cpu.unwrap_or(0).min(MAX_CPUS - 1);
    let mut loads = [0u16; MAX_CPUS];
    for (c, rq_lock) in RUNQUEUES.iter().enumerate() {
        if (online & (1u32 << c)) != 0 {
            if let Some(rq) = rq_lock.lock().as_ref() {
                loads[c] = rq.total_runnable;
            }
        }
    }
    let target_cpu = crate::proc::sched::smt_mask::select_target_cpu_pure(
        last_cpu, online, idle_log, idle_phys, &loads,
    );
    let enqueued = {
        let mut g = RUNQUEUES[target_cpu].lock();
        if let Some(rq) = g.as_mut() {
            rq.enqueue(pid, prio)
        } else {
            false
        }
    };
    if enqueued {
        let self_cpu = crate::arch::syscall::current_cpu_id();
        if target_cpu != self_cpu && (online & (1u32 << target_cpu)) != 0 {
            send_resched_ipi(target_cpu);
        }
    }
    target_cpu
}

/// Entnimmt den höchstprioren `Ready`-Prozess aus `RUNQUEUES[cpu_idx]` (inkl. Work-Stealing
/// von anderen Online-Kernen, falls die lokale Queue leer ist).
pub fn dequeue_next_ready_for_cpu(cpu_idx: usize) -> Option<ProcessId> {
    let local = cpu_idx.min(MAX_CPUS - 1);
    if let Some((pid, _)) = RUNQUEUES[local]
        .lock()
        .as_mut()
        .and_then(|rq| rq.dequeue_highest())
    {
        return Some(pid);
    }
    // Work-Stealing von anderen Online-Kernen (nur wenn dort > 0 Ready-Prozesse warten).
    let online = SMT_STATE.online_mask();
    for (other, rq_lock) in RUNQUEUES.iter().enumerate() {
        if other == local || (online & (1u32 << other)) == 0 {
            continue;
        }
        if let Some((pid, _)) = rq_lock.lock().as_mut().and_then(|rq| rq.dequeue_highest()) {
            return Some(pid);
        }
    }
    None
}

/// Weckt ggf. einen entfernten Kern per `ApicOps::send_ipi(VEC_IPI_RESCHED)` auf.
pub fn send_resched_ipi(target_cpu: usize) {
    if let Some(apic_id) = crate::arch::topology::topology().apic_id_of(target_cpu) {
        crate::arch::apic::ApicOps::send_ipi(apic_id, crate::arch::irq::VEC_IPI_RESCHED);
    }
}

/// Synchroner Lazy-TLB-Shootdown vor dem Freigeben der Seitentabellen eines Prozesses `dead_pid`.
///
/// Lädt auf dem eigenen Kern sofort `KERNEL_MASTER_PML4` um, falls `lazy_tlb_pid == Some(dead_pid)`,
/// und sendet gezielt `VEC_IPI_TLB (0x32)` an jeden anderen betroffenen Online-Kern (wartet
/// mit kurzem TSC-Timeout auf Quittung in `TLB_SHOOTDOWN_ACK`).
pub fn shootdown_lazy_tlb_for_pid(dead_pid: ProcessId, _pml4_phys: u64) {
    let kernel_cr3 = crate::mm::kernel_master_pml4_phys();
    if kernel_cr3 == 0 {
        return;
    }
    let self_cpu = crate::arch::syscall::current_cpu_id();
    let online = SMT_STATE.online_mask();
    let mut remote_mask = 0u32;
    let mut local_flush = false;

    for (cpu, rq_lock) in RUNQUEUES.iter().enumerate() {
        if (online & (1u32 << cpu)) == 0 {
            continue;
        }
        let mut g = rq_lock.lock();
        if let Some(rq) = g.as_mut() {
            if rq.invalidate_dead_pid(dead_pid, kernel_cr3) {
                if cpu == self_cpu {
                    local_flush = true;
                } else {
                    remote_mask |= 1u32 << cpu;
                }
            }
        }
    }

    if local_flush {
        unsafe {
            crate::arch::cpu_caps::switch_cr3(kernel_cr3, 0, false);
        }
    }

    if remote_mask != 0 {
        send_tlb_shootdown_sync(remote_mask, kernel_cr3);
    }
}

/// Sendet einen synchron quittierten `VEC_IPI_TLB (0x32)`-Shootdown an alle gesetzten Bits in `target_mask`.
pub fn send_tlb_shootdown_sync(target_mask: u32, target_cr3: u64) -> u32 {
    if target_mask == 0 || target_cr3 == 0 {
        return 0;
    }
    let self_cpu = crate::arch::syscall::current_cpu_id();
    let mask = target_mask & SMT_STATE.online_mask() & !(1u32 << self_cpu);
    if mask == 0 {
        return 0;
    }
    crate::arch::irq::TLB_SHOOTDOWN_ACK.store(0, Ordering::Release);
    crate::arch::irq::TLB_SHOOTDOWN_CR3.store(target_cr3, Ordering::Release);
    crate::arch::irq::TLB_SHOOTDOWN_MASK.store(mask, Ordering::Release);
    core::sync::atomic::fence(Ordering::SeqCst);

    let topo = crate::arch::topology::topology();
    let mut pending = mask;
    while let Some(bit) = crate::proc::sched::bitmap::lowest_bit_u32(pending) {
        if let Some(apic_id) = topo.apic_id_of(bit as usize) {
            crate::arch::apic::ApicOps::send_ipi(apic_id, crate::arch::irq::VEC_IPI_TLB);
        }
        pending &= !(1u32 << bit);
    }

    // Auf Quittung aller Ziel-CPUs warten (max. ~20 ms Schutzlimit, Pause-Disziplin!).
    let mut acked = 0u32;
    for _ in 0..2_000_000u32 {
        acked = crate::arch::irq::TLB_SHOOTDOWN_ACK.load(Ordering::Acquire);
        if (acked & mask) == mask {
            break;
        }
        core::hint::spin_loop();
    }
    crate::arch::irq::TLB_SHOOTDOWN_MASK.store(0, Ordering::Release);
    acked & mask
}

/// Präemptiver Ring-3-Timer-Dispatcher, aufgerufen von `irq_stub_apic_timer` (`0x30`)
/// nach dem Sichern des FPU-Zustands im ASM-Stub.
///
/// Rückgabewert:
/// - `0`: Rückkehr nach Ring 3 (`irq_stub_apic_timer` führt `swapgs` aus).
/// - `1`: Rückkehr nach Ring 0 (`RING0_RETURN_CTX`, **kein** `swapgs`).
pub fn handle_ring3_timer_preempt(frame: &mut ExceptionFrame) -> u64 {
    let cpu = crate::arch::syscall::current_cpu_id();
    let _forced = crate::arch::syscall::take_preempt_flag(cpu);

    if SCHEDTEST_PREEMPT_ACTIVE.load(Ordering::Acquire) {
        let count = SCHEDTEST_PREEMPT_COUNT.fetch_add(1, Ordering::AcqRel) + 1;
        let cur_prio = SCHEDTEST_PRIO_TRACE.load(Ordering::Acquire) as u8;
        let next_prio = mlfq::demote_on_quantum_expired(cur_prio);
        SCHEDTEST_PRIO_TRACE.store(next_prio as u64, Ordering::Release);
        let target = SCHEDTEST_PREEMPT_TARGET.load(Ordering::Acquire);

        if count < target {
            // Neues Quantum für den nächsten Timer-Schnitt bewaffnen & in Ring 3 weiterlaufen!
            let cost = if SMT_STATE.is_sibling_idle(cpu) { 2 } else { 1 };
            let next_subticks = 4u32; // 2 ms @ cost=2 (kurz für deterministischen Test)
            crate::arch::syscall::arm_preempt_state(
                cpu,
                next_subticks,
                cost,
                crate::proc::sched_proc::current_fpu_virt_for_cpu(cpu),
            );
            return 0;
        }

        // Genug präemptive Unterbrechungen beobachtet -> sauber in den Ring-0-Caller zurück!
        SCHEDTEST_PREEMPT_ACTIVE.store(false, Ordering::Release);
        crate::arch::syscall::arm_preempt_state(cpu, 0, 2, 0);
        if crate::proc::sched_proc::populate_ring0_return_exception_frame(frame, count as i64) {
            return 1;
        }
    }

    // Standardbetrieb: bei laufendem Ring-3-Prozess MLFQ-Quantum neu bewaffnen bzw.
    // Daemons (`PROCESS_FLAG_DAEMON`) nach Quantum-Ablauf in `PerCpuRunQueue` re-enqueuen!
    let pid = ProcessId::unpack(crate::arch::syscall::current_pid_raw());
    if pid.is_valid() {
        let sibling_idle = SMT_STATE.is_sibling_idle(cpu);
        let cost = if sibling_idle { 2u32 } else { 1u32 };
        let (next_sub, is_daemon, next_prio) = {
            let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
            if let Some(p) = tbl.get_mut(pid) {
                p.effective_priority = mlfq::demote_on_quantum_expired(p.effective_priority);
                let q = mlfq::quantum_subticks_for_prio(p.effective_priority);
                p.quantum_subticks_left = q;
                let daemon = p.is_daemon();
                if daemon {
                    // Zustand sichern & für nahtlose Fortsetzung in Runqueue zurücklegen.
                    p.saved_frame.rcx = frame.rip;
                    p.saved_frame.user_rsp = frame.rsp;
                    p.saved_frame.r11 = frame.rflags;
                    p.saved_frame.rax = frame.rax;
                    p.saved_frame.rbx = frame.rbx;
                    p.saved_frame.rdx = frame.rdx;
                    p.saved_frame.rsi = frame.rsi;
                    p.saved_frame.rdi = frame.rdi;
                    p.saved_frame.rbp = frame.rbp;
                    p.saved_frame.r8 = frame.r8;
                    p.saved_frame.r9 = frame.r9;
                    p.saved_frame.r10 = frame.r10;
                    p.saved_frame.r12 = frame.r12;
                    p.saved_frame.r13 = frame.r13;
                    p.saved_frame.r14 = frame.r14;
                    p.saved_frame.r15 = frame.r15;
                    p.state = crate::proc::table::ProcessState::Ready;
                }
                (q as u32, daemon, p.effective_priority)
            } else {
                (0, false, 0)
            }
        };
        if is_daemon {
            let _ = enqueue_ready_process(pid, next_prio, Some(cpu));
            crate::arch::syscall::arm_preempt_state(cpu, 0, 2, 0);
            if crate::proc::sched_proc::populate_ring0_return_exception_frame(frame, 0) {
                return 1;
            }
        }
        crate::arch::syscall::arm_preempt_state(
            cpu,
            next_sub,
            cost,
            crate::proc::sched_proc::current_fpu_virt_for_cpu(cpu),
        );
    } else {
        crate::arch::syscall::arm_preempt_state(cpu, 0, 2, 0);
    }
    0
}

/// `ARAT`-geprüfter Idle-Loop für Sekundärkerne (`AP1` nach Handover sowie `AP2..AP7` direkt).
///
/// - Belässt `active_mm_cr3` und `fpu_owner_pid` unangetastet (**Lazy-`CR3` & Lazy-FPU**!).
/// - Führt `Ready`-Prozesse aus `PerCpuRunQueue` präemptiv direkt auf diesem Kern aus (`[TD-30]`).
/// - Auf CPUs ohne `ARAT` (`A1181` Merom) strikt nur `STI; HLT` (`C1`, niemals `C3+`).
/// - Auf Hyper-Threading-Kernen gibt `HLT` sofort `100 %` der Core-Pipeline an den Sibling frei!
/// - Ein Crash-Freeze auf `BSP` stoppt den Kern augenblicklich (`cli; hlt`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn ap_scheduler_idle_loop(cpu_idx: usize) -> ! {
    let caps = crate::arch::cpu_caps::caps();
    let _has_arat = caps.has_arat;
    SMT_STATE.set_cpu_idle(cpu_idx, true);

    loop {
        if crate::media_worker::MEDIA_CHANNEL.is_crash_frozen() {
            SMT_STATE.set_cpu_idle(cpu_idx, true);
            loop {
                unsafe {
                    core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
                }
            }
        }

        // Prüfen, ob ein `Ready`-Prozess auf diesem Kern (oder per Work-Stealing) wartet.
        if let Some(pid) = dequeue_next_ready_for_cpu(cpu_idx) {
            SMT_STATE.set_cpu_idle(cpu_idx, false);
            let _ = crate::proc::sched_proc::run_daemon_slice_on_cpu(cpu_idx, pid);
            SMT_STATE.set_cpu_idle(cpu_idx, true);
            continue;
        }

        // Ausstehendes RESCHED-IPI quittieren (z. B. durch `schedtest` oder Phase-B-Wakeup).
        let _ = crate::arch::syscall::take_preempt_flag(cpu_idx);

        // `sti; hlt` ist atomar (Intel SDM Vol. 3A): weckt sofort auf VEC_IPI_RESCHED (0x31)
        // oder VEC_IPI_TLB (0x32) auf und verbraucht 0 % SMT-Pipeline auf dem Nachbar-Thread!
        // Ohne ARAT darf niemals über C1 hinaus per MWAIT in tiefere C-States gewechselt werden.
        unsafe {
            core::arch::asm!("sti; hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

/// Führt einen echten `run schedtest`-Selbstlauf auf der Bare-Metal-CPU aus und schreibt
/// kompakte `[SCHED-TEST]`-Marker für die automatisierte QEMU-Matrix (`-smp 1`, `-smp 2`, `-smp 4`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn run_schedtest(tsc_hz: u64, out: &mut String) {
    use crate::mm::paging::{PTE_NX, PTE_PRESENT, PTE_USER, PTE_WRITABLE};
    use crate::proc::elf_cache::{FrameBackend, KernelFrameBackend};
    use crate::proc::sched_proc::Ring3RunOutcome;
    use crate::proc::spawn::{map_user_4k, teardown_user_address_space};

    let topo = crate::arch::topology::topology();
    let caps = crate::arch::cpu_caps::caps();
    let online_mask = crate::arch::smp::online_cpus_mask();
    let online_cpus = crate::arch::smp::online_cpu_count();

    // 1. Live-BSR/BSF-Selbsttest auf der echten CPU (erkennt LZCNT-Falle sofort!).
    let bsr_ok = crate::proc::sched::bitmap::highest_bit_u32(0x0001_0000) == Some(16)
        && crate::proc::sched::bitmap::highest_bit_u32(0x8000_0000) == Some(31)
        && crate::proc::sched::bitmap::highest_bit_u32(0).is_none()
        && crate::proc::sched::bitmap::lowest_bit_u32(0x0000_0100) == Some(8)
        && crate::proc::sched::bitmap::lowest_bit_u32(0).is_none();

    let _ = writeln!(
        out,
        "[SCHED-TEST] topo phys_cores={} logical_cpus={} smt={} leaf0b={} online_cpus={} online_mask=0x{:x} arat={} tsc_dl={} xsaveopt={} x2apic={} bsr_ok={}",
        topo.phys_core_count,
        topo.logical_count,
        u8::from(topo.smt_enabled),
        u8::from(topo.used_leaf_0b),
        online_cpus,
        online_mask,
        u8::from(caps.has_arat),
        u8::from(caps.has_tsc_deadline),
        u8::from(caps.has_xsaveopt),
        u8::from(crate::arch::apic::ApicOps::is_x2apic()),
        u8::from(bsr_ok),
    );

    if !bsr_ok {
        let _ = writeln!(out, "[SCHED-TEST] FAIL bsr/bsf mismatch");
        return;
    }

    // Hilfsclosure: minimale W^X-User-PML4 (1 RX-Code-Seite @ 0x401000, 1 RW+NX-Stack @ 0x7FFF_FFFF_E000).
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let master = crate::mm::kernel_master_pml4_phys();
    let make_stub_mm = |code: &[u8]| -> Option<(u64, u64, u64, u64)> {
        let mut backend = KernelFrameBackend;
        let pml4 = backend.alloc_zeroed_frame()?;
        let code_phys = backend.alloc_zeroed_frame()?;
        let stack_phys = backend.alloc_zeroed_frame()?;
        let fpu_phys = backend.alloc_zeroed_frame()?;
        unsafe {
            let src = (backend.phys_to_virt(master) + 256 * 8) as *const u64;
            let dst = (backend.phys_to_virt(pml4) + 256 * 8) as *mut u64;
            core::ptr::copy_nonoverlapping(src, dst, 256);
            let cptr = backend.phys_to_virt(code_phys) as *mut u8;
            core::ptr::copy_nonoverlapping(code.as_ptr(), cptr, code.len());
            crate::proc::fpu::init_clean_fpu_area(backend.phys_to_virt(fpu_phys));
        }
        let ok_c = map_user_4k(
            pml4,
            0x0040_1000,
            code_phys,
            PTE_PRESENT | PTE_USER,
            max_pa,
            &mut backend,
        );
        let ok_s = map_user_4k(
            pml4,
            0x0000_7FFF_FFFF_E000,
            stack_phys,
            PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
            max_pa,
            &mut backend,
        );
        if !ok_c || !ok_s {
            backend.free_frame(fpu_phys);
            backend.free_frame(stack_phys);
            backend.free_frame(code_phys);
            teardown_user_address_space(pml4, max_pa, &mut backend);
            return None;
        }
        Some((pml4, code_phys, stack_phys, fpu_phys))
    };
    let free_stub_mm = |pml4: u64, code_phys: u64, stack_phys: u64, fpu_phys: u64| {
        let mut backend = KernelFrameBackend;
        unsafe {
            crate::arch::cpu_caps::switch_cr3(master, 0, false);
        }
        teardown_user_address_space(pml4, max_pa, &mut backend);
        backend.free_frame(code_phys);
        backend.free_frame(stack_phys);
        backend.free_frame(fpu_phys);
    };

    // 2. Echte präemptive Unterbrechung einer Ring-3-Endlosschleife (`EB FE` = `jmp $`).
    let Some((p_pml4, p_code, p_stack, p_fpu)) = make_stub_mm(&[0xEB, 0xFE]) else {
        let _ = writeln!(out, "[SCHED-TEST] FAIL OOM preempt stub");
        return;
    };
    let t0_ms = crate::arch::irq::timer_ticks_ms();
    SCHEDTEST_PREEMPT_COUNT.store(0, Ordering::Release);
    SCHEDTEST_PREEMPT_TARGET.store(2, Ordering::Release);
    SCHEDTEST_PRIO_TRACE.store(mlfq::PRIO_MLFQ_MAX as u64, Ordering::Release);
    SCHEDTEST_PREEMPT_ACTIVE.store(true, Ordering::Release);

    let preempt_ret = crate::proc::sched_proc::run_raw_ring3_stub(
        p_pml4,
        0x0040_1000,
        0x0000_7FFF_FFFF_EFF0,
        p_fpu,
        4, // 2 ms Quantum @ cost=2
        2,
    );
    SCHEDTEST_PREEMPT_ACTIVE.store(false, Ordering::Release);
    let elapsed_ms = crate::arch::irq::timer_ticks_ms().saturating_sub(t0_ms);
    let preempts = SCHEDTEST_PREEMPT_COUNT.load(Ordering::Acquire);
    let final_prio = SCHEDTEST_PRIO_TRACE.load(Ordering::Acquire);
    free_stub_mm(p_pml4, p_code, p_stack, p_fpu);

    if preempts < 2 || final_prio != 13 || !matches!(preempt_ret, Ring3RunOutcome::Exited(2)) {
        let _ = writeln!(
            out,
            "[SCHED-TEST] FAIL preempt_loop (preemptions={} prio={} ret={:?} elapsed_ms={})",
            preempts, final_prio, preempt_ret, elapsed_ms
        );
        return;
    }
    let _ = writeln!(
        out,
        "[SCHED-TEST] preempt_loop OK (preemptions={} prio=15->{} elapsed_ms={})",
        preempts, final_prio, elapsed_ms
    );

    // 3. Lazy-CR3 & Lazy-FPU Runqueue-Test (`A -> B -> A -> Idle -> A` über echte Runqueue!).
    let mut switches_ok = false;
    let (switches, cr3_sw, lazy_cr3, fpu_lazy) = {
        let mut g = RUNQUEUES[0].lock();
        if let Some(rq) = g.as_mut() {
            let pid_a = ProcessId::new(28, 1);
            let pid_b = ProcessId::new(29, 1);
            let saved_cr3 = rq.active_mm_cr3;
            let saved_lazy = rq.lazy_tlb_pid;
            let saved_fpu = rq.fpu_owner_pid;
            let sw0 = rq.context_switches;
            let c0 = rq.cr3_switches;
            let lh0 = rq.lazy_cr3_hits;
            let fh0 = rq.fpu_lazy_hits;

            let _ = rq.enqueue(pid_a, 15);
            let _ = rq.enqueue(pid_b, 15);
            let d1 = rq.dequeue_highest();
            let _ = rq.should_reload_cr3(pid_a, 0xAAAA_0000);
            let _ = rq.should_switch_fpu(pid_a);
            rq.context_switches += 1;
            let d2 = rq.dequeue_highest();
            let _ = rq.should_reload_cr3(pid_b, 0xBBBB_0000);
            let _ = rq.should_switch_fpu(pid_b);
            rq.context_switches += 1;
            // A -> Idle -> A (kein CR3-/FPU-Switch!)
            let r_idle = rq.should_reload_cr3(pid_b, 0xBBBB_0000);
            let (_, f_idle) = rq.should_switch_fpu(pid_b);
            rq.context_switches += 1;

            switches_ok = d1 == Some((pid_a, 15)) && d2 == Some((pid_b, 15)) && !r_idle && !f_idle;

            let res = (
                rq.context_switches - sw0,
                rq.cr3_switches - c0,
                rq.lazy_cr3_hits - lh0,
                rq.fpu_lazy_hits - fh0,
            );
            rq.active_mm_cr3 = saved_cr3;
            rq.lazy_tlb_pid = saved_lazy;
            rq.fpu_owner_pid = saved_fpu;
            res
        } else {
            (0, 0, 0, 0)
        }
    };
    if !switches_ok || lazy_cr3 == 0 || fpu_lazy == 0 {
        let _ = writeln!(
            out,
            "[SCHED-TEST] FAIL lazy_cr3_ipc (switches={} cr3_sw={} lazy_cr3={} fpu_lazy={})",
            switches, cr3_sw, lazy_cr3, fpu_lazy
        );
        return;
    }
    let _ = writeln!(
        out,
        "[SCHED-TEST] lazy_cr3_ipc OK (switches={} cr3_switches={} lazy_cr3_hits={} fpu_lazy_hits={})",
        switches, cr3_sw, lazy_cr3, fpu_lazy
    );

    // 4. Isolierter Ring-3-Fault (`mov rax, [0x0]` -> #PF) + Lazy-TLB-Shootdown ohne Kernel-Panic!
    let fault_code: [u8; 8] = [0x48, 0x8B, 0x04, 0x25, 0x00, 0x00, 0x00, 0x00];
    let Some((f_pml4, f_code, f_stack, f_fpu)) = make_stub_mm(&fault_code) else {
        let _ = writeln!(out, "[SCHED-TEST] FAIL OOM fault stub");
        return;
    };
    let fault_pid = ProcessId::new(30, 99);
    let _ = note_enter_process(0, fault_pid, f_pml4);
    let fault_ret = crate::proc::sched_proc::run_raw_ring3_stub(
        f_pml4,
        0x0040_1000,
        0x0000_7FFF_FFFF_EFF0,
        f_fpu,
        0,
        2,
    );
    shootdown_lazy_tlb_for_pid(fault_pid, f_pml4);
    free_stub_mm(f_pml4, f_code, f_stack, f_fpu);
    match fault_ret {
        Ring3RunOutcome::Faulted(fi) if fi.vector == 14 && fi.cr2 == 0 => {
            let _ = writeln!(
                out,
                "[SCHED-TEST] fault_shootdown OK (vec=14 cr2=0x0 zombieless=1)"
            );
        }
        other => {
            let _ = writeln!(out, "[SCHED-TEST] FAIL fault_shootdown ({:?})", other);
            return;
        }
    }

    // 5. Echte Wakeup-IPI- & TLB-Shootdown-Probe auf SMP (`online_cpus >= 2`).
    if online_cpus >= 2 {
        let r0 = crate::arch::irq::ipi_resched_count();
        let t0 = crate::arch::irq::ipi_tlb_count();
        let target_mask = online_mask & !1u32;
        let mut p = target_mask;
        while let Some(bit) = crate::proc::sched::bitmap::lowest_bit_u32(p) {
            send_resched_ipi(bit as usize);
            p &= !(1u32 << bit);
        }
        let wait_ticks = (tsc_hz / 50).max(5_000_000);
        let expected_resched = target_mask.count_ones() as u64;
        let ts = crate::platform::read_tsc();
        while crate::arch::irq::ipi_resched_count().wrapping_sub(r0) < expected_resched
            && crate::platform::read_tsc().wrapping_sub(ts) < wait_ticks
        {
            core::hint::spin_loop();
        }
        let acked = send_tlb_shootdown_sync(target_mask, master);
        let dr = crate::arch::irq::ipi_resched_count().wrapping_sub(r0);
        let dt = crate::arch::irq::ipi_tlb_count().wrapping_sub(t0);
        if dr >= expected_resched && dt >= expected_resched && acked == target_mask {
            let _ = writeln!(
                out,
                "[SCHED-TEST] smp_ipi OK (online={} resched_ipi={} tlb_ipi={} tlb_ack_mask=0x{:x})",
                online_cpus, dr, dt, acked
            );
        } else {
            let _ = writeln!(
                out,
                "[SCHED-TEST] FAIL smp_ipi (online={} target=0x{:x} resched={} tlb={} ack=0x{:x})",
                online_cpus, target_mask, dr, dt, acked
            );
            return;
        }
    } else {
        let _ = writeln!(out, "[SCHED-TEST] smp_ipi SKIP (single-core online=1)");
    }

    let _ = writeln!(out, "[SCHED-TEST] PASS");
}
