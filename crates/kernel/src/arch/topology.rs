//! Generationssichere CPU-/SMT-Topologie-Erkennung (`CPUID.0BH` + `01H`/`04H`-Fallback).
//!
//! Ersetzt starre APIC-ID-XOR-Heuristiken, da Apple-EFIs APIC-IDs je nach Generation als
//! `0, 1, 2, 3` oder `0, 2, 4, 6` vergeben:
//! - **Ab Sandy/Ivy Bridge (`A1278`..`A1708`):** `CPUID.0BH` (`LevelType 1 = SMT`, `LevelType 2 = Core`).
//! - **Core 2 Duo (`A1181`):** Fallback über `CPUID.01H` (`HTT`, `EBX[23:16]`) + `CPUID.04H.0:EAX[31:26]`.

use crate::arch::acpi::AcpiInfo;
use crate::mm::sync::IrqSpinLock;

/// Maximale Anzahl gleichzeitig verwalteter logischer CPU-Threads (`BSP + AP1..AP7`).
pub const MAX_LOGICAL_CPUS: usize = 8;

/// Topologie-Eintrag eines einzelnen logischen CPU-Threads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTopoEntry {
    pub apic_id: u32,
    pub pkg_id: u32,
    pub phys_core_id: u32,
    pub smt_thread_id: u32,
    /// Bitmaske aller logischen Indizes (`0..logical_count`), die denselben physischen Kern teilen (inkl. self).
    pub smt_siblings_mask: u32,
    pub logical_idx: u8,
    pub enabled: bool,
}

/// Zusammengefasste CPU-/Hyper-Threading-Topologie des Systems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopologyInfo {
    pub entries: [CpuTopoEntry; MAX_LOGICAL_CPUS],
    pub logical_count: usize,
    pub phys_core_count: usize,
    pub smt_enabled: bool,
    pub smt_shift: u8,
    pub core_shift: u8,
    pub used_leaf_0b: bool,
}

impl TopologyInfo {
    pub const fn single_core(bsp_apic_id: u32) -> Self {
        let mut entries = [CpuTopoEntry {
            apic_id: 0,
            pkg_id: 0,
            phys_core_id: 0,
            smt_thread_id: 0,
            smt_siblings_mask: 0,
            logical_idx: 0,
            enabled: false,
        }; MAX_LOGICAL_CPUS];
        entries[0] = CpuTopoEntry {
            apic_id: bsp_apic_id,
            pkg_id: 0,
            phys_core_id: 0,
            smt_thread_id: 0,
            smt_siblings_mask: 1,
            logical_idx: 0,
            enabled: true,
        };
        Self {
            entries,
            logical_count: 1,
            phys_core_count: 1,
            smt_enabled: false,
            smt_shift: 0,
            core_shift: 0,
            used_leaf_0b: false,
        }
    }

    /// Liefert die `smt_siblings_mask` eines logischen Thread-Index (`1 << cpu` bei Unbekannt).
    #[inline]
    pub const fn siblings_mask_of(&self, logical_idx: usize) -> u32 {
        if logical_idx < self.logical_count {
            self.entries[logical_idx].smt_siblings_mask
        } else if logical_idx < MAX_LOGICAL_CPUS {
            1u32 << logical_idx
        } else {
            0
        }
    }

    /// Findet den logischen Index zu einer gegebenen Hardware-APIC-ID.
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn logical_idx_for_apic_id(&self, apic_id: u32) -> Option<usize> {
        self.entries[..self.logical_count]
            .iter()
            .position(|e| e.enabled && e.apic_id == apic_id)
    }

    /// Liefert die Hardware-APIC-ID zu einem logischen Index.
    #[inline]
    pub fn apic_id_of(&self, logical_idx: usize) -> Option<u32> {
        if logical_idx < self.logical_count && self.entries[logical_idx].enabled {
            Some(self.entries[logical_idx].apic_id)
        } else {
            None
        }
    }
}

static TOPOLOGY: IrqSpinLock<TopologyInfo> = IrqSpinLock::new(TopologyInfo::single_core(0));

/// Speichert die ermittelte Systemtopologie global.
pub fn set_topology(info: TopologyInfo) {
    *TOPOLOGY.lock() = info;
}

/// Liefert eine Kopie der aktuellen Systemtopologie.
#[inline]
pub fn topology() -> TopologyInfo {
    *TOPOLOGY.lock()
}

/// Berechnet `ceil(log2(val))` rein integer-basiert (`0` für `val <= 1`).
#[inline]
pub const fn ceil_log2_u32(val: u32) -> u8 {
    if val <= 1 {
        return 0;
    }
    let mut n = val - 1;
    let mut bits = 0u8;
    while n > 0 {
        bits += 1;
        n >>= 1;
    }
    bits
}

/// Dekodiert `(smt_shift, core_shift)` aus `CPUID.0BH`-Subleaves `(eax, ebx, ecx)`.
///
/// Gibt `None` zurück, wenn Subleaf 0 `EBX == 0` liefert (z. B. `A1181` Core 2 Duo).
pub fn decode_shifts_from_leaf_0b(subleaves: &[(u32, u32, u32)]) -> Option<(u8, u8)> {
    let first = subleaves.first()?;
    if first.1 == 0 {
        return None;
    }
    let mut smt_shift = 0u8;
    let mut core_shift = 0u8;
    let mut saw_smt = false;
    let mut saw_core = false;
    for &(eax, ebx, ecx) in subleaves {
        let level_type = (ecx >> 8) & 0xFF;
        if level_type == 0 && ebx == 0 {
            break;
        }
        let shift = (eax & 0x1F) as u8;
        match level_type {
            1 => {
                smt_shift = shift;
                saw_smt = true;
            }
            2 => {
                core_shift = shift;
                saw_core = true;
            }
            _ => {}
        }
    }
    if !saw_smt && !saw_core {
        return None;
    }
    if saw_core && core_shift < smt_shift {
        core_shift = smt_shift;
    }
    Some((smt_shift, core_shift))
}

/// Fallback für ältere Intel-CPUs ohne gültiges Leaf `0x0B` (`A1181` Core 2 Duo).
pub const fn decode_shifts_from_legacy_01_04(
    leaf1_ebx: u32,
    leaf1_edx: u32,
    leaf4_eax: u32,
    has_leaf4: bool,
) -> (u8, u8) {
    let htt = (leaf1_edx & (1 << 28)) != 0;
    let max_logical = if htt {
        let l = (leaf1_ebx >> 16) & 0xFF;
        if l == 0 {
            1
        } else {
            l
        }
    } else {
        1
    };
    let max_cores = if has_leaf4 {
        ((leaf4_eax >> 26) & 0x3F) + 1
    } else {
        1
    };
    let threads_per_core = if htt && max_logical > max_cores {
        let t = max_logical / max_cores;
        if t == 0 {
            1
        } else {
            t
        }
    } else {
        1
    };
    let smt_shift = ceil_log2_u32(threads_per_core);
    let max_span = if max_logical > max_cores {
        max_logical
    } else {
        max_cores
    };
    let core_shift = ceil_log2_u32(max_span);
    (smt_shift, core_shift)
}

/// Baut die vollständige [`TopologyInfo`] aus einer Liste aktivierter APIC-IDs.
///
/// Garantiert, dass `bsp_apic_id` stets `logical_idx == 0` erhält (unabhängig von der
/// MADT-Reihenfolge).
pub fn build_topology(
    apic_ids: &[u32],
    bsp_apic_id: u32,
    smt_shift: u8,
    core_shift: u8,
    used_leaf_0b: bool,
) -> TopologyInfo {
    let mut ordered = [0u32; MAX_LOGICAL_CPUS];
    let mut count = 0usize;
    ordered[0] = bsp_apic_id;
    count += 1;

    for &id in apic_ids {
        if id == bsp_apic_id {
            continue;
        }
        if ordered[..count].contains(&id) {
            continue;
        }
        if count >= MAX_LOGICAL_CPUS {
            break;
        }
        ordered[count] = id;
        count += 1;
    }

    let eff_smt_shift = smt_shift.min(31);
    let eff_core_shift = core_shift.max(eff_smt_shift).min(31);
    let smt_mask = if eff_smt_shift == 0 {
        0
    } else {
        (1u32 << eff_smt_shift) - 1
    };
    let core_bits = eff_core_shift.saturating_sub(eff_smt_shift);

    let mut info = TopologyInfo::single_core(bsp_apic_id);
    info.logical_count = count;
    info.smt_shift = eff_smt_shift;
    info.core_shift = eff_core_shift;
    info.used_leaf_0b = used_leaf_0b;

    for (i, &apic_id) in ordered[..count].iter().enumerate() {
        let smt_thread_id = apic_id & smt_mask;
        let phys_core_id = if core_bits == 0 {
            // Bei fehlendem/unbestimmtem Core-Shift alle oberen Bits eindeutig pro Kern behalten.
            apic_id >> eff_smt_shift
        } else {
            (apic_id >> eff_smt_shift) & ((1u32 << core_bits) - 1)
        };
        let pkg_id = if core_bits == 0 {
            0
        } else {
            apic_id >> eff_core_shift
        };
        info.entries[i] = CpuTopoEntry {
            apic_id,
            pkg_id,
            phys_core_id,
            smt_thread_id,
            smt_siblings_mask: 1u32 << i,
            logical_idx: i as u8,
            enabled: true,
        };
    }

    // Sibling-Bitmasken über identisches `(pkg_id, phys_core_id)` bilden.
    for i in 0..count {
        let mut mask = 0u32;
        let (pi, ci) = (info.entries[i].pkg_id, info.entries[i].phys_core_id);
        for (j, entry) in info.entries.iter().enumerate().take(count) {
            if entry.pkg_id == pi && entry.phys_core_id == ci {
                mask |= 1u32 << j;
            }
        }
        info.entries[i].smt_siblings_mask = mask;
    }

    // Eindeutige physische Kerne zählen.
    let mut phys_cores = 0usize;
    for i in 0..count {
        let (pi, ci) = (info.entries[i].pkg_id, info.entries[i].phys_core_id);
        let seen_before = info.entries[..i]
            .iter()
            .any(|e| e.pkg_id == pi && e.phys_core_id == ci);
        if !seen_before {
            phys_cores += 1;
        }
    }
    info.phys_core_count = phys_cores.max(1);
    info.smt_enabled = count > info.phys_core_count;
    info
}

/// Liest `CPUID.0BH` (bzw. `01H`/`04H`-Fallback) direkt aus der Hardware und baut die
/// [`TopologyInfo`] auf Basis der aktivierten `MADT`-CPUs.
#[cfg(target_arch = "x86_64")]
pub fn detect_from_acpi(acpi: &AcpiInfo, bsp_apic_id: u32) -> TopologyInfo {
    let mut apic_ids = [0u32; MAX_LOGICAL_CPUS];
    let mut n_ids = 0usize;
    let madt_n = acpi.cpu_count.min(acpi.cpus.len());
    for cpu in &acpi.cpus[..madt_n] {
        if cpu.enabled && n_ids < MAX_LOGICAL_CPUS {
            apic_ids[n_ids] = cpu.apic_id as u32;
            n_ids += 1;
        }
    }
    if n_ids == 0 {
        apic_ids[0] = bsp_apic_id;
        n_ids = 1;
    }

    let max_basic = core::arch::x86_64::__cpuid_count(0, 0).eax;
    let leaf0b_shifts = if max_basic >= 0x0B {
        let mut subleaves = [(0u32, 0u32, 0u32); 4];
        for (sub, slot) in subleaves.iter_mut().enumerate() {
            let r = core::arch::x86_64::__cpuid_count(0x0B, sub as u32);
            *slot = (r.eax, r.ebx, r.ecx);
        }
        decode_shifts_from_leaf_0b(&subleaves)
    } else {
        None
    };

    let (smt_shift, core_shift, used_0b) = if let Some((s, c)) = leaf0b_shifts {
        (s, c, true)
    } else {
        let leaf1 = if max_basic >= 1 {
            core::arch::x86_64::__cpuid_count(1, 0)
        } else {
            core::arch::x86_64::__cpuid_count(0, 0)
        };
        let (leaf4_eax, has_leaf4) = if max_basic >= 4 {
            (core::arch::x86_64::__cpuid_count(4, 0).eax, true)
        } else {
            (0, false)
        };
        let (s, c) = decode_shifts_from_legacy_01_04(leaf1.ebx, leaf1.edx, leaf4_eax, has_leaf4);
        (s, c, false)
    };

    build_topology(
        &apic_ids[..n_ids],
        bsp_apic_id,
        smt_shift,
        core_shift,
        used_0b,
    )
}

#[cfg(not(target_arch = "x86_64"))]
pub fn detect_from_acpi(_acpi: &AcpiInfo, bsp_apic_id: u32) -> TopologyInfo {
    TopologyInfo::single_core(bsp_apic_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a1181_legacy_01_04_reports_2c2t_without_smt() {
        // Core 2 Duo: HTT=1, max_logical=2 (EBX[23:16]=2), leaf4 max_cores=2 (EAX[31:26]=1).
        let (smt, core) = decode_shifts_from_legacy_01_04(2 << 16, 1 << 28, 1 << 26, true);
        assert_eq!(smt, 0);
        assert_eq!(core, 1);

        let topo = build_topology(&[0, 1], 0, smt, core, false);
        assert_eq!(topo.logical_count, 2);
        assert_eq!(topo.phys_core_count, 2);
        assert!(!topo.smt_enabled);
        assert_eq!(topo.entries[0].smt_siblings_mask, 0b01);
        assert_eq!(topo.entries[1].smt_siblings_mask, 0b10);
    }

    #[test]
    fn leaf_0b_reports_2c4t_ht_for_contiguous_and_sparse_apic_ids() {
        // CPUID.0BH: LevelType 1 (SMT, shift=1, 2 logical/core), LevelType 2 (Core, shift=3, 4 logical/pkg).
        let subleaves = [(1, 2, (1 << 8)), (3, 4, (2 << 8) | 1), (0, 0, 2)];
        let (smt, core) = decode_shifts_from_leaf_0b(&subleaves).expect("leaf 0x0B gültig");
        assert_eq!((smt, core), (1, 3));

        // Zusammenhängende APIC-IDs 0,1,2,3 (z. B. QEMU -smp 4,cores=2,threads=2).
        let topo = build_topology(&[2, 3, 1, 0], 0, smt, core, true);
        assert_eq!(topo.logical_count, 4);
        assert_eq!(topo.phys_core_count, 2);
        assert!(topo.smt_enabled);
        // BSP (APIC 0) liegt immer auf logical_idx 0!
        assert_eq!(topo.entries[0].apic_id, 0);
        assert_eq!(
            topo.entries[0].smt_siblings_mask,
            topo.entries[3].smt_siblings_mask
        );
        assert_ne!(topo.entries[0].phys_core_id, topo.entries[1].phys_core_id);
        assert_eq!(
            topo.entries[1].smt_siblings_mask,
            topo.entries[2].smt_siblings_mask
        );

        // Nicht-triviale sparse APIC-IDs 0,2,4,6 (4 separate physische Kerne ohne HT-Paare).
        let sparse_cores = build_topology(&[0, 2, 4, 6], 0, 1, 3, true);
        assert_eq!(sparse_cores.logical_count, 4);
        assert_eq!(sparse_cores.phys_core_count, 4);
        assert!(!sparse_cores.smt_enabled);
        assert_eq!(sparse_cores.entries[0].smt_siblings_mask, 0b0001);
        assert_eq!(sparse_cores.entries[1].smt_siblings_mask, 0b0010);

        // Apple-EFI-artige HT-Lücken 0,1,4,5 (Core 0 = {0,1}, Core 2 = {4,5}).
        let sparse_ht = build_topology(&[0, 1, 4, 5], 0, 1, 3, true);
        assert_eq!(sparse_ht.logical_count, 4);
        assert_eq!(sparse_ht.phys_core_count, 2);
        assert!(sparse_ht.smt_enabled);
        assert_eq!(sparse_ht.entries[0].smt_siblings_mask, 0b0011);
        assert_eq!(sparse_ht.entries[1].smt_siblings_mask, 0b0011);
        assert_eq!(sparse_ht.entries[2].smt_siblings_mask, 0b1100);
        assert_eq!(sparse_ht.entries[3].smt_siblings_mask, 0b1100);
    }

    #[test]
    fn leaf_0b_returns_none_when_subleaf0_ebx_zero() {
        assert_eq!(decode_shifts_from_leaf_0b(&[(0, 0, 0)]), None);
    }
}
