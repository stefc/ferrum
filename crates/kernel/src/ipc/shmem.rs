//! Stufe 3b des Capability-IPC: RAM-`SharedMem` & `ReadOnlyKernelPage`-Mapping (`sys_mem_map` #8).
//!
//! Blendet physische 4-KiB-Seiten strikt innerhalb des Lower-Half-Fensters
//! `0x0000_4000_0000_0000 ..= 0x0000_6FFF_FFFF_FFFF` als `PTE_PRESENT | PTE_USER | PTE_NX`
//! (optional `PTE_WRITABLE` nur bei `SharedMem` mit `RIGHT_WRITE`) ein und trägt alle
//! Mappings zur sauberen Bereinigung beim `Parked`-Übergang im PCB ein.

use alloc::vec::Vec;

use crate::mm::paging::{
    PTE_NX, PTE_PAT_4K, PTE_PCD, PTE_PRESENT, PTE_PWT, PTE_USER, PTE_WRITABLE,
};
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::FrameBackend;
use crate::proc::handle::{
    Errno, HandleEntry, KernelPageKind, MemObjectId, ProcessId, RIGHT_READ, RIGHT_WRITE,
};
use crate::proc::table::{
    map_user_4k, unmap_user_4k, DynamicMapping, DynamicMappingKind, ProcessTable, USER_DYN_MAP_END,
    USER_DYN_MAP_START,
};

/// Maximale BAR-Größe pro `DeviceMmio`-Mapping (`4096` Seiten = `16 MiB`).
pub const MAX_DEVICE_MMIO_PAGES: u32 = 4096;

/// Maximale Anzahl gleichzeitiger RAM-`SharedMem`-Objekte.
pub const MAX_SHMEM_OBJECTS: usize = 24;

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

impl SharedMemObject {
    /// Gesamtgröße des Objekts in Bytes.
    #[inline]
    pub fn byte_len(&self) -> usize {
        self.frames.len() * 4096
    }

    /// Schreibt `src` ab `offset` über `backend.phys_to_virt` in die Frames dieses Objekts.
    pub fn write_bytes<B: FrameBackend>(&self, offset: usize, src: &[u8], backend: &B) -> usize {
        let cap = self.byte_len();
        if offset >= cap || src.is_empty() {
            return 0;
        }
        let to_copy = src.len().min(cap - offset);
        let mut done = 0usize;
        while done < to_copy {
            let pos = offset + done;
            let page_idx = pos / 4096;
            let page_off = pos % 4096;
            let chunk = (4096 - page_off).min(to_copy - done);
            let dst = (backend.phys_to_virt(self.frames[page_idx]) + page_off) as *mut u8;
            unsafe {
                core::ptr::copy_nonoverlapping(src.as_ptr().add(done), dst, chunk);
            }
            done += chunk;
        }
        to_copy
    }

    /// Liest ab `offset` Bytes in `dst` über `backend.phys_to_virt` aus den Frames dieses Objekts.
    pub fn read_bytes<B: FrameBackend>(&self, offset: usize, dst: &mut [u8], backend: &B) -> usize {
        let cap = self.byte_len();
        if offset >= cap || dst.is_empty() {
            return 0;
        }
        let to_copy = dst.len().min(cap - offset);
        let mut done = 0usize;
        while done < to_copy {
            let pos = offset + done;
            let page_idx = pos / 4096;
            let page_off = pos % 4096;
            let chunk = (4096 - page_off).min(to_copy - done);
            let src = (backend.phys_to_virt(self.frames[page_idx]) + page_off) as *const u8;
            unsafe {
                core::ptr::copy_nonoverlapping(src, dst.as_mut_ptr().add(done), chunk);
            }
            done += chunk;
        }
        to_copy
    }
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
pub(crate) fn choose_dyn_vaddr(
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

    // Schneller Fastpath: direkt hinter dem höchsten bestehenden Mapping (+ 1 Guard-Page).
    let max_end = existing
        .iter()
        .map(|dm| dm.vaddr.saturating_add((dm.page_count as u64) * 4096))
        .max();
    if let Some(hi) = max_end {
        if let Some(cand) = hi.checked_add(4096) {
            if !overlaps(cand) {
                return Ok(cand);
            }
        }
    }

    // Deterministischer Scan ab `USER_DYN_MAP_START` mit 1 Guard-Page Abstand.
    let mut cand = USER_DYN_MAP_START;
    for _ in 0..512 {
        if !overlaps(cand) {
            return Ok(cand);
        }
        cand = cand
            .checked_add(span.saturating_add(4096))
            .ok_or(Errno::OutOfMemory)?;
    }
    Err(Errno::OutOfMemory)
}

/// Bedient `OP_HEAP_ALLOC_PAGES` auf einem `HandleEntry::HeapPool`-Handle:
/// alloziert `page_count` genullte 4-KiB-Seiten, mappt sie `RW+NX` im User-Heap-Fenster
/// (`USER_HEAP_START..=USER_HEAP_END`) und verfolgt sie im PCB für leakfreien Teardown.
pub fn handle_heap_alloc_pages<B: FrameBackend>(
    table: &mut ProcessTable,
    caller_pid: ProcessId,
    max_pages: u32,
    rights: u16,
    page_count: usize,
    max_phys_bits: u8,
    backend: &mut B,
) -> Result<[u64; 5], Errno> {
    if (rights & RIGHT_WRITE) == 0 {
        return Err(Errno::InvalidHandle);
    }
    if page_count == 0 || page_count > 1024 {
        return Err(Errno::InvalidArgs);
    }
    let p = table.get_mut(caller_pid).ok_or(Errno::InvalidHandle)?;
    if p.heap_frames.len().saturating_add(page_count) > max_pages as usize {
        return Err(Errno::OutOfMemory);
    }
    let base_va = p.heap_next_vaddr;
    let span = (page_count as u64)
        .checked_mul(4096)
        .ok_or(Errno::InvalidArgs)?;
    let end_va = base_va.checked_add(span).ok_or(Errno::OutOfMemory)?;
    if base_va < crate::proc::table::USER_HEAP_START || end_va > crate::proc::table::USER_HEAP_END {
        return Err(Errno::OutOfMemory);
    }
    if p.heap_frames.try_reserve(page_count).is_err() {
        return Err(Errno::OutOfMemory);
    }

    let pte_flags = PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX;
    for i in 0..page_count {
        let Some(phys) = backend.alloc_zeroed_frame() else {
            // Vollständiges Rollback bei OOM!
            for _ in 0..i {
                if let Some((va, f)) = p.heap_frames.pop() {
                    let _ = unmap_user_4k(p.pml4_phys, va, max_phys_bits, backend);
                    backend.free_frame(f);
                }
            }
            return Err(Errno::OutOfMemory);
        };
        let va = base_va + (i as u64) * 4096;
        if !map_user_4k(p.pml4_phys, va, phys, pte_flags, max_phys_bits, backend) {
            backend.free_frame(phys);
            for _ in 0..i {
                if let Some((uva, f)) = p.heap_frames.pop() {
                    let _ = unmap_user_4k(p.pml4_phys, uva, max_phys_bits, backend);
                    backend.free_frame(f);
                }
            }
            return Err(Errno::OutOfMemory);
        }
        p.heap_frames.push((va, phys));
        crate::arch::cpu_caps::tlb_flush_vaddr(p.pcid, va);
    }
    p.heap_next_vaddr = end_va;
    Ok([
        base_va,
        page_count as u64,
        p.heap_frames.len() as u64,
        max_pages as u64,
        0,
    ])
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
                kind: DynamicMappingKind::RamSharedOrKernelPage,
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
                kind: DynamicMappingKind::RamSharedOrKernelPage,
            });
            Ok(vaddr)
        }
        HandleEntry::DeviceMmio {
            cache_wc,
            base_phys,
            page_count,
            rights,
            ..
        } => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            if want_write && (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            if base_phys == 0
                || (base_phys & 0xFFF) != 0
                || page_count == 0
                || page_count > MAX_DEVICE_MMIO_PAGES
            {
                return Err(Errno::InvalidArgs);
            }
            let pages = page_count as usize;
            let p = table.get_mut(caller_pid).ok_or(Errno::InvalidHandle)?;
            let vaddr = choose_dyn_vaddr(&p.dyn_mappings, hint_vaddr, pages)?;
            // `UC` (`PTE_PCD | PTE_PWT`) für Register-BARs, `PAT-WC` (`PTE_PAT_4K`) für Framebuffer-BARs.
            let cache_bits = if cache_wc {
                PTE_PAT_4K
            } else {
                PTE_PCD | PTE_PWT
            };
            let mut pte_flags = PTE_PRESENT | PTE_USER | PTE_NX | cache_bits;
            if want_write {
                pte_flags |= PTE_WRITABLE;
            }
            for i in 0..pages {
                let va = vaddr + (i as u64) * 4096;
                let pa = base_phys + (i as u64) * 4096;
                if !map_user_4k(p.pml4_phys, va, pa, pte_flags, max_phys_bits, backend) {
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
                page_count: pages,
                writable: want_write,
                kind: DynamicMappingKind::DeviceMmioBar,
            });
            Ok(vaddr)
        }
        HandleEntry::DmaMem { dma_id, rights } => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            if want_write && (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let obj = {
                let d = crate::ipc::dma_mem::DMA_MEM_TABLE.lock();
                *d.get(dma_id).ok_or(Errno::InvalidHandle)?
            };
            let pages = obj.page_count;
            let p = table.get_mut(caller_pid).ok_or(Errno::InvalidHandle)?;
            let vaddr = choose_dyn_vaddr(&p.dyn_mappings, hint_vaddr, pages)?;
            let mut pte_flags = PTE_PRESENT | PTE_USER | PTE_NX;
            if want_write {
                pte_flags |= PTE_WRITABLE;
            }
            for i in 0..pages {
                let va = vaddr + (i as u64) * 4096;
                let pa = obj.phys_base + (i as u64) * 4096;
                if !map_user_4k(p.pml4_phys, va, pa, pte_flags, max_phys_bits, backend) {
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
                page_count: pages,
                writable: want_write,
                kind: DynamicMappingKind::DmaBuffer,
            });
            Ok(vaddr)
        }
        _ => Err(Errno::InvalidHandle),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::elf_cache::VerifiedElfCache;
    use crate::proc::table::{walk_user_pte, SpawnRequest};
    use alloc::boxed::Box;
    use ferrum_common::ed25519::sign_for_test_bytes;
    use ferrum_common::uelf::{
        AppletEntry, ELF_SIG_DOMAIN, FERRUM_NOTE_NAME, NOTE_TYPE_APPLETS1, NOTE_TYPE_SIG1, PF_R,
        PF_W, PF_X,
    };

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct P4K([u8; 4096]);

    struct TrackingBackend {
        base: u64,
        arena: Box<[P4K]>,
        used: Vec<bool>,
        freed_addrs: Vec<u64>,
    }

    impl TrackingBackend {
        fn new(n: usize) -> Self {
            Self {
                base: 0x0010_0000,
                arena: alloc::vec![P4K([0; 4096]); n].into_boxed_slice(),
                used: alloc::vec![false; n],
                freed_addrs: Vec::new(),
            }
        }
    }

    impl FrameBackend for TrackingBackend {
        fn alloc_zeroed_frame(&mut self) -> Option<u64> {
            let i = self.used.iter().position(|&u| !u)?;
            self.used[i] = true;
            self.arena[i].0.fill(0);
            Some(self.base + (i * 4096) as u64)
        }
        fn free_frame(&mut self, phys: u64) {
            self.freed_addrs.push(phys);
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

    fn build_tiny_signed_elf() -> ([u8; 32], Vec<u8>) {
        let seed = [0x44u8; 32];
        let text = [0xC3u8];
        let mut nm = [0u8; 16];
        nm[..3].copy_from_slice(b"drv");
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
        // PT_LOAD 0: .text
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&(text.len() as u64).to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_X).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&text);
        // PT_LOAD 1: .data
        msg.extend_from_slice(&0x0040_2000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&0u64.to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_W).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());

        let (pubk, sig) = sign_for_test_bytes(&seed, &msg);

        let mut elf = alloc::vec![0u8; 4096 * 2];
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

        let note_sig_off = 512usize;
        elf[note_sig_off..note_sig_off + 4].copy_from_slice(&8u32.to_le_bytes());
        elf[note_sig_off + 4..note_sig_off + 8].copy_from_slice(&72u32.to_le_bytes());
        elf[note_sig_off + 8..note_sig_off + 12].copy_from_slice(&NOTE_TYPE_SIG1.to_le_bytes());
        elf[note_sig_off + 12..note_sig_off + 20].copy_from_slice(&FERRUM_NOTE_NAME);
        elf[note_sig_off + 20..note_sig_off + 22].copy_from_slice(&1u16.to_le_bytes());
        elf[note_sig_off + 22..note_sig_off + 24].copy_from_slice(&0u16.to_le_bytes());
        elf[note_sig_off + 24..note_sig_off + 28].copy_from_slice(&1u32.to_le_bytes());
        elf[note_sig_off + 28..note_sig_off + 92].copy_from_slice(&sig);

        let note_app_off = 640usize;
        elf[note_app_off..note_app_off + 4].copy_from_slice(&8u32.to_le_bytes());
        elf[note_app_off + 4..note_app_off + 8].copy_from_slice(&32u32.to_le_bytes());
        elf[note_app_off + 8..note_app_off + 12].copy_from_slice(&NOTE_TYPE_APPLETS1.to_le_bytes());
        elf[note_app_off + 12..note_app_off + 20].copy_from_slice(&FERRUM_NOTE_NAME);
        elf[note_app_off + 20..note_app_off + 52].copy_from_slice(unsafe {
            core::slice::from_raw_parts(&app as *const AppletEntry as *const u8, 32)
        });

        elf[4096..4096 + text.len()].copy_from_slice(&text);
        write_ph(
            &mut elf,
            0,
            1,
            PF_R | PF_X,
            4096,
            0x0040_1000,
            text.len() as u64,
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
        write_ph(&mut elf, 2, 4, PF_R, note_sig_off as u64, 0, 92, 92, 4);
        write_ph(&mut elf, 3, 4, PF_R, note_app_off as u64, 0, 52, 52, 4);
        (pubk, elf)
    }

    #[test]
    fn device_mmio_maps_uc_nx_enforces_bar_bounds_and_never_frees_bar_to_buddy() {
        let mut backend = TrackingBackend::new(64);
        let mut cache = VerifiedElfCache::new();
        let (pubk, elf) = build_tiny_signed_elf();
        let elf_id = cache
            .verify_and_insert(&elf, &pubk, 1, &mut backend)
            .expect("elf ok");
        let elf_arc = cache.get(elf_id).unwrap();

        let mut pt = ProcessTable::new();
        let shmem = SharedMemTable::new();
        let pid = pt
            .spawn(
                SpawnRequest {
                    elf: elf_arc,
                    applet_idx: 0,
                    base_priority: 20,
                    stack_pages_override: Some(1),
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .expect("spawn ok");

        let bar_phys = 0xFEA0_0000u64;
        // 1. Read-Only DeviceMmio-Handle darf kein `MEM_MAP_FLAG_WRITE` anfordern.
        let ro_h = pt
            .get_mut(pid)
            .unwrap()
            .handles
            .insert(HandleEntry::DeviceMmio {
                bdf: 0x00A0,
                bar_idx: 0,
                cache_wc: false,
                base_phys: bar_phys,
                page_count: 2,
                rights: RIGHT_READ,
            })
            .unwrap();
        assert_eq!(
            handle_sys_mem_map(
                &mut pt,
                &shmem,
                pid,
                ro_h,
                0,
                MEM_MAP_FLAG_WRITE,
                0,
                39,
                &mut backend
            ),
            Err(Errno::InvalidHandle)
        );

        // 2. RW DeviceMmio-Handle mappt 2 Seiten mit UC + NX + USER + WRITABLE.
        let rw_h = pt
            .get_mut(pid)
            .unwrap()
            .handles
            .insert(HandleEntry::DeviceMmio {
                bdf: 0x00A0,
                bar_idx: 0,
                cache_wc: false,
                base_phys: bar_phys,
                page_count: 2,
                rights: RIGHT_READ | RIGHT_WRITE,
            })
            .unwrap();
        let va = handle_sys_mem_map(
            &mut pt,
            &shmem,
            pid,
            rw_h,
            0,
            MEM_MAP_FLAG_WRITE,
            0,
            39,
            &mut backend,
        )
        .expect("mmio map ok");
        let pml4 = pt.get(pid).unwrap().pml4_phys;
        let w0 = walk_user_pte(pml4, va, 39, &backend).expect("pte0 present");
        let w1 = walk_user_pte(pml4, va + 4096, 39, &backend).expect("pte1 present");
        assert_eq!(w0.phys_page, bar_phys);
        assert_eq!(w1.phys_page, bar_phys + 4096);
        assert!(w0.user && w0.writable && !w0.executable);
        // Seite hinter BAR-Ende darf NICHT gemappt sein!
        assert!(walk_user_pte(pml4, va + 8192, 39, &backend).is_none());

        // 3. Unmap + Prozess-Teardown dürfen `bar_phys` NIEMALS an `free_frame` übergeben!
        assert_eq!(
            handle_sys_mem_map(
                &mut pt,
                &shmem,
                pid,
                rw_h,
                va,
                MEM_MAP_FLAG_UNMAP,
                0,
                39,
                &mut backend
            ),
            Ok(0)
        );
        assert!(walk_user_pte(pml4, va, 39, &backend).is_none());
        pt.teardown_slot(pid.slot as usize, &mut backend);
        assert!(
            !backend
                .freed_addrs
                .iter()
                .any(|&p| p == bar_phys || p == bar_phys + 4096),
            "BAR-Adressen duerfen niemals an Buddy freigegeben werden!"
        );
    }

    #[test]
    fn heap_pool_alloc_maps_rw_nx_enforces_quota_and_frees_all_frames_on_teardown() {
        let mut backend = TrackingBackend::new(64);
        let mut cache = VerifiedElfCache::new();
        let (pubk, elf) = build_tiny_signed_elf();
        let elf_id = cache
            .verify_and_insert(&elf, &pubk, 1, &mut backend)
            .expect("elf ok");
        let elf_arc = cache.get(elf_id).unwrap();

        let mut pt = ProcessTable::new();
        let pid = pt
            .spawn(
                SpawnRequest {
                    elf: elf_arc,
                    applet_idx: 0,
                    base_priority: 20,
                    stack_pages_override: Some(1),
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .expect("spawn ok");

        // 4 Seiten alloziieren (Quota = 6 Seiten).
        let rep = handle_heap_alloc_pages(
            &mut pt,
            pid,
            6,
            RIGHT_READ | RIGHT_WRITE,
            4,
            39,
            &mut backend,
        )
        .expect("heap alloc 4 pages");
        let base_va = rep[0];
        assert_eq!(base_va, crate::proc::table::USER_HEAP_START);
        assert_eq!(rep[1], 4);
        assert_eq!(rep[2], 4);

        let pml4 = pt.get(pid).unwrap().pml4_phys;
        let w = walk_user_pte(pml4, base_va, 39, &backend).expect("heap pte mapped");
        assert!(w.user && w.writable && !w.executable);

        // Quota-Überschreitung (4 + 3 > 6) muss mit OutOfMemory abgewiesen werden.
        assert_eq!(
            handle_heap_alloc_pages(
                &mut pt,
                pid,
                6,
                RIGHT_READ | RIGHT_WRITE,
                3,
                39,
                &mut backend,
            ),
            Err(Errno::OutOfMemory)
        );

        // Teardown gibt alle 4 Heap-Frames sauber an den Buddy zurück!
        let heap_phys: Vec<u64> = pt
            .get(pid)
            .unwrap()
            .heap_frames
            .iter()
            .map(|&(_, p)| p)
            .collect();
        pt.teardown_slot(pid.slot as usize, &mut backend);
        for hp in heap_phys {
            assert!(
                backend.freed_addrs.contains(&hp),
                "Heap-Frame 0x{hp:X} muss beim Teardown freigegeben werden"
            );
        }
    }
}
