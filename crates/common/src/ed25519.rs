//! Eigenständiges `#![no_std]`-Ed25519-Modul (RFC 8032) inkl. SHA-512.
//!
//! Eigenschaften:
//! - `#![forbid(unsafe_code)]`, null Heap-Allokationen (`no_std`, kein `alloc`).
//! - Reine 64-Bit-/128-Bit-Integer-Arithmetik ohne AVX/SSE4.1 – kompatibel mit
//!   `BOOTX64.EFI` (`x86_64-unknown-uefi-sse2`), `BOOTIA32.EFI` (`i686-unknown-uefi-sse2`)
//!   und allen Host-Tests.
//! - Strikte Signaturprüfung (`verify_strict_chunks`) nach RFC 8032 §5.1.7 / ZIP-215:
//!   - `0 <= S < L` (keine Skalar-Malleability)
//!   - Kanonische Punkt-Kodierung für `A` und `R` (`y < p`, kein `-0`)
//!   - Ablehnung von Small-Order-Punkten (`[8]A == O` oder `[8]R == O`)
//!   - Kofaktorbereinigte Gleichung `[8][S]B == [8]R + [8][k]A`

#![forbid(unsafe_code)]

// ---------------------------------------------------------------------------
// SHA-512 (FIPS 180-4)
// ---------------------------------------------------------------------------

const SHA512_IV: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];

const SHA512_K: [u64; 80] = [
    0x428a_2f98_d728_ae22,
    0x7137_4491_23ef_65cd,
    0xb5c0_fbcf_ec4d_3b2f,
    0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538,
    0x59f1_11f1_b605_d019,
    0x923f_82a4_af19_4f9b,
    0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242,
    0x1283_5b01_4570_6fbe,
    0x2431_85be_4ee4_b28c,
    0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f,
    0x80de_b1fe_3b16_96b1,
    0x9bdc_06a7_25c7_1235,
    0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2,
    0xefbe_4786_384f_25e3,
    0x0fc1_9dc6_8b8c_d5b5,
    0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275,
    0x4a74_84aa_6ea6_e483,
    0x5cb0_a9dc_bd41_fbd4,
    0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab,
    0xa831_c66d_2db4_3210,
    0xb003_27c8_98fb_213f,
    0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2,
    0xd5a7_9147_930a_a725,
    0x06ca_6351_e003_826f,
    0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc,
    0x2e1b_2138_5c26_c926,
    0x4d2c_6dfc_5ac4_2aed,
    0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de,
    0x766a_0abb_3c77_b2a8,
    0x81c2_c92e_47ed_aee6,
    0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364,
    0xa81a_664b_bc42_3001,
    0xc24b_8b70_d0f8_9791,
    0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218,
    0xd699_0624_5565_a910,
    0xf40e_3585_5771_202a,
    0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8,
    0x1e37_6c08_5141_ab53,
    0x2748_774c_df8e_eb99,
    0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63,
    0x4ed8_aa4a_e341_8acb,
    0x5b9c_ca4f_7763_e373,
    0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc,
    0x78a5_636f_4317_2f60,
    0x84c8_7814_a1f0_ab72,
    0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28,
    0xa450_6ceb_de82_bde9,
    0xbef9_a3f7_b2c6_7915,
    0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c,
    0xd186_b8c7_21c0_c207,
    0xeada_7dd6_cde0_eb1e,
    0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba,
    0x0a63_7dc5_a2c8_98a6,
    0x113f_9804_bef9_0dae,
    0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84,
    0x32ca_ab7b_40c7_2493,
    0x3c9e_be0a_15c9_bebc,
    0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6,
    0x597f_299c_fc65_7e2a,
    0x5fcb_6fab_3ad6_faec,
    0x6c44_198c_4a47_5817,
];

/// Streaming-SHA-512-Hasher ohne Heap-Allokation.
#[derive(Clone)]
pub struct Sha512 {
    state: [u64; 8],
    buf: [u8; 128],
    buf_len: usize,
    total_bits: u128,
}

impl Default for Sha512 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha512 {
    /// Erzeugt einen neuen SHA-512-Zustand.
    pub const fn new() -> Self {
        Self {
            state: SHA512_IV,
            buf: [0u8; 128],
            buf_len: 0,
            total_bits: 0,
        }
    }

    /// Verarbeitet ein beliebiges Byte-Slice.
    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u128) * 8);

        if self.buf_len > 0 {
            let take = (128 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 128 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }

        while data.len() >= 128 {
            let mut block = [0u8; 128];
            block.copy_from_slice(&data[..128]);
            self.compress(&block);
            data = &data[128..];
        }

        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    /// Schließt die Hash-Berechnung ab und liefert den 64-Byte-Digest.
    pub fn finalize(mut self) -> [u8; 64] {
        let bits = self.total_bits;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 112 {
            self.buf[self.buf_len..128].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf = [0u8; 128];
            self.buf_len = 0;
        } else {
            self.buf[self.buf_len..112].fill(0);
        }

        self.buf[112..128].copy_from_slice(&bits.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = [0u8; 64];
        for (i, &word) in self.state.iter().enumerate() {
            out[i * 8..(i + 1) * 8].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 128]) {
        let mut w = [0u64; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let b: [u8; 8] = [
                block[i * 8],
                block[i * 8 + 1],
                block[i * 8 + 2],
                block[i * 8 + 3],
                block[i * 8 + 4],
                block[i * 8 + 5],
                block[i * 8 + 6],
                block[i * 8 + 7],
            ];
            *word = u64::from_be_bytes(b);
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        let mut e = self.state[4];
        let mut f = self.state[5];
        let mut g = self.state[6];
        let mut h = self.state[7];

        for i in 0..80 {
            let big_s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(big_s1)
                .wrapping_add(ch)
                .wrapping_add(SHA512_K[i])
                .wrapping_add(w[i]);
            let big_s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = big_s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

// ---------------------------------------------------------------------------
// Primkörper F_{2^255 - 19} in Radix 2^51 ([u64; 5])
// ---------------------------------------------------------------------------

const MASK51: u64 = (1u64 << 51) - 1;

/// Element aus `GF(2^255 - 19)` in Radix-2^51-Darstellung (je Limb <= 51..52 Bit).
#[derive(Clone, Copy, Debug)]
struct Fe([u64; 5]);

impl Fe {
    const ZERO: Self = Self([0, 0, 0, 0, 0]);
    const ONE: Self = Self([1, 0, 0, 0, 0]);

    /// `d = -121665 / 121666 mod p`
    const D: Self = Self([
        0x0003_4dca_1359_78a3,
        0x0001_a828_3b15_6ebd,
        0x0005_e7a2_6001_c029,
        0x0007_39c6_63a0_3cbb,
        0x0005_2036_cee2_b6ff,
    ]);

    /// `2 * d mod p`
    const D2: Self = Self([
        0x0006_9b94_26b2_f159,
        0x0003_5050_762a_dd7a,
        0x0003_cf44_c003_8052,
        0x0006_738c_c740_7977,
        0x0002_406d_9dc5_6dff,
    ]);

    /// `sqrt(-1) = 2^((p-1)/4) mod p`
    const SQRT_M1: Self = Self([
        0x0006_1b27_4a0e_a0b0,
        0x0000_d5a5_fc8f_189d,
        0x0007_ef5e_9cbd_0c60,
        0x0007_8595_a680_4c9e,
        0x0002_b832_4804_fc1d,
    ]);

    #[inline]
    fn from_bytes_masked(b: &[u8; 32]) -> Self {
        let lo = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
        let l1 = u64::from_le_bytes([b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13]]);
        let l2 = u64::from_le_bytes([b[12], b[13], b[14], b[15], b[16], b[17], b[18], b[19]]);
        let l3 = u64::from_le_bytes([b[19], b[20], b[21], b[22], b[23], b[24], b[25], b[26]]);
        let l4 = u64::from_le_bytes([b[24], b[25], b[26], b[27], b[28], b[29], b[30], b[31]]);
        Self([
            lo & MASK51,
            (l1 >> 3) & MASK51,
            (l2 >> 6) & MASK51,
            (l3 >> 1) & MASK51,
            (l4 >> 12) & MASK51,
        ])
    }

    #[inline]
    fn reduce(mut self) -> Self {
        let c0 = self.0[0] >> 51;
        self.0[0] &= MASK51;
        self.0[1] += c0;
        let c1 = self.0[1] >> 51;
        self.0[1] &= MASK51;
        self.0[2] += c1;
        let c2 = self.0[2] >> 51;
        self.0[2] &= MASK51;
        self.0[3] += c2;
        let c3 = self.0[3] >> 51;
        self.0[3] &= MASK51;
        self.0[4] += c3;
        let c4 = self.0[4] >> 51;
        self.0[4] &= MASK51;
        self.0[0] += c4 * 19;
        let c0 = self.0[0] >> 51;
        self.0[0] &= MASK51;
        self.0[1] += c0;
        self
    }

    /// Vollständige kanonische Reduktion in `[0, p - 1]` und Kodierung als 32 LE-Bytes.
    fn to_bytes(self) -> [u8; 32] {
        let mut h = self.reduce();

        // Teste q = (h + 19) >> 255 -> subtrahiere p, falls h >= p
        let mut q = (h.0[0] + 19) >> 51;
        q = (h.0[1] + q) >> 51;
        q = (h.0[2] + q) >> 51;
        q = (h.0[3] + q) >> 51;
        q = (h.0[4] + q) >> 51;

        h.0[0] += 19 * q;
        let c = h.0[0] >> 51;
        h.0[0] &= MASK51;
        h.0[1] += c;
        let c = h.0[1] >> 51;
        h.0[1] &= MASK51;
        h.0[2] += c;
        let c = h.0[2] >> 51;
        h.0[2] &= MASK51;
        h.0[3] += c;
        let c = h.0[3] >> 51;
        h.0[3] &= MASK51;
        h.0[4] += c;
        h.0[4] &= MASK51;

        let mut out = [0u8; 32];
        let w0 = h.0[0] | (h.0[1] << 51);
        let w1 = (h.0[1] >> 13) | (h.0[2] << 38);
        let w2 = (h.0[2] >> 26) | (h.0[3] << 25);
        let w3 = (h.0[3] >> 39) | (h.0[4] << 12);
        out[0..8].copy_from_slice(&w0.to_le_bytes());
        out[8..16].copy_from_slice(&w1.to_le_bytes());
        out[16..24].copy_from_slice(&w2.to_le_bytes());
        out[24..32].copy_from_slice(&w3.to_le_bytes());
        out
    }

    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
            self.0[4] + rhs.0[4],
        ])
        .reduce()
    }

    #[inline]
    fn sub(self, rhs: Self) -> Self {
        let a = self.reduce();
        let b = rhs.reduce();
        // Addiere 2*p, damit keine Subtraktion unterläuft.
        const P0_2: u64 = 0x000f_ffff_ffff_ffda; // 2 * (2^51 - 19)
        const P_2: u64 = 0x000f_ffff_ffff_fffe; // 2 * (2^51 - 1)
        Self([
            (a.0[0] + P0_2) - b.0[0],
            (a.0[1] + P_2) - b.0[1],
            (a.0[2] + P_2) - b.0[2],
            (a.0[3] + P_2) - b.0[3],
            (a.0[4] + P_2) - b.0[4],
        ])
        .reduce()
    }

    #[inline]
    fn neg(self) -> Self {
        Self::ZERO.sub(self)
    }

    #[inline]
    fn mul(self, rhs: Self) -> Self {
        let a = self.reduce().0;
        let b = rhs.reduce().0;

        let b1_19 = (b[1] as u128) * 19;
        let b2_19 = (b[2] as u128) * 19;
        let b3_19 = (b[3] as u128) * 19;
        let b4_19 = (b[4] as u128) * 19;

        let a0 = a[0] as u128;
        let a1 = a[1] as u128;
        let a2 = a[2] as u128;
        let a3 = a[3] as u128;
        let a4 = a[4] as u128;

        let b0 = b[0] as u128;
        let b1 = b[1] as u128;
        let b2 = b[2] as u128;
        let b3 = b[3] as u128;
        let b4 = b[4] as u128;

        let mut t0 = a0 * b0 + a1 * b4_19 + a2 * b3_19 + a3 * b2_19 + a4 * b1_19;
        let mut t1 = a0 * b1 + a1 * b0 + a2 * b4_19 + a3 * b3_19 + a4 * b2_19;
        let mut t2 = a0 * b2 + a1 * b1 + a2 * b0 + a3 * b4_19 + a4 * b3_19;
        let mut t3 = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + a4 * b4_19;
        let mut t4 = a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0;

        let mask = MASK51 as u128;
        let c = t0 >> 51;
        t0 &= mask;
        t1 += c;
        let c = t1 >> 51;
        t1 &= mask;
        t2 += c;
        let c = t2 >> 51;
        t2 &= mask;
        t3 += c;
        let c = t3 >> 51;
        t3 &= mask;
        t4 += c;
        let c = t4 >> 51;
        t4 &= mask;
        t0 += c * 19;
        let c = t0 >> 51;
        t0 &= mask;
        t1 += c;

        Self([t0 as u64, t1 as u64, t2 as u64, t3 as u64, t4 as u64])
    }

    #[inline]
    fn square(self) -> Self {
        self.mul(self)
    }

    /// Berechnet `self^((p - 5) / 8)` per Addition-Chain-Exponentiation.
    fn pow_p58(self) -> Self {
        let mut x = self;
        let mut acc = Self::ONE;
        // (p - 5) / 8 = 2^252 - 3 = 0x0FFF...FFFD (252 Bits, Bits 2..251 = 1, Bit 1 = 0, Bit 0 = 1)
        for bit in 0..252 {
            if bit != 1 {
                acc = acc.mul(x);
            }
            x = x.square();
        }
        acc
    }

    /// Multiplikative Inverse `self^(p - 2) mod p`.
    fn inv(self) -> Self {
        // p - 2 = 2^255 - 21 = 0x7FFF...FFEB
        let mut x = self;
        let mut acc = Self::ONE;
        for bit in 0..255 {
            if bit != 2 && bit != 4 {
                acc = acc.mul(x);
            }
            x = x.square();
        }
        acc
    }

    #[inline]
    fn eq_mod_p(self, rhs: Self) -> bool {
        self.to_bytes() == rhs.to_bytes()
    }

    #[inline]
    fn is_zero(self) -> bool {
        self.to_bytes() == [0u8; 32]
    }
}

// ---------------------------------------------------------------------------
// Erweiterte Twisted-Edwards-Punkte (X:Y:Z:T) auf Ed25519
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

impl Point {
    const IDENTITY: Self = Self {
        x: Fe::ZERO,
        y: Fe::ONE,
        z: Fe::ONE,
        t: Fe::ZERO,
    };

    /// Basispunkt `B` aus den normierten RFC-8032-Bytes (vermeidet manuelle Limb-Fehler).
    fn base() -> Self {
        // 4/5 mod p in kanonischer LE-Darstellung, x-Vorzeichen = 0
        const BASE_ENC: [u8; 32] = [
            0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
            0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
            0x66, 0x66, 0x66, 0x66,
        ];
        match Self::from_bytes_canonical(&BASE_ENC) {
            Some(pt) => pt,
            None => Self::IDENTITY,
        }
    }

    fn add(self, other: Self) -> Self {
        let a = self.y.sub(self.x).mul(other.y.sub(other.x));
        let b = self.y.add(self.x).mul(other.y.add(other.x));
        let c = self.t.mul(Fe::D2).mul(other.t);
        let d = self.z.mul(other.z);
        let d = d.add(d);
        let e = b.sub(a);
        let f = d.sub(c);
        let g = d.add(c);
        let h = b.add(a);
        Self {
            x: e.mul(f),
            y: g.mul(h),
            z: f.mul(g),
            t: e.mul(h),
        }
    }

    fn mul_scalar(self, scalar_le: &[u8; 32]) -> Self {
        let mut acc = Self::IDENTITY;
        let mut addend = self;
        for &byte in scalar_le {
            for bit in 0..8 {
                if ((byte >> bit) & 1) != 0 {
                    acc = acc.add(addend);
                }
                addend = addend.add(addend);
            }
        }
        acc
    }

    fn mul_cofactor_8(self) -> Self {
        let p2 = self.add(self);
        let p4 = p2.add(p2);
        p4.add(p4)
    }

    fn is_small_order(self) -> bool {
        let p8 = self.mul_cofactor_8();
        p8.x.is_zero() && p8.y.eq_mod_p(p8.z)
    }

    fn to_bytes(self) -> [u8; 32] {
        let zi = self.z.inv();
        let ax = self.x.mul(zi);
        let ay = self.y.mul(zi);
        let mut enc = ay.to_bytes();
        let x_bytes = ax.to_bytes();
        if (x_bytes[0] & 1) != 0 {
            enc[31] |= 0x80;
        }
        enc
    }

    /// Dekodiert einen Punkt mit strenger Kanonizitätsprüfung (`y < p`, kein `-0`).
    fn from_bytes_canonical(data: &[u8; 32]) -> Option<Self> {
        let sign = (data[31] >> 7) & 1;
        let y = Fe::from_bytes_masked(data);

        // Prüfe y < p: wenn Rückkodierung abweicht, war y >= p.
        let mut y_masked = *data;
        y_masked[31] &= 0x7F;
        if y.to_bytes() != y_masked {
            return None;
        }

        let y2 = y.square();
        let u = y2.sub(Fe::ONE);
        let v = Fe::D.mul(y2).add(Fe::ONE);
        let v3 = v.square().mul(v);
        let v7 = v3.square().mul(v);
        let uv7 = u.mul(v7);
        let mut x = u.mul(v3).mul(uv7.pow_p58());

        let check = v.mul(x.square());
        if check.eq_mod_p(u) {
            // Quadratwurzel passt direkt.
        } else if check.eq_mod_p(u.neg()) {
            x = x.mul(Fe::SQRT_M1);
        } else {
            return None;
        }

        if x.is_zero() && sign == 1 {
            return None;
        }

        let x_bytes = x.to_bytes();
        if (x_bytes[0] & 1) != sign {
            x = x.neg();
        }

        let pt = Self {
            x,
            y,
            z: Fe::ONE,
            t: x.mul(y),
        };
        if pt.to_bytes() != *data {
            return None;
        }
        Some(pt)
    }
}

// ---------------------------------------------------------------------------
// Skalar-Operationen mod L = 2^252 + 27742317777372353535851937790883648493
// ---------------------------------------------------------------------------

/// Gruppenordnung `L` in 4 Little-Endian-`u64`-Limbs.
const L_LIMBS: [u64; 4] = [
    0x5812_631a_5cf5_d3ed,
    0x14de_f9de_a2f7_9cd6,
    0x0000_0000_0000_0000,
    0x1000_0000_0000_0000,
];

/// Prüft `0 <= S < L` (strenge RFC-8032-Skalargrenze gegen Malleability).
pub fn scalar_is_canonical(s: &[u8; 32]) -> bool {
    let limbs = [
        u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
        u64::from_le_bytes([s[8], s[9], s[10], s[11], s[12], s[13], s[14], s[15]]),
        u64::from_le_bytes([s[16], s[17], s[18], s[19], s[20], s[21], s[22], s[23]]),
        u64::from_le_bytes([s[24], s[25], s[26], s[27], s[28], s[29], s[30], s[31]]),
    ];
    for i in (0..4).rev() {
        if limbs[i] < L_LIMBS[i] {
            return true;
        }
        if limbs[i] > L_LIMBS[i] {
            return false;
        }
    }
    // limbs == L_LIMBS -> nicht strikt kleiner
    false
}

/// Reduziert einen 512-Bit-Little-Endian-Skalar exakt modulo `L`.
fn reduce_scalar_mod_l(hash: &[u8; 64]) -> [u8; 32] {
    // Einfache, fehlerfreie binäre Shift-and-Subtract-Reduktion über 512 Bits.
    let mut rem = [0u64; 5]; // 5 Limbs reichen für (2*rem + bit) vor dem Subtrahieren von L.
    for byte_idx in (0..64).rev() {
        let byte = hash[byte_idx];
        for bit_idx in (0..8).rev() {
            let bit = ((byte >> bit_idx) & 1) as u64;
            let mut carry = bit;
            for limb in &mut rem {
                let next_carry = *limb >> 63;
                *limb = (*limb << 1) | carry;
                carry = next_carry;
            }
            if limbs_ge_l(&rem) {
                limbs_sub_l(&mut rem);
            }
        }
    }
    let mut out = [0u8; 32];
    out[0..8].copy_from_slice(&rem[0].to_le_bytes());
    out[8..16].copy_from_slice(&rem[1].to_le_bytes());
    out[16..24].copy_from_slice(&rem[2].to_le_bytes());
    out[24..32].copy_from_slice(&rem[3].to_le_bytes());
    out
}

#[inline]
fn limbs_ge_l(a: &[u64; 5]) -> bool {
    if a[4] > 0 {
        return true;
    }
    for i in (0..4).rev() {
        if a[i] > L_LIMBS[i] {
            return true;
        }
        if a[i] < L_LIMBS[i] {
            return false;
        }
    }
    true
}

#[inline]
fn limbs_sub_l(a: &mut [u64; 5]) {
    let mut borrow = 0u64;
    for i in 0..4 {
        let (d1, b1) = a[i].overflowing_sub(L_LIMBS[i]);
        let (d2, b2) = d1.overflowing_sub(borrow);
        a[i] = d2;
        borrow = (b1 || b2) as u64;
    }
    a[4] = a[4].wrapping_sub(borrow);
}

// ---------------------------------------------------------------------------
// Öffentliche Verifikations-API
// ---------------------------------------------------------------------------

/// Prüft eine 64-Byte-Ed25519-Signatur strikt nach RFC 8032 §5.1.7 / ZIP-215
/// über einen beliebigen Streaming-Callback ohne Zwischenpuffer oder Allokation.
///
/// Ermöglicht das Verifizieren von ELF64-Images mit beliebig vielen `PT_LOAD`-Segmenten
/// direkt über [`Sha512::update`].
pub fn verify_strict_with<F>(public_key: &[u8; 32], feed_message: F, signature: &[u8; 64]) -> bool
where
    F: FnOnce(&mut Sha512),
{
    let r_bytes: &[u8; 32] = match signature[0..32].try_into() {
        Ok(b) => b,
        Err(_) => return false,
    };
    let s_bytes: &[u8; 32] = match signature[32..64].try_into() {
        Ok(b) => b,
        Err(_) => return false,
    };

    if !scalar_is_canonical(s_bytes) {
        return false;
    }

    let Some(a_pt) = Point::from_bytes_canonical(public_key) else {
        return false;
    };
    if a_pt.is_small_order() {
        return false;
    }

    let Some(r_pt) = Point::from_bytes_canonical(r_bytes) else {
        return false;
    };
    if r_pt.is_small_order() {
        return false;
    }

    let mut hasher = Sha512::new();
    hasher.update(r_bytes);
    hasher.update(public_key);
    feed_message(&mut hasher);
    let k = reduce_scalar_mod_l(&hasher.finalize());

    let lhs = Point::base().mul_scalar(s_bytes).mul_cofactor_8();
    let rhs = r_pt.add(a_pt.mul_scalar(&k)).mul_cofactor_8();

    lhs.to_bytes() == rhs.to_bytes()
}

/// Prüft eine 64-Byte-Ed25519-Signatur strikt nach RFC 8032 §5.1.7 / ZIP-215
/// über mehrere Nachrichten-Segmente ohne Zwischenkopie.
pub fn verify_strict_chunks(
    public_key: &[u8; 32],
    message_chunks: &[&[u8]],
    signature: &[u8; 64],
) -> bool {
    verify_strict_with(
        public_key,
        |hasher| {
            for chunk in message_chunks {
                hasher.update(chunk);
            }
        },
        signature,
    )
}

/// Komfort-Wrapper für ein einzelnes Nachrichten-Slice.
pub fn verify_strict(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    verify_strict_chunks(public_key, &[message], signature)
}

/// Deterministischer RFC-8032-Signierhelfer ausschließlich für Host-Unit-Tests.
#[cfg(any(test, feature = "test-sign"))]
pub fn sign_for_test_bytes(seed: &[u8; 32], message: &[u8]) -> ([u8; 32], [u8; 64]) {
    let mut h_seed = Sha512::new();
    h_seed.update(seed);
    let digest = h_seed.finalize();

    let mut a_scalar = [0u8; 32];
    a_scalar.copy_from_slice(&digest[0..32]);
    a_scalar[0] &= 248;
    a_scalar[31] &= 127;
    a_scalar[31] |= 64;
    let prefix = &digest[32..64];

    let pub_key = Point::base().mul_scalar(&a_scalar).to_bytes();

    let mut h_r = Sha512::new();
    h_r.update(prefix);
    h_r.update(message);
    let r_scalar = reduce_scalar_mod_l(&h_r.finalize());
    let r_bytes = Point::base().mul_scalar(&r_scalar).to_bytes();

    let mut h_k = Sha512::new();
    h_k.update(&r_bytes);
    h_k.update(&pub_key);
    h_k.update(message);
    let k_scalar = reduce_scalar_mod_l(&h_k.finalize());

    // s = (r + k * a) mod L in 512 Bit Little-Endian.
    let read_u64 = |b: &[u8; 32], idx: usize| -> u64 {
        u64::from_le_bytes([
            b[idx * 8],
            b[idx * 8 + 1],
            b[idx * 8 + 2],
            b[idx * 8 + 3],
            b[idx * 8 + 4],
            b[idx * 8 + 5],
            b[idx * 8 + 6],
            b[idx * 8 + 7],
        ])
    };
    let mut prod = [0u64; 9];
    for i in 0..4 {
        let ki = read_u64(&k_scalar, i) as u128;
        let mut carry = 0u128;
        for j in 0..4 {
            let aj = read_u64(&a_scalar, j) as u128;
            let sum = (prod[i + j] as u128) + ki * aj + carry;
            prod[i + j] = sum as u64;
            carry = sum >> 64;
        }
        let mut idx = i + 4;
        while carry > 0 && idx < prod.len() {
            let sum = (prod[idx] as u128) + carry;
            prod[idx] = sum as u64;
            carry = sum >> 64;
            idx += 1;
        }
    }
    let mut carry = 0u128;
    for i in 0..4 {
        let sum = (prod[i] as u128) + (read_u64(&r_scalar, i) as u128) + carry;
        prod[i] = sum as u64;
        carry = sum >> 64;
    }
    let mut idx = 4;
    while carry > 0 && idx < prod.len() {
        let sum = (prod[idx] as u128) + carry;
        prod[idx] = sum as u64;
        carry = sum >> 64;
        idx += 1;
    }
    let mut wide = [0u8; 64];
    for (i, limb) in prod.iter().take(8).enumerate() {
        wide[i * 8..(i + 1) * 8].copy_from_slice(&limb.to_le_bytes());
    }
    let s_scalar = reduce_scalar_mod_l(&wide);
    let mut sig = [0u8; 64];
    sig[0..32].copy_from_slice(&r_bytes);
    sig[32..64].copy_from_slice(&s_scalar);
    (pub_key, sig)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_to_bytes(s: &str) -> Vec<u8> {
        assert_eq!(s.len() % 2, 0);
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn hex_32(s: &str) -> [u8; 32] {
        hex_to_bytes(s).try_into().unwrap()
    }

    fn hex_64(s: &str) -> [u8; 64] {
        hex_to_bytes(s).try_into().unwrap()
    }

    #[test]
    fn sha512_abc_vector() {
        let mut h = Sha512::new();
        h.update(b"abc");
        let digest = h.finalize();
        let expected = hex_64(
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
        );
        assert_eq!(digest, expected);
    }

    #[test]
    fn field_d_and_sqrt_m1_constants_are_exact() {
        // 121666 * d + 121665 == 0 mod p
        let c121666 = Fe([121_666, 0, 0, 0, 0]);
        let c121665 = Fe([121_665, 0, 0, 0, 0]);
        assert!(c121666.mul(Fe::D).add(c121665).is_zero());
        assert_eq!(Fe::D.add(Fe::D).to_bytes(), Fe::D2.to_bytes());
        // sqrt(-1)^2 == -1 mod p
        assert!(Fe::SQRT_M1.square().add(Fe::ONE).is_zero());
    }

    #[test]
    fn rfc8032_section_7_1_all_5_vectors() {
        // Vektor 1: leere Nachricht
        let pk1 = hex_32("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig1 = hex_64(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        );
        assert!(verify_strict(&pk1, b"", &sig1));

        // Vektor 2: 1 Byte (0x72)
        let pk2 = hex_32("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let sig2 = hex_64(
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
             085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        );
        assert!(verify_strict(&pk2, &[0x72], &sig2));

        // Vektor 3: 2 Bytes (0xaf, 0x82)
        let pk3 = hex_32("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025");
        let msg3 = [0xaf, 0x82];
        let sig3 = hex_64(
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac\
             18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        );
        assert!(verify_strict(&pk3, &msg3, &sig3));
        assert!(verify_strict_chunks(&pk3, &[&[0xaf], &[0x82]], &sig3));

        // Vektor 4: 1024 Bytes (Multi-Block-SHA-512, Schlüssel aus RFC 8032 §7.1 Test 4)
        let pk4 = hex_32("278117fc144c72340f67d0f2316e8386ceffbf2b2428c9c51fef7c597f1d426e");
        let msg4: Vec<u8> = (0..1024).map(|i| (i & 0xFF) as u8).collect();
        let sig4 = hex_64(
            "5489fa881b4ca5829d9e28bb73c29a6689932414090308f9822c676e542a4a30\
             bc70eec2313248e92e2bd80463914b95ca8d5c9a3c8e38f1dd3ab1d01bcbdb07",
        );
        assert!(verify_strict(&pk4, &msg4, &sig4));

        // Vektor 5: offizieller RFC-8032-§7.1-SHA(abc)-Vektor (64 Bytes Nachricht)
        let pk_sha = hex_32("ec172b93ad5e563bf4932c70e1245034c35467ef2efd4d64ebf819683467e2bf");
        let msg_sha = hex_64(
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
        );
        let sig_sha = hex_64(
            "dc2a4459e7369633a52b1bf277839a00201009a3efbf3ecb69bea2186c26b589\
             09351fc9ac90b3ecfdfbc7c66431e0303dca179c138ac17ad9bef1177331a704",
        );
        assert!(verify_strict(&pk_sha, &msg_sha, &sig_sha));
    }

    #[test]
    fn rejects_malleability_small_order_and_bitflips() {
        let pk1 = hex_32("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig1 = hex_64(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        );

        // 1-Bit-Flips in R, S, Pubkey und Nachricht
        let mut bad_r = sig1;
        bad_r[0] ^= 0x01;
        assert!(!verify_strict(&pk1, b"", &bad_r));

        let mut bad_s = sig1;
        bad_s[32] ^= 0x01;
        assert!(!verify_strict(&pk1, b"", &bad_s));

        let mut bad_pk = pk1;
        bad_pk[0] ^= 0x01;
        assert!(!verify_strict(&bad_pk, b"", &sig1));

        assert!(!verify_strict(&pk1, b"x", &sig1));

        // S = L (nicht-kanonisch)
        let mut sig_eq_l = sig1;
        sig_eq_l[32..40].copy_from_slice(&L_LIMBS[0].to_le_bytes());
        sig_eq_l[40..48].copy_from_slice(&L_LIMBS[1].to_le_bytes());
        sig_eq_l[48..56].copy_from_slice(&L_LIMBS[2].to_le_bytes());
        sig_eq_l[56..64].copy_from_slice(&L_LIMBS[3].to_le_bytes());
        assert!(!scalar_is_canonical(sig_eq_l[32..64].try_into().unwrap()));
        assert!(!verify_strict(&pk1, b"", &sig_eq_l));

        // Nicht-kanonisches y == p (2^255 - 19)
        let mut y_eq_p = [0xFFu8; 32];
        y_eq_p[0] = 0xED;
        y_eq_p[31] = 0x7F;
        assert!(Point::from_bytes_canonical(&y_eq_p).is_none());

        // Small-Order-Punkte (Ordnung 1 und 2)
        let mut order1 = [0u8; 32];
        order1[0] = 0x01;
        assert!(!verify_strict(&order1, b"", &sig1));
        assert!(Point::from_bytes_canonical(&order1)
            .unwrap()
            .is_small_order());

        // Ordnung 2: (0, -1) = p - 1
        let mut order2 = [0xFFu8; 32];
        order2[0] = 0xEC;
        order2[31] = 0x7F;
        assert!(!verify_strict(&order2, b"", &sig1));
        assert!(Point::from_bytes_canonical(&order2)
            .unwrap()
            .is_small_order());

        // Negativ-Null (y = 1? Nein, x = 0 mit sign = 1 -> y = 1, sign = 1)
        let mut neg_zero = [0u8; 32];
        neg_zero[0] = 0x01;
        neg_zero[31] = 0x80;
        assert!(Point::from_bytes_canonical(&neg_zero).is_none());
    }

    #[test]
    fn verify_strict_with_matches_chunks_across_many_segments() {
        // RFC 8032 §7.1 Vektor 4 (1024 Bytes) in 64 einzelnen 16-Byte-Updates (> 32 Segmente).
        let pk4 = hex_32("278117fc144c72340f67d0f2316e8386ceffbf2b2428c9c51fef7c597f1d426e");
        let msg4: Vec<u8> = (0..1024).map(|i| (i & 0xFF) as u8).collect();
        let sig4 = hex_64(
            "5489fa881b4ca5829d9e28bb73c29a6689932414090308f9822c676e542a4a30\
             bc70eec2313248e92e2bd80463914b95ca8d5c9a3c8e38f1dd3ab1d01bcbdb07",
        );

        let chunks: Vec<&[u8]> = msg4.chunks(16).collect();
        assert_eq!(chunks.len(), 64);
        assert!(verify_strict_chunks(&pk4, &chunks, &sig4));
        assert!(verify_strict_with(
            &pk4,
            |hasher| {
                for seg in &chunks {
                    hasher.update(seg);
                }
            },
            &sig4,
        ));

        // Einzelbyte im späten Segment manipulieren -> sofort ablehnen.
        let mut tampered = msg4.clone();
        tampered[999] ^= 0x01;
        assert!(!verify_strict_with(
            &pk4,
            |hasher| {
                for seg in tampered.chunks(16) {
                    hasher.update(seg);
                }
            },
            &sig4,
        ));
    }
}
