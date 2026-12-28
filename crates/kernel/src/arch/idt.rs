//! 256-Einträge-Interrupt Descriptor Table (`IDT`) für x86_64.
//!
//! Alle CPU-Exceptions (`0..=31`) werden als 64-Bit-Interrupt-Gates (`0x8E`)
//! verdrahtet. `#DF` (Vektor 8) nutzt den dedizierten `IST1`-Stack aus [`super::gdt`].

use core::mem::size_of;

use super::gdt::KERNEL_CODE_SELECTOR;

/// Anzahl der Einträge in der x86_64-IDT.
pub const IDT_ENTRIES: usize = 256;

/// Ein einzelner 16-Byte-Eintrag der 64-Bit-IDT.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl IdtEntry {
    /// Leerer (nicht präsenter) IDT-Eintrag.
    pub const fn missing() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            reserved: 0,
        }
    }

    /// Erzeugt ein 64-Bit-Interrupt-Gate (`Present = 1`, `DPL = 0`, `Type = 0xE`).
    pub const fn interrupt_gate(handler_addr: u64, selector: u16, ist: u8) -> Self {
        Self {
            offset_low: (handler_addr & 0xFFFF) as u16,
            selector,
            ist: ist & 0x07,
            type_attr: 0x8E,
            offset_mid: ((handler_addr >> 16) & 0xFFFF) as u16,
            offset_high: ((handler_addr >> 32) & 0xFFFF_FFFF) as u32,
            reserved: 0,
        }
    }

    /// Rekonstruiert die 64-Bit-Handler-Adresse (nützlich für Tests & Diagnose).
    #[cfg(test)]
    pub const fn handler_addr(&self) -> u64 {
        (self.offset_low as u64)
            | ((self.offset_mid as u64) << 16)
            | ((self.offset_high as u64) << 32)
    }

    /// Gibt den `IST`-Index (`0..=7`) zurück.
    #[cfg(test)]
    pub const fn ist_index(&self) -> u8 {
        self.ist
    }
}

/// 256-Einträge-IDT (`4096` Bytes, 16-Byte-aligned).
#[repr(C, align(16))]
pub struct InterruptDescriptorTable {
    entries: [IdtEntry; IDT_ENTRIES],
}

impl InterruptDescriptorTable {
    pub const fn empty() -> Self {
        Self {
            entries: [IdtEntry::missing(); IDT_ENTRIES],
        }
    }

    /// Setzt einen Interrupt-Gate-Eintrag an `vector`.
    pub fn set_handler(&mut self, vector: usize, handler_addr: u64, ist: u8) {
        if vector < IDT_ENTRIES {
            self.entries[vector] =
                IdtEntry::interrupt_gate(handler_addr, KERNEL_CODE_SELECTOR, ist);
        }
    }
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

static mut IDT: InterruptDescriptorTable = InterruptDescriptorTable::empty();

/// Befüllt Vektoren `0..=31` mit den Exception-Stubs (`#DF` auf `IST1`) und lädt `IDTR`.
///
/// # Safety
/// Darf nur im Ring-0-Kernel-Modus nach [`super::gdt::init`] und bei `cli` aufgerufen werden.
#[cfg(target_arch = "x86_64")]
pub unsafe fn init(stubs: &[u64; 32]) {
    unsafe {
        let idt_ptr = core::ptr::addr_of_mut!(IDT);
        for (vec, &addr) in stubs.iter().enumerate() {
            let ist = if vec == 8 { 1 } else { 0 };
            (*idt_ptr).set_handler(vec, addr, ist);
        }
        let idtr = DescriptorTablePointer {
            limit: (size_of::<InterruptDescriptorTable>() - 1) as u16,
            base: idt_ptr as u64,
        };
        core::arch::asm!(
            "lidt [{idtr}]",
            idtr = in(reg) &idtr,
            options(readonly, nostack, preserves_flags)
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub unsafe fn init(_stubs: &[u64; 32]) {}

/// Lädt die bereits vom `BSP` befüllte gemeinsame `IDT` auf einem Sekundärkern (`AP1`).
///
/// # Safety
/// `IDT` muss zuvor durch [`init`] auf dem `BSP` initialisiert worden sein (`cli` aktiv).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn load_existing() {
    let idt_ptr = core::ptr::addr_of!(IDT);
    let idtr = DescriptorTablePointer {
        limit: (size_of::<InterruptDescriptorTable>() - 1) as u16,
        base: idt_ptr as u64,
    };
    unsafe {
        core::arch::asm!(
            "lidt [{idtr}]",
            idtr = in(reg) &idtr,
            options(readonly, nostack, preserves_flags)
        );
    }
}

/// Host-No-Op-Stub für [`load_existing`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn load_existing() {}

/// Registriert nachträglich einen einzelnen Hardware-IRQ-Handler in der geladenen `IDT`.
///
/// # Safety
/// Muss vor dem Freigeben von Interrupts (`sti`) für diesen Vektor aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn set_irq_handler(vector: u8, handler_addr: u64) {
    unsafe {
        let idt_ptr = core::ptr::addr_of_mut!(IDT);
        (*idt_ptr).set_handler(vector as usize, handler_addr, 0);
    }
}

/// Host-No-op-Stub für [`set_irq_handler`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn set_irq_handler(_vector: u8, _handler_addr: u64) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idt_entry_encoding_and_ist() {
        let addr: u64 = 0xFFFF_8000_0401_ABCD;
        let entry = IdtEntry::interrupt_gate(addr, KERNEL_CODE_SELECTOR, 1);
        assert_eq!(size_of::<IdtEntry>(), 16);
        assert_eq!(entry.handler_addr(), addr);
        assert_eq!(entry.selector, KERNEL_CODE_SELECTOR);
        assert_eq!(entry.ist_index(), 1);
        assert_eq!(entry.type_attr, 0x8E);
    }

    #[test]
    fn idt_size_is_4096_bytes() {
        assert_eq!(size_of::<InterruptDescriptorTable>(), 4096);
    }
}
