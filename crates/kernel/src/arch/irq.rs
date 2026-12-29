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
/// Ziel-`CR3` (`KERNEL_MASTER_PML4`) für aktive Lazy-TLB-Shootdowns via `VEC_IPI_TLB`.
#[no_mangle]
pub static TLB_SHOOTDOWN_CR3: AtomicU64 = AtomicU64::new(0);
/// Bitmaske der logischen CPUs, die beim `VEC_IPI_TLB` auf `TLB_SHOOTDOWN_CR3` umschalten sollen.
#[no_mangle]
pub static TLB_SHOOTDOWN_MASK: AtomicU32 = AtomicU32::new(0);
/// Bitmaske der logischen CPUs, die den Lazy-TLB-Shootdown bereits quittiert haben.
#[no_mangle]
pub static TLB_SHOOTDOWN_ACK: AtomicU32 = AtomicU32::new(0);
/// Aktiver FPU-Sicherungsmodus für den `0x30`-Ring-3-Preemption-Stub (`0=fxsave`, `1=xsave`, `2=xsaveopt`).
#[no_mangle]
pub static FPU_SAVE_MODE_CODE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
/// Registrierter Rust-Ring-3-Preemption-Handler (`fn(&mut ExceptionFrame) -> u64`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static RING3_PREEMPT_HANDLER: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

/// Registriert den Rust-Dispatcher für präemptive Ring-3-Timer-Unterbrechungen (`0x30`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn set_ring3_preempt_handler(handler: fn(&mut crate::arch::exceptions::ExceptionFrame) -> u64) {
    RING3_PREEMPT_HANDLER.store(handler as usize, Ordering::SeqCst);
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub fn set_ring3_preempt_handler(
    _handler: fn(&mut crate::arch::exceptions::ExceptionFrame) -> u64,
) {
}

/// Rust-Trampolin für präemptive Ring-3-Unterbrechungen aus `irq_stub_apic_timer` (`0x30`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[no_mangle]
pub extern "sysv64" fn rust_ring3_preempt_dispatch(
    frame: &mut crate::arch::exceptions::ExceptionFrame,
) -> u64 {
    let ptr = RING3_PREEMPT_HANDLER.load(Ordering::Acquire);
    if ptr == 0 {
        return 0;
    }
    // SAFETY: `set_ring3_preempt_handler` speichert nur gültige Funktionszeiger.
    let handler: fn(&mut crate::arch::exceptions::ExceptionFrame) -> u64 =
        unsafe { core::mem::transmute(ptr) };
    handler(frame)
}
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
#[allow(dead_code)]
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
    // 0x30: Local-APIC-Timer (1000 Hz) – inkrementiert TIMER_TICKS_MS (nur auf BSP!),
    // sendet xAPIC/x2APIC EOI, bewaffnet bei `IA32_TSC_DEADLINE` die nächste `1-ms`-Deadline
    // neu und präemptiert bei abgelaufenem Quantum sauber aus Ring 3 (`CS & 3 == 3`).
    // Im Ring-0-Fastpath werden 0 XMM/YMM-Register berührt!
    ".global irq_stub_apic_timer",
    "irq_stub_apic_timer:",
    "    push rax",
    "    push rcx",
    "    push rdx",
    "    test byte ptr [rsp + 32], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    cmp dword ptr gs:[20], 0",
    "    jne 11f",
    "    lock add qword ptr [rip + {ticks}], 1",
    "11:",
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
    // Ring-0-Herkunft -> schneller Zero-SIMD-Rückweg (kein swapgs!).
    "    test byte ptr [rsp + 32], 3",
    "    jz 3f",
    // Ring-3-Herkunft (`GS_BASE` zeigt auf PerCpuSyscallData!):
    "    cmp dword ptr gs:[32], 0",
    "    jne 40f",
    "    mov eax, dword ptr gs:[24]",
    "    test eax, eax",
    "    jz 30f",
    "    mov ecx, dword ptr gs:[28]",
    "    cmp eax, ecx",
    "    jbe 40f",
    "    sub eax, ecx",
    "    mov dword ptr gs:[24], eax",
    "30:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    swapgs",
    "    iretq",
    "3:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    iretq",
    // 40: Präemptiver Ring-3-Quantum-Cut! Hardware-Frame sauber als `ExceptionFrame` ablegen.
    // `GS_BASE` zeigt weiterhin auf `PerCpuSyscallData`.
    "40:",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    push 0",
    "    push 0x30",
    "    push rax",
    "    push rbx",
    "    push rcx",
    "    push rdx",
    "    push rsi",
    "    push rdi",
    "    push rbp",
    "    push r8",
    "    push r9",
    "    push r10",
    "    push r11",
    "    push r12",
    "    push r13",
    "    push r14",
    "    push r15",
    // FPU/SIMD-Zustand des unterbrochenen Ring-3-Prozesses VOR jedem Rust-Code sichern!
    "    mov rdi, qword ptr gs:[40]",
    "    test rdi, rdi",
    "    jz 43f",
    "    call {save_fpu_stub}",
    "43:",
    "    mov rdi, rsp",
    "    mov rbx, rsp",
    "    and rsp, -16",
    "    call rust_ring3_preempt_dispatch",
    "    mov rsp, rbx",
    // rax == 0 -> Rückkehr nach Ring 3 (swapgs!); rax == 1 -> Rückkehr nach Ring 0 (kein swapgs!).
    "    test rax, rax",
    "    jnz 44f",
    "    swapgs",
    "44:",
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop r11",
    "    pop r10",
    "    pop r9",
    "    pop r8",
    "    pop rbp",
    "    pop rdi",
    "    pop rsi",
    "    pop rdx",
    "    pop rcx",
    "    pop rbx",
    "    pop rax",
    "    add rsp, 16",
    "    iretq",

    // 0x31: Wakeup-/Reschedule-IPI – setzt preempt_flag + xAPIC/x2APIC-EOI (0 SIMD!).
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
    "    mov dword ptr gs:[32], 1",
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

    // 0x32: Lazy-TLB-/Page-Table-Shootdown-IPI – lädt bei Treffer CR3 auf KERNEL_MASTER_PML4 um
    // und quittiert atomar in TLB_SHOOTDOWN_ACK (0 SIMD, 0 Locks!).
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
    "    mov ecx, dword ptr gs:[20]",
    "    mov eax, dword ptr [rip + {tlb_mask}]",
    "    bt eax, ecx",
    "    jnc 15f",
    "    mov rax, qword ptr [rip + {tlb_cr3}]",
    "    test rax, rax",
    "    jz 14f",
    "    mov cr3, rax",
    "14:",
    "    lock bts dword ptr [rip + {tlb_ack}], ecx",
    "15:",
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
    tlb_cr3 = sym TLB_SHOOTDOWN_CR3,
    tlb_mask = sym TLB_SHOOTDOWN_MASK,
    tlb_ack = sym TLB_SHOOTDOWN_ACK,
    save_fpu_stub = sym irq_save_fpu_stub,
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

// Auf `target-a1181` (Core 2 Duo) physisch 0 `xsave*`-Opcodes — ausschließlich `fxsave64`!
#[cfg(all(target_arch = "x86_64", target_os = "none", feature = "target-a1181"))]
core::arch::global_asm!(
    ".global irq_save_fpu_stub",
    "irq_save_fpu_stub:",
    "    fxsave64 [rdi]",
    "    ret",
);

#[cfg(all(
    target_arch = "x86_64",
    target_os = "none",
    not(feature = "target-a1181")
))]
core::arch::global_asm!(
    ".global irq_save_fpu_stub",
    "irq_save_fpu_stub:",
    "    mov al, byte ptr [rip + {fpu_mode}]",
    "    cmp al, 2",
    "    je 2f",
    "    cmp al, 1",
    "    je 1f",
    "    fxsave64 [rdi]",
    "    ret",
    "1:",
    "    mov eax, 7",
    "    xor edx, edx",
    "    xsave64 [rdi]",
    "    ret",
    "2:",
    "    mov eax, 7",
    "    xor edx, edx",
    "    xsaveopt64 [rdi]",
    "    ret",
    fpu_mode = sym FPU_SAVE_MODE_CODE,
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    fn irq_save_fpu_stub();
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
