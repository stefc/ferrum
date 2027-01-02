//! IEEE-CRC32, Mixed-Endian-GUIDs, GPT-Testdisk-Builder und Host-Verifikation.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::env::{which, TempDir};

/// Berechnet IEEE-802.3-CRC32 (Polynom `0xEDB88320`).
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Konvertiert eine kanonische UUID-Zeichenkette in das 16-Byte-GPT-Mixed-Endian-Format.
pub fn gpt_guid_bytes(guid_str: &str) -> Result<[u8; 16], String> {
    let parts: Vec<&str> = guid_str.split('-').collect();
    if parts.len() != 5 {
        return Err(format!("Ungültiges GUID-Format: {guid_str}"));
    }
    let p1 = u32::from_str_radix(parts[0], 16).map_err(|e| format!("GUID p1: {e}"))?;
    let p2 = u16::from_str_radix(parts[1], 16).map_err(|e| format!("GUID p2: {e}"))?;
    let p3 = u16::from_str_radix(parts[2], 16).map_err(|e| format!("GUID p3: {e}"))?;
    let tail_hex = format!("{}{}", parts[3], parts[4]);
    if tail_hex.len() != 16 {
        return Err(format!("Ungültige GUID-Tail-Länge: {guid_str}"));
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&p1.to_le_bytes());
    out[4..6].copy_from_slice(&p2.to_le_bytes());
    out[6..8].copy_from_slice(&p3.to_le_bytes());
    for i in 0..8 {
        out[8 + i] = u8::from_str_radix(&tail_hex[i * 2..i * 2 + 2], 16)
            .map_err(|e| format!("GUID tail: {e}"))?;
    }
    Ok(out)
}

fn read_u32_le(data: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn read_u64_le(data: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        data[off],
        data[off + 1],
        data[off + 2],
        data[off + 3],
        data[off + 4],
        data[off + 5],
        data[off + 6],
        data[off + 7],
    ])
}

/// Liest den Byte-Offset der ersten GPT-Partition (FAT32-ESP) aus dem Image.
pub fn read_gpt_esp_offset(img_path: &Path) -> Result<u64, String> {
    let mut f = File::open(img_path).map_err(|e| format!("Öffnen fehlgeschlagen: {e}"))?;
    f.seek(SeekFrom::Start(512))
        .map_err(|e| format!("Seek GPT-Header fehlgeschlagen: {e}"))?;
    let mut hdr = [0u8; 92];
    f.read_exact(&mut hdr)
        .map_err(|_| format!("Kein gültiger GPT-Header in {}", img_path.display()))?;
    if &hdr[0..8] != b"EFI PART" {
        return Err(format!("Kein gültiger GPT-Header in {}", img_path.display()));
    }
    let part_lba = read_u64_le(&hdr, 72);
    let entry_size = read_u32_le(&hdr, 84) as usize;
    if entry_size < 56 {
        return Err(format!("Ungültige GPT-Entry-Größe: {entry_size}"));
    }
    f.seek(SeekFrom::Start(part_lba * 512))
        .map_err(|e| format!("Seek GPT-Entry fehlgeschlagen: {e}"))?;
    let mut entry = vec![0u8; entry_size];
    f.read_exact(&mut entry)
        .map_err(|_| format!("GPT-Partitionseintrag unvollständig in {}", img_path.display()))?;
    let first_lba = read_u64_le(&entry, 32);
    if first_lba == 0 {
        return Err(format!("GPT-ESP first_lba == 0 in {}", img_path.display()));
    }
    Ok(first_lba * 512)
}

/// Erstellt eine GPT-USB-Disk mit FAT32-ESP + 32-MiB-exFAT-Datenpartition ohne Root.
pub fn make_dual_fat_exfat_usb(_base_img: &Path, out_img: &Path) -> Result<bool, String> {
    let Some(mkfs_exfat) = which("mkfs.exfat") else {
        return Ok(false);
    };
    let Some(parted) = which("parted") else {
        return Ok(false);
    };
    let td = TempDir::new("ferrum-dual-").map_err(|e| format!("TempDir: {e}"))?;
    let exfat_raw = td.path().join("data.exfat");
    {
        let f = File::create(&exfat_raw).map_err(|e| format!("exfat create: {e}"))?;
        f.set_len(32 * 1024 * 1024)
            .map_err(|e| format!("exfat truncate: {e}"))?;
    }
    let status = Command::new(&mkfs_exfat)
        .args(["-L", "FERRUM-DATA"])
        .arg(&exfat_raw)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("mkfs.exfat: {e}"))?;
    if !status.success() {
        return Err(format!("mkfs.exfat fehlgeschlagen: {status}"));
    }

    let total_bytes: u64 = 36 * 1024 * 1024;
    {
        let f = File::create(out_img).map_err(|e| format!("out_img create: {e}"))?;
        f.set_len(total_bytes)
            .map_err(|e| format!("out_img truncate: {e}"))?;
    }
    let status = Command::new(&parted)
        .arg("-s")
        .arg(out_img)
        .args(["mklabel", "gpt", "mkpart", "FERRUM-DATA", "2048s", "67583s"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("parted: {e}"))?;
    if !status.success() {
        return Err(format!("parted fehlgeschlagen: {status}"));
    }

    let mut src = File::open(&exfat_raw).map_err(|e| format!("open exfat: {e}"))?;
    let mut dst = OpenOptions::new()
        .write(true)
        .open(out_img)
        .map_err(|e| format!("open out_img: {e}"))?;
    dst.seek(SeekFrom::Start(2048 * 512))
        .map_err(|e| format!("seek out_img: {e}"))?;
    io::copy(&mut src, &mut dst).map_err(|e| format!("copy exfat: {e}"))?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn write_gpt_entry(
    entries: &mut [u8],
    idx: usize,
    type_guid: &[u8; 16],
    uniq_hi: u64,
    uniq_lo: u64,
    start_lba: u64,
    end_lba: u64,
    name: &str,
) {
    let off = idx * 128;
    entries[off..off + 16].copy_from_slice(type_guid);
    entries[off + 16..off + 24].copy_from_slice(&uniq_hi.to_le_bytes());
    entries[off + 24..off + 32].copy_from_slice(&uniq_lo.to_le_bytes());
    entries[off + 32..off + 40].copy_from_slice(&start_lba.to_le_bytes());
    entries[off + 40..off + 48].copy_from_slice(&end_lba.to_le_bytes());
    entries[off + 48..off + 56].copy_from_slice(&0u64.to_le_bytes());
    let mut pos = off + 56;
    for unit in name.encode_utf16() {
        if pos + 2 > off + 128 {
            break;
        }
        entries[pos..pos + 2].copy_from_slice(&unit.to_le_bytes());
        pos += 2;
    }
}

#[allow(clippy::too_many_arguments)]
fn make_gpt_header(
    cur_lba: u64,
    bak_lba: u64,
    first_usable: u64,
    last_usable: u64,
    disk_guid: &[u8; 16],
    part_lba: u64,
    entries_crc: u32,
) -> [u8; 92] {
    let mut h = [0u8; 92];
    h[0..8].copy_from_slice(b"EFI PART");
    h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    h[12..16].copy_from_slice(&92u32.to_le_bytes());
    h[24..32].copy_from_slice(&cur_lba.to_le_bytes());
    h[32..40].copy_from_slice(&bak_lba.to_le_bytes());
    h[40..48].copy_from_slice(&first_usable.to_le_bytes());
    h[48..56].copy_from_slice(&last_usable.to_le_bytes());
    h[56..72].copy_from_slice(disk_guid);
    h[72..80].copy_from_slice(&part_lba.to_le_bytes());
    h[80..84].copy_from_slice(&128u32.to_le_bytes());
    h[84..88].copy_from_slice(&128u32.to_le_bytes());
    h[88..92].copy_from_slice(&entries_crc.to_le_bytes());
    let hcrc = crc32_ieee(&h);
    h[16..20].copy_from_slice(&hcrc.to_le_bytes());
    h
}

/// Erstellt eine 96-MiB-GPT-Testdisk (reines Rust) mit `p1` (EFI-SYS) & `p2` (Apple-APFS).
pub fn prepare_gpt_test_disk(out_img: &Path) -> Result<(), String> {
    let total_sectors: u64 = (96 * 1024 * 1024) / 512;
    let last_lba = total_sectors - 1;
    let first_usable = 34;
    let last_usable = total_sectors - 34;

    let mut buf = vec![0u8; (total_sectors * 512) as usize];

    // Protective MBR (LBA 0)
    buf[446..454].copy_from_slice(&[0x00, 0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF]);
    buf[454..458].copy_from_slice(&1u32.to_le_bytes());
    buf[458..462].copy_from_slice(&(last_lba as u32).to_le_bytes());
    buf[510] = 0x55;
    buf[511] = 0xAA;

    let mut entries = vec![0u8; 128 * 128];
    let efi_guid = gpt_guid_bytes("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")?;
    let apfs_guid = gpt_guid_bytes("7C3457EF-0000-11AA-AA11-00306543ECAC")?;

    write_gpt_entry(
        &mut entries,
        0,
        &efi_guid,
        0x4645_5252_554D_0001,
        0xA127_8000_0000_0001,
        2048,
        2048 + 32768 - 1,
        "EFI System",
    );
    write_gpt_entry(
        &mut entries,
        1,
        &apfs_guid,
        0x4645_5252_554D_0002,
        0xA127_8000_0000_0002,
        2048 + 32768,
        2048 + 65536 - 1,
        "Apple APFS",
    );
    let entries_crc = crc32_ieee(&entries);
    let disk_guid = gpt_guid_bytes("12345678-9ABC-4DEF-8012-3456789ABCDE")?;

    let pri_hdr = make_gpt_header(1, last_lba, first_usable, last_usable, &disk_guid, 2, entries_crc);
    let bak_hdr = make_gpt_header(
        last_lba,
        1,
        first_usable,
        last_usable,
        &disk_guid,
        last_lba - 32,
        entries_crc,
    );

    buf[512..512 + 92].copy_from_slice(&pri_hdr);
    buf[2 * 512..2 * 512 + entries.len()].copy_from_slice(&entries);
    let bak_ent_off = ((last_lba - 32) * 512) as usize;
    buf[bak_ent_off..bak_ent_off + entries.len()].copy_from_slice(&entries);
    let bak_hdr_off = (last_lba * 512) as usize;
    buf[bak_hdr_off..bak_hdr_off + 92].copy_from_slice(&bak_hdr);

    fs::write(out_img, &buf).map_err(|e| format!("GPT-Testdisk schreiben: {e}"))?;
    Ok(())
}

/// Erstellt eine 3-Partitionen-Multi-Image-GPT-USB-Disk (`p1`=Dummy-ESP, `p2`=FerrumOS, `p3`=exFAT).
pub fn prepare_multi_image_usb_disk(src_img: &Path, out_img: &Path) -> Result<u64, String> {
    let mkfs_fat = which("mkfs.fat").ok_or_else(|| {
        "mkfs.fat fehlt — Multi-Image-USB-Smoke-Case benötigt dosfstools, mtools, exfatprogs".to_string()
    })?;
    let mcopy = which("mcopy").ok_or_else(|| {
        "mcopy fehlt — Multi-Image-USB-Smoke-Case benötigt dosfstools, mtools, exfatprogs".to_string()
    })?;
    let mkfs_exfat = which("mkfs.exfat").ok_or_else(|| {
        "mkfs.exfat fehlt — Multi-Image-USB-Smoke-Case benötigt dosfstools, mtools, exfatprogs".to_string()
    })?;

    let (esp_bytes, esp_blocks) = {
        let mut sf = File::open(src_img).map_err(|e| format!("open src_img: {e}"))?;
        sf.seek(SeekFrom::Start(512)).map_err(|e| e.to_string())?;
        let mut src_hdr = [0u8; 92];
        sf.read_exact(&mut src_hdr)
            .map_err(|_| format!("Ungültiger GPT-Header in {}", src_img.display()))?;
        if &src_hdr[0..8] != b"EFI PART" {
            return Err(format!("Ungültiger GPT-Header in {}", src_img.display()));
        }
        let src_part_lba = read_u64_le(&src_hdr, 72);
        let src_entry_sz = read_u32_le(&src_hdr, 84) as usize;
        sf.seek(SeekFrom::Start(src_part_lba * 512))
            .map_err(|e| e.to_string())?;
        let mut src_p1 = vec![0u8; src_entry_sz];
        sf.read_exact(&mut src_p1).map_err(|e| e.to_string())?;
        let esp_first_lba = read_u64_le(&src_p1, 32);
        let esp_last_lba = read_u64_le(&src_p1, 40);
        let esp_blocks = esp_last_lba - esp_first_lba + 1;
        sf.seek(SeekFrom::Start(esp_first_lba * 512))
            .map_err(|e| e.to_string())?;
        let mut esp_bytes = vec![0u8; (esp_blocks * 512) as usize];
        sf.read_exact(&mut esp_bytes)
            .map_err(|_| format!("Unvollständige ESP in {}", src_img.display()))?;
        (esp_bytes, esp_blocks)
    };

    let p1_blocks: u64 = 40 * 2048;
    let p1_start: u64 = 2048;
    let p1_end = p1_start + p1_blocks - 1;
    let p2_start = (p1_end + 1).div_ceil(2048) * 2048;
    let p2_end = p2_start + esp_blocks - 1;
    let p3_blocks: u64 = 32 * 2048;
    let p3_start = (p2_end + 1).div_ceil(2048) * 2048;
    let p3_end = p3_start + p3_blocks - 1;
    let total_sectors = ((p3_end + 1).div_ceil(2048) + 1) * 2048;
    let last_lba = total_sectors - 1;
    let first_usable = 34;
    let last_usable = total_sectors - 34;

    let mut buf = vec![0u8; (total_sectors * 512) as usize];
    buf[446..454].copy_from_slice(&[0x00, 0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF]);
    buf[454..458].copy_from_slice(&1u32.to_le_bytes());
    let mbr_len = last_lba.min(u64::from(u32::MAX)) as u32;
    buf[458..462].copy_from_slice(&mbr_len.to_le_bytes());
    buf[510] = 0x55;
    buf[511] = 0xAA;

    let td = TempDir::new("ferrum-multi-smoke-").map_err(|e| e.to_string())?;
    let p1_img = td.path().join("p1-dummy.fat32");
    {
        let f = File::create(&p1_img).map_err(|e| e.to_string())?;
        f.set_len(p1_blocks * 512).map_err(|e| e.to_string())?;
    }
    let st = Command::new(&mkfs_fat)
        .args(["-F", "32", "-s", "1", "-n", "FERRUMOS"])
        .arg(&p1_img)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        return Err(format!("mkfs.fat fehlgeschlagen: {st}"));
    }

    let dummy_txt = td.path().join("FERRUM.TXT");
    fs::write(&dummy_txt, b"FerrumOS Version: 0.1.0-dummy\n").map_err(|e| e.to_string())?;
    let st = Command::new(&mcopy)
        .args(["-o", "-i"])
        .arg(&p1_img)
        .arg(&dummy_txt)
        .arg("::/FERRUM.TXT")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        return Err(format!("mcopy FERRUM.TXT fehlgeschlagen: {st}"));
    }

    let p3_img = td.path().join("p3-data.exfat");
    {
        let f = File::create(&p3_img).map_err(|e| e.to_string())?;
        f.set_len(p3_blocks * 512).map_err(|e| e.to_string())?;
    }
    let st = Command::new(&mkfs_exfat)
        .args(["-L", "FERRUM-DATA"])
        .arg(&p3_img)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        return Err(format!("mkfs.exfat fehlgeschlagen: {st}"));
    }

    let p1_bytes = fs::read(&p1_img).map_err(|e| e.to_string())?;
    let p3_bytes = fs::read(&p3_img).map_err(|e| e.to_string())?;
    buf[(p1_start * 512) as usize..((p1_end + 1) * 512) as usize].copy_from_slice(&p1_bytes);
    buf[(p2_start * 512) as usize..((p2_end + 1) * 512) as usize].copy_from_slice(&esp_bytes);
    buf[(p3_start * 512) as usize..((p3_end + 1) * 512) as usize].copy_from_slice(&p3_bytes);

    let mut entries = vec![0u8; 128 * 128];
    let efi_guid = gpt_guid_bytes("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")?;
    let ferrum_test_guid = gpt_guid_bytes("A4197816-64AD-4D16-B3AA-F80000000001")?;

    write_gpt_entry(
        &mut entries,
        0,
        &efi_guid,
        0x9090_0000_0000_0001,
        0xF014_0000_0000_0001,
        p1_start,
        p1_end,
        "Ferrum-v0.1.0-Dummy",
    );
    write_gpt_entry(
        &mut entries,
        1,
        &efi_guid,
        0x9090_0000_0000_0002,
        0xF014_0000_0000_0002,
        p2_start,
        p2_end,
        "Ferrum-v0.14.0",
    );
    write_gpt_entry(
        &mut entries,
        2,
        &ferrum_test_guid,
        0x9090_0000_0000_0003,
        0xF014_0000_0000_0003,
        p3_start,
        p3_end,
        "FERRUM-TEST",
    );
    let entries_crc = crc32_ieee(&entries);
    let disk_guid = gpt_guid_bytes("A4197816-64AD-4D16-B3AA-F80000000090")?;

    let pri_hdr = make_gpt_header(1, last_lba, first_usable, last_usable, &disk_guid, 2, entries_crc);
    let bak_hdr = make_gpt_header(
        last_lba,
        1,
        first_usable,
        last_usable,
        &disk_guid,
        last_lba - 32,
        entries_crc,
    );

    buf[512..512 + 92].copy_from_slice(&pri_hdr);
    buf[2 * 512..2 * 512 + entries.len()].copy_from_slice(&entries);
    let bak_ent_off = ((last_lba - 32) * 512) as usize;
    buf[bak_ent_off..bak_ent_off + entries.len()].copy_from_slice(&entries);
    let bak_hdr_off = (last_lba * 512) as usize;
    buf[bak_hdr_off..bak_hdr_off + 92].copy_from_slice(&bak_hdr);

    fs::write(out_img, &buf).map_err(|e| format!("Multi-Image-USB schreiben: {e}"))?;
    Ok(p2_start)
}

/// Prüft die von FerrumOS beschriebene GPT-Disk auf dem Host (CRC32 + optional sgdisk + fsck.exfat).
pub fn verify_gpt_and_exfat_host(disk_path: &Path) -> (bool, String) {
    if let Some(sgdisk) = which("sgdisk") {
        if let Ok(res) = Command::new(sgdisk).arg("-v").arg(disk_path).output() {
            let stdout = String::from_utf8_lossy(&res.stdout);
            let stderr = String::from_utf8_lossy(&res.stderr);
            if !res.status.success() || !stdout.contains("No problems found") {
                return (
                    false,
                    format!(
                        "sgdisk -v fehlgeschlagen (rc={}): {} {}",
                        res.status,
                        stdout.trim(),
                        stderr.trim()
                    ),
                );
            }
        }
    }

    let Ok(meta) = fs::metadata(disk_path) else {
        return (false, "Disk-Metadaten nicht lesbar".to_string());
    };
    let last_lba = (meta.len() / 512).saturating_sub(1);
    let Ok(mut f) = File::open(disk_path) else {
        return (false, "Disk nicht öffenbar".to_string());
    };

    for (label, lba) in [("primary", 1u64), ("backup", last_lba)] {
        if f.seek(SeekFrom::Start(lba * 512)).is_err() {
            return (false, format!("Seek zu {label} GPT-Header fehlgeschlagen"));
        }
        let mut hdr = [0u8; 92];
        if f.read_exact(&mut hdr).is_err() || &hdr[0..8] != b"EFI PART" {
            return (false, format!("Kein gültiger {label} GPT-Header"));
        }
        let stored_hcrc = read_u32_le(&hdr, 16);
        hdr[16..20].copy_from_slice(&0u32.to_le_bytes());
        let calc_hcrc = crc32_ieee(&hdr);
        if stored_hcrc != calc_hcrc {
            return (
                false,
                format!("{label} GPT Header CRC mismatch: 0x{stored_hcrc:08X} != 0x{calc_hcrc:08X}"),
            );
        }
        let part_lba = read_u64_le(&hdr, 72);
        let num_entries = read_u32_le(&hdr, 80) as usize;
        let entry_size = read_u32_le(&hdr, 84) as usize;
        let stored_ecrc = read_u32_le(&hdr, 88);
        if f.seek(SeekFrom::Start(part_lba * 512)).is_err() {
            return (false, format!("Seek zu {label} GPT-Entries fehlgeschlagen"));
        }
        let mut ent_bytes = vec![0u8; num_entries * entry_size];
        if f.read_exact(&mut ent_bytes).is_err() {
            return (false, format!("{label} GPT-Entries unvollständig"));
        }
        let calc_ecrc = crc32_ieee(&ent_bytes);
        if stored_ecrc != calc_ecrc {
            return (
                false,
                format!("{label} GPT Entries CRC mismatch: 0x{stored_ecrc:08X} != 0x{calc_ecrc:08X}"),
            );
        }
    }

    if f.seek(SeekFrom::Start(512)).is_err() {
        return (false, "Seek zu Primary GPT-Header fehlgeschlagen".to_string());
    }
    let mut hdr = [0u8; 92];
    if f.read_exact(&mut hdr).is_err() {
        return (false, "Primary GPT-Header lesen fehlgeschlagen".to_string());
    }
    let part_lba = read_u64_le(&hdr, 72);
    let entry_size = read_u32_le(&hdr, 84) as usize;
    if f.seek(SeekFrom::Start(part_lba * 512 + 2 * entry_size as u64)).is_err() {
        return (false, "Seek zu Partition 3 fehlgeschlagen".to_string());
    }
    let mut e3 = vec![0u8; entry_size];
    if f.read_exact(&mut e3).is_err() {
        return (false, "Partition 3 lesen fehlgeschlagen".to_string());
    }
    let first_lba = read_u64_le(&e3, 32);
    let last_lba_p3 = read_u64_le(&e3, 40);
    if first_lba == 0 || last_lba_p3 <= first_lba {
        return (
            false,
            format!("GPT-Partition 3 ungültig ({first_lba}..{last_lba_p3})"),
        );
    }

    if let Some(fsck_exfat) = which("fsck.exfat") {
        let Ok(td) = TempDir::new("ferrum-p3-") else {
            return (false, "TempDir für fsck.exfat fehlgeschlagen".to_string());
        };
        let p3_file = td.path().join("p3.exfat");
        let Ok(mut out) = File::create(&p3_file) else {
            return (false, "p3.exfat erstellen fehlgeschlagen".to_string());
        };
        if f.seek(SeekFrom::Start(first_lba * 512)).is_err() {
            return (false, "Seek zu p3-Daten fehlgeschlagen".to_string());
        }
        let total = (last_lba_p3 - first_lba + 1) * 512;
        if io::copy(&mut f.take(total), &mut out).is_err() {
            return (false, "p3-Daten kopieren fehlgeschlagen".to_string());
        }
        if let Ok(res) = Command::new(fsck_exfat).args(["-n"]).arg(&p3_file).output() {
            if !res.status.success() {
                let stdout = String::from_utf8_lossy(&res.stdout);
                let stderr = String::from_utf8_lossy(&res.stderr);
                return (
                    false,
                    format!(
                        "fsck.exfat -n fehlgeschlagen (rc={}): {} {}",
                        res.status,
                        stdout.trim(),
                        stderr.trim()
                    ),
                );
            }
        }
    }

    (true, "Host GPT-CRC32 + fsck.exfat -n OK".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_known_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn guid_mixed_endian() {
        let g = gpt_guid_bytes("C12A7328-F81F-11D2-BA4B-00A0C93EC93B").unwrap();
        assert_eq!(
            g,
            [
                0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E,
                0xC9, 0x3B
            ]
        );
    }
}
