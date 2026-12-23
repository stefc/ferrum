//! Steuerung des Legacy-8259A-PIC (Dual-Master/Slave).
//!
//! Remappt die 16 Legacy-IRQs auf Vektoren `0x20..=0x2F`, damit sie nicht mit
//! den CPU-Exception-Vektoren `0x00..=0x1F` kollidieren, und maskiert alle
//! Leitungen dauerhaft für den reinen APIC-/I/O-APIC-Betrieb.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const PIC1_CMD: u16 = 0x20;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const PIC1_DATA: u16 = 0x21;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const PIC2_CMD: u16 = 0xA0;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const PIC2_DATA: u16 = 0xA1;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IO_WAIT_PORT: u16 = 0x80;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const ICW1_INIT: u8 = 0x10;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const ICW1_ICW4: u8 = 0x01;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const ICW4_8086: u8 = 0x01;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const PIC_EOI: u8 = 0x20;

/// Erster Vektor des remappten Master-8259A (`IRQ0..=IRQ7` → `0x20..=0x27`).
pub const PIC1_VECTOR_OFFSET: u8 = 0x20;
/// Erster Vektor des remappten Slave-8259A (`IRQ8..=IRQ15` → `0x28..=0x2F`).
pub const PIC2_VECTOR_OFFSET: u8 = 0x28;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn outb(port: u16, val: u8) {
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") val,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn io_wait() {
    unsafe { outb(IO_WAIT_PORT, 0) };
}

/// Remappt beide Legacy-8259A-Controller auf `0x20..=0x2F`, maskiert alle
/// 16 Leitungen (`0xFF`) und sendet vorsorglich Non-Specific-EOI (`0x20`).
///
/// # Safety
/// Darf nur einmalig im Ring-0-Modus mit deaktivierten Interrupts (`cli`)
/// vor dem Aktivieren des Local APIC aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn remap_and_disable() {
    unsafe {
        // ICW1: Initialisierung + ICW4 folgt.
        outb(PIC1_CMD, ICW1_INIT | ICW1_ICW4);
        io_wait();
        outb(PIC2_CMD, ICW1_INIT | ICW1_ICW4);
        io_wait();

        // ICW2: Vektor-Offsets außerhalb der CPU-Exceptions (0..=31).
        outb(PIC1_DATA, PIC1_VECTOR_OFFSET);
        io_wait();
        outb(PIC2_DATA, PIC2_VECTOR_OFFSET);
        io_wait();

        // ICW3: Kaskadierung (Slave hängt an IRQ2 des Masters).
        outb(PIC1_DATA, 0x04);
        io_wait();
        outb(PIC2_DATA, 0x02);
        io_wait();

        // ICW4: 8086/88-Modus.
        outb(PIC1_DATA, ICW4_8086);
        io_wait();
        outb(PIC2_DATA, ICW4_8086);
        io_wait();

        // Alle 16 Legacy-Leitungen dauerhaft maskieren.
        outb(PIC1_DATA, 0xFF);
        io_wait();
        outb(PIC2_DATA, 0xFF);
        io_wait();

        // Vorsorglich eventuelle ausstehende Legacy-EOIs bereinigen.
        outb(PIC2_CMD, PIC_EOI);
        outb(PIC1_CMD, PIC_EOI);
    }
}

/// Host-No-op-Stub für [`remap_and_disable`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn remap_and_disable() {}
