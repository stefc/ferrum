//! Strikter Read-Only-Hardware-Inventar-Dump (`<MODELL>-hardware.yaml`) vor `ExitBootServices()`.
//!
//! Schreibt im `Esc`-Konsolenmodus (bzw. explizit per `F2` / `RefreshHwDump`) auf jedem gebooteten
//! System (QEMU sowie echte MacBooks `A1181`..`A1502`) eine vollständige, maschinen- und
//! menschenlesbare YAML-Bestandsaufnahme (`schema: ferrumos-hardware-v1`) auf das FAT32-Boot-Volume:
//! - SMBIOS-, Firmware-, CPU-ISA- (`CPUID`), Speicher- und GOP-Framebuffer-Eckdaten
//! - ACPI-Tabellenverzeichnis (`XSDT`/`RSDT`) inkl. `MCFG`-ECAM-Fenstern und Intel-VT-d-`DMAR`
//!   (inkl. Live-Abfrage von `DRHD.GSTS.TES`, ob DMA-Remapping aktiv eingeschaltet ist!)
//! - Vollständiger Read-Only-PCI/PCIe-Scan über Bus `0` und alle gefundenen Bridge-Busse
//!   (ohne `0xFFFF_FFFF`-BAR-Sizing-Writes!), inkl. Capability-Ketten (`PM`, `MSI`, `MSI-X`, `PCIe`)
//! - Tiefe Read-Only-Controller-Snapshots (`controllers.*`) für `EHCI` (`AC64`, `EECP`, `USBLEGSUP`,
//!   `PORTSC`), `xHCI` (inkl. Panther-Point-Routing `0xD0..0xDC`), `OHCI`, `SATA AHCI` und `NVMe`.

use core::fmt::{self, Write};

use ferrum_common::HardwareTarget;
#[cfg(target_os = "uefi")]
use ferrum_common::{PciConfigBus, FERRUM_VERSION};
#[cfg(target_os = "uefi")]
use ferrum_hal::bus::pci::{pci_read_u16, pci_read_u8, X86PortPciBus};
#[cfg(target_os = "uefi")]
use ferrum_hal::bus::pci_ids::{class_short_name, lookup_device_name, vendor_short_name};

#[cfg(target_os = "uefi")]
use crate::sysinfo::{CpuInfo, SmbiosInfo};
#[cfg(target_os = "uefi")]
use crate::uefi::{
    allocate_pages_any, find_acpi_rsdp, free_pages_any, read_boot_file_prefix, read_efi_time,
    write_boot_log, BootLogStatus, GopFramebuffer, Handle, SystemTable,
};

/// Schema-Bezeichner im YAML-Header von `<MODELL>-hardware.yaml`.
pub const HW_YAML_SCHEMA: &str = "ferrumos-hardware-v1";

/// Temporäre Puffergröße für `<MODELL>-hardware.yaml` (`16 × 4 KiB = 64 KiB` in `EfiLoaderData`).
#[cfg(target_os = "uefi")]
const DUMP_BUF_PAGES: usize = 16;
#[cfg(target_os = "uefi")]
const DUMP_BUF_BYTES: usize = DUMP_BUF_PAGES * 4096;

/// Dateinamenssuffix für den Hardware-YAML-Dump.
const HW_FILE_SUFFIX: &[u8] = b"-hardware.yaml";

/// Baut den nullterminierten UTF-16LE-Dateinamen `"<prefix>-hardware.yaml\0"` im Root der FAT32-ESP.
pub fn build_hw_filename_utf16(prefix: &str) -> [u16; 32] {
    let mut out = [0u16; 32];
    let mut idx = 0usize;
    let safe_prefix = if prefix.is_empty() { "HOST" } else { prefix };
    let max_prefix = out.len() - HW_FILE_SUFFIX.len() - 1;
    for &b in safe_prefix.as_bytes() {
        if idx >= max_prefix {
            break;
        }
        out[idx] = b as u16;
        idx += 1;
    }
    for &b in HW_FILE_SUFFIX {
        if idx + 1 >= out.len() {
            break;
        }
        out[idx] = b as u16;
        idx += 1;
    }
    out
}

/// Fester Byte-Slice-Writer ohne Heap-Allokation für `no_std`-Formatierung.
pub struct SliceWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> SliceWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl Write for SliceWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let src = s.as_bytes();
        let avail = self.buf.len().saturating_sub(self.len);
        let mut n = src.len().min(avail);
        if n < src.len() {
            while n > 0 && !s.is_char_boundary(n) {
                n -= 1;
            }
        }
        self.buf[self.len..self.len + n].copy_from_slice(&src[..n]);
        self.len += n;
        Ok(())
    }
}

/// Schreibt einen String sicher doppelt gequotet und YAML-escaped (`"..."`).
pub fn write_yaml_quoted_str(w: &mut SliceWriter<'_>, s: &str) {
    let _ = w.write_char('"');
    for ch in s.chars() {
        match ch {
            '"' => {
                let _ = w.write_str("\\\"");
            }
            '\\' => {
                let _ = w.write_str("\\\\");
            }
            '\n' => {
                let _ = w.write_str("\\n");
            }
            '\r' => {
                let _ = w.write_str("\\r");
            }
            '\t' => {
                let _ = w.write_str("\\t");
            }
            c if c.is_control() => {
                let _ = write!(w, "\\u{:04X}", c as u32);
            }
            c => {
                let _ = w.write_char(c);
            }
        }
    }
    let _ = w.write_char('"');
}

fn parse_yaml_scalar_line<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(key)?.strip_prefix(':')?.trim();
    if let Some(inner) = rest.strip_prefix('"') {
        inner.strip_suffix('"')
    } else if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

/// Prüft, ob der YAML-Header (`schema: ferrumos-hardware-v1` + `version: ...`) eines vorhandenen
/// `<MODELL>-hardware.yaml` exakt zur aktuellen `expected_version` (`FERRUM_VERSION`) passt.
pub fn header_matches_version(prefix: &[u8], expected_version: &str) -> bool {
    if expected_version.is_empty() {
        return false;
    }
    let mut lines = prefix.split(|&b| b == b'\n');
    let Some(raw_l1) = lines.next() else {
        return false;
    };
    let Some(raw_l2) = lines.next() else {
        return false;
    };
    let Ok(l1) = core::str::from_utf8(raw_l1.strip_suffix(b"\r").unwrap_or(raw_l1)) else {
        return false;
    };
    let Ok(l2) = core::str::from_utf8(raw_l2.strip_suffix(b"\r").unwrap_or(raw_l2)) else {
        return false;
    };
    let Some(schema) = parse_yaml_scalar_line(l1.trim(), "schema") else {
        return false;
    };
    if schema != HW_YAML_SCHEMA {
        return false;
    }
    let Some(ver) = parse_yaml_scalar_line(l2.trim(), "version") else {
        return false;
    };
    ver == expected_version
}

/// Strukturierte Sicht auf den EFI-Zeitstempel für YAML-Formatierung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EfiTimeView {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Strukturierte Sicht auf SMBIOS-Eckdaten für YAML-Formatierung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmbiosView<'a> {
    pub version_major: u8,
    pub version_minor: u8,
    pub manufacturer: &'a str,
    pub product_name: &'a str,
    pub board_product: &'a str,
    pub total_ram_mib: u64,
}

/// Strukturierte Sicht auf `CPUID`-Eckdaten und ISA-Flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuidFeaturesView {
    pub eax: u32,
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
    pub max_basic: u32,
    pub l7_ebx: u32,
}

/// Strukturierte Sicht auf den GOP-/UGA-Framebuffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramebufferView {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: &'static str,
    pub base: u64,
    pub size: u64,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
}

/// Liest `CPUID.01H` und `CPUID.07H` für die YAML-Inventar-Ausgabe.
pub fn read_cpuid_features() -> Option<CpuidFeaturesView> {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        use core::arch::x86::{__cpuid, __cpuid_count};
        #[cfg(target_arch = "x86_64")]
        use core::arch::x86_64::{__cpuid, __cpuid_count};

        let max_basic = __cpuid(0).eax;
        let l1 = __cpuid(1);
        let l7_ebx = if max_basic >= 7 {
            __cpuid_count(7, 0).ebx
        } else {
            0
        };
        Some(CpuidFeaturesView {
            eax: l1.eax,
            ebx: l1.ebx,
            ecx: l1.ecx,
            edx: l1.edx,
            max_basic,
            l7_ebx,
        })
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        None
    }
}

/// Schreibt den YAML-Systemheader (`schema`, `version`, `smbios`, `cpu`, `framebuffer`).
#[allow(clippy::too_many_arguments)]
pub fn write_system_header_yaml(
    w: &mut SliceWriter<'_>,
    version: &str,
    loader_bits: &str,
    efi_time: Option<EfiTimeView>,
    target: HardwareTarget,
    uefi_revision: u32,
    firmware_revision: u32,
    smbios: Option<SmbiosView<'_>>,
    cpu_vendor: &str,
    cpu_brand: &str,
    tsc_hz: u64,
    cpuid: Option<CpuidFeaturesView>,
    gop: Option<FramebufferView>,
) {
    let _ = writeln!(w, "schema: {}", HW_YAML_SCHEMA);
    let _ = write!(w, "version: ");
    write_yaml_quoted_str(w, version);
    let _ = writeln!(w);
    let _ = write!(w, "loader: ");
    write_yaml_quoted_str(w, loader_bits);
    let _ = writeln!(w);
    if let Some(t) = efi_time {
        let _ = writeln!(
            w,
            "timestamp_efi: \"{:04}-{:02}-{:02} {:02}:{:02}:{:02}\"",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
    } else {
        let _ = writeln!(w, "timestamp_efi: null");
    }
    let _ = writeln!(w, "target: \"{:?}\"", target);
    let _ = writeln!(w, "uefi_revision: \"0x{:08X}\"", uefi_revision);
    let _ = writeln!(w, "firmware_revision: \"0x{:08X}\"", firmware_revision);

    if let Some(sm) = smbios {
        let _ = writeln!(w, "smbios:");
        let _ = writeln!(
            w,
            "  version: \"{}.{}\"",
            sm.version_major, sm.version_minor
        );
        let _ = write!(w, "  manufacturer: ");
        write_yaml_quoted_str(w, sm.manufacturer);
        let _ = writeln!(w);
        let _ = write!(w, "  product_name: ");
        write_yaml_quoted_str(w, sm.product_name);
        let _ = writeln!(w);
        let _ = write!(w, "  board_product: ");
        write_yaml_quoted_str(w, sm.board_product);
        let _ = writeln!(w);
        let _ = writeln!(w, "  total_ram_mib: {}", sm.total_ram_mib);
    } else {
        let _ = writeln!(w, "smbios: null");
    }

    let _ = writeln!(w, "cpu:");
    let _ = write!(w, "  vendor: ");
    write_yaml_quoted_str(w, cpu_vendor);
    let _ = writeln!(w);
    let _ = write!(w, "  brand: ");
    write_yaml_quoted_str(w, cpu_brand);
    let _ = writeln!(w);
    let _ = writeln!(w, "  tsc_mhz: {}", tsc_hz / 1_000_000);
    let _ = writeln!(w, "  tsc_hz: {}", tsc_hz);
    write_cpuid_features_yaml(w, cpuid);

    if let Some(fb) = gop {
        let _ = writeln!(w, "framebuffer:");
        let _ = writeln!(w, "  width: {}", fb.width);
        let _ = writeln!(w, "  height: {}", fb.height);
        let _ = writeln!(w, "  stride: {}", fb.stride);
        let _ = write!(w, "  format: ");
        write_yaml_quoted_str(w, fb.format);
        let _ = writeln!(w);
        let _ = writeln!(w, "  base: \"0x{:X}\"", fb.base);
        let _ = writeln!(w, "  size: \"0x{:X}\"", fb.size);
        let _ = writeln!(w, "  masks:");
        let _ = writeln!(w, "    red: \"0x{:08X}\"", fb.red_mask);
        let _ = writeln!(w, "    green: \"0x{:08X}\"", fb.green_mask);
        let _ = writeln!(w, "    blue: \"0x{:08X}\"", fb.blue_mask);
    } else {
        let _ = writeln!(w, "framebuffer: null");
    }
}

/// Schreibt `cpu.cpuid_01h` und `cpu.isa_flags` im YAML-Format.
pub fn write_cpuid_features_yaml(w: &mut SliceWriter<'_>, cpuid: Option<CpuidFeaturesView>) {
    let Some(c) = cpuid else {
        let _ = writeln!(w, "  cpuid_01h: null");
        let _ = writeln!(w, "  isa_flags: []");
        return;
    };
    let _ = writeln!(w, "  cpuid_01h:");
    let _ = writeln!(w, "    eax: \"0x{:08X}\"", c.eax);
    let _ = writeln!(w, "    ebx: \"0x{:08X}\"", c.ebx);
    let _ = writeln!(w, "    ecx: \"0x{:08X}\"", c.ecx);
    let _ = writeln!(w, "    edx: \"0x{:08X}\"", c.edx);

    let has_l7 = c.max_basic >= 7;
    let flags: [(&str, bool); 14] = [
        ("SSE2", (c.edx & (1 << 26)) != 0),
        ("SSSE3", (c.ecx & (1 << 9)) != 0),
        ("SSE4.1", (c.ecx & (1 << 19)) != 0),
        ("SSE4.2", (c.ecx & (1 << 20)) != 0),
        ("POPCNT", (c.ecx & (1 << 23)) != 0),
        ("AES", (c.ecx & (1 << 25)) != 0),
        ("XSAVE", (c.ecx & (1 << 26)) != 0),
        ("OSXSAVE", (c.ecx & (1 << 27)) != 0),
        ("AVX", (c.ecx & (1 << 28)) != 0),
        ("F16C", (c.ecx & (1 << 29)) != 0),
        ("RDRAND", (c.ecx & (1 << 30)) != 0),
        ("FMA", (c.ecx & (1 << 12)) != 0),
        ("AVX2", has_l7 && (c.l7_ebx & (1 << 5)) != 0),
        ("BMI2", has_l7 && (c.l7_ebx & (1 << 8)) != 0),
    ];
    let mut any = false;
    for (name, on) in flags {
        if on {
            if !any {
                let _ = writeln!(w, "  isa_flags:");
                any = true;
            }
            let _ = write!(w, "    - ");
            write_yaml_quoted_str(w, name);
            let _ = writeln!(w);
        }
    }
    if !any {
        let _ = writeln!(w, "  isa_flags: []");
    }
}

/// Schreibt `acpi.rsdp` im YAML-Format.
pub fn write_acpi_rsdp_yaml(
    w: &mut SliceWriter<'_>,
    addr: u64,
    valid: bool,
    revision: Option<u8>,
    root_type: Option<&str>,
    root_addr: Option<u64>,
) {
    let _ = writeln!(w, "acpi:");
    let _ = writeln!(w, "  rsdp:");
    let _ = writeln!(w, "    addr: \"0x{:X}\"", addr);
    let _ = writeln!(w, "    valid: {}", valid);
    if let Some(rev) = revision {
        let _ = writeln!(w, "    revision: {}", rev);
    } else {
        let _ = writeln!(w, "    revision: null");
    }
    if let Some(rt) = root_type {
        let _ = write!(w, "    root_type: ");
        write_yaml_quoted_str(w, rt);
        let _ = writeln!(w);
    } else {
        let _ = writeln!(w, "    root_type: null");
    }
    if let Some(ra) = root_addr {
        let _ = writeln!(w, "    root_addr: \"0x{:X}\"", ra);
    } else {
        let _ = writeln!(w, "    root_addr: null");
    }
}

/// Schreibt einen Eintrag der Liste `acpi.tables`.
pub fn write_acpi_table_item_yaml(
    w: &mut SliceWriter<'_>,
    index: usize,
    signature: &str,
    addr: u64,
    length: u32,
    revision: u8,
    oem_id: &str,
) {
    let _ = writeln!(w, "    - index: {}", index);
    let _ = write!(w, "      signature: ");
    write_yaml_quoted_str(w, signature);
    let _ = writeln!(w);
    let _ = writeln!(w, "      addr: \"0x{:08X}\"", addr);
    let _ = writeln!(w, "      length: {}", length);
    let _ = writeln!(w, "      revision: {}", revision);
    let _ = write!(w, "      oem_id: ");
    write_yaml_quoted_str(w, oem_id);
    let _ = writeln!(w);
}

/// Schreibt einen Eintrag der Liste `acpi.mcfg_ecam`.
pub fn write_mcfg_item_yaml(
    w: &mut SliceWriter<'_>,
    segment: u16,
    start_bus: u8,
    end_bus: u8,
    base: u64,
) {
    let _ = writeln!(w, "    - segment: {}", segment);
    let _ = writeln!(w, "      start_bus: \"0x{:02X}\"", start_bus);
    let _ = writeln!(w, "      end_bus: \"0x{:02X}\"", end_bus);
    let _ = writeln!(w, "      base: \"0x{:X}\"", base);
}

/// Schreibt die Kopfdaten von `acpi.dmar`.
pub fn write_dmar_header_yaml(w: &mut SliceWriter<'_>, host_addr_width: u8, flags: u8) {
    let _ = writeln!(w, "  dmar:");
    let _ = writeln!(w, "    present: true");
    let _ = writeln!(w, "    host_addr_width: {}", host_addr_width);
    let _ = writeln!(w, "    flags: \"0x{:02X}\"", flags);
    let _ = writeln!(w, "    intr_remap: {}", (flags & 1) != 0);
    let _ = writeln!(w, "    x2apic_opt_out: {}", ((flags >> 1) & 1) != 0);
    let _ = writeln!(w, "    platform_opt_in: {}", ((flags >> 2) & 1) != 0);
}

/// Schreibt einen Eintrag in `acpi.dmar.drhd`.
pub fn write_dmar_drhd_item_yaml(
    w: &mut SliceWriter<'_>,
    segment: u16,
    include_all: bool,
    reg_base: u64,
    mmio: Option<(u32, u32)>,
) {
    let _ = writeln!(w, "      - segment: {}", segment);
    let _ = writeln!(w, "        include_all: {}", include_all);
    let _ = writeln!(w, "        reg_base: \"0x{:X}\"", reg_base);
    if let Some((ver, gsts)) = mmio {
        let _ = writeln!(w, "        version: \"0x{:X}\"", ver);
        let _ = writeln!(w, "        gsts: \"0x{:08X}\"", gsts);
        let _ = writeln!(
            w,
            "        vtd_dma_translation_active: {}",
            ((gsts >> 31) & 1) != 0
        );
        let _ = writeln!(w, "        intr_remap_active: {}", ((gsts >> 25) & 1) != 0);
    } else {
        let _ = writeln!(w, "        version: null");
        let _ = writeln!(w, "        gsts: null");
        let _ = writeln!(w, "        vtd_dma_translation_active: null");
        let _ = writeln!(w, "        intr_remap_active: null");
    }
}

/// Schreibt einen Eintrag in `acpi.dmar.rmrr`.
pub fn write_dmar_rmrr_item_yaml(w: &mut SliceWriter<'_>, segment: u16, base: u64, limit: u64) {
    let _ = writeln!(w, "      - segment: {}", segment);
    let _ = writeln!(w, "        base: \"0x{:X}\"", base);
    let _ = writeln!(w, "        limit: \"0x{:X}\"", limit);
}

/// Dekodierte PCI-BAR für YAML-Ausgabe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciBarView {
    pub index: u8,
    pub is_64: bool,
    pub is_io: bool,
    pub prefetchable: bool,
    pub addr: u64,
}

/// Dekodierte PCI-to-PCI-Bridge-Busnummern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciBridgeView {
    pub primary: u8,
    pub secondary: u8,
    pub subordinate: u8,
}

/// Dekodierte PCI-Capability für YAML-Ausgabe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciCapView {
    pub id: u8,
    pub offset: u8,
    pub val0: u16,
}

/// Strukturierte Sicht auf ein PCI-Gerät für `pci.devices`.
#[derive(Clone, Copy, Debug)]
pub struct PciDeviceView<'a> {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub class_name: &'a str,
    pub revision: u8,
    pub header_type: u8,
    pub command: u16,
    pub status: u16,
    pub sub_vendor_id: u16,
    pub sub_device_id: u16,
    pub irq_pin: u8,
    pub irq_line: u8,
    pub vendor_name: &'a str,
    pub device_name: Option<&'a str>,
    pub bars: &'a [PciBarView],
    pub bridge: Option<PciBridgeView>,
    pub caps: &'a [PciCapView],
}

/// Schreibt einen Eintrag der Liste `pci.devices`.
pub fn write_pci_device_yaml(w: &mut SliceWriter<'_>, dev: &PciDeviceView<'_>) {
    let _ = writeln!(
        w,
        "    - bdf: \"{:02X}:{:02X}.{}\"",
        dev.bus, dev.dev, dev.func
    );
    let _ = writeln!(w, "      bus: {}", dev.bus);
    let _ = writeln!(w, "      dev: {}", dev.dev);
    let _ = writeln!(w, "      func: {}", dev.func);
    let _ = writeln!(w, "      vendor_id: \"0x{:04X}\"", dev.vendor_id);
    let _ = writeln!(w, "      device_id: \"0x{:04X}\"", dev.device_id);
    let _ = writeln!(w, "      class: \"0x{:02X}\"", dev.class);
    let _ = writeln!(w, "      subclass: \"0x{:02X}\"", dev.subclass);
    let _ = writeln!(w, "      prog_if: \"0x{:02X}\"", dev.prog_if);
    let _ = write!(w, "      class_name: ");
    write_yaml_quoted_str(w, dev.class_name);
    let _ = writeln!(w);
    let _ = writeln!(w, "      revision: \"0x{:02X}\"", dev.revision);
    let _ = writeln!(w, "      header_type: \"0x{:02X}\"", dev.header_type);
    let _ = writeln!(w, "      command: \"0x{:04X}\"", dev.command);
    let _ = writeln!(w, "      status: \"0x{:04X}\"", dev.status);
    let _ = writeln!(
        w,
        "      subsystem_vendor_id: \"0x{:04X}\"",
        dev.sub_vendor_id
    );
    let _ = writeln!(
        w,
        "      subsystem_device_id: \"0x{:04X}\"",
        dev.sub_device_id
    );
    let _ = writeln!(w, "      irq_pin: {}", dev.irq_pin);
    let _ = writeln!(w, "      irq_line: {}", dev.irq_line);
    let _ = write!(w, "      vendor_name: ");
    write_yaml_quoted_str(w, dev.vendor_name);
    let _ = writeln!(w);
    if let Some(dname) = dev.device_name {
        let _ = write!(w, "      device_name: ");
        write_yaml_quoted_str(w, dname);
        let _ = writeln!(w);
    } else {
        let _ = writeln!(w, "      device_name: null");
    }

    if dev.bars.is_empty() {
        let _ = writeln!(w, "      bars: []");
    } else {
        let _ = writeln!(w, "      bars:");
        for bar in dev.bars {
            let _ = writeln!(w, "        - index: {}", bar.index);
            if bar.is_64 {
                let _ = writeln!(w, "          index_hi: {}", bar.index + 1);
            }
            let kind = if bar.is_io {
                "IO"
            } else if bar.is_64 {
                if bar.prefetchable {
                    "Pref64"
                } else {
                    "Mem64"
                }
            } else if bar.prefetchable {
                "Pref32"
            } else {
                "Mem32"
            };
            let _ = writeln!(w, "          kind: \"{}\"", kind);
            let _ = writeln!(w, "          addr: \"0x{:X}\"", bar.addr);
        }
    }

    if let Some(br) = dev.bridge {
        let _ = writeln!(w, "      bridge:");
        let _ = writeln!(w, "        primary_bus: \"0x{:02X}\"", br.primary);
        let _ = writeln!(w, "        secondary_bus: \"0x{:02X}\"", br.secondary);
        let _ = writeln!(w, "        subordinate_bus: \"0x{:02X}\"", br.subordinate);
    }

    if dev.caps.is_empty() {
        let _ = writeln!(w, "      capabilities: []");
    } else {
        let _ = writeln!(w, "      capabilities:");
        for cap in dev.caps {
            let _ = writeln!(w, "        - id: \"0x{:02X}\"", cap.id);
            match cap.id {
                0x01 => {
                    let _ = writeln!(w, "          name: \"PM\"");
                    let _ = writeln!(w, "          offset: \"0x{:02X}\"", cap.offset);
                    let _ = writeln!(w, "          pmcsr: \"0x{:04X}\"", cap.val0);
                    let _ = writeln!(w, "          power_state: \"D{}\"", cap.val0 & 3);
                }
                0x05 => {
                    let _ = writeln!(w, "          name: \"MSI\"");
                    let _ = writeln!(w, "          offset: \"0x{:02X}\"", cap.offset);
                    let _ = writeln!(w, "          ctrl: \"0x{:04X}\"", cap.val0);
                }
                0x10 => {
                    let _ = writeln!(w, "          name: \"PCIe\"");
                    let _ = writeln!(w, "          offset: \"0x{:02X}\"", cap.offset);
                    let _ = writeln!(w, "          lnksts: \"0x{:04X}\"", cap.val0);
                }
                0x11 => {
                    let _ = writeln!(w, "          name: \"MSIX\"");
                    let _ = writeln!(w, "          offset: \"0x{:02X}\"", cap.offset);
                    let _ = writeln!(w, "          ctrl: \"0x{:04X}\"", cap.val0);
                    let _ = writeln!(w, "          table_size: {}", (cap.val0 & 0x07FF) + 1);
                }
                _ => {
                    let _ = writeln!(w, "          name: \"Cap{:02X}\"", cap.id);
                    let _ = writeln!(w, "          offset: \"0x{:02X}\"", cap.offset);
                }
            }
        }
    }
}

/// Snapshot eines USB-2.0-EHCI-Controllers für `controllers.ehci`.
#[derive(Clone, Copy, Debug)]
pub struct EhciSnapshot {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub bar0: u64,
    pub caplen: u8,
    pub hciver: u16,
    pub hcs: u32,
    pub hcc: u32,
    pub fladj: u8,
    pub legsup: u32,
    pub legctl: u32,
    pub usbcmd: u32,
    pub usbsts: u32,
    pub usbintr: u32,
    pub frindex: u32,
    pub dsseg: u32,
    pub cfgflg: u32,
    pub port_count: usize,
    pub portsc: [u32; 15],
}

/// Schreibt einen Eintrag der Liste `controllers.ehci`.
pub fn write_ehci_item_yaml(w: &mut SliceWriter<'_>, c: &EhciSnapshot) {
    let n_ports = (c.hcs & 0x0F) as u8;
    let ppc = (c.hcs >> 4) & 1;
    let n_cc = (c.hcs >> 12) & 0x0F;
    let ac64 = c.hcc & 1;
    let eecp = ((c.hcc >> 8) & 0xFF) as u8;
    let _ = writeln!(w, "    - bdf: \"{:02X}:{:02X}.{}\"", c.bus, c.dev, c.func);
    let _ = writeln!(w, "      vendor_id: \"0x{:04X}\"", c.vendor_id);
    let _ = writeln!(w, "      bar0: \"0x{:X}\"", c.bar0);
    let _ = writeln!(w, "      caplen: \"0x{:02X}\"", c.caplen);
    let _ = writeln!(w, "      hciver: \"0x{:04X}\"", c.hciver);
    let _ = writeln!(w, "      hcsparams: \"0x{:08X}\"", c.hcs);
    let _ = writeln!(w, "      ports: {}", n_ports);
    let _ = writeln!(w, "      ppc: {}", ppc);
    let _ = writeln!(w, "      n_cc: {}", n_cc);
    let _ = writeln!(w, "      hccparams: \"0x{:08X}\"", c.hcc);
    let _ = writeln!(w, "      ac64: {}", ac64);
    let _ = writeln!(w, "      eecp: \"0x{:02X}\"", eecp);
    let _ = writeln!(w, "      fladj: \"0x{:02X}\"", c.fladj);
    let _ = writeln!(w, "      legsup: \"0x{:08X}\"", c.legsup);
    let _ = writeln!(w, "      legctlsts: \"0x{:08X}\"", c.legctl);
    let _ = writeln!(w, "      usbcmd: \"0x{:08X}\"", c.usbcmd);
    let _ = writeln!(w, "      usbsts: \"0x{:08X}\"", c.usbsts);
    let _ = writeln!(w, "      usbintr: \"0x{:04X}\"", c.usbintr);
    let _ = writeln!(w, "      frindex: \"0x{:04X}\"", c.frindex);
    let _ = writeln!(w, "      ctrl_ds_segment: \"0x{:X}\"", c.dsseg);
    let _ = writeln!(w, "      configflag: {}", c.cfgflg & 1);
    let cnt = c.port_count.min(c.portsc.len());
    if cnt == 0 {
        let _ = writeln!(w, "      portsc: []");
    } else {
        let _ = writeln!(w, "      portsc:");
        for (p, &val) in c.portsc[..cnt].iter().enumerate() {
            let _ = writeln!(w, "        - port: {}", p + 1);
            let _ = writeln!(w, "          value: \"0x{:08X}\"", val);
        }
    }
}

/// Snapshot eines USB-3.x-xHCI-Controllers für `controllers.xhci`.
#[derive(Clone, Copy, Debug)]
pub struct XhciSnapshot {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub bar0: u64,
    pub caplen: u8,
    pub hciver: u16,
    pub hcs1: u32,
    pub hcs2: u32,
    pub hcc1: u32,
    pub usbcmd: u32,
    pub usbsts: u32,
    pub config: u32,
    pub intel_mux: Option<[u32; 4]>,
    pub port_count: usize,
    pub ports: [(u8, u32); 24],
}

/// Schreibt einen Eintrag der Liste `controllers.xhci`.
pub fn write_xhci_item_yaml(w: &mut SliceWriter<'_>, c: &XhciSnapshot) {
    let max_slots = c.hcs1 & 0xFF;
    let max_ports = ((c.hcs1 >> 24) & 0xFF) as u8;
    let _ = writeln!(w, "    - bdf: \"{:02X}:{:02X}.{}\"", c.bus, c.dev, c.func);
    let _ = writeln!(w, "      vendor_id: \"0x{:04X}\"", c.vendor_id);
    let _ = writeln!(w, "      bar0: \"0x{:X}\"", c.bar0);
    let _ = writeln!(w, "      caplen: \"0x{:02X}\"", c.caplen);
    let _ = writeln!(w, "      hciver: \"0x{:04X}\"", c.hciver);
    let _ = writeln!(w, "      hcsparams1: \"0x{:08X}\"", c.hcs1);
    let _ = writeln!(w, "      max_slots: {}", max_slots);
    let _ = writeln!(w, "      max_ports: {}", max_ports);
    let _ = writeln!(w, "      hcsparams2: \"0x{:08X}\"", c.hcs2);
    let _ = writeln!(w, "      hccparams1: \"0x{:08X}\"", c.hcc1);
    let _ = writeln!(w, "      ac64: {}", c.hcc1 & 1);
    let _ = writeln!(w, "      csz: {}", (c.hcc1 >> 2) & 1);
    let _ = writeln!(w, "      usbcmd: \"0x{:08X}\"", c.usbcmd);
    let _ = writeln!(w, "      usbsts: \"0x{:08X}\"", c.usbsts);
    let _ = writeln!(w, "      config: \"0x{:08X}\"", c.config);
    if let Some([pssen, pssrm, usb2pr, usb2prm]) = c.intel_mux {
        let _ = writeln!(w, "      intel_mux:");
        let _ = writeln!(w, "        usb3_pssen: \"0x{:08X}\"", pssen);
        let _ = writeln!(w, "        usb3_pssrm: \"0x{:08X}\"", pssrm);
        let _ = writeln!(w, "        xusb2pr: \"0x{:08X}\"", usb2pr);
        let _ = writeln!(w, "        xusb2prm: \"0x{:08X}\"", usb2prm);
    }
    let cnt = c.port_count.min(c.ports.len());
    if cnt == 0 {
        let _ = writeln!(w, "      portsc: []");
    } else {
        let _ = writeln!(w, "      portsc:");
        for &(port_num, val) in &c.ports[..cnt] {
            let _ = writeln!(w, "        - port: {}", port_num);
            let _ = writeln!(w, "          value: \"0x{:08X}\"", val);
        }
    }
}

/// Snapshot eines USB-1.1-OHCI-Controllers für `controllers.ohci`.
#[derive(Clone, Copy, Debug)]
pub struct OhciSnapshot {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub bar0: u64,
    pub rev: u32,
    pub hc_control: u32,
    pub hc_cmd_sts: u32,
    pub rh_desc_a: u32,
    pub port_count: usize,
    pub portsc: [u32; 15],
}

/// Schreibt einen Eintrag der Liste `controllers.ohci`.
pub fn write_ohci_item_yaml(w: &mut SliceWriter<'_>, c: &OhciSnapshot) {
    let n_ports = (c.rh_desc_a & 0xFF) as u8;
    let _ = writeln!(w, "    - bdf: \"{:02X}:{:02X}.{}\"", c.bus, c.dev, c.func);
    let _ = writeln!(w, "      vendor_id: \"0x{:04X}\"", c.vendor_id);
    let _ = writeln!(w, "      bar0: \"0x{:X}\"", c.bar0);
    let _ = writeln!(w, "      rev: \"0x{:X}\"", c.rev);
    let _ = writeln!(w, "      hc_control: \"0x{:08X}\"", c.hc_control);
    let _ = writeln!(w, "      hc_cmd_sts: \"0x{:08X}\"", c.hc_cmd_sts);
    let _ = writeln!(w, "      rh_desc_a: \"0x{:08X}\"", c.rh_desc_a);
    let _ = writeln!(w, "      ports: {}", n_ports);
    let cnt = c.port_count.min(c.portsc.len());
    if cnt == 0 {
        let _ = writeln!(w, "      port_sts: []");
    } else {
        let _ = writeln!(w, "      port_sts:");
        for (p, &val) in c.portsc[..cnt].iter().enumerate() {
            let _ = writeln!(w, "        - port: {}", p + 1);
            let _ = writeln!(w, "          value: \"0x{:08X}\"", val);
        }
    }
}

/// Snapshot eines SATA-AHCI-Controllers für `controllers.ahci`.
#[derive(Clone, Copy, Debug)]
pub struct AhciSnapshot {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub abar: u64,
    pub cap: u32,
    pub ghc: u32,
    pub pi: u32,
    pub vs: u32,
}

/// Schreibt einen Eintrag der Liste `controllers.ahci`.
pub fn write_ahci_item_yaml(w: &mut SliceWriter<'_>, c: &AhciSnapshot) {
    let _ = writeln!(w, "    - bdf: \"{:02X}:{:02X}.{}\"", c.bus, c.dev, c.func);
    let _ = writeln!(w, "      vendor_id: \"0x{:04X}\"", c.vendor_id);
    let _ = writeln!(w, "      abar: \"0x{:X}\"", c.abar);
    let _ = writeln!(w, "      cap: \"0x{:08X}\"", c.cap);
    let _ = writeln!(w, "      ghc: \"0x{:08X}\"", c.ghc);
    let _ = writeln!(w, "      pi: \"0x{:08X}\"", c.pi);
    let _ = writeln!(w, "      vs: \"0x{:08X}\"", c.vs);
}

/// Snapshot eines NVMe-Controllers für `controllers.nvme`.
#[derive(Clone, Copy, Debug)]
pub struct NvmeSnapshot {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub bar0: u64,
    pub cap_lo: u32,
    pub cap_hi: u32,
    pub vs: u32,
    pub cc: u32,
    pub csts: u32,
}

/// Schreibt einen Eintrag der Liste `controllers.nvme`.
pub fn write_nvme_item_yaml(w: &mut SliceWriter<'_>, c: &NvmeSnapshot) {
    let _ = writeln!(w, "    - bdf: \"{:02X}:{:02X}.{}\"", c.bus, c.dev, c.func);
    let _ = writeln!(w, "      vendor_id: \"0x{:04X}\"", c.vendor_id);
    let _ = writeln!(w, "      bar0: \"0x{:X}\"", c.bar0);
    let _ = writeln!(w, "      cap: \"0x{:08X}{:08X}\"", c.cap_hi, c.cap_lo);
    let _ = writeln!(w, "      vs: \"0x{:08X}\"", c.vs);
    let _ = writeln!(w, "      cc: \"0x{:08X}\"", c.cc);
    let _ = writeln!(w, "      csts: \"0x{:08X}\"", c.csts);
}

/// Prüft, ob ein physischer MMIO-/Tabellenbereich im aktuellen Adressmodus (`32-Bit` vs. `64-Bit`)
/// gefahrlos direkt gelesen werden kann.
#[cfg(target_os = "uefi")]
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

#[cfg(target_os = "uefi")]
#[inline]
unsafe fn mmio_r32(phys: u64) -> u32 {
    unsafe { core::ptr::read_volatile(phys as usize as *const u32) }
}

#[cfg(target_os = "uefi")]
#[inline]
unsafe fn mmio_r8(phys: u64) -> u8 {
    unsafe { core::ptr::read_volatile(phys as usize as *const u8) }
}

#[cfg(target_os = "uefi")]
#[inline]
const fn sanitize_ascii(b: u8) -> u8 {
    if matches!(b, 0x20..=0x7E) {
        b
    } else {
        b'.'
    }
}

/// Prüft per kurzem Read-Only-`Open`, ob `<model_prefix>-hardware.yaml` bereits für
/// die aktuelle `FERRUM_VERSION` vorliegt (`[PERF-02]`).
///
/// # Safety
/// Darf nur vor `ExitBootServices()` mit gültigem `image_handle` und `st` aufgerufen werden.
#[cfg(target_os = "uefi")]
pub unsafe fn check_existing_hw_inventory_version(
    image_handle: Handle,
    st: &SystemTable,
    model_prefix: &str,
) -> bool {
    let fname_utf16 = build_hw_filename_utf16(model_prefix);
    let mut header = [0u8; 256];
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

/// Erzeugt `<model_prefix>-hardware.yaml` per Read-Only-Scan und schreibt sie auf das aktive Boot-Volume.
///
/// # Safety
/// Darf nur vor `ExitBootServices()` mit gültigem `image_handle` und `st` aufgerufen werden.
#[cfg(target_os = "uefi")]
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

#[cfg(target_os = "uefi")]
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
    let efi_time = unsafe { read_efi_time(st.runtime_services) }.map(|t| EfiTimeView {
        year: t.year,
        month: t.month,
        day: t.day,
        hour: t.hour,
        minute: t.minute,
        second: t.second,
    });
    let smbios_view = smbios.map(|sm| SmbiosView {
        version_major: sm.version_major,
        version_minor: sm.version_minor,
        manufacturer: sm.manufacturer.as_str(),
        product_name: sm.product_name.as_str(),
        board_product: sm.board_product.as_str(),
        total_ram_mib: sm.total_ram_mib,
    });
    let fb_view = gop.map(|fb| FramebufferView {
        width: fb.info.width,
        height: fb.info.height,
        stride: fb.info.stride,
        format: match fb.info.format {
            ferrum_common::PixelFormat::Rgb => "Rgb",
            ferrum_common::PixelFormat::Bgr => "Bgr",
            ferrum_common::PixelFormat::Bitmask => "Bitmask",
        },
        base: fb.info.base,
        size: fb.info.size,
        red_mask: fb.red_mask,
        green_mask: fb.green_mask,
        blue_mask: fb.blue_mask,
    });

    write_system_header_yaml(
        w,
        FERRUM_VERSION,
        loader_bits,
        efi_time,
        target,
        st.hdr.revision,
        st.firmware_revision,
        smbios_view,
        cpu.vendor.as_str(),
        cpu.brand.as_str(),
        tsc_hz,
        read_cpuid_features(),
        fb_view,
    );
}

#[cfg(target_os = "uefi")]
unsafe fn format_acpi_inventory(w: &mut SliceWriter<'_>, st: &SystemTable) {
    let rsdp = unsafe { find_acpi_rsdp(st) };
    if !can_read_phys(rsdp, 20) {
        write_acpi_rsdp_yaml(w, rsdp, false, None, None, None);
        let _ = writeln!(w, "  tables: []");
        let _ = writeln!(w, "  mcfg_ecam: []");
        let _ = writeln!(w, "  dmar:");
        let _ = writeln!(w, "    present: false");
        let _ = writeln!(w, "    drhd: []");
        let _ = writeln!(w, "    rmrr: []");
        return;
    }
    let hdr = unsafe { core::slice::from_raw_parts(rsdp as usize as *const u8, 36) };
    if &hdr[0..8] != b"RSD PTR " {
        write_acpi_rsdp_yaml(w, rsdp, false, None, None, None);
        let _ = writeln!(w, "  tables: []");
        let _ = writeln!(w, "  mcfg_ecam: []");
        let _ = writeln!(w, "  dmar:");
        let _ = writeln!(w, "    present: false");
        let _ = writeln!(w, "    drhd: []");
        let _ = writeln!(w, "    rmrr: []");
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
    write_acpi_rsdp_yaml(
        w,
        rsdp,
        true,
        Some(rev),
        Some(if is_xsdt { "XSDT" } else { "RSDT" }),
        Some(root_addr),
    );
    if !can_read_phys(root_addr, 36) {
        let _ = writeln!(w, "  tables: []");
        let _ = writeln!(w, "  mcfg_ecam: []");
        let _ = writeln!(w, "  dmar:");
        let _ = writeln!(w, "    present: false");
        let _ = writeln!(w, "    drhd: []");
        let _ = writeln!(w, "    rmrr: []");
        return;
    }
    let root_hdr = unsafe { core::slice::from_raw_parts(root_addr as usize as *const u8, 36) };
    let root_len =
        u32::from_le_bytes([root_hdr[4], root_hdr[5], root_hdr[6], root_hdr[7]]) as usize;
    if !(36..=16384).contains(&root_len) || !can_read_phys(root_addr, root_len as u64) {
        let _ = writeln!(w, "  tables: []");
        let _ = writeln!(w, "  mcfg_ecam: []");
        let _ = writeln!(w, "  dmar:");
        let _ = writeln!(w, "    present: false");
        let _ = writeln!(w, "    drhd: []");
        let _ = writeln!(w, "    rmrr: []");
        return;
    }

    let entry_size = if is_xsdt { 8usize } else { 4usize };
    let count = ((root_len - 36) / entry_size).min(64);
    let entries_bytes = unsafe {
        core::slice::from_raw_parts((root_addr as usize + 36) as *const u8, count * entry_size)
    };

    let acpi_entry_addr = |i: usize| -> u64 {
        let off = i * entry_size;
        if is_xsdt {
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
        }
    };

    // Pass 1: `acpi.tables`
    let mut any_table = false;
    let mut mcfg_addr: Option<(u64, usize)> = None;
    let mut dmar_addr: Option<(u64, usize)> = None;
    for i in 0..count {
        let taddr = acpi_entry_addr(i);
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
        if !any_table {
            let _ = writeln!(w, "  tables:");
            any_table = true;
        }
        write_acpi_table_item_yaml(w, i, sig_str, taddr, tlen, trev, oem_str);

        if &sig == b"MCFG" && tlen >= 60 && can_read_phys(taddr, tlen as u64) {
            mcfg_addr = Some((taddr, tlen as usize));
        } else if &sig == b"DMAR" && tlen >= 48 && can_read_phys(taddr, tlen as u64) {
            dmar_addr = Some((taddr, tlen as usize));
        }
    }
    if !any_table {
        let _ = writeln!(w, "  tables: []");
    }

    // Pass 2: `acpi.mcfg_ecam`
    let mut any_mcfg = false;
    if let Some((taddr, tlen)) = mcfg_addr {
        let tb = unsafe { core::slice::from_raw_parts(taddr as usize as *const u8, tlen) };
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
            if !any_mcfg {
                let _ = writeln!(w, "  mcfg_ecam:");
                any_mcfg = true;
            }
            write_mcfg_item_yaml(w, seg, sb, eb, base);
            pos += 16;
        }
    }
    if !any_mcfg {
        let _ = writeln!(w, "  mcfg_ecam: []");
    }

    // Pass 3: `acpi.dmar`
    if let Some((taddr, tlen)) = dmar_addr {
        unsafe { dump_dmar_details(w, taddr, tlen) };
    } else {
        let _ = writeln!(w, "  dmar:");
        let _ = writeln!(w, "    present: false");
        let _ = writeln!(w, "    drhd: []");
        let _ = writeln!(w, "    rmrr: []");
    }
}

#[cfg(target_os = "uefi")]
unsafe fn dump_dmar_details(w: &mut SliceWriter<'_>, taddr: u64, tlen: usize) {
    let tb = unsafe { core::slice::from_raw_parts(taddr as usize as *const u8, tlen.min(4096)) };
    let haw = tb[36].wrapping_add(1);
    let flags = tb[37];
    write_dmar_header_yaml(w, haw, flags);

    // DRHD-Einträge (stype == 0)
    let mut any_drhd = false;
    let mut pos = 48usize;
    while pos + 4 <= tb.len() {
        let stype = u16::from_le_bytes([tb[pos], tb[pos + 1]]);
        let slen = u16::from_le_bytes([tb[pos + 2], tb[pos + 3]]) as usize;
        if slen < 4 || pos + slen > tb.len() {
            break;
        }
        if stype == 0 && slen >= 16 {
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
            let mmio = if can_read_phys(reg_base, 0x40) {
                let ver = unsafe { mmio_r32(reg_base) };
                let gsts = unsafe { mmio_r32(reg_base + 0x1C) };
                Some((ver, gsts))
            } else {
                None
            };
            if !any_drhd {
                let _ = writeln!(w, "    drhd:");
                any_drhd = true;
            }
            write_dmar_drhd_item_yaml(w, seg, (dflags & 1) != 0, reg_base, mmio);
        }
        pos += slen;
    }
    if !any_drhd {
        let _ = writeln!(w, "    drhd: []");
    }

    // RMRR-Einträge (stype == 1)
    let mut any_rmrr = false;
    pos = 48;
    while pos + 4 <= tb.len() {
        let stype = u16::from_le_bytes([tb[pos], tb[pos + 1]]);
        let slen = u16::from_le_bytes([tb[pos + 2], tb[pos + 3]]) as usize;
        if slen < 4 || pos + slen > tb.len() {
            break;
        }
        if stype == 1 && slen >= 24 {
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
            if !any_rmrr {
                let _ = writeln!(w, "    rmrr:");
                any_rmrr = true;
            }
            write_dmar_rmrr_item_yaml(w, seg, base, limit);
        }
        pos += slen;
    }
    if !any_rmrr {
        let _ = writeln!(w, "    rmrr: []");
    }
}

#[cfg(target_os = "uefi")]
fn read_pci_bars_ro(
    pci: &X86PortPciBus,
    bus: u8,
    dev: u8,
    func: u8,
    hdr_kind: u8,
    out_bars: &mut [PciBarView; 6],
) -> (usize, [u64; 6]) {
    let max_bars = if hdr_kind == 0x00 {
        6usize
    } else if hdr_kind == 0x01 {
        2usize
    } else {
        0usize
    };
    let mut bars_phys = [0u64; 6];
    let mut count = 0usize;
    let mut bi = 0usize;
    while bi < max_bars {
        let off = 0x10u8 + (bi as u8) * 4;
        let raw = pci.read_u32(bus, dev, func, off);
        if raw != 0 {
            if (raw & 1) != 0 {
                let iobase = (raw & !0x3) as u64;
                bars_phys[bi] = iobase;
                if iobase != 0 && count < out_bars.len() {
                    out_bars[count] = PciBarView {
                        index: bi as u8,
                        is_64: false,
                        is_io: true,
                        prefetchable: false,
                        addr: iobase,
                    };
                    count += 1;
                }
            } else {
                let mem_type = (raw >> 1) & 0x3;
                let pref = (raw & 0x8) != 0;
                let mut addr = (raw & !0xF) as u64;
                if mem_type == 0x2 && bi + 1 < max_bars {
                    let hi = pci.read_u32(bus, dev, func, off + 4) as u64;
                    addr |= hi << 32;
                    bars_phys[bi] = addr;
                    if addr != 0 && count < out_bars.len() {
                        out_bars[count] = PciBarView {
                            index: bi as u8,
                            is_64: true,
                            is_io: false,
                            prefetchable: pref,
                            addr,
                        };
                        count += 1;
                    }
                    bi += 2;
                    continue;
                }
                bars_phys[bi] = addr;
                if addr != 0 && count < out_bars.len() {
                    out_bars[count] = PciBarView {
                        index: bi as u8,
                        is_64: false,
                        is_io: false,
                        prefetchable: pref,
                        addr,
                    };
                    count += 1;
                }
            }
        }
        bi += 1;
    }
    (count, bars_phys)
}

#[cfg(target_os = "uefi")]
fn read_pci_caps_ro(
    pci: &X86PortPciBus,
    bus: u8,
    dev: u8,
    func: u8,
    sts: u16,
    out_caps: &mut [PciCapView; 32],
) -> usize {
    if (sts & (1 << 4)) == 0 {
        return 0;
    }
    let mut ptr = pci_read_u8(pci, bus, dev, func, 0x34) & 0xFC;
    if ptr < 0x40 {
        return 0;
    }
    let mut count = 0usize;
    for _ in 0..32 {
        if !(0x40..=0xFC).contains(&ptr) || count >= out_caps.len() {
            break;
        }
        let cid = pci_read_u8(pci, bus, dev, func, ptr);
        let next = pci_read_u8(pci, bus, dev, func, ptr.wrapping_add(1)) & 0xFC;
        let val0 = match cid {
            0x01 => pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(4)),
            0x05 | 0x11 => pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(2)),
            0x10 => pci_read_u16(pci, bus, dev, func, ptr.wrapping_add(0x12)),
            _ => 0,
        };
        out_caps[count] = PciCapView {
            id: cid,
            offset: ptr,
            val0,
        };
        count += 1;
        if next == 0 || next == ptr {
            break;
        }
        ptr = next;
    }
    count
}

#[cfg(target_os = "uefi")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ControllerKind {
    Ehci,
    Xhci,
    Ohci,
    Ahci,
    Nvme,
}

#[cfg(target_os = "uefi")]
unsafe fn format_pci_inventory(w: &mut SliceWriter<'_>) {
    let pci = X86PortPciBus;
    let mut scan_bus = [false; 256];
    let mut scanned = [false; 256];
    // Bus 0..=8 immer prüfen, weitere Busse dynamisch über PCI-to-PCI-Bridges folgen.
    scan_bus[..=8].fill(true);

    let mut total_funcs = 0u32;
    let mut any_dev = false;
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

                let mut bars = [PciBarView {
                    index: 0,
                    is_64: false,
                    is_io: false,
                    prefetchable: false,
                    addr: 0,
                }; 6];
                let (bar_count, _) = read_pci_bars_ro(&pci, bus, dev, func, hdr_kind, &mut bars);

                let bridge = if hdr_kind == 0x01 {
                    let breg = pci.read_u32(bus, dev, func, 0x18);
                    let pri = (breg & 0xFF) as u8;
                    let sec = ((breg >> 8) & 0xFF) as u8;
                    let sub = ((breg >> 16) & 0xFF) as u8;
                    if sec > 0 && sub >= sec {
                        scan_bus[(sec as usize)..=(sub as usize)].fill(true);
                    }
                    Some(PciBridgeView {
                        primary: pri,
                        secondary: sec,
                        subordinate: sub,
                    })
                } else {
                    None
                };

                let mut caps = [PciCapView {
                    id: 0,
                    offset: 0,
                    val0: 0,
                }; 32];
                let cap_count = read_pci_caps_ro(&pci, bus, dev, func, sts, &mut caps);

                if !any_dev {
                    let _ = writeln!(w, "pci:");
                    let _ = writeln!(w, "  devices:");
                    any_dev = true;
                }
                let view = PciDeviceView {
                    bus,
                    dev,
                    func,
                    vendor_id: vid,
                    device_id: did,
                    class,
                    subclass,
                    prog_if,
                    class_name: class_short_name(class, subclass, prog_if),
                    revision: rev,
                    header_type: hdr,
                    command: cmd,
                    status: sts,
                    sub_vendor_id: svid,
                    sub_device_id: sdid,
                    irq_pin,
                    irq_line,
                    vendor_name: vendor_short_name(vid),
                    device_name: lookup_device_name(vid, did),
                    bars: &bars[..bar_count],
                    bridge,
                    caps: &caps[..cap_count],
                };
                write_pci_device_yaml(w, &view);
            }
        }
    }
    if !any_dev {
        let _ = writeln!(w, "pci:");
        let _ = writeln!(w, "  devices: []");
    }
    let _ = writeln!(w, "  total_functions: {}", total_funcs);

    let _ = writeln!(w, "controllers:");
    let kinds = [
        (ControllerKind::Ehci, "ehci"),
        (ControllerKind::Xhci, "xhci"),
        (ControllerKind::Ohci, "ohci"),
        (ControllerKind::Ahci, "ahci"),
        (ControllerKind::Nvme, "nvme"),
    ];
    for (kind, key) in kinds {
        let mut any_ctrl = false;
        for (bus_idx, &is_scanned) in scanned.iter().enumerate() {
            if !is_scanned {
                continue;
            }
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
                    if vid == 0xFFFF || vid == 0x0000 {
                        continue;
                    }
                    let cmd = pci_read_u16(&pci, bus, dev, func, 0x04);
                    if (cmd & 0x02) == 0 {
                        continue;
                    }
                    let class_reg = pci.read_u32(bus, dev, func, 0x08);
                    let prog_if = ((class_reg >> 8) & 0xFF) as u8;
                    let subclass = ((class_reg >> 16) & 0xFF) as u8;
                    let class = ((class_reg >> 24) & 0xFF) as u8;
                    let matched = match (class, subclass, prog_if) {
                        (0x0C, 0x03, 0x20) => kind == ControllerKind::Ehci,
                        (0x0C, 0x03, 0x30) => kind == ControllerKind::Xhci,
                        (0x0C, 0x03, 0x10) => kind == ControllerKind::Ohci,
                        (0x01, 0x06, 0x01) => kind == ControllerKind::Ahci,
                        (0x01, 0x08, 0x02) => kind == ControllerKind::Nvme,
                        _ => false,
                    };
                    if !matched {
                        continue;
                    }
                    let hdr_kind = pci_read_u8(&pci, bus, dev, func, 0x0E) & 0x7F;
                    let mut dummy_bars = [PciBarView {
                        index: 0,
                        is_64: false,
                        is_io: false,
                        prefetchable: false,
                        addr: 0,
                    }; 6];
                    let (_, bars_phys) =
                        read_pci_bars_ro(&pci, bus, dev, func, hdr_kind, &mut dummy_bars);
                    unsafe {
                        dump_controller_mmio_by_kind(
                            w,
                            &pci,
                            kind,
                            key,
                            &mut any_ctrl,
                            bus,
                            dev,
                            func,
                            vid,
                            &bars_phys,
                        );
                    }
                }
            }
        }
        if !any_ctrl {
            let _ = writeln!(w, "  {}: []", key);
        }
    }
}

#[cfg(target_os = "uefi")]
#[allow(clippy::too_many_arguments)]
unsafe fn dump_controller_mmio_by_kind(
    w: &mut SliceWriter<'_>,
    pci: &X86PortPciBus,
    kind: ControllerKind,
    key: &str,
    any_ctrl: &mut bool,
    bus: u8,
    dev: u8,
    func: u8,
    vid: u16,
    bars: &[u64; 6],
) {
    let ensure_header = |w: &mut SliceWriter<'_>, any_ctrl: &mut bool| {
        if !*any_ctrl {
            let _ = writeln!(w, "  {}:", key);
            *any_ctrl = true;
        }
    };
    let bar0 = bars[0];
    match kind {
        ControllerKind::Ehci if can_read_phys(bar0, 0x100) => {
            ensure_header(w, any_ctrl);
            let caplen = unsafe { mmio_r8(bar0) };
            let hciver = (unsafe { mmio_r32(bar0) } >> 16) as u16;
            let hcs = unsafe { mmio_r32(bar0 + 0x04) };
            let hcc = unsafe { mmio_r32(bar0 + 0x08) };
            let n_ports = ((hcs & 0x0F) as usize).min(15);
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
            let op = bar0 + caplen as u64;
            let mut portsc = [0u32; 15];
            for (p, slot) in portsc.iter_mut().take(n_ports).enumerate() {
                *slot = unsafe { mmio_r32(op + 0x44 + (p as u64) * 4) };
            }
            let snap = EhciSnapshot {
                bus,
                dev,
                func,
                vendor_id: vid,
                bar0,
                caplen,
                hciver,
                hcs,
                hcc,
                fladj,
                legsup,
                legctl,
                usbcmd: unsafe { mmio_r32(op) },
                usbsts: unsafe { mmio_r32(op + 0x04) },
                usbintr: unsafe { mmio_r32(op + 0x08) },
                frindex: unsafe { mmio_r32(op + 0x0C) },
                dsseg: unsafe { mmio_r32(op + 0x10) },
                cfgflg: unsafe { mmio_r32(op + 0x40) },
                port_count: n_ports,
                portsc,
            };
            write_ehci_item_yaml(w, &snap);
        }
        ControllerKind::Xhci if can_read_phys(bar0, 0x800) => {
            ensure_header(w, any_ctrl);
            let caplen = unsafe { mmio_r8(bar0) };
            let hciver = (unsafe { mmio_r32(bar0) } >> 16) as u16;
            let hcs1 = unsafe { mmio_r32(bar0 + 0x04) };
            let hcs2 = unsafe { mmio_r32(bar0 + 0x08) };
            let hcc1 = unsafe { mmio_r32(bar0 + 0x10) };
            let max_ports = ((hcs1 >> 24) & 0xFF) as u8;
            let op = bar0 + caplen as u64;
            let intel_mux = if vid == 0x8086 {
                Some([
                    pci.read_u32(bus, dev, func, 0xD0),
                    pci.read_u32(bus, dev, func, 0xD4),
                    pci.read_u32(bus, dev, func, 0xD8),
                    pci.read_u32(bus, dev, func, 0xDC),
                ])
            } else {
                None
            };
            let mut ports = [(0u8, 0u32); 24];
            let mut port_count = 0usize;
            for p in 0..max_ports.min(24) {
                let paddr = op + 0x400 + (p as u64) * 0x10;
                if can_read_phys(paddr, 4) {
                    let ps = unsafe { mmio_r32(paddr) };
                    if (ps & 1) != 0 || p < 8 {
                        ports[port_count] = (p + 1, ps);
                        port_count += 1;
                    }
                }
            }
            let snap = XhciSnapshot {
                bus,
                dev,
                func,
                vendor_id: vid,
                bar0,
                caplen,
                hciver,
                hcs1,
                hcs2,
                hcc1,
                usbcmd: unsafe { mmio_r32(op) },
                usbsts: unsafe { mmio_r32(op + 0x04) },
                config: unsafe { mmio_r32(op + 0x38) },
                intel_mux,
                port_count,
                ports,
            };
            write_xhci_item_yaml(w, &snap);
        }
        ControllerKind::Ohci if can_read_phys(bar0, 0x100) => {
            ensure_header(w, any_ctrl);
            let rha = unsafe { mmio_r32(bar0 + 0x48) };
            let n_ports = ((rha & 0xFF) as usize).min(15);
            let mut portsc = [0u32; 15];
            for (p, slot) in portsc.iter_mut().take(n_ports).enumerate() {
                *slot = unsafe { mmio_r32(bar0 + 0x54 + (p as u64) * 4) };
            }
            let snap = OhciSnapshot {
                bus,
                dev,
                func,
                vendor_id: vid,
                bar0,
                rev: unsafe { mmio_r32(bar0) },
                hc_control: unsafe { mmio_r32(bar0 + 0x04) },
                hc_cmd_sts: unsafe { mmio_r32(bar0 + 0x08) },
                rh_desc_a: rha,
                port_count: n_ports,
                portsc,
            };
            write_ohci_item_yaml(w, &snap);
        }
        ControllerKind::Ahci if can_read_phys(bars[5], 0x40) => {
            ensure_header(w, any_ctrl);
            let abar = bars[5];
            let snap = AhciSnapshot {
                bus,
                dev,
                func,
                vendor_id: vid,
                abar,
                cap: unsafe { mmio_r32(abar) },
                ghc: unsafe { mmio_r32(abar + 0x04) },
                pi: unsafe { mmio_r32(abar + 0x0C) },
                vs: unsafe { mmio_r32(abar + 0x10) },
            };
            write_ahci_item_yaml(w, &snap);
        }
        ControllerKind::Nvme if can_read_phys(bar0, 0x40) => {
            ensure_header(w, any_ctrl);
            let snap = NvmeSnapshot {
                bus,
                dev,
                func,
                vendor_id: vid,
                bar0,
                cap_lo: unsafe { mmio_r32(bar0) },
                cap_hi: unsafe { mmio_r32(bar0 + 0x04) },
                vs: unsafe { mmio_r32(bar0 + 0x08) },
                cc: unsafe { mmio_r32(bar0 + 0x14) },
                csts: unsafe { mmio_r32(bar0 + 0x1C) },
            };
            write_nvme_item_yaml(w, &snap);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16_to_ascii(buf: &[u16]) -> std::string::String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        buf[..end]
            .iter()
            .map(|&c| char::from_u32(c as u32).unwrap_or('?'))
            .collect()
    }

    #[test]
    fn filename_utf16_uses_yaml_suffix_and_respects_buffer() {
        let a1278 = build_hw_filename_utf16("A1278");
        assert_eq!(utf16_to_ascii(&a1278), "A1278-hardware.yaml");
        assert_eq!(a1278[19], 0);

        let empty = build_hw_filename_utf16("");
        assert_eq!(utf16_to_ascii(&empty), "HOST-hardware.yaml");

        // `32` UTF-16-Code-Units minus `14` (`-hardware.yaml`) minus `1` (`\0`) = `17` Präfixzeichen.
        let long = build_hw_filename_utf16("ABCDEFGHIJKLMNOPQRSTUVXYZ");
        assert_eq!(long[31], 0);
        let rendered = utf16_to_ascii(&long);
        assert_eq!(rendered.len(), 31);
        assert!(rendered.ends_with("-hardware.yaml"));
        assert_eq!(rendered, "ABCDEFGHIJKLMNOPQ-hardware.yaml");
    }

    #[test]
    fn header_matches_version_checks_yaml_schema_and_version() {
        let ok_quoted =
            b"schema: ferrumos-hardware-v1\nversion: \"0.14.0+96ccdb0\"\nloader: \"BOOTX64.EFI\"\n";
        assert!(header_matches_version(ok_quoted, "0.14.0+96ccdb0"));
        assert!(!header_matches_version(ok_quoted, "0.14.0+96ccdb1"));
        assert!(!header_matches_version(ok_quoted, "0.14.0+96ccdb"));

        let ok_crlf = b"schema: ferrumos-hardware-v1\r\nversion: 0.14.0+96ccdb0\r\n";
        assert!(header_matches_version(ok_crlf, "0.14.0+96ccdb0"));

        let wrong_schema = b"schema: ferrumos-hardware-v2\nversion: \"0.14.0+96ccdb0\"\n";
        assert!(!header_matches_version(wrong_schema, "0.14.0+96ccdb0"));

        let legacy_txt =
            b"=== FerrumOS Hardware Inventory v0.14.0+96ccdb0 (BOOTX64.EFI (64-bit EFI)) ===\n";
        assert!(!header_matches_version(legacy_txt, "0.14.0+96ccdb0"));

        let unterminated = b"schema: ferrumos-hardware-v1\nversion: \"0.14.0+96ccdb0";
        assert!(!header_matches_version(unterminated, "0.14.0+96ccdb0"));

        assert!(!header_matches_version(ok_quoted, ""));
    }

    #[test]
    fn yaml_string_quoting_escapes_special_chars() {
        let mut buf = [0u8; 128];
        let mut w = SliceWriter::new(&mut buf);
        write_yaml_quoted_str(&mut w, "Apple \"Pro\"\\A\n\t\x01");
        let s = core::str::from_utf8(w.as_bytes()).unwrap();
        assert_eq!(s, "\"Apple \\\"Pro\\\"\\\\A\\n\\t\\u0001\"");
    }

    #[test]
    fn full_yaml_document_has_2_space_indent_and_expected_lists() {
        let mut buf = [0u8; 8192];
        let mut w = SliceWriter::new(&mut buf);

        let cpuid = CpuidFeaturesView {
            eax: 0x0003_06A9,
            ebx: 0x0110_0800,
            ecx: 0x7FBA_E3BF,
            edx: 0xBFEB_FBFF,
            max_basic: 13,
            l7_ebx: 0x0000_0020,
        };
        let smbios = SmbiosView {
            version_major: 2,
            version_minor: 8,
            manufacturer: "Apple Inc.",
            product_name: "MacBookPro9,2",
            board_product: "Mac-6F01561E16C75D06",
            total_ram_mib: 8192,
        };
        let fb = FramebufferView {
            width: 1280,
            height: 800,
            stride: 1280,
            format: "Bgr",
            base: 0x8000_0000,
            size: 0x0040_0000,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
        };
        write_system_header_yaml(
            &mut w,
            "0.14.0+96ccdb0",
            "BOOTX64.EFI (64-bit EFI)",
            Some(EfiTimeView {
                year: 2027,
                month: 1,
                day: 1,
                hour: 10,
                minute: 37,
                second: 12,
            }),
            HardwareTarget::A1278,
            0x0002_0046,
            0x0001_0000,
            Some(smbios),
            "GenuineIntel",
            "Intel(R) Core(TM) i5-3210M CPU @ 2.50GHz",
            2_494_000_000,
            Some(cpuid),
            Some(fb),
        );

        write_acpi_rsdp_yaml(
            &mut w,
            0x7FE0_0000,
            true,
            Some(2),
            Some("XSDT"),
            Some(0x7FE0_0100),
        );
        let _ = writeln!(w, "  tables:");
        write_acpi_table_item_yaml(&mut w, 0, "DMAR", 0x7FE0_1000, 120, 1, "APPLE ");
        let _ = writeln!(w, "  mcfg_ecam:");
        write_mcfg_item_yaml(&mut w, 0, 0x00, 0x9A, 0xE000_0000);
        write_dmar_header_yaml(&mut w, 36, 0x01);
        let _ = writeln!(w, "    drhd:");
        write_dmar_drhd_item_yaml(&mut w, 0, true, 0xFED9_1000, Some((0x10, 0xC300_0000)));
        let _ = writeln!(w, "    rmrr:");
        write_dmar_rmrr_item_yaml(&mut w, 0, 0x8B80_0000, 0x8F9F_FFFF);

        let _ = writeln!(w, "pci:");
        let _ = writeln!(w, "  devices:");
        let bars = [PciBarView {
            index: 0,
            is_64: true,
            is_io: false,
            prefetchable: false,
            addr: 0xA060_0000,
        }];
        let caps = [PciCapView {
            id: 0x05,
            offset: 0x70,
            val0: 0x0081,
        }];
        let dev = PciDeviceView {
            bus: 0,
            dev: 20,
            func: 0,
            vendor_id: 0x8086,
            device_id: 0x1E31,
            class: 0x0C,
            subclass: 0x03,
            prog_if: 0x30,
            class_name: "USB xHCI",
            revision: 0x04,
            header_type: 0x00,
            command: 0x0006,
            status: 0x0290,
            sub_vendor_id: 0x106B,
            sub_device_id: 0x7270,
            irq_pin: 1,
            irq_line: 11,
            vendor_name: "Intel",
            device_name: Some("Panther Point xHCI"),
            bars: &bars,
            bridge: None,
            caps: &caps,
        };
        write_pci_device_yaml(&mut w, &dev);
        let _ = writeln!(w, "  total_functions: 1");

        let _ = writeln!(w, "controllers:");
        let _ = writeln!(w, "  ehci: []");
        let _ = writeln!(w, "  xhci:");
        let mut xhci_ports = [(0u8, 0u32); 24];
        xhci_ports[0] = (1, 0x0000_02A0);
        write_xhci_item_yaml(
            &mut w,
            &XhciSnapshot {
                bus: 0,
                dev: 20,
                func: 0,
                vendor_id: 0x8086,
                bar0: 0xA060_0000,
                caplen: 0x20,
                hciver: 0x0100,
                hcs1: 0x0400_0820,
                hcs2: 0x0000_000A,
                hcc1: 0x2000_77C1,
                usbcmd: 0x0000_0005,
                usbsts: 0x0000_0000,
                config: 0x0000_0020,
                intel_mux: Some([0x0F, 0x0F, 0x0F, 0x0F]),
                port_count: 1,
                ports: xhci_ports,
            },
        );
        let _ = writeln!(w, "  ohci: []");
        let _ = writeln!(w, "  ahci: []");
        let _ = writeln!(w, "  nvme: []");

        let yaml = core::str::from_utf8(w.as_bytes()).unwrap();
        assert!(header_matches_version(w.as_bytes(), "0.14.0+96ccdb0"));
        assert!(yaml.contains("schema: ferrumos-hardware-v1\n"));
        assert!(yaml.contains("  manufacturer: \"Apple Inc.\"\n"));
        assert!(yaml.contains("  product_name: \"MacBookPro9,2\"\n"));
        assert!(yaml.contains("acpi:\n  rsdp:\n"));
        assert!(yaml.contains("  tables:\n    - index: 0\n"));
        assert!(yaml.contains("pci:\n  devices:\n    - bdf: \"00:14.0\"\n"));
        assert!(yaml.contains("      device_name: \"Panther Point xHCI\"\n"));
        assert!(yaml.contains("controllers:\n  ehci: []\n  xhci:\n    - bdf: \"00:14.0\"\n"));
        assert!(yaml.contains("      intel_mux:\n        usb3_pssen: \"0x0000000F\"\n"));

        // Prüfen, dass jede nicht-leere Zeile strikt mit gerader 2-Space-Einrückung arbeitet.
        for line in yaml.lines() {
            assert!(!line.contains('\t'), "Tab in YAML-Zeile: {}", line);
            let leading = line.bytes().take_while(|&b| b == b' ').count();
            assert_eq!(
                leading % 2,
                0,
                "Ungerade Einrueckung ({}) in Zeile: {}",
                leading,
                line
            );
        }
    }

    #[test]
    fn yaml_handles_empty_optional_sections_and_all_controllers() {
        let mut buf = [0u8; 8192];
        let mut w = SliceWriter::new(&mut buf);

        write_system_header_yaml(
            &mut w,
            "0.14.0+96ccdb0",
            "BOOTIA32.EFI (32-bit EFI)",
            None,
            HardwareTarget::A1181,
            0x0001_000A,
            0x0000_0001,
            None,
            "GenuineIntel",
            "Intel(R) Core(TM)2 Duo CPU P7350",
            2_000_000_000,
            None,
            None,
        );
        write_acpi_rsdp_yaml(&mut w, 0, false, None, None, None);
        let _ = writeln!(w, "  tables: []");
        let _ = writeln!(w, "  mcfg_ecam: []");
        let _ = writeln!(w, "  dmar:");
        let _ = writeln!(w, "    present: false");
        let _ = writeln!(w, "    drhd: []");
        let _ = writeln!(w, "    rmrr: []");

        let _ = writeln!(w, "pci:");
        let _ = writeln!(w, "  devices:");
        let bridge_dev = PciDeviceView {
            bus: 0,
            dev: 28,
            func: 0,
            vendor_id: 0x8086,
            device_id: 0x1E10,
            class: 0x06,
            subclass: 0x04,
            prog_if: 0x00,
            class_name: "PCI-PCI Br",
            revision: 0xC4,
            header_type: 0x81,
            command: 0x0007,
            status: 0x0010,
            sub_vendor_id: 0,
            sub_device_id: 0,
            irq_pin: 1,
            irq_line: 10,
            vendor_name: "Intel",
            device_name: None,
            bars: &[],
            bridge: Some(PciBridgeView {
                primary: 0,
                secondary: 4,
                subordinate: 4,
            }),
            caps: &[
                PciCapView {
                    id: 0x01,
                    offset: 0x40,
                    val0: 0x0000,
                },
                PciCapView {
                    id: 0x10,
                    offset: 0x50,
                    val0: 0x1011,
                },
                PciCapView {
                    id: 0x11,
                    offset: 0x60,
                    val0: 0x0003,
                },
            ],
        };
        write_pci_device_yaml(&mut w, &bridge_dev);
        let _ = writeln!(w, "  total_functions: 1");

        let _ = writeln!(w, "controllers:");
        let _ = writeln!(w, "  ehci:");
        let mut ehci_ports = [0u32; 15];
        ehci_ports[0] = 0x0000_1000;
        write_ehci_item_yaml(
            &mut w,
            &EhciSnapshot {
                bus: 0,
                dev: 29,
                func: 0,
                vendor_id: 0x8086,
                bar0: 0xA061_4000,
                caplen: 0x20,
                hciver: 0x0100,
                hcs: 0x0010_3206,
                hcc: 0x0000_6871,
                fladj: 0x20,
                legsup: 1,
                legctl: 0,
                usbcmd: 0x0008_0001,
                usbsts: 0x0000_0000,
                usbintr: 0,
                frindex: 0,
                dsseg: 0,
                cfgflg: 1,
                port_count: 1,
                portsc: ehci_ports,
            },
        );
        let _ = writeln!(w, "  xhci: []");
        let _ = writeln!(w, "  ohci:");
        let mut ohci_ports = [0u32; 15];
        ohci_ports[0] = 0x0000_0100;
        write_ohci_item_yaml(
            &mut w,
            &OhciSnapshot {
                bus: 0,
                dev: 4,
                func: 0,
                vendor_id: 0x10DE,
                bar0: 0xD348_0000,
                rev: 0x10,
                hc_control: 0x80,
                hc_cmd_sts: 0,
                rh_desc_a: 0x0200_0206,
                port_count: 1,
                portsc: ohci_ports,
            },
        );
        let _ = writeln!(w, "  ahci:");
        write_ahci_item_yaml(
            &mut w,
            &AhciSnapshot {
                bus: 0,
                dev: 31,
                func: 2,
                vendor_id: 0x8086,
                abar: 0xA081_6000,
                cap: 0xC334_FF03,
                ghc: 0x8000_0000,
                pi: 0x03,
                vs: 0x0001_0300,
            },
        );
        let _ = writeln!(w, "  nvme:");
        write_nvme_item_yaml(
            &mut w,
            &NvmeSnapshot {
                bus: 4,
                dev: 0,
                func: 0,
                vendor_id: 0x144D,
                bar0: 0xB010_0000,
                cap_lo: 0x0020_000F,
                cap_hi: 0x0001_0000,
                vs: 0x0001_0200,
                cc: 0x0046_0001,
                csts: 0x0000_0001,
            },
        );

        let yaml = core::str::from_utf8(w.as_bytes()).unwrap();
        assert!(yaml.contains("timestamp_efi: null\n"));
        assert!(yaml.contains("smbios: null\n"));
        assert!(yaml.contains("framebuffer: null\n"));
        assert!(yaml.contains("  cpuid_01h: null\n  isa_flags: []\n"));
        assert!(yaml.contains("      device_name: null\n      bars: []\n"));
        assert!(yaml.contains("      bridge:\n        primary_bus: \"0x00\"\n"));
        assert!(yaml.contains("          table_size: 4\n"));
        assert!(yaml.contains("  ehci:\n    - bdf: \"00:1D.0\"\n"));
        assert!(yaml.contains("  ohci:\n    - bdf: \"00:04.0\"\n"));
        assert!(yaml.contains("  ahci:\n    - bdf: \"00:1F.2\"\n"));
        assert!(yaml.contains("  nvme:\n    - bdf: \"04:00.0\"\n"));
        for line in yaml.lines() {
            assert!(!line.contains('\t'));
            assert_eq!(line.bytes().take_while(|&b| b == b' ').count() % 2, 0);
        }
    }
}
