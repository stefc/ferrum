//! Applet `faulttest`: provoziert gezielt ein isoliertes Ring-3-`#PF` (`CR2 = 0x0`).

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;

/// Applet `6 = "faulttest"`: provoziert gezielt ein isoliertes Ring-3-`#PF` (`CR2 = 0x0`).
#[no_mangle]
pub extern "C" fn applet_faulttest() -> ! {
    let mut out = BufWriter::<256>::new();
    let _ = writeln!(
        out,
        "[RING3 faulttest] provoking intentional Ring-3 #PF at 0x0..."
    );
    let _ = out.flush_stdout();
    let v: u64;
    unsafe {
        core::arch::asm!(
            "xor rax, rax",
            "mov rax, qword ptr [rax]",
            out("rax") v,
        );
    }
    sys_exit(v as i64)
}
