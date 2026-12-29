//! Ring-3-Wrapper für `IrqControl`-Capabilities (`OP_IRQ_BIND_PULSE` / `OP_IRQ_ACK` / `OP_IRQ_MASK`).

use ferrum_common::uabi::{OP_IRQ_ACK, OP_IRQ_BIND_PULSE, OP_IRQ_MASK};

use crate::syscall::sys_call_words;

/// Typisiertes `IrqControl`-Handle für Ring-3-Treiber.
#[derive(Clone, Copy, Debug)]
pub struct IrqPulseHandle {
    handle: u32,
}

impl IrqPulseHandle {
    pub const fn new(handle: u32) -> Self {
        Self { handle }
    }

    /// Bindet `(endpoint_handle, pulse_bit)` an diesen Hardware-IRQ-Vektor.
    pub fn bind_pulse(&self, endpoint_handle: u32, pulse_bit: u64) -> bool {
        sys_call_words(
            self.handle,
            OP_IRQ_BIND_PULSE,
            [endpoint_handle as u64, pulse_bit, 0, 0, 0],
        )
        .status
            == 0
    }

    /// Quittiert den Hardware-IRQ und demaskiert Level-`INTx` im I/O-APIC.
    pub fn ack(&self) -> bool {
        sys_call_words(self.handle, OP_IRQ_ACK, [0; 5]).status == 0
    }

    /// Maskiert den Hardware-IRQ explizit.
    pub fn mask(&self) -> bool {
        sys_call_words(self.handle, OP_IRQ_MASK, [0; 5]).status == 0
    }
}
