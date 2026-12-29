# Ferrum Glyph Format (FGF) — Tiered Binary Analytical Font Specification

**Standard Identifier:** `FGF-SPEC-1.0`  
**Official Format Name & Extension:** **Ferrum Glyph Format (`FGF`)** — `.fgf`  
**Version:** `1.0` (Header Version `0x01.0x00`)  
**Status:** Normative Specification  
**Target Environments:** 8-/32-Bit Embedded MCUs, UEFI Bootloaders, `#![no_std]` OS Kernels, GPU Vector Engines, and Publishing Systems

---

## Table of Contents

1. [Scope and Design Philosophy](#1-scope-and-design-philosophy)
2. [Five-Tier Conformance Architecture and Progressive Glyph Filtering](#2-five-tier-conformance-architecture-and-progressive-glyph-filtering)
3. [Normative References, Terms, and Bitstream Architecture](#3-normative-references-terms-and-bitstream-architecture)
4. [Container Layout, 64-Byte Header, Extensions, and Directories](#4-container-layout-64-byte-header-extensions-and-directories)
5. [Single-File Multi-Weight and Italic Skew Synthesis](#5-single-file-multi-weight-and-italic-skew-synthesis)
6. [Dynamic Opcode Bit-Packing and Tier-Ordered Canonical Instruction Set](#6-dynamic-opcode-bit-packing-and-tier-ordered-canonical-instruction-set)
7. [Tier 1 (`Small`) — Dihedral Symmetries and 2-Byte Derived Glyphs](#7-tier-1-small--dihedral-symmetries-and-2-byte-derived-glyphs)
8. [Tier 2 (`Medium`) — Subroutines, Hinting, and Kerning/Ligatures](#8-tier-2-medium--subroutines-hinting-and-kerningligatures)
9. [Tier 3 (`Large`) — Anchors, UVS, Color Palettes, and Variable Axes](#9-tier-3-large--anchors-uvs-color-palettes-and-variable-axes)
10. [Tier 4 (`Extra Large`) — Complex Shaping, Math, and Vertical CJK](#10-tier-4-extra-large--complex-shaping-math-and-vertical-cjk)
11. [Deterministic Execution, Security, and Freestanding Resource Bounds](#11-deterministic-execution-security-and-freestanding-resource-bounds)
12. [Normative Byte-Level Examples (Across All Five Tiers)](#12-normative-byte-level-examples-across-all-five-tiers)
13. [Annex A (Informative): Capability Matrix vs. TrueType and OpenType](#13-annex-a-informative-capability-matrix-vs-truetype-and-opentype)
14. [Annex B (Normative): Canonical Opcode Reference Fonts and 512x512 RGBA PNGs](#14-annex-b-normative-canonical-opcode-reference-fonts-and-512x512-rgba-pngs)
15. [Annex C (Normative): Feature, Style, and Extension Fonts with 512x512 RGBA PNGs](#15-annex-c-normative-feature-style-and-extension-fonts-with-512x512-rgba-pngs)

---

## 1. Scope and Design Philosophy

This specification defines **Version 1.0** (`v1.0`) of the **Ferrum Glyph Format (`FGF`, `.fgf`)**, a self-contained, bit-packed, analytical vector
font container and deterministic virtual execution model engineered to scale seamlessly from **tiny ~200-LOC integer-only embedded renderers** up to
**full international typography engines surpassing ISO/IEC 14496-22 (TrueType / OpenType)**.

`FGF v1.0` rests on four foundational architectural invariants:
1. **Explicit Header Capability Declaration:** Bytes `0x07..0x0D` of the 64-byte File Header record the exact `min_glyph_tier`, `max_file_tier`,
   `active_opcode_mask` (`u32`), and `feature_mask` (`u16`) used in the file. An embedded font requires **zero bytes** of unused tables.
2. **Five Strictly Nested Conformance Tiers (`Basic`, `Small`, `Medium`, `Large`, `Extra Large`):** Every feature is ordered by **implementation
   complexity** and **deployment probability**. Every glyph directory entry (`word0[30:28]`) and every extension chunk (`byte 1`) carries an explicit
   `req_tier` (`0..4`), enabling lower-tier renderers to render all supported glyphs and skip higher-tier glyphs/tables in **$O(1)$ time** without
   parsing unknown opcodes.
3. **Single-File Family Synthesis (`Light`, `Regular`, `Bold`, and `Italic`):** Separate font files per weight or italic style are eliminated. Every
   conforming `FGF` renderer synthesizes continuous weights (`Light 300`, `Regular 400`, `Medium 500`, `Bold 700`, etc.) via **anisotropic stem
   modulation** and `Italic` via **baseline-anchored shear skewing** parameterized directly by the 64-byte File Header.
4. **Entropy-Minimal Analytical Geometry:** Opcodes consume only $w_{\text{op}} = \max(1, \lceil \log_2 K \rceil)$ bits ($1..5\text{ bits}$), paired
   with analytical arcs, circles, Lamé superellipses, Catmull-Rom splines, clothoids, dihedral symmetries, shared subroutines, and 2-byte derived
   superscripts/subscripts (`²`, `³`, `₂`).

```mermaid
flowchart TD
    HDR["64-Byte FGF v1.0 Header<br/>Version 1.0 | feature_mask | active_opcode_mask | Weight &amp; Italic Skew"]
    EXT["Section 2: Optional TLV Feature Chunks<br/>(Skipped in O(1) via ext_words if > Renderer Tier)"]
    DIR["Section 3: 8-Byte Glyph Directory<br/>Sorted Codepoint / Variant GID + req_tier (0..4)"]
    CHK{"glyph.req_tier <= renderer.tier?"}
    SKIP["O(1) Graceful Skip<br/>(Emit .notdef or default_advance)"]
    EVAL["Execute Bitstream / Derived / Composite<br/>+ Apply Renderer Weight (Light/Reg/Bold) &amp; Italic Skew"]

    HDR --> EXT --> DIR --> CHK
    CHK -->|"No"| SKIP
    CHK -->|"Yes"| EVAL
```

---

## 2. Five-Tier Conformance Architecture and Progressive Glyph Filtering

The key words **SHALL**, **SHALL NOT**, **REQUIRED**, **SHOULD**, **SHOULD NOT**, and **MAY** in this specification are to be interpreted as
described in BCP 14 (`RFC 2119` and `RFC 8174`).

### 2.1 Feature Ranking by Implementation Complexity and Deployment Probability

All capabilities of `FGF v1.0` are partitioned into five strictly cumulative Conformance Tiers
(`Tier 0` $\subset$ `Tier 1` $\subset$ `Tier 2` $\subset$ `Tier 3` $\subset$ `Tier 4`), ordered from **highest deployment frequency / lowest
renderer code footprint** to **most specialized typographic scope / highest implementation effort**:

| Tier ID & Name | Est. Renderer Footprint | Deployment Probability & Target | Coordinate Grids & Glyph Kinds | Cumulative Opcodes Unlocked | Cumulative Structural & Typographic Features (`feature_mask`) |
| :--- | :---: | :--- | :--- | :--- | :--- |
| **`0` — `Basic`** | `~180–250 LOC`<br/>(`0 f32`, `0 Heap`) | **100 %** (Universal: MCUs, Bootloaders, Panic HUDs) | `U4_NIBBLE`, `U6_SUBGRID`, `U8_POINT`, `I8_POINT`; `KIND_EMPTY`, `KIND_STREAM` (`sym=0`) | `M(0)`, `L(1)`, `HV(2)`, `Z(3)`, `Q(4)` | **Single-file `Light`/`Regular`/`Bold` weight synthesis + `Italic` shear skewing**; proportional `CADV` or monospace `default_advance` |
| **`1` — `Small`** | `~350–500 LOC`<br/>(`0 f32`, `0 Heap`) | **~90 %** (UEFI Splash, IoT/Wearable UIs, Technical Displays) | Same as `Basic` + **`KIND_DERIVED`** (`2-Byte` references) | + `A(6)` (Circular Arc), `CIRC(8)` (Circle) | `FEAT_SYMMETRY` (**Vertical `Ω`, Horizontal `3`, Diagonal `%`, $C_2$, $D_2$, $D_4$**) + `FEAT_DERIVED` (**`²`, `³`, `₂`, `C`$\to$`c`, mirrors + Optical Gain**) |
| **`2` — `Medium`** | `~750–1.100 LOC`<br/>(Fixed-Pt or SIMD `f32`) | **~75 %** (OS Kernel Consoles, Code Editors, Nerd-Font Terminals) | + `I12_EM`, `I16_EM`; + **`KIND_COMPOSITE`**, Variant GIDs `0x110000..` | + `EA(7)`, `LP(9)` (Superellipse), `CR(10)` (Catmull-Rom), `SYM(13)`, `CALL(14)`, `STROKE(15)` | `FEAT_SUBR_COMP` (**Shared `SUBR` paths**), `FEAT_SIGNED_LSB`, `FEAT_AUTOHINT` (**Declarative BlueZones/StemSnap**), `FEAT_KERN_LIGA` (**Kerning & `->`/`=>` Ligatures**) |
| **`3` — `Large`** | `~1.600–2.500 LOC`<br/>(Desktop / GPU UI) | **~40 %** (Rich UI Toolkits, Vector Emojis, Design Software) | All grids + Multi-Layer Paint Graphs | + `RQ(5)` (Rational Conic), `CLOTHOID(11)` ($G^2$ Spiral), `WAVE(12)` | `FEAT_ANCHOR_MARK` (**Dynamic Combining Marks**), `FEAT_UVS_ITAL` (**Variation Selectors + Cursive Italic Alternates**), `FEAT_COLOR_PAL` (**Light/Dark Palettes & Gradients**), `FEAT_VAR_AXES` (**Variable Axes**) |
| **`4` — `Extra Large`** | `~3.000–4.500 LOC`<br/>(Full Publishing Stack) | **~15 %** (Global Scripts, $\TeX$/MathML Engines, Pan-CJK) | All grids + Scaled Payload Pool up to **`64 MiB`** (`65.535` glyphs) | All `16` Canonical Opcodes (`0..15`) | `FEAT_COMPLEX_GSUB` (**Arabic/Indic Contextual Shaping & Carets**), `FEAT_MATH_LAYOUT` (**Extensible Brackets/Integrals & Cut-Ins**), `FEAT_VERT_CJK` (**Vertical CJK Layout**) |

### 2.2 Normative `REQ_TIER_CLOSURE` and $O(1)$ Progressive Filtering Rules

1. **Encoder Closure Rule (`REQ_TIER_CLOSURE`):** For every glyph entry $G$ in Section 3, the encoder **SHALL** set `G.req_tier` (`word0[30:28]`,
   value `0..4`) to the maximum tier among:
   - the coordinate precision format of the file (`0` for `U4..I8`, `2` for `I12..I16`),
   - `G.glyph_kind`, `G.sym_mode`, `G.has_lsb`, and every canonical opcode executed by $G$, and
   - recursively `target.req_tier` of every `SUBR` subroutine or `KIND_DERIVED` / `KIND_COMPOSITE` glyph referenced by $G$.
2. **Decoder Progressive Filtering Rule:** Let $T_{\text{rend}} \in \{0, 1, 2, 3, 4\}$ be the highest tier implemented by a renderer:
   - **Header Pre-Check:** Even if `header.max_file_tier > T_rend`, the renderer **SHALL NOT** reject the file provided `header.version_major == 1`,
     `CRC-32` is valid, and `coord_fmt` is supported by $T_{\text{rend}}$. The renderer **SHALL** still build the 32-byte `opcode_lut` from
     `popcnt(header.active_opcode_mask)`.
   - **Section 2 Chunk Filtering:** A `Basic` (`0`) or `Small` (`1`) renderer **MAY** bypass Section 2 entirely via
     `dir_off = 64 + header.ext_words * 4`. Any renderer scanning Section 2 **SHALL** skip in $O(1)$ any TLV chunk whose `chunk.req_tier > T_rend`
     using `next_off = cur_off + 4 + chunk.words * 4`.
   - **Per-Glyph Filtering:** Before evaluating glyph $G$, if `G.req_tier > T_rend`, the renderer **SHALL** ignore $G$'s payload without reading a
     single payload bit and advance the pen by `header.default_advance` (or render glyph index `0` if
     `G[0].codepoint == 0 && G[0].req_tier <= T_rend`).

---

## 3. Normative References, Terms, and Bitstream Architecture

### 3.1 Normative References and Conventions

- **ISO/IEC 10646 / Unicode (`U+0000..U+10FFFF`)**, **RFC 3629 (`UTF-8`)**, **IEEE Std 802.3 (`CRC-32`)**, **RFC 2119 / RFC 8174**.
- **Byte Order:** All byte-aligned multi-byte integers (`u16`, `i16`, `u32`) **SHALL** be **Little-Endian (LE)**.
- **Fixed-Point Notation:** `UQm.n` (unsigned) and `Qm.n` (signed two's-complement) denote $(m+n)$-bit integers scaled by $2^{-n}$.

### 3.2 MSB-First Bitstream Encoding

All bit-packed payloads (`SUBR` and `KIND_STREAM` bitstreams) **SHALL** be encoded **Most-Significant-Bit First (MSB-First)**:
- Bit index $8k + b$ ($0 \le b \le 7$) resides at `((byte[k] >> (7 - b)) & 1)`.
- Unsigned `read_u(n)` ($1 \le n \le 16$) shifts in $n$ bits MSB-first; signed `read_i(n)` ($2 \le n \le 16$) interprets `read_u(n)` in two's
  complement ($[-2^{n-1}, 2^{n-1}-1]$).
- Trailing pad bits `(-stream_bit_len) mod 8` in the final byte of any bitstream **SHALL** be `0` (`ERR_NONZERO_PAD_BITS`).

### 3.3 Coordinate Precision and Payload Alignment Scaling (`coord_precision`, Byte `0x06`)

| Bits | Subfield | Encoding & Required Conformance Tier |
| :---: | :--- | :--- |
| `0..3` | `coord_fmt` | `0x0` = **`U4_NIBBLE`** ($w_c=4$, `0..15`, **1 B/pt**, `Basic`) \| `0x1` = **`U6_SUBGRID`** ($w_c=6$, `0..63`, **1.5 B/pt**, `Basic`)<br/>`0x2` = **`U8_POINT`** ($w_c=8$, `0..255`, **2 B/pt**, `Basic`) \| `0x3` = **`I8_POINT`** ($w_c=8$, `-128..127`, **2 B/pt**, `Basic`)<br/>`0x4` = **`I12_EM`** ($w_c=12$, `-2048..2047`, **3 B/pt**, `Medium`) \| `0x5` = **`I16_EM`** ($w_c=16$, `-32768..32767`, **4 B/pt**, `Medium`) |
| `4` | `y_axis_down` | `1` = Screen/Grid Y-down (`y = 0` top, `cap_height` baseline); `0` = Typographic Y-up (`y = 0` baseline, `+y` up) |
| `5` | `delta_mode` | `0` = Absolute coordinates in glyph space; `1` = Relative deltas $(\Delta x, \Delta y)$ after initial `M` |
| `6..7` | `align_shift` | Payload offset multiplier $A_{\text{pay}} = 2^{2s} \in \{1, 4, 16, 64\}\text{ B}$ (`s=0`: `1-Byte` granularity up to `1 MiB` [`Basic`]; `s=1..3`: `4/16/64-Byte` padded payloads scaling the 20-bit offset up to **`64 MiB`** for 65,535-glyph Pan-CJK fonts [`Extra Large`]) |

---

## 4. Container Layout, 64-Byte Header, Extensions, and Directories

### 4.1 Sequential Container Structure

| Section | Name | Alignment | Byte Length | Presence Condition |
| :---: | :--- | :---: | :--- | :--- |
| `1` | **Fixed File Header** | `64 B` | `64 B` | Mandatory in every `.fgf` file |
| `2` | **Extension Feature Stream (`EXT_*`)** | `4 B` | `header.ext_words × 4 B` | `0 B` when `ext_words == 0` (e.g. embedded `Basic` / `Small` fonts) |
| `3` | **Glyph & Variant Directory** | `4 B` | `header.glyph_count × 8 B` | Mandatory (`0..65535` entries, sorted by 21-bit ID) |
| `4` | **Shared Subroutine Index (`SUBR`)** | `4 B` | `header.subr_count × 4 B` | `0 B` when `subr_count == 0` |
| `5` | **Payload Pool** | `1 B` | `header.payload_size` | Packed bitstreams and derived/composite records |
| `6` | **Integrity Trailer** | `1 B` | `4 B` | Mandatory IEEE 802.3 `CRC-32` (`u32` LE) over `[0 .. EOF-4)` |

### 4.2 Fixed File Header (`64 Bytes`, Naturally Aligned `#[repr(C)]`)

Every multi-byte field in the 64-byte header sits on its natural scalar alignment boundary (`0` padding bytes):

| Offset | Size | Type | Field | Normative Definition |
| :---: | :---: | :---: | :--- | :--- |
| `0x00` | `4 B` | `[u8; 4]` | `magic` | **`89 46 47 46`** (`\x89FGF`) |
| `0x04` | `1 B` | `u8` | `version_major` | **`0x01`** (`v1.0`) |
| `0x05` | `1 B` | `u8` | `version_minor` | **`0x00`** (`v1.0`) |
| `0x06` | `1 B` | `u8` | `coord_precision` | `coord_fmt[3:0]`, `y_axis_down[4]`, `delta_mode[5]`, `align_shift[7:6]` (Clause 3.3) |
| `0x07` | `1 B` | `u8` | `tier_and_flags` | `Bits 0..2`: `min_glyph_tier` (`0..4`); `Bits 3..5`: `max_file_tier` (`0..4`); `Bit 6`: `MONOSPACE`; `Bit 7`: `SYNTH_STYLES` (`1` = enable renderer Weight & Italic synthesis) |
| `0x08` | `4 B` | `u32` | `active_opcode_mask` | Bitmask of active Canonical Opcodes (`Bits 0..15` in v1.0; `Bits 16..31` **SHALL** be `0`) |
| `0x0C` | `2 B` | `u16` | `feature_mask` | Explicit bitmask of active capabilities in this file (Clause 4.3; **`0x0000`** for pure `Basic` fonts) |
| `0x0E` | `2 B` | `u16` | `units_per_em` | Design units per em (`1..=16384`) |
| `0x10` | `2 B` | `i16` | `ascender` | Typographic ascender in design units |
| `0x12` | `2 B` | `i16` | `descender` | Typographic descender in design units |
| `0x14` | `2 B` | `u16` | `cap_height` | Capital height $C_H$ in design units |
| `0x16` | `2 B` | `u16` | `x_height` | Lowercase x-height $x_H$ in design units |
| `0x18` | `2 B` | `u16` | `default_advance` | Default horizontal advance width (used whenever a glyph has `CADV == 0`) |
| `0x1A` | `1 B` | `u8` | `base_weight_div10` | Authored master weight class `/ 10` (`10..100`; e.g., `40` = CSS/OpenType `400 Regular`) |
| `0x1B` | `1 B` | `u8` | `weight_gain` | `Bits 7..4`: vertical stem gain $g_v$ (`1..15`, in $\text{EM}/256$ per `+300` weight); `Bits 3..0`: horizontal ratio $r_h = \text{lo}/16$ (e.g., `0x6B` $\implies g_v = 6/256\,\text{EM}, r_h = 11/16$) |
| `0x1C` | `1 B` | `i8` | `italic_slope_q1_7` | Canonical Italic shear slope $\sigma = \text{val} / 128.0$ (e.g., `+18` $\implies \sigma = 0.140625 \approx 8.0^\circ$) |
| `0x1D` | `1 B` | `u8` | `optical_and_lower` | `Bits 7..4`: optical stroke compensation $\gamma = \text{hi}/16.0$; `Bits 3..0`: lowercase X-scale `(48 + lo)/64` |
| `0x1E` | `1 B` | `u8` | `super_scale_uq2_6` | Superscript scale $s_{\text{sup}} = \text{val}/64.0$ (recommended `38` = $59.375\%$) |
| `0x1F` | `1 B` | `i8` | `super_rise_i8` | Superscript baseline shift in `%` of `cap_height` (recommended `+45`) |
| `0x20` | `1 B` | `u8` | `sub_scale_uq2_6` | Subscript scale $s_{\text{sub}} = \text{val}/64.0$ (recommended `38` = $59.375\%$) |
| `0x21` | `1 B` | `i8` | `sub_drop_i8` | Subscript baseline shift in `%` of `cap_height` (recommended `-18`) |
| `0x22` | `2 B` | `u16` | `glyph_count` | Number of 8-byte entries in Section 3 Directory |
| `0x24` | `4 B` | `u32` | `payload_size` | Exact byte length of Section 5 Payload Pool |
| `0x28` | `2 B` | `u16` | `subr_count` | Number of 4-byte entries in Section 4 `SUBR` Index |
| `0x2A` | `2 B` | `u16` | `ext_words` | Length of Section 2 in 32-bit words (`ext_bytes = ext_words * 4`; `0` if none) |
| `0x2C` | `1 B` | `u8` | `name_len` | UTF-8 byte length of inline font family name (`0..=19`) |
| `0x2D` | `19 B` | `[u8; 19]` | `name_utf8` | Inline UTF-8 font family name (NUL-padded; e.g., `"FerrumOS Core"`, `"JetBrains Mono"`) |

### 4.3 Header `feature_mask` (`u16` at Offset `0x0C`) and Section 2 TLV Chunk Tags

Every optional capability present anywhere in the file **SHALL** set its corresponding bit in `header.feature_mask`. Section 2 consists of zero or
more 4-byte-aligned TLV chunks with header `struct ExtChunkHdr { tag: u8, req_tier: u8, payload_words: u16 }`:

| `feature_mask` Bit | Mask Hex | Tier | `EXT_*` Tag | Capability Declared |
| :---: | :---: | :---: | :---: | :--- |
| `Bit 0` | `0x0001` | `1` (`Small`) | *(in-dir)* | `FEAT_SYMMETRY` — Whole-glyph dihedral symmetry (`sym_mode != 0`) |
| `Bit 1` | `0x0002` | `1` (`Small`) | *(in-dir)* | `FEAT_DERIVED` — `KIND_DERIVED` scaled / superscript / subscript / mirrored glyphs |
| `Bit 2` | `0x0004` | `2` (`Medium`) | *(Sec. 4)* | `FEAT_SUBR_COMP` — Cross-glyph `SUBR` dictionary and/or `KIND_COMPOSITE` glyphs |
| `Bit 3` | `0x0008` | `2` (`Medium`) | `0x01` | `FEAT_SIGNED_LSB` — Per-glyph `HAS_LSB` signed left side-bearing & `EXT_METRICS` underline/strikeout |
| `Bit 4` | `0x0010` | `2` (`Medium`) | `0x02` | `FEAT_AUTOHINT` — `EXT_HINT` declarative BlueZones & StemSnap grid-fitting |
| `Bit 5` | `0x0020` | `2` (`Medium`) | `0x03` | `FEAT_KERN_LIGA` — `EXT_KERN_LIGA` pair/class kerning & multi-codepoint ligatures (`->`, `=>`, `fi`) |
| `Bit 6` | `0x0040` | `3` (`Large`) | `0x04` | `FEAT_ANCHOR_MARK` — `EXT_ANCHOR` dynamic Mark-to-Base & Mark-to-Mark attachment points |
| `Bit 7` | `0x0080` | `3` (`Large`) | `0x05` | `FEAT_UVS_ITAL` — `EXT_UVS_ITAL` Unicode Variation Sequences & cursive Italic glyph overrides |
| `Bit 8` | `0x0100` | `3` (`Large`) | `0x06` | `FEAT_COLOR_PAL` — `EXT_COLR` Light/Dark `RGBA8` palettes, colored layers & linear/radial gradients |
| `Bit 9` | `0x0200` | `3` (`Large`) | `0x07` | `FEAT_VAR_AXES` — `EXT_VAR` continuous variable-font design axes & master delta streams |
| `Bit 10` | `0x0400` | `4` (`X-Large`) | `0x08` | `FEAT_COMPLEX_GSUB` — `EXT_SHAPE` contextual Arabic/Indic shaping rules & ligature carets |
| `Bit 11` | `0x0800` | `4` (`X-Large`) | `0x09` | `FEAT_MATH_LAYOUT` — `EXT_MATH` extensible bracket/radical/integral assembly & cut-in kerning |
| `Bit 12` | `0x1000` | `4` (`X-Large`) | `0x0A` | `FEAT_VERT_CJK` — `EXT_VERT` vertical CJK metrics, origins, and vertical punctuation alternates |
| `Bit 13` | `0x2000` | `0` (`Basic`+) | `0x01` | `FEAT_LONG_META` — `EXT_METRICS` extended UTF-8 name (`> 19 B`), license & 128-bit Unicode coverage |

### 4.4 8-Byte Glyph Directory Entry (Unicode + Unencoded Variant GID Space + `req_tier`)

```text
word0 (u32 LE, +0x00):
   31      30        28   27       26        25      23  22    21  20                            0
+-------+---------------+------+----------+-------------+---------+--------------------------------+
| H_LSB | REQ_TIER (3b) | CADV | SYM_JOIN | SYM_MODE(3) | KIND(2) |  CODEPOINT_OR_VGID (21 bits)   |
+-------+---------------+------+----------+-------------+---------+--------------------------------+

word1 (u32 LE, +0x04):
 31                      20  19                                                                  0
+--------------------------+-----------------------------------------------------------------------+
|  BIT_OR_BYTE_LEN (12 b)  |       PAYLOAD_OFFSET_UNITS (20 b; byte_off = units << (2*align_shift))|
+--------------------------+-----------------------------------------------------------------------+
```

- **Unified 21-Bit ID Space (`CODEPOINT_OR_VGID`, `Bits 0..20`):**
  - `0x000000 .. 0x10FFFF`: Standard Unicode Scalar Values, sorted strictly ascending for $O(\log N)$ binary search.
  - `0x110000 .. 0x1FFFFF`: **Unencoded Variant Glyph IDs (`VGID`)** (`983,040` slots!) used as targets for ligatures (`=>`, `!==`, `fi`), cursive
    italic alternates (single-storey `'ɑ'`), Arabic positional forms, color layers, and `MATH` assembly parts — costing **0 extra directory bits**!
- **`REQ_TIER` (`Bits 28..30`):** Minimum Conformance Tier (`0 = Basic .. 4 = Extra Large`) required to evaluate this glyph (Clause 2.2).
- **`H_LSB` (`Bit 31`):** When `1` (`Medium`+), a signed left side-bearing `lsb: i(wc)` immediately follows optional `advance` in the stream preamble,
  enabling negative left overhangs even on unsigned grids.

---

## 5. Single-File Multi-Weight and Italic Skew Synthesis

To eliminate installing separate `.ttf` files for `Light`, `Regular`, `Medium`, `Bold`, and `Italic`, **every conforming `FGF v1.0` renderer (`Basic`
through `Extra Large`) SHALL synthesize requested weights $W \in [100, 900]$ and italic/oblique styles from a single `.fgf` file** whenever
`header.tier_and_flags.SYNTH_STYLES == 1`.

### 5.1 Anisotropic Multi-Weight Synthesis (`Light`, `Regular`, `Bold`)

Let $W_0 = 10 \cdot \text{header.base\_weight\_div10}$ (typically `400` for `Regular`), $g_v = (\text{header.weight\_gain} \gg 4)$ in units of
$\text{EM} / 256$ per $+300$ weight increment, and horizontal contrast ratio $r_h = (\text{header.weight\_gain} \mathbin{\&} \text{0xF}) / 16.0$. For
any target weight $W \in [100, 900]$ (e.g., `Light = 300`, `Regular = 400`, `Medium = 500`, `SemiBold = 600`, `Bold = 700`):

$$\Delta_v = \frac{W - W_0}{300} \cdot \frac{g_v \cdot \text{EM}}{256}, \qquad \Delta_h = r_h \cdot \Delta_v$$

*(For Negative Weight Shifts $W < W_0$, such as `Light 300`, $\Delta_v < 0$ thins stems cleanly; renderers **SHALL** clamp effective half-stroke /
stem thickness to $\ge 0.35\text{ px}$ at the target PPEM so hairlines never vanish at small sizes.)*

1. **Centerline / SDF Stroke Renderers (`Basic` / `Small` Bootloader & Embedded HUD):**
   For a segment or curve tangent unit vector $\mathbf{t} = (t_x, t_y)$ (so vertical stems have $|t_y| \approx 1$ and horizontal bars have
   $|t_x| \approx 1$), the local half-stroke radius offset in design units is:
   $$\delta r(\mathbf{t}) = \Delta_v \cdot t_y^2 + \Delta_h \cdot t_x^2$$
   *(In pure integer fixed-point without `f32`, $t_y^2 = \Delta y^2 / (\Delta x^2 + \Delta y^2)$ uses the segment's precomputed `inv_len_sq`!)*
2. **Closed-Outline / Atlas Renderers (`Medium`+ Console & Desktop):**
   Outward contour boundary displacement along outward unit normal $\mathbf{n} = (n_x, n_y)$ is
   $\delta_{\text{out}}(\mathbf{n}) = \Delta_v |n_x| + \Delta_h |n_y|$ (equivalently evaluated as an anisotropic morphological/SDF threshold shift
   during SSAA/SDF baking), while horizontal advance width is adjusted by $\Delta A = \max(0, \text{round}(2 \Delta_v))$ unless
   `header.MONOSPACE == 1` (monospace terminals keep cell advance strictly fixed!).

### 5.2 Baseline-Anchored Italic / Oblique Shear Synthesis

When Italic rendering is requested on a font with `header.italic_slope_q1_7 != 0`, let $\sigma = \text{italic\_slope\_q1\_7} / 128.0$ (in pure integer
`Basic` renderers: `slant_q7 = header.italic_slope_q1_7 as i32`):

1. **Optional Cursive Topology Swap (`Large`+ Only):** If `T_rend >= 3` and `FEAT_UVS_ITAL` maps `gid` $\to$ `italic_gid` (e.g., double-storey `'a'`
   $\to$ single-storey `'ɑ'`), substitute `gid = italic_gid` first. Renderers at `Basic`..`Medium` (`T_rend <= 2`) simply shear the base glyph
   directly.
2. **Baseline-Anchored Shear Transform (All Tiers `Basic`..`Extra Large`):**
   Let $h(y)$ denote signed height above the baseline ($h(y) = y_{\text{base}} - y$ when `y_axis_down == 1`; $h(y) = y$ when `y_axis_down == 0`), and
   let optical centering shift $\Delta x_{\text{opt}} = -\sigma \cdot (x_H / 2)$ keep lowercase bodies optically centered within their cell:
   $$x' = x + \sigma \cdot h(y) + \Delta x_{\text{opt}}, \qquad y' = y$$
   - **Integer Fixed-Point Formula (`0` `f32`):** `x_q4_skewed = x_q4 + (((h_q4 - x_height_q4 / 2) * slant_q7) >> 7)`.
   - **Analytical Curve Exactness:** Applying the affine shear $S_\sigma = \begin{pmatrix}1 & \pm\sigma \\ 0 & 1\end{pmatrix}$ maps lines to lines,
     quadratic/rational conics (`Q`, `RQ`) and Catmull-Rom knots (`CR`) by transforming their control/knot points directly, and maps circular arcs /
     circles (`A`, `CIRC`) into exact sheared elliptical arcs (`EA`)!

---

## 6. Dynamic Opcode Bit-Packing and Tier-Ordered Canonical Instruction Set

### 6.1 Dynamic Opcode Bit-Width (`1..5 Bits` per Instruction)

Let $K = \text{popcnt}(\text{header.active\_opcode\_mask})$. For $K \ge 1$, every opcode token in the file uses:
$$w_{\text{op}} = \begin{cases} 1, & \text{if } K \in \{1, 2\} \\ \lceil \log_2 K \rceil, & \text{if } K \ge 3 \end{cases}$$

The $K$ set bits of `active_opcode_mask` in ascending bit order define `opcode_lut[0 .. K-1]`. Stream preambles follow Clause 4.4 / 7.1
(`[advance: u(wc)]` if `CADV==1`, `[lsb: i(wc)]` if `H_LSB==1`, `[sym_axis]` if `sym_mode != 0`), followed by packed instructions up to
`stream_bit_len`.

### 6.2 Complete Canonical Instruction Set Ordered by Conformance Tier

`C` denotes a scalar coordinate of width $w_c$ bits (`u(wc)` for `U4..U8`, `i(wc)` for `I8..I16`).

| Tier | ID | Mask | Mnemonic | Operands (after $w_{\text{op}}$-bit opcode) | Mathematical & Operational Semantics |
| :--- | :-: | :---: | :--- | :--- | :--- |
| **`0` Basic** | `0` | `0x0001` | `M` | `x: C, y: C` | Start new subpath at $P_{\text{start}} = P_0 = (x, y)$. |
| **`0` Basic** | `1` | `0x0002` | `L` | `x: C, y: C` | Linear segment $P_0 \to (x, y)$. |
| **`0` Basic** | `2` | `0x0004` | `HV` | `is_vert: u1, v: C` | Orthogonal line: `0` $\implies (v, y_0)$ (horiz); `1` $\implies (x_0, v)$ (vert). |
| **`0` Basic** | `3` | `0x0008` | `Z` | *(none — 0 operand bits)* | Close current contour $P_0 \to P_{\text{start}}$. |
| **`0` Basic** | `4` | `0x0010` | `Q` | `cx: C, cy: C, x: C, y: C` | Quadratic Bézier $(1-t)^2 P_0 + 2(1-t)t C + t^2 P_1$. |
| **`1` Small** | `6` | `0x0040` | `A` | `x: C, y: C, sweep_i8: i8` | Exact circular arc $P_0 \to (x,y)$ with central sweep $\Delta\theta = \text{sweep\_i8}\cdot\frac{\pi}{64}$ (`±32`=$\pm 90^\circ$, `±64`=$\pm 180^\circ$, `±96`=$\pm 270^\circ$; singularity-free on `4-bit` grids!). |
| **`1` Small** | `8` | `0x0100` | `CIRC` | `cx: C, cy: C, r: C, ccw: u1` | Complete closed analytical circle $\|P - C\|_2 = r$ (`ccw=1` outer, `0` hole). |
| **`2` Medium** | `7` | `0x0080` | `EA` | `rx: C, ry: C, rot: u6, lg: u1, sw: u1, x: C, y: C` | Exact rotated elliptical arc ($\phi = \text{rot}\cdot\pi/64$). |
| **`2` Medium** | `9` | `0x0200` | `LP` | `mode: u2, exp_uq3_3: u6, a: C, b: C, x: C, y: C` | Lamé superellipse $\|u/a\|^n + \|v/b\|^n = 1$, $n = \text{exp}/8.0$ (`32` $\implies L_4$ squircle; `mode 00/01` closed outer/hole, `10/11` CW/CCW corner arc). |
| **`2` Medium** | `10` | `0x0400` | `CR` | `alpha: u2, cl: u1, n_m2: u5, (x_i: C, y_i: C)×N` | $C^1$ interpolating Catmull-Rom spline through $N = n_{\text{m2}}+2 \in [2..33]$ on-curve points (`alpha=01` centripetal cusp-free). |
| **`2` Medium** | `13` | `0x2000` | `SYM` | `act: u1, [mode: u3, join: u1, axis...]` | Open (`act=1`) or close & reflect (`act=0`) an intra-glyph symmetry scope. |
| **`2` Medium** | `14` | `0x4000` | `CALL` | `w: u1, id: u7/15, xf: u3, anc: u2, [tx:C, ty:C, [sc:u8]]` | Invoke shared subroutine `SUBR[id]` with $D_4$ dihedral flip/rotate `xf` and anchor/scale `anc`. |
| **`2` Medium** | `15` | `0x8000` | `STROKE` | `cap: u2, join: u2, rad_uq4_4: u8` | Set local analytical SDF stroke half-width and cap/join style. |
| **`3` Large** | `5` | `0x0020` | `RQ` | `cx: C, cy: C, x: C, y: C, w_uq2_6: u8` | Projective rational conic NURBS with weight $w = \text{w\_uq2\_6}/64.0$. |
| **`3` Large** | `11` | `0x0800` | `CLOTHOID` | `x: C, y: C, th0_i8: i8, th1_i8: i8` | $G^2$ Euler/Cornu spiral ($\kappa(s) = \kappa_0 + \kappa_1 s$) matching endpoint tangents $\theta_{0,1} \cdot \pi/128$. |
| **`3` Large** | `12` | `0x1000` | `WAVE` | `x: C, y: C, amp: i8, hcyc: u6, ph: u2` | Analytical sinusoidal wave $P(t) = \text{lerp}(P_0,P_1,t) + \mathbf{n}_\perp A \sin(\pi k t + \phi_0)$. |

---

## 7. Tier 1 (`Small`) — Dihedral Symmetries and 2-Byte Derived Glyphs

### 7.1 Seven Dihedral Symmetry Modes (`word0.sym_mode = 1..7`, `FEAT_SYMMETRY`)

When `sym_mode != 0`, the stream preamble stores half-grid axis/center coordinates (`u(wc+1)` or `i(wc+1)`):
- **`1` (`SYM_VERT`, 1 axis `axis_2x` $\implies x_s$):** Vertical mirror $(2x_s - x, y)$ — **`Ω`**, `A, M, T, U, V, W, Y`.
- **`2` (`SYM_HORIZ`, 1 axis `axis_2y` $\implies y_s$):** Horizontal mirror $(x, 2y_s - y)$ — **`3`**, `B, C, D, E, c, =, <`.
- **`3` (`SYM_DIAG_MAIN`, `cx_2x, cy_2y`):** $+45^\circ$ diagonal $(x_s + (y - y_s),\, y_s + (x - x_s))$.
- **`4` (`SYM_DIAG_ANTI`, `cx_2x, cy_2y`):** $-45^\circ$ anti-diagonal $(x_s - (y - y_s),\, y_s - (x - x_s))$ — **`%`**, `/`.
- **`5` (`SYM_POINT_C2`, `cx_2x, cy_2y`):** $180^\circ$ point symmetry $(2x_s - x, 2y_s - y)$ — `S, Z, N, ~`.
- **`6` (`SYM_BIAXIAL_D2`, `cx_2x, cy_2y`):** 4-quadrant closure (`25 %` geometry stored) — `O, H, I, X, +, 8`.
- **`7` (`SYM_OCTAGONAL_D4`, `cx_2x, cy_2y`):** 8-octant dihedral closure (`12.5 %` geometry stored) — `*, ⚙, ☀`.

Orientation-reversing reflections negate `CIRCULAR_ARC` `sweep_i8`. If `sym_join == 1`, reflected segments append in reverse order to close/continue a
single contour (as in `Ω` and `3`); if `sym_join == 0`, reflected subpaths emit separately (skipping open linear strokes fixed pointwise by the axis).

### 7.2 2-Byte Parametric Derived Glyphs (`KIND_DERIVED = 2`, `FEAT_DERIVED`)

A `KIND_DERIVED` payload record (`[derive_ctl: u8, base_gid: u8/u16, optional overrides...]`) derives a glyph from `base_gid`:
- **`PRESET = 0x1` (`DERIVE_LOWERCASE`):** Scales by $(s_{\text{low},x}, x_H / C_H)$ pinned to baseline (**`C`$\to$`c`, `O`$\to$`o`, `S`$\to$`s`,
  `V`$\to$`v`, `W`$\to$`w`, `X`$\to$`x`, `Z`$\to$`z`** in **2 Bytes**).
- **`PRESET = 0x2` (`DERIVE_SUPERSCRIPT`):** Scales by `super_scale_uq2_6 / 64` and shifts by `super_rise_i8 %` of $C_H$ (**Square `²`, Cube `³`,
  `¹`, `⁰..⁹`, `ⁿ`** in **2 Bytes**).
- **`PRESET = 0x3` (`DERIVE_SUBSCRIPT`):** Scales by `sub_scale_uq2_6 / 64` and shifts by `sub_drop_i8 %` of $C_H$ (**`₂`, `₃`, `₀..₉`** in
  **2 Bytes**).
- **`PRESET = 0x4 / 0x5`:** `DERIVE_NUMERATOR` / `DERIVE_DENOMINATOR` (`0.60` scale).
- **`PRESET = 0x6 / 0x7 / 0x8`:** `DERIVE_MIRROR_H` (`(`$\to$`)`, `[`$\to$`]`, `<`$\to$`>`), `DERIVE_MIRROR_V`, `DERIVE_ROTATE_180` (`!`$\to$`¡`,
  `?`$\to$`¿`).
- **`PRESET = 0x0` (`DERIVE_CUSTOM`):** Explicit `sx_uq2_6: u8, sy_uq2_6: u8, dx: i8/i16, dy: i8/i16`.
- **Optical Stroke Compensation:** Unless `derive_ctl.Bit7 == 1`, strokes of down-scaled derived glyphs are boosted by $s_{\text{mean}}^{-\gamma}$
  ($\gamma = (\text{header.optical\_and\_lower} \gg 4)/16.0$), preventing thin/faded superscripts and subscripts.

---

## 8. Tier 2 (`Medium`) — Subroutines, Hinting, and Kerning/Ligatures

1. **Shared Path Dictionary (`SUBR` + `CALL`, `FEAT_SUBR_COMP`):** `CALL` applies 3-bit $D_4$ transform `xf` (`Bit0=flip_x`, `Bit1=flip_y`,
   `Bit2=swap_xy`) and 2-bit anchor (`00` origin, `01` pen $P_0$, `10` explicit `(tx,ty)`, `11` `(tx,ty,scale_uq2_6)`), allowing one stem+bowl motif
   to generate `'b'`, `'d'`, `'p'`, `'q'`. `KIND_COMPOSITE` (`kind=3`) stacks $M \in [2..16]$ `KIND_DERIVED` component records (`PRESET=0xF` selects a
   `SUBR` diacritic directly).
2. **Declarative Auto-Hinting (`EXT_HINT`, Tag `0x02`, `req_tier = 2`, `FEAT_AUTOHINT`):**
   Payload: `blue_fuzz: u8, stem_snap_v: u8, stem_snap_h: u8, zone_count: u8`, followed by `zone_count × (ref_y: i16, overshoot_y: i16)`. At low PPEM,
   renderers snap points within `blue_fuzz` of an alignment zone to integer pixel rows and quantize vertical/horizontal stem widths to integer
   pixels — achieving crisp Non-Retina stems with **zero bytecode VM**.
3. **Pair Kerning & Multi-Codepoint Ligatures (`EXT_KERN_LIGA`, Tag `0x03`, `req_tier = 2`, `FEAT_KERN_LIGA`):**
   Payload: `kern_count: u16, liga_count: u16`, followed by:
   - `kern_count` sorted 8-byte records `{ left_gid: u16, right_gid: u16, kern_em: i16, _pad: u16 }` ($O(\log N)$ binary search),
   - `liga_count` 12-byte records `{ seq_len: u8 [2..4], flags: u8, target_gid: u16, in_gids: [u16; 4] }`, mapping e.g. `'=' + '>'` to unencoded
     Variant Glyph `0x110000` (`'⇒'`) or `'!' + '=' + '='` to `'≢'`.

---

## 9. Tier 3 (`Large`) — Anchors, UVS, Color Palettes, and Variable Axes

1. **Dynamic Mark Attachment (`EXT_ANCHOR`, Tag `0x04`, `req_tier = 3`, `FEAT_ANCHOR_MARK`):**
   `count: u16, _pad: u16` + sorted 8-byte records `{ gid: u16, class_id: u8, is_mark: u8, x: i16, y: i16 }`, aligning combining marks (`U+0300..`) to
   base glyphs by matching `class_id` (`TOP=0`, `BOTTOM=1`, `OVERLAY=2`).
2. **Unicode Variation Sequences & Cursive Italic Overrides (`EXT_UVS_ITAL`, Tag `0x05`, `req_tier = 3`, `FEAT_UVS_ITAL`):**
   `uvs_count: u16, ital_count: u16` + `uvs_count × { base_cp: u32, target_gid: u16, vs_index: u8, _pad: u8 }` (e.g. slashed vs. dotted `'0'`) +
   `ital_count × { upright_gid: u16, italic_gid: u16 }` (true cursive glyph topology replacements before shear skewing).
3. **Theme-Aware Color Palettes & Gradients (`EXT_COLR`, Tag `0x06`, `req_tier = 3`, `FEAT_COLOR_PAL`):**
   `pal_count: u8` (`0`=Light, `1`=Dark), `cols_per_pal: u8`, `colr_glyph_count: u16`, `RGBA8888` palette array (`0xFF` = inherit text foreground),
   followed by `{ base_gid: u16, layer_count: u8, _pad: u8 }` and layers `{ layer_gid: u16, paint_mode: u8 [0=Solid, 1=LinearGrad, 2=RadialGrad],
   color_idx: u8 }` (+ 6-byte gradient vector when `paint_mode > 0`).
4. **Continuous Variable-Font Axes (`EXT_VAR`, Tag `0x07`, `req_tier = 3`, `FEAT_VAR_AXES`):**
   `axis_count: u8, flags: u8, delta_set_count: u16`, axis descriptors `{ tag: [u8; 4], min_val: i16, def_val: i16, max_val: i16, _pad: u16 }`, and
   compact per-glyph delta streams modulating coordinates, `LP` exponent $n$, and `STROKE` radii across arbitrary continuous design axes (`wght`,
   `wdth`, `opsz`).

---

## 10. Tier 4 (`Extra Large`) — Complex Shaping, Math, and Vertical CJK

1. **Contextual Complex-Script Shaping (`EXT_SHAPE`, Tag `0x08`, `req_tier = 4`, `FEAT_COMPLEX_GSUB`):**
   `joining_count: u16, ctx_rule_count: u16` + 8-byte Arabic/cursive joining records `{ isol_gid: u16, init_gid: u16, medi_gid: u16, fina_gid: u16 }`
   + contextual backtrack/input/lookahead substitution rules and Indic syllable cluster reordering descriptors + ligature caret X-splits.
2. **Mathematical Formula Assembly (`EXT_MATH`, Tag `0x09`, `req_tier = 4`, `FEAT_MATH_LAYOUT`):**
   `axis_h: i16, rule_thick: i16, assembly_count: u16, cutin_count: u16`, followed by extensible delimiter/integral assemblies `{ base_gid: u16,
   is_vert: u8, part_count: u8 }` + parts `{ part_gid: u16, is_extender: u8, min_overlap: u8 }` (repeating `is_extender == 1` segments to arbitrary
   height without distorting terminal hooks!) + corner subscript/superscript cut-in kerning records.
3. **Vertical CJK Layout (`EXT_VERT`, Tag `0x0A`, `req_tier = 4`, `FEAT_VERT_CJK`):**
   `def_vert_adv: u16, def_vert_org_y: i16, ovr_count: u16, valt_count: u16` + sparse per-glyph vertical metric overrides `{ gid: u16, v_adv: u16,
   vx: i16, vy: i16 }` + vertical punctuation rotation alternates `{ horiz_gid: u16, vert_gid: u16 }`.

---

## 11. Deterministic Execution, Security, and Freestanding Resource Bounds

1. **Mandatory Integrity Check:** Decoders **SHALL** validate the trailing IEEE 802.3 `CRC-32` prior to directory lookup or stream evaluation.
2. **Zero-Heap Static Stack Bounds:** `CALL` recursion depth **SHALL NOT** exceed `MAX_CALL_DEPTH = 4`; `KIND_DERIVED`/`KIND_COMPOSITE` reference
   depth **SHALL NOT** exceed `MAX_DERIVE_DEPTH = 2`; `SYM` scope nesting **SHALL NOT** exceed `2`.
3. **Bounded Work Budget:** Evaluating a single glyph **SHALL NOT** exceed `1024` decoded instructions or `2048` output curve primitives.

---

## 12. Normative Byte-Level Examples (Across All Five Tiers)

All binary bitstreams, TLV chunks, directory words, and CRC-32 values below are programmatically verified.

### 12.1 Pure Embedded `Basic` (`Tier 0`) Font File — Complete Self-Contained `79-Byte` `.fgf` Dump

An embedded MCU monospace font `"TinyMCU"` using **only `Basic` (`Tier 0`)** (`feature_mask = 0x0000`, `ext_words = 0`, `min_tier = 0`,
`max_tier = 0`, `SYNTH_STYLES = 1`, `MONOSPACE = 1` $\implies$ `tier_and_flags = 0xC0`) with $K = 2$ active opcodes `{M(0), HV(2)}`
(`active_opcode_mask = 0x00000005` $\implies w_{\text{op}} = \mathbf{1\text{ bit}}$: `0`=`M`, `1`=`HV`). Glyph `'L'` (`U+004C`, `CADV = 0`):
`M(1,0) -> HV(vert,14) -> HV(horiz,8)` = **`21 bits` = `3 Bytes`** (`08 7D 40`), supporting **`Light`, `Regular`, `Bold`, and `Italic` skewing** out
of **79 Bytes total**:

```text
0x0000: 89 46 47 46 01 00 10 C0 05 00 00 00 00 00 0E 00  | \x89FGF v1.0, U4+Ydown, Tier 0..0+Mono+Synth, mask=5, feat=0
0x0010: 0E 00 00 00 0E 00 09 00 08 00 28 6B 12 8A 26 2D  | em=14, adv=8, wght=400, gain=0x6B, italic=+18 (8.0 deg)
0x0020: 26 EE 01 00 03 00 00 00 00 00 00 00 07 54 69 6E  | glyphs=1, payload=3 B, subr=0, ext=0, len=7 "Tin
0x0030: 79 4D 43 55 00 00 00 00 00 00 00 00 00 00 00 00  | yMCU\0..." (end of 64-byte header)
0x0040: 4C 00 20 00 00 00 50 01 08 7D 40 36 8E B6 C1     | Dir[0] 'L' (tier=0, 21b) | Payload: 08 7D 40 | CRC-32 LE
```

### 12.2 Section-2 Extension Chunk Byte-Level Hex Examples (`Tier 2` .. `Tier 4`)

Each chunk begins with `[tag: u8, req_tier: u8, payload_words: u16 LE]`, allowing instant $O(1)$ skipping when `req_tier > T_rend`:

```text
1. EXT_HINT (Tag 0x02, Tier 2 Medium, 20 B — fuzz=1, snapV=2, snapH=2, 3 BlueZones: [14,14], [9,9], [0,0]):
   02 02 04 00 | 01 02 02 03 | 0E 00 0E 00 | 09 00 09 00 | 00 00 00 00

2. EXT_KERN_LIGA (Tag 0x03, Tier 2 Medium, 28 B — Kern('L'=5,'O'=6 -> -1) + Liga('='=3,'>'=4 -> VGID#14 '=>')):
   03 02 06 00 | 01 00 01 00 | 05 00 06 00 FF FF 00 00 | 02 00 0E 00 03 00 04 00 00 00 00 00

3. EXT_ANCHOR (Tag 0x04, Tier 3 Large, 24 B — Base 'O'(gid=6) TOP@(5,0) + Combining Diaeresis(gid=15) TOP@(5,2)):
   04 03 05 00 | 02 00 00 00 | 06 00 00 00 05 00 00 00 | 0F 00 00 01 05 00 02 00

4. EXT_UVS_ITAL (Tag 0x05, Tier 3 Large, 20 B — UVS('0' U+0030 + VS1 -> gid=16) + CursiveItal(gid=7 -> gid=17)):
   05 03 04 00 | 01 00 01 00 | 30 00 00 00 10 00 00 00 | 07 00 11 00

5. EXT_COLR (Tag 0x06, Tier 3 Large, 36 B — Light & Dark 2-color RGBA8 palettes + 2-layer icon on gid=12):
   06 03 08 00 | 02 02 01 00 | D1 4A 1F FF 1E 24 30 FF | FF 7A 45 FF E2 E8 F0 FF | 0C 00 02 00 12 00 00 00 13 00 00 01

6. EXT_VAR (Tag 0x07, Tier 3 Large, 20 B — Continuous 'wght' axis min=100, def=400, max=900):
   07 03 04 00 | 01 00 00 00 | 77 67 68 74 64 00 90 01 | 84 03 00 00

7. EXT_SHAPE (Tag 0x08, Tier 4 Extra Large, 16 B — Arabic Beh joining quartet isol=20, init=21, medi=22, fina=23):
   08 04 03 00 | 01 00 00 00 | 14 00 15 00 16 00 17 00

8. EXT_MATH (Tag 0x09, Tier 4 Extra Large, 28 B — Extensible '(' gid=24 from TopHook=25, Extender=26, BotHook=27):
   09 04 06 00 | 07 00 01 00 01 00 00 00 | 18 00 01 03 | 19 00 00 01 | 1A 00 01 01 | 1B 00 00 01

9. EXT_VERT (Tag 0x0A, Tier 4 Extra Large, 16 B — Vertical CJK def_vadv=14, vorg_y=12, '('=24 -> '︵'=28):
   0A 04 03 00 | 0E 00 0C 00 00 00 01 00 | 18 00 1C 00
```

### 12.3 Complete Mixed-Tier `FGF v1.0` Reference File (`310 Bytes`, Tiers `0..2`: `Basic` + `Small` + `Medium`)

This complete `310-Byte` `.fgf` file (`"FerrumOS Core"`, `tier_and_flags = 0x90` [`min=0 Basic`, `max=2 Medium`, `SYNTH_STYLES=1`],
`feature_mask = 0x0037`, `active_opcode_mask = 0x0000464F` [$K=8 \implies w_{\text{op}}=3\text{ bits}$], `ext_words = 12` [`48 B`: `EXT_HINT` +
`EXT_KERN_LIGA`]) contains **15 glyphs across Tiers `0`, `1`, and `2`**:
- **Tier 0 (`Basic`, rendered even by a 200-LOC MCU renderer!):** `' '` (`U+0020`), `'='` (`U+003D`), `'>'` (`U+003E`), `'L'` (`U+004C`,
  `A0 20 BC 92`), and Variant Ligature `'⇒'` (`0x110000`).
- **Tier 1 (`Small`, skipped by `Basic`, rendered by `Small`+):** `'2'` (`A0 29 25 10 08 F2 48`), `'3'` (horizontal symmetry: `A7 01 28 8E A0`),
  `'²'` (`02 01`), `'³'` (`02 02`), `'Ω'` (vertical symmetry: `E6 00 E4 45 C8 C0 56`), `'₂'` (`03 01`).
- **Tier 2 (`Medium`, skipped by `Basic`/`Small`, rendered by `Medium`+):** `'O'` ($L_4$ superellipse: `CA 40 AE AE`), `'b'` (`CALL SUBR#0`:
  `AE 00 00`), `'d'` (`CALL SUBR#0` mirrored: `AE 00 69 00`), and `'o'` (`01 06` — tagged `req_tier = 2` by `REQ_TIER_CLOSURE` because target `'O'`
  is Tier 2!).

```text
0x0000: 89 46 47 46 01 00 10 90 4F 46 00 00 37 00 0E 00  | Header: \x89FGF v1.0, Tier 0..2+Synth, mask=0x464F, feat=0x37
0x0010: 0E 00 FF FF 0E 00 09 00 06 00 28 6B 12 8A 26 2D  | Header: metrics, wght=400, gain=0x6B, skew=+18, opt/low=0x8A
0x0020: 26 EE 0F 00 46 00 00 00 01 00 0C 00 0D 46 65 72  | Header: glyphs=15, payload=70 B, subr=1, ext=12w, "Fer
0x0030: 72 75 6D 4F 53 20 43 6F 72 65 00 00 00 00 00 00  | Header: rumOS Core\0..." (end of 64-byte header)
0x0040: 02 02 04 00 01 02 02 03 0E 00 0E 00 09 00 09 00  | Sec 2: EXT_HINT (tag=2, tier=2, 20 B)
0x0050: 00 00 00 00 03 02 06 00 01 00 01 00 05 00 06 00  | Sec 2: ..end HINT | EXT_KERN_LIGA (tag=3, tier=2, 28 B)..
0x0060: FF FF 00 00 02 00 0E 00 03 00 04 00 00 00 00 00  | Sec 2: ..Kern('L','O'=-1) + Liga('=','>' -> gid 14 '=>')
0x0070: 20 00 00 00 00 00 00 00 32 00 20 18 07 00 50 03  | Dir[0] ' '(T0),  Dir[1] '2'(T1, off=7,  53b)
0x0080: 33 00 20 1D 0E 00 70 02 3D 00 20 08 13 00 A0 02  | Dir[2] '3'(T1),  Dir[3] '='(T0, off=19, 42b)
0x0090: 3E 00 20 08 19 00 50 02 4C 00 20 08 1E 00 F0 01  | Dir[4] '>'(T0),  Dir[5] 'L'(T0, off=30, 31b)
0x00A0: 4F 00 20 28 22 00 F0 01 62 00 20 28 26 00 40 01  | Dir[6] 'O'(T2),  Dir[7] 'b'(T2, off=38, 20b)
0x00B0: 64 00 20 28 29 00 C0 01 6F 00 40 20 2D 00 20 00  | Dir[8] 'd'(T2),  Dir[9] 'o'(T2, DERIVED -> 'O')
0x00C0: B2 00 40 10 2F 00 20 00 B3 00 40 10 31 00 20 00  | Dir[10] '²'(T1), Dir[11] '³'(T1)
0x00D0: A9 03 A0 1C 33 00 70 03 82 20 40 10 3A 00 20 00  | Dir[12] 'Ω'(T1), Dir[13] '₂'(T1)
0x00E0: 00 00 31 08 3C 00 B0 04 00 00 10 03 02 0B C0 5A  | Dir[14] '=>'(0x110000, T0) | SUBR[0] | Payload: SUBR#0..
0x00F0: 0F 20 00 A0 29 25 10 08 F2 48 A7 01 28 8E A0 A0  | ..SUBR#0 | '2'               | '3'           | '='..
0x0100: 2A 92 06 52 40 A0 46 61 C9 58 A0 20 BC 92 CA 40  | ..'='          | '>'           | 'L'         | 'O'..
0x0110: AE AE AE 00 00 AE 00 69 00 01 06 02 01 02 02 E6  | ..'O' | 'b'    | 'd'       | 'o' | '²' | '³' | 'Ω'..
0x0120: 00 E4 45 C8 C0 56 03 01 F0 2A 96 06 52 C4 91 E7  | ..'Ω'             | '₂' | '=>' (VGID 0x110000)..
0x0130: 33 80 6F 76 88 0B                                | ..'=>' | CRC-32 (0x0B88766F LE)
```

---

## 13. Annex A (Informative): Capability Matrix vs. TrueType and OpenType

| Capability Dimension | TrueType (`glyf`) | OpenType (`CFF`/`OFF`) | **`FGF v1.0` (`Basic`..`Small`)** | **`FGF v1.0` (`Medium`..`Extra Large`)** |
| :--- | :--- | :--- | :--- | :--- |
| **Minimum Embedded Renderer Size** | `> 8–15 KiB` | `> 20–50 KiB` | **`~200 LOC` (`< 2 KiB`, `0` Heap)** | Progressive $O(1)$ per-glyph tier fallback |
| **Single-File Light/Reg/Bold + Italic** | Separate files (unless heavy `gvar`) | Separate files (unless `CFF2`) | **Native anisotropic weight + shear skew** | + True cursive alternates & `EXT_VAR` axes |
| **Opcode & Coordinate Bit Density** | `8-bit` flags, `8/16-bit` coords | `8/16-bit` ops, `1..5 B` coords | **`1..3-bit` ops, `4..8-bit` coords** | **`1..4-bit` ops, `4..16-bit` coords** |
| **Analytical Curves & Symmetries** | Quadratic only, 0 symmetry | Cubic only, 0 symmetry | **Exact Arcs, Circles, 7 Dihedral Symmetries** | **+ Superellipses ($L_p$), Catmull-Rom, Conics, Clothoids** |
| **Super/Subscripts (`²`, `³`, `₂`) & Case** | Verbose composite records | Manual duplicate outlines | **`2-Byte` presets + Optical Stroke Gain** | + `EXT_MATH` extensible brackets/integrals & cut-ins |
| **Hinting, Shaping, Color & CJK** | Turing-complete VM (`fpgm` risk) | Complex multi-table graph | Clean $O(1)$ skip (`ext_words` / `req_tier`) | **VM-free `EXT_HINT`, `KERN_LIGA`, `ANCHOR`, `COLR`, `SHAPE`, `VERT` (`64 MiB`)** |

---

## 14. Annex B (Normative): Canonical Opcode Reference Fonts and 512x512 RGBA PNGs

Each subsection `B.1..B.14` exposes a **complete, self-contained, CRC-32-verified `FGF v1.0` binary font file** (`0x0000 .. EOF`) demonstrating all
**16 Canonical Opcodes (`ID 0..15`)** in tier order, paired with its **`512×512 px` 8-bit RGBA (`PNG color_type = 6`, transparent alpha channel
`A = 0` exterior, `16×` supersampled anti-aliased `A = 1..255` edges)** reference rendering decoded directly from that binary buffer at maximal
undistorted font scale (`488 px` active span inside `512×512 px`).

### B.1 Opcodes `M (0)`, `L (1)`, `Z (3)` — Linear Outline & Closed Counter

- **Required Conformance Tier:** Tier 0 (`Basic`)
- **Featured Opcodes:** `M` (`0x0`), `L` (`0x1`), `Z` (`0x3`) — $K=3 \implies w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Latin Capital `'A'` (`U+0041`, `U8_POINT` grid, outer contour + inner counter hole)
- **Complete `.fgf` Binary Size:** **`99 Bytes`** (`IEEE 802.3 CRC-32 = 0xC5D4100F`)

```text
0x0000: 89 46 47 46 01 00 12 C0 0B 00 00 00 00 00 00 01  |.FGF............|
0x0010: F0 00 F0 FF F0 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 17 00 00 00 00 00 00 00 0A 46 47 46  |&............FGF|
0x0030: 20 42 31 20 4D 4C 5A 00 00 00 00 00 00 00 00 00  | B1 MLZ.........|
0x0040: 41 00 20 00 00 00 80 0B 20 03 1E CF 06 EB C1 A2  |A. ..... .......|
0x0050: B8 57 AE 14 6F 04 53 C2 20 13 16 A9 26 5A 4A 0F  |.W..o.S. ...&ZJ.|
0x0060: 10 D4 C5                                         |...|
```

- **Reference Binary & Rendering:** [`fgf_b01_mlz_A.fgf`](../../assets/fgf-showcase/fgf_b01_mlz_A.fgf) |
  [`fgf_b01_mlz_A.png`](../../assets/fgf-showcase/fgf_b01_mlz_A.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.1 512x512 RGBA](../../assets/fgf-showcase/fgf_b01_mlz_A.png)

### B.2 Opcode `HV (2)` — 1-Coordinate Orthogonal Stems on `4-bit` Grid

- **Required Conformance Tier:** Tier 0 (`Basic`)
- **Featured Opcodes:** `M` (`0x0`), `HV` (`0x2`), `Z` (`0x3`) — $K=3 \implies w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Greek Capital Digamma `'Ϝ'` (`U+03DC`, `U4_NIBBLE` `4-bit` grid, 100 % orthogonal stems & serifs)
- **Complete `.fgf` Binary Size:** **`93 Bytes`** (`IEEE 802.3 CRC-32 = 0x0FE5946A`)

```text
0x0000: 89 46 47 46 01 00 10 C0 0D 00 00 00 00 00 0F 00  |.FGF............|
0x0010: 0F 00 00 00 0F 00 0A 00 0E 00 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 11 00 00 00 00 00 00 00 09 46 47 46  |&............FGF|
0x0030: 20 42 32 20 48 56 00 00 00 00 00 00 00 00 00 00  | B2 HV..........|
0x0040: DC 03 20 00 00 00 30 08 04 16 B4 56 C9 2B 65 4E  |.. ...0....V.+eN|
0x0050: 12 BD 4E FD 0B D4 4C 90 C0 6A 94 E5 0F           |..N...L..j...|
```

- **Reference Binary & Rendering:** [`fgf_b02_hv_digamma.fgf`](../../assets/fgf-showcase/fgf_b02_hv_digamma.fgf) |
  [`fgf_b02_hv_digamma.png`](../../assets/fgf-showcase/fgf_b02_hv_digamma.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.2 512x512 RGBA](../../assets/fgf-showcase/fgf_b02_hv_digamma.png)

### B.3 Opcode `Q (4)` — Quadratic Bézier Splines

- **Required Conformance Tier:** Tier 0 (`Basic`)
- **Featured Opcodes:** `M` (`0x0`), `L` (`0x1`), `Z` (`0x3`), `Q` (`0x4`) — $K=4 \implies w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Latin Capital `'G'` (`U+0047`, `U8_POINT` grid)
- **Complete `.fgf` Binary Size:** **`124 Bytes`** (`IEEE 802.3 CRC-32 = 0x4D34C89B`)

```text
0x0000: 89 46 47 46 01 00 12 C0 1B 00 00 00 00 00 00 01  |.FGF............|
0x0010: F2 00 F2 FF F2 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 30 00 00 00 00 00 00 00 0B 46 47 46  |&...0........FGF|
0x0030: 20 42 33 20 51 55 41 44 00 00 00 00 00 00 00 00  | B3 QUAD........|
0x0040: 47 00 20 00 00 00 E0 17 37 92 9B 85 CE 98 D2 08  |G. .....7.......|
0x0050: D3 42 34 42 80 D0 B3 21 33 3B 6C CB C9 C6 12 71  |.B4B...!3;l....q|
0x0060: 84 78 7A 1E 1E 88 EF A3 CA 13 CB 16 F2 16 80 C5  |.xz.............|
0x0070: 83 A0 83 BC 40 ED E4 A8 9B C8 34 4D              |....@.....4M|
```

- **Reference Binary & Rendering:** [`fgf_b03_quad_G.fgf`](../../assets/fgf-showcase/fgf_b03_quad_G.fgf) |
  [`fgf_b03_quad_G.png`](../../assets/fgf-showcase/fgf_b03_quad_G.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.3 512x512 RGBA](../../assets/fgf-showcase/fgf_b03_quad_G.png)

### B.4 Opcode `A (6)` (`CIRCULAR_ARC`) & Vertical Symmetry (`SYM_VERT`)

- **Required Conformance Tier:** Tier 1 (`Small`)
- **Featured Opcodes:** `M` (`0x0`), `HV` (`0x2`), `A` (`0x6`) + `sym_mode = 1` (`SYM_VERT`, `join = 1`) — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Greek Capital Omega `'Ω'` (`U+03A9` — watertight closed outline authored from left half only)
- **Complete `.fgf` Binary Size:** **`92 Bytes`** (`IEEE 802.3 CRC-32 = 0x4650A821`)

```text
0x0000: 89 46 47 46 01 00 12 C9 45 00 00 00 01 00 00 01  |.FGF....E.......|
0x0010: EC 00 EC FF EC 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 10 00 00 00 00 00 00 00 0C 46 47 46  |&............FGF|
0x0030: 20 42 34 20 4F 4D 45 47 41 00 00 00 00 00 00 00  | B4 OMEGA.......|
0x0040: A9 03 A0 14 00 00 B0 07 80 10 02 12 06 26 7A 14  |.............&z.|
0x0050: 7D 89 99 E0 50 06 86 60 21 A8 50 46              |}...P..`!.PF|
```

- **Reference Binary & Rendering:** [`fgf_b04_arc_vert_omega.fgf`](../../assets/fgf-showcase/fgf_b04_arc_vert_omega.fgf) |
  [`fgf_b04_arc_vert_omega.png`](../../assets/fgf-showcase/fgf_b04_arc_vert_omega.png) (generated via
  [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.4 512x512 RGBA](../../assets/fgf-showcase/fgf_b04_arc_vert_omega.png)

### B.5 Opcode `CIRC (8)` (`CIRCLE`) & Anti-Diagonal Symmetry (`SYM_DIAG_ANTI`)

- **Required Conformance Tier:** Tier 1 (`Small`)
- **Featured Opcodes:** `M` (`0x0`), `L` (`0x1`), `Z` (`0x3`), `CIRC` (`0x8`) + `sym_mode = 4` — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Percent Sign `'%'` (`U+0025` — 1 outer/inner ring authored, 2nd ring anti-diagonally mirrored)
- **Complete `.fgf` Binary Size:** **`95 Bytes`** (`IEEE 802.3 CRC-32 = 0x9B07DB33`)

```text
0x0000: 89 46 47 46 01 00 12 C9 0B 01 00 00 01 00 00 01  |.FGF............|
0x0010: F0 00 F0 FF F0 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 13 00 00 00 00 00 00 00 0B 46 47 46  |&............FGF|
0x0030: 20 42 35 20 43 49 52 43 00 00 00 00 00 00 00 00  | B5 CIRC........|
0x0040: 25 00 20 12 00 00 20 09 80 40 0C E1 67 A8 C9 32  |%. ... ..@..g..2|
0x0050: EA 45 B3 AD 11 10 C3 A2 22 0B 80 33 DB 07 9B     |.E......"..3...|
```

- **Reference Binary & Rendering:** [`fgf_b05_circ_diag_percent.fgf`](../../assets/fgf-showcase/fgf_b05_circ_diag_percent.fgf) |
  [`fgf_b05_circ_diag_percent.png`](../../assets/fgf-showcase/fgf_b05_circ_diag_percent.png) (generated via
  [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.5 512x512 RGBA](../../assets/fgf-showcase/fgf_b05_circ_diag_percent.png)

### B.6 Opcode `EA (7)` — Rotated Elliptical Arc ($\phi = 28.1^\circ$)

- **Required Conformance Tier:** Tier 2 (`Medium`)
- **Featured Opcodes:** `M` (`0x0`), `L` (`0x1`), `Z` (`0x3`), `EA` (`0x7`) — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Greek Theta `'θ'` (`U+03B8` — tilted elliptical outer bowl & inner counter arches)
- **Complete `.fgf` Binary Size:** **`109 Bytes`** (`IEEE 802.3 CRC-32 = 0x0ED99B64`)

```text
0x0000: 89 46 47 46 01 00 12 D2 8B 00 00 00 00 00 00 01  |.FGF............|
0x0010: F0 00 F0 FF F0 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 21 00 00 00 00 00 00 00 09 46 47 46  |&...!........FGF|
0x0030: 20 42 38 20 45 41 00 00 00 00 00 00 00 00 00 00  | B8 EA..........|
0x0040: B8 03 20 20 00 00 80 10 2E 06 35 27 62 94 8E 8D  |..  ......5'b...|
0x0050: 49 D8 A6 E0 62 16 18 9B 69 4C D1 60 A1 61 8A 2A  |I...b...iL.`.a.*|
0x0060: 27 94 A6 CC D1 60 A2 A2 7A 64 9B D9 0E           |'....`..zd...|
```

- **Reference Binary & Rendering:** [`fgf_b08_ea_theta.fgf`](../../assets/fgf-showcase/fgf_b08_ea_theta.fgf) |
  [`fgf_b08_ea_theta.png`](../../assets/fgf-showcase/fgf_b08_ea_theta.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.6 512x512 RGBA](../../assets/fgf-showcase/fgf_b08_ea_theta.png)

### B.7 Opcode `LP (9)` — Lamé Superellipse ($|u/a|^4 + |v/b|^4 = 1$, $w_{\text{op}} = 1\text{ bit}$)

- **Required Conformance Tier:** Tier 2 (`Medium`)
- **Featured Opcodes:** `CIRC` (`0x8`), `LP` (`0x9`) — $K=2 \implies w_{\text{op}} = \mathbf{1\text{ bit}}$
- **Glyph Specimen:** Programmer Dotted Zero `'0'` (`U+0030` — 3 instructions total: outer $L_4$, inner $L_{3.5}$, dot!)
- **Complete `.fgf` Binary Size:** **`90 Bytes`** (`IEEE 802.3 CRC-32 = 0xB64CFAEB`)

```text
0x0000: 89 46 47 46 01 00 12 D2 00 03 00 00 00 00 00 01  |.FGF............|
0x0010: F4 00 F4 FF F4 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 0E 00 00 00 00 00 00 00 09 46 47 46  |&............FGF|
0x0030: 20 42 39 20 4C 50 00 00 00 00 00 00 00 00 00 00  | B9 LP..........|
0x0040: 30 00 20 20 00 00 C0 06 90 2E 3B 40 40 57 0E 15  |0.  ......;@@W..|
0x0050: 20 20 10 10 02 90 EB FA 4C B6                    |  ......L.|
```

- **Reference Binary & Rendering:** [`fgf_b09_lp_zero.fgf`](../../assets/fgf-showcase/fgf_b09_lp_zero.fgf) |
  [`fgf_b09_lp_zero.png`](../../assets/fgf-showcase/fgf_b09_lp_zero.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.7 512x512 RGBA](../../assets/fgf-showcase/fgf_b09_lp_zero.png)

### B.8 Opcode `CR (10)` — Centripetal Catmull-Rom Interpolating Spline

- **Required Conformance Tier:** Tier 2 (`Medium`)
- **Featured Opcodes:** `M` (`0x0`), `CR` (`0xA`), `STROKE` (`0xF`) — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Ampersand `'&'` (`U+0026` — 0 off-curve control points, passes directly through 10 on-curve knots)
- **Complete `.fgf` Binary Size:** **`100 Bytes`** (`IEEE 802.3 CRC-32 = 0x2A04FC6B`)

```text
0x0000: 89 46 47 46 01 00 12 D2 01 84 00 00 00 00 00 01  |.FGF............|
0x0010: F0 00 F0 FF F0 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 18 00 00 00 00 00 00 00 0A 46 47 46  |&............FGF|
0x0030: 20 42 31 30 20 43 52 00 00 00 00 00 00 00 00 00  | B10 CR.........|
0x0040: 26 00 20 20 00 00 A0 0B 83 A0 DE E0 51 DD A0 12  |&.  ........Q...|
0x0050: 92 1A 06 A7 09 25 95 12 25 0F B3 9F BA 36 A6 00  |.....%..%....6..|
0x0060: 6B FC 04 2A                                      |k..*|
```

- **Reference Binary & Rendering:** [`fgf_b10_cr_ampersand.fgf`](../../assets/fgf-showcase/fgf_b10_cr_ampersand.fgf) |
  [`fgf_b10_cr_ampersand.png`](../../assets/fgf-showcase/fgf_b10_cr_ampersand.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.8 512x512 RGBA](../../assets/fgf-showcase/fgf_b10_cr_ampersand.png)

### B.9 Opcode `SYM (13)` — In-Stream Scoped Symmetry Inside an Asymmetric Glyph

- **Required Conformance Tier:** Tier 2 (`Medium`)
- **Featured Opcodes:** `M`, `L`, `Z`, `A`, `SYM` (`0xD` — `BIAXIAL_D2` 1-quadrant bowl scope + asymmetric tail)
- **Glyph Specimen:** Latin Capital `'Q'` (`U+0051`)
- **Complete `.fgf` Binary Size:** **`104 Bytes`** (`IEEE 802.3 CRC-32 = 0xCCB5E44E`)

```text
0x0000: 89 46 47 46 01 00 12 D2 4B 20 00 00 01 00 00 01  |.FGF....K ......|
0x0010: E6 00 E6 FF E6 00 9C 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 1C 00 00 00 00 00 00 00 0B 46 47 46  |&............FGF|
0x0030: 20 42 31 31 20 53 59 4D 00 00 00 00 00 00 00 00  | B11 SYM........|
0x0040: 51 00 20 20 00 00 90 0D 9D 78 3B 03 C0 73 D2 76  |Q.  .....x;..s.v|
0x0050: 20 15 CE CD E0 CB 82 04 85 63 EE E6 EE 3B DF 4D  | ........c...;.M|
0x0060: DB 10 49 00 4E E4 B5 CC                          |..I.N...|
```

- **Reference Binary & Rendering:** [`fgf_b11_sym_scope_Q.fgf`](../../assets/fgf-showcase/fgf_b11_sym_scope_Q.fgf) |
  [`fgf_b11_sym_scope_Q.png`](../../assets/fgf-showcase/fgf_b11_sym_scope_Q.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.9 512x512 RGBA](../../assets/fgf-showcase/fgf_b11_sym_scope_Q.png)

### B.10 Opcode `CALL (14)` — Cross-Glyph Shared Subroutine (`SUBR`) with $D_4$ Reflection

- **Required Conformance Tier:** Tier 2 (`Medium`)
- **Featured Opcodes:** `CALL` (`0xE` — `xform = 000` identity for `'b'`, `xform = 001` `flip_x` for `'d'`)
- **Glyph Specimen:** Lowercase `'b'` (`U+0062`) & `'d'` (`U+0064`) sharing 1 `SUBR #0` stem+bowl
- **Complete `.fgf` Binary Size:** **`112 Bytes`** (`IEEE 802.3 CRC-32 = 0x7F61DCBA`)

```text
0x0000: 89 46 47 46 01 00 12 92 4D 41 00 00 04 00 00 01  |.FGF....MA......|
0x0010: E8 00 E8 FF E8 00 9C 00 C0 00 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 02 00 18 00 00 00 01 00 00 00 0C 46 47 46  |&............FGF|
0x0030: 20 42 31 32 20 43 41 4C 4C 00 00 00 00 00 00 00  | B12 CALL.......|
0x0040: 62 00 20 28 10 00 80 01 64 00 20 28 13 00 80 02  |b. (....d. (....|
0x0050: 00 00 D0 07 02 01 84 64 6C 4C CB 61 48 FA 08 41  |.......dlL.aH..A|
0x0060: 46 09 D2 B0 C0 A0 00 C0 A0 06 BE 00 BA DC 61 7F  |F.............a.|
```

- **Reference Binary & Rendering:** [`fgf_b12_call_subr_bd.fgf`](../../assets/fgf-showcase/fgf_b12_call_subr_bd.fgf) |
  [`fgf_b12_call_subr_bd.png`](../../assets/fgf-showcase/fgf_b12_call_subr_bd.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.10 512x512 RGBA](../../assets/fgf-showcase/fgf_b12_call_subr_bd.png)

### B.11 Opcode `STROKE (15)` — Variable Analytical SDF Width & Cap Styles

- **Required Conformance Tier:** Tier 2 (`Medium`)
- **Featured Opcodes:** `M`, `HV`, `CIRC`, `STROKE` (`0xF` — Butt, Square, and Round caps) — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Greek Capital Phi `'Φ'` (`U+03A6` — 3 distinct stroke weights & cap styles)
- **Complete `.fgf` Binary Size:** **`96 Bytes`** (`IEEE 802.3 CRC-32 = 0x03251F5A`)

```text
0x0000: 89 46 47 46 01 00 12 D2 05 81 00 00 00 00 00 01  |.FGF............|
0x0010: E8 00 E8 FF E8 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 14 00 00 00 00 00 00 00 0E 46 47 46  |&............FGF|
0x0030: 20 42 31 33 20 53 54 52 4F 4B 45 00 00 00 00 00  | B13 STROKE.....|
0x0040: A6 03 20 20 00 00 C0 09 D3 E0 80 18 7D 1C 40 0A  |..  ........}.@.|
0x0050: 83 0A B0 54 E8 55 98 64 50 10 0A 50 5A 1F 25 03  |...T.U.dP..PZ.%.|
```

- **Reference Binary & Rendering:** [`fgf_b13_stroke_phi.fgf`](../../assets/fgf-showcase/fgf_b13_stroke_phi.fgf) |
  [`fgf_b13_stroke_phi.png`](../../assets/fgf-showcase/fgf_b13_stroke_phi.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.11 512x512 RGBA](../../assets/fgf-showcase/fgf_b13_stroke_phi.png)

### B.12 Opcode `RQ (5)` — Projective Rational Conic NURBS ($w = 0.703$ & $w = 1.75$)

- **Required Conformance Tier:** Tier 3 (`Large`)
- **Featured Opcodes:** `M` (`0x0`), `Z` (`0x3`), `RQ` (`0x5`) — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Crescent Moon `'☾'` (`U+263E` — exact elliptic + hyperbolic projective arcs)
- **Complete `.fgf` Binary Size:** **`95 Bytes`** (`IEEE 802.3 CRC-32 = 0x080BB6A4`)

```text
0x0000: 89 46 47 46 01 00 12 DB 29 00 00 00 00 00 00 01  |.FGF....).......|
0x0010: E8 00 E8 FF E8 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 13 00 00 00 00 00 00 00 0A 46 47 46  |&............FGF|
0x0030: 20 42 31 34 20 52 51 00 00 00 00 00 00 00 00 00  | B14 RQ.........|
0x0040: 3E 26 20 30 00 00 20 09 31 06 21 81 81 88 02 D8  |>& 0.. .1.!.....|
0x0050: 63 A3 13 A0 B6 44 80 C4 18 70 40 A4 B6 0B 08     |c....D...p@....|
```

- **Reference Binary & Rendering:** [`fgf_b14_rq_crescent.fgf`](../../assets/fgf-showcase/fgf_b14_rq_crescent.fgf) |
  [`fgf_b14_rq_crescent.png`](../../assets/fgf-showcase/fgf_b14_rq_crescent.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.12 512x512 RGBA](../../assets/fgf-showcase/fgf_b14_rq_crescent.png)

### B.13 Opcode `CLOTHOID (11)` — $G^2$ Linear-Curvature Euler / Cornu Spiral

- **Required Conformance Tier:** Tier 3 (`Large`)
- **Featured Opcodes:** `M` (`0x0`), `CLOTHOID` (`0xB`), `STROKE` (`0xF`) — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Partial Differential `'∂'` (`U+2202` — 3 curvature-fair Euler spiral segments)
- **Complete `.fgf` Binary Size:** **`93 Bytes`** (`IEEE 802.3 CRC-32 = 0x29B0D301`)

```text
0x0000: 89 46 47 46 01 00 12 DB 01 88 00 00 00 00 00 01  |.FGF............|
0x0010: F0 00 F0 FF F0 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 11 00 00 00 00 00 00 00 0D 46 47 46  |&............FGF|
0x0030: 20 42 31 35 20 45 55 4C 45 52 00 00 00 00 00 00  | B15 EULER......|
0x0040: 02 22 20 30 00 00 60 08 83 C0 4A 36 6E AC 30 8B  |." 0..`...J6n.0.|
0x0050: 94 0A 23 83 A7 0A 4B 30 C0 01 D3 B0 29           |..#...K0....)|
```

- **Reference Binary & Rendering:** [`fgf_b15_clothoid_partial.fgf`](../../assets/fgf-showcase/fgf_b15_clothoid_partial.fgf) |
  [`fgf_b15_clothoid_partial.png`](../../assets/fgf-showcase/fgf_b15_clothoid_partial.png) (generated via
  [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.13 512x512 RGBA](../../assets/fgf-showcase/fgf_b15_clothoid_partial.png)

### B.14 Opcode `WAVE (12)` — Analytical Harmonic Sinusoidal Wave

- **Required Conformance Tier:** Tier 3 (`Large`)
- **Featured Opcodes:** `M` (`0x0`), `WAVE` (`0xC`), `STROKE` (`0xF`) — $w_{\text{op}} = 2\text{ bits}$
- **Glyph Specimen:** Almost Equal `'≈'` (`U+2248` — exact sinusoidal wave primitives)
- **Complete `.fgf` Binary Size:** **`91 Bytes`** (`IEEE 802.3 CRC-32 = 0x00BD9EB9`)

```text
0x0000: 89 46 47 46 01 00 12 DB 01 90 00 00 00 00 00 01  |.FGF............|
0x0010: F0 00 F0 FF F0 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 0F 00 00 00 00 00 00 00 0C 46 47 46  |&............FGF|
0x0030: 20 42 31 36 20 57 41 56 45 00 00 00 00 00 00 00  | B16 WAVE.......|
0x0040: 48 22 20 30 00 00 60 07 83 C0 1A 5C 79 97 39 82  |H" 0..`....\y.9.|
0x0050: 01 AA 87 9A A3 98 20 B9 9E BD 00                 |...... ....|
```

- **Reference Binary & Rendering:** [`fgf_b16_wave_approx.fgf`](../../assets/fgf-showcase/fgf_b16_wave_approx.fgf) |
  [`fgf_b16_wave_approx.png`](../../assets/fgf-showcase/fgf_b16_wave_approx.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![B.14 512x512 RGBA](../../assets/fgf-showcase/fgf_b16_wave_approx.png)

---

## 15. Annex C (Normative): Feature, Style, and Extension Fonts with 512x512 RGBA PNGs

Subsections `C.1..C.5` expose complete, standalone `FGF v1.0` binary font files and `512×512` 8-bit RGBA PNG renderings for whole-glyph $D_4$
symmetry, `2-Byte` derived superscripts with optical stroke compensation, single-file `Light` / `Bold Italic` synthesis, multi-color `EXT_COLR`
vector layers, and `EXT_ANCHOR` + `EXT_MATH` extensible delimiter assembly.

### C.1 8-Fold Dihedral Symmetry (`SYM_OCTAGONAL_D4`) — 12.5 % Geometry Storage

- **Required Conformance Tier:** Tier 1 (`Small`)
- **Featured Mechanism:** `sym_mode = 7` (`SYM_OCTAGONAL_D4`, `join = 1`, `feature_mask = 0x0001`)
- **Glyph Specimen:** 8-Tooth Ferrum Gear `'⚙'` (`U+2699` — all 8 teeth expanded from 1 single $45^\circ$ octant)
- **Complete `.fgf` Binary Size:** **`97 Bytes`** (`IEEE 802.3 CRC-32 = 0x736D6439`)

```text
0x0000: 89 46 47 46 01 00 12 C9 43 01 00 00 01 00 00 01  |.FGF....C.......|
0x0010: F0 00 F0 FF F0 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 15 00 00 00 00 00 00 00 0E 46 47 46  |&............FGF|
0x0030: 20 42 36 20 44 34 20 47 45 41 52 00 00 00 00 00  | B6 D4 GEAR.....|
0x0040: 99 26 A0 17 00 00 10 0A 80 40 0F 28 07 C6 49 D3  |.&.......@.(..I.|
0x0050: 95 B2 AB 01 9D CC 37 47 47 80 80 2C 00 39 64 6D  |......7GG..,.9dm|
0x0060: 73                                               |s|
```

- **Reference Binary & Rendering:** [`fgf_b06_sym_d4_gear.fgf`](../../assets/fgf-showcase/fgf_b06_sym_d4_gear.fgf) |
  [`fgf_b06_sym_d4_gear.png`](../../assets/fgf-showcase/fgf_b06_sym_d4_gear.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![C.1 512x512 RGBA](../../assets/fgf-showcase/fgf_b06_sym_d4_gear.png)

### C.2 `KIND_DERIVED` (`2-Byte` Superscript `²` with Optical Stroke Compensation)

- **Required Conformance Tier:** Tier 1 (`Small`)
- **Featured Mechanism:** `PRESET = 0x2` (`DERIVE_SUPERSCRIPT`, payload `02 00` = `2 Bytes`, `feature_mask = 0x0002`)
- **Glyph Specimen:** Numeral `'2'` (`U+0032`) + Derived Square `'²'` (`U+00B2`) rendered side-by-side as `'2²'`
- **Complete `.fgf` Binary Size:** **`114 Bytes`** (`IEEE 802.3 CRC-32 = 0x9908C58D`)

```text
0x0000: 89 46 47 46 01 00 12 89 4F 00 00 00 02 00 00 01  |.FGF....O.......|
0x0010: EA 00 EA FF EA 00 9C 00 C4 00 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 02 00 1E 00 00 00 00 00 00 00 0D 46 47 46  |&............FGF|
0x0030: 20 42 37 20 44 45 52 49 56 45 00 00 00 00 00 00  | B7 DERIVE......|
0x0040: 32 00 20 18 00 00 00 0E B2 00 40 10 1C 00 20 00  |2. .......@... .|
0x0050: C4 03 0A 92 C1 58 FA 47 49 0B 14 CC 64 B4 5E A4  |.....X.GI...d.^.|
0x0060: 14 5C 82 E4 F9 22 15 BB A1 F2 B6 23 02 00 8D C5  |.\...".....#....|
0x0070: 08 99                                            |..|
```

- **Reference Binary & Rendering:** [`fgf_b07_derived_2_sq.fgf`](../../assets/fgf-showcase/fgf_b07_derived_2_sq.fgf) |
  [`fgf_b07_derived_2_sq.png`](../../assets/fgf-showcase/fgf_b07_derived_2_sq.png) (generated via [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![C.2 512x512 RGBA](../../assets/fgf-showcase/fgf_b07_derived_2_sq.png)

### C.3 Single-File Multi-Weight (`Light 220`) & `Bold 780 Italic` Skew Synthesis

- **Required Conformance Tier:** All Tiers (`Basic`..`Extra Large`)
- **Featured Mechanism:** Header `SYNTH_STYLES = 1`, `weight_gain = 0xFB`, `italic_slope_q1_7 = +24` ($\approx 10.6^\circ$)
- **Glyph Specimen:** Single stored `'R'` (`U+0052`) rendered twice: `Light 220` (left) & `Bold 780 Italic` (right)
- **Complete `.fgf` Binary Size:** **`94 Bytes`** (`IEEE 802.3 CRC-32 = 0x24D09C6C`)

```text
0x0000: 89 46 47 46 01 00 12 92 47 80 00 00 00 00 00 01  |.FGF....G.......|
0x0010: E4 00 E4 FF E4 00 98 00 C4 00 28 FB 18 8A 26 2D  |..........(...&-|
0x0020: 26 EE 01 00 12 00 00 00 00 00 00 00 0D 46 47 46  |&............FGF|
0x0030: 20 42 31 37 20 53 59 4E 54 48 00 00 00 00 00 00  | B17 SYNTH......|
0x0040: 52 00 20 28 00 00 F0 08 C4 81 A0 09 B9 14 69 1C  |R. (..........i.|
0x0050: 1B 83 F2 02 13 06 C7 E3 4D C8 6C 9C D0 24        |........M.l..$|
```

- **Reference Binary & Rendering:** [`fgf_b17_synth_weight_italic_R.fgf`](../../assets/fgf-showcase/fgf_b17_synth_weight_italic_R.fgf) |
  [`fgf_b17_synth_weight_italic_R.png`](../../assets/fgf-showcase/fgf_b17_synth_weight_italic_R.png) (generated via
  [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![C.3 512x512 RGBA](../../assets/fgf-showcase/fgf_b17_synth_weight_italic_R.png)

### C.4 Extension `EXT_COLR (0x06)` — Multi-Color RGBA Vector Layers & Gradient

- **Required Conformance Tier:** Tier 3 (`Large`)
- **Featured Mechanism:** Header `feature_mask = 0x0100` (`FEAT_COLOR_PAL`), 3 vector layers + `RGBA8` palette
- **Glyph Specimen:** Nerd-Font Forge Emblem (`U+E000` + Variant Layers `0x110001..0x110003`)
- **Complete `.fgf` Binary Size:** **`180 Bytes`** (`IEEE 802.3 CRC-32 = 0x8CBBF5CB`)

```text
0x0000: 89 46 47 46 01 00 12 D8 0B 02 00 00 00 01 00 01  |.FGF............|
0x0010: F4 00 F4 FF F4 00 A0 00 00 01 28 8B 16 8A 26 2D  |..........(...&-|
0x0020: 26 EE 04 00 24 00 00 00 00 00 0B 00 0C 46 47 46  |&...$........FGF|
0x0030: 20 42 31 38 20 43 4F 4C 52 00 00 00 00 00 00 00  | B18 COLR.......|
0x0040: 06 03 0A 00 01 04 01 00 22 2A 3A FF F4 60 24 FF  |........"*:..`$.|
0x0050: FF C8 45 FF FF F3 D6 FF 00 00 03 00 01 00 00 00  |..E.............|
0x0060: 02 00 01 02 01 00 00 00 03 00 00 03 00 E0 00 30  |...............0|
0x0070: 00 00 00 00 01 00 31 20 00 00 A0 02 02 00 31 20  |......1 ......1 |
0x0080: 06 00 40 05 03 00 31 00 11 00 20 09 C8 1D 1D 20  |..@...1... .... |
0x0090: 20 00 C8 15 95 A0 20 36 03 63 68 08 00 20 15 19  | ..... 6.ch.. ..|
0x00A0: 07 06 B2 01 90 90 60 2B 17 09 05 52 01 70 70 80  |......`+...R.pp.|
0x00B0: CB F5 BB 8C                                      |....|
```

- **Reference Binary & Rendering:** [`fgf_b18_ext_colr_emblem.fgf`](../../assets/fgf-showcase/fgf_b18_ext_colr_emblem.fgf) |
  [`fgf_b18_ext_colr_emblem.png`](../../assets/fgf-showcase/fgf_b18_ext_colr_emblem.png) (generated via
  [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![C.4 512x512 RGBA](../../assets/fgf-showcase/fgf_b18_ext_colr_emblem.png)

### C.5 Extensions `EXT_ANCHOR (0x04)` & `EXT_MATH (0x09)` — Extensible `{` + Dynamic `x̂`

- **Required Conformance Tier:** Tier 4 (`Extra Large`)
- **Featured Mechanism:** Header `feature_mask = 0x0840`, 5-part extensible `{` assembly + Mark-to-Base `x + U+0302`
- **Glyph Specimen:** Tall Assembled Brace `'{'` (`2×` extender repeat without hook distortion) + Anchored `'x̂'`
- **Complete `.fgf` Binary Size:** **`239 Bytes`** (`IEEE 802.3 CRC-32 = 0x30B0B3E1`)

```text
0x0000: 89 46 47 46 01 00 12 A2 47 80 00 00 40 08 00 01  |.FGF....G...@...|
0x0010: E8 00 E8 FF E8 00 94 00 78 00 28 8B 16 8A 26 2D  |........x.(...&-|
0x0020: 26 EE 07 00 37 00 00 00 00 00 0F 00 0C 46 47 46  |&...7........FGF|
0x0030: 20 42 31 39 20 4D 41 54 48 00 00 00 00 00 00 00  | B19 MATH.......|
0x0040: 04 03 05 00 02 00 00 00 00 00 00 00 46 00 4A 00  |............F.J.|
0x0050: 02 00 00 01 46 00 4C 00 09 04 08 00 78 00 08 00  |....F.L.....x...|
0x0060: 01 00 00 00 01 00 01 05 03 00 00 00 04 00 01 02  |................|
0x0070: 05 00 00 00 04 00 01 02 06 00 00 00 78 00 20 28  |............x. (|
0x0080: 00 00 30 06 7B 00 00 40 00 00 00 00 02 03 20 20  |..0.{..@......  |
0x0090: 0D 00 80 04 01 00 31 20 16 00 D0 03 02 00 31 20  |......1 ......1 |
0x00A0: 1E 00 E0 02 03 00 31 20 24 00 80 05 04 00 31 20  |......1 $.....1 |
0x00B0: 2F 00 D0 03 8C 81 60 06 18 0B A6 60 74 60 23 19  |/.....`....`t`#.|
0x00C0: 80 81 20 08 11 0A 31 11 6C 44 81 20 17 03 19 C1  |.. ...1.lD. ....|
0x00D0: 87 00 81 20 0E 0C 15 50 81 20 0E 15 18 C3 C1 03  |... ...P. ......|
0x00E0: 38 9C E0 81 20 0E 30 1A E7 27 00 E1 B3 B0 30     |8... .0..'....0|
```

- **Reference Binary & Rendering:** [`fgf_b19_anchor_math_brace.fgf`](../../assets/fgf-showcase/fgf_b19_anchor_math_brace.fgf) |
  [`fgf_b19_anchor_math_brace.png`](../../assets/fgf-showcase/fgf_b19_anchor_math_brace.png) (generated via
  [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py))

![C.5 512x512 RGBA](../../assets/fgf-showcase/fgf_b19_anchor_math_brace.png)
