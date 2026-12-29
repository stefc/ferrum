//! Dynamischer `FgfFontSet`-Verwalter und `alloc_zeroed`-sicherer LRU-`FgfGlyphCache`
//! für `jetbrains-mono.fgf` (Primär) und `boot.fgf` (Fallback).
//!
//! - Übernimmt beim frühen Kernel-Start alle `BOOT_MOD_FLAG_FONT`-Dateien aus `BootModuleTable`
//!   (`BootInfo` ABI v8, `0` Ring-0-Dateisystemcode!).
//! - Feste Fastpath-Slots `0..212` für `ASCII 0x20..=0x7E` + `§ ° µ Ä Ö Ü ß ä ö ü €` (`O(1)`).
//! - Dynamischer LRU-Slot-Pool (`212..MAX_CACHE_SLOTS`) mit offen adressierter Hash-Tabelle
//!   für Nerd-Font-PUA-Icons, Ligaturen, Italic, SubScale und Double-Width (`0` Heap-Allokationen
//!   während des `120-Hz`-Frame-Renderings!).

#![cfg_attr(all(target_arch = "x86_64", target_os = "none"), allow(dead_code))]

use alloc::vec;
use alloc::vec::Vec;

use ferrum_common::fgf::{FgfHeader, FgfStyleReq, KernelFgfDecoder};

use crate::mm::sync::IrqSpinLock;

/// ASCII `0x20..=0x7E` = 95 Zeichen.
pub const HOT_ASCII_COUNT: usize = 95;
/// 11 häufige europäische Sonderzeichen (`§ ° µ Ä Ö Ü ß ä ö ü €`).
pub const HOT_EXTRA_COUNT: usize = 11;
/// Gesamtzahl heißer Fastpath-Glyphen pro Schnitt (`106`).
pub const HOT_GLYPHS_PER_STYLE: usize = HOT_ASCII_COUNT + HOT_EXTRA_COUNT;
/// Feste Fastpath-Slots `0..212` (Regular + Bold).
pub const DYNAMIC_LRU_START: usize = HOT_GLYPHS_PER_STYLE * 2;
/// Standard-Gesamtkapazität des LRU-Slot-Pools (`384` Slots: `212` fest + `172` dynamisch LRU).
pub const DEFAULT_MAX_CACHE_SLOTS: usize = 384;
/// Größe der offen adressierten Hash-Tabelle (Zweierpotenz >= 2 × dynamische Slots).
const HASH_CAP: usize = 512;

/// Stil-Flag-Bits für den Cache-Schlüssel (`u8`, rein ganzzahlig — keine Enum-Niche!).
pub const STYLE_REGULAR: u8 = 0;
pub const STYLE_BOLD: u8 = 1 << 0;
pub const STYLE_ITALIC: u8 = 1 << 1;
pub const STYLE_SUB_SCALE: u8 = 1 << 2;
pub const STYLE_WIDE_RIGHT_HALF: u8 = 1 << 3;

/// Herkunft einer aufgelösten Glyphe in der Fallback-Kette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum GlyphSource {
    /// Aus `jetbrains-mono.fgf` (`Tier 2/3`).
    PrimaryJetBrains = 1,
    /// Aus `boot.fgf` (`Tier 1`).
    FallbackBoot = 2,
    /// Deterministische `.notdef`-Tofu-Box.
    NotDefTofu = 3,
}

/// Metadaten-Zusammenfassung des Font-Sets für `fonts`-Diagnose und On-Screen-Logs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FgfFontSetStatus {
    pub primary_loaded: bool,
    pub primary_bytes: usize,
    pub primary_glyphs: u16,
    pub primary_tier: u8,
    pub primary_crc32: u32,
    pub fallback_loaded: bool,
    pub fallback_bytes: usize,
    pub fallback_glyphs: u16,
    pub fallback_tier: u8,
    pub fallback_crc32: u32,
    pub error_count: u32,
}

/// Hält die im Kernel-Heap liegenden `.fgf`-Bytes (`jetbrains-mono.fgf` + `boot.fgf`).
pub struct FgfFontSet {
    primary_raw: Vec<u8>,
    fallback_raw: Vec<u8>,
    status: FgfFontSetStatus,
    first_error: [u8; 128],
    first_error_len: usize,
}

impl FgfFontSet {
    /// Erzeugt ein leeres `FgfFontSet` (const-fähig für globale statische Initialisierung).
    pub const fn empty() -> Self {
        Self {
            primary_raw: Vec::new(),
            fallback_raw: Vec::new(),
            status: FgfFontSetStatus {
                primary_loaded: false,
                primary_bytes: 0,
                primary_glyphs: 0,
                primary_tier: 0,
                primary_crc32: 0,
                fallback_loaded: false,
                fallback_bytes: 0,
                fallback_glyphs: 0,
                fallback_tier: 0,
                fallback_crc32: 0,
                error_count: 0,
            },
            first_error: [0; 128],
            first_error_len: 0,
        }
    }

    fn record_first_error(&mut self, msg: &str) {
        self.status.error_count = self.status.error_count.saturating_add(1);
        if self.first_error_len == 0 {
            let b = msg.as_bytes();
            let n = b.len().min(self.first_error.len());
            self.first_error[..n].copy_from_slice(&b[..n]);
            self.first_error_len = n;
        }
    }

    /// Liefert die erste eingefrorene `[FGF-ERR]`-Diagnosezeile (falls vorhanden).
    pub fn first_error_str(&self) -> Option<&str> {
        if self.first_error_len == 0 {
            None
        } else {
            core::str::from_utf8(&self.first_error[..self.first_error_len]).ok()
        }
    }

    /// Validiert und übernimmt `jetbrains-mono.fgf` als Primär-Font.
    pub fn load_primary(&mut self, bytes: &[u8]) -> Result<FgfHeader, &'static str> {
        match KernelFgfDecoder::parse(bytes) {
            Ok(dec) => {
                let hdr = *dec.header();
                self.primary_raw.clear();
                self.primary_raw.extend_from_slice(bytes);
                self.status.primary_loaded = true;
                self.status.primary_bytes = bytes.len();
                self.status.primary_glyphs = hdr.glyph_count;
                self.status.primary_tier = hdr.max_file_tier;
                self.status.primary_crc32 = hdr.crc32;
                Ok(hdr)
            }
            Err(_) => {
                self.record_first_error(
                    "[FGF-ERR] file=jetbrains-mono.fgf reason=InvalidOrBadCrc32 fallback=boot.fgf",
                );
                Err("invalid jetbrains-mono.fgf")
            }
        }
    }

    /// Validiert und übernimmt `boot.fgf` als Fallback-Font.
    pub fn load_fallback(&mut self, bytes: &[u8]) -> Result<FgfHeader, &'static str> {
        match KernelFgfDecoder::parse(bytes) {
            Ok(dec) => {
                let hdr = *dec.header();
                self.fallback_raw.clear();
                self.fallback_raw.extend_from_slice(bytes);
                self.status.fallback_loaded = true;
                self.status.fallback_bytes = bytes.len();
                self.status.fallback_glyphs = hdr.glyph_count;
                self.status.fallback_tier = hdr.max_file_tier;
                self.status.fallback_crc32 = hdr.crc32;
                Ok(hdr)
            }
            Err(_) => {
                self.record_first_error(
                    "[FGF-ERR] file=boot.fgf reason=InvalidOrBadCrc32 fallback=notdef",
                );
                Err("invalid boot.fgf")
            }
        }
    }

    #[inline]
    pub const fn status(&self) -> FgfFontSetStatus {
        self.status
    }

    #[inline]
    pub fn primary_decoder(&self) -> Option<KernelFgfDecoder<'_>> {
        if self.status.primary_loaded {
            KernelFgfDecoder::parse(&self.primary_raw).ok()
        } else {
            None
        }
    }

    #[inline]
    pub fn fallback_decoder(&self) -> Option<KernelFgfDecoder<'_>> {
        if self.status.fallback_loaded {
            KernelFgfDecoder::parse(&self.fallback_raw).ok()
        } else {
            None
        }
    }

    /// Rasterisiert eine Glyphe über die Fallback-Kette (`jetbrains-mono.fgf -> boot.fgf -> .notdef`)
    /// in einen Caller-Alpha-Puffer (`(cell_w + 2*gutter_px) * (cell_h + 2*gutter_px)`) mit
    /// `ss × ss` Scanline-SSAA, analytischer Bold-Kontur-Verdickung (`FGF_SPEC.md` §5.1) und
    /// pixelgenauem Baseline-Snapping (identische Geometrie zum `v0.12`-Atlas).
    #[allow(clippy::too_many_arguments)]
    pub fn rasterize_glyph_into_slot(
        &self,
        codepoint: u32,
        style_flags: u8,
        cell_w: usize,
        cell_h: usize,
        gutter_px: usize,
        ss: usize,
        out_alpha: &mut [u8],
    ) -> (GlyphSource, bool) {
        use ferrum_font::{embolden_closed_edges, rasterize_edges_ssaa};

        let slot_w = cell_w + gutter_px * 2;
        let slot_h = cell_h + gutter_px * 2;
        let is_bold = (style_flags & STYLE_BOLD) != 0;
        let style = FgfStyleReq {
            weight: if is_bold { 700 } else { 400 },
            italic: (style_flags & STYLE_ITALIC) != 0,
            palette_idx: 0,
        };
        let mut edges = Vec::new();

        // 1. Primär: jetbrains-mono.fgf
        if let Some(dec) = self.primary_decoder() {
            if let Some(gid) = dec.find_gid(codepoint) {
                edges.clear();
                if let Ok(ev) = dec.eval_gid(gid, style, |e| edges.push(e)) {
                    let dw = ev.double_width;
                    if !edges.is_empty() {
                        let hdr = dec.header();
                        if is_bold {
                            let em = (hdr.units_per_em as f32).max(100.0);
                            // Symmetrische Stammverstärkung (Regular ~88 -> Bold ~124 EM bei EM=1000)
                            embolden_closed_edges(
                                &mut edges,
                                em * 0.018,
                                em * 0.013,
                                hdr.y_axis_down,
                            );
                        }
                        let scale = cell_w as f32 / (hdr.default_advance as f32).max(1.0);
                        let tx = gutter_px as f32
                            + if (style_flags & STYLE_WIDE_RIGHT_HALF) != 0 {
                                -(cell_w as f32)
                            } else {
                                0.0
                            };
                        // Exakte v0.12-Baseline + Blue-Zone-Pixel-Snapping auf Non-Retina (`cell_h <= 32`)
                        let raw_baseline_y = gutter_px as f32 + cell_h as f32 * 0.77;
                        let baseline_y = if cell_h <= 32 {
                            (raw_baseline_y + 0.5) as i32 as f32
                        } else {
                            raw_baseline_y
                        };
                        let ty = if hdr.y_axis_down {
                            gutter_px as f32
                        } else {
                            slot_h as f32 - baseline_y
                        };
                        rasterize_edges_ssaa(
                            &edges,
                            scale,
                            tx,
                            ty,
                            hdr.y_axis_down,
                            slot_w,
                            slot_h,
                            ss,
                            out_alpha,
                        );
                    }
                    return (GlyphSource::PrimaryJetBrains, dw);
                }
            }
        }

        // 2. Fallback: boot.fgf
        if let Some(dec) = self.fallback_decoder() {
            if let Some(gid) = dec.find_gid(codepoint) {
                edges.clear();
                if let Ok(ev) = dec.eval_gid(gid, style, |e| edges.push(e)) {
                    if !edges.is_empty() {
                        let hdr = dec.header();
                        let cap_h = (hdr.cap_height as f32).max(1.0);
                        let scale = (cell_h as f32 * 0.68) / cap_h;
                        let ty = gutter_px as f32 + cell_h as f32 * 0.14;
                        let stroke_mult = if is_bold { 0.095 } else { 0.065 };
                        for e in &mut edges {
                            if e.stroke_r <= 0.0 {
                                e.stroke_r = (cap_h * stroke_mult).max(4.0);
                            }
                        }
                        rasterize_edges_ssaa(
                            &edges,
                            scale,
                            gutter_px as f32 + 1.0,
                            ty,
                            hdr.y_axis_down,
                            slot_w,
                            slot_h,
                            ss,
                            out_alpha,
                        );
                    }
                    return (GlyphSource::FallbackBoot, ev.double_width);
                }
            }
        }

        // 3. Deterministische `.notdef`-Tofu-Box (niemals stiller Leerzeichen-Drop!)
        if gutter_px == 0 {
            draw_notdef_tofu(cell_w, cell_h, out_alpha);
        } else {
            let mut inner = vec![0u8; cell_w * cell_h];
            draw_notdef_tofu(cell_w, cell_h, &mut inner);
            for cy in 0..cell_h {
                let dst = (cy + gutter_px) * slot_w + gutter_px;
                let src = cy * cell_w;
                out_alpha[dst..dst + cell_w].copy_from_slice(&inner[src..src + cell_w]);
            }
        }
        (GlyphSource::NotDefTofu, false)
    }

    /// Rasterisiert eine Glyphe über die Fallback-Kette (`jetbrains-mono.fgf -> boot.fgf -> .notdef`)
    /// in einen Caller-Alpha-Puffer (`cell_w * cell_h`).
    pub fn rasterize_glyph(
        &self,
        codepoint: u32,
        style_flags: u8,
        cell_w: usize,
        cell_h: usize,
        out_alpha: &mut [u8],
    ) -> (GlyphSource, bool) {
        let ss = if cell_h >= 36 { 2 } else { 4 };
        self.rasterize_glyph_into_slot(codepoint, style_flags, cell_w, cell_h, 0, ss, out_alpha)
    }
}

/// Zeichnet eine deterministische 1-px-Tofu-Box mit kleinem Innenkreuz in `out_alpha`.
fn draw_notdef_tofu(w: usize, h: usize, out_alpha: &mut [u8]) {
    if w < 4 || h < 6 || out_alpha.len() < w * h {
        return;
    }
    let x0 = 1usize;
    let x1 = w - 2;
    let y0 = h / 6;
    let y1 = h - h / 5;
    for x in x0..=x1 {
        out_alpha[y0 * w + x] = 220;
        out_alpha[y1 * w + x] = 220;
    }
    for y in y0..=y1 {
        out_alpha[y * w + x0] = 220;
        out_alpha[y * w + x1] = 220;
    }
    let mx = (x0 + x1) / 2;
    let my = (y0 + y1) / 2;
    out_alpha[my * w + mx] = 200;
}

/// Globales Kernel-`FgfFontSet` (befüllt beim Boot aus `BootModuleTable`, `0` Ring-0-FS-Code).
pub static GLOBAL_FONT_SET: IrqSpinLock<FgfFontSet> = IrqSpinLock::new(FgfFontSet::empty());

/// Übernimmt alle `BOOT_MOD_FLAG_FONT`-Module aus `BootInfo::boot_modules_addr` in [`GLOBAL_FONT_SET`].
pub fn ingest_boot_fonts(boot_info: &ferrum_common::BootInfo) -> FgfFontSetStatus {
    use ferrum_common::boot_mod::{
        BootModuleDesc, BootModuleTableHeader, BOOT_MOD_FLAG_FONT, MAX_BOOT_MODULES,
    };

    if boot_info.boot_modules_addr == 0
        || boot_info.boot_modules_bytes < core::mem::size_of::<BootModuleTableHeader>() as u64
    {
        return GLOBAL_FONT_SET.lock().status();
    }
    let hdr_virt = crate::mm::phys_to_virt(boot_info.boot_modules_addr);
    let hdr = unsafe { *(hdr_virt as *const BootModuleTableHeader) };
    if !hdr.is_valid() {
        return GLOBAL_FONT_SET.lock().status();
    }

    let count = (hdr.count as usize).min(MAX_BOOT_MODULES);
    let desc_base =
        (hdr_virt + core::mem::size_of::<BootModuleTableHeader>()) as *const BootModuleDesc;
    let mut fset = GLOBAL_FONT_SET.lock();
    if fset.status.primary_loaded && fset.status.fallback_loaded {
        return fset.status();
    }

    for i in 0..count {
        let desc = unsafe { *desc_base.add(i) };
        if (desc.flags & BOOT_MOD_FLAG_FONT) == 0 || desc.data_phys == 0 || desc.data_len < 68 {
            continue;
        }
        let name = desc.name_str();
        let data_virt = crate::mm::phys_to_virt(desc.data_phys) as *const u8;
        let bytes = unsafe { core::slice::from_raw_parts(data_virt, desc.data_len as usize) };
        if name.eq_ignore_ascii_case("jetbrains-mono.fgf") {
            if let Ok(fh) = fset.load_primary(bytes) {
                let msg = alloc::format!(
                    "[FGF] loaded jetbrains-mono.fgf (Tier {}, glyphs={}, crc32=0x{:08X})\n",
                    fh.max_file_tier,
                    fh.glyph_count,
                    fh.crc32
                );
                crate::platform::serial_write_str(&msg);
            }
        } else if name.eq_ignore_ascii_case("boot.fgf") {
            if let Ok(fh) = fset.load_fallback(bytes) {
                let msg = alloc::format!(
                    "[FGF] loaded boot.fgf (Tier {}, glyphs={}, crc32=0x{:08X})\n",
                    fh.max_file_tier,
                    fh.glyph_count,
                    fh.crc32
                );
                crate::platform::serial_write_str(&msg);
            }
        }
    }
    fset.status()
}

/// Metadaten eines gecachten Slots im [`FgfGlyphCache`] (`alloc_zeroed`-sicher: nur Integer-Felder!).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CachedGlyphMeta {
    pub codepoint: u32,
    pub style_flags: u8,
    pub source_tag: u8,
    pub double_width: u8,
    pub occupied: u8,
    pub last_used_tick: u64,
}

/// Ergebnis eines Cache-Lookups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedGlyphHit {
    pub slot_id: usize,
    pub double_width: bool,
    pub source_tag: u8,
    pub was_hit: bool,
}

/// Allokationsfreier On-Demand-LRU-Glyphen-Cache (`alloc_zeroed`-sicher, `0` `Option<Enum>`-Niche!).
pub struct FgfGlyphCache {
    pub cell_w: usize,
    pub cell_h: usize,
    pub max_slots: usize,
    /// `slots_alpha[slot * cell_w * cell_h ..]` — einmalig bei `init_in_place` alloziert.
    pub slots_alpha: Vec<u8>,
    /// Metadaten pro Slot (`0..max_slots`).
    pub meta: [CachedGlyphMeta; DEFAULT_MAX_CACHE_SLOTS],
    /// Offen adressierte Hash-Tabelle: `0` = leer, `slot_id + 1` = gültiger Eintrag.
    hash_slots: [u16; HASH_CAP],
    pub lru_clock: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

impl FgfGlyphCache {
    /// Initialisiert einen frisch via `alloc_zeroed` angelegten [`FgfGlyphCache`] in-place
    /// ohne jede `Option<Enum>`-Niche-Gefahr.
    pub fn init_in_place(&mut self, cell_w: usize, cell_h: usize, max_slots: usize) {
        self.cell_w = cell_w.max(4);
        self.cell_h = cell_h.max(6);
        self.max_slots = max_slots.clamp(DYNAMIC_LRU_START + 4, DEFAULT_MAX_CACHE_SLOTS);
        self.slots_alpha = vec![0u8; self.max_slots * self.cell_w * self.cell_h];
        for m in &mut self.meta {
            *m = CachedGlyphMeta::default();
        }
        self.hash_slots = [0u16; HASH_CAP];
        self.lru_clock = 0;
        self.hits = 0;
        self.misses = 0;
        self.evictions = 0;
    }

    /// Berechnet den $O(1)$-Fastpath-Slot für heiße ASCII-/Umlaut-Zeichen (`Regular` / `Bold`).
    #[inline]
    pub const fn hot_slot_index(codepoint: u32, style_flags: u8) -> Option<usize> {
        if style_flags != STYLE_REGULAR && style_flags != STYLE_BOLD {
            return None;
        }
        let base = if codepoint >= 0x20 && codepoint <= 0x7E {
            (codepoint - 0x20) as usize
        } else {
            match codepoint {
                0x00A7 => HOT_ASCII_COUNT,
                0x00B0 => HOT_ASCII_COUNT + 1,
                0x00B5 => HOT_ASCII_COUNT + 2,
                0x00C4 => HOT_ASCII_COUNT + 3,
                0x00D6 => HOT_ASCII_COUNT + 4,
                0x00DC => HOT_ASCII_COUNT + 5,
                0x00DF => HOT_ASCII_COUNT + 6,
                0x00E4 => HOT_ASCII_COUNT + 7,
                0x00F6 => HOT_ASCII_COUNT + 8,
                0x00FC => HOT_ASCII_COUNT + 9,
                0x20AC => HOT_ASCII_COUNT + 10,
                _ => return None,
            }
        };
        if style_flags == STYLE_BOLD {
            Some(HOT_GLYPHS_PER_STYLE + base)
        } else {
            Some(base)
        }
    }

    /// Bäckt alle `212` heißen ASCII-/Umlaut-Slots vor (z. B. parallel auf `AP1`).
    pub fn prebake_hot_ascii(&mut self, font_set: &FgfFontSet) {
        let extra = [
            0x00A7u32, 0x00B0, 0x00B5, 0x00C4, 0x00D6, 0x00DC, 0x00DF, 0x00E4, 0x00F6, 0x00FC,
            0x20AC,
        ];
        for style in [STYLE_REGULAR, STYLE_BOLD] {
            for cp in 0x20u32..=0x7E {
                let _ = self.get_or_rasterize(font_set, cp, style);
            }
            for &cp in &extra {
                let _ = self.get_or_rasterize(font_set, cp, style);
            }
        }
    }

    #[inline]
    fn hash_key(codepoint: u32, style_flags: u8) -> usize {
        let mut x = codepoint.wrapping_mul(0x9E37_79B1) ^ ((style_flags as u32) << 24);
        x ^= x >> 16;
        (x as usize) & (HASH_CAP - 1)
    }

    fn hash_find(&self, codepoint: u32, style_flags: u8) -> Option<usize> {
        let start = Self::hash_key(codepoint, style_flags);
        for probe in 0..HASH_CAP {
            let idx = (start + probe) & (HASH_CAP - 1);
            let raw = self.hash_slots[idx];
            if raw == 0 {
                return None;
            }
            let slot = (raw - 1) as usize;
            let m = self.meta[slot];
            if m.occupied != 0 && m.codepoint == codepoint && m.style_flags == style_flags {
                return Some(slot);
            }
        }
        None
    }

    fn rebuild_hash_table(&mut self) {
        self.hash_slots = [0u16; HASH_CAP];
        for slot in DYNAMIC_LRU_START..self.max_slots {
            let m = self.meta[slot];
            if m.occupied == 0 {
                continue;
            }
            let start = Self::hash_key(m.codepoint, m.style_flags);
            for probe in 0..HASH_CAP {
                let idx = (start + probe) & (HASH_CAP - 1);
                if self.hash_slots[idx] == 0 {
                    self.hash_slots[idx] = (slot + 1) as u16;
                    break;
                }
            }
        }
    }

    /// Liefert den Alpha-Slice (`cell_w * cell_h`) für einen Slot.
    #[inline]
    pub fn slot_alpha(&self, slot_id: usize) -> &[u8] {
        let stride = self.cell_w * self.cell_h;
        let start = slot_id * stride;
        &self.slots_alpha[start..start + stride]
    }

    /// Sucht eine Glyphe im Cache oder rastert sie on-demand in einen freien bzw. LRU-verdrängten
    /// Slot (**`0` Heap-Reallokationen** des Slot-Puffers!).
    pub fn get_or_rasterize(
        &mut self,
        font_set: &FgfFontSet,
        codepoint: u32,
        style_flags: u8,
    ) -> CachedGlyphHit {
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let tick = self.lru_clock;
        let stride = self.cell_w * self.cell_h;

        // 1. O(1)-Fastpath für heiße ASCII-/Umlaut-Slots `0..212`
        if let Some(slot) = Self::hot_slot_index(codepoint, style_flags) {
            if self.meta[slot].occupied != 0 {
                self.hits = self.hits.saturating_add(1);
                self.meta[slot].last_used_tick = tick;
                return CachedGlyphHit {
                    slot_id: slot,
                    double_width: self.meta[slot].double_width != 0,
                    source_tag: self.meta[slot].source_tag,
                    was_hit: true,
                };
            }
            self.misses = self.misses.saturating_add(1);
            let dst = &mut self.slots_alpha[slot * stride..(slot + 1) * stride];
            dst.fill(0);
            let (src, dw) =
                font_set.rasterize_glyph(codepoint, style_flags, self.cell_w, self.cell_h, dst);
            self.meta[slot] = CachedGlyphMeta {
                codepoint,
                style_flags,
                source_tag: src as u8,
                double_width: u8::from(dw),
                occupied: 1,
                last_used_tick: tick,
            };
            return CachedGlyphHit {
                slot_id: slot,
                double_width: dw,
                source_tag: src as u8,
                was_hit: false,
            };
        }

        // 2. Dynamischer LRU-Pool (`212..max_slots`)
        if let Some(slot) = self.hash_find(codepoint, style_flags) {
            self.hits = self.hits.saturating_add(1);
            self.meta[slot].last_used_tick = tick;
            return CachedGlyphHit {
                slot_id: slot,
                double_width: self.meta[slot].double_width != 0,
                source_tag: self.meta[slot].source_tag,
                was_hit: true,
            };
        }

        self.misses = self.misses.saturating_add(1);
        // Freien Slot oder ältesten LRU-Slot im Bereich `DYNAMIC_LRU_START..self.max_slots` finden
        let mut victim = DYNAMIC_LRU_START;
        let mut oldest_tick = u64::MAX;
        let mut evicted = false;
        for (s, m) in self
            .meta
            .iter()
            .enumerate()
            .take(self.max_slots)
            .skip(DYNAMIC_LRU_START)
        {
            if m.occupied == 0 {
                victim = s;
                break;
            }
            if m.last_used_tick < oldest_tick {
                oldest_tick = m.last_used_tick;
                victim = s;
            }
        }
        if self.meta[victim].occupied != 0 {
            evicted = true;
            self.evictions = self.evictions.saturating_add(1);
        }

        let dst = &mut self.slots_alpha[victim * stride..(victim + 1) * stride];
        dst.fill(0);
        let (src, dw) =
            font_set.rasterize_glyph(codepoint, style_flags, self.cell_w, self.cell_h, dst);
        self.meta[victim] = CachedGlyphMeta {
            codepoint,
            style_flags,
            source_tag: src as u8,
            double_width: u8::from(dw),
            occupied: 1,
            last_used_tick: tick,
        };
        if evicted {
            self.rebuild_hash_table();
        } else {
            let start = Self::hash_key(codepoint, style_flags);
            for probe in 0..HASH_CAP {
                let idx = (start + probe) & (HASH_CAP - 1);
                if self.hash_slots[idx] == 0 {
                    self.hash_slots[idx] = (victim + 1) as u16;
                    break;
                }
            }
        }
        CachedGlyphHit {
            slot_id: victim,
            double_width: dw,
            source_tag: src as u8,
            was_hit: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::alloc::{alloc_zeroed, dealloc, Layout};
    use alloc::boxed::Box;

    fn load_test_font_set() -> FgfFontSet {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let jb_path = root.join("target/fonts/jetbrains-mono.fgf");
        let boot_path = root.join("target/fonts/boot.fgf");
        if !jb_path.exists() || !boot_path.exists() {
            let st = std::process::Command::new("python3")
                .arg(root.join("scripts/build-fgf-fonts.py"))
                .status()
                .expect("build-fgf-fonts.py");
            assert!(st.success());
        }
        let mut fset = FgfFontSet::empty();
        fset.load_primary(&std::fs::read(&jb_path).unwrap())
            .unwrap();
        fset.load_fallback(&std::fs::read(&boot_path).unwrap())
            .unwrap();
        fset
    }

    #[test]
    fn alloc_zeroed_cache_state_has_no_enum_niche_ub() {
        let layout = Layout::new::<FgfGlyphCache>();
        let ptr = unsafe { alloc_zeroed(layout) as *mut FgfGlyphCache };
        assert!(!ptr.is_null());
        let cache = unsafe { &mut *ptr };
        cache.init_in_place(12, 26, DYNAMIC_LRU_START + 8);
        assert_eq!(cache.hits, 0);
        assert_eq!(cache.misses, 0);
        assert_eq!(cache.meta[0].occupied, 0);
        assert_eq!(cache.slots_alpha.len(), (DYNAMIC_LRU_START + 8) * 12 * 26);
        unsafe {
            core::ptr::drop_in_place(ptr);
            dealloc(ptr as *mut u8, layout);
        }
    }

    #[test]
    fn prebake_and_lru_eviction_preserve_hot_ascii_and_cache_pua_wide_glyphs() {
        let fset = load_test_font_set();
        let mut cache = Box::new(FgfGlyphCache {
            cell_w: 0,
            cell_h: 0,
            max_slots: 0,
            slots_alpha: Vec::new(),
            meta: [CachedGlyphMeta::default(); DEFAULT_MAX_CACHE_SLOTS],
            hash_slots: [0; HASH_CAP],
            lru_clock: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        });
        // Kleiner dynamischer Pool (4 Slots) um LRU-Eviction deterministisch zu erzwingen
        cache.init_in_place(12, 26, DYNAMIC_LRU_START + 4);
        cache.prebake_hot_ascii(&fset);

        // 1. O(1)-Fastpath-Hit für ASCII 'A'
        let hit_a = cache.get_or_rasterize(&fset, b'A' as u32, STYLE_REGULAR);
        assert!(hit_a.was_hit);
        assert!(hit_a.slot_id < DYNAMIC_LRU_START);
        assert!(cache.slot_alpha(hit_a.slot_id).iter().any(|&v| v > 0));

        // 2. Nerd-Font-PUA-Icons (1x und 2x Double-Width) + Italic
        let git = cache.get_or_rasterize(&fset, 0xE0A0, STYLE_REGULAR);
        assert!(!git.was_hit);
        assert!(!git.double_width);
        let rust_icon = cache.get_or_rasterize(&fset, 0xE7A8, STYLE_REGULAR);
        assert!(rust_icon.double_width, "U+E7A8 muss Double-Width melden");
        let ital = cache.get_or_rasterize(&fset, b'A' as u32, STYLE_ITALIC);
        assert!(ital.slot_id >= DYNAMIC_LRU_START);

        // 3. Fallback auf .notdef-Tofu für unbekannten Codepoint
        let tofu = cache.get_or_rasterize(&fset, 0x1F999, STYLE_REGULAR);
        assert_eq!(tofu.source_tag, GlyphSource::NotDefTofu as u8);
        assert!(cache.slot_alpha(tofu.slot_id).iter().any(|&v| v > 0));

        // 4. LRU-Eviction auslösen (5. dynamische Glyphe bei Pool-Größe 4) ohne Hot-ASCII zu verlieren!
        let _extra = cache.get_or_rasterize(&fset, 0xF07B, STYLE_REGULAR);
        assert!(cache.evictions >= 1);
        let hit_a2 = cache.get_or_rasterize(&fset, b'A' as u32, STYLE_REGULAR);
        assert!(
            hit_a2.was_hit,
            "Heiße ASCII-Slots dürfen durch LRU niemals verdrängt werden!"
        );
    }
}
