//! `Parked`-Warm-Hüllen-Pool (`<= 8` Slots, `5-s`-Idle-TTL & synchroner `O(1)`-OOM-Shrinker).
//!
//! Gemäß `docs/spec/PROCESS_IPC_SPEC.md` §6.3 hält der Pool sauber mit `sys_exit(0)` beendete
//! Prozess-Hüllen (`PML4` + `PCID` + Stacks + `.data`/`.bss`-Frames) befristet warm, sodass
//! hochfrequente Kurzläufer (`date`, `mem`, Pipelines) in `< 3 µs` ohne Buddy-/Page-Table-Churn
//! wiederbelebt werden — bei `0` Capability-/Speicher-Leaks.

use crate::proc::elf_cache::ElfObjectId;

/// Maximale Anzahl gleichzeitig warmgehaltener Prozess-Hüllen im `Parked`-Pool.
pub const PARKED_POOL_LIMIT: usize = 8;

/// Standard-Idle-TTL einer geparkten Prozess-Hülle (`5.000 ms`).
pub const PARKED_IDLE_TTL_MS: u64 = 5_000;

/// Eintrag einer geparkten Prozess-Hülle (Match-Key für `sys_spawn` + LRU-/TTL-Metadaten).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParkedEntry {
    pub slot: u16,
    pub image_id: ElfObjectId,
    pub applet_idx: u16,
    pub stack_pages: u16,
    pub deadline_ms: u64,
    pub order_seq: u64,
}

/// Fester `O(1)`-LRU-Pool für bis zu [`PARKED_POOL_LIMIT`] (`8`) warme Prozess-Hüllen.
#[derive(Debug)]
pub struct ParkedPool {
    entries: [Option<ParkedEntry>; PARKED_POOL_LIMIT],
    next_seq: u64,
    pub total_parks: u64,
    pub total_rebirths: u64,
    pub total_ttl_evictions: u64,
    pub total_oom_evictions: u64,
}

impl Default for ParkedPool {
    fn default() -> Self {
        Self::new()
    }
}

impl ParkedPool {
    pub const fn new() -> Self {
        Self {
            entries: [None; PARKED_POOL_LIMIT],
            next_seq: 1,
            total_parks: 0,
            total_rebirths: 0,
            total_ttl_evictions: 0,
            total_oom_evictions: 0,
        }
    }

    /// Anzahl aktuell im Pool befindlicher `Parked`-Hüllen.
    pub fn len(&self) -> usize {
        self.entries.iter().filter(|e| e.is_some()).count()
    }

    /// `true`, wenn keine geparkten Hüllen vorhanden sind.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Parkt eine Prozess-Hülle mit `IDLE_TTL_MS`.
    ///
    /// Ist der Pool bereits voll (`8` Slots), wird die älteste Hülle (`LRU`) sofort
    /// synchron in `O(1)` (`8` Slots) ausgeworfen und deren Slot-Index zurückgegeben,
    /// damit der Aufrufer sie unmittelbar nach `Dead` abreißt.
    pub fn push(
        &mut self,
        slot: u16,
        image_id: ElfObjectId,
        applet_idx: u16,
        stack_pages: u16,
        now_ms: u64,
    ) -> Option<u16> {
        let evicted = if self.entries.iter().all(|e| e.is_some()) {
            self.evict_oldest_internal(false)
        } else {
            None
        };
        let pos = self
            .entries
            .iter()
            .position(|e| e.is_none())
            .expect("freier Slot nach LRU-Eviction");
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.entries[pos] = Some(ParkedEntry {
            slot,
            image_id,
            applet_idx,
            stack_pages,
            deadline_ms: now_ms.saturating_add(PARKED_IDLE_TTL_MS),
            order_seq: seq,
        });
        self.total_parks = self.total_parks.saturating_add(1);
        evicted
    }

    /// Sucht eine warme Hülle mit exakt passendem `(image_id, applet_idx, stack_pages)`
    /// für Fast-Rebirth (bevorzugt die zuletzt geparkte Hülle wegen warmem TLB/Cache!).
    pub fn take_matching(
        &mut self,
        image_id: ElfObjectId,
        applet_idx: u16,
        stack_pages: u16,
    ) -> Option<u16> {
        let mut best_pos: Option<usize> = None;
        let mut best_seq = 0u64;
        for (i, slot) in self.entries.iter().enumerate() {
            if let Some(e) = slot {
                if e.image_id == image_id
                    && e.applet_idx == applet_idx
                    && e.stack_pages == stack_pages
                    && (best_pos.is_none() || e.order_seq > best_seq)
                {
                    best_pos = Some(i);
                    best_seq = e.order_seq;
                }
            }
        }
        let pos = best_pos?;
        let entry = self.entries[pos].take()?;
        self.total_rebirths = self.total_rebirths.saturating_add(1);
        Some(entry.slot)
    }

    /// Synchroner `O(1)`-OOM-/Ressourcen-Shrinker: wirft sofort die älteste `Parked`-Hülle ab.
    pub fn evict_oldest_oom(&mut self) -> Option<u16> {
        self.evict_oldest_internal(true)
    }

    fn evict_oldest_internal(&mut self, count_as_oom: bool) -> Option<u16> {
        let mut oldest_pos: Option<usize> = None;
        let mut oldest_seq = u64::MAX;
        for (i, slot) in self.entries.iter().enumerate() {
            if let Some(e) = slot {
                if oldest_pos.is_none() || e.order_seq < oldest_seq {
                    oldest_pos = Some(i);
                    oldest_seq = e.order_seq;
                }
            }
        }
        let pos = oldest_pos?;
        let entry = self.entries[pos].take()?;
        if count_as_oom {
            self.total_oom_evictions = self.total_oom_evictions.saturating_add(1);
        }
        Some(entry.slot)
    }

    /// Entfernt gezielt einen bestimmten Slot (z. B. bei `OP_PROC_KILL`).
    pub fn remove_slot(&mut self, slot: u16) -> bool {
        for entry in &mut self.entries {
            if entry.is_some_and(|e| e.slot == slot) {
                *entry = None;
                return true;
            }
        }
        false
    }

    /// Sammelt alle abgelaufenen Hüllen (`now_ms >= deadline_ms`, aufgerufen im `1-Hz`-Housekeeper).
    pub fn drain_expired(&mut self, now_ms: u64) -> ([u16; PARKED_POOL_LIMIT], usize) {
        let mut out = [0u16; PARKED_POOL_LIMIT];
        let mut count = 0usize;
        for entry in &mut self.entries {
            if let Some(e) = *entry {
                if now_ms >= e.deadline_ms {
                    *entry = None;
                    out[count] = e.slot;
                    count += 1;
                    self.total_ttl_evictions = self.total_ttl_evictions.saturating_add(1);
                }
            }
        }
        (out, count)
    }
}

#[cfg(test)]
mod tests {
    use crate::proc::elf_cache::{FrameBackend, VerifiedElfCache};
    use crate::proc::handle::{
        HandleEntry, KernelPageKind, KernelServiceKind, RIGHT_CALL, RIGHT_READ, RIGHT_WRITE,
    };
    use crate::proc::table::{ProcessState, ProcessTable, SpawnRequest};
    use alloc::boxed::Box;
    use alloc::vec::Vec;
    use ferrum_common::ed25519::sign_for_test_bytes;
    use ferrum_common::uelf::{
        AppletEntry, ELF_SIG_DOMAIN, FERRUM_NOTE_NAME, NOTE_TYPE_APPLETS1, NOTE_TYPE_SIG1, PF_R,
        PF_W, PF_X,
    };

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct TestPage([u8; 4096]);

    struct TestFrameBackend {
        base_phys: u64,
        arena: Box<[TestPage]>,
        used: Vec<bool>,
    }

    impl TestFrameBackend {
        fn new(pages: usize) -> Self {
            Self {
                base_phys: 0x0000_0001_0000_0000,
                arena: alloc::vec![TestPage([0x55u8; 4096]); pages].into_boxed_slice(),
                used: alloc::vec![false; pages],
            }
        }
        fn used_pages(&self) -> usize {
            self.used.iter().filter(|&&u| u).count()
        }
    }

    impl FrameBackend for TestFrameBackend {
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

    fn build_signed_elf() -> ([u8; 32], Vec<u8>) {
        let seed = [0x77u8; 32];
        let text = [0x90u8, 0xC3];
        let data = [0x12u8, 0x34, 0x56, 0x78];
        let mut n0 = [0u8; 16];
        n0[..4].copy_from_slice(b"date");
        let app0 = AppletEntry {
            name: n0,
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
        let segs: [(u64, u64, u64, u32, &[u8]); 2] = [
            (0x0040_1000, 0x1000, 4096, PF_R | PF_X, &text),
            (0x0040_2000, 0x2000, 8192, PF_R | PF_W, &data),
        ];
        for &(va, _, msz, fl, bytes) in &segs {
            msg.extend_from_slice(&va.to_le_bytes());
            msg.extend_from_slice(&msz.to_le_bytes());
            msg.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            msg.extend_from_slice(&fl.to_le_bytes());
            msg.extend_from_slice(&4096u64.to_le_bytes());
            msg.extend_from_slice(bytes);
        }
        let (pk, sig) = sign_for_test_bytes(&seed, &msg);
        let mut buf = alloc::vec![0u8; 0x3000];
        buf[0x1000..0x1002].copy_from_slice(&text);
        buf[0x2000..0x2004].copy_from_slice(&data);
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
            4,
            8192,
            4096,
        );
        write_ph(&mut buf, 2, 4, PF_R, note_off, 0, note_len, 0, 4);
        (pk, buf)
    }

    #[test]
    fn parked_rebirth_rotates_generation_scrubs_bss_handles_and_evicts_on_oom() {
        let (pk, elf) = build_signed_elf();
        let mut backend = TestFrameBackend::new(256);
        let mut cache = VerifiedElfCache::new();
        let elf_id = cache.verify_and_insert(&elf, &pk, 1, &mut backend).unwrap();
        let elf_obj = cache.get(elf_id).unwrap();

        let mut table = ProcessTable::new();
        table.set_pcid_support_for_test(true);

        // 1. Erst-Spawn (Kaltstart)
        let pid1 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 4,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .expect("cold spawn");
        let (pml4_1, pcid_1, rw0_phys, bss_phys, ustack0_phys) = {
            let p = table.get_mut(pid1).unwrap();
            p.handles.insert(HandleEntry::KernelService {
                kind: KernelServiceKind::TtyWriteOnly,
                rights: RIGHT_CALL | RIGHT_WRITE,
            });
            p.handles.insert(HandleEntry::ReadOnlyKernelPage {
                kind: KernelPageKind::ClockPage,
                rights: RIGHT_READ,
            });
            // .data, .bss und User-Stack absichtlich verschmutzen!
            let d0 = p.rw_mappings[0].frames[0];
            let b0 = p.rw_mappings[0].frames[1];
            let s0 = p.user_stack_frames[0];
            unsafe {
                *(backend.phys_to_virt(d0) as *mut u8) = 0xFE;
                *(backend.phys_to_virt(b0) as *mut u8) = 0xED;
                *(backend.phys_to_virt(s0) as *mut u8) = 0xAB;
            }
            (p.pml4_phys, p.pcid, d0, b0, s0)
        };
        assert_ne!(pcid_1, 0);

        // 2. Regulärer `sys_exit(0)` -> muss parken, Handles leeren und Generation rotieren!
        table.exit_process(pid1, 0, 1_000, &mut backend);
        assert_eq!(table.parked_count(), 1);
        // Anti-ABA: Alte `ProcessId` ist nach dem Parken sofort ungültig!
        assert!(table.get(pid1).is_none());
        let parked_slot = table.slot_ref(pid1.slot as usize).unwrap();
        assert_eq!(parked_slot.state, ProcessState::Parked);
        assert_eq!(parked_slot.handles.used_count(), 0);
        assert_eq!(parked_slot.id.generation, pid1.generation.wrapping_add(1));

        // 3. Zweiter Spawn -> Fast-Rebirth aus dem Parked-Pool!
        let pid2 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 4,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .expect("warm rebirth");
        assert_eq!(table.parked_pool().total_rebirths, 1);
        assert_eq!(pid2.slot, pid1.slot);
        assert_ne!(pid2.generation, pid1.generation);
        let p2 = table.get(pid2).unwrap();
        assert_eq!(p2.pml4_phys, pml4_1);
        assert_eq!(p2.pcid, pcid_1);
        assert_eq!(p2.handles.used_count(), 0);
        // .data wiederhergestellt, .bss & User-Stack genullt (0 State-Leak!).
        unsafe {
            assert_eq!(*(backend.phys_to_virt(rw0_phys) as *const u8), 0x12);
            assert_eq!(*(backend.phys_to_virt(bss_phys) as *const u8), 0x00);
            assert_eq!(*(backend.phys_to_virt(ustack0_phys) as *const u8), 0x00);
        }

        // 4. Erneut parken und 5-s-TTL-Ablauf prüfen.
        table.exit_process(pid2, 0, 2_000, &mut backend);
        assert_eq!(table.parked_count(), 1);
        assert_eq!(table.sweep_expired_parked(6_999, &mut backend), 0);
        assert_eq!(table.sweep_expired_parked(7_000, &mut backend), 1);
        assert_eq!(table.parked_count(), 0);
        assert!(table.slot_ref(pid2.slot as usize).is_none());

        // 5. Synchroner O(1)-OOM-Shrinker testen.
        let pid3 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 4,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();
        table.exit_process(pid3, 0, 8_000, &mut backend);
        assert_eq!(table.parked_count(), 1);
        assert!(table.shrink_parked_oom(&mut backend));
        assert_eq!(table.parked_count(), 0);
        assert_eq!(table.parked_pool().total_oom_evictions, 1);

        // Nur noch das eine RO-Frame im VerifiedElfCache belegt!
        assert_eq!(backend.used_pages(), elf_obj.ro_frame_count());
    }

    #[test]
    fn shrink_parked_oom_while_caller_running_preserves_caller_and_rebuilds_cleanly() {
        let (pk, elf) = build_signed_elf();
        let mut backend = TestFrameBackend::new(256);
        let mut cache = VerifiedElfCache::new();
        let elf_id = cache.verify_and_insert(&elf, &pk, 1, &mut backend).unwrap();
        let elf_obj = cache.get(elf_id).unwrap();
        let ro_frames = elf_obj.ro_frame_count();

        let mut table = ProcessTable::new();
        table.set_pcid_support_for_test(true);

        // Äußeren laufenden Prozess (`procutils`-Äquivalent) starten und auf `Running` setzen.
        let caller = table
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
        let (caller_pml4, caller_pcid) = {
            let p = table.get_mut(caller).unwrap();
            p.state = ProcessState::Running;
            (p.pml4_phys, p.pcid)
        };

        // Geparkte Alt-Hülle erzeugen, dann wie in `ipcbench` den Pool komplett leeren.
        let old_child = table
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
        table.exit_process(old_child, 0, 1_000, &mut backend);
        assert_eq!(table.parked_count(), 1);
        while table.shrink_parked_oom(&mut backend) {}
        assert_eq!(table.parked_count(), 0);

        // Äußerer `Running`-Prozess muss vollständig intakt geblieben sein.
        let c = table.get(caller).expect("caller muss weiter leben");
        assert_eq!(c.state, ProcessState::Running);
        assert_eq!(c.pml4_phys, caller_pml4);
        assert_eq!(c.pcid, caller_pcid);
        assert_eq!(elf_obj.refcount(), 2); // Cache + `caller`

        // Kalt-Spawn + 5× Warm-Rebirth (exakt wie `run_ipcbench`).
        let p_cold = table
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
        table.exit_process(p_cold, 0, 2_000, &mut backend);
        for i in 0..5u64 {
            let p_warm = table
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
            table.exit_process(p_warm, 0, 3_000 + i, &mut backend);
        }
        assert_eq!(table.parked_pool().total_rebirths, 5);
        assert_eq!(table.get(caller).unwrap().pml4_phys, caller_pml4);
        assert_eq!(elf_obj.refcount(), 3); // Cache + `caller` + geparkte `date`-Hülle

        // Alles sauber abräumen -> 0 Leaks, RO-Frame noch im Cache.
        while table.shrink_parked_oom(&mut backend) {}
        table.teardown_slot(caller.slot as usize, &mut backend);
        assert_eq!(elf_obj.refcount(), 1);
        assert_eq!(backend.used_pages(), ro_frames);
    }
}
