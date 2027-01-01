//! `IrqControl` → `O(1)`-`Pulse`-Forwarding (`0x40..=0x4F`, `Phase B`, `[TD-31]`).
//!
//! Die Zero-SIMD-Hardware-ISR-Stubs (`irq_stub_pci_0..15` in `arch/irq.rs`) maskieren
//! Level-Triggered-`INTx`-Pins vor `LAPIC EOI` im I/O-APIC und setzen ihr Bit in
//! `PCI_IRQ_PENDING`. Dieses Modul bindet jeden PCI-Vektor-Slot (`0..16`) an ein
//! Ring-3-Treiber-`(target_pid, pulse_bit)`-Paar, liefert ausstehende IRQs als koaleszierte
//! `O(1)`-Pulses aus (inkl. `VEC_IPI_RESCHED` über Kerngrenzen) und demaskiert den
//! I/O-APIC-Pin unter `IOAPIC_LOCK` erst nach explizitem `OP_IRQ_ACK`.
//!
//! Stirbt oder faultet ein gebundener Treiber, maskiert [`mask_and_unbind_all_for_pid`]
//! sämtliche zugeordneten Vektoren sofort dauerhaft (verhindert Interrupt-Stürme!).

use ferrum_common::uabi::{OP_IRQ_ACK, OP_IRQ_BIND_PULSE, OP_IRQ_MASK};

use crate::arch::irq::{NUM_PCI_VECTORS, VEC_PCI_BASE};
use crate::mm::sync::IrqSpinLock;
use crate::proc::handle::{Errno, HandleEntry, ProcessId, RIGHT_PULSE, RIGHT_WRITE};
use crate::proc::table::{ProcessState, ProcessTable};

/// Zustand einer einzelnen PCI-Vektor-zu-Pulse-Bindung (`0x40 + slot`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IrqPulseBinding {
    pub active: bool,
    pub target_pid: ProcessId,
    pub pulse_bit: u64,
    pub level_triggered: bool,
    pub masked: bool,
    pub delivered_count: u64,
}

/// Aufgeweckter Prozess `(pid, effective_priority, last_cpu)` nach IRQ-Pulse-Zustellung.
pub type WokenIrqProcess = (ProcessId, u8, u8);
/// Festes Array aufgeweckter Prozesse pro IRQ-Drain-Durchlauf.
pub type WokenIrqBatch = ([Option<WokenIrqProcess>; NUM_PCI_VECTORS], usize);

/// 16-Slot-Bindungstabelle für PCI-Vektoren `0x40..=0x4F`.
pub struct IrqPulseRouter {
    bindings: [IrqPulseBinding; NUM_PCI_VECTORS],
}

impl Default for IrqPulseRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl IrqPulseRouter {
    pub const fn new() -> Self {
        Self {
            bindings: [IrqPulseBinding {
                active: false,
                target_pid: ProcessId::INVALID,
                pulse_bit: 0,
                level_triggered: false,
                masked: true,
                delivered_count: 0,
            }; NUM_PCI_VECTORS],
        }
    }

    #[inline]
    fn slot_of(vector: u8) -> Option<usize> {
        let s = vector.checked_sub(VEC_PCI_BASE)? as usize;
        if s < NUM_PCI_VECTORS {
            Some(s)
        } else {
            None
        }
    }

    /// Bindet `vector` (`0x40..=0x4F`) an `(target_pid, pulse_bit)`.
    ///
    /// Überschreibt vorhandene Alt-Bindungen (z. B. nach `drvkill usb`) sauber und hält
    /// `level_triggered`-Vektoren bis zum anschließenden `OP_IRQ_ACK` nach Controller-Init
    /// logisch maskiert.
    pub fn bind(
        &mut self,
        vector: u8,
        target_pid: ProcessId,
        pulse_bit: u64,
        level_triggered: bool,
    ) -> Result<(), Errno> {
        let slot = Self::slot_of(vector).ok_or(Errno::InvalidArgs)?;
        if !target_pid.is_valid() || pulse_bit == 0 {
            return Err(Errno::InvalidArgs);
        }
        self.bindings[slot] = IrqPulseBinding {
            active: true,
            target_pid,
            pulse_bit,
            level_triggered,
            masked: level_triggered,
            delivered_count: 0,
        };
        Ok(())
    }

    /// Liefert eine Kopie des Bindungszustands für `vector`.
    #[allow(dead_code)]
    pub fn get(&self, vector: u8) -> Option<IrqPulseBinding> {
        let slot = Self::slot_of(vector)?;
        Some(self.bindings[slot])
    }

    /// Verarbeitet eine Pending-Bitmaske (`Bit i` = Vektor `0x40 + i`):
    /// - Markiert Level-`INTx`-Slots als maskiert (Hardware-Stub hat I/O-APIC bereits maskiert).
    /// - Setzt `target.pending_pulses |= pulse_bit` (`O(1)` koaleszierend) und weckt `RecvBlocked`.
    /// - Liefert die Liste aufgeweckter `(ProcessId, prio, last_cpu)`-Tupel für `PerCpuRunQueue`.
    pub fn deliver_pending_mask(
        &mut self,
        pending_mask: u32,
        table: &mut ProcessTable,
    ) -> WokenIrqBatch {
        let mut woken = [None; NUM_PCI_VECTORS];
        let mut woken_len = 0usize;
        if pending_mask == 0 {
            return (woken, 0);
        }
        for (slot, b) in self.bindings.iter_mut().enumerate() {
            if (pending_mask & (1u32 << slot)) == 0 || !b.active {
                continue;
            }
            if b.level_triggered {
                b.masked = true;
            }
            if let Some(target) = table.get_mut(b.target_pid) {
                if matches!(
                    target.state,
                    ProcessState::Dead | ProcessState::Faulted | ProcessState::Parked
                ) {
                    b.active = false;
                    b.masked = true;
                    continue;
                }
                target.pending_pulses |= b.pulse_bit;
                b.delivered_count = b.delivered_count.saturating_add(1);
                if target.state == ProcessState::RecvBlocked
                    && (target.pending_pulses & target.ipc_pulse_mask) != 0
                {
                    let matched = target.pending_pulses & target.ipc_pulse_mask;
                    target.pending_pulses &= !matched;
                    target.state = ProcessState::Ready;
                    target.ipc_deadline_ms = 0;
                    target.ipc_status = 0;
                    target.saved_frame.rax = 0;
                    target.saved_frame.rdi = matched;
                    woken[woken_len] =
                        Some((b.target_pid, target.effective_priority, target.last_cpu));
                    woken_len += 1;
                }
            } else {
                // Zielprozess existiert nicht mehr -> dauerhaft maskiert lassen!
                b.active = false;
                b.masked = true;
            }
        }
        (woken, woken_len)
    }

    /// Quittiert `vector` für `caller_pid` und meldet `true`, wenn der I/O-APIC-Pin
    /// jetzt sicher demaskiert werden darf (`level_triggered && active`).
    pub fn ack(&mut self, vector: u8, caller_pid: ProcessId) -> Result<bool, Errno> {
        let slot = Self::slot_of(vector).ok_or(Errno::InvalidArgs)?;
        let b = &mut self.bindings[slot];
        if !b.active || b.target_pid != caller_pid {
            return Err(Errno::InvalidHandle);
        }
        let need_demask = b.level_triggered && b.masked;
        b.masked = false;
        Ok(need_demask)
    }

    /// Maskiert `vector` explizit.
    pub fn mask(&mut self, vector: u8, caller_pid: ProcessId) -> Result<bool, Errno> {
        let slot = Self::slot_of(vector).ok_or(Errno::InvalidArgs)?;
        let b = &mut self.bindings[slot];
        if !b.active || b.target_pid != caller_pid {
            return Err(Errno::InvalidHandle);
        }
        b.masked = true;
        Ok(b.level_triggered)
    }

    /// Maskiert und löst alle Bindungen eines beendeten oder gefaulteten Prozesses.
    /// Liefert die Bitmaske der Vektoren, die im I/O-APIC dauerhaft maskiert werden müssen.
    pub fn unbind_all_for_pid(&mut self, dead_pid: ProcessId) -> u32 {
        let mut mask_hw_bits = 0u32;
        for (slot, b) in self.bindings.iter_mut().enumerate() {
            if b.active && b.target_pid == dead_pid {
                b.active = false;
                b.masked = true;
                if b.level_triggered {
                    mask_hw_bits |= 1u32 << slot;
                }
            }
        }
        mask_hw_bits
    }
}

/// Globale `IrqControl`-Router-Tabelle des Kernels.
pub static IRQ_PULSE_ROUTER: IrqSpinLock<IrqPulseRouter> = IrqSpinLock::new(IrqPulseRouter::new());

/// Maskiert oder demaskiert einen Level-Triggered-PCI-Vektor im I/O-APIC unter `IOAPIC_LOCK`.
fn set_hw_ioapic_mask(vector: u8, masked: bool) {
    let (ioapic_base, redtbl_lo_reg) = crate::arch::irq::get_pci_vec_ioapic(vector);
    if ioapic_base == 0 || redtbl_lo_reg < 0x10 {
        return;
    }
    unsafe {
        crate::arch::apic::set_ioapic_entry_masked(ioapic_base, redtbl_lo_reg, masked);
    }
}

/// Behandelt `sys_call` auf ein `HandleEntry::IrqControl`-Handle (`OP_IRQ_BIND_PULSE`/`OP_IRQ_ACK`/`OP_IRQ_MASK`).
pub fn dispatch_irq_control(
    caller: ProcessId,
    vector: u8,
    level_triggered: bool,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
) -> Result<[u64; 5], Errno> {
    match op_code {
        OP_IRQ_BIND_PULSE => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let ep_handle = words[0] as u32;
            let pulse_bit = words[1];
            if pulse_bit == 0 {
                return Err(Errno::InvalidArgs);
            }
            // Ziel-Endpoint-Handle des Callers validieren (`RIGHT_PULSE` erforderlich!).
            let target_pid = {
                let tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
                let p = tbl.get(caller).ok_or(Errno::InvalidHandle)?;
                match p.handles.get(ep_handle) {
                    Some(HandleEntry::Endpoint {
                        target,
                        rights: ep_r,
                    }) if (*ep_r & RIGHT_PULSE) != 0 => *target,
                    _ => return Err(Errno::InvalidHandle),
                }
            };
            IRQ_PULSE_ROUTER
                .lock()
                .bind(vector, target_pid, pulse_bit, level_triggered)?;
            if level_triggered {
                // Level-INTx bleibt bis `OP_IRQ_ACK` nach Controller-Init/`ack_interrupts()` maskiert.
                set_hw_ioapic_mask(vector, true);
            }
            Ok([vector as u64, pulse_bit, 0, 0, 0])
        }
        OP_IRQ_ACK => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let need_demask = IRQ_PULSE_ROUTER.lock().ack(vector, caller)?;
            if need_demask {
                set_hw_ioapic_mask(vector, false);
            }
            Ok([u64::from(need_demask), 0, 0, 0, 0])
        }
        OP_IRQ_MASK => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let is_level = IRQ_PULSE_ROUTER.lock().mask(vector, caller)?;
            if is_level {
                set_hw_ioapic_mask(vector, true);
            }
            Ok([1, 0, 0, 0, 0])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

/// Überträgt alle seit dem letzten Aufruf ausgelösten PCI-IRQs (`PCI_IRQ_PENDING`) in
/// koaleszierte `O(1)`-Pulses für gebundene Ring-3-Treiber und arbeitet aufgeweckte Treiber
/// sofort synchron via `run_process_sync` bis `RecvBlocked` ab (verhindert `WouldDeadlock`).
#[cfg_attr(
    not(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    )),
    allow(dead_code)
)]
pub fn drain_pending_pci_irqs_to_pulses() -> usize {
    let pending = crate::arch::irq::take_pci_irq_pending();
    if pending == 0 {
        return 0;
    }
    let (woken, count) = {
        let mut router = IRQ_PULSE_ROUTER.lock();
        let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
        router.deliver_pending_mask(pending, &mut tbl)
    };
    for item in woken[..count].iter().flatten() {
        let (pid, _prio, _last_cpu) = *item;
        if let crate::proc::sched_proc::Ring3RunOutcome::Faulted(fi) =
            crate::proc::sched_proc::run_process_sync(pid)
        {
            if let Some(svc) = crate::proc::supervisor::SUPERVISOR.lock().find_by_pid(pid) {
                let now_ms = crate::arch::irq::timer_ticks_ms().max(1);
                let _ = crate::proc::supervisor::recover_faulted_service(
                    svc, pid, fi.vector, fi.cr2, now_ms,
                );
            }
        }
    }
    count
}

/// Maskiert und löst alle `IrqControl`-Bindungen eines sterbenden oder gefaulteten Prozesses.
pub fn mask_and_unbind_all_for_pid(dead_pid: ProcessId) {
    let hw_mask_bits = IRQ_PULSE_ROUTER.lock().unbind_all_for_pid(dead_pid);
    if hw_mask_bits != 0 {
        for slot in 0..NUM_PCI_VECTORS {
            if (hw_mask_bits & (1u32 << slot)) != 0 {
                set_hw_ioapic_mask(VEC_PCI_BASE + slot as u8, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::sync_rpc::{recv_message, RecvOutcome};
    use crate::proc::elf_cache::{FrameBackend, VerifiedElfCache};
    use crate::proc::table::SpawnRequest;
    use alloc::boxed::Box;
    use alloc::vec::Vec;
    use ferrum_common::ed25519::sign_for_test_bytes;
    use ferrum_common::uelf::{
        AppletEntry, ELF_SIG_DOMAIN, FERRUM_NOTE_NAME, NOTE_TYPE_APPLETS1, NOTE_TYPE_SIG1, PF_R,
        PF_W, PF_X,
    };

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct P4K([u8; 4096]);

    struct MockB {
        base: u64,
        arena: Box<[P4K]>,
        used: Vec<bool>,
    }
    impl MockB {
        fn new(n: usize) -> Self {
            Self {
                base: 0x0010_0000,
                arena: alloc::vec![P4K([0; 4096]); n].into_boxed_slice(),
                used: alloc::vec![false; n],
            }
        }
    }
    impl FrameBackend for MockB {
        fn alloc_zeroed_frame(&mut self) -> Option<u64> {
            let i = self.used.iter().position(|&u| !u)?;
            self.used[i] = true;
            self.arena[i].0.fill(0);
            Some(self.base + (i * 4096) as u64)
        }
        fn free_frame(&mut self, phys: u64) {
            if phys >= self.base {
                let i = ((phys - self.base) as usize) / 4096;
                if i < self.used.len() {
                    self.used[i] = false;
                }
            }
        }
        fn phys_to_virt(&self, phys: u64) -> usize {
            (self.arena.as_ptr() as usize) + (phys - self.base) as usize
        }
    }

    fn tiny_elf() -> ([u8; 32], Vec<u8>) {
        let seed = [0x55u8; 32];
        let text = [0xC3u8];
        let mut nm = [0u8; 16];
        nm[..3].copy_from_slice(b"irq");
        let app = AppletEntry {
            name: nm,
            entry_vaddr: 0x0040_1000,
            required_caps: 0,
            stack_pages: 1,
            _pad: 0,
        };
        let mut msg = Vec::new();
        msg.extend_from_slice(ELF_SIG_DOMAIN);
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&1u16.to_le_bytes());
        msg.extend_from_slice(&0u16.to_le_bytes());
        msg.extend_from_slice(&1u32.to_le_bytes());
        msg.extend_from_slice(&1u32.to_le_bytes());
        msg.extend_from_slice(unsafe {
            core::slice::from_raw_parts(&app as *const AppletEntry as *const u8, 32)
        });
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&(text.len() as u64).to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_X).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&text);
        msg.extend_from_slice(&0x0040_2000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&0u64.to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_W).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());

        let (pubk, sig) = sign_for_test_bytes(&seed, &msg);
        let mut elf = alloc::vec![0u8; 8192];
        elf[0..4].copy_from_slice(b"\x7FELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[6] = 1;
        elf[16..18].copy_from_slice(&2u16.to_le_bytes());
        elf[18..20].copy_from_slice(&62u16.to_le_bytes());
        elf[20..24].copy_from_slice(&1u32.to_le_bytes());
        elf[24..32].copy_from_slice(&0x0040_1000u64.to_le_bytes());
        elf[32..40].copy_from_slice(&64u64.to_le_bytes());
        elf[52..54].copy_from_slice(&64u16.to_le_bytes());
        elf[54..56].copy_from_slice(&56u16.to_le_bytes());
        elf[56..58].copy_from_slice(&4u16.to_le_bytes());
        let write_ph = |buf: &mut [u8],
                        idx: usize,
                        pt: u32,
                        pf: u32,
                        off: u64,
                        va: u64,
                        fsz: u64,
                        msz: u64,
                        al: u64| {
            let p = 64 + idx * 56;
            buf[p..p + 4].copy_from_slice(&pt.to_le_bytes());
            buf[p + 4..p + 8].copy_from_slice(&pf.to_le_bytes());
            buf[p + 8..p + 16].copy_from_slice(&off.to_le_bytes());
            buf[p + 16..p + 24].copy_from_slice(&va.to_le_bytes());
            buf[p + 24..p + 32].copy_from_slice(&va.to_le_bytes());
            buf[p + 32..p + 40].copy_from_slice(&fsz.to_le_bytes());
            buf[p + 40..p + 48].copy_from_slice(&msz.to_le_bytes());
            buf[p + 48..p + 56].copy_from_slice(&al.to_le_bytes());
        };
        let ns = 512usize;
        elf[ns..ns + 4].copy_from_slice(&8u32.to_le_bytes());
        elf[ns + 4..ns + 8].copy_from_slice(&72u32.to_le_bytes());
        elf[ns + 8..ns + 12].copy_from_slice(&NOTE_TYPE_SIG1.to_le_bytes());
        elf[ns + 12..ns + 20].copy_from_slice(&FERRUM_NOTE_NAME);
        elf[ns + 20..ns + 22].copy_from_slice(&1u16.to_le_bytes());
        elf[ns + 24..ns + 28].copy_from_slice(&1u32.to_le_bytes());
        elf[ns + 28..ns + 92].copy_from_slice(&sig);
        let na = 640usize;
        elf[na..na + 4].copy_from_slice(&8u32.to_le_bytes());
        elf[na + 4..na + 8].copy_from_slice(&32u32.to_le_bytes());
        elf[na + 8..na + 12].copy_from_slice(&NOTE_TYPE_APPLETS1.to_le_bytes());
        elf[na + 12..na + 20].copy_from_slice(&FERRUM_NOTE_NAME);
        elf[na + 20..na + 52].copy_from_slice(unsafe {
            core::slice::from_raw_parts(&app as *const AppletEntry as *const u8, 32)
        });
        elf[4096..4097].copy_from_slice(&text);
        write_ph(
            &mut elf,
            0,
            1,
            PF_R | PF_X,
            4096,
            0x0040_1000,
            1,
            4096,
            4096,
        );
        write_ph(
            &mut elf,
            1,
            1,
            PF_R | PF_W,
            4096,
            0x0040_2000,
            0,
            4096,
            4096,
        );
        write_ph(&mut elf, 2, 4, PF_R, ns as u64, 0, 92, 92, 4);
        write_ph(&mut elf, 3, 4, PF_R, na as u64, 0, 52, 52, 4);
        (pubk, elf)
    }

    #[test]
    fn level_intx_masks_delivers_coalesced_pulse_and_demasks_only_on_ack_or_stays_masked_on_fault()
    {
        let mut backend = MockB::new(64);
        let mut cache = VerifiedElfCache::new();
        let (pubk, elf) = tiny_elf();
        let elf_id = cache
            .verify_and_insert(&elf, &pubk, 1, &mut backend)
            .unwrap();
        let mut pt = ProcessTable::new();
        let drv = pt
            .spawn(
                SpawnRequest {
                    elf: cache.get(elf_id).unwrap(),
                    applet_idx: 0,
                    base_priority: 28,
                    stack_pages_override: Some(1),
                    supervisor: None,
                    has_supervisor_ctrl: true,
                },
                &mut backend,
            )
            .unwrap();

        let mut router = IrqPulseRouter::new();
        let vec = VEC_PCI_BASE + 3; // 0x43
        let pulse_bit = 1u64 << 8;
        router.bind(vec, drv, pulse_bit, true).unwrap();

        // Treiber geht in `RecvBlocked` auf `pulse_bit`.
        assert_eq!(
            recv_message(&mut pt, drv, pulse_bit, 0),
            Ok(RecvOutcome::Blocked)
        );
        assert_eq!(pt.get(drv).unwrap().state, ProcessState::RecvBlocked);

        // Hardware-IRQ 0x43 feuert -> Level-INTx wird maskiert, Pulse weckt Treiber!
        let (woken, n) = router.deliver_pending_mask(1u32 << 3, &mut pt);
        assert_eq!(n, 1);
        assert_eq!(woken[0].unwrap().0, drv);
        assert_eq!(pt.get(drv).unwrap().state, ProcessState::Ready);
        assert_eq!(pt.get(drv).unwrap().saved_frame.rdi, pulse_bit);
        assert!(router.get(vec).unwrap().masked);

        // Erst `OP_IRQ_ACK` durch den gebundenen Treiber demaskiert den Pin!
        assert_eq!(
            router.ack(vec, ProcessId::new(99, 1)),
            Err(Errno::InvalidHandle)
        );
        assert!(router.get(vec).unwrap().masked);
        assert_eq!(router.ack(vec, drv), Ok(true));
        assert!(!router.get(vec).unwrap().masked);

        // Faultet der Treiber, bleibt der Vektor dauerhaft maskiert und ungebunden!
        let mask_hw = router.unbind_all_for_pid(drv);
        assert_eq!(mask_hw, 1u32 << 3);
        let b = router.get(vec).unwrap();
        assert!(!b.active);
        assert!(b.masked);
    }

    #[test]
    fn rebind_after_unbind_overwrites_slot_keeps_level_masked_until_ack_and_avoids_would_deadlock()
    {
        let mut backend = MockB::new(96);
        let mut cache = VerifiedElfCache::new();
        let (pubk, elf) = tiny_elf();
        let elf_id = cache
            .verify_and_insert(&elf, &pubk, 1, &mut backend)
            .unwrap();
        let mut pt = ProcessTable::new();
        let old_drv = pt
            .spawn(
                SpawnRequest {
                    elf: cache.get(elf_id).unwrap(),
                    applet_idx: 0,
                    base_priority: 24,
                    stack_pages_override: Some(1),
                    supervisor: None,
                    has_supervisor_ctrl: true,
                },
                &mut backend,
            )
            .unwrap();
        let new_drv = pt
            .spawn(
                SpawnRequest {
                    elf: cache.get(elf_id).unwrap(),
                    applet_idx: 0,
                    base_priority: 24,
                    stack_pages_override: Some(1),
                    supervisor: None,
                    has_supervisor_ctrl: true,
                },
                &mut backend,
            )
            .unwrap();
        let client = pt
            .spawn(
                SpawnRequest {
                    elf: cache.get(elf_id).unwrap(),
                    applet_idx: 0,
                    base_priority: 20,
                    stack_pages_override: Some(1),
                    supervisor: None,
                    has_supervisor_ctrl: true,
                },
                &mut backend,
            )
            .unwrap();

        let ep_handle = pt
            .get_mut(client)
            .unwrap()
            .handles
            .insert(HandleEntry::Endpoint {
                target: new_drv,
                rights: crate::proc::handle::RIGHT_CALL,
            })
            .unwrap();

        let mut router = IrqPulseRouter::new();
        let vec = VEC_PCI_BASE + 5; // 0x45
        let pulse_bit = 1u64 << 0;

        // 1. Alter Treiber bindet und empfängt einen IRQ-Pulse (`delivered_count == 1`).
        router.bind(vec, old_drv, pulse_bit, true).unwrap();
        assert!(router.get(vec).unwrap().masked);
        assert_eq!(router.ack(vec, old_drv), Ok(true));
        assert!(!router.get(vec).unwrap().masked);
        assert_eq!(
            recv_message(&mut pt, old_drv, pulse_bit, 0),
            Ok(RecvOutcome::Blocked)
        );
        let (_, n0) = router.deliver_pending_mask(1u32 << 5, &mut pt);
        assert_eq!(n0, 1);
        assert_eq!(router.get(vec).unwrap().delivered_count, 1);

        // 2. Simulierter `drvkill usb`: Unbind maskiert Slot dauerhaft; Rebind mit `new_drv`
        //    überschreibt PID + Zähler sauber und hält `level_triggered` bis `OP_IRQ_ACK` maskiert.
        assert_eq!(router.unbind_all_for_pid(old_drv), 1u32 << 5);
        router.bind(vec, new_drv, pulse_bit, true).unwrap();
        let bound = router.get(vec).unwrap();
        assert!(bound.active);
        assert_eq!(bound.target_pid, new_drv);
        assert_eq!(bound.delivered_count, 0);
        assert!(bound.masked);
        assert_eq!(router.ack(vec, old_drv), Err(Errno::InvalidHandle));
        assert_eq!(router.ack(vec, new_drv), Ok(true));
        assert!(!router.get(vec).unwrap().masked);

        // Edge-getriggerter Vektor (MSI/MSI-X) startet direkt demaskiert.
        let msi_vec = VEC_PCI_BASE + 6;
        router.bind(msi_vec, new_drv, pulse_bit, false).unwrap();
        assert!(!router.get(msi_vec).unwrap().masked);

        // 3. Pulse-Wakeup vs. `OP_USB_POLL_HID` (`WouldDeadlock`-Verhinderung):
        //    Nach Pulse-Zustellung steht `new_drv` in `Ready` -> ein direkter RPC ohne
        //    synchrones Abarbeiten würde in `driver_rpc` `WouldDeadlock` / `BlockedSend` treffen.
        assert_eq!(
            recv_message(&mut pt, new_drv, pulse_bit, 0),
            Ok(RecvOutcome::Blocked)
        );
        let (woken, wn) = router.deliver_pending_mask(1u32 << 5, &mut pt);
        assert_eq!(wn, 1);
        assert_eq!(woken[0].unwrap().0, new_drv);
        assert_eq!(pt.get(new_drv).unwrap().state, ProcessState::Ready);

        // Sobald `new_drv` synchron seinen Pulse verarbeitet hat und wieder in `sys_recv`
        // (`RecvBlocked`) parkt, gelingt der nachfolgende RPC per `DirectHandoff` (0 Deadlock!).
        assert_eq!(
            recv_message(&mut pt, new_drv, pulse_bit, 0),
            Ok(RecvOutcome::Blocked)
        );
        assert_eq!(pt.get(new_drv).unwrap().state, ProcessState::RecvBlocked);
        let outcome = crate::ipc::sync_rpc::call_endpoint(
            &mut pt,
            client,
            ep_handle,
            0x0011,
            0,
            0,
            [0; 5],
            Default::default(),
            1,
            0,
        );
        assert!(matches!(
            outcome,
            Ok(crate::ipc::sync_rpc::CallOutcome::DirectHandoff { server, .. }) if server == new_drv
        ));
    }
}
