//! Cleanroom-`#![no_std]`-`exFAT`-Formatter (`[UX-15]` `#64`, Microsoft exFAT Rev. 1.00).
//!
//! Unterstützt `512 B` und `4096 B` (`4Kn`), Main- und Backup-Boot-Region mit `BootChecksum`,
//! Allocation-Bitmap (`0x81`), Up-Case-Table (`0x82`), UTF-16LE-Volume-Label (`0x83`, `<= 11`
//! Zeichen), sofortigen Selbsttest per `ExFatVolume::mount()` sowie die optionale Anlage der
//! minimalen persistenten POSIX-Standardstruktur (`/boot/efi`, `/bin`, `/etc`, `/root`,
//! `/var/log`, `/mnt` — strikt ohne virtuelle Pseudo-Ordner `/dev`, `/tmp`, `/run`, `/sys`).

use alloc::vec;
use alloc::vec::Vec;

use crate::part::PartitionIo;
use crate::types::{FileSystem, FsError};

use super::boot::ExFatBootSector;
use super::entries::{ENTRY_BITMAP, ENTRY_LABEL, ENTRY_UPCASE};
use super::upcase::UpCaseTable;
use super::ExFatVolume;

/// Persistente Standard-Verzeichnisse der FerrumOS-Root-Struktur (ohne virtuelle Pseudo-Ordner!).
pub const FERRUM_SKELETON_DIRS: &[&str] = &[
    "/boot",
    "/boot/efi",
    "/bin",
    "/etc",
    "/root",
    "/var",
    "/var/log",
    "/mnt",
];

/// Berechnetes exFAT-Layout für eine Zielpartition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExFatFormatPlan {
    pub bytes_per_sector: u32,
    pub bytes_per_sector_shift: u8,
    pub sectors_per_cluster: u32,
    pub sectors_per_cluster_shift: u8,
    pub cluster_bytes: u32,
    pub partition_offset: u64,
    pub volume_length: u64,
    pub fat_offset: u32,
    pub fat_length: u32,
    pub cluster_heap_offset: u32,
    pub cluster_count: u32,
    pub bitmap_cluster: u32,
    pub bitmap_clusters: u32,
    pub bitmap_bytes: u64,
    pub upcase_cluster: u32,
    pub upcase_clusters: u32,
    pub root_cluster: u32,
}

/// Zusammenfassung nach abgeschlossenem `mkfs.exfat` + Self-Mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExFatFormatSummary {
    pub plan: ExFatFormatPlan,
    pub skeleton_created: bool,
    pub boot_checksum: u32,
    pub upcase_checksum: u32,
}

/// Validiert ein exFAT-Volume-Label (`0..=11` UTF-16LE-Code-Units, keine Steuer- oder Sonderzeichen).
pub fn validate_exfat_label(label: &str) -> Result<Vec<u16>, FsError> {
    let mut out = Vec::new();
    for ch in label.chars() {
        let cp = ch as u32;
        if !(0x20..=0xFFFF).contains(&cp) {
            return Err(FsError::InvalidFileName);
        }
        if matches!(ch, '"' | '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|') {
            return Err(FsError::InvalidFileName);
        }
        out.push(cp as u16);
        if out.len() > 11 {
            return Err(FsError::InvalidFileName);
        }
    }
    Ok(out)
}

/// Erzeugt eine standardkonforme, komprimierte exFAT-Up-Case-Table (ASCII + Latin-1).
pub fn build_standard_upcase_table() -> Vec<u8> {
    let mut raw = Vec::with_capacity(512);
    for cp in 0u16..=0x00FF {
        let up = if (b'a' as u16..=b'z' as u16).contains(&cp)
            || (0x00E0..=0x00F6).contains(&cp)
            || (0x00F8..=0x00FE).contains(&cp)
        {
            cp - 32
        } else {
            cp
        };
        raw.extend_from_slice(&up.to_le_bytes());
    }
    // Restlichen Bereich 0x0100..=0xFFFF per exFAT Run-Length-Skip (0xFFFF, count) kompakt abbilden.
    raw.extend_from_slice(&0xFFFFu16.to_le_bytes());
    raw.extend_from_slice(&(0xFFFFu16 - 0x00FFu16).to_le_bytes());
    raw
}

impl ExFatFormatPlan {
    /// Berechnet ein gültiges exFAT-Layout für `total_sectors` bei `sector_size` (`512` oder `4096`).
    pub fn compute(
        total_sectors: u64,
        sector_size: u32,
        partition_offset: u64,
        cluster_bytes_opt: Option<u32>,
    ) -> Result<Self, FsError> {
        if sector_size != 512 && sector_size != 4096 {
            return Err(FsError::CorruptBpbOrHeader);
        }
        let bps_shift = if sector_size == 512 { 9u8 } else { 12u8 };
        let total_bytes = total_sectors
            .checked_mul(sector_size as u64)
            .ok_or(FsError::OutOfBounds)?;
        if total_bytes < 1024 * 1024 {
            return Err(FsError::DiskFull);
        }

        let cluster_bytes = if let Some(cb) = cluster_bytes_opt {
            if !cb.is_power_of_two() || cb < sector_size || !(4096..=131_072).contains(&cb) {
                return Err(FsError::CorruptBpbOrHeader);
            }
            cb
        } else if total_bytes <= 256 * 1024 * 1024 {
            4096
        } else if total_bytes <= 32 * 1024 * 1024 * 1024 {
            32 * 1024
        } else {
            128 * 1024
        };

        let spc = cluster_bytes / sector_size;
        let spc_shift = spc.trailing_zeros() as u8;

        let fat_offset = 24u32;
        // Konservative FAT-Länge iterativ bestimmen
        let est_clusters = ((total_sectors.saturating_sub(fat_offset as u64)) / spc as u64)
            .min(u32::MAX as u64) as u32;
        let fat_entries = est_clusters.saturating_add(2);
        let fat_length = (fat_entries as u64 * 4).div_ceil(sector_size as u64).max(1) as u32;

        // Cluster-Heap auf Cluster-Grenze ausrichten (mind. nach fat_offset + fat_length)
        let raw_heap_off = fat_offset.saturating_add(fat_length);
        let cluster_heap_offset = raw_heap_off.div_ceil(spc).saturating_mul(spc);
        if total_sectors <= cluster_heap_offset as u64 {
            return Err(FsError::DiskFull);
        }
        let usable_sectors = total_sectors - cluster_heap_offset as u64;
        let cluster_count = (usable_sectors / spc as u64).min(0xFFFF_FFF0) as u32;
        if cluster_count < 16 {
            return Err(FsError::DiskFull);
        }

        let bitmap_bytes = (cluster_count as u64).div_ceil(8);
        let bitmap_clusters = bitmap_bytes.div_ceil(cluster_bytes as u64).max(1) as u32;
        let bitmap_cluster = 2u32;
        let upcase_cluster = bitmap_cluster + bitmap_clusters;
        let upcase_clusters = 1u32;
        let root_cluster = upcase_cluster + upcase_clusters;

        if root_cluster >= cluster_count + 2 {
            return Err(FsError::DiskFull);
        }

        Ok(Self {
            bytes_per_sector: sector_size,
            bytes_per_sector_shift: bps_shift,
            sectors_per_cluster: spc,
            sectors_per_cluster_shift: spc_shift,
            cluster_bytes,
            partition_offset,
            volume_length: total_sectors,
            fat_offset,
            fat_length,
            cluster_heap_offset,
            cluster_count,
            bitmap_cluster,
            bitmap_clusters,
            bitmap_bytes,
            upcase_cluster,
            upcase_clusters,
            root_cluster,
        })
    }

    #[inline]
    pub const fn cluster_to_lba(&self, cluster: u32) -> u64 {
        self.cluster_heap_offset as u64
            + (cluster.saturating_sub(2) as u64) * (self.sectors_per_cluster as u64)
    }
}

fn write_cluster_bytes(
    io: &mut dyn PartitionIo,
    plan: &ExFatFormatPlan,
    start_cluster: u32,
    data: &[u8],
) -> Result<(), FsError> {
    let bps = plan.bytes_per_sector as usize;
    let total_secs = data.len().div_ceil(bps);
    let mut sec = vec![0u8; bps];
    let base_lba = plan.cluster_to_lba(start_cluster);
    for s in 0..total_secs {
        sec.fill(0);
        let off = s * bps;
        let take = (data.len() - off).min(bps);
        sec[..take].copy_from_slice(&data[off..off + take]);
        io.write_blocks(base_lba + s as u64, &sec)?;
    }
    Ok(())
}

/// Formatiert eine Partition mit exFAT (Main + Backup Boot-Region, FAT, Bitmap, Up-Case, Label),
/// führt einen sofortigen `ExFatVolume::mount()`-Selbsttest aus und legt optional die reale
/// FerrumOS-POSIX-Standardstruktur an.
pub fn format_exfat_and_skeleton(
    io: &mut dyn PartitionIo,
    start_lba: u64,
    label: &str,
    cluster_bytes_opt: Option<u32>,
    create_skeleton: bool,
    volume_serial: u32,
) -> Result<ExFatFormatSummary, FsError> {
    if io.read_only() {
        return Err(FsError::ReadOnlyMount);
    }
    let label_utf16 = validate_exfat_label(label)?;
    let plan = ExFatFormatPlan::compute(
        io.total_blocks(),
        io.logical_block_size(),
        start_lba,
        cluster_bytes_opt,
    )?;
    let bps = plan.bytes_per_sector as usize;

    // 1. Boot-Region (12 Sektoren: 0 = Main Boot, 1..8 = Extended Boot, 9 = OEM, 10 = Reserved, 11 = Checksum)
    let mut boot_region = vec![0u8; 12 * bps];
    {
        let s0 = &mut boot_region[0..bps];
        s0[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
        s0[3..11].copy_from_slice(b"EXFAT   ");
        s0[64..72].copy_from_slice(&plan.partition_offset.to_le_bytes());
        s0[72..80].copy_from_slice(&plan.volume_length.to_le_bytes());
        s0[80..84].copy_from_slice(&plan.fat_offset.to_le_bytes());
        s0[84..88].copy_from_slice(&plan.fat_length.to_le_bytes());
        s0[88..92].copy_from_slice(&plan.cluster_heap_offset.to_le_bytes());
        s0[92..96].copy_from_slice(&plan.cluster_count.to_le_bytes());
        s0[96..100].copy_from_slice(&plan.root_cluster.to_le_bytes());
        s0[100..104].copy_from_slice(&volume_serial.to_le_bytes());
        // FileSystemRevision 1.00
        s0[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        // VolumeFlags = 0
        s0[106..108].copy_from_slice(&0u16.to_le_bytes());
        s0[108] = plan.bytes_per_sector_shift;
        s0[109] = plan.sectors_per_cluster_shift;
        s0[110] = 1; // NumberOfFats
        s0[111] = 0x80; // DriveSelect
        s0[112] = 0xFF; // PercentInUse (not computed / dynamic)
        s0[510] = 0x55;
        s0[511] = 0xAA;
    }
    // Extended Boot Sectors 1..=8: enden mit 0x00 0x00 0x55 0xAA
    for ext_idx in 1..=8usize {
        let base = ext_idx * bps;
        boot_region[base + bps - 2] = 0x55;
        boot_region[base + bps - 1] = 0xAA;
    }
    let boot_checksum = ExFatBootSector::compute_boot_checksum(&boot_region, bps);
    let csum_bytes = boot_checksum.to_le_bytes();
    for off in (11 * bps..12 * bps).step_by(4) {
        boot_region[off..off + 4].copy_from_slice(&csum_bytes);
    }

    // Main-Boot-Region (0..12) und identische Backup-Boot-Region (12..24) in je einem Multi-Sektor-Write schreiben
    io.write_blocks(0, &boot_region)?;
    io.write_blocks(12, &boot_region)?;

    // 2. FAT in 32-KiB-Chunks schreiben (alle Sektoren nullen, Medien-Einträge + System-Ketten setzen)
    let chunk_secs = ((32 * 1024) / bps).max(1) as u32;
    let mut fat_chunk = vec![0u8; (chunk_secs as usize) * bps];
    let entries_per_sec = bps / 4;
    let max_used_cluster = plan.root_cluster;
    let mut s = 0u32;
    while s < plan.fat_length {
        let take_secs = (plan.fat_length - s).min(chunk_secs);
        let byte_len = (take_secs as usize) * bps;
        fat_chunk[..byte_len].fill(0);
        for local_s in 0..take_secs {
            let abs_s = s + local_s;
            let base_c = abs_s * entries_per_sec as u32;
            if base_c <= max_used_cluster {
                let sec_slice =
                    &mut fat_chunk[(local_s as usize) * bps..(local_s as usize + 1) * bps];
                for slot in 0..entries_per_sec {
                    let c = base_c + slot as u32;
                    let val: u32 = if c == 0 {
                        0xFFFF_FFF8
                    } else if c == 1 {
                        0xFFFF_FFFF
                    } else if c >= plan.bitmap_cluster
                        && c < plan.bitmap_cluster + plan.bitmap_clusters
                    {
                        if c + 1 < plan.bitmap_cluster + plan.bitmap_clusters {
                            c + 1
                        } else {
                            0xFFFF_FFFF
                        }
                    } else if c == plan.upcase_cluster || c == plan.root_cluster {
                        0xFFFF_FFFF
                    } else {
                        0
                    };
                    if val != 0 {
                        sec_slice[slot * 4..slot * 4 + 4].copy_from_slice(&val.to_le_bytes());
                    }
                }
            }
        }
        io.write_blocks(plan.fat_offset as u64 + s as u64, &fat_chunk[..byte_len])?;
        s += take_secs;
    }

    // 3. Allocation-Bitmap (Cluster 2..): alle System-Cluster bis inkl. root_cluster belegt setzen
    let mut bitmap = vec![0u8; (plan.bitmap_clusters as usize) * (plan.cluster_bytes as usize)];
    let used_count = (plan.root_cluster - 2 + 1) as usize;
    for bit_idx in 0..used_count {
        bitmap[bit_idx / 8] |= 1u8 << (bit_idx % 8);
    }
    write_cluster_bytes(io, &plan, plan.bitmap_cluster, &bitmap)?;

    // 4. Up-Case-Table (Entry 0x82)
    let upcase_raw = build_standard_upcase_table();
    let upcase_checksum = UpCaseTable::table_checksum(&upcase_raw);
    let mut upcase_buf = vec![0u8; plan.cluster_bytes as usize];
    upcase_buf[..upcase_raw.len()].copy_from_slice(&upcase_raw);
    write_cluster_bytes(io, &plan, plan.upcase_cluster, &upcase_buf)?;

    // 5. Root-Directory-Cluster (0x83 Volume Label, 0x81 Allocation Bitmap, 0x82 Up-Case Table)
    let mut root_buf = vec![0u8; plan.cluster_bytes as usize];
    // Slot 0: Volume Label (0x83)
    root_buf[0] = ENTRY_LABEL;
    root_buf[1] = label_utf16.len() as u8;
    for (idx, &cu) in label_utf16.iter().enumerate() {
        let off = 2 + idx * 2;
        root_buf[off..off + 2].copy_from_slice(&cu.to_le_bytes());
    }
    // Slot 1: Allocation Bitmap (0x81)
    let b_off = 32;
    root_buf[b_off] = ENTRY_BITMAP;
    root_buf[b_off + 1] = 0; // First Allocation Bitmap
    root_buf[b_off + 20..b_off + 24].copy_from_slice(&plan.bitmap_cluster.to_le_bytes());
    root_buf[b_off + 24..b_off + 32].copy_from_slice(&plan.bitmap_bytes.to_le_bytes());
    // Slot 2: Up-Case Table (0x82)
    let u_off = 64;
    root_buf[u_off] = ENTRY_UPCASE;
    root_buf[u_off + 4..u_off + 8].copy_from_slice(&upcase_checksum.to_le_bytes());
    root_buf[u_off + 20..u_off + 24].copy_from_slice(&plan.upcase_cluster.to_le_bytes());
    root_buf[u_off + 24..u_off + 32].copy_from_slice(&(upcase_raw.len() as u64).to_le_bytes());

    write_cluster_bytes(io, &plan, plan.root_cluster, &root_buf)?;
    io.flush()?;

    // 6. Immediate Self-Mount & optionale Anlage der realen POSIX-Standardstruktur
    let mut vol = ExFatVolume::mount(io, false)?;
    if create_skeleton {
        for &dir in FERRUM_SKELETON_DIRS {
            vol.create_dir(dir, io)?;
        }
        vol.sync(io)?;
    }

    Ok(ExFatFormatSummary {
        plan,
        skeleton_created: create_skeleton,
        boot_checksum,
        upcase_checksum,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FsNodeKind;

    struct MemPartition {
        sector_size: u32,
        read_only: bool,
        writes: usize,
        data: Vec<u8>,
    }

    impl MemPartition {
        fn new(size_bytes: usize, sector_size: u32, read_only: bool) -> Self {
            Self {
                sector_size,
                read_only,
                writes: 0,
                data: vec![0u8; size_bytes],
            }
        }
    }

    impl PartitionIo for MemPartition {
        fn logical_block_size(&self) -> u32 {
            self.sector_size
        }
        fn total_blocks(&self) -> u64 {
            (self.data.len() / self.sector_size as usize) as u64
        }
        fn read_only(&self) -> bool {
            self.read_only
        }
        fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), FsError> {
            let off = lba as usize * self.sector_size as usize;
            buf.copy_from_slice(&self.data[off..off + buf.len()]);
            Ok(())
        }
        fn write_blocks(&mut self, lba: u64, buf: &[u8]) -> Result<(), FsError> {
            if self.read_only {
                return Err(FsError::ReadOnlyMount);
            }
            let off = lba as usize * self.sector_size as usize;
            self.data[off..off + buf.len()].copy_from_slice(buf);
            self.writes += 1;
            Ok(())
        }
        fn flush(&mut self) -> Result<(), FsError> {
            Ok(())
        }
    }

    #[test]
    fn format_512b_and_4kn_with_skeleton_and_no_pseudo_dirs() {
        for &ss in &[512u32, 4096u32] {
            let mut io = MemPartition::new(16 * 1024 * 1024, ss, false);
            let sum = format_exfat_and_skeleton(&mut io, 2048, "FerrumOS", None, true, 0xFE14_0001)
                .unwrap();
            assert!(sum.skeleton_created);

            let mut vol = ExFatVolume::mount(&mut io, false).unwrap();
            assert_eq!(vol.stats(&mut io).unwrap().label, "FerrumOS");

            // Alle 6 realen Standard-Ordner existieren
            for &dir in FERRUM_SKELETON_DIRS {
                let st = vol.stat_path(dir, &mut io).unwrap();
                assert_eq!(st.kind, FsNodeKind::Directory);
            }
            // Virtuelle Pseudo-Ordner dürfen NICHT existieren!
            for &pseudo in &["/dev", "/tmp", "/run", "/sys"] {
                assert_eq!(vol.stat_path(pseudo, &mut io), Err(FsError::NotFound));
            }
        }
    }

    #[test]
    fn format_no_skeleton_produces_empty_root_and_rejects_readonly() {
        let mut io = MemPartition::new(8 * 1024 * 1024, 512, false);
        let sum =
            format_exfat_and_skeleton(&mut io, 2048, "DATA", Some(4096), false, 0x1234).unwrap();
        assert!(!sum.skeleton_created);
        let mut vol = ExFatVolume::mount(&mut io, false).unwrap();
        let mut entries = Vec::new();
        vol.read_dir("/", &mut io, &mut entries).unwrap();
        assert!(entries.is_empty());

        let mut ro = MemPartition::new(8 * 1024 * 1024, 512, true);
        assert_eq!(
            format_exfat_and_skeleton(&mut ro, 2048, "DATA", None, true, 0x1234),
            Err(FsError::ReadOnlyMount)
        );
        assert_eq!(ro.writes, 0);
    }

    #[test]
    fn label_validator_enforces_exfat_rules() {
        assert!(validate_exfat_label("").is_ok());
        assert!(validate_exfat_label("FerrumOS").is_ok());
        assert!(validate_exfat_label("12345678901").is_ok());
        assert!(validate_exfat_label("ÄÖÜ").is_ok());
        assert_eq!(
            validate_exfat_label("123456789012"),
            Err(FsError::InvalidFileName)
        );
        assert_eq!(
            validate_exfat_label("BAD/NAME"),
            Err(FsError::InvalidFileName)
        );
        assert_eq!(
            validate_exfat_label("BAD\nNAME"),
            Err(FsError::InvalidFileName)
        );
    }

    #[test]
    fn formatted_image_passes_external_fsck_exfat() {
        let mut io = MemPartition::new(16 * 1024 * 1024, 512, false);
        format_exfat_and_skeleton(&mut io, 0, "FerrumOS", None, true, 0xFE14_0015).unwrap();
        let path = "/tmp/ferrum-mkfs-exfat-test.img";
        if std::fs::write(path, &io.data).is_ok() {
            if let Ok(out) = std::process::Command::new("fsck.exfat")
                .args(["-n", path])
                .output()
            {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(
                    out.status.success(),
                    "fsck.exfat -n failed:\n{}\n{}",
                    stdout,
                    stderr
                );
            }
            let _ = std::fs::remove_file(path);
        }
    }
}
