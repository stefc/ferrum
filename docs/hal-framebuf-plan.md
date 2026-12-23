# Architektur- & Umsetzungsplan: Framebuffer-HAL (`ferrum-hal-framebuf`) & Entkopplung von `font`/`splash` nach `ferrum-common`

**Kontext (vgl. [`docs/architecture.md`](architecture.md), [`docs/hal-audio-plan.md`](hal-audio-plan.md), [`docs/grafik-optimierung-plan.md`](grafik-optimierung-plan.md) & [`AGENTS.md`](../AGENTS.md)):**  
Bisher teilt sich die Grafik-Basis zwischen [`crates/hal/src/video/`](../crates/hal/src/video/mod.rs), [`crates/hal-gpu/`](../crates/hal-gpu/src/lib.rs), [`crates/boot/`](../crates/boot/src/main.rs) und [`crates/kernel/`](../crates/kernel/src/main.rs) auf, wobei hardwarenahe Framebuffer-Zugriffe und komplett hardwareunabhängige prozedurale Grafik (`font.rs`, `splash.rs`) im selben Modul liegen und Farb-/Pixel-Konvertierungen mehrfach dupliziert sind.

Dieses Dokument beschreibt den Ziel- und Umsetzungsplan zur Einführung eines dedizierten `#![no_std]`-HAL-Crates **`ferrum-hal-framebuf` (`crates/hal-framebuf`)** sowie zur sauberen Auslagerung der hardwarefreien Grafikmodule **`font`** und **`splash`** nach **`ferrum-common`**.

---

## 1. Ausgangslage & Motivation

1. **Vermischung von Hardware-Zugriff und prozeduraler Kunst in `crates/hal/src/video/`:**
   - [`crates/hal/src/video/mod.rs`](../crates/hal/src/video/mod.rs) enthält echte Hardware-/Architektur-Operationen: AVX-1.0-Non-Temporal-Streaming (`blit_span_nt`, `blit_rect_nt`, `flush_wc` via `vmovntdq`/`sfence`) sowie die x86_64-Ring-0-MTRR-Diagnose (`inspect_framebuffer_caching` via `CPUID` + `RDMSR`).
   - [`crates/hal/src/video/font.rs`](../crates/hal/src/video/font.rs) (1.721 Zeilen prozedurale Spline-Vektor-Font) besitzt bereits heute **keinerlei** Hardware- oder Pointer-Abhängigkeit.
   - [`crates/hal/src/video/splash.rs`](../crates/hal/src/video/splash.rs) (5.377 Zeilen Bootscreen-Renderer) arbeitet intern bereits auf RAM-Puffern (`backbuffer`, `hero_scratch`, `logo_gear`, `logo_crab`) und hing bisher nur deshalb an `unsafe` und dem Hardware-Framebuffer, weil 8 öffentliche Methoden rohe `(fb_ptr: *mut u32, stride: usize)`-Zeiger entgegennehmen und direkt `blit_span_nt`/`flush_wc` aufrufen.
2. **Vierfache Duplizierung der Pixelformat-Konvertierung (`Rgb` / `Bgr` / `Bitmask`):**
   - `ColorMasks` + `pack_pixel` in [`crates/hal/src/video/splash.rs`](../crates/hal/src/video/splash.rs)
   - `pack_rgb` + `unpack_rgb` in [`crates/hal-gpu/src/softpipe.rs`](../crates/hal-gpu/src/softpipe.rs)
   - `unpack_bb_rgb` in [`crates/hal-gpu/src/shaders.rs`](../crates/hal-gpu/src/shaders.rs) (behandelt `PixelFormat::Bitmask` bislang vereinfacht wie `Bgr`)
   - `pack_rgb` + Inline-Unpack in [`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs)
3. **Abhängigkeitsbarriere für `ferrum-hal-gpu` (insbesondere `Primary Plane` & `SoftPipe`):**
   - Da das Dach-Crate `ferrum-hal` optional von `ferrum-hal-gpu` abhängt, kann `ferrum-hal-gpu` nicht auf `ferrum_hal::video` zugreifen, ohne einen Cargo-Zyklus zu erzeugen.
   - In [`crates/hal-gpu/src/softpipe.rs`](../crates/hal-gpu/src/softpipe.rs) nutzt `SoftwareDisplayPipeA::blit_sprite_panel_ram` daher `core::ptr::copy_nonoverlapping` statt Non-Temporal-WC-Streaming (`blit_span_nt` + `flush_wc`). Zudem muss [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs) aktuell `pack_rgb` aus `hal::gpu::softpipe` mit `blit_span_nt` aus `hal::video` kombinieren.
4. **Verbleibende Einzelpixel-Writes & VRAM-Read im Exception-/Panic-Pfad:**
   - [`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs) füllt `clear_banner_band` und die Akzentlinie noch in skalaren Einzelpixel-Schleifen und liest für halbtransparente Randpixel der `256×256`-Fehler-Krabbe direkt aus dem VRAM, obwohl `ctx.backbuffer_addr` im RAM bereitsteht.

---

## 2. Architektur-Ziele & `unsafe`-Kapselung

### 2.1 1:1-Symmetrie zur Audio-HAL-Architektur

Analog zur Trennung zwischen hardwarefreier Klangerzeugung (`ferrum_common::synth` + `PcmSource`) und Hardware-DMA-Transport (`ferrum-hal-audio`) wird die Grafik-Architektur aufgeteilt:

- **`ferrum-common` (100 % hardwarefrei):**
  - Behält die `#[repr(C)]`-Handoff-Typen `FramebufferInfo`, `PixelFormat` und `BootAnimState` (**keine Änderung an `FERRUM_BOOT_ABI_VERSION = 5`**).
  - Definiert das sichere Ausgabe-Trait **`FrameSink`** sowie das Modul **`pixel`** (`ColorMasks`, `pack_rgb`, `unpack_rgb` und slice-basierte RAM-zu-RAM-Blending-Helfer).
  - Kapselt hinter optionalen Cargo-Features **`font`** und **`splash = ["font"]`** die prozedurale Spline-Font und den Bootscreen-Renderer (`BootScreenRenderer`), sodass kleine HAL-Crates (`hal-audio`, `hal-nvram`, `hal-clock`, `hal-framebuf`) die ~7.100 Zeilen Grafik-Assets nicht unnötig mitkompilieren.
- **`ferrum-hal-framebuf` (reiner Hardware-/Surface-HAL, 0 externe Crates):**
  - Hängt ausschließlich von `ferrum-common` ab und kann dadurch sowohl von `ferrum-hal` als auch direkt von `ferrum-hal-gpu` eingebunden werden.
  - Kapselt den validierten linearen Hardware-Framebuffer (`LinearFramebuffer` als `FrameSink`), den Write-Back-RAM-Adapter (`RamSurfaceMut` als `FrameSink`), die Streaming-/Kopier-Primitiven (`*_nt` vs. `*_cached`) sowie die Ring-0-MTRR-Diagnose (`inspect_framebuffer_caching`).
- **`ferrum-hal` (reines Hardware-Dach-Crate):**
  - `crates/hal/src/video/` entfällt vollständig; `ferrum-hal` bündelt nur noch echte Hardware-Subsysteme (`bus`, `framebuf`, `audio`, `gpu`, `nvram`, `clock`) und re-exportiert `pub use ferrum_hal_framebuf as framebuf;`.

### 2.2 Warum und wo `unsafe` komplett verschwindet – und wo ein minimaler `unsafe`-Kern bleibt

| Schicht / Modul | `unsafe`-Status im Zielbild | Technische Begründung |
|---|---|---|
| `ferrum_common::font` & `ferrum_common::splash` | **`#![forbid(unsafe_code)]` möglich (0 `unsafe` in API & Render-Pfade)** | `BootScreenRenderer` arbeitet nur noch auf sicheren Rust-RAM-Slices (`&mut [u32]`, `&[u32]`) und gibt Zeilen über `&mut impl FrameSink` aus. Werden auch die RAM-Blender in `pixel.rs` als sichere Slice-Funktionen angeboten und die Roh-Adress-Rekonstruktion aus `BootAnimState` in einen kleinen Loader-Helper außerhalb von `splash.rs` gelegt, benötigt `splash.rs` kein einziges `unsafe` mehr. |
| Öffentliche Zeichen-API von `LinearFramebuffer` (`write_span`, `fill_span`, `blit_rect_nt`, `fill_rect_nt`, `flush`) | **100 % safe `pub fn`** | Bounds-Clipping gegen `(width, height, stride)` und das 32-Byte-Alignment für `vmovntdq` werden intern garantiert. Aufrufer in Bootloader, Kernel und `SoftPipe` hantieren im laufenden Betrieb nicht mehr mit `*mut u32`. |
| Konstruktion `unsafe fn LinearFramebuffer::from_info(FramebufferInfo)` & interne SIMD-/MSR-Kerne in `ferrum-hal-framebuf` | **Minimaler, gekapselter `unsafe`-Kern (unvermeidbar)** | Rust kann zur Kompilierzeit nicht verifizieren, dass die von UEFI GOP übergebene physische Adresse `fb.base: u64` auf exklusiv gemappten Videospeicher der Größe `stride * height * 4` zeigt. Zudem sind `_mm256_stream_si256` (`vmovntdq`), `_mm_sfence` (`sfence`) und `asm!("rdmsr", ...)` in Rust architekturbedingt `unsafe`. Dieser Vertrag wird **genau einmal** beim Erzeugen von `LinearFramebuffer` geprüft. |

### 2.3 Klare Abgrenzung: Bootloader vs. `hal-framebuf` vs. `hal-gpu` vs. Kernel

1. **Was nicht in `ferrum-hal-framebuf` gehört:**
   - **UEFI-Protokolle:** `locate_gop`, `EFI_GRAPHICS_OUTPUT_PROTOCOL` und `EFI_CONSOLE_CONTROL_PROTOCOL::SetMode` bleiben in [`crates/boot/src/uefi.rs`](../crates/boot/src/uefi.rs).
   - **Paging & `IA32_PAT`:** Das aktive Umschalten des Framebuffers von `UC` auf `WC` über `IA32_PAT PA4 = WC` bleibt in [`crates/kernel/src/mm/paging.rs`](../crates/kernel/src/mm/paging.rs) und [`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs).
   - **3-Plane-GPU-Register, Tiling & Fragment-Shader:** `DisplayPipeState`, `Gen7BatchValidator`, X-/Y-Tiled-Surfaces und `FS_SMOKED_PAPER_GLASS` bleiben in `ferrum-hal-gpu`.
2. **Wo `ferrum-hal-gpu` `ferrum-hal-framebuf` direkt mitnutzt (und wo nicht):**
   - **Direkt nutzbar:** Beim CPU-seitigen Beschreiben einer **linearen `Primary Plane` (`Z = 0`, `BGRX`/`RGBX`)** sowie beim flackerfreien Zeilen-Blit von `SoftwareDisplayPipeA::blit_sprite_panel_ram` in den WC-Framebuffer.
   - **Wichtige Grenze 1 (Linear vs. Tiled):** Sobald echte Intel-Gen7-Hardware (`A1278`/`A1425`) Surfaces im **X-Tiled**- oder **Y-Tiled**-Layout erwartet, dürfen lineare Span-Blitter nicht direkt auf die Tiled-Surface angewendet werden.
   - **Wichtige Grenze 2 (WC-VRAM vs. Write-Back-RAM):** Non-Temporal-Stores (`blit_span_nt` / `vmovntdq`) umgehen den L1/L2-Cache und sind nur für `WC`-gemapptes VRAM optimal. Für normale Write-Back-RAM-Puffer (z. B. Offscreen-Backbuffer oder `SpriteOverlay`-RAM-Puffer, die anschließend von CPU-Shadern gelesen werden) müssen zwingend die gecachten `*_cached`-Routinen bzw. `RamSurfaceMut` genutzt werden.

---

## 3. Schichten- & Klassendiagramm

### 3.1 Crate-Abhängigkeitsgraph (zyklusfrei)

```mermaid
flowchart TD
    subgraph Clients["System-Clients"]
        BOOT["ferrum-boot (UEFI)\nlocate_gop + ConsoleControl\ncommon::splash -> LinearFramebuffer"]
        KERNEL["ferrum-kernel (Ring 0)\nIA32_PAT PA4=WC Paging\nForge Glass UI + Panic Banner"]
    end

    subgraph HAL["Reiner Hardware Abstraction Layer"]
        UMBRELLA["ferrum-hal (Dach-Crate, ohne video/)\nbus::{pci, mmio}\npub use ferrum_hal_framebuf as framebuf"]
        HGPU["ferrum-hal-gpu\n3-Plane State + Gen7 + Shaders\nSoftwareDisplayPipeA (Primary / Sprite / Cursor)"]
        HFB["ferrum-hal-framebuf (NEU)\nLinearFramebuffer (impl FrameSink, WC-VRAM)\nRamSurfaceMut (impl FrameSink, WB-RAM)\ntransfer (*_nt vs *_cached) + mtrr"]
        HAUDIO["ferrum-hal-audio\nIntelHda / Cirrus DMA"]
    end

    subgraph Common["ferrum-common (100% hardwarefrei)"]
        ABI["#[repr(C)] BootInfo, FramebufferInfo, PixelFormat\nTraits: HalPlatform, PciConfigBus, PcmSource, FrameSink"]
        PIXEL["pixel: ColorMasks, pack_rgb, unpack_rgb\nsichere Slice-RAM-Blender (SSE2 / SWAR)"]
        GFX["feature font: Spline-Vektor-Font\nfeature splash: BootScreenRenderer (&mut impl FrameSink)"]
        SYNTH["audio_dt + synth (impl PcmSource)"]
    end

    BOOT --> UMBRELLA
    BOOT --> GFX
    KERNEL --> UMBRELLA
    KERNEL --> GFX
    UMBRELLA --> HFB
    UMBRELLA --> HGPU
    UMBRELLA --> HAUDIO
    HGPU --> HFB
    HGPU --> PIXEL
    HFB --> ABI
    HFB --> PIXEL
    GFX --> ABI
    GFX --> PIXEL
    HAUDIO --> SYNTH
```

### 3.2 `FrameSink`-Vertrag & Surface-Implementierungen

```mermaid
classDiagram
    class FrameSink {
        <<interface in ferrum-common>>
        +width() usize
        +height() usize
        +format() PixelFormat
        +color_masks() ColorMasks
        +write_span(x: usize, y: usize, src: slice_u32)
        +fill_span(x: usize, y: usize, len: usize, packed_px: u32)
        +flush()
    }
    class BootScreenRenderer {
        <<ferrum-common::splash (0 unsafe)>>
        +init_layered(sink: FrameSink, ...)
        +present_full(sink: FrameSink)
        +tick(sink: FrameSink, anim, now_tsc, l1, l2)
        +tick_fade_out(sink: FrameSink, ...)
        +tick_background_through_sprite(sink: FrameSink, ...)
    }
    class LinearFramebuffer {
        <<ferrum-hal-framebuf (WC-VRAM)>>
        -FramebufferInfo info
        -ColorMasks masks
        +from_info(info: FramebufferInfo) Option~LinearFramebuffer~
        +info() FramebufferInfo
        +pack_rgb(r: u8, g: u8, b: u8) u32
        +blit_rect_nt(x, y, src, src_stride, w, h)
        +fill_rect_nt(x, y, w, h, packed_px)
        +restore_from_backbuffer_nt(bb, x, y, w, h)
    }
    class RamSurfaceMut {
        <<ferrum-hal-framebuf (WB-RAM & Host-Tests)>>
        -slice_mut u32 buf
        -usize width
        -usize height
        -usize stride
    }

    BootScreenRenderer ..> FrameSink : Monomorphisierung (0 Overhead)
    FrameSink <|.. LinearFramebuffer : AVX 1.0 vmovntdq + sfence
    FrameSink <|.. RamSurfaceMut : copy_nonoverlapping + slice::fill
```

---

## 4. Geplante Änderungen nach Komponenten

### 4.1 `ferrum-common` (`crates/common`) – `FrameSink`, `pixel`, `font` & `splash`

1. **`crates/common/Cargo.toml`:**
   ```toml
   [features]
   default = []
   font = []
   splash = ["font"]
   ```
2. **`FrameSink`-Trait in [`crates/common/src/lib.rs`](../crates/common/src/lib.rs):**
   ```rust
   /// Hardware-neutrale Ziel-Senke für zeilenweises Ausgeben gerenderter 32-Bit-Pixel-Spans.
   ///
   /// Entkoppelt Software-Renderer (`splash`, Banner, UI) vollständig vom physischen
   /// Framebuffer-Zugriff (`LinearFramebuffer` mit WC-Streaming vs. `RamSurfaceMut` für
   /// Offscreen-RAM und Host-Unit-Tests).
   pub trait FrameSink {
       fn width(&self) -> usize;
       fn height(&self) -> usize;
       fn format(&self) -> PixelFormat;
       fn color_masks(&self) -> ColorMasks;
       fn write_span(&mut self, x: usize, y: usize, src: &[u32]);
       fn fill_span(&mut self, x: usize, y: usize, len: usize, packed_px: u32);
       fn flush(&mut self);
   }
   ```
3. **Neues Modul `crates/common/src/pixel.rs` (Single Source of Truth für Pixel-Arithmetik):**
   - `ColorMasks` (`DEFAULT_BGR`, `from_fb(&FramebufferInfo)`, gerundetes `pack(r, g, b)` und `unpack(px)` für beliebige `PixelFormat::Bitmask`-Kanalmasken).
   - `pack_pixel`, `pack_rgb(&FramebufferInfo, r, g, b)` und `unpack_rgb(&FramebufferInfo, px)`.
   - Sichere Slice-Wrapper um die Ivy-Bridge-sicheren SSE2-/SWAR-RAM-Blender (kein AVX2, kein FMA3, kein SSE4.1, alle Intrinsics intern in `unsafe { ... }` gekapselt):
     - `add_glow_row(dst: &mut [u32], add: &[u32])` & `add_glow_pixel_swar(bg: u32, add_rgb: u32) -> u32`
     - `blend_half_row(dst: &mut [u32], bg: &[u32], fg: &[u32])` (`_mm_avg_epu8` / `pavgb`)
     - `blend_alpha_row(dst: &mut [u32], bg: &[u32], fg: &[u32], alpha: u32)` & `blend_pixel_swar`
     - `blend_premul_argb_over(bg_rgb: (u8, u8, u8), src_argb: u32) -> (u8, u8, u8)` (für Premultiplied-`ARGB8888` auf der `Cursor Plane` und die `256×256`-Crash-Krabbe).
     - `fast_sqrt_f32(x: f32) -> f32` (kapselt `_mm_sqrt_ss` auf `x86_64` mit portablem Fallback).
4. **Verschiebung `crates/hal/src/video/font.rs` → `crates/common/src/font.rs` (`#[cfg(feature = "font")]`):**
   - Unveränderte Übernahme der Spline-Glyphen (inkl. `ϜerrumΩΣ`-Sonderglyphen `U+03DC`, `U+03A9`, `U+03A3` für GOP/GPU) und Q4-Fixpunkt-Tessellierung.
5. **Verschiebung `crates/hal/src/video/splash.rs` → `crates/common/src/splash.rs` (`#[cfg(feature = "splash")]`):**
   - Umstellung aller Render-Methoden (`init_layered`, `present_full`, `tick`, `tick_fade_out`, `tick_background_only`, `tick_background_outside_rect`, `tick_background_through_sprite`, `clear_foreground_once`) von `unsafe fn(..., fb_ptr: *mut u32, stride: usize)` auf sicheres **`pub fn(..., sink: &mut impl FrameSink)`**.
   - Konsequente Nutzung von sicheren Slice-Operationen (`pixel::blend_half_row`, `pixel::blend_alpha_row`, `pixel::add_glow_row`), sodass `splash.rs` mit `#![forbid(unsafe_code)]` kompiliert werden kann (ein `unsafe fn reconstruct_shared_buffers(&BootAnimState, &FramebufferInfo)`-Helfer zur Roh-Adress-Validierung liegt getrennt in `ferrum-hal-framebuf`).
   - Entfernung des ungenutzten Alt-Helpers `draw_crab_sprite_top_left` (laut `AGENTS.md` gibt es im normalen Bootscreen keine Debug-Krabbe oben links mehr).

---

### 4.2 Neues HAL-Crate `ferrum-hal-framebuf` (`crates/hal-framebuf`)

1. **`crates/hal-framebuf/Cargo.toml`:**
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
2. **`crates/hal-framebuf/src/transfer.rs` (Low-Level-Streaming vs. gecachtes RAM):**
   - **Write-Combining-VRAM (`*_nt`):**
     - `blit_span_nt(dst: *mut u32, src: *const u32, len: usize)` (skalarer Prolog bis 32-Byte-Alignment von `dst` zur Vermeidung von `#GP(0)`, 4× entrollter `_mm256_stream_si256`-Loop à 128 B, 8-Pixel-Vektor-Nachlauf, skalarer Epilog).
     - `blit_rect_nt(...)`
     - **Neu:** `fill_span_nt(dst: *mut u32, packed_px: u32, len: usize)` und `fill_rect_nt(...)` (nutzt `_mm256_set1_epi32(packed_px as i32)` + `_mm256_stream_si256`, um einfarbige Flächen und Banner ohne RAM-Scratch-Zeile und ohne Einzelpixel-VRAM-Writes zu streamen).
     - `flush_wc()` (`_mm_sfence`).
   - **Write-Back-RAM (`*_cached`):**
     - `copy_span_cached`, `copy_rect_cached`, `fill_span_cached`, `fill_rect_cached` auf Basis von `copy_nonoverlapping` und `slice::fill` (kein Cache-Bypass).
3. **`crates/hal-framebuf/src/surface.rs` (`LinearFramebuffer` & `RamSurfaceMut`):**
   - **`LinearFramebuffer`:**
     - `pub unsafe fn from_info(info: FramebufferInfo) -> Option<Self>` ist der **einzige** `unsafe`-Eintrittspunkt für den Framebuffer-Zugriff und prüft `info.base != 0`, `width > 0`, `height > 0`, `stride >= width` sowie `height.checked_mul(stride)?.checked_mul(4)? <= info.size`.
     - Implementiert `FrameSink` (mit horizontalem/vertikalem Clipping gegen `width`/`height`, delegiert an `blit_span_nt`, `fill_span_nt`, `flush_wc`).
     - Bietet sichere Methoden `blit_rect_nt`, `fill_rect_nt` und `restore_from_backbuffer_nt(backbuffer: &[u32], x, y, w, h)`.
     - **Zero-VRAM-Read per Design:** Bietet bewusst **keine** Lese-Methoden (`read_pixel`, `as_slice`) auf den VRAM-Zeiger an.
   - **`RamSurfaceMut<'a>`:**
     - Sichere Wrapper-Struktur um `&'a mut [u32]` + Geometrie/Format; implementiert `FrameSink` über gecachte Slice-Operationen für Offscreen-Rendering und Host-Unit-Tests.
4. **`crates/hal-framebuf/src/mtrr.rs`:**
   - Übernimmt `MtrrMemType`, `FramebufferCacheInfo` und `inspect_framebuffer_caching` (`CPUID.01H:EDX[12]` + `IA32_MTRR_*` per `RDMSR` unter UEFI & Bare-Metal, `None` unter Host-Tests).

---

### 4.3 `ferrum-hal` (`crates/hal`) & `ferrum-hal-gpu` (`crates/hal-gpu`)

1. **`crates/hal`:**
   - Löschen von `crates/hal/src/video/{mod.rs,font.rs,splash.rs}`.
   - Feste Einbindung `ferrum-hal-framebuf = { path = "../hal-framebuf" }` und Re-Export `pub use ferrum_hal_framebuf as framebuf;` in [`crates/hal/src/lib.rs`](../crates/hal/src/lib.rs).
2. **`crates/hal-gpu`:**
   - Ergänzt `ferrum-hal-framebuf = { path = "../hal-framebuf" }` in [`crates/hal-gpu/Cargo.toml`](../crates/hal-gpu/Cargo.toml).
   - In [`crates/hal-gpu/src/softpipe.rs`](../crates/hal-gpu/src/softpipe.rs):
     - Entfernt die lokalen Duplikate `pack_rgb`, `unpack_rgb` und `blend_premul_argb_over` zugunsten der Re-Exports aus `ferrum_hal_framebuf` / `ferrum_common::pixel`.
     - Stellt `SoftwareDisplayPipeA::blit_sprite_panel_ram` von `core::ptr::copy_nonoverlapping` auf `LinearFramebuffer::write_span` + abschließendes `flush()` (`blit_span_nt` + `flush_wc`) um.
   - In [`crates/hal-gpu/src/shaders.rs`](../crates/hal-gpu/src/shaders.rs):
     - Ersetzt `unpack_bb_rgb` durch `ferrum_common::pixel::unpack_rgb(fb, px)`, sodass das 16-%-Rauchglas-Durchscheinen auch bei `PixelFormat::Bitmask` exakt skaliert.

---

### 4.4 `ferrum-boot` (`crates/boot`) & `ferrum-kernel` (`crates/kernel`)

1. **`ferrum-boot`:**
   - Aktiviert `ferrum-common = { path = "../common", features = ["splash"] }`.
   - Bereinigt die redundanten Maskenfelder `red_mask`, `green_mask`, `blue_mask` auf `GopFramebuffer` in [`crates/boot/src/uefi.rs`](../crates/boot/src/uefi.rs) (bereits in `gop.info` enthalten).
   - Konstruiert in `run_gop_bootscreen` ([`crates/boot/src/main.rs`](../crates/boot/src/main.rs)) einmalig `LinearFramebuffer::from_info(gop.info)` und übergibt `&mut fb_sink` sicher an `BootScreenRenderer`.
2. **`ferrum-kernel`:**
   - Aktiviert `ferrum-common = { path = "../common", features = ["splash"] }`.
   - [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs), [`crates/kernel/src/graphics/header.rs`](../crates/kernel/src/graphics/header.rs) und [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs) nutzen `ferrum_common::{font, splash}` sowie `ferrum_hal::framebuf::{LinearFramebuffer, pack_rgb, blit_span_nt, flush_wc, inspect_framebuffer_caching}`.
   - [`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs):
     - Entfernt die lokale `pack_rgb`/`pack_channel`-Implementierung.
     - Ersetzt die skalaren Einzelpixel-Schleifen in `clear_banner_band` und für die farbige Trennlinie durch `LinearFramebuffer::fill_rect_nt` + `flush()`.
     - Restauriert in `tint_central_crab` den Hintergrund aus `ctx.backbuffer_addr` per `restore_from_backbuffer_nt` und liest den Hintergrund für halbtransparente Krabben-Randpixel bei `ctx.backbuffer_addr != 0` ausschließlich aus dem **RAM-Backbuffer** (**0 VRAM-Reads**).

---

### 4.5 Workspace, Build/CI & Dokumentations-Nachführung

1. **[`Cargo.toml`](../Cargo.toml) & [`Makefile`](../Makefile):**
   - `"crates/hal-framebuf"` in `[workspace].members` aufnehmen.
   - `Makefile`-Ziele `test`, `check` und `clippy` um `-p ferrum-hal-framebuf` sowie `-p ferrum-common --features splash` ergänzen (hält [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) automatisch im Gleichlauf).
   - Featurelosen Host-Clippy-Lauf (`cargo clippy -p ferrum-common -p ferrum-kernel -- -D warnings`) weiterhin warnungsfrei halten.
2. **Pflicht-Anpassung der Architektur- & Projekt-Dokumentation bei Umsetzung:**
   - **[`docs/architecture.md`](architecture.md):**
     - Workspace-Diagramm und Crate-Tabelle um `crates/hal-framebuf` erweitern (`LinearFramebuffer`, `FrameSink`-Implementierung, WC-Streaming vs. WB-RAM, MTRR-Diagnose).
     - `crates/common`-Eintrag um `FrameSink`, `pixel` sowie die hardwarefreien Features `font` und `splash` ergänzen.
     - `crates/hal` (Entfall von `video/`) und `crates/hal-gpu` (Nutzung von `ferrum-hal-framebuf` für lineares `Primary Plane` & `SoftPipe`) aktualisieren.
   - **[`AGENTS.md`](../AGENTS.md):**
     - Verweise auf die bisherigen Modulpfade `crates/hal/src/video/{font.rs,splash.rs}` bzw. `ferrum_hal::video::font` auf `ferrum_common::{font, splash}` und `ferrum-hal-framebuf` aktualisieren.

---

## 5. Verifikationsplan bei späterer Umsetzung

1. **Host-Unit-Tests (`make test`):**
   - `ferrum-common` (`--features splash`): Roundtrip-Tests für `ColorMasks`/`pack_rgb`/`unpack_rgb` (`Rgb`, `Bgr`, diverse `Bitmask`-Layouts wie RGB565/BGRX101010), SSE2-/SWAR-/Premul-Alpha-Blender sowie ein **Headless-Bootscreen-Render-Test** (`BootScreenRenderer::init` + `tick` gegen `RamSurfaceMut`).
   - `ferrum-hal-framebuf`: Alle Ziel-Alignments (`0..16`) und Span-Längen (`0..=129`) für `blit_span_nt` und `fill_span_nt`, Bounds-Clipping von `LinearFramebuffer` an allen vier Bildrändern.
2. **Formatierung, Host-/Bare-Metal-Clippy & Release-ESP (`make check && make clippy && make esp-release`):**
   - Prüft Host-Targets, featurelosen Kernel-Host-Lauf, `x86_64-unknown-none-ivy.json` (`A1278`, `A1425`), `x86_64-unknown-none-broadwell.json` (`A1502`) und `x86_64-unknown-uefi-avx.json` (`BOOTX64.EFI`) sowie Synchronität von `target/esp/EFI/BOOT/`.
3. **QEMU/OVMF (`make run`) & echte MacBook-Hardware (separater `FERRUMOS`-USB-Stick via `./scripts/update-usb-efi.sh`):**
   - Visuelle Kontrolle von Bootscreen, Kernel-Handoff, Forge-Glass-Slide-In (`blit_sprite_panel_ram`), 10-Hz-Footer, pulsierendem Cursor und den Fault-Tests (`F8`, `F9`, `Del`).
   - Hardware-Gegentest auf **A1278** / **A1425** (Ivy Bridge, strikt AVX 1.0 + SSE2 ohne `#UD`) und **A1502** (Broadwell Retina).
