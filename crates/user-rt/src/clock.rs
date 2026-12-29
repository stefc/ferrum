//! Zero-Syscall-`ClockPageReader` mit `Seqlock` und `lfence; rdtsc` (`A1181`-kompatibel!).
//!
//! Verwendet bewusst **`lfence; rdtsc`** (kein `rdtscp`!) und `u128`-Skalierung
//! (`overflow-checks = true`-sicher).

use core::sync::atomic::{fence, AtomicU64, Ordering};

use crate::syscall::sys_mem_map;

/// ABI-identische Read-Only-Kernel-Page (`4096 B`, siehe `crates/kernel/src/ipc/clock_page.rs`).
#[repr(C, align(4096))]
pub struct ClockPage {
    pub seq: AtomicU64,
    pub tsc_base: u64,
    pub monotonic_base_ns: u64,
    pub wall_offset_ns: i64,
    pub tsc_mult: u32,
    pub tsc_shift: u32,
    pub tsc_hz: u64,
    pub _reserved: [u8; 4096 - 48],
}

/// Liest `RDTSC` seriell via `lfence; rdtsc` (0 `rdtscp`, lauffähig ab Core 2 Duo `A1181`!).
#[inline(always)]
pub fn read_tsc_serialized() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        let lo: u32;
        let hi: u32;
        unsafe {
            core::arch::asm!(
                "lfence",
                "rdtsc",
                out("eax") lo,
                out("edx") hi,
                options(nomem, nostack, preserves_flags)
            );
        }
        ((hi as u64) << 32) | (lo as u64)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

/// Userspace-Reader auf eine eingeblendete `ClockPage`.
pub struct ClockPageReader {
    ptr: *const ClockPage,
}

impl ClockPageReader {
    /// Mappt ein `ReadOnlyKernelPage(ClockPage)`-Handle per `sys_mem_map` als `USER | RO | NX`.
    pub fn map_from_handle(clock_handle: u32) -> Option<Self> {
        let va = sys_mem_map(clock_handle, 0, 0);
        if va <= 0 {
            return None;
        }
        Some(Self {
            ptr: (va as usize) as *const ClockPage,
        })
    }

    /// Liest die kalibrierte TSC-Frequenz in Hertz aus der `ClockPage` (Zero-Syscall).
    #[inline]
    pub fn tsc_hz(&self) -> u64 {
        let page = unsafe { &*self.ptr };
        unsafe { core::ptr::read_volatile(&page.tsc_hz) }
    }

    /// Liest `(monotonic_ns, wall_unix_ns)` ohne jeden Syscall per `Seqlock` + `lfence; rdtsc`.
    pub fn read_now(&self) -> (u64, i64) {
        let page = unsafe { &*self.ptr };
        loop {
            let s1 = page.seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                core::hint::spin_loop();
                continue;
            }
            let tsc_base = unsafe { core::ptr::read_volatile(&page.tsc_base) };
            let mono_base = unsafe { core::ptr::read_volatile(&page.monotonic_base_ns) };
            let wall_off = unsafe { core::ptr::read_volatile(&page.wall_offset_ns) };
            let mult = unsafe { core::ptr::read_volatile(&page.tsc_mult) };
            let shift = unsafe { core::ptr::read_volatile(&page.tsc_shift) };
            let now_tsc = read_tsc_serialized();
            fence(Ordering::Acquire);
            let s2 = page.seq.load(Ordering::Acquire);
            if s1 == s2 {
                let delta = now_tsc.wrapping_sub(tsc_base);
                let shift_clamped = if shift > 63 { 63 } else { shift };
                let delta_ns = (((delta as u128) * (mult as u128)) >> shift_clamped) as u64;
                let mono_ns = mono_base.saturating_add(delta_ns);
                let wall_ns = (mono_ns as i64).saturating_add(wall_off);
                return (mono_ns, wall_ns);
            }
        }
    }
}

/// Zerlegt Unix-Epoch-Sekunden (UTC) exakt in `(year, month, day, hour, minute, second)`
/// (Howard Hinnants gregorianischer `O(1)`-Algorithmus ohne Heap/Float).
pub const fn unix_secs_to_ymd_hms(unix_secs: i64) -> (i32, u8, u8, u8, u8, u8) {
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let hour = (rem / 3_600) as u8;
    let minute = ((rem % 3_600) / 60) as u8;
    let second = (rem % 60) as u8;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = (mp + if mp < 10 { 3 } else { -9 }) as u8;
    let year = (y + if month <= 2 { 1 } else { 0 }) as i32;
    (year, month, day, hour, minute, second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_unix_conversion_roundtrip() {
        assert_eq!(unix_secs_to_ymd_hms(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(
            unix_secs_to_ymd_hms(1_798_461_045),
            (2026, 12, 28, 12, 30, 45)
        );
        // Schaltjahr 2024-02-29T23:59:59Z = 1_709_251_199
        assert_eq!(
            unix_secs_to_ymd_hms(1_709_251_199),
            (2024, 2, 29, 23, 59, 59)
        );
    }
}
