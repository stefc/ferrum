//! Exception-Stubs (`0..=31`), einheitlicher `ExceptionFrame` und `#PF`-Dekodierung.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Einheitlicher Register- und CPU-Frame, der von den `global_asm!`-Stubs
/// an den Rust-Exception-Dispatcher übergeben wird.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ExceptionFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

/// Schweregrad einer Exception oder eines Kernel-Fehlers für die zentrale Status-Krabbe.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorSeverity {
    /// Leicht / abfangbar / diagnostisch (`#BP`, `#DB`, `#OF`, `#BR`, `#NM`, `#DE`).
    InfoBlue,
    /// Warnung / Software-Fehler (`panic!`, `#UD`, `#AC`, `#XM`, `#MF`).
    WarnYellow,
    /// Kritisch / fatal (`#PF`, `#GP`, `#SS`, `#TS`, `#NP`, `#DF`, `#MC`).
    CriticalPurple,
}

impl ErrorSeverity {
    /// RGB-Ziel-Tint-Farbe für die zentrale Krabbe (`logo_crab`-Sprite).
    pub const fn tint_rgb(self) -> (u8, u8, u8) {
        match self {
            Self::InfoBlue => (0x38, 0xB6, 0xFF),
            Self::WarnYellow => (0xFF, 0xD4, 0x3B),
            Self::CriticalPurple => (0xC0, 0x40, 0xFF),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::InfoBlue => "INFO/BLUE",
            Self::WarnYellow => "WARN/YELLOW",
            Self::CriticalPurple => "CRITICAL/PURPLE",
        }
    }
}

/// Liefert den Klartextnamen eines x86_64-Exception-Vektors (`0..=31`).
pub const fn exception_name(vector: u64) -> &'static str {
    match vector {
        0 => "#DE Divide Error",
        1 => "#DB Debug",
        2 => "#NMI Non-Maskable Interrupt",
        3 => "#BP Breakpoint",
        4 => "#OF Overflow",
        5 => "#BR BOUND Range Exceeded",
        6 => "#UD Invalid Opcode",
        7 => "#NM Device Not Available",
        8 => "#DF Double Fault",
        9 => "Coprocessor Segment Overrun",
        10 => "#TS Invalid TSS",
        11 => "#NP Segment Not Present",
        12 => "#SS Stack-Segment Fault",
        13 => "#GP General Protection Fault",
        14 => "#PF Page Fault",
        16 => "#MF x87 Floating-Point Exception",
        17 => "#AC Alignment Check",
        18 => "#MC Machine Check",
        19 => "#XM SIMD Floating-Point Exception",
        20 => "#VE Virtualization Exception",
        21 => "#CP Control Protection Exception",
        _ => "Reserved / Unknown Exception",
    }
}

/// Ordnet jedem Exception-Vektor die Krabben-Statusfarbe zu.
pub const fn exception_severity(vector: u64) -> ErrorSeverity {
    match vector {
        0 | 1 | 2 | 3 | 4 | 5 | 7 => ErrorSeverity::InfoBlue,
        6 | 16 | 17 | 19 | 20 => ErrorSeverity::WarnYellow,
        _ => ErrorSeverity::CriticalPurple,
    }
}

/// Liest `CR2` (fehlerhafte virtuelle Adresse bei `#PF`).
#[cfg(target_arch = "x86_64")]
#[inline]
pub fn read_cr2() -> u64 {
    let val: u64;
    unsafe {
        core::arch::asm!("mov {}, cr2", out(reg) val, options(nomem, nostack, preserves_flags));
    }
    val
}

#[cfg(not(target_arch = "x86_64"))]
#[inline]
pub fn read_cr2() -> u64 {
    0
}

/// Signatur eines registrierten Kernel-Exception-Handlers `(frame, cr2) -> !`.
pub type ExceptionHandlerFn = fn(&ExceptionFrame, u64) -> !;

/// Kompakte Diagnose-Struktur eines isolierten Ring-3-Prozess-Faults (`CS & 3 == 3`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct UserFaultInfo {
    pub vector: u8,
    pub _pad: [u8; 7],
    pub error_code: u64,
    pub cr2: u64,
    pub rip: u64,
    pub rsp: u64,
    pub rflags: u64,
}

impl UserFaultInfo {
    /// Extrahiert die kompakten Fault-Register aus einem `ExceptionFrame` + `CR2`.
    #[allow(dead_code)]
    pub const fn from_frame(frame: &ExceptionFrame, cr2: u64) -> Self {
        Self {
            vector: frame.vector as u8,
            _pad: [0; 7],
            error_code: frame.error_code,
            cr2,
            rip: frame.rip,
            rsp: frame.rsp,
            rflags: frame.rflags,
        }
    }
}

/// Signatur eines rückkehrfähigen Ring-3-Fault-Handlers `(frame, cr2) -> bool`.
///
/// Gibt `true` zurück, wenn der Fault behandelt bzw. der Zielkontext umgeschaltet wurde
/// und `isr_common` per `iretq` zurückkehren soll (ohne `IN_EXCEPTION` zu sperren).
pub type UserFaultHandlerFn = fn(&mut ExceptionFrame, u64) -> bool;

/// Prüft anhand des gespeicherten `CS`-Selektors, ob die Exception aus Ring 3 stammt.
#[inline]
pub const fn is_user_mode_cs(cs: u64) -> bool {
    (cs & 3) == 3
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static EXCEPTION_HANDLER: AtomicUsize = AtomicUsize::new(0);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static USER_FAULT_HANDLER: AtomicUsize = AtomicUsize::new(0);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static IN_EXCEPTION: AtomicBool = AtomicBool::new(false);

/// Registriert den Kernel-Exception-Handler, an den `rust_exception_dispatch` delegiert.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn set_handler(handler: ExceptionHandlerFn) {
    EXCEPTION_HANDLER.store(handler as usize, Ordering::SeqCst);
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn set_handler(_handler: ExceptionHandlerFn) {}

/// Registriert den optionalen Ring-3-User-Fault-Handler (vorbereitet für M11).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[allow(dead_code)]
pub fn set_user_fault_handler(handler: UserFaultHandlerFn) {
    USER_FAULT_HANDLER.store(handler as usize, Ordering::SeqCst);
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub fn set_user_fault_handler(_handler: UserFaultHandlerFn) {}

/// Gibt eine kompakte Diagnose für eine nicht rückführbare Ring-3-Exception auf `COM1` aus
/// und hält die CPU an, **ohne** `IN_EXCEPTION` oder den Ring-0-Crash-Screen auszulösen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn report_unhandled_user_fault_and_halt(frame: &ExceptionFrame, cr2: u64) -> ! {
    use core::fmt::Write;
    struct LineBuf {
        buf: [u8; 192],
        len: usize,
    }
    impl Write for LineBuf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let b = s.as_bytes();
            let n = b.len().min(self.buf.len().saturating_sub(self.len));
            self.buf[self.len..self.len + n].copy_from_slice(&b[..n]);
            self.len += n;
            Ok(())
        }
    }
    let mut line = LineBuf {
        buf: [0; 192],
        len: 0,
    };
    let _ = writeln!(
        line,
        "[USER-FAULT-UNHANDLED] Ring-3-Exception isoliert (kein Ring-0-Crash): vec={} err=0x{:X} cr2=0x{:X} rip=0x{:X} cs=0x{:X}",
        frame.vector, frame.error_code, cr2, frame.rip, frame.cs
    );
    if let Ok(s) = core::str::from_utf8(&line.buf[..line.len]) {
        crate::platform::serial_write_str(s);
    }
    loop {
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

/// Zentraler Rust-Dispatcher, aufgerufen vom gemeinsamen ASM-Stub.
///
/// Gibt `1` zurück, wenn ein Ring-3-Fault (`CS & 3 == 3`) durch den registrierten
/// [`UserFaultHandlerFn`] behandelt wurde und per `iretq` zurückgekehrt werden darf;
/// andernfalls wird im Ring-3-Pfad **niemals** nach `IN_EXCEPTION`/Ring-0-Crash-Screen eskaliert.
///
/// # Safety
/// Wird ausschließlich aus den `global_asm!`-Exception-Stubs mit gültigem `frame` aufgerufen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[no_mangle]
pub extern "sysv64" fn rust_exception_dispatch(frame: &mut ExceptionFrame) -> u64 {
    let cr2 = if frame.vector == 14 { read_cr2() } else { 0 };

    // Ring-3-Faults dürfen niemals den globalen Ring-0-Crash-Freeze (`IN_EXCEPTION`) auslösen.
    if is_user_mode_cs(frame.cs) {
        let uptr = USER_FAULT_HANDLER.load(Ordering::SeqCst);
        if uptr != 0 {
            // SAFETY: `set_user_fault_handler` speichert ausschließlich einen gültigen Zeiger.
            let uhandler: UserFaultHandlerFn = unsafe { core::mem::transmute(uptr) };
            if uhandler(frame, cr2) {
                return 1;
            }
        }
        report_unhandled_user_fault_and_halt(frame, cr2);
    }

    if IN_EXCEPTION.swap(true, Ordering::SeqCst) {
        // Re-Entrancy-Schutz: sofort anhalten, um Triple-Fault-Schleifen zu vermeiden.
        loop {
            unsafe {
                core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
            }
        }
    }
    let ptr = EXCEPTION_HANDLER.load(Ordering::SeqCst);
    if ptr != 0 {
        // SAFETY: `set_handler` speichert ausschließlich einen gültigen `ExceptionHandlerFn`-Zeiger.
        let handler: ExceptionHandlerFn = unsafe { core::mem::transmute(ptr) };
        handler(frame, cr2)
    }
    loop {
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    ".macro ISR_NOERR vec",
    "  .global isr_stub_\\vec",
    "  isr_stub_\\vec:",
    "    push 0",
    "    push \\vec",
    "    jmp isr_common",
    ".endm",
    ".macro ISR_ERR vec",
    "  .global isr_stub_\\vec",
    "  isr_stub_\\vec:",
    "    push \\vec",
    "    jmp isr_common",
    ".endm",
    "ISR_NOERR 0",
    "ISR_NOERR 1",
    "ISR_NOERR 2",
    "ISR_NOERR 3",
    "ISR_NOERR 4",
    "ISR_NOERR 5",
    "ISR_NOERR 6",
    "ISR_NOERR 7",
    "ISR_ERR   8",
    "ISR_NOERR 9",
    "ISR_ERR   10",
    "ISR_ERR   11",
    "ISR_ERR   12",
    "ISR_ERR   13",
    "ISR_ERR   14",
    "ISR_NOERR 15",
    "ISR_NOERR 16",
    "ISR_ERR   17",
    "ISR_NOERR 18",
    "ISR_NOERR 19",
    "ISR_NOERR 20",
    "ISR_ERR   21",
    "ISR_NOERR 22",
    "ISR_NOERR 23",
    "ISR_NOERR 24",
    "ISR_NOERR 25",
    "ISR_NOERR 26",
    "ISR_NOERR 27",
    "ISR_NOERR 28",
    "ISR_ERR   29",
    "ISR_ERR   30",
    "ISR_NOERR 31",
    ".global isr_common",
    "isr_common:",
    "  push rax",
    "  push rbx",
    "  push rcx",
    "  push rdx",
    "  push rsi",
    "  push rdi",
    "  push rbp",
    "  push r8",
    "  push r9",
    "  push r10",
    "  push r11",
    "  push r12",
    "  push r13",
    "  push r14",
    "  push r15",
    // ExceptionFrame::cs liegt bei Offset 18 * 8 = 144 Bytes.
    "  test byte ptr [rsp + 144], 3",
    "  jz 1f",
    "  swapgs",
    "1:",
    "  mov rdi, rsp",
    "  mov rbx, rsp",
    "  and rsp, -16",
    "  call rust_exception_dispatch",
    "  mov rsp, rbx",
    "  test rax, rax",
    "  jz 3f",
    "  test byte ptr [rsp + 144], 3",
    "  jz 2f",
    "  swapgs",
    "2:",
    "  pop r15",
    "  pop r14",
    "  pop r13",
    "  pop r12",
    "  pop r11",
    "  pop r10",
    "  pop r9",
    "  pop r8",
    "  pop rbp",
    "  pop rdi",
    "  pop rsi",
    "  pop rdx",
    "  pop rcx",
    "  pop rbx",
    "  pop rax",
    "  add rsp, 16",
    "  iretq",
    "3:",
    "  cli",
    "  hlt",
    "  jmp 3b",
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    fn isr_stub_0();
    fn isr_stub_1();
    fn isr_stub_2();
    fn isr_stub_3();
    fn isr_stub_4();
    fn isr_stub_5();
    fn isr_stub_6();
    fn isr_stub_7();
    fn isr_stub_8();
    fn isr_stub_9();
    fn isr_stub_10();
    fn isr_stub_11();
    fn isr_stub_12();
    fn isr_stub_13();
    fn isr_stub_14();
    fn isr_stub_15();
    fn isr_stub_16();
    fn isr_stub_17();
    fn isr_stub_18();
    fn isr_stub_19();
    fn isr_stub_20();
    fn isr_stub_21();
    fn isr_stub_22();
    fn isr_stub_23();
    fn isr_stub_24();
    fn isr_stub_25();
    fn isr_stub_26();
    fn isr_stub_27();
    fn isr_stub_28();
    fn isr_stub_29();
    fn isr_stub_30();
    fn isr_stub_31();
}

/// Liefert die 32 Stub-Adressen für [`super::idt::init`].
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn stub_table() -> [u64; 32] {
    [
        isr_stub_0 as *const () as usize as u64,
        isr_stub_1 as *const () as usize as u64,
        isr_stub_2 as *const () as usize as u64,
        isr_stub_3 as *const () as usize as u64,
        isr_stub_4 as *const () as usize as u64,
        isr_stub_5 as *const () as usize as u64,
        isr_stub_6 as *const () as usize as u64,
        isr_stub_7 as *const () as usize as u64,
        isr_stub_8 as *const () as usize as u64,
        isr_stub_9 as *const () as usize as u64,
        isr_stub_10 as *const () as usize as u64,
        isr_stub_11 as *const () as usize as u64,
        isr_stub_12 as *const () as usize as u64,
        isr_stub_13 as *const () as usize as u64,
        isr_stub_14 as *const () as usize as u64,
        isr_stub_15 as *const () as usize as u64,
        isr_stub_16 as *const () as usize as u64,
        isr_stub_17 as *const () as usize as u64,
        isr_stub_18 as *const () as usize as u64,
        isr_stub_19 as *const () as usize as u64,
        isr_stub_20 as *const () as usize as u64,
        isr_stub_21 as *const () as usize as u64,
        isr_stub_22 as *const () as usize as u64,
        isr_stub_23 as *const () as usize as u64,
        isr_stub_24 as *const () as usize as u64,
        isr_stub_25 as *const () as usize as u64,
        isr_stub_26 as *const () as usize as u64,
        isr_stub_27 as *const () as usize as u64,
        isr_stub_28 as *const () as usize as u64,
        isr_stub_29 as *const () as usize as u64,
        isr_stub_30 as *const () as usize as u64,
        isr_stub_31 as *const () as usize as u64,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_severity_mapping() {
        assert_eq!(exception_severity(3), ErrorSeverity::InfoBlue);
        assert_eq!(exception_severity(6), ErrorSeverity::WarnYellow);
        assert_eq!(exception_severity(8), ErrorSeverity::CriticalPurple);
        assert_eq!(exception_severity(13), ErrorSeverity::CriticalPurple);
        assert_eq!(exception_severity(14), ErrorSeverity::CriticalPurple);
    }

    #[test]
    fn exception_names_are_human_readable() {
        assert!(exception_name(14).contains("#PF"));
        assert!(exception_name(13).contains("#GP"));
        assert!(exception_name(8).contains("#DF"));
        assert!(exception_name(3).contains("#BP"));
    }

    #[test]
    fn user_mode_cs_detection_and_frame_offset_match_asm() {
        assert!(is_user_mode_cs(
            super::super::gdt::USER_CODE_SELECTOR as u64
        ));
        assert!(!is_user_mode_cs(
            super::super::gdt::KERNEL_CODE_SELECTOR as u64
        ));
        assert_eq!(core::mem::offset_of!(ExceptionFrame, cs), 144);
    }
}
