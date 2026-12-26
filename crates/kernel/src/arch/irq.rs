//! Hardware-IRQ-Vektoren & Zero-SIMD-Clobber `global_asm!`-Fastpaths.
//!
//! **Zero-SIMD-Clobber-Invariante:**
//! Im Hauptloop laufen durchgehend SSE2-/AVX-Operationen (`vmovntdq`, Audio-DSP,
//! SoftPipe-Shader). Ein regulärer Rust-Funktionsaufruf im ISR-Fastpath dürfte
//! caller-saved `XMM`/`YMM`-Register überschreiben. Alle M5-Hardware-IRQs sind
//! daher reine Integer-`global_asm!`-Stubs (0 berührte XMM/YMM-Register!).
//!
//! `iretq` restauriert `RIP`, `CS`, `RFLAGS`, `RSP` und `SS` vollständig aus dem
//! Hardware-Interrupt-Frame, sodass `lock add` / `test` innerhalb der Stubs
//! garantiert flag-sicher sind.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::idt;

/// Remappter Legacy-8259A-PIC Spurious-Vektor (Master IRQ7).
pub const VEC_PIC_SPURIOUS_MASTER: u8 = 0x27;
/// Remappter Legacy-8259A-PIC Spurious-Vektor (Slave IRQ15).
pub const VEC_PIC_SPURIOUS_SLAVE: u8 = 0x2F;
/// Local-APIC-Timer (Periodic `1000 Hz` = `1 ms` Tick).
pub const VEC_APIC_TIMER: u8 = 0x30;
/// Local-APIC-Error (`LVT Error`).
pub const VEC_APIC_ERROR: u8 = 0xFE;
/// Local-APIC-Spurious (`SVR`, **niemals** EOI senden!).
pub const VEC_APIC_SPURIOUS: u8 = 0xFF;

/// Monotoner `1000-Hz`-Millisekunden-Zähler aus dem Local-APIC-Timer-IRQ (`0x30`).
#[no_mangle]
pub static TIMER_TICKS_MS: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener Local-APIC-Spurious-Interrupts (`0xFF`).
#[no_mangle]
pub static APIC_SPURIOUS_COUNT: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener Local-APIC-Error-Interrupts (`0xFE`).
#[no_mangle]
pub static APIC_ERROR_COUNT: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener Legacy-8259A-PIC-Spurious-Interrupts (`0x27`/`0x2F`).
#[no_mangle]
pub static PIC_SPURIOUS_COUNT: AtomicU64 = AtomicU64::new(0);

#[inline]
pub fn timer_ticks_ms() -> u64 {
    TIMER_TICKS_MS.load(Ordering::Relaxed)
}

#[inline]
pub fn apic_spurious_count() -> u64 {
    APIC_SPURIOUS_COUNT.load(Ordering::Relaxed)
}

#[inline]
pub fn apic_error_count() -> u64 {
    APIC_ERROR_COUNT.load(Ordering::Relaxed)
}

#[inline]
pub fn pic_spurious_count() -> u64 {
    PIC_SPURIOUS_COUNT.load(Ordering::Relaxed)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    // 0x30: Local-APIC-Timer (1000 Hz) – inkrementiert TIMER_TICKS_MS + sendet LAPIC EOI.
    ".global irq_stub_apic_timer",
    "irq_stub_apic_timer:",
    "    push rax",
    "    lock add qword ptr [rip + {ticks}], 1",
    "    mov rax, qword ptr [rip + {lapic_base}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov dword ptr [rax + 0xB0], 0",
    "2:",
    "    pop rax",
    "    iretq",

    // 0xFF: Local-APIC-Spurious – KEIN EOI senden (Intel SDM Vol. 3A §10.9)!
    ".global irq_stub_apic_spurious",
    "irq_stub_apic_spurious:",
    "    lock add qword ptr [rip + {apic_spur}], 1",
    "    iretq",

    // 0xFE: Local-APIC-Error – ESR löschen + EOI senden.
    ".global irq_stub_apic_error",
    "irq_stub_apic_error:",
    "    push rax",
    "    lock add qword ptr [rip + {apic_err}], 1",
    "    mov rax, qword ptr [rip + {lapic_base}]",
    "    test rax, rax",
    "    jz 3f",
    "    mov dword ptr [rax + 0x280], 0",
    "    mov dword ptr [rax + 0xB0], 0",
    "3:",
    "    pop rax",
    "    iretq",

    // 0x27 / 0x2F: Remappte Legacy-PIC-Spurious-IRQs – KEIN LAPIC-EOI senden!
    ".global irq_stub_pic_spurious",
    "irq_stub_pic_spurious:",
    "    lock add qword ptr [rip + {pic_spur}], 1",
    "    iretq",

    ticks = sym TIMER_TICKS_MS,
    lapic_base = sym crate::arch::apic::LAPIC_MMIO_BASE,
    apic_spur = sym APIC_SPURIOUS_COUNT,
    apic_err = sym APIC_ERROR_COUNT,
    pic_spur = sym PIC_SPURIOUS_COUNT,
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    fn irq_stub_apic_timer();
    fn irq_stub_apic_spurious();
    fn irq_stub_apic_error();
    fn irq_stub_pic_spurious();
}

/// Registriert alle M5-Hardware-IRQ-Stubs (`0x27`, `0x2F`, `0x30`, `0xFE`, `0xFF`) in der IDT.
///
/// # Safety
/// Muss vor dem ersten `sti` nach [`idt::init`] aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn register_irq_handlers() {
    unsafe {
        idt::set_irq_handler(
            VEC_PIC_SPURIOUS_MASTER,
            irq_stub_pic_spurious as *const () as usize as u64,
        );
        idt::set_irq_handler(
            VEC_PIC_SPURIOUS_SLAVE,
            irq_stub_pic_spurious as *const () as usize as u64,
        );
        idt::set_irq_handler(
            VEC_APIC_TIMER,
            irq_stub_apic_timer as *const () as usize as u64,
        );
        idt::set_irq_handler(
            VEC_APIC_ERROR,
            irq_stub_apic_error as *const () as usize as u64,
        );
        idt::set_irq_handler(
            VEC_APIC_SPURIOUS,
            irq_stub_apic_spurious as *const () as usize as u64,
        );
    }
}

/// Host-No-op-Stub für [`register_irq_handlers`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn register_irq_handlers() {
    let _ = idt::IDT_ENTRIES;
}
