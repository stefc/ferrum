//! Zero-copy `#![no_std]`-ACPI-Parser (0 externe Crates).
//!
//! Unterstützt `RSDP` v1 (`RSDT`, u. a. `A1181` 32-Bit-EFI) und v2+ (`XSDT`),
//! prüfsummen- und bounds-validiert:
//! - `MADT` (`APIC`): Local APIC, CPUs, I/O-APICs, ISOs, NMI-LINT, 64-Bit-LAPIC-Override
//! - `FADT` (`FACP`): SCI-IRQ, `PM1a/b_CNT`, `PM_TMR`, `RESET_REG`, `CENTURY`, `DSDT`-`\_S5_`
//! - `HPET`: MMIO-Basisadresse, Komparatoren, 64-Bit-Flag, `min_tick`
//! - `MCFG`: PCIe-ECAM-Segmente
//!
//! Alle Multi-Byte-Zugriffe erfolgen ausschließlich über `read_unaligned()` bzw.
//! `from_le_bytes()`, da ACPI-Strukturen beliebig ausgerichtet im Speicher liegen.

use crate::mm::sync::IrqSpinLock;

pub const MAX_ACPI_TABLES: usize = 24;
pub const MAX_MADT_CPUS: usize = 16;
pub const MAX_IOAPICS: usize = 4;
pub const MAX_ISOS: usize = 16;
pub const MAX_MCFG_SEGMENTS: usize = 4;
pub const MAX_DMAR_DRHDS: usize = 4;
pub const MAX_DMAR_RMRRS: usize = 4;
pub const MAX_DMAR_SCOPES: usize = 4;

const SDT_HEADER_LEN: usize = 36;
const RSDP_V1_LEN: usize = 20;
const RSDP_V2_LEN: usize = 36;
const MAX_TABLE_LEN: usize = 4 * 1024 * 1024; // 4 MiB Schutzdeckel gegen korrupte Längen

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AcpiAddrSpace {
    #[default]
    SystemMemory = 0,
    SystemIo = 1,
    Other(u8),
}

impl AcpiAddrSpace {
    #[inline]
    pub const fn from_raw(v: u8) -> Self {
        match v {
            0 => Self::SystemMemory,
            1 => Self::SystemIo,
            other => Self::Other(other),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AcpiGenericAddr {
    pub space: AcpiAddrSpace,
    pub bit_width: u8,
    pub bit_offset: u8,
    pub access_size: u8,
    pub address: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MadtCpu {
    #[allow(dead_code)]
    pub acpi_proc_id: u8,
    pub apic_id: u8,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MadtIoApic {
    pub id: u8,
    pub mmio_phys: u64,
    pub gsi_base: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MadtIso {
    pub bus: u8,
    pub source_irq: u8,
    pub gsi: u32,
    /// MPS INTI Flags: Bits 0..1 Polarity (`01`=ActiveHigh, `11`=ActiveLow),
    /// Bits 2..3 Trigger (`01`=Edge, `11`=Level).
    pub flags: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FadtInfo {
    pub present: bool,
    pub revision: u8,
    pub sci_irq: u16,
    pub pm1a_cnt_port: u32,
    pub pm1b_cnt_port: u32,
    pub pm_tmr_port: u32,
    pub pm_tmr_32bit: bool,
    pub reset_reg: Option<AcpiGenericAddr>,
    pub reset_value: u8,
    pub century_reg: u8,
    pub legacy_8042: bool,
    pub msi_supported: bool,
    /// Aus `DSDT` extrahierte `_S5_`-Sleep-Types für ACPI-Poweroff.
    pub s5_slp_typa: Option<u8>,
    pub s5_slp_typb: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HpetTableInfo {
    pub present: bool,
    pub mmio_phys: u64,
    pub comparator_count: u8,
    pub counter_64bit: bool,
    pub min_tick: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct McfgSegment {
    pub ecam_phys: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmarDrhdUnit {
    pub segment: u16,
    pub include_pci_all: bool,
    pub reg_base_phys: u64,
    /// Explizite PCI-Device-Scopes (`(bus << 8) | (dev << 3) | func`), relevant bei `include_pci_all == false`.
    pub scopes: [u16; MAX_DMAR_SCOPES],
    pub scope_count: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmarRmrrRegion {
    pub segment: u16,
    pub base_phys: u64,
    pub limit_phys: u64,
    /// Zugeordnete PCI-Device-Scopes (`(bus << 8) | (dev << 3) | func`).
    pub scopes: [u16; MAX_DMAR_SCOPES],
    pub scope_count: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmarInfo {
    pub present: bool,
    pub host_addr_width_bits: u8,
    pub intr_remap_supported: bool,
    pub x2apic_opt_out: bool,
    pub drhds: [DmarDrhdUnit; MAX_DMAR_DRHDS],
    pub drhd_count: usize,
    pub rmrrs: [DmarRmrrRegion; MAX_DMAR_RMRRS],
    pub rmrr_count: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AcpiInfo {
    pub valid: bool,
    pub rsdp_revision: u8,
    pub used_xsdt: bool,
    pub oem_id: [u8; 6],
    pub table_sigs: [[u8; 4]; MAX_ACPI_TABLES],
    pub table_count: usize,
    pub lapic_phys: u64,
    pub cpus: [MadtCpu; MAX_MADT_CPUS],
    pub cpu_count: usize,
    pub enabled_cpu_count: usize,
    pub ioapics: [MadtIoApic; MAX_IOAPICS],
    pub ioapic_count: usize,
    pub isos: [MadtIso; MAX_ISOS],
    pub iso_count: usize,
    pub nmi_lint: Option<(u8, u16)>,
    pub fadt: FadtInfo,
    pub hpet: HpetTableInfo,
    pub mcfg: [McfgSegment; MAX_MCFG_SEGMENTS],
    pub mcfg_count: usize,
    pub dmar: DmarInfo,
}

impl AcpiInfo {
    pub const fn empty() -> Self {
        Self {
            valid: false,
            rsdp_revision: 0,
            used_xsdt: false,
            oem_id: [0; 6],
            table_sigs: [[0; 4]; MAX_ACPI_TABLES],
            table_count: 0,
            lapic_phys: 0,
            cpus: [MadtCpu {
                acpi_proc_id: 0,
                apic_id: 0,
                enabled: false,
            }; MAX_MADT_CPUS],
            cpu_count: 0,
            enabled_cpu_count: 0,
            ioapics: [MadtIoApic {
                id: 0,
                mmio_phys: 0,
                gsi_base: 0,
            }; MAX_IOAPICS],
            ioapic_count: 0,
            isos: [MadtIso {
                bus: 0,
                source_irq: 0,
                gsi: 0,
                flags: 0,
            }; MAX_ISOS],
            iso_count: 0,
            nmi_lint: None,
            fadt: FadtInfo {
                present: false,
                revision: 0,
                sci_irq: 0,
                pm1a_cnt_port: 0,
                pm1b_cnt_port: 0,
                pm_tmr_port: 0,
                pm_tmr_32bit: false,
                reset_reg: None,
                reset_value: 0,
                century_reg: 0,
                legacy_8042: false,
                msi_supported: false,
                s5_slp_typa: None,
                s5_slp_typb: None,
            },
            hpet: HpetTableInfo {
                present: false,
                mmio_phys: 0,
                comparator_count: 0,
                counter_64bit: false,
                min_tick: 0,
            },
            mcfg: [McfgSegment {
                ecam_phys: 0,
                segment: 0,
                start_bus: 0,
                end_bus: 0,
            }; MAX_MCFG_SEGMENTS],
            mcfg_count: 0,
            dmar: DmarInfo {
                present: false,
                host_addr_width_bits: 0,
                intr_remap_supported: false,
                x2apic_opt_out: false,
                drhds: [DmarDrhdUnit {
                    segment: 0,
                    include_pci_all: false,
                    reg_base_phys: 0,
                    scopes: [0; MAX_DMAR_SCOPES],
                    scope_count: 0,
                }; MAX_DMAR_DRHDS],
                drhd_count: 0,
                rmrrs: [DmarRmrrRegion {
                    segment: 0,
                    base_phys: 0,
                    limit_phys: 0,
                    scopes: [0; MAX_DMAR_SCOPES],
                    scope_count: 0,
                }; MAX_DMAR_RMRRS],
                rmrr_count: 0,
            },
        }
    }
}

static ACPI_INFO: IrqSpinLock<AcpiInfo> = IrqSpinLock::new(AcpiInfo::empty());

/// Gibt die zuletzt durch [`init`] gespeicherte [`AcpiInfo`]-Momentaufnahme zurück.
pub fn info() -> AcpiInfo {
    *ACPI_INFO.lock()
}

/// Parst die ACPI-Tabellen auf Bare-Metal via `mm::ensure_mapped_wb` und schreibt
/// das Ergebnis ohne großes Stack-Return-Objekt direkt in `out` sowie `ACPI_INFO`.
#[inline(never)]
pub fn init_into(rsdp_addr: u64, out: &mut AcpiInfo) {
    *out = parse_tables(rsdp_addr);
    *ACPI_INFO.lock() = *out;
}

/// Parst die ACPI-Tabellen auf Bare-Metal via `mm::ensure_mapped_wb` und sichert
/// den zeigerfreien [`AcpiInfo`]-Snapshot global.
#[allow(dead_code)]
pub fn init(rsdp_addr: u64) -> AcpiInfo {
    let parsed = parse_tables(rsdp_addr);
    *ACPI_INFO.lock() = parsed;
    parsed
}

/// Parst die ACPI-Tabellen auf Bare-Metal über [`crate::mm::ensure_mapped_wb`].
pub fn parse_tables(rsdp_addr: u64) -> AcpiInfo {
    parse_tables_with_mapper(rsdp_addr, crate::mm::ensure_mapped_wb)
}

/// Prüft die 8-Bit-ACPI-Prüfsumme (`Summe mod 256 == 0`).
#[inline]
pub fn verify_acpi_checksum(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b)) == 0
}

#[inline]
fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    let s = bytes.get(off..end)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

#[inline]
fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let s = bytes.get(off..end)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn read_u64_le(bytes: &[u8], off: usize) -> Option<u64> {
    let end = off.checked_add(8)?;
    let s = bytes.get(off..end)?;
    Some(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_gas(bytes: &[u8], off: usize) -> Option<AcpiGenericAddr> {
    let end = off.checked_add(12)?;
    let s = bytes.get(off..end)?;
    Some(AcpiGenericAddr {
        space: AcpiAddrSpace::from_raw(s[0]),
        bit_width: s[1],
        bit_offset: s[2],
        access_size: s[3],
        address: u64::from_le_bytes([s[4], s[5], s[6], s[7], s[8], s[9], s[10], s[11]]),
    })
}

/// Erzeugt einen Byte-Slice aus einer physischen Adresse, nachdem `map_fn`
/// den Bereich erfolgreich abgebildet hat.
///
/// # Safety
/// `phys` muss (nach erfolgreichem `map_fn`) über eine 1:1-Abbildung lesbar sein.
#[inline]
unsafe fn map_and_slice<'a>(
    phys: u64,
    len: usize,
    map_fn: &mut impl FnMut(u64, u64) -> bool,
) -> Option<&'a [u8]> {
    if phys == 0 || len == 0 || len > MAX_TABLE_LEN {
        return None;
    }
    if !map_fn(phys, len as u64) {
        return None;
    }
    let ptr = crate::mm::phys_to_virt(phys) as *const u8;
    // SAFETY: Caller garantiert lesbares Direct-Physical-Map-Mapping durch `map_fn`.
    Some(unsafe { core::slice::from_raw_parts(ptr, len) })
}

/// Liest einen prüfsummengeprüften SDT-Block anhand seines Headers.
fn load_verified_sdt<'a>(phys: u64, map_fn: &mut impl FnMut(u64, u64) -> bool) -> Option<&'a [u8]> {
    let hdr = unsafe { map_and_slice(phys, SDT_HEADER_LEN, map_fn)? };
    let len = read_u32_le(hdr, 4)? as usize;
    if !(SDT_HEADER_LEN..=MAX_TABLE_LEN).contains(&len) {
        return None;
    }
    let full = unsafe { map_and_slice(phys, len, map_fn)? };
    if !verify_acpi_checksum(full) {
        return None;
    }
    Some(full)
}

/// Parst den ACPI-Baum ausgehend von `rsdp_addr` über den übergebenen `map_fn`-Callback.
///
/// Derselbe Parser läuft identisch auf Bare-Metal (`mm::ensure_mapped_wb`) und in
/// Host-Unit-Tests (auf synthetischen Byte-Arrays im Prozessspeicher).
pub fn parse_tables_with_mapper(
    rsdp_addr: u64,
    mut map_fn: impl FnMut(u64, u64) -> bool,
) -> AcpiInfo {
    let mut info = AcpiInfo::empty();
    let Some(rsdp_v1) = (unsafe { map_and_slice(rsdp_addr, RSDP_V1_LEN, &mut map_fn) }) else {
        return info;
    };
    if &rsdp_v1[0..8] != b"RSD PTR " || !verify_acpi_checksum(rsdp_v1) {
        return info;
    }

    info.oem_id.copy_from_slice(&rsdp_v1[9..15]);
    info.rsdp_revision = rsdp_v1[15];
    let rsdt_phys = read_u32_le(rsdp_v1, 16).unwrap_or(0) as u64;

    let mut xsdt_phys = 0u64;
    if info.rsdp_revision >= 2 {
        if let Some(rsdp_v2) = unsafe { map_and_slice(rsdp_addr, RSDP_V2_LEN, &mut map_fn) } {
            let ext_len = read_u32_le(rsdp_v2, 20).unwrap_or(0) as usize;
            if (RSDP_V2_LEN..=256).contains(&ext_len) {
                if let Some(full_rsdp) = unsafe { map_and_slice(rsdp_addr, ext_len, &mut map_fn) } {
                    if verify_acpi_checksum(full_rsdp) {
                        xsdt_phys = read_u64_le(full_rsdp, 24).unwrap_or(0);
                    }
                }
            }
        }
    }

    // Bevorzugt 64-Bit-XSDT (v2+), fällt sauber auf 32-Bit-RSDT (v1, A1181) zurück.
    let (root_table, is_xsdt) = if xsdt_phys != 0 {
        match load_verified_sdt(xsdt_phys, &mut map_fn) {
            Some(t) if &t[0..4] == b"XSDT" => (t, true),
            _ => match load_verified_sdt(rsdt_phys, &mut map_fn) {
                Some(t) if &t[0..4] == b"RSDT" => (t, false),
                _ => return info,
            },
        }
    } else {
        match load_verified_sdt(rsdt_phys, &mut map_fn) {
            Some(t) if &t[0..4] == b"RSDT" => (t, false),
            _ => return info,
        }
    };

    info.valid = true;
    info.used_xsdt = is_xsdt;

    let entry_size = if is_xsdt { 8usize } else { 4usize };
    let payload_len = root_table.len().saturating_sub(SDT_HEADER_LEN);
    let entry_count = payload_len / entry_size;

    for i in 0..entry_count {
        let off = SDT_HEADER_LEN + i * entry_size;
        let tbl_phys = if is_xsdt {
            match read_u64_le(root_table, off) {
                Some(v) => v,
                None => continue,
            }
        } else {
            match read_u32_le(root_table, off) {
                Some(v) => v as u64,
                None => continue,
            }
        };

        let Some(tbl) = load_verified_sdt(tbl_phys, &mut map_fn) else {
            continue;
        };
        let sig = [tbl[0], tbl[1], tbl[2], tbl[3]];
        if info.table_count < MAX_ACPI_TABLES {
            info.table_sigs[info.table_count] = sig;
            info.table_count += 1;
        }

        match &sig {
            b"APIC" => parse_madt(tbl, &mut info),
            b"FACP" => parse_fadt(tbl, &mut info, &mut map_fn),
            b"HPET" => parse_hpet(tbl, &mut info),
            b"MCFG" => parse_mcfg(tbl, &mut info),
            b"DMAR" => parse_dmar(tbl, &mut info),
            _ => {}
        }
    }

    info
}

fn parse_madt(tbl: &[u8], info: &mut AcpiInfo) {
    if tbl.len() < 44 {
        return;
    }
    if let Some(lapic) = read_u32_le(tbl, 36) {
        info.lapic_phys = lapic as u64;
    }

    let mut off = 44usize;
    while off + 2 <= tbl.len() {
        let entry_type = tbl[off];
        let rec_len = tbl[off + 1] as usize;
        if rec_len < 2 || off + rec_len > tbl.len() {
            break;
        }
        let rec = &tbl[off..off + rec_len];
        match entry_type {
            // Processor Local APIC
            0 if rec_len >= 8 => {
                let flags = read_u32_le(rec, 4).unwrap_or(0);
                let enabled = (flags & 0x3) != 0;
                if info.cpu_count < MAX_MADT_CPUS {
                    info.cpus[info.cpu_count] = MadtCpu {
                        acpi_proc_id: rec[2],
                        apic_id: rec[3],
                        enabled,
                    };
                    info.cpu_count += 1;
                }
                if enabled {
                    info.enabled_cpu_count += 1;
                }
            }
            // I/O APIC
            1 if rec_len >= 12 => {
                if info.ioapic_count < MAX_IOAPICS {
                    info.ioapics[info.ioapic_count] = MadtIoApic {
                        id: rec[2],
                        mmio_phys: read_u32_le(rec, 4).unwrap_or(0) as u64,
                        gsi_base: read_u32_le(rec, 8).unwrap_or(0),
                    };
                    info.ioapic_count += 1;
                }
            }
            // Interrupt Source Override (ISO)
            2 if rec_len >= 10 => {
                if info.iso_count < MAX_ISOS {
                    info.isos[info.iso_count] = MadtIso {
                        bus: rec[2],
                        source_irq: rec[3],
                        gsi: read_u32_le(rec, 4).unwrap_or(0),
                        flags: read_u16_le(rec, 8).unwrap_or(0),
                    };
                    info.iso_count += 1;
                }
            }
            // Local APIC NMI
            4 if rec_len >= 6 => {
                let flags = read_u16_le(rec, 3).unwrap_or(0);
                let lint = rec[5];
                info.nmi_lint = Some((lint, flags));
            }
            // 64-Bit Local APIC Address Override
            5 if rec_len >= 12 => {
                if let Some(addr64) = read_u64_le(rec, 4) {
                    if addr64 != 0 {
                        info.lapic_phys = addr64;
                    }
                }
            }
            _ => {}
        }
        off += rec_len;
    }
}

fn parse_fadt(tbl: &[u8], info: &mut AcpiInfo, map_fn: &mut impl FnMut(u64, u64) -> bool) {
    if tbl.len() < 80 {
        return;
    }
    let rev = tbl[8];
    let mut fadt = FadtInfo {
        present: true,
        revision: rev,
        sci_irq: read_u16_le(tbl, 46).unwrap_or(0),
        pm1a_cnt_port: read_u32_le(tbl, 64).unwrap_or(0),
        pm1b_cnt_port: read_u32_le(tbl, 68).unwrap_or(0),
        pm_tmr_port: read_u32_le(tbl, 76).unwrap_or(0),
        ..FadtInfo::default()
    };

    if tbl.len() >= 109 {
        fadt.century_reg = tbl[108];
    }
    if let Some(iapc) = read_u16_le(tbl, 109) {
        fadt.legacy_8042 = (iapc & (1 << 1)) != 0;
        fadt.msi_supported = (iapc & (1 << 3)) == 0;
    }
    let flags = read_u32_le(tbl, 112).unwrap_or(0);
    fadt.pm_tmr_32bit = (flags & (1 << 8)) != 0;
    let reset_sup = (flags & (1 << 10)) != 0;

    if tbl.len() >= 129 {
        if let Some(gas) = read_gas(tbl, 116) {
            if (reset_sup || gas.address != 0) && gas.address != 0 {
                fadt.reset_reg = Some(gas);
                fadt.reset_value = tbl[128];
            }
        }
    }

    let mut dsdt_phys = read_u32_le(tbl, 40).unwrap_or(0) as u64;
    if rev >= 2 && tbl.len() >= 244 {
        if let Some(x_dsdt) = read_u64_le(tbl, 140) {
            if x_dsdt != 0 {
                dsdt_phys = x_dsdt;
            }
        }
        if let Some(x_pm1a) = read_gas(tbl, 172) {
            if x_pm1a.address != 0 && x_pm1a.space == AcpiAddrSpace::SystemIo {
                fadt.pm1a_cnt_port = x_pm1a.address as u32;
            }
        }
        if let Some(x_pm1b) = read_gas(tbl, 184) {
            if x_pm1b.address != 0 && x_pm1b.space == AcpiAddrSpace::SystemIo {
                fadt.pm1b_cnt_port = x_pm1b.address as u32;
            }
        }
        if let Some(x_tmr) = read_gas(tbl, 208) {
            if x_tmr.address != 0 && x_tmr.space == AcpiAddrSpace::SystemIo {
                fadt.pm_tmr_port = x_tmr.address as u32;
            }
        }
    }

    if dsdt_phys != 0 {
        if let Some(dsdt) = load_verified_sdt(dsdt_phys, map_fn) {
            if &dsdt[0..4] == b"DSDT" && dsdt.len() > SDT_HEADER_LEN {
                if let Some((typa, typb)) = extract_s5_sleep_types(&dsdt[SDT_HEADER_LEN..]) {
                    fadt.s5_slp_typa = Some(typa);
                    fadt.s5_slp_typb = Some(typb);
                }
            }
        }
    }

    info.fadt = fadt;
}

fn parse_hpet(tbl: &[u8], info: &mut AcpiInfo) {
    if tbl.len() < 56 {
        return;
    }
    let Some(block_id) = read_u32_le(tbl, 36) else {
        return;
    };
    let Some(base_gas) = read_gas(tbl, 40) else {
        return;
    };
    let min_tick = read_u16_le(tbl, 53).unwrap_or(0);
    info.hpet = HpetTableInfo {
        present: base_gas.address != 0,
        mmio_phys: base_gas.address,
        comparator_count: ((block_id >> 8) & 0x1F) as u8 + 1,
        counter_64bit: (block_id & (1 << 13)) != 0,
        min_tick,
    };
}

fn parse_mcfg(tbl: &[u8], info: &mut AcpiInfo) {
    if tbl.len() < 44 {
        return;
    }
    let mut off = 44usize;
    while off + 16 <= tbl.len() && info.mcfg_count < MAX_MCFG_SEGMENTS {
        let Some(ecam_phys) = read_u64_le(tbl, off) else {
            break;
        };
        let segment = read_u16_le(tbl, off + 8).unwrap_or(0);
        let start_bus = tbl[off + 10];
        let end_bus = tbl[off + 11];
        info.mcfg[info.mcfg_count] = McfgSegment {
            ecam_phys,
            segment,
            start_bus,
            end_bus,
        };
        info.mcfg_count += 1;
        off += 16;
    }
}

/// Parst DMAR Device Scope Structures ab `scope_bytes` (`type 1 = PCI Endpoint`, `type 2 = PCI Sub-Hierarchy`).
fn parse_dmar_device_scopes(scope_bytes: &[u8]) -> ([u16; MAX_DMAR_SCOPES], u8) {
    let mut scopes = [0u16; MAX_DMAR_SCOPES];
    let mut count = 0usize;
    let mut off = 0usize;
    while off + 6 <= scope_bytes.len() && count < MAX_DMAR_SCOPES {
        let scope_type = scope_bytes[off];
        let scope_len = scope_bytes[off + 1] as usize;
        if scope_len < 6 || off + scope_len > scope_bytes.len() {
            break;
        }
        // Typ 1 (PCI Endpoint) oder Typ 2 (PCI Sub-Hierarchy): Start Bus @ +5, Path (dev, func) ab +6.
        if (scope_type == 1 || scope_type == 2) && scope_len >= 8 {
            let start_bus = scope_bytes[off + 5];
            let last_pair = off + scope_len - 2;
            let dev = scope_bytes[last_pair] & 0x1F;
            let func = scope_bytes[last_pair + 1] & 0x07;
            scopes[count] = ((start_bus as u16) << 8) | ((dev as u16) << 3) | (func as u16);
            count += 1;
        }
        off += scope_len;
    }
    (scopes, count as u8)
}

fn parse_dmar(tbl: &[u8], info: &mut AcpiInfo) {
    if tbl.len() < 48 {
        return;
    }
    let mut dmar = DmarInfo {
        present: true,
        host_addr_width_bits: tbl[36].wrapping_add(1),
        intr_remap_supported: (tbl[37] & 0x01) != 0,
        x2apic_opt_out: (tbl[37] & 0x02) != 0,
        drhds: [DmarDrhdUnit {
            segment: 0,
            include_pci_all: false,
            reg_base_phys: 0,
            scopes: [0; MAX_DMAR_SCOPES],
            scope_count: 0,
        }; MAX_DMAR_DRHDS],
        drhd_count: 0,
        rmrrs: [DmarRmrrRegion {
            segment: 0,
            base_phys: 0,
            limit_phys: 0,
            scopes: [0; MAX_DMAR_SCOPES],
            scope_count: 0,
        }; MAX_DMAR_RMRRS],
        rmrr_count: 0,
    };

    let mut off = 48usize;
    while off + 4 <= tbl.len() {
        let Some(stype) = read_u16_le(tbl, off) else {
            break;
        };
        let Some(slen_u16) = read_u16_le(tbl, off + 2) else {
            break;
        };
        let slen = slen_u16 as usize;
        if slen < 4 || off + slen > tbl.len() {
            break;
        }
        match stype {
            // DRHD (DMA Remapping Hardware Unit Definition)
            0 if slen >= 16 && dmar.drhd_count < MAX_DMAR_DRHDS => {
                let dflags = tbl[off + 4];
                let segment = read_u16_le(tbl, off + 6).unwrap_or(0);
                let reg_base_phys = read_u64_le(tbl, off + 8).unwrap_or(0);
                let (scopes, scope_count) = if slen > 16 {
                    parse_dmar_device_scopes(&tbl[off + 16..off + slen])
                } else {
                    ([0; MAX_DMAR_SCOPES], 0)
                };
                if reg_base_phys != 0 {
                    dmar.drhds[dmar.drhd_count] = DmarDrhdUnit {
                        segment,
                        include_pci_all: (dflags & 0x01) != 0,
                        reg_base_phys,
                        scopes,
                        scope_count,
                    };
                    dmar.drhd_count += 1;
                }
            }
            // RMRR (Reserved Memory Region Reporting)
            1 if slen >= 24 => {
                let segment = read_u16_le(tbl, off + 6).unwrap_or(0);
                let base_phys = read_u64_le(tbl, off + 8).unwrap_or(0);
                let limit_phys = read_u64_le(tbl, off + 16).unwrap_or(0);
                let (scopes, scope_count) = if slen > 24 {
                    parse_dmar_device_scopes(&tbl[off + 24..off + slen])
                } else {
                    ([0; MAX_DMAR_SCOPES], 0)
                };
                if dmar.rmrr_count < MAX_DMAR_RMRRS && limit_phys >= base_phys && limit_phys != 0 {
                    dmar.rmrrs[dmar.rmrr_count] = DmarRmrrRegion {
                        segment,
                        base_phys,
                        limit_phys,
                        scopes,
                        scope_count,
                    };
                }
                dmar.rmrr_count = dmar.rmrr_count.saturating_add(1);
            }
            _ => {}
        }
        off += slen;
    }

    info.dmar = dmar;
}

/// Liest rein lesend `DRHD.GSTS.TES` (`Bit 31` an Offset `+0x1C`) für alle erkannten
/// Intel-VT-d-Einheiten und liefert eine Bitmaske der nach `ExitBootServices()` noch
/// aktiven DMA-Translations-Einheiten zurück.
#[cfg_attr(
    not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )),
    allow(dead_code)
)]
pub fn probe_dmar_live_tes(dmar: &DmarInfo) -> u8 {
    if !dmar.present {
        return 0;
    }
    #[cfg_attr(
        not(all(target_arch = "x86_64", target_os = "none")),
        allow(unused_mut)
    )]
    let mut mask = 0u8;
    for (i, unit) in dmar.drhds[..dmar.drhd_count].iter().enumerate() {
        if i >= 8 || unit.reg_base_phys < 0x1000 {
            continue;
        }
        if crate::mm::map_mmio_uc(unit.reg_base_phys, 0x1000) {
            #[cfg(all(target_arch = "x86_64", target_os = "none"))]
            {
                let gsts = unsafe {
                    core::ptr::read_volatile(
                        crate::mm::phys_to_virt(unit.reg_base_phys + 0x1C) as *const u32
                    )
                };
                if (gsts & (1u32 << 31)) != 0 {
                    mask |= 1u8 << i;
                }
            }
        }
    }
    mask
}

/// Liest einen AML-Integer-Eintrag (`ZeroOp`, `OneOp`, `Byte/Word/DWord/QWordPrefix`).
fn read_aml_int(data: &[u8]) -> Option<(u8, usize)> {
    let op = *data.first()?;
    match op {
        0x00 => Some((0, 1)), // ZeroOp
        0x01 => Some((1, 1)), // OneOp
        0x0A => Some((*data.get(1)?, 2)),
        0x0B => {
            let v = read_u16_le(data, 1)?;
            Some((v as u8, 3))
        }
        0x0C => {
            let v = read_u32_le(data, 1)?;
            Some((v as u8, 5))
        }
        0x0E => {
            let v = read_u64_le(data, 1)?;
            Some((v as u8, 9))
        }
        _ => None,
    }
}

/// Kompakter AML-Byte-Scanner für `\_S5_` in `DSDT` (liefert `(SLP_TYPa, SLP_TYPb)`).
pub fn extract_s5_sleep_types(aml: &[u8]) -> Option<(u8, u8)> {
    let mut i = 0usize;
    while i + 4 < aml.len() {
        if &aml[i..i + 4] == b"_S5_" {
            // Optionales `NameOp` (`0x08`) mit optionalem Root-Prefix (`b'\\'`).
            let name_ok = (i >= 1 && aml[i - 1] == 0x08)
                || (i >= 2 && aml[i - 1] == b'\\' && aml[i - 2] == 0x08)
                || (i >= 1 && aml[i - 1] == b'\\');
            if !name_ok {
                i += 1;
                continue;
            }
            let mut pos = i + 4;
            if aml.get(pos).copied() != Some(0x12) {
                i += 1;
                continue;
            }
            pos += 1; // PackageOp überspringen
            let lead = *aml.get(pos)?;
            let pkg_len_bytes = 1 + ((lead >> 6) as usize);
            pos = pos.checked_add(pkg_len_bytes)?;
            let num_elements = *aml.get(pos)?;
            pos += 1;
            if num_elements < 2 {
                i += 1;
                continue;
            }
            let (typa, used_a) = read_aml_int(aml.get(pos..)?)?;
            pos = pos.checked_add(used_a)?;
            let (typb, _) = read_aml_int(aml.get(pos..)?)?;
            return Some((typa, typb));
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn set_checksum(buf: &mut [u8], off: usize) {
        buf[off] = 0;
        let sum = buf.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
        buf[off] = sum.wrapping_neg();
        assert!(verify_acpi_checksum(buf));
    }

    fn make_sdt_header(sig: &[u8; 4], body: &[u8], revision: u8) -> Vec<u8> {
        let len = SDT_HEADER_LEN + body.len();
        let mut out = vec![0u8; len];
        out[0..4].copy_from_slice(sig);
        out[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        out[8] = revision;
        out[10..16].copy_from_slice(b"FERRUM");
        out[SDT_HEADER_LEN..].copy_from_slice(body);
        set_checksum(&mut out, 9);
        out
    }

    fn leak_box_addr(v: Vec<u8>) -> (u64, alloc::boxed::Box<[u8]>) {
        let boxed = v.into_boxed_slice();
        let addr = boxed.as_ptr() as usize as u64;
        (addr, boxed)
    }

    #[test]
    fn parses_xsdt_madt_fadt_hpet_mcfg_and_s5() {
        // MADT mit 4 CPUs (3 aktiv, 1 deaktiviert), 1 IOAPIC, 2 ISOs, NMI-LINT und 64-Bit-LAPIC-Override.
        let mut madt_body = Vec::new();
        madt_body.extend_from_slice(&0xFEE0_0000u32.to_le_bytes()); // LAPIC
        madt_body.extend_from_slice(&1u32.to_le_bytes()); // Flags
        for (i, enabled) in [(0u8, 1u32), (1, 1), (2, 1), (3, 0)] {
            madt_body.extend_from_slice(&[0, 8, i, i]);
            madt_body.extend_from_slice(&enabled.to_le_bytes());
        }
        // IOAPIC
        madt_body.extend_from_slice(&[1, 12, 0, 0]);
        madt_body.extend_from_slice(&0xFEC0_0000u32.to_le_bytes());
        madt_body.extend_from_slice(&0u32.to_le_bytes());
        // ISO IRQ0 -> GSI2
        madt_body.extend_from_slice(&[2, 10, 0, 0]);
        madt_body.extend_from_slice(&2u32.to_le_bytes());
        madt_body.extend_from_slice(&0u16.to_le_bytes());
        // ISO IRQ9 -> GSI9 ActiveLow/Level
        madt_body.extend_from_slice(&[2, 10, 0, 9]);
        madt_body.extend_from_slice(&9u32.to_le_bytes());
        madt_body.extend_from_slice(&0x000Fu16.to_le_bytes());
        // Local APIC NMI (LINT1)
        madt_body.extend_from_slice(&[4, 6, 0xFF, 0x05, 0x00, 1]);
        // 64-Bit LAPIC Override
        madt_body.extend_from_slice(&[5, 12, 0, 0]);
        madt_body.extend_from_slice(&0x0000_0000_FEE0_0000u64.to_le_bytes());
        let (madt_addr, _madt) = leak_box_addr(make_sdt_header(b"APIC", &madt_body, 3));

        // DSDT mit `\_S5_ = Package(4) { 0x05, 0x05, 0, 0 }`
        let dsdt_aml = [
            0x08u8, b'\\', b'_', b'S', b'5', b'_', 0x12, 0x07, 0x04, 0x0A, 5, 0x0A, 5, 0x00, 0x00,
        ];
        let (dsdt_addr, _dsdt) = leak_box_addr(make_sdt_header(b"DSDT", &dsdt_aml, 2));

        // FADT (v5, 268 Bytes)
        let mut fadt_body = vec![0u8; 268 - SDT_HEADER_LEN];
        fadt_body[46 - SDT_HEADER_LEN..48 - SDT_HEADER_LEN].copy_from_slice(&9u16.to_le_bytes());
        fadt_body[64 - SDT_HEADER_LEN..68 - SDT_HEADER_LEN]
            .copy_from_slice(&0x0604u32.to_le_bytes());
        fadt_body[76 - SDT_HEADER_LEN..80 - SDT_HEADER_LEN]
            .copy_from_slice(&0x0608u32.to_le_bytes());
        fadt_body[108 - SDT_HEADER_LEN] = 0x32; // Century Reg
        fadt_body[109 - SDT_HEADER_LEN..111 - SDT_HEADER_LEN]
            .copy_from_slice(&0x0002u16.to_le_bytes()); // 8042 + MSI ok
                                                        // Flags: TMR_VAL_EXT (Bit 8) | RESET_REG_SUP (Bit 10)
        fadt_body[112 - SDT_HEADER_LEN..116 - SDT_HEADER_LEN]
            .copy_from_slice(&((1u32 << 8) | (1u32 << 10)).to_le_bytes());
        // RESET_REG: SystemIo 0x0CF9
        fadt_body[116 - SDT_HEADER_LEN..120 - SDT_HEADER_LEN].copy_from_slice(&[1, 8, 0, 1]);
        fadt_body[120 - SDT_HEADER_LEN..128 - SDT_HEADER_LEN]
            .copy_from_slice(&0x0CF9u64.to_le_bytes());
        fadt_body[128 - SDT_HEADER_LEN] = 0x06;
        // X_DSDT
        fadt_body[140 - SDT_HEADER_LEN..148 - SDT_HEADER_LEN]
            .copy_from_slice(&dsdt_addr.to_le_bytes());
        let (fadt_addr, _fadt) = leak_box_addr(make_sdt_header(b"FACP", &fadt_body, 5));

        // HPET
        let mut hpet_body = vec![0u8; 56 - SDT_HEADER_LEN];
        // 3 Komparatoren (field=2) + 64-Bit-Flag (Bit 13)
        let hpet_id = (2u32 << 8) | (1u32 << 13);
        hpet_body[0..4].copy_from_slice(&hpet_id.to_le_bytes());
        hpet_body[4..8].copy_from_slice(&[0, 64, 0, 0]);
        hpet_body[8..16].copy_from_slice(&0xFED0_0000u64.to_le_bytes());
        hpet_body[17..19].copy_from_slice(&128u16.to_le_bytes());
        let (hpet_addr, _hpet) = leak_box_addr(make_sdt_header(b"HPET", &hpet_body, 1));

        // MCFG
        let mut mcfg_body = vec![0u8; 8 + 16];
        mcfg_body[8..16].copy_from_slice(&0xB000_0000u64.to_le_bytes());
        mcfg_body[16..18].copy_from_slice(&0u16.to_le_bytes());
        mcfg_body[18] = 0;
        mcfg_body[19] = 255;
        let (mcfg_addr, _mcfg) = leak_box_addr(make_sdt_header(b"MCFG", &mcfg_body, 1));

        // XSDT
        let mut xsdt_body = Vec::new();
        for addr in [madt_addr, fadt_addr, hpet_addr, mcfg_addr] {
            xsdt_body.extend_from_slice(&addr.to_le_bytes());
        }
        let (xsdt_addr, _xsdt) = leak_box_addr(make_sdt_header(b"XSDT", &xsdt_body, 1));

        // RSDP v2
        let mut rsdp = vec![0u8; RSDP_V2_LEN];
        rsdp[0..8].copy_from_slice(b"RSD PTR ");
        rsdp[9..15].copy_from_slice(b"FERRUM");
        rsdp[15] = 2;
        rsdp[20..24].copy_from_slice(&(RSDP_V2_LEN as u32).to_le_bytes());
        rsdp[24..32].copy_from_slice(&xsdt_addr.to_le_bytes());
        let sum1 = rsdp[..RSDP_V1_LEN]
            .iter()
            .fold(0u8, |a, &b| a.wrapping_add(b));
        rsdp[8] = sum1.wrapping_neg();
        set_checksum(&mut rsdp, 32);
        let (rsdp_addr, _rsdp) = leak_box_addr(rsdp);

        let info = parse_tables_with_mapper(rsdp_addr, |_, _| true);
        assert!(info.valid);
        assert!(info.used_xsdt);
        assert_eq!(info.rsdp_revision, 2);
        assert_eq!(&info.oem_id, b"FERRUM");
        assert_eq!(info.table_count, 4);
        assert_eq!(info.lapic_phys, 0xFEE0_0000);
        assert_eq!(info.cpu_count, 4);
        assert_eq!(info.enabled_cpu_count, 3);
        assert_eq!(info.ioapic_count, 1);
        assert_eq!(info.ioapics[0].mmio_phys, 0xFEC0_0000);
        assert_eq!(info.iso_count, 2);
        assert_eq!(info.isos[0].gsi, 2);
        assert_eq!(info.isos[1].flags, 0x000F);
        assert_eq!(info.nmi_lint, Some((1, 0x0005)));

        assert!(info.fadt.present);
        assert_eq!(info.fadt.sci_irq, 9);
        assert_eq!(info.fadt.pm1a_cnt_port, 0x0604);
        assert_eq!(info.fadt.pm_tmr_port, 0x0608);
        assert!(info.fadt.pm_tmr_32bit);
        assert_eq!(info.fadt.century_reg, 0x32);
        assert!(info.fadt.legacy_8042);
        assert!(info.fadt.msi_supported);
        assert_eq!(info.fadt.reset_value, 0x06);
        assert_eq!(info.fadt.reset_reg.unwrap().address, 0x0CF9);
        assert_eq!(info.fadt.s5_slp_typa, Some(5));
        assert_eq!(info.fadt.s5_slp_typb, Some(5));

        assert!(info.hpet.present);
        assert_eq!(info.hpet.mmio_phys, 0xFED0_0000);
        assert_eq!(info.hpet.comparator_count, 3);
        assert!(info.hpet.counter_64bit);
        assert_eq!(info.hpet.min_tick, 128);

        assert_eq!(info.mcfg_count, 1);
        assert_eq!(info.mcfg[0].ecam_phys, 0xB000_0000);
        assert_eq!(info.mcfg[0].end_bus, 255);
    }

    #[test]
    fn falls_back_to_rsdt_v1_and_rejects_bad_checksum() {
        let mut madt_body = Vec::new();
        madt_body.extend_from_slice(&0xFEE0_0000u32.to_le_bytes());
        madt_body.extend_from_slice(&0u32.to_le_bytes());
        madt_body.extend_from_slice(&[0, 8, 0, 0, 1, 0, 0, 0]);
        let (madt_addr, _madt) = leak_box_addr(make_sdt_header(b"APIC", &madt_body, 1));

        // Tabelle mit korrupter Prüfsumme darf nicht akzeptiert werden.
        let mut bad_hpet = make_sdt_header(b"HPET", &vec![0u8; 20], 1);
        bad_hpet[9] = bad_hpet[9].wrapping_add(1);
        let (bad_hpet_addr, _bad_hpet) = leak_box_addr(bad_hpet);

        let mut rsdt_body = Vec::new();
        rsdt_body.extend_from_slice(&(madt_addr as u32).to_le_bytes());
        rsdt_body.extend_from_slice(&(bad_hpet_addr as u32).to_le_bytes());
        // Auf 64-Bit-Hosts können Heap-Adressen >= 4 GiB sein → u32-Truncation nur testen,
        // wenn wir im 32-Bit-Raum liegen; alternativ direkt RSDT-Prüfung mit eigenem Test-Puffer.
        let fits_32bit = (madt_addr >> 32) == 0 && (bad_hpet_addr >> 32) == 0;
        let (rsdt_addr, _rsdt) = leak_box_addr(make_sdt_header(b"RSDT", &rsdt_body, 1));

        let mut rsdp_v1 = vec![0u8; RSDP_V1_LEN];
        rsdp_v1[0..8].copy_from_slice(b"RSD PTR ");
        rsdp_v1[9..15].copy_from_slice(b"APPLE ");
        rsdp_v1[15] = 0; // ACPI 1.0
        rsdp_v1[16..20].copy_from_slice(&(rsdt_addr as u32).to_le_bytes());
        set_checksum(&mut rsdp_v1, 8);
        let (rsdp_addr, _rsdp) = leak_box_addr(rsdp_v1.clone());

        if fits_32bit && (rsdt_addr >> 32) == 0 {
            let info = parse_tables_with_mapper(rsdp_addr, |_, _| true);
            assert!(info.valid);
            assert!(!info.used_xsdt);
            assert_eq!(info.rsdp_revision, 0);
            assert_eq!(info.table_count, 1); // bad_hpet verworfen
            assert_eq!(info.enabled_cpu_count, 1);
            assert!(!info.hpet.present);
        } else {
            // 64-Bit-Host: verifiziere mindestens die korrupte RSDP-Ablehnung und Checksummenprüfung.
            assert!(!verify_acpi_checksum(&_bad_hpet));
        }

        // Korrupte RSDP-Prüfsumme wird immer sauber abgelehnt.
        rsdp_v1[8] = rsdp_v1[8].wrapping_add(1);
        let (bad_rsdp_addr, _bad_rsdp) = leak_box_addr(rsdp_v1);
        let bad_info = parse_tables_with_mapper(bad_rsdp_addr, |_, _| true);
        assert!(!bad_info.valid);
    }

    #[test]
    fn parses_dmar_drhd_and_rmrr_entries() {
        let mut dmar_body = vec![0u8; 48 - SDT_HEADER_LEN];
        dmar_body[0] = 38; // HAW = 39 bits (width - 1)
        dmar_body[1] = 0x01; // INTR_REMAP

        // DRHD (16 Bytes): type=0, len=16, flags=1 (INCLUDE_PCI_ALL), rsvd=0, seg=0, base=0xFED9_0000
        dmar_body.extend_from_slice(&0u16.to_le_bytes());
        dmar_body.extend_from_slice(&16u16.to_le_bytes());
        dmar_body.push(0x01);
        dmar_body.push(0x00);
        dmar_body.extend_from_slice(&0u16.to_le_bytes());
        dmar_body.extend_from_slice(&0xFED9_0000u64.to_le_bytes());

        // RMRR (24 Bytes): type=1, len=24
        dmar_body.extend_from_slice(&1u16.to_le_bytes());
        dmar_body.extend_from_slice(&24u16.to_le_bytes());
        dmar_body.extend_from_slice(&[0u8; 20]);

        let dmar_tbl = make_sdt_header(b"DMAR", &dmar_body, 1);
        let mut info = AcpiInfo::empty();
        parse_dmar(&dmar_tbl, &mut info);

        assert!(info.dmar.present);
        assert_eq!(info.dmar.host_addr_width_bits, 39);
        assert!(info.dmar.intr_remap_supported);
        assert_eq!(info.dmar.drhd_count, 1);
        assert_eq!(info.dmar.drhds[0].reg_base_phys, 0xFED9_0000);
        assert!(info.dmar.drhds[0].include_pci_all);
        assert_eq!(info.dmar.rmrr_count, 1);
    }

    #[test]
    fn parses_real_macbook_dmar_drhd_and_rmrr_scopes_a1278_a1425_a1502() {
        let cases = [
            // (haw_minus_1, flags, rmrr_base, rmrr_limit, bus)
            (35u8, 0x01u8, 0x8B80_0000u64, 0x8F9F_FFFFu64, 0u8), // A1278 36b
            (35u8, 0x01u8, 0x8980_0000u64, 0x8F9F_FFFFu64, 0u8), // A1425 36b
            (38u8, 0x03u8, 0x8B80_0000u64, 0x8FFF_FFFFu64, 4u8), // A1502 39b + X2APIC_OPT_OUT + Bus 04
        ];
        for (haw_m1, flags, rbase, rlimit, bus) in cases {
            let mut body = vec![0u8; 48 - SDT_HEADER_LEN];
            body[0] = haw_m1;
            body[1] = flags;

            // DRHD #0 (iGPU 00:02.0, include_all = 0, len = 16 + 8 = 24)
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&24u16.to_le_bytes());
            body.push(0x00); // include_all = 0
            body.push(0x00);
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&0xFED9_0000u64.to_le_bytes());
            // Device Scope: type=1 (PCI Endpoint), len=8, rsvd=0, enum=0, start_bus=0, dev=2, func=0
            body.extend_from_slice(&[1, 8, 0, 0, 0, 0, 2, 0]);

            // DRHD #1 (include_all = 1 @ 0xFED91000)
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&16u16.to_le_bytes());
            body.push(0x01);
            body.push(0x00);
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&0xFED9_1000u64.to_le_bytes());

            // RMRR (len = 24 + 8 = 32) mit PCI-Scope (bus, dev=0x14, func=0)
            body.extend_from_slice(&1u16.to_le_bytes());
            body.extend_from_slice(&32u16.to_le_bytes());
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&rbase.to_le_bytes());
            body.extend_from_slice(&rlimit.to_le_bytes());
            body.extend_from_slice(&[1, 8, 0, 0, 0, bus, 0x14, 0]);

            let tbl = make_sdt_header(b"DMAR", &body, 1);
            let mut info = AcpiInfo::empty();
            parse_dmar(&tbl, &mut info);

            assert!(info.dmar.present);
            assert_eq!(info.dmar.host_addr_width_bits, haw_m1 + 1);
            assert!(info.dmar.intr_remap_supported);
            assert_eq!(info.dmar.x2apic_opt_out, (flags & 0x02) != 0);
            assert_eq!(info.dmar.drhd_count, 2);
            assert!(!info.dmar.drhds[0].include_pci_all);
            assert_eq!(info.dmar.drhds[0].scope_count, 1);
            assert_eq!(info.dmar.drhds[0].scopes[0], 0x0010); // 00:02.0
            assert!(info.dmar.drhds[1].include_pci_all);
            assert_eq!(info.dmar.drhds[1].reg_base_phys, 0xFED9_1000);
            assert_eq!(info.dmar.rmrr_count, 1);
            assert_eq!(info.dmar.rmrrs[0].base_phys, rbase);
            assert_eq!(info.dmar.rmrrs[0].limit_phys, rlimit);
            assert_eq!(info.dmar.rmrrs[0].scope_count, 1);
            assert_eq!(
                info.dmar.rmrrs[0].scopes[0],
                ((bus as u16) << 8) | (0x14u16 << 3)
            );
        }
    }
}
