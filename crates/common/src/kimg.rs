//! `#![no_std]`-Container-Format und Raw-LZ4-Block-Dekomprimierer für Kernel-Images.
//!
//! Unterstützt drei Varianten beim Laden aus der FAT32-ESP (`kernel.<modell>`):
//! - **Signiert & komprimiert (`FRLZ4K\0\x02`):** 88-Byte-Header (Little-Endian) inkl.
//!   `KernelTargetId` und 64-Byte-Ed25519-Signatur (RFC 8032) + Raw-LZ4-Block.
//!   Verifikation erfolgt zwingend **vor** der Dekomprimierung (*Verify-before-Decompress*).
//! - **Legacy-Komprimiert (`FRLZ4K\0\x01`):** 24-Byte-Header + Raw-LZ4-Block (nur mit
//!   explizitem `allow_unsigned_fallback`).
//! - **Unkomprimiert (`\x7FELF`):** Direkter Fallback-Pfad (nur mit explizitem
//!   `allow_unsigned_fallback`).
//!
//! Komplett ohne Heap-Allokation und ohne `unsafe`.

use crate::ed25519;
use crate::HardwareTarget;

/// Magische Signatur und Versionskennung für Legacy-Container (`FRLZ4K v1`).
pub const FERRUM_KERNEL_MAGIC: [u8; 8] = *b"FRLZ4K\x00\x01";

/// Magische Signatur und Versionskennung für Ed25519-signierte Container (`FRLZ4K v2`).
pub const FERRUM_KERNEL_MAGIC_V2: [u8; 8] = *b"FRLZ4K\x00\x02";

/// Feste Größe von [`FerrumKernelHeader`] (`v1`) in Bytes.
pub const FERRUM_KERNEL_HEADER_SIZE: usize = 24;

/// Feste Größe von [`FerrumKernelHeaderV2`] (`v2`) in Bytes.
pub const FERRUM_KERNEL_HEADER_V2_SIZE: usize = 88;

/// Domain-Separator für die Ed25519-Signatur über `DOMAIN || header[0..24] || payload`.
pub const FERRUM_KERNEL_SIGN_DOMAIN: &[u8] = b"FerrumOS-Kernel-v2\x00";

/// Obere Sicherheitsgrenze für die entpackte ELF64-Größe (32 MiB).
pub const MAX_KERNEL_RAW_BYTES: usize = 32 * 1024 * 1024;

/// Modellbindung eines signierten `FRLZ4K v2`-Kernel-Containers (`flags & 0xFF`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelTargetId {
    /// Nicht modellgebunden (nur für generische Host-Tests / Fallback).
    Any = 0,
    /// MacBook 13" Polycarbonate (`kernel.a1181`, Core 2 Duo).
    A1181 = 1,
    /// MacBook Pro 13" Unibody (`kernel.a1278`, Ivy Bridge / Sandy Bridge).
    A1278 = 2,
    /// MacBook Pro 13" Retina Late 2012 / Early 2013 (`kernel.a1425`).
    A1425 = 3,
    /// MacBook Pro 13" Retina Late 2013 – Early 2015 (`kernel.a1502`).
    A1502 = 4,
}

impl KernelTargetId {
    /// Parst den 8-Bit-Target-Code aus dem `flags`-Feld des `v2`-Headers.
    pub const fn from_u8(val: u8) -> Option<Self> {
        match val {
            0 => Some(Self::Any),
            1 => Some(Self::A1181),
            2 => Some(Self::A1278),
            3 => Some(Self::A1425),
            4 => Some(Self::A1502),
            _ => None,
        }
    }

    /// Mappt ein erkanntes [`HardwareTarget`] auf die erwartete [`KernelTargetId`].
    ///
    /// `A1708` fällt dokumentiert auf `A1278` zurück, bis ein eigener Kernel-Target
    /// existiert.
    pub const fn from_hardware_target(target: HardwareTarget) -> Self {
        match target {
            HardwareTarget::A1181 => Self::A1181,
            HardwareTarget::A1278 => Self::A1278,
            HardwareTarget::A1425 => Self::A1425,
            HardwareTarget::A1502 => Self::A1502,
            HardwareTarget::A1708 => Self::A1278,
        }
    }

    /// Kurzer Modellbezeichner für Logs und Konsolenausgaben.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::A1181 => "a1181",
            Self::A1278 => "a1278",
            Self::A1425 => "a1425",
            Self::A1502 => "a1502",
        }
    }
}

/// Kopfzeile eines komprimierten Legacy-Kernel-Containers (`v1`, 24 Bytes, Little-Endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FerrumKernelHeader {
    /// Exakte Größe des entpackten ELF64 in Bytes (`1..=MAX_KERNEL_RAW_BYTES`).
    pub uncompressed_size: u32,
    /// Exakte Größe des folgenden Raw-LZ4-Blocks in Bytes.
    pub compressed_size: u32,
    /// IEEE-802.3-CRC-32 des entpackten ELF64.
    pub uncompressed_crc32: u32,
    /// Reservierte Flags (`0` in Formatversion 1).
    pub flags: u32,
}

/// Kopfzeile eines Ed25519-signierten Kernel-Containers (`v2`, 88 Bytes, Little-Endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FerrumKernelHeaderV2 {
    /// Exakte Größe des entpackten ELF64 in Bytes (`1..=MAX_KERNEL_RAW_BYTES`).
    pub uncompressed_size: u32,
    /// Exakte Größe des folgenden Raw-LZ4-Blocks in Bytes.
    pub compressed_size: u32,
    /// IEEE-802.3-CRC-32 des entpackten ELF64 (Hardware-Bitflip-Check).
    pub uncompressed_crc32: u32,
    /// Flags (`Bits 0..7` = [`KernelTargetId`], `Bits 8..31` = `0`).
    pub flags: u32,
    /// Geprüfte Modellbindung.
    pub target_id: KernelTargetId,
    /// 64-Byte-Ed25519-Signatur (`R || S` gemäß RFC 8032).
    pub signature: [u8; 64],
}

/// Erkanntes Kernel-Image-Format auf der ESP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelImageKind {
    /// Ed25519-signierter LZ4-Container (`FRLZ4K\0\x02`).
    Lz4V2(FerrumKernelHeaderV2),
    /// Unsignierter Legacy-LZ4-Container (`FRLZ4K\0\x01`).
    Lz4(FerrumKernelHeader),
    /// Unkomprimiertes ELF64-Image (`\x7FELF`).
    RawElf64,
}

/// Fehler beim Prüfen oder Entpacken eines Kernel-Images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelImageError {
    /// Unbekanntes Dateiformat (weder `FRLZ4K\0\x02`, `FRLZ4K\0\x01` noch `\x7FELF`).
    UnknownFormat,
    /// Datei ist kürzer als der Header oder stimmt nicht mit `compressed_size` überein.
    TruncatedHeader,
    /// Ungültige Längen- oder Flag-Felder im Header.
    InvalidHeader,
    /// Komprimierter Datenstrom ist abgeschnitten.
    TruncatedInput,
    /// Zielpuffer zu klein oder passt nicht exakt zu `uncompressed_size`.
    OutputOverflow,
    /// LZ4-Match-Offset ist `0` oder liegt vor dem Beginn des Zielpuffers.
    InvalidOffset,
    /// Längenberechnung würde überlaufen.
    LengthOverflow,
    /// Entpackte Größe weicht von der Header-Angabe ab.
    SizeMismatch,
    /// IEEE-CRC-32 stimmt nicht mit dem Header überein.
    CrcMismatch,
    /// Ed25519-Signatur des `FRLZ4K v2`-Containers ist ungültig.
    SignatureInvalid,
    /// Die signierte `KernelTargetId` passt nicht zum erkannten MacBook-Modell.
    TargetMismatch,
    /// Unsigniertes Image (`v1` oder `\x7FELF`) wurde im Strict-Mode abgelehnt.
    UnsignedRejected,
}

/// Berechnet die IEEE-802.3-CRC-32-Lookup-Tabelle zur Compile-Zeit (1 KiB `.rodata`).
const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = build_crc32_table();

/// Berechnet die IEEE-802.3-CRC-32-Prüfsumme über `data`.
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let idx = ((crc ^ b as u32) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[idx];
    }
    !crc
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Erkennt das Kernel-Image-Format und validiert die Header-Struktur (ohne Signaturprüfung).
pub fn inspect_kernel_image(data: &[u8]) -> Result<KernelImageKind, KernelImageError> {
    if data.starts_with(&FERRUM_KERNEL_MAGIC_V2) {
        if data.len() < FERRUM_KERNEL_HEADER_V2_SIZE {
            return Err(KernelImageError::TruncatedHeader);
        }
        let uncompressed_size = read_u32_le(data, 8).ok_or(KernelImageError::TruncatedHeader)?;
        let compressed_size = read_u32_le(data, 12).ok_or(KernelImageError::TruncatedHeader)?;
        let uncompressed_crc32 = read_u32_le(data, 16).ok_or(KernelImageError::TruncatedHeader)?;
        let flags = read_u32_le(data, 20).ok_or(KernelImageError::TruncatedHeader)?;

        if (flags & !0xFF) != 0
            || uncompressed_size == 0
            || (uncompressed_size as usize) > MAX_KERNEL_RAW_BYTES
        {
            return Err(KernelImageError::InvalidHeader);
        }
        let target_id =
            KernelTargetId::from_u8((flags & 0xFF) as u8).ok_or(KernelImageError::InvalidHeader)?;
        let expected_len = FERRUM_KERNEL_HEADER_V2_SIZE
            .checked_add(compressed_size as usize)
            .ok_or(KernelImageError::LengthOverflow)?;
        if data.len() != expected_len {
            return Err(KernelImageError::InvalidHeader);
        }
        let mut signature = [0u8; 64];
        signature.copy_from_slice(&data[24..88]);

        return Ok(KernelImageKind::Lz4V2(FerrumKernelHeaderV2 {
            uncompressed_size,
            compressed_size,
            uncompressed_crc32,
            flags,
            target_id,
            signature,
        }));
    }

    if data.starts_with(&FERRUM_KERNEL_MAGIC) {
        if data.len() < FERRUM_KERNEL_HEADER_SIZE {
            return Err(KernelImageError::TruncatedHeader);
        }
        let uncompressed_size = read_u32_le(data, 8).ok_or(KernelImageError::TruncatedHeader)?;
        let compressed_size = read_u32_le(data, 12).ok_or(KernelImageError::TruncatedHeader)?;
        let uncompressed_crc32 = read_u32_le(data, 16).ok_or(KernelImageError::TruncatedHeader)?;
        let flags = read_u32_le(data, 20).ok_or(KernelImageError::TruncatedHeader)?;

        if flags != 0
            || uncompressed_size == 0
            || (uncompressed_size as usize) > MAX_KERNEL_RAW_BYTES
        {
            return Err(KernelImageError::InvalidHeader);
        }
        let expected_len = FERRUM_KERNEL_HEADER_SIZE
            .checked_add(compressed_size as usize)
            .ok_or(KernelImageError::LengthOverflow)?;
        if data.len() != expected_len {
            return Err(KernelImageError::InvalidHeader);
        }

        return Ok(KernelImageKind::Lz4(FerrumKernelHeader {
            uncompressed_size,
            compressed_size,
            uncompressed_crc32,
            flags,
        }));
    }

    if data.starts_with(b"\x7FELF") {
        return Ok(KernelImageKind::RawElf64);
    }

    Err(KernelImageError::UnknownFormat)
}

/// Prüft Header, `KernelTargetId` und Ed25519-Signatur **vor** der Dekomprimierung.
///
/// Unsignierte Formate (`FRLZ4K v1` und `\x7FELF`) werden bei
/// `allow_unsigned_fallback == false` mit [`KernelImageError::UnsignedRejected`] abgewiesen.
pub fn verify_and_inspect_kernel(
    src: &[u8],
    expected_target: KernelTargetId,
    pubkey: &[u8; 32],
    allow_unsigned_fallback: bool,
) -> Result<KernelImageKind, KernelImageError> {
    let kind = inspect_kernel_image(src)?;
    match kind {
        KernelImageKind::Lz4V2(hdr) => {
            if expected_target != KernelTargetId::Any && hdr.target_id != expected_target {
                return Err(KernelImageError::TargetMismatch);
            }
            let header_prefix = &src[0..24];
            let payload = &src[FERRUM_KERNEL_HEADER_V2_SIZE..];
            if !ed25519::verify_strict_chunks(
                pubkey,
                &[FERRUM_KERNEL_SIGN_DOMAIN, header_prefix, payload],
                &hdr.signature,
            ) {
                return Err(KernelImageError::SignatureInvalid);
            }
            Ok(KernelImageKind::Lz4V2(hdr))
        }
        KernelImageKind::Lz4(hdr) => {
            if !allow_unsigned_fallback {
                return Err(KernelImageError::UnsignedRejected);
            }
            Ok(KernelImageKind::Lz4(hdr))
        }
        KernelImageKind::RawElf64 => {
            if !allow_unsigned_fallback {
                return Err(KernelImageError::UnsignedRejected);
            }
            Ok(KernelImageKind::RawElf64)
        }
    }
}

/// Dekomprimiert einen Raw-LZ4-Block vollständig und bounds-geprüft in `dst`.
///
/// Gibt die Anzahl der geschriebenen Bytes zurück. Überlappende Matches
/// (`offset < match_len`, z. B. RLE bei Null-Padding) werden exakt behandelt.
pub fn decompress_lz4_block(src: &[u8], dst: &mut [u8]) -> Result<usize, KernelImageError> {
    let mut s = 0usize;
    let mut d = 0usize;

    while s < src.len() {
        let token = src[s];
        s += 1;

        // 1. Literal-Länge decodieren
        let mut lit_len = (token >> 4) as usize;
        if lit_len == 15 {
            loop {
                let extra = *src.get(s).ok_or(KernelImageError::TruncatedInput)?;
                s += 1;
                lit_len = lit_len
                    .checked_add(extra as usize)
                    .ok_or(KernelImageError::LengthOverflow)?;
                if extra != 255 {
                    break;
                }
            }
        }

        let lit_end_s = s
            .checked_add(lit_len)
            .ok_or(KernelImageError::LengthOverflow)?;
        let lit_end_d = d
            .checked_add(lit_len)
            .ok_or(KernelImageError::LengthOverflow)?;
        if lit_end_s > src.len() {
            return Err(KernelImageError::TruncatedInput);
        }
        if lit_end_d > dst.len() {
            return Err(KernelImageError::OutputOverflow);
        }
        dst[d..lit_end_d].copy_from_slice(&src[s..lit_end_s]);
        s = lit_end_s;
        d = lit_end_d;

        // Nach dem letzten Literal-Block endet der LZ4-Stream ohne Match.
        if s == src.len() {
            break;
        }

        // 2. Match-Offset (u16 LE) lesen
        let off_lo = *src.get(s).ok_or(KernelImageError::TruncatedInput)?;
        let off_hi = *src.get(s + 1).ok_or(KernelImageError::TruncatedInput)?;
        s += 2;
        let offset = u16::from_le_bytes([off_lo, off_hi]) as usize;
        if offset == 0 || offset > d {
            return Err(KernelImageError::InvalidOffset);
        }

        // 3. Match-Länge decodieren (+4 Mindestlänge)
        let mut match_len = ((token & 0x0F) as usize)
            .checked_add(4)
            .ok_or(KernelImageError::LengthOverflow)?;
        if (token & 0x0F) == 15 {
            loop {
                let extra = *src.get(s).ok_or(KernelImageError::TruncatedInput)?;
                s += 1;
                match_len = match_len
                    .checked_add(extra as usize)
                    .ok_or(KernelImageError::LengthOverflow)?;
                if extra != 255 {
                    break;
                }
            }
        }

        let match_end_d = d
            .checked_add(match_len)
            .ok_or(KernelImageError::LengthOverflow)?;
        if match_end_d > dst.len() {
            return Err(KernelImageError::OutputOverflow);
        }

        let src_start = d - offset;
        if offset >= match_len {
            dst.copy_within(src_start..src_start + match_len, d);
        } else {
            // Überlappender Match (z. B. offset=1 bei langen Null-Runs):
            // byteweise kopieren, damit bereits geschriebene Bytes korrekt wiederholt werden.
            for i in 0..match_len {
                dst[d + i] = dst[src_start + i];
            }
        }
        d = match_end_d;
    }

    if d != dst.len() {
        return Err(KernelImageError::SizeMismatch);
    }
    Ok(d)
}

/// Entpackt einen bereits per [`verify_and_inspect_kernel`] geprüften `FRLZ4K v2`-Container
/// nach `dst` und verifiziert den IEEE-CRC-32-Post-Check.
pub fn unpack_verified_v2(
    file_data: &[u8],
    header: &FerrumKernelHeaderV2,
    dst: &mut [u8],
) -> Result<(), KernelImageError> {
    if file_data.len() < FERRUM_KERNEL_HEADER_V2_SIZE {
        return Err(KernelImageError::TruncatedHeader);
    }
    if dst.len() != header.uncompressed_size as usize {
        return Err(KernelImageError::SizeMismatch);
    }
    let payload = &file_data[FERRUM_KERNEL_HEADER_V2_SIZE..];
    decompress_lz4_block(payload, dst)?;
    if crc32_ieee(dst) != header.uncompressed_crc32 {
        return Err(KernelImageError::CrcMismatch);
    }
    Ok(())
}

/// Prüft Header, entpackt den Legacy-`v1`-LZ4-Container nach `dst` und verifiziert IEEE-CRC-32.
pub fn unpack_lz4_kernel(
    file_data: &[u8],
    dst: &mut [u8],
) -> Result<FerrumKernelHeader, KernelImageError> {
    let KernelImageKind::Lz4(header) = inspect_kernel_image(file_data)? else {
        return Err(KernelImageError::InvalidHeader);
    };
    if dst.len() != header.uncompressed_size as usize {
        return Err(KernelImageError::SizeMismatch);
    }
    let payload = &file_data[FERRUM_KERNEL_HEADER_SIZE..];
    decompress_lz4_block(payload, dst)?;
    let actual_crc = crc32_ieee(dst);
    if actual_crc != header.uncompressed_crc32 {
        return Err(KernelImageError::CrcMismatch);
    }
    Ok(header)
}

/// Komplett-API für Verify-before-Decompress: prüft Signatur & Target-ID, entpackt
/// nach `dst` (bei LZ4) und liefert das fertige Image-Slice zurück.
pub fn verify_and_unpack_kernel<'a>(
    src: &'a [u8],
    dst: &'a mut [u8],
    expected_target: KernelTargetId,
    pubkey: &[u8; 32],
    allow_unsigned_fallback: bool,
) -> Result<&'a [u8], KernelImageError> {
    match verify_and_inspect_kernel(src, expected_target, pubkey, allow_unsigned_fallback)? {
        KernelImageKind::Lz4V2(hdr) => {
            let out = dst
                .get_mut(..hdr.uncompressed_size as usize)
                .ok_or(KernelImageError::OutputOverflow)?;
            unpack_verified_v2(src, &hdr, out)?;
            Ok(out)
        }
        KernelImageKind::Lz4(hdr) => {
            let out = dst
                .get_mut(..hdr.uncompressed_size as usize)
                .ok_or(KernelImageError::OutputOverflow)?;
            let payload = &src[FERRUM_KERNEL_HEADER_SIZE..];
            decompress_lz4_block(payload, out)?;
            if crc32_ieee(out) != hdr.uncompressed_crc32 {
                return Err(KernelImageError::CrcMismatch);
            }
            Ok(out)
        }
        KernelImageKind::RawElf64 => Ok(src),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap_container(payload: &[u8], raw_len: u32, crc: u32, flags: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(FERRUM_KERNEL_HEADER_SIZE + payload.len());
        out.extend_from_slice(&FERRUM_KERNEL_MAGIC);
        out.extend_from_slice(&raw_len.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn sign_v2_with_python(
        payload: &[u8],
        raw_len: u32,
        crc: u32,
        target: KernelTargetId,
    ) -> (Vec<u8>, [u8; 32]) {
        use std::process::Command;

        let seed_hex = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
        let pk_hex = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        let mut pk = [0u8; 32];
        for (i, b) in pk.iter_mut().enumerate() {
            *b = u8::from_str_radix(&pk_hex[i * 2..i * 2 + 2], 16).unwrap();
        }

        let mut hdr_prefix = Vec::with_capacity(24);
        hdr_prefix.extend_from_slice(&FERRUM_KERNEL_MAGIC_V2);
        hdr_prefix.extend_from_slice(&raw_len.to_le_bytes());
        hdr_prefix.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        hdr_prefix.extend_from_slice(&crc.to_le_bytes());
        hdr_prefix.extend_from_slice(&(target as u32).to_le_bytes());

        let mut msg = Vec::with_capacity(FERRUM_KERNEL_SIGN_DOMAIN.len() + 24 + payload.len());
        msg.extend_from_slice(FERRUM_KERNEL_SIGN_DOMAIN);
        msg.extend_from_slice(&hdr_prefix);
        msg.extend_from_slice(payload);
        let msg_hex: String = msg.iter().map(|b| format!("{b:02x}")).collect();

        let py = format!(
            "import sys; sys.path.insert(0, '../../scripts'); \
             import importlib.util; \
             s = importlib.util.spec_from_file_location('g', '../../scripts/gen-dev-signing-key.py'); \
             m = importlib.util.module_from_spec(s); s.loader.exec_module(m); \
             print(m.ed25519_sign(bytes.fromhex('{seed_hex}'), bytes.fromhex('{msg_hex}')).hex())"
        );
        let output = Command::new("python3").args(["-c", &py]).output().unwrap();
        assert!(
            output.status.success(),
            "python sign failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let sig_hex = String::from_utf8(output.stdout).unwrap();
        let sig_hex = sig_hex.trim();
        let mut sig = [0u8; 64];
        for (i, b) in sig.iter_mut().enumerate() {
            *b = u8::from_str_radix(&sig_hex[i * 2..i * 2 + 2], 16).unwrap();
        }

        let mut out = Vec::with_capacity(FERRUM_KERNEL_HEADER_V2_SIZE + payload.len());
        out.extend_from_slice(&hdr_prefix);
        out.extend_from_slice(&sig);
        out.extend_from_slice(payload);
        (out, pk)
    }

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32_ieee(b""), 0x0000_0000);
    }

    #[test]
    fn inspect_detects_raw_elf_and_lz4() {
        assert_eq!(
            inspect_kernel_image(b"\x7FELF\x02\x01"),
            Ok(KernelImageKind::RawElf64)
        );
        assert_eq!(
            inspect_kernel_image(b"NOPE1234"),
            Err(KernelImageError::UnknownFormat)
        );

        let container = wrap_container(&[0x40, 1, 2, 3, 4], 4, crc32_ieee(&[1, 2, 3, 4]), 0);
        assert_eq!(
            inspect_kernel_image(&container),
            Ok(KernelImageKind::Lz4(FerrumKernelHeader {
                uncompressed_size: 4,
                compressed_size: 5,
                uncompressed_crc32: crc32_ieee(&[1, 2, 3, 4]),
                flags: 0,
            }))
        );
    }

    #[test]
    fn decompress_literals_only() {
        let src = [0x40, b'A', b'B', b'C', b'D'];
        let mut dst = [0u8; 4];
        assert_eq!(decompress_lz4_block(&src, &mut dst), Ok(4));
        assert_eq!(&dst, b"ABCD");
    }

    #[test]
    fn decompress_overlapping_rle_offset_1_and_4() {
        let src = [0x1F, b'Z', 0x01, 0x00, 0x02];
        let mut dst = [0u8; 22];
        assert_eq!(decompress_lz4_block(&src, &mut dst), Ok(22));
        assert!(dst.iter().all(|&b| b == b'Z'));

        let src2 = [0x46, b'A', b'B', b'C', b'D', 0x04, 0x00];
        let mut dst2 = [0u8; 14];
        assert_eq!(decompress_lz4_block(&src2, &mut dst2), Ok(14));
        assert_eq!(&dst2, b"ABCDABCDABCDAB");
    }

    #[test]
    fn decompress_rejects_corrupt_inputs() {
        let bad_off0 = [0x10, b'A', 0x00, 0x00];
        let mut dst = [0u8; 8];
        assert_eq!(
            decompress_lz4_block(&bad_off0, &mut dst),
            Err(KernelImageError::InvalidOffset)
        );

        let bad_off_big = [0x10, b'A', 0x05, 0x00];
        assert_eq!(
            decompress_lz4_block(&bad_off_big, &mut dst),
            Err(KernelImageError::InvalidOffset)
        );

        let trunc = [0x40, b'A', b'B'];
        assert_eq!(
            decompress_lz4_block(&trunc, &mut dst),
            Err(KernelImageError::TruncatedInput)
        );

        let overflow = [0x50, 1, 2, 3, 4, 5];
        let mut small = [0u8; 4];
        assert_eq!(
            decompress_lz4_block(&overflow, &mut small),
            Err(KernelImageError::OutputOverflow)
        );
    }

    #[test]
    fn unpack_checks_crc_and_header_limits() {
        let payload = [0x1F, 0x00, 0x01, 0x00, 0x10];
        let expected = [0u8; 36];
        let good_crc = crc32_ieee(&expected);
        let container = wrap_container(&payload, 36, good_crc, 0);
        let mut out = [1u8; 36];
        assert!(unpack_lz4_kernel(&container, &mut out).is_ok());
        assert_eq!(out, expected);

        let bad_crc_container = wrap_container(&payload, 36, good_crc ^ 1, 0);
        assert_eq!(
            unpack_lz4_kernel(&bad_crc_container, &mut out),
            Err(KernelImageError::CrcMismatch)
        );

        let bad_flags = wrap_container(&payload, 36, good_crc, 1);
        assert_eq!(
            inspect_kernel_image(&bad_flags),
            Err(KernelImageError::InvalidHeader)
        );

        let too_big = wrap_container(&payload, (MAX_KERNEL_RAW_BYTES as u32) + 1, good_crc, 0);
        assert_eq!(
            inspect_kernel_image(&too_big),
            Err(KernelImageError::InvalidHeader)
        );
    }

    #[test]
    fn v2_verify_before_decompress_roundtrip_and_negatives() {
        let payload = [0x1F, 0x00, 0x01, 0x00, 0x10];
        let expected = [0u8; 36];
        let crc = crc32_ieee(&expected);
        let (container, pk) = sign_v2_with_python(&payload, 36, crc, KernelTargetId::A1278);

        // Positivtest
        let mut out = [0xAAu8; 36];
        let unpacked =
            verify_and_unpack_kernel(&container, &mut out, KernelTargetId::A1278, &pk, false)
                .unwrap();
        assert_eq!(unpacked, &expected);

        // Payload-Bitflip -> SignatureInvalid ohne Dekomprimierung
        let mut bad_payload = container.clone();
        bad_payload[FERRUM_KERNEL_HEADER_V2_SIZE] ^= 0x01;
        let mut untouched = [0x55u8; 36];
        assert_eq!(
            verify_and_unpack_kernel(
                &bad_payload,
                &mut untouched,
                KernelTargetId::A1278,
                &pk,
                false
            ),
            Err(KernelImageError::SignatureInvalid)
        );
        assert!(untouched.iter().all(|&b| b == 0x55));

        // Signatur-Bitflip -> SignatureInvalid
        let mut bad_sig = container.clone();
        bad_sig[24] ^= 0x01;
        assert_eq!(
            verify_and_unpack_kernel(&bad_sig, &mut untouched, KernelTargetId::A1278, &pk, false),
            Err(KernelImageError::SignatureInvalid)
        );

        // Modell-Mismatch (A1278 vs. A1181) -> TargetMismatch
        assert_eq!(
            verify_and_unpack_kernel(
                &container,
                &mut untouched,
                KernelTargetId::A1181,
                &pk,
                false
            ),
            Err(KernelImageError::TargetMismatch)
        );

        // Manipuliertes flags-Byte im Header -> TargetMismatch bzw. SignatureInvalid
        let mut tampered_flags = container.clone();
        tampered_flags[20] = KernelTargetId::A1502 as u8;
        assert_eq!(
            verify_and_unpack_kernel(
                &tampered_flags,
                &mut untouched,
                KernelTargetId::A1502,
                &pk,
                false
            ),
            Err(KernelImageError::SignatureInvalid)
        );

        // Unsignierte Formate (v1 und Raw ELF) werden im Strict-Mode abgelehnt
        let v1 = wrap_container(&payload, 36, crc, 0);
        assert_eq!(
            verify_and_unpack_kernel(&v1, &mut untouched, KernelTargetId::A1278, &pk, false),
            Err(KernelImageError::UnsignedRejected)
        );
        assert_eq!(
            verify_and_unpack_kernel(
                b"\x7FELF\x02\x01",
                &mut untouched,
                KernelTargetId::A1278,
                &pk,
                false
            ),
            Err(KernelImageError::UnsignedRejected)
        );
        // Mit explizitem Fallback erlaubt
        assert!(verify_and_unpack_kernel(&v1, &mut out, KernelTargetId::A1278, &pk, true).is_ok());
    }
}
