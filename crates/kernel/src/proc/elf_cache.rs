//! `VerifiedElf`-Cache mit einmaliger Ed25519-Prüfung, physischem RO-Code-Sharing
//! und per-Prozess `RW`-Segment-Vorlagen (`.data`/`.bss`).
//!
//! Alle physischen Buddy-Frames (bevorzugt `ZoneNormal >= 4 GiB`, Fallback `ZoneDma32`)
//! werden ausschließlich über [`FrameBackend::phys_to_virt`] (Higher-Half Direct Physical Map)
//! initialisiert und kopiert.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use ferrum_common::uelf::{verify_user_elf64_into, AppletEntry, UserElfError, VerifiedElfPlan};

use crate::mm::sync::IrqSpinLock;

/// Maximale Anzahl gleichzeitig im Kernel-Cache gehaltener `VerifiedElf`-Objekte.
pub const MAX_CACHED_ELFS: usize = 32;

/// 4-KiB-Seitengröße.
const PAGE_SIZE: usize = 4096;

/// Eindeutige, generationssichere ID eines gecachten `VerifiedElf`-Objekts (`!= 0`).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ElfObjectId(pub u32);

impl ElfObjectId {
    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Fehler beim Verifizieren oder Zwischenspeichern eines User-`ELF64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfCacheError {
    Verify(UserElfError),
    OutOfMemory,
    CacheFull,
    InvalidObject,
}

impl From<UserElfError> for ElfCacheError {
    fn from(e: UserElfError) -> Self {
        Self::Verify(e)
    }
}

/// Austauschbares physisches Frame-Backend für `ZoneNormal`-Allokation und Direct-PhysMap-Zugriff
/// (ermöglicht `>= 4 GiB`-Host-Unit-Tests ohne Bare-Metal-Buddy).
pub trait FrameBackend {
    /// Alloziert eine 4-KiB-Seite (bevorzugt `ZoneNormal`) und nullt sie vollständig.
    fn alloc_zeroed_frame(&mut self) -> Option<u64>;
    /// Gibt eine zuvor allozierte 4-KiB-Seite frei.
    fn free_frame(&mut self, phys: u64);
    /// Übersetzt eine physische Adresse in die zugreifbare virtuelle CPU-Adresse.
    fn phys_to_virt(&self, phys: u64) -> usize;
}

/// Standard-Kernel-Backend über [`crate::mm::alloc_pages`] (`ZoneNormal` bevorzugt) und
/// [`crate::mm::phys_to_virt`].
#[derive(Clone, Copy, Debug, Default)]
pub struct KernelFrameBackend;

impl FrameBackend for KernelFrameBackend {
    fn alloc_zeroed_frame(&mut self) -> Option<u64> {
        let phys = crate::mm::alloc_pages(1)?;
        let virt = self.phys_to_virt(phys) as *mut u8;
        // SAFETY: `alloc_pages(1)` liefert eine exklusiv allozierte, 4-KiB-gemappte Seite.
        unsafe {
            core::ptr::write_bytes(virt, 0, PAGE_SIZE);
        }
        Some(phys)
    }

    fn free_frame(&mut self, phys: u64) {
        if phys != 0 {
            crate::mm::free_pages(phys, 1);
        }
    }

    #[inline]
    fn phys_to_virt(&self, phys: u64) -> usize {
        crate::mm::phys_to_virt(phys)
    }
}

/// Unveränderliches, physisch zwischen Prozessen geteiltes `RO`- oder `RX`-Segment.
#[derive(Debug)]
pub struct SharedRoSegment {
    /// 4-KiB-aligned virtuelle Startadresse im User-Adressraum.
    pub vaddr_start: u64,
    /// `true` für `.text` (`PF_R | PF_X`), `false` für `.rodata` (`PF_R`, `NX`).
    pub executable: bool,
    /// Physische Adressen der einmalig befüllten 4-KiB-Frames (in Seitenreihenfolge).
    pub frames: Vec<u64>,
}

/// Vorlage für ein pro Prozess exklusiv kopiertes `RW`-Segment (`.data` + `.bss`).
#[derive(Debug, Clone)]
pub struct RwSegmentTemplate {
    /// 4-KiB-aligned virtuelle Startadresse im User-Adressraum.
    pub vaddr_start: u64,
    /// Anzahl der 4-KiB-Seiten im User-Adressraum.
    pub page_count: usize,
    /// Byte-Offset des ersten `.data`-Bytes innerhalb der ersten Seite (`p_vaddr & 0xFFF`).
    pub offset_in_first_page: usize,
    /// Initialisierungsdaten (`elf[p_offset .. p_offset + p_filesz]`); Rest bis `page_count * 4096` ist `.bss` (0).
    pub init_bytes: Vec<u8>,
}

/// Konkrete physische RW-Instanzierung eines Prozesses (für `sys_spawn` & `Parked`-Rebirth).
#[derive(Debug)]
pub struct ProcessRwMapping {
    pub vaddr_start: u64,
    pub frames: Vec<u64>,
}

/// Unveränderliches, kryptografisch verifiziertes User-`ELF64`-Kernelobjekt.
#[derive(Debug)]
pub struct VerifiedElfObject {
    pub id: ElfObjectId,
    pub e_entry: u64,
    pub key_id: u32,
    pub ro_segments: Vec<SharedRoSegment>,
    pub rw_templates: Vec<RwSegmentTemplate>,
    pub applets: Vec<AppletEntry>,
    /// Atomarer Referenzzähler für aktives RO-Code-Sharing (`1` = Cache-Eintrag selbst).
    ro_refcount: AtomicU32,
}

impl VerifiedElfObject {
    /// Baut ein [`VerifiedElfObject`] aus einem geprüften [`VerifiedElfPlan`] auf.
    ///
    /// - Alle `RO`/`RX`-Segmente werden einmalig in frisch genullte 4-KiB-Frames geladen.
    /// - Alle `RW`-Segmente werden als kompakte Byte-Vorlage gespeichert.
    /// - Bei OOM werden bereits allozierte RO-Frames sauber zurückgegeben.
    pub fn from_plan<B: FrameBackend>(
        id: ElfObjectId,
        elf_bytes: &[u8],
        plan: &VerifiedElfPlan,
        backend: &mut B,
    ) -> Result<Self, ElfCacheError> {
        let mut ro_segments: Vec<SharedRoSegment> = Vec::new();
        let mut rw_templates: Vec<RwSegmentTemplate> = Vec::new();

        for seg in plan.segments() {
            let vaddr_start = seg.p_vaddr & !0xFFF;
            let page_off = (seg.p_vaddr & 0xFFF) as usize;
            let total_span = page_off
                .checked_add(seg.p_memsz as usize)
                .ok_or(ElfCacheError::OutOfMemory)?;
            let page_count = total_span
                .checked_add(PAGE_SIZE - 1)
                .ok_or(ElfCacheError::OutOfMemory)?
                / PAGE_SIZE;

            let file_start = seg.p_offset as usize;
            let file_len = seg.p_filesz as usize;
            let src = elf_bytes
                .get(file_start..file_start.saturating_add(file_len))
                .ok_or(ElfCacheError::Verify(UserElfError::Overflow))?;

            if seg.is_writable() {
                let mut init_bytes = Vec::new();
                if init_bytes.try_reserve_exact(src.len()).is_err() {
                    free_ro_list(&mut ro_segments, backend);
                    return Err(ElfCacheError::OutOfMemory);
                }
                init_bytes.extend_from_slice(src);
                rw_templates.push(RwSegmentTemplate {
                    vaddr_start,
                    page_count,
                    offset_in_first_page: page_off,
                    init_bytes,
                });
            } else {
                let mut frames = Vec::new();
                if frames.try_reserve_exact(page_count).is_err() {
                    free_ro_list(&mut ro_segments, backend);
                    return Err(ElfCacheError::OutOfMemory);
                }
                for _ in 0..page_count {
                    let Some(phys) = backend.alloc_zeroed_frame() else {
                        for f in frames {
                            backend.free_frame(f);
                        }
                        free_ro_list(&mut ro_segments, backend);
                        return Err(ElfCacheError::OutOfMemory);
                    };
                    frames.push(phys);
                }
                copy_bytes_into_frames(&frames, page_off, src, backend);
                ro_segments.push(SharedRoSegment {
                    vaddr_start,
                    executable: seg.is_executable(),
                    frames,
                });
            }
        }

        let mut applets = Vec::new();
        for app in plan.applets() {
            applets.push(*app);
        }

        Ok(Self {
            id,
            e_entry: plan.e_entry,
            key_id: plan.sig_desc.key_id,
            ro_segments,
            rw_templates,
            applets,
            ro_refcount: AtomicU32::new(1),
        })
    }

    /// Erhöht den atomaren RO-Code-Sharing-Referenzzähler (beim Prozess-Spawn / Handle-Clone).
    #[inline]
    pub fn acquire_ref(&self) -> u32 {
        self.ro_refcount.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Dekrementiert den atomaren RO-Code-Sharing-Referenzzähler.
    #[inline]
    pub fn release_ref(&self) -> u32 {
        self.ro_refcount
            .fetch_sub(1, Ordering::AcqRel)
            .saturating_sub(1)
    }

    /// Aktueller RO-Sharing-Referenzzähler (`1` = nur Cache, `> 1` = aktive/geparkte Prozesse).
    #[inline]
    pub fn refcount(&self) -> u32 {
        self.ro_refcount.load(Ordering::Acquire)
    }

    /// Liefert den Applet-Eintrag an `applet_idx`.
    #[inline]
    pub fn applet(&self, applet_idx: usize) -> Option<&AppletEntry> {
        self.applets.get(applet_idx)
    }

    /// Sucht ein Applet anhand seines Namens (z. B. `"mem"`, `"date"`).
    pub fn find_applet_by_name(&self, name: &str) -> Option<(usize, &AppletEntry)> {
        self.applets
            .iter()
            .enumerate()
            .find(|(_, a)| a.name_str() == name)
    }

    /// Gesamtanzahl physisch geteilter 4-KiB-RO/RX-Frames dieses Images.
    pub fn ro_frame_count(&self) -> usize {
        self.ro_segments.iter().map(|s| s.frames.len()).sum()
    }

    /// Alloziert frische, prozess-exklusive RW-Frames (`.data` kopiert, `.bss` genullt).
    pub fn clone_rw_into_frames<B: FrameBackend>(
        &self,
        backend: &mut B,
    ) -> Result<Vec<ProcessRwMapping>, ElfCacheError> {
        let mut out = Vec::with_capacity(self.rw_templates.len());
        for tmpl in &self.rw_templates {
            let mut frames = Vec::new();
            if frames.try_reserve_exact(tmpl.page_count).is_err() {
                free_rw_mappings(&mut out, backend);
                return Err(ElfCacheError::OutOfMemory);
            }
            for _ in 0..tmpl.page_count {
                let Some(phys) = backend.alloc_zeroed_frame() else {
                    for f in frames {
                        backend.free_frame(f);
                    }
                    free_rw_mappings(&mut out, backend);
                    return Err(ElfCacheError::OutOfMemory);
                };
                frames.push(phys);
            }
            copy_bytes_into_frames(
                &frames,
                tmpl.offset_in_first_page,
                &tmpl.init_bytes,
                backend,
            );
            out.push(ProcessRwMapping {
                vaddr_start: tmpl.vaddr_start,
                frames,
            });
        }
        Ok(out)
    }

    /// Stellt `.data` aus der Vorlage wieder her und nullt `.bss` in bereits alloziierten
    /// RW-Frames (für `Parked` → `Ready` Fast-Rebirth ohne Buddy-Churn!).
    pub fn restore_rw_in_place<B: FrameBackend>(
        &self,
        mappings: &[ProcessRwMapping],
        backend: &B,
    ) -> bool {
        if mappings.len() != self.rw_templates.len() {
            return false;
        }
        for (tmpl, mapping) in self.rw_templates.iter().zip(mappings.iter()) {
            if mapping.vaddr_start != tmpl.vaddr_start || mapping.frames.len() != tmpl.page_count {
                return false;
            }
            for &phys in &mapping.frames {
                let dst = backend.phys_to_virt(phys) as *mut u8;
                // SAFETY: Frame gehört exklusiv dieser geparkten Prozess-Hülle.
                unsafe {
                    core::ptr::write_bytes(dst, 0, PAGE_SIZE);
                }
            }
            copy_bytes_into_frames(
                &mapping.frames,
                tmpl.offset_in_first_page,
                &tmpl.init_bytes,
                backend,
            );
        }
        true
    }

    /// Gibt alle physisch geteilten RO/RX-Frames dieses Objekts frei (nur bei Eviction!).
    pub fn free_ro_frames<B: FrameBackend>(&mut self, backend: &mut B) {
        free_ro_list(&mut self.ro_segments, backend);
    }
}

/// Gibt alle RW-Frames einer Prozess-Instanz sauber zurück.
pub fn free_rw_mappings<B: FrameBackend>(mappings: &mut Vec<ProcessRwMapping>, backend: &mut B) {
    for m in mappings.drain(..) {
        for phys in m.frames {
            backend.free_frame(phys);
        }
    }
}

fn free_ro_list<B: FrameBackend>(segments: &mut Vec<SharedRoSegment>, backend: &mut B) {
    for seg in segments.drain(..) {
        for phys in seg.frames {
            backend.free_frame(phys);
        }
    }
}

/// Kopiert `src` seitenweise ab `first_page_offset` über [`FrameBackend::phys_to_virt`]
/// in eine Liste physischer 4-KiB-Frames.
fn copy_bytes_into_frames<B: FrameBackend>(
    frames: &[u64],
    first_page_offset: usize,
    src: &[u8],
    backend: &B,
) {
    let mut rem = src;
    let mut page_idx = first_page_offset / PAGE_SIZE;
    let mut off_in_page = first_page_offset % PAGE_SIZE;

    while !rem.is_empty() && page_idx < frames.len() {
        let take = (PAGE_SIZE - off_in_page).min(rem.len());
        let dst = (backend.phys_to_virt(frames[page_idx]) + off_in_page) as *mut u8;
        // SAFETY: `frames[page_idx]` ist ein exklusiver 4-KiB-Frame, `off_in_page + take <= 4096`.
        unsafe {
            core::ptr::copy_nonoverlapping(rem.as_ptr(), dst, take);
        }
        rem = &rem[take..];
        page_idx += 1;
        off_in_page = 0;
    }
}

/// Kernel-Cache für bis zu [`MAX_CACHED_ELFS`] (`32`) kryptografisch geprüfte `ELF64`-Images.
pub struct VerifiedElfCache {
    slots: [Option<Arc<VerifiedElfObject>>; MAX_CACHED_ELFS],
    next_id: u32,
}

impl Default for VerifiedElfCache {
    fn default() -> Self {
        Self::new()
    }
}

impl VerifiedElfCache {
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; MAX_CACHED_ELFS],
            next_id: 1,
        }
    }

    /// Prüft `elf_bytes` einmalig per Ed25519 + `W^X` und legt das Ergebnis im Cache ab.
    ///
    /// Alloziert [`VerifiedElfPlan`] auf dem Heap (schont den `16-KiB`-Kernel-Stack!).
    #[inline(never)]
    pub fn verify_and_insert<B: FrameBackend>(
        &mut self,
        elf_bytes: &[u8],
        trusted_pubkey: &[u8; 32],
        expected_key_id: u32,
        backend: &mut B,
    ) -> Result<ElfObjectId, ElfCacheError> {
        let slot_idx = self
            .slots
            .iter()
            .position(|s| s.is_none())
            .ok_or(ElfCacheError::CacheFull)?;

        // `VerifiedElfPlan` (~1,5 KiB) via `alloc_zeroed` auf dem Heap anlegen.
        let layout = core::alloc::Layout::new::<VerifiedElfPlan>();
        let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut VerifiedElfPlan };
        if raw.is_null() {
            return Err(ElfCacheError::OutOfMemory);
        }
        let mut plan = unsafe {
            (*raw).reset();
            Box::from_raw(raw)
        };

        verify_user_elf64_into(elf_bytes, trusted_pubkey, expected_key_id, &mut plan)?;

        let id = ElfObjectId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);

        let obj = VerifiedElfObject::from_plan(id, elf_bytes, &plan, backend)?;
        self.slots[slot_idx] = Some(Arc::new(obj));
        Ok(id)
    }

    /// Liefert ein geteiltes `Arc`-Handle auf das gecachte Objekt für `O(1)`-`sys_spawn`.
    pub fn get(&self, id: ElfObjectId) -> Option<Arc<VerifiedElfObject>> {
        if !id.is_valid() {
            return None;
        }
        self.slots
            .iter()
            .flatten()
            .find(|obj| obj.id == id)
            .cloned()
    }

    /// Anzahl aktuell gecachter `VerifiedElf`-Objekte.
    pub fn count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Entfernt ein unbenutztes Objekt (`refcount == 1` und `Arc::strong_count == 1`) und
    /// gibt dessen physische RO-Frames frei.
    pub fn remove_if_unused<B: FrameBackend>(&mut self, id: ElfObjectId, backend: &mut B) -> bool {
        let Some(pos) = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|o| o.id == id))
        else {
            return false;
        };
        let can_drop = self.slots[pos]
            .as_ref()
            .is_some_and(|o| o.refcount() <= 1 && Arc::strong_count(o) == 1);
        if !can_drop {
            return false;
        }
        if let Some(arc) = self.slots[pos].take() {
            if let Ok(mut obj) = Arc::try_unwrap(arc) {
                obj.free_ro_frames(backend);
                return true;
            }
        }
        false
    }
}

/// Globaler, IRQ-sicherer `VerifiedElf`-Cache des Kernels (bis zu `32` signierte Binaries).
pub static VERIFIED_ELF_CACHE: IrqSpinLock<VerifiedElfCache> =
    IrqSpinLock::new(VerifiedElfCache::new());

/// Verifiziert ein User-`ELF64` gegen `trusted_pubkey` + `expected_key_id` und legt es
/// im globalen [`VERIFIED_ELF_CACHE`] ab (verwendet `ZoneNormal`-bevorzugte Buddy-Frames).
#[inline(never)]
pub fn verify_and_cache_elf(
    elf_bytes: &[u8],
    trusted_pubkey: &[u8; 32],
    expected_key_id: u32,
) -> Result<ElfObjectId, ElfCacheError> {
    let mut backend = KernelFrameBackend;
    VERIFIED_ELF_CACHE.lock().verify_and_insert(
        elf_bytes,
        trusted_pubkey,
        expected_key_id,
        &mut backend,
    )
}

/// Liefert ein geteiltes Handle auf ein bereits verifiziertes `ELF64`-Objekt.
pub fn lookup_verified_elf(id: ElfObjectId) -> Option<Arc<VerifiedElfObject>> {
    VERIFIED_ELF_CACHE.lock().get(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_common::ed25519::sign_for_test_bytes;
    use ferrum_common::uelf::{
        ELF_SIG_DOMAIN, FERRUM_NOTE_NAME, NOTE_TYPE_APPLETS1, NOTE_TYPE_SIG1, PF_R, PF_W, PF_X,
    };

    /// Simuliert `ZoneNormal`-Frames strikt `>= 4 GiB` (`0x1_2000_0000`) über einen Host-Arena-Puffer.
    struct MockHighMemBackend {
        base_phys: u64,
        arena: Box<[u8]>,
        used: Vec<bool>,
    }

    impl MockHighMemBackend {
        fn new(num_pages: usize) -> Self {
            Self {
                base_phys: 0x0000_0001_2000_0000, // 4,5 GiB (oberhalb 4 GiB!)
                arena: alloc::vec![0xCCu8; num_pages * PAGE_SIZE].into_boxed_slice(),
                used: alloc::vec![false; num_pages],
            }
        }

        fn used_count(&self) -> usize {
            self.used.iter().filter(|&&u| u).count()
        }

        fn read_slice(&self, phys: u64, off: usize, len: usize) -> &[u8] {
            let idx = ((phys - self.base_phys) as usize) / PAGE_SIZE;
            let base = idx * PAGE_SIZE + off;
            &self.arena[base..base + len]
        }
    }

    impl FrameBackend for MockHighMemBackend {
        fn alloc_zeroed_frame(&mut self) -> Option<u64> {
            let idx = self.used.iter().position(|&u| !u)?;
            self.used[idx] = true;
            let start = idx * PAGE_SIZE;
            self.arena[start..start + PAGE_SIZE].fill(0);
            Some(self.base_phys + (start as u64))
        }

        fn free_frame(&mut self, phys: u64) {
            if phys >= self.base_phys {
                let idx = ((phys - self.base_phys) as usize) / PAGE_SIZE;
                if idx < self.used.len() {
                    self.used[idx] = false;
                }
            }
        }

        fn phys_to_virt(&self, phys: u64) -> usize {
            assert!(
                phys >= self.base_phys,
                "phys 0x{:X} unterhalb ZoneNormal-Basis",
                phys
            );
            let off = (phys - self.base_phys) as usize;
            assert!(off < self.arena.len());
            (self.arena.as_ptr() as usize) + off
        }
    }

    fn build_signed_test_elf() -> ([u8; 32], Vec<u8>) {
        let seed = [0x33u8; 32];
        let text = [0x55u8, 0x48, 0x89, 0xE5, 0xC3];
        let rodata = *b"FERRUM_RODATA_OK";
        let data = [0xAAu8, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];

        let mut n0 = [0u8; 16];
        n0[..3].copy_from_slice(b"mem");
        let app0 = AppletEntry {
            name: n0,
            entry_vaddr: 0x0040_1000,
            required_caps: 0x03,
            stack_pages: 4,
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

        let segs: [(u64, u64, u64, u32, &[u8]); 3] = [
            (0x0040_1000, 0x1000, 4096, PF_R | PF_X, &text),
            (0x0040_2000, 0x2000, 4096, PF_R, &rodata),
            (0x0040_3000, 0x3000, 8192, PF_R | PF_W, &data),
        ];
        for &(va, _, msz, fl, bytes) in &segs {
            msg.extend_from_slice(&va.to_le_bytes());
            msg.extend_from_slice(&msz.to_le_bytes());
            msg.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            msg.extend_from_slice(&fl.to_le_bytes());
            msg.extend_from_slice(&4096u64.to_le_bytes());
            msg.extend_from_slice(bytes);
        }
        let (pubkey, sig) = sign_for_test_bytes(&seed, &msg);

        let mut buf = alloc::vec![0u8; 0x4000];
        for &(_, off, _, _, bytes) in &segs {
            let o = off as usize;
            buf[o..o + bytes.len()].copy_from_slice(bytes);
        }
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
        buf[56..58].copy_from_slice(&4u16.to_le_bytes());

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
        for (i, &(va, off, msz, fl, bytes)) in segs.iter().enumerate() {
            write_ph(&mut buf, i, 1, fl, off, va, bytes.len() as u64, msz, 4096);
        }
        write_ph(&mut buf, 3, 4, PF_R, note_off, 0, note_len, 0, 4);
        (pubkey, buf)
    }

    #[test]
    fn shares_ro_frames_and_clones_rw_template_above_4gib() {
        let (pubkey, elf) = build_signed_test_elf();
        let mut backend = MockHighMemBackend::new(32);
        let mut cache = VerifiedElfCache::new();

        let id = cache
            .verify_and_insert(&elf, &pubkey, 1, &mut backend)
            .expect("verify_and_insert above 4 GiB");
        assert_eq!(cache.count(), 1);
        let obj = cache.get(id).expect("cached object present");

        // 2 RO-Segmente (.text + .rodata) liegen physisch oberhalb 4 GiB und sind sauber initialisiert.
        assert_eq!(obj.ro_segments.len(), 2);
        assert_eq!(obj.ro_frame_count(), 2);
        let text_phys = obj.ro_segments[0].frames[0];
        let ro_phys = obj.ro_segments[1].frames[0];
        assert!(text_phys >= 0x0000_0001_0000_0000);
        assert!(ro_phys >= 0x0000_0001_0000_0000);
        assert!(obj.ro_segments[0].executable);
        assert!(!obj.ro_segments[1].executable);
        assert_eq!(
            backend.read_slice(text_phys, 0, 5),
            &[0x55, 0x48, 0x89, 0xE5, 0xC3]
        );
        // Rest der .text-Seite ist genullt (kein 0xCC-Schmutz aus der Arena!).
        assert_eq!(backend.read_slice(text_phys, 5, 16), &[0u8; 16]);
        assert_eq!(backend.read_slice(ro_phys, 0, 16), b"FERRUM_RODATA_OK");

        // RO-Code-Sharing-Refcount über 2 Prozesse prüfen.
        assert_eq!(obj.refcount(), 1);
        assert_eq!(obj.acquire_ref(), 2);
        assert_eq!(obj.acquire_ref(), 3);
        // Solange Prozesse Referenzen halten, darf Eviction das Objekt nicht freigeben.
        assert!(!cache.remove_if_unused(id, &mut backend));

        // 2 unabhängige RW-Klone (.data + 4 KiB .bss = 2 Seiten je Prozess) oberhalb 4 GiB.
        let mut rw_a = obj
            .clone_rw_into_frames(&mut backend)
            .expect("clone rw proc A");
        let mut rw_b = obj
            .clone_rw_into_frames(&mut backend)
            .expect("clone rw proc B");
        assert_eq!(rw_a.len(), 1);
        assert_eq!(rw_a[0].frames.len(), 2);
        assert_ne!(rw_a[0].frames[0], rw_b[0].frames[0]);
        assert!(rw_a[0].frames[0] >= 0x0000_0001_0000_0000);
        assert!(rw_b[0].frames[1] >= 0x0000_0001_0000_0000);
        assert_eq!(
            backend.read_slice(rw_a[0].frames[0], 0, 6),
            &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]
        );
        // .bss-Seite komplett genullt.
        assert_eq!(backend.read_slice(rw_a[0].frames[1], 0, 32), &[0u8; 32]);

        // Mutation in Prozess A darf Prozess B nicht beeinflussen und muss durch `restore_rw_in_place`
        // (Parked Fast-Rebirth) sauber rückgesetzt werden.
        unsafe {
            let p_a0 = backend.phys_to_virt(rw_a[0].frames[0]) as *mut u8;
            *p_a0 = 0x42;
            let p_a1 = backend.phys_to_virt(rw_a[0].frames[1]) as *mut u8;
            *p_a1 = 0x99;
        }
        assert_eq!(backend.read_slice(rw_b[0].frames[0], 0, 1), &[0xAA]);
        assert!(obj.restore_rw_in_place(&rw_a, &backend));
        assert_eq!(backend.read_slice(rw_a[0].frames[0], 0, 1), &[0xAA]);
        assert_eq!(backend.read_slice(rw_a[0].frames[1], 0, 1), &[0x00]);

        // Alles sauber freigeben -> 0 Frame-Leaks!
        free_rw_mappings(&mut rw_a, &mut backend);
        free_rw_mappings(&mut rw_b, &mut backend);
        assert_eq!(obj.release_ref(), 2);
        assert_eq!(obj.release_ref(), 1);
        drop(obj);
        assert!(cache.remove_if_unused(id, &mut backend));
        assert_eq!(cache.count(), 0);
        assert_eq!(backend.used_count(), 0);
    }
}
