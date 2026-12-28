//! Stufe 3b des Capability-IPC: RAM-`SharedMem` & `ReadOnlyKernelPage`-Mapping (`sys_mem_map` #8).
//!
//! Blendet physische 4-KiB-Seiten strikt innerhalb des Lower-Half-Fensters
//! `0x0000_4000_0000_0000 ..= 0x0000_6FFF_FFFF_FFFF` als `PTE_PRESENT | PTE_USER | PTE_NX`
//! (optional `PTE_WRITABLE` nur bei `SharedMem` mit `RIGHT_WRITE`) ein und trägt alle
//! Mappings zur sauberen Bereinigung beim `Parked`-Übergang im PCB ein.

use alloc::vec::Vec;

use crate::mm::paging::{PTE_NX, PTE_PRESENT, PTE_USER, PTE_WRITABLE};
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::FrameBackend;
use crate::proc::handle::{
    Errno, HandleEntry, KernelPageKind, MemObjectId, ProcessId, RIGHT_READ, RIGHT_WRITE,
};
use crate::proc::table::{
    map_user_4k, unmap_user_4k, DynamicMapping, ProcessTable, USER_DYN_MAP_END, USER_DYN_MAP_START,
};

/// Maximale Anzahl gleichzeitiger RAM-`SharedMem`-Objekte.
pub const MAX_SHMEM_OBJECTS: usize = 16;

/// `sys_mem_map`-Flag: Bereich wieder entmappen statt einblenden.
pub const MEM_MAP_FLAG_UNMAP: u64 = 1 << 0;
/// `sys_mem_map`-Flag: Schreibzugriff (`PTE_WRITABLE`) anfordern (bei `ReadOnlyKernelPage` verboten!).
pub const MEM_MAP_FLAG_WRITE: u64 = 1 << 1;

/// Ein RAM-`SharedMem`-Objekt aus einem oder mehreren physischen 4-KiB-Frames.
#[derive(Debug)]
pub struct SharedMemObject {
    pub id: MemObjectId,
    pub frames: Vec<u64>,
}

/// Globale `SharedMem`-Verwaltung (Phase A: regulärer RAM).
pub struct SharedMemTable {
    slots: [Option<SharedMemObject>; MAX_SHMEM_OBJECTS],
    next_id: u32,
}

impl Default for SharedMemTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedMemTable {
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; MAX_SHMEM_OBJECTS],
            next_id: 1,
        }
    }

    /// Erzeugt ein neues genulltes RAM-`SharedMem`-Objekt mit `page_count` 4-KiB-Seiten.
    pub fn create<B: FrameBackend>(
        &mut self,
        page_count: usize,
        backend: &mut B,
    ) -> Result<MemObjectId, Errno> {
        if page_count == 0 || page_count > 64 {
            return Err(Errno::InvalidArgs);
        }
        let slot_idx = self
            .slots
            .iter()
            .position(|s| s.is_none())
            .ok_or(Errno::OutOfMemory)?;

        let mut frames = Vec::new();
        if frames.try_reserve_exact(page_count).is_err() {
            return Err(Errno::OutOfMemory);
        }
        for _ in 0..page_count {
            let Some(f) = backend.alloc_zeroed_frame() else {
                for p in frames {
                    backend.free_frame(p);
                }
                return Err(Errno::OutOfMemory);
            };
            frames.push(f);
        }

        let id = MemObjectId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.slots[slot_idx] = Some(SharedMemObject { id, frames });
        Ok(id)
    }

    pub fn get(&self, id: MemObjectId) -> Option<&SharedMemObject> {
        self.slots.iter().flatten().find(|o| o.id == id)
    }
}

pub static SHMEM_TABLE: IrqSpinLock<SharedMemTable> = IrqSpinLock::new(SharedMemTable::new());

/// Wählt eine freie 4-KiB-aligned Basisadresse in `USER_DYN_MAP_START..=USER_DYN_MAP_END`.
fn choose_dyn_vaddr(
    existing: &[DynamicMapping],
    hint_vaddr: u64,
    page_count: usize,
) -> Result<u64, Errno> {
    let span = (page_count as u64)
        .checked_mul(4096)
        .ok_or(Errno::InvalidArgs)?;

    let overlaps = |base: u64| -> bool {
        let Some(end) = base.checked_add(span) else {
            return true;
        };
        if base < USER_DYN_MAP_START || end > USER_DYN_MAP_END + 1 {
            return true;
        }
        existing.iter().any(|dm| {
            let dm_end = dm.vaddr.saturating_add((dm.page_count as u64) * 4096);
            base < dm_end && dm.vaddr < end
        })
    };

    if hint_vaddr != 0 {
        if (hint_vaddr & 0xFFF) != 0 || overlaps(hint_vaddr) {
            return Err(Errno::InvalidArgs);
        }
        return Ok(hint_vaddr);
    }

    // Deterministischer Auto-Slot ab `USER_DYN_MAP_START` mit 1 Guard-Page Abstand.
    let mut cand = USER_DYN_MAP_START;
    for _ in 0..64 {
        if !overlaps(cand) {
            return Ok(cand);
        }
        cand = cand
            .checked_add(span.saturating_add(4096))
            .ok_or(Errno::OutOfMemory)?;
    }
    Err(Errno::OutOfMemory)
}

/// Führt `sys_mem_map(mem_or_kpage_handle, hint_vaddr, flags)` (Nr. `8`) aus.
#[allow(clippy::too_many_arguments)]
pub fn handle_sys_mem_map<B: FrameBackend>(
    table: &mut ProcessTable,
    shmem: &SharedMemTable,
    caller_pid: ProcessId,
    handle: u32,
    hint_vaddr: u64,
    flags: u64,
    clock_page_phys: u64,
    max_phys_bits: u8,
    backend: &mut B,
) -> Result<u64, Errno> {
    let want_unmap = (flags & MEM_MAP_FLAG_UNMAP) != 0;
    let want_write = (flags & MEM_MAP_FLAG_WRITE) != 0;

    if want_unmap {
        let proc_ref = table.get_mut(caller_pid).ok_or(Errno::InvalidHandle)?;
        let pos = proc_ref
            .dyn_mappings
            .iter()
            .position(|dm| dm.vaddr == hint_vaddr)
            .ok_or(Errno::InvalidArgs)?;
        let dm = proc_ref.dyn_mappings.remove(pos);
        for pg in 0..dm.page_count {
            let va = dm.vaddr + (pg as u64) * 4096;
            let _ = unmap_user_4k(proc_ref.pml4_phys, va, max_phys_bits, backend);
            crate::arch::cpu_caps::tlb_flush_vaddr(proc_ref.pcid, va);
        }
        return Ok(0);
    }

    let entry = {
        let p = table.get(caller_pid).ok_or(Errno::InvalidHandle)?;
        *p.handles.get(handle).ok_or(Errno::InvalidHandle)?
    };

    match entry {
        HandleEntry::ReadOnlyKernelPage { kind, rights } => {
            if (rights & RIGHT_READ) == 0 || want_write {
                return Err(Errno::InvalidArgs);
            }
            let phys = match kind {
                KernelPageKind::ClockPage => {
                    if clock_page_phys == 0 {
                        return Err(Errno::OutOfMemory);
                    }
                    clock_page_phys
                }
            };
            let p = table.get_mut(caller_pid).ok_or(Errno::InvalidHandle)?;
            let vaddr = choose_dyn_vaddr(&p.dyn_mappings, hint_vaddr, 1)?;
            let pte_flags = PTE_PRESENT | PTE_USER | PTE_NX; // strikt RO + NX!
            if !map_user_4k(p.pml4_phys, vaddr, phys, pte_flags, max_phys_bits, backend) {
                return Err(Errno::OutOfMemory);
            }
            p.dyn_mappings.push(DynamicMapping {
                vaddr,
                page_count: 1,
                writable: false,
            });
            crate::arch::cpu_caps::tlb_flush_vaddr(p.pcid, vaddr);
            Ok(vaddr)
        }
        HandleEntry::SharedMem { mem_id, rights } => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            if want_write && (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let obj = shmem.get(mem_id).ok_or(Errno::InvalidHandle)?;
            let page_count = obj.frames.len();
            let p = table.get_mut(caller_pid).ok_or(Errno::InvalidHandle)?;
            let vaddr = choose_dyn_vaddr(&p.dyn_mappings, hint_vaddr, page_count)?;
            let mut pte_flags = PTE_PRESENT | PTE_USER | PTE_NX;
            if want_write {
                pte_flags |= PTE_WRITABLE;
            }
            for (i, &frame_phys) in obj.frames.iter().enumerate() {
                let va = vaddr + (i as u64) * 4096;
                if !map_user_4k(
                    p.pml4_phys,
                    va,
                    frame_phys,
                    pte_flags,
                    max_phys_bits,
                    backend,
                ) {
                    for j in 0..i {
                        let _ = unmap_user_4k(
                            p.pml4_phys,
                            vaddr + (j as u64) * 4096,
                            max_phys_bits,
                            backend,
                        );
                    }
                    return Err(Errno::OutOfMemory);
                }
                crate::arch::cpu_caps::tlb_flush_vaddr(p.pcid, va);
            }
            p.dyn_mappings.push(DynamicMapping {
                vaddr,
                page_count,
                writable: want_write,
            });
            Ok(vaddr)
        }
        _ => Err(Errno::InvalidHandle),
    }
}
