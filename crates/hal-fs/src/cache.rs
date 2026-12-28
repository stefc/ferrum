//! Heap-basierter Sektor-Cache (`0 B` Sektor-Arrays auf dem `16-KiB`-Kernel-Stack).

use alloc::vec;
use alloc::vec::Vec;

use crate::part::PartitionIo;
use crate::types::FsError;

/// Standardgröße des pro Volume allozierten Sektor-Caches (`64` Sektoren = `32 KiB` bei 512-B-Medien).
/// Hält Verzeichnis- und FAT-Sektoren beim sequenziellen Lesen mehrerer Dateien dauerhaft im RAM.
pub const DEFAULT_CACHE_LINES: usize = 64;

#[derive(Clone, Copy)]
struct CacheMeta {
    valid: bool,
    dirty: bool,
    lba: u64,
    last_used: u64,
}

/// Kompakter LRU-Sektor-Cache für `512-B`- und `4096-B`-(`4Kn`-)Partitionen.
pub struct SectorCache {
    block_size: usize,
    lines: usize,
    data: Vec<u8>,
    meta: Vec<CacheMeta>,
    clock: u64,
}

impl SectorCache {
    /// Alloziert `lines` Cache-Linien der Größe `block_size` komplett auf dem Heap.
    pub fn new(block_size: u32, lines: usize) -> Result<Self, FsError> {
        let bs = block_size as usize;
        if bs != 512 && bs != 4096 {
            return Err(FsError::OutOfBounds);
        }
        let n = lines.max(2);
        Ok(Self {
            block_size: bs,
            lines: n,
            data: vec![0u8; bs * n],
            meta: vec![
                CacheMeta {
                    valid: false,
                    dirty: false,
                    lba: 0,
                    last_used: 0,
                };
                n
            ],
            clock: 0,
        })
    }

    pub fn block_size(&self) -> usize {
        self.block_size
    }

    fn slot_range(&self, slot: usize) -> core::ops::Range<usize> {
        let start = slot * self.block_size;
        start..start + self.block_size
    }

    fn ensure_slot(&mut self, lba: u64, io: &mut dyn PartitionIo) -> Result<usize, FsError> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if let Some(idx) = self.meta.iter().position(|m| m.valid && m.lba == lba) {
            self.meta[idx].last_used = tick;
            return Ok(idx);
        }

        let victim = if let Some(free_idx) = self.meta.iter().position(|m| !m.valid) {
            free_idx
        } else {
            self.meta
                .iter()
                .enumerate()
                .min_by_key(|(_, m)| m.last_used)
                .map(|(i, _)| i)
                .unwrap_or(0)
        };

        if self.meta[victim].valid && self.meta[victim].dirty {
            let old_lba = self.meta[victim].lba;
            let range = self.slot_range(victim);
            io.write_blocks(old_lba, &self.data[range])?;
            self.meta[victim].dirty = false;
        }

        let range = self.slot_range(victim);
        io.read_blocks(lba, &mut self.data[range])?;
        self.meta[victim] = CacheMeta {
            valid: true,
            dirty: false,
            lba,
            last_used: tick,
        };
        Ok(victim)
    }

    /// Liest einen Sektor aus dem Cache (oder lädt ihn bei Cache-Miss).
    pub fn read_sector(&mut self, lba: u64, io: &mut dyn PartitionIo) -> Result<&[u8], FsError> {
        let slot = self.ensure_slot(lba, io)?;
        Ok(&self.data[self.slot_range(slot)])
    }

    /// Liefert eine beschreibbare Referenz auf einen gecachten Sektor und markiert ihn `dirty`.
    pub fn write_sector_mut(
        &mut self,
        lba: u64,
        io: &mut dyn PartitionIo,
    ) -> Result<&mut [u8], FsError> {
        if io.read_only() {
            return Err(FsError::ReadOnlyMount);
        }
        let slot = self.ensure_slot(lba, io)?;
        self.meta[slot].dirty = true;
        let range = self.slot_range(slot);
        Ok(&mut self.data[range])
    }

    /// Schreibt alle schmutzigen Cache-Linien aufsteigend nach LBA sortiert zurück (`sort_unstable_by_key`)
    /// und ruft anschließend `io.flush()` auf.
    pub fn flush_dirty(&mut self, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        let mut dirty_slots: Vec<(u64, usize)> = Vec::with_capacity(self.lines);
        for (i, m) in self.meta.iter().enumerate() {
            if m.valid && m.dirty {
                dirty_slots.push((m.lba, i));
            }
        }
        if dirty_slots.is_empty() {
            return Ok(());
        }
        dirty_slots.sort_unstable_by_key(|&(lba, _)| lba);
        for (lba, slot) in dirty_slots {
            let range = self.slot_range(slot);
            io.write_blocks(lba, &self.data[range])?;
            self.meta[slot].dirty = false;
        }
        io.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::MemPartition;

    #[test]
    fn sector_cache_flushes_dirty_lines_sorted_by_lba() {
        let mut mem = MemPartition::new(alloc::vec![0u8; 8 * 512], 512, false);
        let mut cache = SectorCache::new(512, 4).unwrap();
        cache.write_sector_mut(5, &mut mem).unwrap()[0] = 0x55;
        cache.write_sector_mut(1, &mut mem).unwrap()[0] = 0x11;
        cache.write_sector_mut(3, &mut mem).unwrap()[0] = 0x33;
        assert_eq!(mem.writes, 0);
        cache.flush_dirty(&mut mem).unwrap();
        assert_eq!(mem.writes, 3);
        assert_eq!(mem.flushes, 1);
        assert_eq!(mem.data[1 * 512], 0x11);
        assert_eq!(mem.data[3 * 512], 0x33);
        assert_eq!(mem.data[5 * 512], 0x55);
    }
}
