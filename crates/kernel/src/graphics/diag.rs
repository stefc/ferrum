//! Boot-Diagnosezusammenfassung für die reine ANSI-TTY-Konsole (`HARDWARE & PROTECTION`,
//! `MEMORY & LINUX-SLUB HEAP`, `PCIe / PCI FABRIC`, `USB CONTROLLERS & DEVICES`).
//!
//! Liest ausschließlich **echte Live-Werte** aus `BootInfo`, x86_64-Kontrollregistern
//! (`CR0`, `CR3`, `CR4`, `XCR0`), `mm`, `pci_devs`, `usb` und `storage` und gibt sie
//! als zwei ANSI-gefärbte ASCII-Boxpaare direkt in den [`TtySessionServer`] aus.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use ferrum_common::{BootInfo, HardwareTarget};
use ferrum_hal::gpu::GpuProbeInfo;

use crate::mm::buddy::BuddyStats;
use crate::mm::MmKpiSnapshot;
use crate::tty::{format_box_pair, TtySessionServer};

/// Formatiert eine `u64`-Zahl mit englischem Tausendertrennzeichen (`,`), z. B.
/// `8067` -> `"8,067"`, `115212` -> `"115,212"`. 100 % `#![no_std]` & heap-frei.
pub fn fmt_u64_commas(mut n: u64, buf: &mut [u8; 32]) -> &str {
    if n == 0 {
        buf[31] = b'0';
        return core::str::from_utf8(&buf[31..]).unwrap_or("0");
    }
    let mut i = 32usize;
    let mut digits = 0usize;
    while n > 0 && i > 0 {
        if digits > 0 && digits % 3 == 0 {
            i -= 1;
            buf[i] = b',';
        }
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        digits += 1;
    }
    core::str::from_utf8(&buf[i..]).unwrap_or("")
}

/// Zusammenfassung der UEFI Physical Memory Map (4-KiB-Seiten).
#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryMapSummary {
    pub descriptors: usize,
    pub total_pages: u64,
    pub usable_pages: u64,
    pub loader_pages: u64,
    pub boot_services_pages: u64,
    pub runtime_pages: u64,
    pub acpi_pages: u64,
    pub reserved_pages: u64,
}

impl MemoryMapSummary {
    /// Wandelt 4-KiB-Seiten in MiB um (`pages / 256`).
    #[inline]
    pub const fn pages_to_mib(pages: u64) -> u64 {
        pages / 256
    }

    /// Parst die UEFI-Memory-Map direkt aus `BootInfo` (ohne Heap).
    ///
    /// # Safety
    /// `boot_info.memory_map_ptr` muss für `memory_map_len` Bytes gültig sein.
    pub unsafe fn from_boot_info(boot_info: &BootInfo) -> Self {
        let mut s = Self::default();
        if boot_info.memory_map_ptr == 0
            || boot_info.memory_map_len == 0
            || boot_info.memory_map_desc_size < 40
        {
            return s;
        }
        let base = crate::mm::phys_to_virt(boot_info.memory_map_ptr);
        let desc_size = boot_info.memory_map_desc_size as usize;
        let count = (boot_info.memory_map_len as usize) / desc_size;
        s.descriptors = count;

        for i in 0..count {
            let ptr = (base + i * desc_size) as *const u8;
            // EFI_MEMORY_DESCRIPTOR:
            //   0x00: u32 Type
            //   0x08: u64 PhysicalStart
            //   0x10: u64 VirtualStart
            //   0x18: u64 NumberOfPages
            let mem_type = unsafe { (ptr as *const u32).read_unaligned() };
            let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };

            // Nur echten RAM (Types 1..=10) zur Gesamt-RAM-Summe zählen (kein MMIO/IOPort).
            match mem_type {
                0 => s.reserved_pages = s.reserved_pages.saturating_add(num_pages),
                1 | 2 => {
                    s.loader_pages = s.loader_pages.saturating_add(num_pages);
                    s.total_pages = s.total_pages.saturating_add(num_pages);
                }
                3 | 4 => {
                    s.boot_services_pages = s.boot_services_pages.saturating_add(num_pages);
                    s.total_pages = s.total_pages.saturating_add(num_pages);
                }
                5 | 6 => {
                    s.runtime_pages = s.runtime_pages.saturating_add(num_pages);
                    s.total_pages = s.total_pages.saturating_add(num_pages);
                }
                7 => {
                    s.usable_pages = s.usable_pages.saturating_add(num_pages);
                    s.total_pages = s.total_pages.saturating_add(num_pages);
                }
                9 | 10 => {
                    s.acpi_pages = s.acpi_pages.saturating_add(num_pages);
                    s.total_pages = s.total_pages.saturating_add(num_pages);
                }
                _ => {}
            }
        }
        s
    }
}

/// Liest `(CR0, CR4, XCR0)` direkt in Ring 0 aus.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn read_control_regs() -> (u64, u64, u64) {
    let cr0: u64;
    let cr4: u64;
    let xcr0_lo: u32;
    let xcr0_hi: u32;
    unsafe {
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        if (cr4 & (1 << 18)) != 0 {
            core::arch::asm!(
                "xgetbv",
                in("ecx") 0u32,
                out("eax") xcr0_lo,
                out("edx") xcr0_hi,
                options(nomem, nostack, preserves_flags)
            );
        } else {
            xcr0_lo = 0;
            xcr0_hi = 0;
        }
    }
    (cr0, cr4, ((xcr0_hi as u64) << 32) | (xcr0_lo as u64))
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn read_control_regs() -> (u64, u64, u64) {
    (0, 0, 0)
}

const fn target_label(target: HardwareTarget) -> &'static str {
    match target {
        HardwareTarget::A1278 => "A1278 (MacBookPro9,2)",
        HardwareTarget::A1425 => "A1425 (MacBookPro10,2)",
        HardwareTarget::A1502 => "A1502 (MacBookPro12,1)",
        HardwareTarget::A1708 => "A1708 (MacBookPro14,1)",
        HardwareTarget::A1181 => "A1181 (MacBook)",
    }
}

/// Priorität für die kompakte On-Screen-PCI-Ansicht (wichtigste Bus-/Systemgeräte zuerst).
#[inline]
fn pci_display_priority(d: &ferrum_hal::bus::pci_scan::PciDeviceInfo) -> u8 {
    match (d.class, d.subclass) {
        (0x0C, 0x03) => 0, // USB-Controller (xHCI/EHCI/OHCI)
        (0x03, _) => 1,    // Display / GPU
        (0x04, 0x03) => 2, // HD Audio
        (0x01, _) => 3,    // SATA / NVMe
        (0x02, _) => 4,    // Netzwerk
        (0x06, 0x00) => 5, // Host Bridge
        (0x06, 0x01) => 6, // LPC / ISA
        _ => 9,
    }
}

fn kv_ansi(key: &str, val: &str, val_sgr: &str) -> String {
    format!("\x1b[1;34m{}\x1b[0m {}{}\x1b[0m", key, val_sgr, val)
}

/// Baut die beiden oberen ANSI-Boxen (`HARDWARE & PROTECTION` | `MEMORY & SLUB KPIs`).
#[inline(never)]
fn emit_top_summary_boxes(
    tty_srv: &mut TtySessionServer,
    box_w: usize,
    gap: usize,
    boot_info: &BootInfo,
    gpu_info: &GpuProbeInfo,
    mm_kpi: &MmKpiSnapshot,
) {
    let (cr0, cr4, xcr0) = read_control_regs();
    let acpi = crate::arch::acpi::info();
    let timer = crate::arch::timer::info();
    let acpi_line = if acpi.valid {
        format!(
            "v{} {}C {} {} {}Hz",
            acpi.rsdp_revision,
            acpi.enabled_cpu_count,
            if acpi.ioapic_count > 0 {
                "IOAPIC"
            } else {
                "LAPIC"
            },
            timer.source.label(),
            if timer.target_hz >= 1000 { "1k" } else { "0" }
        )
    } else {
        format!("n/a ({} {}Hz)", timer.source.label(), timer.target_hz)
    };
    let acpi_col = if acpi.valid && timer.lapic_ticks_per_ms > 0 {
        "\x1b[32m"
    } else {
        "\x1b[33m"
    };
    let wx_col = if mm_kpi.paging.wx_active {
        "\x1b[32m"
    } else {
        "\x1b[33m"
    };
    let left_rows = alloc::vec![
        kv_ansi("TARGET ", target_label(boot_info.target), "\x1b[37m"),
        kv_ansi(
            "DISPLAY",
            &format!(
                "{:04X}:{:04X} ({}x{})",
                gpu_info.vendor_id,
                gpu_info.device_id,
                boot_info.framebuffer.width,
                boot_info.framebuffer.height
            ),
            "\x1b[37m",
        ),
        kv_ansi("CR0/CR4", &format!("0x{:X} / 0x{:X}", cr0, cr4), "\x1b[37m",),
        kv_ansi(
            "CR3/MMU",
            &format!(
                "0x{:X} ({}b) W^X:{} RWX:{}",
                mm_kpi.paging.cr3,
                mm_kpi.paging.max_phys_bits,
                if mm_kpi.paging.wx_active { "ON" } else { "OFF" },
                mm_kpi.paging.rwx_pages
            ),
            wx_col,
        ),
        kv_ansi(
            "XCR0   ",
            &format!("0x{:X} RSDP 0x{:X}", xcr0, boot_info.rsdp_addr),
            "\x1b[37m",
        ),
        kv_ansi(
            "KERNEL ",
            &format!(
                "0x{:X}-0x{:X} STK:16K",
                boot_info.kernel_load_start, boot_info.kernel_load_end
            ),
            "\x1b[37m",
        ),
        kv_ansi("ACPI   ", &acpi_line, acpi_col),
    ];

    let mut n1 = [0u8; 32];
    let mut n2 = [0u8; 32];
    let mut n3 = [0u8; 32];
    let used_kib = (mm_kpi.slub.allocated_bytes as u64).div_ceil(1024);
    let res_kib = (mm_kpi
        .slub
        .slub_reserved_bytes
        .saturating_add(mm_kpi.slub.large_alloc_bytes) as u64)
        .div_ceil(1024);
    let pat_col = if mm_kpi.paging.fb_pat_wc_active {
        "\x1b[32m"
    } else {
        "\x1b[33m"
    };
    let lat_col = if mm_kpi.selftest_ok {
        "\x1b[32m"
    } else {
        "\x1b[33m"
    };
    let right_rows = alloc::vec![
        kv_ansi(
            "BUDDY  ",
            &format!(
                "{}/{} MiB ({} pg)",
                fmt_u64_commas(BuddyStats::pages_to_mib(mm_kpi.buddy.free_pages()), &mut n1),
                fmt_u64_commas(
                    BuddyStats::pages_to_mib(mm_kpi.buddy.total_pages()),
                    &mut n2
                ),
                fmt_u64_commas(mm_kpi.buddy.free_pages(), &mut n3)
            ),
            "\x1b[32m",
        ),
        kv_ansi(
            "ZONES  ",
            &format!(
                "DMA32 {} MiB | NORM {} MiB",
                fmt_u64_commas(
                    BuddyStats::pages_to_mib(mm_kpi.buddy.dma32_free_pages),
                    &mut n1
                ),
                fmt_u64_commas(
                    BuddyStats::pages_to_mib(mm_kpi.buddy.normal_free_pages),
                    &mut n2
                )
            ),
            "\x1b[37m",
        ),
        kv_ansi(
            "PAGING ",
            &format!(
                "2M:{} 4K:{} FB:{}",
                fmt_u64_commas(mm_kpi.paging.mapped_2m_pages, &mut n1),
                fmt_u64_commas(mm_kpi.paging.mapped_4k_pages, &mut n2),
                if mm_kpi.paging.fb_pat_wc_active {
                    "PAT-WC"
                } else {
                    "UC"
                }
            ),
            pat_col,
        ),
        kv_ansi(
            "SLUB   ",
            &format!(
                "{}/{} KiB (XOR+BMAP)",
                fmt_u64_commas(used_kib, &mut n1),
                fmt_u64_commas(res_kib, &mut n2)
            ),
            "\x1b[37m",
        ),
        kv_ansi(
            "OPS/HIT",
            &format!(
                "{}/{} | O(1) {}%",
                fmt_u64_commas(mm_kpi.slub.alloc_count, &mut n1),
                fmt_u64_commas(mm_kpi.slub.free_count, &mut n2),
                mm_kpi.slub.fast_hit_pct()
            ),
            "\x1b[37m",
        ),
        kv_ansi(
            "LATENCY",
            &format!(
                "{} cyc (~{} ns) frag {}%",
                fmt_u64_commas(mm_kpi.slub.avg_alloc_cycles, &mut n1),
                fmt_u64_commas(mm_kpi.avg_alloc_ns(), &mut n2),
                mm_kpi.slub.frag_pct()
            ),
            lat_col,
        ),
        kv_ansi(
            "STATUS ",
            if mm_kpi.selftest_ok {
                "MM/SLUB selftest PASS"
            } else {
                "MM/SLUB selftest WARN"
            },
            lat_col,
        ),
    ];

    let mut out = String::with_capacity(1024);
    format_box_pair(
        &mut out,
        box_w,
        gap,
        "HARDWARE & PROTECTION SUMMARY",
        &left_rows,
        "MEMORY & LINUX-SLUB HEAP KPIs",
        &right_rows,
    );
    tty_srv.push_log_str(&out);
}

/// Baut die beiden unteren ANSI-Boxen (`PCIe / PCI FABRIC` | `USB CONTROLLERS & DEVICES`).
#[inline(never)]
fn emit_pci_usb_boxes(
    tty_srv: &mut TtySessionServer,
    box_w: usize,
    gap: usize,
    pci_devs: &[ferrum_hal::bus::pci_scan::PciDeviceInfo],
    used_ecam: bool,
    usb: &crate::drivers::usb::UsbSubsystem,
    storage: &crate::drivers::storage::BlockSubsystem,
) {
    use ferrum_hal::bus::pci_ids::class_short_name;

    let max_rows = 5usize;
    let inner_w = box_w.saturating_sub(4);

    let left_title = format!(
        "PCIe/PCI ({} funcs, {})",
        pci_devs.len(),
        if used_ecam { "ECAM" } else { "PORT" }
    );
    let mut ordered: Vec<&ferrum_hal::bus::pci_scan::PciDeviceInfo> = pci_devs.iter().collect();
    ordered.sort_unstable_by_key(|d| (pci_display_priority(d), d.bdf.bus, d.bdf.dev, d.bdf.func));
    let show_count = if ordered.len() > max_rows {
        max_rows - 1
    } else {
        ordered.len()
    };
    let mut left_rows: Vec<String> = Vec::with_capacity(max_rows);
    for d in ordered.iter().take(show_count) {
        let tag = if d.bar_sizing_skipped {
            " RO"
        } else if d.caps.msi.is_some() {
            " MSI"
        } else {
            ""
        };
        let col = if (d.class == 0x0C && d.subclass == 0x03) || storage.is_bound_pci_storage(d.bdf)
        {
            "\x1b[32m"
        } else if d.bar_sizing_skipped {
            "\x1b[34m"
        } else {
            "\x1b[37m"
        };
        left_rows.push(format!(
            "{}{:02X}:{:02X}.{} {:04X}:{:04X} {}{}\x1b[0m",
            col,
            d.bdf.bus,
            d.bdf.dev,
            d.bdf.func,
            d.vendor_id,
            d.device_id,
            class_short_name(d.class, d.subclass, d.prog_if),
            tag
        ));
    }
    if ordered.len() > show_count {
        left_rows.push(format!(
            "\x1b[2m+{} more (run 'lspci')\x1b[0m",
            ordered.len().saturating_sub(show_count)
        ));
    }

    let right_title = format!(
        "USB ({} HC, {} dev)",
        usb.controllers.len(),
        usb.total_devices()
    );
    let mut right_rows: Vec<String> = Vec::with_capacity(max_rows);
    if usb.controllers.is_empty() {
        right_rows.push(String::from("\x1b[2mNo active USB host controllers\x1b[0m"));
    } else {
        let compact_hcs = usb.controllers.len() >= 3;
        for (ci, hc) in usb.controllers.iter().enumerate() {
            if right_rows.len() >= max_rows {
                break;
            }
            let c = hc.controller.as_controller();
            let irq_txt = match hc.irq.mode {
                crate::arch::pci_irq::PciIrqMode::Msi { vector } => {
                    format!("MSI 0x{:02X}", vector)
                }
                crate::arch::pci_irq::PciIrqMode::MsiX { vector } => {
                    format!("MSIX 0x{:02X}", vector)
                }
                crate::arch::pci_irq::PciIrqMode::IoApicGsi { gsi, .. } => format!("GSI {}", gsi),
                crate::arch::pci_irq::PciIrqMode::PolledFallback => String::from("poll"),
                crate::arch::pci_irq::PciIrqMode::None => String::from("none"),
            };
            let empty_diag = if hc.inventory.count == 0 {
                let mut ccs_cnt = 0u8;
                for p in 1..=c.port_count() {
                    if c.port_status(p).connected {
                        ccs_cnt = ccs_cnt.saturating_add(1);
                    }
                }
                let err_txt = match hc.inventory.last_fail_err {
                    Some(e) => format!(
                        " {}:{}",
                        hc.inventory.last_fail_step,
                        match e {
                            ferrum_hal::usb::UsbError::Timeout => "TMO",
                            ferrum_hal::usb::UsbError::Stall => "STL",
                            ferrum_hal::usb::UsbError::Babble => "BAB",
                            ferrum_hal::usb::UsbError::TransactionError => "TXE",
                            ferrum_hal::usb::UsbError::DmaAllocFailed => "DMA",
                            ferrum_hal::usb::UsbError::NoSlots => "SLT",
                            ferrum_hal::usb::UsbError::ProtocolError => "PRO",
                            ferrum_hal::usb::UsbError::ControllerHalted => "HLT",
                            ferrum_hal::usb::UsbError::Unsupported => "UNS",
                            _ => "ERR",
                        }
                    ),
                    None => String::new(),
                };
                Some((ccs_cnt, err_txt))
            } else {
                None
            };
            let hc_txt = if let Some((ccs_cnt, ref err_txt)) = empty_diag {
                if compact_hcs {
                    #[cfg(any(
                        feature = "target-a1181",
                        feature = "target-a1278",
                        feature = "target-a1425"
                    ))]
                    if let crate::drivers::usb::ActiveUsbController::Ehci(ref ehci) = hc.controller
                    {
                        if ccs_cnt > 0 && hc.inventory.failed_ports > 0 {
                            let d = ehci.debug_diag(1);
                            let es = if d.first_err_sts != 0 {
                                d.first_err_sts
                            } else {
                                d.usbsts
                            };
                            format!(
                                "HC{} {:02X} {}{} p={:04X} s={:04X} l={:04X}",
                                ci,
                                hc.bdf.dev,
                                err_txt.trim_start(),
                                if !d.first_err_step.is_empty() {
                                    format!("/{}", d.first_err_step)
                                } else {
                                    String::new()
                                },
                                d.portsc & 0xFFFF,
                                es & 0xFFFF,
                                (d.legsup_after >> 16) & 0xFFFF,
                            )
                        } else {
                            format!(
                                "HC{} {} {:02X}:{:02X}.{} ({}p c={} f={}{})",
                                ci,
                                hc.kind.as_str(),
                                hc.bdf.bus,
                                hc.bdf.dev,
                                hc.bdf.func,
                                c.port_count(),
                                ccs_cnt,
                                hc.inventory.failed_ports,
                                err_txt
                            )
                        }
                    } else {
                        format!(
                            "HC{} {} {:02X}:{:02X}.{} ({}p c={} f={}{})",
                            ci,
                            hc.kind.as_str(),
                            hc.bdf.bus,
                            hc.bdf.dev,
                            hc.bdf.func,
                            c.port_count(),
                            ccs_cnt,
                            hc.inventory.failed_ports,
                            err_txt
                        )
                    }
                    #[cfg(not(any(
                        feature = "target-a1181",
                        feature = "target-a1278",
                        feature = "target-a1425"
                    )))]
                    format!(
                        "HC{} {} {:02X}:{:02X}.{} ({}p c={} f={}{})",
                        ci,
                        hc.kind.as_str(),
                        hc.bdf.bus,
                        hc.bdf.dev,
                        hc.bdf.func,
                        c.port_count(),
                        ccs_cnt,
                        hc.inventory.failed_ports,
                        err_txt
                    )
                } else {
                    format!(
                        "HC{} {} {:02X}:{:02X}.{} ({}p, {})",
                        ci,
                        hc.kind.as_str(),
                        hc.bdf.bus,
                        hc.bdf.dev,
                        hc.bdf.func,
                        c.port_count(),
                        irq_txt
                    )
                }
            } else {
                format!(
                    "HC{} {} {:02X}:{:02X}.{} ({}p, {})",
                    ci,
                    hc.kind.as_str(),
                    hc.bdf.bus,
                    hc.bdf.dev,
                    hc.bdf.func,
                    c.port_count(),
                    irq_txt
                )
            };
            right_rows.push(format!("\x1b[1;34m{}\x1b[0m", hc_txt));

            if let Some((ccs_cnt, err_txt)) = empty_diag {
                if !compact_hcs && right_rows.len() < max_rows {
                    right_rows.push(format!(
                        " \x1b[2m└─ (0d ccs={} f={}{})\x1b[0m",
                        ccs_cnt, hc.inventory.failed_ports, err_txt
                    ));
                }
                continue;
            }

            for d in hc.inventory.as_slice() {
                if right_rows.len() >= max_rows {
                    break;
                }
                let name = if !d.product_str().is_empty() {
                    d.product_str()
                } else {
                    d.iface_class.as_str()
                };
                let mut rbuf = [0u8; 24];
                let route_str = crate::drivers::usb::format_route_path(d.route, &mut rbuf);
                let kbd_badge = if usb.is_bound_keyboard(ci, d.address) {
                    " [KBD]"
                } else if storage.is_bound_usb_msc(ci, d.address) {
                    " [MSC]"
                } else {
                    ""
                };
                let prefix = format!(
                    " └─ {}->A{} {:04X}:{:04X} ",
                    route_str, d.address, d.vendor_id, d.product_id
                );
                let avail_name = inner_w
                    .saturating_sub(prefix.chars().count())
                    .saturating_sub(kbd_badge.chars().count());
                let mut short_name = String::from(name);
                if short_name.len() > avail_name {
                    short_name.truncate(avail_name);
                }
                right_rows.push(format!(
                    "\x1b[32m{}{}{}\x1b[0m",
                    prefix, short_name, kbd_badge
                ));
            }
        }
    }

    let mut out = String::with_capacity(1024);
    format_box_pair(
        &mut out,
        box_w,
        gap,
        &left_title,
        &left_rows,
        &right_title,
        &right_rows,
    );
    tty_srv.push_log_str(&out);
}

/// Gibt alle vier Diagnose-Boxen als reine, ANSI-gefärbte ASCII-TTY-Ausgabe in
/// den [`TtySessionServer`] aus (kein separates Grafik-Overlay im Terminalfenster).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn emit_boot_tty_cards(
    tty_srv: &mut TtySessionServer,
    max_cols: usize,
    boot_info: &BootInfo,
    gpu_info: &GpuProbeInfo,
    mm_kpi: &MmKpiSnapshot,
    pci_devs: &[ferrum_hal::bus::pci_scan::PciDeviceInfo],
    used_ecam: bool,
    usb: &crate::drivers::usb::UsbSubsystem,
    storage: &crate::drivers::storage::BlockSubsystem,
) {
    let gap = 2usize;
    let box_w = max_cols.saturating_sub(gap) / 2;
    if box_w < 24 {
        return;
    }
    emit_top_summary_boxes(tty_srv, box_w, gap, boot_info, gpu_info, mm_kpi);
    emit_pci_usb_boxes(tty_srv, box_w, gap, pci_devs, used_ecam, usb, storage);
}
