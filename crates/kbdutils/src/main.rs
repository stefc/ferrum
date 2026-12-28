//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `kbdutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` den Tastatur-Befehl `kbd` (`--status`, `--events`, `layout`, `rate`)
//! direkt ohne `run` über das `Phase-A`-Gateway `KbdGateway` (`Slot 6`).

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_call_reg, sys_exit, LeaseDesc, CAP_KBD, LEASE_WRITE,
};
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_KBD_CTRL, CAP_BIT_KBD_RO,
    CAP_BIT_TTY_OUT, OP_KBD_EVENTS, OP_KBD_SET_LAYOUT, OP_KBD_SET_RATE, OP_KBD_STATUS,
};
use ferrum_user_rt::uabi_wire::{KbdDeviceWire, KbdRawEventWire, KbdStatusHeaderWire};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 2] = [applet_discover, applet_kbd];

static KBD_COMMANDS: &[CommandDescriptor] = &[CommandDescriptor::new(
    "kbd",
    1,
    CommandCategory::Kbd,
    CompletionKind::Subcommands,
    0,
    CAP_BIT_TTY_OUT | CAP_BIT_KBD_RO | CAP_BIT_KBD_CTRL,
    "kbd [--status|--events|layout|rate]",
    "--status|--events|layout|rate",
)];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}

#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(KBD_COMMANDS)
}

/// Applet `1 = "kbd"`: Status, rohe HID-Ereignisse, Layout-Policy und Key-Repeat-Raten.
#[no_mangle]
pub extern "C" fn applet_kbd() -> ! {
    let args = ExecArgsBuf::fetch();
    let rest = args.args().trim();
    let mut out = BufWriter::<512>::new();

    if rest.is_empty() || rest == "--status" {
        let mut raw = [0u8; KbdStatusHeaderWire::SIZE + 16 * KbdDeviceWire::SIZE];
        let lease = [LeaseDesc {
            user_vaddr: raw.as_mut_ptr() as u64,
            len: raw.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_KBD, OP_KBD_STATUS, &lease, [0; 4]);
        if rep.status < 0 {
            let _ = writeln!(out, "[KBD] status failed (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let Some(hdr) = KbdStatusHeaderWire::from_bytes(&raw) else {
            let _ = writeln!(out, "[KBD] malformed status response");
            let _ = out.flush_stdout();
            sys_exit(1)
        };
        let _ = writeln!(
            out,
            "[KBD] {} active | policy={} | repeat={}/{}ms | q_push={} drop={} led=0x{:02X}",
            hdr.active_count,
            hdr.policy_str(),
            hdr.initial_delay_ms,
            hdr.repeat_interval_ms,
            hdr.queue_pushed,
            hdr.queue_dropped,
            hdr.led_mask
        );
        let cnt = (hdr.active_count as usize).min(16);
        for ki in 0..cnt {
            let off = KbdStatusHeaderWire::SIZE + ki * KbdDeviceWire::SIZE;
            if let Some(k) = KbdDeviceWire::from_bytes(&raw[off..]) {
                let _ = writeln!(
                    out,
                    "  KBD{} HC{} {:<6} A{} {:04X}:{:04X} ep=0x{:02X}({}B,{}ms) layout={} led=0x{:02X} rpt={} (TT=A{}:P{})",
                    ki,
                    k.controller_idx,
                    k.route_str(),
                    k.dev_addr,
                    k.vendor_id,
                    k.product_id,
                    k.ep_addr,
                    k.max_packet,
                    k.interval_ms,
                    k.layout_str(),
                    k.led_mask,
                    k.report_count,
                    k.tt_hub_addr,
                    k.tt_port
                );
            }
        }
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    if rest == "--events" {
        let mut raw = [0u8; 64 * KbdRawEventWire::SIZE];
        let lease = [LeaseDesc {
            user_vaddr: raw.as_mut_ptr() as u64,
            len: raw.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_KBD, OP_KBD_EVENTS, &lease, [0; 4]);
        if rep.status < 0 {
            let _ = writeln!(out, "[KBD] events failed (rc={})", rep.status);
            let _ = out.flush_stdout();
            sys_exit(1)
        }
        let shown = (rep.words[0] as usize).min(64);
        let total = rep.words[1];
        let _ = writeln!(out, "[KBD-EV] showing {} / {} total:", shown, total);
        for i in 0..shown {
            if let Some(e) = KbdRawEventWire::from_bytes(&raw[i * KbdRawEventWire::SIZE..]) {
                let _ = writeln!(
                    out,
                    "  t={}ms usage=0x{:02X} {} mods=0x{:02X} apple={}",
                    e.timestamp_ms,
                    e.usage,
                    if e.pressed != 0 { "DN" } else { "UP" },
                    e.raw_mods,
                    e.is_apple != 0
                );
            }
        }
        let _ = out.flush_stdout();
        sys_exit(0)
    }

    if let Some(arg) = rest.strip_prefix("layout ") {
        let name = arg.trim();
        let code = match name {
            "auto" | "auto-de" => 0u64,
            "de" => 1u64,
            "mac-de" | "mac" => 2u64,
            "us" => 3u64,
            _ => {
                let _ = writeln!(out, "[KBD] usage: kbd layout <auto|de|mac-de|us>");
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        };
        let rep = sys_call_reg(CAP_KBD, OP_KBD_SET_LAYOUT, [code, 0, 0, 0, 0]);
        if rep.status == 0 {
            let _ = writeln!(out, "[KBD] layout set to '{}'", name);
            let _ = out.flush_stdout();
            sys_exit(0)
        }
        let _ = writeln!(out, "[KBD] layout failed (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    if let Some(arg) = rest.strip_prefix("rate ") {
        let mut parts = arg.split_whitespace();
        if let (Some(ds), Some(is)) = (parts.next(), parts.next()) {
            if let (Ok(d), Ok(iv)) = (ds.parse::<u32>(), is.parse::<u32>()) {
                let rep = sys_call_reg(CAP_KBD, OP_KBD_SET_RATE, [d as u64, iv as u64, 0, 0, 0]);
                if rep.status == 0 {
                    let _ = writeln!(
                        out,
                        "[KBD] repeat set to delay={}ms interval={}ms",
                        rep.words[0], rep.words[1]
                    );
                    let _ = out.flush_stdout();
                    sys_exit(0)
                }
                let _ = writeln!(out, "[KBD] rate failed (rc={})", rep.status);
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        }
        let _ = writeln!(out, "[KBD] usage: kbd rate <delay_ms> <interval_ms>");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let _ = writeln!(
        out,
        "[KBD] usage: kbd [--status|--events|layout <auto|de|mac-de|us>|rate <delay> <iv>]"
    );
    let _ = out.flush_stdout();
    sys_exit(1)
}
