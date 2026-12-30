//! Applet `sys`: zeigt `CR0/CR3/CR4/XCR0/MAXPHY/RSDP/SMBIOS`.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_CORE_REGS;
use ferrum_user_rt::uabi_wire::CoreRegsWire;

use crate::common::call_read_struct;

/// Applet `5 = "sys"`: zeigt `CR0/CR3/CR4/XCR0/MAXPHY/RSDP/SMBIOS`.
#[no_mangle]
pub extern "C" fn applet_sys() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; CoreRegsWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_CORE_REGS, &mut buf, [0; 4]) == 0 {
        if let Some(r) = CoreRegsWire::from_bytes(&buf) {
            let _ = writeln!(
                out,
                "[SYS] CR0=0x{:X} CR3=0x{:X} CR4=0x{:X} XCR0=0x{:X} MAXPHY={}b RSDP=0x{:X} SMBIOS=0x{:X}",
                r.cr0, r.cr3, r.cr4, r.xcr0, r.max_phys_bits, r.rsdp_addr, r.smbios_addr
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[SYS] unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}
