//! HPET-Initialisierung & dreistufige Kalibrierung des Local-APIC-Timers (`1000 Hz`).
//!
//! Kalibrier-Priorität für das `10-ms`-Referenzfenster:
//! 1. **HPET** (`MAIN_CNT`, hochpräziser MMIO-Zähler)
//! 2. **ACPI PM-Timer** (`3.579.545 Hz` I/O-Port, 24-/32-Bit)
//! 3. **`RDTSC`-Fallback** (vom Bootloader kalibrierte `tsc_hz`)

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use core::sync::atomic::Ordering;
use core::sync::atomic::{AtomicBool, AtomicU64};

use crate::arch::acpi::AcpiInfo;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::arch::apic;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::arch::cpu_caps;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::arch::irq::VEC_APIC_TIMER;
use crate::mm::sync::IrqSpinLock;

/// `1`, sobald `IA32_TSC_DEADLINE` als aktiver Preemption-Timer läuft (gelesen vom Zero-SIMD-ISR `0x30`).
#[no_mangle]
pub static TSC_DEADLINE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Kalibrierte TSC-Ticks pro `1 ms` (gelesen vom Zero-SIMD-ISR `0x30` zum Re-Arm).
#[no_mangle]
pub static TSC_TICKS_PER_MS: AtomicU64 = AtomicU64::new(0);

/// Ziel-Interrupt-Frequenz des Local-APIC-Timers (`1000 Hz` = `1 ms` Tick).
pub const TARGET_TIMER_HZ: u32 = 1000;
/// `DIV_CONF = 0x03` → Timer-Takt = `Bus-Takt / 16`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_TIMER_DIV_16: u32 = 0x03;

/// HPET-Register-Offsets.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const HPET_REG_GCAP_ID: usize = 0x000;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const HPET_REG_GEN_CONF: usize = 0x010;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const HPET_REG_MAIN_CNT: usize = 0x0F0;

/// Feste Frequenz des ACPI-PM-Timers (`3.579545 MHz`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const ACPI_PM_TMR_HZ: u64 = 3_579_545;

/// Verwendete Kalibrierquelle für den `1000-Hz`-Local-APIC-Timer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimerCalibrationSource {
    Hpet,
    AcpiPmTimer,
    TscFallback,
    #[default]
    None,
}

impl TimerCalibrationSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hpet => "HPET",
            Self::AcpiPmTimer => "PM_TMR",
            Self::TscFallback => "TSC",
            Self::None => "NONE",
        }
    }
}

/// Ergebnisse der HPET-/APIC-Timer-Initialisierung.
#[derive(Clone, Copy, Debug, Default)]
pub struct TimerInfo {
    pub source: TimerCalibrationSource,
    pub hpet_present: bool,
    pub hpet_freq_hz: u64,
    pub hpet_period_fs: u32,
    pub lapic_bus_hz: u64,
    pub lapic_ticks_per_ms: u32,
    pub target_hz: u32,
    pub tsc_deadline_active: bool,
    pub tsc_ticks_per_ms: u64,
}

static TIMER_INFO: IrqSpinLock<TimerInfo> = IrqSpinLock::new(TimerInfo {
    source: TimerCalibrationSource::None,
    hpet_present: false,
    hpet_freq_hz: 0,
    hpet_period_fs: 0,
    lapic_bus_hz: 0,
    lapic_ticks_per_ms: 0,
    target_hz: TARGET_TIMER_HZ,
    tsc_deadline_active: false,
    tsc_ticks_per_ms: 0,
});

/// Prüft rein funktional, ob der optionale `IA32_TSC_DEADLINE`-Fastpath sicher aktiviert werden darf.
#[inline]
pub const fn can_use_tsc_deadline(
    has_tsc_deadline: bool,
    has_invariant_tsc: bool,
    tsc_hz: u64,
) -> bool {
    has_tsc_deadline && has_invariant_tsc && tsc_hz >= 1_000_000
}

/// Gibt die zuletzt durch [`init_and_start`] ermittelte [`TimerInfo`] zurück.
pub fn info() -> TimerInfo {
    *TIMER_INFO.lock()
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn hpet_read64(base: u64, offset: usize) -> u64 {
    unsafe { core::ptr::read_volatile((base as usize + offset) as *const u64) }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn hpet_write64(base: u64, offset: usize, val: u64) {
    unsafe { core::ptr::write_volatile((base as usize + offset) as *mut u64, val) };
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn inl(port: u16) -> u32 {
    let val: u32;
    unsafe {
        core::arch::asm!(
            "in eax, dx",
            in("dx") port,
            out("eax") val,
            options(nomem, nostack, preserves_flags)
        );
    }
    val
}

/// Initialisiert HPET (falls vorhanden), kalibriert den Local-APIC-Timer über
/// ein `10-ms`-Fenster (`HPET` → `ACPI PM-Timer` → `RDTSC`) und startet ihn
/// im periodischen `1000-Hz`-Modus auf Vektor [`VEC_APIC_TIMER`] (`0x30`).
///
/// # Safety
/// Erfordert ein aktives xAPIC-MMIO-Mapping ([`apic::init_lapic_and_ioapic`])
/// sowie einen registrierten IDT-Handler für [`VEC_APIC_TIMER`].
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_and_start(acpi: &AcpiInfo, tsc_hz: u64) -> TimerInfo {
    let mut info = TimerInfo {
        target_hz: TARGET_TIMER_HZ,
        ..TimerInfo::default()
    };

    // 1. Optional HPET als UC-MMIO abbilden und freilaufenden Hauptzähler starten.
    let mut hpet_base = 0u64;
    if acpi.hpet.present
        && acpi.hpet.mmio_phys != 0
        && crate::mm::map_mmio_uc(acpi.hpet.mmio_phys, 4096)
    {
        let base = crate::mm::phys_to_virt(acpi.hpet.mmio_phys) as u64;
        let gcap = unsafe { hpet_read64(base, HPET_REG_GCAP_ID) };
        let period_fs = (gcap >> 32) as u32;
        if (1_000..=100_000_000).contains(&period_fs) {
            let freq_hz = 1_000_000_000_000_000u64 / (period_fs as u64);
            unsafe {
                // Legacy-Replacement-Routing (Bit 1) aus, Main-Counter (Bit 0) an.
                let mut conf = hpet_read64(base, HPET_REG_GEN_CONF);
                conf &= !(1u64 << 1);
                conf |= 1u64;
                hpet_write64(base, HPET_REG_GEN_CONF, conf);
            }
            hpet_base = base;
            info.hpet_present = true;
            info.hpet_period_fs = period_fs;
            info.hpet_freq_hz = freq_hz;
        }
    }

    // 2. Local-APIC-Timer im maskierten One-Shot-Modus starten & exakt 10 ms messen.
    unsafe { apic::timer_setup_oneshot_max(LAPIC_TIMER_DIV_16) };

    let calibrated = if hpet_base != 0 && info.hpet_freq_hz > 0 {
        let target_delta = (info.hpet_freq_hz / 100).max(1);
        let start = unsafe { hpet_read64(hpet_base, HPET_REG_MAIN_CNT) };
        while unsafe { hpet_read64(hpet_base, HPET_REG_MAIN_CNT) }.wrapping_sub(start)
            < target_delta
        {
            core::hint::spin_loop();
        }
        info.source = TimerCalibrationSource::Hpet;
        true
    } else if acpi.fadt.pm_tmr_port != 0 && acpi.fadt.pm_tmr_port <= u16::MAX as u32 {
        let port = acpi.fadt.pm_tmr_port as u16;
        let mask = if acpi.fadt.pm_tmr_32bit {
            0xFFFF_FFFFu32
        } else {
            0x00FF_FFFFu32
        };
        let target_delta = (ACPI_PM_TMR_HZ / 100) as u32; // 35.795 Ticks = 10 ms
        let start = unsafe { inl(port) } & mask;
        loop {
            let now = unsafe { inl(port) } & mask;
            if now.wrapping_sub(start) & mask >= target_delta {
                break;
            }
            core::hint::spin_loop();
        }
        info.source = TimerCalibrationSource::AcpiPmTimer;
        true
    } else if tsc_hz > 0 {
        let target_delta = (tsc_hz / 100).max(1);
        let start = unsafe { core::arch::x86_64::_rdtsc() };
        while unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(start) < target_delta {
            core::hint::spin_loop();
        }
        info.source = TimerCalibrationSource::TscFallback;
        true
    } else {
        false
    };

    let elapsed = u32::MAX.saturating_sub(apic::timer_current_count());
    let caps = cpu_caps::caps();
    if can_use_tsc_deadline(caps.has_tsc_deadline, caps.has_invariant_tsc, tsc_hz) {
        let tsc_per_ms = (tsc_hz / (TARGET_TIMER_HZ as u64)).max(1_000);
        TSC_TICKS_PER_MS.store(tsc_per_ms, Ordering::Release);
        TSC_DEADLINE_ACTIVE.store(true, Ordering::Release);
        info.tsc_deadline_active = true;
        info.tsc_ticks_per_ms = tsc_per_ms;
        if calibrated && elapsed > 0 {
            let ticks_per_ms = (elapsed / 10).max(64);
            info.lapic_ticks_per_ms = ticks_per_ms;
            info.lapic_bus_hz = (ticks_per_ms as u64) * 16 * (TARGET_TIMER_HZ as u64);
        }
        let now = unsafe { core::arch::x86_64::_rdtsc() };
        unsafe { apic::timer_start_tsc_deadline(VEC_APIC_TIMER, now.wrapping_add(tsc_per_ms)) };
    } else if calibrated && elapsed > 0 {
        TSC_DEADLINE_ACTIVE.store(false, Ordering::Release);
        TSC_TICKS_PER_MS.store(0, Ordering::Release);
        let ticks_per_ms = (elapsed / 10).max(64);
        info.lapic_ticks_per_ms = ticks_per_ms;
        info.lapic_bus_hz = (ticks_per_ms as u64) * 16 * (TARGET_TIMER_HZ as u64);
        unsafe { apic::timer_start_periodic(VEC_APIC_TIMER, LAPIC_TIMER_DIV_16, ticks_per_ms) };
    }

    *TIMER_INFO.lock() = info;
    info
}

/// Host-No-op-Stub für [`init_and_start`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init_and_start(_acpi: &AcpiInfo, _tsc_hz: u64) -> TimerInfo {
    let info = TimerInfo {
        target_hz: TARGET_TIMER_HZ,
        ..TimerInfo::default()
    };
    *TIMER_INFO.lock() = info;
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsc_deadline_requires_feature_invariant_tsc_and_valid_hz() {
        assert!(!can_use_tsc_deadline(false, true, 2_500_000_000));
        assert!(!can_use_tsc_deadline(true, false, 2_500_000_000));
        assert!(!can_use_tsc_deadline(true, true, 0));
        assert!(!can_use_tsc_deadline(true, true, 500_000));
        assert!(can_use_tsc_deadline(true, true, 2_500_000_000));
    }
}
