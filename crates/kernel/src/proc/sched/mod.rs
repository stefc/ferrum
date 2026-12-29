//! Pro-Kern-`O(1)`-Bitmap-Scheduler (`[PERF-06]`) mit `BSR`/`BSF`-Runqueues,
//! 8-stufiger SMT-kapazitätsskalierter MLFQ, 2-Stufen-SMT-Idle-Maske und Lazy-`CR3`/FPU-Tracking.

pub mod bitmap;
pub mod mlfq;
pub mod smt_mask;

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::proc::handle::ProcessId;

#[allow(unused_imports)]
pub use bitmap::{highest_bit_u32, lowest_bit_u32, PerCpuRunQueue, PrioRing, MAX_CPUS, NUM_PRIOS};
#[allow(unused_imports)]
pub use smt_mask::SmtIdleState;

/// Callback für Lazy-TLB-Shootdowns beim Freigeben einer User-`PML4` (in Stufe 3 vom Dispatcher registriert).
type MmTeardownHookFn = fn(ProcessId, u64);

static MM_TEARDOWN_HOOK: AtomicUsize = AtomicUsize::new(0);

/// Registriert den Lazy-TLB-Shootdown-Hook für `ProcessTable::teardown_slot`.
#[cfg_attr(not(test), allow(dead_code))]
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
