//! `#![forbid(unsafe_code)]`-Verifier für signierte User-`ELF64`-Binaries (`PT_NOTE` `"SIG1"` + `"APP1"`).
//!
//! Implementiert die kryptografische und strukturelle Root-of-Trust gemäß
//! `docs/spec/PROCESS_IPC_SPEC.md` §3:
//! - Strikte Header- und `PT_LOAD`-Prüfung (`ET_EXEC` / statisches `ET_DYN`, kein `PT_INTERP`,
//!   `p_align >= 4096`, `p_offset % 4096 == p_vaddr % 4096`, Überlappungsfreiheit via `checked_add`,
//!   Adressfenster `0x0000_0000_0040_0000 ..= 0x0000_3FFF_FFFF_FFFF`, striktes **`W^X`**).
//! - Multi-Entry-Tabelle `NOTE_TYPE_APPLETS1` (`"APP1"`, bis zu 16 padding-freie `32-B`-`AppletEntry`s,
//!   jeder `entry_vaddr` in einem `PF_R | PF_X`-Segment; ohne `APP1` dient `e_entry` als Applet `0`).
//! - Kanonische Ed25519-Signaturprüfung `NOTE_TYPE_SIG1` (`"SIG1"`, `FerrumSigNote = 92 B`)
//!   über [`crate::ed25519::verify_strict_with`].

#![forbid(unsafe_code)]

use crate::ed25519::verify_strict_with;

pub use crate::elf_verify::{
    AppletEntry, FerrumSigDesc, ELF_SIG_DOMAIN, FERRUM_NOTE_NAME, MAX_APPLETS, MAX_LOAD_SEGMENTS,
    NOTE_TYPE_APPLETS1, NOTE_TYPE_SIG1, PF_R, PF_W, PF_X, USER_ELF_MAX_VADDR, USER_ELF_MIN_VADDR,
};

/// Standard-`key_id` für User-`ELF64`-Signaturen (`SIG1`).
pub const DEFAULT_USER_ELF_KEY_ID: u32 = 1;

/// Standard-User-Stack-Größe (`4 × 4 KiB = 16 KiB`), falls ein Applet `stack_pages == 0` angibt
/// oder kein `APP1`-Eintrag vorhanden ist.
pub const DEFAULT_USER_STACK_PAGES: u16 = 4;

const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PT_NOTE: u32 = 4;

const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 62;

/// Vollständige `PT_NOTE`-Struktur für `"SIG1"` (`92 Bytes`, 4-Byte-aligned, kein implizites Padding).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FerrumSigNote {
    pub namesz: u32,
    pub descsz: u32,
    pub note_type: u32,
    pub name: [u8; 8],
    pub desc: FerrumSigDesc,
}

const _: () = {
    assert!(core::mem::size_of::<FerrumSigDesc>() == 72);
    assert!(core::mem::size_of::<FerrumSigNote>() == 92);
    assert!(core::mem::offset_of!(FerrumSigNote, namesz) == 0);
    assert!(core::mem::offset_of!(FerrumSigNote, descsz) == 4);
    assert!(core::mem::offset_of!(FerrumSigNote, note_type) == 8);
    assert!(core::mem::offset_of!(FerrumSigNote, name) == 12);
    assert!(core::mem::offset_of!(FerrumSigNote, desc) == 20);

    assert!(core::mem::size_of::<AppletEntry>() == 32);
    assert!(core::mem::align_of::<AppletEntry>() == 8);
    assert!(core::mem::offset_of!(AppletEntry, name) == 0);
    assert!(core::mem::offset_of!(AppletEntry, entry_vaddr) == 16);
    assert!(core::mem::offset_of!(AppletEntry, required_caps) == 24);
    assert!(core::mem::offset_of!(AppletEntry, stack_pages) == 28);
    assert!(core::mem::offset_of!(AppletEntry, _pad) == 30);
};

/// Fehlerarten der strikten User-`ELF64`-Prüfung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserElfError {
    /// Datei zu kurz, falsche Magic, falsche Klasse/Endianness oder ungültige PHT.
    InvalidElf,
    /// Unzulässiger `e_type` (erforderlich: `ET_EXEC` oder statisches `ET_DYN`) oder `e_machine != EM_X86_64`.
    UnsupportedType,
    /// Dynamischer Linker (`PT_INTERP`) ist für FerrumOS-User-ELF64 unzulässig.
    InterpForbidden,
    /// `PT_LOAD`-Segment verletzt `W^X` (`PF_W | PF_X`).
    WritableExecutable,
    /// `PT_LOAD`-Alignment (`< 4096` oder `p_offset % 4096 != p_vaddr % 4096`) ungültig.
    BadAlignment,
    /// Virtueller Adressbereich liegt außerhalb `[0x0040_0000, 0x0000_3FFF_FFFF_FFFF]` oder ist leer.
    AddressOutOfBounds,
    /// Zwei `PT_LOAD`-Segmente überlappen sich im virtuellen Adressraum.
    SegmentOverlap,
    /// Datei-/Segmentgrenzen überschreiten die Eingabelänge oder laufen über (`checked_add`).
    Overflow,
    /// Zu viele `PT_LOAD`-Segmente (`> MAX_LOAD_SEGMENTS`) oder `APP1`-Einträge (`> MAX_APPLETS`).
    TooManyEntries,
    /// `e_entry` oder ein `AppletEntry.entry_vaddr` liegt nicht in einem `PF_R | PF_X`-Segment.
    InvalidEntryPoint,
    /// Defektes `PT_NOTE`-Format, ungültige `SIG1`-Version oder Nicht-Null-Padding in `AppletEntry`.
    InvalidNote,
    /// Pflicht-Signatur `NOTE_TYPE_SIG1` fehlt.
    MissingSignature,
    /// `desc.key_id` stimmt nicht mit `expected_key_id` überein.
    KeyIdMismatch,
    /// Kryptografische Ed25519-Prüfung gegen `trusted_pubkey` fehlgeschlagen.
    InvalidSignature,
}

impl UserElfError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidElf => "invalid ELF64 header or program header table",
            Self::UnsupportedType => "unsupported ELF type or architecture",
            Self::InterpForbidden => "PT_INTERP forbidden (static ELF64 only)",
            Self::WritableExecutable => "W^X violation (PF_W | PF_X)",
            Self::BadAlignment => "invalid PT_LOAD alignment or page offset",
            Self::AddressOutOfBounds => "segment address outside user lower-half window",
            Self::SegmentOverlap => "overlapping PT_LOAD segments",
            Self::Overflow => "segment offset/size overflow or out of file bounds",
            Self::TooManyEntries => "too many PT_LOAD segments or applets",
            Self::InvalidEntryPoint => "entry point outside PF_R|PF_X segment",
            Self::InvalidNote => "malformed FERRUM PT_NOTE or non-zero padding",
            Self::MissingSignature => "missing FERRUM SIG1 signature note",
            Self::KeyIdMismatch => "SIG1 key_id mismatch",
            Self::InvalidSignature => "Ed25519 signature verification failed",
        }
    }
}

/// Validiertes `PT_LOAD`-Segment eines User-`ELF64`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserLoadSegment {
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_flags: u32,
    pub p_align: u64,
}

impl UserLoadSegment {
    /// `true`, wenn das Segment beschreibbar ist (`.data`/`.bss`, pro Prozess kopiert).
    #[inline]
    pub const fn is_writable(&self) -> bool {
        (self.p_flags & PF_W) != 0
    }

    /// `true`, wenn das Segment ausführbar ist (`.text`, RO geteilt).
    #[inline]
    pub const fn is_executable(&self) -> bool {
        (self.p_flags & PF_X) != 0
    }
}

/// Ergebnis einer erfolgreichen, kryptografisch geprüften User-`ELF64`-Validierung.
#[derive(Clone, Copy, Debug)]
pub struct VerifiedElfPlan {
    pub e_type: u16,
    pub e_entry: u64,
    pub segments: [UserLoadSegment; MAX_LOAD_SEGMENTS],
    pub segment_count: usize,
    pub applets: [AppletEntry; MAX_APPLETS],
    pub applet_count: usize,
    pub has_applets_note: bool,
    pub sig_desc: FerrumSigDesc,
}

impl VerifiedElfPlan {
    /// Leerer, vollständig initialisierter Plan ohne uninitialisierte Niche-Bytes.
    pub const fn empty() -> Self {
        Self {
            e_type: 0,
            e_entry: 0,
            segments: [UserLoadSegment {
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
            has_applets_note: false,
            sig_desc: FerrumSigDesc {
                version: 0,
                flags: 0,
                key_id: 0,
                signature: [0; 64],
            },
        }
    }

    /// Setzt alle Metadaten explizit zurück (sicher nach `alloc_zeroed`).
    pub fn reset(&mut self) {
        self.e_type = 0;
        self.e_entry = 0;
        self.segment_count = 0;
        self.applet_count = 0;
        self.has_applets_note = false;
        self.sig_desc = FerrumSigDesc {
            version: 0,
            flags: 0,
            key_id: 0,
            signature: [0; 64],
        };
    }

    /// Slice der validierten `PT_LOAD`-Segmente.
    #[inline]
    pub fn segments(&self) -> &[UserLoadSegment] {
        &self.segments[..self.segment_count]
    }

    /// Slice der validierten Applets (enthält mindestens 1 Eintrag — ohne `APP1` das Default-Applet `0`).
    #[inline]
    pub fn applets(&self) -> &[AppletEntry] {
        &self.applets[..self.applet_count]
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

fn addr_in_rx_segment(addr: u64, segs: &[UserLoadSegment]) -> bool {
    segs.iter().any(|s| {
        if (s.p_flags & (PF_R | PF_X)) != (PF_R | PF_X) {
            return false;
        }
        let Some(end) = s.p_vaddr.checked_add(s.p_memsz) else {
            return false;
        };
        addr >= s.p_vaddr && addr < end
    })
}

fn parse_sig_desc(desc: &[u8]) -> Result<FerrumSigDesc, UserElfError> {
    if desc.len() != 72 {
        return Err(UserElfError::InvalidNote);
    }
    let version = read_u16_le(desc, 0).ok_or(UserElfError::InvalidNote)?;
    let flags = read_u16_le(desc, 2).ok_or(UserElfError::InvalidNote)?;
    let key_id = read_u32_le(desc, 4).ok_or(UserElfError::InvalidNote)?;
    if version != 1 {
        return Err(UserElfError::InvalidNote);
    }
    let mut signature = [0u8; 64];
    signature.copy_from_slice(&desc[8..72]);
    Ok(FerrumSigDesc {
        version,
        flags,
        key_id,
        signature,
    })
}

fn parse_applet_entry(b: &[u8]) -> Result<AppletEntry, UserElfError> {
    if b.len() < 32 {
        return Err(UserElfError::InvalidNote);
    }
    let mut name = [0u8; 16];
    name.copy_from_slice(&b[0..16]);
    let entry_vaddr = read_u64_le(b, 16).ok_or(UserElfError::InvalidNote)?;
    let required_caps = read_u32_le(b, 24).ok_or(UserElfError::InvalidNote)?;
    let stack_pages = read_u16_le(b, 28).ok_or(UserElfError::InvalidNote)?;
    let pad = read_u16_le(b, 30).ok_or(UserElfError::InvalidNote)?;
    if pad != 0 {
        return Err(UserElfError::InvalidNote);
    }
    Ok(AppletEntry {
        name,
        entry_vaddr,
        required_caps,
        stack_pages,
        _pad: 0,
    })
}

/// Validiert ein signiertes User-`ELF64` in-place in `out` (stack-schonend für den `16-KiB`-Kernel-Stack!).
pub fn verify_user_elf64_into(
    elf_bytes: &[u8],
    trusted_pubkey: &[u8; 32],
    expected_key_id: u32,
    out: &mut VerifiedElfPlan,
) -> Result<(), UserElfError> {
    out.reset();
    if elf_bytes.len() < 64 || &elf_bytes[0..4] != b"\x7FELF" {
        return Err(UserElfError::InvalidElf);
    }
    // EI_CLASS = 2 (ELF64), EI_DATA = 1 (Little-Endian).
    if elf_bytes[4] != 2 || elf_bytes[5] != 1 {
        return Err(UserElfError::InvalidElf);
    }
    let e_type = read_u16_le(elf_bytes, 16).ok_or(UserElfError::InvalidElf)?;
    if e_type != ET_EXEC && e_type != ET_DYN {
        return Err(UserElfError::UnsupportedType);
    }
    let e_machine = read_u16_le(elf_bytes, 18).ok_or(UserElfError::InvalidElf)?;
    if e_machine != EM_X86_64 {
        return Err(UserElfError::UnsupportedType);
    }
    let e_entry = read_u64_le(elf_bytes, 24).ok_or(UserElfError::InvalidElf)?;
    let e_phoff = read_u64_le(elf_bytes, 32).ok_or(UserElfError::InvalidElf)?;
    let e_phentsize = read_u16_le(elf_bytes, 54).ok_or(UserElfError::InvalidElf)? as usize;
    let e_phnum = read_u16_le(elf_bytes, 56).ok_or(UserElfError::InvalidElf)? as usize;

    if e_phentsize < 56 || e_phnum == 0 {
        return Err(UserElfError::InvalidElf);
    }
    let ph_bytes = e_phentsize
        .checked_mul(e_phnum)
        .ok_or(UserElfError::Overflow)?;
    let ph_start = usize::try_from(e_phoff).map_err(|_| UserElfError::Overflow)?;
    let ph_end = ph_start
        .checked_add(ph_bytes)
        .ok_or(UserElfError::Overflow)?;
    if ph_end > elf_bytes.len() {
        return Err(UserElfError::InvalidElf);
    }

    let mut seg_count = 0usize;
    let mut applet_count = 0usize;
    let mut has_applets_note = false;
    let mut sig_desc: Option<FerrumSigDesc> = None;

    for i in 0..e_phnum {
        let base = ph_start
            .checked_add(i.checked_mul(e_phentsize).ok_or(UserElfError::Overflow)?)
            .ok_or(UserElfError::Overflow)?;
        let p_type = read_u32_le(elf_bytes, base).ok_or(UserElfError::InvalidElf)?;
        let p_flags = read_u32_le(elf_bytes, base + 4).ok_or(UserElfError::InvalidElf)?;
        let p_offset = read_u64_le(elf_bytes, base + 8).ok_or(UserElfError::InvalidElf)?;
        let p_vaddr = read_u64_le(elf_bytes, base + 16).ok_or(UserElfError::InvalidElf)?;
        let p_filesz = read_u64_le(elf_bytes, base + 32).ok_or(UserElfError::InvalidElf)?;
        let p_memsz = read_u64_le(elf_bytes, base + 40).ok_or(UserElfError::InvalidElf)?;
        let p_align = read_u64_le(elf_bytes, base + 48).ok_or(UserElfError::InvalidElf)?;

        match p_type {
            PT_INTERP => return Err(UserElfError::InterpForbidden),
            PT_LOAD => {
                if seg_count >= MAX_LOAD_SEGMENTS {
                    return Err(UserElfError::TooManyEntries);
                }
                if (p_flags & (PF_W | PF_X)) == (PF_W | PF_X) {
                    return Err(UserElfError::WritableExecutable);
                }
                if p_filesz > p_memsz {
                    return Err(UserElfError::Overflow);
                }
                let f_end = p_offset
                    .checked_add(p_filesz)
                    .ok_or(UserElfError::Overflow)?;
                if f_end > elf_bytes.len() as u64 {
                    return Err(UserElfError::Overflow);
                }
                if p_align < 4096 || (p_offset % 4096) != (p_vaddr % 4096) {
                    return Err(UserElfError::BadAlignment);
                }
                let v_end = p_vaddr.checked_add(p_memsz).ok_or(UserElfError::Overflow)?;
                if p_memsz == 0 || p_vaddr < USER_ELF_MIN_VADDR || v_end > USER_ELF_MAX_VADDR + 1 {
                    return Err(UserElfError::AddressOutOfBounds);
                }
                // Seiten-Überlappungsprüfung (4-KiB-Seiten dürfen nicht zwischen Segmenten kollidieren).
                let page_start = p_vaddr & !0xFFF;
                let page_end = v_end.checked_add(0xFFF).ok_or(UserElfError::Overflow)? & !0xFFF;
                for existing in &out.segments[..seg_count] {
                    let e_start = existing.p_vaddr & !0xFFF;
                    let e_vend = existing
                        .p_vaddr
                        .checked_add(existing.p_memsz)
                        .ok_or(UserElfError::Overflow)?;
                    let e_end = e_vend.checked_add(0xFFF).ok_or(UserElfError::Overflow)? & !0xFFF;
                    if page_start < e_end && e_start < page_end {
                        return Err(UserElfError::SegmentOverlap);
                    }
                }
                out.segments[seg_count] = UserLoadSegment {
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
                let n_start = usize::try_from(p_offset).map_err(|_| UserElfError::Overflow)?;
                let n_len = usize::try_from(p_filesz).map_err(|_| UserElfError::Overflow)?;
                let n_end = n_start.checked_add(n_len).ok_or(UserElfError::Overflow)?;
                if n_end > elf_bytes.len() {
                    return Err(UserElfError::InvalidNote);
                }
                let mut cur = n_start;
                while cur < n_end {
                    let namesz =
                        read_u32_le(elf_bytes, cur).ok_or(UserElfError::InvalidNote)? as usize;
                    let descsz =
                        read_u32_le(elf_bytes, cur + 4).ok_or(UserElfError::InvalidNote)? as usize;
                    let note_type =
                        read_u32_le(elf_bytes, cur + 8).ok_or(UserElfError::InvalidNote)?;
                    let name_start = cur.checked_add(12).ok_or(UserElfError::Overflow)?;
                    let name_padded = align_up_4(namesz).ok_or(UserElfError::Overflow)?;
                    let desc_start = name_start
                        .checked_add(name_padded)
                        .ok_or(UserElfError::Overflow)?;
                    let desc_padded = align_up_4(descsz).ok_or(UserElfError::Overflow)?;
                    let next = desc_start
                        .checked_add(desc_padded)
                        .ok_or(UserElfError::Overflow)?;
                    let name_end = name_start
                        .checked_add(namesz)
                        .ok_or(UserElfError::Overflow)?;
                    let desc_end = desc_start
                        .checked_add(descsz)
                        .ok_or(UserElfError::Overflow)?;
                    if next > n_end || name_end > n_end || desc_end > n_end {
                        return Err(UserElfError::InvalidNote);
                    }
                    let name = &elf_bytes[name_start..name_end];
                    let desc = &elf_bytes[desc_start..desc_end];
                    if name == FERRUM_NOTE_NAME.as_slice() {
                        match note_type {
                            NOTE_TYPE_SIG1 => {
                                sig_desc = Some(parse_sig_desc(desc)?);
                            }
                            NOTE_TYPE_APPLETS1 => {
                                has_applets_note = true;
                                if descsz == 0 || descsz % 32 != 0 {
                                    return Err(UserElfError::InvalidNote);
                                }
                                let cnt = descsz / 32;
                                if cnt > MAX_APPLETS {
                                    return Err(UserElfError::TooManyEntries);
                                }
                                for ai in 0..cnt {
                                    out.applets[ai] = parse_applet_entry(&desc[ai * 32..])?;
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
    if seg_count == 0 || !addr_in_rx_segment(e_entry, seg_slice) {
        return Err(UserElfError::InvalidEntryPoint);
    }

    if has_applets_note {
        for app in &out.applets[..applet_count] {
            if !addr_in_rx_segment(app.entry_vaddr, seg_slice) {
                return Err(UserElfError::InvalidEntryPoint);
            }
        }
    }

    let desc = sig_desc.ok_or(UserElfError::MissingSignature)?;
    if desc.key_id != expected_key_id {
        return Err(UserElfError::KeyIdMismatch);
    }

    // Kanonische Ed25519-Signaturprüfung gemäß `docs/spec/PROCESS_IPC_SPEC.md` §3.2.
    let sig_ok = verify_strict_with(
        trusted_pubkey,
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
                hasher.update(&elf_bytes[off..off + len]);
            }
        },
        &desc.signature,
    );
    if !sig_ok {
        return Err(UserElfError::InvalidSignature);
    }

    // Ohne `APP1`-Note dient `e_entry` als Default-Applet `0` (`"main"`).
    if !has_applets_note {
        let mut name = [0u8; 16];
        name[..4].copy_from_slice(b"main");
        out.applets[0] = AppletEntry {
            name,
            entry_vaddr: e_entry,
            required_caps: 0,
            stack_pages: DEFAULT_USER_STACK_PAGES,
            _pad: 0,
        };
        applet_count = 1;
    }

    out.e_type = e_type;
    out.e_entry = e_entry;
    out.segment_count = seg_count;
    out.applet_count = applet_count;
    out.has_applets_note = has_applets_note;
    out.sig_desc = desc;
    Ok(())
}

/// Validiert ein signiertes User-`ELF64` und liefert den geprüften [`VerifiedElfPlan`].
pub fn verify_user_elf64(
    elf_bytes: &[u8],
    trusted_pubkey: &[u8; 32],
    expected_key_id: u32,
) -> Result<VerifiedElfPlan, UserElfError> {
    let mut plan = VerifiedElfPlan::empty();
    verify_user_elf64_into(elf_bytes, trusted_pubkey, expected_key_id, &mut plan)?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ed25519::sign_for_test_bytes;
    use core::mem::{align_of, offset_of, size_of};

    fn make_applet(name_str: &str, entry: u64, caps: u32, stack_pages: u16) -> AppletEntry {
        let mut name = [0u8; 16];
        let b = name_str.as_bytes();
        name[..b.len()].copy_from_slice(b);
        AppletEntry {
            name,
            entry_vaddr: entry,
            required_caps: caps,
            stack_pages,
            _pad: 0,
        }
    }

    struct SynthSeg<'a> {
        vaddr: u64,
        file_off: u64,
        flags: u32,
        memsz: u64,
        data: &'a [u8],
    }

    fn build_signed_elf(
        seed: &[u8; 32],
        key_id: u32,
        e_entry: u64,
        segs: &[SynthSeg<'_>],
        applets: Option<&[AppletEntry]>,
        add_interp: bool,
    ) -> ([u8; 32], Vec<u8>) {
        // Berechne kanonische Signatur.
        let mut msg = Vec::new();
        msg.extend_from_slice(ELF_SIG_DOMAIN);
        msg.extend_from_slice(&e_entry.to_le_bytes());
        msg.extend_from_slice(&1u16.to_le_bytes()); // version
        msg.extend_from_slice(&1u16.to_le_bytes()); // flags
        msg.extend_from_slice(&key_id.to_le_bytes());
        if let Some(apps) = applets {
            msg.extend_from_slice(&(apps.len() as u32).to_le_bytes());
            for a in apps {
                msg.extend_from_slice(&a.to_le_bytes());
            }
        }
        for s in segs {
            msg.extend_from_slice(&s.vaddr.to_le_bytes());
            msg.extend_from_slice(&s.memsz.to_le_bytes());
            msg.extend_from_slice(&(s.data.len() as u64).to_le_bytes());
            msg.extend_from_slice(&s.flags.to_le_bytes());
            msg.extend_from_slice(&4096u64.to_le_bytes());
            msg.extend_from_slice(s.data);
        }
        let (pubkey, sig) = sign_for_test_bytes(seed, &msg);

        let mut max_end = 0x1000usize;
        for s in segs {
            let end = (s.file_off as usize) + s.data.len();
            if end > max_end {
                max_end = end;
            }
        }
        let note_off = (max_end + 0xFFF) & !0xFFF;
        let mut buf = vec![0u8; note_off];
        for s in segs {
            let off = s.file_off as usize;
            buf[off..off + s.data.len()].copy_from_slice(s.data);
        }

        // PT_NOTE anhängen
        if let Some(apps) = applets {
            let descsz = (apps.len() * 32) as u32;
            buf.extend_from_slice(&8u32.to_le_bytes());
            buf.extend_from_slice(&descsz.to_le_bytes());
            buf.extend_from_slice(&NOTE_TYPE_APPLETS1.to_le_bytes());
            buf.extend_from_slice(&FERRUM_NOTE_NAME);
            for a in apps {
                buf.extend_from_slice(&a.to_le_bytes());
            }
        }
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&72u32.to_le_bytes());
        buf.extend_from_slice(&NOTE_TYPE_SIG1.to_le_bytes());
        buf.extend_from_slice(&FERRUM_NOTE_NAME);
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&key_id.to_le_bytes());
        buf.extend_from_slice(&sig);
        let note_len = (buf.len() - note_off) as u64;

        // ELF64-Header + PHT
        let phnum = segs.len() + 1 + usize::from(add_interp);
        buf[0..4].copy_from_slice(b"\x7FELF");
        buf[4] = 2;
        buf[5] = 1;
        buf[6] = 1;
        buf[16..18].copy_from_slice(&ET_EXEC.to_le_bytes());
        buf[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&e_entry.to_le_bytes());
        buf[32..40].copy_from_slice(&64u64.to_le_bytes());
        buf[52..54].copy_from_slice(&64u16.to_le_bytes());
        buf[54..56].copy_from_slice(&56u16.to_le_bytes());
        buf[56..58].copy_from_slice(&(phnum as u16).to_le_bytes());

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
        for (i, s) in segs.iter().enumerate() {
            write_ph(
                &mut buf,
                i,
                PT_LOAD,
                s.flags,
                s.file_off,
                s.vaddr,
                s.data.len() as u64,
                s.memsz,
                4096,
            );
        }
        let mut next_idx = segs.len();
        write_ph(
            &mut buf,
            next_idx,
            PT_NOTE,
            PF_R,
            note_off as u64,
            0,
            note_len,
            0,
            4,
        );
        next_idx += 1;
        if add_interp {
            write_ph(&mut buf, next_idx, PT_INTERP, PF_R, 0x1000, 0, 4, 0, 1);
        }
        (pubkey, buf)
    }

    #[test]
    fn applet_entry_and_sig_note_layouts_are_padding_free() {
        assert_eq!(size_of::<AppletEntry>(), 32);
        assert_eq!(align_of::<AppletEntry>(), 8);
        assert_eq!(offset_of!(AppletEntry, name), 0);
        assert_eq!(offset_of!(AppletEntry, entry_vaddr), 16);
        assert_eq!(offset_of!(AppletEntry, required_caps), 24);
        assert_eq!(offset_of!(AppletEntry, stack_pages), 28);
        assert_eq!(offset_of!(AppletEntry, _pad), 30);

        assert_eq!(size_of::<FerrumSigDesc>(), 72);
        assert_eq!(offset_of!(FerrumSigDesc, version), 0);
        assert_eq!(offset_of!(FerrumSigDesc, flags), 2);
        assert_eq!(offset_of!(FerrumSigDesc, key_id), 4);
        assert_eq!(offset_of!(FerrumSigDesc, signature), 8);

        assert_eq!(size_of::<FerrumSigNote>(), 92);
        assert_eq!(offset_of!(FerrumSigNote, namesz), 0);
        assert_eq!(offset_of!(FerrumSigNote, descsz), 4);
        assert_eq!(offset_of!(FerrumSigNote, note_type), 8);
        assert_eq!(offset_of!(FerrumSigNote, name), 12);
        assert_eq!(offset_of!(FerrumSigNote, desc), 20);
    }

    #[test]
    fn accepts_valid_signed_multi_applet_elf_and_rejects_tamper() {
        let seed = [0xA5u8; 32];
        let text = [0x90u8, 0xC3, 0x90, 0x90, 0xC3];
        let rodata = [0xDEu8, 0xAD, 0xBE, 0xEF];
        let data = [0x11u8, 0x22, 0x33, 0x44];
        let segs = [
            SynthSeg {
                vaddr: 0x0040_1000,
                file_off: 0x1000,
                flags: PF_R | PF_X,
                memsz: 4096,
                data: &text,
            },
            SynthSeg {
                vaddr: 0x0040_2000,
                file_off: 0x2000,
                flags: PF_R,
                memsz: 4096,
                data: &rodata,
            },
            SynthSeg {
                vaddr: 0x0040_3000,
                file_off: 0x3000,
                flags: PF_R | PF_W,
                memsz: 8192,
                data: &data,
            },
        ];
        let applets = [
            make_applet("mem", 0x0040_1000, 0x03, 4),
            make_applet("date", 0x0040_1004, 0x05, 4),
        ];

        let (pubkey, valid_elf) =
            build_signed_elf(&seed, 1, 0x0040_1000, &segs, Some(&applets), false);

        // 1. Gültiges Multi-Applet-Binary -> Ok
        let plan = verify_user_elf64(&valid_elf, &pubkey, 1).expect("valid multi-applet ELF");
        assert_eq!(plan.segment_count, 3);
        assert_eq!(plan.applet_count, 2);
        assert!(plan.has_applets_note);
        assert_eq!(plan.applets()[0].name_str(), "mem");
        assert_eq!(plan.applets()[1].name_str(), "date");

        // 2. Falsche key_id -> KeyIdMismatch
        assert_eq!(
            verify_user_elf64(&valid_elf, &pubkey, 99).unwrap_err(),
            UserElfError::KeyIdMismatch
        );

        // 3. 1-Bit-Flip in .text -> InvalidSignature
        let mut t1 = valid_elf.clone();
        t1[0x1000] ^= 0x01;
        assert_eq!(
            verify_user_elf64(&t1, &pubkey, 1).unwrap_err(),
            UserElfError::InvalidSignature
        );

        // 4. 1-Bit-Flip in .data -> InvalidSignature
        let mut t2 = valid_elf.clone();
        t2[0x3002] ^= 0x80;
        assert_eq!(
            verify_user_elf64(&t2, &pubkey, 1).unwrap_err(),
            UserElfError::InvalidSignature
        );

        // 5. 1-Bit-Flip in p_flags (PF_R|PF_X -> PF_X? Nein: PF_R auf .rodata -> PF_R|PF_W) -> InvalidSignature
        let mut t3 = valid_elf.clone();
        let ro_ph = 64 + 56;
        t3[ro_ph + 4..ro_ph + 8].copy_from_slice(&(PF_R | PF_W).to_le_bytes());
        assert_eq!(
            verify_user_elf64(&t3, &pubkey, 1).unwrap_err(),
            UserElfError::InvalidSignature
        );

        // 6. 1-Bit-Flip in AppletEntry (required_caps) -> InvalidSignature
        let mut t4 = valid_elf.clone();
        let note_off = 0x4000usize;
        t4[note_off + 20 + 24] ^= 0x04;
        assert_eq!(
            verify_user_elf64(&t4, &pubkey, 1).unwrap_err(),
            UserElfError::InvalidSignature
        );

        // 7. PF_W | PF_X Segment -> WritableExecutable
        let rwx_segs = [SynthSeg {
            vaddr: 0x0040_1000,
            file_off: 0x1000,
            flags: PF_R | PF_W | PF_X,
            memsz: 4096,
            data: &text,
        }];
        let (_, rwx_elf) = build_signed_elf(&seed, 1, 0x0040_1000, &rwx_segs, None, false);
        assert_eq!(
            verify_user_elf64(&rwx_elf, &pubkey, 1).unwrap_err(),
            UserElfError::WritableExecutable
        );

        // 8. p_vaddr < 0x0040_0000 -> AddressOutOfBounds
        let low_segs = [SynthSeg {
            vaddr: 0x003F_F000,
            file_off: 0x1000,
            flags: PF_R | PF_X,
            memsz: 4096,
            data: &text,
        }];
        let (_, low_elf) = build_signed_elf(&seed, 1, 0x003F_F000, &low_segs, None, false);
        assert_eq!(
            verify_user_elf64(&low_elf, &pubkey, 1).unwrap_err(),
            UserElfError::AddressOutOfBounds
        );

        // 9. p_vaddr >= 0x0000_4000_0000_0000 -> AddressOutOfBounds
        let high_segs = [SynthSeg {
            vaddr: 0x0000_4000_0000_0000,
            file_off: 0x1000,
            flags: PF_R | PF_X,
            memsz: 4096,
            data: &text,
        }];
        let (_, high_elf) =
            build_signed_elf(&seed, 1, 0x0000_4000_0000_0000, &high_segs, None, false);
        assert_eq!(
            verify_user_elf64(&high_elf, &pubkey, 1).unwrap_err(),
            UserElfError::AddressOutOfBounds
        );

        // 10. AppletEntry.entry_vaddr in .rodata bzw. .data statt .text -> InvalidEntryPoint
        let bad_app_ro = [make_applet("bad", 0x0040_2000, 0, 4)];
        let (_, bad_ro_elf) =
            build_signed_elf(&seed, 1, 0x0040_1000, &segs, Some(&bad_app_ro), false);
        assert_eq!(
            verify_user_elf64(&bad_ro_elf, &pubkey, 1).unwrap_err(),
            UserElfError::InvalidEntryPoint
        );
        let bad_app_rw = [make_applet("bad2", 0x0040_3000, 0, 4)];
        let (_, bad_rw_elf) =
            build_signed_elf(&seed, 1, 0x0040_1000, &segs, Some(&bad_app_rw), false);
        assert_eq!(
            verify_user_elf64(&bad_rw_elf, &pubkey, 1).unwrap_err(),
            UserElfError::InvalidEntryPoint
        );

        // 11. u64::MAX-Überlauf in p_vaddr + p_memsz und p_offset + p_filesz -> Err ohne Panic!
        let mut ovf_v = valid_elf.clone();
        ovf_v[64 + 40..64 + 48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(
            verify_user_elf64(&ovf_v, &pubkey, 1).unwrap_err(),
            UserElfError::Overflow
        );
        let mut ovf_f = valid_elf.clone();
        ovf_f[64 + 8..64 + 16].copy_from_slice(&(u64::MAX - 2).to_le_bytes());
        assert_eq!(
            verify_user_elf64(&ovf_f, &pubkey, 1).unwrap_err(),
            UserElfError::Overflow
        );

        // 12. PT_INTERP abgelehnt
        let (_, interp_elf) = build_signed_elf(&seed, 1, 0x0040_1000, &segs, None, true);
        assert_eq!(
            verify_user_elf64(&interp_elf, &pubkey, 1).unwrap_err(),
            UserElfError::InterpForbidden
        );

        // 13. Ohne APP1 dient e_entry automatisch als Default-Applet 0 ("main")
        let (_, no_app_elf) = build_signed_elf(&seed, 1, 0x0040_1000, &segs, None, false);
        let no_app_plan = verify_user_elf64(&no_app_elf, &pubkey, 1).expect("no-APP1 ELF valid");
        assert!(!no_app_plan.has_applets_note);
        assert_eq!(no_app_plan.applet_count, 1);
        assert_eq!(no_app_plan.applets()[0].name_str(), "main");
        assert_eq!(no_app_plan.applets()[0].entry_vaddr, 0x0040_1000);
    }
}
