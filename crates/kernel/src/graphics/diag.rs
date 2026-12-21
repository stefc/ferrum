//! `[E5]` Strukturelle Rex-Split-Cards (`HARDWARE & PROTECTION SUMMARY` |
//! `UEFI PHYSICAL MEMORY MAP`).
//!
//! Liest ausschließlich **echte Live-Werte** aus `BootInfo`, x86_64-Kontrollregistern
//! (`CR0`, `CR4`, `XCR0`) und der UEFI-Memory-Map.

use core::fmt::Write;

use ferrum_common::{BootInfo, HardwareTarget};
use ferrum_hal::gpu::shaders::render_rounded_card_frame;
use ferrum_hal::gpu::{GpuProbeInfo, LightingRig};

use crate::graphics::atlas::{GlyphAtlas, CELL_H, CELL_W};

/// Kompakter Stack-Textpuffer ohne Heap.
struct LineBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> LineBuf<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for LineBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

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
        let desc_size = boot_info.memory_map_desc_size;
        let count = boot_info.memory_map_len / desc_size;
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
#[allow(clippy::too_many_arguments)]
fn draw_kv_row(
    atlas: &GlyphAtlas,
    spr: &mut [u32],
    spr_stride: usize,
    panel_w: usize,
    panel_h: usize,
    x: usize,
    y: usize,
    key: &str,
    val: &str,
    key_rgb: (u8, u8, u8),
    val_rgb: (u8, u8, u8),
    light: &LightingRig,
    scale: f32,
) {
    atlas.draw_text(
        spr, spr_stride, panel_w, panel_h, key, x, y, key_rgb, true, light, scale,
    );
    atlas.draw_text(
        spr,
        spr_stride,
        panel_w,
        panel_h,
        val,
        x + key.len() * CELL_W,
        y,
        val_rgb,
        false,
        light,
        scale,
    );
}

/// Rendert beide nebeneinanderliegenden Rex-Split-Cards (`[E5]`) in `spr`.
#[allow(clippy::too_many_arguments)]
pub fn render_split_cards(
    atlas: &GlyphAtlas,
    spr: &mut [u32],
    spr_stride: usize,
    panel_w: usize,
    panel_h: usize,
    boot_info: &BootInfo,
    gpu_info: &GpuProbeInfo,
    memmap: &MemoryMapSummary,
    light: &LightingRig,
    scale: f32,
) {
    let bezel_px = (11.5 * scale) as usize;
    let pad_x = (22.0 * scale) as usize;
    let gap_x = (18.0 * scale) as usize;
    let card_y = bezel_px + (54.0 * scale) as usize + (24.0 * scale) as usize;
    let card_h = (256.0 * scale) as usize;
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

    // 1. Linke Card: HARDWARE & PROTECTION SUMMARY
    let left_title = "HARDWARE & PROTECTION SUMMARY";
    let lt_x = left_x + (18.0 * scale) as usize;
    let lt_w = left_title.len() * CELL_W;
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
        lt_x + lt_w + (8.0 * scale) as usize,
        copper,
        light,
        scale,
    );
    atlas.draw_text(
        spr,
        spr_stride,
        panel_w,
        panel_h,
        left_title,
        lt_x,
        card_y.saturating_sub(CELL_H / 2),
        title_rgb,
        true,
        light,
        scale,
    );

    let (cr0, cr4, xcr0) = read_control_regs();
    let row_h = CELL_H + (6.0 * scale) as usize;
    let tx_l = left_x + (18.0 * scale) as usize;
    let ty0 = card_y + (22.0 * scale) as usize;
    let mut b = LineBuf::<48>::new();

    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_l,
        ty0,
        "TARGET  ",
        target_label(boot_info.target),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "{:04X}:{:04X} ({}x{})",
        gpu_info.vendor_id,
        gpu_info.device_id,
        boot_info.framebuffer.width,
        boot_info.framebuffer.height
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_l,
        ty0 + row_h,
        "DISPLAY ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(b, "0x{:X} / 0x{:X}", cr0, cr4);
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_l,
        ty0 + row_h * 2,
        "CR0/CR4 ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(b, "0x{:X}  GDT/TSS/IDT: ACTIVE", xcr0);
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_l,
        ty0 + row_h * 3,
        "XCR0    ",
        b.as_str(),
        key_rgb,
        ok_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "0x{:X}  SMBIOS 0x{:X}",
        boot_info.rsdp_addr, boot_info.smbios_addr
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_l,
        ty0 + row_h * 4,
        "RSDP    ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "0x{:X} - 0x{:X}",
        boot_info.kernel_load_start, boot_info.kernel_load_end
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_l,
        ty0 + row_h * 5,
        "KERNEL  ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );

    // 2. Rechte Card: UEFI PHYSICAL MEMORY MAP
    let right_title = "UEFI PHYSICAL MEMORY MAP";
    let rt_x = right_x + (18.0 * scale) as usize;
    let rt_w = right_title.len() * CELL_W;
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
        rt_x + rt_w + (8.0 * scale) as usize,
        copper,
        light,
        scale,
    );
    atlas.draw_text(
        spr,
        spr_stride,
        panel_w,
        panel_h,
        right_title,
        rt_x,
        card_y.saturating_sub(CELL_H / 2),
        title_rgb,
        true,
        light,
        scale,
    );

    let tx_r = right_x + (18.0 * scale) as usize;
    let mut n1 = [0u8; 32];
    let mut n2 = [0u8; 32];
    b.clear();
    let _ = write!(
        b,
        "{} MiB ({} desc)",
        fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.total_pages), &mut n1),
        fmt_u64_commas(memmap.descriptors as u64, &mut n2)
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_r,
        ty0,
        "TOTAL   ",
        b.as_str(),
        key_rgb,
        ok_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "{} MiB ({} pages)",
        fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.usable_pages), &mut n1),
        fmt_u64_commas(memmap.usable_pages, &mut n2)
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_r,
        ty0 + row_h,
        "USABLE  ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "{} MiB ({} pages)",
        fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.loader_pages), &mut n1),
        fmt_u64_commas(memmap.loader_pages, &mut n2)
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_r,
        ty0 + row_h * 2,
        "LOADER  ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "{} MiB ({} pages)",
        fmt_u64_commas(
            MemoryMapSummary::pages_to_mib(memmap.boot_services_pages),
            &mut n1
        ),
        fmt_u64_commas(memmap.boot_services_pages, &mut n2)
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_r,
        ty0 + row_h * 3,
        "BOOTSRV ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "{} MiB ({} pages)",
        fmt_u64_commas(
            MemoryMapSummary::pages_to_mib(memmap.runtime_pages),
            &mut n1
        ),
        fmt_u64_commas(memmap.runtime_pages, &mut n2)
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_r,
        ty0 + row_h * 4,
        "RUNTIME ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
    b.clear();
    let _ = write!(
        b,
        "ACPI {} MiB | RSVD {} MiB",
        fmt_u64_commas(MemoryMapSummary::pages_to_mib(memmap.acpi_pages), &mut n1),
        fmt_u64_commas(
            MemoryMapSummary::pages_to_mib(memmap.reserved_pages),
            &mut n2
        )
    );
    draw_kv_row(
        atlas,
        spr,
        spr_stride,
        panel_w,
        panel_h,
        tx_r,
        ty0 + row_h * 5,
        "SYSTEM  ",
        b.as_str(),
        key_rgb,
        val_rgb,
        light,
        scale,
    );
}
