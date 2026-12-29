//! 4-Level-User-Adressraum-Helfer (`map_user_4k`, `unmap_user_4k`, `walk_user_pte`,
//! `teardown_user_address_space`), guard-geschützte `16-KiB`-Kernel-Syscall-Stacks und
//! `ProcessTable::spawn` (inkl. `Parked`-Fast-Rebirth).

use alloc::vec::Vec;

use crate::arch::syscall::{SyscallFrame, DEFAULT_USER_RFLAGS};
use crate::mm::paging::{phys_addr_mask, PTE_NX, PTE_PRESENT, PTE_USER, PTE_WRITABLE};
use crate::proc::elf_cache::{free_rw_mappings, FrameBackend};
use crate::proc::fpu;
use crate::proc::handle::{Errno, ProcessId};
use crate::proc::table::{
    Process, ProcessState, ProcessTable, SpawnRequest, UserPteWalk, MAX_USER_STACK_PAGES,
    USER_STACK_TOP,
};

/// 4-Level-Paging-Helfer auf einem beliebigen [`FrameBackend`]: mappt eine User-4-KiB-Seite.
pub fn map_user_4k<B: FrameBackend>(
    pml4_phys: u64,
    vaddr: u64,
    phys: u64,
    flags: u64,
    max_phys_bits: u8,
    backend: &mut B,
) -> bool {
    let mask = phys_addr_mask(max_phys_bits);
    let mut table_phys = pml4_phys & mask;
    let indices = [
        ((vaddr >> 39) & 0x1FF) as usize,
        ((vaddr >> 30) & 0x1FF) as usize,
        ((vaddr >> 21) & 0x1FF) as usize,
        ((vaddr >> 12) & 0x1FF) as usize,
    ];
    let inter_flags = PTE_PRESENT | PTE_WRITABLE | PTE_USER;
    for &idx in &indices[..3] {
        let entry_ptr = (backend.phys_to_virt(table_phys) + idx * 8) as *mut u64;
        let cur = unsafe { core::ptr::read_volatile(entry_ptr) };
        if (cur & PTE_PRESENT) == 0 {
            let Some(next_phys) = backend.alloc_zeroed_frame() else {
                return false;
            };
            unsafe {
                core::ptr::write_volatile(entry_ptr, (next_phys & mask) | inter_flags);
            }
            table_phys = next_phys & mask;
        } else {
            if (cur & PTE_USER) == 0 {
                unsafe {
                    core::ptr::write_volatile(entry_ptr, cur | PTE_USER | PTE_WRITABLE);
                }
            }
            table_phys = cur & mask;
        }
    }
    let pte_ptr = (backend.phys_to_virt(table_phys) + indices[3] * 8) as *mut u64;
    let leaf = (phys & mask) | (flags | PTE_PRESENT | PTE_USER);
    unsafe {
        core::ptr::write_volatile(pte_ptr, leaf);
    }
    true
}

/// Entmappt eine User-4-KiB-Seite in `pml4_phys` (gibt `Some(phys)` zurück, falls gemappt).
pub fn unmap_user_4k<B: FrameBackend>(
    pml4_phys: u64,
    vaddr: u64,
    max_phys_bits: u8,
    backend: &B,
) -> Option<u64> {
    let mask = phys_addr_mask(max_phys_bits);
    let indices = [
        ((vaddr >> 39) & 0x1FF) as usize,
        ((vaddr >> 30) & 0x1FF) as usize,
        ((vaddr >> 21) & 0x1FF) as usize,
        ((vaddr >> 12) & 0x1FF) as usize,
    ];
    let mut table_phys = pml4_phys & mask;
    for &idx in &indices[..3] {
        let entry = unsafe {
            core::ptr::read_volatile((backend.phys_to_virt(table_phys) + idx * 8) as *const u64)
        };
        if (entry & PTE_PRESENT) == 0 {
            return None;
        }
        table_phys = entry & mask;
    }
    let pte_ptr = (backend.phys_to_virt(table_phys) + indices[3] * 8) as *mut u64;
    let old = unsafe { core::ptr::read_volatile(pte_ptr) };
    if (old & PTE_PRESENT) == 0 {
        return None;
    }
    unsafe {
        core::ptr::write_volatile(pte_ptr, 0);
    }
    Some(old & mask)
}

/// Läuft rein lesend durch eine User-`PML4` und liefert physische Seite + Schutzbits
/// (genutzt von `sys_lease_io` für 100 % `SMAP`-sicheren Zugriff über `phys_to_virt`!).
pub fn walk_user_pte<B: FrameBackend>(
    pml4_phys: u64,
    vaddr: u64,
    max_phys_bits: u8,
    backend: &B,
) -> Option<UserPteWalk> {
    if vaddr >= crate::arch::syscall::USER_CANONICAL_LIMIT || pml4_phys == 0 {
        return None;
    }
    let mask = phys_addr_mask(max_phys_bits);
    let indices = [
        ((vaddr >> 39) & 0x1FF) as usize,
        ((vaddr >> 30) & 0x1FF) as usize,
        ((vaddr >> 21) & 0x1FF) as usize,
        ((vaddr >> 12) & 0x1FF) as usize,
    ];
    let mut table_phys = pml4_phys & mask;
    let mut eff_user = true;
    let mut eff_writable = true;
    let mut eff_nx = false;

    for &idx in &indices[..3] {
        let entry = unsafe {
            core::ptr::read_volatile((backend.phys_to_virt(table_phys) + idx * 8) as *const u64)
        };
        if (entry & PTE_PRESENT) == 0 {
            return None;
        }
        eff_user &= (entry & PTE_USER) != 0;
        eff_writable &= (entry & PTE_WRITABLE) != 0;
        eff_nx |= (entry & PTE_NX) != 0;
        table_phys = entry & mask;
    }
    let leaf = unsafe {
        core::ptr::read_volatile((backend.phys_to_virt(table_phys) + indices[3] * 8) as *const u64)
    };
    if (leaf & PTE_PRESENT) == 0 {
        return None;
    }
    eff_user &= (leaf & PTE_USER) != 0;
    eff_writable &= (leaf & PTE_WRITABLE) != 0;
    eff_nx |= (leaf & PTE_NX) != 0;

    Some(UserPteWalk {
        phys_page: leaf & mask,
        writable: eff_writable,
        executable: !eff_nx,
        user: eff_user,
    })
}

/// Gibt ausschließlich die Lower-Half-Seitentabellen (`PML4[0..256]`) und die Root-`PML4`
/// selbst frei; die geteilte Higher-Half (`PML4[256..512]`) bleibt unangetastet!
pub fn teardown_user_address_space<B: FrameBackend>(
    pml4_phys: u64,
    max_phys_bits: u8,
    backend: &mut B,
) {
    if pml4_phys == 0 {
        return;
    }
    let mask = phys_addr_mask(max_phys_bits);
    let pml4_virt = backend.phys_to_virt(pml4_phys & mask);
    for i4 in 0..256usize {
        let e4 = unsafe { core::ptr::read_volatile((pml4_virt + i4 * 8) as *const u64) };
        if (e4 & PTE_PRESENT) == 0 {
            continue;
        }
        let pdpt_phys = e4 & mask;
        let pdpt_virt = backend.phys_to_virt(pdpt_phys);
        for i3 in 0..512usize {
            let e3 = unsafe { core::ptr::read_volatile((pdpt_virt + i3 * 8) as *const u64) };
            if (e3 & PTE_PRESENT) == 0 {
                continue;
            }
            let pd_phys = e3 & mask;
            let pd_virt = backend.phys_to_virt(pd_phys);
            for i2 in 0..512usize {
                let e2 = unsafe { core::ptr::read_volatile((pd_virt + i2 * 8) as *const u64) };
                if (e2 & PTE_PRESENT) == 0 || (e2 & crate::mm::paging::PDE_PS_2M) != 0 {
                    continue;
                }
                let pt_phys = e2 & mask;
                backend.free_frame(pt_phys);
            }
            backend.free_frame(pd_phys);
        }
        backend.free_frame(pdpt_phys);
    }
    backend.free_frame(pml4_phys & mask);
}

/// Alloziert einen guard-geschützten `16-KiB`-Kernel-Syscall-Stack auf Bare-Metal
/// (8 Seiten: Seite 0 ungemappte Guard-Page, Seiten 1..5 = 16 KiB Stack) bzw.
/// im Host-Test über `FrameBackend`.
pub(crate) fn alloc_kernel_syscall_stack<B: FrameBackend>(
    backend: &mut B,
) -> Option<(u64, u64, u64)> {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let _ = backend;
        let block = crate::mm::alloc_pages(8)?;
        let guard = block;
        if !crate::mm::unmap_4k_guard(guard) {
            crate::mm::free_pages(block, 8);
            return None;
        }
        let stack_bottom = crate::mm::phys_to_virt(block + 4096) as u64;
        let stack_top = stack_bottom + 16 * 1024;
        Some((block, guard, stack_top))
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let frame = backend.alloc_zeroed_frame()?;
        let stack_top = (backend.phys_to_virt(frame) as u64) + 4096;
        Some((frame, 0, stack_top))
    }
}

/// Gibt einen zuvor über [`alloc_kernel_syscall_stack`] bezogenen Kernel-Syscall-Stack frei.
pub(crate) fn free_kernel_syscall_stack<B: FrameBackend>(block: u64, guard: u64, backend: &mut B) {
    if block == 0 {
        return;
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let _ = backend;
        if guard != 0 {
            let _ = crate::mm::ensure_mapped_wb(guard, 4096);
        }
        crate::mm::free_pages(block, 8);
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = guard;
        backend.free_frame(block);
    }
}

impl ProcessTable {
    /// Spawnt einen neuen Ring-3-Prozess aus einem gecachten [`VerifiedElfObject`] (`O(1)`):
    /// 1. Prüft zuerst den `Parked`-Warm-Hüllen-Pool (Fast-Rebirth `< 3 µs`).
    /// 2. Bei Miss: baut neue User-`PML4`, klont RW-Frames, teilt RO-Frames (Refcount+1),
    ///    alloziert User-Stack + `16-KiB`-Kernel-Stack + FPU-Area.
    #[inline(never)]
    pub fn spawn<B: FrameBackend>(
        &mut self,
        req: SpawnRequest,
        backend: &mut B,
    ) -> Result<ProcessId, Errno> {
        let applet = req
            .elf
            .applet(req.applet_idx as usize)
            .ok_or(Errno::InvalidApplet)?;
        let entry_vaddr = applet.entry_vaddr;
        let stack_pages = req
            .stack_pages_override
            .unwrap_or(if applet.stack_pages == 0 {
                4
            } else {
                applet.stack_pages
            })
            .clamp(1, MAX_USER_STACK_PAGES);

        // 1. Fast-Path: Passende warme `Parked`-Hülle wiederbeleben!
        if let Some(parked_slot) =
            self.parked
                .take_matching(req.elf.id, req.applet_idx, stack_pages)
        {
            let new_gen = self.bump_generation(parked_slot as usize);
            let proc_box = self.slots[parked_slot as usize]
                .as_mut()
                .ok_or(Errno::OutOfMemory)?;
            if req.elf.restore_rw_in_place(&proc_box.rw_mappings, backend) {
                for &sframe in &proc_box.user_stack_frames {
                    unsafe {
                        core::ptr::write_bytes(backend.phys_to_virt(sframe) as *mut u8, 0, 4096);
                    }
                }
                if proc_box.fpu_state_phys != 0 {
                    unsafe {
                        fpu::init_clean_fpu_area(backend.phys_to_virt(proc_box.fpu_state_phys));
                    }
                }
                proc_box.id = ProcessId::new(parked_slot, new_gen);
                proc_box.state = ProcessState::Ready;
                proc_box.base_priority = req.base_priority;
                proc_box.effective_priority = req.base_priority;
                proc_box.quantum_subticks_left =
                    crate::proc::sched::mlfq::quantum_subticks_for_prio(req.base_priority);
                proc_box.in_runqueue = false;
                proc_box.has_started = false;
                proc_box.flags = 0;
                proc_box.heap_next_vaddr = crate::proc::table::USER_HEAP_START;
                proc_box.supervisor = req.supervisor;
                proc_box.has_supervisor_ctrl = req.has_supervisor_ctrl;
                proc_box.parked_deadline_ms = 0;
                proc_box.pending_pulses = 0;
                proc_box.active_lease_count = 0;
                proc_box.exit_code = 0;
                proc_box.fault_info = None;
                proc_box.ipc_reply_token = 0;
                proc_box.ipc_wait_target = None;
                proc_box.ipc_deadline_ms = 0;
                proc_box.ipc_msg_sender = None;
                proc_box.pi_boost_from = None;
                proc_box.handles.clear_all();
                proc_box.saved_frame = SyscallFrame {
                    rcx: entry_vaddr,
                    r11: DEFAULT_USER_RFLAGS,
                    user_rsp: USER_STACK_TOP - 8,
                    ..SyscallFrame::default()
                };
                self.total_spawns = self.total_spawns.saturating_add(1);
                return Ok(proc_box.id);
            }
            self.teardown_slot(parked_slot as usize, backend);
        }

        // 2. Freien Slot finden (bei Bedarf sofort synchron OOM-Shrink auf `Parked`-Pool!).
        let slot_idx = match self.slots.iter().position(|s| s.is_none()) {
            Some(i) => i,
            None => {
                if !self.shrink_parked_oom(backend) {
                    return Err(Errno::OutOfMemory);
                }
                self.slots
                    .iter()
                    .position(|s| s.is_none())
                    .ok_or(Errno::OutOfMemory)?
            }
        };

        let gen = self.bump_generation(slot_idx);
        let mut proc_box = Process::alloc_boxed(slot_idx as u16, gen).ok_or(Errno::OutOfMemory)?;
        let max_pa = crate::mm::paging::detect_max_phys_bits();

        // 3. Neue User-PML4 allozieren und Kernel-Oberhälfte (`PML4[256..512]`) teilen.
        let pml4_phys = match backend.alloc_zeroed_frame() {
            Some(p) => p,
            None => {
                self.shrink_parked_oom(backend);
                backend.alloc_zeroed_frame().ok_or(Errno::OutOfMemory)?
            }
        };
        let master_pml4 = crate::mm::kernel_master_pml4_phys();
        if master_pml4 != 0 {
            let src = (backend.phys_to_virt(master_pml4) + 256 * 8) as *const u64;
            let dst = (backend.phys_to_virt(pml4_phys) + 256 * 8) as *mut u64;
            unsafe {
                core::ptr::copy_nonoverlapping(src, dst, 256);
            }
        }

        // 4. RO/RX-Segmente aus VerifiedElf teilen (Refcount + 1) und in User-PML4 mappen.
        for ro in &req.elf.ro_segments {
            let flags = if ro.executable {
                PTE_PRESENT | PTE_USER
            } else {
                PTE_PRESENT | PTE_USER | PTE_NX
            };
            for (i, &phys) in ro.frames.iter().enumerate() {
                let va = ro.vaddr_start + (i as u64) * 4096;
                if !map_user_4k(pml4_phys, va, phys, flags, max_pa, backend) {
                    teardown_user_address_space(pml4_phys, max_pa, backend);
                    return Err(Errno::OutOfMemory);
                }
            }
        }

        // 5. Prozess-exklusive RW-Frames (.data kopiert, .bss genullt) klonen & mappen.
        let mut rw_mappings = match req.elf.clone_rw_into_frames(backend) {
            Ok(m) => m,
            Err(_) => {
                teardown_user_address_space(pml4_phys, max_pa, backend);
                return Err(Errno::OutOfMemory);
            }
        };
        for rw in &rw_mappings {
            let flags = PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX;
            for (i, &phys) in rw.frames.iter().enumerate() {
                let va = rw.vaddr_start + (i as u64) * 4096;
                if !map_user_4k(pml4_phys, va, phys, flags, max_pa, backend) {
                    free_rw_mappings(&mut rw_mappings, backend);
                    teardown_user_address_space(pml4_phys, max_pa, backend);
                    return Err(Errno::OutOfMemory);
                }
            }
        }

        // 6. User-Stack allozieren & abwärts von `USER_STACK_TOP` mappen (`4-KiB`-Guard darunter ungemappt!).
        let mut user_stack_frames = Vec::new();
        if user_stack_frames
            .try_reserve_exact(stack_pages as usize)
            .is_err()
        {
            free_rw_mappings(&mut rw_mappings, backend);
            teardown_user_address_space(pml4_phys, max_pa, backend);
            return Err(Errno::OutOfMemory);
        }
        let stack_base = USER_STACK_TOP - (stack_pages as u64) * 4096;
        for i in 0..(stack_pages as usize) {
            let Some(frame) = backend.alloc_zeroed_frame() else {
                for f in user_stack_frames {
                    backend.free_frame(f);
                }
                free_rw_mappings(&mut rw_mappings, backend);
                teardown_user_address_space(pml4_phys, max_pa, backend);
                return Err(Errno::OutOfMemory);
            };
            let va = stack_base + (i as u64) * 4096;
            if !map_user_4k(
                pml4_phys,
                va,
                frame,
                PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
                max_pa,
                backend,
            ) {
                backend.free_frame(frame);
                for f in user_stack_frames {
                    backend.free_frame(f);
                }
                free_rw_mappings(&mut rw_mappings, backend);
                teardown_user_address_space(pml4_phys, max_pa, backend);
                return Err(Errno::OutOfMemory);
            }
            user_stack_frames.push(frame);
        }

        // 7. FPU/SSE/AVX-Sicherungsseite (`4 KiB`, 64-B-aligned) + `16-KiB`-Kernel-Syscall-Stack.
        let Some(fpu_state_phys) = backend.alloc_zeroed_frame() else {
            for f in user_stack_frames {
                backend.free_frame(f);
            }
            free_rw_mappings(&mut rw_mappings, backend);
            teardown_user_address_space(pml4_phys, max_pa, backend);
            return Err(Errno::OutOfMemory);
        };
        unsafe {
            fpu::init_clean_fpu_area(backend.phys_to_virt(fpu_state_phys));
        }

        let Some((kstack_block, kstack_guard, kstack_top)) = alloc_kernel_syscall_stack(backend)
        else {
            backend.free_frame(fpu_state_phys);
            for f in user_stack_frames {
                backend.free_frame(f);
            }
            free_rw_mappings(&mut rw_mappings, backend);
            teardown_user_address_space(pml4_phys, max_pa, backend);
            return Err(Errno::OutOfMemory);
        };

        let mut pcid = self.alloc_pcid();
        if self.use_pcid() && pcid == 0 && self.shrink_parked_oom(backend) {
            pcid = self.alloc_pcid();
        }
        if pcid != 0 {
            crate::arch::cpu_caps::tlb_flush_pcid(pcid);
        }

        req.elf.acquire_ref();

        proc_box.state = ProcessState::Ready;
        proc_box.base_priority = req.base_priority;
        proc_box.effective_priority = req.base_priority;
        proc_box.quantum_subticks_left =
            crate::proc::sched::mlfq::quantum_subticks_for_prio(req.base_priority);
        proc_box.in_runqueue = false;
        proc_box.has_started = false;
        proc_box.pml4_phys = pml4_phys;
        proc_box.pcid = pcid;
        proc_box.applet_idx = req.applet_idx;
        proc_box.stack_pages = stack_pages;
        proc_box.has_supervisor_ctrl = req.has_supervisor_ctrl;
        proc_box.kernel_stack_block_phys = kstack_block;
        proc_box.kernel_stack_guard_phys = kstack_guard;
        proc_box.kernel_stack_top = kstack_top;
        proc_box.fpu_state_phys = fpu_state_phys;
        proc_box.supervisor = req.supervisor;
        proc_box.image_arc = Some(req.elf);
        proc_box.user_stack_frames = user_stack_frames;
        proc_box.rw_mappings = rw_mappings;
        proc_box.saved_frame = SyscallFrame {
            rcx: entry_vaddr,
            r11: DEFAULT_USER_RFLAGS,
            user_rsp: USER_STACK_TOP - 8,
            ..SyscallFrame::default()
        };

        let pid = proc_box.id;
        self.slots[slot_idx] = Some(proc_box);
        self.total_spawns = self.total_spawns.saturating_add(1);
        Ok(pid)
    }
}
