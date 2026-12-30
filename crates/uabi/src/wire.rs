//! `#![forbid(unsafe_code)]`-Wire-Structs für die `Phase-A`-`KernelService`-Gateways
//! (geteilt zwischen `ferrum-kernel` und `ferrum-user-rt` / Ring-3-Utilities).

#![forbid(unsafe_code)]

use crate::{copy_fixed_str, fixed_str_slice};

#[inline]
fn put_u16(dst: &mut [u8], off: usize, v: u16) {
    dst[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn put_i16(dst: &mut [u8], off: usize, v: i16) {
    dst[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn put_u32(dst: &mut [u8], off: usize, v: u32) {
    dst[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn put_i32(dst: &mut [u8], off: usize, v: i32) {
    dst[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn put_u64(dst: &mut [u8], off: usize, v: u64) {
    dst[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn put_i64(dst: &mut [u8], off: usize, v: i64) {
    dst[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn get_u16(src: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([src[off], src[off + 1]])
}
#[inline]
fn get_i16(src: &[u8], off: usize) -> i16 {
    i16::from_le_bytes([src[off], src[off + 1]])
}
#[inline]
fn get_u32(src: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]])
}
#[inline]
fn get_i32(src: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]])
}
#[inline]
fn get_u64(src: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        src[off],
        src[off + 1],
        src[off + 2],
        src[off + 3],
        src[off + 4],
        src[off + 5],
        src[off + 6],
        src[off + 7],
    ])
}
#[inline]
fn get_i64(src: &[u8], off: usize) -> i64 {
    i64::from_le_bytes([
        src[off],
        src[off + 1],
        src[off + 2],
        src[off + 3],
        src[off + 4],
        src[off + 5],
        src[off + 6],
        src[off + 7],
    ])
}

/// Wire-Snapshot für `version` (`64 B`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionInfoWire {
    pub target: u8,
    pub abi_version: u32,
    pub version: [u8; 56],
}

impl VersionInfoWire {
    pub const SIZE: usize = 64;

    pub fn new(target: u8, abi_version: u32, ver: &str) -> Self {
        Self {
            target,
            abi_version,
            version: copy_fixed_str::<56>(ver),
        }
    }

    pub fn version_str(&self) -> &str {
        fixed_str_slice(&self.version)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        out[0] = self.target;
        put_u32(&mut out, 4, self.abi_version);
        out[8..64].copy_from_slice(&self.version);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut version = [0u8; 56];
        version.copy_from_slice(&b[8..64]);
        Some(Self {
            target: b[0],
            abi_version: get_u32(b, 4),
            version,
        })
    }
}

/// Ein einzelner Eintrag in `OP_SYS_LIST_COMMANDS` für `help` (`84 B`, max. `48` je `4-KiB`-Chunk).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpEntryWire {
    pub category: u8,
    pub flags: u8,
    pub is_builtin: u8,
    pub utility: [u8; 16],
    pub name: [u8; 16],
    pub usage: [u8; 48],
}

impl HelpEntryWire {
    pub const SIZE: usize = 84;

    pub fn new(
        category: u8,
        flags: u8,
        is_builtin: bool,
        utility: &str,
        name: &str,
        usage: &str,
    ) -> Self {
        Self {
            category,
            flags,
            is_builtin: u8::from(is_builtin),
            utility: copy_fixed_str::<16>(utility),
            name: copy_fixed_str::<16>(name),
            usage: copy_fixed_str::<48>(usage),
        }
    }

    pub fn utility_str(&self) -> &str {
        fixed_str_slice(&self.utility)
    }
    pub fn name_str(&self) -> &str {
        fixed_str_slice(&self.name)
    }
    pub fn usage_str(&self) -> &str {
        fixed_str_slice(&self.usage)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        out[0] = self.category;
        out[1] = self.flags;
        out[2] = self.is_builtin;
        out[4..20].copy_from_slice(&self.utility);
        out[20..36].copy_from_slice(&self.name);
        out[36..84].copy_from_slice(&self.usage);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut utility = [0u8; 16];
        let mut name = [0u8; 16];
        let mut usage = [0u8; 48];
        utility.copy_from_slice(&b[4..20]);
        name.copy_from_slice(&b[20..36]);
        usage.copy_from_slice(&b[36..84]);
        Some(Self {
            category: b[0],
            flags: b[1],
            is_builtin: b[2],
            utility,
            name,
            usage,
        })
    }
}

/// Wire-Snapshot für `sys` (`56 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoreRegsWire {
    pub cr0: u64,
    pub cr3: u64,
    pub cr4: u64,
    pub xcr0: u64,
    pub rsdp_addr: u64,
    pub smbios_addr: u64,
    pub max_phys_bits: u64,
}

impl CoreRegsWire {
    pub const SIZE: usize = 56;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.cr0);
        put_u64(&mut out, 8, self.cr3);
        put_u64(&mut out, 16, self.cr4);
        put_u64(&mut out, 24, self.xcr0);
        put_u64(&mut out, 32, self.rsdp_addr);
        put_u64(&mut out, 40, self.smbios_addr);
        put_u64(&mut out, 48, self.max_phys_bits);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            cr0: get_u64(b, 0),
            cr3: get_u64(b, 8),
            cr4: get_u64(b, 16),
            xcr0: get_u64(b, 24),
            rsdp_addr: get_u64(b, 32),
            smbios_addr: get_u64(b, 40),
            max_phys_bits: get_u64(b, 48),
        })
    }
}

/// Vollständiger Speicher-/Paging-/Reclaim-/Stack-Snapshot für `mem` / `mem --top` (`320 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemDetailWire {
    pub uefi_total_pages: u64,
    pub uefi_usable_pages: u64,
    pub uefi_boot_services_pages: u64,
    pub uefi_descriptors: u64,
    pub buddy_free_pages: u64,
    pub buddy_total_pages: u64,
    pub dma32_free_pages: u64,
    pub dma32_total_pages: u64,
    pub normal_free_pages: u64,
    pub normal_total_pages: u64,
    pub bitmap_bytes: u64,
    pub splits: u64,
    pub merges: u64,
    pub cr3: u64,
    pub mapped_2m: u64,
    pub mapped_4k: u64,
    pub pt_frames: u64,
    pub rwx_pages: u64,
    pub reclaimed_acpi_pages: u64,
    pub reclaimed_boot_code_pages: u64,
    pub reclaimed_boot_data_pages: u64,
    pub kstack_bytes: u64,
    pub kguard_bytes: u64,
    pub bsp_used: u32,
    pub bsp_total: u32,
    pub bsp_headroom: u32,
    pub ist1_used: u32,
    pub ist1_total: u32,
    pub ist1_headroom: u32,
    pub flags: u32,
    pub num_orders: u32,
    pub order_free_blocks: [u32; 16],
}

pub const MEM_FLAG_PAGING_ACTIVE: u32 = 1 << 0;
pub const MEM_FLAG_FB_PAT_WC: u32 = 1 << 1;
pub const MEM_FLAG_WX_ACTIVE: u32 = 1 << 2;
pub const MEM_FLAG_NULL_GUARD: u32 = 1 << 3;
pub const MEM_FLAG_STACK_GUARD: u32 = 1 << 4;
pub const MEM_FLAG_RECLAIM_BOOT_DATA_DONE: u32 = 1 << 5;
pub const MEM_FLAG_BSP_STACK_VALID: u32 = 1 << 6;
pub const MEM_FLAG_IST1_STACK_VALID: u32 = 1 << 7;

impl MemDetailWire {
    pub const SIZE: usize = 280;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.uefi_total_pages);
        put_u64(&mut out, 8, self.uefi_usable_pages);
        put_u64(&mut out, 16, self.uefi_boot_services_pages);
        put_u64(&mut out, 24, self.uefi_descriptors);
        put_u64(&mut out, 32, self.buddy_free_pages);
        put_u64(&mut out, 40, self.buddy_total_pages);
        put_u64(&mut out, 48, self.dma32_free_pages);
        put_u64(&mut out, 56, self.dma32_total_pages);
        put_u64(&mut out, 64, self.normal_free_pages);
        put_u64(&mut out, 72, self.normal_total_pages);
        put_u64(&mut out, 80, self.bitmap_bytes);
        put_u64(&mut out, 88, self.splits);
        put_u64(&mut out, 96, self.merges);
        put_u64(&mut out, 104, self.cr3);
        put_u64(&mut out, 112, self.mapped_2m);
        put_u64(&mut out, 120, self.mapped_4k);
        put_u64(&mut out, 128, self.pt_frames);
        put_u64(&mut out, 136, self.rwx_pages);
        put_u64(&mut out, 144, self.reclaimed_acpi_pages);
        put_u64(&mut out, 152, self.reclaimed_boot_code_pages);
        put_u64(&mut out, 160, self.reclaimed_boot_data_pages);
        put_u64(&mut out, 168, self.kstack_bytes);
        put_u64(&mut out, 176, self.kguard_bytes);
        put_u32(&mut out, 184, self.bsp_used);
        put_u32(&mut out, 188, self.bsp_total);
        put_u32(&mut out, 192, self.bsp_headroom);
        put_u32(&mut out, 196, self.ist1_used);
        put_u32(&mut out, 200, self.ist1_total);
        put_u32(&mut out, 204, self.ist1_headroom);
        put_u32(&mut out, 208, self.flags);
        put_u32(&mut out, 212, self.num_orders);
        for (i, &v) in self.order_free_blocks.iter().enumerate() {
            put_u32(&mut out, 216 + i * 4, v);
        }
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut orders = [0u32; 16];
        for (i, slot) in orders.iter_mut().enumerate() {
            *slot = get_u32(b, 216 + i * 4);
        }
        Some(Self {
            uefi_total_pages: get_u64(b, 0),
            uefi_usable_pages: get_u64(b, 8),
            uefi_boot_services_pages: get_u64(b, 16),
            uefi_descriptors: get_u64(b, 24),
            buddy_free_pages: get_u64(b, 32),
            buddy_total_pages: get_u64(b, 40),
            dma32_free_pages: get_u64(b, 48),
            dma32_total_pages: get_u64(b, 56),
            normal_free_pages: get_u64(b, 64),
            normal_total_pages: get_u64(b, 72),
            bitmap_bytes: get_u64(b, 80),
            splits: get_u64(b, 88),
            merges: get_u64(b, 96),
            cr3: get_u64(b, 104),
            mapped_2m: get_u64(b, 112),
            mapped_4k: get_u64(b, 120),
            pt_frames: get_u64(b, 128),
            rwx_pages: get_u64(b, 136),
            reclaimed_acpi_pages: get_u64(b, 144),
            reclaimed_boot_code_pages: get_u64(b, 152),
            reclaimed_boot_data_pages: get_u64(b, 160),
            kstack_bytes: get_u64(b, 168),
            kguard_bytes: get_u64(b, 176),
            bsp_used: get_u32(b, 184),
            bsp_total: get_u32(b, 188),
            bsp_headroom: get_u32(b, 192),
            ist1_used: get_u32(b, 196),
            ist1_total: get_u32(b, 200),
            ist1_headroom: get_u32(b, 204),
            flags: get_u32(b, 208),
            num_orders: get_u32(b, 212),
            order_free_blocks: orders,
        })
    }
}

/// Eine SLUB-Größenklasse für `heap` (`16 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlubClassWire {
    pub size: u32,
    pub active_slabs: u32,
    pub used_slots: u32,
    pub total_slots: u32,
}

/// Vollständiger SLUB-Heap-Snapshot für `heap` (`256 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlubDetailWire {
    pub allocated_bytes: u64,
    pub reserved_bytes: u64,
    pub large_alloc_bytes: u64,
    pub peak_bytes: u64,
    pub alloc_count: u64,
    pub free_count: u64,
    pub avg_cycles: u64,
    pub avg_ns: u64,
    pub fast_hit_pct: u32,
    pub frag_pct: u32,
    pub selftest_ok: u8,
    pub class_count: u8,
    pub classes: [SlubClassWire; 11],
}

impl SlubDetailWire {
    pub const SIZE: usize = 256;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.allocated_bytes);
        put_u64(&mut out, 8, self.reserved_bytes);
        put_u64(&mut out, 16, self.large_alloc_bytes);
        put_u64(&mut out, 24, self.peak_bytes);
        put_u64(&mut out, 32, self.alloc_count);
        put_u64(&mut out, 40, self.free_count);
        put_u64(&mut out, 48, self.avg_cycles);
        put_u64(&mut out, 56, self.avg_ns);
        put_u32(&mut out, 64, self.fast_hit_pct);
        put_u32(&mut out, 68, self.frag_pct);
        out[72] = self.selftest_ok;
        out[73] = self.class_count;
        for (i, c) in self.classes.iter().enumerate() {
            let base = 80 + i * 16;
            put_u32(&mut out, base, c.size);
            put_u32(&mut out, base + 4, c.active_slabs);
            put_u32(&mut out, base + 8, c.used_slots);
            put_u32(&mut out, base + 12, c.total_slots);
        }
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut classes = [SlubClassWire::default(); 11];
        for (i, c) in classes.iter_mut().enumerate() {
            let base = 80 + i * 16;
            c.size = get_u32(b, base);
            c.active_slabs = get_u32(b, base + 4);
            c.used_slots = get_u32(b, base + 8);
            c.total_slots = get_u32(b, base + 12);
        }
        Some(Self {
            allocated_bytes: get_u64(b, 0),
            reserved_bytes: get_u64(b, 8),
            large_alloc_bytes: get_u64(b, 16),
            peak_bytes: get_u64(b, 24),
            alloc_count: get_u64(b, 32),
            free_count: get_u64(b, 40),
            avg_cycles: get_u64(b, 48),
            avg_ns: get_u64(b, 56),
            fast_hit_pct: get_u32(b, 64),
            frag_pct: get_u32(b, 68),
            selftest_ok: b[72],
            class_count: b[73],
            classes,
        })
    }
}

/// Ergebnis von `heap --bench` (`48 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapBenchWire {
    pub iterations: u64,
    pub ops: u64,
    pub total_cycles: u64,
    pub avg_cycles: u64,
    pub avg_ns: u64,
    pub checksum: u64,
}

impl HeapBenchWire {
    pub const SIZE: usize = 48;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.iterations);
        put_u64(&mut out, 8, self.ops);
        put_u64(&mut out, 16, self.total_cycles);
        put_u64(&mut out, 24, self.avg_cycles);
        put_u64(&mut out, 32, self.avg_ns);
        put_u64(&mut out, 40, self.checksum);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            iterations: get_u64(b, 0),
            ops: get_u64(b, 8),
            total_cycles: get_u64(b, 16),
            avg_cycles: get_u64(b, 24),
            avg_ns: get_u64(b, 32),
            checksum: get_u64(b, 40),
        })
    }
}

/// Timer-/IRQ-/Uptime-Snapshot für `uptime` / `timer` / `irq` (`96 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimerIrqWire {
    pub hpet_freq_hz: u64,
    pub lapic_bus_hz: u64,
    pub lapic_ticks_per_ms: u64,
    pub target_hz: u64,
    pub ticks_ms: u64,
    pub rdtsc_ms: u64,
    pub apic_spurious: u64,
    pub apic_errors: u64,
    pub pic_spurious: u64,
    pub flags: u32,
    pub source_label: [u8; 20],
}

pub const TIMER_FLAG_HPET_PRESENT: u32 = 1 << 0;
pub const TIMER_FLAG_INTERRUPTS_ENABLED: u32 = 1 << 1;

impl TimerIrqWire {
    pub const SIZE: usize = 96;

    pub fn source_str(&self) -> &str {
        fixed_str_slice(&self.source_label)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.hpet_freq_hz);
        put_u64(&mut out, 8, self.lapic_bus_hz);
        put_u64(&mut out, 16, self.lapic_ticks_per_ms);
        put_u64(&mut out, 24, self.target_hz);
        put_u64(&mut out, 32, self.ticks_ms);
        put_u64(&mut out, 40, self.rdtsc_ms);
        put_u64(&mut out, 48, self.apic_spurious);
        put_u64(&mut out, 56, self.apic_errors);
        put_u64(&mut out, 64, self.pic_spurious);
        put_u32(&mut out, 72, self.flags);
        out[76..96].copy_from_slice(&self.source_label);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut source_label = [0u8; 20];
        source_label.copy_from_slice(&b[76..96]);
        Some(Self {
            hpet_freq_hz: get_u64(b, 0),
            lapic_bus_hz: get_u64(b, 8),
            lapic_ticks_per_ms: get_u64(b, 16),
            target_hz: get_u64(b, 24),
            ticks_ms: get_u64(b, 32),
            rdtsc_ms: get_u64(b, 40),
            apic_spurious: get_u64(b, 48),
            apic_errors: get_u64(b, 56),
            pic_spurious: get_u64(b, 64),
            flags: get_u32(b, 72),
            source_label,
        })
    }
}

/// Maximale Anzahl serialisierbarer Boot-Phasen in `BootchartWire`.
pub const MAX_BOOTCHART_STAGES: usize = 16;

/// Einzelne Boot-Phase für `bootchart` (`32 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootStageItemWire {
    pub end_us: u64,
    pub code: [u8; 4],
    pub icon_idx: u8,
    pub _pad: [u8; 3],
    pub label: [u8; 16],
}

/// Kompletter `BootStageTimeline`-Snapshot für `bootchart` (`536 B`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootchartWire {
    pub bootloader_us: i64,
    pub kernel_ready_us: i64,
    pub ui_settled_us: i64,
    pub count: u32,
    pub items: [BootStageItemWire; MAX_BOOTCHART_STAGES],
}

impl Default for BootchartWire {
    fn default() -> Self {
        Self {
            bootloader_us: -1,
            kernel_ready_us: -1,
            ui_settled_us: -1,
            count: 0,
            items: [BootStageItemWire::default(); MAX_BOOTCHART_STAGES],
        }
    }
}

impl BootchartWire {
    pub const HEADER_SIZE: usize = 28;
    pub const ITEM_SIZE: usize = 32;
    pub const SIZE: usize = Self::HEADER_SIZE + MAX_BOOTCHART_STAGES * Self::ITEM_SIZE; // 540 B

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_i64(&mut out, 0, self.bootloader_us);
        put_i64(&mut out, 8, self.kernel_ready_us);
        put_i64(&mut out, 16, self.ui_settled_us);
        put_u32(&mut out, 24, self.count);
        for (i, item) in self.items.iter().enumerate() {
            let base = Self::HEADER_SIZE + i * Self::ITEM_SIZE;
            put_u64(&mut out, base, item.end_us);
            out[base + 8..base + 12].copy_from_slice(&item.code);
            out[base + 12] = item.icon_idx;
            out[base + 13..base + 16].copy_from_slice(&item._pad);
            out[base + 16..base + 32].copy_from_slice(&item.label);
        }
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut items = [BootStageItemWire::default(); MAX_BOOTCHART_STAGES];
        for (i, item) in items.iter_mut().enumerate() {
            let base = Self::HEADER_SIZE + i * Self::ITEM_SIZE;
            item.end_us = get_u64(b, base);
            item.code.copy_from_slice(&b[base + 8..base + 12]);
            item.icon_idx = b[base + 12];
            item._pad.copy_from_slice(&b[base + 13..base + 16]);
            item.label.copy_from_slice(&b[base + 16..base + 32]);
        }
        Some(Self {
            bootloader_us: get_i64(b, 0),
            kernel_ready_us: get_i64(b, 8),
            ui_settled_us: get_i64(b, 16),
            count: get_u32(b, 24),
            items,
        })
    }
}

/// Lokale Zeit-, Zeitzonen-, H3-Geo- und Solar-Metadaten für `date` / `tz` / `clock` (`128 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockMetaWire {
    pub utc_offset_minutes: i16,
    pub is_dst: u8,
    pub has_geo: u8,
    /// `0 = None, 1 = Regular, 2 = PolarDay, 3 = PolarNight`.
    pub solar_kind: u8,
    pub lat_centi_deg: i32,
    pub lng_centi_deg: i32,
    pub sunrise_utc_min: u16,
    pub sunset_utc_min: u16,
    pub solar_noon_utc_min: u16,
    pub tz_abbr: [u8; 8],
    pub rule_label: [u8; 20],
    pub geo_raw_str: [u8; 16],
    pub light_mode: [u8; 16],
}

impl ClockMetaWire {
    pub const SIZE: usize = 96;

    pub fn tz_abbr_str(&self) -> &str {
        fixed_str_slice(&self.tz_abbr)
    }
    pub fn rule_label_str(&self) -> &str {
        fixed_str_slice(&self.rule_label)
    }
    pub fn geo_raw_str(&self) -> &str {
        fixed_str_slice(&self.geo_raw_str)
    }
    pub fn light_mode_str(&self) -> &str {
        fixed_str_slice(&self.light_mode)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_i16(&mut out, 0, self.utc_offset_minutes);
        out[2] = self.is_dst;
        out[3] = self.has_geo;
        out[4] = self.solar_kind;
        put_i32(&mut out, 8, self.lat_centi_deg);
        put_i32(&mut out, 12, self.lng_centi_deg);
        put_u16(&mut out, 16, self.sunrise_utc_min);
        put_u16(&mut out, 18, self.sunset_utc_min);
        put_u16(&mut out, 20, self.solar_noon_utc_min);
        out[24..32].copy_from_slice(&self.tz_abbr);
        out[32..52].copy_from_slice(&self.rule_label);
        out[52..68].copy_from_slice(&self.geo_raw_str);
        out[68..84].copy_from_slice(&self.light_mode);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut tz_abbr = [0u8; 8];
        let mut rule_label = [0u8; 20];
        let mut geo_raw_str = [0u8; 16];
        let mut light_mode = [0u8; 16];
        tz_abbr.copy_from_slice(&b[24..32]);
        rule_label.copy_from_slice(&b[32..52]);
        geo_raw_str.copy_from_slice(&b[52..68]);
        light_mode.copy_from_slice(&b[68..84]);
        Some(Self {
            utc_offset_minutes: get_i16(b, 0),
            is_dst: b[2],
            has_geo: b[3],
            solar_kind: b[4],
            lat_centi_deg: get_i32(b, 8),
            lng_centi_deg: get_i32(b, 12),
            sunrise_utc_min: get_u16(b, 16),
            sunset_utc_min: get_u16(b, 18),
            solar_noon_utc_min: get_u16(b, 20),
            tz_abbr,
            rule_label,
            geo_raw_str,
            light_mode,
        })
    }
}

/// TTY-Session-Status für `tty` (`56 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TtyStatusWire {
    pub line_count: u64,
    pub buffered_bytes: u64,
    pub max_lines: u64,
    pub history_len: u64,
    pub max_history: u64,
    pub state_label: [u8; 16],
}

impl TtyStatusWire {
    pub const SIZE: usize = 56;

    pub fn state_str(&self) -> &str {
        fixed_str_slice(&self.state_label)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.line_count);
        put_u64(&mut out, 8, self.buffered_bytes);
        put_u64(&mut out, 16, self.max_lines);
        put_u64(&mut out, 24, self.history_len);
        put_u64(&mut out, 32, self.max_history);
        out[40..56].copy_from_slice(&self.state_label);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut state_label = [0u8; 16];
        state_label.copy_from_slice(&b[40..56]);
        Some(Self {
            line_count: get_u64(b, 0),
            buffered_bytes: get_u64(b, 8),
            max_lines: get_u64(b, 16),
            history_len: get_u64(b, 24),
            max_history: get_u64(b, 32),
            state_label,
        })
    }
}

/// Kompakte Metadaten eines VFS-Knotens (`stat` & `readdir`, `84 B`, bis `48` je `4-KiB`-Lease).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsEntryWire {
    pub size: u64,
    /// `1 = File`, `2 = Directory`.
    pub kind: u8,
    pub read_only: u8,
    pub hidden: u8,
    pub has_time: u8,
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub name: [u8; 64],
}

impl Default for VfsEntryWire {
    fn default() -> Self {
        Self {
            size: 0,
            kind: 0,
            read_only: 0,
            hidden: 0,
            has_time: 0,
            year: 0,
            month: 0,
            day: 0,
            hour: 0,
            minute: 0,
            name: [0u8; 64],
        }
    }
}

pub const VFS_KIND_FILE: u8 = 1;
pub const VFS_KIND_DIR: u8 = 2;

impl VfsEntryWire {
    pub const SIZE: usize = 84;

    pub fn name_str(&self) -> &str {
        fixed_str_slice(&self.name)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.size);
        out[8] = self.kind;
        out[9] = self.read_only;
        out[10] = self.hidden;
        out[11] = self.has_time;
        put_u16(&mut out, 12, self.year);
        out[14] = self.month;
        out[15] = self.day;
        out[16] = self.hour;
        out[17] = self.minute;
        out[20..84].copy_from_slice(&self.name);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut name = [0u8; 64];
        name.copy_from_slice(&b[20..84]);
        Some(Self {
            size: get_u64(b, 0),
            kind: b[8],
            read_only: b[9],
            hidden: b[10],
            has_time: b[11],
            year: get_u16(b, 12),
            month: b[14],
            day: b[15],
            hour: b[16],
            minute: b[17],
            name,
        })
    }
}

/// Mount-Eintrag inkl. optionaler Cluster-/Speicherstatistik für `mount` & `df` (`96 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VfsMountWire {
    pub cluster_size_bytes: u32,
    pub total_clusters: u32,
    /// `-1` wenn nicht verfügbar (`n/a`).
    pub free_clusters: i64,
    /// `0 = Other`, `1 = FAT32`, `2 = exFAT`.
    pub fs_kind: u8,
    pub is_rw: u8,
    pub mountpoint: [u8; 24],
    pub device_name: [u8; 16],
    pub label: [u8; 32],
}

impl VfsMountWire {
    pub const SIZE: usize = 96;

    pub fn mountpoint_str(&self) -> &str {
        fixed_str_slice(&self.mountpoint)
    }
    pub fn device_str(&self) -> &str {
        fixed_str_slice(&self.device_name)
    }
    pub fn label_str(&self) -> &str {
        fixed_str_slice(&self.label)
    }
    pub fn fs_kind_str(&self) -> &'static str {
        match self.fs_kind {
            1 => "fat32",
            2 => "exfat",
            _ => "fs",
        }
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u32(&mut out, 0, self.cluster_size_bytes);
        put_u32(&mut out, 4, self.total_clusters);
        put_i64(&mut out, 8, self.free_clusters);
        out[16] = self.fs_kind;
        out[17] = self.is_rw;
        out[24..48].copy_from_slice(&self.mountpoint);
        out[48..64].copy_from_slice(&self.device_name);
        out[64..96].copy_from_slice(&self.label);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut mountpoint = [0u8; 24];
        let mut device_name = [0u8; 16];
        let mut label = [0u8; 32];
        mountpoint.copy_from_slice(&b[24..48]);
        device_name.copy_from_slice(&b[48..64]);
        label.copy_from_slice(&b[64..96]);
        Some(Self {
            cluster_size_bytes: get_u32(b, 0),
            total_clusters: get_u32(b, 4),
            free_clusters: get_i64(b, 8),
            fs_kind: b[16],
            is_rw: b[17],
            mountpoint,
            device_name,
            label,
        })
    }
}

/// Kopfdaten für `OP_KBD_STATUS` (`32 B`, direkt gefolgt von `active_count × KbdDeviceWire`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KbdStatusHeaderWire {
    pub active_count: u32,
    /// `0 = auto-de`, `1 = de`, `2 = mac-de`, `3 = us`.
    pub policy_code: u8,
    pub led_mask: u8,
    pub initial_delay_ms: u32,
    pub repeat_interval_ms: u32,
    pub queue_pushed: u64,
    pub queue_dropped: u64,
}

impl KbdStatusHeaderWire {
    pub const SIZE: usize = 32;

    pub fn policy_str(&self) -> &'static str {
        match self.policy_code {
            0 => "auto-de",
            1 => "de",
            2 => "mac-de",
            3 => "us",
            _ => "auto-de",
        }
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u32(&mut out, 0, self.active_count);
        out[4] = self.policy_code;
        out[5] = self.led_mask;
        put_u32(&mut out, 8, self.initial_delay_ms);
        put_u32(&mut out, 12, self.repeat_interval_ms);
        put_u64(&mut out, 16, self.queue_pushed);
        put_u64(&mut out, 24, self.queue_dropped);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            active_count: get_u32(b, 0),
            policy_code: b[4],
            led_mask: b[5],
            initial_delay_ms: get_u32(b, 8),
            repeat_interval_ms: get_u32(b, 12),
            queue_pushed: get_u64(b, 16),
            queue_dropped: get_u64(b, 24),
        })
    }
}

/// Einzelne gebundene USB-HID-Tastatur in `OP_KBD_STATUS` (`48 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KbdDeviceWire {
    pub controller_idx: u8,
    pub dev_addr: u8,
    pub ep_addr: u8,
    pub interval_ms: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub max_packet: u16,
    pub led_mask: u8,
    /// `0 = de`, `1 = mac-de`, `2 = us`.
    pub layout_kind: u8,
    pub tt_hub_addr: u8,
    pub tt_port: u8,
    pub report_count: u64,
    pub route_path: [u8; 24],
}

impl KbdDeviceWire {
    pub const SIZE: usize = 48;

    pub fn route_str(&self) -> &str {
        fixed_str_slice(&self.route_path)
    }

    pub fn layout_str(&self) -> &'static str {
        match self.layout_kind {
            0 => "de",
            1 => "mac-de",
            2 => "us",
            _ => "de",
        }
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        out[0] = self.controller_idx;
        out[1] = self.dev_addr;
        out[2] = self.ep_addr;
        out[3] = self.interval_ms;
        put_u16(&mut out, 4, self.vendor_id);
        put_u16(&mut out, 6, self.product_id);
        put_u16(&mut out, 8, self.max_packet);
        out[10] = self.led_mask;
        out[11] = self.layout_kind;
        out[12] = self.tt_hub_addr;
        out[13] = self.tt_port;
        put_u64(&mut out, 16, self.report_count);
        out[24..48].copy_from_slice(&self.route_path);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut route_path = [0u8; 24];
        route_path.copy_from_slice(&b[24..48]);
        Some(Self {
            controller_idx: b[0],
            dev_addr: b[1],
            ep_addr: b[2],
            interval_ms: b[3],
            vendor_id: get_u16(b, 4),
            product_id: get_u16(b, 6),
            max_packet: get_u16(b, 8),
            led_mask: b[10],
            layout_kind: b[11],
            tt_hub_addr: b[12],
            tt_port: b[13],
            report_count: get_u64(b, 16),
            route_path,
        })
    }
}

/// Einzelnes rohes HID-Tastenereignis für `OP_KBD_EVENTS` (`16 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KbdRawEventWire {
    pub timestamp_ms: u64,
    pub usage: u8,
    pub pressed: u8,
    pub raw_mods: u8,
    pub is_apple: u8,
}

impl KbdRawEventWire {
    pub const SIZE: usize = 16;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u64(&mut out, 0, self.timestamp_ms);
        out[8] = self.usage;
        out[9] = self.pressed;
        out[10] = self.raw_mods;
        out[11] = self.is_apple;
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            timestamp_ms: get_u64(b, 0),
            usage: b[8],
            pressed: b[9],
            raw_mods: b[10],
            is_apple: b[11],
        })
    }
}

/// Live-Status von FPS-Pacer, 3-Plane-Display-Pipe und Solar-/Lighting-Rig (`112 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HudStatusWire {
    /// `0 = 60`, `1 = 120`, `2 = 240`, `3 = max`.
    pub fps_mode_code: u8,
    pub primary_enabled: u8,
    pub sprite_enabled: u8,
    /// `0 = Disabled`, `1 = Argb64x64`, `2 = Argb128x128`, `3 = Argb256x256`.
    pub cursor_mode_code: u8,
    pub gpu_vendor_id: u16,
    pub gpu_device_id: u16,
    pub fps_target_us: u32,
    pub current_fps: u32,
    pub current_frame_us: u64,
    pub sprite_w: u32,
    pub sprite_h: u32,
    pub sprite_x: i32,
    pub sprite_y: i32,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub rtc_hour: u8,
    pub rtc_minute: u8,
    pub has_override: u8,
    pub override_hour: u8,
    pub override_minute: u8,
    /// Lichtvektor in Milliteilen (`dir[i] * 1000`, spart Float-Formatierung in Ring 3).
    pub light_dir_milli: [i16; 3],
    pub gpu_kind: [u8; 16],
    pub light_src: [u8; 16],
    pub light_mode: [u8; 16],
}

impl HudStatusWire {
    pub const SIZE: usize = 112;

    pub fn fps_mode_str(&self) -> &'static str {
        match self.fps_mode_code {
            0 => "60",
            1 => "120",
            2 => "240",
            _ => "max",
        }
    }

    pub fn cursor_mode_str(&self) -> &'static str {
        match self.cursor_mode_code {
            0 => "Disabled",
            1 => "Argb64x64",
            2 => "Argb128x128",
            3 => "Argb256x256",
            _ => "Disabled",
        }
    }

    pub fn gpu_kind_str(&self) -> &str {
        fixed_str_slice(&self.gpu_kind)
    }

    pub fn light_src_str(&self) -> &str {
        fixed_str_slice(&self.light_src)
    }

    pub fn light_mode_str(&self) -> &str {
        fixed_str_slice(&self.light_mode)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        out[0] = self.fps_mode_code;
        out[1] = self.primary_enabled;
        out[2] = self.sprite_enabled;
        out[3] = self.cursor_mode_code;
        put_u16(&mut out, 4, self.gpu_vendor_id);
        put_u16(&mut out, 6, self.gpu_device_id);
        put_u32(&mut out, 8, self.fps_target_us);
        put_u32(&mut out, 12, self.current_fps);
        put_u64(&mut out, 16, self.current_frame_us);
        put_u32(&mut out, 24, self.sprite_w);
        put_u32(&mut out, 28, self.sprite_h);
        put_i32(&mut out, 32, self.sprite_x);
        put_i32(&mut out, 36, self.sprite_y);
        put_i32(&mut out, 40, self.cursor_x);
        put_i32(&mut out, 44, self.cursor_y);
        out[48] = self.rtc_hour;
        out[49] = self.rtc_minute;
        out[50] = self.has_override;
        out[51] = self.override_hour;
        out[52] = self.override_minute;
        put_i16(&mut out, 54, self.light_dir_milli[0]);
        put_i16(&mut out, 56, self.light_dir_milli[1]);
        put_i16(&mut out, 58, self.light_dir_milli[2]);
        out[60..76].copy_from_slice(&self.gpu_kind);
        out[76..92].copy_from_slice(&self.light_src);
        out[92..108].copy_from_slice(&self.light_mode);
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut gpu_kind = [0u8; 16];
        let mut light_src = [0u8; 16];
        let mut light_mode = [0u8; 16];
        gpu_kind.copy_from_slice(&b[60..76]);
        light_src.copy_from_slice(&b[76..92]);
        light_mode.copy_from_slice(&b[92..108]);
        Some(Self {
            fps_mode_code: b[0],
            primary_enabled: b[1],
            sprite_enabled: b[2],
            cursor_mode_code: b[3],
            gpu_vendor_id: get_u16(b, 4),
            gpu_device_id: get_u16(b, 6),
            fps_target_us: get_u32(b, 8),
            current_fps: get_u32(b, 12),
            current_frame_us: get_u64(b, 16),
            sprite_w: get_u32(b, 24),
            sprite_h: get_u32(b, 28),
            sprite_x: get_i32(b, 32),
            sprite_y: get_i32(b, 36),
            cursor_x: get_i32(b, 40),
            cursor_y: get_i32(b, 44),
            rtc_hour: b[48],
            rtc_minute: b[49],
            has_override: b[50],
            override_hour: b[51],
            override_minute: b[52],
            light_dir_milli: [get_i16(b, 54), get_i16(b, 56), get_i16(b, 58)],
            gpu_kind,
            light_src,
            light_mode,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_structs_roundtrip_cleanly() {
        let v = VersionInfoWire::new(2, 7, "0.11.0+abc1234");
        assert_eq!(VersionInfoWire::from_bytes(&v.to_bytes()), Some(v));

        let h = HelpEntryWire::new(1, 0, false, "coreutils", "version", "version");
        assert_eq!(HelpEntryWire::from_bytes(&h.to_bytes()), Some(h));

        let m = MemDetailWire {
            uefi_total_pages: 1024,
            buddy_free_pages: 512,
            flags: MEM_FLAG_PAGING_ACTIVE | MEM_FLAG_WX_ACTIVE,
            num_orders: 13,
            ..MemDetailWire::default()
        };
        assert_eq!(MemDetailWire::from_bytes(&m.to_bytes()), Some(m));

        let s = SlubDetailWire {
            allocated_bytes: 12345,
            class_count: 11,
            selftest_ok: 1,
            ..SlubDetailWire::default()
        };
        assert_eq!(SlubDetailWire::from_bytes(&s.to_bytes()), Some(s));

        let c = ClockMetaWire {
            utc_offset_minutes: 60,
            is_dst: 0,
            has_geo: 1,
            solar_kind: 1,
            lat_centi_deg: 5355,
            lng_centi_deg: 999,
            sunrise_utc_min: 440,
            sunset_utc_min: 970,
            solar_noon_utc_min: 705,
            tz_abbr: copy_fixed_str::<8>("CET"),
            rule_label: copy_fixed_str::<20>("EU"),
            geo_raw_str: copy_fixed_str::<16>("9C 0E 1C"),
            light_mode: copy_fixed_str::<16>("day"),
        };
        assert_eq!(ClockMetaWire::from_bytes(&c.to_bytes()), Some(c));

        let ve = VfsEntryWire {
            size: 4096,
            kind: VFS_KIND_FILE,
            read_only: 1,
            hidden: 0,
            has_time: 1,
            year: 2026,
            month: 12,
            day: 28,
            hour: 14,
            minute: 30,
            name: copy_fixed_str::<64>("coreutils.elf"),
        };
        assert_eq!(VfsEntryWire::from_bytes(&ve.to_bytes()), Some(ve));
        assert_eq!(ve.name_str(), "coreutils.elf");

        let vm = VfsMountWire {
            cluster_size_bytes: 4096,
            total_clusters: 8192,
            free_clusters: 4096,
            fs_kind: 1,
            is_rw: 0,
            mountpoint: copy_fixed_str::<24>("/boot/efi"),
            device_name: copy_fixed_str::<16>("usb0p1"),
            label: copy_fixed_str::<32>("FERRUMOS"),
        };
        assert_eq!(VfsMountWire::from_bytes(&vm.to_bytes()), Some(vm));
        assert_eq!(vm.fs_kind_str(), "fat32");

        let kh = KbdStatusHeaderWire {
            active_count: 1,
            policy_code: 0,
            led_mask: 0x02,
            initial_delay_ms: 400,
            repeat_interval_ms: 33,
            queue_pushed: 42,
            queue_dropped: 0,
        };
        assert_eq!(KbdStatusHeaderWire::from_bytes(&kh.to_bytes()), Some(kh));

        let kd = KbdDeviceWire {
            controller_idx: 0,
            dev_addr: 2,
            ep_addr: 0x81,
            interval_ms: 10,
            vendor_id: 0x05AC,
            product_id: 0x0253,
            max_packet: 8,
            led_mask: 0x02,
            layout_kind: 1,
            tt_hub_addr: 0,
            tt_port: 0,
            report_count: 99,
            route_path: copy_fixed_str::<24>("P1"),
        };
        assert_eq!(KbdDeviceWire::from_bytes(&kd.to_bytes()), Some(kd));

        let ke = KbdRawEventWire {
            timestamp_ms: 12345,
            usage: 0x04,
            pressed: 1,
            raw_mods: 0x02,
            is_apple: 1,
        };
        assert_eq!(KbdRawEventWire::from_bytes(&ke.to_bytes()), Some(ke));

        let hud = HudStatusWire {
            fps_mode_code: 1,
            primary_enabled: 1,
            sprite_enabled: 1,
            cursor_mode_code: 1,
            gpu_vendor_id: 0x8086,
            gpu_device_id: 0x0166,
            fps_target_us: 8333,
            current_fps: 120,
            current_frame_us: 320,
            sprite_w: 1120,
            sprite_h: 640,
            sprite_x: 80,
            sprite_y: 64,
            cursor_x: 100,
            cursor_y: 120,
            rtc_hour: 14,
            rtc_minute: 30,
            has_override: 0,
            override_hour: 0,
            override_minute: 0,
            light_dir_milli: [350, -520, 780],
            gpu_kind: copy_fixed_str::<16>("IntelGen7"),
            light_src: copy_fixed_str::<16>("geo-solar"),
            light_mode: copy_fixed_str::<16>("day"),
        };
        assert_eq!(HudStatusWire::from_bytes(&hud.to_bytes()), Some(hud));
    }
}
