//! Pro-Kern-`O(1)`-Bitmap-Scheduler (`[PERF-06]`) mit `BSR`/`BSF`-Runqueues,
//! 8-stufiger SMT-kapazitätsskalierter MLFQ, 2-Stufen-SMT-Idle-Maske und Lazy-`CR3`/FPU-Tracking.

pub mod bitmap;
pub mod context;
pub mod mlfq;
pub mod smt_mask;

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::arch::topology::TopologyInfo;
use crate::proc::handle::ProcessId;

#[allow(unused_imports)]
pub use bitmap::{highest_bit_u32, lowest_bit_u32, PerCpuRunQueue, PrioRing, MAX_CPUS, NUM_PRIOS};
#[allow(unused_imports)]
pub use smt_mask::SmtIdleState;

/// Callback für Lazy-TLB-Shootdowns beim Freigeben einer User-`PML4`.
type MmTeardownHookFn = fn(ProcessId, u64);

static MM_TEARDOWN_HOOK: AtomicUsize = AtomicUsize::new(0);

/// Initialisiert Dispatcher, `FPU_SAVE_MODE_CODE`, `0x30`-Preemption-Handler & Lazy-TLB-Hook.
pub fn init() {
    context::init_dispatcher();
}

/// Übernimmt die erkannte `CPUID.0BH`-/`01H`-/`04H`-Topologie in die SMT-Idle-Maske.
#[allow(dead_code)]
pub fn configure_topology(topo: &TopologyInfo) {
    context::configure_topology(topo);
}

/// Markiert einen logischen Thread als online.
#[allow(dead_code)]
pub fn mark_cpu_online(cpu_idx: usize) {
    context::mark_cpu_online(cpu_idx);
}

/// Registriert den Lazy-TLB-Shootdown-Hook für `ProcessTable::teardown_slot`.
pub fn register_mm_teardown_hook(hook: MmTeardownHookFn) {
    MM_TEARDOWN_HOOK.store(hook as usize, Ordering::SeqCst);
}

/// Benachrichtigt den aktiven Scheduler vor der Freigabe der Seitentabellen eines Prozesses.
#[inline]
pub fn on_process_mm_teardown(dead_pid: ProcessId, pml4_phys: u64) {
    let ptr = MM_TEARDOWN_HOOK.load(Ordering::Acquire);
    if ptr != 0 {
        // SAFETY: `register_mm_teardown_hook` speichert nur gültige `MmTeardownHookFn`-Zeiger.
        let hook: MmTeardownHookFn = unsafe { core::mem::transmute(ptr) };
        hook(dead_pid, pml4_phys);
    }
}
