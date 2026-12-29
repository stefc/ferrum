//! 2-stufige SMT-Idle-Maske (`IDLE_LOGICAL_MASK`, `IDLE_PHYS_MASK`),
//! Core-Spreading per `BSF` und Sibling-Relief für Echtzeit-Treiber (`Prio >= 28`).

use core::sync::atomic::{AtomicU32, Ordering};

use crate::arch::topology::TopologyInfo;
use crate::proc::sched::bitmap::{lowest_bit_u32, MAX_CPUS};
use crate::proc::sched::mlfq::{PRIO_MLFQ_MAX, PRIO_RT_MIN};

/// Reiner, unit-testbarer Kern-Auswahlalgorithmus (*Core Spreading vor SMT-Packing*):
/// 1. `idle_phys & (1 << last_cpu)` → `last_cpu` (warmer L1/L2/TLB + freier physischer Kern).
/// 2. `idle_phys != 0` → `bsf(idle_phys)` (belegt garantiert zuerst einen freien physischen Kern!).
/// 3. `idle_logical & (1 << last_cpu)` → `last_cpu` (erst ab `>= 3` Prozessen HT-Sibling nutzen).
/// 4. `idle_logical != 0` → `bsf(idle_logical)`.
/// 5. Sonst online CPU mit minimaler kombinierter Kernlast (`core_loads[c]`).
pub fn select_target_cpu_pure(
    last_cpu: usize,
    online_mask: u32,
    idle_logical: u32,
    idle_phys: u32,
    core_loads: &[u16; MAX_CPUS],
) -> usize {
    let valid_online = if online_mask == 0 { 1 } else { online_mask };
    let eff_phys = idle_phys & valid_online;
    let eff_log = idle_logical & valid_online;
    let last_bit = if last_cpu < MAX_CPUS {
        1u32 << last_cpu
    } else {
        0
    };

    if (eff_phys & last_bit) != 0 {
        return last_cpu;
    }
    if let Some(c) = lowest_bit_u32(eff_phys) {
        return c as usize;
    }
    if (eff_log & last_bit) != 0 {
        return last_cpu;
    }
    if let Some(c) = lowest_bit_u32(eff_log) {
        return c as usize;
    }

    // Alle logischen Threads belegt -> minimale kombinierte Kernlast (bei Gleichstand `last_cpu`).
    let mut best_cpu = lowest_bit_u32(valid_online).unwrap_or(0) as usize;
    let mut best_load = core_loads[best_cpu];
    let mut mask = valid_online;
    while let Some(bit) = lowest_bit_u32(mask) {
        let c = bit as usize;
        let load = core_loads[c];
        if load < best_load || (load == best_load && c == last_cpu) {
            best_load = load;
            best_cpu = c;
        }
        mask &= !(1u32 << bit);
    }
    best_cpu
}

/// Prüft, ob ein niedrigpriorer HT-Sibling (`<= 15`) zugunsten eines Echtzeit-Treibers
/// (`>= 28`) auf einen komplett freien physischen Kern migriert werden sollte.
#[inline]
pub fn should_relief_sibling(
    rt_prio: u8,
    sibling_prio: u8,
    online_mask: u32,
    idle_phys_mask: u32,
) -> Option<usize> {
    if rt_prio < PRIO_RT_MIN || sibling_prio > PRIO_MLFQ_MAX {
        return None;
    }
    lowest_bit_u32(idle_phys_mask & online_mask).map(|b| b as usize)
}

/// Atomare 2-Stufen-SMT-Idle-Zustandsverwaltung für bis zu `MAX_CPUS` logische Threads.
pub struct SmtIdleState {
    online_mask: AtomicU32,
    idle_logical_mask: AtomicU32,
    idle_phys_mask: AtomicU32,
    logical_count: AtomicU32,
    siblings_mask: [AtomicU32; MAX_CPUS],
}

impl SmtIdleState {
    pub const fn new() -> Self {
        Self {
            online_mask: AtomicU32::new(1),
            idle_logical_mask: AtomicU32::new(0),
            idle_phys_mask: AtomicU32::new(0),
            logical_count: AtomicU32::new(1),
            siblings_mask: [const { AtomicU32::new(0) }; MAX_CPUS],
        }
    }

    /// Übernimmt die erkannte `CPUID.0BH`-/`01H`-/`04H`-Topologie.
    pub fn configure_topology(&self, topo: &TopologyInfo) {
        let count = topo.logical_count.clamp(1, MAX_CPUS);
        self.logical_count.store(count as u32, Ordering::Release);
        for (c, slot) in self.siblings_mask.iter().enumerate() {
            let m = if c < count {
                topo.siblings_mask_of(c)
            } else {
                0
            };
            slot.store(m, Ordering::Release);
        }
        // BSP (Index 0) ist sofort online; APs folgen per `mark_cpu_online`.
        self.online_mask.store(1, Ordering::Release);
        self.idle_logical_mask.store(0, Ordering::Release);
        self.idle_phys_mask.store(0, Ordering::Release);
    }

    /// Markiert einen logischen Thread als online.
    pub fn mark_cpu_online(&self, cpu: usize) {
        if cpu >= MAX_CPUS {
            return;
        }
        let bit = 1u32 << cpu;
        self.online_mask.fetch_or(bit, Ordering::AcqRel);
    }

    #[inline]
    pub fn online_mask(&self) -> u32 {
        self.online_mask.load(Ordering::Acquire)
    }

    #[inline]
    pub fn idle_logical_mask(&self) -> u32 {
        self.idle_logical_mask.load(Ordering::Acquire)
    }

    #[inline]
    pub fn idle_phys_mask(&self) -> u32 {
        self.idle_phys_mask.load(Ordering::Acquire)
    }

    #[inline]
    pub fn siblings_mask(&self, cpu: usize) -> u32 {
        if cpu < MAX_CPUS {
            let m = self.siblings_mask[cpu].load(Ordering::Acquire);
            if m == 0 {
                1u32 << cpu
            } else {
                m
            }
        } else {
            0
        }
    }

    /// Meldet `true`, wenn alle anderen HT-Siblings dieses physischen Kerns idle (oder offline) sind.
    #[inline]
    pub fn is_sibling_idle(&self, cpu: usize) -> bool {
        let sibs = self.siblings_mask(cpu) & self.online_mask();
        let others = sibs & !(1u32 << cpu);
        if others == 0 {
            return true;
        }
        (self.idle_logical_mask() & others) == others
    }

    /// Aktualisiert `IDLE_LOGICAL_MASK` und synchron daraus `IDLE_PHYS_MASK` für den physischen Kern.
    pub fn set_cpu_idle(&self, cpu: usize, idle: bool) {
        if cpu >= MAX_CPUS {
            return;
        }
        let bit = 1u32 << cpu;
        let new_log = if idle {
            self.idle_logical_mask.fetch_or(bit, Ordering::AcqRel) | bit
        } else {
            self.idle_logical_mask.fetch_and(!bit, Ordering::AcqRel) & !bit
        };

        let sibs = self.siblings_mask(cpu) & self.online_mask();
        if sibs != 0 && (new_log & sibs) == sibs {
            self.idle_phys_mask.fetch_or(sibs, Ordering::AcqRel);
        } else {
            self.idle_phys_mask.fetch_and(!sibs, Ordering::AcqRel);
        }
    }

    /// Wählt die optimale Ziel-CPU für einen lauffähigen Prozess.
    pub fn select_target_cpu(&self, last_cpu: usize, core_loads: &[u16; MAX_CPUS]) -> usize {
        select_target_cpu_pure(
            last_cpu,
            self.online_mask(),
            self.idle_logical_mask(),
            self.idle_phys_mask(),
            core_loads,
        )
    }
}

impl Default for SmtIdleState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::topology::build_topology;

    #[test]
    fn core_spreading_picks_idle_phys_core_before_ht_sibling() {
        // 2C/4T: Core 0 = {0, 1}, Core 1 = {2, 3}.
        let topo = build_topology(&[0, 1, 2, 3], 0, 1, 3, true);
        let state = SmtIdleState::new();
        state.configure_topology(&topo);
        for c in 1..4 {
            state.mark_cpu_online(c);
        }
        for c in 0..4 {
            state.set_cpu_idle(c, true);
        }
        assert_eq!(state.idle_logical_mask(), 0b1111);
        assert_eq!(state.idle_phys_mask(), 0b1111);

        // Prozess 0 startet auf CPU 0 -> Core 0 wird nicht mehr komplett idle!
        state.set_cpu_idle(0, false);
        assert_eq!(state.idle_logical_mask(), 0b1110);
        assert_eq!(state.idle_phys_mask(), 0b1100);
        assert!(!state.is_sibling_idle(1)); // Sibling CPU 0 läuft!
        assert!(state.is_sibling_idle(2)); // Core 1 ist komplett frei!

        let zero_loads = [0u16; MAX_CPUS];
        // Prozess 1 (last_cpu=1 wäre nur HT-Sibling!) MUSS auf physischen Core 1 (CPU 2) gespreadet werden!
        assert_eq!(state.select_target_cpu(1, &zero_loads), 2);
        state.set_cpu_idle(2, false);
        assert_eq!(state.idle_phys_mask(), 0b0000);
        assert_eq!(state.idle_logical_mask(), 0b1010);

        // Erst ab dem 3. Prozess wird ein freier HT-Sibling genutzt (Affinität last_cpu=3 gewinnt!).
        assert_eq!(state.select_target_cpu(3, &zero_loads), 3);
        assert_eq!(state.select_target_cpu(0, &zero_loads), 1);

        // Wenn alle voll belegt sind, gewinnt die minimale kombinierte Kernlast.
        state.set_cpu_idle(1, false);
        state.set_cpu_idle(3, false);
        let loads = [4, 4, 2, 2, 0, 0, 0, 0];
        assert_eq!(state.select_target_cpu(0, &loads), 2);
    }

    #[test]
    fn sibling_relief_only_triggers_for_rt_vs_mlfq_with_free_phys_core() {
        assert_eq!(should_relief_sibling(28, 12, 0b1111, 0b1100), Some(2));
        assert_eq!(should_relief_sibling(27, 12, 0b1111, 0b1100), None);
        assert_eq!(should_relief_sibling(30, 16, 0b1111, 0b1100), None);
        assert_eq!(should_relief_sibling(30, 10, 0b1111, 0b0000), None);
    }
}
