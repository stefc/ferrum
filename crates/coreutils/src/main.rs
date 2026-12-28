//! Multi-Entry-Ring-3-Binary `coreutils.elf` für FerrumOS (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Applets (`NOTE_TYPE_APPLETS1`):
//! - `0 = "mem"` (`applet_mem`): liest `HeapStatsReadOnly` per `32-B`-Register-RPC und schreibt
//!   per `LEASE_READ` an `TtyWriteOnly` → `sys_exit(0)` (`Parked`-Pool).
//! - `1 = "date"` (`applet_date`): mappt `ClockPage` (`USER | RO | NX`), berechnet UTC-Zeit +
//!   Uptime via `Seqlock` + `lfence; rdtsc` ohne Zeit-Syscall → `LEASE_READ` → `sys_exit(0)`.
//! - `2 = "faulttest"` (`applet_faulttest`): provoziert gezielt ein Ring-3-`#PF` (`0x0`) zum
//!   Nachweis der Ring-3-Fault-Isolation ohne Kernel-Auswirkung.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::clock::{unix_secs_to_ymd_hms, ClockPageReader};
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_reg, sys_exit, CAP_CLOCK_PAGE, CAP_MEM_RO, CAP_TTY_OUT, OP_QUERY_HEAP_STATS,
};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

/// Kleines beschreibbares Datenfeld zum Nachweis sauberer `.data`-Kopie & `Parked`-Resets.
static mut RUN_COUNTER: u64 = 1;

/// Hält alle Multi-Entry-Applet-Einstiegspunkte trotz Release-LTO / `--gc-sections` im Binary.
#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 3] = [applet_mem, applet_date, applet_faulttest];

/// Standard-Einstiegspunkt (`e_entry`), delegiert an Applet `0` (`mem`).
#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_mem()
}

/// Applet `0 = "mem"`: 32-B-Register-RPC gegen `HeapStatsReadOnly` + `LEASE_READ` an `TtyWriteOnly`.
#[no_mangle]
pub extern "C" fn applet_mem() -> ! {
    // `.data`-Isolation testen: bei jedem Spawn/Rebirth muss RUN_COUNTER wieder `1` sein!
    let seq = unsafe {
        let cur = core::ptr::read_volatile(core::ptr::addr_of!(RUN_COUNTER));
        core::ptr::write_volatile(core::ptr::addr_of_mut!(RUN_COUNTER), cur.wrapping_add(1));
        cur
    };

    let rep = sys_call_reg(CAP_MEM_RO, OP_QUERY_HEAP_STATS, [0; 5]);
    let mut out = BufWriter::<256>::new();
    if rep.status == 0 {
        let free_pg = rep.words[0];
        let total_pg = rep.words[1];
        let slub_bytes = rep.words[2];
        let stack_peak = rep.words[3];
        let free_mib = (free_pg * 4) / 1024;
        let total_mib = (total_pg * 4) / 1024;
        let slub_kib = slub_bytes / 1024;
        let _ = writeln!(
            out,
            "[RING3 mem] free={}/{} pg ({}/{} MiB) slub={} KiB kstack={} B data_seq={}",
            free_pg, total_pg, free_mib, total_mib, slub_kib, stack_peak, seq
        );
    } else {
        let _ = writeln!(out, "[RING3 mem] HeapStatsReadOnly err={}", rep.status);
    }
    let _ = out.flush(CAP_TTY_OUT);
    sys_exit(if rep.status == 0 { 0 } else { 1 })
}

/// Applet `1 = "date"`: Zero-Syscall-`ClockPage` (`lfence; rdtsc` + `Seqlock`) + `LEASE_READ`.
#[no_mangle]
pub extern "C" fn applet_date() -> ! {
    let mut out = BufWriter::<256>::new();
    if let Some(clk) = ClockPageReader::map_from_handle(CAP_CLOCK_PAGE) {
        let (mono_ns, wall_ns) = clk.read_now();
        let unix_secs = wall_ns / 1_000_000_000;
        let (y, m, d, hh, mm, ss) = unix_secs_to_ymd_hms(unix_secs);
        let up_ms = mono_ns / 1_000_000;
        let _ = writeln!(
            out,
            "[RING3 date] {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC (uptime={}ms, zero-syscall ClockPage)",
            y, m, d, hh, mm, ss, up_ms
        );
        let _ = out.flush(CAP_TTY_OUT);
        sys_exit(0)
    } else {
        let _ = writeln!(out, "[RING3 date] failed to map ClockPage");
        let _ = out.flush(CAP_TTY_OUT);
        sys_exit(2)
    }
}

/// Applet `2 = "faulttest"`: provoziert gezielt ein Ring-3-`#PF` (`CR2 = 0x0`) ohne Kernel-Auswirkung.
#[no_mangle]
pub extern "C" fn applet_faulttest() -> ! {
    let mut out = BufWriter::<256>::new();
    let _ = writeln!(
        out,
        "[RING3 faulttest] provoking intentional Ring-3 #PF at 0x0..."
    );
    let _ = out.flush(CAP_TTY_OUT);
    let v: u64;
    unsafe {
        // Expliziter Null-Memory-Read per ASM (verhindert, dass LLVM `read_volatile(null)` zu `ud2` optimiert!).
        core::arch::asm!(
            "xor rax, rax",
            "mov rax, qword ptr [rax]",
            out("rax") v,
        );
    }
    sys_exit(v as i64)
}
