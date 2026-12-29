//! Deterministischer `#![no_std]`-Ring-3-Heap-Allocator (`Free-List` mit Address-Ordered
//! Coalescing) hinter Feature `alloc` für Ring-3-Treiber-Server (`A1181`..`A1502`).
//!
//! - Keine AVX-/SSE4.1-/`lzcnt`-/`tzcnt`-Instruktionen (`user-sse2`-kompatibel!).
//! - Fordert anonyme RW+NX-Seiten bedarfsgesteuert per `OP_HEAP_ALLOC_PAGES` über das
//!   `CAP_DRV_HEAP_POOL`-Handle an (strikte *No Ambient Authority* & Limit pro Prozess).
//! - Unterstützt beliebige Alignments (bis `4096 B`), `dealloc` mit Vorwärts-/Rückwärts-
//!   Coalescing sowie `realloc` (In-Place-Shrink/Grow + Fallback).

#[cfg(feature = "alloc")]
use core::alloc::{GlobalAlloc, Layout};
#[cfg(feature = "alloc")]
use core::cell::UnsafeCell;
use core::ptr;
#[cfg(feature = "alloc")]
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(all(target_arch = "x86_64", target_os = "none", feature = "alloc"))]
use ferrum_common::uabi::{CAP_DRV_HEAP_POOL, OP_HEAP_ALLOC_PAGES};

/// Mindestgröße eines neu vom Kernel angeforderten Heap-Chunks (`16` Seiten = `64 KiB`).
pub const MIN_GROW_PAGES: usize = 16;

/// Seitengröße (`4 KiB`).
const PAGE_SIZE: usize = 4096;

/// Minimale Blockgröße inkl. Header (muss Platz für `BlockHeader` + Back-Pointer bei Over-Align bieten).
const HEADER_SIZE: usize = core::mem::size_of::<BlockHeader>();
const MIN_BLOCK_SIZE: usize = 48;

/// Header jedes zusammenhängenden Heap-Blocks (belegt oder frei).
///
/// Bei über-alignten Allokationen (`align > align_of::<BlockHeader>()`) wird unmittelbar vor dem
/// zurückgegebenen Nutzerzeiger ein `usize`-Offset zum echten `BlockHeader` abgelegt.
#[repr(C)]
struct BlockHeader {
    /// Gesamtgröße dieses Blocks in Bytes (inkl. `HEADER_SIZE`).
    size: usize,
    /// `true`, wenn der Block in der freien Liste steht.
    free: bool,
    /// Nächster freier Block (adress-sortiert aufsteigend für `O(1)`-Coalescing).
    next_free: *mut BlockHeader,
}

/// Statistik-Snapshot des Ring-3-Heaps (für Tests und Diagnose).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserHeapStats {
    pub total_bytes: usize,
    pub used_bytes: usize,
    pub free_blocks: usize,
    pub grow_calls: usize,
}

/// Kernzustand der adress-sortierten Free-List.
pub struct FreeListHeap {
    free_head: *mut BlockHeader,
    total_bytes: usize,
    used_bytes: usize,
    grow_calls: usize,
}

// SAFETY: Zugriff auf `FreeListHeap` wird durch den Spinlock in `UserHeapAllocator` serialisiert.
unsafe impl Send for FreeListHeap {}

impl Default for FreeListHeap {
    fn default() -> Self {
        Self::new()
    }
}

impl FreeListHeap {
    pub const fn new() -> Self {
        Self {
            free_head: ptr::null_mut(),
            total_bytes: 0,
            used_bytes: 0,
            grow_calls: 0,
        }
    }

    /// Fügt einen neuen, 4-KiB-alignten Speicherbereich `[base, base + len)` in die Free-List ein
    /// und verschmilzt ihn sofort mit angrenzenden freien Blöcken.
    ///
    /// # Safety
    /// `[base, base + len)` muss gültiger, exklusiv beschreibbarer Speicher sein und `len >= MIN_BLOCK_SIZE`.
    pub unsafe fn add_region(&mut self, base: *mut u8, len: usize) {
        if base.is_null() || len < MIN_BLOCK_SIZE {
            return;
        }
        let aligned_start = align_up(base as usize, core::mem::align_of::<BlockHeader>());
        let end = (base as usize).saturating_add(len);
        let usable =
            end.saturating_sub(aligned_start) & !(core::mem::align_of::<BlockHeader>() - 1);
        if usable < MIN_BLOCK_SIZE {
            return;
        }
        let hdr = aligned_start as *mut BlockHeader;
        unsafe {
            (*hdr).size = usable;
            (*hdr).free = true;
            (*hdr).next_free = ptr::null_mut();
        }
        self.total_bytes = self.total_bytes.saturating_add(usable);
        unsafe { self.insert_and_coalesce(hdr) };
    }

    /// Fügt `block` adress-sortiert in die Free-List ein und verschmilzt Vor- und Nachbarblöcke.
    unsafe fn insert_and_coalesce(&mut self, block: *mut BlockHeader) {
        unsafe {
            (*block).free = true;
        }
        let b_addr = block as usize;

        let mut prev: *mut BlockHeader = ptr::null_mut();
        let mut cur = self.free_head;
        while !cur.is_null() && (cur as usize) < b_addr {
            prev = cur;
            cur = unsafe { (*cur).next_free };
        }

        // Nachfolger-Link setzen.
        unsafe {
            (*block).next_free = cur;
        }
        if prev.is_null() {
            self.free_head = block;
        } else {
            unsafe {
                (*prev).next_free = block;
            }
        }

        // 1. Mit Nachfolger (`cur`) verschmelzen, falls physisch angrenzend.
        if !cur.is_null() {
            let b_end = b_addr + unsafe { (*block).size };
            if b_end == cur as usize {
                unsafe {
                    (*block).size += (*cur).size;
                    (*block).next_free = (*cur).next_free;
                }
            }
        }

        // 2. Mit Vorgänger (`prev`) verschmelzen, falls physisch angrenzend.
        if !prev.is_null() {
            let p_end = (prev as usize) + unsafe { (*prev).size };
            if p_end == b_addr {
                unsafe {
                    (*prev).size += (*block).size;
                    (*prev).next_free = (*block).next_free;
                }
            }
        }
    }

    /// Versucht eine Allokation aus der bestehenden Free-List ohne Grow.
    fn try_alloc_existing(&mut self, size: usize, align: usize) -> *mut u8 {
        let req_align = align.max(core::mem::align_of::<usize>());
        let req_size = size.max(1);
        let ptr_slot = core::mem::size_of::<usize>();

        let mut prev: *mut BlockHeader = ptr::null_mut();
        let mut cur = self.free_head;

        while !cur.is_null() {
            let blk_start = cur as usize;
            let blk_size = unsafe { (*cur).size };
            let blk_end = blk_start + blk_size;

            // Nutzerzeiger hinter Header + Back-Pointer-Slot alignt ausrichten.
            let min_user = blk_start + HEADER_SIZE + ptr_slot;
            let user_addr = align_up(min_user, req_align);
            let Some(user_end) = user_addr.checked_add(req_size) else {
                return ptr::null_mut();
            };
            let needed_end = align_up(user_end, core::mem::align_of::<BlockHeader>());

            if needed_end <= blk_end {
                let next = unsafe { (*cur).next_free };
                let rem = blk_end - needed_end;

                if rem >= MIN_BLOCK_SIZE {
                    // Restblock am Ende abspalten.
                    let split = needed_end as *mut BlockHeader;
                    unsafe {
                        (*split).size = rem;
                        (*split).free = true;
                        (*split).next_free = next;
                        (*cur).size = needed_end - blk_start;
                    }
                    if prev.is_null() {
                        self.free_head = split;
                    } else {
                        unsafe {
                            (*prev).next_free = split;
                        }
                    }
                } else if prev.is_null() {
                    self.free_head = next;
                } else {
                    unsafe {
                        (*prev).next_free = next;
                    }
                }

                unsafe {
                    (*cur).free = false;
                    (*cur).next_free = ptr::null_mut();
                    // Back-Pointer auf den BlockHeader direkt vor `user_addr` ablegen.
                    let back_ptr = (user_addr - ptr_slot) as *mut usize;
                    back_ptr.write(blk_start);
                }
                self.used_bytes = self.used_bytes.saturating_add(unsafe { (*cur).size });
                return user_addr as *mut u8;
            }

            prev = cur;
            cur = unsafe { (*cur).next_free };
        }
        ptr::null_mut()
    }

    /// Alloziert Speicher; ruft bei Platzmangel `grow_fn(pages)` für neue 4-KiB-Seiten auf.
    pub fn alloc_with<F>(&mut self, size: usize, align: usize, mut grow_fn: F) -> *mut u8
    where
        F: FnMut(usize) -> Option<(*mut u8, usize)>,
    {
        if size == 0 {
            return align.max(1) as *mut u8;
        }
        let p = self.try_alloc_existing(size, align);
        if !p.is_null() {
            return p;
        }

        // Genug Seiten für Header + Alignment-Padding + Nutzlast anfordern.
        let overhead = HEADER_SIZE + core::mem::size_of::<usize>() + align.max(16) + MIN_BLOCK_SIZE;
        let Some(total_need) = size.checked_add(overhead) else {
            return ptr::null_mut();
        };
        let pages = total_need.div_ceil(PAGE_SIZE).max(MIN_GROW_PAGES);
        let Some((base, bytes)) = grow_fn(pages) else {
            return ptr::null_mut();
        };
        self.grow_calls = self.grow_calls.saturating_add(1);
        unsafe { self.add_region(base, bytes) };
        self.try_alloc_existing(size, align)
    }

    /// Gibt einen zuvor über [`Self::alloc_with`] bezogenen Zeiger frei und verschmilzt Nachbarn.
    ///
    /// # Safety
    /// `ptr` muss von dieser Instanz stammen und darf nicht doppelt freigegeben werden.
    pub unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize) {
        if ptr.is_null() || size == 0 {
            return;
        }
        let back_ptr = (ptr as usize - core::mem::size_of::<usize>()) as *const usize;
        let hdr = unsafe { back_ptr.read() } as *mut BlockHeader;
        if hdr.is_null() {
            return;
        }
        let blk_size = unsafe { (*hdr).size };
        self.used_bytes = self.used_bytes.saturating_sub(blk_size);
        unsafe { self.insert_and_coalesce(hdr) };
    }

    /// Vergrößert oder verkleinert einen bestehenden Block (In-Place-Fastpath + Fallback).
    ///
    /// # Safety
    /// `ptr` muss von dieser Instanz mit `old_size`/`align` alloziert worden sein.
    pub unsafe fn realloc_with<F>(
        &mut self,
        ptr: *mut u8,
        old_size: usize,
        align: usize,
        new_size: usize,
        grow_fn: F,
    ) -> *mut u8
    where
        F: FnMut(usize) -> Option<(*mut u8, usize)>,
    {
        if ptr.is_null() || old_size == 0 {
            return self.alloc_with(new_size, align, grow_fn);
        }
        if new_size == 0 {
            unsafe { self.dealloc(ptr, old_size) };
            return align.max(1) as *mut u8;
        }

        let back_ptr = (ptr as usize - core::mem::size_of::<usize>()) as *const usize;
        let hdr = unsafe { back_ptr.read() } as *mut BlockHeader;
        let blk_start = hdr as usize;
        let blk_size = unsafe { (*hdr).size };
        let blk_end = blk_start + blk_size;
        let avail_from_user = blk_end.saturating_sub(ptr as usize);

        // Passt bereits in den aktuellen Block? -> In-Place ohne Kopie!
        if new_size <= avail_from_user {
            return ptr;
        }

        // Standard-Fallback: neuen Block allozieren, Daten kopieren, alten Block freigeben.
        let new_ptr = self.alloc_with(new_size, align, grow_fn);
        if !new_ptr.is_null() {
            unsafe {
                ptr::copy_nonoverlapping(ptr, new_ptr, old_size.min(new_size));
                self.dealloc(ptr, old_size);
            }
        }
        new_ptr
    }

    pub fn stats(&self) -> UserHeapStats {
        let mut free_blocks = 0usize;
        let mut cur = self.free_head;
        while !cur.is_null() {
            free_blocks += 1;
            cur = unsafe { (*cur).next_free };
        }
        UserHeapStats {
            total_bytes: self.total_bytes,
            used_bytes: self.used_bytes,
            free_blocks,
            grow_calls: self.grow_calls,
        }
    }
}

#[inline]
const fn align_up(addr: usize, align: usize) -> usize {
    let a = if align == 0 { 1 } else { align };
    let rem = addr % a;
    if rem == 0 {
        addr
    } else {
        addr.saturating_add(a - rem)
    }
}

/// Fordert über `CAP_DRV_HEAP_POOL` (`OP_HEAP_ALLOC_PAGES`) neue anonyme RW+NX-Seiten vom Kernel an.
#[cfg(all(target_arch = "x86_64", target_os = "none", feature = "alloc"))]
fn kernel_grow_heap(pages: usize) -> Option<(*mut u8, usize)> {
    let rep = crate::syscall::sys_call_words(
        CAP_DRV_HEAP_POOL,
        OP_HEAP_ALLOC_PAGES,
        [pages as u64, 0, 0, 0, 0],
    );
    if rep.status != 0 || rep.words[0] == 0 || rep.words[1] == 0 {
        return None;
    }
    Some((rep.words[0] as *mut u8, (rep.words[1] as usize) * PAGE_SIZE))
}

#[cfg(all(
    not(all(target_arch = "x86_64", target_os = "none")),
    feature = "alloc"
))]
fn kernel_grow_heap(_pages: usize) -> Option<(*mut u8, usize)> {
    None
}

/// Thread-/IRQ-sicherer `#[global_allocator]`-Wrapper um [`FreeListHeap`].
#[cfg(feature = "alloc")]
pub struct UserGlobalAllocator {
    lock: AtomicBool,
    heap: UnsafeCell<FreeListHeap>,
}

#[cfg(feature = "alloc")]
unsafe impl Sync for UserGlobalAllocator {}

#[cfg(feature = "alloc")]
impl Default for UserGlobalAllocator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "alloc")]
impl UserGlobalAllocator {
    pub const fn new() -> Self {
        Self {
            lock: AtomicBool::new(false),
            heap: UnsafeCell::new(FreeListHeap::new()),
        }
    }

    #[inline]
    fn with_lock<R>(&self, f: impl FnOnce(&mut FreeListHeap) -> R) -> R {
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        let res = f(unsafe { &mut *self.heap.get() });
        self.lock.store(false, Ordering::Release);
        res
    }

    pub fn stats(&self) -> UserHeapStats {
        self.with_lock(|h| h.stats())
    }
}

#[cfg(feature = "alloc")]
unsafe impl GlobalAlloc for UserGlobalAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with_lock(|h| h.alloc_with(layout.size(), layout.align(), kernel_grow_heap))
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.with_lock(|h| unsafe { h.dealloc(ptr, layout.size()) })
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        self.with_lock(|h| unsafe {
            h.realloc_with(
                ptr,
                layout.size(),
                layout.align(),
                new_size,
                kernel_grow_heap,
            )
        })
    }
}

/// Aktiver `#[global_allocator]` für Bare-Metal Ring-3-Treiber-ELFs (bei Feature `alloc`).
#[cfg(all(target_arch = "x86_64", target_os = "none", feature = "alloc"))]
#[global_allocator]
pub static USER_GLOBAL_ALLOCATOR: UserGlobalAllocator = UserGlobalAllocator::new();

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct Page4K([u8; PAGE_SIZE]);

    struct MockArena {
        pages: std::boxed::Box<[Page4K]>,
        next_page: usize,
    }

    impl MockArena {
        fn new(page_count: usize) -> Self {
            Self {
                pages: std::vec![Page4K([0; PAGE_SIZE]); page_count].into_boxed_slice(),
                next_page: 0,
            }
        }

        fn grow(&mut self, pages: usize) -> Option<(*mut u8, usize)> {
            if self.next_page + pages > self.pages.len() {
                return None;
            }
            let ptr = self.pages[self.next_page].0.as_mut_ptr();
            self.next_page += pages;
            Some((ptr, pages * PAGE_SIZE))
        }
    }

    #[test]
    fn alloc_realloc_free_and_coalesce_without_fragmentation() {
        let mut arena = MockArena::new(64);
        let mut heap = FreeListHeap::new();

        // 1. Viele kleine und mittlere Blöcke allozieren, füllen und in gemischter Reihenfolge freigeben.
        let mut ptrs: Vec<(*mut u8, usize)> = Vec::new();
        for i in 0..120usize {
            let sz = 24 + (i % 17) * 37;
            let align = if i % 5 == 0 { 64 } else { 8 };
            let p = heap.alloc_with(sz, align, |n| arena.grow(n));
            assert!(!p.is_null(), "alloc #{i} failed");
            assert_eq!((p as usize) % align, 0);
            unsafe {
                ptr::write_bytes(p, (i & 0xFF) as u8, sz);
            }
            ptrs.push((p, sz));
        }
        assert!(heap.stats().used_bytes > 0);

        // 2. Gerade Indizes freigeben, dann ungerade -> Coalescing muss alles zu 1 Block verschmelzen!
        for i in (0..ptrs.len()).step_by(2) {
            unsafe { heap.dealloc(ptrs[i].0, ptrs[i].1) };
        }
        for i in (1..ptrs.len()).step_by(2) {
            unsafe { heap.dealloc(ptrs[i].0, ptrs[i].1) };
        }
        let st = heap.stats();
        assert_eq!(st.used_bytes, 0);
        assert_eq!(
            st.free_blocks, 1,
            "Coalescing muss angrenzende Bloecke zu 1 freiem Block vereinen"
        );

        // 3. Realloc-Kette (wie Vec::push / String::push_str) prüfen inkl. Datenerhalt.
        let mut cur_sz = 32usize;
        let mut p = heap.alloc_with(cur_sz, 8, |n| arena.grow(n));
        assert!(!p.is_null());
        unsafe {
            for b in 0..cur_sz {
                *p.add(b) = (b as u8).wrapping_mul(3).wrapping_add(7);
            }
        }
        for next_sz in [64usize, 256, 2048, 12_000, 1024] {
            let new_p = unsafe { heap.realloc_with(p, cur_sz, 8, next_sz, |n| arena.grow(n)) };
            assert!(!new_p.is_null());
            let check_len = cur_sz.min(next_sz);
            unsafe {
                for b in 0..check_len {
                    assert_eq!(*new_p.add(b), (b as u8).wrapping_mul(3).wrapping_add(7));
                }
                for b in check_len..next_sz {
                    *new_p.add(b) = (b as u8).wrapping_mul(3).wrapping_add(7);
                }
            }
            p = new_p;
            cur_sz = next_sz;
        }
        unsafe { heap.dealloc(p, cur_sz) };
        assert_eq!(heap.stats().used_bytes, 0);
        assert_eq!(heap.stats().free_blocks, 1);

        // 4. 4096-Byte-Alignment-Test + OOM-Rückgabe (`null_mut()`).
        let page_aligned = heap.alloc_with(4096, 4096, |n| arena.grow(n));
        assert!(!page_aligned.is_null());
        assert_eq!((page_aligned as usize) % 4096, 0);
        unsafe { heap.dealloc(page_aligned, 4096) };

        let oom = heap.alloc_with(1024 * 1024 * 64, 8, |n| arena.grow(n));
        assert!(oom.is_null());
    }
}
