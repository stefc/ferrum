//! Zero-Syscall `ClockPage` (`#[repr(C, align(4096))]`, `Seqlock` + `lfence; rdtsc`).
//!
//! Wird einmalig als physische 4-KiB-Seite alloziert und Ring-3-Prozessen mit
//! `ReadOnlyKernelPage(ClockPage)` strikt als `PTE_USER | PTE_NX` (Read-Only)
//! eingeblendet. Im `1-Hz`-RTC-Tick aktualisiert der Kernel `tsc_base`,
//! `monotonic_base_ns` und `wall_offset_ns` kollisionsfrei per `Seqlock`.
//!
//! **Hardware-Invariante (`A1181` Core 2 Duo):** Der Userspace nutzt **`lfence; rdtsc`**
//! statt `rdtscp` und skaliert in `u128` (`overflow-checks = true`-sicher).

use core::sync::atomic::{fence, AtomicU64, Ordering};

use ferrum_hal::clock::UtcDateTime;

/// Physische 4-KiB-Seite für Zero-Syscall-Zeitabfragen im Userspace (`docs/spec/PROCESS_IPC_SPEC.md` §5.4).
#[repr(C, align(4096))]
pub struct ClockPage {
    /// Gerade = konsistent lesbar, Ungerade = Kernel aktualisiert gerade (`Seqlock`).
    pub seq: AtomicU64,
    /// `RDTSC`-Wert am Kalibrierungs-/Update-Zeitpunkt.
    pub tsc_base: u64,
    /// Monotone Nanosekunden seit Systemstart am Zeitpunkt `tsc_base`.
    pub monotonic_base_ns: u64,
    /// Offset von `monotonic_ns` zur Unix-Epoch (UTC, in Nanosekunden).
    pub wall_offset_ns: i64,
    /// Fixed-Point-Multiplikator für `((delta_tsc as u128 * tsc_mult) >> tsc_shift)`.
    pub tsc_mult: u32,
    /// Bit-Shift (`0..=32`) für die Nanosekunden-Skalierung.
    pub tsc_shift: u32,
    /// Kalibrierte `TSC`-Frequenz in Hertz (Diagnose/Fallback).
    pub tsc_hz: u64,
    /// Explizites End-Padding auf exakt `4096` Bytes.
    pub _reserved: [u8; 4096 - 48],
}

const _: () = {
    assert!(core::mem::size_of::<ClockPage>() == 4096);
    assert!(core::mem::align_of::<ClockPage>() == 4096);
    assert!(core::mem::offset_of!(ClockPage, seq) == 0);
    assert!(core::mem::offset_of!(ClockPage, tsc_base) == 8);
    assert!(core::mem::offset_of!(ClockPage, monotonic_base_ns) == 16);
    assert!(core::mem::offset_of!(ClockPage, wall_offset_ns) == 24);
    assert!(core::mem::offset_of!(ClockPage, tsc_mult) == 32);
    assert!(core::mem::offset_of!(ClockPage, tsc_shift) == 36);
    assert!(core::mem::offset_of!(ClockPage, tsc_hz) == 40);
};

/// Berechnet optimale `(tsc_mult, tsc_shift)` für `ns = (delta_tsc * mult) >> shift`
/// ohne Überlauf und mit Sub-Nanosekunden-Auflösung über den Bereich `100 MHz .. 10 GHz`.
pub const fn compute_tsc_mult_shift(tsc_hz: u64) -> (u32, u32) {
    if tsc_hz == 0 {
        return (1, 0);
    }
    let hz = tsc_hz as u128;
    let mut shift = 32u32;
    loop {
        let num = (1_000_000_000u128 << shift) + (hz / 2);
        let mult = num / hz;
        if mult <= (u32::MAX as u128) && mult > 0 {
            return (mult as u32, shift);
        }
        if shift == 0 {
            return (1, 0);
        }
        shift -= 1;
    }
}

/// Überlaufsichere `u128`-Skalierung eines `RDTSC`-Deltas in Nanosekunden (`overflow-checks = true`!).
#[inline]
pub const fn scale_tsc_delta_ns(delta_tsc: u64, tsc_mult: u32, tsc_shift: u32) -> u64 {
    let shift = if tsc_shift > 63 { 63 } else { tsc_shift };
    let prod = (delta_tsc as u128) * (tsc_mult as u128);
    (prod >> shift) as u64
}

/// Konvertiert ein gregorianisches UTC-Datum in Unix-Epoch-Sekunden seit `1970-01-01T00:00:00Z`
/// (Howard Hinnants exakter `O(1)`-Algorithmus).
pub const fn utc_datetime_to_unix_secs(dt: UtcDateTime) -> i64 {
    let y = (dt.year as i64) - if dt.month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = dt.month as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + (dt.day as i64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + (dt.hour as i64) * 3_600 + (dt.minute as i64) * 60 + (dt.second as i64)
}

impl ClockPage {
    /// Initialisiert eine `ClockPage` direkt an `ptr` (ohne `4-KiB`-Stack-Temporary!).
    ///
    /// # Safety
    /// `ptr` muss auf eine exklusive, 4-KiB-aligned, beschreibbare Seite zeigen.
    pub unsafe fn init_at(ptr: *mut Self, boot_tsc: u64, tsc_hz: u64, rtc_utc: UtcDateTime) {
        unsafe {
            core::ptr::write_bytes(ptr as *mut u8, 0, 4096);
            let page = &mut *ptr;
            let (mult, shift) = compute_tsc_mult_shift(tsc_hz);
            let wall_ns = utc_datetime_to_unix_secs(rtc_utc).saturating_mul(1_000_000_000);
            page.seq = AtomicU64::new(0);
            page.tsc_base = boot_tsc;
            page.monotonic_base_ns = 0;
            page.wall_offset_ns = wall_ns;
            page.tsc_mult = mult;
            page.tsc_shift = shift;
            page.tsc_hz = tsc_hz;
            fence(Ordering::Release);
            page.seq.store(2, Ordering::Release);
        }
    }

    /// Aktualisiert die `ClockPage` kollisionsfrei per `Seqlock` (aufgerufen im `1-Hz`-RTC-Tick).
    pub fn update_seqlock(&mut self, now_tsc: u64, boot_start_tsc: u64, rtc_utc: UtcDateTime) {
        let cur_seq = self.seq.load(Ordering::Relaxed);
        let odd_seq = (cur_seq | 1).wrapping_add(if (cur_seq & 1) == 1 { 2 } else { 0 });
        self.seq.store(odd_seq, Ordering::Release);
        fence(Ordering::Release);

        let delta_boot = now_tsc.wrapping_sub(boot_start_tsc);
        let mono_ns = scale_tsc_delta_ns(delta_boot, self.tsc_mult, self.tsc_shift);
        let wall_ns = utc_datetime_to_unix_secs(rtc_utc).saturating_mul(1_000_000_000);
        self.tsc_base = now_tsc;
        self.monotonic_base_ns = mono_ns;
        self.wall_offset_ns = wall_ns.saturating_sub(mono_ns as i64);

        fence(Ordering::Release);
        self.seq.store(odd_seq.wrapping_add(1), Ordering::Release);
    }

    /// Liest `(monotonic_ns, wall_unix_ns)` konsistent über den `Seqlock` für `now_tsc`.
    pub fn read_consistent(&self, now_tsc: u64) -> (u64, i64) {
        loop {
            let s1 = self.seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                core::hint::spin_loop();
                continue;
            }
            let tsc_base = unsafe { core::ptr::read_volatile(&self.tsc_base) };
            let mono_base = unsafe { core::ptr::read_volatile(&self.monotonic_base_ns) };
            let wall_off = unsafe { core::ptr::read_volatile(&self.wall_offset_ns) };
            let mult = unsafe { core::ptr::read_volatile(&self.tsc_mult) };
            let shift = unsafe { core::ptr::read_volatile(&self.tsc_shift) };
            fence(Ordering::Acquire);
            let s2 = self.seq.load(Ordering::Acquire);
            if s1 == s2 {
                let delta = now_tsc.wrapping_sub(tsc_base);
                let mono_ns = mono_base.saturating_add(scale_tsc_delta_ns(delta, mult, shift));
                let wall_ns = (mono_ns as i64).saturating_add(wall_off);
                return (mono_ns, wall_ns);
            }
        }
    }
}

static CLOCK_PAGE_PHYS: AtomicU64 = AtomicU64::new(0);
static CLOCK_BOOT_TSC: AtomicU64 = AtomicU64::new(0);

/// Alloziert und initialisiert die globale physische `ClockPage` (einmalig beim Boot).
pub fn init_global(boot_start_tsc: u64, tsc_hz: u64, rtc_utc: UtcDateTime) -> u64 {
    if CLOCK_PAGE_PHYS.load(Ordering::Acquire) != 0 {
        return CLOCK_PAGE_PHYS.load(Ordering::Acquire);
    }
    let Some(phys) = crate::mm::alloc_pages(1) else {
        return 0;
    };
    let virt = crate::mm::phys_to_virt(phys) as *mut ClockPage;
    unsafe {
        ClockPage::init_at(virt, boot_start_tsc, tsc_hz, rtc_utc);
    }
    CLOCK_BOOT_TSC.store(boot_start_tsc, Ordering::Release);
    CLOCK_PAGE_PHYS.store(phys, Ordering::Release);
    phys
}

/// Liefert die physische 4-KiB-Adresse der globalen `ClockPage` (`0`, falls uninitialisiert).
#[inline]
pub fn global_phys() -> u64 {
    CLOCK_PAGE_PHYS.load(Ordering::Acquire)
}

/// Aktualisiert die globale `ClockPage` im `1-Hz`-RTC-Tick.
pub fn update_global_1hz(now_tsc: u64, rtc_utc: UtcDateTime) {
    let phys = CLOCK_PAGE_PHYS.load(Ordering::Acquire);
    if phys == 0 {
        return;
    }
    let boot_tsc = CLOCK_BOOT_TSC.load(Ordering::Acquire);
    let page = unsafe { &mut *(crate::mm::phys_to_virt(phys) as *mut ClockPage) };
    page.update_seqlock(now_tsc, boot_tsc, rtc_utc);
}

/// Liest die globale `ClockPage` im Kernel (z. B. für `ipcbench`).
pub fn read_global_now(now_tsc: u64) -> Option<(u64, i64)> {
    let phys = CLOCK_PAGE_PHYS.load(Ordering::Acquire);
    if phys == 0 {
        return None;
    }
    let page = unsafe { &*(crate::mm::phys_to_virt(phys) as *const ClockPage) };
    Some(page.read_consistent(now_tsc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::alloc::{alloc_zeroed, dealloc, Layout};

    #[test]
    fn seqlock_tsc_scaling_is_monotonic_and_overflow_safe() {
        let dt = UtcDateTime {
            year: 2026,
            month: 12,
            day: 28,
            weekday: 1,
            hour: 12,
            minute: 30,
            second: 45,
        };
        let unix_s = utc_datetime_to_unix_secs(dt);
        // 2026-12-28T12:30:45Z = 1_798_461_045
        assert_eq!(unix_s, 1_798_461_045);

        let layout = Layout::new::<ClockPage>();
        let raw = unsafe { alloc_zeroed(layout) as *mut ClockPage };
        assert!(!raw.is_null());

        for &hz in &[2_000_000_000u64, 2_500_000_000, 3_500_000_000] {
            let boot_tsc = 1_000_000_000u64;
            unsafe { ClockPage::init_at(raw, boot_tsc, hz, dt) };
            let page = unsafe { &mut *raw };

            // Über 10 Stunden hinweg streng monoton und ohne Overflow bei overflow-checks = true!
            let mut prev_mono = 0u64;
            for hours in 1u64..=10 {
                let delta = hz * hours * 3_600;
                let (mono_ns, wall_ns) = page.read_consistent(boot_tsc.wrapping_add(delta));
                assert!(mono_ns > prev_mono);
                let expected_ns = hours * 3_600 * 1_000_000_000;
                let err_ns = mono_ns.abs_diff(expected_ns);
                assert!(
                    err_ns < 50_000, // < 50 µs Drift über 10 Stunden (< 1.4 ppb)!
                    "hz={} hours={} err_ns={}",
                    hz,
                    hours,
                    err_ns
                );
                assert_eq!(wall_ns, unix_s * 1_000_000_000 + mono_ns as i64);
                prev_mono = mono_ns;
            }

            // 1-Hz Seqlock-Update erhöht seq gerade und hält Zeit konsistent.
            let s_before = page.seq.load(Ordering::Relaxed);
            page.update_seqlock(boot_tsc + hz, boot_tsc, dt);
            let s_after = page.seq.load(Ordering::Relaxed);
            assert_eq!(s_after & 1, 0);
            assert!(s_after > s_before);
            let (m1, _) = page.read_consistent(boot_tsc + hz + hz / 2);
            assert!(m1.abs_diff(1_500_000_000) < 10_000);
        }

        unsafe { dealloc(raw as *mut u8, layout) };
    }
}
