//! ELF64-Kernel-Loader auf Basis der `#![no_std]`-Crate `xmas-elf`.
//!
//! Validiert Header (`ELF64`, `Little-Endian`, `EM_X86_64`, `ET_EXEC`/`ET_DYN`),
//! berechnet den zusammenhängenden physischen Adressbereich aller `PT_LOAD`-Segmente
//! und kopiert sie an ihre Ladeadresse (inkl. `.bss`-Nullung).

use xmas_elf::header::{Class, Data, Machine, Type};
use xmas_elf::program::{ProgramHeader, Type as PhType};
use xmas_elf::ElfFile;

/// Beschreibung eines erfolgreich validierten ELF64-Kernel-Images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elf64Summary {
    /// Einstiegspunkt (`e_entry`).
    pub entry_addr: u64,
    /// Niedrigste physische Adresse aller `PT_LOAD`-Segmente (4-KiB-aligned abwärts).
    pub load_start: u64,
    /// Höchste physische Adresse aller `PT_LOAD`-Segmente (exklusiv, 4-KiB-aligned aufwärts).
    pub load_end: u64,
    /// Anzahl der ladbaren `PT_LOAD`-Segmente.
    pub load_segments: usize,
    /// Größe der geladenen Daten in Bytes (`load_end - load_start`).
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

/// Validiert `data` mit `xmas-elf` und liefert Ladebereich sowie Einstiegspunkt.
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

    let mut min_addr = u64::MAX;
    let mut max_addr = 0u64;
    let mut load_segments = 0usize;

    for ph in elf.program_iter() {
        if ph.get_type().map_err(Elf64Error::ParseError)? != PhType::Load {
            continue;
        }
        let (file_off, file_sz, mem_sz, vaddr) = match ph {
            ProgramHeader::Ph64(h) => (h.offset, h.file_size, h.mem_size, h.virtual_addr),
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
        let seg_end = vaddr
            .checked_add(mem_sz)
            .ok_or(Elf64Error::AddressOverflow)?;
        if vaddr < min_addr {
            min_addr = vaddr;
        }
        if seg_end > max_addr {
            max_addr = seg_end;
        }
        load_segments += 1;
    }

    if load_segments == 0 || min_addr >= max_addr {
        return Err(Elf64Error::NoLoadSegments);
    }

    let load_start = min_addr & !0xFFF;
    let load_end = max_addr
        .checked_add(0xFFF)
        .ok_or(Elf64Error::AddressOverflow)?
        & !0xFFF;
    let total_mem_bytes =
        usize::try_from(load_end - load_start).map_err(|_| Elf64Error::AddressOverflow)?;

    Ok(Elf64Summary {
        entry_addr: pt2.entry_point(),
        load_start,
        load_end,
        load_segments,
        total_mem_bytes,
        is_pie,
    })
}

/// Lädt alle `PT_LOAD`-Segmente eines validierten ELF64-Images in den Speicher,
/// wobei `base_offset` zu den Segment- und Einstiegsadressen addiert wird
/// (für `ET_EXEC` = `0`, für `ET_DYN` die allozierte Zielbasis).
///
/// # Safety
/// Der Zielbereich `[load_start + base_offset, load_end + base_offset)` muss
/// exklusiv alloziert, schreibbar und direkt im aktuellen Adressraum gemappt sein.
pub unsafe fn load_elf64_segments(
    data: &[u8],
    base_offset: u64,
) -> Result<Elf64Summary, Elf64Error> {
    let mut summary = inspect_elf64(data)?;
    let elf = ElfFile::new(data).map_err(Elf64Error::ParseError)?;

    let target_start = summary
        .load_start
        .checked_add(base_offset)
        .ok_or(Elf64Error::AddressOverflow)?;
    let target_end = summary
        .load_end
        .checked_add(base_offset)
        .ok_or(Elf64Error::AddressOverflow)?;
    // Auf 32-Bit-EFI müssen alle Kernel-Segmente innerhalb des 4-GiB-Identity-Mappings liegen.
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
        let (file_off, file_sz, mem_sz, vaddr) = match ph {
            ProgramHeader::Ph64(h) => (
                usize::try_from(h.offset).map_err(|_| Elf64Error::AddressOverflow)?,
                usize::try_from(h.file_size).map_err(|_| Elf64Error::AddressOverflow)?,
                usize::try_from(h.mem_size).map_err(|_| Elf64Error::AddressOverflow)?,
                h.virtual_addr,
            ),
            ProgramHeader::Ph32(_) => return Err(Elf64Error::NotElf64),
        };
        if mem_sz == 0 || file_sz == 0 {
            continue;
        }
        let dst_addr = vaddr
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

    summary.load_start = target_start;
    summary.load_end = summary
        .load_end
        .checked_add(base_offset)
        .ok_or(Elf64Error::AddressOverflow)?;
    summary.entry_addr = summary
        .entry_addr
        .checked_add(base_offset)
        .ok_or(Elf64Error::AddressOverflow)?;
    Ok(summary)
}
