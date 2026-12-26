//! Kompakte, prozedurale Spline-Vektor-Font (quadratische Bézier-Kurven) für FerrumOS.
//!
//! Ersetzt Bitmap-/Pixelfonts im GOP-Bootscreen vollständig durch auflösungsunabhängige
//! quadratische Bézier-Splines (`OP_QUAD`) und Liniensegmente (`OP_LINE`), die mit
//! Subpixel-SDF-Anti-Aliasing in reiner Integer-Fixpunkt-Arithmetik (`1/16 px`) gerendert
//! werden – ideal für das `x86_64-unknown-uefi`-Target (`+soft-float`).

#![forbid(unsafe_code)]
#![allow(dead_code)]

/// Bytecode-Opcodes für die kompakte Spline-Kodierung (Koordinaten nutzen nur `0..=15`).
const M: u8 = 0xFC; // MoveTo: (M, p)
const L: u8 = 0xFD; // LineTo: (L, p)
const Q: u8 = 0xFE; // Quadratic Bézier: (Q, pc, p1)

/// Packt eine Gitterkoordinate `(x, y)` mit `x ∈ 0..=15`, `y ∈ 0..=15` in 1 Byte.
#[inline]
const fn p(x: u8, y: u8) -> u8 {
    (x << 4) | y
}

/// Beschreibung einer einzelnen Spline-Glyphe.
#[derive(Clone, Copy)]
pub struct Glyph {
    /// Proportionale Vorschubbreite in Gittereinheiten (Typisch `10`–`12`, Höhe ist immer `14`).
    pub advance: u8,
    /// Kompakter Bytecode (`M`, `L`, `Q` + gepackte Punkte).
    pub ops: &'static [u8],
}

// ---------------------------------------------------------------------------
// Großbuchstaben A–Z (Gitter: x = 0..=10, y = 0 oben .. 14 Grundlinie)
// ---------------------------------------------------------------------------

const G_A: &[u8] = &[
    M,
    p(0, 14),
    L,
    p(5, 0),
    L,
    p(10, 14),
    M,
    p(2, 9),
    L,
    p(8, 9),
];
const G_B: &[u8] = &[
    M,
    p(1, 14),
    L,
    p(1, 0),
    L,
    p(6, 0),
    Q,
    p(10, 0),
    p(10, 3),
    Q,
    p(10, 7),
    p(6, 7),
    L,
    p(1, 7),
    M,
    p(6, 7),
    Q,
    p(10, 7),
    p(10, 10),
    Q,
    p(10, 14),
    p(6, 14),
    L,
    p(1, 14),
];
const G_C: &[u8] = &[
    M,
    p(10, 3),
    Q,
    p(9, 0),
    p(5, 0),
    Q,
    p(0, 0),
    p(0, 7),
    Q,
    p(0, 14),
    p(5, 14),
    Q,
    p(9, 14),
    p(10, 11),
];
const G_D: &[u8] = &[
    M,
    p(1, 14),
    L,
    p(1, 0),
    L,
    p(5, 0),
    Q,
    p(10, 0),
    p(10, 7),
    Q,
    p(10, 14),
    p(5, 14),
    L,
    p(1, 14),
];
const G_E: &[u8] = &[
    M,
    p(9, 0),
    L,
    p(1, 0),
    L,
    p(1, 14),
    L,
    p(9, 14),
    M,
    p(1, 7),
    L,
    p(7, 7),
];
const G_F: &[u8] = &[M, p(9, 0), L, p(1, 0), L, p(1, 14), M, p(1, 7), L, p(7, 7)];
const G_G: &[u8] = &[
    M,
    p(10, 3),
    Q,
    p(9, 0),
    p(5, 0),
    Q,
    p(0, 0),
    p(0, 7),
    Q,
    p(0, 14),
    p(5, 14),
    Q,
    p(10, 14),
    p(10, 8),
    L,
    p(6, 8),
];
const G_H: &[u8] = &[
    M,
    p(1, 0),
    L,
    p(1, 14),
    M,
    p(9, 0),
    L,
    p(9, 14),
    M,
    p(1, 7),
    L,
    p(9, 7),
];
const G_I: &[u8] = &[M, p(1, 0), L, p(1, 14)];
const G_J: &[u8] = &[
    M,
    p(8, 0),
    L,
    p(8, 10),
    Q,
    p(8, 14),
    p(4, 14),
    Q,
    p(0, 14),
    p(0, 10),
];
const G_K: &[u8] = &[
    M,
    p(1, 0),
    L,
    p(1, 14),
    M,
    p(9, 0),
    L,
    p(1, 8),
    M,
    p(3, 6),
    L,
    p(9, 14),
];
const G_L: &[u8] = &[M, p(1, 0), L, p(1, 14), L, p(9, 14)];
const G_M: &[u8] = &[
    M,
    p(0, 14),
    L,
    p(0, 0),
    L,
    p(5, 8),
    L,
    p(10, 0),
    L,
    p(10, 14),
];
const G_N: &[u8] = &[M, p(1, 14), L, p(1, 0), L, p(9, 14), L, p(9, 0)];
const G_O: &[u8] = &[
    M,
    p(5, 0),
    Q,
    p(10, 0),
    p(10, 7),
    Q,
    p(10, 14),
    p(5, 14),
    Q,
    p(0, 14),
    p(0, 7),
    Q,
    p(0, 0),
    p(5, 0),
];
const G_P: &[u8] = &[
    M,
    p(1, 14),
    L,
    p(1, 0),
    L,
    p(6, 0),
    Q,
    p(10, 0),
    p(10, 4),
    Q,
    p(10, 8),
    p(6, 8),
    L,
    p(1, 8),
];
const G_Q: &[u8] = &[
    M,
    p(5, 0),
    Q,
    p(10, 0),
    p(10, 7),
    Q,
    p(10, 14),
    p(5, 14),
    Q,
    p(0, 14),
    p(0, 7),
    Q,
    p(0, 0),
    p(5, 0),
    M,
    p(6, 10),
    L,
    p(10, 14),
];
const G_R: &[u8] = &[
    M,
    p(1, 14),
    L,
    p(1, 0),
    L,
    p(6, 0),
    Q,
    p(10, 0),
    p(10, 3),
    Q,
    p(10, 7),
    p(6, 7),
    L,
    p(1, 7),
    M,
    p(6, 7),
    L,
    p(10, 14),
];
const G_S: &[u8] = &[
    M,
    p(9, 3),
    Q,
    p(9, 0),
    p(5, 0),
    Q,
    p(1, 0),
    p(1, 3),
    Q,
    p(1, 6),
    p(5, 7),
    Q,
    p(10, 8),
    p(10, 11),
    Q,
    p(10, 14),
    p(5, 14),
    Q,
    p(0, 14),
    p(0, 11),
];
const G_T: &[u8] = &[M, p(0, 0), L, p(10, 0), M, p(5, 0), L, p(5, 14)];
const G_U: &[u8] = &[
    M,
    p(1, 0),
    L,
    p(1, 9),
    Q,
    p(1, 14),
    p(5, 14),
    Q,
    p(9, 14),
    p(9, 9),
    L,
    p(9, 0),
];
const G_V: &[u8] = &[M, p(0, 0), L, p(5, 14), L, p(10, 0)];
const G_W: &[u8] = &[
    M,
    p(0, 0),
    L,
    p(2, 14),
    L,
    p(5, 6),
    L,
    p(8, 14),
    L,
    p(10, 0),
];
const G_X: &[u8] = &[M, p(1, 0), L, p(9, 14), M, p(9, 0), L, p(1, 14)];
const G_Y: &[u8] = &[M, p(0, 0), L, p(5, 7), L, p(10, 0), M, p(5, 7), L, p(5, 14)];
const G_Z: &[u8] = &[M, p(1, 0), L, p(9, 0), L, p(1, 14), L, p(9, 14)];

// ---------------------------------------------------------------------------
// Kleinbuchstaben a–z (Grundlinie y = 14, x-Höhe y = 5..=14, Oberlängen y = 0,
// Unterlängen bis y = 15 im 4-Bit-Gitter)
// ---------------------------------------------------------------------------

const GL_A: &[u8] = &[
    M,
    p(2, 7),
    Q,
    p(5, 4),
    p(8, 7),
    L,
    p(8, 14),
    M,
    p(8, 9),
    Q,
    p(2, 8),
    p(1, 11),
    Q,
    p(1, 14),
    p(5, 14),
    Q,
    p(7, 14),
    p(8, 12),
];
const GL_B: &[u8] = &[
    M,
    p(1, 0),
    L,
    p(1, 14),
    M,
    p(1, 8),
    Q,
    p(3, 5),
    p(6, 5),
    Q,
    p(9, 5),
    p(9, 10),
    Q,
    p(9, 14),
    p(5, 14),
    Q,
    p(2, 14),
    p(1, 12),
];
const GL_C: &[u8] = &[
    M,
    p(8, 7),
    Q,
    p(7, 5),
    p(4, 5),
    Q,
    p(1, 5),
    p(1, 10),
    Q,
    p(1, 14),
    p(5, 14),
    Q,
    p(7, 14),
    p(8, 12),
];
const GL_D: &[u8] = &[
    M,
    p(8, 0),
    L,
    p(8, 14),
    M,
    p(8, 8),
    Q,
    p(6, 5),
    p(3, 5),
    Q,
    p(0, 5),
    p(0, 10),
    Q,
    p(0, 14),
    p(4, 14),
    Q,
    p(7, 14),
    p(8, 12),
];
const GL_E: &[u8] = &[
    M,
    p(1, 9),
    L,
    p(8, 9),
    Q,
    p(8, 5),
    p(5, 5),
    Q,
    p(1, 5),
    p(1, 10),
    Q,
    p(1, 14),
    p(5, 14),
    Q,
    p(7, 14),
    p(8, 12),
];
const GL_F: &[u8] = &[
    M,
    p(7, 1),
    Q,
    p(4, 0),
    p(4, 3),
    L,
    p(4, 14),
    M,
    p(1, 6),
    L,
    p(7, 6),
];
const GL_G: &[u8] = &[
    M,
    p(8, 5),
    L,
    p(8, 13),
    Q,
    p(8, 15),
    p(4, 15),
    Q,
    p(2, 15),
    p(1, 14),
    M,
    p(8, 8),
    Q,
    p(6, 5),
    p(3, 5),
    Q,
    p(0, 5),
    p(0, 9),
    Q,
    p(0, 12),
    p(4, 12),
    Q,
    p(7, 12),
    p(8, 10),
];
const GL_H: &[u8] = &[
    M,
    p(1, 0),
    L,
    p(1, 14),
    M,
    p(1, 9),
    Q,
    p(2, 5),
    p(5, 5),
    Q,
    p(8, 5),
    p(8, 8),
    L,
    p(8, 14),
];
const GL_I: &[u8] = &[M, p(1, 5), L, p(1, 14), M, p(1, 1), L, p(1, 2)];
const GL_J: &[u8] = &[
    M,
    p(3, 5),
    L,
    p(3, 13),
    Q,
    p(3, 15),
    p(1, 15),
    Q,
    p(0, 15),
    p(0, 14),
    M,
    p(3, 1),
    L,
    p(3, 2),
];
const GL_K: &[u8] = &[
    M,
    p(1, 0),
    L,
    p(1, 14),
    M,
    p(8, 5),
    L,
    p(1, 10),
    M,
    p(3, 9),
    L,
    p(8, 14),
];
const GL_L: &[u8] = &[M, p(1, 0), L, p(1, 13), Q, p(1, 14), p(3, 14)];
const GL_M: &[u8] = &[
    M,
    p(1, 14),
    L,
    p(1, 5),
    M,
    p(1, 8),
    Q,
    p(2, 5),
    p(4, 5),
    Q,
    p(6, 5),
    p(6, 8),
    L,
    p(6, 14),
    M,
    p(6, 8),
    Q,
    p(7, 5),
    p(9, 5),
    Q,
    p(11, 5),
    p(11, 8),
    L,
    p(11, 14),
];
const GL_N: &[u8] = &[
    M,
    p(1, 14),
    L,
    p(1, 5),
    M,
    p(1, 8),
    Q,
    p(2, 5),
    p(5, 5),
    Q,
    p(8, 5),
    p(8, 8),
    L,
    p(8, 14),
];
const GL_O: &[u8] = &[
    M,
    p(5, 5),
    Q,
    p(9, 5),
    p(9, 10),
    Q,
    p(9, 14),
    p(5, 14),
    Q,
    p(1, 14),
    p(1, 10),
    Q,
    p(1, 5),
    p(5, 5),
];
const GL_P: &[u8] = &[
    M,
    p(1, 15),
    L,
    p(1, 5),
    M,
    p(1, 7),
    Q,
    p(3, 5),
    p(6, 5),
    Q,
    p(9, 5),
    p(9, 9),
    Q,
    p(9, 12),
    p(5, 12),
    Q,
    p(2, 12),
    p(1, 10),
];
const GL_Q: &[u8] = &[
    M,
    p(8, 15),
    L,
    p(8, 5),
    M,
    p(8, 7),
    Q,
    p(6, 5),
    p(3, 5),
    Q,
    p(0, 5),
    p(0, 9),
    Q,
    p(0, 12),
    p(4, 12),
    Q,
    p(7, 12),
    p(8, 10),
];
const GL_R: &[u8] = &[M, p(1, 14), L, p(1, 5), M, p(1, 8), Q, p(3, 5), p(7, 5)];
const GL_S: &[u8] = &[
    M,
    p(8, 7),
    Q,
    p(7, 5),
    p(4, 5),
    Q,
    p(1, 5),
    p(1, 7),
    Q,
    p(1, 9),
    p(5, 10),
    Q,
    p(8, 11),
    p(8, 12),
    Q,
    p(8, 14),
    p(4, 14),
    Q,
    p(1, 14),
    p(1, 12),
];
const GL_T: &[u8] = &[
    M,
    p(4, 1),
    L,
    p(4, 12),
    Q,
    p(4, 14),
    p(7, 14),
    M,
    p(1, 5),
    L,
    p(7, 5),
];
const GL_U: &[u8] = &[
    M,
    p(1, 5),
    L,
    p(1, 11),
    Q,
    p(1, 14),
    p(5, 14),
    Q,
    p(8, 14),
    p(8, 11),
    L,
    p(8, 5),
];
const GL_V: &[u8] = &[M, p(1, 5), L, p(5, 14), L, p(9, 5)];
const GL_W: &[u8] = &[
    M,
    p(0, 5),
    L,
    p(2, 14),
    L,
    p(5, 8),
    L,
    p(8, 14),
    L,
    p(10, 5),
];
const GL_X: &[u8] = &[M, p(1, 5), L, p(8, 14), M, p(8, 5), L, p(1, 14)];
const GL_Y: &[u8] = &[
    M,
    p(1, 5),
    L,
    p(4, 12),
    M,
    p(8, 5),
    Q,
    p(6, 10),
    p(3, 15),
    L,
    p(1, 15),
];
const GL_Z: &[u8] = &[M, p(1, 5), L, p(8, 5), L, p(1, 14), L, p(8, 14)];

// ---------------------------------------------------------------------------
// Ziffern 0–9
// ---------------------------------------------------------------------------

const G_0: &[u8] = &[
    M,
    p(5, 0),
    Q,
    p(9, 0),
    p(9, 7),
    Q,
    p(9, 14),
    p(5, 14),
    Q,
    p(1, 14),
    p(1, 7),
    Q,
    p(1, 0),
    p(5, 0),
    M,
    p(2, 11),
    L,
    p(8, 3),
];
const G_1: &[u8] = &[
    M,
    p(2, 3),
    L,
    p(5, 0),
    L,
    p(5, 14),
    M,
    p(2, 14),
    L,
    p(8, 14),
];
const G_2: &[u8] = &[
    M,
    p(1, 4),
    Q,
    p(1, 0),
    p(5, 0),
    Q,
    p(9, 0),
    p(9, 4),
    Q,
    p(9, 7),
    p(1, 14),
    L,
    p(9, 14),
];
const G_3: &[u8] = &[
    M,
    p(1, 2),
    Q,
    p(2, 0),
    p(5, 0),
    Q,
    p(9, 0),
    p(9, 3),
    Q,
    p(9, 7),
    p(4, 7),
    Q,
    p(10, 7),
    p(10, 11),
    Q,
    p(10, 14),
    p(5, 14),
    Q,
    p(1, 14),
    p(1, 12),
];
const G_4: &[u8] = &[M, p(7, 14), L, p(7, 0), L, p(0, 9), L, p(10, 9)];
const G_5: &[u8] = &[
    M,
    p(9, 0),
    L,
    p(1, 0),
    L,
    p(1, 6),
    L,
    p(5, 6),
    Q,
    p(9, 6),
    p(9, 10),
    Q,
    p(9, 14),
    p(5, 14),
    Q,
    p(1, 14),
    p(1, 11),
];
const G_6: &[u8] = &[
    M,
    p(8, 2),
    Q,
    p(7, 0),
    p(5, 0),
    Q,
    p(1, 0),
    p(1, 7),
    Q,
    p(1, 14),
    p(5, 14),
    Q,
    p(9, 14),
    p(9, 10),
    Q,
    p(9, 6),
    p(5, 6),
    Q,
    p(1, 6),
    p(1, 10),
];
const G_7: &[u8] = &[M, p(1, 0), L, p(9, 0), Q, p(6, 6), p(3, 14)];
const G_8: &[u8] = &[
    M,
    p(5, 7),
    Q,
    p(1, 7),
    p(1, 3),
    Q,
    p(1, 0),
    p(5, 0),
    Q,
    p(9, 0),
    p(9, 3),
    Q,
    p(9, 7),
    p(5, 7),
    Q,
    p(0, 7),
    p(0, 11),
    Q,
    p(0, 14),
    p(5, 14),
    Q,
    p(10, 14),
    p(10, 11),
    Q,
    p(10, 7),
    p(5, 7),
];
const G_9: &[u8] = &[
    M,
    p(2, 12),
    Q,
    p(3, 14),
    p(5, 14),
    Q,
    p(9, 14),
    p(9, 7),
    Q,
    p(9, 0),
    p(5, 0),
    Q,
    p(1, 0),
    p(1, 4),
    Q,
    p(1, 8),
    p(5, 8),
    Q,
    p(9, 8),
    p(9, 4),
];

// ---------------------------------------------------------------------------
// Satzzeichen
// ---------------------------------------------------------------------------

const G_DOT: &[u8] = &[M, p(1, 13), L, p(1, 14)];
const G_MIDDOT: &[u8] = &[M, p(2, 7), L, p(2, 8)];
const G_COMMA: &[u8] = &[M, p(2, 12), Q, p(2, 14), p(0, 15)];
const G_COLON: &[u8] = &[M, p(1, 4), L, p(1, 5), M, p(1, 11), L, p(1, 12)];
const G_DASH: &[u8] = &[M, p(1, 7), L, p(6, 7)];
const G_UNDER: &[u8] = &[M, p(0, 14), L, p(8, 14)];
const G_EXCL: &[u8] = &[M, p(1, 0), L, p(1, 9), M, p(1, 13), L, p(1, 14)];
const G_SLASH: &[u8] = &[M, p(0, 14), L, p(6, 0)];
const G_LBRACK: &[u8] = &[M, p(4, 0), L, p(1, 0), L, p(1, 14), L, p(4, 14)];
const G_RBRACK: &[u8] = &[M, p(1, 0), L, p(4, 0), L, p(4, 14), L, p(1, 14)];
const G_LPAREN: &[u8] = &[M, p(4, 0), Q, p(0, 7), p(4, 14)];
const G_RPAREN: &[u8] = &[M, p(0, 0), Q, p(4, 7), p(0, 14)];
const G_PLUS: &[u8] = &[M, p(4, 3), L, p(4, 11), M, p(0, 7), L, p(8, 7)];
const G_EQ: &[u8] = &[M, p(1, 5), L, p(8, 5), M, p(1, 9), L, p(8, 9)];
const G_PIPE: &[u8] = &[M, p(3, 0), L, p(3, 14)];
const G_TILDE: &[u8] = &[M, p(0, 8), Q, p(2, 4), p(4, 7), Q, p(6, 10), p(8, 6)];
const G_AMP: &[u8] = &[
    M,
    p(9, 14),
    L,
    p(3, 6),
    Q,
    p(1, 3),
    p(3, 1),
    Q,
    p(6, 0),
    p(7, 3),
    Q,
    p(7, 5),
    p(3, 8),
    Q,
    p(0, 10),
    p(2, 13),
    Q,
    p(5, 15),
    p(9, 9),
];
const G_GT: &[u8] = &[M, p(1, 3), L, p(7, 7), L, p(1, 11)];
const G_LT: &[u8] = &[M, p(7, 3), L, p(1, 7), L, p(7, 11)];
const G_AT: &[u8] = &[
    M,
    p(9, 12),
    Q,
    p(5, 15),
    p(2, 12),
    Q,
    p(0, 7),
    p(3, 2),
    Q,
    p(7, 0),
    p(10, 4),
    L,
    p(10, 9),
    Q,
    p(9, 11),
    p(7, 10),
    L,
    p(7, 5),
    Q,
    p(5, 4),
    p(4, 7),
    Q,
    p(4, 10),
    p(7, 10),
];
const G_PCT: &[u8] = &[
    M,
    p(1, 14),
    L,
    p(9, 0),
    M,
    p(2, 1),
    Q,
    p(4, 1),
    p(4, 3),
    Q,
    p(4, 5),
    p(2, 5),
    Q,
    p(0, 5),
    p(0, 3),
    Q,
    p(0, 1),
    p(2, 1),
    M,
    p(8, 9),
    Q,
    p(10, 9),
    p(10, 11),
    Q,
    p(10, 13),
    p(8, 13),
    Q,
    p(6, 13),
    p(6, 11),
    Q,
    p(6, 9),
    p(8, 9),
];
// ---------------------------------------------------------------------------
// Griechische Großbuchstaben für `Ϝ` (Digamma), `Ω` (Omega), `Σ` (Sigma)
// Grundlinie y = 14 (identisch zu A–Z und a–z).
// ---------------------------------------------------------------------------

/// Altgriechisches großes Digamma (`Ϝ`, U+03DC, entspricht `F`).
const TG_DIGAMMA: &[u8] = &[
    M,
    p(1, 0),
    L,
    p(10, 0),
    L,
    p(10, 2),
    M,
    p(2, 0),
    L,
    p(2, 14),
    M,
    p(0, 14),
    L,
    p(4, 14),
    M,
    p(2, 7),
    L,
    p(8, 7),
];

/// Griechisches großes Omega (`Ω`, U+03A9, entspricht `O`).
const TG_OMEGA: &[u8] = &[
    M,
    p(0, 14),
    L,
    p(4, 14),
    L,
    p(4, 12),
    Q,
    p(0, 10),
    p(0, 6),
    Q,
    p(0, 0),
    p(6, 0),
    Q,
    p(12, 0),
    p(12, 6),
    Q,
    p(12, 10),
    p(8, 12),
    L,
    p(8, 14),
    L,
    p(12, 14),
];

/// Griechisches großes Sigma (`Σ`, U+03A3, entspricht `S`).
const TG_SIGMA: &[u8] = &[
    M,
    p(10, 2),
    L,
    p(10, 0),
    L,
    p(1, 0),
    L,
    p(6, 7),
    L,
    p(1, 14),
    L,
    p(10, 14),
    L,
    p(10, 12),
];

/// Glyphenfolge für den Haupttitel **`ϜerrumΩΣ`** (nur `Ϝ`, `Ω`, `Σ` griechisch/groß).
pub const TITLE_GREEK_GLYPHS: &[Glyph] = &[
    Glyph {
        advance: 12,
        ops: TG_DIGAMMA,
    },
    Glyph {
        advance: 11,
        ops: GL_E,
    },
    Glyph {
        advance: 9,
        ops: GL_R,
    },
    Glyph {
        advance: 9,
        ops: GL_R,
    },
    Glyph {
        advance: 11,
        ops: GL_U,
    },
    Glyph {
        advance: 14,
        ops: GL_M,
    },
    Glyph {
        advance: 14,
        ops: TG_OMEGA,
    },
    Glyph {
        advance: 12,
        ops: TG_SIGMA,
    },
];

/// Markiert die drei animierten griechischen Buchstaben (`Ϝ`, `Ω`, `Σ`) im Haupttitel.
pub const TITLE_IS_GREEK: [bool; 8] = [true, false, false, false, false, false, true, true];

/// Liefert die Spline-Glyphe für ein Unicode-Zeichen (inkl. `Ϝ`, `Ω`, `Σ`).
pub fn lookup_char(ch: char) -> Glyph {
    match ch {
        'Ϝ' => Glyph {
            advance: 12,
            ops: TG_DIGAMMA,
        },
        'Ω' => Glyph {
            advance: 14,
            ops: TG_OMEGA,
        },
        'Σ' => Glyph {
            advance: 12,
            ops: TG_SIGMA,
        },
        '·' => Glyph {
            advance: 5,
            ops: G_MIDDOT,
        },
        c if c.is_ascii() => lookup_glyph(c as u8),
        _ => Glyph {
            advance: 8,
            ops: G_EMPTY,
        },
    }
}

/// Berechnet die Gesamtbreite einer Glyphenfolge in Pixeln (`cap_h_px` Höhe).
pub fn measure_glyphs_px(glyphs: &[Glyph], cap_h_px: i32, tracking_units: i32) -> i32 {
    if glyphs.is_empty() {
        return 0;
    }
    let mut units: i32 = 0;
    for (idx, g) in glyphs.iter().enumerate() {
        units += g.advance as i32;
        if idx + 1 < glyphs.len() {
            units += tracking_units;
        }
    }
    (units * cap_h_px) / 14
}

const G_EMPTY: &[u8] = &[];

/// Liefert die Spline-Glyphe für ein ASCII-Zeichen (echt proportional, inkl. Kleinbuchstaben `a–z`).
pub fn lookup_glyph(ch: u8) -> Glyph {
    match ch {
        b'a' => Glyph {
            advance: 9,
            ops: GL_A,
        },
        b'b' => Glyph {
            advance: 10,
            ops: GL_B,
        },
        b'c' => Glyph {
            advance: 9,
            ops: GL_C,
        },
        b'd' => Glyph {
            advance: 10,
            ops: GL_D,
        },
        b'e' => Glyph {
            advance: 9,
            ops: GL_E,
        },
        b'f' => Glyph {
            advance: 7,
            ops: GL_F,
        },
        b'g' => Glyph {
            advance: 10,
            ops: GL_G,
        },
        b'h' => Glyph {
            advance: 9,
            ops: GL_H,
        },
        b'i' => Glyph {
            advance: 4,
            ops: GL_I,
        },
        b'j' => Glyph {
            advance: 5,
            ops: GL_J,
        },
        b'k' => Glyph {
            advance: 9,
            ops: GL_K,
        },
        b'l' => Glyph {
            advance: 4,
            ops: GL_L,
        },
        b'm' => Glyph {
            advance: 13,
            ops: GL_M,
        },
        b'n' => Glyph {
            advance: 9,
            ops: GL_N,
        },
        b'o' => Glyph {
            advance: 10,
            ops: GL_O,
        },
        b'p' => Glyph {
            advance: 10,
            ops: GL_P,
        },
        b'q' => Glyph {
            advance: 10,
            ops: GL_Q,
        },
        b'r' => Glyph {
            advance: 7,
            ops: GL_R,
        },
        b's' => Glyph {
            advance: 9,
            ops: GL_S,
        },
        b't' => Glyph {
            advance: 7,
            ops: GL_T,
        },
        b'u' => Glyph {
            advance: 9,
            ops: GL_U,
        },
        b'v' => Glyph {
            advance: 10,
            ops: GL_V,
        },
        b'w' => Glyph {
            advance: 12,
            ops: GL_W,
        },
        b'x' => Glyph {
            advance: 9,
            ops: GL_X,
        },
        b'y' => Glyph {
            advance: 9,
            ops: GL_Y,
        },
        b'z' => Glyph {
            advance: 9,
            ops: GL_Z,
        },
        b'A' => Glyph {
            advance: 12,
            ops: G_A,
        },
        b'B' => Glyph {
            advance: 12,
            ops: G_B,
        },
        b'C' => Glyph {
            advance: 12,
            ops: G_C,
        },
        b'D' => Glyph {
            advance: 12,
            ops: G_D,
        },
        b'E' => Glyph {
            advance: 11,
            ops: G_E,
        },
        b'F' => Glyph {
            advance: 10,
            ops: G_F,
        },
        b'G' => Glyph {
            advance: 12,
            ops: G_G,
        },
        b'H' => Glyph {
            advance: 11,
            ops: G_H,
        },
        b'I' => Glyph {
            advance: 4,
            ops: G_I,
        },
        b'J' => Glyph {
            advance: 9,
            ops: G_J,
        },
        b'K' => Glyph {
            advance: 11,
            ops: G_K,
        },
        b'L' => Glyph {
            advance: 10,
            ops: G_L,
        },
        b'M' => Glyph {
            advance: 13,
            ops: G_M,
        },
        b'N' => Glyph {
            advance: 11,
            ops: G_N,
        },
        b'O' => Glyph {
            advance: 12,
            ops: G_O,
        },
        b'P' => Glyph {
            advance: 11,
            ops: G_P,
        },
        b'Q' => Glyph {
            advance: 12,
            ops: G_Q,
        },
        b'R' => Glyph {
            advance: 11,
            ops: G_R,
        },
        b'S' => Glyph {
            advance: 11,
            ops: G_S,
        },
        b'T' => Glyph {
            advance: 11,
            ops: G_T,
        },
        b'U' => Glyph {
            advance: 11,
            ops: G_U,
        },
        b'V' => Glyph {
            advance: 12,
            ops: G_V,
        },
        b'W' => Glyph {
            advance: 13,
            ops: G_W,
        },
        b'X' => Glyph {
            advance: 11,
            ops: G_X,
        },
        b'Y' => Glyph {
            advance: 11,
            ops: G_Y,
        },
        b'Z' => Glyph {
            advance: 10,
            ops: G_Z,
        },
        b'0' => Glyph {
            advance: 10,
            ops: G_0,
        },
        b'1' => Glyph {
            advance: 8,
            ops: G_1,
        },
        b'2' => Glyph {
            advance: 10,
            ops: G_2,
        },
        b'3' => Glyph {
            advance: 10,
            ops: G_3,
        },
        b'4' => Glyph {
            advance: 11,
            ops: G_4,
        },
        b'5' => Glyph {
            advance: 10,
            ops: G_5,
        },
        b'6' => Glyph {
            advance: 10,
            ops: G_6,
        },
        b'7' => Glyph {
            advance: 10,
            ops: G_7,
        },
        b'8' => Glyph {
            advance: 11,
            ops: G_8,
        },
        b'9' => Glyph {
            advance: 10,
            ops: G_9,
        },
        b'.' => Glyph {
            advance: 4,
            ops: G_DOT,
        },
        b',' => Glyph {
            advance: 4,
            ops: G_COMMA,
        },
        b':' => Glyph {
            advance: 4,
            ops: G_COLON,
        },
        b'-' => Glyph {
            advance: 8,
            ops: G_DASH,
        },
        b'_' => Glyph {
            advance: 10,
            ops: G_UNDER,
        },
        b'!' => Glyph {
            advance: 4,
            ops: G_EXCL,
        },
        b'/' => Glyph {
            advance: 8,
            ops: G_SLASH,
        },
        b'[' => Glyph {
            advance: 6,
            ops: G_LBRACK,
        },
        b']' => Glyph {
            advance: 6,
            ops: G_RBRACK,
        },
        b'(' => Glyph {
            advance: 6,
            ops: G_LPAREN,
        },
        b')' => Glyph {
            advance: 6,
            ops: G_RPAREN,
        },
        b'+' => Glyph {
            advance: 10,
            ops: G_PLUS,
        },
        b'=' => Glyph {
            advance: 10,
            ops: G_EQ,
        },
        b'%' => Glyph {
            advance: 12,
            ops: G_PCT,
        },
        b'|' => Glyph {
            advance: 6,
            ops: G_PIPE,
        },
        b'~' => Glyph {
            advance: 9,
            ops: G_TILDE,
        },
        b'&' => Glyph {
            advance: 11,
            ops: G_AMP,
        },
        b'>' => Glyph {
            advance: 9,
            ops: G_GT,
        },
        b'<' => Glyph {
            advance: 9,
            ops: G_LT,
        },
        b'@' => Glyph {
            advance: 12,
            ops: G_AT,
        },
        b' ' => Glyph {
            advance: 6,
            ops: G_EMPTY,
        },
        _ => Glyph {
            advance: 7,
            ops: G_EMPTY,
        },
    }
}

/// Berechnet die vorberechnete Fixpunkt-Reziproke `(1 << 32) / (bax² + bay²)` für
/// divisionsfreie Distanzberechnung.
#[inline]
fn calc_inv_len_sq_q32(ax: i32, ay: i32, bx: i32, by: i32) -> u32 {
    let bax = bx - ax;
    let bay = by - ay;
    let len_sq = (bax as i64) * (bax as i64) + (bay as i64) * (bay as i64);
    if len_sq > 0 && len_sq <= (1i64 << 32) {
        ((1u64 << 32) / (len_sq as u64)).min(u32::MAX as u64) as u32
    } else {
        0
    }
}

/// Ein tesselliertes Liniensegment in Fixpunkt-Koordinaten (`1/16 px`).
///
/// Speichert neben den Endpunkten die Bounding-Box (für Scanline-Y-Pruning)
/// sowie die Fixpunkt-Reziproke `inv_len_sq_q32 = (1 << 32) / (bax² + bay²)`
/// für divisionsfreie Distanzberechnung in [`dist_sq_seg_fast`].
#[derive(Clone, Copy, Default)]
pub struct SegI32 {
    pub ax: i32,
    pub ay: i32,
    pub bx: i32,
    pub by: i32,
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
    pub inv_len_sq_q32: u32,
}

impl SegI32 {
    /// Erzeugt ein Segment und berechnet Bounding-Box und `inv_len_sq_q32` vor.
    #[inline]
    pub fn new(ax: i32, ay: i32, bx: i32, by: i32) -> Self {
        Self {
            ax,
            ay,
            bx,
            by,
            min_x: ax.min(bx),
            max_x: ax.max(bx),
            min_y: ay.min(by),
            max_y: ay.max(by),
            inv_len_sq_q32: calc_inv_len_sq_q32(ax, ay, bx, by),
        }
    }
}

/// Kompaktes tesselliertes Liniensegment (`20 B`) in Fixpunkt-Koordinaten (`1/16 px`)
/// für stack-sparsame Renderer ohne vorberechnete Bounding-Box.
///
/// `[SegCompact; 64]` belegt nur `1.280 B` auf dem Stack (statt `2.816 B` bei `SegI32`).
#[derive(Clone, Copy, Default)]
pub struct SegCompact {
    pub ax: i32,
    pub ay: i32,
    pub bx: i32,
    pub by: i32,
    pub inv_len_sq_q32: u32,
}

impl SegCompact {
    /// Erzeugt ein kompaktes Segment und berechnet `inv_len_sq_q32` vor.
    #[inline]
    pub fn new(ax: i32, ay: i32, bx: i32, by: i32) -> Self {
        Self {
            ax,
            ay,
            bx,
            by,
            inv_len_sq_q32: calc_inv_len_sq_q32(ax, ay, bx, by),
        }
    }
}

/// Kompakte Sinus-LUT (`[-127..=127]`, 32 Schritte = 1 Periode) für organische
/// Bézier-Kontrollpunkt-Animationen ohne `soft-float`.
const SIN_LUT_32: [i8; 32] = [
    0, 25, 49, 71, 90, 106, 117, 125, 127, 125, 117, 106, 90, 71, 49, 25, 0, -25, -49, -71, -90,
    -106, -117, -125, -127, -125, -117, -106, -90, -71, -49, -25,
];

#[inline]
pub fn sin_lut(phase: u32) -> i32 {
    SIN_LUT_32[(phase as usize) & 31] as i32
}

/// Gemeinsamer Tessellierungs-Kern für [`tessellate_glyph`] und [`tessellate_glyph_compact`].
#[allow(clippy::too_many_arguments)]
fn tessellate_glyph_with<F: FnMut(usize, i32, i32, i32, i32)>(
    glyph: Glyph,
    origin_x_q4: i32,
    origin_y_q4: i32,
    cap_h_q4: i32,
    quad_steps: usize,
    morph_phase: u32,
    morph_amp_q4: i32,
    slant_q8: i32,
    max_out: usize,
    mut emit: F,
) -> usize {
    let baseline_y_q4 = origin_y_q4 + cap_h_q4;
    let scale_x = |vx: u8, y_q4: i32| -> i32 {
        let base = origin_x_q4 + (vx as i32 * cap_h_q4) / 14;
        if slant_q8 != 0 {
            base + (((baseline_y_q4 - y_q4) * slant_q8) >> 8)
        } else {
            base
        }
    };
    let scale_y = |vy: u8| -> i32 { origin_y_q4 + (vy as i32 * cap_h_q4) / 14 };
    let ops = glyph.ops;
    let mut i = 0;
    let mut count = 0;
    let mut cx = origin_x_q4;
    let mut cy = origin_y_q4;
    let mut pt_idx: u32 = 0;
    let steps = quad_steps.max(1) as i32;

    while i < ops.len() {
        match ops[i] {
            M if i + 1 < ops.len() => {
                let pt = ops[i + 1];
                cy = scale_y(pt & 0x0F);
                cx = scale_x(pt >> 4, cy);
                if morph_amp_q4 > 0 {
                    cx += (sin_lut(morph_phase + pt_idx * 5) * morph_amp_q4) >> 8;
                    cy += (sin_lut(morph_phase + pt_idx * 5 + 8) * morph_amp_q4) >> 8;
                }
                pt_idx += 1;
                i += 2;
            }
            L if i + 1 < ops.len() => {
                let pt = ops[i + 1];
                let mut ny = scale_y(pt & 0x0F);
                let mut nx = scale_x(pt >> 4, ny);
                if morph_amp_q4 > 0 {
                    nx += (sin_lut(morph_phase + pt_idx * 5) * morph_amp_q4) >> 8;
                    ny += (sin_lut(morph_phase + pt_idx * 5 + 8) * morph_amp_q4) >> 8;
                }
                if count < max_out {
                    emit(count, cx, cy, nx, ny);
                    count += 1;
                }
                cx = nx;
                cy = ny;
                pt_idx += 1;
                i += 2;
            }
            Q if i + 2 < ops.len() => {
                let p_ctrl = ops[i + 1];
                let p_end = ops[i + 2];
                let p0x = cx;
                let p0y = cy;
                let mut p1y = scale_y(p_ctrl & 0x0F);
                let mut p1x = scale_x(p_ctrl >> 4, p1y);
                let mut p2y = scale_y(p_end & 0x0F);
                let mut p2x = scale_x(p_end >> 4, p2y);
                if morph_amp_q4 > 0 {
                    // Kontrollpunkte schwingen stärker für sichtbares Bézier-Atmen.
                    p1x += (sin_lut(morph_phase + pt_idx * 7) * morph_amp_q4) >> 7;
                    p1y += (sin_lut(morph_phase + pt_idx * 7 + 9) * morph_amp_q4) >> 7;
                    p2x += (sin_lut(morph_phase + pt_idx * 5 + 3) * morph_amp_q4) >> 8;
                    p2y += (sin_lut(morph_phase + pt_idx * 5 + 11) * morph_amp_q4) >> 8;
                }
                pt_idx += 2;

                let denom = steps * steps;
                for s in 1..=steps {
                    let omt = steps - s;
                    let w0 = omt * omt;
                    let w1 = 2 * omt * s;
                    let w2 = s * s;
                    let nx = (w0 * p0x + w1 * p1x + w2 * p2x) / denom;
                    let ny = (w0 * p0y + w1 * p1y + w2 * p2y) / denom;
                    if count < max_out {
                        emit(count, cx, cy, nx, ny);
                        count += 1;
                    }
                    cx = nx;
                    cy = ny;
                }
                i += 3;
            }
            _ => {
                i += 1;
            }
        }
    }
    count
}

/// Tesselliert die Spline-Glyphe in lokale Fixpunkt-Segmente (`1/16 px`).
///
/// `cap_h_q4` ist die Versalhöhe in `1/16`-Pixeln (z. B. `12 * 16 = 192` für 12 px Höhe).
/// `quad_steps` steuert die Kurven-Unterteilung pro quadratischem Bézier-Spline.
/// `morph_phase` und `morph_amp_q4` variieren die Bézier-Kontrollpunkte minimal
/// für lebendiges, organisches Atmen der Glyphen.
#[allow(clippy::too_many_arguments)]
pub fn tessellate_glyph(
    glyph: Glyph,
    origin_x_q4: i32,
    origin_y_q4: i32,
    cap_h_q4: i32,
    quad_steps: usize,
    morph_phase: u32,
    morph_amp_q4: i32,
    slant_q8: i32,
    out: &mut [SegI32],
) -> usize {
    let max_out = out.len();
    tessellate_glyph_with(
        glyph,
        origin_x_q4,
        origin_y_q4,
        cap_h_q4,
        quad_steps,
        morph_phase,
        morph_amp_q4,
        slant_q8,
        max_out,
        |idx, ax, ay, bx, by| {
            out[idx] = SegI32::new(ax, ay, bx, by);
        },
    )
}

/// Wie [`tessellate_glyph`], füllt aber kompakte [`SegCompact`]-Segmente (`20 B` je Eintrag).
#[allow(clippy::too_many_arguments)]
pub fn tessellate_glyph_compact(
    glyph: Glyph,
    origin_x_q4: i32,
    origin_y_q4: i32,
    cap_h_q4: i32,
    quad_steps: usize,
    morph_phase: u32,
    morph_amp_q4: i32,
    slant_q8: i32,
    out: &mut [SegCompact],
) -> usize {
    let max_out = out.len();
    tessellate_glyph_with(
        glyph,
        origin_x_q4,
        origin_y_q4,
        cap_h_q4,
        quad_steps,
        morph_phase,
        morph_amp_q4,
        slant_q8,
        max_out,
        |idx, ax, ay, bx, by| {
            out[idx] = SegCompact::new(ax, ay, bx, by);
        },
    )
}

/// Gemeinsamer Kern für den quadrierten Punktabstand `(1/16 px)²` zu einem Segment.
#[inline]
fn dist_sq_endpoints_i32(px: i32, py: i32, ax: i32, ay: i32, bx: i32, by: i32) -> u32 {
    let bax = (bx - ax) as i64;
    let bay = (by - ay) as i64;
    let pax = (px - ax) as i64;
    let pay = (py - ay) as i64;
    let len_sq = bax * bax + bay * bay;
    let (ex, ey) = if len_sq > 0 {
        let dot = pax * bax + pay * bay;
        let t_q8 = ((dot << 8) / len_sq).clamp(0, 256);
        (pax - ((bax * t_q8) >> 8), pay - ((bay * t_q8) >> 8))
    } else {
        (pax, pay)
    };
    let d2 = ex * ex + ey * ey;
    if d2 > u32::MAX as i64 {
        u32::MAX
    } else {
        d2 as u32
    }
}

/// Gemeinsamer divisionsfreier Kern für `(1/16 px)²` mittels vorberechneter Reziproke.
#[inline]
fn dist_sq_endpoints_fast(
    px: i32,
    py: i32,
    ax: i32,
    ay: i32,
    bx: i32,
    by: i32,
    inv_len_sq_q32: u32,
) -> u32 {
    let pax = (px - ax) as i64;
    let pay = (py - ay) as i64;
    let bax = (bx - ax) as i64;
    let bay = (by - ay) as i64;
    let (ex, ey) = if inv_len_sq_q32 != 0 {
        let dot = pax * bax + pay * bay;
        let t_q8 = ((dot * inv_len_sq_q32 as i64) >> 24).clamp(0, 256);
        (pax - ((bax * t_q8) >> 8), pay - ((bay * t_q8) >> 8))
    } else if bax == 0 && bay == 0 {
        (pax, pay)
    } else {
        return dist_sq_endpoints_i32(px, py, ax, ay, bx, by);
    };
    let d2 = ex * ex + ey * ey;
    if d2 > u32::MAX as i64 {
        u32::MAX
    } else {
        d2 as u32
    }
}

/// Berechnet den quadrierten Abstand `(1/16 px)²` eines Punkts zu einem Segment.
#[inline]
pub fn dist_sq_seg_i32(px: i32, py: i32, seg: SegI32) -> u32 {
    dist_sq_endpoints_i32(px, py, seg.ax, seg.ay, seg.bx, seg.by)
}

/// Divisionsfreie Distanzfunktion `(1/16 px)²` mittels vorberechneter Fixpunkt-Reziproke
/// `seg.inv_len_sq_q32` (0 `idiv`-Instruktionen im regulären Font-Pfad).
#[inline]
pub fn dist_sq_seg_fast(px: i32, py: i32, seg: SegI32) -> u32 {
    dist_sq_endpoints_fast(px, py, seg.ax, seg.ay, seg.bx, seg.by, seg.inv_len_sq_q32)
}

/// Divisionsfreie Distanzfunktion `(1/16 px)²` für [`SegCompact`].
#[inline]
pub fn dist_sq_seg_compact(px: i32, py: i32, seg: SegCompact) -> u32 {
    dist_sq_endpoints_fast(px, py, seg.ax, seg.ay, seg.bx, seg.by, seg.inv_len_sq_q32)
}

/// Ganzzahlige Quadratwurzel (`floor(sqrt(n))`), überlaufsicher über den gesamten `u32`-Bereich.
#[inline]
pub fn isqrt_u32(mut n: u32) -> u32 {
    let mut res: u32 = 0;
    let mut bit: u32 = 1 << 30;
    while bit > n {
        bit >>= 2;
    }
    while bit != 0 {
        if n >= res + bit {
            n -= res + bit;
            res = (res >> 1) + bit;
        } else {
            res >>= 1;
        }
        bit >>= 2;
    }
    res
}

pub use crate::pixel::fast_isqrt_u32;

/// Berechnet die Gesamtbreite einer UTF-8-Zeichenkette in Pixeln (`cap_h_px` Höhe).
pub fn measure_text_px(text: &str, cap_h_px: i32, tracking_units: i32) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut units: i32 = 0;
    for (count, ch) in text.chars().enumerate() {
        if count > 0 {
            units += tracking_units;
        }
        units += lookup_char(ch).advance as i32;
    }
    (units * cap_h_px) / 14
}
