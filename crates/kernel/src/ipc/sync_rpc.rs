//! Stufe 1 des Capability-IPC: Synchrones Register-RPC (`sys_call` #2, `sys_recv` #3,
//! `sys_reply` #4) mit `40-B`-GPR-Payload, Einmal-`ReplyCap`, Direct Handoff,
//! transitiver Priority Inheritance (bis Tiefe `4`), Deadlock- und Crash-Schutz.
//!
//! `0` Bytes Kernel-Heap im IPC-Fastpath!

use crate::proc::handle::{Errno, HandleEntry, ProcessId, RIGHT_CALL};
use crate::proc::table::{LeaseDesc, ProcessState, ProcessTable};

/// Maximale Tiefe für transitive Priority Inheritance entlang blockierter Call-Ketten.
pub const MAX_PI_CHAIN_DEPTH: usize = 4;

/// Flag für `sys_recv`: sofort mit `Err(Timeout)` zurückkehren, wenn nichts anliegt.
pub const RECV_FLAG_NONBLOCK: u8 = 1 << 0;

/// Entpackte Parameter des bit-gepackten `RDI`-Registers bei `sys_call`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackedCallArg {
    pub target_handle: u32,
    pub op_code: u16,
    pub lease_count: u8,
    pub flags: u8,
}

impl PackedCallArg {
    #[inline]
    pub const fn unpack(rdi: u64) -> Self {
        Self {
            target_handle: (rdi & 0xFFFF_FFFF) as u32,
            op_code: ((rdi >> 32) & 0xFFFF) as u16,
            lease_count: ((rdi >> 48) & 0xFF) as u8,
            flags: ((rdi >> 56) & 0xFF) as u8,
        }
    }

    #[inline]
    pub const fn pack(self) -> u64 {
        (self.target_handle as u64)
            | ((self.op_code as u64) << 32)
            | ((self.lease_count as u64) << 48)
            | ((self.flags as u64) << 56)
    }
}

/// Ergebnis eines `sys_call` an einen Ring-3-`Endpoint`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallOutcome {
    /// Server wartete in `RecvBlocked`: Direct Handoff inkl. frisch erzeugter Einmal-`ReplyCap`.
    DirectHandoff {
        server: ProcessId,
        reply_handle: u32,
    },
    /// Server ist beschäftigt: Client steht in `SendBlocked`.
    BlockedSend,
}

/// Ergebnis eines `sys_recv`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecvOutcome {
    /// Asynchrones Pulse-Bitmuster aus `pending_pulses & pulse_mask` sofort abgeholt.
    Pulse(u64),
    /// Synchroner Call eines wartenden `SendBlocked`-Clients direkt übernommen.
    Message {
        client: ProcessId,
        reply_handle: u32,
        op_code: u16,
        lease_count: u8,
        flags: u8,
        words: [u64; 5],
    },
    /// Weder Pulse noch wartender Client vorhanden → Server in `RecvBlocked`.
    Blocked,
}

/// Propagiert Priority Inheritance (`boost_prio`) entlang einer blockierten Call-Kette
/// bis zur maximalen Tiefe [`MAX_PI_CHAIN_DEPTH`] (`4`).
pub fn apply_priority_inheritance(
    table: &mut ProcessTable,
    mut target: ProcessId,
    donor: ProcessId,
    boost_prio: u8,
) {
    for _ in 0..MAX_PI_CHAIN_DEPTH {
        let next = {
            let Some(p) = table.get_mut(target) else {
                break;
            };
            if p.effective_priority < boost_prio {
                p.effective_priority = boost_prio;
                p.pi_boost_from = Some(donor);
            }
            if p.state == ProcessState::SendBlocked || p.state == ProcessState::ReplyBlocked {
                p.ipc_wait_target
            } else {
                None
            }
        };
        let Some(nxt) = next else {
            break;
        };
        if nxt == donor {
            break;
        }
        target = nxt;
    }
}

/// Berechnet die `effective_priority` eines Servers nach `sys_reply` neu
/// (fällt auf `base_priority` zurück, sofern kein höherpriorisierter Caller noch blockiert).
pub fn recompute_effective_priority(table: &mut ProcessTable, server: ProcessId) {
    let mut max_prio = match table.get(server) {
        Some(p) => p.base_priority,
        None => return,
    };
    let mut best_donor: Option<ProcessId> = None;

    for idx in 0..crate::proc::table::MAX_PROCESSES {
        if let Some(p) = table.slot_ref(idx) {
            if (p.state == ProcessState::SendBlocked || p.state == ProcessState::ReplyBlocked)
                && p.ipc_wait_target == Some(server)
                && p.effective_priority > max_prio
            {
                max_prio = p.effective_priority;
                best_donor = Some(p.id);
            }
        }
    }

    if let Some(srv) = table.get_mut(server) {
        srv.effective_priority = max_prio;
        srv.pi_boost_from = best_donor;
    }
}

/// Synchroner `sys_call` zwischen zwei Ring-3-Prozessen (`client_pid` → `target_pid`).
#[allow(clippy::too_many_arguments)]
pub fn call_endpoint(
    table: &mut ProcessTable,
    client_pid: ProcessId,
    target_handle: u32,
    op_code: u16,
    lease_count: u8,
    flags: u8,
    words: [u64; 5],
    leases: [LeaseDesc; 4],
    now_ms: u64,
    timeout_ms: u64,
) -> Result<CallOutcome, Errno> {
    if lease_count > 4 {
        return Err(Errno::InvalidArgs);
    }
    let (target_pid, client_prio) = {
        let client = table.get(client_pid).ok_or(Errno::InvalidHandle)?;
        let Some(HandleEntry::Endpoint { target, rights }) = client.handles.get(target_handle)
        else {
            return Err(Errno::InvalidHandle);
        };
        if (*rights & RIGHT_CALL) == 0 {
            return Err(Errno::InvalidHandle);
        }
        (*target, client.effective_priority)
    };

    if target_pid == client_pid {
        return Err(Errno::WouldDeadlock);
    }

    let server_state = {
        let srv = table.get(target_pid).ok_or(Errno::PeerDead)?;
        match srv.state {
            ProcessState::Dead | ProcessState::Faulted | ProcessState::Parked => {
                return Err(Errno::PeerDead);
            }
            st => st,
        }
    };

    // Priority Inheritance auf Ziel-Server (und ggf. Kette dahinter) anwenden.
    apply_priority_inheritance(table, target_pid, client_pid, client_prio);

    if server_state == ProcessState::RecvBlocked {
        // Direct Handoff: Server wartet bereits → Einmal-ReplyCap einsetzen und direkt wecken!
        let token = table.next_reply_token();
        let reply_handle = {
            let srv = table.get_mut(target_pid).ok_or(Errno::PeerDead)?;
            srv.handles
                .insert(HandleEntry::ReplyCap {
                    client: client_pid,
                    token,
                })
                .ok_or(Errno::OutOfMemory)?
        };

        if let Some(client) = table.get_mut(client_pid) {
            client.state = ProcessState::ReplyBlocked;
            client.ipc_wait_target = Some(target_pid);
            client.ipc_reply_token = token;
            client.ipc_deadline_ms = if timeout_ms > 0 {
                now_ms.saturating_add(timeout_ms)
            } else {
                0
            };
            client.active_leases = leases;
            client.active_lease_count = lease_count;
            client.ipc_msg_op = op_code;
            client.ipc_msg_lease_count = lease_count;
            client.ipc_msg_flags = flags;
            client.ipc_msg_words = words;
        }

        if let Some(srv) = table.get_mut(target_pid) {
            srv.state = ProcessState::Ready;
            srv.ipc_deadline_ms = 0;
            srv.ipc_msg_sender = Some(client_pid);
            srv.saved_frame.rax = 0;
            srv.saved_frame.rdi = PackedCallArg {
                target_handle: reply_handle,
                op_code,
                lease_count,
                flags,
            }
            .pack();
            srv.saved_frame.rsi = words[0];
            srv.saved_frame.rdx = words[1];
            srv.saved_frame.r10 = words[2];
            srv.saved_frame.r8 = words[3];
            srv.saved_frame.r9 = words[4];
        }

        Ok(CallOutcome::DirectHandoff {
            server: target_pid,
            reply_handle,
        })
    } else {
        // Server beschäftigt → Client wartet in `SendBlocked`.
        if let Some(client) = table.get_mut(client_pid) {
            client.state = ProcessState::SendBlocked;
            client.ipc_wait_target = Some(target_pid);
            client.ipc_reply_token = 0;
            client.ipc_deadline_ms = if timeout_ms > 0 {
                now_ms.saturating_add(timeout_ms)
            } else {
                0
            };
            client.active_leases = leases;
            client.active_lease_count = lease_count;
            client.ipc_msg_op = op_code;
            client.ipc_msg_lease_count = lease_count;
            client.ipc_msg_flags = flags;
            client.ipc_msg_words = words;
        }
        Ok(CallOutcome::BlockedSend)
    }
}

/// Synchrones `sys_recv(pulse_mask, flags)` (Nr. `3`).
pub fn recv_message(
    table: &mut ProcessTable,
    server_pid: ProcessId,
    pulse_mask: u64,
    flags: u8,
) -> Result<RecvOutcome, Errno> {
    // 1. Anstehende Pulses haben O(1)-Vorrang.
    {
        let srv = table.get_mut(server_pid).ok_or(Errno::InvalidHandle)?;
        let matched = srv.pending_pulses & pulse_mask;
        if matched != 0 {
            srv.pending_pulses &= !matched;
            return Ok(RecvOutcome::Pulse(matched));
        }
    }

    // 2. Höchstpriorisierten `SendBlocked`-Client für diesen Server suchen.
    let mut best_client: Option<(ProcessId, u8)> = None;
    for idx in 0..crate::proc::table::MAX_PROCESSES {
        if let Some(p) = table.slot_ref(idx) {
            if p.state == ProcessState::SendBlocked && p.ipc_wait_target == Some(server_pid) {
                let replace = match best_client {
                    None => true,
                    Some((_, prio)) => p.effective_priority > prio,
                };
                if replace {
                    best_client = Some((p.id, p.effective_priority));
                }
            }
        }
    }

    if let Some((client_pid, client_prio)) = best_client {
        let token = table.next_reply_token();
        let reply_handle = {
            let srv = table.get_mut(server_pid).ok_or(Errno::InvalidHandle)?;
            srv.handles
                .insert(HandleEntry::ReplyCap {
                    client: client_pid,
                    token,
                })
                .ok_or(Errno::OutOfMemory)?
        };
        let (op_code, lease_count, msg_flags, words) = {
            let client = table.get_mut(client_pid).ok_or(Errno::PeerDead)?;
            client.state = ProcessState::ReplyBlocked;
            client.ipc_reply_token = token;
            (
                client.ipc_msg_op,
                client.ipc_msg_lease_count,
                client.ipc_msg_flags,
                client.ipc_msg_words,
            )
        };
        apply_priority_inheritance(table, server_pid, client_pid, client_prio);
        return Ok(RecvOutcome::Message {
            client: client_pid,
            reply_handle,
            op_code,
            lease_count,
            flags: msg_flags,
            words,
        });
    }

    if (flags & RECV_FLAG_NONBLOCK) != 0 {
        return Err(Errno::Timeout);
    }

    if let Some(srv) = table.get_mut(server_pid) {
        srv.state = ProcessState::RecvBlocked;
        srv.ipc_pulse_mask = pulse_mask;
    }
    Ok(RecvOutcome::Blocked)
}

/// Synchrones `sys_reply(reply_cap, status, w0..w4)` (Nr. `4`).
///
/// Konsumiert `reply_cap` sofort atomar (Einmal-Capability!), liefert bis zu `40 B`
/// Antwort in die Register des Clients, hebt Leases auf und baut Priority Inheritance ab.
pub fn reply_message(
    table: &mut ProcessTable,
    server_pid: ProcessId,
    reply_handle: u32,
    status: i64,
    words: [u64; 5],
) -> Result<ProcessId, Errno> {
    let entry = {
        let srv = table.get_mut(server_pid).ok_or(Errno::InvalidHandle)?;
        srv.handles.take(reply_handle).ok_or(Errno::InvalidHandle)?
    };

    let HandleEntry::ReplyCap { client, token } = entry else {
        return Err(Errno::InvalidHandle);
    };

    let client_ok = {
        let Some(cl) = table.get_mut(client) else {
            recompute_effective_priority(table, server_pid);
            return Err(Errno::PeerDead);
        };
        if cl.state != ProcessState::ReplyBlocked || cl.ipc_reply_token != token {
            recompute_effective_priority(table, server_pid);
            return Err(Errno::PeerDead);
        }
        cl.ipc_reply_token = 0;
        cl.ipc_wait_target = None;
        cl.ipc_deadline_ms = 0;
        cl.active_lease_count = 0;
        cl.ipc_status = status;
        cl.state = ProcessState::Ready;
        cl.saved_frame.rax = status as u64;
        cl.saved_frame.rsi = words[0];
        cl.saved_frame.rdx = words[1];
        cl.saved_frame.r10 = words[2];
        cl.saved_frame.r8 = words[3];
        cl.saved_frame.r9 = words[4];
        true
    };

    recompute_effective_priority(table, server_pid);
    if client_ok {
        Ok(client)
    } else {
        Err(Errno::PeerDead)
    }
}

/// Weckt alle Prozesse mit abgelaufenem `ipc_deadline_ms` (`1000-Hz`-Timer) mit `Err(Timeout)`.
pub fn sweep_ipc_timeouts(table: &mut ProcessTable, now_ms: u64) -> usize {
    let mut woken = 0usize;
    let mut targets_to_recompute = [ProcessId::INVALID; crate::proc::table::MAX_PROCESSES];
    let mut recomp_count = 0usize;

    for idx in 0..crate::proc::table::MAX_PROCESSES {
        let expired_target = {
            let Some(p) = table.slot_ref(idx) else {
                continue;
            };
            if (p.state == ProcessState::SendBlocked || p.state == ProcessState::ReplyBlocked)
                && p.ipc_deadline_ms != 0
                && now_ms >= p.ipc_deadline_ms
            {
                Some((p.id, p.ipc_wait_target))
            } else {
                None
            }
        };
        if let Some((pid, wait_target)) = expired_target {
            if let Some(p) = table.get_mut(pid) {
                p.state = ProcessState::Ready;
                p.ipc_wait_target = None;
                p.ipc_reply_token = 0;
                p.ipc_deadline_ms = 0;
                p.active_lease_count = 0;
                p.ipc_status = Errno::Timeout as i64;
                p.saved_frame.rax = Errno::Timeout.as_u64();
                woken += 1;
            }
            if let Some(t) = wait_target {
                targets_to_recompute[recomp_count] = t;
                recomp_count += 1;
            }
        }
    }

    for &t in &targets_to_recompute[..recomp_count] {
        recompute_effective_priority(table, t);
    }
    woken
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::exceptions::UserFaultInfo;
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
    struct Page4K([u8; 4096]);

    struct MockBackend {
        base_phys: u64,
        arena: Box<[Page4K]>,
        used: Vec<bool>,
    }
    impl MockBackend {
        fn new(pages: usize) -> Self {
            Self {
                base_phys: 0x0000_0001_1000_0000,
                arena: alloc::vec![Page4K([0; 4096]); pages].into_boxed_slice(),
                used: alloc::vec![false; pages],
            }
        }
    }
    impl FrameBackend for MockBackend {
        fn alloc_zeroed_frame(&mut self) -> Option<u64> {
            let idx = self.used.iter().position(|&u| !u)?;
            self.used[idx] = true;
            self.arena[idx].0.fill(0);
            Some(self.base_phys + (idx * 4096) as u64)
        }
        fn free_frame(&mut self, phys: u64) {
            if phys >= self.base_phys {
                let idx = ((phys - self.base_phys) as usize) / 4096;
                if idx < self.used.len() {
                    self.used[idx] = false;
                }
            }
        }
        fn phys_to_virt(&self, phys: u64) -> usize {
            (self.arena.as_ptr() as usize) + (phys - self.base_phys) as usize
        }
    }

    fn make_elf() -> ([u8; 32], Vec<u8>) {
        let seed = [0x11u8; 32];
        let text = [0x90u8, 0xC3];
        let data = [0x01u8, 0x02];
        let mut nm = [0u8; 16];
        nm[..3].copy_from_slice(b"srv");
        let app0 = AppletEntry {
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
        msg.extend_from_slice(&app0.to_le_bytes());
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&2u64.to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_X).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&text);
        msg.extend_from_slice(&0x0040_2000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&2u64.to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_W).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&data);
        let (pk, sig) = sign_for_test_bytes(&seed, &msg);

        let mut buf = alloc::vec![0u8; 0x3000];
        buf[0x1000..0x1002].copy_from_slice(&text);
        buf[0x2000..0x2002].copy_from_slice(&data);
        let note_off = buf.len() as u64;
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&32u32.to_le_bytes());
        buf.extend_from_slice(&NOTE_TYPE_APPLETS1.to_le_bytes());
        buf.extend_from_slice(&FERRUM_NOTE_NAME);
        buf.extend_from_slice(&app0.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&72u32.to_le_bytes());
        buf.extend_from_slice(&NOTE_TYPE_SIG1.to_le_bytes());
        buf.extend_from_slice(&FERRUM_NOTE_NAME);
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&sig);
        let note_len = (buf.len() as u64) - note_off;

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
        buf[56..58].copy_from_slice(&3u16.to_le_bytes());
        let write_ph = |dst: &mut [u8],
                        idx: usize,
                        pt: u32,
                        flags: u32,
                        off: u64,
                        va: u64,
                        fsz: u64,
                        msz: u64,
                        al: u64| {
            let b = 64 + idx * 56;
            dst[b..b + 4].copy_from_slice(&pt.to_le_bytes());
            dst[b + 4..b + 8].copy_from_slice(&flags.to_le_bytes());
            dst[b + 8..b + 16].copy_from_slice(&off.to_le_bytes());
            dst[b + 16..b + 24].copy_from_slice(&va.to_le_bytes());
            dst[b + 24..b + 32].copy_from_slice(&va.to_le_bytes());
            dst[b + 32..b + 40].copy_from_slice(&fsz.to_le_bytes());
            dst[b + 40..b + 48].copy_from_slice(&msz.to_le_bytes());
            dst[b + 48..b + 56].copy_from_slice(&al.to_le_bytes());
        };
        write_ph(
            &mut buf,
            0,
            1,
            PF_R | PF_X,
            0x1000,
            0x0040_1000,
            2,
            4096,
            4096,
        );
        write_ph(
            &mut buf,
            1,
            1,
            PF_R | PF_W,
            0x2000,
            0x0040_2000,
            2,
            4096,
            4096,
        );
        write_ph(&mut buf, 2, 4, PF_R, note_off, 0, note_len, 0, 4);
        (pk, buf)
    }

    #[test]
    fn direct_handoff_one_shot_reply_cap_priority_inheritance_and_peer_dead() {
        let (pk, elf) = make_elf();
        let mut backend = MockBackend::new(128);
        let mut cache = VerifiedElfCache::new();
        let elf_id = cache.verify_and_insert(&elf, &pk, 1, &mut backend).unwrap();
        let elf_obj = cache.get(elf_id).unwrap();
        let mut table = ProcessTable::new();

        // Niedrigpriorisierter Server (Prio 2) + hochpriorisierter Client (Prio 10).
        let server = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 2,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();
        let client = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 10,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();

        let h_srv = table
            .get_mut(client)
            .unwrap()
            .handles
            .insert(HandleEntry::Endpoint {
                target: server,
                rights: RIGHT_CALL,
            })
            .unwrap();
        let h_self = table
            .get_mut(client)
            .unwrap()
            .handles
            .insert(HandleEntry::Endpoint {
                target: client,
                rights: RIGHT_CALL,
            })
            .unwrap();

        // 1. Selbst-Call -> WouldDeadlock!
        assert_eq!(
            call_endpoint(
                &mut table,
                client,
                h_self,
                1,
                0,
                0,
                [0; 5],
                [LeaseDesc::default(); 4],
                100,
                0,
            ),
            Err(Errno::WouldDeadlock)
        );

        // 2. Server geht in `RecvBlocked`, Client sendet 40-B-Payload -> Direct Handoff + PI!
        assert_eq!(
            recv_message(&mut table, server, 0, 0).unwrap(),
            RecvOutcome::Blocked
        );
        let req_words = [0x1111, 0x2222, 0x3333, 0x4444, 0x5555];
        let outcome = call_endpoint(
            &mut table,
            client,
            h_srv,
            0x42,
            0,
            0,
            req_words,
            [LeaseDesc::default(); 4],
            100,
            0,
        )
        .unwrap();
        let reply_handle = match outcome {
            CallOutcome::DirectHandoff {
                server: s,
                reply_handle,
            } => {
                assert_eq!(s, server);
                reply_handle
            }
            _ => panic!("erwartet DirectHandoff"),
        };

        // Server hat alle 40 Bytes im Register-Frame und geerbte Priorität 10!
        let srv_ref = table.get(server).unwrap();
        assert_eq!(srv_ref.effective_priority, 10);
        assert_eq!(srv_ref.saved_frame.rsi, 0x1111);
        assert_eq!(srv_ref.saved_frame.r9, 0x5555);
        assert_eq!(table.get(client).unwrap().state, ProcessState::ReplyBlocked);

        // 3. `sys_reply` liefert 40 Bytes zurück, konsumiert ReplyCap und baut PI ab!
        let rep_words = [0xAAAA, 0xBBBB, 0xCCCC, 0xDDDD, 0xEEEE];
        assert_eq!(
            reply_message(&mut table, server, reply_handle, 0, rep_words).unwrap(),
            client
        );
        assert_eq!(table.get(server).unwrap().effective_priority, 2);
        let cl_ref = table.get(client).unwrap();
        assert_eq!(cl_ref.state, ProcessState::Ready);
        assert_eq!(cl_ref.saved_frame.rsi, 0xAAAA);
        assert_eq!(cl_ref.saved_frame.r9, 0xEEEE);

        // 4. Doppelt benutzter Einmal-ReplyCap -> InvalidHandle!
        assert_eq!(
            reply_message(&mut table, server, reply_handle, 0, rep_words),
            Err(Errno::InvalidHandle)
        );

        // 5. Server-Crash während Client `SendBlocked`/`ReplyBlocked` -> sofortiges `PeerDead`!
        let _ = call_endpoint(
            &mut table,
            client,
            h_srv,
            0x99,
            0,
            0,
            [1; 5],
            [LeaseDesc::default(); 4],
            200,
            0,
        )
        .unwrap();
        assert_eq!(table.get(client).unwrap().state, ProcessState::SendBlocked);
        table.mark_faulted(server, UserFaultInfo::default(), &mut backend);
        let cl_after = table.get(client).unwrap();
        assert_eq!(cl_after.state, ProcessState::Ready);
        assert_eq!(cl_after.ipc_status, Errno::PeerDead as i64);
        assert_eq!(cl_after.saved_frame.rax, Errno::PeerDead.as_u64());
    }
}
