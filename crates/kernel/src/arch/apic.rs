//! Local APIC (`xAPIC`-MMIO und voraktiviertes `x2APIC`-MSR) sowie I/O-APIC Initialisierung & Routing.
//!
//! Stellt den statisch gedispatchten [`ApicOps`]-Layer (`eoi`, `send_ipi`) bereit:
//! - **`xAPIC`-MMIO:** `A1181` .. `A1708` im Legacy-/MMIO-Modus (`UC` über [`crate::mm::map_mmio_uc`]).
//! - **`x2APIC`-MSR:** voraktiviertes `IA32_APIC_BASE.EXTD` (MSR `0x800..0x83F`, kein MMIO-Zugriff!).
//!
//! Alle Registerzugriffe erfolgen über `read_volatile`/`write_volatile` bzw. `rdmsr`/`wrmsr`.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::acpi::{AcpiInfo, MAX_IOAPICS};
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::arch::irq::{VEC_APIC_ERROR, VEC_APIC_SPURIOUS};
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::mm::sync::IrqSpinLock;

/// MSR `IA32_APIC_BASE`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_IA32_APIC_BASE: u32 = 0x1B;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const APIC_BASE_EXTD_X2APIC: u64 = 1 << 10;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const APIC_BASE_ENABLE: u64 = 1 << 11;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const APIC_BASE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// x2APIC MSR-Adressen (Intel SDM Vol. 3A §10.12.1.2).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_ID: u32 = 0x802;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_TPR: u32 = 0x808;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_EOI: u32 = 0x80B;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_SVR: u32 = 0x80F;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_ESR: u32 = 0x828;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_ICR: u32 = 0x830;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_LVT_TIMER: u32 = 0x832;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_LVT_THERMAL: u32 = 0x833;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_LVT_PERF: u32 = 0x834;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_LVT_LINT0: u32 = 0x835;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_LVT_LINT1: u32 = 0x836;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_LVT_ERROR: u32 = 0x837;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_TIMER_ICR: u32 = 0x838;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_TIMER_CCR: u32 = 0x839;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MSR_X2APIC_TIMER_DCR: u32 = 0x83E;

/// MSR `IA32_TSC_DEADLINE` (Intel SDM Vol. 3A §10.5.4.1).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub const MSR_IA32_TSC_DEADLINE: u32 = 0x6E0;

/// Local-APIC-Register-Offsets (MMIO).
const LAPIC_ID: usize = 0x020;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_TPR: usize = 0x080;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_EOI: usize = 0x0B0;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_LDR: usize = 0x0D0;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_DFR: usize = 0x0E0;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_SVR: usize = 0x0F0;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_ESR: usize = 0x280;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_ICR_LO: usize = 0x300;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_ICR_HI: usize = 0x310;
const LAPIC_LVT_TIMER: usize = 0x320;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_LVT_THERMAL: usize = 0x330;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_LVT_PERF: usize = 0x340;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_LVT_LINT0: usize = 0x350;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_LVT_LINT1: usize = 0x360;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_LVT_ERROR: usize = 0x370;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_TIMER_ICR: usize = 0x380;
const LAPIC_TIMER_CCR: usize = 0x390;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LAPIC_TIMER_DCR: usize = 0x3E0;

const LVT_MASKED: u32 = 1 << 16;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LVT_MODE_PERIODIC: u32 = 1 << 17;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const LVT_MODE_TSC_DEADLINE: u32 = 0b10 << 17;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const SVR_ENABLE: u32 = 1 << 8;

/// I/O-APIC indirekte Registerzugriffe.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IOAPIC_REGSEL: usize = 0x00;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IOAPIC_WINDOW: usize = 0x10;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IOAPIC_REG_VER: u32 = 0x01;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IOAPIC_REG_REDTBL: u32 = 0x10;

/// Virtuelle xAPIC-MMIO-Basisadresse (`Direct Physical Map`, wird auch direkt vom
/// `global_asm!`-ISR für das EOI gelesen; `0` im `x2APIC`-Modus).
#[no_mangle]
pub static LAPIC_MMIO_BASE: AtomicU64 = AtomicU64::new(0);

/// `1`, sofern die Firmware den Local APIC im `x2APIC`-Modus (`IA32_APIC_BASE.EXTD`) übergeben hat.
/// Wird auch direkt von den Zero-SIMD-`global_asm!`-IRQ-Stubs gelesen.
#[no_mangle]
pub static X2APIC_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Statisch gedispatchte Local-APIC-Schnittstelle (`xAPIC`-MMIO vs. `x2APIC`-MSR).
///
/// Bewusst ohne Trait-Objekte oder Heap-Allokation: alle Aufrufe verzweigen direkt über
/// [`X2APIC_ACTIVE`].
pub struct ApicOps;

impl ApicOps {
    /// Meldet, ob der aktive Local APIC im `x2APIC`-MSR-Modus läuft.
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_x2apic() -> bool {
        X2APIC_ACTIVE.load(Ordering::Relaxed)
    }

    /// Kodiert ein `x2APIC`-ICR-MSR-Wort (`MSR 0x830`: Bits `63:32` = 32-Bit-Ziel-APIC-ID).
    #[inline]
    pub const fn encode_x2apic_icr(target_apic_id: u32, command_or_vector: u32) -> u64 {
        ((target_apic_id as u64) << 32) | (command_or_vector as u64)
    }

    /// Kodiert `xAPIC` `ICR_HI` (`0x310`: Bits `31:24` = 8-Bit-Ziel-APIC-ID).
    #[inline]
    pub const fn encode_xapic_icr_hi(target_apic_id: u32) -> u32 {
        (target_apic_id & 0xFF) << 24
    }

    /// Sendet ein End-Of-Interrupt (`EOI`) an den lokalen APIC (`xAPIC` oder `x2APIC`).
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn eoi() {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        {
            if X2APIC_ACTIVE.load(Ordering::Relaxed) {
                unsafe { wrmsr(MSR_X2APIC_EOI, 0) };
                return;
            }
            let base = LAPIC_MMIO_BASE.load(Ordering::Relaxed);
            if base != 0 {
                unsafe { lapic_write(base, LAPIC_EOI, 0) };
            }
        }
    }

    /// Sendet ein festes IPI (`Fixed`, Physical Dest) mit `vector` an `target_apic_id`.
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn send_ipi(target_apic_id: u32, vector: u8) {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        {
            if X2APIC_ACTIVE.load(Ordering::Acquire) {
                // Im x2APIC-Modus ist MSR 0x830 atomar ohne Delivery-Status-Polling.
                unsafe {
                    wrmsr(
                        MSR_X2APIC_ICR,
                        Self::encode_x2apic_icr(target_apic_id, vector as u32),
                    )
                };
                return;
            }
            let base = LAPIC_MMIO_BASE.load(Ordering::Acquire);
            if base == 0 {
                return;
            }
            unsafe {
                wait_icr_idle(base);
                lapic_write(
                    base,
                    LAPIC_ICR_HI,
                    Self::encode_xapic_icr_hi(target_apic_id),
                );
                lapic_write(base, LAPIC_ICR_LO, vector as u32);
                wait_icr_idle(base);
            }
        }
        #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
        let _ = (target_apic_id, vector);
    }
}

/// Serialisiert indirekte I/O-APIC-Zugriffe (`IOREGSEL` + `IOWIN`) bei gesperrten Interrupts,
/// damit kein `irq_stub_pci_*` zwischen Selektor-Write und Window-Read/Write funken kann.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub(crate) static IOAPIC_LOCK: IrqSpinLock<()> = IrqSpinLock::new(());

/// Initialisierungsergebnis für Diagnose-Log & Shell.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApicInitInfo {
    pub lapic_phys: u64,
    pub lapic_id: u8,
    pub x2apic_mode: bool,
    pub ioapic_count: usize,
    pub ioapic_max_redirs: [u8; MAX_IOAPICS],
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn wrmsr(msr: u32, val: u64) {
    let lo = val as u32;
    let hi = (val >> 32) as u32;
    unsafe {
        core::arch::asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") lo,
            in("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[inline]
unsafe fn lapic_read(base: u64, offset: usize) -> u32 {
    unsafe { core::ptr::read_volatile((base as usize + offset) as *const u32) }
}

#[inline]
unsafe fn lapic_write(base: u64, offset: usize, val: u32) {
    unsafe { core::ptr::write_volatile((base as usize + offset) as *mut u32, val) };
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn ioapic_read(base: u64, reg: u32) -> u32 {
    unsafe {
        core::ptr::write_volatile((base as usize + IOAPIC_REGSEL) as *mut u32, reg);
        core::ptr::read_volatile((base as usize + IOAPIC_WINDOW) as *const u32)
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn ioapic_write(base: u64, reg: u32, val: u32) {
    unsafe {
        core::ptr::write_volatile((base as usize + IOAPIC_REGSEL) as *mut u32, reg);
        core::ptr::write_volatile((base as usize + IOAPIC_WINDOW) as *mut u32, val);
    }
}

/// Liefert die aktuelle 32-Bit-Local-APIC-ID des laufenden Kerns (`0`, falls nicht aktiv).
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn lapic_id_u32() -> u32 {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    if X2APIC_ACTIVE.load(Ordering::Relaxed) {
        return unsafe { rdmsr(MSR_X2APIC_ID) as u32 };
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Relaxed);
    if base == 0 {
        return 0;
    }
    unsafe { (lapic_read(base, LAPIC_ID) >> 24) & 0xFF }
}

/// Liefert die aktuelle Local-APIC-ID des laufenden Kerns als `u8` (`0`, falls nicht aktiv).
pub fn lapic_id() -> u8 {
    lapic_id_u32() as u8
}

/// Maskiert den Local-APIC-Timer sofort im Crash-/Panic-Pfad (100 % lock- und heap-frei).
pub fn stop_on_crash() {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    if X2APIC_ACTIVE.load(Ordering::Relaxed) {
        unsafe {
            let cur = rdmsr(MSR_X2APIC_LVT_TIMER) as u32;
            wrmsr(MSR_X2APIC_LVT_TIMER, (cur | LVT_MASKED) as u64);
        }
        return;
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    unsafe {
        let cur = lapic_read(base, LAPIC_LVT_TIMER);
        lapic_write(base, LAPIC_LVT_TIMER, cur | LVT_MASKED);
    }
}

/// Aktiviert den Local APIC eines Sekundärkerns (`AP1..AP_{N-1}`) ohne Timer-/LVT-Interrupts.
///
/// # Safety
/// Darf nur auf einem AP aufgerufen werden, nachdem `BSP` [`init_lapic_and_ioapic`] abgeschlossen hat.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn enable_ap_lapic() {
    if X2APIC_ACTIVE.load(Ordering::Acquire) {
        unsafe {
            wrmsr(MSR_X2APIC_TPR, 0);
            wrmsr(MSR_X2APIC_LVT_TIMER, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_THERMAL, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_PERF, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_LINT0, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_LINT1, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_ERROR, VEC_APIC_ERROR as u64);
            wrmsr(MSR_X2APIC_ESR, 0);
            wrmsr(
                MSR_X2APIC_SVR,
                (SVR_ENABLE | (VEC_APIC_SPURIOUS as u32)) as u64,
            );
            wrmsr(MSR_X2APIC_EOI, 0);
        }
        return;
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let msr = unsafe { rdmsr(MSR_IA32_APIC_BASE) };
    if (msr & APIC_BASE_ENABLE) == 0 && (msr & APIC_BASE_EXTD_X2APIC) == 0 {
        unsafe { wrmsr(MSR_IA32_APIC_BASE, msr | APIC_BASE_ENABLE) };
    }
    unsafe {
        lapic_write(base, LAPIC_TPR, 0);
        lapic_write(base, LAPIC_LVT_TIMER, LVT_MASKED);
        lapic_write(base, LAPIC_LVT_THERMAL, LVT_MASKED);
        lapic_write(base, LAPIC_LVT_PERF, LVT_MASKED);
        lapic_write(base, LAPIC_LVT_LINT0, LVT_MASKED);
        lapic_write(base, LAPIC_LVT_LINT1, LVT_MASKED);
        lapic_write(base, LAPIC_SVR, SVR_ENABLE | (VEC_APIC_SPURIOUS as u32));
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn wait_icr_idle(base: u64) {
    for _ in 0..100_000 {
        if (unsafe { lapic_read(base, LAPIC_ICR_LO) } & (1 << 12)) == 0 {
            return;
        }
        core::hint::spin_loop();
    }
}

/// Sendet ein `INIT`-IPI (`assert + level`) an eine 32-Bit-`target_apic_id`.
///
/// # Safety
/// Erfordert ein aktives `xAPIC`- oder `x2APIC`-Setup via [`init_lapic_and_ioapic`].
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn send_init_ipi_u32(target_apic_id: u32) {
    if X2APIC_ACTIVE.load(Ordering::Acquire) {
        // Intel SDM Vol. 3A §10.12.9: x2APIC INIT-Assert über MSR 0x830.
        unsafe {
            wrmsr(
                MSR_X2APIC_ICR,
                ApicOps::encode_x2apic_icr(target_apic_id, 0x0000_C500),
            )
        };
        return;
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    unsafe {
        wait_icr_idle(base);
        lapic_write(
            base,
            LAPIC_ICR_HI,
            ApicOps::encode_xapic_icr_hi(target_apic_id),
        );
        // Delivery Mode = INIT (101b << 8 = 0x500), Level = Assert (1 << 14), Trigger = Level (1 << 15)
        lapic_write(base, LAPIC_ICR_LO, 0x0000_C500);
        wait_icr_idle(base);
    }
}

/// Sendet ein `INIT`-IPI (`assert + level`) an `target_apic_id` (`AP`-Bring-up / Crash-Stop).
///
/// # Safety
/// Erfordert ein aktives `xAPIC`- oder `x2APIC`-Setup via [`init_lapic_and_ioapic`].
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub unsafe fn send_init_ipi(target_apic_id: u8) {
    unsafe { send_init_ipi_u32(target_apic_id as u32) };
}

/// Sendet ein `SIPI` (`Startup IPI`) mit `4-KiB`-Seitenvektor `vector` an eine 32-Bit-`target_apic_id`.
///
/// # Safety
/// Vorher muss ein `INIT`-IPI gesendet und `10 ms` gewartet worden sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn send_sipi_u32(target_apic_id: u32, vector: u8) {
    if X2APIC_ACTIVE.load(Ordering::Acquire) {
        unsafe {
            wrmsr(
                MSR_X2APIC_ICR,
                ApicOps::encode_x2apic_icr(target_apic_id, 0x0000_0600 | (vector as u32)),
            );
        }
        return;
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    unsafe {
        wait_icr_idle(base);
        lapic_write(
            base,
            LAPIC_ICR_HI,
            ApicOps::encode_xapic_icr_hi(target_apic_id),
        );
        // Delivery Mode = Start-Up (110b << 8 = 0x600)
        lapic_write(base, LAPIC_ICR_LO, 0x0000_0600 | (vector as u32));
        wait_icr_idle(base);
    }
}

/// Sendet ein `SIPI` (`Startup IPI`) mit `4-KiB`-Seitenvektor `vector` an `target_apic_id`.
///
/// # Safety
/// Vorher muss ein `INIT`-IPI gesendet und `10 ms` gewartet worden sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub unsafe fn send_sipi(target_apic_id: u8, vector: u8) {
    unsafe { send_sipi_u32(target_apic_id as u32, vector) };
}

/// Sendet ein `INIT`-Crash-Freeze-IPI an alle anderen Kerne (`All Excluding Self`).
pub fn broadcast_crash_stop_others() {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        if X2APIC_ACTIVE.load(Ordering::Acquire) {
            unsafe { wrmsr(MSR_X2APIC_ICR, 0x000C_4500u64) };
            return;
        }
        let base = LAPIC_MMIO_BASE.load(Ordering::Acquire);
        if base == 0 {
            return;
        }
        unsafe {
            wait_icr_idle(base);
            // Shorthand = All Excluding Self (11b << 18 = 0x000C_0000), INIT Assert (0x4500).
            lapic_write(base, LAPIC_ICR_LO, 0x000C_4500);
            wait_icr_idle(base);
        }
    }
}

/// Konfiguriert den Local-APIC-Timer im maskierten One-Shot-Modus mit maximalem
/// Startwert (`0xFFFF_FFFF`) für die 10-ms-Kalibrierung.
///
/// # Safety
/// Erfordert ein aktives `xAPIC`- oder `x2APIC`-Setup via [`init_lapic_and_ioapic`].
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn timer_setup_oneshot_max(divide_conf: u32) {
    if X2APIC_ACTIVE.load(Ordering::Relaxed) {
        unsafe {
            wrmsr(MSR_X2APIC_TIMER_DCR, (divide_conf & 0x0F) as u64);
            wrmsr(MSR_X2APIC_LVT_TIMER, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_TIMER_ICR, u32::MAX as u64);
        }
        return;
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    unsafe {
        lapic_write(base, LAPIC_TIMER_DCR, divide_conf & 0x0F);
        lapic_write(base, LAPIC_LVT_TIMER, LVT_MASKED);
        lapic_write(base, LAPIC_TIMER_ICR, u32::MAX);
    }
}

/// Host-No-op-Stub für [`timer_setup_oneshot_max`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn timer_setup_oneshot_max(_divide_conf: u32) {}

/// Liest den aktuellen Down-Counter des Local-APIC-Timers (`CCR`).
pub fn timer_current_count() -> u32 {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    if X2APIC_ACTIVE.load(Ordering::Relaxed) {
        return unsafe { rdmsr(MSR_X2APIC_TIMER_CCR) as u32 };
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Relaxed);
    if base == 0 {
        return u32::MAX;
    }
    unsafe { lapic_read(base, LAPIC_TIMER_CCR) }
}

/// Startet den Local-APIC-Timer im periodischen Interrupt-Modus auf `vector`.
///
/// # Safety
/// Der IDT-Handler für `vector` muss vorher registriert worden sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn timer_start_periodic(vector: u8, divide_conf: u32, initial_count: u32) {
    if X2APIC_ACTIVE.load(Ordering::Relaxed) {
        unsafe {
            wrmsr(MSR_X2APIC_TIMER_DCR, (divide_conf & 0x0F) as u64);
            wrmsr(
                MSR_X2APIC_LVT_TIMER,
                ((vector as u32) | LVT_MODE_PERIODIC) as u64,
            );
            wrmsr(MSR_X2APIC_TIMER_ICR, initial_count.max(1) as u64);
        }
        return;
    }
    let base = LAPIC_MMIO_BASE.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    unsafe {
        lapic_write(base, LAPIC_TIMER_DCR, divide_conf & 0x0F);
        lapic_write(base, LAPIC_LVT_TIMER, (vector as u32) | LVT_MODE_PERIODIC);
        lapic_write(base, LAPIC_TIMER_ICR, initial_count.max(1));
    }
}

/// Host-No-op-Stub für [`timer_start_periodic`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn timer_start_periodic(_vector: u8, _divide_conf: u32, _initial_count: u32) {}

/// Schaltet den Local-APIC-Timer auf den `TSC-Deadline`-Modus (`0b10`) um, führt das
/// architektonisch vorgeschriebene `mfence; lfence` aus (Intel SDM Vol. 3A §10.5.4.1)
/// und programmiert die erste Deadline über `MSR 0x6E0`.
///
/// # Safety
/// Darf nur aufgerufen werden, wenn `CPUID.01H:ECX[24]` (`TSC-Deadline`) und
/// `invariant_tsc` aktiv sind und der IDT-Handler für `vector` registriert wurde.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn timer_start_tsc_deadline(vector: u8, first_deadline_tsc: u64) {
    let lvt = (vector as u32) | LVT_MODE_TSC_DEADLINE;
    if X2APIC_ACTIVE.load(Ordering::Relaxed) {
        unsafe { wrmsr(MSR_X2APIC_LVT_TIMER, lvt as u64) };
    } else {
        let base = LAPIC_MMIO_BASE.load(Ordering::Relaxed);
        if base == 0 {
            return;
        }
        unsafe { lapic_write(base, LAPIC_LVT_TIMER, lvt) };
    }
    unsafe {
        // Intel SDM Vol. 3A §10.5.4.1: Serialisierung zwischen LVT-Write und WRMSR 0x6E0!
        core::arch::asm!("mfence", "lfence", options(nostack, preserves_flags));
        wrmsr(MSR_IA32_TSC_DEADLINE, first_deadline_tsc);
    }
}

/// Setzt eine neue absolute `IA32_TSC_DEADLINE` (`MSR 0x6E0`).
///
/// # Safety
/// Der Local-APIC-Timer muss zuvor über [`timer_start_tsc_deadline`] im Deadline-Modus laufen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
#[allow(dead_code)]
pub unsafe fn timer_arm_tsc_deadline(deadline_tsc: u64) {
    unsafe { wrmsr(MSR_IA32_TSC_DEADLINE, deadline_tsc) };
}

/// Initialisiert Local APIC (`xAPIC`-MMIO oder voraktiviertes `x2APIC`-MSR) und maskiert
/// anschließend alle Redirection-Einträge sämtlicher in der `MADT` gemeldeter I/O-APICs.
///
/// # Safety
/// Darf nur einmalig bei `cli` nach `mm::init()` und `pic::remap_and_disable()`
/// aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_lapic_and_ioapic(acpi: &AcpiInfo) -> ApicInitInfo {
    let mut info = ApicInitInfo::default();
    let msr = unsafe { rdmsr(MSR_IA32_APIC_BASE) };
    if (msr & APIC_BASE_EXTD_X2APIC) != 0 {
        // Voraktiviertes x2APIC (z. B. A1502/A1708): kein MMIO-Mapping, direkt MSR 0x800..0x83F!
        info.x2apic_mode = true;
        LAPIC_MMIO_BASE.store(0, Ordering::Release);
        X2APIC_ACTIVE.store(true, Ordering::Release);
        unsafe {
            wrmsr(MSR_X2APIC_TPR, 0);
            wrmsr(MSR_X2APIC_LVT_TIMER, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_THERMAL, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_PERF, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_LINT0, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_LINT1, LVT_MASKED as u64);
            wrmsr(MSR_X2APIC_LVT_ERROR, VEC_APIC_ERROR as u64);
            wrmsr(MSR_X2APIC_ESR, 0);
            wrmsr(
                MSR_X2APIC_SVR,
                (SVR_ENABLE | (VEC_APIC_SPURIOUS as u32)) as u64,
            );
            wrmsr(MSR_X2APIC_EOI, 0);
            info.lapic_id = rdmsr(MSR_X2APIC_ID) as u8;
        }
    } else {
        X2APIC_ACTIVE.store(false, Ordering::Release);
        if (msr & APIC_BASE_ENABLE) == 0 {
            unsafe { wrmsr(MSR_IA32_APIC_BASE, msr | APIC_BASE_ENABLE) };
        }

        let msr_base = msr & APIC_BASE_ADDR_MASK;
        let phys_base = if acpi.lapic_phys != 0 {
            acpi.lapic_phys
        } else if msr_base != 0 {
            msr_base
        } else {
            0xFEE0_0000
        };

        if !crate::mm::map_mmio_uc(phys_base, 4096) {
            return info;
        }

        let lapic_virt = crate::mm::phys_to_virt(phys_base) as u64;
        LAPIC_MMIO_BASE.store(lapic_virt, Ordering::Release);
        info.lapic_phys = phys_base;

        unsafe {
            // Task Priority = 0 (alle Interrupt-Prioritäten zulassen).
            lapic_write(lapic_virt, LAPIC_TPR, 0);
            // Flat Model für logische Zieladressierung.
            lapic_write(lapic_virt, LAPIC_DFR, 0xFFFF_FFFF);
            let ldr = lapic_read(lapic_virt, LAPIC_LDR) & 0x00FF_FFFF;
            lapic_write(lapic_virt, LAPIC_LDR, ldr | (1 << 24));

            // Alle LVT-Einträge zunächst definiert maskieren.
            lapic_write(lapic_virt, LAPIC_LVT_TIMER, LVT_MASKED);
            lapic_write(lapic_virt, LAPIC_LVT_THERMAL, LVT_MASKED);
            lapic_write(lapic_virt, LAPIC_LVT_PERF, LVT_MASKED);
            lapic_write(lapic_virt, LAPIC_LVT_LINT0, LVT_MASKED);
            lapic_write(lapic_virt, LAPIC_LVT_LINT1, LVT_MASKED);

            // APIC-Error-LVT auf 0xFE verdrahten und ESR zweimal zurücksetzen (Intel SDM §10.5.3).
            lapic_write(lapic_virt, LAPIC_LVT_ERROR, VEC_APIC_ERROR as u32);
            lapic_write(lapic_virt, LAPIC_ESR, 0);
            lapic_write(lapic_virt, LAPIC_ESR, 0);

            // Software Enable + Spurious-Vektor 0xFF.
            lapic_write(
                lapic_virt,
                LAPIC_SVR,
                SVR_ENABLE | (VEC_APIC_SPURIOUS as u32),
            );
            // Einmaliges EOI, um eventuelle Firmware-Reste zu bereinigen.
            lapic_write(lapic_virt, LAPIC_EOI, 0);

            info.lapic_id = ((lapic_read(lapic_virt, LAPIC_ID) >> 24) & 0xFF) as u8;
        }
    }

    // Alle I/O-APICs aus der MADT als UC mappen und sämtliche Leitungen maskieren.
    let count = acpi.ioapic_count.min(MAX_IOAPICS);
    for (idx, ioapic) in acpi.ioapics[..count].iter().enumerate() {
        if ioapic.mmio_phys == 0 {
            continue;
        }
        if !crate::mm::map_mmio_uc(ioapic.mmio_phys, 4096) {
            continue;
        }
        let ioapic_virt = crate::mm::phys_to_virt(ioapic.mmio_phys) as u64;
        let _ioapic_guard = IOAPIC_LOCK.lock();
        unsafe {
            let ver = ioapic_read(ioapic_virt, IOAPIC_REG_VER);
            let max_redir = ((ver >> 16) & 0xFF) as u8;
            info.ioapic_max_redirs[idx] = max_redir;
            for pin in 0..=max_redir {
                let reg = IOAPIC_REG_REDTBL + (pin as u32) * 2;
                ioapic_write(ioapic_virt, reg, LVT_MASKED);
                ioapic_write(ioapic_virt, reg + 1, 0);
            }
        }
        drop(_ioapic_guard);
        info.ioapic_count += 1;
    }

    info
}

/// Host-No-op-Stub für [`init_lapic_and_ioapic`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init_lapic_and_ioapic(_acpi: &AcpiInfo) -> ApicInitInfo {
    ApicInitInfo::default()
}

/// Programmiert ein ISA-IRQ-Routing über den passenden I/O-APIC unter
/// Berücksichtigung der `MADT`-Interrupt-Source-Overrides (`ISOs`).
///
/// Gibt die verwendete GSI zurück (`None`, wenn kein passender I/O-APIC existiert).
///
/// # Safety
/// Der IDT-Eintrag für `vector` muss vor dem Demaskieren (`masked = false`)
/// registriert worden sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub unsafe fn route_isa_irq(
    isa_irq: u8,
    vector: u8,
    dest_apic_id: u8,
    masked: bool,
    acpi: &AcpiInfo,
) -> Option<u32> {
    let mut gsi = isa_irq as u32;
    let mut active_low = false;
    let mut level_triggered = false;

    for iso in &acpi.isos[..acpi.iso_count] {
        if iso.bus == 0 && iso.source_irq == isa_irq {
            gsi = iso.gsi;
            active_low = (iso.flags & 0x03) == 0x03;
            level_triggered = ((iso.flags >> 2) & 0x03) == 0x03;
            break;
        }
    }

    let _ioapic_guard = IOAPIC_LOCK.lock();
    for ioapic in &acpi.ioapics[..acpi.ioapic_count] {
        if ioapic.mmio_phys == 0 {
            continue;
        }
        let ioapic_virt = crate::mm::phys_to_virt(ioapic.mmio_phys) as u64;
        let ver = unsafe { ioapic_read(ioapic_virt, IOAPIC_REG_VER) };
        let max_redir = (ver >> 16) & 0xFF;
        let gsi_end = ioapic.gsi_base.saturating_add(max_redir);
        if gsi >= ioapic.gsi_base && gsi <= gsi_end {
            let pin = gsi - ioapic.gsi_base;
            let mut low = vector as u32;
            if active_low {
                low |= 1 << 13;
            }
            if level_triggered {
                low |= 1 << 15;
            }
            if masked {
                low |= LVT_MASKED;
            }
            let high = (dest_apic_id as u32) << 24;
            let reg = IOAPIC_REG_REDTBL + pin * 2;
            unsafe {
                ioapic_write(ioapic_virt, reg + 1, high);
                ioapic_write(ioapic_virt, reg, low);
            }
            return Some(gsi);
        }
    }

    None
}

/// Host-No-op-Stub für [`route_isa_irq`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn route_isa_irq(
    _isa_irq: u8,
    _vector: u8,
    _dest_apic_id: u8,
    _masked: bool,
    _acpi: &AcpiInfo,
) -> Option<u32> {
    None
}

/// Programmiert eine explizite I/O-APIC-GSI auf `vector` (z. B. Level-getriggertes
/// Active-Low PCI-`INTx` für `EHCI`/`OHCI`).
///
/// Liefert `Some((ioapic_mmio_base, redtbl_lo_reg))`, damit der Zero-SIMD-ISR-Stub
/// den Eintrag bei Level-Triggered-Leitungen vor dem `LAPIC EOI` maskieren kann.
///
/// # Safety
/// Der IDT-Eintrag für `vector` muss vorher registriert worden sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn route_gsi_explicit(
    gsi: u32,
    vector: u8,
    dest_apic_id: u8,
    active_low: bool,
    level_triggered: bool,
    acpi: &AcpiInfo,
) -> Option<(u64, u32)> {
    let _ioapic_guard = IOAPIC_LOCK.lock();
    for ioapic in &acpi.ioapics[..acpi.ioapic_count] {
        if ioapic.mmio_phys == 0 {
            continue;
        }
        let ioapic_virt = crate::mm::phys_to_virt(ioapic.mmio_phys) as u64;
        let ver = unsafe { ioapic_read(ioapic_virt, IOAPIC_REG_VER) };
        let max_redir = (ver >> 16) & 0xFF;
        let gsi_end = ioapic.gsi_base.saturating_add(max_redir);
        if gsi >= ioapic.gsi_base && gsi <= gsi_end {
            let pin = gsi - ioapic.gsi_base;
            let mut low = vector as u32;
            if active_low {
                low |= 1 << 13;
            }
            if level_triggered {
                low |= 1 << 15;
            }
            let high = (dest_apic_id as u32) << 24;
            let reg = IOAPIC_REG_REDTBL + pin * 2;
            unsafe {
                ioapic_write(ioapic_virt, reg + 1, high);
                ioapic_write(ioapic_virt, reg, low);
            }
            return Some((ioapic_virt, reg));
        }
    }
    None
}

/// Host-No-op-Stub für [`route_gsi_explicit`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn route_gsi_explicit(
    _gsi: u32,
    _vector: u8,
    _dest_apic_id: u8,
    _active_low: bool,
    _level_triggered: bool,
    _acpi: &AcpiInfo,
) -> Option<(u64, u32)> {
    None
}

/// Maskiert oder demaskiert einen bereits programmierten I/O-APIC-Redirection-Eintrag.
///
/// # Safety
/// `ioapic_base` muss ein `UC`-gemappter I/O-APIC sein und `redtbl_lo_reg` ein
/// gültiger Low-Redirection-Register-Offset (`0x10 + 2 * pin`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn set_ioapic_entry_masked(ioapic_base: u64, redtbl_lo_reg: u32, masked: bool) {
    if ioapic_base == 0 {
        return;
    }
    let _ioapic_guard = IOAPIC_LOCK.lock();
    unsafe {
        let cur = ioapic_read(ioapic_base, redtbl_lo_reg);
        let next = if masked {
            cur | LVT_MASKED
        } else {
            cur & !LVT_MASKED
        };
        if next != cur {
            ioapic_write(ioapic_base, redtbl_lo_reg, next);
        }
    }
}

/// Host-No-op-Stub für [`set_ioapic_entry_masked`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn set_ioapic_entry_masked(_ioapic_base: u64, _redtbl_lo_reg: u32, _masked: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apic_ops_icr_encoding_matches_xapic_and_x2apic_specs() {
        assert_eq!(ApicOps::encode_xapic_icr_hi(0), 0);
        assert_eq!(ApicOps::encode_xapic_icr_hi(6), 0x0600_0000);
        assert_eq!(ApicOps::encode_xapic_icr_hi(0x1FF), 0xFF00_0000);
        assert_eq!(ApicOps::encode_x2apic_icr(0, 0x31), 0x0000_0000_0000_0031);
        assert_eq!(
            ApicOps::encode_x2apic_icr(0x0000_0006, 0x32),
            0x0000_0006_0000_0032
        );
        assert_eq!(
            ApicOps::encode_x2apic_icr(0x1234_5678, 0x0000_0608),
            0x1234_5678_0000_0608
        );
    }
}
