# M5 – Phase 1: Framebuffer-HAL (`ferrum-hal-framebuf`) & Grafik-Entkopplung nach `ferrum-common`

**Master-Plan:** [`docs/planning/M5.md`](planning/M5.md) · **Nächste Phase:**
[`docs/M5-phase-2-console-heap.md`](M5-phase-2-console-heap.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** `v0.5.0`-Basis auf `dev` (keine vorherige M5-Phase nötig)

---

## 1. Zielsetzung & Motivation

Bisher liegen hardwarenahe Framebuffer-Operationen (Non-Temporal-Streaming, `sfence`, Ring-0-MTRR-Abfrage per
`RDMSR`) und 100 % hardwareunabhängige
prozedurale Grafik (`font.rs` mit 1.721 Zeilen, `splash.rs` mit ~5.400 Zeilen) gemeinsam in
[`crates/hal/src/video/`](../crates/hal/src/video/mod.rs).
Gleichzeitig sind Pixel-Konvertierungen (`pack_rgb`, `unpack_rgb`, `ColorMasks`) und sogar
WC-Streaming-Schleifen (`stream_span_nt` in
[`crates/hal-gpu/src/softpipe.rs`](../crates/hal-gpu/src/softpipe.rs)) mehrfach im Workspace dupliziert, weil
`ferrum-hal-gpu` wegen eines drohenden
Cargo-Abhängigkeitszyklus nicht auf das Dach-Crate `ferrum-hal` zugreifen kann.

Phase 1 zieht die Grafik-Architektur analog zur bewährten Audio-Trennung (`ferrum_common::synth` vs.
`ferrum-hal-audio`) glatt:

1. **`ferrum-common`** erhält das sichere Ausgabe-Trait **`FrameSink`**, das zentrale Pixel-/Blending-Modul
   **`pixel`** sowie hinter optionalen
   Feature-Gates (`font`, `splash`) die komplett zeigerfreie Spline-Font und den Bootscreen-Renderer
   (`#![forbid(unsafe_code)]` in `splash.rs`).
2. **`ferrum-hal-framebuf` (`crates/hal-framebuf`)** kapselt als schlankes, abhängigkeitsfreies
   `#![no_std]`-HAL-Crate den validierten
   Hardware-Framebuffer (`LinearFramebuffer`), einen Write-Back-RAM-Adapter (`RamSurfaceMut`),
   Dual-ISA-WC-Streaming (`AVX 1.0` + `SSE2`-Fallback für
   Core 2 Duo / 32-Bit-EFI) und die MTRR-Diagnose.
3. **`ferrum-boot`, `ferrum-hal-gpu` und `ferrum-kernel`** nutzen einheitlich `LinearFramebuffer` und
   `ferrum_common::pixel`; verbleibende
   Einzelpixel-Schleifen und VRAM-Reads im Crash-Pfad
   ([`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs)) entfallen.

---

## 2. Zwingende Hardware- & Build-Invarianten

> [!IMPORTANT]
> **1. Dual-EFI & Core-2-Duo-Kompatibilität (`A1181` & `BOOTIA32.EFI`):**
> - Im Bootloader (`x86_64-unknown-uefi-sse2` & `i686-unknown-uefi-sse2`) sowie in `kernel.a1181`
>   (`x86_64-unknown-none-core2`) ist **kein statisches
>   `+avx`** aktiv!
> - `transfer.rs` **muss** `RUNTIME_AVX_VIDEO: AtomicBool` + `pub fn set_runtime_avx(enabled: bool)` aus dem
>   bisherigen `crates/hal/src/video/mod.rs`
>   exakt übernehmen:
>   - `x86_64` mit `+avx` (Compile-Time, `a1278`/`a1425`/`a1502`-Kernels) oder `RUNTIME_AVX_VIDEO == true`
>     (Bootloader auf AVX-Macs nach `CR4.OSXSAVE`
>     + `XCR0 |= 0x7`): 256-Bit `_mm256_stream_si256` (`vmovntdq`, 32-Byte-Alignment-Prolog!).
>   - `x86` (`BOOTIA32.EFI`) und `x86_64` ohne AVX (`MacBook5,2` / `kernel.a1181`): 128-Bit `_mm_stream_si128`
>     (`movntdq`, 16-Byte-Alignment-Prolog!).
> - Dasselbe Dual-ISA-Muster gilt zwingend auch für die neuen Füllroutinen `fill_span_nt` / `fill_rect_nt`.
> - **Kein SSE4.1, kein AVX2, kein FMA3** in gemeinsamen Pfaden. Alle SIMD-Intrinsics auch innerhalb von
>   `unsafe fn` in `unsafe { ... }` kapseln
>   (`unsafe_op_in_unsafe_fn`).

> [!IMPORTANT]
> **2. Stabile Boot-ABI (`FERRUM_BOOT_ABI_VERSION = 7`):** `FramebufferInfo`, `PixelFormat`, `BootAnimState`
> und `BootInfo` in `ferrum-common` bleiben
> im Speicherlayout **bit-identisch** (`size_of::<BootInfo>() == 400`).

> [!WARNING]
> **3. Zero-VRAM-Read-Garantie & WC-vs.-WB-Trennung:**
> - `LinearFramebuffer` bietet **keine** Lese-Methoden auf den VRAM-Zeiger (`base`).
> - Non-Temporal-Stores (`*_nt`) dürfen ausschließlich gegen `WC`-VRAM (`LinearFramebuffer`) laufen. Für
>   RAM-Backbuffer, `SpriteOverlay`-Puffer und
>   Host-Unit-Tests wird `RamSurfaceMut` (`copy_nonoverlapping` / `slice::fill`) verwendet.

---

## 3. Ziel-Architektur (Crate-Graph)

```mermaid
flowchart TD
    BOOT["ferrum-boot\nfeatures: common/splash\nhal/{hw-all,nvram-read,clock}"]
    KERNEL["ferrum-kernel\nfeatures: common/splash\nhal/{hw-*,gpu-*,nvram-*,clock}"]
    HAL["ferrum-hal (Umbrella)\nbus::{pci,mmio}\npub use ferrum_hal_framebuf as framebuf"]
    HGPU["ferrum-hal-gpu\nSoftPipe + Gen7 + Shaders"]
    HFB["ferrum-hal-framebuf (NEU)\nLinearFramebuffer + RamSurfaceMut\ntransfer (*_nt / *_cached) + mtrr"]
    COMMON["ferrum-common\nABI + FrameSink + pixel\nopt. font + splash (0 unsafe)"]

    BOOT --> HAL
    BOOT --> COMMON
    KERNEL --> HAL
    KERNEL --> COMMON
    HAL --> HFB
    HAL --> HGPU
    HGPU --> HFB
    HGPU --> COMMON
    HFB --> COMMON
```

---

## 4. Detaillierte Änderungen nach Komponenten

### 4.1 `ferrum-common` (`crates/common`)

#### [MODIFY] [`crates/common/Cargo.toml`](../crates/common/Cargo.toml)
```toml
[features]
default = []
font = []
splash = ["font"]
```

#### [NEW] `crates/common/src/pixel.rs`
Bündelt alle Farbmasken- und RAM-Blending-Operationen sicher auf Slices (`&[u32]`, `&mut [u32]`):
- `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct ColorMasks`
  - `pub const DEFAULT_BGR: Self` (`R: 0x00FF_0000`, `G: 0x0000_FF00`, `B: 0x0000_00FF`)
  - `pub const DEFAULT_RGB: Self` (`R: 0x0000_00FF`, `G: 0x0000_FF00`, `B: 0x00FF_0000`)
  - `pub const fn from_fb(fb: &FramebufferInfo)-> Self`
  - `pub const fn pack(self, r: u8, g: u8, b: u8)-> u32` (exakte Skalierung
    `((val as u32 * max_val + 127) / 255) << shift` bei `Bitmask`)
  - `pub const fn unpack(self, px: u32)-> (u8, u8, u8)` (exakte Rückskalierung
    `(((raw * 255) + (max_val / 2)) / max_val) as u8` bei `Bitmask`, behebt
    den bisherigen `Bgr`-Shortcut in `shaders.rs`)
- Freie Helfer:
  - `pub const fn pack_rgb(fb: &FramebufferInfo, r: u8, g: u8, b: u8)-> u32`
  - `pub const fn unpack_rgb(fb: &FramebufferInfo, px: u32)-> (u8, u8, u8)`
  - `pub fn blend_premul_argb_over(bg_rgb: (u8, u8, u8), src_argb: u32)-> (u8, u8, u8)`
  - `pub fn blend_pixel_swar(bg: u32, fg: u32, alpha: u32)-> u32`
  - `pub fn add_glow_pixel_swar(bg: u32, add_rgb: u32)-> u32`
  - `pub fn add_glow_row(dst: &mut [u32], add: &[u32])` (nutzt intern SSE2 `_mm_adds_epu8` auf
    `len = dst.len().min(add.len())`)
  - `pub fn blend_half_row(dst: &mut [u32], bg: &[u32], fg: &[u32])` (SSE2 `_mm_avg_epu8`)
  - `pub fn blend_alpha_row(dst: &mut [u32], bg: &[u32], fg: &[u32], alpha: u32)` (divisionsfreies SWAR)
  - `pub fn fast_sqrt_f32(x: f32)-> f32` (kapselt `_mm_sqrt_ss` auf `x86`/`x86_64` mit
    Software-Newton-Fallback für Nicht-x86-Tests)

#### [MODIFY] [`crates/common/src/lib.rs`](../crates/common/src/lib.rs)
- Exportiert `pub mod pixel;` sowie:
  ```rust
  #[cfg(feature = "font")]
  pub mod font;
  #[cfg(feature = "splash")]
  pub mod splash;
  ```
- Definiert das Ausgabe-Trait:
  ```rust
  pub trait FrameSink {
      fn width(&self) -> usize;
      fn height(&self) -> usize;
      fn format(&self) -> PixelFormat;
      fn color_masks(&self) -> pixel::ColorMasks;
      fn write_span(&mut self, x: usize, y: usize, src: &[u32]);
      fn fill_span(&mut self, x: usize, y: usize, len: usize, packed_px: u32);
      fn flush(&mut self);
  }
  ```

#### [NEW] `crates/common/src/font.rs` (verschoben aus `crates/hal/src/video/font.rs`)
- Setzt `#![forbid(unsafe_code)]`.
- Unveränderte Übernahme aller Spline-Glyphen (inkl. `Ϝ`, `Ω`, `Σ`) und Fixpunkt-Tessellierer.

#### [NEW] `crates/common/src/splash.rs` (verschoben aus `crates/hal/src/video/splash.rs`)
- Setzt `#![forbid(unsafe_code)]`.
- Ersetzt in allen öffentlichen Render-Methoden `(fb_ptr: *mut u32, stride: usize)` durch
  `sink: &mut impl FrameSink`:
  - `pub fn init_layered(&mut self, sink: &mut impl FrameSink, ...)`
  - `pub fn present_full(&self, sink: &mut impl FrameSink)`
  - `pub fn tick(&mut self, sink: &mut impl FrameSink, anim: &mut BootAnimState, now_tsc: u64, line1: &str, line2: &str)`
  - `pub fn tick_fade_out(&mut self, sink: &mut impl FrameSink, ...)`
  - `pub fn tick_background_only(&mut self, sink: &mut impl FrameSink, ...)`
  - `pub fn tick_background_outside_rect(&mut self, sink: &mut impl FrameSink, ...)`
  - `pub fn tick_background_through_sprite(&mut self, sink: &mut impl FrameSink, ...)`
  - `pub fn clear_foreground_once(&mut self, sink: &mut impl FrameSink, ...)`
- Ersetzt rohe Pointer-Aufrufe auf `add_glow_row_sse2` / `blend_half_row_sse2` / `blend_alpha_row_swar` durch
  die sicheren Slice-Varianten aus
  `crate::pixel`.
- Entfernt ggf. verbleibenden toten Alt-Code (`draw_crab_sprite_top_left`).
- Ergänzt einen sicheren Konstruktor `BootScreenRenderer::from_handoff_slices(...)`, der bereits validierte
  `&'a mut [u32]`-Slices entgegennimmt (die
  `unsafe`-Rohadress-Rekonstruktion aus `BootAnimState` liegt in `ferrum-hal-framebuf`).

---

### 4.2 Neues Crate `ferrum-hal-framebuf` (`crates/hal-framebuf`)

#### [NEW] `crates/hal-framebuf/Cargo.toml`
```toml
[package]
name = "ferrum-hal-framebuf"
version.workspace = true
edition.workspace = true
license.workspace = true
description = "Linear 32-bit framebuffer, WC-streaming, RAM surface, and MTRR caching HAL for FerrumOS"

[dependencies]
ferrum-common = { path = "../common" }

[lints]
workspace = true
```

#### [NEW] `crates/hal-framebuf/src/transfer.rs`
- Übernimmt `set_runtime_avx`, `blit_span_nt`, `blit_rect_nt` und `flush_wc` aus `crates/hal/src/video/mod.rs`
  (inkl. Dual-ISA `vmovntdq` +
  `movntdq`).
- **Neu:** `pub unsafe fn fill_span_nt(dst: *mut u32, packed_px: u32, len: usize)` &
  `pub unsafe fn fill_rect_nt(...)`:
  - AVX-Pfad: Prolog bis `dst & 31 == 0`, `_mm256_set1_epi32(packed_px as i32)` + 4× `_mm256_stream_si256`
    (`32` Pixel = `128 B`/Loop).
  - SSE2-Pfad (`i686` / `kernel.a1181` / Bootloader ohne AVX): Prolog bis `dst & 15 == 0`,
    `_mm_set1_epi32(packed_px as i32)` + 4× `_mm_stream_si128`
    (`16` Pixel = `64 B`/Loop).
  - Skalarer Epilog.
- **Neu (gecachtes Write-Back-RAM):** `copy_span_cached`, `fill_span_cached`, `copy_rect_cached`,
  `fill_rect_cached`.

#### [NEW] `crates/hal-framebuf/src/surface.rs`
- **`LinearFramebuffer`:**
  ```rust
  pub struct LinearFramebuffer {
      info: FramebufferInfo,
      masks: ColorMasks,
  }
  ```
  - `pub unsafe fn from_info(info: FramebufferInfo)-> Option<Self>`: Prüft `info.base != 0`, `width > 0`,
    `height > 0`, `stride >= width` und
    `(height as u64).checked_mul(stride as u64)?.checked_mul(4)? <= info.size`.
  - Implementiert `FrameSink` (mit vollständigem Bounds-Clipping für `x`, `y` und `src.len()` gegen `width`
    und `height`, nutzt `blit_span_nt`,
    `fill_span_nt`, `flush_wc`).
  - Sichere Helfer: `info(&self)-> &FramebufferInfo`, `pack_rgb(&self, r: u8, g: u8, b: u8)-> u32`,
    `blit_rect_nt(&mut self, x: usize, y: usize, src: &[u32], src_stride: usize, w: usize, h: usize)`,
    `fill_rect_nt(&mut self, x: usize, y: usize, w: usize, h: usize, packed_px: u32)`,
    `restore_from_backbuffer_nt(&mut self, backbuffer: &[u32], x: usize, y: usize, w: usize, h: usize)`.
- **`RamSurfaceMut<'a>`:**
  - Sicherer Slice-Wrapper um `&'a mut [u32]` mit `(width, height, stride, format, masks)`, implementiert
    `FrameSink` über gecachte Slice-Operationen
    (ideal für Offscreen-Tests & Headless-Splash-Verifikation).
- **`SharedSplashBuffers<'a>` +
  `pub unsafe fn reconstruct_splash_buffers<'a>(anim: &BootAnimState, fb: &FramebufferInfo)-> Option<SharedSplashBuffers<'a>>`:**
  - Zentralisiert die einmalige `slice::from_raw_parts_mut`-Rekonstruktion von `backbuffer`, `scratch`,
    `logo_gear` und `logo_crab` beim
    Kernel-Handoff.

#### [NEW] `crates/hal-framebuf/src/mtrr.rs` & `crates/hal-framebuf/src/lib.rs`
- `mtrr.rs`: Übernimmt `MtrrMemType`, `FramebufferCacheInfo` und `inspect_framebuffer_caching` unverändert
  (inkl. `x86` + `x86_64` `cfg`-Gating für
  32-Bit-EFI!).
- `lib.rs`: `#![cfg_attr(not(test), no_std)]`, re-exportiert `LinearFramebuffer`, `RamSurfaceMut`,
  `reconstruct_splash_buffers`, `set_runtime_avx`,
  `blit_span_nt`, `blit_rect_nt`, `fill_span_nt`, `fill_rect_nt`, `flush_wc`, `inspect_framebuffer_caching`,
  `FramebufferCacheInfo`, `MtrrMemType`
  sowie `ferrum_common::pixel::{pack_rgb, unpack_rgb, ColorMasks}`.

---

### 4.3 `ferrum-hal`, `ferrum-hal-gpu`, `ferrum-boot` & `ferrum-kernel`

#### [DELETE] `crates/hal/src/video/mod.rs`, `crates/hal/src/video/font.rs`, `crates/hal/src/video/splash.rs`
#### [MODIFY] [`crates/hal/Cargo.toml`](../crates/hal/Cargo.toml) & [`crates/hal/src/lib.rs`](../crates/hal/src/lib.rs)
- Fügt `ferrum-hal-framebuf = { path = "../hal-framebuf" }` als feste Abhängigkeit ein.
- Ersetzt `pub mod video;` durch `pub use ferrum_hal_framebuf as framebuf;`.

#### [MODIFY] [`crates/hal-gpu/Cargo.toml`](../crates/hal-gpu/Cargo.toml), [`crates/hal-gpu/src/softpipe.rs`](../crates/hal-gpu/src/softpipe.rs)
#### [MODIFY] [`crates/hal-gpu/src/shaders.rs`](../crates/hal-gpu/src/shaders.rs)
- `ferrum-hal-gpu` bindet `ferrum-hal-framebuf = { path = "../hal-framebuf" }` ein.
- `softpipe.rs` löscht die lokalen Kopien `stream_span_nt`, `flush_wc_fence`, `pack_rgb`, `unpack_rgb` und
  `blend_premul_argb_over` und nutzt
  stattdessen `ferrum_hal_framebuf::{blit_span_nt, flush_wc}` sowie
  `ferrum_common::pixel::{pack_rgb, unpack_rgb, blend_premul_argb_over}` (Re-Export
  bleibt bestehen, falls bestehende Aufrufer `softpipe::pack_rgb` nutzen).
- `shaders.rs` nutzt `ferrum_common::pixel::unpack_rgb(fb, px)` statt `unpack_bb_rgb`.

#### [MODIFY] [`crates/boot/Cargo.toml`](../crates/boot/Cargo.toml) & [`crates/boot/src/main.rs`](../crates/boot/src/main.rs)
- `ferrum-common = { path = "../common", features = ["splash"] }`.
- `ferrum_hal::video::set_runtime_avx(true)` → `ferrum_hal::framebuf::set_runtime_avx(true)`.
- `run_gop_bootscreen` erzeugt einmalig
  `let mut fb_sink = unsafe { LinearFramebuffer::from_info(gop.info) }?;` und übergibt `&mut fb_sink` an
  `BootScreenRenderer`.

#### [MODIFY] [`crates/kernel/Cargo.toml`](../crates/kernel/Cargo.toml), [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)
#### [MODIFY] [`crates/kernel/src/graphics/header.rs`](../crates/kernel/src/graphics/header.rs)
#### [MODIFY] [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs)
#### [MODIFY] [`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs)
- `ferrum-common = { path = "../common", features = ["splash"] }`.
- Alle `ferrum_hal::video::{font, splash}`-Imports wechseln auf `ferrum_common::{font, splash}`;
  Framebuffer-Aufrufe wechseln auf
  `ferrum_hal::framebuf::*` bzw. `LinearFramebuffer`.
- In `panic.rs`:
  - Löscht lokale `pack_rgb`-Duplikate.
  - Nutzt `LinearFramebuffer::fill_rect_nt` für `clear_banner_band` und die Akzentlinie (keine
    Einzelpixel-VRAM-Schleifen mehr).
  - Nutzt `LinearFramebuffer::restore_from_backbuffer_nt` und liest für halbtransparente Randpixel der
    `256×256`-Fehler-Krabbe ausschließlich aus
    `ctx.backbuffer_addr` (**0 VRAM-Reads**).

#### [MODIFY] [`Cargo.toml`](../Cargo.toml) & [`Makefile`](../Makefile)
- Workspace-Member `"crates/hal-framebuf"` ergänzen.
- `Makefile` (`test`, `check`, `clippy`):
  - `-p ferrum-hal-framebuf` ergänzen.
  - Zusätzlich `cargo test/check/clippy -p ferrum-common --features splash` aufnehmen, während der featurelose
    Lauf `-p ferrum-common` ebenfalls
    erhalten bleibt!

---

## 5. Verifikationsplan für Phase 1

1. **Unit-Tests (`make test`):**
   - `ferrum-common` (`pixel`): Pack/Unpack-Roundtrips für `Rgb`, `Bgr` und `Bitmask` (inkl. ungerader
     Bitbreiten `5-6-5` und `10-10-10`),
     `add_glow_row`, `blend_half_row`, `blend_alpha_row`, `blend_premul_argb_over`.
   - `ferrum-common --features splash` + `ferrum-hal-framebuf`: Headless-Test, der einen
     `160×100`-`RamSurfaceMut` anlegt, `BootScreenRenderer`
     initialisiert, 3 `tick`-Frames rendert und verifiziert, dass Pixel ungleich `0` ohne `unsafe` geschrieben
     wurden.
   - `ferrum-hal-framebuf`: Alle Start-Alignments (`0..16`) und Längen (`0..=129`) für `blit_span_nt` und
     `fill_span_nt`; Out-of-Bounds-Clipping von
     `LinearFramebuffer::write_span` / `fill_span`.
2. **Format, Check & Clippy über alle Targets:**
   ```bash
   make fmt
   make check
   make test
   make clippy
   cargo clippy -p ferrum-common -p ferrum-kernel --lib -- -D warnings
   ```
3. **QEMU-Boot- & Fault-Screen-Regression (`make image-release`):**
   - Boot in QEMU (`q35`, KVM): Visueller `screendump`-Check von Splash, Slide-In und Footer +
     `[CURSOR] ... sprite_plane_bytes_changed=0`.
   - Core-2-Duo-ISA-Check (`qemu-system-x86_64 -machine q35 -cpu core2duo -m 512M`): Kein `#UD` in
     `ferrum-boot` oder `ferrum-kernel`.
