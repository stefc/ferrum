//! Schneller `x86_64` `SYSCALL`/`SYSRET`-Eintritts-/Austrittspfad mit `SWAPGS` und
//! kanonischem `SYSRET`-Guard.
//!
//! **Invariante für `SWAPGS` (`exceptions.rs`, `irq.rs` & `syscall.rs` konsistent):**
//! - **In Ring 0:** `IA32_GS_BASE` zeigt stets auf `&PER_CPU_SYSCALL_DATA`, während
//!   `IA32_KERNEL_GS_BASE` die User-`GS.base` (standardmäßig `0`) hält.
//! - **In Ring 3:** `IA32_GS_BASE` hält die User-`GS.base` (`0`), während `IA32_KERNEL_GS_BASE`
//!   auf `&PER_CPU_SYSCALL_DATA` zeigt.
//! - Jeder Ring-3 ↔ Ring-0-Übergang (`SYSCALL`/`SYSRET`, Ring-3-Exception/-IRQ, erstmaliger
//!   `enter_user_mode`) führt genau ein `swapgs` aus.
//!
//! **Kanonischer `SYSRET`-Schutz:** Vor `sysretq` prüfen sowohl Rust ([`is_safe_for_sysret`])
//! als auch der ASM-Fastpath (`shr rax, 47`), dass `user_rip` (`RCX`) und `user_rsp` strikt
//! `< 0x0000_8000_0000_0000` liegen (verhindert `#GP` in Ring 0 mit User-`RSP` / `CVE-2012-0217`).
//! Bei Verstoß erfolgt die Rückkehr sicher über `iretq` auf dem Kernel-Stack.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use core::sync::atomic::{AtomicUsize, Ordering};

use super::gdt::{KERNEL_CODE_SELECTOR, KERNEL_DATA_SELECTOR};

/// `IA32_EFER` MSR (`SCE = Bit 0`, `LME = Bit 8`, `NXE = Bit 11`).
pub const MSR_EFER: u32 = 0xC000_0080;
/// `IA32_STAR` MSR (`[47:32] = SYSCALL CS`, `[63:48] = SYSRET Basis`).
pub const MSR_STAR: u32 = 0xC000_0081;
/// `IA32_LSTAR` MSR (64-Bit-`SYSCALL`-Einsprungadresse).
pub const MSR_LSTAR: u32 = 0xC000_0082;
/// `IA32_CSTAR` MSR (32-Bit-Kompatibilitäts-Einsprung, ungenutzt = `0`).
pub const MSR_CSTAR: u32 = 0xC000_0083;
/// `IA32_SFMASK` MSR (`RFLAGS`-Bits, die `SYSCALL` atomar löscht).
pub const MSR_SFMASK: u32 = 0xC000_0084;
/// `IA32_GS_BASE` MSR.
pub const MSR_GS_BASE: u32 = 0xC000_0101;
/// `IA32_KERNEL_GS_BASE` MSR (Zielsatz für `swapgs`).
pub const MSR_KERNEL_GS_BASE: u32 = 0xC000_0102;

/// Obere exklusive Grenze kanonischer Lower-Half-User-Adressen (`2^47`).
pub const USER_CANONICAL_LIMIT: u64 = 0x0000_8000_0000_0000;

/// `RFLAGS.TF` (Trap Flag, Bit 8).
pub const RFLAGS_TF: u64 = 1 << 8;
/// `RFLAGS.IF` (Interrupt Enable Flag, Bit 9).
pub const RFLAGS_IF: u64 = 1 << 9;
/// `RFLAGS.DF` (Direction Flag, Bit 10).
pub const RFLAGS_DF: u64 = 1 << 10;
/// `RFLAGS.IOPL` (Bits 12..=13).
pub const RFLAGS_IOPL_MASK: u64 = 3 << 12;
/// `RFLAGS.NT` (Nested Task, Bit 14).
pub const RFLAGS_NT: u64 = 1 << 14;
/// `RFLAGS.VM` (Virtual 8086 Mode, Bit 17).
pub const RFLAGS_VM: u64 = 1 << 17;
/// `RFLAGS.AC` (Alignment Check / `SMAP`-Override, Bit 18 — zwingend löschen bei `SYSCALL`!).
pub const RFLAGS_AC: u64 = 1 << 18;
/// `RFLAGS`-Bit 1 (architektonisch immer `1`).
pub const RFLAGS_RESERVED1: u64 = 1 << 1;

/// Verbotene privilegierte/unsichere `RFLAGS`-Bits bei Rückkehr nach Ring 3.
const FORBIDDEN_USER_RFLAGS: u64 = RFLAGS_TF | RFLAGS_IOPL_MASK | RFLAGS_NT | RFLAGS_VM | RFLAGS_AC;

/// Standard-`RFLAGS` für neu gestartete Ring-3-Prozesse (`IF = 1`, Bit 1 = `1`).
#[allow(dead_code)]
pub const DEFAULT_USER_RFLAGS: u64 = RFLAGS_IF | RFLAGS_RESERVED1;

/// Berechnet den architektonischen `IA32_STAR`-Wert (`[47:32] = 0x0008`, `[63:48] = 0x0010`).
pub const fn star_msr_value() -> u64 {
    ((KERNEL_DATA_SELECTOR as u64) << 48) | ((KERNEL_CODE_SELECTOR as u64) << 32)
}

/// Berechnet den `IA32_SFMASK`-Wert: löscht `IF | DF | TF | AC` atomar beim `SYSCALL`-Eintritt.
pub const fn sfmask_msr_value() -> u64 {
    RFLAGS_IF | RFLAGS_DF | RFLAGS_TF | RFLAGS_AC
}

/// Prüft, ob `(user_rip, user_rsp, user_rflags)` sicher über `sysretq` nach Ring 3 zurückkehren
/// dürfen (kanonische Lower-Half `< 0x0000_8000_0000_0000`, `IF=1`, kein `IOPL`/`TF`/`NT`/`VM`/`AC`).
#[inline]
pub const fn is_safe_for_sysret(user_rip: u64, user_rsp: u64, user_rflags: u64) -> bool {
    user_rip < USER_CANONICAL_LIMIT
        && user_rsp < USER_CANONICAL_LIMIT
        && (user_rflags & RFLAGS_IF) != 0
        && (user_rflags & FORBIDDEN_USER_RFLAGS) == 0
}

/// Bereinigt User-`RFLAGS` für die Rückkehr nach Ring 3 (`IF=1`, Bit 1=`1`, keine privilegierten Bits).
#[inline]
pub const fn sanitize_user_rflags(rflags: u64) -> u64 {
    (rflags & !FORBIDDEN_USER_RFLAGS) | RFLAGS_IF | RFLAGS_RESERVED1
}

/// Per-CPU-Syscall- und Preemption-Arbeitsbereich (erreichbar über `gs:[offset]` im Ring-0-Fastpath).
#[repr(C, align(64))]
pub struct PerCpuSyscallData {
    /// Offset `0`: Per-Prozess Kernel-Syscall-Stack-Top (`rsp0`, 16-Byte-aligned).
    pub kernel_rsp: u64,
    /// Offset `8`: Temporäre Ablage für den User-`RSP` während des `SYSCALL`-Prologs.
    pub user_rsp_scratch: u64,
    /// Offset `16`: Gepackte aktuelle `ProcessId` (`(generation << 16) | slot`), `0` im Kernel-Idle.
    pub current_pid_raw: u32,
    /// Offset `20`: Logische CPU-ID (`0 = BSP`, `1..=7 = AP1..AP7`).
    pub cpu_id: u32,
    /// Offset `24`: Verbleibende SMT-skalierte Quantum-Subticks (`0` = Preemption aus).
    pub quantum_subticks_left: u32,
    /// Offset `28`: Tick-Kosten (`2` allein auf physischem Kern, `1` bei aktivem HT-Sibling).
    pub sibling_idle_cost: u32,
    /// Offset `32`: Sofort-Preempt-Flag (gesetzt durch `VEC_IPI_RESCHED` / `0x31`).
    pub preempt_flag: u32,
    /// Offset `36`: Ausrichtungs-Padding.
    pub _pad36: u32,
    /// Offset `40`: Virtuelle Adresse des 64-B-aligned FPU-Bereichs des laufenden Ring-3-Prozesses (`0` = inaktiv).
    pub current_fpu_virt: u64,
}

impl PerCpuSyscallData {
    pub const fn new(cpu_id: u32) -> Self {
        Self {
            kernel_rsp: 0,
            user_rsp_scratch: 0,
            current_pid_raw: 0,
            cpu_id,
            quantum_subticks_left: 0,
            sibling_idle_cost: 2,
            preempt_flag: 0,
            _pad36: 0,
            current_fpu_virt: 0,
        }
    }
}

/// Vollständiger Register-Frame auf dem Kernel-Stack bei `SYSCALL`-Eintritt (`16 × 8 = 128 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SyscallFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r11: u64,
    pub rcx: u64,
    pub r9: u64,
    pub r8: u64,
    pub r10: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rax: u64,
    pub user_rsp: u64,
}

/// Rückkehrmodus von [`rust_syscall_dispatch`] an den ASM-Epilog.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SyscallReturnMode {
    /// Schneller `sysretq`-Austritt (wird im ASM erneut gegen `< 0x0000_8000_0000_0000` geprüft).
    SysretUser = 0,
    /// Sicherer `iretq`-Austritt nach Ring 3 (z. B. nach Guard-Verstoß oder Kontextwechsel).
    IretqUser = 1,
    /// Rückkehr in Ring-0-Supervisor-Kontext (ohne `swapgs`, `CS=0x08`/`SS=0x10` aus `SyscallFrame`).
    ReturnToRing0 = 2,
}

/// Signatur des registrierbaren Rust-Syscall-Dispatchers (ab Phase 4 verdrahtet).
pub type SyscallDispatcherFn = fn(&mut SyscallFrame) -> SyscallReturnMode;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MAX_AP_SLOTS: usize = 7;

static mut BSP_PER_CPU: PerCpuSyscallData = PerCpuSyscallData::new(0);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static mut AP_PER_CPU: [PerCpuSyscallData; MAX_AP_SLOTS] = [
    PerCpuSyscallData::new(1),
    PerCpuSyscallData::new(2),
    PerCpuSyscallData::new(3),
    PerCpuSyscallData::new(4),
    PerCpuSyscallData::new(5),
    PerCpuSyscallData::new(6),
    PerCpuSyscallData::new(7),
];

/// Liefert einen mutablen Zeiger auf den `PerCpuSyscallData`-Block von `cpu_idx`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
fn per_cpu_ptr(cpu_idx: usize) -> *mut PerCpuSyscallData {
    if cpu_idx == 0 {
        core::ptr::addr_of_mut!(BSP_PER_CPU)
    } else if cpu_idx <= MAX_AP_SLOTS {
        unsafe { core::ptr::addr_of_mut!(AP_PER_CPU[cpu_idx - 1]) }
    } else {
        core::ptr::addr_of_mut!(BSP_PER_CPU)
    }
}

/// Liest die logische CPU-ID des aktuell ausführenden Kerns aus `gs:[20]` (0..=7).
#[inline]
pub fn current_cpu_id() -> usize {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let id: u32;
        unsafe {
            core::arch::asm!(
                "mov {out:e}, dword ptr gs:[20]",
                out = out(reg) id,
                options(nomem, nostack, preserves_flags)
            );
        }
        (id as usize).min(MAX_AP_SLOTS)
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        0
    }
}

/// Konfiguriert das Timer-Quantum (`subticks`, `cost`, `fpu_virt`) im Per-CPU-Block.
#[allow(dead_code)]
pub fn arm_preempt_state(
    cpu_idx: usize,
    subticks_left: u32,
    sibling_idle_cost: u32,
    fpu_virt: u64,
) {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        let ptr = per_cpu_ptr(cpu_idx);
        (*ptr).quantum_subticks_left = subticks_left;
        (*ptr).sibling_idle_cost = sibling_idle_cost.clamp(1, 2);
        (*ptr).preempt_flag = 0;
        (*ptr).current_fpu_virt = fpu_virt;
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    let _ = (cpu_idx, subticks_left, sibling_idle_cost, fpu_virt);
}

/// Löscht und liefert das `preempt_flag` des angegebenen Kerns (`gs:[32]`).
#[allow(dead_code)]
pub fn take_preempt_flag(cpu_idx: usize) -> bool {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        let ptr = per_cpu_ptr(cpu_idx);
        let was = (*ptr).preempt_flag != 0;
        (*ptr).preempt_flag = 0;
        was
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = cpu_idx;
        false
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static SYSCALL_DISPATCHER: AtomicUsize = AtomicUsize::new(0);

/// Registriert den Rust-Syscall-Dispatcher für `syscall_entry_asm`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub fn set_dispatcher(handler: SyscallDispatcherFn) {
    SYSCALL_DISPATCHER.store(handler as usize, Ordering::SeqCst);
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub fn set_dispatcher(_handler: SyscallDispatcherFn) {}

/// Aktualisiert den per-Prozess Kernel-Syscall-Stack (`kernel_rsp`) auf dem laufenden Kern
/// sowie synchron `TSS.rsp0`.
#[allow(dead_code)]
pub fn set_kernel_rsp(rsp0: u64) {
    let cpu = current_cpu_id();
    set_kernel_rsp_for_cpu(cpu, rsp0);
}

/// Aktualisiert `kernel_rsp` und `TSS.rsp0` gezielt für `cpu_idx`.
#[allow(dead_code)]
pub fn set_kernel_rsp_for_cpu(cpu_idx: usize, rsp0: u64) {
    let aligned = rsp0 & !0xFu64;
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        (*per_cpu_ptr(cpu_idx)).kernel_rsp = aligned;
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    unsafe {
        (*core::ptr::addr_of_mut!(BSP_PER_CPU)).kernel_rsp = aligned;
    }
    super::gdt::set_kernel_rsp0_for_cpu(cpu_idx, aligned);
}

/// Setzt die gepackte aktive `ProcessId` im Per-CPU-Block des laufenden Kerns (`0` = Idle).
#[allow(dead_code)]
pub fn set_current_pid_raw(pid_raw: u32) {
    let cpu = current_cpu_id();
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        (*per_cpu_ptr(cpu)).current_pid_raw = pid_raw;
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = cpu;
        unsafe {
            (*core::ptr::addr_of_mut!(BSP_PER_CPU)).current_pid_raw = pid_raw;
        }
    }
}

/// Liest die gepackte aktive `ProcessId` aus dem Per-CPU-Block des laufenden Kerns.
#[allow(dead_code)]
pub fn current_pid_raw() -> u32 {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        (*per_cpu_ptr(current_cpu_id())).current_pid_raw
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    unsafe {
        (*core::ptr::addr_of!(BSP_PER_CPU)).current_pid_raw
    }
}

/// Schreibt einen 64-Bit-MSR (`wrmsr`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn write_msr(msr: u32, val: u64) {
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

/// Liest einen 64-Bit-MSR (`rdmsr`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn read_msr(msr: u32) -> u64 {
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

/// Programmiert `EFER.SCE`, `STAR`, `LSTAR`, `CSTAR`, `SFMASK` sowie `GS_BASE`/`KERNEL_GS_BASE`
/// auf dem aktuellen Kern.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
unsafe fn init_cpu_msrs(per_cpu_addr: u64) {
    unsafe {
        let efer = read_msr(MSR_EFER);
        write_msr(MSR_EFER, efer | 1); // EFER.SCE = 1
        write_msr(MSR_STAR, star_msr_value());
        write_msr(MSR_LSTAR, syscall_entry_asm as *const () as usize as u64);
        write_msr(MSR_CSTAR, 0);
        write_msr(MSR_SFMASK, sfmask_msr_value());
        // Ring-0-Invariante: `GS_BASE` = Kernel-Per-CPU, `KERNEL_GS_BASE` = User-GS (0).
        write_msr(MSR_GS_BASE, per_cpu_addr);
        write_msr(MSR_KERNEL_GS_BASE, 0);
    }
}

/// Initialisiert `SYSCALL`/`SYSRET`-MSRs und `PerCpuSyscallData` auf dem `BSP`.
///
/// # Safety
/// Darf nur einmalig im Ring-0-Modus nach `gdt::init()` bei `cli` aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_bsp() {
    extern "C" {
        static __stack_top: u8;
    }
    let default_rsp = (core::ptr::addr_of!(__stack_top) as u64) & !0xFu64;
    unsafe {
        let ptr = core::ptr::addr_of_mut!(BSP_PER_CPU);
        (*ptr).kernel_rsp = default_rsp;
        (*ptr).user_rsp_scratch = 0;
        (*ptr).current_pid_raw = 0;
        (*ptr).cpu_id = 0;
        super::gdt::set_kernel_rsp0(default_rsp);
        init_cpu_msrs(ptr as u64);
    }
}

/// Host-No-Op-Stub für [`init_bsp`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn init_bsp() {}

/// Initialisiert `SYSCALL`/`SYSRET`-MSRs und `PerCpuSyscallData` auf `AP_{cpu_idx}` (`1..=7`).
///
/// # Safety
/// Darf ausschließlich auf `AP_{cpu_idx}` nach `gdt::init_ap(cpu_idx, ...)` bei `cli` aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_ap(cpu_idx: usize) {
    if cpu_idx == 0 || cpu_idx > MAX_AP_SLOTS {
        return;
    }
    let cur_rsp: u64;
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) cur_rsp, options(nomem, nostack, preserves_flags));
        let ptr = per_cpu_ptr(cpu_idx);
        (*ptr).kernel_rsp = cur_rsp & !0xFu64;
        (*ptr).user_rsp_scratch = 0;
        (*ptr).current_pid_raw = 0;
        (*ptr).cpu_id = cpu_idx as u32;
        (*ptr).quantum_subticks_left = 0;
        (*ptr).sibling_idle_cost = 2;
        (*ptr).preempt_flag = 0;
        (*ptr).current_fpu_virt = 0;
        init_cpu_msrs(ptr as u64);
    }
}

/// Host-No-Op-Stub für [`init_ap`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn init_ap(_cpu_idx: usize) {}

/// Zentraler Rust-Syscall-Einstieg, aufgerufen von `syscall_entry_asm`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[no_mangle]
pub extern "sysv64" fn rust_syscall_dispatch(frame: &mut SyscallFrame) -> u64 {
    let ptr = SYSCALL_DISPATCHER.load(Ordering::Acquire);
    let mode = if ptr != 0 {
        // SAFETY: `set_dispatcher` speichert ausschließlich gültige Funktionszeiger.
        let dispatch: SyscallDispatcherFn = unsafe { core::mem::transmute(ptr) };
        dispatch(frame)
    } else {
        // Solange Phase 4 noch keinen Dispatcher registriert hat: `-3` (`InvalidArgs`).
        frame.rax = (-3i64) as u64;
        SyscallReturnMode::SysretUser
    };

    match mode {
        SyscallReturnMode::ReturnToRing0 => SyscallReturnMode::ReturnToRing0 as u64,
        SyscallReturnMode::IretqUser => {
            frame.r11 = sanitize_user_rflags(frame.r11);
            SyscallReturnMode::IretqUser as u64
        }
        SyscallReturnMode::SysretUser => {
            frame.r11 = sanitize_user_rflags(frame.r11);
            if is_safe_for_sysret(frame.rcx, frame.user_rsp, frame.r11) {
                SyscallReturnMode::SysretUser as u64
            } else {
                // Schutz gegen nicht-kanonischen/Higher-Half-`RCX` oder `RSP`:
                // Niemals `sysretq` ausführen -> sicherer `iretq`-Fallback!
                SyscallReturnMode::IretqUser as u64
            }
        }
    }
}

// Reiner Integer-`global_asm!`-Fastpath für `SYSCALL`/`SYSRET` (0 berührte XMM/YMM-Register!).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    ".global syscall_entry_asm",
    "syscall_entry_asm:",
    // IF, DF, TF, AC sind durch IA32_SFMASK bereits gelöscht.
    "    swapgs",
    "    mov qword ptr gs:[8], rsp",
    "    mov rsp, qword ptr gs:[0]",
    // SyscallFrame (16 * 8 = 128 B) auf dem Kernel-Stack aufbauen.
    "    push qword ptr gs:[8]", // [120] user_rsp
    "    push rax",              // [112] rax
    "    push rdi",              // [104] rdi
    "    push rsi",              // [96]  rsi
    "    push rdx",              // [88]  rdx
    "    push r10",              // [80]  r10
    "    push r8",               // [72]  r8
    "    push r9",               // [64]  r9
    "    push rcx",              // [56]  rcx (User RIP)
    "    push r11",              // [48]  r11 (User RFLAGS)
    "    push rbx",              // [40]  rbx
    "    push rbp",              // [32]  rbp
    "    push r12",              // [24]  r12
    "    push r13",              // [16]  r13
    "    push r14",              // [8]   r14
    "    push r15",              // [0]   r15
    "    mov rdi, rsp",
    "    mov rbx, rsp",
    "    and rsp, -16",
    "    call rust_syscall_dispatch",
    "    mov rsp, rbx",
    "    cli",
    // RAX == 2 -> Rückkehr in Ring-0-Supervisor-Kontext (ohne swapgs).
    "    cmp rax, 2",
    "    je 4f",
    // RAX != 0 -> erzwungener IRETQ-Pfad nach Ring 3.
    "    test rax, rax",
    "    jnz 3f",
    // Defense-in-Depth im ASM: kanonischer Lower-Half-Check vor `sysretq`!
    "    mov rax, qword ptr [rsp + 56]",
    "    shr rax, 47",
    "    jnz 3f",
    "    mov rax, qword ptr [rsp + 120]",
    "    shr rax, 47",
    "    jnz 3f",
    // Schneller, kanonisch geprüfter SYSRET-Pfad:
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop rbp",
    "    pop rbx",
    "    pop r11",
    "    pop rcx",
    "    pop r9",
    "    pop r8",
    "    pop r10",
    "    pop rdx",
    "    pop rsi",
    "    pop rdi",
    "    pop rax",
    "    pop rsp",
    "    swapgs",
    "    sysretq",
    // 3: Sicherer IRETQ-Pfad nach Ring 3 (CS=0x23, SS=0x1B, swapgs).
    "3:",
    "    mov qword ptr [rsp - 8], 0x1B",
    "    mov rax, qword ptr [rsp + 120]",
    "    mov qword ptr [rsp - 16], rax",
    "    mov rax, qword ptr [rsp + 48]",
    "    mov qword ptr [rsp - 24], rax",
    "    mov qword ptr [rsp - 32], 0x23",
    "    mov rax, qword ptr [rsp + 56]",
    "    mov qword ptr [rsp - 40], rax",
    "    mov r15, qword ptr [rsp + 0]",
    "    mov r14, qword ptr [rsp + 8]",
    "    mov r13, qword ptr [rsp + 16]",
    "    mov r12, qword ptr [rsp + 24]",
    "    mov rbp, qword ptr [rsp + 32]",
    "    mov rbx, qword ptr [rsp + 40]",
    "    mov r11, qword ptr [rsp + 48]",
    "    mov rcx, qword ptr [rsp + 56]",
    "    mov r9,  qword ptr [rsp + 64]",
    "    mov r8,  qword ptr [rsp + 72]",
    "    mov r10, qword ptr [rsp + 80]",
    "    mov rdx, qword ptr [rsp + 88]",
    "    mov rsi, qword ptr [rsp + 96]",
    "    mov rdi, qword ptr [rsp + 104]",
    "    mov rax, qword ptr [rsp + 112]",
    "    sub rsp, 40",
    "    swapgs",
    "    iretq",
    // 4: Rückkehr in Ring-0-Kontext (CS=0x08, SS=0x10, KEIN swapgs!).
    "4:",
    "    mov qword ptr [rsp - 8], 0x10",
    "    mov rax, qword ptr [rsp + 120]",
    "    mov qword ptr [rsp - 16], rax",
    "    mov rax, qword ptr [rsp + 48]",
    "    mov qword ptr [rsp - 24], rax",
    "    mov qword ptr [rsp - 32], 0x08",
    "    mov rax, qword ptr [rsp + 56]",
    "    mov qword ptr [rsp - 40], rax",
    "    mov r15, qword ptr [rsp + 0]",
    "    mov r14, qword ptr [rsp + 8]",
    "    mov r13, qword ptr [rsp + 16]",
    "    mov r12, qword ptr [rsp + 24]",
    "    mov rbp, qword ptr [rsp + 32]",
    "    mov rbx, qword ptr [rsp + 40]",
    "    mov r11, qword ptr [rsp + 48]",
    "    mov rcx, qword ptr [rsp + 56]",
    "    mov r9,  qword ptr [rsp + 64]",
    "    mov r8,  qword ptr [rsp + 72]",
    "    mov r10, qword ptr [rsp + 80]",
    "    mov rdx, qword ptr [rsp + 88]",
    "    mov rsi, qword ptr [rsp + 96]",
    "    mov rdi, qword ptr [rsp + 104]",
    "    mov rax, qword ptr [rsp + 112]",
    "    sub rsp, 40",
    "    iretq",
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    fn syscall_entry_asm();
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn canonical_sysret_guard_rejects_higher_half_and_noncanonical_rcx() {
        let valid_rsp = 0x0000_7FFF_FFFF_E000;
        let valid_rip = 0x0000_0000_0040_1000;
        let valid_rflags = DEFAULT_USER_RFLAGS;

        // Gültige kanonische Lower-Half-Adressen passieren den Guard.
        assert!(is_safe_for_sysret(valid_rip, valid_rsp, valid_rflags));
        assert!(is_safe_for_sysret(
            0x0000_7FFF_FFFF_FFFF,
            0x0000_7FFF_FFFF_FFF0,
            valid_rflags
        ));

        // Higher-Half-Kernel-Adresse (z. B. Kernel-Entry) strikt ablehnen!
        assert!(!is_safe_for_sysret(
            0xFFFF_FFFF_8400_0000,
            valid_rsp,
            valid_rflags
        ));
        assert!(!is_safe_for_sysret(
            valid_rip,
            0xFFFF_8000_0400_0000,
            valid_rflags
        ));

        // Erste nicht-kanonische Grenze (`0x0000_8000_0000_0000`) strikt ablehnen!
        assert!(!is_safe_for_sysret(
            0x0000_8000_0000_0000,
            valid_rsp,
            valid_rflags
        ));
        assert!(!is_safe_for_sysret(
            valid_rip,
            0x0000_8000_0000_0000,
            valid_rflags
        ));

        // Unsichere RFLAGS (IF=0, IOPL!=0, TF=1, AC=1) strikt ablehnen!
        assert!(!is_safe_for_sysret(valid_rip, valid_rsp, RFLAGS_RESERVED1));
        assert!(!is_safe_for_sysret(
            valid_rip,
            valid_rsp,
            valid_rflags | RFLAGS_IOPL_MASK
        ));
        assert!(!is_safe_for_sysret(
            valid_rip,
            valid_rsp,
            valid_rflags | RFLAGS_TF
        ));
        assert!(!is_safe_for_sysret(
            valid_rip,
            valid_rsp,
            valid_rflags | RFLAGS_AC
        ));

        // sanitize_user_rflags entfernt alle privilegierten Flags und garantiert IF=1.
        let dirty = RFLAGS_IOPL_MASK | RFLAGS_TF | RFLAGS_AC | RFLAGS_NT | RFLAGS_VM;
        let clean = sanitize_user_rflags(dirty);
        assert!(is_safe_for_sysret(valid_rip, valid_rsp, clean));
    }

    #[test]
    fn syscall_frame_and_per_cpu_offsets_match_asm() {
        // Exakte Offsets, die `syscall_entry_asm` per `[gs:0]`, `[gs:8]`, `[rsp+56]` etc. nutzt.
        assert_eq!(offset_of!(PerCpuSyscallData, kernel_rsp), 0);
        assert_eq!(offset_of!(PerCpuSyscallData, user_rsp_scratch), 8);
        assert_eq!(offset_of!(PerCpuSyscallData, current_pid_raw), 16);
        assert_eq!(offset_of!(PerCpuSyscallData, cpu_id), 20);
        assert_eq!(offset_of!(PerCpuSyscallData, quantum_subticks_left), 24);
        assert_eq!(offset_of!(PerCpuSyscallData, sibling_idle_cost), 28);
        assert_eq!(offset_of!(PerCpuSyscallData, preempt_flag), 32);
        assert_eq!(offset_of!(PerCpuSyscallData, current_fpu_virt), 40);

        assert_eq!(size_of::<SyscallFrame>(), 128);
        assert_eq!(offset_of!(SyscallFrame, r15), 0);
        assert_eq!(offset_of!(SyscallFrame, r11), 48);
        assert_eq!(offset_of!(SyscallFrame, rcx), 56);
        assert_eq!(offset_of!(SyscallFrame, rax), 112);
        assert_eq!(offset_of!(SyscallFrame, user_rsp), 120);

        assert_eq!(star_msr_value(), 0x0010_0008_0000_0000);
        assert_eq!(
            sfmask_msr_value(),
            RFLAGS_IF | RFLAGS_DF | RFLAGS_TF | RFLAGS_AC
        );
    }
}
