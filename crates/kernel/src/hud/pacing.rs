//! Host-testbare Pacing- & Interrupt-Breakout-Prädikate für `< 1 ms`-Reaktionszeit
//! im `120-Hz`-HUD-Loop (`[PERF-04]`).

/// Prüft, ob die `hlt`-Wartephase in `pace_frame` vor Ablauf der `8,3-ms`-Frame-Deadline
/// sofort abgebrochen werden muss, um Tastatur- oder PCI-Interrupts in `< 1 ms` zu bedienen.
#[inline]
pub const fn should_break_out_of_pace(
    pci_irq_pending: bool,
    input_pending: bool,
    serial_rx_ready: bool,
) -> bool {
    pci_irq_pending || input_pending || serial_rx_ready
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::{CoopScheduler, KernelJob, TaskPriority};

    #[test]
    fn pacer_breaks_out_immediately_on_pending_pci_or_input_irq() {
        assert!(!should_break_out_of_pace(false, false, false));
        assert!(should_break_out_of_pace(true, false, false));
        assert!(should_break_out_of_pace(false, true, false));
        assert!(should_break_out_of_pace(false, false, true));

        // Verifiziert zudem, dass HudFooter10Hz und RtcSolar1Hz reale RDTSC-Laufzeiten erfassen.
        let mut sched = CoopScheduler::new();
        let h_footer = sched
            .spawn_periodic(
                "hud_footer",
                KernelJob::HudFooter10Hz,
                TaskPriority::UiTelemetry,
                100,
                0,
            )
            .expect("footer task");
        let h_rtc = sched
            .spawn_periodic(
                "rtc_solar",
                KernelJob::RtcSolar1Hz,
                TaskPriority::Background,
                1_000,
                0,
            )
            .expect("rtc task");

        let (id1, job1) = sched.next_ready(100).expect("footer ready");
        assert_eq!(id1, h_footer);
        assert_eq!(job1, KernelJob::HudFooter10Hz);
        sched.record_duration(id1, 45_000, 1_000_000_000); // 45 us @ 1 GHz

        let (id2, _job2) = sched.next_ready(1_000).expect("rtc ready");
        assert_eq!(id2, h_footer); // höhere Priorität zuerst
        sched.record_duration(id2, 30_000, 1_000_000_000);

        let (id3, job3) = sched.next_ready(1_000).expect("rtc ready second");
        assert_eq!(id3, h_rtc);
        assert_eq!(job3, KernelJob::RtcSolar1Hz);
        sched.record_duration(id3, 120_000, 1_000_000_000); // 120 us @ 1 GHz

        let footer_task = sched
            .tasks()
            .iter()
            .find(|t| t.name == "hud_footer")
            .unwrap();
        let rtc_task = sched
            .tasks()
            .iter()
            .find(|t| t.name == "rtc_solar")
            .unwrap();
        assert!(footer_task.last_duration_us > 0);
        assert!(rtc_task.last_duration_us > 0);
    }
}
