//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `hwutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Bus-, Storage- und SMC-Befehle direkt ohne `run`:
//! `pci`/`lspci`, `usb`/`lsusb`, `lsblk`/`disks`, `gpt`, `blk`, `battery`, `smc`.
//!
//! Sämtliche Hardwarezugriffe laufen isoliert über `HwGateway` (`CAP_HW`, Slot `13`)
//! mit strikter Trennung zwischen `CAP_BIT_HW_RO` und `CAP_BIT_HW_CTRL` (`Phase A`).

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_call_reg, sys_exit, LeaseDesc, CAP_HW, LEASE_READ, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_HW_CTRL, CAP_BIT_HW_RO,
    CAP_BIT_TTY_OUT, CMD_FLAG_ALIAS, OP_HW_BLK_CTRL, OP_HW_BLK_READ, OP_HW_GPT, OP_HW_LSBLK,
    OP_HW_PCI, OP_HW_PCI_DUMP, OP_HW_SMC_BATTERY, OP_HW_USB, OP_HW_USB_RESCAN,
};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 8] = [
    applet_discover,
    applet_pci,
    applet_usb,
    applet_lsblk,
    applet_gpt,
    applet_blk,
    applet_battery,
    applet_smc,
];

const CAPS_HW_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_HW_RO;
const CAPS_HW_CTRL: u32 = CAP_BIT_TTY_OUT | CAP_BIT_HW_RO | CAP_BIT_HW_CTRL;

static HW_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "pci",
        1,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        0,
        CAPS_HW_RO,
        "pci | lspci [-v|--dump bb:dd.f [--ext]]",
        "-v|--dump",
    ),
    CommandDescriptor::new(
        "lspci",
        1,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        CMD_FLAG_ALIAS,
        CAPS_HW_RO,
        "lspci (alias for pci)",
        "-v|--dump",
    ),
    CommandDescriptor::new(
        "usb",
        2,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        0,
        CAPS_HW_CTRL,
        "usb | lsusb [--ports|--rescan]",
        "--ports|--rescan",
    ),
    CommandDescriptor::new(
        "lsusb",
        2,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        CMD_FLAG_ALIAS,
        CAPS_HW_CTRL,
        "lsusb (alias for usb)",
        "--ports|--rescan",
    ),
    CommandDescriptor::new(
        "lsblk",
        3,
        CommandCategory::Hw,
        CompletionKind::None,
        0,
        CAPS_HW_RO,
        "lsblk | disks",
        "",
    ),
    CommandDescriptor::new(
        "disks",
        3,
        CommandCategory::Hw,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_HW_RO,
        "disks (alias for lsblk)",
        "",
    ),
    CommandDescriptor::new(
        "gpt",
        4,
        CommandCategory::Hw,
        CompletionKind::BlockDevice,
        0,
        CAPS_HW_RO,
        "gpt <disk>",
        "",
    ),
    CommandDescriptor::new(
        "blk",
        5,
        CommandCategory::Hw,
        CompletionKind::BlockDevice,
        0,
        CAPS_HW_CTRL,
        "blk read|unlock-test|test-write <dev>",
        "read|unlock-test|test-write",
    ),
    CommandDescriptor::new(
        "battery",
        6,
        CommandCategory::Hw,
        CompletionKind::None,
        0,
        CAPS_HW_RO,
        "battery",
        "",
    ),
    CommandDescriptor::new(
        "smc",
        7,
        CommandCategory::Hw,
        CompletionKind::None,
        0,
        CAPS_HW_RO,
        "smc",
        "",
    ),
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}

/// Applet `0 = "__discover"`: registriert alle Bus-, Storage- & SMC-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(HW_COMMANDS)
}

fn stream_hw_text(op: u16, prefix: [u64; 3], off_slot: usize) -> i64 {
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
        let rep = sys_call_leases(CAP_HW, op, &lease, words);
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

fn stream_hw_text_with_spec(op: u16, spec: &str, prefix: [u64; 2], off_slot: usize) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let leases = [
            LeaseDesc {
                user_vaddr: spec.as_ptr() as u64,
                len: spec.len() as u32,
                flags: LEASE_READ,
            },
            LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: chunk.len() as u32,
                flags: LEASE_WRITE,
            },
        ];
        let mut words = [0u64; 4];
        for (i, &w) in prefix.iter().enumerate() {
            if i < off_slot {
                words[i] = w;
            }
        }
        words[off_slot] = off;
        let rep = sys_call_leases(CAP_HW, op, &leases, words);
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

fn parse_bdf(s: &str) -> Option<(u8, u8, u8)> {
    let (bus_s, rest) = s.trim().split_once(':')?;
    let (dev_s, func_s) = rest.split_once('.')?;
    let bus = u8::from_str_radix(bus_s, 16).ok()?;
    let dev = u8::from_str_radix(dev_s, 16).ok()?;
    let func = u8::from_str_radix(func_s, 16).ok()?;
    if dev < 32 && func < 8 {
        Some((bus, dev, func))
    } else {
        None
    }
}

/// Applet `1 = "pci"` (`pci`, `lspci`): Liste, `-v` und `--dump <bb:dd.f> [--ext]`.
#[no_mangle]
pub extern "C" fn applet_pci() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    if trimmed.is_empty() {
        sys_exit(stream_hw_text(OP_HW_PCI, [0, 0, 0], 1))
    }
    if trimmed == "-v" {
        sys_exit(stream_hw_text(OP_HW_PCI, [1, 0, 0], 1))
    }
    if let Some(rest) = trimmed.strip_prefix("--dump") {
        let mut parts = rest.split_whitespace();
        let mut out = BufWriter::<128>::new();
        let Some(bdf_s) = parts.next() else {
            let _ = writeln!(out, "[PCI] usage: pci --dump <bb:dd.f> [--ext]");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let Some((b, d, f)) = parse_bdf(bdf_s) else {
            let _ = writeln!(out, "[PCI] invalid BDF (expected bb:dd.f)");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let ext = u64::from(parts.any(|t| t == "--ext"));
        let bdf_packed = ((b as u64) << 16) | ((d as u64) << 8) | (f as u64);
        sys_exit(stream_hw_text(OP_HW_PCI_DUMP, [bdf_packed, ext, 0], 2))
    }
    let mut out = BufWriter::<128>::new();
    let _ = writeln!(out, "[PCI] usage: pci [-v | --dump <bb:dd.f> [--ext]]");
    let _ = out.flush_stdout();
    sys_exit(1)
}

/// Applet `2 = "usb"` (`usb`, `lsusb`): Controller-/Geräteliste, `--ports` und `--rescan`.
#[no_mangle]
pub extern "C" fn applet_usb() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    match trimmed {
        "" => sys_exit(stream_hw_text(OP_HW_USB, [0, 0, 0], 1)),
        "--ports" => sys_exit(stream_hw_text(OP_HW_USB, [1, 0, 0], 1)),
        "--rescan" => {
            let mut out = BufWriter::<128>::new();
            let rep = sys_call_reg(CAP_HW, OP_HW_USB_RESCAN, [0; 5]);
            if rep.status == 0 {
                let _ = writeln!(out, "[USB] Triggering live root-port rescan...");
                let _ = out.flush_stdout();
                sys_exit(0)
            }
            let _ = writeln!(out, "[USB] rescan denied (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        _ => {
            let mut out = BufWriter::<128>::new();
            let _ = writeln!(out, "[USB] usage: usb [--ports | --rescan]");
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    }
}

/// Applet `3 = "lsblk"` (`lsblk`, `disks`): listet Blockgeräte & Partitionen.
#[no_mangle]
pub extern "C" fn applet_lsblk() -> ! {
    sys_exit(stream_hw_text(OP_HW_LSBLK, [0, 0, 0], 0))
}

/// Applet `4 = "gpt"`: zeigt die GPT-Partitionstabelle eines Datenträgers.
#[no_mangle]
pub extern "C" fn applet_gpt() -> ! {
    let args = ExecArgsBuf::fetch();
    let spec = args.args().trim();
    if spec.is_empty() {
        let mut out = BufWriter::<128>::new();
        let _ = writeln!(out, "[GPT] usage: gpt <disk>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    sys_exit(stream_hw_text_with_spec(OP_HW_GPT, spec, [0, 0], 0))
}

/// Applet `5 = "blk"`: `read`, `unlock-test` und `test-write` (unter Kernel-`WriteProtectPolicy`).
#[no_mangle]
pub extern "C" fn applet_blk() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut parts = args.args().split_whitespace();
    let sub = parts.next().unwrap_or("");
    match sub {
        "read" => {
            if let (Some(spec), Some(lba_s)) = (parts.next(), parts.next()) {
                if let Ok(lba) = lba_s.parse::<u64>() {
                    let cnt = parts
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(1)
                        .clamp(1, 8);
                    sys_exit(stream_hw_text_with_spec(
                        OP_HW_BLK_READ,
                        spec,
                        [lba, cnt],
                        2,
                    ))
                }
            }
        }
        "unlock-test" => {
            if let Some(spec) = parts.next() {
                sys_exit(stream_hw_text_with_spec(OP_HW_BLK_CTRL, spec, [0, 0], 2))
            }
        }
        "test-write" => {
            if let Some(spec) = parts.next() {
                let lba = parts
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                sys_exit(stream_hw_text_with_spec(OP_HW_BLK_CTRL, spec, [1, lba], 2))
            }
        }
        _ => {}
    }
    let mut out = BufWriter::<160>::new();
    let _ = writeln!(
        out,
        "[BLK] usage: blk read <dev> <lba> [cnt] | blk unlock-test <dev> | blk test-write <dev> [lba]"
    );
    let _ = out.flush_stdout();
    sys_exit(1)
}

/// Applet `6 = "battery"`: zeigt den Apple-SMC-Akkuzustand.
#[no_mangle]
pub extern "C" fn applet_battery() -> ! {
    sys_exit(stream_hw_text(OP_HW_SMC_BATTERY, [0, 0, 0], 1))
}

/// Applet `7 = "smc"`: zeigt den Apple-SMC-Sensor-/Lüfter-Status.
#[no_mangle]
pub extern "C" fn applet_smc() -> ! {
    sys_exit(stream_hw_text(OP_HW_SMC_BATTERY, [1, 0, 0], 1))
}
