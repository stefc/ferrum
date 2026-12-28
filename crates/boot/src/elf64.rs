//! ELF64-Kernel-Loader auf Basis der `#![no_std]`-Crate `xmas-elf`.
//!
//! Validiert Header (`ELF64`, `Little-Endian`, `EM_X86_64`, `ET_EXEC`/`ET_DYN`),
//! berechnet den zusammenhängenden physischen Adressbereich aller `PT_LOAD`-Segmente
//! und kopiert sie an ihre Ladeadresse (inkl. `.bss`-Nullung).

use xmas_elf::header::{Class, Data, Machine, Type};
use xmas_elf::program::{ProgramHeader, Type as PhType};
use xmas_elf::ElfFile;

/// Beschreibung eines erfolgreich validierten ELF64-Kernel-Images.
///
/// Trennt physische Ladeadresse (`p_paddr`, mit Fallback auf `p_vaddr` bei `p_paddr == 0`)
/// strikt vom virtuellen Einstiegspunkt (`e_entry`), sodass Higher-Half-Kernel (M11)
/// ohne Änderung am Loader physisch geladen werden können.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elf64Summary {
    /// Virtueller Einstiegspunkt (`e_entry`).
    pub entry_vaddr: u64,
    /// Niedrigste physische Ladeadresse aller `PT_LOAD`-Segmente (4-KiB-aligned abwärts).
    pub phys_load_start: u64,
    /// Höchste physische Ladeadresse aller `PT_LOAD`-Segmente (exklusiv, 4-KiB-aligned aufwärts).
    pub phys_load_end: u64,
    /// Niedrigste virtuelle Adresse aller `PT_LOAD`-Segmente (4-KiB-aligned abwärts).
    pub virt_load_start: u64,
    /// Anzahl der ladbaren `PT_LOAD`-Segmente.
    pub load_segments: usize,
    /// Größe der geladenen Daten in Bytes (`phys_load_end - phys_load_start`).
    pub total_mem_bytes: usize,
    /// `true`, wenn es sich um ein `ET_DYN`-Image handelt.
    pub is_pie: bool,
}

/// Fehler beim Parsen oder Validieren eines ELF64-Kernel-Images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elf64Error {
    ParseError(&'static str),
    NotElf64,
    NotLittleEndian,
    UnsupportedMachine,
    UnsupportedType,
    NoLoadSegments,
    InvalidSegmentBounds,
    AddressOverflow,
}

/// Ermittelt die physische Zieladresse eines `PT_LOAD`-Segments (`p_paddr`, Fallback `p_vaddr`).
#[inline]
const fn segment_phys_addr(paddr: u64, vaddr: u64) -> u64 {
    if paddr != 0 {
        paddr
    } else {
        vaddr
    }
}

/// Validiert `data` mit `xmas-elf` und liefert physischen Ladebereich sowie virtuellen Einstiegspunkt.
pub fn inspect_elf64(data: &[u8]) -> Result<Elf64Summary, Elf64Error> {
    let elf = ElfFile::new(data).map_err(Elf64Error::ParseError)?;
    let pt1 = &elf.header.pt1;
    if pt1.class() != Class::SixtyFour {
        return Err(Elf64Error::NotElf64);
    }
    if pt1.data() != Data::LittleEndian {
        return Err(Elf64Error::NotLittleEndian);
    }

    let pt2 = &elf.header.pt2;
    if pt2.machine().as_machine() != Machine::X86_64 {
        return Err(Elf64Error::UnsupportedMachine);
    }
    let is_pie = match pt2.type_().as_type() {
        Type::Executable => false,
        Type::SharedObject => true,
        _ => return Err(Elf64Error::UnsupportedType),
    };

    let mut min_paddr = u64::MAX;
    let mut max_paddr = 0u64;
    let mut min_vaddr = u64::MAX;
    let mut load_segments = 0usize;

    for ph in elf.program_iter() {
        if ph.get_type().map_err(Elf64Error::ParseError)? != PhType::Load {
            continue;
        }
        let (file_off, file_sz, mem_sz, vaddr, paddr_raw) = match ph {
            ProgramHeader::Ph64(h) => (
                h.offset,
                h.file_size,
                h.mem_size,
                h.virtual_addr,
                h.physical_addr,
            ),
            ProgramHeader::Ph32(_) => return Err(Elf64Error::NotElf64),
        };
        if file_sz > mem_sz {
            return Err(Elf64Error::InvalidSegmentBounds);
        }
        let file_end = file_off
            .checked_add(file_sz)
            .ok_or(Elf64Error::AddressOverflow)?;
        if file_end > data.len() as u64 {
            return Err(Elf64Error::InvalidSegmentBounds);
        }
        if mem_sz == 0 {
            continue;
        }
        let paddr = segment_phys_addr(paddr_raw, vaddr);
        let seg_pend = paddr
            .checked_add(mem_sz)
            .ok_or(Elf64Error::AddressOverflow)?;
        if paddr < min_paddr {
            min_paddr = paddr;
        }
        if seg_pend > max_paddr {
            max_paddr = seg_pend;
        }
        if vaddr < min_vaddr {
            min_vaddr = vaddr;
        }
        load_segments += 1;
    }

    if load_segments == 0 || min_paddr >= max_paddr {
        return Err(Elf64Error::NoLoadSegments);
    }

    let phys_load_start = min_paddr & !0xFFF;
    let phys_load_end = max_paddr
        .checked_add(0xFFF)
        .ok_or(Elf64Error::AddressOverflow)?
        & !0xFFF;
    let virt_load_start = min_vaddr & !0xFFF;
    let total_mem_bytes = usize::try_from(phys_load_end - phys_load_start)
        .map_err(|_| Elf64Error::AddressOverflow)?;

    Ok(Elf64Summary {
        entry_vaddr: pt2.entry_point(),
        phys_load_start,
        phys_load_end,
        virt_load_start,
        load_segments,
        total_mem_bytes,
        is_pie,
    })
}

/// Lädt alle `PT_LOAD`-Segmente eines validierten ELF64-Images an ihre physische Zieladresse
/// (`p_paddr + base_offset`, Fallback `p_vaddr + base_offset`).
///
/// Für `ET_EXEC` ist `base_offset = 0`; für `ET_DYN` gibt `base_offset` die Verschiebung
/// gegenüber `phys_load_start` an. `entry_vaddr` bleibt das virtuelle `e_entry + base_offset`.
///
/// # Safety
/// Der physische Zielbereich `[phys_load_start + base_offset, phys_load_end + base_offset)` muss
/// exklusiv alloziert, schreibbar und direkt im aktuellen Adressraum gemappt sein.
pub unsafe fn load_elf64_segments(
    data: &[u8],
    base_offset: u64,
) -> Result<Elf64Summary, Elf64Error> {
    let mut summary = inspect_elf64(data)?;
    let elf = ElfFile::new(data).map_err(Elf64Error::ParseError)?;

    let target_start = summary
        .phys_load_start
        .checked_add(base_offset)
        .ok_or(Elf64Error::AddressOverflow)?;
    let target_end = summary
        .phys_load_end
        .checked_add(base_offset)
        .ok_or(Elf64Error::AddressOverflow)?;
    // Auf 32-Bit-EFI müssen alle physischen Kernel-Segmente innerhalb von 4 GiB liegen.
    #[cfg(target_pointer_width = "32")]
    if target_end > u32::MAX as u64 {
        return Err(Elf64Error::AddressOverflow);
    }
    let _ = target_end;
    // Gesamten reservierten Bereich zuerst nullen (deckt alle `.bss`-Lücken ab).
    unsafe {
        core::ptr::write_bytes(target_start as usize as *mut u8, 0, summary.total_mem_bytes);
    }

    for ph in elf.program_iter() {
        if ph.get_type().map_err(Elf64Error::ParseError)? != PhType::Load {
            continue;
        }
        let (file_off, file_sz, mem_sz, vaddr, paddr_raw) = match ph {
            ProgramHeader::Ph64(h) => (
                usize::try_from(h.offset).map_err(|_| Elf64Error::AddressOverflow)?,
                usize::try_from(h.file_size).map_err(|_| Elf64Error::AddressOverflow)?,
                usize::try_from(h.mem_size).map_err(|_| Elf64Error::AddressOverflow)?,
                h.virtual_addr,
                h.physical_addr,
            ),
            ProgramHeader::Ph32(_) => return Err(Elf64Error::NotElf64),
        };
        if mem_sz == 0 || file_sz == 0 {
            continue;
        }
        let dst_addr = segment_phys_addr(paddr_raw, vaddr)
            .checked_add(base_offset)
            .ok_or(Elf64Error::AddressOverflow)?;
        #[cfg(target_pointer_width = "32")]
        if dst_addr
            .checked_add(file_sz as u64)
            .is_none_or(|e| e > u32::MAX as u64)
        {
            return Err(Elf64Error::AddressOverflow);
        }
        // SAFETY: `inspect_elf64` hat `file_off + file_sz <= data.len()` geprüft und
        // der Aufrufer garantiert die Gültigkeit des Zielbereichs.
        unsafe {
            core::ptr::copy_nonoverlapping(
                data.as_ptr().add(file_off),
                dst_addr as usize as *mut u8,
                file_sz,
            );
        }
    }

    summary.phys_load_start = target_start;
    summary.phys_load_end = target_end;
    summary.virt_load_start = summary.virt_load_start.wrapping_add(base_offset);
    summary.entry_vaddr = summary.entry_vaddr.wrapping_add(base_offset);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Baut ein minimales synthetisches `ELF64`-Executable (`ET_EXEC`, `EM_X86_64`)
    /// mit einem `PT_LOAD`-Segment (`p_vaddr`, `p_paddr`, `payload`, `memsz`).
    fn build_synthetic_elf64(
        entry_vaddr: u64,
        p_vaddr: u64,
        p_paddr: u64,
        payload: &[u8],
        memsz: u64,
    ) -> std::vec::Vec<u8> {
        let p_offset = 0x1000u64;
        let mut buf = std::vec![0u8; (p_offset as usize) + payload.len()];
        // ELF64-Header (64 Bytes)
        buf[0..4].copy_from_slice(b"\x7FELF");
        buf[4] = 2; // ELFCLASS64
        buf[5] = 1; // ELFDATA2LSB
        buf[6] = 1; // EV_CURRENT
        buf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        buf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
        buf[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version
        buf[24..32].copy_from_slice(&entry_vaddr.to_le_bytes()); // e_entry
        buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        buf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
        buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        buf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum

        // Program Header (56 Bytes ab Offset 64)
        let ph = &mut buf[64..120];
        ph[0..4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
        ph[4..8].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
        ph[8..16].copy_from_slice(&p_offset.to_le_bytes());
        ph[16..24].copy_from_slice(&p_vaddr.to_le_bytes());
        ph[24..32].copy_from_slice(&p_paddr.to_le_bytes());
        ph[32..40].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        ph[40..48].copy_from_slice(&memsz.to_le_bytes());
        ph[48..56].copy_from_slice(&4096u64.to_le_bytes());

        buf[p_offset as usize..].copy_from_slice(payload);
        buf
    }

    #[test]
    fn loads_higher_half_vaddr_at_low_paddr() {
        let entry = 0xFFFF_FFFF_8400_0000u64;
        let vaddr = 0xFFFF_FFFF_8400_0000u64;
        let paddr = 0x0400_0000u64;
        let payload = [0x90u8, 0xCC, 0x48, 0x89, 0xE5, 0xC3];
        let elf = build_synthetic_elf64(entry, vaddr, paddr, &payload, 8192);

        let summary = inspect_elf64(&elf).expect("Higher-Half ELF64 muss valide sein");
        assert_eq!(summary.entry_vaddr, entry);
        assert_eq!(summary.virt_load_start, vaddr);
        assert_eq!(summary.phys_load_start, paddr);
        assert_eq!(summary.phys_load_end, paddr + 8192);
        assert_eq!(summary.total_mem_bytes, 8192);
        assert_eq!(summary.load_segments, 1);
        assert!(!summary.is_pie);

        // Echtes Kopieren + `.bss`-Nullung in einen Host-Zielpuffer via `base_offset`.
        let mut target = std::vec![0xAAu8; 8192];
        let base_offset = (target.as_mut_ptr() as u64).wrapping_sub(paddr);
        let loaded = unsafe { load_elf64_segments(&elf, base_offset) }
            .expect("Higher-Half PT_LOAD Kopie muss gelingen");
        assert_eq!(loaded.phys_load_start, target.as_ptr() as u64);
        assert_eq!(&target[..payload.len()], &payload);
        assert!(
            target[payload.len()..].iter().all(|&b| b == 0),
            ".bss-Restbytes müssen genullt sein"
        );
    }
}
