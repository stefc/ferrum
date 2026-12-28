//! Ring-0-Gateways („Pseudo-Inboxes“) für `coreutils.elf`:
//! - `HeapStatsReadOnly` (`OP_QUERY_MEM_DETAIL`, `OP_QUERY_SLUB_DETAIL`, `OP_RUN_HEAP_BENCH`)
//! - `SysInfoReadOnly` (`version`, `help`, `sys`, `date`-Meta, `timer`/`irq`, `acpi`,
//!   `bootchart`, `sched`, `tty`, `history`, `dmesg`, `nvram`, `idt`/`audio`)
//! - `SessionControl` (`clear`)
//! - `PowerControl` (`reboot`, `poweroff`/`shutdown`)

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::uabi::{
    copy_fixed_str, CommandCategory, OP_POWER_POWEROFF, OP_POWER_REBOOT, OP_QUERY_MEM_DETAIL,
    OP_QUERY_SLUB_DETAIL, OP_RUN_HEAP_BENCH, OP_SYS_ACPI, OP_SYS_BOOTCHART, OP_SYS_IDT_AUDIO,
    OP_SYS_LIST_COMMANDS, OP_SYS_LIST_UTILITIES, OP_SYS_VERSION, OP_TTY_CLEAR,
};
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use ferrum_common::uabi::{
    OP_SYS_CLOCK_META, OP_SYS_CORE_REGS, OP_SYS_DMESG, OP_SYS_HISTORY, OP_SYS_NVRAM, OP_SYS_SCHED,
    OP_SYS_TIMER_IRQ, OP_SYS_TTY,
};
use ferrum_common::uabi_wire::{
    BootStageItemWire, BootchartWire, HeapBenchWire, HelpEntryWire, MemDetailWire, SlubClassWire,
    SlubDetailWire, VersionInfoWire, MEM_FLAG_BSP_STACK_VALID, MEM_FLAG_FB_PAT_WC,
    MEM_FLAG_IST1_STACK_VALID, MEM_FLAG_NULL_GUARD, MEM_FLAG_PAGING_ACTIVE,
    MEM_FLAG_RECLAIM_BOOT_DATA_DONE, MEM_FLAG_STACK_GUARD, MEM_FLAG_WX_ACTIVE,
};

use crate::ipc::gateways::{write_bytes_to_lease, write_text_chunk_to_lease};
use crate::ipc::services::{PendingShellAction, ACTIVE_EXEC_STATE};
use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ, RIGHT_WRITE};
use crate::proc::table::LeaseDesc;
use crate::shell::registry::COMMAND_REGISTRY;

/// Statische Beschreibungen der verbleibenden Ring-0-Builtins & Hardware-Inspektoren für `help`.
pub const RING0_HELP_ENTRIES: &[(CommandCategory, &str, &str)] = &[
    (CommandCategory::Proc, "run", "run <cmd|util applet> [args]"),
    (CommandCategory::Proc, "utils", "utils"),
    (CommandCategory::Proc, "ps", "ps"),
    (CommandCategory::Proc, "capls", "capls [pid]"),
    (CommandCategory::Proc, "ipctrace", "ipctrace [on|off|clear]"),
    (CommandCategory::Proc, "ipcbench", "ipcbench"),
    (CommandCategory::Core, "watch", "watch [ms] <cmd>"),
    (CommandCategory::Other, "pci", "pci | lspci [-v]"),
    (
        CommandCategory::Other,
        "usb",
        "usb | lsusb | --ports | --rescan",
    ),
    (CommandCategory::Other, "lsblk", "lsblk | disks | gpt <dev>"),
    (
        CommandCategory::Other,
        "blk",
        "blk read|unlock-test|test-write",
    ),
    (CommandCategory::Other, "ptwalk", "ptwalk <0xVA>"),
    (CommandCategory::Other, "cpuid", "cpuid [leaf [sub]]"),
    (CommandCategory::Other, "msr", "msr [name|0xHEX]"),
    (CommandCategory::Other, "xxd", "xxd <pfad|--phys 0xADDR>"),
    (CommandCategory::Other, "elfinfo", "elfinfo <pfad>"),
    (CommandCategory::Other, "battery", "battery | smc"),
    (CommandCategory::Other, "trap", "trap bp|panic|gp|pf"),
];

/// Sammelt alle für `help` sichtbaren Befehle (dynamische Ring-3-Registry + Ring-0-Builtins).
pub fn collect_help_entries() -> Vec<HelpEntryWire> {
    let mut out = Vec::new();
    let cmds = COMMAND_REGISTRY.lock().commands_snapshot();
    for c in &cmds {
        out.push(HelpEntryWire::new(
            c.category as u8,
            c.flags,
            false,
            &c.utility_name,
            &c.name,
            &c.usage,
        ));
    }
    for &(cat, name, usage) in RING0_HELP_ENTRIES {
        out.push(HelpEntryWire::new(cat as u8, 0, true, "ring0", name, usage));
    }
    out
}

fn fill_slub_detail_wire() -> SlubDetailWire {
    let kpi = crate::mm::kpi_snapshot();
    let s = &kpi.slub;
    let mut wire = SlubDetailWire {
        allocated_bytes: s.allocated_bytes as u64,
        reserved_bytes: s.slub_reserved_bytes as u64,
        large_alloc_bytes: s.large_alloc_bytes as u64,
        peak_bytes: s.peak_allocated_bytes as u64,
        alloc_count: s.alloc_count,
        free_count: s.free_count,
        avg_cycles: s.avg_alloc_cycles,
        avg_ns: kpi.avg_alloc_ns(),
        fast_hit_pct: s.fast_hit_pct() as u32,
        frag_pct: s.frag_pct() as u32,
        selftest_ok: u8::from(kpi.selftest_ok),
        class_count: s.classes.len().min(11) as u8,
        classes: [SlubClassWire::default(); 11],
    };
    for (i, c) in s.classes.iter().take(11).enumerate() {
        wire.classes[i] = SlubClassWire {
            size: c.size as u32,
            active_slabs: c.active_slabs,
            used_slots: c.used_slots,
            total_slots: c.total_slots,
        };
    }
    wire
}

fn fill_bootchart_wire() -> BootchartWire {
    let tl = *crate::services::BOOT_STAGE_TIMELINE.lock();
    let mut wire = BootchartWire {
        kernel_ready_ms: tl.kernel_ready_ms().map_or(-1, |v| v as i64),
        ui_settled_ms: tl.ui_settled_ms().map_or(-1, |v| v as i64),
        count: 0,
        items: [BootStageItemWire::default(); 11],
    };
    for stage in crate::services::BootStage::all() {
        if let Some(ms) = tl.stage_ms(stage) {
            let idx = wire.count as usize;
            if idx < wire.items.len() {
                wire.items[idx] = BootStageItemWire {
                    ms,
                    label: copy_fixed_str::<16>(stage.label()),
                };
                wire.count += 1;
            }
        }
    }
    wire
}

fn format_acpi_snapshot(reclaimed_acpi_pages: u64) -> String {
    let mut out = String::new();
    let acpi = crate::arch::acpi::info();
    let oem = core::str::from_utf8(&acpi.oem_id)
        .unwrap_or("??????")
        .trim();
    let _ = writeln!(
        out,
        "[ACPI] valid={} rev={} root={} OEM='{}' tables={} reclaimed_acpi={} pg ({} KiB)",
        acpi.valid,
        acpi.rsdp_revision,
        if acpi.used_xsdt { "XSDT" } else { "RSDT" },
        oem,
        acpi.table_count,
        reclaimed_acpi_pages,
        reclaimed_acpi_pages.saturating_mul(4)
    );
    if acpi.table_count > 0 {
        let _ = write!(out, "  tables:");
        for sig in &acpi.table_sigs[..acpi.table_count] {
            let s = core::str::from_utf8(sig).unwrap_or("????");
            let _ = write!(out, " {}", s);
        }
        let _ = writeln!(out);
    }
    let _ = write!(
        out,
        "  MADT  : LAPIC=0x{:X} CPUs={}/{}",
        acpi.lapic_phys, acpi.enabled_cpu_count, acpi.cpu_count
    );
    if acpi.cpu_count > 0 {
        let _ = write!(out, " [apic_ids:");
        for c in &acpi.cpus[..acpi.cpu_count] {
            let _ = write!(out, " {}{}", c.apic_id, if c.enabled { "" } else { "!" });
        }
        let _ = write!(out, "]");
    }
    let _ = writeln!(out);
    for (i, io) in acpi.ioapics[..acpi.ioapic_count].iter().enumerate() {
        let _ = writeln!(
            out,
            "  IOAPIC[{}]: id={} mmio=0x{:X} gsi_base={}",
            i, io.id, io.mmio_phys, io.gsi_base
        );
    }
    if acpi.iso_count > 0 {
        let _ = write!(out, "  ISOs  :");
        for iso in &acpi.isos[..acpi.iso_count] {
            let _ = write!(
                out,
                " IRQ{}->GSI{}(0x{:X})",
                iso.source_irq, iso.gsi, iso.flags
            );
        }
        let _ = writeln!(out);
    }
    if acpi.fadt.present {
        let _ = writeln!(
            out,
            "  FADT  : rev={} SCI={} PM_TMR=0x{:X}({}b) PM1a=0x{:X} PM1b=0x{:X} S5={:?}/{:?} RST={:?}(0x{:02X})",
            acpi.fadt.revision,
            acpi.fadt.sci_irq,
            acpi.fadt.pm_tmr_port,
            if acpi.fadt.pm_tmr_32bit { 32 } else { 24 },
            acpi.fadt.pm1a_cnt_port,
            acpi.fadt.pm1b_cnt_port,
            acpi.fadt.s5_slp_typa,
            acpi.fadt.s5_slp_typb,
            acpi.fadt.reset_reg.map(|r| (r.space, r.address)),
            acpi.fadt.reset_value
        );
    }
    if acpi.hpet.present {
        let _ = writeln!(
            out,
            "  HPET  : mmio=0x{:X} comps={} 64bit={} min_tick={}",
            acpi.hpet.mmio_phys,
            acpi.hpet.comparator_count,
            acpi.hpet.counter_64bit,
            acpi.hpet.min_tick
        );
    }
    for (i, seg) in acpi.mcfg[..acpi.mcfg_count].iter().enumerate() {
        let _ = writeln!(
            out,
            "  MCFG[{}]: ecam=0x{:X} seg={} bus={}..{}",
            i, seg.ecam_phys, seg.segment, seg.start_bus, seg.end_bus
        );
    }
    out
}

/// Bedient `HeapStatsReadOnly` (erweitert), `SysInfoReadOnly`, `SessionControl` und `PowerControl`.
#[inline(never)]
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    match kind {
        KernelServiceKind::HeapStatsReadOnly => match op_code {
            OP_QUERY_MEM_DETAIL => {
                if (rights & RIGHT_READ) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                let wire = build_mem_detail_wire();
                write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
            }
            OP_QUERY_SLUB_DETAIL => {
                if (rights & RIGHT_READ) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                let wire = fill_slub_detail_wire();
                write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
            }
            OP_RUN_HEAP_BENCH => {
                if (rights & RIGHT_WRITE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                let res = crate::mm::run_heap_bench(1000);
                ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::RefreshPanel;
                let wire = HeapBenchWire {
                    iterations: res.iterations as u64,
                    ops: res.iterations as u64 * 3,
                    total_cycles: res.total_cycles,
                    avg_cycles: res.avg_cycles_per_op,
                    avg_ns: res.avg_ns_per_op,
                    checksum: res.checksum,
                };
                write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
            }
            _ => Err(Errno::InvalidArgs),
        },
        KernelServiceKind::SessionControl => {
            if (rights & RIGHT_WRITE) == 0 || op_code != OP_TTY_CLEAR {
                return Err(Errno::InvalidHandle);
            }
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            {
                let _ = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                    ctx.tty_srv.clear_scrollback();
                    Ok(())
                });
            }
            ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::Clear;
            Ok([0; 5])
        }
        KernelServiceKind::PowerControl => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            match op_code {
                OP_POWER_REBOOT => {
                    ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::Reboot;
                    Ok([0; 5])
                }
                OP_POWER_POWEROFF => {
                    ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::PowerOff;
                    Ok([0; 5])
                }
                _ => Err(Errno::InvalidArgs),
            }
        }
        KernelServiceKind::SysInfoReadOnly => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_sysinfo_ro(op_code, words, client_pml4, leases)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

fn build_mem_detail_wire() -> MemDetailWire {
    let kpi = crate::mm::kpi_snapshot();
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    let (uefi_tot, uefi_use, uefi_bs, uefi_desc, reclaimed_acpi) =
        crate::ipc::gateways::with_active_shell_ctx(|ctx| {
            Ok((
                ctx.memmap.total_pages,
                ctx.memmap.usable_pages,
                ctx.memmap.boot_services_pages,
                ctx.memmap.descriptors as u64,
                ctx.reclaimed_acpi_pages,
            ))
        })
        .unwrap_or((0, 0, 0, 0, kpi.reclaim.acpi_pages));
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    let (uefi_tot, uefi_use, uefi_bs, uefi_desc, reclaimed_acpi) =
        (0u64, 0u64, 0u64, 0u64, kpi.reclaim.acpi_pages);

    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    let (kstack_bytes, kguard_bytes) = {
        extern "C" {
            static __stack_guard_page: u8;
            static __stack_bottom: u8;
            static __stack_top: u8;
        }
        let guard = core::ptr::addr_of!(__stack_guard_page) as u64;
        let bottom = core::ptr::addr_of!(__stack_bottom) as u64;
        let top = core::ptr::addr_of!(__stack_top) as u64;
        (top.saturating_sub(bottom), bottom.saturating_sub(guard))
    };
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    let (kstack_bytes, kguard_bytes) = (16 * 1024u64, 4 * 1024u64);

    let mut flags = 0u32;
    if kpi.paging.active {
        flags |= MEM_FLAG_PAGING_ACTIVE;
    }
    if kpi.paging.fb_pat_wc_active {
        flags |= MEM_FLAG_FB_PAT_WC;
    }
    if kpi.paging.wx_active {
        flags |= MEM_FLAG_WX_ACTIVE;
    }
    if kpi.paging.null_guard_unmapped {
        flags |= MEM_FLAG_NULL_GUARD;
    }
    if kpi.paging.stack_guard_unmapped {
        flags |= MEM_FLAG_STACK_GUARD;
    }
    if kpi.reclaim.boot_data_done {
        flags |= MEM_FLAG_RECLAIM_BOOT_DATA_DONE;
    }
    if kpi.bsp_stack.valid {
        flags |= MEM_FLAG_BSP_STACK_VALID;
    }
    if kpi.ist1_stack.valid {
        flags |= MEM_FLAG_IST1_STACK_VALID;
    }

    let mut orders = [0u32; 16];
    let n_ord = kpi.buddy.order_free_blocks.len().min(16);
    orders[..n_ord].copy_from_slice(&kpi.buddy.order_free_blocks[..n_ord]);

    MemDetailWire {
        uefi_total_pages: uefi_tot,
        uefi_usable_pages: uefi_use,
        uefi_boot_services_pages: uefi_bs,
        uefi_descriptors: uefi_desc,
        buddy_free_pages: kpi.buddy.free_pages(),
        buddy_total_pages: kpi.buddy.total_pages(),
        dma32_free_pages: kpi.buddy.dma32_free_pages,
        dma32_total_pages: kpi.buddy.dma32_total_pages,
        normal_free_pages: kpi.buddy.normal_free_pages,
        normal_total_pages: kpi.buddy.normal_total_pages,
        bitmap_bytes: kpi.buddy.bitmap_bytes as u64,
        splits: kpi.buddy.splits,
        merges: kpi.buddy.merges,
        cr3: kpi.paging.cr3,
        mapped_2m: kpi.paging.mapped_2m_pages,
        mapped_4k: kpi.paging.mapped_4k_pages,
        pt_frames: kpi.paging.pt_frames_used,
        rwx_pages: kpi.paging.rwx_pages,
        reclaimed_acpi_pages: reclaimed_acpi,
        reclaimed_boot_code_pages: kpi.reclaim.boot_code_pages,
        reclaimed_boot_data_pages: kpi.reclaim.boot_data_pages,
        kstack_bytes,
        kguard_bytes,
        bsp_used: kpi.bsp_stack.used_bytes as u32,
        bsp_total: kpi.bsp_stack.total_bytes as u32,
        bsp_headroom: kpi.bsp_stack.free_headroom_bytes as u32,
        ist1_used: kpi.ist1_stack.used_bytes as u32,
        ist1_total: kpi.ist1_stack.total_bytes as u32,
        ist1_headroom: kpi.ist1_stack.free_headroom_bytes as u32,
        flags,
        num_orders: n_ord as u32,
        order_free_blocks: orders,
    }
}

#[inline(never)]
fn dispatch_sysinfo_ro(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    match op_code {
        OP_SYS_VERSION => {
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            let target_u8 = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                Ok(match ctx.boot_info.target {
                    ferrum_common::HardwareTarget::A1278 => 0u8,
                    ferrum_common::HardwareTarget::A1425 => 1u8,
                    ferrum_common::HardwareTarget::A1502 => 2u8,
                    ferrum_common::HardwareTarget::A1708 => 3u8,
                    ferrum_common::HardwareTarget::A1181 => 4u8,
                })
            })
            .unwrap_or(0xFF);
            #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
            let target_u8 = 0xFFu8;
            let wire = VersionInfoWire::new(
                target_u8,
                ferrum_common::FERRUM_BOOT_ABI_VERSION,
                ferrum_common::FERRUM_VERSION,
            );
            write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
        }
        OP_SYS_LIST_COMMANDS => {
            let start = words[0] as usize;
            let all = collect_help_entries();
            let total = all.len();
            if start >= total {
                return Ok([0, total as u64, 0, 0, 0]);
            }
            let lease = leases.first().ok_or(Errno::LeaseBounds)?;
            let max_entries = (lease.len as usize) / HelpEntryWire::SIZE;
            if max_entries == 0 {
                return Err(Errno::LeaseBounds);
            }
            let take = (total - start).min(max_entries);
            let mut raw = Vec::with_capacity(take * HelpEntryWire::SIZE);
            for item in &all[start..start + take] {
                raw.extend_from_slice(&item.to_bytes());
            }
            let max_pa = crate::mm::paging::detect_max_phys_bits();
            let backend = crate::proc::elf_cache::KernelFrameBackend;
            let _ = crate::ipc::lease::write_lease_from_kernel_buf(
                client_pml4,
                lease,
                0,
                &raw,
                max_pa,
                &backend,
            )?;
            Ok([take as u64, total as u64, 0, 0, 0])
        }
        OP_SYS_LIST_UTILITIES => {
            let (utils, cmds) = {
                let reg = COMMAND_REGISTRY.lock();
                (reg.utilities_snapshot(), reg.commands_snapshot())
            };
            let mut text = String::new();
            crate::shell::proc_cmds::format_utils_table(&utils, &cmds, &mut text);
            write_text_chunk_to_lease(&text, words[0] as usize, client_pml4, leases)
        }
        OP_SYS_BOOTCHART => {
            let wire = fill_bootchart_wire();
            write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
        }
        OP_SYS_IDT_AUDIO => {
            let which = words[0];
            let text = if which == 0 {
                "[IDT] 256 gates loaded | IST1=32KiB (DF/NMI/MC/PF/GP) | GDT/TSS active | IRQs: 0x27/0x2F(PIC), 0x30(Timer), 0xFE(Err), 0xFF(Spur)\n"
            } else {
                "[AUDIO] HDA one-shot handoff ready (ur=0)\n"
            };
            write_text_chunk_to_lease(text, 0, client_pml4, leases)
        }
        OP_SYS_ACPI => {
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            let reclaimed =
                crate::ipc::gateways::with_active_shell_ctx(|ctx| Ok(ctx.reclaimed_acpi_pages))
                    .unwrap_or(0);
            #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
            let reclaimed = 0u64;
            let text = format_acpi_snapshot(reclaimed);
            write_text_chunk_to_lease(&text, words[0] as usize, client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_CORE_REGS => {
            let wire = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                let (cr0, cr4, xcr0) = crate::graphics::diag::read_control_regs();
                let kpi = crate::mm::kpi_snapshot();
                Ok(ferrum_common::uabi_wire::CoreRegsWire {
                    cr0,
                    cr3: kpi.paging.cr3,
                    cr4,
                    xcr0,
                    rsdp_addr: ctx.boot_info.rsdp_addr,
                    smbios_addr: ctx.boot_info.smbios_addr,
                    max_phys_bits: kpi.paging.max_phys_bits as u64,
                })
            })?;
            write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_TIMER_IRQ => {
            let wire = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                let t = crate::arch::timer::info();
                let ticks_ms = crate::arch::irq::timer_ticks_ms();
                let rdtsc_ms = if ctx.tsc_hz > 0 {
                    let now_tsc = crate::platform::read_tsc();
                    let dt = now_tsc.wrapping_sub(ctx.boot_tsc);
                    ((dt as u128).saturating_mul(1_000) / ctx.tsc_hz as u128) as u64
                } else {
                    0
                };
                let mut flags = 0u32;
                if t.hpet_present {
                    flags |= ferrum_common::uabi_wire::TIMER_FLAG_HPET_PRESENT;
                }
                if crate::arch::interrupts_enabled() {
                    flags |= ferrum_common::uabi_wire::TIMER_FLAG_INTERRUPTS_ENABLED;
                }
                Ok(ferrum_common::uabi_wire::TimerIrqWire {
                    hpet_freq_hz: t.hpet_freq_hz,
                    lapic_bus_hz: t.lapic_bus_hz,
                    lapic_ticks_per_ms: t.lapic_ticks_per_ms as u64,
                    target_hz: t.target_hz as u64,
                    ticks_ms,
                    rdtsc_ms,
                    apic_spurious: crate::arch::irq::apic_spurious_count(),
                    apic_errors: crate::arch::irq::apic_error_count(),
                    pic_spurious: crate::arch::irq::pic_spurious_count(),
                    flags,
                    source_label: copy_fixed_str::<20>(t.source.label()),
                })
            })?;
            write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_CLOCK_META => {
            let wire = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                use ferrum_hal::clock::SolarDayState;
                use ferrum_hal::gpu::LightingRig;
                use ferrum_hal::nvram::geo::fmt_hex_geo_or_na;
                let light = if let Some((h, m)) = ctx.light_override {
                    LightingRig::from_hm(h, m)
                } else {
                    let now_m = ctx.rtc_now.minutes_of_day();
                    match ctx.solar_state {
                        Some(SolarDayState::Regular {
                            sunrise_utc_min,
                            sunset_utc_min,
                            ..
                        }) => {
                            LightingRig::from_solar_window(now_m, sunrise_utc_min, sunset_utc_min)
                        }
                        Some(SolarDayState::PolarDay { solar_noon_utc_min }) => {
                            LightingRig::polar_day(now_m, solar_noon_utc_min)
                        }
                        Some(SolarDayState::PolarNight) => LightingRig::polar_night(),
                        None => LightingRig::from_hm(ctx.rtc_now.hour, ctx.rtc_now.minute),
                    }
                };
                let (solar_kind, sr, ss, noon) = match ctx.solar_state {
                    Some(SolarDayState::Regular {
                        sunrise_utc_min,
                        sunset_utc_min,
                        ..
                    }) => (
                        1u8,
                        (sunrise_utc_min + 0.5) as u16,
                        (sunset_utc_min + 0.5) as u16,
                        0u16,
                    ),
                    Some(SolarDayState::PolarDay { solar_noon_utc_min }) => {
                        (2u8, 0u16, 0u16, (solar_noon_utc_min + 0.5) as u16)
                    }
                    Some(SolarDayState::PolarNight) => (3u8, 0, 0, 0),
                    None => (0u8, 0, 0, 0),
                };
                let (has_geo, lat_c, lng_c, geo_raw_s) = if let Some(c) = ctx.geo_info.coord {
                    let mut hx = [0u8; 14];
                    let s = fmt_hex_geo_or_na(ctx.geo_info.status, ctx.geo_info.raw_bytes, &mut hx);
                    (
                        1u8,
                        (c.lat_deg * 100.0) as i32,
                        (c.lng_deg * 100.0) as i32,
                        copy_fixed_str::<16>(s),
                    )
                } else {
                    (0u8, 0, 0, copy_fixed_str::<16>("n/a"))
                };
                Ok(ferrum_common::uabi_wire::ClockMetaWire {
                    utc_offset_minutes: ctx.local_now.utc_offset_minutes,
                    is_dst: u8::from(ctx.local_now.is_dst),
                    has_geo,
                    solar_kind,
                    lat_centi_deg: lat_c,
                    lng_centi_deg: lng_c,
                    sunrise_utc_min: sr,
                    sunset_utc_min: ss,
                    solar_noon_utc_min: noon,
                    tz_abbr: copy_fixed_str::<8>(ctx.local_now.tz_abbr),
                    rule_label: copy_fixed_str::<20>(ctx.local_now.rule.label()),
                    geo_raw_str: geo_raw_s,
                    light_mode: copy_fixed_str::<16>(light.mode_label()),
                })
            })?;
            write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_TTY => {
            let wire = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                let mut st_s = String::new();
                let _ = write!(st_s, "{:?}", ctx.tty_srv.session_state());
                Ok(ferrum_common::uabi_wire::TtyStatusWire {
                    line_count: ctx.tty_srv.line_count() as u64,
                    buffered_bytes: ctx.tty_srv.buffered_bytes() as u64,
                    max_lines: ctx.tty_srv.max_scrollback_lines() as u64,
                    history_len: ctx.tty_srv.ldisc.history_len() as u64,
                    max_history: crate::tty::ldisc::MAX_HISTORY as u64,
                    state_label: copy_fixed_str::<16>(&st_s),
                })
            })?;
            write_bytes_to_lease(&wire.to_bytes(), client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_SCHED => {
            let text = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                let _ = writeln!(
                    out,
                    "ID  NAME            PRIO  MODE       DUE_IN   RUNS     SKIP   LAST_US  MAX_US"
                );
                for (idx, t) in ctx.sched.tasks().iter().enumerate() {
                    if !t.active {
                        continue;
                    }
                    let mode = match t.kind {
                        crate::sched::TaskKind::Periodic { interval_ms } => {
                            alloc::format!("{}ms", interval_ms)
                        }
                        crate::sched::TaskKind::OneShot => String::from("oneshot"),
                    };
                    let due_in = t.next_due_ms.saturating_sub(ctx.now_ms);
                    let _ = writeln!(
                        out,
                        "{:02}  {:<15} P{}    {:<10} {:<8} {:<8} {:<6} {:<8} {}",
                        idx,
                        t.name,
                        t.priority as u8,
                        mode,
                        due_in,
                        t.run_count,
                        t.coalesced_skips,
                        t.last_duration_us,
                        t.max_duration_us
                    );
                }
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, words[0] as usize, client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_HISTORY => {
            let text = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                if ctx.tty_srv.ldisc.history_len() == 0 {
                    let _ = writeln!(out, "[HISTORY] (empty)");
                } else {
                    for (idx, entry) in ctx.tty_srv.ldisc.iter_history().enumerate() {
                        let _ = writeln!(out, "  {:>2}: {}", idx + 1, entry);
                    }
                }
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, words[0] as usize, client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_DMESG => {
            let text = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                for line in ctx.tty_srv.iter_recent_lines(512) {
                    let _ = writeln!(out, "{}", line);
                }
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, words[0] as usize, client_pml4, leases)
        }
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        OP_SYS_NVRAM => {
            let text = crate::ipc::gateways::with_active_shell_ctx(|ctx| {
                use ferrum_hal::nvram::{
                    boot_time_code, chime_muted, chime_volume, decode_boot_time_ms,
                    fmt_hex_u8_or_na, geo::fmt_hex_geo_or_na, get_chime,
                };
                let mut out = String::new();
                let mut hx_bc = [0u8; 4];
                let mut hx_vol = [0u8; 4];
                let mut hx_geo = [0u8; 14];
                let bc = ctx.boot_info.nvram.boot_config;
                let vol = ctx.boot_info.nvram.chime_volume;
                let _ = writeln!(
                    out,
                    "[NVRAM] BootConfig={} ({}, q={}, est={:?}ms) | ChimeVolume={} ({}, Vol={}/127)",
                    fmt_hex_u8_or_na(ctx.boot_info.nvram.boot_config_status, bc, &mut hx_bc),
                    get_chime(bc).label(),
                    boot_time_code(bc),
                    decode_boot_time_ms(bc),
                    fmt_hex_u8_or_na(ctx.boot_info.nvram.chime_volume_status, vol, &mut hx_vol),
                    if chime_muted(vol) { "muted" } else { "active" },
                    chime_volume(vol),
                );
                let _ = writeln!(
                    out,
                    "[NVRAM] GeoPosition={} | boot={}ms (ui={}ms) | {}",
                    fmt_hex_geo_or_na(ctx.geo_info.status, ctx.geo_info.raw_bytes, &mut hx_geo),
                    ctx.boot_duration_raw_ms,
                    ctx.boot_duration_5ms,
                    ctx.nvram_commit_msg
                );
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, words[0] as usize, client_pml4, leases)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_and_session_gateways_enforce_write_rights() {
        // Ohne RIGHT_WRITE muss PowerControl ablehnen!
        assert_eq!(
            dispatch(
                KernelServiceKind::PowerControl,
                crate::proc::handle::RIGHT_CALL | RIGHT_READ,
                OP_POWER_REBOOT,
                [0; 5],
                0,
                &[],
            ),
            Err(Errno::InvalidHandle)
        );
        // Mit RIGHT_WRITE wird PendingShellAction::Reboot vorgemerkt!
        assert_eq!(
            dispatch(
                KernelServiceKind::PowerControl,
                crate::proc::handle::RIGHT_CALL | RIGHT_WRITE,
                OP_POWER_REBOOT,
                [0; 5],
                0,
                &[],
            ),
            Ok([0; 5])
        );
        assert_eq!(
            ACTIVE_EXEC_STATE.lock().take_action(),
            PendingShellAction::Reboot
        );

        // SessionControl ohne RIGHT_WRITE abgelehnt, mit RIGHT_WRITE -> Clear!
        assert_eq!(
            dispatch(
                KernelServiceKind::SessionControl,
                crate::proc::handle::RIGHT_CALL,
                OP_TTY_CLEAR,
                [0; 5],
                0,
                &[],
            ),
            Err(Errno::InvalidHandle)
        );
        assert_eq!(
            dispatch(
                KernelServiceKind::SessionControl,
                crate::proc::handle::RIGHT_CALL | RIGHT_WRITE,
                OP_TTY_CLEAR,
                [0; 5],
                0,
                &[],
            ),
            Ok([0; 5])
        );
        assert_eq!(
            ACTIVE_EXEC_STATE.lock().take_action(),
            PendingShellAction::Clear
        );
    }
}
