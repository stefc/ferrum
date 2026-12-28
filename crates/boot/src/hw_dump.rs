//! Strikter Read-Only-Hardware-Inventar-Dump (`<MODELL>-hardware.txt`) vor `ExitBootServices()`.
//!
//! Schreibt auf jedem gebooteten System (QEMU sowie echte MacBooks `A1181`..`A1502`) eine
//! vollständige, menschen- und maschinenlesbare Bestandsaufnahme auf das FAT32-Boot-Volume:
//! - SMBIOS-, Firmware-, CPU-ISA- (`CPUID`), Speicher- und GOP-Framebuffer-Eckdaten
//! - ACPI-Tabellenverzeichnis (`XSDT`/`RSDT`) inkl. `MCFG`-ECAM-Fenstern und Intel-VT-d-`DMAR`
//!   (inkl. Live-Abfrage von `DRHD.GSTS.TES`, ob DMA-Remapping aktiv eingeschaltet ist!)
//! - Vollständiger Read-Only-PCI/PCIe-Scan über Bus `0` und alle gefundenen Bridge-Busse
//!   (ohne `0xFFFF_FFFF`-BAR-Sizing-Writes!), inkl. Capability-Ketten (`PM`, `MSI`, `MSI-X`, `PCIe`)
//! - Tiefe Read-Only-Controller-Snapshots für `EHCI` (`AC64`, `EECP`, `USBLEGSUP`, `PORTSC`),
//!   `xHCI` (inkl. Panther-Point-Routing `0xD0..0xDC`), `OHCI`, `SATA AHCI` und `NVMe`.

use core::fmt::{self, Write};

use ferrum_common::{HardwareTarget, PciConfigBus, FERRUM_VERSION};
use ferrum_hal::bus::pci::{pci_read_u16, pci_read_u8, X86PortPciBus};
use ferrum_hal::bus::pci_ids::{class_short_name, lookup_device_name, vendor_short_name};

use crate::sysinfo::{CpuInfo, SmbiosInfo};
use crate::uefi::{
    allocate_pages_any, find_acpi_rsdp, free_pages_any, read_boot_file_prefix, read_efi_time,
    write_boot_log, BootLogStatus, GopFramebuffer, Handle, SystemTable,
};

/// Temporäre Puffergröße für `<MODELL>-hardware.txt` (`8 × 4 KiB = 32 KiB` in `EfiLoaderData`).
const DUMP_BUF_PAGES: usize = 8;
const DUMP_BUF_BYTES: usize = DUMP_BUF_PAGES * 4096;

/// Baut den nullterminierten UTF-16LE-Dateinamen `"<prefix>-hardware.txt\0"` im Root der FAT32-ESP.
fn build_hw_filename_utf16(prefix: &str) -> [u16; 32] {
    let mut out = [0u16; 32];
    let mut idx = 0usize;
    let safe_prefix = if prefix.is_empty() { "HOST" } else { prefix };
    for &b in safe_prefix.as_bytes() {
        if idx + 15 >= out.len() {
            break;
        }
        out[idx] = b as u16;
        idx += 1;
    }
    for &b in b"-hardware.txt" {
        if idx + 1 >= out.len() {
            break;
        }
        out[idx] = b as u16;
        idx += 1;
    }
    out
}

struct SliceWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> SliceWriter<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl Write for SliceWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let src = s.as_bytes();
        let avail = self.buf.len().saturating_sub(self.len);
        let n = src.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&src[..n]);
        self.len += n;
        Ok(())
    }
}

/// Prüft, ob ein physischer MMIO-/Tabellenbereich im aktuellen Adressmodus (`32-Bit` vs. `64-Bit`)
/// gefahrlos direkt gelesen werden kann.
#[inline]
fn can_read_phys(phys: u64, len: u64) -> bool {
    if phys < 0x1000 || len == 0 {
        return false;
    }
    #[cfg(target_pointer_width = "32")]
    {
        phys.checked_add(len).is_some_and(|end| end <= 0xFFFF_F000)
    }
    #[cfg(target_pointer_width = "64")]
    {
        phys.checked_add(len).is_some_and(|end| end < (1u64 << 46))
    }
}

#[inline]
unsafe fn mmio_r32(phys: u64) -> u32 {
    unsafe { core::ptr::read_volatile(phys as usize as *const u32) }
}

#[inline]
unsafe fn mmio_r8(phys: u64) -> u8 {
    unsafe { core::ptr::read_volatile(phys as usize as *const u8) }
}

/// Prüft, ob die erste Zeile eines vorhandenen `<MODELL>-hardware.txt`-Headers
/// exakt zur aktuellen `expected_version` (`FERRUM_VERSION`) passt.
pub fn header_matches_version(prefix: &[u8], expected_version: &str) -> bool {
    let Ok(text) = core::str::from_utf8(prefix) else {
        return false;
    };
    let first_line = text.lines().next().unwrap_or("");
    let Some(rest) = first_line.strip_prefix("=== FerrumOS Hardware Inventory v") else {
        return false;
    };
    rest.strip_prefix(expected_version)
        .is_some_and(|after| after.starts_with(" ("))
}

/// Prüft per kurzem Read-Only-`Open`, ob `<model_prefix>-hardware.txt` bereits für
/// die aktuelle `FERRUM_VERSION` vorliegt (`[PERF-02]`).
///
/// # Safety
/// Darf nur vor `ExitBootServices()` mit gültigem `image_handle` und `st` aufgerufen werden.
pub unsafe fn check_existing_hw_inventory_version(
    image_handle: Handle,
    st: &SystemTable,
    model_prefix: &str,
) -> bool {
    let fname_utf16 = build_hw_filename_utf16(model_prefix);
    let mut header = [0u8; 128];
    let Some(n) = (unsafe {
        read_boot_file_prefix(
            image_handle,
            st.boot_services,
            fname_utf16.as_ptr(),
            &mut header,
        )
    }) else {
        return false;
    };
    header_matches_version(&header[..n], FERRUM_VERSION)
}

/// Erzeugt `<model_prefix>-hardware.txt` per Read-Only-Scan und schreibt sie auf das aktive Boot-Volume.
///
/// # Safety
/// Darf nur vor `ExitBootServices()` mit gültigem `image_handle` und `st` aufgerufen werden.
#[allow(clippy::too_many_arguments)]
pub unsafe fn write_hardware_inventory(
    image_handle: Handle,
    st: &SystemTable,
    model_prefix: &str,
    target: HardwareTarget,
    smbios: Option<&SmbiosInfo>,
    cpu: &CpuInfo,
    gop: Option<&GopFramebuffer>,
    tsc_hz: u64,
) -> BootLogStatus {
    let Some(buf_addr) = (unsafe { allocate_pages_any(st.boot_services, DUMP_BUF_PAGES) }) else {
        return BootLogStatus::Unavailable;
    };
    let slice =
        unsafe { core::slice::from_raw_parts_mut(buf_addr as usize as *mut u8, DUMP_BUF_BYTES) };
    let mut w = SliceWriter::new(slice);

    unsafe {
        format_system_header(&mut w, st, target, smbios, cpu, gop, tsc_hz);
        format_acpi_inventory(&mut w, st);
        format_pci_inventory(&mut w);
    }

    let fname_utf16 = build_hw_filename_utf16(model_prefix);
    let status = unsafe {
        write_boot_log(
            image_handle,
            st.boot_services,
            fname_utf16.as_ptr(),
            w.as_bytes(),
        )
    };
    unsafe { free_pages_any(st.boot_services, buf_addr, DUMP_BUF_PAGES) };
    status
}

unsafe fn format_system_header(
    w: &mut SliceWriter<'_>,
    st: &SystemTable,
    target: HardwareTarget,
    smbios: Option<&SmbiosInfo>,
    cpu: &CpuInfo,
    gop: Option<&GopFramebuffer>,
    tsc_hz: u64,
) {
    let loader_bits = if cfg!(target_pointer_width = "32") {
        "BOOTIA32.EFI (32-bit EFI)"
    } else {
        "BOOTX64.EFI (64-bit EFI)"
    };
    let _ = writeln!(
        w,
        "=== FerrumOS Hardware Inventory v{} ({}) ===",
        FERRUM_VERSION, loader_bits
    );
    if let Some(t) = unsafe { read_efi_time(st.runtime_services) } {
        let _ = writeln!(
            w,
            "Timestamp (EFI): {:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
    }
    let _ = writeln!(
        w,
        "Target:          {:?} | UEFI Rev: 0x{:08X} | FW Rev: 0x{:08X}",
        target, st.hdr.revision, st.firmware_revision
    );
    if let Some(sm) = smbios {
        let _ = writeln!(
            w,
            "SMBIOS {}.{}       Product='{}' | Board='{}' | Vendor='{}' | RAM={} MiB",
            sm.version_major,
            sm.version_minor,
            sm.product_name.as_str(),
            sm.board_product.as_str(),
            sm.manufacturer.as_str(),
            sm.total_ram_mib
        );
    } else {
        let _ = writeln!(w, "SMBIOS:          n/a");
    }

    let _ = writeln!(
        w,
        "CPU:             '{}' (Vendor='{}') | TSC={} MHz ({} Hz)",
        cpu.brand.as_str(),
        cpu.vendor.as_str(),
        tsc_hz / 1_000_000,
        tsc_hz
    );
    format_cpuid_features(w);

    if let Some(fb) = gop {
        let i = &fb.info;
        let _ = writeln!(
            w,
            "Framebuffer:     {}x{} (stride={} px, fmt={:?}) base=0x{:X} size=0x{:X} masks=R:{:08X}/G:{:08X}/B:{:08X}",
            i.width,
            i.height,
            i.stride,
            i.format,
            i.base,
            i.size,
            fb.red_mask,
            fb.green_mask,
            fb.blue_mask
        );
    } else {
        let _ = writeln!(w, "Framebuffer:     none");
    }
}

fn format_cpuid_features(w: &mut SliceWriter<'_>) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        use core::arch::x86::{__cpuid, __cpuid_count};
        #[cfg(target_arch = "x86_64")]
        use core::arch::x86_64::{__cpuid, __cpuid_count};

        let max_basic = __cpuid(0).eax;
        let l1 = __cpuid(1);
        let l7 = if max_basic >= 7 {
            __cpuid_count(7, 0)
        } else {
            __cpuid(0)
        };
        let has_l7 = max_basic >= 7;
        let _ = writeln!(
            w,
            "CPUID.01H:       eax=0x{:08X} ebx=0x{:08X} ecx=0x{:08X} edx=0x{:08X}",
            l1.eax, l1.ebx, l1.ecx, l1.edx
        );
        let _ = write!(w, "CPU ISA Flags:  ");
        let flags: [(&str, bool); 14] = [
            ("SSE2", (l1.edx & (1 << 26)) != 0),
            ("SSSE3", (l1.ecx & (1 << 9)) != 0),
            ("SSE4.1", (l1.ecx & (1 << 19)) != 0),
            ("SSE4.2", (l1.ecx & (1 << 20)) != 0),
            ("POPCNT", (l1.ecx & (1 << 23)) != 0),
            ("AES", (l1.ecx & (1 << 25)) != 0),
            ("XSAVE", (l1.ecx & (1 << 26)) != 0),
            ("OSXSAVE", (l1.ecx & (1 << 27)) != 0),
            ("AVX", (l1.ecx & (1 << 28)) != 0),
            ("F16C", (l1.ecx & (1 << 29)) != 0),
            ("RDRAND", (l1.ecx & (1 << 30)) != 0),
            ("FMA", (l1.ecx & (1 << 12)) != 0),
            ("AVX2", has_l7 && (l7.ebx & (1 << 5)) != 0),
            ("BMI2", has_l7 && (l7.ebx & (1 << 8)) != 0),
        ];
        for (name, on) in flags {
            if on {
                let _ = write!(w, " {}", name);
            }
        }
        let _ = writeln!(w);
    }
}

unsafe fn format_acpi_inventory(w: &mut SliceWriter<'_>, st: &SystemTable) {
    let _ = writeln!(w, "\n--- ACPI & IOMMU (VT-d / DMAR / MCFG) ---");
    let rsdp = unsafe { find_acpi_rsdp(st) };
    if !can_read_phys(rsdp, 20) {
        let _ = writeln!(w, "RSDP: not found (0x{:X})", rsdp);
        return;
    }
    let hdr = unsafe { core::slice::from_raw_parts(rsdp as usize as *const u8, 36) };
    if &hdr[0..8] != b"RSD PTR " {
        let _ = writeln!(w, "RSDP @ 0x{:X}: invalid signature", rsdp);
        return;
    }
    let rev = hdr[15];
    let rsdt_addr = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as u64;
    let xsdt_addr = if rev >= 2 {
        u64::from_le_bytes([
            hdr[24], hdr[25], hdr[26], hdr[27], hdr[28], hdr[29], hdr[30], hdr[31],
        ])
    } else {
        0
    };
    let (root_addr, is_xsdt) = if rev >= 2 && can_read_phys(xsdt_addr, 36) {
        (xsdt_addr, true)
    } else {
        (rsdt_addr, false)
    };
    let _ = writeln!(
        w,
        "RSDP @ 0x{:X}: rev={} root={} @ 0x{:X}",
        rsdp,
        rev,
        if is_xsdt { "XSDT" } else { "RSDT" },
        root_addr
    );
    if !can_read_phys(root_addr, 36) {
        return;
    }
    let root_hdr = unsafe { core::slice::from_raw_parts(root_addr as usize as *const u8, 36) };
    let root_len =
        u32::from_le_bytes([root_hdr[4], root_hdr[5], root_hdr[6], root_hdr[7]]) as usize;
    if !(36..=16384).contains(&root_len) || !can_read_phys(root_addr, root_len as u64) {
        return;
    }
    let entry_size = if is_xsdt { 8usize } else { 4usize };
    let count = ((root_len - 36) / entry_size).min(64);
    let entries_bytes = unsafe {
        core::slice::from_raw_parts((root_addr as usize + 36) as *const u8, count * entry_size)
    };

    let mut saw_dmar = false;
    for i in 0..count {
        let off = i * entry_size;
        let taddr = if is_xsdt {
            u64::from_le_bytes([
                entries_bytes[off],
                entries_bytes[off + 1],
                entries_bytes[off + 2],
                entries_bytes[off + 3],
                entries_bytes[off + 4],
                entries_bytes[off + 5],
                entries_bytes[off + 6],
                entries_bytes[off + 7],
            ])
        } else {
            u32::from_le_bytes([
                entries_bytes[off],
                entries_bytes[off + 1],
                entries_bytes[off + 2],
                entries_bytes[off + 3],
            ]) as u64
        };
        if !can_read_phys(taddr, 36) {
            continue;
        }
        let th = unsafe { core::slice::from_raw_parts(taddr as usize as *const u8, 36) };
        let sig = [
            sanitize_ascii(th[0]),
            sanitize_ascii(th[1]),
            sanitize_ascii(th[2]),
            sanitize_ascii(th[3]),
        ];
        let sig_str = unsafe { core::str::from_utf8_unchecked(&sig) };
        let tlen = u32::from_le_bytes([th[4], th[5], th[6], th[7]]);
        let trev = th[8];
        let mut oem = [b' '; 6];
        for (k, dst) in oem.iter_mut().enumerate() {
            *dst = sanitize_ascii(th[10 + k]);
        }
        let oem_str = unsafe { core::str::from_utf8_unchecked(&oem) };
        let _ = writeln!(
            w,
            "  [{:02}] {} @ 0x{:08X} len={:5} rev={:2} oem='{}'",
            i, sig_str, taddr, tlen, trev, oem_str
        );

        if &sig == b"MCFG" && tlen >= 60 && can_read_phys(taddr, tlen as u64) {
            let tb =
                unsafe { core::slice::from_raw_parts(taddr as usize as *const u8, tlen as usize) };
            let mut pos = 44usize;
            while pos + 16 <= tb.len() {
                let base = u64::from_le_bytes([
                    tb[pos],
                    tb[pos + 1],
                    tb[pos + 2],
                    tb[pos + 3],
                    tb[pos + 4],
                    tb[pos + 5],
                    tb[pos + 6],
                    tb[pos + 7],
                ]);
                let seg = u16::from_le_bytes([tb[pos + 8], tb[pos + 9]]);
                let sb = tb[pos + 10];
                let eb = tb[pos + 11];
                let _ = writeln!(
                    w,
                    "       MCFG ECAM: seg={} bus=0x{:02X}..0x{:02X} base=0x{:X}",
                    seg, sb, eb, base
                );
                pos += 16;
            }
        } else if &sig == b"DMAR" && tlen >= 48 && can_read_phys(taddr, tlen as u64) {
            saw_dmar = true;
            unsafe { dump_dmar_details(w, taddr, tlen as usize) };
        }
    }
    if !saw_dmar {
        let _ = writeln!(w, "  DMAR (Intel VT-d): not present in ACPI tables");
    }
}

unsafe fn dump_dmar_details(w: &mut SliceWriter<'_>, taddr: u64, tlen: usize) {
    let tb = unsafe { core::slice::from_raw_parts(taddr as usize as *const u8, tlen.min(4096)) };
    let haw = tb[36].wrapping_add(1);
    let flags = tb[37];
    let _ = writeln!(
        w,
        "       DMAR: host_addr_width={}b flags=0x{:02X} (INTR_REMAP={} X2APIC_OPT_OUT={} PLATFORM_OPT_IN={})",
        haw,
        flags,
        flags & 1,
        (flags >> 1) & 1,
        (flags >> 2) & 1
    );
    let mut pos = 48usize;
    while pos + 4 <= tb.len() {
        let stype = u16::from_le_bytes([tb[pos], tb[pos + 1]]);
        let slen = u16::from_le_bytes([tb[pos + 2], tb[pos + 3]]) as usize;
        if slen < 4 || pos + slen > tb.len() {
            break;
        }
        if stype == 0 && slen >= 16 {
            // DRHD (DMA Remapping Hardware Unit Definition)
            let dflags = tb[pos + 4];
            let seg = u16::from_le_bytes([tb[pos + 6], tb[pos + 7]]);
            let reg_base = u64::from_le_bytes([
                tb[pos + 8],
                tb[pos + 9],
                tb[pos + 10],
                tb[pos + 11],
                tb[pos + 12],
                tb[pos + 13],
                tb[pos + 14],
                tb[pos + 15],
            ]);
            if can_read_phys(reg_base, 0x40) {
                let ver = unsafe { mmio_r32(reg_base) };
                let gsts = unsafe { mmio_r32(reg_base + 0x1C) };
                let tes = (gsts >> 31) & 1;
                let ires = (gsts >> 25) & 1;
                let _ = writeln!(
                    w,
                    "       DRHD: seg={} include_all={} reg=0x{:X} ver=0x{:X} GSTS=0x{:08X} (VT-d_DMA_TRANSLATION_ACTIVE={} INTR_REMAP_ACTIVE={})",
                    seg,
                    dflags & 1,
                    reg_base,
                    ver,
                    gsts,
                    tes,
                    ires
                );
            } else {
                let _ = writeln!(
                    w,
                    "       DRHD: seg={} include_all={} reg=0x{:X}",
                    seg,
                    dflags & 1,
                    reg_base
                );
            }
        } else if stype == 1 && slen >= 24 {
            // RMRR (Reserved Memory Region Reporting — z. B. BIOS USB DMA)
            let seg = u16::from_le_bytes([tb[pos + 6], tb[pos + 7]]);
            let base = u64::from_le_bytes([
                tb[pos + 8],
                tb[pos + 9],
                tb[pos + 10],
                tb[pos + 11],
                tb[pos + 12],
                tb[pos + 13],
                tb[pos + 14],
                tb[pos + 15],
            ]);
            let limit = u64::from_le_bytes([
                tb[pos + 16],
                tb[pos + 17],
                tb[pos + 18],
                tb[pos + 19],
                tb[pos + 20],
                tb[pos + 21],
                tb[pos + 22],
                tb[pos + 23],
            ]);
            let _ = writeln!(
                w,
                "       RMRR: seg={} range=[0x{:X}..0x{:X}]",
                seg, base, limit
            );
        }
        pos += slen;
    }
}

unsafe fn format_pci_inventory(w: &mut SliceWriter<'_>) {
    let _ = writeln!(
        w,
        "\n--- PCI / PCIe Read-Only Device & Controller Inventory ---"
    );
    let pci = X86PortPciBus;
    let mut scan_bus = [false; 256];
    let mut scanned = [false; 256];
    // Bus 0..=8 immer prüfen, weitere Busse dynamisch über PCI-to-PCI-Bridges folgen.
    scan_bus[..=8].fill(true);

    let mut total_funcs = 0u32;
    while let Some(bus_idx) = (0..256).find(|&b| scan_bus[b] && !scanned[b]) {
        scanned[bus_idx] = true;
        let bus = bus_idx as u8;

        for dev in 0u8..32 {
            let id0 = pci.read_u32(bus, dev, 0, 0x00);
            let vid0 = (id0 & 0xFFFF) as u16;
            if vid0 == 0xFFFF || vid0 == 0x0000 {
                continue;
            }
            let hdr0 = pci_read_u8(&pci, bus, dev, 0, 0x0E);
            let max_func = if (hdr0 & 0x80) != 0 { 8u8 } else { 1u8 };

            for func in 0..max_func {
                let id = pci.read_u32(bus, dev, func, 0x00);
                let vid = (id & 0xFFFF) as u16;
                let did = (id >> 16) as u16;
                if vid == 0xFFFF || vid == 0x0000 {
                    continue;
                }
                total_funcs += 1;

                let cmd = pci_read_u16(&pci, bus, dev, func, 0x04);
                let sts = pci_read_u16(&pci, bus, dev, func, 0x06);
                let class_reg = pci.read_u32(bus, dev, func, 0x08);
                let rev = (class_reg & 0xFF) as u8;
                let prog_if = ((class_reg >> 8) & 0xFF) as u8;
                let subclass = ((class_reg >> 16) & 0xFF) as u8;
                let class = ((class_reg >> 24) & 0xFF) as u8;
                let hdr = pci_read_u8(&pci, bus, dev, func, 0x0E);
                let hdr_kind = hdr & 0x7F;
                let irq_line = pci_read_u8(&pci, bus, dev, func, 0x3C);
                let irq_pin = pci_read_u8(&pci, bus, dev, func, 0x3D);
                let (svid, sdid) = if hdr_kind == 0x00 {
                    let s = pci.read_u32(bus, dev, func, 0x2C);
                    ((s & 0xFFFF) as u16, (s >> 16) as u16)
                } else {
                    (0, 0)
                };

                let cname = class_short_name(class, subclass, prog_if);
                let vname = vendor_short_name(vid);
                let dname = lookup_device_name(vid, did).unwrap_or("");
                let _ = writeln!(
                    w,
                    "[{:02X}:{:02X}.{}] {:04X}:{:04X} {:02X}:{:02X}:{:02X} ({}) rev={:02X} hdr={:02X} cmd=0x{:04X} sts=0x{:04X} sub={:04X}:{:04X} pin={} line={} | {} {}",
                    bus, dev, func, vid, did, class, subclass, prog_if, cname, rev, hdr, cmd, sts, svid, sdid, irq_pin, irq_line, vname, dname
                );

                // Read-Only BARs ausgeben (ohne 0xFFFF_FFFF-Schreibzugriffe!).
                let max_bars = if hdr_kind == 0x00 {
                    6usize
                } else if hdr_kind == 0x01 {
                    2usize
                } else {
                    0usize
                };
                let mut bars_phys = [0u64; 6];
                let mut bi = 0usize;
                let mut any_bar = false;
                while bi < max_bars {
                    let off = 0x10u8 + (bi as u8) * 4;
                    let raw = pci.read_u32(bus, dev, func, off);
                    if raw != 0 {
                        if (raw & 1) != 0 {
                            let iobase = (raw & !0x3) as u64;
                            bars_phys[bi] = iobase;
                            if !any_bar {
                                let _ = write!(w, "    BARs:");
                                any_bar = true;
                            }
                            let _ = write!(w, " BAR{}=IO:0x{:X}", bi, iobase);
                        } else {
                            let mem_type = (raw >> 1) & 0x3;
                            let pref = (raw & 0x8) != 0;
                            let mut addr = (raw & !0xF) as u64;
                            if mem_type == 0x2 && bi + 1 < max_bars {
                                let hi = pci.read_u32(bus, dev, func, off + 4) as u64;
                                addr |= hi << 32;
                                bars_phys[bi] = addr;
                                if addr != 0 {
                                    if !any_bar {
                                        let _ = write!(w, "    BARs:");
                                        any_bar = true;
                                    }
                                    let _ = write!(
                                        w,
                                        " BAR{}/{}={}64:0x{:X}",
                                        bi,
                                        bi + 1,
                                        if pref { "Pref" } else { "Mem" },
                                        addr
                                    );
                                }
                                bi += 2;
                                continue;
                            }
                            bars_phys[bi] = addr;
                            if addr != 0 {
                                if !any_bar {
                                    let _ = write!(w, "    BARs:");
                                    any_bar = true;
                                }
                                let _ = write!(
                                    w,
                                    " BAR{}={}32:0x{:X}",
                                    bi,
                                    if pref { "Pref" } else { "Mem" },
                                    addr
                                );
                            }
                        }
                    }
                    bi += 1;
                }
                if any_bar {
                    let _ = writeln!(w);
                }

                // PCI-to-PCI-Bridge-Busse vormerken.
                if hdr_kind == 0x01 {
                    let breg = pci.read_u32(bus, dev, func, 0x18);
                    let pri = (breg & 0xFF) as u8;
                    let sec = ((breg >> 8) & 0xFF) as u8;
                    let sub = ((breg >> 16) & 0xFF) as u8;
                    let _ = writeln!(
                        w,
                        "    Bridge: primary=0x{:02X} secondary=0x{:02X}..subordinate=0x{:02X}",
                        pri, sec, sub
                    );
                    if sec > 0 && sub >= sec {
                        scan_bus[(sec as usize)..=(sub as usize)].fill(true);
                    }
                }

                // PCI-Capability-Kette (Read-Only).
                if (sts & (1 << 4)) != 0 {
                    format_pci_caps(w, &pci, bus, dev, func);
                }

                // Modulspezifische Read-Only-Register-Snapshots (USB / Storage).
                if (cmd & 0x02) != 0 {
                    unsafe {
                        dump_controller_mmio(
                            w, &pci, bus, dev, func, vid, class, subclass, prog_if, &bars_phys,
                        );
                    }
                }
            }
        }
    }
    let _ = writeln!(w, "Total PCI functions discovered: {}", total_funcs);
}

fn format_pci_caps(w: &mut SliceWriter<'_>, pci: &X86PortPciBus, bus: u8, dev: u8, func: u8) {
    let mut ptr = pci_read_u8(pci, bus, dev, func, 0x34) & 0xFC;
    if ptr < 0x40 {
        return;
    }
    let _ = write!(w, "    Caps:");
    for _ in 0..32 {
        if !(0x40..=0xFC).contains(&ptr) {
            break;
        }
        let cid = pci_read_u8(pci, bus, dev, func, ptr);
        let next = pci_read_u8(pci, bus, dev, func, ptr.wrapping_add(1)) & 0xFC;
        match cid {
            0x01 => {
                let pmcsr = pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(4));
                let _ = write!(w, " PM@{:02X}(pmcsr=0x{:04X},D{})", ptr, pmcsr, pmcsr & 3);
            }
            0x05 => {
                let ctrl = pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(2));
                let _ = write!(w, " MSI@{:02X}(ctrl=0x{:04X})", ptr, ctrl);
            }
            0x10 => {
                let lsts = pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(0x12));
                let _ = write!(w, " PCIe@{:02X}(lnksts=0x{:04X})", ptr, lsts);
            }
            0x11 => {
                let ctrl = pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(2));
                let _ = write!(
                    w,
                    " MSIX@{:02X}(ctrl=0x{:04X},n={})",
                    ptr,
                    ctrl,
                    (ctrl & 0x07FF) + 1
                );
            }
            _ => {
                let _ = write!(w, " Cap{:02X}@{:02X}", cid, ptr);
            }
        }
        if next == 0 || next == ptr {
            break;
        }
        ptr = next;
    }
    let _ = writeln!(w);
}

#[allow(clippy::too_many_arguments)]
unsafe fn dump_controller_mmio(
    w: &mut SliceWriter<'_>,
    pci: &X86PortPciBus,
    bus: u8,
    dev: u8,
    func: u8,
    vid: u16,
    class: u8,
    subclass: u8,
    prog_if: u8,
    bars: &[u64; 6],
) {
    let bar0 = bars[0];
    match (class, subclass, prog_if) {
        // USB 2.0 EHCI
        (0x0C, 0x03, 0x20) if can_read_phys(bar0, 0x100) => {
            let caplen = unsafe { mmio_r8(bar0) } as u64;
            let hciver = (unsafe { mmio_r32(bar0) } >> 16) as u16;
            let hcs = unsafe { mmio_r32(bar0 + 0x04) };
            let hcc = unsafe { mmio_r32(bar0 + 0x08) };
            let n_ports = (hcs & 0x0F) as u8;
            let ppc = (hcs >> 4) & 1;
            let n_cc = (hcs >> 12) & 0x0F;
            let ac64 = hcc & 1;
            let eecp = ((hcc >> 8) & 0xFF) as u8;
            let fladj = pci_read_u8(pci, bus, dev, func, 0x61);
            let (legsup, legctl) = if (0x40..=0xF8).contains(&eecp) {
                (
                    pci.read_u32(bus, dev, func, eecp & 0xFC),
                    pci.read_u32(bus, dev, func, (eecp & 0xFC) + 4),
                )
            } else {
                (0, 0)
            };
            let op = bar0 + caplen;
            let usbcmd = unsafe { mmio_r32(op) };
            let usbsts = unsafe { mmio_r32(op + 0x04) };
            let usbintr = unsafe { mmio_r32(op + 0x08) };
            let frindex = unsafe { mmio_r32(op + 0x0C) };
            let dsseg = unsafe { mmio_r32(op + 0x10) };
            let cfgflg = unsafe { mmio_r32(op + 0x40) };
            let _ = writeln!(
                w,
                "    EHCI: caplen=0x{:02X} ver=0x{:04X} HCS=0x{:08X}(ports={} ppc={} n_cc={}) HCC=0x{:08X}(AC64={} EECP=0x{:02X}) FLADJ=0x{:02X}",
                caplen, hciver, hcs, n_ports, ppc, n_cc, hcc, ac64, eecp, fladj
            );
            let _ = writeln!(
                w,
                "          LEGSUP=0x{:08X} LEGCTLSTS=0x{:08X} CMD=0x{:08X} STS=0x{:08X} INTR=0x{:04X} FR=0x{:04X} SEG=0x{:X} CF={}",
                legsup, legctl, usbcmd, usbsts, usbintr, frindex, dsseg, cfgflg & 1
            );
            let _ = write!(w, "          PORTSC:");
            for p in 0..n_ports.min(15) {
                let ps = unsafe { mmio_r32(op + 0x44 + (p as u64) * 4) };
                let _ = write!(w, " P{}=0x{:08X}", p + 1, ps);
            }
            let _ = writeln!(w);
        }
        // USB 3.x xHCI
        (0x0C, 0x03, 0x30) if can_read_phys(bar0, 0x800) => {
            let caplen = unsafe { mmio_r8(bar0) } as u64;
            let hciver = (unsafe { mmio_r32(bar0) } >> 16) as u16;
            let hcs1 = unsafe { mmio_r32(bar0 + 0x04) };
            let hcs2 = unsafe { mmio_r32(bar0 + 0x08) };
            let hcc1 = unsafe { mmio_r32(bar0 + 0x10) };
            let max_slots = hcs1 & 0xFF;
            let max_ports = ((hcs1 >> 24) & 0xFF) as u8;
            let op = bar0 + caplen;
            let usbcmd = unsafe { mmio_r32(op) };
            let usbsts = unsafe { mmio_r32(op + 0x04) };
            let cfg = unsafe { mmio_r32(op + 0x38) };
            let _ = writeln!(
                w,
                "    xHCI: caplen=0x{:02X} ver=0x{:04X} HCS1=0x{:08X}(slots={} ports={}) HCS2=0x{:08X} HCC1=0x{:08X}(AC64={} CSZ={})",
                caplen, hciver, hcs1, max_slots, max_ports, hcs2, hcc1, hcc1 & 1, (hcc1 >> 2) & 1
            );
            let _ = writeln!(
                w,
                "          CMD=0x{:08X} STS=0x{:08X} CONFIG=0x{:08X}",
                usbcmd, usbsts, cfg
            );
            if vid == 0x8086 {
                let pssen = pci.read_u32(bus, dev, func, 0xD0);
                let pssrm = pci.read_u32(bus, dev, func, 0xD4);
                let usb2pr = pci.read_u32(bus, dev, func, 0xD8);
                let usb2prm = pci.read_u32(bus, dev, func, 0xDC);
                let _ = writeln!(
                    w,
                    "          Intel_Mux: USB3_PSSEN=0x{:08X}/M=0x{:08X} XUSB2PR=0x{:08X}/M=0x{:08X}",
                    pssen, pssrm, usb2pr, usb2prm
                );
            }
            let _ = write!(w, "          PORTSC:");
            for p in 0..max_ports.min(24) {
                let paddr = op + 0x400 + (p as u64) * 0x10;
                if can_read_phys(paddr, 4) {
                    let ps = unsafe { mmio_r32(paddr) };
                    if (ps & 1) != 0 || p < 8 {
                        let _ = write!(w, " P{}=0x{:08X}", p + 1, ps);
                    }
                }
            }
            let _ = writeln!(w);
        }
        // USB 1.1 OHCI
        (0x0C, 0x03, 0x10) if can_read_phys(bar0, 0x100) => {
            let rev = unsafe { mmio_r32(bar0) };
            let ctl = unsafe { mmio_r32(bar0 + 0x04) };
            let csts = unsafe { mmio_r32(bar0 + 0x08) };
            let rha = unsafe { mmio_r32(bar0 + 0x48) };
            let n_ports = (rha & 0xFF) as u8;
            let _ = writeln!(
                w,
                "    OHCI: rev=0x{:X} HcControl=0x{:08X} HcCmdSts=0x{:08X} RhDescA=0x{:08X}(ports={})",
                rev, ctl, csts, rha, n_ports
            );
            let _ = write!(w, "          PortSts:");
            for p in 0..n_ports.min(15) {
                let ps = unsafe { mmio_r32(bar0 + 0x54 + (p as u64) * 4) };
                let _ = write!(w, " P{}=0x{:08X}", p + 1, ps);
            }
            let _ = writeln!(w);
        }
        // SATA AHCI (ABAR = BAR5)
        (0x01, 0x06, 0x01) if can_read_phys(bars[5], 0x40) => {
            let abar = bars[5];
            let cap = unsafe { mmio_r32(abar) };
            let ghc = unsafe { mmio_r32(abar + 0x04) };
            let pi = unsafe { mmio_r32(abar + 0x0C) };
            let vs = unsafe { mmio_r32(abar + 0x10) };
            let _ = writeln!(
                w,
                "    AHCI: ABAR=0x{:X} CAP=0x{:08X} GHC=0x{:08X} PI=0x{:08X} VS=0x{:08X}",
                abar, cap, ghc, pi, vs
            );
        }
        // NVMe (BAR0)
        (0x01, 0x08, 0x02) if can_read_phys(bar0, 0x40) => {
            let cap_lo = unsafe { mmio_r32(bar0) };
            let cap_hi = unsafe { mmio_r32(bar0 + 0x04) };
            let vs = unsafe { mmio_r32(bar0 + 0x08) };
            let cc = unsafe { mmio_r32(bar0 + 0x14) };
            let csts = unsafe { mmio_r32(bar0 + 0x1C) };
            let _ = writeln!(
                w,
                "    NVMe: CAP=0x{:08X}_{:08X} VS=0x{:08X} CC=0x{:08X} CSTS=0x{:08X}",
                cap_hi, cap_lo, vs, cc, csts
            );
        }
        _ => {}
    }
}

#[inline]
const fn sanitize_ascii(b: u8) -> u8 {
    if matches!(b, 0x20..=0x7E) {
        b
    } else {
        b'.'
    }
}
