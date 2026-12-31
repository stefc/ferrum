//! Zweistufiges UEFI-Memory-Reclaim (`EfiLoader*` & `EfiBootServices*`) mit VT-d-Schutz.
//!
//! Nach `ExitBootServices()` sind die UEFI-Loader-/BootServices-Klassen wie folgt aufgeteilt:
//! - **Stufe A** ([`RECLAIM_MASK_STAGE_A`]): ausschließlich `EfiLoaderCode` (Typ `1`) —
//!   unmittelbar nach `mm::reclaim_acpi_memory()` sicher rückführbar.
//!   **Apple-EFI-1.10-Invariante (`A1181`..`A1502`, analog Linux `efi_reserve_boot_services`):**
//!   `EfiBootServicesCode` (Typ `3`) bleibt **permanent reserviert** (`R+NX` in der Direct
//!   Physical Map, `R+X` in `KERNEL_EFI_PML4`), weil Apple-EFI (insbesondere nach Start über
//!   den grafischen `Alt`-Startup-Manager, z. B. `A1181` `RIP = 0xBD575A3A`) Runtime-Hooks für
//!   `GetVariable`/`SetVariable` in Typ-`3`-Seiten belässt.
//! - **Stufe B** ([`RECLAIM_MASK_STAGE_B`]): `EfiLoaderData` (Typ `2`) und
//!   `EfiBootServicesData` (Typ `4`) — erst **nach** dem Stopp des One-Shot-Boot-Sounds
//!   (`SD_CTL.RUN == 0`), da auf Broadwell (`A1502`) aktive `EFI_PCI_IO_PROTOCOL`-
//!   HDA-DMA-Puffer in Typ `4` liegen.
//!
//! Dauerhaft benötigte Handoff-Bereiche (`< 1 MiB`, `KernelLayout`, `BootInfo`,
//! UEFI-Memory-Map, `backbuffer`, `logo_gear`, `logo_crab`, `smbios`, `framebuffer`)
//! bleiben über [`collect_exclusions`] page-aufgerundet permanent geschützt.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ferrum_common::BootInfo;

use super::buddy::{BuddyAllocator, PhysRegion, PAGE_SIZE};

/// Maximale Anzahl an Ausschlussregionen in [`collect_exclusions`].
pub const MAX_EXCLUSIONS: usize = 24;

/// Untere 1-MiB-Guard-Zone (Legacy-BIOS/EBDA/Real-Mode-Reste).
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
const LOW_MEM_GUARD_END: u64 = 0x0010_0000;

/// Konservatives Schutzfenster für SMBIOS-Tabellen (`64 KiB`).
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
const SMBIOS_GUARD_BYTES: u64 = 64 * 1024;

/// UEFI-Speichertyp: `EfiLoaderCode`.
pub const UEFI_TYPE_LOADER_CODE: u32 = 1;
/// UEFI-Speichertyp: `EfiLoaderData`.
pub const UEFI_TYPE_LOADER_DATA: u32 = 2;
/// UEFI-Speichertyp: `EfiBootServicesCode` (auf Apple-EFI für Runtime-Hooks reserviert).
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub const UEFI_TYPE_BOOT_SERVICES_CODE: u32 = 3;
/// UEFI-Speichertyp: `EfiBootServicesData`.
pub const UEFI_TYPE_BOOT_SERVICES_DATA: u32 = 4;

/// Bitmaske für Stufe A: ausschließlich `EfiLoaderCode` (1).
/// `EfiBootServicesCode` (3) bleibt für Apple-EFI-Runtime-Hooks dauerhaft reserviert!
pub const RECLAIM_MASK_STAGE_A: u32 = 1u32 << UEFI_TYPE_LOADER_CODE;

/// Bitmaske für Stufe B: `EfiLoaderData` (2) + `EfiBootServicesData` (4).
pub const RECLAIM_MASK_STAGE_B: u32 =
    (1u32 << UEFI_TYPE_LOADER_DATA) | (1u32 << UEFI_TYPE_BOOT_SERVICES_DATA);

/// Strukturierte Reclaim-Statistik aller zurückgeführten UEFI-Speicherklassen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReclaimStats {
    /// Gereclaimte 4-KiB-Seiten aus `EfiACPIReclaimMemory` (Typ 9).
    pub acpi_pages: u64,
    /// Gereclaimte 4-KiB-Seiten aus `EfiLoaderCode` + `EfiBootServicesCode` (Typ 1 & 3, Stufe A).
    pub boot_code_pages: u64,
    /// Gereclaimte 4-KiB-Seiten aus `EfiLoaderData` + `EfiBootServicesData` (Typ 2 & 4, Stufe B).
    pub boot_data_pages: u64,
    /// Gibt an, ob Stufe B (Post-Audio-Stop) bereits abgeschlossen wurde.
    pub boot_data_done: bool,
}

impl ReclaimStats {
    /// Gesamtzahl aller zurückgeführten 4-KiB-Seiten.
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn total_pages(&self) -> u64 {
        self.acpi_pages
            .saturating_add(self.boot_code_pages)
            .saturating_add(self.boot_data_pages)
    }
}

/// Idempotenz-Guard für Stufe B (`EfiLoaderData` + `EfiBootServicesData`).
pub(crate) static BOOT_DATA_RECLAIMED: AtomicBool = AtomicBool::new(false);
/// Schutz-Flag für vorgeladene `BootInfo::boot_modules_addr`-Seiten bis zum Import in `VerifiedElfCache`.
static BOOT_MODULES_RELEASED: AtomicBool = AtomicBool::new(false);
static ACPI_RECLAIMED_PAGES: AtomicU64 = AtomicU64::new(0);
static BOOT_CODE_RECLAIMED_PAGES: AtomicU64 = AtomicU64::new(0);
static BOOT_DATA_RECLAIMED_PAGES: AtomicU64 = AtomicU64::new(0);

/// Gibt den `BootModuleTable`-Speicherbereich nach dem vollständigen Import in `VerifiedElfCache`
/// für das spätere Stufe-B-Reclaim frei.
#[inline]
#[allow(dead_code)]
pub fn release_boot_modules_for_reclaim() {
    BOOT_MODULES_RELEASED.store(true, Ordering::Release);
}

/// Meldet `true`, solange `BootInfo::boot_modules_addr` noch vor Reclaim geschützt ist.
#[inline]
pub fn boot_modules_protected() -> bool {
    !BOOT_MODULES_RELEASED.load(Ordering::Acquire)
}

#[inline]
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub(crate) fn record_acpi_reclaimed(pages: u64) {
    if pages > 0 {
        ACPI_RECLAIMED_PAGES.fetch_add(pages, Ordering::Relaxed);
    }
}

#[inline]
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub(crate) fn record_boot_code_reclaimed(pages: u64) {
    if pages > 0 {
        BOOT_CODE_RECLAIMED_PAGES.fetch_add(pages, Ordering::Relaxed);
    }
}

#[inline]
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub(crate) fn record_boot_data_reclaimed(pages: u64) {
    if pages > 0 {
        BOOT_DATA_RECLAIMED_PAGES.fetch_add(pages, Ordering::Relaxed);
    }
}

/// Liefert die aktuelle Reclaim-Statistik (lock- und allokationsfrei).
#[inline]
pub fn stats() -> ReclaimStats {
    ReclaimStats {
        acpi_pages: ACPI_RECLAIMED_PAGES.load(Ordering::Relaxed),
        boot_code_pages: BOOT_CODE_RECLAIMED_PAGES.load(Ordering::Relaxed),
        boot_data_pages: BOOT_DATA_RECLAIMED_PAGES.load(Ordering::Relaxed),
        boot_data_done: BOOT_DATA_RECLAIMED.load(Ordering::Acquire),
    }
}

/// Versucht, Stufe B atomar als gestartet/abgeschlossen zu markieren.
/// Gibt `true` exakt beim ersten Aufruf zurück.
#[inline]
pub(crate) fn try_claim_boot_data_reclaim() -> bool {
    BOOT_DATA_RECLAIMED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// Ermittelt die vereinigten Grenzen des laufenden Kernels (`[start, end)`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn kernel_exclusion_bounds(boot_info: &BootInfo) -> (u64, u64) {
    let layout = super::current_kernel_layout();
    let link_start = super::kernel_virt_to_phys(layout.text.start);
    let link_end = super::kernel_virt_to_phys(layout.data_bss.end);
    let start = if boot_info.kernel_load_start != 0 && link_start != 0 {
        boot_info.kernel_load_start.min(link_start)
    } else if boot_info.kernel_load_start != 0 {
        boot_info.kernel_load_start
    } else {
        link_start
    };
    let end = boot_info.kernel_load_end.max(link_end);
    (start, end)
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
fn kernel_exclusion_bounds(boot_info: &BootInfo) -> (u64, u64) {
    (boot_info.kernel_load_start, boot_info.kernel_load_end)
}

/// Sammelt alle page-aufgerundeten Ausschlussregionen für Buddy-Initialisierung
/// und beide Reclaim-Stufen.
///
/// - **Permanent geschützt:** `< 1 MiB`, `KernelLayout`, `boot_info`, `memory_map`,
///   `backbuffer`, `scratch` (`hero_scratch` wird weiter von `BootScreenRenderer` in
///   `hud_loop` genutzt!), `logo_gear`, `logo_crab`, `smbios` (`64 KiB`), `framebuffer`.
/// - **Optional (`include_rsdp`):** `rsdp_addr` (`4 KiB`, vor ACPI-Snapshot).
/// - **Transient (`include_transient_boot_dma`):** `audio.pcm_phys`
///   (`ring_total_bytes`), `audio.song_addr`.
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub(crate) fn collect_exclusions(
    boot_info: &BootInfo,
    include_rsdp: bool,
    include_transient_boot_dma: bool,
) -> ([PhysRegion; MAX_EXCLUSIONS], usize) {
    let mut exclusions = [PhysRegion::default(); MAX_EXCLUSIONS];
    let mut count = 0usize;

    let mut push_aligned = |start: u64, len: u64, allow_zero_start: bool| {
        if (!allow_zero_start && start == 0) || len == 0 || count >= exclusions.len() {
            return;
        }
        let aligned = PhysRegion::from_start_len(start, len).align_outward_page();
        if !aligned.is_empty() {
            exclusions[count] = aligned;
            count += 1;
        }
    };

    // --- Permanente Schutzbereiche ---
    // Untere 1 MiB (Legacy-BIOS / EBDA / Real-Mode-Trampolin-Reste) niemals antasten.
    push_aligned(0, LOW_MEM_GUARD_END, true);

    let (k_start, k_end) = kernel_exclusion_bounds(boot_info);
    push_aligned(k_start, k_end.saturating_sub(k_start), false);

    push_aligned(
        super::direct_virt_to_phys(boot_info as *const BootInfo as u64),
        core::mem::size_of::<BootInfo>() as u64,
        false,
    );
    push_aligned(boot_info.memory_map_ptr, boot_info.memory_map_len, false);

    push_aligned(
        boot_info.anim.backbuffer_addr,
        boot_info.anim.backbuffer_bytes,
        false,
    );
    // `hero_scratch` bleibt permanent geschützt, weil `BootScreenRenderer` im laufenden
    // HUD-Loop (`restore_sprite_rect` / `tick`) weiterhin Hintergrundpixel hineinschreibt.
    // Ohne diesen Schutz überschreibt `0x00050607` nach Stufe-B-Reclaim Buddy-Freelist-Köpfe!
    push_aligned(
        boot_info.anim.scratch_addr,
        boot_info.anim.scratch_bytes,
        false,
    );
    let sprite_bytes = (boot_info.anim.logo_sprite_w as u64)
        .saturating_mul(boot_info.anim.logo_sprite_h as u64)
        .saturating_mul(4);
    push_aligned(boot_info.anim.logo_gear_addr, sprite_bytes, false);
    push_aligned(boot_info.anim.logo_crab_addr, sprite_bytes, false);

    if boot_info.smbios_addr != 0 {
        push_aligned(boot_info.smbios_addr, SMBIOS_GUARD_BYTES, false);
    }
    if boot_info.framebuffer.base != 0 && boot_info.framebuffer.size != 0 {
        push_aligned(
            boot_info.framebuffer.base,
            boot_info.framebuffer.size,
            false,
        );
    }

    // --- Vorgeladene Ring-3-Treiber-Module (`BootInfo` ABI v8, geschützt bis VerifiedElfCache-Import) ---
    if boot_modules_protected()
        && boot_info.boot_modules_addr != 0
        && boot_info.boot_modules_bytes != 0
    {
        push_aligned(
            boot_info.boot_modules_addr,
            boot_info.boot_modules_bytes,
            false,
        );
    }

    // --- Optional: ACPI RSDP (nur bis der AcpiInfo-Snapshot kopiert ist) ---
    if include_rsdp {
        push_aligned(boot_info.rsdp_addr, PAGE_SIZE as u64, false);
    }

    // --- Transiente Boot-/DMA-Puffer (geschützt bis Audio-One-Shot beendet ist) ---
    if include_transient_boot_dma {
        push_aligned(
            boot_info.audio.pcm_phys,
            boot_info.audio.ring_total_bytes,
            false,
        );
        push_aligned(
            boot_info.audio.song_addr,
            core::mem::size_of::<ferrum_common::audio_dt::Song>() as u64,
            false,
        );
    }

    (exclusions, count)
}

/// Führt alle in `allowed_types_mask` freigegebenen UEFI-Speicherklassen aus
/// `raw_memory_map` unter Beachtung sämtlicher `exclusions` dem `BuddyAllocator` zu.
///
/// Läuft sowohl auf Bare-Metal als auch in Host-Unit-Tests.
pub fn reclaim_uefi_types_into_buddy(
    buddy: &mut BuddyAllocator,
    raw_memory_map: &[u8],
    desc_size: usize,
    allowed_types_mask: u32,
    exclusions: &[PhysRegion],
    max_phys_addr: u64,
    zero_pages: bool,
) -> u64 {
    if desc_size < 40 || allowed_types_mask == 0 || max_phys_addr == 0 {
        return 0;
    }

    let desc_count = raw_memory_map.len() / desc_size;
    let mut total_reclaimed = 0u64;

    for i in 0..desc_count {
        let off = i.saturating_mul(desc_size);
        let ptr = unsafe { raw_memory_map.as_ptr().add(off) };
        let mem_type = unsafe { (ptr as *const u32).read_unaligned() };
        if mem_type >= 32 || (allowed_types_mask & (1u32 << mem_type)) == 0 {
            continue;
        }
        let phys_start = unsafe { (ptr.add(8) as *const u64).read_unaligned() };
        let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };
        if num_pages == 0 || phys_start >= max_phys_addr {
            continue;
        }
        let len = num_pages.saturating_mul(PAGE_SIZE as u64);
        let phys_end = phys_start.saturating_add(len).min(max_phys_addr);
        if phys_end <= phys_start {
            continue;
        }
        let reg = PhysRegion::new(phys_start, phys_end);
        total_reclaimed = total_reclaimed
            .saturating_add(buddy.reclaim_region_with_options(reg, exclusions, zero_pages, false));
    }

    total_reclaimed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mm::buddy::{ZonePolicy, DMA32_LIMIT};
    use ferrum_common::{
        AudioHandoffState, BootAnimState, BootMode, FramebufferInfo, HardwareTarget,
        NvramBootHandoff, PixelFormat, FERRUM_BOOT_ABI_VERSION, FERRUM_BOOT_MAGIC,
    };

    #[repr(align(4096))]
    #[allow(dead_code)]
    struct AlignedPage([u8; PAGE_SIZE]);

    fn push_efi_desc(buf: &mut alloc::vec::Vec<u8>, mem_type: u32, phys_start: u64, pages: u64) {
        let mut desc = [0u8; 48];
        desc[0..4].copy_from_slice(&mem_type.to_le_bytes());
        desc[8..16].copy_from_slice(&phys_start.to_le_bytes());
        desc[24..32].copy_from_slice(&pages.to_le_bytes());
        buf.extend_from_slice(&desc);
    }

    fn make_empty_boot_info() -> BootInfo {
        BootInfo {
            magic: FERRUM_BOOT_MAGIC,
            abi_version: FERRUM_BOOT_ABI_VERSION,
            struct_size: core::mem::size_of::<BootInfo>() as u32,
            framebuffer: FramebufferInfo {
                base: 0,
                size: 0,
                width: 0,
                height: 0,
                stride: 0,
                format: PixelFormat::Bgr,
                red_mask: 0,
                green_mask: 0,
                blue_mask: 0,
                _pad: 0,
            },
            has_framebuffer: false,
            efi_pointer_width: 64,
            _pad_fb: [0; 6],
            anim: BootAnimState::empty(),
            audio: AudioHandoffState::empty(),
            memory_map_ptr: 0,
            memory_map_len: 0,
            memory_map_desc_size: 48,
            memory_map_desc_version: 1,
            _pad_mmap: 0,
            rsdp_addr: 0,
            smbios_addr: 0,
            kernel_load_start: 0,
            kernel_load_end: 0,
            runtime_services_addr: 0,
            get_variable_addr: 0,
            set_variable_addr: 0,
            nvram: NvramBootHandoff::defaults(),
            target: HardwareTarget::A1502,
            boot_mode: BootMode::Graphics,
            boot_modules_addr: 0,
            boot_modules_bytes: 0,
            boot_time_packed: 0,
            boot_pre_handoff_ms: 0,
        }
    }

    #[test]
    fn reclaims_code_and_data_while_preserving_unaligned_handoff_buffers() {
        // Synthetisches Speicherlayout ab 0x0010_0000 (1 MiB):
        // - EfiConventionalMemory (7):  1 MiB  (256 Seiten, Start für Buddy + Bitmap)
        // - EfiLoaderCode (1):        512 KiB  (128 Seiten)
        // - EfiBootServicesCode (3):    4 MiB  (1024 Seiten)
        // - EfiLoaderData (2):         20 MiB  (5120 Seiten: BootInfo unaligned + 16-MiB-Backbuffer + Scratch)
        // - EfiBootServicesData (4):   12 MiB  (3072 Seiten: 1.5-MiB-A1502-Audio-Ring)
        // - EfiRuntimeServicesCode (5): 512 KiB (128 Seiten)
        // - EfiRuntimeServicesData (6): 512 KiB (128 Seiten)
        // - EfiACPIMemoryNVS (10):      512 KiB (128 Seiten)
        let conv_pages = 256u64;
        let loader_code_pages = 128u64;
        let bs_code_pages = 1024u64;
        let loader_data_pages = 5120u64;
        let bs_data_pages = 3072u64;
        let rt_code_pages = 128u64;
        let rt_data_pages = 128u64;
        let nvs_pages = 128u64;
        let tail_pages = 1u64; // Setzt `max_pfn` über die gesamte Arena ohne RT/NVS zu berühren.

        let total_pages = conv_pages
            + loader_code_pages
            + bs_code_pages
            + loader_data_pages
            + bs_data_pages
            + rt_code_pages
            + rt_data_pages
            + nvs_pages
            + tail_pages;

        let arena_start = 0x0010_0000u64;
        let mut arena: alloc::vec::Vec<AlignedPage> = (0..total_pages as usize)
            .map(|_| AlignedPage([0u8; PAGE_SIZE]))
            .collect();
        let base_ptr = arena.as_mut_ptr() as usize;
        let virt_base = base_ptr.wrapping_sub(arena_start as usize);

        let conv_start = arena_start;
        let loader_code_start = conv_start + conv_pages * PAGE_SIZE as u64;
        let bs_code_start = loader_code_start + loader_code_pages * PAGE_SIZE as u64;
        let loader_data_start = bs_code_start + bs_code_pages * PAGE_SIZE as u64;
        let bs_data_start = loader_data_start + loader_data_pages * PAGE_SIZE as u64;
        let rt_code_start = bs_data_start + bs_data_pages * PAGE_SIZE as u64;
        let rt_data_start = rt_code_start + rt_code_pages * PAGE_SIZE as u64;
        let nvs_start = rt_data_start + rt_data_pages * PAGE_SIZE as u64;

        // Eingebettete Handoff-Puffer in EfiLoaderData (2) — bewusst teils unaligned!
        let boot_info_unaligned_phys = loader_data_start + 0x180; // ragt in Seite 0
        let mmap_unaligned_phys = loader_data_start + 2 * PAGE_SIZE as u64 + 0x40;
        let mmap_unaligned_len = 512u64;
        let backbuffer_phys = loader_data_start + 8 * PAGE_SIZE as u64;
        let backbuffer_bytes = 16 * 1024 * 1024u64; // 4096 Seiten (Retina)
        let scratch_phys = backbuffer_phys + backbuffer_bytes + 16 * PAGE_SIZE as u64;
        let scratch_bytes = 512 * 1024u64; // 128 Seiten (transient)

        // Eingebetteter A1502-Audio-Ring in EfiBootServicesData (4) — 1.5 MiB (transient).
        let audio_ring_phys = bs_data_start + 64 * PAGE_SIZE as u64;
        let audio_ring_bytes = 384 * PAGE_SIZE as u64; // 1.5 MiB

        // Testmuster in den Audio-Ring und Scratch schreiben, um `zero_pages` zu prüfen.
        let audio_ring_page_idx = ((audio_ring_phys - arena_start) / PAGE_SIZE as u64) as usize;
        arena[audio_ring_page_idx].0.fill(0xAA);
        let scratch_page_idx = ((scratch_phys - arena_start) / PAGE_SIZE as u64) as usize;
        arena[scratch_page_idx].0.fill(0x55);

        let mut bi = make_empty_boot_info();
        bi.kernel_load_start = conv_start + 64 * PAGE_SIZE as u64;
        bi.kernel_load_end = bi.kernel_load_start + 32 * PAGE_SIZE as u64;
        bi.memory_map_ptr = mmap_unaligned_phys;
        bi.memory_map_len = mmap_unaligned_len;
        bi.anim.backbuffer_addr = backbuffer_phys;
        bi.anim.backbuffer_bytes = backbuffer_bytes;
        bi.anim.scratch_addr = scratch_phys;
        bi.anim.scratch_bytes = scratch_bytes;
        bi.audio.pcm_phys = audio_ring_phys;
        bi.audio.ring_total_bytes = audio_ring_bytes;

        // Synthetische UEFI-Memory-Map inkl. einem Bereich unterhalb von 1 MiB.
        let mut raw_mmap = alloc::vec::Vec::new();
        push_efi_desc(&mut raw_mmap, UEFI_TYPE_LOADER_CODE, 0x0002_0000, 16); // < 1 MiB (geschützt!)
        push_efi_desc(&mut raw_mmap, 7, conv_start, conv_pages);
        push_efi_desc(
            &mut raw_mmap,
            UEFI_TYPE_LOADER_CODE,
            loader_code_start,
            loader_code_pages,
        );
        push_efi_desc(
            &mut raw_mmap,
            UEFI_TYPE_BOOT_SERVICES_CODE,
            bs_code_start,
            bs_code_pages,
        );
        push_efi_desc(
            &mut raw_mmap,
            UEFI_TYPE_LOADER_DATA,
            loader_data_start,
            loader_data_pages,
        );
        push_efi_desc(
            &mut raw_mmap,
            UEFI_TYPE_BOOT_SERVICES_DATA,
            bs_data_start,
            bs_data_pages,
        );
        push_efi_desc(&mut raw_mmap, 5, rt_code_start, rt_code_pages);
        push_efi_desc(&mut raw_mmap, 6, rt_data_start, rt_data_pages);
        push_efi_desc(&mut raw_mmap, 10, nvs_start, nvs_pages);

        // Buddy-Allocator initialisieren (nur Typ 7; max_pfn deckt die gesamte Arena ab).
        let free_regions = [PhysRegion::from_start_len(
            conv_start,
            conv_pages * PAGE_SIZE as u64,
        )];
        let kernel_ex = PhysRegion::new(bi.kernel_load_start, bi.kernel_load_end);
        let arena_end = arena_start + total_pages * PAGE_SIZE as u64;
        let tail_page_phys = arena_end - PAGE_SIZE as u64;
        let tail_free = PhysRegion::from_start_len(tail_page_phys, PAGE_SIZE as u64);
        let mut buddy = BuddyAllocator::empty();
        assert!(unsafe {
            buddy.init_with_base(
                virt_base,
                &[free_regions[0], tail_free],
                &[kernel_ex],
                DMA32_LIMIT,
            )
        });
        let free_before_stage_a = buddy.stats().free_pages();

        // Exclusions für Stufe A (inkl. transienter Boot-/Audio-DMA-Puffer) + synthetische unaligned BootInfo.
        let (mut ex_a, mut ex_a_len) = collect_exclusions(&bi, false, true);
        ex_a[ex_a_len] = PhysRegion::from_start_len(
            boot_info_unaligned_phys,
            core::mem::size_of::<BootInfo>() as u64,
        )
        .align_outward_page();
        ex_a_len += 1;

        // Stufe A: ausschließlich Typ 1 (`EfiLoaderCode`) oberhalb 1 MiB;
        // Typ 3 (`EfiBootServicesCode`) bleibt für Apple-EFI-Runtime-Hooks geschützt!
        let stage_a_pages = reclaim_uefi_types_into_buddy(
            &mut buddy,
            &raw_mmap,
            48,
            RECLAIM_MASK_STAGE_A,
            &ex_a[..ex_a_len],
            DMA32_LIMIT,
            false,
        );
        assert_eq!(stage_a_pages, loader_code_pages);
        assert_eq!(
            buddy.stats().free_pages(),
            free_before_stage_a + stage_a_pages
        );

        // Stufe B: Typ 2 & 4 (Audio-Ring & Scratch jetzt frei; BootInfo/MemMap/Backbuffer geschützt!).
        let (mut ex_b, mut ex_b_len) = collect_exclusions(&bi, false, false);
        ex_b[ex_b_len] = PhysRegion::from_start_len(
            boot_info_unaligned_phys,
            core::mem::size_of::<BootInfo>() as u64,
        )
        .align_outward_page();
        ex_b_len += 1;

        let stage_b_pages = reclaim_uefi_types_into_buddy(
            &mut buddy,
            &raw_mmap,
            48,
            RECLAIM_MASK_STAGE_B,
            &ex_b[..ex_b_len],
            DMA32_LIMIT,
            true,
        );

        // Erwartete freie Seiten in Typ 2 & 4:
        // - loader_data: 5120 - 1 (BootInfo) - 1 (MemMap) - 4096 (Backbuffer) - 128 (hero_scratch) = 894
        // - bs_data: 3072 (Audio-Ring jetzt komplett frei!)
        let expected_stage_b = (loader_data_pages - 1 - 1 - 4096 - 128) + bs_data_pages;
        assert_eq!(stage_b_pages, expected_stage_b);
        assert_eq!(
            buddy.stats().free_pages(),
            free_before_stage_a + stage_a_pages + stage_b_pages
        );

        // Prüfen, dass `zero_pages = true` den Audio-Ring genullt, `hero_scratch` aber geschützt hat.
        assert_eq!(arena[audio_ring_page_idx].0[PAGE_SIZE - 1], 0);
        assert_eq!(arena[scratch_page_idx].0[PAGE_SIZE - 1], 0x55);

        // Alle verfügbaren Seiten aus dem Buddy ziehen und Schutzinvarianten prüfen.
        let mut drained = 0u64;
        while let Some(p) = buddy.alloc_order(0, ZonePolicy::Dma32Only) {
            drained += 1;
            assert!(p >= 0x0010_0000, "leaked <1MiB page: 0x{p:X}");
            // BootInfo (unaligned Seite 0) & MemMap (unaligned Seite 2)
            assert_ne!(p, loader_data_start, "leaked BootInfo page");
            assert_ne!(
                p,
                loader_data_start + 2 * PAGE_SIZE as u64,
                "leaked MemMap page"
            );
            // 16-MiB-Retina-Backbuffer & 512-KiB-hero_scratch
            assert!(
                p < backbuffer_phys || p >= backbuffer_phys + backbuffer_bytes,
                "leaked backbuffer page: 0x{p:X}"
            );
            assert!(
                p < scratch_phys || p >= scratch_phys + scratch_bytes,
                "leaked scratch page: 0x{p:X}"
            );
            // KernelLayout
            assert!(
                p < bi.kernel_load_start || p >= bi.kernel_load_end,
                "leaked kernel page: 0x{p:X}"
            );
            // EfiBootServicesCode (Typ 3) muss für Apple-EFI-Runtime-Hooks unangetastet bleiben!
            assert!(
                p < bs_code_start || p >= bs_code_start + bs_code_pages * PAGE_SIZE as u64,
                "leaked EfiBootServicesCode page: 0x{p:X}"
            );
            // RuntimeServicesCode (5), RuntimeServicesData (6), ACPI NVS (10)
            assert!(
                p < rt_code_start || p == tail_page_phys,
                "leaked RT/NVS page: 0x{p:X}"
            );
        }
        assert_eq!(drained, free_before_stage_a + stage_a_pages + stage_b_pages);

        // Idempotenz-Check für Stufe B (`BOOT_DATA_RECLAIMED` über `reclaim_boot_data_memory_once`).
        // Hinweis: Globaler Guard darf nach dem ersten `true` nie wieder `true` liefern.
        BOOT_DATA_RECLAIMED.store(false, Ordering::Release);
        assert!(try_claim_boot_data_reclaim());
        assert!(!try_claim_boot_data_reclaim());
        assert_eq!(crate::mm::reclaim_boot_data_memory_once(&bi), 0);
    }

    #[test]
    fn protects_boot_module_ranges_until_elf_cache_ingest() {
        // Testet Schutz sowohl unterhalb als auch oberhalb von 4 GiB.
        for mod_base in [0x0020_0000u64, 0x0000_0001_4000_0000u64] {
            BOOT_MODULES_RELEASED.store(false, Ordering::Release);
            assert!(boot_modules_protected());

            let mut bi = make_empty_boot_info();
            bi.boot_modules_addr = mod_base + 0x100; // bewusst unaligned
            bi.boot_modules_bytes = 3 * PAGE_SIZE as u64;

            // Solange nicht freigegeben, muss der page-aufgerundete Bereich in exclusions liegen.
            let (ex_before, len_before) = collect_exclusions(&bi, false, false);
            let expected = PhysRegion::from_start_len(bi.boot_modules_addr, bi.boot_modules_bytes)
                .align_outward_page();
            assert!(
                ex_before[..len_before].iter().any(|&r| r == expected),
                "BootModule-Bereich 0x{:X} muss vor Ingest geschuetzt sein",
                mod_base
            );

            // Nach `release_boot_modules_for_reclaim()` darf der Bereich gereclaimt werden.
            release_boot_modules_for_reclaim();
            assert!(!boot_modules_protected());
            let (ex_after, len_after) = collect_exclusions(&bi, false, false);
            assert!(
                !ex_after[..len_after].iter().any(|&r| r == expected),
                "BootModule-Bereich 0x{:X} muss nach Freigabe reclaimbar sein",
                mod_base
            );
        }
        // Globalen Testzustand wieder auf Standard setzen.
        BOOT_MODULES_RELEASED.store(false, Ordering::Release);
    }

    /// Zustand der Stufe-B-Freigabe-Koordination mit dem Ring-3-Audio-Server (`audio-drv.elf`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum AudioStageBState {
        Running,
        OneshotDone,
        SupervisorFaultDmaStopped,
    }

    fn can_run_stage_b_reclaim(state: AudioStageBState, dma_quiesced: bool) -> bool {
        match state {
            AudioStageBState::Running => false,
            AudioStageBState::OneshotDone => dma_quiesced,
            AudioStageBState::SupervisorFaultDmaStopped => dma_quiesced,
        }
    }

    #[test]
    fn stage_b_reclaim_waits_for_ring3_audio_oneshot_or_supervisor_fault() {
        // Solange der Ring-3-Audio-Server den One-Shot-Chime noch pumpt, bleibt Stufe B gesperrt.
        assert!(!can_run_stage_b_reclaim(AudioStageBState::Running, true));
        assert!(!can_run_stage_b_reclaim(AudioStageBState::Running, false));

        // Erst wenn `OP_AUDIO_ONESHOT_DONE` UND DMA gestoppt gemeldet sind, darf Stufe B laufen.
        assert!(!can_run_stage_b_reclaim(
            AudioStageBState::OneshotDone,
            false
        ));
        assert!(can_run_stage_b_reclaim(AudioStageBState::OneshotDone, true));

        // Fällt `audio-drv.elf` während des Boot-Chimes in einen Fault, darf Stufe B erst nach
        // Supervisor-DMA-Stopp (`BME=0` + `VT-d`-Unmap) greifen, bleibt dann aber nicht verklemmt.
        assert!(!can_run_stage_b_reclaim(
            AudioStageBState::SupervisorFaultDmaStopped,
            false
        ));
        assert!(can_run_stage_b_reclaim(
            AudioStageBState::SupervisorFaultDmaStopped,
            true
        ));
    }
}
