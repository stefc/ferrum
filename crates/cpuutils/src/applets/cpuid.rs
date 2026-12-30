//! Applet `cpuid`: führt unprivilegierte `CPUID`-Instruktion 100 % nativ in Ring 3 aus.

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;

use crate::common::parse_hex_or_dec_u64;

/// Applet `1 = "cpuid"`: führt unprivilegierte `CPUID`-Instruktion **100 % nativ in Ring 3** aus!
#[no_mangle]
pub extern "C" fn applet_cpuid() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<512>::new();
    let mut parts = args.args().split_whitespace();

    if let Some(leaf_s) = parts.next() {
        let Some(leaf) = parse_hex_or_dec_u64(leaf_s).and_then(|v| u32::try_from(v).ok()) else {
            let _ = writeln!(out, "[CPUID] usage: cpuid [leaf [subleaf]]");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let sub = parts
            .next()
            .and_then(parse_hex_or_dec_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        let r = core::arch::x86_64::__cpuid_count(leaf, sub);
        let _ = writeln!(
            out,
            "[CPUID] leaf=0x{:08X} sub=0x{:02X}: EAX=0x{:08X} EBX=0x{:08X} ECX=0x{:08X} EDX=0x{:08X}",
            leaf, sub, r.eax, r.ebx, r.ecx, r.edx
        );
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    let l0 = core::arch::x86_64::__cpuid(0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&l0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&l0.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&l0.ecx.to_le_bytes());
    let vendor_str = core::str::from_utf8(&vendor).unwrap_or("????????????");

    let l1 = core::arch::x86_64::__cpuid(1);
    let l7 = if l0.eax >= 7 {
        core::arch::x86_64::__cpuid_count(7, 0)
    } else {
        core::arch::x86_64::CpuidResult {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        }
    };
    let dts = l0.eax >= 6 && (core::arch::x86_64::__cpuid(6).eax & 1) != 0;
    let max_ext = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    let max_pa = if max_ext >= 0x8000_0008 {
        let bits = (core::arch::x86_64::__cpuid(0x8000_0008).eax & 0xFF) as u8;
        if (32..=52).contains(&bits) {
            bits
        } else {
            36
        }
    } else {
        36
    };
    let apic_id = (l1.ebx >> 24) & 0xFF;

    let _ = writeln!(
        out,
        "[CPUID] vendor='{}' max_leaf=0x{:X} APIC_ID={} MAXPHYADDR={}b DTS={} (native Ring 3)",
        vendor_str, l0.eax, apic_id, max_pa, dts
    );
    let _ = writeln!(
        out,
        "  ISA: SSE2={} SSSE3={} SSE4.1={} AVX={} AVX2={} FMA3={} PCID={} INVPCID={} SMEP={} SMAP={}",
        (l1.edx >> 26) & 1,
        (l1.ecx >> 9) & 1,
        (l1.ecx >> 19) & 1,
        (l1.ecx >> 28) & 1,
        (l7.ebx >> 5) & 1,
        (l1.ecx >> 12) & 1,
        (l1.ecx >> 17) & 1,
        (l7.ebx >> 10) & 1,
        (l7.ebx >> 7) & 1,
        (l7.ebx >> 20) & 1,
    );
    let _ = out.flush_stdout();
    sys_exit(0)
}
