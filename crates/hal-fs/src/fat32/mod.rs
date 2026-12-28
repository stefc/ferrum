//! Schlanker, strikt **Read-Only** gehaltener FAT32-Treiber (`0 B` Schreibcode!).
//!
//! Genutzt für die UEFI-/Apple-EFI-Boot-ESP (`/boot/efi`). Sämtliche Schreibaufrufe
//! (`write_file`, `create_dir`, `remove_file`, `remove_dir`) liefern deterministisch
//! `Err(FsError::ReadOnlyFilesystem)`.

pub mod bpb;
pub mod dir;
pub mod lfn;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::cache::{SectorCache, DEFAULT_CACHE_LINES};
use crate::part::PartitionIo;
use crate::types::{
    split_components, FileSystem, FsDirEntry, FsError, FsKind, FsNodeKind, FsVolumeStats,
};
use bpb::{decode_label_11, parse_fs_info_free_count, Fat32Bpb};
use dir::{parse_short_entry, Fat32Entry, ATTR_DIRECTORY, ATTR_LFN, ATTR_VOLUME_ID};
use lfn::{decode_short_name, LfnAccumulator};

const MAX_DIR_ENTRIES: usize = 65_536;
const FAT32_MASK: u32 = 0x0FFF_FFFF;
const FAT32_BAD: u32 = 0x0FFF_FFF7;
const FAT32_EOC_MIN: u32 = 0x0FFF_FFF8;

/// Read-Only-FAT32-Volume-Zustand (alle Puffer im Heap).
pub struct Fat32Volume {
    bpb: Fat32Bpb,
    label: String,
    free_clusters: Option<u32>,
    cache: SectorCache,
}

impl Fat32Volume {
    /// Mountet ein FAT32-Volume strikt Read-Only (`0` Sektor-Writes).
    pub fn mount(io: &mut dyn PartitionIo) -> Result<Self, FsError> {
        let lbs = io.logical_block_size();
        let mut cache = SectorCache::new(lbs, DEFAULT_CACHE_LINES)?;
        let sec0 = cache.read_sector(0, io)?;
        let bpb = Fat32Bpb::parse(sec0, lbs)?;

        let free_clusters = if bpb.fs_info_sector != 0 {
            let fsi_lba = (bpb.fs_info_sector as u64) * (bpb.bytes_per_sector / lbs) as u64;
            cache
                .read_sector(fsi_lba, io)
                .ok()
                .and_then(parse_fs_info_free_count)
        } else {
            None
        };

        let mut vol = Self {
            label: bpb.boot_label_string(),
            bpb,
            free_clusters,
            cache,
        };

        // Bevorzugtes Volume-Label aus dem Root-Verzeichnis (`ATTR_VOLUME_ID`), falls vorhanden.
        let mut root_entries = Vec::new();
        if let Some(root_lbl) = vol.scan_dir_cluster(vol.bpb.root_cluster, io, &mut root_entries)? {
            if !root_lbl.is_empty() {
                vol.label = root_lbl;
            }
        }
        Ok(vol)
    }

    fn fat_to_phys_lba(&self, fat_sector: u64, lbs: u32) -> (u64, usize) {
        let bps = self.bpb.bytes_per_sector as u64;
        let byte_off = fat_sector * bps;
        (byte_off / lbs as u64, (byte_off % lbs as u64) as usize)
    }

    /// Liest den nächsten Cluster einer FAT32-Kette (`None` bei EOC).
    fn next_cluster(
        &mut self,
        cluster: u32,
        io: &mut dyn PartitionIo,
    ) -> Result<Option<u32>, FsError> {
        if cluster < 2 || cluster >= self.bpb.total_clusters.saturating_add(2) {
            return Err(FsError::CorruptChain);
        }
        let lbs = io.logical_block_size() as u64;
        let fat_byte = (self.bpb.reserved_sectors as u64)
            .checked_mul(self.bpb.bytes_per_sector as u64)
            .and_then(|base| base.checked_add((cluster as u64) * 4))
            .ok_or(FsError::CorruptChain)?;
        let lba = fat_byte / lbs;
        let off = (fat_byte % lbs) as usize;
        let sec = self.cache.read_sector(lba, io)?;
        if off + 4 > sec.len() {
            return Err(FsError::CorruptChain);
        }
        let raw =
            u32::from_le_bytes([sec[off], sec[off + 1], sec[off + 2], sec[off + 3]]) & FAT32_MASK;
        if raw >= FAT32_EOC_MIN {
            Ok(None)
        } else if raw == 0 || raw == FAT32_BAD || raw >= self.bpb.total_clusters.saturating_add(2) {
            Err(FsError::CorruptChain)
        } else {
            Ok(Some(raw))
        }
    }

    /// Scannt ein Verzeichnis ab `start_cluster` und gibt optional das Root-`ATTR_VOLUME_ID`-Label zurück.
    fn scan_dir_cluster(
        &mut self,
        start_cluster: u32,
        io: &mut dyn PartitionIo,
        out: &mut Vec<Fat32Entry>,
    ) -> Result<Option<String>, FsError> {
        let lbs = io.logical_block_size();
        let bps = self.bpb.bytes_per_sector;
        let spc = self.bpb.sectors_per_cluster;
        let sectors_per_fat_sec = bps / lbs;
        let mut lfn = Box::new(LfnAccumulator::new());
        let mut vol_label: Option<String> = None;

        let mut cur = start_cluster;
        let mut steps = 0u32;
        let mut seen_entries = 0usize;

        loop {
            if steps > self.bpb.total_clusters {
                return Err(FsError::CorruptChain);
            }
            steps += 1;

            let first_fat_sec = self.bpb.cluster_to_sector(cur)?;
            for s in 0..(spc * sectors_per_fat_sec) {
                let (base_lba, _) = self.fat_to_phys_lba(first_fat_sec, lbs);
                let lba = base_lba + s as u64;
                let sec = self.cache.read_sector(lba, io)?;
                let mut off = 0usize;
                while off + 32 <= sec.len() {
                    if seen_entries >= MAX_DIR_ENTRIES {
                        return Ok(vol_label);
                    }
                    seen_entries += 1;
                    let mut ent = [0u8; 32];
                    ent.copy_from_slice(&sec[off..off + 32]);
                    off += 32;

                    match ent[0] {
                        0x00 => return Ok(vol_label),
                        0xE5 => {
                            lfn.reset();
                            continue;
                        }
                        _ => {}
                    }
                    let attr = ent[11];
                    if attr == ATTR_LFN {
                        lfn.push_lfn_entry(&ent);
                        continue;
                    }
                    if (attr & ATTR_VOLUME_ID) != 0 && (attr & ATTR_DIRECTORY) == 0 {
                        let mut lbl_raw = [0u8; 11];
                        lbl_raw.copy_from_slice(&ent[0..11]);
                        vol_label = Some(decode_label_11(&lbl_raw));
                        lfn.reset();
                        continue;
                    }

                    let mut short11 = [0u8; 11];
                    short11.copy_from_slice(&ent[0..11]);
                    let name = lfn
                        .finish_for_short(&short11)
                        .unwrap_or_else(|| decode_short_name(&short11, ent[12]));
                    if name == "." || name == ".." {
                        continue;
                    }
                    out.push(parse_short_entry(&ent, name));
                }
            }

            match self.next_cluster(cur, io)? {
                Some(nxt) => cur = nxt,
                None => return Ok(vol_label),
            }
        }
    }

    fn resolve_entry(
        &mut self,
        path: &str,
        io: &mut dyn PartitionIo,
    ) -> Result<Fat32Entry, FsError> {
        let comps = split_components(path);
        let mut cur = Fat32Entry {
            meta: FsDirEntry {
                name: String::from("/"),
                kind: FsNodeKind::Directory,
                size: 0,
                modified: None,
                read_only_attr: true,
                hidden_attr: false,
            },
            first_cluster: self.bpb.root_cluster,
        };
        let mut entries = Vec::new();
        for comp in comps {
            if cur.meta.kind != FsNodeKind::Directory {
                return Err(FsError::NotADirectory);
            }
            entries.clear();
            let dir_cluster = if cur.first_cluster < 2 {
                self.bpb.root_cluster
            } else {
                cur.first_cluster
            };
            let _ = self.scan_dir_cluster(dir_cluster, io, &mut entries)?;
            let found = entries
                .iter()
                .find(|e| e.meta.name.eq_ignore_ascii_case(comp))
                .cloned()
                .ok_or(FsError::NotFound)?;
            cur = found;
        }
        Ok(cur)
    }
}

impl FileSystem for Fat32Volume {
    fn kind(&self) -> FsKind {
        FsKind::Fat32
    }

    fn stats(&mut self, _io: &mut dyn PartitionIo) -> Result<FsVolumeStats, FsError> {
        Ok(FsVolumeStats {
            kind: FsKind::Fat32,
            label: self.label.clone(),
            logical_block_size: self.bpb.bytes_per_sector,
            cluster_size_bytes: self.bpb.cluster_size_bytes(),
            total_clusters: self.bpb.total_clusters,
            free_clusters: self.free_clusters,
        })
    }

    fn stat_path(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<FsDirEntry, FsError> {
        Ok(self.resolve_entry(path, io)?.meta)
    }

    fn read_dir(
        &mut self,
        path: &str,
        io: &mut dyn PartitionIo,
        out: &mut Vec<FsDirEntry>,
    ) -> Result<(), FsError> {
        let entry = self.resolve_entry(path, io)?;
        if entry.meta.kind != FsNodeKind::Directory {
            return Err(FsError::NotADirectory);
        }
        let cluster = if entry.first_cluster < 2 {
            self.bpb.root_cluster
        } else {
            entry.first_cluster
        };
        let mut raw = Vec::new();
        let _ = self.scan_dir_cluster(cluster, io, &mut raw)?;
        out.clear();
        out.extend(raw.into_iter().map(|e| e.meta));
        Ok(())
    }

    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        buf: &mut [u8],
        io: &mut dyn PartitionIo,
    ) -> Result<usize, FsError> {
        let entry = self.resolve_entry(path, io)?;
        if entry.meta.kind == FsNodeKind::Directory {
            return Err(FsError::IsADirectory);
        }
        if offset >= entry.meta.size || buf.is_empty() || entry.first_cluster < 2 {
            return Ok(0);
        }
        let cluster_sz = self.bpb.cluster_size_bytes() as u64;
        let lbs = io.logical_block_size();
        let bps = self.bpb.bytes_per_sector;
        let target_total = (entry.meta.size - offset).min(buf.len() as u64) as usize;

        let skip_clusters = offset / cluster_sz;
        let mut cluster_off = (offset % cluster_sz) as usize;
        let mut cur = entry.first_cluster;
        for _ in 0..skip_clusters {
            cur = self.next_cluster(cur, io)?.ok_or(FsError::CorruptChain)?;
        }

        let mut copied = 0usize;
        let mut steps = 0u32;
        let lbs_usize = lbs as usize;
        let total_lbas_per_cluster = ((bps / lbs) * self.bpb.sectors_per_cluster) as usize;
        let cluster_bytes = total_lbas_per_cluster * lbs_usize;
        let max_burst_secs = (64 * 1024 / lbs_usize).max(1);

        while copied < target_total {
            if steps > self.bpb.total_clusters {
                return Err(FsError::CorruptChain);
            }

            let first_fat_sec = self.bpb.cluster_to_sector(cur)?;
            let (base_lba, _) = self.fat_to_phys_lba(first_fat_sec, lbs);
            let in_sec_idx = cluster_off / lbs_usize;
            let byte_in_sec = cluster_off % lbs_usize;
            let rem_bytes = target_total - copied;

            // Fast-Path: sektor-ausgerichteter Multi-Sektor-Extent-Burst (bis 64 KiB pro SCSI-Read!).
            if byte_in_sec == 0 && rem_bytes >= lbs_usize {
                let run_start_lba = base_lba + in_sec_idx as u64;
                let max_run_secs = (rem_bytes / lbs_usize).min(max_burst_secs).max(1);
                let avail_in_cur = total_lbas_per_cluster - in_sec_idx;

                if max_run_secs < avail_in_cur {
                    let run_bytes = max_run_secs * lbs_usize;
                    io.read_blocks(run_start_lba, &mut buf[copied..copied + run_bytes])?;
                    copied += run_bytes;
                    cluster_off += run_bytes;
                    continue;
                }

                let mut run_secs = avail_in_cur;
                steps += 1;
                let mut next_opt = self.next_cluster(cur, io)?;
                let mut next_cluster_off = 0usize;
                let mut advanced_into_next = false;

                while run_secs < max_run_secs {
                    let Some(nxt) = next_opt else {
                        break;
                    };
                    let nxt_fat_sec = self.bpb.cluster_to_sector(nxt)?;
                    let (nxt_lba, _) = self.fat_to_phys_lba(nxt_fat_sec, lbs);
                    if nxt_lba != run_start_lba + run_secs as u64 {
                        break;
                    }
                    if steps > self.bpb.total_clusters {
                        return Err(FsError::CorruptChain);
                    }
                    let room = max_run_secs - run_secs;
                    if room >= total_lbas_per_cluster {
                        cur = nxt;
                        steps += 1;
                        run_secs += total_lbas_per_cluster;
                        next_opt = self.next_cluster(cur, io)?;
                    } else {
                        cur = nxt;
                        run_secs += room;
                        next_cluster_off = room * lbs_usize;
                        advanced_into_next = true;
                        break;
                    }
                }

                let run_bytes = run_secs * lbs_usize;
                io.read_blocks(run_start_lba, &mut buf[copied..copied + run_bytes])?;
                copied += run_bytes;
                if advanced_into_next {
                    cluster_off = next_cluster_off;
                } else {
                    cluster_off = 0;
                    if copied < target_total {
                        cur = next_opt.ok_or(FsError::CorruptChain)?;
                    }
                }
                continue;
            }

            // Skalarer Pfad für nicht-ausgerichteten Kopf oder partiellen Schlusssektor (< lbs).
            let sec = self.cache.read_sector(base_lba + in_sec_idx as u64, io)?;
            let avail = sec.len().saturating_sub(byte_in_sec);
            let take = avail.min(rem_bytes);
            buf[copied..copied + take].copy_from_slice(&sec[byte_in_sec..byte_in_sec + take]);
            copied += take;
            cluster_off += take;
            if cluster_off >= cluster_bytes {
                cluster_off = 0;
                steps += 1;
                if copied < target_total {
                    cur = self.next_cluster(cur, io)?.ok_or(FsError::CorruptChain)?;
                }
            }
        }
        Ok(copied)
    }

    fn write_file(
        &mut self,
        _path: &str,
        _data: &[u8],
        _io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        Err(FsError::ReadOnlyFilesystem)
    }

    fn create_dir(&mut self, _path: &str, _io: &mut dyn PartitionIo) -> Result<(), FsError> {
        Err(FsError::ReadOnlyFilesystem)
    }

    fn remove_file(&mut self, _path: &str, _io: &mut dyn PartitionIo) -> Result<(), FsError> {
        Err(FsError::ReadOnlyFilesystem)
    }

    fn remove_dir(&mut self, _path: &str, _io: &mut dyn PartitionIo) -> Result<(), FsError> {
        Err(FsError::ReadOnlyFilesystem)
    }

    fn sync(&mut self, _io: &mut dyn PartitionIo) -> Result<(), FsError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::MemPartition;
    use alloc::vec;

    /// Baut ein minimales synthetisches FAT32-Abbild (`512 B` oder `4096 B` `4Kn`) inkl.
    /// `EFI/BOOT/BOOTX64.EFI`, `System/Library/CoreServices/boot.efi` (`NTRes`),
    /// `A1278-20261227-114822-boot.log` (LFN) und `gruß-äöü€.txt` (LFN Umlaute).
    fn build_test_fat32(bps: usize) -> Vec<u8> {
        let spc = 1usize;
        let reserved = 4usize;
        let num_fats = 2usize;
        let fat_secs = 4usize;
        let first_data = reserved + num_fats * fat_secs;
        let total_clusters = 32usize;
        let total_secs = first_data + total_clusters * spc;
        let mut img = vec![0u8; total_secs * bps];

        // BPB
        img[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
        img[3..11].copy_from_slice(b"MSDOS5.0");
        img[11..13].copy_from_slice(&(bps as u16).to_le_bytes());
        img[13] = spc as u8;
        img[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
        img[16] = num_fats as u8;
        img[32..36].copy_from_slice(&(total_secs as u32).to_le_bytes());
        img[36..40].copy_from_slice(&(fat_secs as u32).to_le_bytes());
        img[44..48].copy_from_slice(&2u32.to_le_bytes()); // root_cluster = 2
        img[48..50].copy_from_slice(&1u16.to_le_bytes()); // fs_info = 1
        img[71..82].copy_from_slice(b"FERRUMOS   ");
        img[510] = 0x55;
        img[511] = 0xAA;

        // FSInfo (sector 1)
        let fsi = bps;
        img[fsi..fsi + 4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        img[fsi + 484..fsi + 488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        img[fsi + 488..fsi + 492].copy_from_slice(&20u32.to_le_bytes());
        img[fsi + 508..fsi + 512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());

        let set_fat = |buf: &mut [u8], cl: usize, val: u32| {
            for f in 0..num_fats {
                let off = (reserved + f * fat_secs) * bps + cl * 4;
                buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
            }
        };
        set_fat(&mut img, 0, 0x0FFF_FFF8);
        set_fat(&mut img, 1, 0x0FFF_FFFF);
        set_fat(&mut img, 2, 0x0FFF_FFFF); // root
        set_fat(&mut img, 3, 0x0FFF_FFFF); // FERRUM.TXT
        set_fat(&mut img, 4, 0x0FFF_FFFF); // EFI/
        set_fat(&mut img, 5, 0x0FFF_FFFF); // boot.efi (NTRes)
        set_fat(&mut img, 6, 0x0FFF_FFFF); // LFN file

        let cl_off = |cl: usize| (first_data + (cl - 2) * spc) * bps;
        let write_lfn = |buf: &mut [u8], pos: &mut usize, name: &str, short11: &[u8; 11]| {
            let chk = lfn::short_name_checksum(short11);
            let mut u16s: Vec<u16> = name.encode_utf16().collect();
            u16s.push(0);
            while !u16s.len().is_multiple_of(13) {
                u16s.push(0xFFFF);
            }
            let count = u16s.len() / 13;
            for rev in (0..count).rev() {
                let mut e = [0u8; 32];
                e[0] = (rev + 1) as u8 | if rev + 1 == count { 0x40 } else { 0 };
                e[11] = ATTR_LFN;
                e[13] = chk;
                let chunk = &u16s[rev * 13..(rev + 1) * 13];
                let offs = [1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
                for (i, &ch) in chunk.iter().enumerate() {
                    e[offs[i]..offs[i] + 2].copy_from_slice(&ch.to_le_bytes());
                }
                buf[*pos..*pos + 32].copy_from_slice(&e);
                *pos += 32;
            }
        };
        let write_short = |buf: &mut [u8],
                           pos: &mut usize,
                           short11: &[u8; 11],
                           attr: u8,
                           nt_res: u8,
                           cl: u32,
                           size: u32| {
            let mut e = [0u8; 32];
            e[0..11].copy_from_slice(short11);
            e[11] = attr;
            e[12] = nt_res;
            e[20..22].copy_from_slice(&((cl >> 16) as u16).to_le_bytes());
            e[26..28].copy_from_slice(&(cl as u16).to_le_bytes());
            e[28..32].copy_from_slice(&size.to_le_bytes());
            buf[*pos..*pos + 32].copy_from_slice(&e);
            *pos += 32;
        };

        // Root directory (cluster 2)
        let mut p = cl_off(2);
        write_short(&mut img, &mut p, b"FERRUMOS   ", ATTR_VOLUME_ID, 0, 0, 0);
        write_short(&mut img, &mut p, b"FERRUM  TXT", 0x20, 0, 3, 12);
        write_short(&mut img, &mut p, b"EFI        ", ATTR_DIRECTORY, 0, 4, 0);
        let uml_short = *b"GRUSS_~1TXT";
        let uml_data = "Hallo äöü€!".as_bytes();
        write_lfn(&mut img, &mut p, "gruß-äöü€.txt", &uml_short);
        write_short(
            &mut img,
            &mut p,
            &uml_short,
            0x20,
            0,
            6,
            uml_data.len() as u32,
        );

        // Cluster 3: FERRUM.TXT
        img[cl_off(3)..cl_off(3) + 12].copy_from_slice(b"FerrumOS 0.9");
        // Cluster 4: EFI/ containing boot.efi via NTRes (0x08 | 0x10)
        let mut ep = cl_off(4);
        write_short(&mut img, &mut ep, b"BOOT    EFI", 0x20, 0x08 | 0x10, 5, 5);
        img[cl_off(5)..cl_off(5) + 5].copy_from_slice(b"MZEFI");
        // Cluster 6: UTF-8 content
        img[cl_off(6)..cl_off(6) + uml_data.len()].copy_from_slice(uml_data);

        img
    }

    #[test]
    fn fat32_reads_esp_with_nested_dirs_ntres_and_lfn_umlauts() {
        for bps in [512usize, 4096usize] {
            let mut mem = MemPartition::new(build_test_fat32(bps), bps as u32, true);
            let mut vol = Fat32Volume::mount(&mut mem).unwrap();
            let stats = vol.stats(&mut mem).unwrap();
            assert_eq!(stats.kind, FsKind::Fat32);
            assert_eq!(stats.label, "FERRUMOS");
            assert_eq!(stats.free_clusters, Some(20));

            let mut root = Vec::new();
            vol.read_dir("/", &mut mem, &mut root).unwrap();
            assert!(root.iter().any(|e| e.name == "FERRUM.TXT"));
            assert!(root.iter().any(|e| e.name == "gruß-äöü€.txt"));

            let mut efi = Vec::new();
            vol.read_dir("/EFI", &mut mem, &mut efi).unwrap();
            assert_eq!(efi[0].name, "boot.efi"); // NTRes lowercase preserved!

            let mut buf = [0u8; 32];
            let n = vol
                .read_file_range("/gruß-äöü€.txt", 0, &mut buf, &mut mem)
                .unwrap();
            assert_eq!(core::str::from_utf8(&buf[..n]).unwrap(), "Hallo äöü€!");
            let n2 = vol
                .read_file_range("/efi/boot.efi", 0, &mut buf, &mut mem)
                .unwrap();
            assert_eq!(&buf[..n2], b"MZEFI");
        }
    }

    #[test]
    fn fat32_detects_circular_cluster_chain_without_hang() {
        let mut raw = build_test_fat32(512);
        // Setze Dateigröße von FERRUM.TXT > total_clusters * 512 (32 KiB) und baue Zyklus 3 -> 6 -> 3.
        let root_off = (4 + 2 * 4) * 512;
        raw[root_off + 32 + 28..root_off + 32 + 32].copy_from_slice(&32_768u32.to_le_bytes());
        let fat_off = 4 * 512;
        raw[fat_off + 3 * 4..fat_off + 4 * 4].copy_from_slice(&6u32.to_le_bytes());
        raw[fat_off + 6 * 4..fat_off + 7 * 4].copy_from_slice(&3u32.to_le_bytes());
        let mut mem = MemPartition::new(raw, 512, true);
        let mut vol = Fat32Volume::mount(&mut mem).unwrap();
        let mut out = vec![0u8; 32_768];
        assert_eq!(
            vol.read_file_range("/FERRUM.TXT", 0, &mut out, &mut mem),
            Err(FsError::CorruptChain)
        );
        // Auch zyklisches Root-Directory ohne 0x00-Endmarke (2 -> 2) muss sofort mit CorruptChain abbrechen.
        let mut raw2 = build_test_fat32(512);
        raw2[fat_off + 2 * 4..fat_off + 3 * 4].copy_from_slice(&2u32.to_le_bytes());
        for off in (root_off..root_off + 512).step_by(32) {
            raw2[off] = 0xE5;
        }
        let mut mem2 = MemPartition::new(raw2, 512, true);
        assert!(matches!(
            Fat32Volume::mount(&mut mem2),
            Err(FsError::CorruptChain)
        ));
    }

    #[test]
    fn fat32_reads_real_mkfs_fat_33mib_esp_image() {
        let has_tools = std::process::Command::new("mkfs.fat")
            .arg("--help")
            .output()
            .is_ok()
            && std::process::Command::new("mcopy")
                .arg("--version")
                .output()
                .is_ok();
        if !has_tools {
            return;
        }
        let img_path = std::env::temp_dir().join("ferrum-fat32-33m-test.img");
        let txt_path = std::env::temp_dir().join("ferrum-fat32-test.txt");
        let _ = std::fs::remove_file(&img_path);
        std::fs::write(&img_path, vec![0u8; 33 * 1024 * 1024]).unwrap();
        std::fs::write(&txt_path, "FerrumOS 0.9 real mkfs.fat äöü€!\n").unwrap();
        assert!(std::process::Command::new("mkfs.fat")
            .args([
                "-F",
                "32",
                "-s",
                "1",
                "-n",
                "FERRUMOS",
                img_path.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new("mmd")
            .args(["-i", img_path.to_str().unwrap(), "::/EFI", "::/EFI/BOOT"])
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new("mcopy")
            .args([
                "-i",
                img_path.to_str().unwrap(),
                txt_path.to_str().unwrap(),
                "::/EFI/BOOT/A1278-20261227-114822-boot.log",
            ])
            .status()
            .unwrap()
            .success());

        let raw = std::fs::read(&img_path).unwrap();
        let _ = std::fs::remove_file(&img_path);
        let _ = std::fs::remove_file(&txt_path);

        let mut mem = MemPartition::new(raw, 512, true);
        let mut vol = Fat32Volume::mount(&mut mem).unwrap();
        assert_eq!(vol.stats(&mut mem).unwrap().label, "FERRUMOS");
        let mut buf = [0u8; 64];
        let n = vol
            .read_file_range(
                "/EFI/BOOT/A1278-20261227-114822-boot.log",
                0,
                &mut buf,
                &mut mem,
            )
            .unwrap();
        assert_eq!(
            core::str::from_utf8(&buf[..n]).unwrap(),
            "FerrumOS 0.9 real mkfs.fat äöü€!\n"
        );
    }

    #[test]
    fn fat32_coalesces_contiguous_clusters_into_single_multi_sector_burst_read() {
        // 32 zusammenhängende Cluster à 512 B (16 KiB) + partielles Ende (123 B) -> max. 2 Daten-Reads!
        let bps = 512usize;
        let reserved = 4usize;
        let num_fats = 2usize;
        let fat_secs = 4usize;
        let first_data = reserved + num_fats * fat_secs;
        let total_clusters = 64usize;
        let mut img = vec![0u8; (first_data + total_clusters) * bps];

        img[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
        img[3..11].copy_from_slice(b"MSDOS5.0");
        img[11..13].copy_from_slice(&(bps as u16).to_le_bytes());
        img[13] = 1; // 1 Sektor/Cluster (wie mkfs.fat -F 32 -s 1 auf 33-MiB-FERRUMOS)
        img[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
        img[16] = num_fats as u8;
        img[32..36].copy_from_slice(&((first_data + total_clusters) as u32).to_le_bytes());
        img[36..40].copy_from_slice(&(fat_secs as u32).to_le_bytes());
        img[44..48].copy_from_slice(&2u32.to_le_bytes());
        img[510] = 0x55;
        img[511] = 0xAA;

        let set_fat = |buf: &mut [u8], cl: usize, val: u32| {
            for f in 0..num_fats {
                let off = (reserved + f * fat_secs) * bps + cl * 4;
                buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
            }
        };
        set_fat(&mut img, 0, 0x0FFF_FFF8);
        set_fat(&mut img, 1, 0x0FFF_FFFF);
        set_fat(&mut img, 2, 0x0FFF_FFFF);
        // Datei liegt auf zusammenhängenden Clustern 3..=35 (33 Cluster = 16.896 B, Dateigröße 16.507 B).
        let file_size = 32 * 512 + 123;
        for cl in 3..35 {
            set_fat(&mut img, cl, (cl + 1) as u32);
        }
        set_fat(&mut img, 35, 0x0FFF_FFFF);

        let cl_off = |cl: usize| (first_data + (cl - 2)) * bps;
        let mut root_e = [0u8; 32];
        root_e[0..11].copy_from_slice(b"BIG     ELF");
        root_e[11] = 0x20;
        root_e[26..28].copy_from_slice(&3u16.to_le_bytes());
        root_e[28..32].copy_from_slice(&(file_size as u32).to_le_bytes());
        img[cl_off(2)..cl_off(2) + 32].copy_from_slice(&root_e);

        let mut expected = vec![0u8; file_size];
        for (i, b) in expected.iter_mut().enumerate() {
            *b = ((i * 31 + 7) & 0xFF) as u8;
        }
        img[cl_off(3)..cl_off(3) + file_size].copy_from_slice(&expected);

        let mut mem = MemPartition::new(img, 512, true);
        let mut vol = Fat32Volume::mount(&mut mem).unwrap();
        let reads_before = mem.reads;
        let mut out = vec![0u8; file_size];
        let got = vol
            .read_file_range("/BIG.ELF", 0, &mut out, &mut mem)
            .unwrap();
        let data_and_fat_reads = mem.reads - reads_before;
        assert_eq!(got, file_size);
        assert_eq!(out, expected);
        // FAT-Sektor + 1 Burst-Read (32 Sektoren) + 1 Schlusssektor (123 B) = 3 Reads statt 35!
        assert!(
            data_and_fat_reads <= 4,
            "erwartet <= 4 Burst-Reads statt Einzel-Sektoren, gemessen: {}",
            data_and_fat_reads
        );

        // Auch unaligned Offset (100..file_size) muss exakt passen.
        let mut slice_out = vec![0u8; file_size - 100];
        let got2 = vol
            .read_file_range("/BIG.ELF", 100, &mut slice_out, &mut mem)
            .unwrap();
        assert_eq!(got2, file_size - 100);
        assert_eq!(slice_out, &expected[100..]);
    }

    #[test]
    fn fat32_rejects_all_write_operations_with_readonly_filesystem() {
        let mut mem = MemPartition::new(build_test_fat32(512), 512, false);
        let mut vol = Fat32Volume::mount(&mut mem).unwrap();
        assert_eq!(
            vol.write_file("/x.txt", b"hi", &mut mem),
            Err(FsError::ReadOnlyFilesystem)
        );
        assert_eq!(
            vol.create_dir("/dir", &mut mem),
            Err(FsError::ReadOnlyFilesystem)
        );
        assert_eq!(
            vol.remove_file("/FERRUM.TXT", &mut mem),
            Err(FsError::ReadOnlyFilesystem)
        );
        assert_eq!(
            vol.remove_dir("/EFI", &mut mem),
            Err(FsError::ReadOnlyFilesystem)
        );
        assert_eq!(mem.writes, 0);
    }
}
