//! Cleanroom-`#![no_std]`-FAT32-ESP-Formatter und -Writer (`[UX-14]` `#62`).
//!
//! Unterstützt `512 B`-Sektoren (Standard-ESP `64 MiB+`), 8.3- und VFAT-LFN-Verzeichniseinträge
//! (für `FerrumOS`, `BOOTX64.EFI.bak`, `kernel.a1278`, `jetbrains-mono.fgf`), sicheres
//! `.bak`-Backup ohne Überschreiben einer bestehenden `.bak` sowie `FAT1`+`FAT2`-Spiegelung.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use ferrum_hal_fs::part::PartitionIo;
use ferrum_hal_fs::types::FsError;

const ATTR_VOLUME_ID: u8 = 0x08;
const ATTR_DIRECTORY: u8 = 0x10;
const ATTR_ARCHIVE: u8 = 0x20;
const ATTR_LFN: u8 = 0x0F;
const FAT32_EOC: u32 = 0x0FFF_FFFF;

/// Ergebnis von [`Fat32EspWriter::backup_and_install_bootx64`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootBackupOutcome {
    /// Keine bestehende `BOOTX64.EFI` vorhanden — direkt installiert.
    InstalledFresh,
    /// Fremde `BOOTX64.EFI` sicher nach `BOOTX64.EFI.bak` gesichert und ersetzt.
    BackedUpAndReplaced,
    /// `BOOTX64.EFI.bak` existiert bereits — bestehendes Backup unverändert gelassen.
    KeptExistingBackup,
    /// `BOOTX64.EFI` war bereits identisch zu den neuen Bytes.
    AlreadyIdentical,
}

/// Geparster FAT32-BPB für den ESP-Writer.
#[derive(Debug, Clone, Copy)]
pub struct Fat32Bpb {
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    pub reserved_sectors: u32,
    pub num_fats: u32,
    pub fat_size_sectors: u32,
    pub root_cluster: u32,
    pub total_sectors: u32,
    pub data_start_sector: u32,
    pub total_clusters: u32,
}

impl Fat32Bpb {
    #[inline]
    pub const fn cluster_bytes(&self) -> usize {
        (self.bytes_per_sector * self.sectors_per_cluster) as usize
    }

    #[inline]
    pub const fn cluster_to_lba(&self, cluster: u32) -> u64 {
        self.data_start_sector as u64
            + (cluster.saturating_sub(2) as u64) * (self.sectors_per_cluster as u64)
    }
}

/// Formatiert eine leere Partition (`>= 33 MiB`, empfohlen `64 MiB`) als standardkonforme FAT32-ESP.
pub fn format_fat32_esp(
    io: &mut dyn PartitionIo,
    hidden_sectors: u32,
    label: &str,
    volume_serial: u32,
) -> Result<Fat32Bpb, FsError> {
    if io.read_only() {
        return Err(FsError::ReadOnlyMount);
    }
    let bps = io.logical_block_size();
    if bps != 512 {
        return Err(FsError::CorruptBpbOrHeader);
    }
    let total_sectors_u64 = io.total_blocks();
    if total_sectors_u64 < 66_000 || total_sectors_u64 > u32::MAX as u64 {
        return Err(FsError::DiskFull);
    }
    let total_sectors = total_sectors_u64 as u32;
    let spc: u32 = 1; // 512 B Cluster -> >= 65525 Cluster ab ~33 MiB (echtes FAT32 laut Microsoft-Spec!)
    let reserved: u32 = 32;
    let num_fats: u32 = 2;

    // FAT-Größe berechnen
    let tmp1 = total_sectors - reserved;
    let tmp2 = (256 * spc + num_fats) / 2;
    let fat_sz = tmp1.div_ceil(tmp2).max(1);
    let data_start = reserved + num_fats * fat_sz;
    if total_sectors <= data_start {
        return Err(FsError::DiskFull);
    }
    let total_clusters = (total_sectors - data_start) / spc;
    if total_clusters < 65_525 {
        return Err(FsError::UnsupportedFatVariant);
    }

    // 1. Boot-Sektor (LBA 0) + Backup (LBA 6)
    let mut bpb = [0u8; 512];
    bpb[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    bpb[3..11].copy_from_slice(b"FERRUMOS");
    bpb[11..13].copy_from_slice(&(bps as u16).to_le_bytes());
    bpb[13] = spc as u8;
    bpb[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
    bpb[16] = num_fats as u8;
    bpb[21] = 0xF8; // Media
    bpb[24..26].copy_from_slice(&63u16.to_le_bytes());
    bpb[26..28].copy_from_slice(&255u16.to_le_bytes());
    bpb[28..32].copy_from_slice(&hidden_sectors.to_le_bytes());
    bpb[32..36].copy_from_slice(&total_sectors.to_le_bytes());
    bpb[36..40].copy_from_slice(&fat_sz.to_le_bytes());
    bpb[44..48].copy_from_slice(&2u32.to_le_bytes()); // RootCluster = 2
    bpb[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo = 1
    bpb[50..52].copy_from_slice(&6u16.to_le_bytes()); // BackupBoot = 6
    bpb[64] = 0x80;
    bpb[66] = 0x29;
    bpb[67..71].copy_from_slice(&volume_serial.to_le_bytes());
    let mut lbl = [b' '; 11];
    for (i, ch) in label.bytes().take(11).enumerate() {
        lbl[i] = ch.to_ascii_uppercase();
    }
    bpb[71..82].copy_from_slice(&lbl);
    bpb[82..90].copy_from_slice(b"FAT32   ");
    bpb[510] = 0x55;
    bpb[511] = 0xAA;

    // 2. FSInfo (LBA 1 + Backup LBA 7): 0xFFFFFFFF = dynamisch/unbekannt (Microsoft FAT32 Spec)
    let mut fsinfo = [0u8; 512];
    fsinfo[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    fsinfo[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    fsinfo[488..492].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    fsinfo[492..496].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    fsinfo[510] = 0x55;
    fsinfo[511] = 0xAA;

    let zero = [0u8; 512];
    for s in 0..reserved {
        io.write_blocks(s as u64, &zero)?;
    }
    io.write_blocks(0, &bpb)?;
    io.write_blocks(1, &fsinfo)?;
    io.write_blocks(6, &bpb)?;
    io.write_blocks(7, &fsinfo)?;

    // 3. Beide FATs in 32-KiB-Chunks nullen und Einträge 0, 1, 2 (Root) setzen
    let mut fat0 = [0u8; 512];
    fat0[0..4].copy_from_slice(&0x0FFF_FFF8u32.to_le_bytes());
    fat0[4..8].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    fat0[8..12].copy_from_slice(&FAT32_EOC.to_le_bytes());
    let zero_chunk = vec![0u8; 32 * 1024];
    let chunk_secs = (zero_chunk.len() / 512) as u32;
    for f in 0..num_fats {
        let base = (reserved + f * fat_sz) as u64;
        io.write_blocks(base, &fat0)?;
        let mut s = 1u32;
        while s < fat_sz {
            let take = (fat_sz - s).min(chunk_secs);
            io.write_blocks(base + s as u64, &zero_chunk[..(take as usize) * 512])?;
            s += take;
        }
    }

    // 4. Root-Cluster (Cluster 2) mit Volume-Label initialisieren
    let mut root_sec = [0u8; 512];
    root_sec[0..11].copy_from_slice(&lbl);
    root_sec[11] = ATTR_VOLUME_ID;
    io.write_blocks(data_start as u64, &root_sec)?;
    io.flush()?;

    Ok(Fat32Bpb {
        bytes_per_sector: bps,
        sectors_per_cluster: spc,
        reserved_sectors: reserved,
        num_fats,
        fat_size_sectors: fat_sz,
        root_cluster: 2,
        total_sectors,
        data_start_sector: data_start,
        total_clusters,
    })
}

/// Minimaler FAT32-ESP-Writer (exklusiv für `install.elf`) mit In-RAM-FAT-Cache und Multi-Sektor-Bursts.
pub struct Fat32EspWriter<'a> {
    io: &'a mut dyn PartitionIo,
    bpb: Fat32Bpb,
    next_alloc_hint: u32,
    fat_cache: Vec<u8>,
    fat_dirty: bool,
    dirty_fat_min: Option<u32>,
    dirty_fat_max: u32,
}

impl<'a> Fat32EspWriter<'a> {
    pub fn open(io: &'a mut dyn PartitionIo) -> Result<Self, FsError> {
        if io.read_only() {
            return Err(FsError::ReadOnlyMount);
        }
        let bps = io.logical_block_size();
        if bps != 512 {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let mut s0 = [0u8; 512];
        io.read_blocks(0, &mut s0)?;
        if s0[510] != 0x55 || s0[511] != 0xAA {
            return Err(FsError::NotRecognized);
        }
        let bpb_bps = u16::from_le_bytes([s0[11], s0[12]]) as u32;
        let spc = s0[13] as u32;
        let reserved = u16::from_le_bytes([s0[14], s0[15]]) as u32;
        let num_fats = s0[16] as u32;
        let root_entries = u16::from_le_bytes([s0[17], s0[18]]);
        let fat_sz = u32::from_le_bytes([s0[36], s0[37], s0[38], s0[39]]);
        let root_cluster = u32::from_le_bytes([s0[44], s0[45], s0[46], s0[47]]);
        let total16 = u16::from_le_bytes([s0[19], s0[20]]) as u32;
        let total32 = u32::from_le_bytes([s0[32], s0[33], s0[34], s0[35]]);
        let total_sectors = if total16 != 0 { total16 } else { total32 };
        if bpb_bps != 512 || spc == 0 || root_entries != 0 || fat_sz == 0 || root_cluster < 2 {
            return Err(FsError::UnsupportedFatVariant);
        }
        let data_start = reserved + num_fats * fat_sz;
        if total_sectors <= data_start {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let total_clusters = (total_sectors - data_start) / spc;
        let fat_bytes = (fat_sz as usize) * 512;
        let mut fat_cache = vec![0u8; fat_bytes];
        let chunk_secs = 64u32;
        let mut s = 0u32;
        while s < fat_sz {
            let take = (fat_sz - s).min(chunk_secs);
            let off = (s as usize) * 512;
            let len = (take as usize) * 512;
            io.read_blocks(reserved as u64 + s as u64, &mut fat_cache[off..off + len])?;
            s += take;
        }
        Ok(Self {
            io,
            bpb: Fat32Bpb {
                bytes_per_sector: bpb_bps,
                sectors_per_cluster: spc,
                reserved_sectors: reserved,
                num_fats,
                fat_size_sectors: fat_sz,
                root_cluster,
                total_sectors,
                data_start_sector: data_start,
                total_clusters,
            },
            next_alloc_hint: 3,
            fat_cache,
            fat_dirty: false,
            dirty_fat_min: None,
            dirty_fat_max: 0,
        })
    }

    pub fn bpb(&self) -> Fat32Bpb {
        self.bpb
    }

    fn read_fat_entry(&mut self, cluster: u32) -> Result<u32, FsError> {
        let off = cluster as usize * 4;
        if off + 4 > self.fat_cache.len() {
            return Err(FsError::OutOfBounds);
        }
        Ok(u32::from_le_bytes([
            self.fat_cache[off],
            self.fat_cache[off + 1],
            self.fat_cache[off + 2],
            self.fat_cache[off + 3],
        ]) & 0x0FFF_FFFF)
    }

    fn write_fat_entry(&mut self, cluster: u32, val: u32) -> Result<(), FsError> {
        let off = cluster as usize * 4;
        if off + 4 > self.fat_cache.len() {
            return Err(FsError::OutOfBounds);
        }
        let old = u32::from_le_bytes([
            self.fat_cache[off],
            self.fat_cache[off + 1],
            self.fat_cache[off + 2],
            self.fat_cache[off + 3],
        ]);
        let merged = (old & 0xF000_0000) | (val & 0x0FFF_FFFF);
        self.fat_cache[off..off + 4].copy_from_slice(&merged.to_le_bytes());
        let fat_sec = (off / 512) as u32;
        self.dirty_fat_min = Some(match self.dirty_fat_min {
            Some(prev) => prev.min(fat_sec),
            None => fat_sec,
        });
        if fat_sec > self.dirty_fat_max {
            self.dirty_fat_max = fat_sec;
        }
        self.fat_dirty = true;
        Ok(())
    }

    fn alloc_cluster_raw(&mut self) -> Result<u32, FsError> {
        let max_c = self.bpb.total_clusters + 2;
        let mut c = self.next_alloc_hint.max(2);
        for _ in 0..self.bpb.total_clusters {
            if c >= max_c {
                c = 2;
            }
            if self.read_fat_entry(c)? == 0 {
                self.write_fat_entry(c, FAT32_EOC)?;
                self.next_alloc_hint = c + 1;
                return Ok(c);
            }
            c += 1;
        }
        Err(FsError::DiskFull)
    }

    fn alloc_cluster(&mut self) -> Result<u32, FsError> {
        let c = self.alloc_cluster_raw()?;
        let zero = vec![0u8; self.bpb.cluster_bytes()];
        self.write_cluster(c, &zero)?;
        Ok(c)
    }

    fn free_chain(&mut self, mut cluster: u32) -> Result<(), FsError> {
        let mut steps = 0usize;
        while (2..0x0FFF_FFF8).contains(&cluster) && steps < 131_072 {
            let next = self.read_fat_entry(cluster)?;
            self.write_fat_entry(cluster, 0)?;
            cluster = next;
            steps += 1;
        }
        Ok(())
    }

    fn read_cluster(&mut self, cluster: u32) -> Result<Vec<u8>, FsError> {
        let mut buf = vec![0u8; self.bpb.cluster_bytes()];
        let lba = self.bpb.cluster_to_lba(cluster);
        self.io.read_blocks(lba, &mut buf)?;
        Ok(buf)
    }

    fn write_cluster(&mut self, cluster: u32, data: &[u8]) -> Result<(), FsError> {
        let lba = self.bpb.cluster_to_lba(cluster);
        self.io.write_blocks(lba, data)
    }

    fn cluster_chain(&mut self, start: u32) -> Result<Vec<u32>, FsError> {
        let mut out = Vec::new();
        let mut cur = start;
        while (2..0x0FFF_FFF8).contains(&cur) && out.len() < 131_072 {
            out.push(cur);
            cur = self.read_fat_entry(cur)?;
        }
        Ok(out)
    }

    #[allow(clippy::type_complexity)]
    fn find_in_dir(
        &mut self,
        dir_cluster: u32,
        target_name: &str,
    ) -> Result<Option<(u32, usize, u32, u32, u8)>, FsError> {
        let chain = self.cluster_chain(dir_cluster)?;
        let mut lfn_parts: Vec<(u8, [u16; 13])> = Vec::new();
        for &c in &chain {
            let buf = self.read_cluster(c)?;
            for slot in 0..(buf.len() / 32) {
                let e = &buf[slot * 32..slot * 32 + 32];
                if e[0] == 0x00 {
                    return Ok(None);
                }
                if e[0] == 0xE5 {
                    lfn_parts.clear();
                    continue;
                }
                if e[11] == ATTR_LFN {
                    let ord = e[0] & 0x1F;
                    let mut chars = [0u16; 13];
                    let offs = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
                    for (k, &o) in offs.iter().enumerate() {
                        chars[k] = u16::from_le_bytes([e[o], e[o + 1]]);
                    }
                    lfn_parts.push((ord, chars));
                    continue;
                }
                if (e[11] & ATTR_VOLUME_ID) != 0 {
                    lfn_parts.clear();
                    continue;
                }
                let name = if !lfn_parts.is_empty() {
                    lfn_parts.sort_unstable_by_key(|&(ord, _)| ord);
                    let mut s = String::new();
                    for (_, chs) in lfn_parts.drain(..) {
                        for cu in chs {
                            if cu == 0 || cu == 0xFFFF {
                                break;
                            }
                            if let Some(ch) = char::from_u32(cu as u32) {
                                s.push(ch);
                            }
                        }
                    }
                    s
                } else {
                    decode_short_name(&e[0..11])
                };
                if name.eq_ignore_ascii_case(target_name) {
                    let hi = u16::from_le_bytes([e[20], e[21]]) as u32;
                    let lo = u16::from_le_bytes([e[26], e[27]]) as u32;
                    let fc = (hi << 16) | lo;
                    let sz = u32::from_le_bytes([e[28], e[29], e[30], e[31]]);
                    return Ok(Some((c, slot, fc, sz, e[11])));
                }
            }
        }
        Ok(None)
    }

    fn collect_dir_short_names(&mut self, dir_cluster: u32) -> Result<Vec<[u8; 11]>, FsError> {
        let mut names = Vec::new();
        let chain = self.cluster_chain(dir_cluster)?;
        for cl in chain {
            let cbuf = self.read_cluster(cl)?;
            for i in 0..(cbuf.len() / 32) {
                let e = &cbuf[i * 32..(i + 1) * 32];
                if e[0] == 0x00 {
                    return Ok(names);
                }
                if e[0] == 0xE5 || e[11] == ATTR_LFN || (e[11] & ATTR_VOLUME_ID) != 0 {
                    continue;
                }
                let mut raw = [0u8; 11];
                raw.copy_from_slice(&e[0..11]);
                names.push(raw);
            }
        }
        Ok(names)
    }

    fn append_dir_entry(
        &mut self,
        dir_cluster: u32,
        name: &str,
        attr: u8,
        first_cluster: u32,
        size: u32,
    ) -> Result<(), FsError> {
        let existing = self.collect_dir_short_names(dir_cluster)?;
        let short = make_unique_short_name(name, &existing);
        let need_lfn = !is_exact_83_upper(name);
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let lfn_count = if need_lfn {
            utf16.len().div_ceil(13)
        } else {
            0
        };
        let total_slots = lfn_count + 1;
        let csum = short_name_checksum(&short);

        let mut records: Vec<[u8; 32]> = Vec::with_capacity(total_slots);
        if need_lfn {
            for seq in (1..=lfn_count).rev() {
                let mut rec = [0u8; 32];
                rec[0] = (seq as u8) | if seq == lfn_count { 0x40 } else { 0 };
                rec[11] = ATTR_LFN;
                rec[13] = csum;
                let base = (seq - 1) * 13;
                let offs = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
                for (k, &o) in offs.iter().enumerate() {
                    let idx = base + k;
                    let val: u16 = if idx < utf16.len() {
                        utf16[idx]
                    } else if idx == utf16.len() {
                        0x0000
                    } else {
                        0xFFFF
                    };
                    rec[o..o + 2].copy_from_slice(&val.to_le_bytes());
                }
                records.push(rec);
            }
        }
        let mut sfn = [0u8; 32];
        sfn[0..11].copy_from_slice(&short);
        sfn[11] = attr;
        sfn[20..22].copy_from_slice(&((first_cluster >> 16) as u16).to_le_bytes());
        sfn[26..28].copy_from_slice(&((first_cluster & 0xFFFF) as u16).to_le_bytes());
        sfn[28..32].copy_from_slice(&size.to_le_bytes());
        records.push(sfn);

        // Freie aufeinanderfolgende Slots im Verzeichnis suchen (oder Cluster anhängen)
        let mut chain = self.cluster_chain(dir_cluster)?;
        let slots_per_c = self.bpb.cluster_bytes() / 32;
        let mut all_bufs: Vec<Vec<u8>> = Vec::with_capacity(chain.len());
        for &c in &chain {
            all_bufs.push(self.read_cluster(c)?);
        }
        let total_avail = all_bufs.len() * slots_per_c;
        let mut run_start = None;
        let mut run_len = 0usize;
        for gslot in 0..total_avail {
            let b = &all_bufs[gslot / slots_per_c];
            let first = b[(gslot % slots_per_c) * 32];
            if first == 0x00 || first == 0xE5 {
                if run_start.is_none() {
                    run_start = Some(gslot);
                }
                run_len += 1;
                if run_len >= total_slots {
                    break;
                }
            } else {
                run_start = None;
                run_len = 0;
            }
        }
        if run_len < total_slots {
            let new_c = self.alloc_cluster()?;
            let last_c = *chain.last().ok_or(FsError::CorruptChain)?;
            self.write_fat_entry(last_c, new_c)?;
            chain.push(new_c);
            all_bufs.push(vec![0u8; self.bpb.cluster_bytes()]);
            run_start = Some((chain.len() - 1) * slots_per_c);
        }
        let start_g = run_start.unwrap();
        let mut touched_clusters = Vec::new();
        // FAT32-Invariante: Vor einem neuen Eintrag darf niemals ein `0x00` (End-of-Directory)
        // liegen — sonst bricht jeder FAT32-Reader (Apple EFI, Linux, Fat32Volume) vor dem
        // neuen Cluster/Eintrag ab! Alle übersprungenen `0x00`-Slots als `0xE5` (frei) markieren.
        for gs in 0..start_g {
            let ci = gs / slots_per_c;
            let si = gs % slots_per_c;
            if all_bufs[ci][si * 32] == 0x00 {
                all_bufs[ci][si * 32] = 0xE5;
                if !touched_clusters.contains(&ci) {
                    touched_clusters.push(ci);
                }
            }
        }
        for (k, rec) in records.iter().enumerate() {
            let gs = start_g + k;
            let ci = gs / slots_per_c;
            let si = gs % slots_per_c;
            all_bufs[ci][si * 32..si * 32 + 32].copy_from_slice(rec);
            if !touched_clusters.contains(&ci) {
                touched_clusters.push(ci);
            }
        }
        for ci in touched_clusters {
            self.write_cluster(chain[ci], &all_bufs[ci])?;
        }
        Ok(())
    }

    /// Legt alle fehlenden Verzeichnisse entlang `path` an (z. B. `"/EFI/FerrumOS/DRV"`).
    pub fn mkdir_p(&mut self, path: &str) -> Result<u32, FsError> {
        let mut cur = self.bpb.root_cluster;
        for comp in path.split('/').filter(|s| !s.is_empty()) {
            if let Some((_, _, fc, _, attr)) = self.find_in_dir(cur, comp)? {
                if (attr & ATTR_DIRECTORY) == 0 {
                    return Err(FsError::NotADirectory);
                }
                cur = fc;
            } else {
                let new_c = self.alloc_cluster()?;
                let mut dir_buf = vec![0u8; self.bpb.cluster_bytes()];
                // `.` und `..` Einträge
                dir_buf[0..11].copy_from_slice(b".          ");
                dir_buf[11] = ATTR_DIRECTORY;
                dir_buf[20..22].copy_from_slice(&((new_c >> 16) as u16).to_le_bytes());
                dir_buf[26..28].copy_from_slice(&((new_c & 0xFFFF) as u16).to_le_bytes());
                dir_buf[32..43].copy_from_slice(b"..         ");
                dir_buf[43] = ATTR_DIRECTORY;
                let parent_ref = if cur == self.bpb.root_cluster { 0 } else { cur };
                dir_buf[52..54].copy_from_slice(&((parent_ref >> 16) as u16).to_le_bytes());
                dir_buf[58..60].copy_from_slice(&((parent_ref & 0xFFFF) as u16).to_le_bytes());
                self.write_cluster(new_c, &dir_buf)?;
                self.append_dir_entry(cur, comp, ATTR_DIRECTORY, new_c, 0)?;
                cur = new_c;
            }
        }
        Ok(cur)
    }

    /// Liest eine Datei vollständig von der ESP.
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>, FsError> {
        let (parent, leaf) = split_parent_leaf(path).ok_or(FsError::InvalidFileName)?;
        let mut cur = self.bpb.root_cluster;
        for comp in parent.split('/').filter(|s| !s.is_empty()) {
            let Some((_, _, fc, _, attr)) = self.find_in_dir(cur, comp)? else {
                return Err(FsError::NotFound);
            };
            if (attr & ATTR_DIRECTORY) == 0 {
                return Err(FsError::NotADirectory);
            }
            cur = fc;
        }
        let Some((_, _, fc, sz, attr)) = self.find_in_dir(cur, leaf)? else {
            return Err(FsError::NotFound);
        };
        if (attr & ATTR_DIRECTORY) != 0 {
            return Err(FsError::IsADirectory);
        }
        let mut out = Vec::with_capacity(sz as usize);
        if fc >= 2 && sz > 0 {
            let chain = self.cluster_chain(fc)?;
            for c in chain {
                let b = self.read_cluster(c)?;
                let rem = (sz as usize).saturating_sub(out.len());
                if rem == 0 {
                    break;
                }
                out.extend_from_slice(&b[..rem.min(b.len())]);
            }
        }
        Ok(out)
    }

    /// Schreibt eine Datei (legt Elternverzeichnisse automatisch an, überschreibt falls vorhanden).
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        let (parent, leaf) = split_parent_leaf(path).ok_or(FsError::InvalidFileName)?;
        let dir_c = self.mkdir_p(parent)?;

        // Daten-Cluster-Kette im RAM-FAT allozieren und zusammenhängende Runs in 32-KiB-Bursts schreiben
        let cb = self.bpb.cluster_bytes();
        let mut first_c = 0u32;
        if !data.is_empty() {
            let need_c = data.len().div_ceil(cb);
            let mut chain = Vec::with_capacity(need_c);
            let mut prev = 0u32;
            for _ in 0..need_c {
                let c = self.alloc_cluster_raw()?;
                if first_c == 0 {
                    first_c = c;
                }
                if prev != 0 {
                    self.write_fat_entry(prev, c)?;
                }
                chain.push(c);
                prev = c;
            }
            let max_burst_clusters = ((32 * 1024) / cb).max(1);
            let mut i = 0usize;
            while i < chain.len() {
                let start_c = chain[i];
                let mut run = 1usize;
                while i + run < chain.len()
                    && run < max_burst_clusters
                    && chain[i + run] == start_c + run as u32
                {
                    run += 1;
                }
                let mut burst = vec![0u8; run * cb];
                let off = i * cb;
                let take = (data.len() - off).min(burst.len());
                burst[..take].copy_from_slice(&data[off..off + take]);
                self.io
                    .write_blocks(self.bpb.cluster_to_lba(start_c), &burst)?;
                i += run;
            }
        }

        if let Some((entry_c, slot, old_fc, _, attr)) = self.find_in_dir(dir_c, leaf)? {
            if (attr & ATTR_DIRECTORY) != 0 {
                if first_c != 0 {
                    let _ = self.free_chain(first_c);
                }
                return Err(FsError::IsADirectory);
            }
            let mut buf = self.read_cluster(entry_c)?;
            let e = &mut buf[slot * 32..slot * 32 + 32];
            e[20..22].copy_from_slice(&((first_c >> 16) as u16).to_le_bytes());
            e[26..28].copy_from_slice(&((first_c & 0xFFFF) as u16).to_le_bytes());
            e[28..32].copy_from_slice(&(data.len() as u32).to_le_bytes());
            self.write_cluster(entry_c, &buf)?;
            if old_fc >= 2 {
                self.free_chain(old_fc)?;
            }
        } else {
            self.append_dir_entry(dir_c, leaf, ATTR_ARCHIVE, first_c, data.len() as u32)?;
        }
        Ok(())
    }

    /// Sicheres, idempotentes Installieren von `/EFI/BOOT/BOOTX64.EFI`:
    /// Sichert ein vorhandenes fremdes Binary nach `/EFI/BOOT/BOOTX64.EFI.bak`,
    /// **ohne jemals eine bereits existierende `.bak` zu überschreiben!**
    pub fn backup_and_install_bootx64(
        &mut self,
        new_bootx64: &[u8],
    ) -> Result<BootBackupOutcome, FsError> {
        let _ = self.mkdir_p("/EFI/BOOT")?;
        let outcome = match self.read_file("/EFI/BOOT/BOOTX64.EFI") {
            Ok(existing) => {
                if existing == new_bootx64 {
                    return Ok(BootBackupOutcome::AlreadyIdentical);
                }
                if self.read_file("/EFI/BOOT/BOOTX64.EFI.bak").is_ok() {
                    BootBackupOutcome::KeptExistingBackup
                } else {
                    self.write_file("/EFI/BOOT/BOOTX64.EFI.bak", &existing)?;
                    BootBackupOutcome::BackedUpAndReplaced
                }
            }
            Err(FsError::NotFound) => BootBackupOutcome::InstalledFresh,
            Err(e) => return Err(e),
        };
        self.write_file("/EFI/BOOT/BOOTX64.EFI", new_bootx64)?;
        self.flush()?;
        Ok(outcome)
    }

    pub fn flush(&mut self) -> Result<(), FsError> {
        if self.fat_dirty {
            if let Some(min_s) = self.dirty_fat_min {
                let end_s = (self.dirty_fat_max + 1).min(self.bpb.fat_size_sectors);
                let chunk_secs = 64u32;
                let fat_sz = self.bpb.fat_size_sectors;
                for f in 0..self.bpb.num_fats {
                    let base = (self.bpb.reserved_sectors + f * fat_sz) as u64;
                    let mut s = min_s;
                    while s < end_s {
                        let take = (end_s - s).min(chunk_secs);
                        let off = (s as usize) * 512;
                        let len = (take as usize) * 512;
                        self.io
                            .write_blocks(base + s as u64, &self.fat_cache[off..off + len])?;
                        s += take;
                    }
                }
            }
            self.fat_dirty = false;
            self.dirty_fat_min = None;
            self.dirty_fat_max = 0;
        }
        self.io.flush()
    }
}

fn split_parent_leaf(path: &str) -> Option<(&str, &str)> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(idx) => Some((&trimmed[..idx], &trimmed[idx + 1..])),
        None => Some(("", trimmed)),
    }
}

fn is_exact_83_upper(name: &str) -> bool {
    let (base, ext) = match name.split_once('.') {
        Some((b, e)) if !e.contains('.') => (b, e),
        Some(_) => return false,
        None => (name, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 {
        return false;
    }
    base.bytes()
        .chain(ext.bytes())
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn make_unique_short_name(name: &str, existing: &[[u8; 11]]) -> [u8; 11] {
    if is_exact_83_upper(name) {
        return make_short_name_with_num(name, 1);
    }
    for num in 1u32..=99 {
        let cand = make_short_name_with_num(name, num);
        if !existing.contains(&cand) {
            return cand;
        }
    }
    make_short_name_with_num(name, 99)
}

fn make_short_name_with_num(name: &str, num: u32) -> [u8; 11] {
    let mut out = [b' '; 11];
    let (base, ext) = match name.rfind('.') {
        Some(idx) if idx > 0 => (&name[..idx], &name[idx + 1..]),
        _ => (name, ""),
    };
    let exact_83 = is_exact_83_upper(name);
    let max_base = if exact_83 {
        8
    } else if num < 10 {
        6
    } else {
        5
    };
    let mut bi = 0usize;
    for b in base.bytes() {
        if bi >= max_base {
            break;
        }
        let u = b.to_ascii_uppercase();
        if u.is_ascii_alphanumeric() || u == b'_' || u == b'-' {
            out[bi] = u;
            bi += 1;
        }
    }
    if !exact_83 {
        if bi == 0 {
            out[0] = b'F';
            bi = 1;
        }
        if num < 10 {
            let pos = bi.min(6);
            out[pos] = b'~';
            out[pos + 1] = b'0' + num as u8;
        } else {
            let pos = bi.min(5);
            out[pos] = b'~';
            out[pos + 1] = b'0' + ((num / 10) % 10) as u8;
            out[pos + 2] = b'0' + (num % 10) as u8;
        }
    }
    let mut ei = 0usize;
    for b in ext.bytes() {
        if ei >= 3 {
            break;
        }
        let u = b.to_ascii_uppercase();
        if u.is_ascii_alphanumeric() || u == b'_' || u == b'-' {
            out[8 + ei] = u;
            ei += 1;
        }
    }
    out
}

fn short_name_checksum(short: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short {
        sum = sum.rotate_right(1).wrapping_add(b);
    }
    sum
}

fn decode_short_name(raw: &[u8]) -> String {
    let base = core::str::from_utf8(&raw[0..8]).unwrap_or("").trim_end();
    let ext = core::str::from_utf8(&raw[8..11]).unwrap_or("").trim_end();
    let mut s = String::from(base);
    if !ext.is_empty() {
        s.push('.');
        s.push_str(ext);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemEsp {
        data: Vec<u8>,
    }

    impl MemEsp {
        fn new_mib(mib: usize) -> Self {
            Self {
                data: vec![0u8; mib * 1024 * 1024],
            }
        }
    }

    impl PartitionIo for MemEsp {
        fn logical_block_size(&self) -> u32 {
            512
        }
        fn total_blocks(&self) -> u64 {
            (self.data.len() / 512) as u64
        }
        fn read_only(&self) -> bool {
            false
        }
        fn read_blocks(&mut self, rel_lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
            let off = rel_lba as usize * 512;
            buf.copy_from_slice(&self.data[off..off + buf.len()]);
            Ok(())
        }
        fn write_blocks(&mut self, rel_lba: u64, buf: &[u8]) -> Result<(), FsError> {
            let off = rel_lba as usize * 512;
            self.data[off..off + buf.len()].copy_from_slice(buf);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), FsError> {
            Ok(())
        }
    }

    #[test]
    fn fat32_esp_format_write_idempotent_backup_and_fsck() {
        let mut esp = MemEsp::new_mib(36);
        format_fat32_esp(&mut esp, 2048, "FERRUMOS", 0xFE14_0014).unwrap();

        let foreign_efi = b"FOREIGN-MACOS-OR-GRUB-BOOTLOADER-BYTES";
        let ferrum_efi_v1 = b"FERRUMOS-BOOTX64-V1-PAYLOAD";
        let ferrum_efi_v2 = b"FERRUMOS-BOOTX64-V2-PAYLOAD-UPDATED";

        {
            let mut w = Fat32EspWriter::open(&mut esp).unwrap();
            w.write_file("/EFI/BOOT/BOOTX64.EFI", foreign_efi).unwrap();

            // 1. Install: sichert fremde BOOTX64.EFI nach .bak
            let o1 = w.backup_and_install_bootx64(ferrum_efi_v1).unwrap();
            assert_eq!(o1, BootBackupOutcome::BackedUpAndReplaced);
            assert_eq!(w.read_file("/EFI/BOOT/BOOTX64.EFI").unwrap(), ferrum_efi_v1);
            assert_eq!(
                w.read_file("/EFI/BOOT/BOOTX64.EFI.bak").unwrap(),
                foreign_efi
            );

            // 2. Install (Update): darf bestehende .bak NICHT überschreiben!
            let o2 = w.backup_and_install_bootx64(ferrum_efi_v2).unwrap();
            assert_eq!(o2, BootBackupOutcome::KeptExistingBackup);
            assert_eq!(w.read_file("/EFI/BOOT/BOOTX64.EFI").unwrap(), ferrum_efi_v2);
            assert_eq!(
                w.read_file("/EFI/BOOT/BOOTX64.EFI.bak").unwrap(),
                foreign_efi
            );

            // System-Dateien unter /EFI/FerrumOS/ sowie Apple-Bootpicker-Assets anlegen
            // (absichtlich > 16 Dir-Slots im 512-B-Cluster, um Cluster-Überlauf ohne `0x00`-EOD zu testen!)
            w.mkdir_p("/EFI/FerrumOS/DRV").unwrap();
            w.mkdir_p("/EFI/FerrumOS/FONTS").unwrap();
            for k in [
                "kernel.a1181",
                "kernel.a1278",
                "kernel.a1425",
                "kernel.a1502",
            ] {
                w.write_file(&alloc::format!("/EFI/FerrumOS/{}", k), b"KERNEL-BYTES-1278")
                    .unwrap();
            }
            for u in [
                "coreutils.elf",
                "cpuutils.elf",
                "fsutils.elf",
                "hudutils.elf",
                "hwutils.elf",
                "kbdutils.elf",
                "procutils.elf",
                "shellutils.elf",
            ] {
                w.write_file(&alloc::format!("/EFI/FerrumOS/{}", u), b"ELF-TEST-PAYLOAD")
                    .unwrap();
            }
            w.write_file("/EFI/FerrumOS/FONTS/boot.fgf", b"FGF1-BOOT")
                .unwrap();
            w.write_file("/.VolumeIcon.icns", b"icns-crab-icon-payload")
                .unwrap();
            w.write_file("/EFI/BOOT/.disk_label", b"label1x").unwrap();
            w.write_file("/EFI/BOOT/.disk_label_2x", b"label2x")
                .unwrap();
            w.write_file("/EFI/BOOT/.disk_label.contentDetails", b"FerrumOS 0.14")
                .unwrap();
            w.flush().unwrap();
        }

        // Gegenprüfung mit unserem eigenen read-only FAT32-Treiber inkl. Cluster-1/2-Einträgen!
        let mut ro_vol = ferrum_hal_fs::fat32::Fat32Volume::mount(&mut esp).unwrap();
        let st = ferrum_hal_fs::types::FileSystem::stat_path(
            &mut ro_vol,
            "/EFI/FerrumOS/kernel.a1278",
            &mut esp,
        )
        .unwrap();
        assert_eq!(st.size, 17);
        let st_tail = ferrum_hal_fs::types::FileSystem::stat_path(
            &mut ro_vol,
            "/EFI/FerrumOS/shellutils.elf",
            &mut esp,
        )
        .unwrap();
        assert_eq!(st_tail.size, 16);
        let mut entries = Vec::new();
        ferrum_hal_fs::types::FileSystem::read_dir(
            &mut ro_vol,
            "/EFI/FerrumOS",
            &mut esp,
            &mut entries,
        )
        .unwrap();
        assert_eq!(entries.len(), 14); // DRV + FONTS + 4 kernels + 8 utilities

        // Externe fsck.fat -n Prüfung (falls auf Host vorhanden)
        let path = "/tmp/ferrum-install-fat32-test.img";
        if std::fs::write(path, &esp.data).is_ok() {
            if let Ok(out) = std::process::Command::new("fsck.fat")
                .args(["-n", path])
                .output()
            {
                assert!(
                    out.status.success(),
                    "fsck.fat -n failed:\n{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            let _ = std::fs::remove_file(path);
        }
    }
}
