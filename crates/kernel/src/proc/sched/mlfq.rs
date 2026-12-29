//! 32-Stufen-Prioritätsmodell, 8-stufige SMT-kapazitätsskalierte MLFQ,
//! `250-ms`-Anti-Starvation-Boost & Priority Inheritance.

/// Prioritätsband-Grenzen (Bit `0` = Idle).
pub const PRIO_IDLE: u8 = 0;
pub const PRIO_BATCH_MIN: u8 = 1;
pub const PRIO_BATCH_MAX: u8 = 7;
pub const PRIO_MLFQ_MIN: u8 = 8;
pub const PRIO_MLFQ_MAX: u8 = 15;
pub const PRIO_SERVER_MIN: u8 = 16;
pub const PRIO_SERVER_MAX: u8 = 27;
pub const PRIO_RT_MIN: u8 = 28;
pub const PRIO_RT_MAX: u8 = 31;

/// Intervall des `O(1)`-MLFQ-Anti-Starvation-Boosts in Millisekunden.
pub const MLFQ_BOOST_INTERVAL_MS: u64 = 250;

/// Scheduling-Bänder gemäß Masterplan `[PERF-06]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrioBand {
    Idle,
    Batch,
    Mlfq,
    ServerUi,
    RealtimeDriver,
}

/// Ordnet eine Prioritätsstufe (`0..=31`) ihrem Band zu.
#[inline]
pub const fn classify_prio(prio: u8) -> PrioBand {
    match prio {
        PRIO_IDLE => PrioBand::Idle,
        PRIO_BATCH_MIN..=PRIO_BATCH_MAX => PrioBand::Batch,
        PRIO_MLFQ_MIN..=PRIO_MLFQ_MAX => PrioBand::Mlfq,
        PRIO_SERVER_MIN..=PRIO_SERVER_MAX => PrioBand::ServerUi,
        _ => PrioBand::RealtimeDriver,
    }
}

/// Basis-Zeitquantum in Millisekunden (`1000 Hz` = `1 ms` Tick).
#[inline]
pub const fn quantum_ms_for_prio(prio: u8) -> u8 {
    match prio {
        PRIO_IDLE => 0,
        PRIO_BATCH_MIN..=PRIO_BATCH_MAX => 20,
        8 => 16,
        9 => 14,
        10 => 12,
        11 => 10,
        12 => 8,
        13 => 6,
        14 => 5,
        15 => 4,
        PRIO_SERVER_MIN..=PRIO_SERVER_MAX => 4,
        _ => 2,
    }
}

/// SMT-skalierte Subticks pro Quantum (`2` Subticks = `1 ms` bei exklusivem physischem Kern,
/// `1` Subtick = `1 ms` bei aktivem HT-Sibling).
#[inline]
pub const fn quantum_subticks_for_prio(prio: u8) -> u8 {
    quantum_ms_for_prio(prio).saturating_mul(2)
}

/// Bucht einen `1-ms`-Timer-Tick ab: `cost = 2` allein auf physischem Kern,
/// `cost = 1` bei aktivem HT-Sibling (SMT-Kapazitätsskalierung!).
///
/// Liefert `(neue_rest_subticks, quantum_abgelaufen)`.
#[inline]
pub const fn charge_tick(subticks_left: u8, sibling_is_idle: bool) -> (u8, bool) {
    let cost = if sibling_is_idle { 2u8 } else { 1u8 };
    if subticks_left <= cost {
        (0, true)
    } else {
        (subticks_left - cost, false)
    }
}

/// Senkt die Priorität bei vollständig verbrauchtem Quantum ausschließlich im MLFQ-Band `9..=15`.
#[inline]
pub const fn demote_on_quantum_expired(prio: u8) -> u8 {
    if prio > PRIO_MLFQ_MIN && prio <= PRIO_MLFQ_MAX {
        prio - 1
    } else {
        prio
    }
}

/// Hebt einen nach freiwilligem I/O-Block erwachenden MLFQ-Prozess zurück auf Stufe `15`.
#[inline]
pub const fn wakeup_priority(base_prio: u8, current_prio: u8, voluntary_io: bool) -> u8 {
    if voluntary_io && base_prio >= PRIO_MLFQ_MIN && base_prio <= PRIO_MLFQ_MAX {
        PRIO_MLFQ_MAX
    } else {
        current_prio
    }
}

/// Prüft, ob der periodische `250-ms`-Anti-Starvation-Boost fällig ist.
#[inline]
pub const fn should_boost(now_ms: u64, last_boost_ms: u64) -> bool {
    now_ms.wrapping_sub(last_boost_ms) >= MLFQ_BOOST_INTERVAL_MS
}

/// Berechnet die effektive Priorität unter Priority Inheritance (`sys_call` -> `sys_reply`).
#[inline]
pub const fn inherited_priority(base_prio: u8, max_donor_prio: Option<u8>) -> u8 {
    match max_donor_prio {
        Some(d) if d > base_prio => d,
        _ => base_prio,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mlfq_bands_quantums_and_demotion_match_spec() {
        assert_eq!(classify_prio(0), PrioBand::Idle);
        assert_eq!(classify_prio(4), PrioBand::Batch);
        assert_eq!(classify_prio(12), PrioBand::Mlfq);
        assert_eq!(classify_prio(20), PrioBand::ServerUi);
        assert_eq!(classify_prio(30), PrioBand::RealtimeDriver);

        assert_eq!(quantum_ms_for_prio(31), 2);
        assert_eq!(quantum_ms_for_prio(20), 4);
        assert_eq!(quantum_ms_for_prio(15), 4);
        assert_eq!(quantum_ms_for_prio(8), 16);
        assert_eq!(quantum_ms_for_prio(3), 20);

        // Deterministische MLFQ-Demotion 15 -> 8, dann Boden.
        let mut p = PRIO_MLFQ_MAX;
        for expected in (8u8..=14).rev() {
            p = demote_on_quantum_expired(p);
            assert_eq!(p, expected);
        }
        assert_eq!(demote_on_quantum_expired(8), 8);
        // RT-, Server- und Batch-Stufen werden nicht abgestuft.
        assert_eq!(demote_on_quantum_expired(30), 30);
        assert_eq!(demote_on_quantum_expired(20), 20);
        assert_eq!(demote_on_quantum_expired(5), 5);

        // I/O-Wakeup hebt MLFQ-Prozess wieder auf Stufe 15.
        assert_eq!(wakeup_priority(12, 8, true), 15);
        assert_eq!(wakeup_priority(12, 9, false), 9);
        assert_eq!(wakeup_priority(4, 4, true), 4);
    }

    #[test]
    fn smt_scaling_gives_double_wall_time_when_sibling_is_active() {
        let start = quantum_subticks_for_prio(15); // 4 ms = 8 Subticks
        assert_eq!(start, 8);

        // Allein auf physischem Kern: 4 Ticks (cost=2) bis Ablauf.
        let mut s_alone = start;
        let mut ticks_alone = 0;
        loop {
            let (ns, exp) = charge_tick(s_alone, true);
            ticks_alone += 1;
            s_alone = ns;
            if exp {
                break;
            }
        }
        assert_eq!(ticks_alone, 4);

        // Mit aktivem HT-Sibling: 8 Ticks (cost=1) bis Ablauf.
        let mut s_ht = start;
        let mut ticks_ht = 0;
        loop {
            let (ns, exp) = charge_tick(s_ht, false);
            ticks_ht += 1;
            s_ht = ns;
            if exp {
                break;
            }
        }
        assert_eq!(ticks_ht, 8);
    }

    #[test]
    fn boost_and_priority_inheritance_rules() {
        assert!(!should_boost(249, 0));
        assert!(should_boost(250, 0));
        assert!(should_boost(10, u64::MAX - 245));
        assert_eq!(inherited_priority(10, None), 10);
        assert_eq!(inherited_priority(10, Some(8)), 10);
        assert_eq!(inherited_priority(10, Some(29)), 29);
    }
}
