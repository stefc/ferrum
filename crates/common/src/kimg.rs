//! `#![no_std]`-Container-Format und Raw-LZ4-Block-Dekomprimierer für Kernel-Images.
//!
//! Unterstützt zwei Varianten beim Laden aus der FAT32-ESP (`kernel.<modell>`):
//! - **Komprimiert (`FRLZ4K\0\x01`):** 24-Byte-Header (Little-Endian) + Raw-LZ4-Block
//!   inkl. IEEE-CRC-32-Prüfsumme über das entpackte ELF64.
//! - **Unkomprimiert (`\x7FELF`):** Direkter Fallback-Pfad für lokale Einzeltests.
//!
//! Komplett ohne Heap-Allokation und ohne `unsafe`.

/// Magische Signatur und Versionskennung für komprimierte FerrumOS-Kernel-Images.
pub const FERRUM_KERNEL_MAGIC: [u8; 8] = *b"FRLZ4K\x00\x01";

/// Feste Größe von [`FerrumKernelHeader`] in Bytes.
pub const FERRUM_KERNEL_HEADER_SIZE: usize = 24;

/// Obere Sicherheitsgrenze für die entpackte ELF64-Größe (32 MiB).
pub const MAX_KERNEL_RAW_BYTES: usize = 32 * 1024 * 1024;

/// Kopfzeile eines komprimierten Kernel-Containers (24 Bytes, Little-Endian).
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

/// Erkanntes Kernel-Image-Format auf der ESP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelImageKind {
    /// LZ4-komprimierter Container mit geprüftem Header.
    Lz4(FerrumKernelHeader),
    /// Unkomprimiertes ELF64-Image (`\x7FELF`).
    RawElf64,
}

/// Fehler beim Prüfen oder Entpacken eines Kernel-Images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelImageError {
    /// Unbekanntes Dateiformat (weder `FRLZ4K\0\x01` noch `\x7FELF`).
    UnknownFormat,
    /// Datei ist kürzer als der 24-Byte-Header oder stimmt nicht mit `compressed_size` überein.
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

/// Erkennt das Kernel-Image-Format und validiert ggf. den 24-Byte-LZ4-Header.
pub fn inspect_kernel_image(data: &[u8]) -> Result<KernelImageKind, KernelImageError> {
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

/// Prüft Header, entpackt den LZ4-Container nach `dst` und verifiziert IEEE-CRC-32.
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
        // 1 Literal ('Z'), dann Match mit offset=1 und length=4+15+2 = 21 -> 22 x 'Z'
        let src = [0x1F, b'Z', 0x01, 0x00, 0x02];
        let mut dst = [0u8; 22];
        assert_eq!(decompress_lz4_block(&src, &mut dst), Ok(22));
        assert!(dst.iter().all(|&b| b == b'Z'));

        // 4 Literals ("ABCD"), dann Match mit offset=4 und length=10 -> "ABCDABCDABCDAB"
        let src2 = [0x46, b'A', b'B', b'C', b'D', 0x04, 0x00];
        let mut dst2 = [0u8; 14];
        assert_eq!(decompress_lz4_block(&src2, &mut dst2), Ok(14));
        assert_eq!(&dst2, b"ABCDABCDABCDAB");
    }

    #[test]
    fn decompress_rejects_corrupt_inputs() {
        // offset == 0
        let bad_off0 = [0x10, b'A', 0x00, 0x00];
        let mut dst = [0u8; 8];
        assert_eq!(
            decompress_lz4_block(&bad_off0, &mut dst),
            Err(KernelImageError::InvalidOffset)
        );

        // offset > out_pos
        let bad_off_big = [0x10, b'A', 0x05, 0x00];
        assert_eq!(
            decompress_lz4_block(&bad_off_big, &mut dst),
            Err(KernelImageError::InvalidOffset)
        );

        // Truncated literal
        let trunc = [0x40, b'A', b'B'];
        assert_eq!(
            decompress_lz4_block(&trunc, &mut dst),
            Err(KernelImageError::TruncatedInput)
        );

        // Output overflow
        let overflow = [0x50, 1, 2, 3, 4, 5];
        let mut small = [0u8; 4];
        assert_eq!(
            decompress_lz4_block(&overflow, &mut small),
            Err(KernelImageError::OutputOverflow)
        );
    }

    #[test]
    fn unpack_checks_crc_and_header_limits() {
        let payload = [0x1F, 0x00, 0x01, 0x00, 0x10]; // 1 + (4+15+16) = 36 Nullbytes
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
}
