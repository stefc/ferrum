//! Linux-SLUB-inspirierter Kernel-Heap-Allocator (`#![no_std]`).
//!
//! Architektur:
//! - **11 Größenklassen:** `8, 16, 32, 64, 96, 128, 192, 256, 512, 1024, 2048 B`.
//!   - `8..=512 B` in Order-0-Slabs (`4 KiB`).
//!   - `1024` & `2048 B` in Order-2-Slabs (`16 KiB`, `< 6 %` Header-Verschnitt).
//! - **0 Bytes Objekt-Header:** Freie Slots tragen lediglich den nächsten Freelist-Zeiger
//!   (Intrusive Freelist → volle Cacheline-Ausrichtung für AVX/SSE2).
//! - **$O(1)$-Fast-Path:** Kein Suchen über verkettete Blöcke; leere Slabs werden mit
//!   1-Slab-Hysterese sofort an den [`BuddyAllocator`] zurückgegeben.
//! - **Großobjekte (`> 2048 B` oder `align > 2048`):** Werden direkt als `2^order`-Seiten
//!   aus dem Buddy-Allocator bedient und beim `drop()` sofort freigegeben.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use core::alloc::GlobalAlloc;
use core::alloc::Layout;
use core::ptr;

use crate::mm::buddy::{BuddyAllocator, ZonePolicy, PAGE_SIZE};
use crate::mm::sync::IrqSpinLock;

/// Anzahl der festen SLUB-Größenklassen.
pub const NUM_SLUB_CLASSES: usize = 11;

/// Größenklassen in Bytes (abgestimmt auf Linux `kmalloc`-Caches).
pub const SLUB_CLASSES: [usize; NUM_SLUB_CLASSES] =
    [8, 16, 32, 64, 96, 128, 192, 256, 512, 1024, 2048];

/// Buddy-Order pro SLUB-Größenklasse (`0` = 4 KiB, `2` = 16 KiB).
pub const SLUB_ORDERS: [usize; NUM_SLUB_CLASSES] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2];

const SLAB_MAGIC: u32 = 0x51AB_F322;

/// Kopfzeile am Anfang jeder Slab-Seite (`64 Bytes`, aligned).
#[repr(C, align(64))]
struct SlabPageHeader {
    magic: u32,
    class_idx: u8,
    order: u8,
    is_partial: u8,
    _pad: u8,
    in_use: u16,
    capacity: u16,
    _pad2: u32,
    free_head: *mut u8,
    next_partial: *mut SlabPageHeader,
    prev_partial: *mut SlabPageHeader,
}

const _: () = assert!(core::mem::size_of::<SlabPageHeader>() <= 64);

/// Offset des ersten Objekt-Slots innerhalb eines Slabs (garantiert natürliches Alignment).
#[inline]
const fn first_slot_offset(class_size: usize) -> usize {
    match class_size {
        8 | 16 | 32 | 64 => 64,
        96 => 64,  // 64 % 32 == 0, `select_class` erlaubt für 96 nur align <= 32
        192 => 64, // 64 % 64 == 0, `select_class` erlaubt für 192 nur align <= 64
        other => other,
    }
}

/// Wählt die kleinste passende SLUB-Klasse, die sowohl Größe als auch Alignment erfüllt.
#[inline]
pub const fn select_class(layout: Layout) -> Option<usize> {
    let need = if layout.size() < 8 { 8 } else { layout.size() };
    let align = layout.align();
    let mut i = 0;
    while i < NUM_SLUB_CLASSES {
        let sz = SLUB_CLASSES[i];
        if sz >= need && sz.is_multiple_of(align) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Kennzahlen einer einzelnen SLUB-Größenklasse.
#[derive(Clone, Copy, Debug, Default)]
pub struct SlubClassStat {
    pub size: usize,
    pub active_slabs: u32,
    pub used_slots: u32,
    pub total_slots: u32,
}

/// Gesamt-Snapshot der SLUB-Heap-KPIs (für Split-Card, Footer & `heap`-Shell).
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct SlubStats {
    pub allocated_bytes: usize,
    pub peak_allocated_bytes: usize,
    pub slub_used_bytes: usize,
    pub slub_reserved_bytes: usize,
    pub large_alloc_bytes: usize,
    pub alloc_count: u64,
    pub free_count: u64,
    pub slub_fast_hits: u64,
    pub buddy_large_hits: u64,
    pub slab_allocs: u64,
    pub slab_frees: u64,
    pub last_alloc_cycles: u64,
    pub avg_alloc_cycles: u64,
    pub classes: [SlubClassStat; NUM_SLUB_CLASSES],
}

impl SlubStats {
    /// Anteil der $O(1)$-SLUB-Allokationen in Prozent (`0..=100`).
    #[inline]
    pub const fn fast_hit_pct(&self) -> u64 {
        match (self.slub_fast_hits * 100).checked_div(self.alloc_count) {
            Some(v) => v,
            None => 100,
        }
    }

    /// Interne Slab-Fragmentierung laufender Objekte in Prozent (`0..=100`).
    /// Leere, warmgehaltene Reserve-Slabs gelten nicht als Fragmentierung (`0%`).
    #[inline]
    pub const fn frag_pct(&self) -> u64 {
        if self.slub_used_bytes == 0 || self.slub_reserved_bytes == 0 {
            0
        } else {
            let waste = self
                .slub_reserved_bytes
                .saturating_sub(self.slub_used_bytes);
            ((waste as u64) * 100) / (self.slub_reserved_bytes as u64)
        }
    }
}

/// Verwaltungszustand einer einzelnen Größenklasse.
#[derive(Clone, Copy)]
struct SlubCache {
    partial_head: *mut SlabPageHeader,
    active_slabs: u32,
    partial_slabs: u32,
    used_slots: u32,
    total_slots: u32,
}

impl SlubCache {
    const fn empty() -> Self {
        Self {
            partial_head: ptr::null_mut(),
            active_slabs: 0,
            partial_slabs: 0,
            used_slots: 0,
            total_slots: 0,
        }
    }
}

/// Kernel-Heap-Kern (SLUB + Direct-Buddy), synchronisiert über [`IrqSpinLock`].
pub struct SlubAllocator {
    caches: [SlubCache; NUM_SLUB_CLASSES],
    allocated_bytes: usize,
    peak_allocated_bytes: usize,
    slub_used_bytes: usize,
    slub_reserved_bytes: usize,
    large_alloc_bytes: usize,
    alloc_count: u64,
    free_count: u64,
    slub_fast_hits: u64,
    buddy_large_hits: u64,
    slab_allocs: u64,
    slab_frees: u64,
    last_alloc_cycles: u64,
    avg_alloc_cycles: u64,
}

// SAFETY: Sämtliche Pointer werden ausschließlich unter dem `IrqSpinLock` manipuliert.
unsafe impl Send for SlubAllocator {}

impl SlubAllocator {
    pub const fn empty() -> Self {
        Self {
            caches: [SlubCache::empty(); NUM_SLUB_CLASSES],
            allocated_bytes: 0,
            peak_allocated_bytes: 0,
            slub_used_bytes: 0,
            slub_reserved_bytes: 0,
            large_alloc_bytes: 0,
            alloc_count: 0,
            free_count: 0,
            slub_fast_hits: 0,
            buddy_large_hits: 0,
            slab_allocs: 0,
            slab_frees: 0,
            last_alloc_cycles: 0,
            avg_alloc_cycles: 0,
        }
    }

    fn link_partial(&mut self, class_idx: usize, slab: *mut SlabPageHeader) {
        unsafe {
            if (*slab).is_partial != 0 {
                return;
            }
            let head = self.caches[class_idx].partial_head;
            (*slab).prev_partial = ptr::null_mut();
            (*slab).next_partial = head;
            (*slab).is_partial = 1;
            if !head.is_null() {
                (*head).prev_partial = slab;
            }
            self.caches[class_idx].partial_head = slab;
            self.caches[class_idx].partial_slabs =
                self.caches[class_idx].partial_slabs.saturating_add(1);
        }
    }

    fn unlink_partial(&mut self, class_idx: usize, slab: *mut SlabPageHeader) {
        unsafe {
            if (*slab).is_partial == 0 {
                return;
            }
            let prev = (*slab).prev_partial;
            let next = (*slab).next_partial;
            if !prev.is_null() {
                (*prev).next_partial = next;
            } else {
                self.caches[class_idx].partial_head = next;
            }
            if !next.is_null() {
                (*next).prev_partial = prev;
            }
            (*slab).prev_partial = ptr::null_mut();
            (*slab).next_partial = ptr::null_mut();
            (*slab).is_partial = 0;
            self.caches[class_idx].partial_slabs =
                self.caches[class_idx].partial_slabs.saturating_sub(1);
        }
    }

    fn init_new_slab(&mut self, class_idx: usize, slab_ptr: *mut u8) -> *mut SlabPageHeader {
        let class_size = SLUB_CLASSES[class_idx];
        let order = SLUB_ORDERS[class_idx];
        let slab_bytes = PAGE_SIZE << order;
        let offset = first_slot_offset(class_size);
        let capacity = (slab_bytes.saturating_sub(offset)) / class_size;
        debug_assert!(capacity >= 1);

        // Intrusive Freelist rückwärts aufbauen, sodass der erste Slot vorne liegt.
        let mut head: *mut u8 = ptr::null_mut();
        for i in (0..capacity).rev() {
            let slot = unsafe { slab_ptr.add(offset + i * class_size) };
            unsafe { (slot as *mut *mut u8).write(head) };
            head = slot;
        }

        let hdr = slab_ptr as *mut SlabPageHeader;
        unsafe {
            hdr.write(SlabPageHeader {
                magic: SLAB_MAGIC,
                class_idx: class_idx as u8,
                order: order as u8,
                is_partial: 0,
                _pad: 0,
                in_use: 0,
                capacity: capacity as u16,
                _pad2: 0,
                free_head: head,
                next_partial: ptr::null_mut(),
                prev_partial: ptr::null_mut(),
            });
        }
        self.caches[class_idx].active_slabs = self.caches[class_idx].active_slabs.saturating_add(1);
        self.caches[class_idx].total_slots = self.caches[class_idx]
            .total_slots
            .saturating_add(capacity as u32);
        self.slub_reserved_bytes = self.slub_reserved_bytes.saturating_add(slab_bytes);
        self.slab_allocs = self.slab_allocs.saturating_add(1);
        self.link_partial(class_idx, hdr);
        hdr
    }

    /// Alloziert Speicher für `layout` mit Hilfe des übergebenen Buddy-Allocators.
    pub fn alloc_with_buddy(
        &mut self,
        buddy: &mut BuddyAllocator,
        virt_base: usize,
        layout: Layout,
    ) -> *mut u8 {
        if layout.size() == 0 {
            return layout.align() as *mut u8;
        }

        let out = if let Some(class_idx) = select_class(layout) {
            let order = SLUB_ORDERS[class_idx];
            let class_size = SLUB_CLASSES[class_idx];
            let slab = if !self.caches[class_idx].partial_head.is_null() {
                self.caches[class_idx].partial_head
            } else {
                let Some(phys) = buddy.alloc_order(order, ZonePolicy::NormalPreferred) else {
                    return ptr::null_mut();
                };
                let slab_ptr = virt_base.wrapping_add(phys as usize) as *mut u8;
                self.init_new_slab(class_idx, slab_ptr)
            };

            let slot = unsafe { (*slab).free_head };
            if slot.is_null() {
                return ptr::null_mut();
            }
            unsafe {
                (*slab).free_head = *(slot as *const *mut u8);
                (*slab).in_use += 1;
                if (*slab).in_use == (*slab).capacity {
                    self.unlink_partial(class_idx, slab);
                }
            }
            self.caches[class_idx].used_slots = self.caches[class_idx].used_slots.saturating_add(1);
            self.slub_used_bytes = self.slub_used_bytes.saturating_add(class_size);
            self.slub_fast_hits = self.slub_fast_hits.saturating_add(1);
            slot
        } else {
            let size_pages = layout.size().div_ceil(PAGE_SIZE).max(1);
            let align_pages = layout.align().div_ceil(PAGE_SIZE).max(1);
            let Some(order) = BuddyAllocator::order_for_pages(size_pages.max(align_pages)) else {
                return ptr::null_mut();
            };
            let Some(phys) = buddy.alloc_order(order, ZonePolicy::NormalPreferred) else {
                return ptr::null_mut();
            };
            self.large_alloc_bytes = self.large_alloc_bytes.saturating_add(PAGE_SIZE << order);
            self.buddy_large_hits = self.buddy_large_hits.saturating_add(1);
            virt_base.wrapping_add(phys as usize) as *mut u8
        };

        if !out.is_null() {
            self.alloc_count = self.alloc_count.saturating_add(1);
            self.allocated_bytes = self.allocated_bytes.saturating_add(layout.size());
            if self.allocated_bytes > self.peak_allocated_bytes {
                self.peak_allocated_bytes = self.allocated_bytes;
            }
        }
        out
    }

    /// Gibt `ptr` (zuvor per [`Self::alloc_with_buddy`] erhalten) wieder frei.
    ///
    /// # Safety
    /// `ptr` und `layout` müssen exakt einer laufenden Allokation entsprechen.
    pub unsafe fn dealloc_with_buddy(
        &mut self,
        buddy: &mut BuddyAllocator,
        virt_base: usize,
        ptr: *mut u8,
        layout: Layout,
    ) {
        if ptr.is_null() || layout.size() == 0 {
            return;
        }
        self.free_count = self.free_count.saturating_add(1);
        self.allocated_bytes = self.allocated_bytes.saturating_sub(layout.size());

        if let Some(class_idx) = select_class(layout) {
            let order = SLUB_ORDERS[class_idx];
            let class_size = SLUB_CLASSES[class_idx];
            let slab_bytes = PAGE_SIZE << order;
            let rel_addr = (ptr as usize).wrapping_sub(virt_base);
            let slab_rel = rel_addr & !(slab_bytes - 1);
            let slab = virt_base.wrapping_add(slab_rel) as *mut SlabPageHeader;
            unsafe {
                debug_assert_eq!((*slab).magic, SLAB_MAGIC);
                debug_assert_eq!((*slab).class_idx as usize, class_idx);
                let was_full = (*slab).in_use == (*slab).capacity;
                (ptr as *mut *mut u8).write((*slab).free_head);
                (*slab).free_head = ptr;
                (*slab).in_use = (*slab).in_use.saturating_sub(1);
                if was_full {
                    self.link_partial(class_idx, slab);
                }
            }
            self.caches[class_idx].used_slots = self.caches[class_idx].used_slots.saturating_sub(1);
            self.slub_used_bytes = self.slub_used_bytes.saturating_sub(class_size);

            // Hysterese: Leeren Slab nur freigeben, wenn mindestens ein weiterer Partial-Slab bleibt.
            unsafe {
                if (*slab).in_use == 0 && self.caches[class_idx].partial_slabs > 1 {
                    let cap = (*slab).capacity as u32;
                    self.unlink_partial(class_idx, slab);
                    (*slab).magic = 0;
                    self.caches[class_idx].active_slabs =
                        self.caches[class_idx].active_slabs.saturating_sub(1);
                    self.caches[class_idx].total_slots =
                        self.caches[class_idx].total_slots.saturating_sub(cap);
                    self.slub_reserved_bytes = self.slub_reserved_bytes.saturating_sub(slab_bytes);
                    self.slab_frees = self.slab_frees.saturating_add(1);
                    buddy.free_order(slab_rel as u64, order);
                }
            }
        } else {
            let size_pages = layout.size().div_ceil(PAGE_SIZE).max(1);
            let align_pages = layout.align().div_ceil(PAGE_SIZE).max(1);
            if let Some(order) = BuddyAllocator::order_for_pages(size_pages.max(align_pages)) {
                let rel_addr = (ptr as usize).wrapping_sub(virt_base) as u64;
                self.large_alloc_bytes = self.large_alloc_bytes.saturating_sub(PAGE_SIZE << order);
                buddy.free_order(rel_addr, order);
            }
        }
    }

    #[inline]
    pub fn record_alloc_cycles(&mut self, cycles: u64) {
        self.last_alloc_cycles = cycles;
        if self.avg_alloc_cycles == 0 {
            self.avg_alloc_cycles = cycles;
        } else {
            self.avg_alloc_cycles = (self.avg_alloc_cycles * 7 + cycles) / 8;
        }
    }

    pub fn stats(&self) -> SlubStats {
        let mut classes = [SlubClassStat::default(); NUM_SLUB_CLASSES];
        for (i, slot) in classes.iter_mut().enumerate() {
            *slot = SlubClassStat {
                size: SLUB_CLASSES[i],
                active_slabs: self.caches[i].active_slabs,
                used_slots: self.caches[i].used_slots,
                total_slots: self.caches[i].total_slots,
            };
        }
        SlubStats {
            allocated_bytes: self.allocated_bytes,
            peak_allocated_bytes: self.peak_allocated_bytes,
            slub_used_bytes: self.slub_used_bytes,
            slub_reserved_bytes: self.slub_reserved_bytes,
            large_alloc_bytes: self.large_alloc_bytes,
            alloc_count: self.alloc_count,
            free_count: self.free_count,
            slub_fast_hits: self.slub_fast_hits,
            buddy_large_hits: self.buddy_large_hits,
            slab_allocs: self.slab_allocs,
            slab_frees: self.slab_frees,
            last_alloc_cycles: self.last_alloc_cycles,
            avg_alloc_cycles: self.avg_alloc_cycles,
            classes,
        }
    }
}

/// Globaler Thread-/IRQ-sicherer Kernel-Heap-Wrapper für `#[global_allocator]`.
pub struct KernelGlobalAlloc;

/// Globaler SLUB-Zustand (synchronisiert mit [`BUDDY_ALLOC`]).
pub static SLUB_ALLOC: IrqSpinLock<SlubAllocator> = IrqSpinLock::new(SlubAllocator::empty());

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
unsafe impl GlobalAlloc for KernelGlobalAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let t0 = crate::mm::read_tsc();
        let mut slub = SLUB_ALLOC.lock();
        let mut buddy = crate::mm::BUDDY_ALLOC.lock();
        let p = slub.alloc_with_buddy(&mut buddy, 0, layout);
        let dt = crate::mm::read_tsc().wrapping_sub(t0);
        if !p.is_null() {
            slub.record_alloc_cycles(dt);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let mut slub = SLUB_ALLOC.lock();
        let mut buddy = crate::mm::BUDDY_ALLOC.lock();
        unsafe { slub.dealloc_with_buddy(&mut buddy, 0, ptr, layout) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mm::buddy::{PhysRegion, DMA32_LIMIT};

    #[repr(align(16384))]
    #[allow(dead_code)]
    struct Aligned16k([u8; PAGE_SIZE * 4]);

    #[test]
    fn class_selection_respects_size_and_alignment() {
        assert_eq!(
            select_class(Layout::from_size_align(1, 1).unwrap()),
            Some(0)
        ); // 8 B
        assert_eq!(
            select_class(Layout::from_size_align(16, 16).unwrap()),
            Some(1)
        );
        assert_eq!(
            select_class(Layout::from_size_align(72, 8).unwrap()),
            Some(4)
        ); // 96 B
           // 72 B mit align 64 passt nicht in 96 B -> muss auf 128 B!
        assert_eq!(
            select_class(Layout::from_size_align(72, 64).unwrap()),
            Some(5)
        );
        assert_eq!(
            select_class(Layout::from_size_align(150, 16).unwrap()),
            Some(6)
        ); // 192 B
        assert_eq!(
            select_class(Layout::from_size_align(2048, 2048).unwrap()),
            Some(10)
        );
        assert_eq!(
            select_class(Layout::from_size_align(2049, 8).unwrap()),
            None
        );
    }

    #[test]
    fn allocates_all_11_size_classes_with_alignment_and_zero_corruption() {
        let mut arena: alloc::vec::Vec<Aligned16k> =
            (0..64).map(|_| Aligned16k([0u8; PAGE_SIZE * 4])).collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        let start = 0x0040_0000u64;
        let total = (64 * PAGE_SIZE * 4) as u64;
        let free = [PhysRegion::from_start_len(start, total)];
        let virt_base = base_ptr.wrapping_sub(start as usize);

        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe { buddy.init_with_base(virt_base, &free, &[], DMA32_LIMIT) });
        let initial_free = buddy.stats().free_pages();

        let mut slub = SlubAllocator::empty();
        let mut held = alloc::vec::Vec::new();

        for (ci, &sz) in SLUB_CLASSES.iter().enumerate() {
            let align = if sz == 96 {
                32
            } else if sz == 192 {
                64
            } else {
                sz.min(128)
            };
            let layout = Layout::from_size_align(sz, align).unwrap();
            for n in 0..8usize {
                let ptr = slub.alloc_with_buddy(&mut buddy, virt_base, layout);
                assert!(!ptr.is_null(), "OOM for class {sz}");
                assert_eq!((ptr as usize) % align, 0, "misaligned ptr for class {sz}");
                let marker = ((ci * 31 + n) & 0xFF) as u8;
                unsafe { ptr::write_bytes(ptr, marker, sz) };
                held.push((ptr, layout, marker));
            }
        }

        // Großobjekte direkt über Buddy (`8 KiB` + `64 KiB`).
        for large_sz in [8192usize, 65536usize] {
            let layout = Layout::from_size_align(large_sz, 4096).unwrap();
            let ptr = slub.alloc_with_buddy(&mut buddy, virt_base, layout);
            assert!(!ptr.is_null());
            assert_eq!((ptr as usize) % 4096, 0);
            unsafe { ptr::write_bytes(ptr, 0xA5, large_sz) };
            held.push((ptr, layout, 0xA5));
        }

        // Muster prüfen & wieder freigeben.
        for (ptr, layout, marker) in held.into_iter().rev() {
            unsafe {
                let slice = core::slice::from_raw_parts(ptr, layout.size());
                assert!(slice.iter().all(|&b| b == marker));
                slub.dealloc_with_buddy(&mut buddy, virt_base, ptr, layout);
            }
        }

        let st = slub.stats();
        assert_eq!(st.allocated_bytes, 0);
        assert_eq!(st.large_alloc_bytes, 0);
        assert_eq!(st.alloc_count, st.free_count);
        assert_eq!(st.buddy_large_hits, 2);
        assert!(st.slub_fast_hits >= 88);
        assert!(buddy.stats().free_pages() < initial_free); // Je 1 Reserve-Slab bleibt warm.
    }
}
