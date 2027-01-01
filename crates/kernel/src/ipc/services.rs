//! Ring-0-`KernelService`-Gateways („Pseudo-Inboxes“ in `Phase A`), `ActiveExecState`,
//! `ActiveDiscoveryState`, Pipe-kompatibles `UserTtyCapture` und `IpcTraceRing`.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ferrum_common::uabi::{
    CommandDescriptor, ExecArgsHeader, MAX_DISCOVER_BATCH, MAX_EXEC_ARGS_BYTES, OP_DISCOVER_BATCH,
    OP_EXEC_GET_ARGS, OP_EXEC_READ_STDIN,
};

use crate::ipc::lease::{read_lease_into_kernel_buf, write_lease_from_kernel_buf};
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::{lookup_verified_elf, ElfObjectId, KernelFrameBackend};
use crate::proc::handle::{
    Errno, KernelServiceKind, ProcessId, RIGHT_CALL, RIGHT_READ, RIGHT_WRITE,
};
use crate::proc::table::LeaseDesc;
use crate::shell::registry::COMMAND_REGISTRY;

/// `HeapStatsReadOnly` Op-Code: liefert `32-B`-Speicher-Snapshot in `RSI/RDX/R10/R8`.
pub const OP_QUERY_HEAP_STATS: u16 = ferrum_common::uabi::OP_QUERY_HEAP_STATS;
/// `TtyWriteOnly` Op-Code: liest max. `4 KiB` UTF-8/ANSI aus `Lease 0` (`LEASE_READ`).
pub const OP_TTY_WRITE: u16 = ferrum_common::uabi::OP_TTY_WRITE;

/// Maximalgröße eines einzelnen `TtyWriteOnly`-Lease-Schreibaufrufs (`4 KiB`).
pub const MAX_TTY_LEASE_BYTES: usize = 4096;

/// Obergrenze für gesammelte Ring-3-Ausgaben pro synchronem Shell-Aufruf (`256 KiB`).
/// Maximale Pipeline-/Capture-Größe für mehrstufige Streaming-Pipelines (`4 MiB`, hebt das alte `64-KiB`-Limit auf `#51`).
pub const MAX_TTY_CAPTURE_BYTES: usize = 4 * 1024 * 1024;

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
    pub fn snapshot_vec(&self) -> Vec<Option<IpcTraceEvent>> {
        let mut out = Vec::with_capacity(self.count);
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

/// Von einem Ring-3-Utility über ein Control-Gateway vorgemerkte Host-Shell-Aktion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PendingShellAction {
    #[default]
    None,
    ReplaySlide,
    SetLightOverride(Option<(u8, u8)>),
    /// `0=60 Hz, 1=120 Hz, 2=240 Hz, 3=Uncapped`.
    SetFpsMode(u8),
    Clear,
    RefreshPanel,
    RescanUsb,
    Reboot,
    ConfirmReboot,
    PowerOff,
}

/// Aktiver synchroner Aufrufkontext (`verb`, `args`, `cwd`, `stdin`, `pending_action`).
pub struct ActiveExecState {
    pub verb: String,
    pub args: String,
    pub cwd: String,
    pub stdin: Vec<u8>,
    pub pending_action: PendingShellAction,
}

impl Default for ActiveExecState {
    fn default() -> Self {
        Self::new()
    }
}

impl ActiveExecState {
    pub const fn new() -> Self {
        Self {
            verb: String::new(),
            args: String::new(),
            cwd: String::new(),
            stdin: Vec::new(),
            pending_action: PendingShellAction::None,
        }
    }

    pub fn set(&mut self, verb: &str, args: &str, cwd: &str) {
        self.set_with_stdin(verb, args, cwd, &[]);
    }

    pub fn set_with_stdin(&mut self, verb: &str, args: &str, cwd: &str, stdin_bytes: &[u8]) {
        self.verb.clear();
        self.verb.push_str(verb);
        self.args.clear();
        self.args.push_str(args);
        self.cwd.clear();
        self.cwd.push_str(cwd);
        self.stdin.clear();
        let take = stdin_bytes.len().min(MAX_TTY_CAPTURE_BYTES);
        if take > 0 && self.stdin.try_reserve(take).is_ok() {
            self.stdin.extend_from_slice(&stdin_bytes[..take]);
        }
        self.pending_action = PendingShellAction::None;
    }

    pub fn take_action(&mut self) -> PendingShellAction {
        core::mem::replace(&mut self.pending_action, PendingShellAction::None)
    }

    pub fn clear(&mut self) {
        self.verb.clear();
        self.args.clear();
        self.cwd.clear();
        self.stdin.clear();
        self.pending_action = PendingShellAction::None;
    }
}

pub static ACTIVE_EXEC_STATE: IrqSpinLock<ActiveExecState> =
    IrqSpinLock::new(ActiveExecState::new());

/// Aktiver Discovery-Kontext während eines `__discover`-Ring-3-Laufs.
pub struct ActiveDiscoveryState {
    pub active: bool,
    pub elf_id: ElfObjectId,
    pub utility_name: String,
    pub registered: usize,
    pub rejected: usize,
}

impl Default for ActiveDiscoveryState {
    fn default() -> Self {
        Self::new()
    }
}

impl ActiveDiscoveryState {
    pub const fn new() -> Self {
        Self {
            active: false,
            elf_id: ElfObjectId(0),
            utility_name: String::new(),
            registered: 0,
            rejected: 0,
        }
    }

    pub fn begin(&mut self, elf_id: ElfObjectId, utility_name: &str) {
        self.active = true;
        self.elf_id = elf_id;
        self.utility_name.clear();
        self.utility_name.push_str(utility_name);
        self.registered = 0;
        self.rejected = 0;
    }

    pub fn finish(&mut self) -> (usize, usize) {
        self.active = false;
        self.elf_id = ElfObjectId(0);
        self.utility_name.clear();
        (self.registered, self.rejected)
    }
}

pub static ACTIVE_DISCOVERY_STATE: IrqSpinLock<ActiveDiscoveryState> =
    IrqSpinLock::new(ActiveDiscoveryState::new());

/// Heap-gestützter Ausgabepuffer (bis `256 KiB`) für synchrone Ring-3-Ausgaben.
///
/// Im `capture_only`-Modus (Pipes `| grep`, Redirects `>`, direkte Shell-Ausführung über
/// `emit_msg`) wird nicht direkt in `TTY_LOG_INBOX` oder `COM1` geschrieben, sodass
/// Ausgabe-Filterung und Umleitung 100 % konsistent funktionieren.
pub struct UserTtyCapture {
    buf: Vec<u8>,
    echo_serial: bool,
    capture_only: bool,
}

impl UserTtyCapture {
    pub const fn new() -> Self {
        Self {
            buf: Vec::new(),
            echo_serial: true,
            capture_only: false,
        }
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    pub fn set_echo_serial(&mut self, echo: bool) {
        self.echo_serial = echo;
    }

    pub fn set_capture_only(&mut self, capture_only: bool) {
        self.capture_only = capture_only;
    }

    pub fn echo_serial(&self) -> bool {
        self.echo_serial
    }

    pub fn capture_only(&self) -> bool {
        self.capture_only
    }

    pub fn append(&mut self, bytes: &[u8]) {
        let space = MAX_TTY_CAPTURE_BYTES.saturating_sub(self.buf.len());
        let take = bytes.len().min(space);
        if take > 0 && self.buf.try_reserve(take).is_ok() {
            self.buf.extend_from_slice(&bytes[..take]);
        }
    }

    pub fn take_string(&mut self) -> String {
        let bytes = core::mem::take(&mut self.buf);
        match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        }
    }
}

impl Default for UserTtyCapture {
    fn default() -> Self {
        Self::new()
    }
}

pub static USER_TTY_CAPTURE: IrqSpinLock<UserTtyCapture> = IrqSpinLock::new(UserTtyCapture::new());

/// Erweiterungs-Hook für die domänenspezifischen Pseudo-Inbox-Gateways (`SysInfo`, `Vfs`, `Kbd`, `Hud`, `Power`).
pub type ExtendedGatewayFn = fn(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno>;

static EXTENDED_GATEWAY_HOOK: AtomicUsize = AtomicUsize::new(0);

/// Registriert den erweiterten Gateway-Dispatcher (`ipc/gateways/`).
pub fn register_extended_gateway_hook(hook: ExtendedGatewayFn) {
    EXTENDED_GATEWAY_HOOK.store(hook as usize, Ordering::SeqCst);
}

/// Serialisiert `(verb, args, cwd)` in ein `ExecArgsHeader`-Paket für `OP_EXEC_GET_ARGS`.
pub fn encode_exec_args_packet(verb: &str, args: &str, cwd: &str) -> Vec<u8> {
    let v = verb.as_bytes();
    let a = args.as_bytes();
    let c = cwd.as_bytes();
    let max_payload = MAX_EXEC_ARGS_BYTES.saturating_sub(16);
    let v_len = v.len().min(max_payload);
    let a_len = a.len().min(max_payload.saturating_sub(v_len));
    let c_len = c.len().min(max_payload.saturating_sub(v_len + a_len));
    let total = 16 + v_len + a_len + c_len;
    let hdr = ExecArgsHeader {
        verb_len: v_len as u16,
        args_len: a_len as u16,
        cwd_len: c_len as u16,
        flags: 0,
        total_len: total as u32,
        _reserved: 0,
    };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&hdr.to_le_bytes());
    out.extend_from_slice(&v[..v_len]);
    out.extend_from_slice(&a[..a_len]);
    out.extend_from_slice(&c[..c_len]);
    out
}

fn handle_discover_batch(client_pml4: u64, leases: &[LeaseDesc]) -> Result<[u64; 5], Errno> {
    let lease = leases.first().ok_or(Errno::LeaseBounds)?;
    let byte_len = lease.len as usize;
    if byte_len == 0 || byte_len % 128 != 0 || byte_len > MAX_DISCOVER_BATCH * 128 {
        return Err(Errno::InvalidArgs);
    }

    let (elf_id, utility_name) = {
        let st = ACTIVE_DISCOVERY_STATE.lock();
        if !st.active || !st.elf_id.is_valid() {
            return Err(Errno::InvalidHandle);
        }
        (st.elf_id, st.utility_name.clone())
    };
    let elf_obj = lookup_verified_elf(elf_id).ok_or(Errno::InvalidElf)?;

    let mut raw = alloc::vec![0u8; byte_len];
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let backend = KernelFrameBackend;
    let got = read_lease_into_kernel_buf(client_pml4, lease, 0, &mut raw, max_pa, &backend)?;
    if got != byte_len {
        return Err(Errno::LeaseBounds);
    }

    let count = byte_len / 128;
    let mut reg_ok = 0usize;
    let mut reg_err = 0usize;
    {
        let mut reg = COMMAND_REGISTRY.lock();
        for i in 0..count {
            let slice = &raw[i * 128..(i + 1) * 128];
            let Some(desc) = CommandDescriptor::from_le_bytes(slice) else {
                reg_err += 1;
                continue;
            };
            let Some(app_entry) = elf_obj.applet(desc.applet_idx as usize) else {
                reg_err += 1;
                continue;
            };
            match reg.register_command_checked(
                elf_id,
                &utility_name,
                &desc,
                app_entry.required_caps,
                elf_obj.applets.len(),
            ) {
                Ok(()) => reg_ok += 1,
                Err(_) => reg_err += 1,
            }
        }
    }
    {
        let mut st = ACTIVE_DISCOVERY_STATE.lock();
        st.registered = st.registered.saturating_add(reg_ok);
        st.rejected = st.rejected.saturating_add(reg_err);
    }
    Ok([reg_ok as u64, reg_err as u64, 0, 0, 0])
}

/// Bedient einen synchronen `sys_call` auf eines der `Phase-A`-`KernelService`-Gateways.
pub fn dispatch_kernel_service(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    if (rights & RIGHT_CALL) == 0 {
        return Err(Errno::InvalidHandle);
    }

    match kind {
        KernelServiceKind::HeapStatsReadOnly if op_code == OP_QUERY_HEAP_STATS => {
            if (rights & RIGHT_READ) == 0 {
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
        KernelServiceKind::TtyWriteOnly => match op_code {
            OP_TTY_WRITE => {
                if (rights & RIGHT_WRITE) == 0 {
                    return Err(Errno::InvalidArgs);
                }
                let lease = leases.first().ok_or(Errno::LeaseBounds)?;
                let want = (lease.len as usize).min(MAX_TTY_LEASE_BYTES);
                if want == 0 {
                    return Ok([0; 5]);
                }
                let mut tmp = alloc::vec![0u8; want];
                let max_pa = crate::mm::paging::detect_max_phys_bits();
                let backend = KernelFrameBackend;
                let got =
                    read_lease_into_kernel_buf(client_pml4, lease, 0, &mut tmp, max_pa, &backend)?;
                if got > 0 {
                    let (echo, capture_only) = {
                        let mut cap = USER_TTY_CAPTURE.lock();
                        cap.append(&tmp[..got]);
                        (cap.echo_serial(), cap.capture_only())
                    };
                    if !capture_only {
                        let text = alloc::string::String::from_utf8_lossy(&tmp[..got]);
                        if echo {
                            if text.contains("ϜerrumΩΣ") {
                                let mut ascii_buf =
                                    alloc::string::String::with_capacity(text.len());
                                crate::shell::uname::transliterate_com1_ascii(&text, |b| {
                                    ascii_buf.push(b as char);
                                });
                                crate::platform::serial_write_str(&ascii_buf);
                            } else {
                                crate::platform::serial_write_str(&text);
                            }
                        }
                        let mut inbox = crate::services::TTY_LOG_INBOX.lock();
                        for line in text.lines() {
                            let _ = inbox.push_str(line);
                        }
                    }
                }
                Ok([got as u64, 0, 0, 0, 0])
            }
            OP_EXEC_GET_ARGS => {
                if (rights & RIGHT_READ) == 0 {
                    return Err(Errno::InvalidArgs);
                }
                let lease = leases.first().ok_or(Errno::LeaseBounds)?;
                let packet = {
                    let st = ACTIVE_EXEC_STATE.lock();
                    encode_exec_args_packet(&st.verb, &st.args, &st.cwd)
                };
                let max_pa = crate::mm::paging::detect_max_phys_bits();
                let backend = KernelFrameBackend;
                let written =
                    write_lease_from_kernel_buf(client_pml4, lease, 0, &packet, max_pa, &backend)?;
                Ok([written as u64, packet.len() as u64, 0, 0, 0])
            }
            OP_EXEC_READ_STDIN => {
                if (rights & RIGHT_READ) == 0 {
                    return Err(Errno::InvalidArgs);
                }
                let lease = leases.first().ok_or(Errno::LeaseBounds)?;
                let offset = words[0] as usize;
                let (chunk, total) = {
                    let st = ACTIVE_EXEC_STATE.lock();
                    let tot = st.stdin.len();
                    if offset >= tot {
                        (Vec::new(), tot)
                    } else {
                        let avail = (lease.len as usize).min(MAX_TTY_LEASE_BYTES);
                        let end = (offset + avail).min(tot);
                        (st.stdin[offset..end].to_vec(), tot)
                    }
                };
                if chunk.is_empty() {
                    return Ok([0, total as u64, 0, 0, 0]);
                }
                let max_pa = crate::mm::paging::detect_max_phys_bits();
                let backend = KernelFrameBackend;
                let written =
                    write_lease_from_kernel_buf(client_pml4, lease, 0, &chunk, max_pa, &backend)?;
                Ok([written as u64, total as u64, 0, 0, 0])
            }
            _ => Err(Errno::InvalidArgs),
        },
        KernelServiceKind::DiscoveryRegister => {
            if (rights & RIGHT_WRITE) == 0 || op_code != OP_DISCOVER_BATCH {
                return Err(Errno::InvalidArgs);
            }
            handle_discover_batch(client_pml4, leases)
        }
        other => {
            let hook_ptr = EXTENDED_GATEWAY_HOOK.load(Ordering::Acquire);
            if hook_ptr != 0 {
                let hook: ExtendedGatewayFn = unsafe { core::mem::transmute(hook_ptr) };
                hook(other, rights, op_code, words, client_pml4, leases)
            } else {
                Err(Errno::InvalidArgs)
            }
        }
    }
}
