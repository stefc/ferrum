//! Schlankes `#![no_std]`-Userspace-SDK für FerrumOS Ring-3-Programme (`A1181`..`A1502`).
//!
//! - `syscall`: `x86_64`-`SYSCALL`-Wrapper (`syscall0..syscall6`), `LeaseDesc`, Capability-Slots
//! - `clock`: Zero-Syscall-`ClockPageReader` (`Seqlock` + `lfence; rdtsc`, `0` `rdtscp`!)
//! - `io`: Stack-basierter `BufWriter<N>` für `TtyWriteOnly`-Leases ohne Heap

#![cfg_attr(not(test), no_std)]

pub mod clock;
pub mod io;
pub mod syscall;
