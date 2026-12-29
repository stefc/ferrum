//! `BSR`/`BSF`-Bit-Scan-Primitive (strikt ohne `LZCNT`/`TZCNT`!) sowie allokationsfreie
//! `O(1)`-Pro-Kern-Runqueue ([`PerCpuRunQueue`]) mit `32` Prioritätsstufen.
//!
//! **Hardware-Invariante (`A1181`..`A1425`):**
//! `LZCNT` (`F3 0F BD`) und `TZCNT` (`F3 0F BC`) wurden erst mit Haswell (`A1502`) eingeführt.
//! Auf Core 2 Duo (`A1181`) und Sandy/Ivy Bridge (`A1278`/`A1425`) wird `F3 0F BD` ohne `#UD`
//! stillschweigend als **`REP BSR`** dekodiert! Diese Funktionen rufen daher auf `x86_64` nach
//! explizitem `if mask == 0 { return None; }` direkt inline `bsr` bzw. `bsf` auf.

use alloc::alloc::{alloc_zeroed, Layout};
use alloc::boxed::Box;

use crate::proc::handle::ProcessId;

/// Maximale Anzahl logischer CPU-Threads (`A1181` `2T` bis `A1708` `2C/4T` + QEMU `-smp 8`).
pub const MAX_CPUS: usize = 8;
/// Prioritätsstufen (`0` = Idle unbenutzt, `1..=31` = aktive Runqueues).
pub const NUM_PRIOS: usize = 32;
/// Statische Ring-Kapazität pro Priorität (deckt `MAX_PROCESSES = 32` locker ohne Überlauf ab).
pub const PRIO_RING_CAP: usize = 64;

/// Liefert den Index des höchsten gesetzten Bits (`0..=31`) via explizitem **`BSR`**
/// (niemals `LZCNT` — sicher auf `A1181`, `A1278`, `A1425`, `A1502`, `A1708`).
#[inline]
pub fn highest_bit_u32(mask: u32) -> Option<u8> {
    if mask == 0 {
        return None;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let idx: u32;
        // SAFETY: `mask != 0` garantiert definiertes `BSR`-Ergebnis (`0..=31`).
        unsafe {
            core::arch::asm!(
                "bsr {out:e}, {inp:e}",
                inp = in(reg) mask,
                out = out(reg) idx,
                options(pure, nomem, nostack)
            );
        }
        Some(idx as u8)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut bit = 31i32;
        while bit >= 0 {
            if (mask & (1u32 << bit)) != 0 {
                return Some(bit as u8);
            }
            bit -= 1;
        }
        None
    }
}

/// Liefert den Index des niedrigsten gesetzten Bits (`0..=31`) via explizitem **`BSF`**
/// (niemals `TZCNT` — sicher auf `A1181`, `A1278`, `A1425`, `A1502`, `A1708`).
#[inline]
pub fn lowest_bit_u32(mask: u32) -> Option<u8> {
    if mask == 0 {
        return None;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let idx: u32;
        // SAFETY: `mask != 0` garantiert definiertes `BSF`-Ergebnis (`0..=31`).
        unsafe {
            core::arch::asm!(
                "bsf {out:e}, {inp:e}",
                inp = in(reg) mask,
                out = out(reg) idx,
                options(pure, nomem, nostack)
            );
        }
        Some(idx as u8)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut bit = 0u8;
        while bit < 32 {
            if (mask & (1u32 << bit)) != 0 {
                return Some(bit);
            }
            bit += 1;
        }
        None
    }
}

/// Kompakter FIFO-Ringpuffer für `ProcessId`-Einträge einer einzelnen Prioritätsstufe.
#[derive(Clone, Copy)]
pub struct PrioRing {
    head: u8,
    tail: u8,
    len: u8,
    /// Gepackte `ProcessId` (`(generation << 16) | slot`), `0` = leer.
    slots: [u32; PRIO_RING_CAP],
}

impl PrioRing {
    pub const fn new() -> Self {
        Self {
            head: 0,
            tail: 0,
            len: 0,
            slots: [0; PRIO_RING_CAP],
        }
    }

    pub fn reset(&mut self) {
        self.head = 0;
        self.tail = 0;
        self.len = 0;
        self.slots.fill(0);
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Fügt `pid` hinten an (`false` bei vollem Ring).
    pub fn push_back(&mut self, pid: ProcessId) -> bool {
        if (self.len as usize) >= PRIO_RING_CAP {
            return false;
        }
        let raw = pid.pack();
        let idx = self.tail as usize;
        self.slots[idx] = raw;
        self.tail = ((idx + 1) % PRIO_RING_CAP) as u8;
        self.len = self.len.saturating_add(1);
        true
    }

    /// Entnimmt das vorderste Element in `O(1)`.
    pub fn pop_front(&mut self) -> Option<ProcessId> {
        if self.len == 0 {
            return None;
        }
        let idx = self.head as usize;
        let raw = self.slots[idx];
        self.slots[idx] = 0;
        self.head = ((idx + 1) % PRIO_RING_CAP) as u8;
        self.len -= 1;
        let pid = ProcessId::unpack(raw);
        if pid.is_valid() {
            Some(pid)
        } else {
            None
        }
    }

    /// Entfernt ein spezifisches `pid` unter Erhalt der relativen FIFO-Reihenfolge.
    pub fn remove_pid(&mut self, pid: ProcessId) -> bool {
        let count = self.len as usize;
        if count == 0 {
            return false;
        }
        let target = pid.pack();
        let mut found = false;
        let mut new_len = 0usize;
        let mut tmp = [0u32; PRIO_RING_CAP];
        for i in 0..count {
            let idx = (self.head as usize + i) % PRIO_RING_CAP;
            let raw = self.slots[idx];
            if !found && raw == target {
                found = true;
            } else {
                tmp[new_len] = raw;
                new_len += 1;
            }
        }
        if found {
            self.slots = tmp;
            self.head = 0;
            self.tail = (new_len % PRIO_RING_CAP) as u8;
            self.len = new_len as u8;
        }
        found
    }

    /// Prüft, ob `pid` im Ring enthalten ist.
    pub fn contains(&self, pid: ProcessId) -> bool {
        let target = pid.pack();
        for i in 0..(self.len as usize) {
            let idx = (self.head as usize + i) % PRIO_RING_CAP;
            if self.slots[idx] == target {
                return true;
            }
        }
        false
    }
}

impl Default for PrioRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Statische, allokationsfreie Pro-Kern-Runqueue (`~8,5 KiB` — ausschließlich auf dem Heap!).
pub struct PerCpuRunQueue {
    /// Bit `p` gesetzt genau dann, wenn `queues[p]` nicht leer ist (Auswahl per `BSR`!).
    pub ready_mask: u32,
    pub total_runnable: u16,
    pub current_pid: Option<ProcessId>,
    /// Lazy-`CR3`-Tracking über Idle hinweg (verhindert unnötige TLB-Flushes auf `A1181`!).
    pub active_mm_cr3: u64,
    pub lazy_tlb_pid: Option<ProcessId>,
    /// Lazy-FPU-Besitzer auf diesem logischen Thread (`FXSAVE`/`XSAVEOPT` nur bei `Q != P`!).
    pub fpu_owner_pid: Option<ProcessId>,
    pub quantum_subticks_left: u8,
    pub need_resched: bool,
    pub cr3_switches: u64,
    pub lazy_cr3_hits: u64,
    pub fpu_saves: u64,
    pub fpu_lazy_hits: u64,
    pub context_switches: u64,
    pub last_boost_ms: u64,
    queues: [PrioRing; NUM_PRIOS],
}

impl PerCpuRunQueue {
    /// Initialisiert eine `PerCpuRunQueue` sicher in-place nach `alloc_zeroed`
    /// (schreibt alle `Option`-Felder explizit auf `None` gegen die Niche-Falle!).
    ///
    /// # Safety
    /// `raw` muss gültig, passend aligned und mindestens `size_of::<Self>()` Bytes groß sein.
    pub unsafe fn init_in_place(raw: *mut Self) {
        unsafe {
            core::ptr::addr_of_mut!((*raw).ready_mask).write(0);
            core::ptr::addr_of_mut!((*raw).total_runnable).write(0);
            core::ptr::addr_of_mut!((*raw).current_pid).write(None);
            core::ptr::addr_of_mut!((*raw).active_mm_cr3).write(0);
            core::ptr::addr_of_mut!((*raw).lazy_tlb_pid).write(None);
            core::ptr::addr_of_mut!((*raw).fpu_owner_pid).write(None);
            core::ptr::addr_of_mut!((*raw).quantum_subticks_left).write(0);
            core::ptr::addr_of_mut!((*raw).need_resched).write(false);
            core::ptr::addr_of_mut!((*raw).cr3_switches).write(0);
            core::ptr::addr_of_mut!((*raw).lazy_cr3_hits).write(0);
            core::ptr::addr_of_mut!((*raw).fpu_saves).write(0);
            core::ptr::addr_of_mut!((*raw).fpu_lazy_hits).write(0);
            core::ptr::addr_of_mut!((*raw).context_switches).write(0);
            core::ptr::addr_of_mut!((*raw).last_boost_ms).write(0);
            let qptr = core::ptr::addr_of_mut!((*raw).queues) as *mut PrioRing;
            for i in 0..NUM_PRIOS {
                qptr.add(i).write(PrioRing::new());
            }
        }
    }

    /// Alloziert eine neue [`PerCpuRunQueue`] direkt auf dem Heap (`0 B` auf dem Kernel-Stack).
    #[inline(never)]
    pub fn alloc_boxed() -> Option<Box<Self>> {
        let layout = Layout::new::<Self>();
        let raw = unsafe { alloc_zeroed(layout) as *mut Self };
        if raw.is_null() {
            return None;
        }
        unsafe {
            Self::init_in_place(raw);
            Some(Box::from_raw(raw))
        }
    }

    /// Rechnet Prioritätsstufen `0` (Idle) sicher in den aktiven Bereich `1..=31` um.
    #[inline]
    pub const fn clamp_active_prio(prio: u8) -> usize {
        if prio == 0 {
            1
        } else if (prio as usize) >= NUM_PRIOS {
            NUM_PRIOS - 1
        } else {
            prio as usize
        }
    }

    /// Fügt `pid` in die Queue für `prio` ein (`O(1)`).
    pub fn enqueue(&mut self, pid: ProcessId, prio: u8) -> bool {
        if !pid.is_valid() {
            return false;
        }
        let p = Self::clamp_active_prio(prio);
        if !self.queues[p].push_back(pid) {
            return false;
        }
        self.ready_mask |= 1u32 << p;
        self.total_runnable = self.total_runnable.saturating_add(1);
        true
    }

    /// Entnimmt den höchstpriorisierten lauffähigen Prozess in `O(1)` über `BSR`!
    pub fn dequeue_highest(&mut self) -> Option<(ProcessId, u8)> {
        // Bit 0 bleibt ungenutzt (Idle).
        let active_mask = self.ready_mask & !1u32;
        let prio = highest_bit_u32(active_mask)? as usize;
        let pid = self.queues[prio].pop_front()?;
        if self.queues[prio].is_empty() {
            self.ready_mask &= !(1u32 << prio);
        }
        self.total_runnable = self.total_runnable.saturating_sub(1);
        Some((pid, prio as u8))
    }

    /// Entfernt `pid` aus allen aktiven Prioritäts-Ringen (z. B. bei Kill/Migration).
    pub fn remove_pid(&mut self, pid: ProcessId) -> Option<u8> {
        let mut mask = self.ready_mask & !1u32;
        while let Some(prio) = highest_bit_u32(mask) {
            let p = prio as usize;
            if self.queues[p].remove_pid(pid) {
                if self.queues[p].is_empty() {
                    self.ready_mask &= !(1u32 << p);
                }
                self.total_runnable = self.total_runnable.saturating_sub(1);
                return Some(prio);
            }
            mask &= !(1u32 << p);
        }
        None
    }

    /// Höchste aktuell bereite Priorität ohne zu dequeuen (`O(1)`).
    #[inline]
    pub fn peek_highest_prio(&self) -> Option<u8> {
        highest_bit_u32(self.ready_mask & !1u32)
    }

    /// Hebt alle wartenden Prozesse im MLFQ-Band `8..=14` zurück auf Stufe `15`
    /// (`250-ms`-Anti-Starvation-Boost). Gibt die Anzahl verschobener Einträge zurück.
    pub fn boost_mlfq_band(&mut self) -> usize {
        let target = crate::proc::sched::mlfq::PRIO_MLFQ_MAX as usize;
        let mut moved = 0usize;
        for prio in (crate::proc::sched::mlfq::PRIO_MLFQ_MIN as usize)..target {
            if (self.ready_mask & (1u32 << prio)) == 0 {
                continue;
            }
            while let Some(pid) = self.queues[prio].pop_front() {
                if self.queues[target].push_back(pid) {
                    moved += 1;
                }
            }
            self.ready_mask &= !(1u32 << prio);
        }
        if !self.queues[target].is_empty() {
            self.ready_mask |= 1u32 << target;
        }
        moved
    }

    /// Entscheidet anhand des Lazy-`CR3`-Zustands, ob beim Wechsel auf `(next_pid, next_cr3)`
    /// tatsächlich `CR3` umgeladen werden muss (`false` = warmer TLB-Hit!).
    pub fn should_reload_cr3(&mut self, next_pid: ProcessId, next_cr3: u64) -> bool {
        if next_cr3 != 0 && self.active_mm_cr3 == next_cr3 {
            self.lazy_tlb_pid = Some(next_pid);
            self.lazy_cr3_hits = self.lazy_cr3_hits.saturating_add(1);
            false
        } else {
            self.active_mm_cr3 = next_cr3;
            self.lazy_tlb_pid = Some(next_pid);
            self.cr3_switches = self.cr3_switches.saturating_add(1);
            true
        }
    }

    /// Entscheidet anhand von `fpu_owner_pid`, ob `FXSAVE`/`XSAVEOPT` + Restore nötig sind
    /// (`false` = Lazy-FPU-Hit nach `User(P) -> Idle -> User(P)`!).
    pub fn should_switch_fpu(&mut self, next_pid: ProcessId) -> (Option<ProcessId>, bool) {
        if self.fpu_owner_pid == Some(next_pid) {
            self.fpu_lazy_hits = self.fpu_lazy_hits.saturating_add(1);
            (None, false)
        } else {
            let prev = self.fpu_owner_pid.replace(next_pid);
            if prev.is_some() {
                self.fpu_saves = self.fpu_saves.saturating_add(1);
            }
            (prev, true)
        }
    }

    /// Löscht eine beendete `pid` aus `lazy_tlb_pid` / `fpu_owner_pid` und meldet,
    /// ob `CR3` sofort auf `KERNEL_MASTER_PML4` umgeschaltet werden muss.
    pub fn invalidate_dead_pid(&mut self, dead_pid: ProcessId, kernel_cr3: u64) -> bool {
        if self.fpu_owner_pid == Some(dead_pid) {
            self.fpu_owner_pid = None;
        }
        if self.current_pid == Some(dead_pid) {
            self.current_pid = None;
        }
        if self.lazy_tlb_pid == Some(dead_pid) {
            self.lazy_tlb_pid = None;
            self.active_mm_cr3 = kernel_cr3;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bsr_and_bsf_match_all_32_bits_and_edge_masks() {
        assert_eq!(highest_bit_u32(0), None);
        assert_eq!(lowest_bit_u32(0), None);
        assert_eq!(highest_bit_u32(1), Some(0));
        assert_eq!(lowest_bit_u32(1), Some(0));
        assert_eq!(highest_bit_u32(0x8000_0000), Some(31));
        assert_eq!(lowest_bit_u32(0x8000_0000), Some(31));
        assert_eq!(highest_bit_u32(u32::MAX), Some(31));
        assert_eq!(lowest_bit_u32(u32::MAX), Some(0));

        for bit in 0u8..32 {
            let m = 1u32 << bit;
            assert_eq!(highest_bit_u32(m), Some(bit));
            assert_eq!(lowest_bit_u32(m), Some(bit));
        }

        // Pseudo-Zufallsmuster deterministisch gegen Referenz-Schleife prüfen.
        let mut x = 0x1234_5678u32;
        for _ in 0..512 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let ref_hi = (0u8..32).rev().find(|&b| (x & (1u32 << b)) != 0);
            let ref_lo = (0u8..32).find(|&b| (x & (1u32 << b)) != 0);
            assert_eq!(highest_bit_u32(x), ref_hi);
            assert_eq!(lowest_bit_u32(x), ref_lo);
        }
    }

    #[test]
    fn runqueue_alloc_zeroed_init_and_o1_dequeue_order() {
        let mut rq = PerCpuRunQueue::alloc_boxed().expect("heap alloc");
        assert!(rq.current_pid.is_none());
        assert!(rq.lazy_tlb_pid.is_none());
        assert!(rq.fpu_owner_pid.is_none());
        assert_eq!(rq.ready_mask, 0);

        let p_batch = ProcessId::new(1, 1);
        let p_mlfq_lo = ProcessId::new(2, 1);
        let p_mlfq_hi = ProcessId::new(3, 1);
        let p_rt = ProcessId::new(4, 1);

        assert!(rq.enqueue(p_batch, 5));
        assert!(rq.enqueue(p_mlfq_lo, 9));
        assert!(rq.enqueue(p_mlfq_hi, 15));
        assert!(rq.enqueue(p_rt, 30));
        assert_eq!(rq.total_runnable, 4);

        assert_eq!(rq.dequeue_highest(), Some((p_rt, 30)));
        assert_eq!(rq.dequeue_highest(), Some((p_mlfq_hi, 15)));
        assert_eq!(rq.dequeue_highest(), Some((p_mlfq_lo, 9)));
        assert_eq!(rq.dequeue_highest(), Some((p_batch, 5)));
        assert_eq!(rq.dequeue_highest(), None);
        assert_eq!(rq.ready_mask, 0);
    }

    #[test]
    fn runqueue_lazy_cr3_and_fpu_decision_matrix() {
        let mut rq = PerCpuRunQueue::alloc_boxed().expect("heap alloc");
        let p = ProcessId::new(2, 7);
        let q = ProcessId::new(3, 1);

        // User(P) -> Idle -> User(P): 0 CR3-Reloads & 0 FPU-Saves!
        assert!(rq.should_reload_cr3(p, 0x1000_0000));
        assert_eq!(rq.should_switch_fpu(p), (None, true));
        assert!(!rq.should_reload_cr3(p, 0x1000_0000));
        assert_eq!(rq.should_switch_fpu(p), (None, false));
        assert_eq!(rq.cr3_switches, 1);
        assert_eq!(rq.lazy_cr3_hits, 1);
        assert_eq!(rq.fpu_lazy_hits, 1);

        // Wechsel auf anderen Prozess Q erzwingt CR3- & FPU-Wechsel.
        assert!(rq.should_reload_cr3(q, 0x2000_0000));
        assert_eq!(rq.should_switch_fpu(q), (Some(p), true));
        assert_eq!(rq.cr3_switches, 2);
        assert_eq!(rq.fpu_saves, 1);

        // sys_exit(Q) zwingt Shootdown auf Kernen mit lazy_tlb_pid == Some(Q).
        assert!(!rq.invalidate_dead_pid(p, 0x0010_0000));
        assert!(rq.invalidate_dead_pid(q, 0x0010_0000));
        assert_eq!(rq.active_mm_cr3, 0x0010_0000);
        assert!(rq.lazy_tlb_pid.is_none());
        assert!(rq.fpu_owner_pid.is_none());
    }

    #[test]
    fn runqueue_boost_moves_band_8_to_14_into_15() {
        let mut rq = PerCpuRunQueue::alloc_boxed().expect("heap alloc");
        let a = ProcessId::new(1, 1);
        let b = ProcessId::new(2, 1);
        let batch = ProcessId::new(3, 1);
        rq.enqueue(a, 8);
        rq.enqueue(b, 12);
        rq.enqueue(batch, 4);
        assert_eq!(rq.boost_mlfq_band(), 2);
        assert_eq!(rq.peek_highest_prio(), Some(15));
        assert_eq!(rq.dequeue_highest(), Some((a, 15)));
        assert_eq!(rq.dequeue_highest(), Some((b, 15)));
        assert_eq!(rq.dequeue_highest(), Some((batch, 4)));
    }
}
