//! Ring-0-`KernelService`-Gateways (`Phase A`: `HeapStatsReadOnly`, `TtyWriteOnly`)
//! sowie der kompakte `32`-Einträge-`IpcTraceRing` für `ipctrace`.

use alloc::string::String;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::ipc::lease::read_lease_into_kernel_buf;
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::KernelFrameBackend;
use crate::proc::handle::{
    Errno, KernelServiceKind, ProcessId, RIGHT_CALL, RIGHT_READ, RIGHT_WRITE,
};
use crate::proc::table::LeaseDesc;

/// `HeapStatsReadOnly` Op-Code: liefert `32-B`-Speicher-Snapshot in `RSI/RDX/R10/R8`.
pub const OP_QUERY_HEAP_STATS: u16 = 0x0001;
/// `TtyWriteOnly` Op-Code: liest max. `4 KiB` UTF-8/ANSI aus `Lease 0` (`LEASE_READ`).
pub const OP_TTY_WRITE: u16 = 0x0001;

/// Maximalgröße eines einzelnen `TtyWriteOnly`-Lease-Schreibaufrufs (`4 KiB`).
pub const MAX_TTY_LEASE_BYTES: usize = 4096;

/// Kapazität des kompakten `ipctrace`-Ringpuffers.
pub const IPC_TRACE_CAP: usize = 32;

/// Ereignistyp für `ipctrace`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcTraceKind {
    Call = 1,
    Recv = 2,
    Reply = 3,
    Pulse = 4,
    LeaseIo = 5,
    MemMap = 6,
    Spawn = 7,
    Exit = 8,
    Fault = 9,
}

impl IpcTraceKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Call => "CALL",
            Self::Recv => "RECV",
            Self::Reply => "REPLY",
            Self::Pulse => "PULSE",
            Self::LeaseIo => "LEASE",
            Self::MemMap => "MMAP",
            Self::Spawn => "SPAWN",
            Self::Exit => "EXIT",
            Self::Fault => "FAULT",
        }
    }
}

/// Ein einzelner Eintrag im `ipctrace`-Ringpuffer (`0` Heap-Allokationen).
#[derive(Clone, Copy, Debug)]
pub struct IpcTraceEvent {
    pub kind: IpcTraceKind,
    pub caller: ProcessId,
    pub target_tag: u32,
    pub op_code: u16,
    pub status: i64,
    pub duration_ticks: u64,
}

/// Ringpuffer der letzten `32` IPC-/Spawn-/Fault-Ereignisse.
pub struct IpcTraceRing {
    entries: [Option<IpcTraceEvent>; IPC_TRACE_CAP],
    head: usize,
    count: usize,
    pub total_events: u64,
}

impl Default for IpcTraceRing {
    fn default() -> Self {
        Self::new()
    }
}

impl IpcTraceRing {
    pub const fn new() -> Self {
        Self {
            entries: [None; IPC_TRACE_CAP],
            head: 0,
            count: 0,
            total_events: 0,
        }
    }

    pub fn push(&mut self, ev: IpcTraceEvent) {
        let idx = (self.head + self.count) % IPC_TRACE_CAP;
        if self.count == IPC_TRACE_CAP {
            self.entries[self.head] = Some(ev);
            self.head = (self.head + 1) % IPC_TRACE_CAP;
        } else {
            self.entries[idx] = Some(ev);
            self.count += 1;
        }
        self.total_events = self.total_events.saturating_add(1);
    }

    pub fn clear(&mut self) {
        self.entries = [None; IPC_TRACE_CAP];
        self.head = 0;
        self.count = 0;
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn snapshot(&self) -> ([Option<IpcTraceEvent>; IPC_TRACE_CAP], usize) {
        let mut out = [None; IPC_TRACE_CAP];
        for (i, slot) in out.iter_mut().enumerate().take(self.count) {
            *slot = self.entries[(self.head + i) % IPC_TRACE_CAP];
        }
        (out, self.count)
    }

    /// Kopiert alle Einträge heap-gestützt in einen `Vec` (schont den `16-KiB`-Kernel-Stack).
    pub fn snapshot_vec(&self) -> alloc::vec::Vec<Option<IpcTraceEvent>> {
        let mut out = alloc::vec::Vec::with_capacity(self.count);
        for i in 0..self.count {
            out.push(self.entries[(self.head + i) % IPC_TRACE_CAP]);
        }
        out
    }
}

pub static IPC_TRACE_ENABLED: AtomicBool = AtomicBool::new(true);
pub static IPC_TRACE_RING: IrqSpinLock<IpcTraceRing> = IrqSpinLock::new(IpcTraceRing::new());

/// Zeichnet ein IPC-/Spawn-/Fault-Ereignis auf, wenn `ipctrace` aktiviert ist.
pub fn record_trace(
    kind: IpcTraceKind,
    caller: ProcessId,
    target_tag: u32,
    op_code: u16,
    status: i64,
    duration_ticks: u64,
) {
    if !IPC_TRACE_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    IPC_TRACE_RING.lock().push(IpcTraceEvent {
        kind,
        caller,
        target_tag,
        op_code,
        status,
        duration_ticks,
    });
}

/// Fester Ausgabepuffer (max. `4 KiB`) für synchrone `run <applet>`-Ausgaben aus Ring 3.
pub struct UserTtyCapture {
    buf: [u8; MAX_TTY_LEASE_BYTES],
    len: usize,
    echo_serial: bool,
}

impl UserTtyCapture {
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_TTY_LEASE_BYTES],
            len: 0,
            echo_serial: true,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn set_echo_serial(&mut self, echo: bool) {
        self.echo_serial = echo;
    }

    pub fn echo_serial(&self) -> bool {
        self.echo_serial
    }

    pub fn append(&mut self, bytes: &[u8]) {
        let space = MAX_TTY_LEASE_BYTES.saturating_sub(self.len);
        let take = bytes.len().min(space);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
    }

    pub fn take_string(&mut self) -> String {
        let s = core::str::from_utf8(&self.buf[..self.len])
            .unwrap_or("")
            .into();
        self.len = 0;
        s
    }
}

impl Default for UserTtyCapture {
    fn default() -> Self {
        Self::new()
    }
}

pub static USER_TTY_CAPTURE: IrqSpinLock<UserTtyCapture> = IrqSpinLock::new(UserTtyCapture::new());

/// Bedient einen synchronen `sys_call` auf eines der beiden `Phase-A`-`KernelService`-Gateways.
pub fn dispatch_kernel_service(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    if (rights & RIGHT_CALL) == 0 {
        return Err(Errno::InvalidHandle);
    }

    match kind {
        KernelServiceKind::HeapStatsReadOnly => {
            if (rights & RIGHT_READ) == 0 || op_code != OP_QUERY_HEAP_STATS {
                return Err(Errno::InvalidArgs);
            }
            let kpi = crate::mm::kpi_snapshot();
            Ok([
                kpi.buddy.free_pages(),
                kpi.buddy.total_pages(),
                kpi.slub.allocated_bytes as u64,
                kpi.bsp_stack.used_bytes as u64,
                0,
            ])
        }
        KernelServiceKind::TtyWriteOnly => {
            if (rights & RIGHT_WRITE) == 0 || op_code != OP_TTY_WRITE {
                return Err(Errno::InvalidArgs);
            }
            let lease = leases.first().ok_or(Errno::LeaseBounds)?;
            let want = (lease.len as usize).min(MAX_TTY_LEASE_BYTES);
            if want == 0 {
                return Ok([0; 5]);
            }
            // Heap-Puffer statt 4-KiB-Stack-Array (schont den 16-KiB-Kernel-Stack!).
            let mut tmp = alloc::vec![0u8; want];
            let max_pa = crate::mm::paging::detect_max_phys_bits();
            let backend = KernelFrameBackend;
            let got =
                read_lease_into_kernel_buf(client_pml4, lease, 0, &mut tmp, max_pa, &backend)?;
            let text = core::str::from_utf8(&tmp[..got]).unwrap_or("");
            if !text.is_empty() {
                let echo = {
                    let mut cap = USER_TTY_CAPTURE.lock();
                    cap.append(text.as_bytes());
                    cap.echo_serial()
                };
                if echo {
                    crate::platform::serial_write_str(text);
                }
                // Kurze Zeilen ebenfalls in `TTY_LOG_INBOX` einstellen (max. 160 B/Zeile).
                let mut inbox = crate::services::TTY_LOG_INBOX.lock();
                for line in text.lines() {
                    let _ = inbox.push_str(line);
                }
            }
            Ok([got as u64, 0, 0, 0, 0])
        }
    }
}
