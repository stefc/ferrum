//! Fallback-Framebuffer-Erkennung über `EFI_UGA_DRAW_PROTOCOL` (EFI 1.10) und
//! direkte PCI-Display-Register für ältere Apple-MacBooks (A1181) ohne UEFI GOP.
//!
//! Unterstützt:
//! - **`MacBook5,2` (`10DE:0863`, Nvidia GeForce 9400M / MCP79):** Prefetchable `BAR1 + 0x1_0000`
//!   (typ. `0x8001_0000`), `stride = 2048 px` (`8192 B`), `BGRX` (analog Linux `efifb`).
//! - **`MacBook1,1`–`2,1` (`8086:27A2`, Intel GMA 950 / Gen3):** Liest aktive Pipe (`B` vor `A`),
//!   `DSP*STRIDE` und `DSP*ADDR` relativ zu `BAR2`.
//! - **`MacBook3,1`–`4,1` (`8086:2A02`, Intel GMA X3100 / Gen4):** Liest aktive Pipe (`B` vor `A`),
//!   `DSP*STRIDE` und `DSP*SURF + DSP*LINOFF` relativ zu `BAR2`.

use core::ffi::c_void;

use ferrum_common::{FramebufferInfo, PciConfigBus, PixelFormat};
use ferrum_hal::bus::mmio::MmioRegion;
use ferrum_hal::bus::pci::X86PortPciBus;

use crate::uefi::{BootServices, GopFramebuffer, Guid, Status, EFI_SUCCESS};

/// GUID des Legacy-Protokolls `EFI_UGA_DRAW_PROTOCOL` (`982C298B-F4FA-41CB-B838-77AA688FB839`).
pub const UGA_DRAW_PROTOCOL_GUID: Guid = Guid {
    data1: 0x982C_298B,
    data2: 0xF4FA,
    data3: 0x41CB,
    data4: [0xB8, 0x38, 0x77, 0xAA, 0x68, 0x8F, 0xB8, 0x39],
};

/// Minimales `EFI_UGA_DRAW_PROTOCOL`-Layout (EFI 1.10).
#[repr(C)]
pub struct UgaDrawProtocol {
    pub get_mode: extern "efiapi" fn(
        this: *mut Self,
        horizontal_resolution: *mut u32,
        vertical_resolution: *mut u32,
        color_depth: *mut u32,
        refresh_rate: *mut u32,
    ) -> Status,
    pub set_mode: *const c_void,
    pub blt: *const c_void,
}

/// Gefundene Quelle für den UGA-Fallback (für Diagnose im `boot.log`).
#[derive(Clone, Copy, Debug)]
pub struct UgaFramebufferResult {
    pub gop: GopFramebuffer,
    pub source_label: &'static str,
    pub pci_vendor: u16,
    pub pci_device: u16,
}

fn read_bar64(pci: &X86PortPciBus, bus: u8, dev: u8, func: u8, off: u8) -> u64 {
    let lo = pci.read_u32(bus, dev, func, off);
    if lo == 0 || lo == u32::MAX || (lo & 0x01) != 0 {
        return 0;
    }
    let is_64 = ((lo >> 1) & 0x03) == 0x02;
    let base_lo = (lo & !0x0F) as u64;
    if is_64 {
        let hi = pci.read_u32(bus, dev, func, off + 4) as u64;
        (hi << 32) | base_lo
    } else {
        base_lo
    }
}

fn find_display_pci(pci: &X86PortPciBus) -> Option<(u8, u8, u16, u16)> {
    for bus in 0u8..=15 {
        for dev in 0u8..32 {
            let id = pci.read_u32(bus, dev, 0, 0x00);
            if id == 0 || id == u32::MAX {
                continue;
            }
            let class_rev = pci.read_u32(bus, dev, 0, 0x08);
            if (class_rev >> 24) as u8 == 0x03 {
                return Some((bus, dev, (id & 0xFFFF) as u16, (id >> 16) as u16));
            }
        }
    }
    None
}

/// Sucht bei fehlendem GOP einen linearen Framebuffer über `EFI_UGA_DRAW_PROTOCOL`
/// kombiniert mit einer PCI-Display-Erkennung (Nvidia 9400M, GMA 950, GMA X3100).
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices()` gültig sein.
pub unsafe fn locate_uga_framebuffer(
    boot_services: *mut BootServices,
) -> Option<UgaFramebufferResult> {
    let bs = unsafe { boot_services.as_ref() }?;
    let min_bs_size =
        core::mem::offset_of!(BootServices, locate_protocol) + core::mem::size_of::<usize>();
    if (bs.hdr.header_size as usize) < min_bs_size {
        return None;
    }

    let mut iface: *mut c_void = core::ptr::null_mut();
    let status = (bs.locate_protocol)(&UGA_DRAW_PROTOCOL_GUID, core::ptr::null_mut(), &mut iface);
    if status != EFI_SUCCESS || iface.is_null() {
        return None;
    }

    let uga = unsafe { &mut *(iface as *mut UgaDrawProtocol) };
    let mut width: u32 = 0;
    let mut height: u32 = 0;
    let mut depth: u32 = 0;
    let mut refresh: u32 = 0;
    if (uga.get_mode)(uga, &mut width, &mut height, &mut depth, &mut refresh) != EFI_SUCCESS {
        return None;
    }
    if width == 0 || height == 0 || depth != 32 {
        return None;
    }

    let pci = X86PortPciBus;
    let (bus, dev, vendor, device) = find_display_pci(&pci)?;

    // 1. MacBook5,2 (Nvidia GeForce 9400M / MCP79): Prefetchable BAR1 + 0x10000, Stride 2048 px.
    if vendor == 0x10DE && device == 0x0863 {
        let bar1 = read_bar64(&pci, bus, dev, 0, 0x14);
        let base = if bar1 != 0 && bar1 <= u32::MAX as u64 {
            bar1.saturating_add(0x1_0000)
        } else {
            0x8001_0000
        };
        let stride = width.max(2048);
        let size = (stride as u64)
            .saturating_mul(height as u64)
            .saturating_mul(4);
        return Some(UgaFramebufferResult {
            gop: GopFramebuffer {
                info: FramebufferInfo {
                    base,
                    size,
                    width,
                    height,
                    stride,
                    format: PixelFormat::Bgr,
                    red_mask: 0x00FF_0000,
                    green_mask: 0x0000_FF00,
                    blue_mask: 0x0000_00FF,
                    _pad: 0,
                },
                red_mask: 0x00FF_0000,
                green_mask: 0x0000_FF00,
                blue_mask: 0x0000_00FF,
            },
            source_label: "UGA+GeForce9400M",
            pci_vendor: vendor,
            pci_device: device,
        });
    }

    // 2. Intel GMA 950 (Gen3) / GMA X3100 (Gen4): aktive Display-Pipe aus MMIO-BAR0 lesen.
    if vendor == 0x8086 && matches!(device, 0x27A2 | 0x2A02) {
        let is_gen4 = device == 0x2A02;
        let bar0 = read_bar64(&pci, bus, dev, 0, 0x10);
        let bar2 = read_bar64(&pci, bus, dev, 0, 0x18);
        if bar0 != 0 && bar2 != 0 {
            let mmio = MmioRegion::new(bar0 as usize);
            // Apple legt das interne LVDS-Panel häufig auf Pipe B (0x71180) statt Pipe A (0x70180).
            let (pipe_base, label) = {
                let dspb = unsafe { mmio.read_u32(0x71180) };
                if (dspb & (1 << 31)) != 0 {
                    (
                        0x71180usize,
                        if is_gen4 {
                            "UGA+GMA-X3100 Pipe B"
                        } else {
                            "UGA+GMA950 Pipe B"
                        },
                    )
                } else {
                    (
                        0x70180usize,
                        if is_gen4 {
                            "UGA+GMA-X3100 Pipe A"
                        } else {
                            "UGA+GMA950 Pipe A"
                        },
                    )
                }
            };
            let stride_bytes = unsafe { mmio.read_u32(pipe_base + 0x08) };
            let stride_px = if stride_bytes >= width.saturating_mul(4) && (stride_bytes & 3) == 0 {
                stride_bytes / 4
            } else {
                width.max(2048)
            };
            let offset = if is_gen4 {
                let linoff = unsafe { mmio.read_u32(pipe_base + 0x04) };
                let surf = unsafe { mmio.read_u32(pipe_base + 0x1C) };
                (surf as u64).saturating_add(linoff as u64)
            } else {
                (unsafe { mmio.read_u32(pipe_base + 0x04) }) as u64
            };
            let fb_base = bar2.saturating_add(offset);
            let fb_size = (stride_px as u64)
                .saturating_mul(height as u64)
                .saturating_mul(4);
            return Some(UgaFramebufferResult {
                gop: GopFramebuffer {
                    info: FramebufferInfo {
                        base: fb_base,
                        size: fb_size,
                        width,
                        height,
                        stride: stride_px,
                        format: PixelFormat::Bgr,
                        red_mask: 0x00FF_0000,
                        green_mask: 0x0000_FF00,
                        blue_mask: 0x0000_00FF,
                        _pad: 0,
                    },
                    red_mask: 0x00FF_0000,
                    green_mask: 0x0000_FF00,
                    blue_mask: 0x0000_00FF,
                },
                source_label: label,
                pci_vendor: vendor,
                pci_device: device,
            });
        }
    }

    // 3. Generischer PCI-Fallback: erste prefetchable Memory-BAR >= width*height*4.
    let bar0_lo = pci.read_u32(bus, dev, 0, 0x10);
    let bar0_is_64 = (bar0_lo & 0x01) == 0 && ((bar0_lo >> 1) & 0x03) == 0x02;
    let secondary_off = if bar0_is_64 { 0x18 } else { 0x14 };
    let fb_bar = read_bar64(&pci, bus, dev, 0, secondary_off);
    if fb_bar != 0 && fb_bar <= u32::MAX as u64 {
        let size = (width as u64)
            .saturating_mul(height as u64)
            .saturating_mul(4);
        return Some(UgaFramebufferResult {
            gop: GopFramebuffer {
                info: FramebufferInfo {
                    base: fb_bar,
                    size,
                    width,
                    height,
                    stride: width,
                    format: PixelFormat::Bgr,
                    red_mask: 0x00FF_0000,
                    green_mask: 0x0000_FF00,
                    blue_mask: 0x0000_00FF,
                    _pad: 0,
                },
                red_mask: 0x00FF_0000,
                green_mask: 0x0000_FF00,
                blue_mask: 0x0000_00FF,
            },
            source_label: "UGA+PCI-Fallback",
            pci_vendor: vendor,
            pci_device: device,
        });
    }

    None
}
