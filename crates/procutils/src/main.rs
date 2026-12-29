//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `procutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Prozess-, Scheduler- und IPC-Introspektions-Befehle
//! direkt ohne `run`: `ps`, `capls`, `ipctrace`, `ipcbench`, `sched`/`tasks`, `faulttest`.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_call_reg, sys_exit, LeaseDesc, CAP_PROC, CAP_SYSINFO, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_PROC_CTRL, CAP_BIT_PROC_RO,
    CAP_BIT_SYSINFO_RO, CAP_BIT_TTY_OUT, CMD_FLAG_ALIAS, OP_PROC_CAPLS, OP_PROC_DRVKILL,
    OP_PROC_IPCBENCH, OP_PROC_IPCTRACE, OP_PROC_IPCTRACE_CTRL, OP_PROC_PS, OP_SYS_SCHED,
};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 8] = [
    applet_discover,
    applet_ps,
    applet_capls,
    applet_ipctrace,
    applet_ipcbench,
    applet_sched,
    applet_faulttest,
    applet_drvkill,
];

const CAPS_PROC_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_PROC_RO;
const CAPS_PROC_CTRL: u32 = CAP_BIT_TTY_OUT | CAP_BIT_PROC_RO | CAP_BIT_PROC_CTRL;
const CAPS_SYS_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_SYSINFO_RO;

static PROC_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "ps",
        1,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAPS_PROC_RO,
        "ps",
        "",
    ),
    CommandDescriptor::new(
        "capls",
        2,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAPS_PROC_RO,
        "capls [pid]",
        "",
    ),
    CommandDescriptor::new(
        "ipctrace",
        3,
        CommandCategory::Proc,
        CompletionKind::Subcommands,
        0,
        CAPS_PROC_CTRL,
        "ipctrace [on|off|clear]",
        "on|off|clear",
    ),
    CommandDescriptor::new(
        "ipcbench",
        4,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAPS_PROC_CTRL,
        "ipcbench",
        "",
    ),
    CommandDescriptor::new(
        "sched",
        5,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAPS_SYS_RO,
        "sched | tasks",
        "",
    ),
    CommandDescriptor::new(
        "tasks",
        5,
        CommandCategory::Proc,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_SYS_RO,
        "tasks (alias for sched)",
        "",
    ),
    CommandDescriptor::new(
        "faulttest",
        6,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT,
        "faulttest",
        "",
    ),
    CommandDescriptor::new(
        "drvkill",
        7,
        CommandCategory::Proc,
        CompletionKind::Subcommands,
        0,
        CAPS_PROC_CTRL,
        "drvkill <usb|storage|vfs|audio>",
        "usb|storage|vfs|audio",
    ),
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}

/// Applet `0 = "__discover"`: registriert alle Prozess- & IPC-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(PROC_COMMANDS)
}

fn stream_gateway_text(handle: u32, op: u16, prefix: [u64; 2], off_slot: usize) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let lease = [LeaseDesc {
            user_vaddr: chunk.as_mut_ptr() as u64,
            len: chunk.len() as u32,
            flags: LEASE_WRITE,
        }];
        let mut words = [0u64; 4];
        for (i, &w) in prefix.iter().enumerate() {
            if i < off_slot {
                words[i] = w;
            }
        }
        words[off_slot] = off;
        let rep = sys_call_leases(handle, op, &lease, words);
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

/// Applet `1 = "ps"`: zeigt die Prozesstabelle inkl. `Parked`-Rebirth-Zähler.
#[no_mangle]
pub extern "C" fn applet_ps() -> ! {
    sys_exit(stream_gateway_text(CAP_PROC, OP_PROC_PS, [0; 2], 0))
}

/// Applet `2 = "capls"`: listet Capability-Handles aller oder eines bestimmten Prozess-Slots.
#[no_mangle]
pub extern "C" fn applet_capls() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    let (has_filter, slot) = if trimmed.is_empty() {
        (0u64, 0u64)
    } else if let Some(v) = trimmed
        .split(':')
        .next()
        .and_then(|s| s.parse::<u64>().ok())
    {
        (1u64, v)
    } else {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[CAPLS] usage: capls [pid[:gen]]");
        let _ = out.flush_stdout();
        sys_exit(1)
    };
    sys_exit(stream_gateway_text(
        CAP_PROC,
        OP_PROC_CAPLS,
        [has_filter, slot],
        2,
    ))
}

/// Applet `3 = "ipctrace"`: zeigt den IPC-Trace-Ringpuffer oder steuert `on|off|clear`.
#[no_mangle]
pub extern "C" fn applet_ipctrace() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    match trimmed {
        "on" | "off" | "clear" => {
            let (mode, msg) = match trimmed {
                "on" => (1u64, "[IPCTRACE] aktiviert\n"),
                "off" => (0u64, "[IPCTRACE] deaktiviert\n"),
                _ => (2u64, "[IPCTRACE] Ringpuffer geleert\n"),
            };
            let rep = sys_call_reg(CAP_PROC, OP_PROC_IPCTRACE_CTRL, [mode, 0, 0, 0, 0]);
            let mut out = BufWriter::<128>::new();
            if rep.status == 0 {
                let _ = write!(out, "{}", msg);
                let _ = out.flush_stdout();
                sys_exit(0)
            }
            let _ = writeln!(out, "[IPCTRACE] denied (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        _ => sys_exit(stream_gateway_text(CAP_PROC, OP_PROC_IPCTRACE, [0; 2], 0)),
    }
}

/// Applet `4 = "ipcbench"`: führt die `RDTSC`-IPC- & `Parked`-Rebirth-Benchmark-Suite aus.
#[no_mangle]
pub extern "C" fn applet_ipcbench() -> ! {
    sys_exit(stream_gateway_text(CAP_PROC, OP_PROC_IPCBENCH, [0; 2], 0))
}

/// Applet `5 = "sched"` (`sched`, `tasks`): listet kooperative Scheduler-Tasks.
#[no_mangle]
pub extern "C" fn applet_sched() -> ! {
    sys_exit(stream_gateway_text(CAP_SYSINFO, OP_SYS_SCHED, [0; 2], 0))
}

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

/// Applet `7 = "drvkill"`: triggert einen gezielten Fault + Supervisor-Neustart auf einem Ring-3-Treiber.
#[no_mangle]
pub extern "C" fn applet_drvkill() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    let svc_id: u64 = match trimmed {
        "usb" | "usb-drv" => 0,
        "storage" | "storage-drv" => 1,
        "vfs" | "vfs-server" => 2,
        "audio" | "audio-drv" => 3,
        _ => {
            let mut out = BufWriter::<128>::new();
            let _ = writeln!(out, "[DRVKILL] usage: drvkill <usb|storage|vfs|audio>");
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    };
    sys_exit(stream_gateway_text(
        CAP_PROC,
        OP_PROC_DRVKILL,
        [svc_id, 0],
        1,
    ))
}
