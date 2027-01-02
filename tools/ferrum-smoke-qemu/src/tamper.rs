//! ELF64-LE-`PT_NOTE`-Parser sowie gezielte 1-Bit-Tamper-Builder für ELF- und FGF-Negativtests.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::env::{which, TempDir};
use crate::gpt::read_gpt_esp_offset;

const NOTE_SIG1: u32 = 0x5349_4731;
const NOTE_APP1: u32 = 0x4150_5031;

fn read_u16_le(data: &[u8], off: usize) -> Result<u16, String> {
    let bytes: [u8; 2] = data
        .get(off..off + 2)
        .ok_or_else(|| "Unerwartetes Dateiende beim Lesen von u16".to_string())?
        .try_into()
        .map_err(|_| "u16-Slice-Konvertierung fehlgeschlagen".to_string())?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(data: &[u8], off: usize) -> Result<u32, String> {
    let bytes: [u8; 4] = data
        .get(off..off + 4)
        .ok_or_else(|| "Unerwartetes Dateiende beim Lesen von u32".to_string())?
        .try_into()
        .map_err(|_| "u32-Slice-Konvertierung fehlgeschlagen".to_string())?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64_le(data: &[u8], off: usize) -> Result<u64, String> {
    let bytes: [u8; 8] = data
        .get(off..off + 8)
        .ok_or_else(|| "Unerwartetes Dateiende beim Lesen von u64".to_string())?
        .try_into()
        .map_err(|_| "u64-Slice-Konvertierung fehlgeschlagen".to_string())?;
    Ok(u64::from_le_bytes(bytes))
}

fn validate_elf64_le(data: &[u8]) -> Result<(usize, usize, usize), String> {
    if data.len() < 64 || &data[0..4] != b"\x7fELF" || data[4] != 2 || data[5] != 1 {
        return Err("Ungültiger ELF64-LE-Header".to_string());
    }
    let e_phoff = read_u64_le(data, 32)? as usize;
    let e_phentsize = read_u16_le(data, 54)? as usize;
    let e_phnum = read_u16_le(data, 56)? as usize;
    Ok((e_phoff, e_phentsize, e_phnum))
}

/// Liefert `(note_type, desc_off, descsz)` für alle `FERRUM\0\0`-Notes in `PT_NOTE`.
pub fn iter_ferrum_notes(data: &[u8]) -> Result<Vec<(u32, usize, usize)>, String> {
    let (e_phoff, e_phentsize, e_phnum) = validate_elf64_le(data)?;
    let mut notes = Vec::new();
    for i in 0..e_phnum {
        let ph_off = e_phoff + i * e_phentsize;
        let p_type = read_u32_le(data, ph_off)?;
        if p_type != 4 {
            continue;
        }
        let p_offset = read_u64_le(data, ph_off + 8)? as usize;
        let p_filesz = read_u64_le(data, ph_off + 32)? as usize;
        let mut pos = p_offset;
        let end = p_offset.saturating_add(p_filesz).min(data.len());
        while pos + 12 <= end {
            let namesz = read_u32_le(data, pos)? as usize;
            let descsz = read_u32_le(data, pos + 4)? as usize;
            let note_type = read_u32_le(data, pos + 8)?;
            let name_off = pos + 12;
            let desc_off = name_off + ((namesz + 3) & !3);
            let next_pos = desc_off + ((descsz + 3) & !3);
            if next_pos > end {
                break;
            }
            if data.get(name_off..name_off + namesz) == Some(b"FERRUM\x00\x00") {
                notes.push((note_type, desc_off, descsz));
            }
            pos = next_pos;
        }
    }
    Ok(notes)
}

/// Kippt genau 1 Bit in der Mitte des ersten ausführbaren `PT_LOAD`-Segments.
pub fn tamper_elf_pt_load_mid(data: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let (e_phoff, e_phentsize, e_phnum) = validate_elf64_le(data)?;
    for i in 0..e_phnum {
        let ph_off = e_phoff + i * e_phentsize;
        let p_type = read_u32_le(data, ph_off)?;
        let p_flags = read_u32_le(data, ph_off + 4)?;
        let p_offset = read_u64_le(data, ph_off + 8)? as usize;
        let p_filesz = read_u64_le(data, ph_off + 32)? as usize;
        if p_type == 1 && (p_flags & 0x5) == 0x5 && p_filesz > 0 {
            let flip_off = p_offset + (p_filesz / 2);
            let mut buf = data.to_vec();
            let byte = buf
                .get_mut(flip_off)
                .ok_or_else(|| "PT_LOAD-Offset außerhalb der Datei".to_string())?;
            *byte ^= 0x01;
            return Ok((buf, flip_off));
        }
    }
    Err("Kein ausführbares PT_LOAD-Segment gefunden".to_string())
}

/// Kippt genau 1 Bit im 64-Byte-Ed25519-Signaturfeld der `SIG1`-Note.
pub fn tamper_elf_sig1_byte(data: &[u8]) -> Result<(Vec<u8>, usize), String> {
    for (note_type, desc_off, descsz) in iter_ferrum_notes(data)? {
        if note_type == NOTE_SIG1 && descsz == 72 {
            let flip_off = desc_off + 8 + 31;
            let mut buf = data.to_vec();
            let byte = buf
                .get_mut(flip_off)
                .ok_or_else(|| "SIG1-Offset außerhalb der Datei".to_string())?;
            *byte ^= 0x01;
            return Ok((buf, flip_off));
        }
    }
    Err("Keine gültige FERRUM SIG1-Note gefunden".to_string())
}

/// Eskaliert `required_caps` um `CAP_BIT_POWER_CTRL` (`0x2000`) im ersten regulären `APP1`-Applet.
pub fn tamper_elf_app1_caps(data: &[u8]) -> Result<(Vec<u8>, usize), String> {
    for (note_type, desc_off, descsz) in iter_ferrum_notes(data)? {
        if note_type == NOTE_APP1 && descsz >= 32 && (descsz % 32) == 0 {
            let mut entry_off = desc_off;
            while entry_off < desc_off + descsz {
                let raw_name = data
                    .get(entry_off..entry_off + 16)
                    .ok_or_else(|| "APP1-Eintrag außerhalb der Datei".to_string())?;
                let nul_pos = raw_name.iter().position(|&b| b == 0).unwrap_or(16);
                if &raw_name[..nul_pos] != b"__discover" {
                    let caps_off = entry_off + 24;
                    let caps = read_u32_le(data, caps_off)?;
                    let mut buf = data.to_vec();
                    buf[caps_off..caps_off + 4].copy_from_slice(&(caps ^ 0x2000).to_le_bytes());
                    return Ok((buf, caps_off));
                }
                entry_off += 32;
            }
        }
    }
    Err("Kein reguläres Applet in FERRUM APP1-Note gefunden".to_string())
}

fn run_mcopy(args: &[&str]) -> Result<(), String> {
    let mcopy = which("mcopy")
        .ok_or_else(|| "mcopy (mtools) fehlt — Tamper-Negativtest kann nicht ausgeführt werden".to_string())?;
    let status = Command::new(mcopy)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("mcopy-Start fehlgeschlagen: {e}"))?;
    if !status.success() {
        return Err(format!("mcopy fehlgeschlagen mit Status {status}"));
    }
    Ok(())
}

/// Kopiert `src_img` nach `dst_img` und injiziert 3 gezielte 1-Bit-Tamper in `::/EFI/FERRUM/`.
pub fn prepare_tampered_boot_image(src_img: &Path, dst_img: &Path) -> Result<(), String> {
    fs::copy(src_img, dst_img).map_err(|e| format!("Image-Kopie fehlgeschlagen: {e}"))?;
    let esp_off = read_gpt_esp_offset(dst_img)?;
    let part_spec = format!("{}@@{esp_off}", dst_img.display());

    let td = TempDir::new("ferrum-tamper-").map_err(|e| format!("TempDir fehlgeschlagen: {e}"))?;
    let orig_elf = td.path().join("coreutils.orig.elf");
    let orig_str = orig_elf.to_string_lossy().into_owned();
    run_mcopy(&["-n", "-i", &part_spec, "::/EFI/FERRUM/coreutils.elf", &orig_str])?;

    let raw = fs::read(&orig_elf).map_err(|e| format!("coreutils.elf lesen fehlgeschlagen: {e}"))?;
    let (tampered_code, _) = tamper_elf_pt_load_mid(&raw)?;
    let (tampered_sig, _) = tamper_elf_sig1_byte(&raw)?;
    let (tampered_cap, _) = tamper_elf_app1_caps(&raw)?;

    let files = [
        ("coreutils.tampered.elf", tampered_code, "::/EFI/FERRUM/coreutils.elf"),
        ("zz_badsig.elf", tampered_sig, "::/EFI/FERRUM/zz_badsig.elf"),
        ("zz_badcap.elf", tampered_cap, "::/EFI/FERRUM/zz_badcap.elf"),
    ];
    for (local_name, payload, fat_dest) in files {
        let local_path = td.path().join(local_name);
        fs::write(&local_path, payload).map_err(|e| format!("Tamper-Datei schreiben fehlgeschlagen: {e}"))?;
        let local_str = local_path.to_string_lossy().into_owned();
        run_mcopy(&["-o", "-i", &part_spec, &local_str, fat_dest])?;
    }
    Ok(())
}

/// Kopiert `src_img` nach `dst_img` und kippt 1 Bit in `jetbrains-mono.fgf` (`[TD-45]` `#80`).
pub fn prepare_fgf_tampered_image(src_img: &Path, dst_img: &Path) -> Result<(), String> {
    fs::copy(src_img, dst_img).map_err(|e| format!("Image-Kopie fehlgeschlagen: {e}"))?;
    let esp_off = read_gpt_esp_offset(dst_img)?;
    let part_spec = format!("{}@@{esp_off}", dst_img.display());

    let td = TempDir::new("ferrum-fgf-tamper-").map_err(|e| format!("TempDir fehlgeschlagen: {e}"))?;
    let orig_fgf = td.path().join("jetbrains-mono.fgf");
    let orig_str = orig_fgf.to_string_lossy().into_owned();
    run_mcopy(&[
        "-n",
        "-i",
        &part_spec,
        "::/EFI/FERRUM/FONTS/jetbrains-mono.fgf",
        &orig_str,
    ])?;

    let mut buf = fs::read(&orig_fgf).map_err(|e| format!("FGF lesen fehlgeschlagen: {e}"))?;
    if buf.len() < 80 {
        return Err("jetbrains-mono.fgf zu kurz für 1-Bit-Tamper".to_string());
    }
    // 1 Bit mitten im Payload (nach 64-Byte-Header) kippen -> Trailing-CRC-32 ungültig
    buf[72] ^= 0x01;
    fs::write(&orig_fgf, &buf).map_err(|e| format!("FGF schreiben fehlgeschlagen: {e}"))?;
    run_mcopy(&[
        "-o",
        "-i",
        &part_spec,
        &orig_str,
        "::/EFI/FERRUM/FONTS/jetbrains-mono.fgf",
    ])?;
    Ok(())
}
