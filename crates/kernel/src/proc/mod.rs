//! Ring-3-Prozessmodell, `VerifiedElf`-Cache, Capabilities, `Parked`-Pool & Preemption (M11).

pub mod elf_cache;
pub mod fpu;
pub mod handle;
pub mod parked;
pub mod reap;
pub mod sched;
pub mod sched_proc;
pub mod spawn;
pub mod supervisor;
pub mod table;

/// Initialisiert das Ring-3-Prozess-Subsystem (Syscall-Dispatcher, User-Fault-Isolation & O(1)-Scheduler).
pub fn init() {
    sched_proc::init_runtime_hooks();
    sched::init();
}
