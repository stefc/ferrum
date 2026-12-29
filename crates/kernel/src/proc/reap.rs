//! Anti-Zombie-Reaping (`sys_exit`, `mark_faulted`, `OP_PROC_INSPECT`/`OP_PROC_KILL`),
//! Lazy-TLB-Shootdown-Hook sowie `ParkedPool`-OOM-Shrinking und `1-Hz`-Housekeeping.

use crate::arch::exceptions::UserFaultInfo;
use crate::proc::elf_cache::{free_rw_mappings, FrameBackend, KernelFrameBackend};
use crate::proc::handle::{Errno, ProcessId};
use crate::proc::spawn::{free_kernel_syscall_stack, teardown_user_address_space, unmap_user_4k};
use crate::proc::table::{
    ProcessState, ProcessTable, OP_PROC_INSPECT, OP_PROC_KILL, PULSE_CHILD_EXIT, PULSE_CHILD_FAULT,
};

impl ProcessTable {
    /// Weckt alle Prozesse, die synchron auf `dead_pid` warten (`SendBlocked` / `ReplyBlocked`),
    /// mit `Err(PeerDead)`.
    pub fn wake_peers_on_death(&mut self, dead_pid: ProcessId) {
        for slot in self.slots.iter_mut().flatten() {
            if (slot.state == ProcessState::SendBlocked || slot.state == ProcessState::ReplyBlocked)
                && slot.ipc_wait_target == Some(dead_pid)
            {
                slot.state = ProcessState::Ready;
                slot.ipc_wait_target = None;
                slot.ipc_deadline_ms = 0;
                slot.active_lease_count = 0;
                slot.ipc_status = Errno::PeerDead as i64;
                slot.saved_frame.rax = Errno::PeerDead.as_u64();
            }
        }
    }

    /// Liefert ein asynchrones Pulse-Bitmuster an `target_pid` (weckt `RecvBlocked` bei Masken-Treffer).
    pub fn deliver_pulse_internal(&mut self, target_pid: ProcessId, bits: u64) -> bool {
        let Some(target) = self.get_mut(target_pid) else {
            return false;
        };
        target.pending_pulses |= bits;
        if target.state == ProcessState::RecvBlocked
            && (target.pending_pulses & target.ipc_pulse_mask) != 0
        {
            let matched = target.pending_pulses & target.ipc_pulse_mask;
            target.pending_pulses &= !matched;
            target.state = ProcessState::Ready;
            target.ipc_deadline_ms = 0;
            target.saved_frame.rax = 0;
            target.saved_frame.rdi = matched;
            target.ipc_status = 0;
        }
        true
    }

    /// Beendet einen Prozess über `sys_exit(code)`:
    /// - `code == 0` (ohne Fault): Sicherheits-Scrubbing + Übergang in den `Parked`-Pool.
    /// - `code != 0`: parkt **niemals**; räumt ohne Supervisor sofort nach `Dead` ab.
    pub fn exit_process<B: FrameBackend>(
        &mut self,
        pid: ProcessId,
        code: i64,
        now_ms: u64,
        backend: &mut B,
    ) {
        let Some(slot_idx) = self.get(pid).map(|p| p.id.slot as usize) else {
            return;
        };
        self.total_exits = self.total_exits.saturating_add(1);

        let (supervisor, has_sup_ctrl, image_id, applet_idx, stack_pages, pml4_phys, pcid) = {
            let p = self.slots[slot_idx].as_mut().unwrap();
            p.exit_code = code;
            p.active_lease_count = 0;
            p.ipc_wait_target = None;
            p.in_runqueue = false;
            (
                p.supervisor,
                p.has_supervisor_ctrl,
                p.image_arc.as_ref().map(|e| e.id).unwrap_or_default(),
                p.applet_idx,
                p.stack_pages,
                p.pml4_phys,
                p.pcid,
            )
        };

        self.wake_peers_on_death(pid);
        crate::ipc::irq_ctrl::mask_and_unbind_all_for_pid(pid);
        let _ = crate::ipc::dma_mem::teardown_all_for_pid(pid);
        if let Some(sup) = supervisor {
            self.deliver_pulse_internal(sup, PULSE_CHILD_EXIT);
        }

        self.unmap_all_dynamic(slot_idx, backend);
        self.free_all_heap_frames(slot_idx, backend);

        if code == 0 && image_id.is_valid() {
            let new_gen = self.bump_generation(slot_idx);
            if let Some(p) = self.slots[slot_idx].as_mut() {
                p.handles.clear_all();
                p.pending_pulses = 0;
                p.id = ProcessId::new(slot_idx as u16, new_gen);
                p.state = ProcessState::Parked;
                p.parked_deadline_ms =
                    now_ms.saturating_add(crate::proc::parked::PARKED_IDLE_TTL_MS);
            }
            if pcid != 0 {
                crate::arch::cpu_caps::tlb_flush_pcid(pcid);
            } else if pml4_phys != 0 {
                crate::arch::cpu_caps::tlb_flush_pcid(0);
            }
            if let Some(evicted_slot) =
                self.parked
                    .push(slot_idx as u16, image_id, applet_idx, stack_pages, now_ms)
            {
                self.teardown_slot(evicted_slot as usize, backend);
            }
        } else if !has_sup_ctrl {
            self.teardown_slot(slot_idx, backend);
        } else if let Some(p) = self.slots[slot_idx].as_mut() {
            p.handles.clear_all();
            p.state = ProcessState::Faulted;
        }
    }

    /// Markiert einen Prozess nach einer Ring-3-CPU-Exception (`CS & 3 == 3`) als `Faulted`.
    pub fn mark_faulted<B: FrameBackend>(
        &mut self,
        pid: ProcessId,
        info: UserFaultInfo,
        backend: &mut B,
    ) {
        let Some(slot_idx) = self.get(pid).map(|p| p.id.slot as usize) else {
            return;
        };
        self.total_faults = self.total_faults.saturating_add(1);

        let (supervisor, has_sup_ctrl) = {
            let p = self.slots[slot_idx].as_mut().unwrap();
            p.state = ProcessState::Faulted;
            p.fault_info = Some(info);
            p.active_lease_count = 0;
            p.ipc_wait_target = None;
            p.in_runqueue = false;
            (p.supervisor, p.has_supervisor_ctrl)
        };

        self.wake_peers_on_death(pid);
        crate::ipc::irq_ctrl::mask_and_unbind_all_for_pid(pid);
        let _ = crate::ipc::dma_mem::teardown_all_for_pid(pid);
        if let Some(sup) = supervisor {
            self.deliver_pulse_internal(sup, PULSE_CHILD_FAULT);
        }
        if !has_sup_ctrl {
            self.teardown_slot(slot_idx, backend);
        }
    }

    /// Behandelt `sys_call` auf ein `ProcessControl(target)`-Handle (`OP_PROC_INSPECT`/`OP_PROC_KILL`).
    pub fn handle_process_control<B: FrameBackend>(
        &mut self,
        target: ProcessId,
        op_code: u16,
        backend: &mut B,
    ) -> Result<[u64; 5], Errno> {
        let Some(slot_idx) = self.get(target).map(|p| p.id.slot as usize) else {
            return Err(Errno::PeerDead);
        };
        match op_code {
            OP_PROC_INSPECT => {
                let p = self.slots[slot_idx].as_ref().ok_or(Errno::PeerDead)?;
                let (vec_err, cr2, rip) = if let Some(fi) = p.fault_info {
                    (
                        ((fi.vector as u64) << 56) | (fi.error_code & 0x00FF_FFFF_FFFF_FFFF),
                        fi.cr2,
                        fi.rip,
                    )
                } else {
                    (0, 0, p.saved_frame.rcx)
                };
                Ok([p.state as u64, p.exit_code as u64, vec_err, cr2, rip])
            }
            OP_PROC_KILL => {
                self.wake_peers_on_death(target);
                self.parked.remove_slot(slot_idx as u16);
                self.teardown_slot(slot_idx, backend);
                Ok([ProcessState::Dead as u64, 0, 0, 0, 0])
            }
            _ => Err(Errno::InvalidArgs),
        }
    }

    /// Entmappt alle dynamischen `sys_mem_map`-Bereiche eines Prozess-Slots.
    pub fn unmap_all_dynamic<B: FrameBackend>(&mut self, slot_idx: usize, backend: &B) {
        let max_pa = crate::mm::paging::detect_max_phys_bits();
        let Some(p) = self.slots.get_mut(slot_idx).and_then(|s| s.as_mut()) else {
            return;
        };
        let pml4 = p.pml4_phys;
        if pml4 != 0 {
            for dm in p.dyn_mappings.drain(..) {
                for pg in 0..dm.page_count {
                    let va = dm.vaddr + (pg as u64) * 4096;
                    let _ = unmap_user_4k(pml4, va, max_pa, backend);
                }
            }
        } else {
            p.dyn_mappings.clear();
        }
    }

    /// Entmappt und gibt sämtliche anonymen Ring-3-Heap-Seiten (`HeapPool`) eines Slots frei.
    pub fn free_all_heap_frames<B: FrameBackend>(&mut self, slot_idx: usize, backend: &mut B) {
        let max_pa = crate::mm::paging::detect_max_phys_bits();
        let Some(p) = self.slots.get_mut(slot_idx).and_then(|s| s.as_mut()) else {
            return;
        };
        let pml4 = p.pml4_phys;
        for (va, phys) in p.heap_frames.drain(..) {
            if pml4 != 0 {
                let _ = unmap_user_4k(pml4, va, max_pa, backend);
            }
            backend.free_frame(phys);
        }
        p.heap_next_vaddr = crate::proc::table::USER_HEAP_START;
    }

    /// Reißt einen Prozess-Slot vollständig nach `Dead` ab und gibt alle Buddy-Frames,
    /// Seitentabellen, PCID und den RO-Sharing-Refcount sauber frei.
    ///
    /// Ruft vor der Freigabe der User-`PML4` den Lazy-TLB-Shootdown-Check des Schedulers auf,
    /// damit kein Kern (lokal oder remote) mit hängendem `lazy_tlb_pid == Some(pid)` weiterläuft!
    pub fn teardown_slot<B: FrameBackend>(&mut self, slot_idx: usize, backend: &mut B) {
        let Some(mut proc_box) = self.slots.get_mut(slot_idx).and_then(|s| s.take()) else {
            return;
        };
        let dead_pid = proc_box.id;
        let max_pa = crate::mm::paging::detect_max_phys_bits();
        crate::ipc::irq_ctrl::mask_and_unbind_all_for_pid(dead_pid);
        let _ = crate::ipc::dma_mem::teardown_all_for_pid(dead_pid);
        proc_box.handles.clear_all();
        proc_box.state = ProcessState::Dead;
        proc_box.in_runqueue = false;

        // Lazy-CR3-Schutz: vor dem Freigeben der Seitentabellen betroffene Kerne auf KERNEL_PML4 schalten!
        crate::proc::sched::on_process_mm_teardown(dead_pid, proc_box.pml4_phys);

        if proc_box.pml4_phys != 0 {
            teardown_user_address_space(proc_box.pml4_phys, max_pa, backend);
            proc_box.pml4_phys = 0;
        }
        if proc_box.pcid != 0 {
            self.free_pcid(proc_box.pcid);
            proc_box.pcid = 0;
        }
        free_rw_mappings(&mut proc_box.rw_mappings, backend);
        for (_va, phys) in proc_box.heap_frames.drain(..) {
            backend.free_frame(phys);
        }
        for f in proc_box.user_stack_frames.drain(..) {
            backend.free_frame(f);
        }
        if proc_box.fpu_state_phys != 0 {
            backend.free_frame(proc_box.fpu_state_phys);
            proc_box.fpu_state_phys = 0;
        }
        free_kernel_syscall_stack(
            proc_box.kernel_stack_block_phys,
            proc_box.kernel_stack_guard_phys,
            backend,
        );
        if let Some(img) = proc_box.image_arc.take() {
            img.release_ref();
        }
        let _ = self.bump_generation(slot_idx);
    }

    /// Synchroner `O(1)`-OOM-Shrinker: reißt die älteste `Parked`-Hülle sofort nach `Dead` ab.
    pub fn shrink_parked_oom<B: FrameBackend>(&mut self, backend: &mut B) -> bool {
        if let Some(slot) = self.parked.evict_oldest_oom() {
            self.teardown_slot(slot as usize, backend);
            true
        } else {
            false
        }
    }

    /// Räumt abgelaufene `Parked`-Hüllen (`now_ms >= deadline_ms`) im `1-Hz`-Housekeeper ab.
    pub fn sweep_expired_parked<B: FrameBackend>(&mut self, now_ms: u64, backend: &mut B) -> usize {
        let (expired, cnt) = self.parked.drain_expired(now_ms);
        for &slot in &expired[..cnt] {
            self.teardown_slot(slot as usize, backend);
        }
        cnt
    }

    /// Komfort-Wrapper für den Kernel-`1-Hz`-Housekeeper (`KernelFrameBackend`).
    pub fn sweep_expired_parked_kernel(&mut self, now_ms: u64) -> usize {
        let mut backend = KernelFrameBackend;
        self.sweep_expired_parked(now_ms, &mut backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::alloc::Layout;
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    use crate::arch::syscall::DEFAULT_USER_RFLAGS;
    use crate::proc::elf_cache::VerifiedElfCache;
    use crate::proc::table::{Process, SpawnRequest, USER_STACK_TOP};
    use ferrum_common::ed25519::sign_for_test_bytes;
    use ferrum_common::uelf::{
        AppletEntry, ELF_SIG_DOMAIN, FERRUM_NOTE_NAME, NOTE_TYPE_APPLETS1, NOTE_TYPE_SIG1, PF_R,
        PF_W, PF_X,
    };

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct MockPage([u8; 4096]);

    struct MockBackend {
        base_phys: u64,
        arena: Box<[MockPage]>,
        used: Vec<bool>,
    }
    impl MockBackend {
        fn new(pages: usize) -> Self {
            Self {
                base_phys: 0x0000_0001_4000_0000,
                arena: alloc::vec![MockPage([0u8; 4096]); pages].into_boxed_slice(),
                used: alloc::vec![false; pages],
            }
        }
        fn used_pages(&self) -> usize {
            self.used.iter().filter(|&&u| u).count()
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
            let off = (phys - self.base_phys) as usize;
            (self.arena.as_ptr() as usize) + off
        }
    }

    fn make_test_elf() -> ([u8; 32], Vec<u8>) {
        let seed = [0x91u8; 32];
        let text = [0x90u8, 0xC3];
        let data = [0xAAu8, 0xBB];
        let mut nm = [0u8; 16];
        nm[..3].copy_from_slice(b"mem");
        let app0 = AppletEntry {
            name: nm,
            entry_vaddr: 0x0040_1000,
            required_caps: 0,
            stack_pages: 2,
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
    fn alloc_zeroed_process_init_leaves_no_enum_or_option_niche_corruption() {
        let layout = Layout::new::<Process>();
        for fill in [0x00u8, 0xFFu8] {
            let raw = unsafe { alloc::alloc::alloc(layout) as *mut Process };
            assert!(!raw.is_null());
            unsafe {
                core::ptr::write_bytes(raw as *mut u8, fill, layout.size());
                Process::init_in_place(raw, 5, 3);
                let p = Box::from_raw(raw);
                assert_eq!(p.id, ProcessId::new(5, 3));
                assert_eq!(p.state, ProcessState::Created);
                assert!(!p.in_runqueue);
                assert!(p.supervisor.is_none());
                assert!(p.fault_info.is_none());
                assert!(p.image_arc.is_none());
                assert!(p.ipc_wait_target.is_none());
                assert!(p.ipc_msg_sender.is_none());
                assert!(p.pi_boost_from.is_none());
                assert!(p.user_stack_frames.is_empty());
                assert!(p.rw_mappings.is_empty());
                assert!(p.dyn_mappings.is_empty());
                assert_eq!(p.handles.used_count(), 0);
                for slot in &p.handles.slots {
                    assert!(slot.is_empty());
                }
            }
        }
    }

    #[test]
    fn unsupervised_fault_or_nonzero_exit_reaps_immediately_without_zombies() {
        let (pk, elf) = make_test_elf();
        let mut backend = MockBackend::new(128);
        let mut cache = VerifiedElfCache::new();
        let elf_id = cache.verify_and_insert(&elf, &pk, 1, &mut backend).unwrap();
        let elf_obj = cache.get(elf_id).unwrap();
        let ro_frames = elf_obj.ro_frame_count();
        assert_eq!(elf_obj.refcount(), 1);

        let mut table = ProcessTable::new();

        let p1 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 5,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();
        assert_eq!(elf_obj.refcount(), 2);
        assert!(backend.used_pages() > ro_frames);
        table.exit_process(p1, 1, 500, &mut backend);
        assert_eq!(table.parked_count(), 0);
        assert!(table.slot_ref(p1.slot as usize).is_none());
        assert_eq!(elf_obj.refcount(), 1);
        assert_eq!(backend.used_pages(), ro_frames);

        let p2 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 5,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();
        assert_eq!(elf_obj.refcount(), 2);
        table.mark_faulted(
            p2,
            UserFaultInfo {
                vector: 14,
                _pad: [0; 7],
                error_code: 4,
                cr2: 0x0,
                rip: 0x0040_1000,
                rsp: USER_STACK_TOP - 8,
                rflags: DEFAULT_USER_RFLAGS,
            },
            &mut backend,
        );
        assert_eq!(table.parked_count(), 0);
        assert!(table.slot_ref(p2.slot as usize).is_none());
        assert_eq!(elf_obj.refcount(), 1);
        assert_eq!(backend.used_pages(), ro_frames);

        let p3 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 5,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: true,
                },
                &mut backend,
            )
            .unwrap();
        table.mark_faulted(
            p3,
            UserFaultInfo {
                vector: 14,
                _pad: [0; 7],
                error_code: 4,
                cr2: 0x10,
                rip: 0x0040_1001,
                rsp: USER_STACK_TOP - 8,
                rflags: DEFAULT_USER_RFLAGS,
            },
            &mut backend,
        );
        let inspect = table
            .handle_process_control(p3, OP_PROC_INSPECT, &mut backend)
            .expect("inspect faulted child");
        assert_eq!(inspect[0], ProcessState::Faulted as u64);
        assert_eq!(inspect[3], 0x10);
        assert_eq!(inspect[4], 0x0040_1001);
        let killed = table
            .handle_process_control(p3, OP_PROC_KILL, &mut backend)
            .expect("kill faulted child");
        assert_eq!(killed[0], ProcessState::Dead as u64);
        assert!(table.slot_ref(p3.slot as usize).is_none());
        assert_eq!(elf_obj.refcount(), 1);
        assert_eq!(backend.used_pages(), ro_frames);
    }
}
