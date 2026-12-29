//! Schlankes `#![no_std]`-Userspace-SDK für FerrumOS Ring-3-Utilities (`A1181`..`A1502`).
//!
//! - `syscall`: `x86_64`-`SYSCALL`-Wrapper (`syscall0..syscall6`), `LeaseDesc`, Capability-Slots
//! - `clock`: Zero-Syscall-`ClockPageReader` (`Seqlock` + `lfence; rdtsc`, `0` `rdtscp`!)
//! - `io`: Stack-basierter Auto-Flush-`BufWriter<N>` für `TtySession`-Leases ohne Heap
//! - `discovery`: Standardisiertes `__discover`-Protokoll (`publish_and_exit`)
//! - `args`: `Parked`-kompatibler Argument-/CWD-Reader (`OP_EXEC_GET_ARGS`)

#![cfg_attr(not(test), no_std)]

pub use ferrum_uabi as uabi;
pub use ferrum_uabi::wire as uabi_wire;

#[cfg(any(feature = "alloc", test))]
pub mod alloc_rt;
pub mod args;
pub mod clock;
pub mod discovery;
pub mod hal_plat;
pub mod io;
pub mod irq_wait;
pub mod pci_proxy;
pub mod syscall;
