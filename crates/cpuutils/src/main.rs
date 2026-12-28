//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `cpuutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Low-Level-CPU-, MMU- und ELF-Inspektionsbefehle direkt
//! ohne `run`: `cpuid` (100 % nativ in Ring 3 ohne Kernel-Gateway!), `msr`, `ptwalk`, `elfinfo`.
//! (`trap` verbleibt bewusst als einziges Kernel-Trap-Builtin in Ring 0.)

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_CPU_INSPECT, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_CPU_RO, CAP_BIT_TTY_OUT,
    OP_CPU_ELFINFO, OP_CPU_MSR, OP_CPU_PTWALK,
};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 5] = [
    applet_discover,
    applet_cpuid,
    applet_msr,
    applet_ptwalk,
    applet_elfinfo,
];

const CAPS_CPU_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_CPU_RO;

static CPU_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "cpuid",
        1,
        CommandCategory::Cpu,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT,
        "cpuid [leaf [sub]]",
        "",
    ),
    CommandDescriptor::new(
        "msr",
        2,
        CommandCategory::Cpu,
        CompletionKind::None,
        0,
        CAPS_CPU_RO,
        "msr [name|0xHEX]",
        "",
    ),
    CommandDescriptor::new(
        "ptwalk",
        3,
        CommandCategory::Cpu,
        CompletionKind::None,
        0,
        CAPS_CPU_RO,
        "ptwalk <0xVADDR>",
        "",
    ),
    CommandDescriptor::new(
        "elfinfo",
        4,
        CommandCategory::Cpu,
        CompletionKind::VfsPath,
        0,
        CAPS_CPU_RO,
        "elfinfo <path>",
        "",
    ),
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}

/// Applet `0 = "__discover"`: registriert alle Low-Level-CPU-/MMU-/ELF-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(CPU_COMMANDS)
}

fn parse_hex_or_dec_u64(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        let mut acc = 0u64;
        let mut any = false;
        for b in hex.bytes() {
            if b == b'_' {
                continue;
            }
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u64,
                b'a'..=b'f' => (b - b'a' + 10) as u64,
                b'A'..=b'F' => (b - b'A' + 10) as u64,
                _ => return None,
            };
            acc = acc.checked_mul(16)?.checked_add(d)?;
            any = true;
        }
        any.then_some(acc)
    } else {
        t.parse::<u64>().ok()
    }
}

fn stream_cpu_arg_text(op: u16, arg: &str) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let leases = [
            LeaseDesc {
                user_vaddr: arg.as_ptr() as u64,
                len: arg.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: chunk.len() as u32,
                flags: LEASE_WRITE,
            },
        ];
        let rep = sys_call_leases(CAP_CPU_INSPECT, op, &leases, [off, 0, 0, 0]);
        if rep.status < 0 {
            let _ = out.flush_stdout();
            return 1;
        }
        let written = (rep.words[0] as usize).min(chunk.len());
        let total = rep.words[1];
        if written > 0 {
            out.write_all_bytes(&chunk[..written]);
            off = off.saturating_add(written as u64);
        }
        if written == 0 || off >= total {
            break;
        }
    }
    let _ = out.flush_stdout();
    0
}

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

/// Applet `2 = "msr"`: liest strikt Read-Only-whitelisted MSRs via `CpuInspectGateway`.
#[no_mangle]
pub extern "C" fn applet_msr() -> ! {
    let args = ExecArgsBuf::fetch();
    sys_exit(stream_cpu_arg_text(OP_CPU_MSR, args.args().trim()))
}

/// Applet `3 = "ptwalk"`: traversiert die 4-Level-`CR3`-Seitentabelle via `CpuInspectGateway`.
#[no_mangle]
pub extern "C" fn applet_ptwalk() -> ! {
    let args = ExecArgsBuf::fetch();
    let arg = args.args().trim();
    if arg.is_empty() {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[PTWALK] usage: ptwalk <0xVADDR>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(stream_cpu_arg_text(OP_CPU_PTWALK, arg))
}

/// Applet `4 = "elfinfo"`: prüft `ELF64`-Segmente, `W^X` und Ed25519-`SIG1`/`APP1` via `CpuInspectGateway`.
#[no_mangle]
pub extern "C" fn applet_elfinfo() -> ! {
    let args = ExecArgsBuf::fetch();
    let arg = args.args().trim();
    if arg.is_empty() {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[ELF] usage: elfinfo <path>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(stream_cpu_arg_text(OP_CPU_ELFINFO, arg))
}
