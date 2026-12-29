//! Stufe 3a des Capability-IPC: Nicht-blockierende 64-Bit-Pulses (`sys_pulse` #5).
//!
//! `O(1)` koaleszierendes Bit-ODER auf `target.pending_pulses` inkl. sofortigem Aufwecken
//! aus `RecvBlocked`, sobald `(pending_pulses & ipc_pulse_mask) != 0`.

use crate::proc::handle::{Errno, HandleEntry, ProcessId, RIGHT_PULSE};
use crate::proc::table::{ProcessState, ProcessTable};

/// Ergebnis eines erfolgreichen [`send_pulse_with_wakeup`]-Aufrufs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PulseWakeup {
    /// Aufgeweckter Prozess, falls dieser aus `RecvBlocked` -> `Ready` überging.
    pub woken: Option<(ProcessId, u8, u8)>,
}

/// Sendet ein nicht-blockierendes 64-Bit-Pulse-Bitmuster über ein `Endpoint`-Handle
/// und liefert ggf. `(woken_pid, effective_priority, last_cpu)` für das `PerCpuRunQueue`-Wakeup.
pub fn send_pulse_with_wakeup(
    table: &mut ProcessTable,
    caller_pid: ProcessId,
    target_handle: u32,
    bits: u64,
) -> Result<PulseWakeup, Errno> {
    if bits == 0 {
        return Err(Errno::InvalidArgs);
    }
    let target_pid = {
        let caller = table.get(caller_pid).ok_or(Errno::InvalidHandle)?;
        let Some(HandleEntry::Endpoint { target, rights }) = caller.handles.get(target_handle)
        else {
            return Err(Errno::InvalidHandle);
        };
        if (*rights & RIGHT_PULSE) == 0 {
            return Err(Errno::InvalidHandle);
        }
        *target
    };

    let target = table.get_mut(target_pid).ok_or(Errno::PeerDead)?;
    if matches!(
        target.state,
        ProcessState::Dead | ProcessState::Faulted | ProcessState::Parked
    ) {
        return Err(Errno::PeerDead);
    }

    target.pending_pulses |= bits;
    let mut woken = None;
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
        woken = Some((target_pid, target.effective_priority, target.last_cpu));
    }
    Ok(PulseWakeup { woken })
}

/// Sendet ein nicht-blockierendes 64-Bit-Pulse-Bitmuster über ein `Endpoint`-Handle.
#[allow(dead_code)]
pub fn send_pulse(
    table: &mut ProcessTable,
    caller_pid: ProcessId,
    target_handle: u32,
    bits: u64,
) -> Result<(), Errno> {
    send_pulse_with_wakeup(table, caller_pid, target_handle, bits).map(|_| ())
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
                base: 0x0000_0001_2000_0000,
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
        let seed = [0x22u8; 32];
        let text = [0xC3u8];
        let mut nm = [0u8; 16];
        nm[..1].copy_from_slice(b"p");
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
        msg.extend_from_slice(&1u16.to_le_bytes());
        msg.extend_from_slice(&1u32.to_le_bytes());
        msg.extend_from_slice(&1u32.to_le_bytes());
        msg.extend_from_slice(&app.to_le_bytes());
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&1u64.to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_X).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&text);
        let (pk, sig) = sign_for_test_bytes(&seed, &msg);
        let mut buf = alloc::vec![0u8; 0x2000];
        buf[0x1000] = 0xC3;
        let no = buf.len() as u64;
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&32u32.to_le_bytes());
        buf.extend_from_slice(&NOTE_TYPE_APPLETS1.to_le_bytes());
        buf.extend_from_slice(&FERRUM_NOTE_NAME);
        buf.extend_from_slice(&app.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&72u32.to_le_bytes());
        buf.extend_from_slice(&NOTE_TYPE_SIG1.to_le_bytes());
        buf.extend_from_slice(&FERRUM_NOTE_NAME);
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&sig);
        let nl = (buf.len() as u64) - no;
        buf[0..4].copy_from_slice(b"\x7FELF");
        buf[4] = 2;
        buf[5] = 1;
        buf[6] = 1;
        buf[16..18].copy_from_slice(&2u16.to_le_bytes());
        buf[18..20].copy_from_slice(&62u16.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&0x0040_1000u64.to_le_bytes());
        buf[32..40].copy_from_slice(&64u64.to_le_bytes());
        buf[52..54].copy_from_slice(&64u16.to_le_bytes());
        buf[54..56].copy_from_slice(&56u16.to_le_bytes());
        buf[56..58].copy_from_slice(&2u16.to_le_bytes());
        let w = |d: &mut [u8],
                 i: usize,
                 pt: u32,
                 fl: u32,
                 off: u64,
                 va: u64,
                 fsz: u64,
                 msz: u64,
                 al: u64| {
            let b = 64 + i * 56;
            d[b..b + 4].copy_from_slice(&pt.to_le_bytes());
            d[b + 4..b + 8].copy_from_slice(&fl.to_le_bytes());
            d[b + 8..b + 16].copy_from_slice(&off.to_le_bytes());
            d[b + 16..b + 24].copy_from_slice(&va.to_le_bytes());
            d[b + 24..b + 32].copy_from_slice(&va.to_le_bytes());
            d[b + 32..b + 40].copy_from_slice(&fsz.to_le_bytes());
            d[b + 40..b + 48].copy_from_slice(&msz.to_le_bytes());
            d[b + 48..b + 56].copy_from_slice(&al.to_le_bytes());
        };
        w(
            &mut buf,
            0,
            1,
            PF_R | PF_X,
            0x1000,
            0x0040_1000,
            1,
            4096,
            4096,
        );
        w(&mut buf, 1, 4, PF_R, no, 0, nl, 0, 4);
        let _ = PF_W;
        (pk, buf)
    }

    #[test]
    fn coalesces_64bit_pulses_and_wakes_matching_recv_mask() {
        let (pk, elf) = tiny_elf();
        let mut backend = MockB::new(64);
        let mut cache = VerifiedElfCache::new();
        let eid = cache.verify_and_insert(&elf, &pk, 1, &mut backend).unwrap();
        let eobj = cache.get(eid).unwrap();
        let mut tbl = ProcessTable::new();

        let p_recv = tbl
            .spawn(
                SpawnRequest {
                    elf: eobj.clone(),
                    applet_idx: 0,
                    base_priority: 3,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();
        let p_send = tbl
            .spawn(
                SpawnRequest {
                    elf: eobj,
                    applet_idx: 0,
                    base_priority: 3,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();

        let h = tbl
            .get_mut(p_send)
            .unwrap()
            .handles
            .insert(HandleEntry::Endpoint {
                target: p_recv,
                rights: RIGHT_PULSE,
            })
            .unwrap();

        // 1. Empfänger wartet selektiv auf Maske `0x04`.
        assert_eq!(
            recv_message(&mut tbl, p_recv, 0x04, 0).unwrap(),
            RecvOutcome::Blocked
        );

        // Nicht-passende Bits `0x01` und `0x02` koaleszieren, wecken aber noch NICHT auf!
        send_pulse(&mut tbl, p_send, h, 0x01).unwrap();
        send_pulse(&mut tbl, p_send, h, 0x02).unwrap();
        assert_eq!(tbl.get(p_recv).unwrap().state, ProcessState::RecvBlocked);
        assert_eq!(tbl.get(p_recv).unwrap().pending_pulses, 0x03);

        // Passendes Bit `0x04` weckt sofort auf und übernimmt nur `0x04`, Rest `0x03` bleibt!
        send_pulse(&mut tbl, p_send, h, 0x04).unwrap();
        let r = tbl.get(p_recv).unwrap();
        assert_eq!(r.state, ProcessState::Ready);
        assert_eq!(r.saved_frame.rdi, 0x04);
        assert_eq!(r.pending_pulses, 0x03);

        // Nächstes `sys_recv(0xFF)` liefert die koaleszierten `0x03` sofort ohne Blockieren.
        assert_eq!(
            recv_message(&mut tbl, p_recv, 0xFF, 0).unwrap(),
            RecvOutcome::Pulse(0x03)
        );
        assert_eq!(tbl.get(p_recv).unwrap().pending_pulses, 0);
    }
}
