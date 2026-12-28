//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `coreutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` sämtliche Core-Befehle der FerrumOS-Shell direkt ohne `run`:
//! `help`, `version`, `clear`, `mem`, `heap`, `date`/`tz`/`clock`, `uptime`/`timer`/`irq`,
//! `sys`, `idt`, `acpi`, `bootchart`, `dmesg`, `sched`/`tasks`, `audio`, `tty`, `history`,
//! `nvram`, `reboot`, `poweroff`/`shutdown` und `faulttest`.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::clock::{unix_secs_to_ymd_hms, ClockPageReader};
use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{
    sys_call_leases, sys_call_reg, sys_exit, LeaseDesc, CAP_CLOCK_PAGE, CAP_MEM_RO, CAP_POWER,
    CAP_SESSION_CTRL, CAP_SYSINFO, CAP_VFS, LEASE_READ, LEASE_WRITE, OP_QUERY_HEAP_STATS,
};
use ferrum_user_rt::uabi::{
    fixed_str_slice, CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_BENCH,
    CAP_BIT_CLOCK_PAGE, CAP_BIT_MEM_RO, CAP_BIT_POWER_CTRL, CAP_BIT_SYSINFO_RO, CAP_BIT_TTY_CTRL,
    CAP_BIT_TTY_OUT, CAP_BIT_VFS_RW, CMD_FLAG_ALIAS, OP_POWER_POWEROFF, OP_POWER_REBOOT,
    OP_QUERY_MEM_DETAIL, OP_QUERY_SLUB_DETAIL, OP_RUN_HEAP_BENCH, OP_SYS_ACPI, OP_SYS_BOOTCHART,
    OP_SYS_CLOCK_META, OP_SYS_CORE_REGS, OP_SYS_DMESG, OP_SYS_HISTORY, OP_SYS_IDT_AUDIO,
    OP_SYS_LIST_COMMANDS, OP_SYS_NVRAM, OP_SYS_SCHED, OP_SYS_TIMER_IRQ, OP_SYS_TTY, OP_SYS_VERSION,
    OP_TTY_CLEAR, OP_VFS_WRITE_FILE,
};
use ferrum_user_rt::uabi_wire::{
    BootchartWire, ClockMetaWire, CoreRegsWire, HeapBenchWire, HelpEntryWire, MemDetailWire,
    SlubDetailWire, TimerIrqWire, TtyStatusWire, VersionInfoWire, MEM_FLAG_BSP_STACK_VALID,
    MEM_FLAG_FB_PAT_WC, MEM_FLAG_IST1_STACK_VALID, MEM_FLAG_NULL_GUARD, MEM_FLAG_PAGING_ACTIVE,
    MEM_FLAG_RECLAIM_BOOT_DATA_DONE, MEM_FLAG_STACK_GUARD, MEM_FLAG_WX_ACTIVE,
    TIMER_FLAG_HPET_PRESENT, TIMER_FLAG_INTERRUPTS_ENABLED,
};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

/// Kleines beschreibbares Datenfeld zum Nachweis sauberer `.data`-Kopie & `Parked`-Resets.
static mut RUN_COUNTER: u64 = 1;

/// Hält alle Multi-Entry-Applet-Einstiegspunkte trotz Release-LTO / `--gc-sections` im Binary.
#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 15] = [
    applet_discover,
    applet_mem,
    applet_date,
    applet_faulttest,
    applet_help,
    applet_version,
    applet_clear,
    applet_heap,
    applet_sys,
    applet_uptime,
    applet_bootchart,
    applet_tty,
    applet_sys_stream,
    applet_dmesg,
    applet_power,
];

const CAPS_TTY_SYS: u32 = CAP_BIT_TTY_OUT | CAP_BIT_SYSINFO_RO;
const CAPS_TTY_CLK_SYS: u32 = CAP_BIT_TTY_OUT | CAP_BIT_CLOCK_PAGE | CAP_BIT_SYSINFO_RO;

/// Deklarative `discovery`-Tabelle aller Core-Befehle & Aliase (Single Source of Truth).
static CORE_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "help",
        4,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "help",
        "",
    ),
    CommandDescriptor::new(
        "version",
        5,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "version",
        "",
    ),
    CommandDescriptor::new(
        "clear",
        6,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_TTY_CTRL,
        "clear (Ctrl+L)",
        "",
    ),
    CommandDescriptor::new(
        "mem",
        1,
        CommandCategory::Core,
        CompletionKind::Subcommands,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_MEM_RO,
        "mem [--top]",
        "--top",
    ),
    CommandDescriptor::new(
        "heap",
        7,
        CommandCategory::Core,
        CompletionKind::Subcommands,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_MEM_RO | CAP_BIT_BENCH,
        "heap [--bench]",
        "--bench",
    ),
    CommandDescriptor::new(
        "date",
        2,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_CLK_SYS,
        "date | tz | clock",
        "",
    ),
    CommandDescriptor::new(
        "tz",
        2,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_TTY_CLK_SYS,
        "tz (alias for date)",
        "",
    ),
    CommandDescriptor::new(
        "clock",
        2,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_TTY_CLK_SYS,
        "clock (alias for date)",
        "",
    ),
    CommandDescriptor::new(
        "uptime",
        9,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_CLK_SYS,
        "uptime | timer | irq",
        "",
    ),
    CommandDescriptor::new(
        "timer",
        9,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_TTY_CLK_SYS,
        "timer (alias for uptime)",
        "",
    ),
    CommandDescriptor::new(
        "irq",
        9,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_TTY_CLK_SYS,
        "irq (alias for uptime)",
        "",
    ),
    CommandDescriptor::new(
        "sys",
        8,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "sys",
        "",
    ),
    CommandDescriptor::new(
        "bootchart",
        10,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "bootchart",
        "",
    ),
    CommandDescriptor::new(
        "tty",
        11,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "tty",
        "",
    ),
    CommandDescriptor::new(
        "idt",
        12,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "idt",
        "",
    ),
    CommandDescriptor::new(
        "acpi",
        12,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "acpi",
        "",
    ),
    CommandDescriptor::new(
        "sched",
        12,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "sched | tasks",
        "",
    ),
    CommandDescriptor::new(
        "tasks",
        12,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_TTY_SYS,
        "tasks (alias for sched)",
        "",
    ),
    CommandDescriptor::new(
        "audio",
        12,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "audio",
        "",
    ),
    CommandDescriptor::new(
        "history",
        12,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "history",
        "",
    ),
    CommandDescriptor::new(
        "nvram",
        12,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "nvram",
        "",
    ),
    CommandDescriptor::new(
        "dmesg",
        13,
        CommandCategory::Core,
        CompletionKind::Subcommands,
        0,
        CAPS_TTY_SYS | CAP_BIT_VFS_RW,
        "dmesg [--save [pfad]]",
        "--save",
    ),
    CommandDescriptor::new(
        "reboot",
        14,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_POWER_CTRL,
        "reboot",
        "",
    ),
    CommandDescriptor::new(
        "poweroff",
        14,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_POWER_CTRL,
        "poweroff | shutdown",
        "",
    ),
    CommandDescriptor::new(
        "shutdown",
        14,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAP_BIT_TTY_OUT | CAP_BIT_POWER_CTRL,
        "shutdown (alias for poweroff)",
        "",
    ),
    CommandDescriptor::new(
        "faulttest",
        3,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT,
        "faulttest",
        "",
    ),
];

/// Standard-Einstiegspunkt (`e_entry`), delegiert an Applet `0` (`__discover`).
#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}

/// Applet `0 = "__discover"`: meldet alle Core-Befehle an `COMMAND_REGISTRY` im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(CORE_COMMANDS)
}

fn call_read_struct(handle: u32, op: u16, buf: &mut [u8], words: [u64; 4]) -> i64 {
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len() as u32,
        flags: LEASE_WRITE,
    }];
    sys_call_leases(handle, op, &lease, words).status
}

fn fmt_commas(mut v: u64, buf: &mut [u8; 32]) -> &str {
    if v == 0 {
        buf[31] = b'0';
        return core::str::from_utf8(&buf[31..]).unwrap_or("0");
    }
    let mut idx = 32usize;
    let mut digits = 0usize;
    while v > 0 && idx > 0 {
        if digits > 0 && digits % 3 == 0 {
            idx -= 1;
            buf[idx] = b',';
        }
        idx -= 1;
        buf[idx] = b'0' + (v % 10) as u8;
        v /= 10;
        digits += 1;
    }
    core::str::from_utf8(&buf[idx..]).unwrap_or("0")
}

/// Applet `1 = "mem"`: detaillierter Speicher-/Paging-/Reclaim-/Stack-Report oder kompakter Boot-Selftest.
#[no_mangle]
pub extern "C" fn applet_mem() -> ! {
    let seq = unsafe {
        let cur = core::ptr::read_volatile(core::ptr::addr_of!(RUN_COUNTER));
        core::ptr::write_volatile(core::ptr::addr_of_mut!(RUN_COUNTER), cur.wrapping_add(1));
        cur
    };

    let mut out = BufWriter::<512>::new();
    let mut det_buf = [0u8; MemDetailWire::SIZE];
    let det_rc = call_read_struct(CAP_MEM_RO, OP_QUERY_MEM_DETAIL, &mut det_buf, [0; 4]);
    let det_opt = if det_rc == 0 {
        MemDetailWire::from_bytes(&det_buf)
    } else {
        None
    };

    // Immer kompakte `[RING3 mem]`-Kopfzeile ausgeben (verifiziert auch `.data`-Reset `data_seq=1`!).
    let rep = sys_call_reg(CAP_MEM_RO, OP_QUERY_HEAP_STATS, [0; 5]);
    if rep.status == 0 {
        let free_pg = rep.words[0];
        let total_pg = rep.words[1];
        let slub_bytes = rep.words[2];
        let stack_peak = rep.words[3];
        let _ = writeln!(
            out,
            "[RING3 mem] free={}/{} pg ({}/{} MiB) slub={} KiB kstack={} B data_seq={}",
            free_pg,
            total_pg,
            (free_pg * 4) / 1024,
            (total_pg * 4) / 1024,
            slub_bytes / 1024,
            stack_peak,
            seq
        );
    }

    if let Some(m) = det_opt {
        if m.uefi_total_pages > 0 {
            let p2m = |pg: u64| (pg * 4) / 1024;
            let mut b1 = [0u8; 32];
            let mut b2 = [0u8; 32];
            let mut b3 = [0u8; 32];
            let mut b4 = [0u8; 32];
            let mut b5 = [0u8; 32];
            let _ = writeln!(
                out,
                "[MEM] uefi_total={} MiB usable={} MiB bootsrv={} MiB ({} desc)",
                fmt_commas(p2m(m.uefi_total_pages), &mut b1),
                fmt_commas(p2m(m.uefi_usable_pages), &mut b2),
                fmt_commas(p2m(m.uefi_boot_services_pages), &mut b3),
                m.uefi_descriptors
            );
            let _ = writeln!(
                out,
                "[BUDDY] free={}/{} MiB | DMA32={}/{} MiB | NORM={}/{} MiB | bitmap={} KiB splits={} merges={}",
                fmt_commas(p2m(m.buddy_free_pages), &mut b1),
                fmt_commas(p2m(m.buddy_total_pages), &mut b2),
                fmt_commas(p2m(m.dma32_free_pages), &mut b3),
                fmt_commas(p2m(m.dma32_total_pages), &mut b4),
                fmt_commas(p2m(m.normal_free_pages), &mut b5),
                p2m(m.normal_total_pages),
                m.bitmap_bytes / 1024,
                m.splits,
                m.merges
            );
            let _ = write!(out, "[ORDERS 4K..16M]");
            let n_ord = (m.num_orders as usize).min(16);
            for (o, &cnt) in m.order_free_blocks.iter().enumerate().take(n_ord) {
                let _ = write!(out, " O{}={}", o, cnt);
            }
            let _ = writeln!(out);
            let has = |bit: u32| (m.flags & bit) != 0;
            let _ = writeln!(
                out,
                "[PAGING] active={} CR3=0x{:X} 2M={} 4K={} pt_frames={} FB_PAT_WC={} W^X={} RWX:{} null_guard={} stack_guard={} | reclaimed_acpi={} pg ({} KiB)",
                has(MEM_FLAG_PAGING_ACTIVE),
                m.cr3,
                m.mapped_2m,
                m.mapped_4k,
                m.pt_frames,
                has(MEM_FLAG_FB_PAT_WC),
                has(MEM_FLAG_WX_ACTIVE),
                m.rwx_pages,
                has(MEM_FLAG_NULL_GUARD),
                has(MEM_FLAG_STACK_GUARD),
                m.reclaimed_acpi_pages,
                m.reclaimed_acpi_pages.saturating_mul(4)
            );
            let total_rec = m
                .reclaimed_acpi_pages
                .saturating_add(m.reclaimed_boot_code_pages)
                .saturating_add(m.reclaimed_boot_data_pages);
            let _ = writeln!(
                out,
                "[RECLAIM] total={} KiB (acpi={} KiB, boot_code={} KiB, boot_data={} KiB [{}])",
                total_rec.saturating_mul(4),
                m.reclaimed_acpi_pages.saturating_mul(4),
                m.reclaimed_boot_code_pages.saturating_mul(4),
                m.reclaimed_boot_data_pages.saturating_mul(4),
                if has(MEM_FLAG_RECLAIM_BOOT_DATA_DONE) {
                    "done"
                } else {
                    "deferred-audio"
                }
            );
            let _ = writeln!(
                out,
                "[STACK] kernel={} KiB ({} B) | guard={} KiB ({} B, unmapped={})",
                m.kstack_bytes / 1024,
                m.kstack_bytes,
                m.kguard_bytes / 1024,
                m.kguard_bytes,
                has(MEM_FLAG_STACK_GUARD)
            );
            if has(MEM_FLAG_BSP_STACK_VALID) || has(MEM_FLAG_IST1_STACK_VALID) {
                let _ = writeln!(
                    out,
                    "[STACK] BSP={}/{} B (headroom={} B) | IST1={}/{} B (headroom={} B)",
                    m.bsp_used,
                    m.bsp_total,
                    m.bsp_headroom,
                    m.ist1_used,
                    m.ist1_total,
                    m.ist1_headroom
                );
            }
        }
    }

    let _ = out.flush_stdout();
    sys_exit(if rep.status == 0 { 0 } else { 1 })
}

fn weekday_short_from_unix(unix_secs: i64) -> &'static str {
    // 1970-01-01 war Donnerstag (index 4 bei Sun=0)
    let days = unix_secs.div_euclid(86_400);
    match (days + 4).rem_euclid(7) {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    }
}

fn fmt_hm_local(utc_min: u16, off_min: i16) -> (u16, u16) {
    let m = (utc_min as i32 + off_min as i32).rem_euclid(1440) as u16;
    (m / 60, m % 60)
}

/// Applet `2 = "date"` (`date`, `tz`, `clock`): Zero-Syscall-`ClockPage` + optionale TZ/Geo/Solar-Meta.
#[no_mangle]
pub extern "C" fn applet_date() -> ! {
    let mut out = BufWriter::<512>::new();
    let Some(clk) = ClockPageReader::map_from_handle(CAP_CLOCK_PAGE) else {
        let _ = writeln!(out, "[RING3 date] failed to map ClockPage");
        let _ = out.flush_stdout();
        sys_exit(2)
    };
    let (mono_ns, wall_ns) = clk.read_now();
    let unix_secs = wall_ns / 1_000_000_000;
    let (y, m, d, hh, mm, ss) = unix_secs_to_ymd_hms(unix_secs);
    let up_ms = mono_ns / 1_000_000;

    let mut meta_buf = [0u8; ClockMetaWire::SIZE];
    let meta_ok = call_read_struct(CAP_SYSINFO, OP_SYS_CLOCK_META, &mut meta_buf, [0; 4]) == 0;
    if meta_ok {
        if let Some(meta) = ClockMetaWire::from_bytes(&meta_buf) {
            let loc_secs = unix_secs + (meta.utc_offset_minutes as i64) * 60;
            let (ly, lm, ld, lhh, lmm, lss) = unix_secs_to_ymd_hms(loc_secs);
            let sign = if meta.utc_offset_minutes < 0 {
                '-'
            } else {
                '+'
            };
            let abs_off = meta.utc_offset_minutes.unsigned_abs();
            let _ = writeln!(
                out,
                "UTC      : {:04}-{:02}-{:02} {} {:02}:{:02}:{:02} UTC (ClockPage up={}ms)",
                y,
                m,
                d,
                weekday_short_from_unix(unix_secs),
                hh,
                mm,
                ss,
                up_ms
            );
            let _ = writeln!(
                out,
                "Local    : {:04}-{:02}-{:02} {} {:02}:{:02}:{:02} {} (UTC{}{:02}:{:02}, DST={}, rule={})",
                ly,
                lm,
                ld,
                weekday_short_from_unix(loc_secs),
                lhh,
                lmm,
                lss,
                meta.tz_abbr_str(),
                sign,
                abs_off / 60,
                abs_off % 60,
                if meta.is_dst != 0 { "on" } else { "off" },
                meta.rule_label_str()
            );
            if meta.has_geo != 0 {
                let lat_ns = if meta.lat_centi_deg >= 0 { 'N' } else { 'S' };
                let lng_ew = if meta.lng_centi_deg >= 0 { 'E' } else { 'W' };
                let lat_a = meta.lat_centi_deg.unsigned_abs();
                let lng_a = meta.lng_centi_deg.unsigned_abs();
                let _ = writeln!(
                    out,
                    "Geo (H3) : {}.{:02}{}, {}.{:02}{} (raw={})",
                    lat_a / 100,
                    lat_a % 100,
                    lat_ns,
                    lng_a / 100,
                    lng_a % 100,
                    lng_ew,
                    meta.geo_raw_str()
                );
            } else {
                let _ = writeln!(out, "Geo (H3) : n/a -> UTC fallback");
            }
            match meta.solar_kind {
                1 => {
                    let (srh, srm) = fmt_hm_local(meta.sunrise_utc_min, meta.utc_offset_minutes);
                    let (ssh, ssm) = fmt_hm_local(meta.sunset_utc_min, meta.utc_offset_minutes);
                    let _ = writeln!(
                        out,
                        "Solar    : sunrise {:02}:{:02} {} ({:02}:{:02} UTC) | sunset {:02}:{:02} {} ({:02}:{:02} UTC) | mode={}",
                        srh,
                        srm,
                        meta.tz_abbr_str(),
                        meta.sunrise_utc_min / 60,
                        meta.sunrise_utc_min % 60,
                        ssh,
                        ssm,
                        meta.tz_abbr_str(),
                        meta.sunset_utc_min / 60,
                        meta.sunset_utc_min % 60,
                        meta.light_mode_str()
                    );
                }
                2 => {
                    let _ = writeln!(
                        out,
                        "Solar    : polar day (noon={:02}:{:02} UTC) | mode={}",
                        meta.solar_noon_utc_min / 60,
                        meta.solar_noon_utc_min % 60,
                        meta.light_mode_str()
                    );
                }
                3 => {
                    let _ = writeln!(
                        out,
                        "Solar    : polar night | mode={}",
                        meta.light_mode_str()
                    );
                }
                _ => {
                    let _ = writeln!(
                        out,
                        "Solar    : fallback 06:00-18:00 UTC | mode={}",
                        meta.light_mode_str()
                    );
                }
            }
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }

    let _ = writeln!(
        out,
        "[RING3 date] {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC (uptime={}ms, zero-syscall ClockPage)",
        y, m, d, hh, mm, ss, up_ms
    );
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `3 = "faulttest"`: provoziert gezielt ein Ring-3-`#PF` (`CR2 = 0x0`) ohne Kernel-Auswirkung.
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

/// Applet `4 = "help"`: gruppierte Hilfe dynamisch aus `COMMAND_REGISTRY` + Ring-0-Builtins.
#[no_mangle]
pub extern "C" fn applet_help() -> ! {
    let mut out = BufWriter::<512>::new();
    let _ = writeln!(
        out,
        "\x1b[1;38;5;222mFerrumOS Shell (Ring-3 Utilities via __discover + Ring-0 Builtins):\x1b[0m"
    );

    const CATS: &[(CommandCategory, &str)] = &[
        (CommandCategory::Core, "Core"),
        (CommandCategory::Fs, "FS  "),
        (CommandCategory::Kbd, "Kbd "),
        (CommandCategory::Hud, "HUD "),
        (CommandCategory::Proc, "Proc"),
        (CommandCategory::Other, "Bus "),
    ];

    // Bis zu 96 Einträge in 32er-Chunks (32 * 84 B = 2688 B) vom Host holen.
    let mut entries = [HelpEntryWire {
        category: 0,
        flags: 0,
        is_builtin: 0,
        utility: [0; 16],
        name: [0; 16],
        usage: [0; 48],
    }; 96];
    let mut total_loaded = 0usize;
    let mut raw = [0u8; 32 * HelpEntryWire::SIZE];
    let mut offset = 0usize;
    loop {
        let lease = [LeaseDesc {
            user_vaddr: raw.as_mut_ptr() as u64,
            len: raw.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(
            CAP_SYSINFO,
            OP_SYS_LIST_COMMANDS,
            &lease,
            [offset as u64, 0, 0, 0],
        );
        if rep.status < 0 {
            break;
        }
        let got = rep.words[0] as usize;
        let total = rep.words[1] as usize;
        for i in 0..got {
            if total_loaded >= entries.len() {
                break;
            }
            if let Some(e) = HelpEntryWire::from_bytes(&raw[i * HelpEntryWire::SIZE..]) {
                entries[total_loaded] = e;
                total_loaded += 1;
            }
        }
        offset += got;
        if got == 0 || offset >= total || total_loaded >= entries.len() {
            break;
        }
    }

    for &(cat, label) in CATS {
        let mut first = true;
        let mut col = 8usize;
        for e in &entries[..total_loaded] {
            if e.category != (cat as u8) || (e.flags & CMD_FLAG_ALIAS) != 0 {
                continue;
            }
            let txt = if e.usage_str().is_empty() {
                e.name_str()
            } else {
                e.usage_str()
            };
            if first {
                let _ = write!(out, "  \x1b[36m{}:\x1b[0m ", label);
                first = false;
            } else if col + txt.len() + 3 > 96 {
                let _ = write!(out, "\n        ");
                col = 8;
            } else {
                let _ = write!(out, " | ");
                col += 3;
            }
            let _ = write!(out, "{}", txt);
            col += txt.len();
        }
        if !first {
            let _ = writeln!(out);
        }
    }
    let _ = writeln!(
        out,
        "  \x1b[36mPipe:\x1b[0m <cmd> | grep [-i|-v] <pat> | head [-n] N | tail [-n] N | wc | xxd  |  > / >> /mnt/data/<file>"
    );
    let _ = writeln!(
        out,
        "  \x1b[36mNav :\x1b[0m Cmd+W/E/R/S/D/Y/X/C (Kompass) | Cmd+A (Fullscreen) | Cmd+Q (Close) | PgUp/PgDn | Esc (Vim-Normal) | Esc+: (Befehl)"
    );
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `5 = "version"`: gibt Version, Ziel-Kernelprofil und BootInfo-ABI-Version aus.
#[no_mangle]
pub extern "C" fn applet_version() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; VersionInfoWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_VERSION, &mut buf, [0; 4]) == 0 {
        if let Some(v) = VersionInfoWire::from_bytes(&buf) {
            let profile = match v.target {
                0 => "kernel.a1278 (Ivy AVX 1.0)",
                1 => "kernel.a1425 (Ivy AVX 1.0 Retina)",
                2 => "kernel.a1502 (Broadwell AVX2/FMA3)",
                3 => "kernel.a1708 (Kaby Lake)",
                4 => "kernel.a1181 (Core2 SSE2/SSSE3)",
                _ => "kernel.generic",
            };
            let _ = writeln!(
                out,
                "FerrumOS v{} | {} | BootInfo ABI v{}",
                v.version_str(),
                profile,
                v.abi_version
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[VERSION] SysInfoReadOnly unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}

/// Applet `6 = "clear"`: leert Scrollback über `SessionControl` (`CAP_SESSION_CTRL`).
#[no_mangle]
pub extern "C" fn applet_clear() -> ! {
    let rep = sys_call_reg(CAP_SESSION_CTRL, OP_TTY_CLEAR, [0; 5]);
    sys_exit(if rep.status == 0 { 0 } else { 1 })
}

/// Applet `7 = "heap"`: SLUB-Klassen-Diagnose (`heap`) & Benchmark (`heap --bench`).
#[no_mangle]
pub extern "C" fn applet_heap() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<512>::new();
    if args.args().trim() == "--bench" {
        let mut buf = [0u8; HeapBenchWire::SIZE];
        if call_read_struct(CAP_MEM_RO, OP_RUN_HEAP_BENCH, &mut buf, [0; 4]) == 0 {
            if let Some(r) = HeapBenchWire::from_bytes(&buf) {
                let _ = writeln!(
                    out,
                    "[HEAP-BENCH] iters={} ops={} total={} cyc | avg={} cyc/op (~{} ns/op) csum=0x{:X}",
                    r.iterations, r.ops, r.total_cycles, r.avg_cycles, r.avg_ns, r.checksum
                );
                let _ = out.flush_stdout();
                sys_exit(0)
            }
        }
        let _ = writeln!(out, "[HEAP-BENCH] denied or unavailable");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut buf = [0u8; SlubDetailWire::SIZE];
    if call_read_struct(CAP_MEM_RO, OP_QUERY_SLUB_DETAIL, &mut buf, [0; 4]) == 0 {
        if let Some(s) = SlubDetailWire::from_bytes(&buf) {
            let _ = writeln!(
                out,
                "[HEAP] SLUB used={} B res={} B large={} B peak={} B | alloc={} free={} O(1)={}% frag={}% avg={} cyc (~{} ns) selftest={}",
                s.allocated_bytes,
                s.reserved_bytes,
                s.large_alloc_bytes,
                s.peak_bytes,
                s.alloc_count,
                s.free_count,
                s.fast_hit_pct,
                s.frag_pct,
                s.avg_cycles,
                s.avg_ns,
                s.selftest_ok != 0
            );
            let cnt = (s.class_count as usize).min(11);
            for c in &s.classes[..cnt] {
                let _ = writeln!(
                    out,
                    "  class {:>4} B: slabs={} used={}/{}",
                    c.size, c.active_slabs, c.used_slots, c.total_slots
                );
            }
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[HEAP] unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}

/// Applet `8 = "sys"`: zeigt `CR0/CR3/CR4/XCR0/MAXPHY/RSDP/SMBIOS`.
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

/// Applet `9 = "uptime"` (`uptime`, `timer`, `irq`): Timer-, IRQ- & Uptime-Diagnose.
#[no_mangle]
pub extern "C" fn applet_uptime() -> ! {
    let mut out = BufWriter::<512>::new();
    let mut buf = [0u8; TimerIrqWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_TIMER_IRQ, &mut buf, [0; 4]) == 0 {
        if let Some(t) = TimerIrqWire::from_bytes(&buf) {
            let hpet = (t.flags & TIMER_FLAG_HPET_PRESENT) != 0;
            let if_flag = usize::from((t.flags & TIMER_FLAG_INTERRUPTS_ENABLED) != 0);
            let _ = writeln!(
                out,
                "[TIMER] src={} HPET={}({} Hz) LAPIC_bus={} Hz ticks_per_ms={} target={} Hz IF={}",
                t.source_str(),
                hpet,
                t.hpet_freq_hz,
                t.lapic_bus_hz,
                t.lapic_ticks_per_ms,
                t.target_hz,
                if_flag
            );
            let _ = writeln!(
                out,
                "[IRQ  ] timer_ticks_ms={} rdtsc_ms={} apic_spurious={} apic_errors={} pic_spurious={}",
                t.ticks_ms, t.rdtsc_ms, t.apic_spurious, t.apic_errors, t.pic_spurious
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    // Fallback über Zero-Syscall-ClockPage
    if let Some(clk) = ClockPageReader::map_from_handle(CAP_CLOCK_PAGE) {
        let (mono_ns, _) = clk.read_now();
        let _ = writeln!(out, "[UPTIME] {} ms (ClockPage)", mono_ns / 1_000_000);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    sys_exit(1)
}

/// Applet `10 = "bootchart"`: zeichnet das ANSI-Balkendiagramm der Boot-Stages in Ring 3.
#[no_mangle]
pub extern "C" fn applet_bootchart() -> ! {
    let mut out = BufWriter::<512>::new();
    let mut buf = [0u8; BootchartWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_BOOTCHART, &mut buf, [0; 4]) != 0 {
        let _ = writeln!(out, "[BOOTCHART] unavailable");
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let Some(bc) = BootchartWire::from_bytes(&buf) else {
        sys_exit(1)
    };
    let cnt = (bc.count as usize).min(11);
    let mut max_ms = 1u64;
    for it in &bc.items[..cnt] {
        if it.ms > max_ms {
            max_ms = it.ms;
        }
    }
    let _ = write!(out, "\x1b[1;38;5;222m[BOOTCHART]\x1b[0m kernel_ready=");
    if bc.kernel_ready_ms >= 0 {
        let _ = write!(out, "{}ms", bc.kernel_ready_ms);
    } else {
        let _ = write!(out, "n/a");
    }
    let _ = write!(out, " | ui_settled=");
    if bc.ui_settled_ms >= 0 {
        let _ = writeln!(out, "{}ms", bc.ui_settled_ms);
    } else {
        let _ = writeln!(out, "n/a");
    }
    let mut prev_ms = 0u64;
    const BAR_W: usize = 40;
    for it in &bc.items[..cnt] {
        let ms = it.ms;
        let start_col = ((prev_ms.min(ms) as u128 * BAR_W as u128) / max_ms as u128) as usize;
        let end_col = ((ms as u128 * BAR_W as u128) / max_ms as u128).min(BAR_W as u128) as usize;
        let fill_start = start_col.min(BAR_W);
        let fill_end = end_col.max(fill_start.saturating_add(1)).min(BAR_W);
        let mut bar = [b'.'; BAR_W];
        for slot in &mut bar[fill_start..fill_end] {
            *slot = b'#';
        }
        let bar_s = core::str::from_utf8(&bar).unwrap_or("");
        let delta = ms.saturating_sub(prev_ms);
        let _ = writeln!(
            out,
            "  \x1b[36m{:<14}\x1b[0m {:>5}ms (+{:>4}ms) [{}]",
            fixed_str_slice(&it.label),
            ms,
            delta,
            bar_s
        );
        if ms > prev_ms {
            prev_ms = ms;
        }
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `11 = "tty"`: zeigt Rex-TTY-Session-Status.
#[no_mangle]
pub extern "C" fn applet_tty() -> ! {
    let mut out = BufWriter::<256>::new();
    let mut buf = [0u8; TtyStatusWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_TTY, &mut buf, [0; 4]) == 0 {
        if let Some(t) = TtyStatusWire::from_bytes(&buf) {
            let _ = writeln!(
                out,
                "[TTY] Rex session server active | clients: ForgeGlass, COM1 | scrollback_lines={} scrollback_bytes={} max_lines={} history_entries={} (max={}) session_state={}",
                t.line_count, t.buffered_bytes, t.max_lines, t.history_len, t.max_history, t.state_str()
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[TTY] unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}

fn stream_sysinfo_text(op: u16, extra_word: u64) -> i64 {
    let mut out = BufWriter::<512>::new();
    let mut chunk = [0u8; 1024];
    let mut off = 0u64;
    loop {
        let lease = [LeaseDesc {
            user_vaddr: chunk.as_mut_ptr() as u64,
            len: chunk.len() as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_SYSINFO, op, &lease, [off, extra_word, 0, 0]);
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

/// Applet `12 = "sysinfo"`: Read-Only-Stream-Befehle (`acpi`, `sched`/`tasks`, `history`, `nvram`, `idt`, `audio`).
#[no_mangle]
pub extern "C" fn applet_sys_stream() -> ! {
    let args = ExecArgsBuf::fetch();
    let rc = match args.verb() {
        "acpi" => stream_sysinfo_text(OP_SYS_ACPI, 0),
        "sched" | "tasks" => stream_sysinfo_text(OP_SYS_SCHED, 0),
        "history" => stream_sysinfo_text(OP_SYS_HISTORY, 0),
        "nvram" => stream_sysinfo_text(OP_SYS_NVRAM, 0),
        "idt" => stream_sysinfo_text(OP_SYS_IDT_AUDIO, 0),
        "audio" => stream_sysinfo_text(OP_SYS_IDT_AUDIO, 1),
        _ => 1,
    };
    sys_exit(rc)
}

/// Applet `13 = "dmesg"`: zeigt Scrollback-Log oder speichert es via `VfsGateway` (`dmesg --save [pfad]`).
#[no_mangle]
pub extern "C" fn applet_dmesg() -> ! {
    let args = ExecArgsBuf::fetch();
    let trimmed = args.args().trim();
    if let Some(rest) = trimmed.strip_prefix("--save") {
        let path = if rest.trim().is_empty() {
            "/mnt/data/dmesg.log"
        } else {
            rest.trim()
        };
        let mut out = BufWriter::<256>::new();
        let mut chunk = [0u8; 1024];
        let mut off = 0u64;
        let mut first = true;
        let mut total_written = 0usize;
        loop {
            let lease = [LeaseDesc {
                user_vaddr: chunk.as_mut_ptr() as u64,
                len: chunk.len() as u32,
                flags: LEASE_WRITE,
            }];
            let rep = sys_call_leases(CAP_SYSINFO, OP_SYS_DMESG, &lease, [off, 0, 0, 0]);
            if rep.status < 0 {
                let _ = writeln!(out, "[DMESG-ERR] read failed (rc={})", rep.status);
                let _ = out.flush_stdout();
                sys_exit(1)
            }
            let got = (rep.words[0] as usize).min(chunk.len());
            let total = rep.words[1];
            if got == 0 && !first {
                break;
            }
            let w_leases = [
                LeaseDesc {
                    user_vaddr: path.as_ptr() as u64,
                    len: path.len() as u32,
                    flags: LEASE_READ,
                },
                LeaseDesc {
                    user_vaddr: chunk.as_ptr() as u64,
                    len: got as u32,
                    flags: LEASE_READ,
                },
            ];
            let mode = u64::from(!first); // 0 = create/truncate, 1 = append
            let wrep = sys_call_leases(CAP_VFS, OP_VFS_WRITE_FILE, &w_leases, [mode, 0, 0, 0]);
            if wrep.status < 0 {
                let _ = writeln!(
                    out,
                    "[DMESG-ERR] save '{}' rejected (rc={})",
                    path, wrep.status
                );
                let _ = out.flush_stdout();
                sys_exit(1)
            }
            first = false;
            total_written += got;
            off = off.saturating_add(got as u64);
            if got == 0 || off >= total {
                break;
            }
        }
        let _ = writeln!(out, "[DMESG] saved {} B -> {}", total_written, path);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let rc = stream_sysinfo_text(OP_SYS_DMESG, 0);
    sys_exit(rc)
}

/// Applet `14 = "power"` (`reboot`, `poweroff`, `shutdown`): ruft `PowerControl` (Slot `8`) auf.
#[no_mangle]
pub extern "C" fn applet_power() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<128>::new();
    let (op, msg) = match args.verb() {
        "reboot" => (
            OP_POWER_REBOOT,
            "[POWER] Syncing VFS/storage & rebooting...\n",
        ),
        _ => (
            OP_POWER_POWEROFF,
            "[POWER] Syncing VFS/storage & ACPI S5 poweroff...\n",
        ),
    };
    let rep = sys_call_reg(CAP_POWER, op, [0; 5]);
    if rep.status == 0 {
        let _ = write!(out, "{}", msg);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    let _ = writeln!(out, "[POWER] PowerControl denied (rc={})", rep.status);
    let _ = out.flush_stdout();
    sys_exit(1)
}
