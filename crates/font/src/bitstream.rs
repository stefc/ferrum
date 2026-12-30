//! MSB-First-`BitReader` und Freestanding-Sicherheitsgrenzen für `FGF v1.0`.
//!
//! Implementiert `FGF_SPEC.md` §3.2 und §11.2 (`#![forbid(unsafe_code)]`, `0 B` Heap).

#![forbid(unsafe_code)]

use super::header::FgfError;

/// Maximale Rekursionstiefe für `OP_CALL`-Subroutinen (`FGF_SPEC.md` §11.2).
pub const MAX_CALL_DEPTH: u8 = 4;

/// Maximale Ableitungstiefe für `KIND_DERIVED`-Referenzen (`FGF_SPEC.md` §11.2).
pub const MAX_DERIVE_DEPTH: u8 = 2;

/// Maximale Verschachtelungstiefe für `OP_SYM`-Scopes.
pub const MAX_SYM_NESTING: usize = 2;

/// Maximale Anzahl Opcodes pro Glyphe (Schutz gegen DoS-Streams).
pub const MAX_OPCODES_PER_GLYPH: usize = 1024;

/// Maximale Anzahl generierter Segmente pro Glyphe.
pub const MAX_SEGMENTS_PER_GLYPH: usize = 2048;

/// MSB-First-Bitstream-Leser mit strikter Prüfung auf Null-Padding-Bits.
#[derive(Clone, Copy, Debug)]
pub struct BitReader<'a> {
    data: &'a [u8],
    bit_len: usize,
    pos: usize,
}

impl<'a> BitReader<'a> {
    /// Erzeugt einen neuen `BitReader` und prüft, dass alle Trailing-Pad-Bits `0` sind.
    pub fn new(data: &'a [u8], bit_len: usize) -> Result<Self, FgfError> {
        let total_bits = data.len().saturating_mul(8);
        if bit_len > total_bits {
            return Err(FgfError::TruncatedStream);
        }
        // Normative Prüfung (`FGF_SPEC.md` §3.2): Trailing-Pad-Bits im letzten Byte müssen 0 sein.
        for p in bit_len..total_bits {
            let byte_i = p >> 3;
            let bit_i = 7 - (p & 7);
            if ((data[byte_i] >> bit_i) & 1) != 0 {
                return Err(FgfError::NonZeroPadBits);
            }
        }
        Ok(Self {
            data,
            bit_len,
            pos: 0,
        })
    }

    /// Anzahl verbleibender Bits im Stream.
    #[inline]
    pub const fn remaining(&self) -> usize {
        self.bit_len.saturating_sub(self.pos)
    }

    /// Liest `nbits` (`1..=16`) vorzeichenlos in MSB-First-Ordnung.
    #[inline]
    pub fn read_u(&mut self, nbits: u8) -> Result<u32, FgfError> {
        let n = nbits as usize;
        if n == 0 || n > 16 || self.pos + n > self.bit_len {
            return Err(FgfError::TruncatedStream);
        }
        let mut val = 0u32;
        for _ in 0..n {
            let byte_i = self.pos >> 3;
            let bit_i = 7 - (self.pos & 7);
            val = (val << 1) | (((self.data[byte_i] >> bit_i) & 1) as u32);
            self.pos += 1;
        }
        Ok(val)
    }

    /// Liest `nbits` (`2..=16`) im Zweierkomplement.
    #[inline]
    pub fn read_i(&mut self, nbits: u8) -> Result<i32, FgfError> {
        let u = self.read_u(nbits)? as i32;
        let sign_bit = 1i32 << (nbits - 1);
        if (u & sign_bit) != 0 {
            Ok(u - (sign_bit << 1))
        } else {
            Ok(u)
        }
    }

    /// Liest eine Koordinate gemäß `coord_fmt` (`0=U4, 1=U6, 2=U8, 3=I8, 4=I12, 5=I16`).
    #[inline]
    pub fn read_coord(&mut self, coord_fmt: u8) -> Result<i32, FgfError> {
        match coord_fmt {
            0 => Ok(self.read_u(4)? as i32),
            1 => Ok(self.read_u(6)? as i32),
            2 => Ok(self.read_u(8)? as i32),
            3 => self.read_i(8),
            4 => self.read_i(12),
            5 => self.read_i(16),
            _ => Err(FgfError::UnsupportedCoordFormat),
        }
    }
}
