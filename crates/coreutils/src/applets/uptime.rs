//! Applet `uptime` (`uptime`, `timer`, `irq`): Timer-, IRQ- & Uptime-Diagnose.

use core::fmt::Write;

use ferrum_user_rt::clock::ClockPageReader;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_CLOCK_PAGE, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_TIMER_IRQ;
use ferrum_user_rt::uabi_wire::{
    TimerIrqWire, TIMER_FLAG_HPET_PRESENT, TIMER_FLAG_INTERRUPTS_ENABLED,
};

use crate::common::call_read_struct;

/// Applet `6 = "uptime"` (`uptime`, `timer`, `irq`): Timer-, IRQ- & Uptime-Diagnose.
#[no_mangle]
pub extern "C" fn applet_uptime() -> ! {
    let mut out = BufWriter::<512>::new();
    let mut buf = [0u8; TimerIrqWire::SIZE];
    if call_read_struct(CAP_SYSINFO, OP_SYS_TIMER_IRQ, &mut buf, [0; 4]) == 0 {
        if let Some(t) = TimerIrqWire::from_bytes(&buf) {
            let hpet = (t.flags & TIMER_FLAG_HPET_PRESENT) != 0;
            let if_flag = usize::from((t.flags & TIMER_FLAG_INTERRUPTS_ENABLED) != 0);
            let _ = writeln!(
                out,
                "[TIMER] src={} HPET={}({} Hz) LAPIC_bus={} Hz ticks_per_ms={} target={} Hz IF={}",
                t.source_str(),
                hpet,
                t.hpet_freq_hz,
                t.lapic_bus_hz,
                t.lapic_ticks_per_ms,
                t.target_hz,
                if_flag
            );
            let _ = writeln!(
                out,
                "[IRQ  ] timer_ticks_ms={} rdtsc_ms={} apic_spurious={} apic_errors={} pic_spurious={}",
                t.ticks_ms, t.rdtsc_ms, t.apic_spurious, t.apic_errors, t.pic_spurious
            );
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    // Fallback über Zero-Syscall-ClockPage
    if let Some(clk) = ClockPageReader::map_from_handle(CAP_CLOCK_PAGE) {
        let (mono_ns, _) = clk.read_now();
        let _ = writeln!(out, "[UPTIME] {} ms (ClockPage)", mono_ns / 1_000_000);
        let _ = out.flush_stdout();
        sys_exit(0)
    }
    sys_exit(1)
}
