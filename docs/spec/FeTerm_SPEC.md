# Ferrum Hexagonal & Extended Terminal Specification (`FeTerm`)

**Standard Identifier:** `FeTerm-SPEC-1.0`  
**Official Subsystem Name:** **Ferrum Extended & Hexagonal Honeycomb Terminal (`FeTerm`)**  
**Version:** `1.0`  
**Status:** Proposed Normative Specification  
**Target Environments:** `#![no_std]` FerrumOS Kernel & Forge Glass Compositor (`x86_64` Intel MacBook `A1181`..`A1708`), Ring-3 Capability Clients ([`PROCESS_IPC_SPEC.md`](PROCESS_IPC_SPEC.md)), and Serial/Remote Byte-Stream Bridges

---

## Table of Contents

1. [Scope, Design Philosophy, and Architectural Context](#1-scope-design-philosophy-and-architectural-context)
2. [Comprehensive `xterm` Feature Audit and Conformance Disposition](#2-comprehensive-xterm-feature-audit-and-conformance-disposition)
3. [Honeycomb Cell Geometry, Dual Viewport Orientations, and `(0, 0)` Origin](#3-honeycomb-cell-geometry-dual-viewport-orientations-and-0-0-origin)
4. [In-Band Escape Protocol: Honeycomb Discovery, Resize, and Signed Addressing](#4-in-band-escape-protocol-honeycomb-discovery-resize-and-signed-addressing)
5. [Centered Honeycomb Lines (`Hello` / `Hallo` / `Hola`), Tables (`ls -l`), Source Code, and Lossless Scroll](#5-centered-honeycomb-lines-hello--hallo--hola-tables-ls--l-source-code-and-lossless-scroll)
6. [Rich Color Architecture and Per-Hex-Cell Color Gradients](#6-rich-color-architecture-and-per-hex-cell-color-gradients)
7. [`#![no_std]` Rust Reference Structures and 120 Hz Hardware Invariants](#7-no_std-rust-reference-structures-and-120-hz-hardware-invariants)
8. [Normative Conformance Vectors and Acceptance Matrix](#8-normative-conformance-vectors-and-acceptance-matrix)
9. [Technical References](#9-technical-references)

---

## 1. Scope, Design Philosophy, and Architectural Context

This specification defines **Version 1.0** of **`FeTerm`**, the native terminal control protocol, **hexagonal honeycomb cell grid**, centered text projection engine, and per-cell gradient color pipeline of **FerrumOS**.

Traditional terminal standards (`ECMA-48`, `DEC VT100`–`VT520`, and `xterm`) enforce three rigid assumptions inherited from 1970s rectangular CRT hardware:
1. **Rectangular Cells inside Rectangular Grids:** Every character cell is a rectangle `(cw × ch)` inside a fixed `W × H` box originating at top-left `(1, 1)`.
2. **Left-Edge Bias & Destructive Hard Wrapping:** Line-oriented tools flush text against column `1`, and narrowing a viewport corrupts tabular output (`ls -l`, `ps`, hex dumps) via hard wraps.
3. **Flat Solid Cell Fills:** Every character cell holds at most one flat foreground RGB color and one flat background RGB color.

`FeTerm` maintains cleanroom backward compatibility with standard `ECMA-48`/`xterm` command-line tools while introducing four foundational capabilities designed for the **Forge Glass** user interface and the analytical **Ferrum Glyph Format** ([`FGF_SPEC.md`](FGF_SPEC.md)):

1. **True Honeycomb Grid of Hexagonal Character Cells (`cell_orient` & `orient`):** Not only is the outer viewport hexagonal—**every individual character cell is itself a hexagon** interlocking seamlessly in a gapless honeycomb lattice. The outer viewport **MAY** be oriented with its **vertices on the left and right** (`orient = 1`, Flat-Top Honeycomb), with its **vertices at the top and bottom** (`orient = 2`, Pointy-Top Honeycomb), or as a rectangular honeycomb fallback (`orient = 0`). Across all modes, coordinate **`(0, 0)` is invariant at the exact center hexagonal cell** of the viewport.
2. **In-Band Honeycomb Discovery & Live Resize Stream:** Clients query exact outer viewport orientation, inner cell orientation, doubled/axial cell radii, and pixel dimensions via `CSI = 18 t` and receive synchronous resize notifications via `CSI ? 7548 h` without relying on asynchronous POSIX `SIGWINCH` signals.
3. **Intrinsic Honeycomb Centering, Coherent Tables, and Lossless Frustum Clipping:** Because adjacent rows in a pointy-top hexagonal cell grid naturally stagger by **half a cell width**, alternating even and odd string lengths (such as `"Hello World!"` [12], `"Hallo Welt!"` [11], and `"Hola Mundo"` [10]) interlock around `x = 0` with **zero pixel bias**. Wide lines and `ls -l` tables migrating into narrower upper or lower hexagon tapers clip cleanly at hex-cell boundaries while remaining 100% intact inside `LogicalLine`—reappearing at full original width when scrolled back toward `y = 0`.
4. **Rich Perceptual Colors & Per-Hex-Cell Gradients (`SGR 38:7..10` / `48:7..10`):** Every hexagonal cell supports 16-color Forge palettes, 256-color indices, 24-bit sRGB, 32-bit translucent RGBA glass, OKLab perceptual interpolation, and **intra-cell spatial gradients** (vertical, horizontal, diagonal, **$60^\circ$/$120^\circ$ hex-facet aligned**, radial honeycomb glow, and continuous 2D honeycomb surface meshes) masked cleanly to each hexagonal cell polygon and vector glyph.

The key words **MUST**, **MUST NOT**, **REQUIRED**, **SHALL**, **SHALL NOT**, **SHOULD**, **SHOULD NOT**, and **MAY** in this document are to be interpreted as described in BCP 14 (`RFC 2119` / `RFC 8174`).

![FeTerm Honeycomb Protocol & 120 Hz Hex-Cell Rasterization](../../assets/hex-term-concept/feterm_05_protocol_handshake_pipeline.png)

---

## 2. Comprehensive `xterm` Feature Audit and Conformance Disposition

Because `xterm` (`ctlseqs`) accumulated over four decades of DEC hardware quirks, X11 window-manager hooks, and modern TUI extensions, `FeTerm` evaluates every `xterm` feature group by **functional meaning**, **architectural importance**, and its **normative disposition**:

* **`P0` — Core Mandatory:** Essential for all CLI tools, shells, logs, pagers, and honeycomb projection. Always active.
* **`P1` — Modern TUI Standard:** Required for interactive editors, dashboards, clickable tables, and tear-free 120 Hz rendering.
* **`P2` — Selective / Capability-Gated:** Supported behind explicit Ring-3 capability rules.
* **`P3` — Legacy / Excluded:** Intentionally omitted due to UTF-8 byte collisions, X11 security hazards, or incompatibility with hexagonal geometry.

### 2.1 Feature Matrix and Architectural Evaluation

| `xterm` Subsystem & Sequences | Functional Meaning | Importance & Analysis | `FeTerm` Tier & Disposition |
| :--- | :--- | :--- | :--- |
| **C0 Control Codes & UTF-8**<br/>`BEL`, `BS`, `HT`, `LF`, `VT`, `FF`, `CR`, `ESC` | Fundamental line progression, tab stops, backspace editing, escape introducer, and Unicode text encoding. | **Critical.** Forms 95%+ of everyday shell and pipe traffic (`cat`, `ls`, `grep`). | **`P0` Mandatory.** Strictly UTF-8 stream; tab stops align relative to the centered logical line anchor. |
| **8-Bit C1 Controls (`0x80..0x9F`)**<br/>8-bit `CSI` (`0x9B`), `OSC` (`0x9D`), `DCS` (`0x90`) | VT220 single-byte shortcuts for `ESC [`, `ESC ]`, `ESC P` over 8-bit serial links. | **Harmful in UTF-8.** Bytes `0x80..0x9F` are valid UTF-8 continuation bytes; interpreting them as C1 controls corrupts multibyte Unicode. | **`P3` Excluded.** `FeTerm` **MUST** use 7-bit `ESC`-prefixed controls exclusively. |
| **Standard Cursor Addressing**<br/>`CUP`/`HVP` (`H`,`f`), `CUU`..`CUB` (`A`..`D`), `CNL`/`CPL` (`E`,`F`), `CHA` (`G`), `VPA` (`d`), `DECSC`/`DECRC` (`ESC 7`/`8`), `DSR`/`CPR` (`6n`→`R`) | Absolute and relative cursor motion, save/restore state, and cursor position readback. | **Critical.** Required by prompts, progress bars, line editors, and full-screen TUIs. | **`P0` Mandatory** + extended by native signed-center honeycomb commands (`CSI = ... H` doubled & `CSI = ... f` axial, §4.3). |
| **Erase & Line/Char Editing**<br/>`ED` (`CSI J` incl. `3J` scrollback), `EL` (`CSI K`), `ECH` (`CSI X`), `ICH`/`DCH` (`@`,`P`), `IL`/`DL` (`L`,`M`), `SU`/`SD` (`S`,`T`) | Partial screen/line clearing, scrollback purge, in-place cell insertion/deletion, and scrolling. | **High–Critical.** Prevents full-screen redraws and enables fast incremental editor updates. | **`P0` (`ED`, `EL`, `ECH`, `SU`, `SD`)** and **`P1` (`ICH`, `DCH`, `IL`, `DL`)**. |
| **Scroll Margins**<br/>`DECSTBM` (`CSI top;bot r`), `DECOM` (`?6h`) vs. VT420 `DECLRMM` (`?69h`, `DECSLRM`) | Restricts vertical scrolling to a horizontal band (`DECSTBM`) or rectangular sub-columns (`DECLRMM`). | `DECSTBM` is vital for pinned headers/footers. Rectangular `DECLRMM` margins conflict with tapered honeycomb walls and collide with `CSI s` (`SCOSC`). | **`P1` (`DECSTBM`, `DECOM`)**; **`P3` Excluded (`DECLRMM`)**—superseded by native honeycomb row bounds `[-X2_lim(y), +X2_lim(y)]`. |
| **Typography & Basic Color (`SGR`)**<br/>`0` Reset, `1` Bold, `2` Dim, `3` Italic, `4[:0..5]` Underline styles, `7` Inverse, `8` Hidden, `9` Strike, `53` Overline | Visual emphasis, diagnostic severity, code syntax highlighting, and semantic UI cues. | **Critical.** Maps directly onto [`FGF_SPEC.md`](FGF_SPEC.md) single-file analytical weight (`Light`/`Regular`/`Bold`) and `Italic` shear synthesis. | **`P0` Mandatory** (`0,1,2,3,4,7,9,22..29`) + **`P1`** styled underlines (`4:3` curly for diagnostics). |
| **Extended Color (`SGR 38/48/58`)**<br/>16-color, 256-color (`:5:idx`), 24-bit TrueColor (`:2::r:g:b`) | Palette-indexed and direct RGB color selection for foreground, background, and underline ink. | **Critical.** Foundation of modern TUI aesthetics; extended in `FeTerm` to smooth intra-hexagon fills and heatmaps. | **`P0` Mandatory** + **Superset in §6** (32-bit RGBA glass, OKLab space, and **per-hex-cell gradients** `38/48:7..10`). |
| **Alternate Screen & Cursor Shape**<br/>`?1049h/l` (Alt Screen + Save Cursor), `?25h/l` (Show/Hide), `DECSCUSR` (`CSI Ps SP q`) | Separates interactive hex-grid apps from the centered scrollback stream; selects Hex-Fill / Beam / Bottom-Facet cursor. | **High.** Guarantees that exiting an interactive TUI restores the centered scrollback history intact, matching FerrumOS's contrast-inverting Ember cursor. | **`P1` Standard.** Alt screen switches cleanly between **Centered Stream Mode** and **Honeycomb Canvas Mode**. |
| **Mouse, Paste & Focus Protocols**<br/>`?2004h` Bracketed Paste, `?1004h` Focus, `?1000..1003h` Mouse + `?1006h` SGR Mouse (vs. X10 `?9h` / UTF-8 `?1005h`) | Protects against paste newline injection (`?2004h`); hit-tests pointer clicks against exact hexagonal cells. | **High.** Legacy X10 mouse breaks past column 223 and cannot express signed center coordinates. | **`P1` (`?2004h`, `?1004h`, `?1000..1003h`, `?1006h`)** + **`?7506h` Signed Honeycomb Mouse**; **`P3` Excluded** (X10/UTF-8/urxvt mouse). |
| **Keyboard Disambiguation**<br/>`DECCKM` (`?1h`), `modifyOtherKeys`, Kitty Keyboard (`CSI > flags u`) | Eliminates ambiguity between `Esc` key and escape prefixes, and encodes `Cmd`/`Ctrl`/`Shift` combinations cleanly. | **High.** Essential for Vim-like modal bindings (`Esc` + `:` in FerrumOS) and rich TUI shortcuts. | **`P1` Standard** (`DECCKM` + clean CSI-u progressive disambiguation subset). |
| **Synchronized Output & In-Band Resize**<br/>`?2026h/l` Sync Update, `?2048h/l` In-Band Resize, `DECRQM` (`CSI ? Ps $ p`), `DA1` (`CSI c`) | Batches multi-sequence redraws into a single tear-free frame and delivers resize events synchronously in `stdin`. | **Critical for Bare-Metal.** Aligns 1:1 with FerrumOS's 120 Hz `RDTSC`-paced RAM backbuffer burst and replaces POSIX `SIGWINCH`. | **`P0`/`P1` Mandatory** + extended by **`?7548h` Honeycomb Resize Notifications** (§4.2). |
| **Window Operations (`XTWINOPS`)**<br/>`CSI 14/16/18 t` size queries vs. `CSI 1..10/20/21 t` window move/iconify/title-read | Queries pixel/cell dimensions vs. allowing remote streams to move windows or read titles back into `stdin`. | Read-only metrics (`14t`, `16t`, `18t`) are **high value**; window manipulation and title-stack readback are **severe injection vulnerabilities**. | **`P1` Read-Only Metrics (`14t`, `16t`, `18t` + Hex `CSI = 18 t`)**; **`P3` Excluded** (move/raise/title-readback). |
| **Operating System Commands (`OSC`)**<br/>`OSC 0/2` Title, `OSC 7` CWD, `OSC 8` Links, `OSC 52` Clipboard, FerrumOS `OSC 7501` State | Structured out-of-grid metadata between process and desktop HUD (Windrose LED state `idle`/`working`/`fault`). | **High.** `OSC 7501` is already active in [`crates/kernel/src/tty/vt.rs`](../../crates/kernel/src/tty/vt.rs). | **`P0` (`OSC 7501`)**, **`P1` (`OSC 0/2`, `OSC 7`, `OSC 8`)**, **`P2` (`OSC 52` write-only, capability-gated)**. |
| **Legacy DEC/X11 Emulations**<br/>VT52 (`?2l`), Tektronix 4014, ReGIS, ISO-2022 `G0..G3`, `DECDHL` double-height, VT420 `DECCRA`, Print (`MC`) | 1970s plotter vectors, 7-bit national charset bank switching, line-printer pass-through. | **Obsolete.** Bloats parser state machines by 3–5× while UTF-8 and analytical `FGF` vector scaling solve typography cleanly. | **`P3` Excluded.** |

---

## 3. Honeycomb Cell Geometry, Dual Viewport Orientations, and `(0, 0)` Origin

### 3.1 Individual Hexagonal Character Cell Geometry (`cell_orient`)

In `FeTerm`, every character cell is a **six-sided polygon** rather than a rectangle. To preserve a **perfectly flat, non-zig-zagging horizontal text baseline** across every row $y$, text sessions use **Pointy-Top Hexagonal Cells (`cell_orient = 2`)** as the canonical cell geometry:

```text
          Pointy-Top Hexagonal Cell (cell_orient = 2)
                     (0, -ch/2)  Top Apex
                        ╱  ╲
       (-cw/2, -cs/2) ╱      ╲ (+cw/2, -cs/2)
                     │   A    │                 Vertical side walls (height = cs)
                     │ (cx,cy)│                 Horizontal cell pitch = cw
       (-cw/2, +cs/2) ╲      ╱ (+cw/2, +cs/2)
                        ╲  ╱
                     (0, +ch/2)  Bottom Apex
```

Let $c_w$ be the cell width (distance between left and right vertical walls), $c_h$ be the full apex-to-apex cell height, and $c_s \equiv c_{h,\text{side}}$ be the vertical side-wall height (for a geometrically regular hexagon, $c_s = c_h / 2$ and $c_w = \frac{\sqrt{3}}{2} c_h$; for typographically taller monospace cells such as $c_w = 16\text{ px}, c_h = 24\text{ px}, c_s = 12\text{ px}$, the exact same tiling equations hold with zero gaps or overlaps!):

* **Horizontal Cell Pitch (within the same row $y$):** Adjacent cells touch along their vertical walls at step $\Delta px = c_w$.
* **Half-Cell Row Stagger:** Adjacent rows $y$ and $y \pm 1$ nest their top/bottom apexes into each other's valleys, shifting horizontally by **$\pm \frac{1}{2} c_w$**.
* **Vertical Row Pitch ($p_y$) & Apex Ascender/Descender Interlocking ($F > p_y$):** The vertical center-to-center distance between row $y$ and row $y + 1$ is strictly:
  $$p_y = \frac{c_h + c_s}{2}$$
  *(Proof of gapless tessellation & typographic fill gain: The bottom apex of cell $(cx, cy)$ at $(cx,\; cy + c_h/2)$ coincides identically with the upper-left/upper-right wall junction between two adjacent cells in row $y + 1$. Because glyph ascenders [`b`, `d`, `f`, `h`, `k`, `l`, `{`] and descenders [`p`, `q`, `g`, `y`, `,`, `}`] lie near the horizontal center of their character cell, they project straight into the top and bottom triangular apexes of the hexagon—sliding cleanly **between** the $\pm \frac{1}{2} c_w$-staggered glyphs of neighboring rows rather than colliding head-on as in rectangular terminals! Consequently, `FeTerm` **SHOULD** size its `FGF` vector font up to $F \approx 0.78\,c_h > p_y$ [`> 100%` of vertical row pitch], yielding ~35–45% larger, more legible glyphs at identical line density.)*
* *(Optional `cell_orient = 1` Flat-Top Hexagonal Cell Mode is reserved for $90^\circ$-rotated board/diagram canvases where vertical columns share flat horizontal edges and adjacent columns stagger vertically by $\frac{1}{2} c_h$.)*

### 3.2 Dual Outer Viewport Orientations (`orient`)

A honeycomb lattice of Pointy-Top hexagonal cells naturally supports **both** outer hexagonal viewport orientations while keeping horizontal text lines completely flat:

| `orient` Code | Symbolic Name | Outer Hexagon Vertices | Mathematical Lattice Norm & Shape | Primary Use Case |
| :---: | :--- | :--- | :--- | :--- |
| **`0`** | `RECT` | 4 rectangular corners | Bounded honeycomb strip (`W(y)` alternates `W_max` / `W_max - 1`) | Fullscreen or legacy serial fallback |
| **`1`** | `VERTICES_LEFT_RIGHT` | **Vertices Left & Right** at `(±X2_max, 0)` | **Flat-Top Outer Hexagon** (Cube norm $\max(\|q\|,\|r\|,\|s\|) \le R$): Flat horizontal top & bottom edges ($y = \mp R_y$); widest row at $y = 0$ | Landscape MacBook panels (`16:10`), natural radius-$R$ honeycomb (`1 + 3R(R+1)` cells), centered tables |
| **`2`** | `VERTICES_TOP_BOTTOM` | **Vertices Top & Bottom** at `(0, ±Ry)` | **Pointy-Top Outer Hexagon** (Dual Cube norm $\max(\|q-r\|,\|r-s\|,\|s-q\|) \le M$): Single-cell apexes at $(0, \mp R_y)$ and vertical left/right walls across $\|y\| \le R_{y,\text{flat}}$ | Tall multi-row constant-width code/data blocks framed by pointed top/bottom caps |

![Honeycomb Grid of Hexagonal Cells & Dual Viewport Orientations](../../assets/hex-term-concept/feterm_01_orientations_and_coords.png)

### 3.3 Signed `(0, 0)` Center Coordinates: Doubled-X `(x2, y)` and Axial `(q, r)`

1. **Origin Invariant:** Coordinate **`(0, 0)` MUST always denote the exact center hexagonal cell** of the viewport (`y = 0` middle row, `x2 = 0` vertical center axis).
2. **Doubled-Centered Screen Coordinates `(x2, y)` (Primary Screen-Symmetric System):**
   Because odd rows shift by $\frac{1}{2} c_w$ relative to even rows, `x2` measures horizontal displacement from the center axis in **half-cell widths ($\frac{1}{2} c_w$)**, obeying the **Honeycomb Parity Invariant**:
   $$(x_2 + y) \equiv 0 \pmod 2 \qquad \Longleftrightarrow \qquad (x_2 \ \& \ 1) == (|y| \ \& \ 1)$$
   - On **even rows** ($y = 0, \pm 2, \pm 4, \dots$): valid cell centers sit at **even** `x2` $\in \{\dots, -4, -2, \mathbf{0}, +2, +4, \dots\}$.
   - On **odd rows** ($y = \pm 1, \pm 3, \pm 5, \dots$): valid cell centers nest in the valleys at **odd** `x2` $\in \{\dots, -5, -3, -1, +1, +3, +5, \dots\}$.
   - **Exact Framebuffer Pixel Center $(cx, cy)$ of Cell `(x2, y)`** relative to viewport pixel center $(P_{cx}, P_{cy})$:
     $$cx(x_2) = P_{cx} + \frac{x_2 \cdot c_w}{2}, \qquad cy(y) = P_{cy} + y \cdot \frac{c_h + c_s}{2}$$
3. **Bijective Conversion to Canonical Axial / Cube Coordinates `(q, r, s)` ($q + r + s = 0$):**
   $$r = y, \qquad q = \frac{x_2 - y}{2}, \qquad s = -q - r = \frac{-x_2 - y}{2}, \qquad x_2 = 2q + r$$
   At the center cell: $(x_2, y) = (0, 0) \Longleftrightarrow (q, r, s) = (0, 0, 0)$.

### 3.4 Unified Zero-Float Honeycomb Row-Span Law $X_{2,\text{lim}}(y)$

Every viewport configuration is completely defined by `(orient, cell_orient, Ry, Ry_flat, X2_max, X2_min)` with $\Delta_y = R_y - R_{y,\text{flat}}$:

$$\text{raw}(y) = \begin{cases} X_{2,\max} & \text{if } |y| \le R_{y,\text{flat}} \text{ or } \Delta_y = 0 \\[6pt] X_{2,\max} - \left\lfloor \dfrac{(|y| - R_{y,\text{flat}}) \cdot (X_{2,\max} - X_{2,\min}) + \lfloor \Delta_y / 2 \rfloor}{\Delta_y} \right\rfloor & \text{if } R_{y,\text{flat}} < |y| \le R_y \end{cases}$$

Applying the honeycomb parity snap yields the outermost valid cell coordinate $X_{2,\text{lim}}(y)$ and exact hexagonal cell count $W(y)$ on row $y$:
$$X_{2,\text{lim}}(y) = \text{raw}(y) - \big((\text{raw}(y) \oplus |y|) \ \& \ 1\big)$$
$$\text{Valid cells on row } y:\quad x_2 \in \big\{-X_{2,\text{lim}}(y),\; -X_{2,\text{lim}}(y) + 2,\; \dots,\; +X_{2,\text{lim}}(y)\big\}, \qquad W(y) = X_{2,\text{lim}}(y) + 1$$

* **Verification on Regular `ORIENT = 1` Radius-$R$ Honeycomb** (`Ry = R`, `Ry_flat = 0`, `X2_max = 2R`, `X2_min = R`):
  $\text{raw}(y) = 2R - |y|$ already has the same parity as $|y|$, yielding $X_{2,\text{lim}}(y) = 2R - |y|$ and $W(y) = 2R + 1 - |y|$ (e.g., for $R = 6$: $W(0) = 13$ cells, $W(\pm 1) = 12$ cells, ..., $W(\pm 6) = 7$ cells; total $= 127$ hexagonal cells).
* **Verification on Dual-Cube `ORIENT = 2` Pointy-Top Honeycomb** (`M = 12` $\implies$ `Ry = 8`, `Ry_flat = 4`, `X2_max = 12`, `X2_min = 0`):
  For $|y| \le 4$: $W(y)$ alternates `13` (even $y$) and `12` (odd $y$), forming vertical side walls; for $|y| = 5, 6, 7, 8$: $X_{2,\text{lim}} = 9, 6, 3, 0 \implies W(y) = 10, 7, 4, \mathbf{1}$ (terminating in a single apex hex cell at `(0, -8)` and `(0, +8)`!).

---

## 4. In-Band Escape Protocol: Honeycomb Discovery, Resize, and Signed Addressing

### 4.1 ECMA-48 State-Machine-Safe Signed Integer Encoding (`sign:mag`)

> [!IMPORTANT]
> **Why raw ASCII minus (`-`, `0x2D`) MUST NOT appear inside `CSI` parameters:**  
> In `ECMA-48` §5.4 and the Paul Williams VT500 state machine, `CSI` parameter bytes are strictly restricted to `0x30..=0x3F` (`0..9 : ; < = > ?`). Byte `0x2D` (`-`) is an Intermediate byte (`0x20..=0x2F`); emitting `ESC [ -11 ; -1 H` causes compliant parsers to transition into `CSI_IGNORE` and discard the sequence.

`FeTerm` uses the `=` (`0x3D`) private marker for honeycomb `CSI` commands and encodes signed integers via `ISO/IEC 8613-6` colon subparameters **`sign:mag`**:
* **Non-negative ($v \ge 0$):** Plain `mag` (e.g., `0`, `10`) or `0:mag` (`0:10`). Omitted parameters default to `0`.
* **Negative ($v < 0$):** `1:mag` where `mag = |v|` (e.g., `1:11` encodes `-11`).

### 4.2 Honeycomb Geometry Discovery & Live Resize Sequences

#### 1. Query Full Honeycomb Geometry (`HEXGEOM_QUERY`)
* **Client Request:**
  ```text
  CSI = 18 t          (Bytes: 1B 5B 3D 31 38 74)
  ```
* **`FeTerm` Response on `stdin` (`HEXGEOM_REPORT`):**
  ```text
  CSI = 8 ; orient ; cell_orient ; ry ; ry_flat ; x2_max ; x2_min ; cell_w_px ; cell_h_px ; hex_w_px ; hex_h_px t
  ```
  All eleven fields are unsigned decimal integers (`u16`):
  1. `8`: Report identifier matching query `18`.
  2. `orient`: Outer viewport orientation — `0` = `RECT`, `1` = **`VERTICES_LEFT_RIGHT`** (Flat-Top outer hexagon), `2` = **`VERTICES_TOP_BOTTOM`** (Pointy-Top outer hexagon).
  3. `cell_orient`: Individual cell orientation — `2` = **Pointy-Top Hexagonal Cell** (standard flat horizontal text rows; vertical wall height $c_s = \lfloor c_h / 2 \rfloor$), `1` = Flat-Top Hexagonal Cell ($90^\circ$ dual canvas).
  4. `ry`: Vertical half-radius $R_y$ (`y` spans `[-ry, +ry]`, total rows $H = 2 R_y + 1$).
  5. `ry_flat`: Half-height $R_{y,\text{flat}}$ of the vertical side-wall band (`0` when `orient == 1`).
  6. `x2_max`: Maximum doubled-X half-radius $X_{2,\max}$ at `y = 0` ($W(0) = X_{2,\max} + 1$ hexagonal cells).
  7. `x2_min`: Minimum raw doubled-X half-radius $X_{2,\min}$ at `y = ±ry`.
  8. `cell_w_px`, `cell_h_px`: Individual hexagonal cell width $c_w$ and apex-to-apex height $c_h$ in pixels (row pitch $p_y = \lfloor (3 c_h) / 4 \rfloor$).
  9. `hex_w_px`, `hex_h_px`: Outer pixel bounding box of the hexagonal viewport.

#### 2. Query Single Row Honeycomb Span (`HEXROW_QUERY`)
* **Client Request:** `CSI = 19 ; sy:ay t` (e.g., `CSI = 19 ; 1:1 t` for row $y = -1$).
* **`FeTerm` Response:** `CSI = 9 ; sy:ay ; x2_lim ; width_cells ; width_px t`
  * Example on an $R = 6$ honeycomb (`X2_max = 12, X2_min = 6, cw = 16`) for $y = -1$: replies `CSI = 9 ; 1:1 ; 11 ; 12 ; 192 t` (`x2 ∈ {-11, -9, ..., +11}`, `12` hexagonal cells!).

#### 3. Live In-Band Honeycomb Resize Notifications (`DEC Private Mode 7548`)
* **Probe (`DECRQM`):** `CSI ? 7548 $ p` · **Enable:** `CSI ? 7548 h` · **Disable:** `CSI ? 7548 l`
* Emits an immediate `CSI = 8 ; orient ; cell_orient ; ... t` packet upon activation and whenever `Cmd+A` fullscreen (`-2 pt` atlas) or viewport orientation changes.

### 4.3 Signed Honeycomb Cursor & Pointer Addressing

`FeTerm` repurposes the classical `H` / `f` pair to give clients **both** screen-symmetric doubled coordinates and canonical axial hex coordinates directly around `(0, 0)`:

| Mnemonic | Sequence | Coordinate System & Behavior |
| :--- | :--- | :--- |
| **`HEXPOS`** | `CSI = sx:x2 ; sy:y H` | **Doubled-Centered `(x2, y)`** relative to `(0, 0)`. If `(x2 + y) mod 2 != 0`, snaps `x2` by `±1` toward `0` onto the valid honeycomb cell. `CSI = H` jumps to `(0, 0)`. |
| **`HEXAXIAL`** | `CSI = sq:q ; sr:r f` | **Axial Hex `(q, r)`** relative to `(0, 0)`: maps directly to $y = r$ and $x_2 = 2q + r$ (always valid parity!). `CSI = f` jumps to `(0, 0)`. |
| **`HEXCHA`** | `CSI = sx:x2 G` | Moves horizontally on current row `y` to doubled coordinate `x2` (parity-snapped toward `0`). |
| **`HEXVPA`** | `CSI = sy:y d` | Moves vertically to signed row `y`, snapping `x2` by at most `1` half-cell to match `y`'s honeycomb parity. |
| **`HEXCPR`** | `CSI = 6 n` | Replies `CSI = sx:x2 ; sy:y ; sq:q ; sr:r R` (reporting both Doubled and Axial coordinates of the active hex cell!). |
| **`HEXPAN`** | `CSI = sx:dx2 @` | Shifts horizontal stream projection by `dx2` half-cells (`0` re-centers on `x2 = 0`). |
| **`HEXGRID`** | `CSI ? 7514 h` / `l` | Toggles visible honeycomb cell lattice & indent guide overlay (`h` = visible cell wireframe, `l` = **default borderless clean glass** where `SGR 49` cells render only FG glyphs). |
| **`HEXMOUSE`** | `CSI ? 7506 h` / `l` | Performs exact 6-half-plane hexagonal hit-testing on pointer pixels and reports `CSI < btn ; sx:x2 ; sy:y M` / `m`. |

---

## 5. Centered Honeycomb Lines (`Hello` / `Hallo` / `Hola`), Tables (`ls -l`), Source Code, and Lossless Scroll

### 5.1 Honeycomb Line-Centering Law and the `"Hello World!"` / `"Hallo Welt!"` / `"Hola Mundo"` Triad

When a line of $L \ge 1$ characters is emitted on row $y$, its $L$ consecutive hexagonal cells occupy $x_2(k) = x_{2,\text{start}} + 2k$ for $k \in [0, L - 1]$.
For exact geometric symmetry around `x2 = 0`, the ideal continuous starting coordinate is $\text{ideal} = -(L - 1)$ (so the last cell lands at $+(L - 1)$). Enforcing the honeycomb lattice parity $(x_{2,\text{start}} \equiv y \pmod 2)$ gives the universal centering formula:

$$\text{ideal} = -(L - 1), \qquad x_{2,\text{start}}(L, y) = \text{ideal} - \big((\text{ideal} \oplus |y|) \ \& \ 1\big)$$

Consider three consecutive centered lines emitted at the middle of an $R = 6$ Flat-Top Honeycomb (`W(-1) = 12`, `W(0) = 13`, `W(+1) = 12`):

1. **Row `y = -1`: `"Hello World!"` ($L = 12$, even length on an odd row):**
   - $\text{ideal} = -(12 - 1) = -11$. Since $|-11| \equiv |-1| \equiv 1 \pmod 2$, the parity snap is **`0`**!
   - Cells occupy **`x2 ∈ {-11, -9, -7, -5, -3, -1, +1, +3, +5, +7, +9, +11}`** (`"Hello "` on the left 6 hexagons, `"World!"` on the right 6 hexagons — **0.0 px centering error**, filling all 12 cells of row `y = -1`).
2. **Row `y = 0`: `"Hallo Welt!"` ($L = 11$, odd length on the center row):**
   - $\text{ideal} = -(11 - 1) = -10$. Since $|-10| \equiv 0 \pmod 2$, the parity snap is **`0`**!
   - Cells occupy **`x2 ∈ {-10, -8, -6, -4, -2, 0, +2, +4, +6, +8, +10}`** (`"Hallo"` in `-10..-2`, **the space `' '` directly on the Origin `(0, 0)` hexagon**, `"Welt!"` in `+2..+10`, framed by 1 empty margin hexagon at `-12` and `+12` — **0.0 px centering error**).
3. **Row `y = +1`: `"Hola Mundo"` ($L = 10$, even length on an odd row):**
   - $\text{ideal} = -(10 - 1) = -9$. Since $|-9| \equiv |+1| \equiv 1 \pmod 2$, the parity snap is **`0`**!
   - Cells occupy **`x2 ∈ {-9, -7, -5, -3, -1, +1, +3, +5, +7, +9}`** (`"Hola "` on the left 5 hexagons, `"Mundo"` on the right 5 hexagons, framed by 1 empty margin hexagon at `-11` and `+11` — **0.0 px centering error**).

![FeTerm Honeycomb Centering Close-Up — Hello World!, Hallo Welt!, Hola Mundo](../../assets/hex-term-concept/feterm_02_centered_hello_honeycomb.png)

*(If a line's length parity matches `y` instead of `y + 1`—for example, a 12-char string on `y = 0`—the parity snap shifts it by exactly `1` half-cell [$\frac{1}{2} c_w$] so every hexagon remains locked into the continuous honeycomb mesh.)*

### 5.2 Coherent Table Alignment (`ls -l`), Hex-Cell Clipping, and Lossless Scroll Restoration

1. **Lossless `LogicalLine` Storage:** Every line is stored unclipped up to `MAX_LOGICAL_COLS = 1024` character cells in the scrollback ring buffer. `FeTerm` **MUST NOT** insert destructive hard line-wraps at $W(y)$.
2. **Coherent Table Block Mode (`CSI ? 7512 h` ... `CSI ? 7512 l`):**
   - Multi-row tables such as `ls -l` share a single coherent block width $L_{\text{block}} = \max_{i \in \text{block}} L_i$.
   - Every row $i$ in the table computes its anchor from $L_{\text{block}}$ rather than its individual trailing length:
     $$x_{2,\text{start}}(i, y) = -(L_{\text{block}} - 1) - \big(( (L_{\text{block}} - 1) \oplus |y| ) \ \& \ 1\big) + \Delta x_{2,\text{pan}}$$
   - All table columns (`permissions`, `size`, `date`, `filename`) stay aligned along clean vertical honeycomb channels centered around `x2 = 0`.
3. **Render-Time Hex-Cell Frustum Clipping & Scroll Restoration:**
   - When row $y$ has limit $X_{2,\text{lim}}(y)$, only character cells $k$ satisfying $|x_2(k)| \le X_{2,\text{lim}}(y)$ are drawn.
   - As wide `ls -l` rows scroll upward into the narrower top taper of the hexagon (e.g., from $W(0) = 31$ cells up to $W(-9) = 16$ cells), outer left and right hexagonal cells are cleanly omitted at the bevel boundary (with an amber edge-tint cue on $|x_2| \ge X_{2,\text{lim}}(y) - 1$).
   - When the user scrolls back toward `y = 0` (or pans horizontally via `CSI = sx:dx2 @`), `LogicalLine` re-projects against the wider $X_{2,\text{lim}}(y')$ and **restores 100% of the original table width and per-cell styles without reflow corruption**.

![FeTerm Tabular Output (ls -l) in Hexagonal Cells — Edge Clipping & Lossless Scroll](../../assets/hex-term-concept/feterm_03_table_clipping_scroll.png)

### 5.3 Syntax-Highlighted Source Code Blocks & 1-Space Honeycomb Indentation (Rust `fak` Example)

In rectangular terminals, source code typically requires `4` spaces per indentation level to visually separate nested blocks. In `FeTerm`'s honeycomb lattice, adjacent rows already interlock along $60^\circ$ diagonals by $\frac{1}{2} c_w$—meaning **a single space (`1` hexagonal cell) per indentation level** produces a crisp, unmistakable diagonal step parallel to the viewport's own $60^\circ$ hexagonal bevels while reclaiming horizontal column capacity!

By wrapping source listings in **Coherent Block Mode (`CSI ? 7512 h` ... `CSI ? 7512 l`)**, `FeTerm` centers the **entire bounding code block** ($L_{\text{block}} = \max_i L_i$) around `x2 = 0` so closing braces (`}` with $L = 1$) never jump to `x2 = 0`:

```rust
pub fn fak(n: u64) -> u64 {
 match n {
  0 | 1 => 1,
  _ => n * fak(n - 1),
 }
}
```

For this 6-line, 1-space-indented Rust factorial function ($L_{\text{block}} = 27$ hexagonal cells across rows `y = -2 .. +3`):
* **Even rows (`y = -2, 0, +2`):** `x2_start = -26` (`pub` starts at `x2 = -26`; `"  0 | 1 => 1,"` uses `2` leading indent hexagons `-26, -24` and ends at `x2 = -2` immediately left of the **Origin `(0, 0)`** cell; `" }"` places `}` at `x2 = -24`).
* **Odd rows (`y = -1, +1, +3`):** `x2_start = -27` (`" match n {"` uses `1` leading indent hexagon `-27` and starts `match` at `x2 = -25`; `"  _ => n * fak(n - 1),"` uses `2` indent hexagons `-27, -25` and starts `_` at `x2 = -23`; the outer closing `}` sits at `x2 = -27`).
* **Two Complementary Presentation Modes (`DECSET ? 7514 h` vs. `DECRST ? 7514 l`):**
  * **Variant a) — Honeycomb Grid & Per-Cell BG Fills (`CSI ? 7514 h` + `SGR 38` & `SGR 48:7:1`):** Draws the subtle hexagonal cell wireframe, 1-space indent guide dots, and per-token vertical background gradients inside each hexagon—ideal for structural inspection, interactive hex debugging, or highlighted badges.
  * **Variant b) — Borderless Clean Glass (`CSI ? 7514 l`, Default + `SGR 38` FG Only):** Omits all internal grid lines and leaves cell backgrounds transparent (`SGR 49`), rendering **only the anti-aliased `FGF` foreground glyphs** at the exact same honeycomb pixel centers $(cx(x_2), cy(y))$. Toggling `?7514h/l` never shifts a single glyph pixel while providing a distraction-free, floating Smoked-Glass code aesthetic.

  * **Apex-Filling Font Scale ($F > p_y$):** Because the descender of `p` (`pub`) and the ascenders of `b`, `t`, `h`, `f`, `k`, and `{`/`}` project into the top and bottom hex apexes directly aligned with the inter-character wall gaps of `y ± 1`, the `FGF` font size exceeds the vertical row pitch ($21\text{ px}$ em size at $20\text{ px}$ row pitch) with zero vertical collisions in both **Variant a)** and **Variant b)**.

![FeTerm Rust Syntax Highlighting — Variant A (Honeycomb Grid) vs. Variant B (Clean FG-Only)](../../assets/hex-term-concept/feterm_06_rust_syntax_highlighting.png)

#### Zero-Indentation Trimmed & Intrinsically Centered Code (`?7512l` + `?7514l` Default Stream Mode)

Alternatively, when source files omit leading indentation spaces altogether (every line trimmed to its bare lexical tokens) and stream directly in `FeTerm`'s default **Intrinsic Per-Line Centering Mode (`?7512l`)** combined with **Borderless Clean Glass (`?7514l`)**, each line $i$ centers independently by its own trimmed length $L_i$ (`27`, `9`, `11`, `20`, `1`, `1`):

```rust
pub fn fak(n: u64) -> u64 {
match n {
0 | 1 => 1,
_ => n * fak(n - 1),
}
}
```

* **Zero Whitespace Storage & Zero Mode Switches:** Requires `0` leading indentation bytes in storage and works out-of-the-box via plain `cat` without enabling `?7512h`.
* **Symmetric Medallion Silhouette:** Function signatures and body arms naturally form a balanced diamond/chalice silhouette echoing the outer hexagon's geometry, while consecutive closing braces `}` (`y = +2` at `x2 = 0`, `y = +3` at `x2 = -1`) cascade cleanly along the center axis with their top/bottom brace tips interlocking past each other without collision ($28.5\text{ px}$ font scale at $27.6\text{ px}$ row pitch).

![FeTerm Zero-Indentation Centered Rust Code — Borderless FG-Only Glass](../../assets/hex-term-concept/feterm_07_rust_trimmed_centered_code.png)

#### Variant d) Lexer-Minimal Token Density — Eliminating Optional Inner Whitespace

In 1970s monochrome terminals, spaces around operators (`->`, `=>`, `|`, `*`, `-`, `:`) were visually necessary to separate adjacent tokens. Because `FeTerm` separates every character onto its own generously pitched hexagonal cell center and distinguishes every lexical category via high-contrast `SGR 38` foreground colors, **all syntactically optional inner spaces can also be omitted**—retaining only the `3` spaces required by Rust's lexer (`pub fn fak` and `match n`):

```rust
pub fn fak(n:u64)->u64{
match n{
0|1=>1,
_=>n*fak(n-1),
}
}
```

* **60-Byte Source Footprint (-35% vs. Standard Rust) & +52% Larger Font Scale:** Shrinking the widest line from `28` columns down to `23` columns (`L = 23, 8, 7, 14, 1, 1`) lets the hexagonal viewport scale its apex-interlocking `FGF` glyphs up to `32 px` (`> 30.6 px` row pitch) in the exact same screen area.
* **Exact Alternating Parity Alignment:** Five consecutive rows (`L = 23` on `y = -2`, `8` on `y = -1`, `7` on `y = 0`, `14` on `y = +1`, and `1` on `y = +2`) naturally alternate odd/even parity in lockstep with `y`, achieving **0.0 px exact geometric centering** with `'='` of `0|1=>1,` landing directly on Origin **`(0, 0)`**.

![FeTerm Variant d) Minimal-Whitespace Centered Rust — Pure FG Token Separation](../../assets/hex-term-concept/feterm_08_rust_minimal_whitespace.png)

### 5.4 Semantic Focus Hierarchy: Operator Ligatures, `-2 pt` Brackets, and Visual Signal Amplification

Classical syntax highlighting colors every token at identical font size, stroke weight, and high brightness—forcing structural boilerplate (`pub fn`, `(`, `)`, `{`, `}`, `:`, `,`) to compete visually with actual program logic (`fak`, `n`, `0 | 1 => 1`, `n * fak(n - 1)`).

Because `FeTerm` is backed by the analytical **Ferrum Glyph Format** ([`FGF_SPEC.md`](FGF_SPEC.md) — providing continuous single-file weight synthesis `Light 300`..`Bold 700`, `Italic` shear, arbitrary point scaling, and `FEAT_KERN_LIGA` ligatures) plus 32-bit RGBA OKLab compositing, code and structured data **SHOULD** apply the **Semantic Focus Profile (`DECSET ? 7516 h`)**:

1. **Multi-Cell Analytical Arrow & Relational Ligatures (`FGF` `FEAT_KERN_LIGA`):**
   - Adjacent operator pairs (`->`, `=>`, `<=`, `>=`, `!=`, `==`, `..=`) fuse at render time into seamless 2-cell vector glyphs (`───▸`, `═══▸`, `≤`, `≥`, `≠`) without altering underlying UTF-8 byte offsets or cursor column indices.
2. **Sub-Scaled `-2 pt` Structural Brackets (`( ) [ ] { }`):**
   - Delimiter brackets are rendered **`2 pt` smaller** than the active base font and vertically centered on the lowercase x-height axis, preventing tall parens/braces from dominating ascender/descender space.
3. **`FGF` Multi-Weight Contrast (`Bold 700` Signal vs. `Light 300/400` Ceremony):**
   - Symbol definitions, active variables, and literal return values (`fak`, `n`, `0`, `1`) render in **`Bold 700`**; control-flow keywords (`match`) render in `Medium 500/600`; boilerplate keywords (`pub`, `fn`) and punctuation render in **`Light 300/400`**.
4. **Inverted OKLab Perceptual Luminance Budgeting (*Quiet Syntax, Loud Data*):**
   - Assigns highest perceptual lightness ($L^* \approx 0.90..0.95$) to domain identifiers and literals, medium lightness ($L^* \approx 0.75$) to types and flow arrows, and whisper-level contrast ($L^* \approx 0.40..0.50$, alpha `30%–52%`) to `pub fn`, `:`, trailing `,`, and standalone closing braces (**Ghost Braces** `}`).
5. **Sub-Scaled Italic Type Annotations (`-1.5 pt` `Italic`):**
   - Rendering type annotations (`:u64`) slightly smaller and italic separates the static type layer from runtime value identifiers (`n`) on first glance.
6. **Mid-Axis Mathematical Operators & Soft Definition Spotlight:**
   - Binary `*` between expressions renders as a mid-axis multiplication dot (`·` / centered `∗`) aligned with `->`, `=>`, and `-`, while primary symbol definitions (`fak`) **MAY** carry a subtle low-alpha (`α ≈ 20%`) radial cell glow (`SGR 48:7:5`) on borderless glass.

![FeTerm Ligatures (->, =>), -2 pt Brackets & Semantic Focus Hierarchy](../../assets/hex-term-concept/feterm_09_rust_semantic_focus.png)

### 5.5 Pure Borderless 85-Row Hexagonal Source Renders (Seven Focus Profiles on `HdaPciDevice`)

To evaluate each of the seven readability techniques on real-world FerrumOS code with zero UI chrome, the seven full-bleed reference renders below display FerrumOS's 54-line `HdaPciDevice` implementation (`crates/hal-audio/src/pci.rs`) inside a **pure, borderless 85-row Flat-Top Honeycomb Grid** ($R_y = 42,\; y \in [-42, +42],\; W(0) = 121,\; W(\pm 42) = 55$):
* **Trimmed Intrinsic Per-Line Centering (`?7512l`) + Analytical Arrow Ligatures (`->`, `=>`):** Every source line is trimmed of leading whitespace and centered around `x2 = 0` with active `->` and `=>` vector ligatures across all seven renders.
* **Right-Boundary Line Numbers (`1..85` at `+X2_lim(y)`):** No outer border or explanatory chrome is drawn—the imaginary hexagonal boundary is traced purely in negative space by the viewport line numbers `1..85` aligned along the right honeycomb bevel (`+X2_lim(y)`, peaking at row `43` / `y = 0`).

1. **Profile 1 — `FGF` Multi-Weight Contrast (`Bold 700` Signal vs. `Light 300` Ceremony):**  
   ![Pure 85-Row Profile 1 — Multi-Weight](../../assets/hex-term-concept/feterm_hx_01_multi_weight.png)
2. **Profile 2 — Inverted OKLab Luminance Budget (*Quiet Syntax, Loud Data*, $L^* = 0.93$ vs. $0.40$):**  
   ![Pure 85-Row Profile 2 — OKLab Luminance](../../assets/hex-term-concept/feterm_hx_02_oklab_luminance.png)
3. **Profile 3 — Sub-Scaled `-2 pt` Brackets & `26%`-Alpha Ghost Closing Braces (`}` / `)`):**  
   ![Pure 85-Row Profile 3 — Ghost Braces](../../assets/hex-term-concept/feterm_hx_03_ghost_braces.png)
4. **Profile 4 — Sub-Scaled `-1.5 pt` Italic Type Annotations, Lifetimes & Derive Metadata:**  
   ![Pure 85-Row Profile 4 — Italic Sub-Types](../../assets/hex-term-concept/feterm_hx_04_italic_subtypes.png)
5. **Profile 5 — Enhanced Vector Arrow Ligatures (`->`, `=>`) & Mid-Axis Pattern/Member Operators (`|`, `·`):**  
   ![Pure 85-Row Profile 5 — Mid-Axis Operators & Ligatures](../../assets/hex-term-concept/feterm_hx_05_ligatures_midaxis.png)
6. **Profile 6 — Soft Radial Definition Spotlights (`SGR 48:7:5` Low-Alpha Halos on Struct & Method Anchors):**  
   ![Pure 85-Row Profile 6 — Definition Halos](../../assets/hex-term-concept/feterm_hx_06_definition_halos.png)
7. **Profile 7 — Interactive `Def-Use` Symbol Echo (`vendor_id`, 4 live refs) + All 7 Techniques Unified:**  
   ![Pure 85-Row Profile 7 — Def-Use Echo & Unified Semantic Focus](../../assets/hex-term-concept/feterm_hx_07_def_use_focus.png)

---

## 6. Rich Color Architecture and Per-Hex-Cell Color Gradients

### 6.1 Multi-Layer Color Slots and Precomputed Hexagonal Cell Mask LUT

Each hexagonal cell occupies a $c_w \times c_h$ pixel bounding tile whose interior is defined by six linear half-planes:
$$|dx| \le \frac{c_w}{2} \qquad \text{and} \qquad |dy| \cdot c_w + |dx| \cdot (c_h - c_s) \le \frac{c_h \cdot c_w}{2}$$

At atlas initialization (`15 pt` normal and `13 pt` compact fullscreen), `FeTerm` precomputes a compact **`HEX_CELL_MASK[c_h][c_w]` (`u8` coverage `0..=255`, plus optional 1 px bevel border weight)** in RAM (`<= 1.5 KiB` even on Retina). During 120 Hz rendering, rasterizing a hexagonal cell requires **zero trigonometry and zero polygon clipping math**—just a linear table read per pixel!

Every hexagonal cell supports three independent color targets (`38` Foreground Glyph, `48` Hex-Cell Background Surface, `58` Underline/Facet Accent) across five color representations:
1. **16-Color Forge Glass Palette** (`SGR 30..37`, `40..47`, `90..97`, `100..107`).
2. **256-Color Indexed Cube & Grayscale** (`CSI target : 5 : idx m`).
3. **24-Bit TrueColor sRGB** (`CSI target : 2 : : R : G : B m`).
4. **32-Bit Translucent RGBA Hex Glass** (`CSI target : 6 : R : G : B : A m` — blends the hexagonal cell over FerrumOS's live Primary Plane background!).
5. **Per-Hex-Cell Spatial Gradients & 2D Honeycomb Meshes** (`CSI target : 7..10 : ... m`).

![FeTerm Rich Color Spaces & Per-Hex-Cell Gradients](../../assets/hex-term-concept/feterm_04_per_cell_gradients.png)

### 6.2 Per-Hex-Cell Gradient SGR Encodings (`:7`, `:8`, `:9`, `:10`)

All gradient sequences use **ISO/IEC 8613-6 colon subparameters (`:`)** so legacy `;`-splitting parsers treat the entire gradient as one atomic token:

#### 1. Full 2-Stop TrueColor / RGBA Hex-Cell Gradient (`target : 7`)
```text
CSI <target> : 7 : <mode> : <space> : <R0> : <G0> : <B0> : <R1> : <G1> : <B1> [ : <A0> : <A1> ] m
```
* `<target>`: `38` (Foreground Glyph Gradient), `48` (Hexagonal Cell Fill Gradient), or `58` (Facet/Underline Gradient).
* `<mode>` (`1..7` within normalized cell coordinates $(u, v) \in [0, 1]^2$):
  * **`1` — Vertical (`Top Apex → Bottom Apex`):** $t = v$. Constant per scanline inside the hex mask ($O(c_h)$ 1D lerps).
  * **`2` — Horizontal (`Left Wall → Right Wall`):** $t = u$. Because adjacent cells in row $y$ share vertical walls, setting $C_1(x_2) = C_0(x_2 + 2)$ creates a **seamless multi-cell horizontal gradient ribbon**!
  * **`3` — Diagonal `135°` (`↘`):** $t = \frac{1}{2}(u + v)$.
  * **`4` — Diagonal `45°` (`↗`):** $t = \frac{1}{2}(u + 1 - v)$.
  * **`5` — Radial Hex Glow (`Center → 6 Facets`):** $t \in [0, 1]$ read from a precomputed hexagonal/elliptical radial LUT (**zero `sqrt()` at runtime**). Ideal for illuminating the `(0, 0)` origin cell or cursor halo.
  * **`6` — Hex-Facet `60°` (`╱`):** $t = \text{clamp}_{0..1}\big(0.5 + 0.866(u - 0.5) + 0.5(v - 0.5)\big)$ — aligned strictly parallel/normal to the upper-left and lower-right facets of each hexagonal cell!
  * **`7` — Hex-Facet `120°` (`╲`):** $t = \text{clamp}_{0..1}\big(0.5 - 0.866(u - 0.5) + 0.5(v - 0.5)\big)$ — aligned strictly parallel/normal to the upper-right and lower-left facets of each hexagonal cell!
* `<space>`: `0` = Fast `Q8.8` sRGB integer lerp; `1` = **Perceptual OKLab** (endpoints converted once to OKLab $(L, a, b)$ on SGR parse, interpolated without gray chroma collapse).

#### 2. Compact 256-Color 2-Stop Hex Gradient (`target : 8`)
```text
CSI <target> : 8 : <mode> : <idx0> : <idx1> m
```
15-byte shorthand interpolating 256-color palette entries `idx0` and `idx1` in perceptual OKLab (`space = 1`).

#### 3. Continuous 2D Honeycomb Surface Mesh (`target : 9` Indexed / `target : 10` TrueColor)
```text
CSI <target> : 9  : <idx_TL> : <idx_TR> : <idx_BL> : <idx_BR> m
CSI <target> : 10 : <Rtl>:<Gtl>:<Btl> : <Rtr>:<Gtr>:<Btr> : <Rbl>:<Gbl>:<Bbl> : <Rbr>:<Gbr>:<Bbr> m
```
Evaluates a smooth bilinear color field across the cell's normalized bounding domain and clips it cleanly through `HEX_CELL_MASK`. When neighboring hexagonal cells evaluate a shared spatial color field at their interlocking vertices, `FeTerm` renders a **$C^0$-continuous 2D gradient surface** across any multi-row honeycomb cluster.

### 6.3 Hex-Cell & Foreground Glyph Compositing Equation

For pixel $(i, j)$ inside a cell's $c_w \times c_h$ tile, let $m_{\text{hex}}(i, j) \in [0, 255]$ be the precomputed hexagonal polygon mask (`0` outside the hexagon, `255` inside, anti-aliased along the 6 facets) and $\gamma(i, j) \in [0, 255]$ be the `FGF` glyph coverage:
1. If $m_{\text{hex}}(i, j) == 0$, the pixel lies outside the hexagonal cell (belonging to one of the four corner triangles owned by row $y \pm 1$) and **MUST NOT** be overwritten!
2. Otherwise:
   $$\alpha_{\text{cell}} = \left\lfloor \frac{m_{\text{hex}}(i,j) \cdot \alpha_{\text{bg}}(i,j) + 127}{255} \right\rfloor, \qquad S_{\text{bg}} = \text{lerp}_{255}\!\big(B_{\text{plane}},\; C_{\text{bg}}(i,j),\; \alpha_{\text{cell}}\big)$$
   $$\alpha_{\text{ink}} = \left\lfloor \frac{\min(m_{\text{hex}}(i,j), \gamma(i,j)) \cdot \alpha_{\text{fg}}(i,j) + 127}{255} \right\rfloor, \qquad P_{\text{out}}(i,j) = \text{lerp}_{255}\!\big(S_{\text{bg}},\; C_{\text{fg}}(i,j),\; \alpha_{\text{ink}}\big)$$

Because $m_{\text{hex}}$ partitions adjacent staggered rows without overlap, row $y$ never clobbers the interlocking tips of row $y - 1$ or $y + 1$!

---

## 7. `#![no_std]` Rust Reference Structures and 120 Hz Hardware Invariants

### 7.1 Compact 32-Byte `FeTermStyle` (`alloc_zeroed`-Safe, Zero Heap)

Every cell style fits in an exact **32-byte `#[repr(C)]` struct** using integer tags (no `Option<Enum>` niche hazards after `alloc_zeroed`):

```rust
pub const FILL_DEFAULT: u8     = 0;
pub const FILL_SOLID: u8       = 1;
pub const FILL_GRAD_V: u8      = 2; // Mode 1: Top Apex -> Bottom Apex
pub const FILL_GRAD_H: u8      = 3; // Mode 2: Left Wall -> Right Wall
pub const FILL_GRAD_D135: u8   = 4; // Mode 3: 135 deg
pub const FILL_GRAD_D45: u8    = 5; // Mode 4: 45 deg
pub const FILL_GRAD_RAD: u8    = 6; // Mode 5: Radial Hex Glow LUT
pub const FILL_GRAD_HEX60: u8  = 7; // Mode 6: 60 deg Hex Facet
pub const FILL_GRAD_HEX120: u8 = 8; // Mode 7: 120 deg Hex Facet
pub const FILL_MESH_QUAD: u8   = 9; // SGR :9 / :10 2D Honeycomb Surface Mesh

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeTermStyle {
    pub fg0: Rgba8,       // 4 B: Solid FG or FG gradient start
    pub fg1: Rgba8,       // 4 B: FG gradient end
    pub bg0: Rgba8,       // 4 B: Solid BG or BG gradient start (TL)
    pub bg1: Rgba8,       // 4 B: BG gradient end (TR)
    pub aux0: Rgba8,      // 4 B: Underline RGBA or Mesh BL
    pub aux1: Rgba8,      // 4 B: Mesh BR
    pub fg_mode: u8,      // 1 B: FILL_*
    pub bg_mode: u8,      // 1 B: FILL_*
    pub ul_mode: u8,      // 1 B: FILL_*
    pub reserved: u8,     // 1 B: 0
    pub attrs: u16,       // 2 B: Bold/Dim/Italic/Inverse/OKLab/Underline bits
    pub block_width: u16, // 2 B: 0 = intrinsic L centering; >0 = coherent ?7512h table width
}

const _: () = assert!(core::mem::size_of::<FeTermStyle>() == 32);
```

### 7.2 Integer Reference Implementation: Honeycomb Span, Axial Conversion & Projection

```rust
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HexOrientation {
    Rect = 0,
    VerticesLeftRight = 1, // Flat-Top Outer Honeycomb
    VerticesTopBottom = 2, // Pointy-Top Outer Honeycomb
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoneycombViewport {
    pub orient: HexOrientation,
    pub cell_orient: u8, // 2 = Pointy-Top Hex Cell (flat text rows)
    pub ry: u16,
    pub ry_flat: u16,
    pub x2_max: u16,
    pub x2_min: u16,
    pub cell_w_px: u16,
    pub cell_h_px: u16,
}

impl HoneycombViewport {
    /// Returns outermost valid doubled-X coordinate `X2_lim(y)` (`X2_lim ≡ |y| mod 2`), or `None` if `|y| > ry`.
    #[inline]
    pub const fn x2_limit_for_row(&self, y: i16) -> Option<u16> {
        let ay = y.unsigned_abs();
        if ay > self.ry {
            return None;
        }
        let dy = self.ry.saturating_sub(self.ry_flat);
        let raw = if ay <= self.ry_flat || dy == 0 {
            self.x2_max
        } else {
            let span = self.x2_max.saturating_sub(self.x2_min) as u32;
            let step = (ay - self.ry_flat) as u32;
            let shrink = ((step * span + (dy as u32 / 2)) / (dy as u32)) as u16;
            self.x2_max.saturating_sub(shrink)
        };
        let parity_mismatch = (raw ^ ay) & 1;
        if raw == 0 && parity_mismatch != 0 {
            None
        } else {
            Some(raw - parity_mismatch)
        }
    }

    /// Exact number of hexagonal character cells `W(y) = X2_lim(y) + 1` on row `y`.
    #[inline]
    pub const fn row_cell_count(&self, y: i16) -> u16 {
        match self.x2_limit_for_row(y) {
            Some(lim) => lim + 1,
            None => 0,
        }
    }
}

/// Converts Axial hex coordinates `(q, r)` around `(0, 0)` to Doubled-Centered `(x2, y)`.
#[inline]
pub const fn axial_to_doubled(q: i16, r: i16) -> (i16, i16) {
    (q.saturating_mul(2).saturating_add(r), r)
}

/// Computes the parity-locked starting `x2` coordinate for a centered line of `ref_cells` on row `y`.
#[inline]
pub const fn centered_x2_start(ref_cells: usize, y: i16, pan_x2: i16) -> i32 {
    if ref_cells == 0 {
        return (y.unsigned_abs() & 1) as i32;
    }
    let ideal = -((ref_cells as i32) - 1) + (pan_x2 as i32);
    let parity_fix = (ideal.unsigned_abs() ^ (y.unsigned_abs() as u32)) & 1;
    ideal - (parity_fix as i32)
}

/// Projects a centered line onto row `y`, returning `(char_start, char_end, first_visible_x2)`.
#[inline]
pub const fn project_honeycomb_line(
    line_chars: usize,
    coherent_block_width: u16,
    pan_x2: i16,
    y: i16,
    x2_lim: u16,
) -> Option<(usize, usize, i16)> {
    if line_chars == 0 {
        return None;
    }
    let ref_w = if coherent_block_width > 0 {
        coherent_block_width as usize
    } else {
        line_chars
    };
    let x2_0 = centered_x2_start(ref_w, y, pan_x2);
    let x2_last = x2_0 + 2 * ((line_chars as i32) - 1);
    let lim = x2_lim as i32;

    if x2_last < -lim || x2_0 > lim {
        return None;
    }
    let vis_first_x2 = if x2_0 < -lim { -lim } else { x2_0 };
    let vis_last_x2 = if x2_last > lim { lim } else { x2_last };
    // Both `x2_0` and `lim` share `y`'s parity, so `(vis_first_x2 - x2_0)` is strictly even!
    let c0 = ((vis_first_x2 - x2_0) / 2) as usize;
    let c1 = ((vis_last_x2 - x2_0) / 2) as usize + 1;
    Some((c0, c1, vis_first_x2 as i16))
}
```

### 7.3 Hardware & Kernel Safety Invariants (`A1181`..`A1708`)

1. **Zero VRAM Reads:** Hexagonal cell masks (`HEX_CELL_MASK`), per-cell OKLab/`Q8.8` gradients, and `FGF` glyph alpha blends **MUST** be composited exclusively in cacheable RAM (`backbuffer` + `ROW_SCRATCH_BUF`) and burst-written to the framebuffer (`blit_span_nt`).
2. **Core 2 Duo SSE2 Baseline:** All honeycomb coordinate math and `Q8.8` gradient loops compile cleanly to integer + **SSE2** instructions for `kernel.a1181` (`MacBook5,2`), with runtime `CPUID`-gated **AVX2** acceleration on `A1502`/`A1708`.
3. **16-KiB Kernel Stack Budget:** `HEX_CELL_MASK` and radial/facet LUTs reside in static/heap storage; every render function stays `<= 2,048 B` of stack usage.

---

## 8. Normative Conformance Vectors and Acceptance Matrix

### 8.1 Honeycomb Row-Span & Centering Triad Vectors

| Configuration `(orient, Ry, Ry_flat, X2_max, X2_min)` | Row `y` | `X2_lim(y)` | Hex Cells `W(y)` | Centered Text (`L`) | `x2` Cell Positions |
| :--- | :---: | :---: | :---: | :--- | :--- |
| **`(1, 6, 0, 12, 6)`** (`R = 6` Flat-Top Honeycomb) | `-6` / `+6` | `6` | `7` | — | `-6, -4, -2, 0, +2, +4, +6` |
| **`(1, 6, 0, 12, 6)`** (`R = 6` Flat-Top Honeycomb) | **`-1`** | `11` | **`12`** | **`"Hello World!"` (`12`)** | **`-11, -9, -7, -5, -3, -1, +1, +3, +5, +7, +9, +11`** |
| **`(1, 6, 0, 12, 6)`** (`R = 6` Flat-Top Honeycomb) | **`0`** | `12` | **`13`** | **`"Hallo Welt!"` (`11`)** | **`-10, -8, -6, -4, -2, 0 (' '), +2, +4, +6, +8, +10`** |
| **`(1, 6, 0, 12, 6)`** (`R = 6` Flat-Top Honeycomb) | **`+1`** | `11` | **`12`** | **`"Hola Mundo"` (`10`)** | **`-9, -7, -5, -3, -1, +1, +3, +5, +7, +9`** |
| **`(2, 8, 4, 12, 0)`** (`M = 12` Pointy-Top Honeycomb) | `0`, `±2`, `±4` | `12` | `13` | `"Hallo Welt!"` (`11` at `y=0`) | `-10 .. +10` (`' '` at `(0, 0)`) |
| **`(2, 8, 4, 12, 0)`** (`M = 12` Pointy-Top Honeycomb) | `±1`, `±3` | `11` | `12` | `"Hello World!"` (`12` at `y=-1`) | `-11 .. +11` (exact full width) |
| **`(2, 8, 4, 12, 0)`** (`M = 12` Pointy-Top Honeycomb) | `±8` (Apexes) | `0` | **`1`** | `"*"` (`1`) | `0` (single apex hex cell at `(0, ±8)`) |

### 8.2 Wire Protocol, Clipping & Gradient Vectors

| Scenario | Input Byte Stream | Expected Parser / Projection Result |
| :--- | :--- | :--- |
| **Honeycomb Discovery (`R=7`)** | `\x1b[=18t` on `(1, cell=2, 7, 0, 14, 7)` (`16×24 px`) | Emits `\x1b[=8;1;2;7;0;14;7;16;24;240;276t`. |
| **Doubled vs. Axial Jump** | `\x1b[=1:11;1:1H` *or* `\x1b[=1:5;1:1f` | Both land on hexagonal cell `(x2 = -11, y = -1)` $\equiv$ `(q = -5, r = -1)` (the `'H'` of `"Hello World!"`); `\x1b[=6n` replies `\x1b[=1:11;1:1;1:5;1:1R`. |
| **`ls -l` Clipping & Scroll** | 25-cell coherent table row (`?7512h`, `L_block = 25`):<br/>1. At `y = 0` (`X2_lim = 30`, `W = 31`)<br/>2. Scrolled to `y = -9` (`X2_lim = 15`, `W = 16`)<br/>3. Scrolled back to `y = 0` | 1. `project_honeycomb_line(25, 25, 0, 0, 30)` → `Some((0, 25, -24))` (all 25 hex cells visible).<br/>2. `project_honeycomb_line(25, 25, 0, -9, 15)` → `Some((5, 21, -15))` (5 left & 4 right hex cells clipped; `16` middle cells visible).<br/>3. Returns `Some((0, 25, -24))`—all 25 hex cells restored bit-identically. |
| **60° Hex-Facet Gradient** | `\x1b[1;48:8:6:220:24;38:7:1:1:255:240:184:184:71:26m` | Sets Bold + OKLab `60°` facet-aligned cell BG gradient (`220 -> 24`) + OKLab vertical gold-to-copper glyph FG gradient masked to `HEX_CELL_MASK`. |

---

## 9. Technical References

- **ECMA-48 (5th Edition) / ISO/IEC 6429:** *Control Functions for Coded Character Sets* (`CSI`, `SGR`, `CUP`, `DSR`/`CPR`).
- **ISO/IEC 8613-6 (ITU-T T.416):** *Colon-Separated Subparameter Syntax for Direct & Extended SGR Attributes*.
- **Thomas E. Dickey — XTerm Control Sequences (`ctlseqs`):** Reference catalog for `XTWINOPS`, `DECSET` modes, and 256-color/TrueColor conventions.
- **Amit Patel (Red Blob Games) — *Hexagonal Grids*:** Canonical treatment of Pointy-Top vs. Flat-Top hexagons, Axial/Cube `(q, r, s)` coordinates, and Doubled-Width `(x2, y)` lattices.
- **Björn Ottosson (2020) — *A Perceptual Color Space for Image Processing (`OKLab`)*:** Perceptual chroma-preserving gradient interpolation basis.
- **FerrumOS Internal Specifications:** [`FGF_SPEC.md`](FGF_SPEC.md) (*Ferrum Glyph Format v1.0*), [`PROCESS_IPC_SPEC.md`](PROCESS_IPC_SPEC.md), [`NVRAM_SPEC.md`](NVRAM_SPEC.md), and [`tty-sessions-plan.md`](../research/tty-sessions-plan.md).
