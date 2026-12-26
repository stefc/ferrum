//! Kooperativer `1000-Hz`-Task-Scheduler für FerrumOS (M7 Phase 2).
//!
//! Läuft ausschließlich im regulären Ring-0-Kernel-Kontext (keine Arbeit im
//! `0x30`-APIC-Timer-ISR), nutzt `0` Heap-Allokationen und `0` `unsafe`-Code.
//! Periodische Deadlines werden driftfrei fortgeschrieben und nach Stalls per
//! Coalescing gebündelt, um Catch-up-Burst-Stürme zu verhindern.

/// Maximale Anzahl gleichzeitig registrierbarer Scheduler-Slots.
pub const MAX_SCHED_TASKS: usize = 16;

/// Prioritätsstufe eines Scheduler-Tasks (kleinerer Wert = höhere Priorität).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum TaskPriority {
    /// Kritische Eingabepfade (z. B. USB-HID-Polling, Typematic-Repeat).
    CriticalInput = 0,
    /// Reguläre Treiber-Wartung (z. B. USB-Hotplug-Check).
    DriverPoll = 1,
    /// UI- und Telemetrie-Aktualisierungen (z. B. Footer, RTC/Solar).
    UiTelemetry = 2,
    /// Niedrigpriorisierte Hintergrundarbeit.
    Background = 3,
}

/// Ausführungsart eines Scheduler-Tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    /// Wiederkehrender Task mit festem Millisekunden-Intervall.
    Periodic { interval_ms: u32 },
    /// Einmaliger Task, der nach dem Abruf deaktiviert wird.
    OneShot,
}

/// Typsicheres Handle auf einen Slot im [`CoopScheduler`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskHandle(pub u8);

/// Eindeutige Job-Tags für den dispatchenden Kernel-Kontext.
///
/// Vermeidet Closure-Captures und hält den Scheduler vollständig in
/// Host-Unit-Tests ohne Bare-Metal-Zustand testbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelJob {
    UsbHidPoll,
    KbdTypematic,
    UsbHotplugCheck,
    HudFooter10Hz,
    RtcSolar1Hz,
    Custom(u8),
}

/// Ein einzelner Slot innerhalb des [`CoopScheduler`].
#[derive(Clone, Copy, Debug)]
pub struct SchedTaskSlot {
    pub active: bool,
    pub paused: bool,
    pub force_wake: bool,
    pub name: &'static str,
    pub job: KernelJob,
    pub priority: TaskPriority,
    pub kind: TaskKind,
    pub next_due_ms: u64,
    pub run_count: u64,
    pub coalesced_skips: u64,
    pub last_duration_us: u32,
    pub max_duration_us: u32,
}

impl SchedTaskSlot {
    /// Erzeugt einen leeren, inaktiven Slot.
    pub const fn empty() -> Self {
        Self {
            active: false,
            paused: false,
            force_wake: false,
            name: "",
            job: KernelJob::Custom(0),
            priority: TaskPriority::Background,
            kind: TaskKind::OneShot,
            next_due_ms: 0,
            run_count: 0,
            coalesced_skips: 0,
            last_duration_us: 0,
            max_duration_us: 0,
        }
    }
}

/// Kooperativer, allokationsfreier Timer-Scheduler mit fester Slot-Tabelle.
pub struct CoopScheduler {
    tasks: [SchedTaskSlot; MAX_SCHED_TASKS],
}

impl Default for CoopScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl CoopScheduler {
    /// Erzeugt einen leeren Scheduler ohne aktive Tasks.
    pub const fn new() -> Self {
        Self {
            tasks: [SchedTaskSlot::empty(); MAX_SCHED_TASKS],
        }
    }

    /// Setzt alle Slots direkt in-place zurück (ohne Stack-Temporary).
    pub fn reset(&mut self) {
        for slot in &mut self.tasks {
            slot.active = false;
            slot.paused = false;
            slot.force_wake = false;
            slot.name = "";
            slot.job = KernelJob::Custom(0);
            slot.priority = TaskPriority::Background;
            slot.kind = TaskKind::OneShot;
            slot.next_due_ms = 0;
            slot.run_count = 0;
            slot.coalesced_skips = 0;
            slot.last_duration_us = 0;
            slot.max_duration_us = 0;
        }
    }

    /// Registriert einen periodischen Task.
    ///
    /// Ein `interval_ms` von `0` wird sicher auf `1 ms` begrenzt.
    pub fn spawn_periodic(
        &mut self,
        name: &'static str,
        job: KernelJob,
        priority: TaskPriority,
        interval_ms: u32,
        now_ms: u64,
    ) -> Option<TaskHandle> {
        let clamped_interval = interval_ms.max(1);
        let idx = self.find_free_slot()?;
        let slot = &mut self.tasks[idx];
        slot.active = true;
        slot.paused = false;
        slot.force_wake = false;
        slot.name = name;
        slot.job = job;
        slot.priority = priority;
        slot.kind = TaskKind::Periodic {
            interval_ms: clamped_interval,
        };
        slot.next_due_ms = now_ms.saturating_add(clamped_interval as u64);
        slot.run_count = 0;
        slot.coalesced_skips = 0;
        slot.last_duration_us = 0;
        slot.max_duration_us = 0;
        Some(TaskHandle(idx as u8))
    }

    /// Registriert einen einmaligen Task mit Verzögerung `delay_ms`.
    pub fn spawn_oneshot(
        &mut self,
        name: &'static str,
        job: KernelJob,
        priority: TaskPriority,
        delay_ms: u32,
        now_ms: u64,
    ) -> Option<TaskHandle> {
        let idx = self.find_free_slot()?;
        let slot = &mut self.tasks[idx];
        slot.active = true;
        slot.paused = false;
        slot.force_wake = false;
        slot.name = name;
        slot.job = job;
        slot.priority = priority;
        slot.kind = TaskKind::OneShot;
        slot.next_due_ms = now_ms.saturating_add(delay_ms as u64);
        slot.run_count = 0;
        slot.coalesced_skips = 0;
        slot.last_duration_us = 0;
        slot.max_duration_us = 0;
        Some(TaskHandle(idx as u8))
    }

    /// Markiert einen aktiven, nicht pausierten Task für sofortige Ausführung
    /// im aktuellen `poll()`-Durchlauf (z. B. IRQ-Wakeup für `UsbHidPoll`).
    pub fn wake_now(&mut self, handle: TaskHandle) {
        if let Some(slot) = self.tasks.get_mut(handle.0 as usize) {
            if slot.active && !slot.paused {
                slot.force_wake = true;
            }
        }
    }

    /// Wählt in `O(MAX_SCHED_TASKS)` den fälligen Task mit höchster Priorität.
    ///
    /// Reihenfolge:
    /// 1. Kleinster [`TaskPriority`]-Wert (`CriticalInput` zuerst).
    /// 2. Bei gleicher Priorität: `force_wake` vor regulärer Fälligkeit.
    /// 3. Bei weiterem Gleichstand: früheste `next_due_ms`.
    /// 4. Bei weiterem Gleichstand: kleinster Slot-Index.
    pub fn next_ready(&mut self, now_ms: u64) -> Option<(TaskHandle, KernelJob)> {
        let mut best_idx: Option<usize> = None;

        for (idx, slot) in self.tasks.iter().enumerate() {
            if !slot.active || slot.paused {
                continue;
            }
            if !slot.force_wake && now_ms < slot.next_due_ms {
                continue;
            }
            let replace = match best_idx {
                None => true,
                Some(cur_idx) => {
                    let cur = &self.tasks[cur_idx];
                    if slot.priority != cur.priority {
                        slot.priority < cur.priority
                    } else if slot.force_wake != cur.force_wake {
                        slot.force_wake
                    } else {
                        slot.next_due_ms < cur.next_due_ms
                    }
                }
            };
            if replace {
                best_idx = Some(idx);
            }
        }

        let idx = best_idx?;
        let slot = &mut self.tasks[idx];
        let job = slot.job;
        let was_forced = slot.force_wake;
        slot.force_wake = false;

        match slot.kind {
            TaskKind::Periodic { interval_ms } => {
                let interval = interval_ms.max(1) as u64;
                if was_forced && now_ms < slot.next_due_ms {
                    // Frühes IRQ-Wakeup verschiebt das nächste reguläre Intervall ab `now_ms`.
                    slot.next_due_ms = now_ms.saturating_add(interval);
                } else {
                    let late = now_ms.saturating_sub(slot.next_due_ms);
                    if late < interval {
                        // Driftfrei im Normalbetrieb.
                        slot.next_due_ms = slot.next_due_ms.saturating_add(interval);
                    } else {
                        // Coalescing nach Stalls verhindert Catch-up-Burst-Stürme.
                        slot.coalesced_skips = slot.coalesced_skips.saturating_add(late / interval);
                        slot.next_due_ms = now_ms.saturating_add(interval);
                    }
                }
            }
            TaskKind::OneShot => {
                slot.active = false;
            }
        }

        Some((TaskHandle(idx as u8), job))
    }

    /// Aktualisiert Laufzeit-Profiling und Ausführungszähler eines Tasks.
    pub fn record_duration(&mut self, handle: TaskHandle, elapsed_ticks: u64, tsc_hz: u64) {
        let Some(slot) = self.tasks.get_mut(handle.0 as usize) else {
            return;
        };
        slot.run_count = slot.run_count.saturating_add(1);
        let us = if tsc_hz > 0 {
            let scaled = (elapsed_ticks as u128).saturating_mul(1_000_000) / (tsc_hz as u128);
            scaled.min(u32::MAX as u128) as u32
        } else {
            0
        };
        slot.last_duration_us = us;
        if us > slot.max_duration_us {
            slot.max_duration_us = us;
        }
    }

    /// Liefert die verbleibende Zeit in Millisekunden bis zum nächsten fälligen Task
    /// (`0`, falls bereits ein Task bereit ist; `u64::MAX`, falls kein Task aktiv ist).
    pub fn time_until_next_due_ms(&self, now_ms: u64) -> u64 {
        let mut min_wait = u64::MAX;
        for slot in &self.tasks {
            if !slot.active || slot.paused {
                continue;
            }
            if slot.force_wake || now_ms >= slot.next_due_ms {
                return 0;
            }
            let wait = slot.next_due_ms - now_ms;
            if wait < min_wait {
                min_wait = wait;
            }
        }
        min_wait
    }

    /// Liefert einen unveränderlichen Snapshot aller Slots (z. B. für den `sched`-Befehl).
    pub fn tasks(&self) -> &[SchedTaskSlot; MAX_SCHED_TASKS] {
        &self.tasks
    }

    /// Anzahl aktuell aktiver (nicht deaktivierter) Slots.
    pub fn active_count(&self) -> usize {
        self.tasks.iter().filter(|s| s.active).count()
    }

    fn find_free_slot(&self) -> Option<usize> {
        self.tasks.iter().position(|s| !s.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_in_priority_and_deadline_order() {
        let mut sched = CoopScheduler::new();
        let _p2 = sched
            .spawn_periodic(
                "hud-footer",
                KernelJob::HudFooter10Hz,
                TaskPriority::UiTelemetry,
                10,
                0,
            )
            .unwrap();
        let _p1 = sched
            .spawn_periodic(
                "usb-hotplug",
                KernelJob::UsbHotplugCheck,
                TaskPriority::DriverPoll,
                10,
                0,
            )
            .unwrap();
        let _p0_late = sched
            .spawn_periodic(
                "kbd-typematic",
                KernelJob::KbdTypematic,
                TaskPriority::CriticalInput,
                10,
                2,
            )
            .unwrap();
        let _p0_early = sched
            .spawn_periodic(
                "usb-hid-poll",
                KernelJob::UsbHidPoll,
                TaskPriority::CriticalInput,
                10,
                0,
            )
            .unwrap();

        assert_eq!(sched.time_until_next_due_ms(5), 5);
        assert_eq!(sched.time_until_next_due_ms(12), 0);

        let first = sched.next_ready(12).unwrap();
        assert_eq!(first.1, KernelJob::UsbHidPoll);
        let second = sched.next_ready(12).unwrap();
        assert_eq!(second.1, KernelJob::KbdTypematic);
        let third = sched.next_ready(12).unwrap();
        assert_eq!(third.1, KernelJob::UsbHotplugCheck);
        let fourth = sched.next_ready(12).unwrap();
        assert_eq!(fourth.1, KernelJob::HudFooter10Hz);
        assert_eq!(sched.next_ready(12), None);
    }

    #[test]
    fn coalesces_missed_deadlines_without_burst_storm() {
        let mut sched = CoopScheduler::new();
        let hid = sched
            .spawn_periodic(
                "usb-hid-poll",
                KernelJob::UsbHidPoll,
                TaskPriority::CriticalInput,
                8,
                0,
            )
            .unwrap();

        // Nach einem 100-ms-Stall darf der 8-ms-Task genau einmal laufen.
        let picked = sched.next_ready(100).unwrap();
        assert_eq!(picked, (hid, KernelJob::UsbHidPoll));
        assert_eq!(sched.next_ready(100), None);

        let slot = &sched.tasks()[hid.0 as usize];
        assert!(slot.coalesced_skips > 0);
        assert_eq!(slot.coalesced_skips, (100 - 8) / 8);
        assert_eq!(slot.next_due_ms, 108);

        // Profiling testen.
        sched.record_duration(hid, 25_000, 1_000_000_000);
        let slot = &sched.tasks()[hid.0 as usize];
        assert_eq!(slot.run_count, 1);
        assert_eq!(slot.last_duration_us, 25);
        assert_eq!(slot.max_duration_us, 25);
    }

    #[test]
    fn wake_now_preempts_future_deadline() {
        let mut sched = CoopScheduler::new();
        let hid = sched
            .spawn_periodic(
                "usb-hid-poll",
                KernelJob::UsbHidPoll,
                TaskPriority::CriticalInput,
                8,
                0,
            )
            .unwrap();

        assert_eq!(sched.next_ready(1), None);
        sched.wake_now(hid);
        assert_eq!(sched.time_until_next_due_ms(1), 0);

        let picked = sched.next_ready(1).unwrap();
        assert_eq!(picked, (hid, KernelJob::UsbHidPoll));
        assert_eq!(sched.next_ready(1), None);
        assert_eq!(sched.tasks()[hid.0 as usize].next_due_ms, 9);
    }
}
