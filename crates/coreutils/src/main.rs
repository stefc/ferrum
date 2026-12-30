//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `coreutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle Microkernel-Steuerungs- und Kern-Diagnosebefehle direkt ohne `run`:
//! `version`, `mem`, `heap`, `date`/`tz`/`clock`, `uptime`/`timer`/`irq`,
//! `sys`, `idt`, `acpi`, `bootchart`, `dmesg`, `audio`, `nvram`, `reboot`, `poweroff`/`shutdown`.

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
    CAP_SYSINFO, CAP_VFS, LEASE_READ, LEASE_WRITE, OP_QUERY_HEAP_STATS,
};
use ferrum_user_rt::uabi::{
    fixed_str_slice, CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_BENCH,
    CAP_BIT_CLOCK_PAGE, CAP_BIT_MEM_RO, CAP_BIT_POWER_CTRL, CAP_BIT_SYSINFO_RO, CAP_BIT_TTY_OUT,
    CAP_BIT_VFS_RW, CMD_FLAG_ALIAS, OP_POWER_POWEROFF, OP_POWER_REBOOT, OP_QUERY_MEM_DETAIL,
    OP_QUERY_SLUB_DETAIL, OP_RUN_HEAP_BENCH, OP_SYS_ACPI, OP_SYS_BOOTCHART, OP_SYS_CLOCK_META,
    OP_SYS_CORE_REGS, OP_SYS_DMESG, OP_SYS_IDT_AUDIO, OP_SYS_NVRAM, OP_SYS_TIMER_IRQ,
    OP_SYS_VERSION, OP_VFS_WRITE_FILE,
};
use ferrum_user_rt::uabi_wire::{
    BootchartWire, ClockMetaWire, CoreRegsWire, HeapBenchWire, MemDetailWire, SlubDetailWire,
    TimerIrqWire, VersionInfoWire, MEM_FLAG_BSP_STACK_VALID, MEM_FLAG_FB_PAT_WC,
    MEM_FLAG_IST1_STACK_VALID, MEM_FLAG_NULL_GUARD, MEM_FLAG_PAGING_ACTIVE,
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
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 12] = [
    applet_discover,
    applet_mem,
    applet_date,
    applet_version,
    applet_heap,
    applet_sys,
    applet_uptime,
    applet_bootchart,
    applet_sys_stream,
    applet_dmesg,
    applet_power,
    applet_uname,
];

const CAPS_TTY_SYS: u32 = CAP_BIT_TTY_OUT | CAP_BIT_SYSINFO_RO;
const CAPS_TTY_CLK_SYS: u32 = CAP_BIT_TTY_OUT | CAP_BIT_CLOCK_PAGE | CAP_BIT_SYSINFO_RO;

/// Deklarative `discovery`-Tabelle aller Microkernel-Steuerungsbefehle & Aliase.
static CORE_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "version",
        3,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "version",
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
        4,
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
        6,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_CLK_SYS,
        "uptime | timer | irq",
        "",
    ),
    CommandDescriptor::new(
        "timer",
        6,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_TTY_CLK_SYS,
        "timer (alias for uptime)",
        "",
    ),
    CommandDescriptor::new(
        "irq",
        6,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_TTY_CLK_SYS,
        "irq (alias for uptime)",
        "",
    ),
    CommandDescriptor::new(
        "sys",
        5,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "sys",
        "",
    ),
    CommandDescriptor::new(
        "bootchart",
        7,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "bootchart",
        "",
    ),
    CommandDescriptor::new(
        "idt",
        8,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "idt",
        "",
    ),
    CommandDescriptor::new(
        "acpi",
        8,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "acpi",
        "",
    ),
    CommandDescriptor::new(
        "audio",
        8,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "audio",
        "",
    ),
    CommandDescriptor::new(
        "nvram",
        8,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "nvram",
        "",
    ),
    CommandDescriptor::new(
        "dmesg",
        9,
        CommandCategory::Core,
        CompletionKind::Subcommands,
        0,
        CAPS_TTY_SYS | CAP_BIT_VFS_RW,
        "dmesg [--save [pfad]]",
        "--save",
    ),
    CommandDescriptor::new(
        "reboot",
        10,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_POWER_CTRL,
        "reboot",
        "",
    ),
    CommandDescriptor::new(
        "poweroff",
        10,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_POWER_CTRL,
        "poweroff | shutdown",
        "",
    ),
    CommandDescriptor::new(
        "shutdown",
        10,
        CommandCategory::Core,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAP_BIT_TTY_OUT | CAP_BIT_POWER_CTRL,
        "shutdown (alias for poweroff)",
        "",
    ),
    CommandDescriptor::new(
        "uname",
        11,
        CommandCategory::Core,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "uname [-s|-r|-v|-m|-p|-i|-o|-a|-A|--all-labeled]",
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

/// Applet `3 = "version"`: gibt Version, Ziel-Kernelprofil und BootInfo-ABI-Version aus.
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

/// Applet `11 = "uname"`: Cleanroom-POSIX-`uname` (`[UX-09]` `#11`) mit `ϜerrumΩΣ` im GOP-Terminal
/// und automatischer `FerrumOS`-Transliteration auf `COM1`.
#[no_mangle]
pub extern "C" fn applet_uname() -> ! {
    let exec_args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<512>::new();
    let mut s_f = false;
    let mut r_f = false;
    let mut v_f = false;
    let mut m_f = false;
    let mut p_f = false;
    let mut i_f = false;
    let mut o_f = false;
    let mut labeled = false;

    for tok in exec_args.args().split_ascii_whitespace() {
        match tok {
            "--all" => {
                s_f = true;
                r_f = true;
                v_f = true;
                m_f = true;
                p_f = true;
                i_f = true;
                o_f = true;
            }
            "--all-labeled" => {
                s_f = true;
                r_f = true;
                v_f = true;
                m_f = true;
                p_f = true;
                i_f = true;
                o_f = true;
                labeled = true;
            }
            s if s.starts_with('-') && s.len() > 1 && !s.starts_with("--") => {
                for ch in s[1..].chars() {
                    match ch {
                        's' => s_f = true,
                        'r' => r_f = true,
                        'v' => v_f = true,
                        'm' => m_f = true,
                        'p' => p_f = true,
                        'i' => i_f = true,
                        'o' => o_f = true,
                        'a' => {
                            s_f = true;
                            r_f = true;
                            v_f = true;
                            m_f = true;
                            p_f = true;
                            i_f = true;
                            o_f = true;
                        }
                        'A' => {
                            s_f = true;
                            r_f = true;
                            v_f = true;
                            m_f = true;
                            p_f = true;
                            i_f = true;
                            o_f = true;
                            labeled = true;
                        }
                        _ => {
                            let _ = writeln!(out, "uname: unknown option '-{}'", ch);
                            let _ = out.flush_stdout();
                            sys_exit(1)
                        }
                    }
                }
            }
            _ => {
                let _ = writeln!(out, "uname: unexpected operand '{}'", tok);
                let _ = out.flush_stdout();
                sys_exit(1)
            }
        }
    }
    if !(s_f || r_f || v_f || m_f || p_f || i_f || o_f) {
        s_f = true;
    }

    let mut buf = [0u8; VersionInfoWire::SIZE];
    let (rel, ver, plat) = if call_read_struct(CAP_SYSINFO, OP_SYS_VERSION, &mut buf, [0; 4]) == 0 {
        if let Some(v) = VersionInfoWire::from_bytes(&buf) {
            let (vp, pp) = match v.target {
                0 => ("kernel.a1278", "MacBookPro9,2"),
                1 => ("kernel.a1425", "MacBookPro10,2"),
                2 => ("kernel.a1502", "MacBookPro12,1"),
                3 => ("kernel.a1708", "MacBookPro14,1"),
                4 => ("kernel.a1181", "MacBook5,2"),
                _ => ("kernel.generic", "x86_64-pc"),
            };
            (v, vp, pp)
        } else {
            let _ = writeln!(out, "[UNAME] VersionInfoWire decode failed");
            let _ = out.flush_stdout();
            sys_exit(1)
        }
    } else {
        let _ = writeln!(out, "[UNAME] SysInfoReadOnly unavailable");
        let _ = out.flush_stdout();
        sys_exit(1)
    };

    let sysname = "ϜerrumΩΣ";
    let release = rel.version_str();
    let machine = "x86_64";
    let processor = "x86_64";
    let os = "ϜerrumΩΣ";

    if labeled {
        let _ = writeln!(out, "System    : {}", sysname);
        let _ = writeln!(out, "Release   : {}", release);
        let _ = writeln!(out, "Version   : {}", ver);
        let _ = writeln!(out, "Machine   : {}", machine);
        let _ = writeln!(out, "Processor : {}", processor);
        let _ = writeln!(out, "Platform  : {}", plat);
        let _ = writeln!(out, "OS        : {}", os);
    } else {
        let fields = [
            (s_f, sysname),
            (r_f, release),
            (v_f, ver),
            (m_f, machine),
            (p_f, processor),
            (i_f, plat),
            (o_f, os),
        ];
        let mut first = true;
        for (en, val) in fields {
            if !en {
                continue;
            }
            if !first {
                let _ = write!(out, " ");
            }
            let _ = write!(out, "{}", val);
            first = false;
        }
        let _ = writeln!(out);
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}

/// Applet `5 = "heap"`: SLUB-Klassen-Diagnose (`heap`) & Benchmark (`heap --bench`).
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

type Rgb = (u8, u8, u8);
type BadgePalette = (Rgb, Rgb, Rgb, Rgb);

/// Farbpalette für `[XYZ]`-Badges gemäß `assets/icons.webp` (`01`..`15`).
/// `(c0, c1, text_rgb, bar_accent_rgb)` — alle Zellen erfüllen WCAG >= 4,5:1.
const ICON_BADGE_PALETTE: [BadgePalette; 15] = [
    (
        (0x2C, 0x17, 0x50),
        (0x76, 0x24, 0xB5),
        (0xFF, 0xFF, 0xFF),
        (0xC0, 0x7C, 0xFF),
    ), // 01 BOO
    (
        (0x16, 0x10, 0x63),
        (0x43, 0x30, 0xCE),
        (0xFF, 0xFF, 0xFF),
        (0x8E, 0x80, 0xFF),
    ), // 02 IDT
    (
        (0x0A, 0x22, 0x66),
        (0x20, 0x54, 0xDF),
        (0xFF, 0xFF, 0xFF),
        (0x6B, 0xA0, 0xFF),
    ), // 03 MEM
    (
        (0x08, 0x36, 0x6E),
        (0x16, 0x7C, 0xC4),
        (0xFF, 0xFF, 0xFF),
        (0x6E, 0xC6, 0xF2),
    ), // 04 IRQ
    (
        (0x07, 0x8F, 0xA8),
        (0x5A, 0xEF, 0xF8),
        (0x08, 0x0A, 0x0F),
        (0x54, 0xE6, 0xFA),
    ), // 05 SMP
    (
        (0x08, 0x96, 0x80),
        (0x55, 0xF2, 0xDD),
        (0x08, 0x0A, 0x0F),
        (0x42, 0xEB, 0xCE),
    ), // 06 VTD
    (
        (0x0A, 0x8E, 0x68),
        (0x54, 0xEC, 0xA8),
        (0x08, 0x0A, 0x0F),
        (0x4A, 0xE8, 0xA8),
    ), // 07 AUD
    (
        (0x16, 0x9E, 0x3C),
        (0x5F, 0xF7, 0x92),
        (0x08, 0x0A, 0x0F),
        (0x58, 0xF0, 0x82),
    ), // 08 PCI
    (
        (0x35, 0xA2, 0x22),
        (0x88, 0xF8, 0x6C),
        (0x08, 0x0A, 0x0F),
        (0x7C, 0xF0, 0x56),
    ), // 09 USB
    (
        (0x75, 0xA2, 0x12),
        (0xCC, 0xF8, 0x6A),
        (0x08, 0x0A, 0x0F),
        (0xC2, 0xEE, 0x52),
    ), // 10 STO
    (
        (0xB5, 0x8E, 0x14),
        (0xF4, 0xE8, 0x7C),
        (0x08, 0x0A, 0x0F),
        (0xF5, 0xDC, 0x42),
    ), // 11 VFS
    (
        (0xB8, 0x70, 0x16),
        (0xFF, 0xCA, 0x7A),
        (0x08, 0x0A, 0x0F),
        (0xFA, 0xBC, 0x4A),
    ), // 12 SYS
    (
        (0xBD, 0x4C, 0x06),
        (0xFF, 0xA8, 0x3E),
        (0x08, 0x0A, 0x0F),
        (0xFF, 0x9E, 0x3A),
    ), // 13 HUD
    (
        (0x6E, 0x1B, 0x0E),
        (0xC4, 0x4A, 0x2D),
        (0xFF, 0xFF, 0xFF),
        (0xE0, 0x78, 0x5A),
    ), // 14 (res.)
    (
        (0x68, 0x1A, 0x0B),
        (0xB5, 0x5B, 0x34),
        (0xFF, 0xFF, 0xFF),
        (0xEA, 0x9B, 0x62),
    ), // 15 GUI
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum BootchartMode {
    Boxed,
    Ascii,
    Json,
    Yaml,
    Help,
}

#[inline]
const fn lerp_ch(a: u8, b: u8, num: usize, den: usize) -> u8 {
    let ai = a as i32;
    let bi = b as i32;
    let v = ai + ((bi - ai) * num as i32) / den as i32;
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

#[inline]
const fn lerp_rgb(c0: (u8, u8, u8), c1: (u8, u8, u8), num: usize, den: usize) -> (u8, u8, u8) {
    (
        lerp_ch(c0.0, c1.0, num, den),
        lerp_ch(c0.1, c1.1, num, den),
        lerp_ch(c0.2, c1.2, num, den),
    )
}

fn fmt_sec_sep(us: u64, sep: char, buf: &mut [u8; 16]) -> usize {
    let centi = (us.saturating_add(5_000)) / 10_000;
    let whole = centi / 100;
    let frac = centi % 100;
    let mut s = StackFmt::<16> { buf, len: 0 };
    let _ = write!(s, "{}{}{:02} s", whole, sep, frac);
    s.len
}

fn fmt_delta_comma(delta_us: u64, buf: &mut [u8; 16]) -> usize {
    let mut s = StackFmt::<16> { buf, len: 0 };
    if delta_us < 1_000_000 {
        let tenths = (delta_us.saturating_add(50)) / 100;
        let _ = write!(s, "+{},{} ms", tenths / 10, tenths % 10);
    } else {
        let centi = (delta_us.saturating_add(5_000)) / 10_000;
        let _ = write!(s, "+{},{:02} s", centi / 100, centi % 100);
    }
    s.len
}

struct StackFmt<'a, const N: usize> {
    buf: &'a mut [u8; N],
    len: usize,
}

impl<'a, const N: usize> core::fmt::Write for StackFmt<'a, N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            if self.len < N {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        Ok(())
    }
}

fn write_json_str(out: &mut BufWriter<512>, s: &str) {
    let _ = write!(out, "\"");
    for ch in s.chars() {
        match ch {
            '"' => {
                let _ = write!(out, "\\\"");
            }
            '\\' => {
                let _ = write!(out, "\\\\");
            }
            _ => {
                let _ = write!(out, "{}", ch);
            }
        }
    }
    let _ = write!(out, "\"");
}

fn write_ms_dot(out: &mut BufWriter<512>, us: u64) {
    let tenths = (us.saturating_add(50)) / 100;
    let _ = write!(out, "{}.{}", tenths / 10, tenths % 10);
}

fn write_opt_ms_dot(out: &mut BufWriter<512>, val_us: i64) {
    if val_us >= 0 {
        write_ms_dot(out, val_us as u64);
    } else {
        let _ = write!(out, "null");
    }
}

/// Berechnet `(axis_max_us, cols_per_sec, label_step_sec)` für die `48`-Spalten-Zeitachse.
fn compute_axis_scale(total_us: u64) -> (u64, usize, u64) {
    const MAX_COL: usize = 45;
    if total_us <= 1_000_000 {
        return (1_000_000, MAX_COL, 1);
    }
    let sec_ceil = total_us.div_ceil(1_000_000);
    let cols_per_sec = (MAX_COL / sec_ceil as usize).max(1);
    let axis_max_us = sec_ceil.saturating_mul(1_000_000);
    let label_step = if sec_ceil > 14 {
        5
    } else if sec_ceil > 7 {
        2
    } else {
        1
    };
    (axis_max_us, cols_per_sec, label_step)
}

/// Applet `10 = "bootchart"`: gerahmte End-to-End-Boot-Zeitachse (`--ascii`, `--json`, `--yaml`, `--help`).
#[no_mangle]
pub extern "C" fn applet_bootchart() -> ! {
    let exec_args = ExecArgsBuf::fetch();
    let mut mode: Option<BootchartMode> = None;
    let mut out = BufWriter::<512>::new();

    for tok in exec_args.args().split_ascii_whitespace() {
        let parsed = match tok {
            "--ascii" | "-a" => BootchartMode::Ascii,
            "--json" | "-j" => BootchartMode::Json,
            "--yaml" | "-y" => BootchartMode::Yaml,
            "--help" | "-h" => BootchartMode::Help,
            _ => {
                let _ = writeln!(out, "bootchart: unknown option '{}' (try --help)", tok);
                let _ = out.flush_stdout();
                sys_exit(2);
            }
        };
        if parsed == BootchartMode::Help {
            mode = Some(BootchartMode::Help);
            break;
        }
        if let Some(prev) = mode {
            if prev != parsed {
                let _ = writeln!(
                    out,
                    "bootchart: conflicting output flags (--ascii, --json, --yaml are mutually exclusive)"
                );
                let _ = out.flush_stdout();
                sys_exit(2);
            }
        }
        mode = Some(parsed);
    }

    let mode = mode.unwrap_or(BootchartMode::Boxed);
    if mode == BootchartMode::Help {
        let _ = writeln!(
            out,
            "Usage: bootchart [--ascii|-a | --json|-j | --yaml|-y | --help|-h]"
        );
        let _ = out.flush_stdout();
        sys_exit(0);
    }

    let mut buf = [0u8; BootchartWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_BOOTCHART, &mut buf, [0; 4]) != 0 {
        let _ = writeln!(out, "[BOOTCHART] unavailable");
        let _ = out.flush_stdout();
        sys_exit(1);
    }
    let Some(bc) = BootchartWire::from_bytes(&buf) else {
        sys_exit(1);
    };
    let cnt = (bc.count as usize).min(bc.items.len());
    let mut total_us = 0u64;
    for it in &bc.items[..cnt] {
        if it.end_us > total_us {
            total_us = it.end_us;
        }
    }

    if mode == BootchartMode::Json {
        let total_ms = (total_us.saturating_add(500)) / 1_000;
        let _ = writeln!(out, "{{");
        let _ = writeln!(out, "  \"schema_version\": 1,");
        let _ = writeln!(out, "  \"unit\": \"ms\",");
        let _ = write!(out, "  \"bootloader_ms\": ");
        write_opt_ms_dot(&mut out, bc.bootloader_us);
        let _ = writeln!(out, ",");
        let _ = write!(out, "  \"kernel_ready_ms\": ");
        write_opt_ms_dot(&mut out, bc.kernel_ready_us);
        let _ = writeln!(out, ",");
        let _ = write!(out, "  \"ui_settled_ms\": ");
        write_opt_ms_dot(&mut out, bc.ui_settled_us);
        let _ = writeln!(out, ",");
        let _ = write!(out, "  \"total_ms\": ");
        write_ms_dot(&mut out, total_us);
        let _ = writeln!(out, ",");
        let _ = writeln!(
            out,
            "  \"total_s\": {}.{:03},",
            total_ms / 1_000,
            total_ms % 1_000
        );
        let _ = writeln!(out, "  \"stages\": [");
        let _ = out.flush_stdout();
        let mut prev_us = 0u64;
        for (idx, it) in bc.items[..cnt].iter().enumerate() {
            let end_us = it.end_us.max(prev_us);
            let dur_us = end_us.saturating_sub(prev_us);
            let _ = writeln!(out, "    {{");
            let _ = writeln!(out, "      \"index\": {},", idx);
            let _ = write!(out, "      \"code\": ");
            write_json_str(&mut out, fixed_str_slice(&it.code));
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"name\": ");
            write_json_str(&mut out, fixed_str_slice(&it.label));
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"start_ms\": ");
            write_ms_dot(&mut out, prev_us);
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"end_ms\": ");
            write_ms_dot(&mut out, end_us);
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"duration_ms\": ");
            write_ms_dot(&mut out, dur_us);
            let _ = writeln!(out);
            let _ = writeln!(out, "    }}{}", if idx + 1 < cnt { "," } else { "" });
            let _ = out.flush_stdout();
            prev_us = end_us;
        }
        let _ = writeln!(out, "  ]");
        let _ = writeln!(out, "}}");
        let _ = out.flush_stdout();
        sys_exit(0);
    }

    if mode == BootchartMode::Yaml {
        let total_ms = (total_us.saturating_add(500)) / 1_000;
        let _ = writeln!(out, "schema_version: 1");
        let _ = writeln!(out, "unit: ms");
        let _ = write!(out, "bootloader_ms: ");
        write_opt_ms_dot(&mut out, bc.bootloader_us);
        let _ = writeln!(out);
        let _ = write!(out, "kernel_ready_ms: ");
        write_opt_ms_dot(&mut out, bc.kernel_ready_us);
        let _ = writeln!(out);
        let _ = write!(out, "ui_settled_ms: ");
        write_opt_ms_dot(&mut out, bc.ui_settled_us);
        let _ = writeln!(out);
        let _ = write!(out, "total_ms: ");
        write_ms_dot(&mut out, total_us);
        let _ = writeln!(out);
        let _ = writeln!(out, "total_s: {}.{:03}", total_ms / 1_000, total_ms % 1_000);
        let _ = writeln!(out, "stages:");
        let _ = out.flush_stdout();
        let mut prev_us = 0u64;
        for (idx, it) in bc.items[..cnt].iter().enumerate() {
            let end_us = it.end_us.max(prev_us);
            let dur_us = end_us.saturating_sub(prev_us);
            let _ = writeln!(out, "  - index: {}", idx);
            let _ = writeln!(out, "    code: {}", fixed_str_slice(&it.code));
            let _ = writeln!(out, "    name: {}", fixed_str_slice(&it.label));
            let _ = write!(out, "    start_ms: ");
            write_ms_dot(&mut out, prev_us);
            let _ = writeln!(out);
            let _ = write!(out, "    end_ms: ");
            write_ms_dot(&mut out, end_us);
            let _ = writeln!(out);
            let _ = write!(out, "    duration_ms: ");
            write_ms_dot(&mut out, dur_us);
            let _ = writeln!(out);
            let _ = out.flush_stdout();
            prev_us = end_us;
        }
        sys_exit(0);
    }

    // Boxed / ASCII (`92` sichtbare Spalten, `PLOT_W = 48`).
    const BOX_W: usize = 92;
    const PLOT_W: usize = 48;
    let ascii = mode == BootchartMode::Ascii;
    let (axis_max_us, cols_per_sec, label_step) = compute_axis_scale(total_us);
    let step_us = (axis_max_us / 45).max(1);

    let mut k_buf = [0u8; 16];
    let mut u_buf = [0u8; 16];
    let mut t_buf = [0u8; 16];
    let k_s = if bc.kernel_ready_us >= 0 {
        let n = fmt_sec_sep(bc.kernel_ready_us as u64, ',', &mut k_buf);
        core::str::from_utf8(&k_buf[..n]).unwrap_or("n/a")
    } else {
        "n/a"
    };
    let u_s = if bc.ui_settled_us >= 0 {
        let n = fmt_sec_sep(bc.ui_settled_us as u64, ',', &mut u_buf);
        core::str::from_utf8(&u_buf[..n]).unwrap_or("n/a")
    } else {
        "n/a"
    };
    let t_n = fmt_sec_sep(total_us, ',', &mut t_buf);
    let t_s = core::str::from_utf8(&t_buf[..t_n]).unwrap_or("0,00 s");

    // Kopfzeile (`92` sichtbare Zeichen)
    let title_plain_len = 3 + 9 + 10 + k_s.len() + 6 + u_s.len() + 10 + t_s.len() + 1;
    let dash_fill = BOX_W.saturating_sub(title_plain_len + 1);
    if ascii {
        let _ = write!(
            out,
            "+- BOOTCHART | Kernel {} | UI {} | Gesamt {} ",
            k_s, u_s, t_s
        );
        for _ in 0..dash_fill {
            let _ = write!(out, "-");
        }
        let _ = writeln!(out, "+");
    } else {
        let _ = write!(
            out,
            "\x1b[38;5;173m╭─ \x1b[1;38;5;222mBOOTCHART\x1b[0;38;2;200;210;226m · Kernel {} · UI {} · Gesamt {} \x1b[38;5;173m",
            k_s, u_s, t_s
        );
        for _ in 0..dash_fill {
            let _ = write!(out, "─");
        }
        let _ = writeln!(out, "╮\x1b[0m");
    }
    let _ = out.flush_stdout();

    let mut prev_us = 0u64;
    for it in &bc.items[..cnt] {
        let end_us = it.end_us.max(prev_us);
        let delta_us = end_us.saturating_sub(prev_us);
        let code = fixed_str_slice(&it.code);
        let label = fixed_str_slice(&it.label);
        let mut e_buf = [0u8; 16];
        let mut d_buf = [0u8; 16];
        let e_n = fmt_sec_sep(end_us, ',', &mut e_buf);
        let d_n = fmt_delta_comma(delta_us, &mut d_buf);
        let e_s = core::str::from_utf8(&e_buf[..e_n]).unwrap_or("0,00 s");
        let d_s = core::str::from_utf8(&d_buf[..d_n]).unwrap_or("+0,0 ms");

        let c_start = ((prev_us as u128 * 45u128 + axis_max_us as u128 / 2) / axis_max_us as u128)
            .min((PLOT_W - 1) as u128) as usize;
        let bar_w = if delta_us < step_us {
            1usize
        } else if delta_us < step_us.saturating_mul(2) {
            2usize
        } else {
            let c_end = ((end_us as u128 * 45u128 + axis_max_us as u128 / 2) / axis_max_us as u128)
                .min((PLOT_W - 1) as u128) as usize;
            (c_end.saturating_sub(c_start) + 1).max(3)
        }
        .min(PLOT_W.saturating_sub(c_start));

        if ascii {
            let _ = write!(out, "| [{:<3}] {:<15} {:>6} {:>9}  ", code, label, e_s, d_s);
            for i in 0..PLOT_W {
                if i < c_start || i >= c_start + bar_w {
                    let _ = write!(out, " ");
                } else if bar_w == 1 {
                    let _ = write!(out, "|");
                } else if i == c_start || i == c_start + bar_w - 1 {
                    let _ = write!(out, "+");
                } else {
                    let _ = write!(out, "-");
                }
            }
            let _ = writeln!(out, " |");
        } else {
            let pal = ICON_BADGE_PALETTE[(it.icon_idx as usize).min(ICON_BADGE_PALETTE.len() - 1)];
            let (c0, c1, fg, accent) = pal;
            let _ = write!(out, "\x1b[38;5;173m│\x1b[0m ");
            // 5-Zellen-Badge `[XYZ]` mit Hybrid-Gradient (`48;2` Fallback + `48:8:1` Pixel-Gradient)
            let mut badge = [b' '; 5];
            badge[0] = b'[';
            let cb = code.as_bytes();
            for j in 0..3 {
                if j < cb.len() {
                    badge[1 + j] = cb[j];
                }
            }
            badge[4] = b']';
            for (k, &ch_b) in badge.iter().enumerate() {
                let s0 = lerp_rgb(c0, c1, k, 5);
                let s1 = lerp_rgb(c0, c1, k + 1, 5);
                let sm = lerp_rgb(c0, c1, k * 2 + 1, 10);
                let _ = write!(
                    out,
                    "\x1b[1;38;2;{};{};{};48;2;{};{};{};48:8:1:{}:{}:{}:{}:{}:{}m{}",
                    fg.0,
                    fg.1,
                    fg.2,
                    sm.0,
                    sm.1,
                    sm.2,
                    s0.0,
                    s0.1,
                    s0.2,
                    s1.0,
                    s1.1,
                    s1.2,
                    ch_b as char
                );
            }
            let _ = write!(
                out,
                "\x1b[0m {:<15} \x1b[38;2;200;210;226m{:>6}\x1b[0m \x1b[38;2;{};{};{}m{:>9}\x1b[0m  ",
                label, e_s, accent.0, accent.1, accent.2, d_s
            );
            // Balken mit `SGR 53` (`capped_vertical`), sodass vertikale Linien nicht verschmelzen.
            let _ = write!(out, "\x1b[53;38;2;{};{};{}m", accent.0, accent.1, accent.2);
            for i in 0..PLOT_W {
                if i < c_start || i >= c_start + bar_w {
                    let _ = write!(out, " ");
                } else if bar_w == 1 {
                    let _ = write!(out, "│");
                } else if i == c_start {
                    let _ = write!(out, "├");
                } else if i == c_start + bar_w - 1 {
                    let _ = write!(out, "┤");
                } else {
                    let _ = write!(out, "─");
                }
            }
            let _ = writeln!(out, "\x1b[0m \x1b[38;5;173m│\x1b[0m");
        }
        let _ = out.flush_stdout();
        prev_us = end_us;
    }

    // Footer-Zeile 1: Legende + Achsenlinie mit 1,0-s-Ticks
    if ascii {
        let _ = write!(out, "| Dauer: | <67ms ++ <133ms +-+ Spanne    ");
        for i in 0..PLOT_W {
            if i == 0 || (cols_per_sec > 0 && i % cols_per_sec == 0) {
                let _ = write!(out, "+");
            } else {
                let _ = write!(out, "-");
            }
        }
        let _ = writeln!(out, " |");
    } else {
        let _ = write!(
            out,
            "\x1b[38;5;173m│\x1b[0m \x1b[38;2;150;162;182mDauer: \x1b[53m│\x1b[55m <67ms \x1b[53m├┤\x1b[55m <133ms \x1b[53m├─┤\x1b[55m Spanne\x1b[0m    "
        );
        for i in 0..PLOT_W {
            if i == 0 {
                let _ = write!(out, "\x1b[38;5;222m├\x1b[38;5;173m");
            } else if cols_per_sec > 0 && i % cols_per_sec == 0 {
                let _ = write!(out, "\x1b[38;5;222m┼\x1b[38;5;173m");
            } else {
                let _ = write!(out, "─");
            }
        }
        let _ = writeln!(out, "\x1b[0m \x1b[38;5;173m│\x1b[0m");
    }

    // Footer-Zeile 2: Zeitachsen-Labels (`0,0 s`, `1,0 s`, ...)
    let mut axis_lbl = [b' '; PLOT_W];
    let max_sec = axis_max_us / 1_000_000;
    let mut s = 0u64;
    while s <= max_sec {
        if s.is_multiple_of(label_step) {
            let pos = (s as usize).saturating_mul(cols_per_sec);
            let mut lbuf = [0u8; 8];
            let mut lf = StackFmt::<8> {
                buf: &mut lbuf,
                len: 0,
            };
            let _ = write!(lf, "{},0 s", s);
            let len = lf.len;
            if pos + len <= PLOT_W {
                axis_lbl[pos..pos + len].copy_from_slice(&lbuf[..len]);
            }
        }
        s += 1;
    }
    let axis_str = core::str::from_utf8(&axis_lbl).unwrap_or("");
    if ascii {
        let _ = writeln!(
            out,
            "| Zeitachse (RDTSC | 1,0 s Raster)       {} |",
            axis_str
        );
        let _ = write!(out, "+");
        for _ in 0..(BOX_W - 2) {
            let _ = write!(out, "-");
        }
        let _ = writeln!(out, "+");
    } else {
        let _ = writeln!(
            out,
            "\x1b[38;5;173m│\x1b[0m \x1b[38;2;150;162;182mZeitachse (RDTSC · 1,0 s Raster)\x1b[0m       \x1b[38;5;222m{}\x1b[0m \x1b[38;5;173m│\x1b[0m",
            axis_str
        );
        let _ = write!(out, "\x1b[38;5;173m╰");
        for _ in 0..(BOX_W - 2) {
            let _ = write!(out, "─");
        }
        let _ = writeln!(out, "╯\x1b[0m");
    }
    let _ = out.flush_stdout();
    sys_exit(0)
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

/// Applet `8 = "sysinfo"`: Read-Only-Stream-Befehle (`acpi`, `nvram`, `idt`, `audio`).
#[no_mangle]
pub extern "C" fn applet_sys_stream() -> ! {
    let args = ExecArgsBuf::fetch();
    let rc = match args.verb() {
        "acpi" => stream_sysinfo_text(OP_SYS_ACPI, 0),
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
