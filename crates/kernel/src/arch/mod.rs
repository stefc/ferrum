//! Architektur-spezifische Low-Level-Funktionen (x86_64).
//!
//! Geplanter Umfang:
//! - Sprint 3 (M3): GDT, TSS (`IST1`), IDT, Exception-Handler (`0..=31`)
//! - Sprint 5 (M5): ACPI (RSDP, MADT, FADT), Local APIC, I/O-APIC, Timer, Uptime

pub mod acpi;
pub mod exceptions;
pub mod gdt;
pub mod idt;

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
    }
}

/// No-op-Stub außerhalb von Bare-Metal-`x86_64` (z. B. Host-Tests).
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die `x86_64`-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init_protection(_handler: exceptions::ExceptionHandlerFn) {}
