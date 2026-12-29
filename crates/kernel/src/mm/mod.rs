//! Speicherverwaltung (Milestone 4 / Sprint 4) nach Linux-Kernel-Vorbild.
//!
//! Zweistufige Architektur ohne externe Fremd-Crates:
//! 1. **Zoned Binary Buddy Frame-Allocator** ([`buddy`]): `ZoneDma32` (`< 4 GiB`)
//!    & `ZoneNormal` (`>= 4 GiB`), Orders `0..=10` (`4 KiB .. 4 MiB`).
//! 2. **4-Level-Paging mit `IA32_PAT` Write-Combining (`WC`) & `W^X`** ([`paging`]):
//!    Dynamische `MAXPHYADDR`-Maske (`36` Bit Ivy Bridge / `39` Bit Broadwell),
//!    2-MiB-HugePages für RAM, `PAT PA4 = WC` für den GOP-Framebuffer, Null- &
//!    Kernel-Stack-Guard-Pages.
//! 3. **SLUB-Kernel-Heap (`#[global_allocator]`)** ([`slub`]): 11 Größenklassen
//!    (`8..2048 B`) headerfrei in $O(1)$ plus Direct-Buddy für Großobjekte.

pub mod buddy;
pub mod paging;
pub mod reclaim;
pub mod slub;
pub mod stack_probe;
pub mod sync;
pub mod vtd;

pub use paging::{kernel_virt_to_phys, DIRECT_PHYS_MAP_OFFSET, KERNEL_VIRT_OFFSET};
pub use reclaim::ReclaimStats;
pub use stack_probe::StackWatermark;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ferrum_common::BootInfo;

use buddy::{BuddyAllocator, BuddyStats, ZonePolicy};
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use buddy::{PhysRegion, PAGE_SIZE};
use paging::PagingStats;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use paging::{
    detect_max_phys_bits, phys_addr_mask, CacheMode, KernelLayout, PageTableBuilder, PTE_GLOBAL,
    PTE_NX, PTE_PRESENT, PTE_WRITABLE,
};
use slub::{SlubStats, SLUB_ALLOC};
use sync::IrqSpinLock;

/// Globaler physischer Zoned Binary Buddy Frame-Allocator.
pub static BUDDY_ALLOC: IrqSpinLock<BuddyAllocator> = IrqSpinLock::new(BuddyAllocator::empty());

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[global_allocator]
static GLOBAL_ALLOC: slub::KernelGlobalAlloc = slub::KernelGlobalAlloc;

static PAGING_STATS: IrqSpinLock<PagingStats> = IrqSpinLock::new(PagingStats {
    active: false,
    cr3: 0,
    max_phys_bits: 36,
    mapped_2m_pages: 0,
    mapped_4k_pages: 0,
    pt_frames_used: 0,
    fb_pat_wc_active: false,
    wx_active: false,
    rwx_pages: 0,
    null_guard_unmapped: false,
    stack_guard_unmapped: false,
});

static TSC_HZ_CACHED: AtomicU64 = AtomicU64::new(0);
static HEAP_SELFTEST_OK: AtomicBool = AtomicBool::new(false);
static STACK_GUARD_START: AtomicU64 = AtomicU64::new(0);
static STACK_GUARD_END: AtomicU64 = AtomicU64::new(0);
/// Offset der Direct Physical Map (`0xFFFF_8000_0000_0000` auf Bare-Metal, `0` in Host-Tests).
pub static KERNEL_PHYS_OFFSET: AtomicU64 = AtomicU64::new(0);
/// Physische Adresse der `KERNEL_MASTER_PML4` (`< 4 GiB`, `PML4[0..256] == 0`,
/// `PML4[256]` = Direct Physical Map, `PML4[511]` = Higher-Half-Kernel).
static KERNEL_MASTER_PML4: AtomicU64 = AtomicU64::new(0);
/// Physische Adresse der `KERNEL_EFI_PML4` (`< 4 GiB`, teilt `PML4[256..512]` mit
/// `KERNEL_MASTER_PML4` und ergänzt Lower-Half-Identity für `EfiRuntimeServices*` & `AP1` `0x8000`).
static KERNEL_EFI_PML4: AtomicU64 = AtomicU64::new(0);
/// Serialisiert UEFI-Runtime-Aufrufe (`GetVariable`/`SetVariable`) mit `cli` + `CR3`-Guard.
static EFI_RUNTIME_LOCK: IrqSpinLock<()> = IrqSpinLock::new(());

/// Setzt den globalen Direct-Physical-Map-Offset (unmittelbar beim Kernel-Eintritt).
#[inline]
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub fn set_phys_offset(offset: u64) {
    KERNEL_PHYS_OFFSET.store(offset, Ordering::Release);
}

/// Liest den aktiven Direct-Physical-Map-Offset (`0xFFFF_8000_0000_0000` auf Bare-Metal).
#[inline]
pub fn phys_offset() -> u64 {
    KERNEL_PHYS_OFFSET.load(Ordering::Relaxed)
}

/// Übersetzt eine physische Adresse über [`KERNEL_PHYS_OFFSET`] in eine virtuelle CPU-Adresse.
#[inline]
pub fn phys_to_virt(phys: u64) -> usize {
    phys.wrapping_add(KERNEL_PHYS_OFFSET.load(Ordering::Relaxed)) as usize
}

/// Übersetzt `addr` nur dann über [`KERNEL_PHYS_OFFSET`], wenn sie noch nicht in der
/// Direct Physical Map liegt (nützlich beim initialen Lifting von `BootInfo`).
#[inline]
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub fn phys_to_virt_if_low(addr: u64) -> usize {
    let off = KERNEL_PHYS_OFFSET.load(Ordering::Relaxed);
    if off != 0 && addr != 0 && addr < off {
        addr.wrapping_add(off) as usize
    } else {
        addr as usize
    }
}

/// Wandelt eine virtuelle Adresse aus der Direct Physical Map zurück in ihre physische Adresse.
#[inline]
pub fn direct_virt_to_phys(addr: u64) -> u64 {
    let off = KERNEL_PHYS_OFFSET.load(Ordering::Relaxed);
    if off != 0 && addr >= off && addr < KERNEL_VIRT_OFFSET {
        addr.wrapping_sub(off)
    } else {
        addr
    }
}

/// Liefert eine Kopie von [`ferrum_common::FramebufferInfo`], bei der `base` in die
/// Direct Physical Map gehoben ist (für CPU-/WC-Streaming-Zugriffe; physische `base`
/// bleibt für MTRR-/Reclaim-Prüfungen unverändert in `BootInfo`).
#[inline]
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub fn fb_info_virt(fb: &ferrum_common::FramebufferInfo) -> ferrum_common::FramebufferInfo {
    let mut out = *fb;
    if out.base != 0 {
        out.base = phys_to_virt_if_low(out.base) as u64;
    }
    out
}

/// Liefert die physische Adresse der `KERNEL_MASTER_PML4` (`0`, solange Paging inaktiv ist).
#[inline]
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub fn kernel_master_pml4_phys() -> u64 {
    KERNEL_MASTER_PML4.load(Ordering::Acquire)
}

/// Liefert die physische Adresse der `KERNEL_EFI_PML4` (`0`, solange Paging inaktiv ist).
#[inline]
pub fn kernel_efi_pml4_phys() -> u64 {
    KERNEL_EFI_PML4.load(Ordering::Acquire)
}

/// RAII-Guard für UEFI-Runtime-Services-Aufrufe (`GetVariable` / `SetVariable`).
///
/// Sperrt Interrupts über `EFI_RUNTIME_LOCK` (`cli`), schaltet bei abweichendem `CR3`
/// vorübergehend auf `KERNEL_EFI_PML4` um (da Apple-EFI ohne `SetVirtualAddressMap`
/// ein aktives Lower-Half-Identity-Mapping erwartet) und stellt beim `Drop` das
/// ursprüngliche `CR3` sowie den Interrupt-Zustand wieder her.
pub struct EfiRuntimeCallGuard {
    _lock: sync::IrqSpinGuard<'static, ()>,
    saved_cr3: u64,
    switched: bool,
}

impl EfiRuntimeCallGuard {
    /// Betritt den geschützten UEFI-Runtime-Kontext.
    #[inline]
    pub fn enter() -> Self {
        let lock = EFI_RUNTIME_LOCK.lock();
        let saved_cr3 = paging::read_cr3();
        let efi_pml4 = kernel_efi_pml4_phys();
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        let switched = if efi_pml4 != 0 && (saved_cr3 & !0xFFF) != (efi_pml4 & !0xFFF) {
            unsafe {
                core::arch::asm!(
                    "mov cr3, {0}",
                    in(reg) efi_pml4,
                    options(nostack, preserves_flags)
                );
            }
            true
        } else {
            false
        };
        #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
        let switched = {
            let _ = efi_pml4;
            false
        };
        Self {
            _lock: lock,
            saved_cr3,
            switched,
        }
    }
}

impl Drop for EfiRuntimeCallGuard {
    #[inline]
    fn drop(&mut self) {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        if self.switched {
            unsafe {
                core::arch::asm!(
                    "mov cr3, {0}",
                    in(reg) self.saved_cr3,
                    options(nostack, preserves_flags)
                );
            }
        }
        #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
        let _ = (self.switched, self.saved_cr3);
    }
}

/// Vollständige Live-KPI-Momentaufnahme der Speicherverwaltung (ohne Heap-Allokation).
#[derive(Clone, Copy, Debug, Default)]
pub struct MmKpiSnapshot {
    pub buddy: BuddyStats,
    pub paging: PagingStats,
    pub slub: SlubStats,
    pub reclaim: ReclaimStats,
    pub bsp_stack: StackWatermark,
    pub ist1_stack: StackWatermark,
    pub tsc_hz: u64,
    pub selftest_ok: bool,
}

impl MmKpiSnapshot {
    /// Berechnet die geglättete mittlere SLUB-Allokationslatenz in Nanosekunden.
    #[inline]
    pub fn avg_alloc_ns(&self) -> u64 {
        if self.tsc_hz == 0 {
            return 0;
        }
        ((self.slub.avg_alloc_cycles as u128).saturating_mul(1_000_000_000) / self.tsc_hz as u128)
            as u64
    }
}

/// Ergebnis des frühen `mm::init`-Durchlaufs (Bootstep 7).
#[derive(Clone, Copy, Debug, Default)]
pub struct MmInitReport {
    pub buddy_ok: bool,
    pub paging_ok: bool,
    pub selftest_ok: bool,
    pub kpi: MmKpiSnapshot,
}

/// Ergebnis eines interaktiven `heap --bench`-Durchlaufs.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeapBenchResult {
    pub iterations: u32,
    pub total_cycles: u64,
    pub avg_cycles_per_op: u64,
    pub avg_ns_per_op: u64,
    pub checksum: u64,
}

/// Gibt die registrierte Kernel-Stack-Guard-Region zurück (für `#PF`-Diagnose in `panic.rs`).
pub fn stack_guard_range() -> (u64, u64) {
    (
        STACK_GUARD_START.load(Ordering::Relaxed),
        STACK_GUARD_END.load(Ordering::Relaxed),
    )
}

/// Liest die aktuelle Live-KPI-Momentaufnahme (0 Heap-Allokationen).
pub fn kpi_snapshot() -> MmKpiSnapshot {
    let buddy = BUDDY_ALLOC.lock().stats();
    let paging = *PAGING_STATS.lock();
    let slub = SLUB_ALLOC.lock().stats();
    MmKpiSnapshot {
        buddy,
        paging,
        slub,
        reclaim: reclaim::stats(),
        bsp_stack: stack_probe::scan_bsp_stack_watermark(),
        ist1_stack: stack_probe::scan_ist1_stack_watermark(),
        tsc_hz: TSC_HZ_CACHED.load(Ordering::Relaxed),
        selftest_ok: HEAP_SELFTEST_OK.load(Ordering::Relaxed),
    }
}

/// Alloziert `pages` 4-KiB-Seiten unterhalb von `4 GiB` (`ZoneDma32`).
pub fn alloc_dma_pages(pages: usize) -> Option<u64> {
    let order = BuddyAllocator::order_for_pages(pages)?;
    BUDDY_ALLOC.lock().alloc_order(order, ZonePolicy::Dma32Only)
}

/// Alloziert `pages` 4-KiB-Seiten (bevorzugt `ZoneNormal`, Fallback `ZoneDma32`).
pub fn alloc_pages(pages: usize) -> Option<u64> {
    let order = BuddyAllocator::order_for_pages(pages)?;
    BUDDY_ALLOC
        .lock()
        .alloc_order(order, ZonePolicy::NormalPreferred)
}

/// Gibt zuvor über [`alloc_pages`] / [`alloc_dma_pages`] bezogene Seiten zurück.
pub fn free_pages(phys: u64, pages: usize) {
    if let Some(order) = BuddyAllocator::order_for_pages(pages) {
        BUDDY_ALLOC.lock().free_order(phys, order);
    }
}

/// Führt einen echten `alloc`-Selbsttest mit `Box`, `Vec` (inkl. Realloc) und `String` aus.
#[inline(never)]
pub fn verify_alloc_primitives() -> bool {
    let boxed = Box::new(0xF388_0500_A127_4040u64);
    if *boxed != 0xF388_0500_A127_4040u64 {
        return false;
    }

    let mut vec = Vec::with_capacity(4);
    for i in 0u64..256 {
        vec.push(i.wrapping_mul(37).wrapping_add(13));
    }
    if vec.len() != 256 || vec[255] != 255u64.wrapping_mul(37).wrapping_add(13) {
        return false;
    }
    let sum: u64 = vec.iter().sum();
    let expected: u64 = (0u64..256)
        .map(|i| i.wrapping_mul(37).wrapping_add(13))
        .sum();
    if sum != expected {
        return false;
    }

    let mut s = String::from("FerrumOS M4 ");
    let _ = write!(s, "SLUB OK (vec_len={})", vec.len());
    if !s.contains("SLUB OK (vec_len=256)") {
        return false;
    }

    drop(s);
    drop(vec);
    drop(boxed);
    true
}

/// Liest `RDTSC` unabhängig davon, ob `mm` in `lib` (Host-Tests) oder `bin` läuft.
#[inline]
pub(crate) fn read_tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

/// Interaktiver Benchmark für `heap --bench` (misst gemischte `Box`/`Vec`/`String`-Zyklen).
#[cold]
#[inline(never)]
pub fn run_heap_bench(iterations: u32) -> HeapBenchResult {
    let n = iterations.clamp(16, 4096);
    let t0 = read_tsc();
    let mut checksum = 0u64;

    for i in 0..n {
        let sz = match i % 5 {
            0 => 16usize,
            1 => 64,
            2 => 192,
            3 => 512,
            _ => 3072, // triggert Direct-Buddy-Pfad (> 2048 B)
        };
        let b = Box::new(i as u64 ^ 0x55AA_33CC);
        let mut v: Vec<u8> = Vec::with_capacity(sz);
        v.resize(sz, (i & 0xFF) as u8);
        let mut s = String::from("kpi:");
        let _ = write!(s, "{}", i);
        checksum = checksum
            .wrapping_add(*b)
            .wrapping_add(v[sz - 1] as u64)
            .wrapping_add(s.len() as u64);
    }

    let total_cycles = read_tsc().wrapping_sub(t0);
    let ops = (n as u64) * 3;
    let avg_cycles_per_op = total_cycles / ops.max(1);
    let tsc_hz = TSC_HZ_CACHED.load(Ordering::Relaxed);
    let avg_ns_per_op = if tsc_hz > 0 {
        ((avg_cycles_per_op as u128).saturating_mul(1_000_000_000) / tsc_hz as u128) as u64
    } else {
        0
    };

    HeapBenchResult {
        iterations: n,
        total_cycles,
        avg_cycles_per_op,
        avg_ns_per_op,
        checksum,
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __bss_end: u8;
    static __stack_guard_page: u8;
    static __stack_bottom: u8;
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub(crate) fn current_kernel_layout() -> KernelLayout {
    unsafe {
        let layout = KernelLayout {
            text: PhysRegion::new(
                &__text_start as *const u8 as u64,
                &__text_end as *const u8 as u64,
            ),
            rodata: PhysRegion::new(
                &__rodata_start as *const u8 as u64,
                &__rodata_end as *const u8 as u64,
            ),
            data_bss: PhysRegion::new(
                &__data_start as *const u8 as u64,
                &__bss_end as *const u8 as u64,
            ),
            stack_guard: PhysRegion::new(
                &__stack_guard_page as *const u8 as u64,
                &__stack_bottom as *const u8 as u64,
            ),
        };
        STACK_GUARD_START.store(layout.stack_guard.start, Ordering::Relaxed);
        STACK_GUARD_END.store(layout.stack_guard.end, Ordering::Relaxed);
        layout
    }
}

/// Sammelt alle Handoff- und Kernel-Bereiche, die nicht vom Buddy-Allocator vergeben werden dürfen.
///
/// `include_rsdp = false` darf erst nach dem vollständigen Kopieren von `AcpiInfo` verwendet werden,
/// wenn `EfiACPIReclaimMemory` (UEFI-Typ `9`) gereclaimt wird.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub(crate) fn collect_handoff_exclusions(
    boot_info: &BootInfo,
    include_rsdp: bool,
) -> ([PhysRegion; 16], usize) {
    let mut exclusions = [PhysRegion::default(); 16];
    let mut ex_count = 0usize;
    let mut push_ex = |start: u64, len: u64| {
        if start != 0 && len != 0 && ex_count < exclusions.len() {
            exclusions[ex_count] = PhysRegion::from_start_len(start, len);
            ex_count += 1;
        }
    };

    push_ex(
        boot_info.kernel_load_start,
        boot_info
            .kernel_load_end
            .saturating_sub(boot_info.kernel_load_start),
    );
    push_ex(
        direct_virt_to_phys(boot_info as *const BootInfo as u64),
        core::mem::size_of::<BootInfo>() as u64,
    );
    push_ex(boot_info.memory_map_ptr, boot_info.memory_map_len);
    push_ex(
        boot_info.anim.backbuffer_addr,
        boot_info.anim.backbuffer_bytes,
    );
    push_ex(boot_info.anim.scratch_addr, boot_info.anim.scratch_bytes);
    let sprite_bytes = (boot_info.anim.logo_sprite_w as u64)
        .saturating_mul(boot_info.anim.logo_sprite_h as u64)
        .saturating_mul(4);
    push_ex(boot_info.anim.logo_gear_addr, sprite_bytes);
    push_ex(boot_info.anim.logo_crab_addr, sprite_bytes);
    push_ex(boot_info.audio.pcm_phys, boot_info.audio.ring_total_bytes);
    push_ex(
        boot_info.audio.song_addr,
        core::mem::size_of::<ferrum_common::audio_dt::Song>() as u64,
    );
    if include_rsdp {
        push_ex(boot_info.rsdp_addr, PAGE_SIZE as u64);
    }
    push_ex(boot_info.smbios_addr, PAGE_SIZE as u64);

    (exclusions, ex_count)
}

/// Stellt sicher, dass jede 4-KiB-Seite in `[phys_start, phys_start + len)` in der
/// Higher-Half Direct Physical Map (`DIRECT_PHYS_MAP_OFFSET + phys`) als
/// `PTE_PRESENT | PTE_WRITABLE | PTE_NX` (`CacheMode::Wb`) gemappt ist.
///
/// Strikte Lock-Reihenfolge: erst `BUDDY_ALLOC`, dann `PAGING_STATS`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn ensure_mapped_wb(phys_start: u64, len: u64) -> bool {
    if len == 0 {
        return true;
    }
    let mut buddy = BUDDY_ALLOC.lock();
    let mut pstats = PAGING_STATS.lock();
    if !pstats.active {
        return false;
    }
    let max_addr = phys_addr_mask(pstats.max_phys_bits).saturating_add(PAGE_SIZE as u64);
    let first = phys_start & !0xFFF;
    let end = phys_start
        .saturating_add(len)
        .saturating_add(PAGE_SIZE as u64 - 1)
        & !0xFFF;
    if first >= max_addr || end > max_addr {
        return false;
    }

    let phys_off = phys_offset();
    let master_pml4 = kernel_master_pml4_phys();
    let root_pml4 = if master_pml4 != 0 {
        master_pml4
    } else {
        pstats.cr3
    };
    let mut builder =
        PageTableBuilder::from_existing(root_pml4, phys_off as usize, pstats.max_phys_bits, || {
            buddy
                .alloc_order(0, ZonePolicy::NormalPreferred)
                .or_else(|| buddy.alloc_order(0, ZonePolicy::Dma32Only))
        });

    let mut changed = false;
    let mut addr = first;
    while addr < end {
        let va = addr.wrapping_add(phys_off);
        if !builder.is_page_mapped(va) {
            if builder
                .map_4k_at(va, addr, PTE_PRESENT | PTE_WRITABLE | PTE_NX, CacheMode::Wb)
                .is_none()
            {
                return false;
            }
            changed = true;
        }
        addr = addr.saturating_add(PAGE_SIZE as u64);
    }

    let efi_pml4 = kernel_efi_pml4_phys();
    if changed && efi_pml4 != 0 && efi_pml4 != root_pml4 {
        let mut efi_b = PageTableBuilder::from_existing(
            efi_pml4,
            phys_off as usize,
            pstats.max_phys_bits,
            || None,
        );
        efi_b.copy_upper_half_from(root_pml4);
    }

    pstats.pt_frames_used = pstats.pt_frames_used.saturating_add(builder.pt_frames_used);
    pstats.mapped_4k_pages = pstats
        .mapped_4k_pages
        .saturating_add(builder.mapped_4k_pages);
    drop(pstats);
    drop(buddy);

    if changed {
        paging::invlpg_range(phys_start.wrapping_add(phys_off), len);
    }
    true
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn ensure_mapped_wb(_phys_start: u64, len: u64) -> bool {
    len == 0
}

/// Erzwingt für alle 4-KiB-Seiten in `[phys_start, phys_start + len)` in der
/// Higher-Half Direct Physical Map (`DIRECT_PHYS_MAP_OFFSET + phys`) ein
/// `PTE_PRESENT | PTE_WRITABLE | PTE_NX`-Mapping mit `CacheMode::Uc` (splittet
/// vorhandene 2-MiB-WB-HugePages automatisch).
///
/// Strikte Lock-Reihenfolge: erst `BUDDY_ALLOC`, dann `PAGING_STATS`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn map_mmio_uc(phys_start: u64, len: u64) -> bool {
    if len == 0 {
        return true;
    }
    let mut buddy = BUDDY_ALLOC.lock();
    let mut pstats = PAGING_STATS.lock();
    if !pstats.active {
        return false;
    }
    let max_addr = phys_addr_mask(pstats.max_phys_bits).saturating_add(PAGE_SIZE as u64);
    let first = phys_start & !0xFFF;
    let end = phys_start
        .saturating_add(len)
        .saturating_add(PAGE_SIZE as u64 - 1)
        & !0xFFF;
    if first >= max_addr || end > max_addr {
        return false;
    }

    let phys_off = phys_offset();
    let master_pml4 = kernel_master_pml4_phys();
    let root_pml4 = if master_pml4 != 0 {
        master_pml4
    } else {
        pstats.cr3
    };
    let mut builder =
        PageTableBuilder::from_existing(root_pml4, phys_off as usize, pstats.max_phys_bits, || {
            buddy
                .alloc_order(0, ZonePolicy::NormalPreferred)
                .or_else(|| buddy.alloc_order(0, ZonePolicy::Dma32Only))
        });

    let mut addr = first;
    while addr < end {
        let va = addr.wrapping_add(phys_off);
        if builder
            .map_4k_at(va, addr, PTE_PRESENT | PTE_WRITABLE | PTE_NX, CacheMode::Uc)
            .is_none()
        {
            return false;
        }
        addr = addr.saturating_add(PAGE_SIZE as u64);
    }

    let efi_pml4 = kernel_efi_pml4_phys();
    if efi_pml4 != 0 && efi_pml4 != root_pml4 {
        let mut efi_b = PageTableBuilder::from_existing(
            efi_pml4,
            phys_off as usize,
            pstats.max_phys_bits,
            || None,
        );
        efi_b.copy_upper_half_from(root_pml4);
    }

    pstats.pt_frames_used = pstats.pt_frames_used.saturating_add(builder.pt_frames_used);
    pstats.mapped_4k_pages = pstats
        .mapped_4k_pages
        .saturating_add(builder.mapped_4k_pages);
    drop(pstats);
    drop(buddy);

    paging::invlpg_range(phys_start.wrapping_add(phys_off), len);
    true
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn map_mmio_uc(_phys_start: u64, len: u64) -> bool {
    len == 0
}

/// Hebt das Direct-Physical-Map-Mapping einer einzelnen `4-KiB`-Seite auf
/// (z. B. `AP1`-Stack-Guard-Page) und invalidiert ihren TLB-Eintrag.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn unmap_4k_guard(phys: u64) -> bool {
    let mut buddy = BUDDY_ALLOC.lock();
    let mut pstats = PAGING_STATS.lock();
    if !pstats.active {
        return false;
    }
    let phys_off = phys_offset();
    let vpage = (phys & !0xFFF).wrapping_add(phys_off);
    let master_pml4 = kernel_master_pml4_phys();
    let root_pml4 = if master_pml4 != 0 {
        master_pml4
    } else {
        pstats.cr3
    };
    let mut builder =
        PageTableBuilder::from_existing(root_pml4, phys_off as usize, pstats.max_phys_bits, || {
            buddy
                .alloc_order(0, ZonePolicy::NormalPreferred)
                .or_else(|| buddy.alloc_order(0, ZonePolicy::Dma32Only))
        });
    let ok = builder.unmap_4k(vpage).is_some();
    pstats.pt_frames_used = pstats.pt_frames_used.saturating_add(builder.pt_frames_used);
    drop(pstats);
    drop(buddy);
    if ok {
        paging::invlpg_range(vpage, PAGE_SIZE as u64);
    }
    ok
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub fn unmap_4k_guard(_phys: u64) -> bool {
    false
}

/// Schaltet die `4-KiB`-`AP1`-Trampolin-Seite `< 1 MiB` in `KERNEL_EFI_PML4` strikt
/// `W^X`-konform um (`KERNEL_MASTER_PML4` hält `PML4[0..256] == 0` sauber frei!):
/// - `exec == true`: `PTE_PRESENT` (`R+X`, ohne `W`, ohne `NX` → `0` `RWX`-Pages!).
/// - `exec == false`: `PTE_PRESENT | PTE_WRITABLE | PTE_NX` (`RW+NX`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn set_trampoline_rx(phys: u64, exec: bool) -> bool {
    let mut buddy = BUDDY_ALLOC.lock();
    let mut pstats = PAGING_STATS.lock();
    if !pstats.active {
        return false;
    }
    let efi_pml4 = kernel_efi_pml4_phys();
    if efi_pml4 == 0 {
        return false;
    }
    let phys_off = phys_offset();
    let page = phys & !0xFFF;
    let mut builder =
        PageTableBuilder::from_existing(efi_pml4, phys_off as usize, pstats.max_phys_bits, || {
            buddy
                .alloc_order(0, ZonePolicy::NormalPreferred)
                .or_else(|| buddy.alloc_order(0, ZonePolicy::Dma32Only))
        });
    let flags = if exec {
        PTE_PRESENT
    } else {
        PTE_PRESENT | PTE_WRITABLE | PTE_NX
    };
    let ok = builder
        .map_4k_at(page, page, flags, CacheMode::Wb)
        .is_some();
    pstats.pt_frames_used = pstats.pt_frames_used.saturating_add(builder.pt_frames_used);
    drop(pstats);
    drop(buddy);
    if ok {
        paging::invlpg_range(page, PAGE_SIZE as u64);
    }
    ok
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub fn set_trampoline_rx(_phys: u64, _exec: bool) -> bool {
    false
}

/// Führt ausschließlich `EfiACPIReclaimMemory` (UEFI-Typ `9`) dem `BuddyAllocator` zu.
///
/// # Safety
/// Darf erst aufgerufen werden, nachdem alle benötigten ACPI-Informationen als
/// zeigerfreier Wert-Snapshot (z. B. [`crate::arch::acpi::AcpiInfo`]) kopiert wurden.
/// `EfiACPIMemoryNVS` (Typ `10`) und `EfiBootServicesData` (Typ `4`) bleiben unberührt.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub fn reclaim_acpi_memory(boot_info: &BootInfo) -> u64 {
    let map_base = if boot_info.memory_map_ptr != 0 {
        phys_to_virt(boot_info.memory_map_ptr)
    } else {
        0
    };
    let desc_size = boot_info.memory_map_desc_size as usize;
    let desc_count = if map_base != 0 && desc_size >= 40 {
        (boot_info.memory_map_len as usize) / desc_size
    } else {
        return 0;
    };

    let (exclusions, ex_count) = collect_handoff_exclusions(boot_info, false);
    let mut total_reclaimed = 0u64;
    let mut buddy = BUDDY_ALLOC.lock();

    for i in 0..desc_count {
        let ptr = (map_base + i * desc_size) as *const u8;
        let mem_type = unsafe { (ptr as *const u32).read_unaligned() };
        let phys_start = unsafe { (ptr.add(8) as *const u64).read_unaligned() };
        let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };
        // Ausschließlich UEFI-Typ 9 (`EfiACPIReclaimMemory`) zurückführen!
        if mem_type == 9 && num_pages > 0 {
            let len = num_pages.saturating_mul(PAGE_SIZE as u64);
            let reg = PhysRegion::from_start_len(phys_start, len);
            total_reclaimed =
                total_reclaimed.saturating_add(buddy.reclaim_region(reg, &exclusions[..ex_count]));
        }
    }

    reclaim::record_acpi_reclaimed(total_reclaimed);
    total_reclaimed
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn reclaim_acpi_memory(_boot_info: &BootInfo) -> u64 {
    0
}

/// Führt **Stufe A** des UEFI-Memory-Reclaims aus: `EfiLoaderCode` (Typ `1`)
/// und `EfiBootServicesCode` (Typ `3`).
///
/// Lässt sämtliche transienten Boot-/Audio-DMA-Puffer (`scratch`, `audio.pcm_phys`,
/// `audio.song_addr`) sowie Typ `2`/`4` unberührt (VT-d-Schutz auf `A1502`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn reclaim_boot_code_memory(boot_info: &BootInfo) -> u64 {
    let map_base = if boot_info.memory_map_ptr != 0 {
        phys_to_virt(boot_info.memory_map_ptr)
    } else {
        0
    };
    let map_len = boot_info.memory_map_len as usize;
    let desc_size = boot_info.memory_map_desc_size as usize;
    if map_base == 0 || map_len == 0 || desc_size < 40 {
        return 0;
    }

    let raw_memory_map = unsafe { core::slice::from_raw_parts(map_base as *const u8, map_len) };
    let (exclusions, ex_count) = reclaim::collect_exclusions(boot_info, false, true);
    let max_phys_addr = {
        let pstats = PAGING_STATS.lock();
        if pstats.active {
            phys_addr_mask(pstats.max_phys_bits).saturating_add(PAGE_SIZE as u64)
        } else {
            buddy::MAX_MANAGED_PHYS_DEFAULT
        }
    };
    let zero_pages = cfg!(feature = "heap-zero-on-free");

    let mut buddy = BUDDY_ALLOC.lock();
    let reclaimed = reclaim::reclaim_uefi_types_into_buddy(
        &mut buddy,
        raw_memory_map,
        desc_size,
        reclaim::RECLAIM_MASK_STAGE_A,
        &exclusions[..ex_count],
        max_phys_addr,
        zero_pages,
    );
    drop(buddy);

    reclaim::record_boot_code_reclaimed(reclaimed);
    reclaimed
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn reclaim_boot_code_memory(_boot_info: &BootInfo) -> u64 {
    0
}

/// Führt **Stufe B** des UEFI-Memory-Reclaims idempotent exakt einmal pro Boot aus:
/// `EfiLoaderData` (Typ `2`) und `EfiBootServicesData` (Typ `4`).
///
/// Darf erst aufgerufen werden, nachdem der One-Shot-Boot-Sound vollständig gestoppt
/// wurde (`SD_CTL.RUN == 0` bzw. kein aktives Audio), damit aktive Intel-VT-d-DMA-
/// Puffer auf `A1502` nicht überschrieben werden. Dauerhafte Handoff-Bereiche
/// (`< 1 MiB`, Kernel, `BootInfo`, `memory_map`, `backbuffer`, `logo_gear`,
/// `logo_crab`, `smbios`, `framebuffer`) bleiben permanent ausgeschlossen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub fn reclaim_boot_data_memory_once(boot_info: &BootInfo) -> u64 {
    if !reclaim::try_claim_boot_data_reclaim() {
        return 0;
    }

    let map_base = if boot_info.memory_map_ptr != 0 {
        phys_to_virt(boot_info.memory_map_ptr)
    } else {
        0
    };
    let map_len = boot_info.memory_map_len as usize;
    let desc_size = boot_info.memory_map_desc_size as usize;
    if map_base == 0 || map_len == 0 || desc_size < 40 {
        return 0;
    }

    let raw_memory_map = unsafe { core::slice::from_raw_parts(map_base as *const u8, map_len) };
    let (exclusions, ex_count) = reclaim::collect_exclusions(boot_info, false, false);
    let max_phys_addr = {
        let pstats = PAGING_STATS.lock();
        if pstats.active {
            phys_addr_mask(pstats.max_phys_bits).saturating_add(PAGE_SIZE as u64)
        } else {
            buddy::MAX_MANAGED_PHYS_DEFAULT
        }
    };
    let zero_pages = cfg!(feature = "heap-zero-on-free");

    let mut buddy = BUDDY_ALLOC.lock();
    let reclaimed = reclaim::reclaim_uefi_types_into_buddy(
        &mut buddy,
        raw_memory_map,
        desc_size,
        reclaim::RECLAIM_MASK_STAGE_B,
        &exclusions[..ex_count],
        max_phys_addr,
        zero_pages,
    );
    drop(buddy);

    reclaim::record_boot_data_reclaimed(reclaimed);
    reclaimed
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub fn reclaim_boot_data_memory_once(_boot_info: &BootInfo) -> u64 {
    let _ = reclaim::try_claim_boot_data_reclaim();
    0
}

/// Statischer `.bss`-Puffer für die UEFI-`EfiConventionalMemory`-Bereiche während `mm::init`,
/// damit `mm::init` nicht `4 KiB` auf dem 16-KiB-Kernel-Stack belegt.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const MAX_INIT_FREE_RANGES: usize = 256;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static INIT_FREE_RANGES: IrqSpinLock<[PhysRegion; MAX_INIT_FREE_RANGES]> =
    IrqSpinLock::new([PhysRegion { start: 0, end: 0 }; MAX_INIT_FREE_RANGES]);

/// SplitMix64-Finalizer für die Pro-Boot-Heap-Entropie.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Erzeugt ein Pro-Boot-Geheimnis für die SLUB-Freelist-Obfuskierung.
///
/// Prüft strikt `CPUID.01H:ECX[30]` vor dem Einsatz von `rdrand` (Core-2-Duo-sicher:
/// `A1181` unterstützt kein `RDRAND` und würde sonst `#UD` auslösen).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn generate_heap_secret(boot_info: &BootInfo, tsc_hz: u64) -> usize {
    let mut seed = read_tsc();
    seed = splitmix64(seed ^ paging::read_cr3());
    seed = splitmix64(seed ^ (boot_info as *const BootInfo as u64));
    seed = splitmix64(seed ^ tsc_hz);

    // CPUID.01H:ECX[30] == RDRAND-Verfügbarkeit prüfen.
    let ecx = core::arch::x86_64::__cpuid(1).ecx;
    if (ecx & (1 << 30)) != 0 {
        for _ in 0..4 {
            let val: u64;
            let ok: u8;
            unsafe {
                core::arch::asm!(
                    "rdrand {val}",
                    "setc {ok}",
                    val = out(reg) val,
                    ok = out(reg_byte) ok,
                    options(nomem, nostack),
                );
            }
            if ok != 0 {
                seed = splitmix64(seed ^ val);
                break;
            }
        }
    }

    let final_val = splitmix64(seed);
    let secret = if final_val == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        final_val
    };
    secret as usize
}

/// Initialisiert physischen Buddy-Allocator, 4-Level-Paging (`PAT-WC` + `W^X`),
/// SLUB-Heap (`alloc`) und führt den `Vec`/`String`/`Box`-Selbsttest aus.
///
/// # Safety
/// Darf genau einmalig beim frühen Kernel-Start mit gültigem `boot_info` aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub unsafe fn init(boot_info: &BootInfo, tsc_hz: u64, gpu_bar0: u64) -> MmInitReport {
    TSC_HZ_CACHED.store(tsc_hz, Ordering::Relaxed);
    let max_phys_bits = detect_max_phys_bits();
    let max_phys_limit = phys_addr_mask(max_phys_bits).saturating_add(PAGE_SIZE as u64);

    // 1. UEFI-Memory-Map einlesen: nur EfiConventionalMemory (Typ 7) in den Buddy!
    //    EfiBootServicesData (Typ 4) bleibt bewusst geschützt (A1502 VT-d-Audio-DMA!).
    let phys_off = phys_offset();
    let buddy_ok = {
        let mut free_ranges = INIT_FREE_RANGES.lock();
        let mut free_count = 0usize;

        let map_base = if boot_info.memory_map_ptr != 0 {
            phys_to_virt(boot_info.memory_map_ptr)
        } else {
            0
        };
        let desc_size = boot_info.memory_map_desc_size as usize;
        let desc_count = if map_base != 0 && desc_size >= 40 {
            (boot_info.memory_map_len as usize) / desc_size
        } else {
            0
        };

        for i in 0..desc_count {
            let ptr = (map_base + i * desc_size) as *const u8;
            let mem_type = unsafe { (ptr as *const u32).read_unaligned() };
            let phys_start = unsafe { (ptr.add(8) as *const u64).read_unaligned() };
            let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };
            if mem_type == 7 && num_pages > 0 && free_count < MAX_INIT_FREE_RANGES {
                let len = num_pages.saturating_mul(PAGE_SIZE as u64);
                free_ranges[free_count] = PhysRegion::from_start_len(phys_start, len);
                free_count += 1;
            }
        }

        // 2. Alle Handoff- und Kernel-Bereiche explizit vor Allokation schützen.
        let (exclusions, ex_count) = collect_handoff_exclusions(boot_info, true);
        let mut buddy = BUDDY_ALLOC.lock();
        unsafe {
            buddy.init_with_base(
                phys_off as usize,
                &free_ranges[..free_count],
                &exclusions[..ex_count],
                max_phys_limit,
            )
        }
    };
    if !buddy_ok {
        return MmInitReport::default();
    }

    // 3. 4-Level-Paging aufbauen & aktivieren (Higher-Half + Direct Physical Map + PAT-WC).
    let klayout = current_kernel_layout();
    let paging_stats =
        unsafe { build_and_activate_paging(boot_info, &klayout, max_phys_bits, gpu_bar0) };
    if let Some(ps) = paging_stats {
        *PAGING_STATS.lock() = ps;
    }

    // 4. Pro-Boot-Geheimnis für SLUB-Freelist-Obfuskierung vor der ersten Allokation setzen.
    let secret = generate_heap_secret(boot_info, tsc_hz);
    SLUB_ALLOC.lock().set_freelist_secret(secret);

    // 5. Live-Selbsttest für Rust `alloc` (`Box`, `Vec`, `String`).
    let selftest_ok = verify_alloc_primitives();
    HEAP_SELFTEST_OK.store(selftest_ok, Ordering::Relaxed);

    MmInitReport {
        buddy_ok,
        paging_ok: paging_stats.is_some(),
        selftest_ok,
        kpi: kpi_snapshot(),
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
unsafe fn build_and_activate_paging(
    boot_info: &BootInfo,
    klayout: &KernelLayout,
    max_phys_bits: u8,
    gpu_bar0: u64,
) -> Option<PagingStats> {
    let phys_off = phys_offset();
    let mut buddy = BUDDY_ALLOC.lock();
    // Beide Root-PML4s (`KERNEL_MASTER_PML4` und `KERNEL_EFI_PML4`) zwingend unterhalb
    // von 4 GiB (`ZoneDma32`) anlegen (`mov cr3, eax` im 32-Bit-AP1-Trampolin!).
    let master_pml4_phys = buddy.alloc_order(0, ZonePolicy::Dma32Only)?;
    let efi_pml4_phys = buddy.alloc_order(0, ZonePolicy::Dma32Only)?;

    let map_base = if boot_info.memory_map_ptr != 0 {
        phys_to_virt(boot_info.memory_map_ptr)
    } else {
        0
    };
    let desc_size = boot_info.memory_map_desc_size as usize;
    let desc_count = if map_base != 0 && desc_size >= 40 {
        (boot_info.memory_map_len as usize) / desc_size
    } else {
        0
    };
    let max_addr = phys_addr_mask(max_phys_bits).saturating_add(PAGE_SIZE as u64);

    let (
        mapped_2m_pages,
        mapped_4k_pages,
        mut pt_frames_used,
        master_rwx,
        fb_pat_wc_active,
        stack_guard_unmapped,
    ) = {
        let mut builder = PageTableBuilder::new_with_pml4(
            master_pml4_phys,
            phys_off as usize,
            max_phys_bits,
            || {
                buddy
                    .alloc_order(0, ZonePolicy::NormalPreferred)
                    .or_else(|| buddy.alloc_order(0, ZonePolicy::Dma32Only))
            },
        );

        // 1. Direct Physical Map (`DIRECT_PHYS_MAP_OFFSET + phys`, `PML4[256]`) aufbauen:
        //    Untere 1 MiB (BIOS/EBDA/AP1-Trampolin) als RW+NX+WB in der Direct Physical Map.
        builder.map_range_at(
            phys_off,
            PhysRegion::new(0, 0x0010_0000),
            PTE_PRESENT | PTE_WRITABLE | PTE_NX,
            CacheMode::Wb,
        )?;

        for i in 0..desc_count {
            let ptr = (map_base + i * desc_size) as *const u8;
            let mem_type = unsafe { (ptr as *const u32).read_unaligned() };
            let phys_start = unsafe { (ptr.add(8) as *const u64).read_unaligned() };
            let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };
            if num_pages == 0 || phys_start >= max_addr {
                continue;
            }
            let phys_end = phys_start
                .saturating_add(num_pages.saturating_mul(PAGE_SIZE as u64))
                .min(max_addr);
            if phys_end <= phys_start {
                continue;
            }
            let reg = PhysRegion::new(phys_start, phys_end);
            let virt_start = phys_start.wrapping_add(phys_off);
            match mem_type {
                // In der Direct Physical Map wird Firmware-Code (`EfiBootServicesCode` Typ 3 &
                // `EfiRuntimeServicesCode` Typ 5) niemals ausgeführt oder überschrieben: strikt R+NX.
                reclaim::UEFI_TYPE_BOOT_SERVICES_CODE | 5 => {
                    builder.map_range_at(virt_start, reg, PTE_PRESENT | PTE_NX, CacheMode::Wb)?;
                }
                // MMIO & MMIO-PortSpace: Strong Uncacheable (UC) + NX.
                11 | 12 => {
                    builder.map_range_at(
                        virt_start,
                        reg,
                        PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                        CacheMode::Uc,
                    )?;
                }
                // Alle übrigen RAM-/Loader-/BootServices-/ACPI-/Reserved-Regionen: RW+NX+WB.
                _ => {
                    builder.map_range_at(
                        virt_start,
                        reg,
                        PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                        CacheMode::Wb,
                    )?;
                }
            }
        }

        // Sicherheitsnetz: Wichtige Handoff-Bereiche explizit in der Direct Physical Map absichern.
        let mut ensure_rw_wb = |start: u64, len: u64| -> Option<()> {
            if start != 0 && len != 0 && start < max_addr {
                let reg = PhysRegion::from_start_len(start, len);
                builder.map_range_at(
                    start.wrapping_add(phys_off),
                    reg,
                    PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                    CacheMode::Wb,
                )?;
            }
            Some(())
        };
        ensure_rw_wb(
            direct_virt_to_phys(boot_info as *const BootInfo as u64),
            core::mem::size_of::<BootInfo>() as u64,
        )?;
        ensure_rw_wb(boot_info.memory_map_ptr, boot_info.memory_map_len)?;
        ensure_rw_wb(
            boot_info.anim.backbuffer_addr,
            boot_info.anim.backbuffer_bytes,
        )?;
        ensure_rw_wb(boot_info.anim.scratch_addr, boot_info.anim.scratch_bytes)?;
        let sprite_bytes = (boot_info.anim.logo_sprite_w as u64)
            .saturating_mul(boot_info.anim.logo_sprite_h as u64)
            .saturating_mul(4);
        ensure_rw_wb(boot_info.anim.logo_gear_addr, sprite_bytes)?;
        ensure_rw_wb(boot_info.anim.logo_crab_addr, sprite_bytes)?;
        ensure_rw_wb(boot_info.audio.pcm_phys, boot_info.audio.ring_total_bytes)?;
        ensure_rw_wb(
            boot_info.audio.song_addr,
            core::mem::size_of::<ferrum_common::audio_dt::Song>() as u64,
        )?;
        ensure_rw_wb(boot_info.rsdp_addr, PAGE_SIZE as u64)?;
        ensure_rw_wb(boot_info.smbios_addr, PAGE_SIZE as u64)?;

        // GOP-Framebuffer über IA32_PAT PA4 auf Write-Combining (WC) in der Direct Physical Map schalten!
        let mut fb_pat_wc_active = false;
        if boot_info.has_framebuffer
            && boot_info.framebuffer.base != 0
            && boot_info.framebuffer.size > 0
        {
            let fb_reg =
                PhysRegion::from_start_len(boot_info.framebuffer.base, boot_info.framebuffer.size);
            builder.map_range_at(
                boot_info.framebuffer.base.wrapping_add(phys_off),
                fb_reg,
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Wc,
            )?;
            fb_pat_wc_active = true;
        }

        // Aktive Device-MMIO-BARs explizit als Strong Uncacheable (UC) absichern.
        if boot_info.audio.pci_bar0 != 0 {
            let bar = boot_info.audio.pci_bar0 & !0xFFF;
            builder.map_range_at(
                bar.wrapping_add(phys_off),
                PhysRegion::from_start_len(bar, 16 * 1024),
                PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                CacheMode::Uc,
            )?;
        }
        if gpu_bar0 != 0 && gpu_bar0 != boot_info.framebuffer.base {
            let gbar = gpu_bar0 & !0xFFF;
            let fb_s = boot_info.framebuffer.base;
            let fb_e = fb_s.saturating_add(boot_info.framebuffer.size);
            if gbar.saturating_add(4 * 1024 * 1024) <= fb_s || gbar >= fb_e {
                builder.map_range_at(
                    gbar.wrapping_add(phys_off),
                    PhysRegion::from_start_len(gbar, 4 * 1024 * 1024),
                    PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                    CacheMode::Uc,
                )?;
            }
        }

        // 2. Higher-Half-Kernel (`PML4[511]`, 0xFFFF_FFFF_8400_0000 -> physisch 0x0400_0000) strikt W^X!
        let phys_of = |r: PhysRegion| {
            PhysRegion::new(kernel_virt_to_phys(r.start), kernel_virt_to_phys(r.end))
        };
        builder.map_range_at(
            klayout.text.start,
            phys_of(klayout.text),
            PTE_PRESENT | PTE_GLOBAL,
            CacheMode::Wb,
        )?;
        builder.map_range_at(
            klayout.rodata.start,
            phys_of(klayout.rodata),
            PTE_PRESENT | PTE_GLOBAL | PTE_NX,
            CacheMode::Wb,
        )?;
        builder.map_range_at(
            klayout.data_bss.start,
            phys_of(klayout.data_bss),
            PTE_PRESENT | PTE_WRITABLE | PTE_GLOBAL | PTE_NX,
            CacheMode::Wb,
        )?;

        // Kernel-Stack-Guard-Page explizit entmappen (`PML4[0..256]` ist in MASTER ohnehin komplett 0!).
        let mut stack_guard_unmapped = false;
        if !klayout.stack_guard.is_empty() {
            let mut cur = klayout.stack_guard.start & !0xFFF;
            while cur < klayout.stack_guard.end {
                builder.unmap_4k(cur)?;
                cur = cur.wrapping_add(PAGE_SIZE as u64);
            }
            stack_guard_unmapped = true;
        }

        (
            builder.mapped_2m_pages,
            builder.mapped_4k_pages,
            builder.pt_frames_used,
            builder.count_rwx_leaf_pages(),
            fb_pat_wc_active,
            stack_guard_unmapped,
        )
    };

    // 3. `KERNEL_EFI_PML4` aufbauen: teilt `PML4[256..512]` mit `KERNEL_MASTER_PML4` und ergänzt
    //    Lower-Half-Identity ausschließlich für Apple-EFI-Runtime (`GetVariable`/`SetVariable`)
    //    sowie das frühe `AP1`-Trampolin `0x8000` (Null-Page `0x0` bleibt ungemappt!).
    let efi_rwx = {
        let mut efi_builder = PageTableBuilder::new_with_pml4(
            efi_pml4_phys,
            phys_off as usize,
            max_phys_bits,
            || {
                buddy
                    .alloc_order(0, ZonePolicy::NormalPreferred)
                    .or_else(|| buddy.alloc_order(0, ZonePolicy::Dma32Only))
            },
        );
        efi_builder.copy_upper_half_from(master_pml4_phys);

        // Untere 1 MiB ab 0x1000 (AP1-Trampolin @ 0x8000 & Legacy-Daten, ohne Null-Page 0x0).
        efi_builder.map_range(
            PhysRegion::new(PAGE_SIZE as u64, 0x0010_0000),
            PTE_PRESENT | PTE_WRITABLE | PTE_NX,
            CacheMode::Wb,
        )?;

        // Apple-EFI-1.10-Quirk (A1181/A1278/A1425/A1502): `EFI_RUNTIME_SERVICES::{GetVariable,
        // SetVariable}` greifen nach `ExitBootServices()` nicht nur auf Daten in
        // `EfiBootServicesData` (Typ 4), `EfiLoaderData` (Typ 2) und `EfiACPIReclaimMemory`
        // (Typ 9) zu (z. B. A1278 `CR2 = 0x8AAF3020`), sondern führen insbesondere nach Start
        // über den grafischen Apple-Startup-Manager (`Alt`) auch Runtime-Hooks in
        // `EfiBootServicesCode` (Typ 3, permanent reserviert!) aus (z. B. A1181
        // `RIP = 0xBD575A3A`, `Err = 0x11`). Deshalb mappt `KERNEL_EFI_PML4` (nur unter `cli`
        // im `EfiRuntimeCallGuard` aktiv; `KERNEL_MASTER_PML4` bleibt Lower-Half-leer!) im
        // 2-Pass-Verfahren sämtliche UEFI-Memory-Map-Regionen 1:1 (Pass 1: Daten/MMIO `NX`,
        // Pass 2: `EfiBootServicesCode` Typ 3 & `EfiRuntimeServicesCode` Typ 5 strikt `R+X`
        // → garantiert `rwx_pages == 0`).
        for i in 0..desc_count {
            let ptr = (map_base + i * desc_size) as *const u8;
            let mem_type = unsafe { (ptr as *const u32).read_unaligned() };
            if mem_type == reclaim::UEFI_TYPE_BOOT_SERVICES_CODE || mem_type == 5 {
                continue;
            }
            let phys_start = unsafe { (ptr.add(8) as *const u64).read_unaligned() };
            let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };
            if num_pages == 0 || phys_start >= max_addr {
                continue;
            }
            let phys_end = phys_start
                .saturating_add(num_pages.saturating_mul(PAGE_SIZE as u64))
                .min(max_addr);
            if phys_end <= phys_start {
                continue;
            }
            let reg = PhysRegion::new(phys_start, phys_end);
            match mem_type {
                // EfiMemoryMappedIO & PortSpace (SPI-Flash / NVRAM-Controller): RW+NX+UC.
                11 | 12 => {
                    efi_builder.map_range(
                        reg,
                        PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                        CacheMode::Uc,
                    )?;
                }
                // Alle übrigen RAM-/BootServices-/Loader-/ACPI-/RuntimeData-Regionen: RW+NX+WB.
                _ => {
                    efi_builder.map_range(
                        reg,
                        PTE_PRESENT | PTE_WRITABLE | PTE_NX,
                        CacheMode::Wb,
                    )?;
                }
            }
        }
        // Pass 2: `EfiBootServicesCode` (Typ 3) & `EfiRuntimeServicesCode` (Typ 5) explizit als
        // strikt `R+X` (ohne `W`, ohne `NX`) drüberlegen, damit kein überlappender 2-MiB-Deskriptor
        // Firmware-Code auf `NX` (`Err 0x11`) oder `RWX` setzt.
        for i in 0..desc_count {
            let ptr = (map_base + i * desc_size) as *const u8;
            let mem_type = unsafe { (ptr as *const u32).read_unaligned() };
            if mem_type != reclaim::UEFI_TYPE_BOOT_SERVICES_CODE && mem_type != 5 {
                continue;
            }
            let phys_start = unsafe { (ptr.add(8) as *const u64).read_unaligned() };
            let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };
            if num_pages == 0 || phys_start >= max_addr {
                continue;
            }
            let phys_end = phys_start
                .saturating_add(num_pages.saturating_mul(PAGE_SIZE as u64))
                .min(max_addr);
            if phys_end <= phys_start {
                continue;
            }
            let reg = PhysRegion::new(phys_start, phys_end);
            efi_builder.map_range(reg, PTE_PRESENT, CacheMode::Wb)?;
        }
        efi_builder.unmap_4k(0)?;
        pt_frames_used = pt_frames_used.saturating_add(efi_builder.pt_frames_used);
        efi_builder.count_rwx_leaf_pages()
    };
    drop(buddy);

    let rwx_pages = master_rwx.saturating_add(efi_rwx);

    // EFER.NXE + IA32_PAT + CR3 (`KERNEL_MASTER_PML4`) + CR0.WP scharfschalten!
    KERNEL_MASTER_PML4.store(master_pml4_phys, Ordering::Release);
    KERNEL_EFI_PML4.store(efi_pml4_phys, Ordering::Release);
    unsafe { paging::activate_paging(master_pml4_phys) };

    Some(PagingStats {
        active: true,
        cr3: paging::read_cr3(),
        max_phys_bits,
        mapped_2m_pages,
        mapped_4k_pages,
        pt_frames_used,
        fb_pat_wc_active,
        wx_active: rwx_pages == 0,
        rwx_pages,
        null_guard_unmapped: true,
        stack_guard_unmapped,
    })
}

/// Host-Stub für `mm::init` (damit `ferrum-kernel --lib` sauber kompiliert).
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init(_boot_info: &BootInfo, tsc_hz: u64, _gpu_bar0: u64) -> MmInitReport {
    TSC_HZ_CACHED.store(tsc_hz, Ordering::Relaxed);
    let ok = verify_alloc_primitives();
    HEAP_SELFTEST_OK.store(ok, Ordering::Relaxed);
    MmInitReport {
        buddy_ok: false,
        paging_ok: false,
        selftest_ok: ok,
        kpi: kpi_snapshot(),
    }
}
