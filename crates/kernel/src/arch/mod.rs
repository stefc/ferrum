//! Architektur-spezifische Low-Level-Funktionen (x86_64).
//!
//! Geplanter Umfang:
//! - Sprint 3 (M3): GDT, TSS (`IST1`), IDT, Exception-Handler (`0..=31`)
//! - Sprint 5 (M5): ACPI (RSDP, MADT, FADT), Local APIC, I/O-APIC, Timer, Uptime

pub mod acpi;
pub mod apic;
pub mod cpu_caps;
pub mod exceptions;
pub mod gdt;
pub mod idt;
pub mod irq;
pub mod pci_irq;
pub mod pic;
pub mod power;
pub mod smp;
pub mod syscall;
pub mod timer;
pub mod topology;

/// Zusammenfassung der M5-Interrupt- und Timer-Initialisierung.
#[derive(Clone, Copy, Debug, Default)]
pub struct InterruptInitInfo {
    pub apic: apic::ApicInitInfo,
    pub timer: timer::TimerInfo,
    pub ap1_online: bool,
    pub online_cpus: u32,
}

/// Initialisiert 64-Bit-GDT, TSS (`IST1`-Stack für `#DF`) und IDT (`0..=31`).
///
/// # Safety
/// Darf nur einmalig beim frühen Kernel-Start mit deaktivierten Interrupts (`cli`)
/// aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_protection(handler: exceptions::ExceptionHandlerFn) {
    exceptions::set_handler(handler);
    unsafe {
        gdt::init();
        let stubs = exceptions::stub_table();
        idt::init(&stubs);
        syscall::init_bsp();
    }
}

/// No-op-Stub außerhalb von Bare-Metal-`x86_64` (z. B. Host-Tests).
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die `x86_64`-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init_protection(_handler: exceptions::ExceptionHandlerFn) {}

/// Stilllegung des Legacy-8259A-PIC, Registrierung der Zero-SIMD-IRQ-Stubs,
/// Initialisierung von Local APIC / I/O-APIC sowie HPET-kalibrierter `1000-Hz`-Timer.
///
/// Lässt Interrupts zunächst maskiert (`IF=0`); der Aufrufer gibt sie anschließend
/// gezielt über [`enable_interrupts`] (`sti`) frei.
///
/// # Safety
/// Darf nur einmalig bei `cli` nach [`init_protection`] und `mm::init()` aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_interrupts_and_timer(acpi: &acpi::AcpiInfo, tsc_hz: u64) -> InterruptInitInfo {
    unsafe {
        pic::remap_and_disable();
        irq::register_irq_handlers();
        let apic_info = apic::init_lapic_and_ioapic(acpi);
        // INIT-IPI für AP1 überlappt kostenneutral mit dem 10-ms-HPET-Kalibrierfenster (`[PERF-03]`).
        let ap1_target = smp::begin_ap1_init(acpi, apic_info.lapic_id as u32);
        let timer_info = timer::init_and_start(acpi, tsc_hz);
        let (ap1_online, online_cpus) = if let Some(ap_id) = ap1_target {
            smp::finish_all_aps_sipi(ap_id, tsc_hz)
        } else {
            (false, 1)
        };
        InterruptInitInfo {
            apic: apic_info,
            timer: timer_info,
            ap1_online,
            online_cpus,
        }
    }
}

/// Host-No-op-Stub für [`init_interrupts_and_timer`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init_interrupts_and_timer(_acpi: &acpi::AcpiInfo, _tsc_hz: u64) -> InterruptInitInfo {
    InterruptInitInfo::default()
}

/// Gibt maskierbare Hardware-Interrupts (`RFLAGS.IF = 1`) frei.
///
/// # Safety
/// IDT, PIC-Maskierung und APIC/Timer müssen vollständig initialisiert sein.
#[inline]
pub unsafe fn enable_interrupts() {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        core::arch::asm!("sti", options(nomem, nostack));
    }
}

/// Legt die CPU bis zum nächsten Hardware-Interrupt (`hlt`) schlafen.
#[inline]
pub fn halt_until_next_irq() {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        core::arch::asm!("hlt", options(nomem, nostack, preserves_flags));
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    core::hint::spin_loop();
}

/// Prüft, ob maskierbare Hardware-Interrupts aktuell aktiv sind (`RFLAGS.IF == 1`).
#[inline]
pub fn interrupts_enabled() -> bool {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let rflags: u64;
        unsafe {
            core::arch::asm!(
                "pushfq; pop {}",
                out(reg) rflags,
                options(nomem, preserves_flags)
            );
        }
        (rflags & (1 << 9)) != 0
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        false
    }
}
