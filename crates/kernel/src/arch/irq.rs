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

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::arch::idt;

/// Remappter Legacy-8259A-PIC Spurious-Vektor (Master IRQ7).
pub const VEC_PIC_SPURIOUS_MASTER: u8 = 0x27;
/// Remappter Legacy-8259A-PIC Spurious-Vektor (Slave IRQ15).
pub const VEC_PIC_SPURIOUS_SLAVE: u8 = 0x2F;
/// Local-APIC-Timer (Periodic `1000 Hz` = `1 ms` Tick bzw. `TSC-Deadline`).
pub const VEC_APIC_TIMER: u8 = 0x30;
/// Inter-Processor-Interrupt für Wakeup / Preemption-Reschedule (Zero-SIMD).
#[cfg_attr(not(test), allow(dead_code))]
pub const VEC_IPI_RESCHED: u8 = 0x31;
/// Inter-Processor-Interrupt für Lazy-TLB- / Page-Table-Shootdown (Zero-SIMD).
#[cfg_attr(not(test), allow(dead_code))]
pub const VEC_IPI_TLB: u8 = 0x32;
/// Basisvektor des PCI-/PCIe-IRQ-Vektorpools (`0x40..=0x4F`).
pub const VEC_PCI_BASE: u8 = 0x40;
/// Anzahl der verfügbaren PCI-/PCIe-IRQ-Vektoren (`16` Slots).
pub const NUM_PCI_VECTORS: usize = 16;
/// Local-APIC-Error (`LVT Error`).
pub const VEC_APIC_ERROR: u8 = 0xFE;
/// Local-APIC-Spurious (`SVR`, **niemals** EOI senden!).
pub const VEC_APIC_SPURIOUS: u8 = 0xFF;

/// Monotoner `1000-Hz`-Millisekunden-Zähler aus dem Local-APIC-Timer-IRQ (`0x30`).
#[no_mangle]
pub static TIMER_TICKS_MS: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener `RESCHED`-IPIs (`0x31`).
#[no_mangle]
pub static IPI_RESCHED_COUNT: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener `TLB`-Shootdown-IPIs (`0x32`).
#[no_mangle]
pub static IPI_TLB_COUNT: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener Local-APIC-Spurious-Interrupts (`0xFF`).
#[no_mangle]
pub static APIC_SPURIOUS_COUNT: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener Local-APIC-Error-Interrupts (`0xFE`).
#[no_mangle]
pub static APIC_ERROR_COUNT: AtomicU64 = AtomicU64::new(0);
/// Anzahl empfangener Legacy-8259A-PIC-Spurious-Interrupts (`0x27`/`0x2F`).
#[no_mangle]
pub static PIC_SPURIOUS_COUNT: AtomicU64 = AtomicU64::new(0);
/// Bitmaske ausstehender PCI-IRQs (Bit `i` = Vektor `0x40 + i`).
#[no_mangle]
pub static PCI_IRQ_PENDING: AtomicU32 = AtomicU32::new(0);
/// Interrupt-Zähler je PCI-Vektor-Slot (`0..16`).
#[no_mangle]
pub static PCI_IRQ_COUNTS: [AtomicU64; NUM_PCI_VECTORS] = [const { AtomicU64::new(0) }; 16];
/// I/O-APIC-MMIO-Basis je PCI-Vektor-Slot (`!= 0` nur bei Level-Triggered `INTx`).
#[no_mangle]
pub static PCI_VEC_IOAPIC_BASE: [AtomicU64; NUM_PCI_VECTORS] = [const { AtomicU64::new(0) }; 16];
/// I/O-APIC-Redirection-Low-Register je PCI-Vektor-Slot (`0x10 + 2 * pin`).
#[no_mangle]
pub static PCI_VEC_IOAPIC_REG: [AtomicU32; NUM_PCI_VECTORS] = [const { AtomicU32::new(0) }; 16];

#[inline]
pub fn timer_ticks_ms() -> u64 {
    TIMER_TICKS_MS.load(Ordering::Relaxed)
}

#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn ipi_resched_count() -> u64 {
    IPI_RESCHED_COUNT.load(Ordering::Relaxed)
}

#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn ipi_tlb_count() -> u64 {
    IPI_TLB_COUNT.load(Ordering::Relaxed)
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

/// Liefert die bisherige Interrupt-Anzahl für einen PCI-Vektor (`0x40..=0x4F`).
#[inline]
pub fn pci_irq_count(vector: u8) -> u64 {
    let slot = (vector.wrapping_sub(VEC_PCI_BASE)) as usize;
    if slot < NUM_PCI_VECTORS {
        PCI_IRQ_COUNTS[slot].load(Ordering::Relaxed)
    } else {
        0
    }
}

/// Übernimmt und löscht atomar die Bitmaske aller seit dem letzten Aufruf
/// ausgelösten PCI-Interrupts (`Bit i` = Vektor `0x40 + i`).
#[inline]
pub fn take_pci_irq_pending() -> u32 {
    PCI_IRQ_PENDING.swap(0, Ordering::AcqRel)
}

/// Konfiguriert das automatische I/O-APIC-Masking für einen Level-Triggered
/// PCI-Vektor (`0x40..=0x4F`); `ioapic_base == 0` deaktiviert es (z. B. MSI).
#[inline]
pub fn set_pci_vec_ioapic(vector: u8, ioapic_base: u64, redtbl_lo_reg: u32) {
    let slot = (vector.wrapping_sub(VEC_PCI_BASE)) as usize;
    if slot < NUM_PCI_VECTORS {
        PCI_VEC_IOAPIC_REG[slot].store(redtbl_lo_reg, Ordering::Release);
        PCI_VEC_IOAPIC_BASE[slot].store(ioapic_base, Ordering::Release);
    }
}

/// Liest die hinterlegte I/O-APIC-Zuordnung eines PCI-Vektors (`0x40..=0x4F`).
#[inline]
pub fn get_pci_vec_ioapic(vector: u8) -> (u64, u32) {
    let slot = (vector.wrapping_sub(VEC_PCI_BASE)) as usize;
    if slot < NUM_PCI_VECTORS {
        (
            PCI_VEC_IOAPIC_BASE[slot].load(Ordering::Acquire),
            PCI_VEC_IOAPIC_REG[slot].load(Ordering::Acquire),
        )
    } else {
        (0, 0)
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    // 0x30: Local-APIC-Timer (1000 Hz) – inkrementiert TIMER_TICKS_MS, sendet xAPIC/x2APIC EOI
    // und bewaffnet bei aktivem `IA32_TSC_DEADLINE` die nächste `1-ms`-Deadline neu.
    // Bedingtes `swapgs` bei Ring-3-Herkunft (`CS & 3 == 3`); 0 berührte XMM/YMM-Register!
    ".global irq_stub_apic_timer",
    "irq_stub_apic_timer:",
    "    push rax",
    "    push rcx",
    "    push rdx",
    "    test byte ptr [rsp + 32], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    lock add qword ptr [rip + {ticks}], 1",
    // EOI: x2APIC MSR 0x80B oder xAPIC MMIO +0xB0.
    "    cmp byte ptr [rip + {x2apic}], 0",
    "    je 10f",
    "    mov ecx, 0x80B",
    "    xor eax, eax",
    "    xor edx, edx",
    "    wrmsr",
    "    jmp 2f",
    "10:",
    "    mov rax, qword ptr [rip + {lapic_base}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov dword ptr [rax + 0xB0], 0",
    "2:",
    // Optionales Re-Arm für IA32_TSC_DEADLINE (reines Integer-ASM, 0 SIMD!).
    "    cmp byte ptr [rip + {tsc_dl_active}], 0",
    "    je 20f",
    "    mov rcx, qword ptr [rip + {tsc_period}]",
    "    test rcx, rcx",
    "    jz 20f",
    "    rdtsc",
    "    shl rdx, 32",
    "    or rax, rdx",
    "    add rax, rcx",
    "    mov rdx, rax",
    "    shr rdx, 32",
    "    mov ecx, 0x6E0",
    "    wrmsr",
    "20:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    test byte ptr [rsp + 8], 3",
    "    jz 3f",
    "    swapgs",
    "3:",
    "    iretq",

    // 0x31: Wakeup-/Reschedule-IPI – reiner Zero-SIMD-Stub mit xAPIC/x2APIC-EOI.
    ".global irq_stub_ipi_resched",
    "irq_stub_ipi_resched:",
    "    push rax",
    "    push rcx",
    "    push rdx",
    "    test byte ptr [rsp + 32], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    lock add qword ptr [rip + {ipi_resched}], 1",
    "    cmp byte ptr [rip + {x2apic}], 0",
    "    je 10f",
    "    mov ecx, 0x80B",
    "    xor eax, eax",
    "    xor edx, edx",
    "    wrmsr",
    "    jmp 2f",
    "10:",
    "    mov rax, qword ptr [rip + {lapic_base}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov dword ptr [rax + 0xB0], 0",
    "2:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    test byte ptr [rsp + 8], 3",
    "    jz 3f",
    "    swapgs",
    "3:",
    "    iretq",

    // 0x32: Lazy-TLB-/Page-Table-Shootdown-IPI – reiner Zero-SIMD-Stub mit xAPIC/x2APIC-EOI.
    ".global irq_stub_ipi_tlb",
    "irq_stub_ipi_tlb:",
    "    push rax",
    "    push rcx",
    "    push rdx",
    "    test byte ptr [rsp + 32], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    lock add qword ptr [rip + {ipi_tlb}], 1",
    "    cmp byte ptr [rip + {x2apic}], 0",
    "    je 10f",
    "    mov ecx, 0x80B",
    "    xor eax, eax",
    "    xor edx, edx",
    "    wrmsr",
    "    jmp 2f",
    "10:",
    "    mov rax, qword ptr [rip + {lapic_base}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov dword ptr [rax + 0xB0], 0",
    "2:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    test byte ptr [rsp + 8], 3",
    "    jz 3f",
    "    swapgs",
    "3:",
    "    iretq",

    // 0xFF: Local-APIC-Spurious – KEIN EOI senden (Intel SDM Vol. 3A §10.9)!
    ".global irq_stub_apic_spurious",
    "irq_stub_apic_spurious:",
    "    test byte ptr [rsp + 8], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    lock add qword ptr [rip + {apic_spur}], 1",
    "    test byte ptr [rsp + 8], 3",
    "    jz 2f",
    "    swapgs",
    "2:",
    "    iretq",

    // 0xFE: Local-APIC-Error – ESR löschen + xAPIC/x2APIC-EOI senden.
    ".global irq_stub_apic_error",
    "irq_stub_apic_error:",
    "    push rax",
    "    push rcx",
    "    push rdx",
    "    test byte ptr [rsp + 32], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    lock add qword ptr [rip + {apic_err}], 1",
    "    cmp byte ptr [rip + {x2apic}], 0",
    "    je 10f",
    "    xor eax, eax",
    "    xor edx, edx",
    "    mov ecx, 0x828",
    "    wrmsr",
    "    mov ecx, 0x80B",
    "    wrmsr",
    "    jmp 3f",
    "10:",
    "    mov rax, qword ptr [rip + {lapic_base}]",
    "    test rax, rax",
    "    jz 3f",
    "    mov dword ptr [rax + 0x280], 0",
    "    mov dword ptr [rax + 0xB0], 0",
    "3:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    test byte ptr [rsp + 8], 3",
    "    jz 4f",
    "    swapgs",
    "4:",
    "    iretq",

    // 0x27 / 0x2F: Remappte Legacy-PIC-Spurious-IRQs – KEIN LAPIC-EOI senden!
    ".global irq_stub_pic_spurious",
    "irq_stub_pic_spurious:",
    "    test byte ptr [rsp + 8], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    lock add qword ptr [rip + {pic_spur}], 1",
    "    test byte ptr [rsp + 8], 3",
    "    jz 2f",
    "    swapgs",
    "2:",
    "    iretq",

    // 0x40..=0x4F: Reine Integer-PCI-IRQ-Stubs (0 berührte XMM/YMM-Register!).
    // Maskiert bei Level-Triggered INTx automatisch den I/O-APIC-Eintrag vor dem LAPIC-EOI.
    ".macro pci_irq_stub slot",
    ".global irq_stub_pci_\\slot",
    "irq_stub_pci_\\slot:",
    "    push rax",
    "    push rcx",
    "    push rdx",
    "    test byte ptr [rsp + 32], 3",
    "    jz 8f",
    "    swapgs",
    "8:",
    "    lock bts dword ptr [rip + {pci_pending}], \\slot",
    "    lea rax, [rip + {pci_counts}]",
    "    lock add qword ptr [rax + \\slot * 8], 1",
    "    lea rax, [rip + {pci_ioapic_base}]",
    "    mov rcx, qword ptr [rax + \\slot * 8]",
    "    test rcx, rcx",
    "    jz 1f",
    "    lea rax, [rip + {pci_ioapic_reg}]",
    "    mov edx, dword ptr [rax + \\slot * 4]",
    "    mov dword ptr [rcx + 0x00], edx",
    "    mov eax, dword ptr [rcx + 0x10]",
    "    or eax, 0x00010000",
    "    mov dword ptr [rcx + 0x10], eax",
    "1:",
    "    cmp byte ptr [rip + {x2apic}], 0",
    "    je 10f",
    "    mov ecx, 0x80B",
    "    xor eax, eax",
    "    xor edx, edx",
    "    wrmsr",
    "    jmp 2f",
    "10:",
    "    mov rax, qword ptr [rip + {lapic_base}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov dword ptr [rax + 0xB0], 0",
    "2:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    test byte ptr [rsp + 8], 3",
    "    jz 9f",
    "    swapgs",
    "9:",
    "    iretq",
    ".endm",
    "pci_irq_stub 0",
    "pci_irq_stub 1",
    "pci_irq_stub 2",
    "pci_irq_stub 3",
    "pci_irq_stub 4",
    "pci_irq_stub 5",
    "pci_irq_stub 6",
    "pci_irq_stub 7",
    "pci_irq_stub 8",
    "pci_irq_stub 9",
    "pci_irq_stub 10",
    "pci_irq_stub 11",
    "pci_irq_stub 12",
    "pci_irq_stub 13",
    "pci_irq_stub 14",
    "pci_irq_stub 15",

    ticks = sym TIMER_TICKS_MS,
    ipi_resched = sym IPI_RESCHED_COUNT,
    ipi_tlb = sym IPI_TLB_COUNT,
    lapic_base = sym crate::arch::apic::LAPIC_MMIO_BASE,
    x2apic = sym crate::arch::apic::X2APIC_ACTIVE,
    tsc_dl_active = sym crate::arch::timer::TSC_DEADLINE_ACTIVE,
    tsc_period = sym crate::arch::timer::TSC_TICKS_PER_MS,
    apic_spur = sym APIC_SPURIOUS_COUNT,
    apic_err = sym APIC_ERROR_COUNT,
    pic_spur = sym PIC_SPURIOUS_COUNT,
    pci_pending = sym PCI_IRQ_PENDING,
    pci_counts = sym PCI_IRQ_COUNTS,
    pci_ioapic_base = sym PCI_VEC_IOAPIC_BASE,
    pci_ioapic_reg = sym PCI_VEC_IOAPIC_REG,
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    fn irq_stub_apic_timer();
    fn irq_stub_ipi_resched();
    fn irq_stub_ipi_tlb();
    fn irq_stub_apic_spurious();
    fn irq_stub_apic_error();
    fn irq_stub_pic_spurious();
    fn irq_stub_pci_0();
    fn irq_stub_pci_1();
    fn irq_stub_pci_2();
    fn irq_stub_pci_3();
    fn irq_stub_pci_4();
    fn irq_stub_pci_5();
    fn irq_stub_pci_6();
    fn irq_stub_pci_7();
    fn irq_stub_pci_8();
    fn irq_stub_pci_9();
    fn irq_stub_pci_10();
    fn irq_stub_pci_11();
    fn irq_stub_pci_12();
    fn irq_stub_pci_13();
    fn irq_stub_pci_14();
    fn irq_stub_pci_15();
}

/// Registriert alle M5-/M6-Hardware-IRQ-Stubs (`0x27`, `0x2F`, `0x30`, `0x40..=0x4F`, `0xFE`, `0xFF`) in der IDT.
///
/// # Safety
/// Muss vor dem ersten `sti` nach [`idt::init`] aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn register_irq_handlers() {
    let pci_stubs: [unsafe extern "C" fn(); NUM_PCI_VECTORS] = [
        irq_stub_pci_0,
        irq_stub_pci_1,
        irq_stub_pci_2,
        irq_stub_pci_3,
        irq_stub_pci_4,
        irq_stub_pci_5,
        irq_stub_pci_6,
        irq_stub_pci_7,
        irq_stub_pci_8,
        irq_stub_pci_9,
        irq_stub_pci_10,
        irq_stub_pci_11,
        irq_stub_pci_12,
        irq_stub_pci_13,
        irq_stub_pci_14,
        irq_stub_pci_15,
    ];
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
            VEC_IPI_RESCHED,
            irq_stub_ipi_resched as *const () as usize as u64,
        );
        idt::set_irq_handler(VEC_IPI_TLB, irq_stub_ipi_tlb as *const () as usize as u64);
        for (i, &stub) in pci_stubs.iter().enumerate() {
            idt::set_irq_handler(VEC_PCI_BASE + i as u8, stub as *const () as usize as u64);
        }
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
