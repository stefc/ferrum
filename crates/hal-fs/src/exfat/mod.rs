//! Vollständiger `#![no_std]`-Read/Write-exFAT-Treiber (Microsoft exFAT Rev. 1.00).
//!
//! Unterstützt `512 B` und `4096 B` (`4Kn`) Sektorgrößen, Main-/Backup-`BootChecksum`,
//! Allocation-Bitmap (`0x81`), Up-Case Table (`0x82`), sowohl `NoFatChain = 1` als auch
//! `32-Bit`-FAT-Ketten, `ValidDataLength` vs. `DataLength` sowie vollständige Schreiboperationen
//! (`write_file`, `create_dir`, `remove_file`, `remove_dir`, `sync`).

pub mod bitmap;
pub mod boot;
pub mod entries;
pub mod format;
pub mod upcase;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::cache::{SectorCache, DEFAULT_CACHE_LINES};
use crate::part::PartitionIo;
use crate::types::{
    split_components, split_parent_and_name, validate_entry_name, FileSystem, FsDirEntry, FsError,
    FsKind, FsNodeKind, FsVolumeStats,
};
use bitmap::AllocationBitmap;
use boot::ExFatBootSector;
use entries::{
    build_entry_set, compute_set_checksum, parse_entry_set, utf16_to_string, ExFatEntry,
    ATTR_ARCHIVE, ATTR_DIRECTORY, ENTRY_BITMAP, ENTRY_EOD, ENTRY_FILE, ENTRY_LABEL, ENTRY_UPCASE,
    STREAM_FLAG_NO_FAT_CHAIN,
};
use upcase::UpCaseTable;

const EXFAT_FAT_BAD: u32 = 0xFFFF_FFF7;
const EXFAT_FAT_EOC: u32 = 0xFFFF_FFFF;
const MAX_DIR_SLOTS: usize = 65_536;

/// Eingehängtes exFAT-Volume inkl. Heap-`SectorCache`, Bitmap & `Up-Case Table`.
pub struct ExFatVolume {
    boot: ExFatBootSector,
    bitmap: AllocationBitmap,
    upcase: UpCaseTable,
    label: String,
    read_only: bool,
    cache: SectorCache,
}

#[derive(Clone, Copy)]
struct DirStream {
    first_cluster: u32,
    data_length: u64,
    no_fat_chain: bool,
}

impl ExFatVolume {
    /// Mountet ein exFAT-Volume (Main-/Backup-Boot-Checksum, Bitmap `0x81`, Up-Case `0x82`, Label `0x83`).
    pub fn mount(io: &mut dyn PartitionIo, force_ro: bool) -> Result<Self, FsError> {
        let boot = ExFatBootSector::read_and_validate(io)?;
        let cache = SectorCache::new(boot.bytes_per_sector, DEFAULT_CACHE_LINES)?;
        let mut vol = Self {
            boot,
            bitmap: AllocationBitmap::empty(),
            upcase: UpCaseTable::ascii_latin1_fallback(),
            label: String::new(),
            read_only: force_ro || io.read_only(),
            cache,
        };

        // Root-Verzeichnis scannen, um Bitmap, Up-Case Table & Volume Label zu laden.
        let root_stream = DirStream {
            first_cluster: boot.root_cluster,
            data_length: u64::MAX,
            no_fat_chain: false,
        };
        let raw = vol.read_dir_raw_slots(root_stream, io)?;
        let mut upcase_meta: Option<(u32, u64, u32)> = None;
        let mut i = 0usize;
        while i + 32 <= raw.len() {
            let ty = raw[i];
            if ty == ENTRY_EOD {
                break;
            }
            match ty {
                ENTRY_BITMAP => {
                    let flags = raw[i + 1];
                    if (flags & 0x01) == 0 {
                        let fc = u32::from_le_bytes([
                            raw[i + 20],
                            raw[i + 21],
                            raw[i + 22],
                            raw[i + 23],
                        ]);
                        let dl = u64::from_le_bytes([
                            raw[i + 24],
                            raw[i + 25],
                            raw[i + 26],
                            raw[i + 27],
                            raw[i + 28],
                            raw[i + 29],
                            raw[i + 30],
                            raw[i + 31],
                        ]);
                        vol.bitmap = AllocationBitmap {
                            first_cluster: fc,
                            data_length: dl,
                            is_valid: fc >= 2 && dl > 0,
                        };
                    }
                    i += 32;
                }
                ENTRY_UPCASE => {
                    let csum = u32::from_le_bytes([raw[i + 4], raw[i + 5], raw[i + 6], raw[i + 7]]);
                    let fc =
                        u32::from_le_bytes([raw[i + 20], raw[i + 21], raw[i + 22], raw[i + 23]]);
                    let dl = u64::from_le_bytes([
                        raw[i + 24],
                        raw[i + 25],
                        raw[i + 26],
                        raw[i + 27],
                        raw[i + 28],
                        raw[i + 29],
                        raw[i + 30],
                        raw[i + 31],
                    ]);
                    if fc >= 2 && dl > 0 && dl <= 256 * 1024 {
                        upcase_meta = Some((fc, dl, csum));
                    }
                    i += 32;
                }
                ENTRY_LABEL => {
                    let count = (raw[i + 1] as usize).min(11);
                    let mut units = [0u16; 11];
                    for (k, slot) in units.iter_mut().enumerate().take(count) {
                        *slot = u16::from_le_bytes([raw[i + 2 + k * 2], raw[i + 3 + k * 2]]);
                    }
                    vol.label = utf16_to_string(&units[..count]);
                    i += 32;
                }
                ENTRY_FILE => {
                    let sec_cnt = raw[i + 1] as usize;
                    i += (1 + sec_cnt) * 32;
                }
                _ => {
                    i += 32;
                }
            }
        }

        if let Some((fc, dl, csum)) = upcase_meta {
            let mut ubuf = vec![0u8; dl as usize];
            let s = DirStream {
                first_cluster: fc,
                data_length: dl,
                no_fat_chain: false,
            };
            if vol.read_stream_bytes(s, 0, &mut ubuf, io).is_ok() {
                if let Some(tbl) = UpCaseTable::parse(&ubuf, Some(csum)) {
                    vol.upcase = tbl;
                }
            }
        }

        Ok(vol)
    }

    /// Schaltet das Read-Only-Flag einer bereits gemounteten Instanz um (z. B. nach
    /// `WriteProtectPolicy`-Prüfung im Auto-Mount ohne erneutes Lesen von Boot/Up-Case).
    #[inline]
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    fn root_stream(&self) -> DirStream {
        DirStream {
            first_cluster: self.boot.root_cluster,
            data_length: u64::MAX,
            no_fat_chain: false,
        }
    }

    /// Liest einen 32-Bit-exFAT-FAT-Eintrag (`None` bei EOC).
    fn read_fat(&mut self, cluster: u32, io: &mut dyn PartitionIo) -> Result<Option<u32>, FsError> {
        if cluster < 2 || cluster >= self.boot.cluster_count.saturating_add(2) {
            return Err(FsError::CorruptChain);
        }
        let bps = self.boot.bytes_per_sector as u64;
        let byte_off = (self.boot.fat_offset as u64) * bps + (cluster as u64) * 4;
        let lba = byte_off / bps;
        let off = (byte_off % bps) as usize;
        let sec = self.cache.read_sector(lba, io)?;
        let val = u32::from_le_bytes([sec[off], sec[off + 1], sec[off + 2], sec[off + 3]]);
        if val >= 0xFFFF_FFF8 {
            Ok(None)
        } else if val == 0
            || val == EXFAT_FAT_BAD
            || val >= self.boot.cluster_count.saturating_add(2)
        {
            Err(FsError::CorruptChain)
        } else {
            Ok(Some(val))
        }
    }

    /// Schreibt einen 32-Bit-exFAT-FAT-Eintrag in alle FAT-Kopien (`1..=2`).
    fn write_fat(
        &mut self,
        cluster: u32,
        value: u32,
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        if cluster < 2 || cluster >= self.boot.cluster_count.saturating_add(2) {
            return Err(FsError::CorruptChain);
        }
        let bps = self.boot.bytes_per_sector as u64;
        for f in 0..self.boot.num_fats {
            let fat_base = self.boot.fat_offset as u64 + (f as u64) * (self.boot.fat_length as u64);
            let byte_off = fat_base * bps + (cluster as u64) * 4;
            let lba = byte_off / bps;
            let off = (byte_off % bps) as usize;
            let sec = self.cache.write_sector_mut(lba, io)?;
            sec[off..off + 4].copy_from_slice(&value.to_le_bytes());
        }
        Ok(())
    }

    fn next_cluster_in_stream(
        &mut self,
        stream: DirStream,
        cur_cluster: u32,
        io: &mut dyn PartitionIo,
    ) -> Result<Option<u32>, FsError> {
        if stream.no_fat_chain {
            let nxt = cur_cluster.saturating_add(1);
            if nxt >= self.boot.cluster_count.saturating_add(2) {
                Ok(None)
            } else {
                Ok(Some(nxt))
            }
        } else {
            self.read_fat(cur_cluster, io)
        }
    }

    /// Liest `[offset, offset + buf.len())` aus einem exFAT-Stream (`NoFatChain` oder FAT-Kette).
    fn read_stream_bytes(
        &mut self,
        stream: DirStream,
        offset: u64,
        buf: &mut [u8],
        io: &mut dyn PartitionIo,
    ) -> Result<usize, FsError> {
        if buf.is_empty() || offset >= stream.data_length || stream.first_cluster < 2 {
            return Ok(0);
        }
        let cl_sz = self.boot.cluster_size_bytes() as u64;
        let bps = self.boot.bytes_per_sector as usize;
        let target = (stream.data_length - offset).min(buf.len() as u64) as usize;

        let skip = offset / cl_sz;
        let mut cl_off = (offset % cl_sz) as usize;
        let mut cur = if stream.no_fat_chain {
            stream.first_cluster.saturating_add(skip as u32)
        } else {
            let mut c = stream.first_cluster;
            for _ in 0..skip {
                c = self.read_fat(c, io)?.ok_or(FsError::CorruptChain)?;
            }
            c
        };

        let mut copied = 0usize;
        let mut steps = 0u32;
        while copied < target {
            if steps > self.boot.cluster_count {
                return Err(FsError::CorruptChain);
            }
            steps += 1;

            let base_lba = self.boot.cluster_to_lba(cur)?;
            let mut sec_idx = cl_off / bps;
            let mut sec_off = cl_off % bps;
            while sec_idx < self.boot.sectors_per_cluster as usize && copied < target {
                let sec = self.cache.read_sector(base_lba + sec_idx as u64, io)?;
                let take = (sec.len() - sec_off).min(target - copied);
                buf[copied..copied + take].copy_from_slice(&sec[sec_off..sec_off + take]);
                copied += take;
                sec_idx += 1;
                sec_off = 0;
            }
            cl_off = 0;
            if copied < target {
                cur = match self.next_cluster_in_stream(stream, cur, io)? {
                    Some(n) => n,
                    None => break,
                };
            }
        }
        Ok(copied)
    }

    /// Schreibt `data` sequentiell ab Byte `0` in eine bereits allozierte Cluster-Kette.
    fn write_stream_bytes(
        &mut self,
        stream: DirStream,
        offset: u64,
        data: &[u8],
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        if data.is_empty() {
            return Ok(());
        }
        let cl_sz = self.boot.cluster_size_bytes() as u64;
        let bps = self.boot.bytes_per_sector as usize;
        let skip = offset / cl_sz;
        let mut cl_off = (offset % cl_sz) as usize;
        let mut cur = if stream.no_fat_chain {
            stream.first_cluster.saturating_add(skip as u32)
        } else {
            let mut c = stream.first_cluster;
            for _ in 0..skip {
                c = self.read_fat(c, io)?.ok_or(FsError::CorruptChain)?;
            }
            c
        };

        let mut written = 0usize;
        let mut steps = 0u32;
        while written < data.len() {
            if steps > self.boot.cluster_count {
                return Err(FsError::CorruptChain);
            }
            steps += 1;
            let base_lba = self.boot.cluster_to_lba(cur)?;
            let mut sec_idx = cl_off / bps;
            let mut sec_off = cl_off % bps;
            while sec_idx < self.boot.sectors_per_cluster as usize && written < data.len() {
                let sec = self.cache.write_sector_mut(base_lba + sec_idx as u64, io)?;
                let take = (sec.len() - sec_off).min(data.len() - written);
                sec[sec_off..sec_off + take].copy_from_slice(&data[written..written + take]);
                written += take;
                sec_idx += 1;
                sec_off = 0;
            }
            cl_off = 0;
            if written < data.len() {
                cur = self
                    .next_cluster_in_stream(stream, cur, io)?
                    .ok_or(FsError::CorruptChain)?;
            }
        }
        Ok(())
    }

    /// Liest die vollständige Cluster-Kette eines Verzeichnisses als rohes `32-B`-Slot-Array.
    fn read_dir_raw_slots(
        &mut self,
        stream: DirStream,
        io: &mut dyn PartitionIo,
    ) -> Result<Vec<u8>, FsError> {
        self.read_dir_raw_slots_inner(stream, io, true)
    }

    fn read_dir_raw_slots_inner(
        &mut self,
        stream: DirStream,
        io: &mut dyn PartitionIo,
        stop_at_eod: bool,
    ) -> Result<Vec<u8>, FsError> {
        let cl_sz = self.boot.cluster_size_bytes() as usize;
        let bps = self.boot.bytes_per_sector as usize;
        let max_bytes = (MAX_DIR_SLOTS * 32) as u64;
        let byte_limit = stream.data_length.min(max_bytes) as usize;
        let mut out = Vec::new();
        let mut cur = stream.first_cluster;
        let mut steps = 0u32;

        loop {
            if steps > self.boot.cluster_count || out.len() >= byte_limit {
                break;
            }
            steps += 1;
            let base_lba = self.boot.cluster_to_lba(cur)?;
            let mut got_eod = false;
            for s in 0..self.boot.sectors_per_cluster as usize {
                let sec = self.cache.read_sector(base_lba + s as u64, io)?;
                out.extend_from_slice(sec);
                if stop_at_eod {
                    let mut off = out.len() - bps;
                    while off + 32 <= out.len() {
                        if out[off] == ENTRY_EOD {
                            got_eod = true;
                            break;
                        }
                        off += 32;
                    }
                }
                if got_eod || out.len() >= byte_limit {
                    break;
                }
            }
            if got_eod || out.len() >= byte_limit || out.len() + cl_sz > byte_limit {
                break;
            }
            match self.next_cluster_in_stream(stream, cur, io)? {
                Some(n) => cur = n,
                None => break,
            }
        }
        Ok(out)
    }

    fn scan_dir_entries(
        &mut self,
        stream: DirStream,
        io: &mut dyn PartitionIo,
    ) -> Result<Vec<ExFatEntry>, FsError> {
        let raw = self.read_dir_raw_slots(stream, io)?;
        let total_slots = raw.len() / 32;
        let mut entries = Vec::new();
        let mut slot = 0usize;
        while slot < total_slots {
            let off = slot * 32;
            let ty = raw[off];
            if ty == ENTRY_EOD {
                break;
            }
            if ty != ENTRY_FILE {
                slot += 1;
                continue;
            }
            let sec_count = raw[off + 1] as usize;
            let set_slots = 1 + sec_count;
            if set_slots < 3 || slot + set_slots > total_slots {
                return Err(FsError::CorruptBpbOrHeader);
            }
            let entry = parse_entry_set(&raw[off..off + set_slots * 32], slot, set_slots)?;
            entries.push(entry);
            slot += set_slots;
        }
        Ok(entries)
    }

    fn resolve_components_with_parent(
        &mut self,
        comps: &[&str],
        io: &mut dyn PartitionIo,
    ) -> Result<(Option<DirStream>, DirStream, Option<ExFatEntry>), FsError> {
        let mut grandparent: Option<DirStream> = None;
        let mut cur_stream = self.root_stream();
        let mut last_entry: Option<ExFatEntry> = None;
        for comp in comps {
            let needle_u16: Vec<u16> = comp.encode_utf16().collect();
            let needle_hash = self.upcase.name_hash(&needle_u16);
            let list = self.scan_dir_entries(cur_stream, io)?;
            let found = list
                .into_iter()
                .find(|e| {
                    e.name_hash == needle_hash
                        && self.upcase.eq_ignore_case(&e.name_utf16, &needle_u16)
                })
                .ok_or(FsError::NotFound)?;
            if found.meta.kind == FsNodeKind::Directory {
                grandparent = Some(cur_stream);
                cur_stream = DirStream {
                    first_cluster: found.first_cluster,
                    data_length: found.data_length,
                    no_fat_chain: found.no_fat_chain,
                };
            }
            last_entry = Some(found);
        }
        Ok((grandparent, cur_stream, last_entry))
    }

    fn resolve_components(
        &mut self,
        comps: &[&str],
        io: &mut dyn PartitionIo,
    ) -> Result<(DirStream, Option<ExFatEntry>), FsError> {
        let (_, cur_stream, last_entry) = self.resolve_components_with_parent(comps, io)?;
        Ok((cur_stream, last_entry))
    }

    /// Alloziert `count` Cluster: bevorzugt zusammenhängend (`NoFatChain = 1`),
    /// sonst fragmentiert über die `32-Bit`-exFAT-FAT-Kette (`NoFatChain = 0`).
    fn alloc_data_clusters(
        &mut self,
        count: u32,
        io: &mut dyn PartitionIo,
    ) -> Result<(u32, bool), FsError> {
        if count == 0 {
            return Ok((0, true));
        }
        if let Some(start) = self
            .bitmap
            .alloc_contiguous(&self.boot, count, &mut self.cache, io)?
        {
            return Ok((start, true));
        }
        let mut first = 0u32;
        let mut prev = 0u32;
        let mut hint = 2u32;
        for i in 0..count {
            let cl = match self.bitmap.alloc_one(&self.boot, hint, &mut self.cache, io) {
                Ok(c) => c,
                Err(e) => {
                    if first >= 2 {
                        let _ = self.free_data_clusters(first, i, false, io);
                    }
                    return Err(e);
                }
            };
            if i == 0 {
                first = cl;
            } else {
                self.write_fat(prev, cl, io)?;
            }
            prev = cl;
            hint = cl + 1;
        }
        self.write_fat(prev, EXFAT_FAT_EOC, io)?;
        Ok((first, false))
    }

    fn free_data_clusters(
        &mut self,
        first_cluster: u32,
        data_clusters: u32,
        no_fat_chain: bool,
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        if first_cluster < 2 {
            return Ok(());
        }
        if no_fat_chain {
            for i in 0..data_clusters {
                self.bitmap.set_cluster(
                    &self.boot,
                    first_cluster + i,
                    false,
                    &mut self.cache,
                    io,
                )?;
            }
            return Ok(());
        }
        let mut cur = first_cluster;
        let mut steps = 0u32;
        loop {
            if steps > self.boot.cluster_count {
                return Err(FsError::CorruptChain);
            }
            steps += 1;
            let nxt = self.read_fat(cur, io)?;
            self.write_fat(cur, 0, io)?;
            self.bitmap
                .set_cluster(&self.boot, cur, false, &mut self.cache, io)?;
            match nxt {
                Some(n) => cur = n,
                None => return Ok(()),
            }
        }
    }

    fn clear_cluster(&mut self, cluster: u32, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        let base_lba = self.boot.cluster_to_lba(cluster)?;
        for s in 0..self.boot.sectors_per_cluster as u64 {
            let sec = self.cache.write_sector_mut(base_lba + s, io)?;
            sec.fill(0);
        }
        Ok(())
    }

    /// Löscht ein Entry-Set in einem Verzeichnis (`0x85 -> 0x05`, `0xC0 -> 0x40`, `0xC1 -> 0x41`).
    fn mark_entry_set_deleted(
        &mut self,
        dir_stream: DirStream,
        slot_start: usize,
        slot_count: usize,
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        let raw = self.read_dir_raw_slots(dir_stream, io)?;
        for i in 0..slot_count {
            let byte_off = (slot_start + i) * 32;
            if byte_off >= raw.len() {
                break;
            }
            let old_ty = raw[byte_off];
            let new_ty = [old_ty & 0x7F];
            self.write_stream_bytes(dir_stream, byte_off as u64, &new_ty, io)?;
        }
        Ok(())
    }

    /// Schreibt ein neues Entry-Set an die erste freie Lücke im Verzeichnis (oder hängt einen Cluster an).
    fn insert_entry_set(
        &mut self,
        grandparent_stream: Option<DirStream>,
        parent_stream: DirStream,
        parent_entry: Option<&ExFatEntry>,
        encoded: &[u8],
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        let need_slots = encoded.len() / 32;
        // Alle bereits allozierten Cluster lesen, damit `ENTRY_EOD` nicht vorzeitig abbricht
        // und verbleibende ungenutzte Slots im letzten Cluster korrekt erkannt/gefüllt werden.
        let raw = self.read_dir_raw_slots_inner(parent_stream, io, false)?;
        let total_slots = raw.len() / 32;

        // Suche `need_slots` zusammenhängende freie Slots (`(raw[off] & 0x80) == 0`).
        let mut run_start = 0usize;
        let mut run_len = 0usize;
        let mut found = None;
        for slot in 0..total_slots {
            let ty = raw[slot * 32];
            if (ty & 0x80) == 0 {
                if run_len == 0 {
                    run_start = slot;
                }
                run_len += 1;
                if run_len == need_slots {
                    found = Some(run_start);
                    break;
                }
            } else {
                run_len = 0;
            }
        }

        if let Some(slot) = found {
            // Eventuelle frühere `ENTRY_EOD` (`0x00`) vor `slot` auf `0x05` (nicht belegt) setzen,
            // sonst bricht ein Scanner vor dem neu geschriebenen Eintrag ab.
            for prev in 0..slot {
                if raw[prev * 32] == ENTRY_EOD {
                    self.write_stream_bytes(parent_stream, (prev * 32) as u64, &[0x05], io)?;
                }
            }
            return self.write_stream_bytes(parent_stream, (slot * 32) as u64, encoded, io);
        }

        // Kein freier Platz im bestehenden Verzeichnis: verbleibende `ENTRY_EOD`-Slots im
        // Alt-Cluster mit `0x05` markieren, damit Scanner den angehängten Cluster erreichen.
        for prev in 0..total_slots {
            if raw[prev * 32] == ENTRY_EOD {
                self.write_stream_bytes(parent_stream, (prev * 32) as u64, &[0x05], io)?;
            }
        }

        // Kein freier Platz im bestehenden Verzeichnis: 1 neuen Cluster anhängen.
        let new_cl = self.bitmap.alloc_one(&self.boot, 2, &mut self.cache, io)?;
        self.clear_cluster(new_cl, io)?;
        let mut cur = parent_stream.first_cluster;
        let mut count = 1u32;
        while let Some(n) = self.next_cluster_in_stream(parent_stream, cur, io)? {
            if parent_stream.no_fat_chain
                && (count as u64) * (self.boot.cluster_size_bytes() as u64)
                    >= parent_stream.data_length
            {
                break;
            }
            cur = n;
            count += 1;
            if count > self.boot.cluster_count {
                return Err(FsError::CorruptChain);
            }
        }
        if parent_stream.no_fat_chain && parent_entry.is_some() {
            // Von NoFatChain sauber auf FAT-Kette umschalten.
            let fc = parent_stream.first_cluster;
            for i in 0..count.saturating_sub(1) {
                self.write_fat(fc + i, fc + i + 1, io)?;
            }
            self.write_fat(fc + count - 1, new_cl, io)?;
            self.write_fat(new_cl, EXFAT_FAT_EOC, io)?;
        } else {
            self.write_fat(cur, new_cl, io)?;
            self.write_fat(new_cl, EXFAT_FAT_EOC, io)?;
        }
        let cl_lba = self.boot.cluster_to_lba(new_cl)?;
        let bps = self.boot.bytes_per_sector;
        let mut rem = encoded;
        let mut s = 0u64;
        while !rem.is_empty() {
            let sec = self.cache.write_sector_mut(cl_lba + s, io)?;
            let take = rem.len().min(bps as usize);
            sec[..take].copy_from_slice(&rem[..take]);
            rem = &rem[take..];
            s += 1;
        }
        // Falls es ein Unterverzeichnis ist, `DataLength`, `ValidDataLength`, `NoFatChain = 0`
        // und `SetChecksum` im Eltern-Entry auf dem Datenträger aktualisieren.
        if let (Some(gp), Some(pe)) = (grandparent_stream, parent_entry) {
            let new_len = (count as u64 + 1) * (self.boot.cluster_size_bytes() as u64);
            let mut raw_pe = vec![0u8; pe.set_slot_count * 32];
            let entry_off = (pe.set_slot_start * 32) as u64;
            let n = self.read_stream_bytes(gp, entry_off, &mut raw_pe, io)?;
            if n == raw_pe.len() {
                raw_pe[33] &= !STREAM_FLAG_NO_FAT_CHAIN;
                raw_pe[40..48].copy_from_slice(&new_len.to_le_bytes());
                raw_pe[56..64].copy_from_slice(&new_len.to_le_bytes());
                let csum = compute_set_checksum(&raw_pe);
                raw_pe[2..4].copy_from_slice(&csum.to_le_bytes());
                self.write_stream_bytes(gp, entry_off, &raw_pe, io)?;
            }
        }
        Ok(())
    }

    fn ensure_writable(&self, io: &dyn PartitionIo) -> Result<(), FsError> {
        if self.read_only || io.read_only() {
            return Err(FsError::ReadOnlyMount);
        }
        if !self.bitmap.is_valid {
            return Err(FsError::CorruptBpbOrHeader);
        }
        Ok(())
    }
}

impl FileSystem for ExFatVolume {
    fn kind(&self) -> FsKind {
        FsKind::ExFat
    }

    fn stats(&mut self, io: &mut dyn PartitionIo) -> Result<FsVolumeStats, FsError> {
        let free = self.bitmap.count_free(&self.boot, &mut self.cache, io).ok();
        Ok(FsVolumeStats {
            kind: FsKind::ExFat,
            label: self.label.clone(),
            logical_block_size: self.boot.bytes_per_sector,
            cluster_size_bytes: self.boot.cluster_size_bytes(),
            total_clusters: self.boot.cluster_count,
            free_clusters: free,
        })
    }

    fn stat_path(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<FsDirEntry, FsError> {
        let comps = split_components(path);
        if comps.is_empty() {
            return Ok(FsDirEntry {
                name: String::from("/"),
                kind: FsNodeKind::Directory,
                size: 0,
                modified: None,
                read_only_attr: self.read_only,
                hidden_attr: false,
            });
        }
        let (_, entry) = self.resolve_components(&comps, io)?;
        Ok(entry.ok_or(FsError::NotFound)?.meta)
    }

    fn read_dir(
        &mut self,
        path: &str,
        io: &mut dyn PartitionIo,
        out: &mut Vec<FsDirEntry>,
    ) -> Result<(), FsError> {
        let comps = split_components(path);
        let (stream, entry) = self.resolve_components(&comps, io)?;
        if let Some(e) = entry {
            if e.meta.kind != FsNodeKind::Directory {
                return Err(FsError::NotADirectory);
            }
        }
        let list = self.scan_dir_entries(stream, io)?;
        out.clear();
        out.extend(list.into_iter().map(|e| e.meta));
        Ok(())
    }

    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        buf: &mut [u8],
        io: &mut dyn PartitionIo,
    ) -> Result<usize, FsError> {
        let comps = split_components(path);
        if comps.is_empty() {
            return Err(FsError::IsADirectory);
        }
        let (_, entry_opt) = self.resolve_components(&comps, io)?;
        let entry = entry_opt.ok_or(FsError::NotFound)?;
        if entry.meta.kind == FsNodeKind::Directory {
            return Err(FsError::IsADirectory);
        }
        if offset >= entry.data_length || buf.is_empty() {
            return Ok(0);
        }
        let want = (entry.data_length - offset).min(buf.len() as u64) as usize;
        // Sparse-/Prealloc-Schutz: bis ValidDataLength echte Daten lesen, darüber Nullen liefern.
        let valid_end = entry.valid_data_length.min(entry.data_length);
        let real_len = if offset < valid_end {
            (valid_end - offset).min(want as u64) as usize
        } else {
            0
        };
        if real_len > 0 {
            let s = DirStream {
                first_cluster: entry.first_cluster,
                data_length: valid_end,
                no_fat_chain: entry.no_fat_chain,
            };
            let _ = self.read_stream_bytes(s, offset, &mut buf[..real_len], io)?;
        }
        if want > real_len {
            buf[real_len..want].fill(0);
        }
        Ok(want)
    }

    fn write_file(
        &mut self,
        path: &str,
        data: &[u8],
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        self.ensure_writable(io)?;
        let (parent_comps, name) = split_parent_and_name(path)?;
        validate_entry_name(name)?;
        let (grandparent_stream, parent_stream, parent_entry) =
            self.resolve_components_with_parent(&parent_comps, io)?;
        if let Some(ref pe) = parent_entry {
            if pe.meta.kind != FsNodeKind::Directory {
                return Err(FsError::NotADirectory);
            }
        }

        // Existiert bereits eine Datei mit diesem Namen => alte Version ersetzen.
        let needle_u16: Vec<u16> = name.encode_utf16().collect();
        let needle_hash = self.upcase.name_hash(&needle_u16);
        let existing = self
            .scan_dir_entries(parent_stream, io)?
            .into_iter()
            .find(|e| {
                e.name_hash == needle_hash && self.upcase.eq_ignore_case(&e.name_utf16, &needle_u16)
            });
        if let Some(old) = existing {
            if old.meta.kind == FsNodeKind::Directory {
                return Err(FsError::IsADirectory);
            }
            let cl_sz = self.boot.cluster_size_bytes() as u64;
            let old_clusters = old.data_length.div_ceil(cl_sz) as u32;
            self.mark_entry_set_deleted(parent_stream, old.set_slot_start, old.set_slot_count, io)?;
            self.free_data_clusters(old.first_cluster, old_clusters, old.no_fat_chain, io)?;
        }

        let cl_sz = self.boot.cluster_size_bytes() as u64;
        let need_clusters = (data.len() as u64).div_ceil(cl_sz) as u32;
        let (first_cluster, no_fat_chain) = self.alloc_data_clusters(need_clusters, io)?;
        if !data.is_empty() {
            let s = DirStream {
                first_cluster,
                data_length: data.len() as u64,
                no_fat_chain,
            };
            self.write_stream_bytes(s, 0, data, io)?;
        }
        let encoded = build_entry_set(
            name,
            ATTR_ARCHIVE,
            first_cluster,
            data.len() as u64,
            data.len() as u64,
            no_fat_chain,
            &self.upcase,
        );
        self.insert_entry_set(
            grandparent_stream,
            parent_stream,
            parent_entry.as_ref(),
            &encoded,
            io,
        )?;
        Ok(())
    }

    fn create_dir(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        self.ensure_writable(io)?;
        let (parent_comps, name) = split_parent_and_name(path)?;
        validate_entry_name(name)?;
        let (grandparent_stream, parent_stream, parent_entry) =
            self.resolve_components_with_parent(&parent_comps, io)?;
        if let Some(ref pe) = parent_entry {
            if pe.meta.kind != FsNodeKind::Directory {
                return Err(FsError::NotADirectory);
            }
        }
        let needle_u16: Vec<u16> = name.encode_utf16().collect();
        let needle_hash = self.upcase.name_hash(&needle_u16);
        let exists = self.scan_dir_entries(parent_stream, io)?.iter().any(|e| {
            e.name_hash == needle_hash && self.upcase.eq_ignore_case(&e.name_utf16, &needle_u16)
        });
        if exists {
            return Err(FsError::AlreadyExists);
        }

        let dir_cl = self.bitmap.alloc_one(&self.boot, 2, &mut self.cache, io)?;
        self.clear_cluster(dir_cl, io)?;
        let cl_sz = self.boot.cluster_size_bytes() as u64;
        let encoded = build_entry_set(
            name,
            ATTR_DIRECTORY,
            dir_cl,
            cl_sz,
            cl_sz,
            true,
            &self.upcase,
        );
        self.insert_entry_set(
            grandparent_stream,
            parent_stream,
            parent_entry.as_ref(),
            &encoded,
            io,
        )?;
        Ok(())
    }

    fn remove_file(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        self.ensure_writable(io)?;
        let (parent_comps, name) = split_parent_and_name(path)?;
        let (parent_stream, _) = self.resolve_components(&parent_comps, io)?;
        let needle_u16: Vec<u16> = name.encode_utf16().collect();
        let needle_hash = self.upcase.name_hash(&needle_u16);
        let target = self
            .scan_dir_entries(parent_stream, io)?
            .into_iter()
            .find(|e| {
                e.name_hash == needle_hash && self.upcase.eq_ignore_case(&e.name_utf16, &needle_u16)
            })
            .ok_or(FsError::NotFound)?;
        if target.meta.kind == FsNodeKind::Directory {
            return Err(FsError::IsADirectory);
        }
        let cl_sz = self.boot.cluster_size_bytes() as u64;
        let old_clusters = target.data_length.div_ceil(cl_sz) as u32;
        self.mark_entry_set_deleted(
            parent_stream,
            target.set_slot_start,
            target.set_slot_count,
            io,
        )?;
        self.free_data_clusters(target.first_cluster, old_clusters, target.no_fat_chain, io)
    }

    fn remove_dir(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        self.ensure_writable(io)?;
        let (parent_comps, name) = split_parent_and_name(path)?;
        let (parent_stream, _) = self.resolve_components(&parent_comps, io)?;
        let needle_u16: Vec<u16> = name.encode_utf16().collect();
        let needle_hash = self.upcase.name_hash(&needle_u16);
        let target = self
            .scan_dir_entries(parent_stream, io)?
            .into_iter()
            .find(|e| {
                e.name_hash == needle_hash && self.upcase.eq_ignore_case(&e.name_utf16, &needle_u16)
            })
            .ok_or(FsError::NotFound)?;
        if target.meta.kind != FsNodeKind::Directory {
            return Err(FsError::NotADirectory);
        }
        let sub_stream = DirStream {
            first_cluster: target.first_cluster,
            data_length: target.data_length,
            no_fat_chain: target.no_fat_chain,
        };
        if !self.scan_dir_entries(sub_stream, io)?.is_empty() {
            return Err(FsError::DirectoryNotEmpty);
        }
        let cl_sz = self.boot.cluster_size_bytes() as u64;
        let old_clusters = target.data_length.div_ceil(cl_sz) as u32;
        self.mark_entry_set_deleted(
            parent_stream,
            target.set_slot_start,
            target.set_slot_count,
            io,
        )?;
        self.free_data_clusters(target.first_cluster, old_clusters, target.no_fat_chain, io)
    }

    fn sync(&mut self, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        self.cache.flush_dirty(io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::MemPartition;

    /// Baut ein minimales, prüfsummen-valides exFAT-Abbild (`512 B` oder `4096 B` `4Kn`).
    fn build_test_exfat(bps: usize) -> Vec<u8> {
        let bps_shift = if bps == 4096 { 12u8 } else { 9u8 };
        let spc_shift = 0u8;
        let spc = 1usize;
        let fat_off = 24usize;
        let fat_len = 2usize;
        let heap_off = fat_off + fat_len;
        let cluster_count = 32usize;
        let total_secs = heap_off + cluster_count * spc;
        let mut img = vec![0u8; total_secs * bps];

        // Boot region 0..12 + Backup 12..24
        img[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
        img[3..11].copy_from_slice(b"EXFAT   ");
        img[72..80].copy_from_slice(&(total_secs as u64).to_le_bytes());
        img[80..84].copy_from_slice(&(fat_off as u32).to_le_bytes());
        img[84..88].copy_from_slice(&(fat_len as u32).to_le_bytes());
        img[88..92].copy_from_slice(&(heap_off as u32).to_le_bytes());
        img[92..96].copy_from_slice(&(cluster_count as u32).to_le_bytes());
        img[96..100].copy_from_slice(&4u32.to_le_bytes()); // root_cluster = 4
        img[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        img[108] = bps_shift;
        img[109] = spc_shift;
        img[110] = 1; // NumberOfFats
        img[510] = 0x55;
        img[511] = 0xAA;

        let csum = ExFatBootSector::compute_boot_checksum(&img[..11 * bps], bps);
        for off in (11 * bps..12 * bps).step_by(4) {
            img[off..off + 4].copy_from_slice(&csum.to_le_bytes());
        }
        let main_copy = img[..12 * bps].to_vec();
        img[12 * bps..24 * bps].copy_from_slice(&main_copy);

        // FAT: 0=F8, 1=FF, 2=bitmap, 3=upcase, 4=root, 5->7=fragmented file
        let set_fat = |b: &mut [u8], cl: usize, val: u32| {
            let off = fat_off * bps + cl * 4;
            b[off..off + 4].copy_from_slice(&val.to_le_bytes());
        };
        set_fat(&mut img, 0, 0xFFFF_FFF8);
        set_fat(&mut img, 1, 0xFFFF_FFFF);
        set_fat(&mut img, 2, EXFAT_FAT_EOC);
        set_fat(&mut img, 3, EXFAT_FAT_EOC);
        set_fat(&mut img, 4, EXFAT_FAT_EOC);
        set_fat(&mut img, 5, 7); // fragmented!
        set_fat(&mut img, 7, EXFAT_FAT_EOC);

        // Cluster 2: Allocation bitmap (bits 0..=5 -> clusters 2..=7 used: 0b0011_1111 = 0x3F)
        let cl_off = |cl: usize| (heap_off + (cl - 2) * spc) * bps;
        img[cl_off(2)] = 0x3F; // 2,3,4,5,6,7 allocated

        // Cluster 3: minimal Up-Case table covering ASCII a..z -> A..Z
        let mut up_raw = Vec::new();
        for cp in 0u16..128 {
            let up = if (b'a' as u16..=b'z' as u16).contains(&cp) {
                cp - 32
            } else {
                cp
            };
            up_raw.extend_from_slice(&up.to_le_bytes());
        }
        let up_csum = UpCaseTable::table_checksum(&up_raw);
        img[cl_off(3)..cl_off(3) + up_raw.len()].copy_from_slice(&up_raw);
        let up_tbl = UpCaseTable::parse(&up_raw, Some(up_csum)).unwrap();

        // Cluster 4: Root entries (0x81 bitmap, 0x82 upcase, 0x83 label, frag file, contig file)
        let r = cl_off(4);
        img[r] = ENTRY_BITMAP;
        img[r + 20..r + 24].copy_from_slice(&2u32.to_le_bytes());
        img[r + 24..r + 32].copy_from_slice(&((cluster_count.div_ceil(8)) as u64).to_le_bytes());

        img[r + 32] = ENTRY_UPCASE;
        img[r + 36..r + 40].copy_from_slice(&up_csum.to_le_bytes());
        img[r + 52..r + 56].copy_from_slice(&3u32.to_le_bytes());
        img[r + 56..r + 64].copy_from_slice(&(up_raw.len() as u64).to_le_bytes());

        let lbl = "FERRUM-DATA";
        img[r + 64] = ENTRY_LABEL;
        img[r + 65] = lbl.len() as u8;
        for (k, cu) in lbl.encode_utf16().enumerate() {
            img[r + 66 + k * 2..r + 68 + k * 2].copy_from_slice(&cu.to_le_bytes());
        }

        // Fragmented file spanning cluster 5 & 7 (NoFatChain = false)
        let mut frag_data = vec![b'A'; bps];
        frag_data.extend(vec![b'B'; 12]);
        img[cl_off(5)..cl_off(5) + bps].copy_from_slice(&frag_data[..bps]);
        img[cl_off(7)..cl_off(7) + 12].copy_from_slice(&frag_data[bps..]);
        let frag_set = build_entry_set(
            "frag.bin",
            ATTR_ARCHIVE,
            5,
            frag_data.len() as u64,
            frag_data.len() as u64,
            false,
            &up_tbl,
        );
        img[r + 96..r + 96 + frag_set.len()].copy_from_slice(&frag_set);

        // Contiguous file at cluster 6 (NoFatChain = true)
        let c_data = "exFAT Umlaute äöü€!".as_bytes();
        img[cl_off(6)..cl_off(6) + c_data.len()].copy_from_slice(c_data);
        let c_set = build_entry_set(
            "gruß-äöü€.txt",
            ATTR_ARCHIVE,
            6,
            c_data.len() as u64,
            c_data.len() as u64,
            true,
            &up_tbl,
        );
        let c_pos = r + 96 + frag_set.len();
        img[c_pos..c_pos + c_set.len()].copy_from_slice(&c_set);

        img
    }

    #[test]
    fn exfat_boot_checksum_and_backup_fallback() {
        let mut raw = build_test_exfat(512);
        // Flip 1 byte in primary boot sector -> forces fallback to backup region 12..24
        raw[100] ^= 0x01;
        let mut mem = MemPartition::new(raw, 512, true);
        let vol = ExFatVolume::mount(&mut mem, true).unwrap();
        assert!(vol.boot.used_backup);
        assert_eq!(vol.label, "FERRUM-DATA");
    }

    #[test]
    fn exfat_entry_set_checksum_and_upcase_name_hash_vectors() {
        let up = UpCaseTable::ascii_latin1_fallback();
        let long_name = "sehr_langer_testname_mit_umlauten_ÄÖÜäöüß€_und_mehr_als_45_zeichen.txt";
        let set = build_entry_set(long_name, ATTR_ARCHIVE, 10, 42, 42, true, &up);
        let slots = set.len() / 32;
        assert!(slots >= 7);
        let parsed = parse_entry_set(&set, 0, slots).unwrap();
        assert_eq!(parsed.meta.name, long_name);
        assert_eq!(parsed.meta.size, 42);
        assert!(parsed.no_fat_chain);
        assert_eq!(parsed.name_hash, up.name_hash(&parsed.name_utf16));
    }

    #[test]
    fn exfat_reads_both_nofatchain_and_fragmented_fat_chain_on_512b_and_4kn() {
        for bps in [512usize, 4096usize] {
            let mut mem = MemPartition::new(build_test_exfat(bps), bps as u32, true);
            let mut vol = ExFatVolume::mount(&mut mem, true).unwrap();
            let mut out = vec![0u8; bps + 32];
            let n1 = vol
                .read_file_range("/frag.bin", 0, &mut out, &mut mem)
                .unwrap();
            assert_eq!(n1, bps + 12);
            assert!(out[..bps].iter().all(|&b| b == b'A'));
            assert!(out[bps..bps + 12].iter().all(|&b| b == b'B'));

            let mut ubuf = [0u8; 64];
            let n2 = vol
                .read_file_range("/gruß-äöü€.txt", 0, &mut ubuf, &mut mem)
                .unwrap();
            assert_eq!(
                core::str::from_utf8(&ubuf[..n2]).unwrap(),
                "exFAT Umlaute äöü€!"
            );
        }
    }

    #[test]
    fn exfat_write_mkdir_fragmented_fallback_and_delete_roundtrip() {
        let mut mem = MemPartition::new(build_test_exfat(512), 512, false);
        let mut vol = ExFatVolume::mount(&mut mem, false).unwrap();
        let before_free = vol.stats(&mut mem).unwrap().free_clusters.unwrap();

        vol.create_dir("/unterordner", &mut mem).unwrap();
        let payload = vec![0x5Au8; 1200]; // 3 clusters -> contiguous NoFatChain
        vol.write_file("/unterordner/test-äöü.dat", &payload, &mut mem)
            .unwrap();
        vol.sync(&mut mem).unwrap();
        assert!(mem.flushes >= 1);

        // Re-mount clean from persisted bytes
        let mut vol2 = ExFatVolume::mount(&mut mem, false).unwrap();
        let mut back = vec![0u8; 1500];
        let n = vol2
            .read_file_range("/unterordner/test-äöü.dat", 0, &mut back, &mut mem)
            .unwrap();
        assert_eq!(n, 1200);
        assert!(back[..1200].iter().all(|&b| b == 0x5A));

        // Artificial fragmentation: occupy alternating free clusters -> forces NoFatChain=0 fallback!
        for cl in (8u32..34).step_by(2) {
            vol2.bitmap
                .set_cluster(&vol2.boot, cl, true, &mut vol2.cache, &mut mem)
                .unwrap();
        }
        let frag_payload = vec![0xC3u8; 1100]; // needs 3 non-contiguous clusters
        vol2.write_file("/frag_new.bin", &frag_payload, &mut mem)
            .unwrap();
        vol2.sync(&mut mem).unwrap();

        let mut back2 = vec![0u8; 1200];
        let n2 = vol2
            .read_file_range("/frag_new.bin", 0, &mut back2, &mut mem)
            .unwrap();
        assert_eq!(n2, 1100);
        assert!(back2[..1100].iter().all(|&b| b == 0xC3));

        // Delete & verify cleanup
        vol2.remove_file("/frag_new.bin", &mut mem).unwrap();
        for cl in (8u32..34).step_by(2) {
            vol2.bitmap
                .set_cluster(&vol2.boot, cl, false, &mut vol2.cache, &mut mem)
                .unwrap();
        }
        assert_eq!(
            vol2.remove_dir("/unterordner", &mut mem),
            Err(FsError::DirectoryNotEmpty)
        );
        vol2.remove_file("/unterordner/test-äöü.dat", &mut mem)
            .unwrap();
        vol2.remove_dir("/unterordner", &mut mem).unwrap();
        vol2.sync(&mut mem).unwrap();

        let after_free = vol2.stats(&mut mem).unwrap().free_clusters.unwrap();
        assert_eq!(after_free, before_free);
    }

    #[test]
    fn exfat_subdir_growth_updates_parent_entry_and_fat_chain() {
        let mut mem = MemPartition::new(build_test_exfat(512), 512, false);
        let mut vol = ExFatVolume::mount(&mut mem, false).unwrap();
        vol.create_dir("/multi", &mut mem).unwrap();
        // 512-B-Cluster = 16 Slots; je 3-Slot-Eintrag passen 5 Dateien in Cluster 1,
        // die 6. erzwingt einen 2. Cluster + Update von DataLength & NoFatChain=0!
        for i in 0..7u8 {
            let p = alloc::format!("/multi/f{}.txt", i);
            vol.write_file(&p, &[b'0' + i], &mut mem).unwrap();
        }
        vol.sync(&mut mem).unwrap();

        let mut vol2 = ExFatVolume::mount(&mut mem, true).unwrap();
        let mut entries = Vec::new();
        vol2.read_dir("/multi", &mut mem, &mut entries).unwrap();
        assert_eq!(entries.len(), 7);
        let mut buf = [0u8; 4];
        let n = vol2
            .read_file_range("/multi/f6.txt", 0, &mut buf, &mut mem)
            .unwrap();
        assert_eq!(&buf[..n], b"6");
    }

    #[test]
    fn exfat_interoperates_with_real_mkfs_exfat_and_fsck() {
        let has_tools = std::process::Command::new("mkfs.exfat")
            .arg("-V")
            .output()
            .is_ok()
            && std::process::Command::new("fsck.exfat")
                .arg("-V")
                .output()
                .is_ok();
        if !has_tools {
            return;
        }
        let img_path = std::env::temp_dir().join("ferrum-exfat-interop-test.img");
        let _ = std::fs::remove_file(&img_path);
        std::fs::write(&img_path, vec![0u8; 16 * 1024 * 1024]).unwrap();
        let st = std::process::Command::new("mkfs.exfat")
            .args(["-L", "FERRUM-DATA", img_path.to_str().unwrap()])
            .status()
            .unwrap();
        assert!(st.success());

        let raw = std::fs::read(&img_path).unwrap();
        let mut mem = MemPartition::new(raw, 512, false);
        let mut vol = ExFatVolume::mount(&mut mem, false).unwrap();
        assert_eq!(vol.label, "FERRUM-DATA");
        vol.create_dir("/assets", &mut mem).unwrap();
        vol.write_file("/README.TXT", "Hallo exFAT äöü€!\n".as_bytes(), &mut mem)
            .unwrap();
        vol.write_file("/assets/data.bin", &vec![0x7Eu8; 9000], &mut mem)
            .unwrap();
        // Erzwingt Cluster-Wachstum im Unterverzeichnis (4096 B = 128 Slots => >43 Dateien).
        for i in 0..45u16 {
            let p = alloc::format!("/assets/f{:02}.txt", i);
            vol.write_file(&p, b"ok", &mut mem).unwrap();
        }
        vol.sync(&mut mem).unwrap();

        std::fs::write(&img_path, &mem.data).unwrap();
        let fsck = std::process::Command::new("fsck.exfat")
            .args(["-n", img_path.to_str().unwrap()])
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&img_path);
        assert!(
            fsck.status.success(),
            "fsck.exfat failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&fsck.stdout),
            String::from_utf8_lossy(&fsck.stderr)
        );
    }
}
