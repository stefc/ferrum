//! Zoned Binary Buddy Frame-Allocator nach Linux-Kernel-Vorbild (`page_alloc`).
//!
//! Verwaltet physische 4-KiB-Seiten in zwei Zonen:
//! - [`ZoneId::Dma32`]: `< 4 GiB` (`0x0001_0000..0x1_0000_0000`) für 32-Bit-PCI-DMA
//!   (und Fallback auf Systemen mit `<= 2 GiB` RAM wie QEMU).
//! - [`ZoneId::Normal`]: `>= 4 GiB` (bevorzugt für Heap, Page-Tables & große Puffer
//!   auf 8-/16-GiB-MacBooks wie A1278, A1425, A1502).
//!
//! Invariante für $O(1)$-Coalescing:
//! - Die kompakte State-Bitmap (`1 Bit pro 4-KiB-PFN`) ist **ausschließlich** für
//!   derzeit freie Block-Köpfe gesetzt.
//! - Beim Freigeben von `(pfn, order)` wird nur dann verschmolzen, wenn der Buddy
//!   `pfn ^ (1 << order)` in derselben Zone liegt, sein Bitmap-Bit gesetzt ist **und**
//!   sein [`FreeBlockHeader`] exakt `magic`, `zone` und `order` bestätigt.

/// Basis-Seitengröße in Bytes (`4 KiB`).
pub const PAGE_SIZE: usize = 4096;
/// Shift für `PAGE_SIZE` (`12`).
pub const PAGE_SHIFT: u32 = 12;
/// Maximale Buddy-Order (`12` => `16 MiB` zusammenhängend für Retina-Sprite-Planes).
pub const MAX_ORDER: usize = 12;
/// Anzahl der Order-Buckets (`0..=12`).
pub const NUM_ORDERS: usize = MAX_ORDER + 1;
/// Obergrenze der `ZoneDma32` (`4 GiB`).
pub const DMA32_LIMIT: u64 = 0x1_0000_0000;
/// PFN-Grenze zwischen `Dma32` und `Normal` (exakt teilbar durch `1 << MAX_ORDER`).
pub const DMA32_LIMIT_PFN: u32 = (DMA32_LIMIT / PAGE_SIZE as u64) as u32;
// Compile-Time-Garantie: kein 16-MiB-Buddy-Block überschreitet die 4-GiB-Zonengrenze.
const _: () = assert!((DMA32_LIMIT_PFN as usize).is_multiple_of(1usize << MAX_ORDER));
/// Niedrigste verwaltbare physische Adresse (`64 KiB`, schützt Null-Page & Real-Mode-IVT).
pub const MIN_USABLE_PHYS: u64 = 0x0001_0000;
/// Deckel für verwalteten physischen RAM (`64 GiB`, passt zu Ivy-Bridge-`MAXPHYADDR=36`).
pub const MAX_MANAGED_PHYS_DEFAULT: u64 = 64 * 1024 * 1024 * 1024;

const INVALID_PFN: u32 = u32::MAX;
const FREE_BLOCK_MAGIC: u16 = 0xB0DD;

/// Speicherzone eines physischen Frames.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneId {
    Dma32 = 0,
    Normal = 1,
}

/// Allokations-Strategie für die Zonenauswahl.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZonePolicy {
    /// Ausschließlich `< 4 GiB` (geeignet für 32-Bit-DMA).
    Dma32Only,
    /// Bevorzugt `>= 4 GiB` (`Normal`), fällt bei Bedarf auf `Dma32` zurück.
    NormalPreferred,
}

/// Physisches Adressintervall `[start, end)` (Bytes, exklusives Ende).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysRegion {
    pub start: u64,
    pub end: u64,
}

impl PhysRegion {
    pub const fn new(start: u64, end: u64) -> Self {
        Self { start, end }
    }

    pub const fn from_start_len(start: u64, len: u64) -> Self {
        Self {
            start,
            end: start.saturating_add(len),
        }
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.end <= self.start
    }

    /// Rundet nach innen auf 4-KiB-Grenzen (sicher für freie RAM-Regionen).
    #[inline]
    pub const fn align_inward_page(self) -> Self {
        let s = self.start.saturating_add(PAGE_SIZE as u64 - 1) & !(PAGE_SIZE as u64 - 1);
        let e = self.end & !(PAGE_SIZE as u64 - 1);
        if e <= s {
            Self { start: 0, end: 0 }
        } else {
            Self { start: s, end: e }
        }
    }

    /// Rundet nach außen auf 4-KiB-Grenzen (sicher für Schutz-/Ausschlussregionen).
    #[inline]
    pub const fn align_outward_page(self) -> Self {
        let s = self.start & !(PAGE_SIZE as u64 - 1);
        let e = self.end.saturating_add(PAGE_SIZE as u64 - 1) & !(PAGE_SIZE as u64 - 1);
        if e <= s {
            Self { start: 0, end: 0 }
        } else {
            Self { start: s, end: e }
        }
    }
}

/// Intrusiver 16-Byte-Listenkopf am Anfang jedes freien Buddy-Blocks.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct FreeBlockHeader {
    prev_pfn: u32,
    next_pfn: u32,
    order: u8,
    zone: u8,
    magic: u16,
}

/// Live-Statistik des Zoned Binary Buddy Allocators.
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct BuddyStats {
    pub initialized: bool,
    pub max_pfn: u32,
    pub bitmap_bytes: usize,
    pub dma32_total_pages: u64,
    pub dma32_free_pages: u64,
    pub normal_total_pages: u64,
    pub normal_free_pages: u64,
    pub order_free_blocks: [u32; NUM_ORDERS],
    pub splits: u64,
    pub merges: u64,
    pub page_allocs: u64,
    pub page_frees: u64,
    pub reclaimed_acpi_pages: u64,
}

impl BuddyStats {
    #[inline]
    pub const fn total_pages(&self) -> u64 {
        self.dma32_total_pages + self.normal_total_pages
    }

    #[inline]
    pub const fn free_pages(&self) -> u64 {
        self.dma32_free_pages + self.normal_free_pages
    }

    #[inline]
    pub const fn pages_to_mib(pages: u64) -> u64 {
        pages / 256
    }
}

/// Zustand einer einzelnen Speicherzone (`Dma32` oder `Normal`).
#[derive(Clone, Copy, Debug)]
struct ZoneState {
    free_heads: [u32; NUM_ORDERS],
    free_counts: [u32; NUM_ORDERS],
    total_pages: u64,
    free_pages: u64,
}

impl ZoneState {
    const fn empty() -> Self {
        Self {
            free_heads: [INVALID_PFN; NUM_ORDERS],
            free_counts: [0; NUM_ORDERS],
            total_pages: 0,
            free_pages: 0,
        }
    }
}

/// Zoned Binary Buddy Frame-Allocator (0 Bytes Heap, nur 1 Bit/PFN State-Bitmap).
pub struct BuddyAllocator {
    initialized: bool,
    /// Auf Bare-Metal `0` (1:1 Identity-Map); in Host-Tests Basis der Test-Arena.
    virt_base: usize,
    /// Höchster verwalteter PFN (exklusiv).
    max_pfn: u32,
    /// Basis-Adresse der `free_head`-Bitmap (1 Bit je PFN).
    bitmap_ptr: *mut u8,
    bitmap_bytes: usize,
    zones: [ZoneState; 2],
    splits: u64,
    merges: u64,
    page_allocs: u64,
    page_frees: u64,
    reclaimed_acpi_pages: u64,
}

// SAFETY: Zugriff wird ausschließlich über `IrqSpinLock<BuddyAllocator>` serialisiert.
unsafe impl Send for BuddyAllocator {}

impl BuddyAllocator {
    pub const fn empty() -> Self {
        Self {
            initialized: false,
            virt_base: 0,
            max_pfn: 0,
            bitmap_ptr: core::ptr::null_mut(),
            bitmap_bytes: 0,
            zones: [ZoneState::empty(), ZoneState::empty()],
            splits: 0,
            merges: 0,
            page_allocs: 0,
            page_frees: 0,
            reclaimed_acpi_pages: 0,
        }
    }

    #[inline]
    #[allow(dead_code)]
    pub const fn is_initialized(&self) -> bool {
        self.initialized
    }

    #[inline]
    pub const fn zone_of_pfn(pfn: u32) -> ZoneId {
        if pfn < DMA32_LIMIT_PFN {
            ZoneId::Dma32
        } else {
            ZoneId::Normal
        }
    }

    #[inline]
    fn pfn_to_ptr(&self, pfn: u32) -> *mut u8 {
        let offset = (pfn as usize) << PAGE_SHIFT;
        (self.virt_base.wrapping_add(offset)) as *mut u8
    }

    #[inline]
    fn header_ptr(&self, pfn: u32) -> *mut FreeBlockHeader {
        self.pfn_to_ptr(pfn) as *mut FreeBlockHeader
    }

    #[inline]
    fn bitmap_get(&self, pfn: u32) -> bool {
        if pfn >= self.max_pfn || self.bitmap_ptr.is_null() {
            return false;
        }
        let byte_idx = (pfn >> 3) as usize;
        let bit_mask = 1u8 << (pfn & 7);
        unsafe { (*self.bitmap_ptr.add(byte_idx) & bit_mask) != 0 }
    }

    #[inline]
    fn bitmap_set(&mut self, pfn: u32, val: bool) {
        if pfn >= self.max_pfn || self.bitmap_ptr.is_null() {
            return;
        }
        let byte_idx = (pfn >> 3) as usize;
        let bit_mask = 1u8 << (pfn & 7);
        unsafe {
            let slot = self.bitmap_ptr.add(byte_idx);
            if val {
                *slot |= bit_mask;
            } else {
                *slot &= !bit_mask;
            }
        }
    }

    #[inline]
    fn push_free(&mut self, zone: ZoneId, pfn: u32, order: usize) {
        debug_assert!(order <= MAX_ORDER);
        debug_assert_eq!(Self::zone_of_pfn(pfn), zone);
        let z = zone as usize;
        let old_head = self.zones[z].free_heads[order];
        unsafe {
            let hdr = self.header_ptr(pfn);
            hdr.write(FreeBlockHeader {
                prev_pfn: INVALID_PFN,
                next_pfn: old_head,
                order: order as u8,
                zone: z as u8,
                magic: FREE_BLOCK_MAGIC,
            });
            if old_head != INVALID_PFN {
                (*self.header_ptr(old_head)).prev_pfn = pfn;
            }
        }
        self.zones[z].free_heads[order] = pfn;
        self.zones[z].free_counts[order] = self.zones[z].free_counts[order].saturating_add(1);
        self.zones[z].free_pages = self.zones[z].free_pages.saturating_add(1u64 << order);
        self.bitmap_set(pfn, true);
    }

    #[inline]
    fn pop_free_head(&mut self, zone: ZoneId, order: usize) -> Option<u32> {
        let z = zone as usize;
        let pfn = self.zones[z].free_heads[order];
        if pfn == INVALID_PFN {
            return None;
        }
        let hdr = unsafe { *self.header_ptr(pfn) };
        assert_eq!(
            hdr.magic, FREE_BLOCK_MAGIC,
            "buddy: corrupted free list head magic"
        );
        let next = hdr.next_pfn;
        self.zones[z].free_heads[order] = next;
        if next != INVALID_PFN {
            unsafe { (*self.header_ptr(next)).prev_pfn = INVALID_PFN };
        }
        self.zones[z].free_counts[order] = self.zones[z].free_counts[order].saturating_sub(1);
        self.zones[z].free_pages = self.zones[z].free_pages.saturating_sub(1u64 << order);
        self.bitmap_set(pfn, false);
        unsafe {
            (*self.header_ptr(pfn)).magic = 0;
        }
        Some(pfn)
    }

    #[inline]
    fn remove_free(&mut self, zone: ZoneId, pfn: u32, order: usize) {
        let z = zone as usize;
        let hdr = unsafe { *self.header_ptr(pfn) };
        assert_eq!(
            hdr.magic, FREE_BLOCK_MAGIC,
            "buddy: corrupted free block magic on unlink"
        );
        if hdr.prev_pfn != INVALID_PFN {
            unsafe { (*self.header_ptr(hdr.prev_pfn)).next_pfn = hdr.next_pfn };
        } else {
            self.zones[z].free_heads[order] = hdr.next_pfn;
        }
        if hdr.next_pfn != INVALID_PFN {
            unsafe { (*self.header_ptr(hdr.next_pfn)).prev_pfn = hdr.prev_pfn };
        }
        self.zones[z].free_counts[order] = self.zones[z].free_counts[order].saturating_sub(1);
        self.zones[z].free_pages = self.zones[z].free_pages.saturating_sub(1u64 << order);
        self.bitmap_set(pfn, false);
        unsafe {
            (*self.header_ptr(pfn)).magic = 0;
        }
    }

    /// Initialisiert den Buddy-Allocator direkt aus freien RAM-Regionen und Ausschlüssen.
    ///
    /// Reserviert die benötigte `free_head`-Bitmap dynamisch in einer freien Region
    /// unterhalb von `DMA32_LIMIT` (bevorzugt `Dma32`, damit sie sofort im 1:1-RAM liegt).
    ///
    /// # Safety
    /// Alle als `free_ranges` übergebenen Intervalle (abzüglich `exclusions`) müssen
    /// exklusiv dem Kernel gehören und über `virt_base + phys` beschreibbar sein.
    pub unsafe fn init_with_base(
        &mut self,
        virt_base: usize,
        free_ranges: &[PhysRegion],
        exclusions: &[PhysRegion],
        max_phys_limit: u64,
    ) -> bool {
        *self = Self::empty();
        self.virt_base = virt_base;

        let cap = max_phys_limit.min(MAX_MANAGED_PHYS_DEFAULT);
        let mut max_end = 0u64;
        for r in free_ranges {
            let aligned = r.align_inward_page();
            if aligned.is_empty() {
                continue;
            }
            let clamped_end = aligned.end.min(cap);
            if clamped_end > aligned.start && clamped_end > max_end {
                max_end = clamped_end;
            }
        }
        if max_end <= MIN_USABLE_PHYS {
            return false;
        }

        let max_pfn = (max_end / PAGE_SIZE as u64).min(u32::MAX as u64 - 1) as u32;
        let bitmap_bytes = (max_pfn as usize).div_ceil(8);
        let bitmap_aligned_bytes = bitmap_bytes.div_ceil(PAGE_SIZE) * PAGE_SIZE;

        // Bitmap-Speicher aus den freien Regionen abzüglich aller Exclusions wählen.
        let mut bitmap_phys: Option<u64> = None;
        for r in free_ranges {
            let clamped = PhysRegion::new(r.start.max(MIN_USABLE_PHYS), r.end.min(max_end))
                .align_inward_page();
            if clamped.is_empty() {
                continue;
            }
            if let Some(found) =
                find_unexcluded_slot(clamped, exclusions, bitmap_aligned_bytes as u64)
            {
                bitmap_phys = Some(found);
                // Bevorzuge `< 4 GiB` wenn möglich.
                if found < DMA32_LIMIT {
                    break;
                }
            }
        }
        let Some(bm_phys) = bitmap_phys else {
            return false;
        };
        let bm_region = PhysRegion::from_start_len(bm_phys, bitmap_aligned_bytes as u64);
        let bm_ptr = (virt_base.wrapping_add(bm_phys as usize)) as *mut u8;
        unsafe {
            core::ptr::write_bytes(bm_ptr, 0, bitmap_aligned_bytes);
        }

        self.max_pfn = max_pfn;
        self.bitmap_ptr = bm_ptr;
        self.bitmap_bytes = bitmap_aligned_bytes;

        // Alle freien Regionen nach Abzug sämtlicher Exclusions + Bitmap einspeisen.
        for r in free_ranges {
            let clamped = PhysRegion::new(r.start.max(MIN_USABLE_PHYS), r.end.min(max_end))
                .align_inward_page();
            if clamped.is_empty() {
                continue;
            }
            self.ingest_subrange_minus_exclusions(clamped, exclusions, bm_region);
        }

        self.initialized = true;
        self.zones[0].total_pages + self.zones[1].total_pages > 0
    }

    fn ingest_subrange_minus_exclusions(
        &mut self,
        region: PhysRegion,
        exclusions: &[PhysRegion],
        bitmap_region: PhysRegion,
    ) {
        let mut cursor = region.start;
        while cursor < region.end {
            // Finde das früheste Ausschlussintervall, das `[cursor, region.end)` überlappt.
            let mut next_block_start = region.end;
            let mut next_block_end = region.end;

            for ex in exclusions.iter().chain(core::iter::once(&bitmap_region)) {
                let ex_a = ex.align_outward_page();
                if ex_a.is_empty() || ex_a.end <= cursor || ex_a.start >= region.end {
                    continue;
                }
                if ex_a.start <= cursor {
                    // `cursor` liegt mitten im Ausschlussbereich → direkt darüber springen.
                    cursor = ex_a.end;
                    next_block_start = region.start; // Re-Scan-Marker
                    break;
                }
                if ex_a.start < next_block_start {
                    next_block_start = ex_a.start;
                    next_block_end = ex_a.end;
                }
            }
            if next_block_start == region.start {
                continue;
            }
            if next_block_start > cursor {
                self.add_free_aligned_interval(cursor, next_block_start);
            }
            cursor = next_block_end.max(next_block_start);
        }
    }

    fn add_free_aligned_interval(&mut self, start_phys: u64, end_phys: u64) {
        let mut pfn = (start_phys / PAGE_SIZE as u64) as u32;
        let end_pfn = (end_phys / PAGE_SIZE as u64) as u32;
        while pfn < end_pfn {
            let zone = Self::zone_of_pfn(pfn);
            let zone_end = if zone == ZoneId::Dma32 {
                end_pfn.min(DMA32_LIMIT_PFN)
            } else {
                end_pfn
            };
            let rem = zone_end - pfn;
            // Größte Order wählen, die sowohl `pfn`-aligned ist als auch in `rem` passt.
            let mut order = MAX_ORDER;
            while order > 0 {
                let block_pages = 1u32 << order;
                if (pfn & (block_pages - 1)) == 0 && block_pages <= rem {
                    break;
                }
                order -= 1;
            }
            let pages = 1u64 << order;
            self.zones[zone as usize].total_pages =
                self.zones[zone as usize].total_pages.saturating_add(pages);
            self.push_free(zone, pfn, order);
            pfn += pages as u32;
        }
    }

    /// Alloziert `2^order` zusammenhängende 4-KiB-Seiten und liefert die physische Basisadresse.
    pub fn alloc_order(&mut self, order: usize, policy: ZonePolicy) -> Option<u64> {
        if !self.initialized || order > MAX_ORDER {
            return None;
        }
        let found = match policy {
            ZonePolicy::Dma32Only => self.alloc_order_in_zone(ZoneId::Dma32, order),
            ZonePolicy::NormalPreferred => self
                .alloc_order_in_zone(ZoneId::Normal, order)
                .or_else(|| self.alloc_order_in_zone(ZoneId::Dma32, order)),
        };
        if found.is_some() {
            self.page_allocs = self.page_allocs.saturating_add(1);
        }
        found
    }

    fn alloc_order_in_zone(&mut self, zone: ZoneId, req_order: usize) -> Option<u64> {
        let mut cur_order = req_order;
        let pfn = loop {
            if let Some(p) = self.pop_free_head(zone, cur_order) {
                break p;
            }
            if cur_order >= MAX_ORDER {
                return None;
            }
            cur_order += 1;
        };

        // Höheren Block iterativ halbieren und die oberen Hälften zurücklegen.
        while cur_order > req_order {
            cur_order -= 1;
            let buddy_pfn = pfn + (1u32 << cur_order);
            self.push_free(zone, buddy_pfn, cur_order);
            self.splits = self.splits.saturating_add(1);
        }

        Some((pfn as u64) << PAGE_SHIFT)
    }

    /// Gibt einen zuvor per [`Self::alloc_order`] erhaltenen Block frei und verschmilzt Buddies.
    pub fn free_order(&mut self, phys: u64, mut order: usize) {
        if !self.initialized {
            return;
        }
        assert!(order <= MAX_ORDER, "buddy: invalid order");
        assert!(
            (phys & (PAGE_SIZE as u64 - 1)) == 0,
            "buddy: unaligned physical address"
        );
        let mut pfn = (phys >> PAGE_SHIFT) as u32;
        assert!(pfn < self.max_pfn, "buddy: pfn out of range");
        assert!(
            ((pfn as usize) & ((1usize << order) - 1)) == 0,
            "buddy: misaligned order block"
        );
        assert!(!self.bitmap_get(pfn), "buddy: double free detected");
        let zone = Self::zone_of_pfn(pfn);
        self.page_frees = self.page_frees.saturating_add(1);

        while order < MAX_ORDER {
            let buddy_pfn = pfn ^ (1u32 << order);
            if buddy_pfn >= self.max_pfn || Self::zone_of_pfn(buddy_pfn) != zone {
                break;
            }
            if !self.bitmap_get(buddy_pfn) {
                break;
            }
            let buddy_hdr = unsafe { *self.header_ptr(buddy_pfn) };
            if buddy_hdr.magic != FREE_BLOCK_MAGIC
                || buddy_hdr.order as usize != order
                || buddy_hdr.zone != zone as u8
            {
                break;
            }
            self.remove_free(zone, buddy_pfn, order);
            pfn = pfn.min(buddy_pfn);
            order += 1;
            self.merges = self.merges.saturating_add(1);
        }

        self.push_free(zone, pfn, order);
    }

    /// Führt nachträglich freigegebene physische Seiten (z. B. `EfiACPIReclaimMemory`
    /// oder `EfiLoader*`/`EfiBootServices*`) nach Ausschluss aller `exclusions` sicher
    /// den Zonen `Dma32`/`Normal` zu (nutzt bestehendes $O(1)$-Coalescing über
    /// `free_order(page_phys, 0)`).
    ///
    /// Seiten unterhalb von `MIN_USABLE_PHYS` oder ab `self.max_pfn` (außerhalb der
    /// initialisierten Buddy-State-Bitmap) werden sicher übersprungen.
    #[allow(dead_code)]
    pub fn reclaim_region(&mut self, region: PhysRegion, exclusions: &[PhysRegion]) -> u64 {
        self.reclaim_region_with_options(region, exclusions, false, true)
    }

    /// Erweiterte Variante von [`Self::reclaim_region`] mit optionalem Nullen
    /// jeder neu gewonnenen Seite (für `heap-zero-on-free`) und getrennter
    /// Zählung für ACPI- vs. allgemeine Boot-Reclaims.
    #[allow(dead_code)]
    pub fn reclaim_region_with_options(
        &mut self,
        region: PhysRegion,
        exclusions: &[PhysRegion],
        zero_pages: bool,
        count_as_acpi: bool,
    ) -> u64 {
        if !self.initialized {
            return 0;
        }
        let max_phys = (self.max_pfn as u64) << PAGE_SHIFT;
        let clamped = PhysRegion::new(region.start.max(MIN_USABLE_PHYS), region.end.min(max_phys))
            .align_inward_page();
        if clamped.is_empty() {
            return 0;
        }

        let mut reclaimed = 0u64;
        let mut phys = clamped.start;
        while phys < clamped.end {
            let page_end = phys.saturating_add(PAGE_SIZE as u64);
            let mut excluded = false;
            for ex in exclusions {
                let ex_a = ex.align_outward_page();
                if !ex_a.is_empty() && ex_a.start < page_end && ex_a.end > phys {
                    excluded = true;
                    phys = ex_a.end.max(page_end);
                    break;
                }
            }
            if excluded {
                continue;
            }
            let pfn = (phys >> PAGE_SHIFT) as u32;
            if pfn < self.max_pfn && !self.bitmap_get(pfn) {
                if zero_pages {
                    // Über `pfn_to_ptr` nullen, damit es sowohl auf 1:1-Bare-Metal
                    // als auch in verschobenen Host-Test-Arenen sicher funktioniert.
                    unsafe {
                        core::ptr::write_bytes(self.pfn_to_ptr(pfn), 0, PAGE_SIZE);
                    }
                }
                let zone = Self::zone_of_pfn(pfn) as usize;
                self.zones[zone].total_pages = self.zones[zone].total_pages.saturating_add(1);
                self.free_order(phys, 0);
                reclaimed = reclaimed.saturating_add(1);
            }
            phys = page_end;
        }
        if count_as_acpi {
            self.reclaimed_acpi_pages = self.reclaimed_acpi_pages.saturating_add(reclaimed);
        }
        reclaimed
    }

    /// Berechnet die kleinste Buddy-Order für `pages` 4-KiB-Seiten.
    #[inline]
    pub const fn order_for_pages(pages: usize) -> Option<usize> {
        if pages == 0 {
            return Some(0);
        }
        let pow2 = pages.next_power_of_two();
        let order = pow2.trailing_zeros() as usize;
        if order <= MAX_ORDER {
            Some(order)
        } else {
            None
        }
    }

    /// Erzeugt eine Momentaufnahme aller Buddy-Zonen- und Fragmentierungs-Kennzahlen.
    pub fn stats(&self) -> BuddyStats {
        let mut order_free_blocks = [0u32; NUM_ORDERS];
        for (i, slot) in order_free_blocks.iter_mut().enumerate() {
            *slot = self.zones[0].free_counts[i].saturating_add(self.zones[1].free_counts[i]);
        }
        BuddyStats {
            initialized: self.initialized,
            max_pfn: self.max_pfn,
            bitmap_bytes: self.bitmap_bytes,
            dma32_total_pages: self.zones[0].total_pages,
            dma32_free_pages: self.zones[0].free_pages,
            normal_total_pages: self.zones[1].total_pages,
            normal_free_pages: self.zones[1].free_pages,
            order_free_blocks,
            splits: self.splits,
            merges: self.merges,
            page_allocs: self.page_allocs,
            page_frees: self.page_frees,
            reclaimed_acpi_pages: self.reclaimed_acpi_pages,
        }
    }
}

/// Sucht innerhalb `region` eine lückenlose freie Teilregion der Länge `needed_bytes`,
/// die keines der `exclusions`-Intervalle berührt.
fn find_unexcluded_slot(
    region: PhysRegion,
    exclusions: &[PhysRegion],
    needed_bytes: u64,
) -> Option<u64> {
    let mut cursor = region.start;
    while cursor.saturating_add(needed_bytes) <= region.end {
        let cand_end = cursor + needed_bytes;
        let mut bump_to = None;
        for ex in exclusions {
            let ex_a = ex.align_outward_page();
            if ex_a.is_empty() {
                continue;
            }
            if ex_a.start < cand_end && ex_a.end > cursor {
                bump_to = Some(match bump_to {
                    Some(prev) if prev > ex_a.end => prev,
                    _ => ex_a.end,
                });
            }
        }
        match bump_to {
            Some(next) => cursor = next,
            None => return Some(cursor),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(4096))]
    #[allow(dead_code)]
    struct AlignedPage([u8; PAGE_SIZE]);

    #[test]
    fn splits_and_coalesces_back_to_max_order() {
        let mut arena: alloc::vec::Vec<AlignedPage> =
            (0..1024).map(|_| AlignedPage([0u8; PAGE_SIZE])).collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        // 4 MiB = 1024 Seiten ab virtuell 0x0010_0000 in der Test-Arena (Shift um base_ptr - 0x0010_0000).
        let free = [PhysRegion::from_start_len(
            0x0010_0000,
            1024 * PAGE_SIZE as u64,
        )];
        let virt_base = base_ptr.wrapping_sub(0x0010_0000);
        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe { buddy.init_with_base(virt_base, &free, &[], DMA32_LIMIT) });
        let initial = buddy.stats().free_pages();
        assert_eq!(initial, 1023); // 1 Seite für State-Bitmap reserviert.

        let mut pages = alloc::vec::Vec::new();
        for _ in 0..64 {
            pages.push(buddy.alloc_order(0, ZonePolicy::NormalPreferred).unwrap());
        }
        assert_eq!(buddy.stats().free_pages(), initial - 64);

        for p in pages.into_iter().rev() {
            buddy.free_order(p, 0);
        }
        let after = buddy.stats();
        assert_eq!(after.free_pages(), initial);
        assert!(after.splits > 0 && after.merges > 0);
    }

    #[test]
    fn excludes_reserved_handoff_and_vt_d_regions() {
        let mut arena: alloc::vec::Vec<AlignedPage> =
            (0..256).map(|_| AlignedPage([0u8; PAGE_SIZE])).collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        let start = 0x0020_0000u64;
        let free = [PhysRegion::from_start_len(start, 256 * PAGE_SIZE as u64)];
        let kernel_ex = PhysRegion::from_start_len(start + 16 * 4096, 32 * 4096);
        let vtd_audio_ex = PhysRegion::from_start_len(start + 100 * 4096, 16 * 4096);
        let exclusions = [kernel_ex, vtd_audio_ex];

        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe {
            buddy.init_with_base(
                base_ptr.wrapping_sub(start as usize),
                &free,
                &exclusions,
                DMA32_LIMIT,
            )
        });
        while let Some(p) = buddy.alloc_order(0, ZonePolicy::Dma32Only) {
            assert!(
                p < kernel_ex.start || p >= kernel_ex.end,
                "allocated inside kernel range: 0x{p:X}"
            );
            assert!(
                p < vtd_audio_ex.start || p >= vtd_audio_ex.end,
                "allocated inside VT-d audio range: 0x{p:X}"
            );
        }
        assert_eq!(buddy.stats().free_pages(), 0);
    }

    #[test]
    fn zone_of_pfn_splits_at_4gib_boundary() {
        assert_eq!(BuddyAllocator::zone_of_pfn(0), ZoneId::Dma32);
        assert_eq!(
            BuddyAllocator::zone_of_pfn(DMA32_LIMIT_PFN - 1),
            ZoneId::Dma32
        );
        assert_eq!(BuddyAllocator::zone_of_pfn(DMA32_LIMIT_PFN), ZoneId::Normal);
        assert_eq!(DMA32_LIMIT_PFN & ((1 << MAX_ORDER) - 1), 0);
    }

    #[test]
    fn splits_and_coalesces_order_12_16mib() {
        // 4096 Seiten (16 MiB) exakt 16-MiB-aligned ab 0x0200_0000 + 1 führende Seite für Bitmap.
        let mut arena: alloc::vec::Vec<AlignedPage> =
            (0..4097).map(|_| AlignedPage([0u8; PAGE_SIZE])).collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        let start = 0x01FF_F000u64;
        let free = [PhysRegion::from_start_len(start, 4097 * PAGE_SIZE as u64)];
        let virt_base = base_ptr.wrapping_sub(start as usize);

        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe { buddy.init_with_base(virt_base, &free, &[], DMA32_LIMIT) });
        assert_eq!(buddy.stats().free_pages(), 4096);
        assert_eq!(buddy.stats().order_free_blocks[MAX_ORDER], 1);
        assert_eq!(BuddyAllocator::order_for_pages(4096), Some(MAX_ORDER));
        assert_eq!(BuddyAllocator::order_for_pages(4097), None);

        // Einen kompletten 16-MiB-Block (Order 12) allozieren und zurückgeben.
        let block = buddy
            .alloc_order(MAX_ORDER, ZonePolicy::NormalPreferred)
            .expect("order 12 block");
        assert_eq!(block, 0x0200_0000);
        assert_eq!(
            BuddyAllocator::zone_of_pfn((block >> PAGE_SHIFT) as u32),
            ZoneId::Dma32
        );
        assert_eq!(buddy.stats().free_pages(), 0);
        buddy.free_order(block, MAX_ORDER);
        assert_eq!(buddy.stats().free_pages(), 4096);
        assert_eq!(buddy.stats().order_free_blocks[MAX_ORDER], 1);

        // In zwei 8-MiB-Blöcke (Order 11) spalten und wieder auf Order 12 verschmelzen.
        let a = buddy
            .alloc_order(MAX_ORDER - 1, ZonePolicy::Dma32Only)
            .expect("first order 11");
        let b = buddy
            .alloc_order(MAX_ORDER - 1, ZonePolicy::Dma32Only)
            .expect("second order 11");
        assert_eq!(buddy.stats().free_pages(), 0);
        assert!(buddy.stats().splits >= 1);
        buddy.free_order(b, MAX_ORDER - 1);
        buddy.free_order(a, MAX_ORDER - 1);
        let after = buddy.stats();
        assert_eq!(after.free_pages(), 4096);
        assert_eq!(after.order_free_blocks[MAX_ORDER], 1);
        assert!(after.merges >= 1);
    }

    #[test]
    fn reclaim_region_respects_exclusions_and_bitmap_top() {
        let mut arena: alloc::vec::Vec<AlignedPage> =
            (0..128).map(|_| AlignedPage([0u8; PAGE_SIZE])).collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        let start = 0x0010_0000u64;
        let free = [PhysRegion::from_start_len(start, 128 * PAGE_SIZE as u64)];
        let acpi_gap = PhysRegion::from_start_len(start + 16 * 4096, 8 * 4096);

        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe {
            buddy.init_with_base(
                base_ptr.wrapping_sub(start as usize),
                &free,
                &[acpi_gap],
                DMA32_LIMIT,
            )
        });
        let before = buddy.stats();

        // Exkludierte 2-Seiten-Subregion + Bereich oberhalb max_pfn werden ignoriert.
        let inner_ex = PhysRegion::from_start_len(start + 18 * 4096, 2 * 4096);
        let reclaim_span = PhysRegion::from_start_len(start + 16 * 4096, 8 * 4096);
        let got_inner = buddy.reclaim_region(reclaim_span, &[inner_ex]);
        assert_eq!(got_inner, 6);

        let above_top = PhysRegion::from_start_len((before.max_pfn as u64) << PAGE_SHIFT, 4 * 4096);
        assert_eq!(buddy.reclaim_region(above_top, &[]), 0);

        let after = buddy.stats();
        assert_eq!(after.reclaimed_acpi_pages, 6);
        assert_eq!(after.free_pages(), before.free_pages() + 6);
        assert_eq!(after.total_pages(), before.total_pages() + 6);
        assert!(after.merges > before.merges);

        // Sicherstellen, dass keine ausgeschlossene Seite vergeben wird.
        while let Some(p) = buddy.alloc_order(0, ZonePolicy::Dma32Only) {
            assert!(
                p < inner_ex.start || p >= inner_ex.end,
                "reclaimed excluded page: 0x{p:X}"
            );
        }
    }

    #[test]
    #[should_panic(expected = "double free")]
    fn detects_double_free_and_misaligned_order() {
        let mut arena: alloc::vec::Vec<AlignedPage> =
            (0..64).map(|_| AlignedPage([0u8; PAGE_SIZE])).collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        let start = 0x0010_0000u64;
        let free = [PhysRegion::from_start_len(start, 64 * PAGE_SIZE as u64)];
        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe {
            buddy.init_with_base(
                base_ptr.wrapping_sub(start as usize),
                &free,
                &[],
                DMA32_LIMIT,
            )
        });
        let p = buddy.alloc_order(0, ZonePolicy::Dma32Only).unwrap();
        buddy.free_order(p, 0);
        buddy.free_order(p, 0);
    }

    #[test]
    #[should_panic(expected = "misaligned order")]
    fn rejects_misaligned_order_free() {
        let mut arena: alloc::vec::Vec<AlignedPage> =
            (0..64).map(|_| AlignedPage([0u8; PAGE_SIZE])).collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        let start = 0x0010_0000u64;
        let free = [PhysRegion::from_start_len(start, 64 * PAGE_SIZE as u64)];
        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe {
            buddy.init_with_base(
                base_ptr.wrapping_sub(start as usize),
                &free,
                &[],
                DMA32_LIMIT,
            )
        });
        let p = buddy.alloc_order(0, ZonePolicy::Dma32Only).unwrap();
        let _q = buddy.alloc_order(0, ZonePolicy::Dma32Only).unwrap();
        // Ungerader PFN ist für Order 1 (`2` Seiten) nicht ausgerichtet.
        let unaligned_p = if ((p >> PAGE_SHIFT) & 1) == 1 {
            p
        } else {
            p + PAGE_SIZE as u64
        };
        buddy.free_order(unaligned_p, 1);
    }
}
