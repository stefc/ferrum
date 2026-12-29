//! `#![forbid(unsafe_code)]`-Verifizierer für statische `ELF64`-Binaries & `PT_NOTE`-Signaturen
//! gemäß `docs/spec/PROCESS_IPC_SPEC.md` §3 (M10-Phase-6-Inspektor & M11-`sys_elf_verify`-Vorläufer).
//!
//! Prüft ohne Heap-Allokation und ohne `unsafe`:
//! - `ELF64`-Header (`\x7FELF`, `ELFCLASS64`, `ELFDATA2LSB`, `EM_X86_64`, `ET_EXEC`/`ET_DYN`),
//! - Abwesenheit von `PT_INTERP`,
//! - `PT_LOAD`-Alignment (`>= 4096`, `p_offset % 4096 == p_vaddr % 4096`), Bounds (`checked_add`),
//!   Lower-Half-Grenzen (`0x0040_0000 ..= 0x0000_3FFF_FFFF_FFFF`), Nicht-Überlappung und **`W^X`**,
//! - `PT_NOTE`-Einträge mit Owner `"FERRUM\0\0"`: `SIG1` (User-ELF64), `APP1` (`32-B`-`AppletEntry`
//!   ohne implizites Padding) und `FRSI` (Kernel-Note),
//! - kanonische Ed25519-Signaturprüfung via [`crate::ed25519::verify_strict_with`].

#![forbid(unsafe_code)]

use crate::ed25519::verify_strict_with;

/// Domain-Separator für kanonisches Hashing signierter User-ELF64-Images.
pub const ELF_SIG_DOMAIN: &[u8] = b"ferrum-elf64-v1\0";

/// Owner-Name aller FerrumOS-`PT_NOTE`-Einträge (8 Bytes, NUL-aufgefüllt).
pub const FERRUM_NOTE_NAME: [u8; 8] = *b"FERRUM\0\0";

/// `PT_NOTE`-Typ für User-ELF64-Ed25519-Signatur (`"SIG1"`).
pub const NOTE_TYPE_SIG1: u32 = 0x5349_4731;
/// `PT_NOTE`-Typ für Multi-Applet-Entry-Tabelle (`"APP1"`).
pub const NOTE_TYPE_APPLETS1: u32 = 0x4150_5031;
/// `PT_NOTE`-Typ für Kernel-ELF64-Signaturnote (`"FRSI"`).
pub const NOTE_TYPE_KERNEL_SIG: u32 = 0x4652_5349;

/// Zulässiger Lower-Half-Adressbereich für statische User-ELF64-Images.
pub const USER_ELF_MIN_VADDR: u64 = 0x0000_0000_0040_0000;
pub const USER_ELF_MAX_VADDR: u64 = 0x0000_3FFF_FFFF_FFFF;

pub const MAX_LOAD_SEGMENTS: usize = 16;
pub const MAX_APPLETS: usize = 32;

// ELF64-Konstanten.
const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PT_NOTE: u32 = 4;

pub const PF_X: u32 = 1 << 0;
pub const PF_W: u32 = 1 << 1;
pub const PF_R: u32 = 1 << 2;

const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 62;

/// Validierungs- und Signaturfehler des ELF64-Verifizierers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfVerifyError {
    TooShort,
    BadMagic,
    BadClassOrEndian,
    BadType,
    BadMachine,
    HasInterp,
    BadProgramHeaderTable,
    TooManyLoadSegments,
    BadSegmentBounds,
    BadSegmentAlignment,
    BadSegmentRange,
    SegmentOverlap,
    WxViolation,
    BadEntryPoint,
    BadNoteFormat,
    TooManyApplets,
    BadAppletEntry,
    MissingSignature,
    BadSignatureVersion,
    InvalidSignature,
}

impl ElfVerifyError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TooShort => "file too short",
            Self::BadMagic => "invalid ELF magic",
            Self::BadClassOrEndian => "not ELF64 little-endian",
            Self::BadType => "unsupported e_type (need ET_EXEC/ET_DYN)",
            Self::BadMachine => "unsupported e_machine (need EM_X86_64)",
            Self::HasInterp => "PT_INTERP forbidden (static ELF64 only)",
            Self::BadProgramHeaderTable => "invalid program header table",
            Self::TooManyLoadSegments => "too many PT_LOAD segments",
            Self::BadSegmentBounds => "segment exceeds file bounds or overflow",
            Self::BadSegmentAlignment => "segment alignment/page offset invalid",
            Self::BadSegmentRange => "segment outside allowed lower-half range",
            Self::SegmentOverlap => "overlapping PT_LOAD segments",
            Self::WxViolation => "W^X violation (PF_W | PF_X)",
            Self::BadEntryPoint => "entry point outside executable PT_LOAD",
            Self::BadNoteFormat => "malformed FERRUM PT_NOTE",
            Self::TooManyApplets => "too many APP1 applets",
            Self::BadAppletEntry => "applet entry outside executable PT_LOAD or nonzero pad",
            Self::MissingSignature => "missing FERRUM SIG1 note",
            Self::BadSignatureVersion => "unsupported SIG1 version",
            Self::InvalidSignature => "Ed25519 signature verification failed",
        }
    }
}

/// Geparstes `PT_LOAD`-Segment (alle Felder Little-Endian).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ElfLoadSegment {
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_flags: u32,
    pub p_align: u64,
}

/// Dekodierte `FerrumSigDesc` aus `NOTE_TYPE_SIG1` bzw. `NOTE_TYPE_KERNEL_SIG` (`72 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FerrumSigDesc {
    pub version: u16,
    pub flags: u16,
    pub key_id: u32,
    pub signature: [u8; 64],
}

/// Padding-freier Eintrag der `NOTE_TYPE_APPLETS1`-Tabelle (`32 B`, `align_of == 8`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppletEntry {
    pub name: [u8; 16],
    pub entry_vaddr: u64,
    pub required_caps: u32,
    pub stack_pages: u16,
    pub _pad: u16,
}

const _: () = {
    assert!(core::mem::size_of::<FerrumSigDesc>() == 72);
    assert!(core::mem::size_of::<AppletEntry>() == 32);
    assert!(core::mem::align_of::<AppletEntry>() == 8);
    assert!(core::mem::offset_of!(AppletEntry, name) == 0);
    assert!(core::mem::offset_of!(AppletEntry, entry_vaddr) == 16);
    assert!(core::mem::offset_of!(AppletEntry, required_caps) == 24);
    assert!(core::mem::offset_of!(AppletEntry, stack_pages) == 28);
    assert!(core::mem::offset_of!(AppletEntry, _pad) == 30);
};

impl AppletEntry {
    /// Gibt den NUL-terminierten Namen als UTF-8-Slice zurück.
    pub fn name_str(&self) -> &str {
        let len = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.name.len());
        core::str::from_utf8(&self.name[..len]).unwrap_or("?")
    }

    /// Serialisiert den Eintrag explizit padding-frei in 32 Little-Endian-Bytes.
    pub fn to_le_bytes(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[0..16].copy_from_slice(&self.name);
        out[16..24].copy_from_slice(&self.entry_vaddr.to_le_bytes());
        out[24..28].copy_from_slice(&self.required_caps.to_le_bytes());
        out[28..30].copy_from_slice(&self.stack_pages.to_le_bytes());
        out[30..32].copy_from_slice(&self._pad.to_le_bytes());
        out
    }

    fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 32 {
            return None;
        }
        let mut name = [0u8; 16];
        name.copy_from_slice(&b[0..16]);
        let entry_vaddr = read_u64_le(b, 16)?;
        let required_caps = read_u32_le(b, 24)?;
        let stack_pages = read_u16_le(b, 28)?;
        let pad = read_u16_le(b, 30)?;
        Some(Self {
            name,
            entry_vaddr,
            required_caps,
            stack_pages,
            _pad: pad,
        })
    }
}

/// Vollständiger, alloc-freier Bericht einer `ELF64`-Prüfung.
#[derive(Clone, Copy, Debug)]
pub struct VerifiedElfReport {
    pub e_type: u16,
    pub e_entry: u64,
    pub segments: [ElfLoadSegment; MAX_LOAD_SEGMENTS],
    pub segment_count: usize,
    pub applets: [AppletEntry; MAX_APPLETS],
    pub applet_count: usize,
    pub has_sig1: bool,
    pub sig1: Option<FerrumSigDesc>,
    pub has_kernel_frsi: bool,
    pub kernel_frsi_key_id: u32,
    pub signature_valid: bool,
    pub wx_clean: bool,
}

impl VerifiedElfReport {
    /// Leerer, vollständig initialisierter Bericht (ohne uninitialisierte Niche-Bytes).
    pub const fn empty() -> Self {
        Self {
            e_type: 0,
            e_entry: 0,
            segments: [ElfLoadSegment {
                p_offset: 0,
                p_vaddr: 0,
                p_filesz: 0,
                p_memsz: 0,
                p_flags: 0,
                p_align: 0,
            }; MAX_LOAD_SEGMENTS],
            segment_count: 0,
            applets: [AppletEntry {
                name: [0; 16],
                entry_vaddr: 0,
                required_caps: 0,
                stack_pages: 0,
                _pad: 0,
            }; MAX_APPLETS],
            applet_count: 0,
            has_sig1: false,
            sig1: None,
            has_kernel_frsi: false,
            kernel_frsi_key_id: 0,
            signature_valid: false,
            wx_clean: false,
        }
    }

    /// Setzt alle Felder explizit zurück (sicher nach `alloc_zeroed` / Niche-Falle!).
    pub fn reset(&mut self) {
        self.e_type = 0;
        self.e_entry = 0;
        self.segment_count = 0;
        self.applet_count = 0;
        self.has_sig1 = false;
        self.sig1 = None;
        self.has_kernel_frsi = false;
        self.kernel_frsi_key_id = 0;
        self.signature_valid = false;
        self.wx_clean = false;
    }
}

#[inline]
fn read_u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

#[inline]
fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn read_u64_le(b: &[u8], off: usize) -> Option<u64> {
    let s = b.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

#[inline]
fn align_up_4(v: usize) -> Option<usize> {
    v.checked_add(3).map(|x| x & !3)
}

fn addr_in_exec_segment(addr: u64, segs: &[ElfLoadSegment]) -> bool {
    segs.iter().any(|s| {
        if (s.p_flags & PF_X) == 0 {
            return false;
        }
        let Some(end) = s.p_vaddr.checked_add(s.p_memsz) else {
            return false;
        };
        addr >= s.p_vaddr && addr < end
    })
}

fn parse_sig_desc(desc: &[u8]) -> Result<FerrumSigDesc, ElfVerifyError> {
    if desc.len() != 72 {
        return Err(ElfVerifyError::BadNoteFormat);
    }
    let version = read_u16_le(desc, 0).ok_or(ElfVerifyError::BadNoteFormat)?;
    let flags = read_u16_le(desc, 2).ok_or(ElfVerifyError::BadNoteFormat)?;
    let key_id = read_u32_le(desc, 4).ok_or(ElfVerifyError::BadNoteFormat)?;
    let mut signature = [0u8; 64];
    signature.copy_from_slice(&desc[8..72]);
    if version != 1 {
        return Err(ElfVerifyError::BadSignatureVersion);
    }
    Ok(FerrumSigDesc {
        version,
        flags,
        key_id,
        signature,
    })
}

/// Parst und validiert ein statisches `ELF64`-Image in-place in `out` (schont den `16-KiB`-Stack!).
pub fn verify_elf64_into(
    elf: &[u8],
    pubkey: &[u8; 32],
    require_sig: bool,
    out: &mut VerifiedElfReport,
) -> Result<(), ElfVerifyError> {
    out.reset();
    if elf.len() < 64 {
        return Err(ElfVerifyError::TooShort);
    }
    if &elf[0..4] != b"\x7FELF" {
        return Err(ElfVerifyError::BadMagic);
    }
    // EI_CLASS = 2 (ELF64), EI_DATA = 1 (LSB).
    if elf[4] != 2 || elf[5] != 1 {
        return Err(ElfVerifyError::BadClassOrEndian);
    }
    let e_type = read_u16_le(elf, 16).ok_or(ElfVerifyError::TooShort)?;
    if e_type != ET_EXEC && e_type != ET_DYN {
        return Err(ElfVerifyError::BadType);
    }
    let e_machine = read_u16_le(elf, 18).ok_or(ElfVerifyError::TooShort)?;
    if e_machine != EM_X86_64 {
        return Err(ElfVerifyError::BadMachine);
    }
    let e_entry = read_u64_le(elf, 24).ok_or(ElfVerifyError::TooShort)?;
    let e_phoff = read_u64_le(elf, 32).ok_or(ElfVerifyError::TooShort)?;
    let e_phentsize = read_u16_le(elf, 54).ok_or(ElfVerifyError::TooShort)? as usize;
    let e_phnum = read_u16_le(elf, 56).ok_or(ElfVerifyError::TooShort)? as usize;

    if e_phentsize < 56 || e_phnum == 0 {
        return Err(ElfVerifyError::BadProgramHeaderTable);
    }
    let ph_bytes = e_phentsize
        .checked_mul(e_phnum)
        .ok_or(ElfVerifyError::BadProgramHeaderTable)?;
    let ph_start = usize::try_from(e_phoff).map_err(|_| ElfVerifyError::BadProgramHeaderTable)?;
    let ph_end = ph_start
        .checked_add(ph_bytes)
        .ok_or(ElfVerifyError::BadProgramHeaderTable)?;
    if ph_end > elf.len() {
        return Err(ElfVerifyError::BadProgramHeaderTable);
    }

    let mut seg_count = 0usize;
    let mut applet_count = 0usize;
    let mut has_applets_note = false;
    let mut sig1: Option<FerrumSigDesc> = None;
    let mut has_kernel_frsi = false;
    let mut kernel_frsi_key_id = 0u32;

    for i in 0..e_phnum {
        let base = ph_start
            .checked_add(
                i.checked_mul(e_phentsize)
                    .ok_or(ElfVerifyError::BadProgramHeaderTable)?,
            )
            .ok_or(ElfVerifyError::BadProgramHeaderTable)?;
        let p_type = read_u32_le(elf, base).ok_or(ElfVerifyError::BadProgramHeaderTable)?;
        let p_flags = read_u32_le(elf, base + 4).ok_or(ElfVerifyError::BadProgramHeaderTable)?;
        let p_offset = read_u64_le(elf, base + 8).ok_or(ElfVerifyError::BadProgramHeaderTable)?;
        let p_vaddr = read_u64_le(elf, base + 16).ok_or(ElfVerifyError::BadProgramHeaderTable)?;
        let p_filesz = read_u64_le(elf, base + 32).ok_or(ElfVerifyError::BadProgramHeaderTable)?;
        let p_memsz = read_u64_le(elf, base + 40).ok_or(ElfVerifyError::BadProgramHeaderTable)?;
        let p_align = read_u64_le(elf, base + 48).ok_or(ElfVerifyError::BadProgramHeaderTable)?;

        match p_type {
            PT_INTERP => return Err(ElfVerifyError::HasInterp),
            PT_LOAD => {
                if seg_count >= MAX_LOAD_SEGMENTS {
                    return Err(ElfVerifyError::TooManyLoadSegments);
                }
                if (p_flags & (PF_W | PF_X)) == (PF_W | PF_X) {
                    return Err(ElfVerifyError::WxViolation);
                }
                if p_filesz > p_memsz {
                    return Err(ElfVerifyError::BadSegmentBounds);
                }
                let f_end = p_offset
                    .checked_add(p_filesz)
                    .ok_or(ElfVerifyError::BadSegmentBounds)?;
                if f_end > elf.len() as u64 {
                    return Err(ElfVerifyError::BadSegmentBounds);
                }
                if p_align < 4096 || (p_offset % 4096) != (p_vaddr % 4096) {
                    return Err(ElfVerifyError::BadSegmentAlignment);
                }
                let v_end = p_vaddr
                    .checked_add(p_memsz)
                    .ok_or(ElfVerifyError::BadSegmentRange)?;
                if p_vaddr < USER_ELF_MIN_VADDR || v_end > USER_ELF_MAX_VADDR || p_memsz == 0 {
                    return Err(ElfVerifyError::BadSegmentRange);
                }
                for existing in &out.segments[..seg_count] {
                    let e_end = existing
                        .p_vaddr
                        .checked_add(existing.p_memsz)
                        .ok_or(ElfVerifyError::BadSegmentRange)?;
                    if p_vaddr < e_end && existing.p_vaddr < v_end {
                        return Err(ElfVerifyError::SegmentOverlap);
                    }
                }
                out.segments[seg_count] = ElfLoadSegment {
                    p_offset,
                    p_vaddr,
                    p_filesz,
                    p_memsz,
                    p_flags,
                    p_align,
                };
                seg_count += 1;
            }
            PT_NOTE => {
                let n_start =
                    usize::try_from(p_offset).map_err(|_| ElfVerifyError::BadNoteFormat)?;
                let n_len = usize::try_from(p_filesz).map_err(|_| ElfVerifyError::BadNoteFormat)?;
                let n_end = n_start
                    .checked_add(n_len)
                    .ok_or(ElfVerifyError::BadNoteFormat)?;
                if n_end > elf.len() {
                    return Err(ElfVerifyError::BadNoteFormat);
                }
                let mut cur = n_start;
                while cur < n_end {
                    let namesz =
                        read_u32_le(elf, cur).ok_or(ElfVerifyError::BadNoteFormat)? as usize;
                    let descsz =
                        read_u32_le(elf, cur + 4).ok_or(ElfVerifyError::BadNoteFormat)? as usize;
                    let note_type =
                        read_u32_le(elf, cur + 8).ok_or(ElfVerifyError::BadNoteFormat)?;
                    let name_start = cur.checked_add(12).ok_or(ElfVerifyError::BadNoteFormat)?;
                    let name_padded = align_up_4(namesz).ok_or(ElfVerifyError::BadNoteFormat)?;
                    let desc_start = name_start
                        .checked_add(name_padded)
                        .ok_or(ElfVerifyError::BadNoteFormat)?;
                    let desc_padded = align_up_4(descsz).ok_or(ElfVerifyError::BadNoteFormat)?;
                    let next = desc_start
                        .checked_add(desc_padded)
                        .ok_or(ElfVerifyError::BadNoteFormat)?;
                    if next > n_end || name_start + namesz > n_end || desc_start + descsz > n_end {
                        return Err(ElfVerifyError::BadNoteFormat);
                    }
                    let name = &elf[name_start..name_start + namesz];
                    let desc = &elf[desc_start..desc_start + descsz];
                    if name == FERRUM_NOTE_NAME.as_slice() {
                        match note_type {
                            NOTE_TYPE_SIG1 => {
                                sig1 = Some(parse_sig_desc(desc)?);
                            }
                            NOTE_TYPE_KERNEL_SIG => {
                                has_kernel_frsi = true;
                                if desc.len() >= 8 {
                                    kernel_frsi_key_id = read_u32_le(desc, 4).unwrap_or(0);
                                }
                            }
                            NOTE_TYPE_APPLETS1 => {
                                has_applets_note = true;
                                if descsz == 0 || descsz % 32 != 0 {
                                    return Err(ElfVerifyError::BadNoteFormat);
                                }
                                let cnt = descsz / 32;
                                if cnt > MAX_APPLETS {
                                    return Err(ElfVerifyError::TooManyApplets);
                                }
                                for ai in 0..cnt {
                                    let entry = AppletEntry::from_le_bytes(&desc[ai * 32..])
                                        .ok_or(ElfVerifyError::BadNoteFormat)?;
                                    if entry._pad != 0 {
                                        return Err(ElfVerifyError::BadAppletEntry);
                                    }
                                    out.applets[ai] = entry;
                                }
                                applet_count = cnt;
                            }
                            _ => {}
                        }
                    }
                    cur = next;
                }
            }
            _ => {}
        }
    }

    let seg_slice = &out.segments[..seg_count];
    if seg_count == 0 || !addr_in_exec_segment(e_entry, seg_slice) {
        return Err(ElfVerifyError::BadEntryPoint);
    }
    for app in &out.applets[..applet_count] {
        if !addr_in_exec_segment(app.entry_vaddr, seg_slice) {
            return Err(ElfVerifyError::BadAppletEntry);
        }
    }

    let signature_valid = if let Some(desc) = sig1 {
        let ok = verify_strict_with(
            pubkey,
            |hasher| {
                hasher.update(ELF_SIG_DOMAIN);
                hasher.update(&e_entry.to_le_bytes());
                hasher.update(&desc.version.to_le_bytes());
                hasher.update(&desc.flags.to_le_bytes());
                hasher.update(&desc.key_id.to_le_bytes());
                if has_applets_note {
                    hasher.update(&(applet_count as u32).to_le_bytes());
                    for app in &out.applets[..applet_count] {
                        hasher.update(&app.to_le_bytes());
                    }
                }
                for s in seg_slice {
                    hasher.update(&s.p_vaddr.to_le_bytes());
                    hasher.update(&s.p_memsz.to_le_bytes());
                    hasher.update(&s.p_filesz.to_le_bytes());
                    hasher.update(&s.p_flags.to_le_bytes());
                    hasher.update(&s.p_align.to_le_bytes());
                    let off = s.p_offset as usize;
                    let len = s.p_filesz as usize;
                    hasher.update(&elf[off..off + len]);
                }
            },
            &desc.signature,
        );
        if !ok {
            return Err(ElfVerifyError::InvalidSignature);
        }
        true
    } else if require_sig {
        return Err(ElfVerifyError::MissingSignature);
    } else {
        false
    };

    out.e_type = e_type;
    out.e_entry = e_entry;
    out.segment_count = seg_count;
    out.applet_count = applet_count;
    out.has_sig1 = sig1.is_some();
    out.sig1 = sig1;
    out.has_kernel_frsi = has_kernel_frsi;
    out.kernel_frsi_key_id = kernel_frsi_key_id;
    out.signature_valid = signature_valid;
    out.wx_clean = true;
    Ok(())
}

/// Parst und validiert ein statisches `ELF64`-Image (Komfort-Wrapper um [`verify_elf64_into`]).
pub fn verify_elf64(
    elf: &[u8],
    pubkey: &[u8; 32],
    require_sig: bool,
) -> Result<VerifiedElfReport, ElfVerifyError> {
    let mut rep = VerifiedElfReport::empty();
    verify_elf64_into(elf, pubkey, require_sig, &mut rep)?;
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ed25519::sign_for_test_bytes;

    fn build_synthetic_elf(
        text_bytes: &[u8],
        text_flags: u32,
        data_bytes: &[u8],
        applets: &[AppletEntry],
        sig_desc: Option<FerrumSigDesc>,
    ) -> Vec<u8> {
        let mut buf = vec![0u8; 0x3000];
        // Text @ file 0x1000, vaddr 0x401000
        buf[0x1000..0x1000 + text_bytes.len()].copy_from_slice(text_bytes);
        // Data @ file 0x2000, vaddr 0x402000
        buf[0x2000..0x2000 + data_bytes.len()].copy_from_slice(data_bytes);

        // PT_NOTE ab 0x3000 anhängen.
        let note_off = buf.len() as u64;
        if !applets.is_empty() {
            let descsz = (applets.len() * 32) as u32;
            buf.extend_from_slice(&8u32.to_le_bytes());
            buf.extend_from_slice(&descsz.to_le_bytes());
            buf.extend_from_slice(&NOTE_TYPE_APPLETS1.to_le_bytes());
            buf.extend_from_slice(&FERRUM_NOTE_NAME);
            for a in applets {
                buf.extend_from_slice(&a.to_le_bytes());
            }
        }
        if let Some(sd) = sig_desc {
            buf.extend_from_slice(&8u32.to_le_bytes());
            buf.extend_from_slice(&72u32.to_le_bytes());
            buf.extend_from_slice(&NOTE_TYPE_SIG1.to_le_bytes());
            buf.extend_from_slice(&FERRUM_NOTE_NAME);
            buf.extend_from_slice(&sd.version.to_le_bytes());
            buf.extend_from_slice(&sd.flags.to_le_bytes());
            buf.extend_from_slice(&sd.key_id.to_le_bytes());
            buf.extend_from_slice(&sd.signature);
        }
        let note_len = buf.len() as u64 - note_off;

        // ELF64-Header
        buf[0..4].copy_from_slice(b"\x7FELF");
        buf[4] = 2; // ELF64
        buf[5] = 1; // LE
        buf[6] = 1;
        buf[16..18].copy_from_slice(&ET_EXEC.to_le_bytes());
        buf[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&0x0040_1000u64.to_le_bytes()); // e_entry
        buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        buf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
        buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        let phnum: u16 = if note_len > 0 { 3 } else { 2 };
        buf[56..58].copy_from_slice(&phnum.to_le_bytes());

        let write_ph = |dst: &mut [u8],
                        idx: usize,
                        pt: u32,
                        flags: u32,
                        off: u64,
                        va: u64,
                        fsz: u64,
                        msz: u64,
                        al: u64| {
            let b = 64 + idx * 56;
            dst[b..b + 4].copy_from_slice(&pt.to_le_bytes());
            dst[b + 4..b + 8].copy_from_slice(&flags.to_le_bytes());
            dst[b + 8..b + 16].copy_from_slice(&off.to_le_bytes());
            dst[b + 16..b + 24].copy_from_slice(&va.to_le_bytes());
            dst[b + 24..b + 32].copy_from_slice(&va.to_le_bytes());
            dst[b + 32..b + 40].copy_from_slice(&fsz.to_le_bytes());
            dst[b + 40..b + 48].copy_from_slice(&msz.to_le_bytes());
            dst[b + 48..b + 56].copy_from_slice(&al.to_le_bytes());
        };
        write_ph(
            &mut buf,
            0,
            PT_LOAD,
            text_flags,
            0x1000,
            0x0040_1000,
            text_bytes.len() as u64,
            4096,
            4096,
        );
        write_ph(
            &mut buf,
            1,
            PT_LOAD,
            PF_R | PF_W,
            0x2000,
            0x0040_2000,
            data_bytes.len() as u64,
            4096,
            4096,
        );
        if note_len > 0 {
            write_ph(&mut buf, 2, PT_NOTE, PF_R, note_off, 0, note_len, 0, 4);
        }
        buf
    }

    #[test]
    fn elf_verifier_accepts_valid_signed_multi_applet_elf_and_rejects_rwx_or_tampered_bytes() {
        let seed = [0x42u8; 32];
        let text = [0x90u8, 0x90, 0xC3, 0xCC, 0xC3];
        let data = [0x11u8, 0x22, 0x33, 0x44];
        let mut n0 = [0u8; 16];
        n0[..3].copy_from_slice(b"mem");
        let mut n1 = [0u8; 16];
        n1[..4].copy_from_slice(b"date");
        let applets = [
            AppletEntry {
                name: n0,
                entry_vaddr: 0x0040_1000,
                required_caps: 0x03,
                stack_pages: 4,
                _pad: 0,
            },
            AppletEntry {
                name: n1,
                entry_vaddr: 0x0040_1004,
                required_caps: 0x05,
                stack_pages: 4,
                _pad: 0,
            },
        ];

        // Kanonischen Hash-Input signieren.
        let mut msg = Vec::new();
        msg.extend_from_slice(ELF_SIG_DOMAIN);
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes()); // e_entry
        msg.extend_from_slice(&1u16.to_le_bytes()); // version
        msg.extend_from_slice(&1u16.to_le_bytes()); // flags
        msg.extend_from_slice(&7u32.to_le_bytes()); // key_id
        msg.extend_from_slice(&(applets.len() as u32).to_le_bytes());
        for a in &applets {
            msg.extend_from_slice(&a.to_le_bytes());
        }
        // Segment 0 (.text)
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&(text.len() as u64).to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_X).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&text);
        // Segment 1 (.data)
        msg.extend_from_slice(&0x0040_2000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&(data.len() as u64).to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_W).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&data);

        let (pubkey, signature) = sign_for_test_bytes(&seed, &msg);
        let sig_desc = FerrumSigDesc {
            version: 1,
            flags: 1,
            key_id: 7,
            signature,
        };

        let valid_elf = build_synthetic_elf(&text, PF_R | PF_X, &data, &applets, Some(sig_desc));
        let rep = verify_elf64(&valid_elf, &pubkey, true).expect("valid signed multi-applet ELF");
        assert!(rep.signature_valid);
        assert!(rep.wx_clean);
        assert_eq!(rep.segment_count, 2);
        assert_eq!(rep.applet_count, 2);
        assert_eq!(rep.applets[0].name_str(), "mem");
        assert_eq!(rep.applets[1].name_str(), "date");

        // 1-Bit-Manipulation in .text -> InvalidSignature.
        let mut tampered = valid_elf.clone();
        tampered[0x1001] ^= 0x01;
        assert_eq!(
            verify_elf64(&tampered, &pubkey, true).unwrap_err(),
            ElfVerifyError::InvalidSignature
        );

        // W^X-Verstoß (PF_R | PF_W | PF_X) -> WxViolation.
        let rwx = build_synthetic_elf(&text, PF_R | PF_W | PF_X, &data, &applets, Some(sig_desc));
        assert_eq!(
            verify_elf64(&rwx, &pubkey, true).unwrap_err(),
            ElfVerifyError::WxViolation
        );

        // Segment-Überlappung prüfen (page-aligned, damit Alignment-Check passiert).
        let mut overlap = valid_elf.clone();
        let ph1 = 64 + 56;
        overlap[ph1 + 16..ph1 + 24].copy_from_slice(&0x0040_1000u64.to_le_bytes());
        assert_eq!(
            verify_elf64(&overlap, &pubkey, false).unwrap_err(),
            ElfVerifyError::SegmentOverlap
        );

        // Integer-Overflow in p_offset + p_filesz prüfen.
        let mut ovf = valid_elf.clone();
        ovf[64 + 8..64 + 16].copy_from_slice(&(u64::MAX - 2).to_le_bytes());
        assert_eq!(
            verify_elf64(&ovf, &pubkey, false).unwrap_err(),
            ElfVerifyError::BadSegmentBounds
        );

        // Nicht-Null-Padding in AppletEntry ablehnen.
        let mut bad_apps = applets;
        bad_apps[0]._pad = 1;
        let bad_pad = build_synthetic_elf(&text, PF_R | PF_X, &data, &bad_apps, None);
        assert_eq!(
            verify_elf64(&bad_pad, &pubkey, false).unwrap_err(),
            ElfVerifyError::BadAppletEntry
        );
    }
}
