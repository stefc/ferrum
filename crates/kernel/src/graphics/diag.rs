//! `[E5]` Strukturelle Rex-Split-Cards (`HARDWARE & PROTECTION SUMMARY` |
//! `MEMORY & LINUX-SLUB HEAP KPIs`).
//!
//! Liest ausschließlich **echte Live-Werte** aus `BootInfo`, x86_64-Kontrollregistern
//! (`CR0`, `CR3`, `CR4`, `XCR0`) sowie dem Zoned-Buddy-/Paging-/SLUB-Subsystem (`mm`).

use alloc::format;

use ferrum_common::{BootInfo, HardwareTarget};
use ferrum_hal::gpu::shaders::render_rounded_card_frame;
use ferrum_hal::gpu::GpuProbeInfo;

use crate::graphics::atlas::{CELL_H, CELL_W};
use crate::mm::buddy::BuddyStats;
use crate::mm::MmKpiSnapshot;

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
        let base = boot_info.memory_map_ptr as usize;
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

/// Zeichnet eine `KEY: value`-Zeile (Key in Bold-Acryl, Value in flachem Regular).
fn draw_kv_row(
    canvas: &mut crate::graphics::HudCanvas<'_>,
    x: usize,
    y: usize,
    key: &str,
    val: &str,
    key_rgb: (u8, u8, u8),
    val_rgb: (u8, u8, u8),
) {
    canvas.atlas.draw_text(
        canvas.spr,
        canvas.stride,
        canvas.width,
        canvas.height,
        key,
        x,
        y,
        key_rgb,
        true,
        canvas.light,
        canvas.scale,
    );
    canvas.atlas.draw_text(
        canvas.spr,
        canvas.stride,
        canvas.width,
        canvas.height,
        val,
        x + key.len() * CELL_W,
        y,
        val_rgb,
        false,
        canvas.light,
        canvas.scale,
    );
}

/// Rendert beide nebeneinanderliegenden Rex-Split-Cards (`[E5]`) in `canvas.spr`.
#[inline(never)]
pub fn render_split_cards(
    canvas: &mut crate::graphics::HudCanvas<'_>,
    boot_info: &BootInfo,
    gpu_info: &GpuProbeInfo,
    _memmap: &MemoryMapSummary,
    mm_kpi: &MmKpiSnapshot,
) {
    let scale = canvas.scale;
    let panel_w = canvas.width;
    let panel_h = canvas.height;
    let bezel_px = (11.5 * scale) as usize;
    let pad_x = (22.0 * scale) as usize;
    let gap_x = (18.0 * scale) as usize;
    let card_y = bezel_px + (54.0 * scale) as usize + (24.0 * scale) as usize;
    let card_h = (224.0 * scale) as usize;
    let inner_w = panel_w.saturating_sub((bezel_px + pad_x) * 2);
    let card_w = inner_w.saturating_sub(gap_x) / 2;
    let left_x = bezel_px + pad_x;
    let right_x = left_x + card_w + gap_x;
    let corner_r = 12.0 * scale;
    let copper = [0.84, 0.48, 0.24];
    let title_rgb = (0xFF, 0xCC, 0x88);
    let key_rgb = (0xA8, 0xC6, 0xE8);
    let val_rgb = (0xDE, 0xE4, 0xEC);
    let ok_rgb = (0x78, 0xE8, 0xA8);
    let warn_rgb = (0xFF, 0xC8, 0x70);

    // 1. Linke Card: HARDWARE & PROTECTION SUMMARY
    let left_title = "HARDWARE & PROTECTION SUMMARY";
    let lt_x = left_x + (18.0 * scale) as usize;
    let lt_w = left_title.len() * CELL_W;
    render_rounded_card_frame(
        canvas.spr,
        canvas.stride,
        panel_w,
        panel_h,
        left_x,
        card_y,
        card_w,
        card_h,
        corner_r,
        lt_x.saturating_sub((8.0 * scale) as usize),
        lt_x + lt_w + (8.0 * scale) as usize,
        copper,
        canvas.light,
        scale,
    );
    canvas.atlas.draw_text(
        canvas.spr,
        canvas.stride,
        panel_w,
        panel_h,
        left_title,
        lt_x,
        card_y.saturating_sub(CELL_H / 2),
        title_rgb,
        true,
        canvas.light,
        scale,
    );

    let (cr0, cr4, xcr0) = read_control_regs();
    let row_h = CELL_H + (3.0 * scale) as usize;
    let tx_l = left_x + (18.0 * scale) as usize;
    let ty0 = card_y + (18.0 * scale) as usize;

    draw_kv_row(
        canvas,
        tx_l,
        ty0,
        "TARGET  ",
        target_label(boot_info.target),
        key_rgb,
        val_rgb,
    );
    let line = format!(
        "{:04X}:{:04X} ({}x{})",
        gpu_info.vendor_id,
        gpu_info.device_id,
        boot_info.framebuffer.width,
        boot_info.framebuffer.height
    );
    draw_kv_row(
        canvas,
        tx_l,
        ty0 + row_h,
        "DISPLAY ",
        &line,
        key_rgb,
        val_rgb,
    );
    let line = format!("0x{:X} / 0x{:X}", cr0, cr4);
    draw_kv_row(
        canvas,
        tx_l,
        ty0 + row_h * 2,
        "CR0/CR4 ",
        &line,
        key_rgb,
        val_rgb,
    );
    let line = format!(
        "0x{:X} ({}b) W^X:{} RWX:{} STK:16K",
        mm_kpi.paging.cr3,
        mm_kpi.paging.max_phys_bits,
        if mm_kpi.paging.wx_active { "ON" } else { "OFF" },
        mm_kpi.paging.rwx_pages
    );
    draw_kv_row(
        canvas,
        tx_l,
        ty0 + row_h * 3,
        "CR3/MMU ",
        &line,
        key_rgb,
        if mm_kpi.paging.wx_active {
            ok_rgb
        } else {
            warn_rgb
        },
    );
    let line = format!("0x{:X}  RSDP 0x{:X}", xcr0, boot_info.rsdp_addr);
    draw_kv_row(
        canvas,
        tx_l,
        ty0 + row_h * 4,
        "XCR0    ",
        &line,
        key_rgb,
        val_rgb,
    );
    let line = format!(
        "0x{:X} - 0x{:X}",
        boot_info.kernel_load_start, boot_info.kernel_load_end
    );
    draw_kv_row(
        canvas,
        tx_l,
        ty0 + row_h * 5,
        "KERNEL  ",
        &line,
        key_rgb,
        val_rgb,
    );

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
    draw_kv_row(
        canvas,
        tx_l,
        ty0 + row_h * 6,
        "ACPI/IRQ",
        &acpi_line,
        key_rgb,
        if acpi.valid && timer.lapic_ticks_per_ms > 0 {
            ok_rgb
        } else {
            warn_rgb
        },
    );

    // 2. Rechte Card: MEMORY & LINUX-SLUB HEAP KPIs
    let right_title = "MEMORY & LINUX-SLUB HEAP KPIs";
    let rt_x = right_x + (18.0 * scale) as usize;
    let rt_w = right_title.len() * CELL_W;
    render_rounded_card_frame(
        canvas.spr,
        canvas.stride,
        panel_w,
        panel_h,
        right_x,
        card_y,
        card_w,
        card_h,
        corner_r,
        rt_x.saturating_sub((8.0 * scale) as usize),
        rt_x + rt_w + (8.0 * scale) as usize,
        copper,
        canvas.light,
        scale,
    );
    canvas.atlas.draw_text(
        canvas.spr,
        canvas.stride,
        panel_w,
        panel_h,
        right_title,
        rt_x,
        card_y.saturating_sub(CELL_H / 2),
        title_rgb,
        true,
        canvas.light,
        scale,
    );

    let tx_r = right_x + (18.0 * scale) as usize;
    let mut n1 = [0u8; 32];
    let mut n2 = [0u8; 32];
    let mut n3 = [0u8; 32];

    let line = format!(
        "{} / {} MiB ({} pg)",
        fmt_u64_commas(BuddyStats::pages_to_mib(mm_kpi.buddy.free_pages()), &mut n1),
        fmt_u64_commas(
            BuddyStats::pages_to_mib(mm_kpi.buddy.total_pages()),
            &mut n2
        ),
        fmt_u64_commas(mm_kpi.buddy.free_pages(), &mut n3)
    );
    draw_kv_row(canvas, tx_r, ty0, "BUDDY   ", &line, key_rgb, ok_rgb);

    let line = format!(
        "DMA32 {} MiB | NORM {} MiB",
        fmt_u64_commas(
            BuddyStats::pages_to_mib(mm_kpi.buddy.dma32_free_pages),
            &mut n1
        ),
        fmt_u64_commas(
            BuddyStats::pages_to_mib(mm_kpi.buddy.normal_free_pages),
            &mut n2
        )
    );
    draw_kv_row(
        canvas,
        tx_r,
        ty0 + row_h,
        "ZONES   ",
        &line,
        key_rgb,
        val_rgb,
    );

    let line = format!(
        "2M:{} 4K:{} | FB:{}",
        fmt_u64_commas(mm_kpi.paging.mapped_2m_pages, &mut n1),
        fmt_u64_commas(mm_kpi.paging.mapped_4k_pages, &mut n2),
        if mm_kpi.paging.fb_pat_wc_active {
            "PAT-WC"
        } else {
            "UC"
        }
    );
    draw_kv_row(
        canvas,
        tx_r,
        ty0 + row_h * 2,
        "PAGING  ",
        &line,
        key_rgb,
        if mm_kpi.paging.fb_pat_wc_active {
            ok_rgb
        } else {
            warn_rgb
        },
    );

    let used_kib = (mm_kpi.slub.allocated_bytes as u64).div_ceil(1024);
    let res_kib = (mm_kpi
        .slub
        .slub_reserved_bytes
        .saturating_add(mm_kpi.slub.large_alloc_bytes) as u64)
        .div_ceil(1024);
    let peak_kib = (mm_kpi.slub.peak_allocated_bytes as u64).div_ceil(1024);
    let _ = peak_kib;
    let line = format!(
        "{} / {} KiB (XOR+BMAP)",
        fmt_u64_commas(used_kib, &mut n1),
        fmt_u64_commas(res_kib, &mut n2)
    );
    draw_kv_row(
        canvas,
        tx_r,
        ty0 + row_h * 3,
        "SLUB    ",
        &line,
        key_rgb,
        val_rgb,
    );

    let line = format!(
        "{} / {} | O(1) hit {}%",
        fmt_u64_commas(mm_kpi.slub.alloc_count, &mut n1),
        fmt_u64_commas(mm_kpi.slub.free_count, &mut n2),
        mm_kpi.slub.fast_hit_pct()
    );
    draw_kv_row(
        canvas,
        tx_r,
        ty0 + row_h * 4,
        "OPS/HIT ",
        &line,
        key_rgb,
        val_rgb,
    );

    let line = format!(
        "{} cyc (~{} ns) | frag {}%",
        fmt_u64_commas(mm_kpi.slub.avg_alloc_cycles, &mut n1),
        fmt_u64_commas(mm_kpi.avg_alloc_ns(), &mut n2),
        mm_kpi.slub.frag_pct()
    );
    draw_kv_row(
        canvas,
        tx_r,
        ty0 + row_h * 5,
        "LATENCY ",
        &line,
        key_rgb,
        if mm_kpi.selftest_ok { ok_rgb } else { warn_rgb },
    );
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

/// Rendert die M6-Cards `PCIe / PCI FABRIC` (links) und `USB CONTROLLERS & DEVICES` (rechts)
/// direkt unterhalb der oberen Split-Cards in den RAM-Sprite-Puffer (`0` Hz Zusatzlast im Hauptloop).
#[inline(never)]
pub fn render_pci_usb_cards(
    canvas: &mut crate::graphics::HudCanvas<'_>,
    pci_devs: &[ferrum_hal::bus::pci_scan::PciDeviceInfo],
    used_ecam: bool,
    usb: &crate::drivers::usb::UsbSubsystem,
    storage: &crate::drivers::storage::BlockSubsystem,
) {
    use alloc::vec::Vec;
    use ferrum_hal::bus::pci_ids::class_short_name;

    let atlas = canvas.atlas;
    let spr = &mut *canvas.spr;
    let spr_stride = canvas.stride;
    let panel_w = canvas.width;
    let panel_h = canvas.height;
    let light = canvas.light;
    let scale = canvas.scale;

    let bezel_px = (11.5 * scale) as usize;
    let pad_x = (22.0 * scale) as usize;
    let gap_x = (18.0 * scale) as usize;
    let card_y = bezel_px
        + (54.0 * scale) as usize
        + (24.0 * scale) as usize
        + (224.0 * scale) as usize
        + (26.0 * scale) as usize;
    let card_h = (180.0 * scale) as usize;
    let inner_w = panel_w.saturating_sub((bezel_px + pad_x) * 2);
    let card_w = inner_w.saturating_sub(gap_x) / 2;
    let left_x = bezel_px + pad_x;
    let right_x = left_x + card_w + gap_x;
    let corner_r = 12.0 * scale;
    let copper = [0.84, 0.48, 0.24];
    let title_rgb = (0xFF, 0xCC, 0x88);
    let key_rgb = (0x8E, 0xC6, 0xFF);
    let val_rgb = (0xDE, 0xE4, 0xEC);
    let ok_rgb = (0x78, 0xE8, 0xA8);
    let muted_rgb = (0x98, 0xA4, 0xB4);
    let row_h = CELL_H + (1.0 * scale) as usize;
    let max_rows = 5usize;
    let max_chars = card_w
        .saturating_sub((30.0 * scale) as usize)
        .checked_div(CELL_W)
        .unwrap_or(0);

    // 1. Linke Card: PCIe / PCI FABRIC
    let left_title = format!(
        "PCIe / PCI FABRIC ({} funcs, {})",
        pci_devs.len(),
        if used_ecam { "ECAM" } else { "PORT" }
    );
    let lt_x = left_x + (18.0 * scale) as usize;
    render_rounded_card_frame(
        spr,
        spr_stride,
        panel_w,
        panel_h,
        left_x,
        card_y,
        card_w,
        card_h,
        corner_r,
        lt_x.saturating_sub((8.0 * scale) as usize),
        lt_x + left_title.len() * CELL_W + (8.0 * scale) as usize,
        copper,
        light,
        scale,
    );
    atlas.draw_text(
        spr,
        spr_stride,
        panel_w,
        panel_h,
        &left_title,
        lt_x,
        card_y.saturating_sub(CELL_H / 2),
        title_rgb,
        true,
        light,
        scale,
    );

    let mut ordered: Vec<&ferrum_hal::bus::pci_scan::PciDeviceInfo> = pci_devs.iter().collect();
    ordered.sort_unstable_by_key(|d| (pci_display_priority(d), d.bdf.bus, d.bdf.dev, d.bdf.func));

    let tx_l = left_x + (16.0 * scale) as usize;
    let ty0 = card_y + (16.0 * scale) as usize;
    let show_count = if ordered.len() > max_rows {
        max_rows - 1
    } else {
        ordered.len()
    };
    for (i, d) in ordered.iter().take(show_count).enumerate() {
        let tag = if d.bar_sizing_skipped {
            " RO"
        } else if d.caps.msi.is_some() {
            " MSI"
        } else {
            ""
        };
        let mut line = format!(
            "{:02X}:{:02X}.{} {:04X}:{:04X} {}{}",
            d.bdf.bus,
            d.bdf.dev,
            d.bdf.func,
            d.vendor_id,
            d.device_id,
            class_short_name(d.class, d.subclass, d.prog_if),
            tag
        );
        if line.len() > max_chars {
            line.truncate(max_chars);
        }
        let rgb = if (d.class == 0x0C && d.subclass == 0x03) || storage.is_bound_pci_storage(d.bdf)
        {
            ok_rgb
        } else if d.bar_sizing_skipped {
            key_rgb
        } else {
            val_rgb
        };
        atlas.draw_text(
            spr,
            spr_stride,
            panel_w,
            panel_h,
            &line,
            tx_l,
            ty0 + i * row_h,
            rgb,
            false,
            light,
            scale,
        );
    }
    if ordered.len() > show_count {
        let more = format!(
            "+{} more (run 'lspci')",
            ordered.len().saturating_sub(show_count)
        );
        atlas.draw_text(
            spr,
            spr_stride,
            panel_w,
            panel_h,
            &more,
            tx_l,
            ty0 + show_count * row_h,
            muted_rgb,
            false,
            light,
            scale,
        );
    }

    // 2. Rechte Card: USB CONTROLLERS & DEVICES
    let total_usb_devs = usb.total_devices();
    let right_title = format!(
        "USB CONTROLLERS & DEVICES ({} HC, {} dev)",
        usb.controllers.len(),
        total_usb_devs
    );
    let rt_x = right_x + (18.0 * scale) as usize;
    render_rounded_card_frame(
        spr,
        spr_stride,
        panel_w,
        panel_h,
        right_x,
        card_y,
        card_w,
        card_h,
        corner_r,
        rt_x.saturating_sub((8.0 * scale) as usize),
        rt_x + right_title.len() * CELL_W + (8.0 * scale) as usize,
        copper,
        light,
        scale,
    );
    atlas.draw_text(
        spr,
        spr_stride,
        panel_w,
        panel_h,
        &right_title,
        rt_x,
        card_y.saturating_sub(CELL_H / 2),
        title_rgb,
        true,
        light,
        scale,
    );

    let tx_r = right_x + (16.0 * scale) as usize;
    let mut row_idx = 0usize;
    if usb.controllers.is_empty() {
        atlas.draw_text(
            spr,
            spr_stride,
            panel_w,
            panel_h,
            "No active USB host controllers",
            tx_r,
            ty0,
            muted_rgb,
            false,
            light,
            scale,
        );
        return;
    }

    let compact_hcs = usb.controllers.len() >= 3;
    for (ci, hc) in usb.controllers.iter().enumerate() {
        if row_idx >= max_rows {
            break;
        }
        let c = hc.controller.as_controller();
        let irq_txt = match hc.irq.mode {
            crate::arch::pci_irq::PciIrqMode::Msi { vector } => format!("MSI 0x{:02X}", vector),
            crate::arch::pci_irq::PciIrqMode::MsiX { vector } => format!("MSIX 0x{:02X}", vector),
            crate::arch::pci_irq::PciIrqMode::IoApicGsi { gsi, .. } => format!("GSI {}", gsi),
            crate::arch::pci_irq::PciIrqMode::PolledFallback => alloc::string::String::from("poll"),
            crate::arch::pci_irq::PciIrqMode::None => alloc::string::String::from("none"),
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
                None => alloc::string::String::new(),
            };
            Some((ccs_cnt, err_txt))
        } else {
            None
        };
        let mut hc_line = if let Some((ccs_cnt, ref err_txt)) = empty_diag {
            if compact_hcs {
                #[cfg(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425"
                ))]
                if let crate::drivers::usb::ActiveUsbController::Ehci(ref ehci) = hc.controller {
                    if ccs_cnt > 0 && hc.inventory.failed_ports > 0 {
                        let d = ehci.debug_diag(1);
                        let es = if d.first_err_sts != 0 {
                            d.first_err_sts
                        } else {
                            d.usbsts
                        };
                        format!(
                            "HC{} {:02X} {}{} p={:04X} s={:04X} l={:04X} a={}",
                            ci,
                            hc.bdf.dev,
                            err_txt.trim_start(),
                            if !d.first_err_step.is_empty() {
                                format!("/{}", d.first_err_step)
                            } else {
                                alloc::string::String::new()
                            },
                            d.portsc & 0xFFFF,
                            es & 0xFFFF,
                            (d.legsup_after >> 16) & 0xFFFF,
                            d.hccparams & 1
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
        if hc_line.len() > max_chars {
            hc_line.truncate(max_chars);
        }
        atlas.draw_text(
            spr,
            spr_stride,
            panel_w,
            panel_h,
            &hc_line,
            tx_r,
            ty0 + row_idx * row_h,
            key_rgb,
            true,
            light,
            scale,
        );
        row_idx += 1;

        if let Some((ccs_cnt, err_txt)) = empty_diag {
            if !compact_hcs && row_idx < max_rows {
                let empty_msg = format!(
                    "+- (0d ccs={} f={}{})",
                    ccs_cnt, hc.inventory.failed_ports, err_txt
                );
                atlas.draw_text(
                    spr,
                    spr_stride,
                    panel_w,
                    panel_h,
                    &empty_msg,
                    tx_r + CELL_W,
                    ty0 + row_idx * row_h,
                    muted_rgb,
                    false,
                    light,
                    scale,
                );
                row_idx += 1;
            }
            continue;
        }

        for d in hc.inventory.as_slice() {
            if row_idx >= max_rows {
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
                "+- {}->A{} [{}] {:04X}:{:04X} ",
                route_str,
                d.address,
                d.speed.as_str(),
                d.vendor_id,
                d.product_id
            );
            let avail_name = max_chars
                .saturating_sub(1)
                .saturating_sub(prefix.len())
                .saturating_sub(kbd_badge.len());
            let mut short_name = alloc::string::String::from(name);
            if short_name.len() > avail_name {
                short_name.truncate(avail_name);
            }
            let d_line = format!("{}{}{}", prefix, short_name, kbd_badge);
            atlas.draw_text(
                spr,
                spr_stride,
                panel_w,
                panel_h,
                &d_line,
                tx_r + CELL_W,
                ty0 + row_idx * row_h,
                ok_rgb,
                false,
                light,
                scale,
            );
            row_idx += 1;
        }
    }
}
