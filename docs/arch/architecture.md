# Architektur-Überblick (ϜerrumΩΣ)

Dieses Dokument beschreibt den aktuellen Gesamtaufbau von **ϜerrumΩΣ** (`v0.6.0`-Entwicklungszweig auf `dev`, Milestones **M1–M4** inkl.
Dual-EFI/`A1181` sowie **M5 Phase 1 & 2** umgesetzt; Roadmap bis **v1.0** in [`roadmap.md`](../roadmap.md)).

## Leitprinzipien & Systeminvarianten

- **Striktes `#![no_std]` & minimale Angriffsfläche:** Der gesamte Runtime-Stack vom UEFI-Einstieg bis zum Bare-Metal-Kernel kommt ohne `std` und im
  Speichersubsystem (`mm/`) komplett ohne externe Fremd-Crates aus. Hardwarefreie Algorithmen (`pixel`, `font`, `splash`, `synth`, `audio_dt`, `kimg`)
  sind strikt vom physischen Bus-/VRAM-/MMIO-Zugriff getrennt (`#![forbid(unsafe_code)]` im Splash-Renderer).
- **Zero-VRAM-Read & Dual-ISA-Streaming:** Weder Bootloader noch Kernel lesen jemals aus dem langsamen `UC`/`WC`-Video-RAM. Alle Restaurationen und
  Überblendungen erfolgen im gecachten `WB`-RAM (`RamSurfaceMut`, `ROW_SCRATCH_BUF`) und werden anschließend per Non-Temporal-Stores (`vmovntdq` mit
  AVX 1.0 bzw. `movntdq` mit 128-Bit-SSE2 auf Core 2 Duo / `i686`) über `LinearFramebuffer` in den Framebuffer gestreamt.
- **Kein ungeschütztes AVX / kein SSE4.1 / kein AVX2 im gemeinsamen Pfad:** `ferrum-boot` startet als reines SSE2-Binary und schaltet `CR4.OSXSAVE` +
  `XCR0` erst nach positiver `CPUID`-Prüfung (`XSAVE + AVX`) frei. Die vier Kernel-Images werden jeweils exakt für die Mikroarchitektur ihres
  MacBook-Modells übersetzt.
- **Zyklusfreie HAL-Schichtung:** Spezialisierte HAL-Crates (`ferrum-hal-audio`, `ferrum-hal-framebuf`, `ferrum-hal-gpu`, `ferrum-hal-nvram`,
  `ferrum-hal-clock`) hängen nach unten ausschließlich von `ferrum-common` (bzw. `ferrum-hal-gpu` optional von `ferrum-hal-framebuf`) ab. `ferrum-hal`
  fungiert als schlankes Dach-Crate mit Feature-Profilen (`hw-a1181` … `hw-a1502`, `hw-all`).

---

## Cargo-Workspace & Crate-Topologie (9 Crates)

```mermaid
flowchart TD
    BOOT["ferrum-boot\nDual-EFI: BOOTX64.EFI + BOOTIA32.EFI\n(hw-all, nvram-read, clock, splash)"]
    KERN["ferrum-kernel\n4× ELF64 / FRLZ4K: kernel.a1181..a1502\n(target-a*, nvram-write, nvram-geo, clock, splash)"]
    HAL["ferrum-hal\nDach-Crate & Bus-Primitiven\n(PCI 0xCF8/0xCFC, MmioRegion, Cache-Flush)"]
    AUDIO["ferrum-hal-audio\nHDA-Transport & Codec-Strategien\n(intel-hda | cirrus | realtek)"]
    GPU["ferrum-hal-gpu\n3-Plane-Display-HAL & Shader\n(softpipe | intel-gen7 | virtio-gpu)"]
    FB["ferrum-hal-framebuf\nLinearFramebuffer & RamSurfaceMut\n(Dual-ISA WC-Streaming, MTRR)"]
    NVRAM["ferrum-hal-nvram\n5-Byte-EFI-NVRAM-HAL\n(read | write | geo/h3o)"]
    CLOCK["ferrum-hal-clock\nCMOS-RTC (UTC) & NOAA-Solar\n(libm, SolarRamCache)"]
    COMMON["ferrum-common\nABI v7 (BootInfo, 400 B), FrameSink, HalPlatform\nkimg (LZ4+CRC32), pixel, font, splash, synth, audio_dt"]

    BOOT --> HAL
    BOOT --> COMMON
    KERN --> HAL
    KERN --> COMMON
    HAL --> AUDIO
    HAL --> GPU
    HAL --> FB
    HAL --> NVRAM
    HAL --> CLOCK
    HAL --> COMMON
    GPU --> FB
    GPU --> COMMON
    AUDIO --> COMMON
    FB --> COMMON
    NVRAM --> COMMON
```

| Crate | Verantwortung & Kernmodule | Features / Profile | Ziel-Plattform |
|---|---|---|---|
| `crates/common` | ABI-stabiler Handoff-Vertrag (`BootInfo` `400 B`, ABI **v7**, `#[repr(C)]` ohne `usize`/`Option`), Basis-Traits (`FrameSink`, `HalPlatform`, `PciConfigBus`, `PcmSource`), LZ4/CRC32-Entpacker (`kimg`), Pixel-/SWAR-/SSE2-Blender (`pixel`), prozedurale Bézier-Spline-Font (`font`), `#![forbid(unsafe_code)]`-Bootscreen (`splash`) und DDSP-Stufe-A-Synthese (`synth`, `audio_dt`) | `font`, `splash` | Host & Bare-Metal |
| `crates/hal` | HAL-Dach-Crate: x86-PCI-Konfigurationsbus (`bus::pci::X86PortPciBus`), typisierte `MmioRegion`, Cache-/Fence-Primitiven sowie Bündelung der Sub-HALs in modellspezifische Hardware-Profile | `hw-a1181`, `hw-a1278`, `hw-a1425`, `hw-a1502`, `hw-all`, `gpu-*`, `nvram-*`, `clock` | Host & Bare-Metal |
| `crates/hal-framebuf` | Physischer 32-Bit-Framebuffer (`LinearFramebuffer`, **0 VRAM-Read-Methoden**), gecachte Offscreen-Oberfläche (`RamSurfaceMut`), Dual-ISA-Non-Temporal-Streaming (`blit_span_nt`, `fill_span_nt`, `flush_wc` mit AVX 1.0 + SSE2-Fallback), Backbuffer-Rekonstruktion und `IA32_MTRR`-Inspektion (`mtrr`) | — | Host & Bare-Metal |
| `crates/hal-gpu` | 3-Plane-Display-Architektur (`Primary`, `SpriteOverlay` mit Source-Color-Keying, `Cursor` `256×256` Premultiplied `ARGB8888`), `SoftwareDisplayPipeA`-Scanout-Compositor, `LightingRig` (Tageslicht-/Nacht-Shader, `MagneticSpringDamper`, Smoked-Paper-Glass & 3D-Acryl-Impasto) sowie Intel-Gen7-PRM-Register & `Gen7BatchValidator` | `softpipe`, `intel-gen7`, `virtio-gpu` | Host & Bare-Metal |
| `crates/hal-audio` | PCI-/CORB-/RIRB-/Ring-DMA-Transport (`transport.rs`, inkl. `AZX_DCAPS_CORBRP_SELF_CLEAR` für Nvidia `MCP79` und `ensure_pci_mmio_ready` nach `ExitBootServices`) mit heapfreiem Strategy-Pattern (`AudioChipStrategy`) und deduplizierten Widget-/GPIO-Helfern (`strategy/mod.rs`) | `intel-hda`, `cirrus`, `realtek` | Host & Bare-Metal |
| `crates/hal-nvram` | Streng Read/Write-getrennte Umsetzung der 5-Byte-NVRAM-Spec ([`NVRAM_SPEC.md`](../spec/NVRAM_SPEC.md), GUID `a4197816-…`): `BootConfig` (`1 B`, Chime + log. Bootzeit mit 2-Stufen-Wear-Leveling), `ChimeVolume` (`1 B`, Mute + Gain `Q15`) und `GeoPosition` (`3 B` LE, H3 Resolution 6 via `h3o`) | `default` (Read-Only), `write`, `geo` | Host & Bare-Metal |
| `crates/hal-clock` | Echtzeituhr über `CMOS RTC` (`Ports 0x70/0x71`, BCD/Binär-Dekodierung in UTC, Wochentagsberechnung) und astronomischer NOAA-Sonnenstandsrechner (`SolarDayState`, `SolarRamCache`) für automatisches Tag-/Nacht-Lighting | — | Host & Bare-Metal |
| `crates/boot` | Dual-EFI-Bootloader: SMBIOS-Modellerkennung, GOP- & Apple-`UGA`-Framebuffer, `EFI_CONSOLE_CONTROL_PROTOCOL`, `RDTSC`-Kalibrierung, NVRAM-Read, Ring-DMA-Chime-Start, `<Modell>-<Timestamp>-boot.log`, LZ4-Kernel-Entpackung, ELF64-Loader, `ExitBootServices` und 32→64-Bit-Long-Mode-Trampolin (`trampoline32.rs`) | nutzt `hw-all`, `nvram-read`, `clock`, `splash` | `x86_64-unknown-uefi-sse2` & `i686-unknown-uefi-sse2` |
| `crates/kernel` | Eigenständiger Bare-Metal-Kernel (`0x0400_0000`): `arch/` (GDT, TSS mit `IST1`, 256-Gate-IDT, Exceptions `0..=31`), `mm/` (Zoned Binary Buddy `MAX_ORDER=12`, 4-Level-Paging `PAT-WC` & `W^X`, SLUB-Heap), `tty/` (Heap-Scrollback `VecDeque<String>`, `LineDiscipline`, `VtParser`), „Forge Glass“-HUD (`JetBrains Mono` `RG8Unorm`-Atlas), 2-Plane-Crash-Screen (`panic.rs`) und `COM1`-Diagnose-Shell | `target-a1181`, `target-a1278`, `target-a1425`, `target-a1502` | `x86_64-unknown-none-{core2,ivy,broadwell}` |

Zusätzlich enthält `tools/audio-ddsp/` die Host-seitige Python-Offline-Toolchain (Differentiable DSP / Multi-Scale-STFT-Optimierung und Rust-Codegen)
für die kompakten Echtzeit-Synthese-Parameter in `ferrum_common::audio_dt`.

---

## Dual-EFI, Modellspezifische Kernel & Build-Matrix

Ein einziger GPT/FAT32-USB-Stick (`scripts/make-usb-img.sh`, Partition `1` mit `esp`-Flag, Apple-Volume-Icon `.VolumeIcon.icns` inkl.
Legacy-`it32`/`t8mk`-PackBits-RLE und `.disk_label`/`_2x`) bootet sowohl 32-Bit- als auch 64-Bit-Apple-EFIs und lädt automatisch den zum SMBIOS-Modell
passenden, LZ4-komprimierten 64-Bit-Kernel (`FRLZ4K\0\x01`-Container mit Raw-LZ4 + IEEE-CRC-32 via `scripts/pack-kernel.py`):

| Artefakt auf `ESP` (`EFI/BOOT/`) | Rust-Target-Spec (`targets/`) | ISA-Profil & CPU-Schutz | Hardware- & Audio-/GPU-Profil | Zielgeräte |
|---|---|---|---|---|
| `BOOTX64.EFI` (`ferrumOs.efi64`) | `x86_64-unknown-uefi-sse2.json` | Basis SSE2 + dynamischer AVX-1.0-Dispatch nach `CPUID` (`OSXSAVE` + `XCR0=0x7`) | `hw-all`, GOP + UGA, Read-Only-NVRAM | Alle 64-Bit-EFI-Macs (`A1278`–`A1708`, `MacBook5,2`) & OVMF64 |
| `BOOTIA32.EFI` (`ferrumOs.efi32`) | `i686-unknown-uefi-sse2.json` | Rein 32-Bit SSE2 + `trampoline32.rs` (`24 KiB` 2-MiB-Identity-Map `0..4 GiB` → Long Mode) | `hw-all`, GOP + Apple-UGA, Preload von `GeoPosition` (`geo_raw`) | 32-Bit-EFI-MacBooks (`A1181`: `MacBook2,1` / `3,1`-Ära) & OVMF32 |
| `kernel.a1181` | `x86_64-unknown-none-core2.json` | Core 2 Duo: SSE2/SSSE3, **kein AVX, kein SSE4.1** | `target-a1181`: `realtek` (`MCP79` `10DE:0AC0` + `ALC885`/`889A` + `CORBRP_SELF_CLEAR`), `softpipe` | MacBook 13" Polycarbonate (`A1181`, auf `MacBook5,2` mit `2,0 s` / `101 fps` verifiziert) |
| `kernel.a1278` | `x86_64-unknown-none-ivy.json` | Sandy/Ivy Bridge: AVX 1.0, **kein AVX2/FMA3/SSE4.1-Zwang** | `target-a1278`: `intel-hda` (`CS4206`/`4207` + QEMU `ICH9`), `softpipe`, `intel-gen7`, `virtio-gpu` | MacBook Pro 13" Unibody (`A1278`, Primär-Target v1.0) & QEMU/OVMF |
| `kernel.a1425` | `x86_64-unknown-none-ivy.json` | Ivy Bridge: AVX 1.0, Retina-Puffer (`2560×1600`) | `target-a1425`: `intel-hda` (`CS4206`/`4207`), `softpipe`, `intel-gen7` | MacBook Pro 13" Retina (`A1425`, Late 2012 / Early 2013) |
| `kernel.a1502` | `x86_64-unknown-none-broadwell.json` | Haswell/Broadwell: AVX2 + FMA3, Retina-Puffer, VT-d-DMA-Schutz | `target-a1502`: `cirrus` (`CS4208` + LP-PCH/GPIO0 + `EFI_PCI_IO_PROTOCOL`), `softpipe` | MacBook Pro 13" Retina (`A1502`, Late 2013 – Early 2015) |

---

## ABI-Handoff (`BootInfo` v7) & End-to-End-Boot-Pipeline

Da `BOOTIA32.EFI` im 32-Bit-Protected-Mode läuft, aber einen 64-Bit-`ELF64`-Kernel startet, verwendet `ferrum-common` für alle Handoff-Strukturen
feste `u64`/`u32`/`u16`/`u8`-Breiten ohne `usize` und ohne Rust-`Option`. Ein `const`-Assert garantiert zur Compile-Zeit exakt **`400 Bytes`** für
`BootInfo` (`FERRUM_BOOT_ABI_VERSION = 7`, `FramebufferInfo = 48 B`, `BootAnimState = 96 B`, `AudioHandoffState = 88 B`, `NvramBootHandoff = 16 B`).

```text
Apple EFI 1.10 (64-Bit / 32-Bit) oder QEMU/OVMF
  └─► ferrum-boot (BOOTX64.EFI / BOOTIA32.EFI)
        ├─► CPU-Prolog: SSE2 frei, CPUID-Check → AVX (XCR0=0x7) optional aktivieren
        ├─► Konsole & Eingabe: Poll auf Esc (Textmodus) bzw. F8/F9/Del (Fault-Tests)
        │     └─► Grafikmodus: EFI_CONSOLE_CONTROL::SetMode(Graphics), Cursor aus, GOP (Fallback: Apple UGA)
        ├─► Plattform-Discovery: SMBIOS → HardwareTarget, ACPI RSDP, RDTSC-Kalibrierung
        ├─► NVRAM (Read-Only): BootConfig (Chime + erwartete Bootdauer) & ChimeVolume (+ geo_raw auf IA32)
        ├─► Audio-Start (Phase A): HDA-PCI-Scan, Codec-Init, 4×500-ms-Ring-DMA starten (D.T.-Synth)
        ├─► Bootscreen Phase A: Backbuffer + Parallax-Sprites (Zahnrad/Krabbe) im RAM, gestaffelter Layer-Fade-In
        ├─► Kernel laden: EFI/BOOT/kernel.<modell> lesen → FRLZ4K (LZ4 + CRC-32) entpacken → ELF64 @ 0x0400_0000
        ├─► Offline-Diagnose: <Modell>-<YYYYMMDD-HHMMSS>-boot.log auf ESP schreiben (vor ExitBootServices!)
        ├─► ExitBootServices(): finale UEFI-Memory-Map sichern (auf IA32: 24-KiB-Identity-Map → 64-Bit Long Mode)
        └─► Sprung nach _kernel_start(&BootInfo)
              ├─► ASM-Prolog: cli, Wechsel auf 64-KiB-Kernel-Stack (geschützt durch __stack_guard_page)
              ├─► Frühe Diagnose & Schutz: COM1-Sofort-Byte, BootInfo-ABI-v7-Check, CrashContext, GDT + TSS (IST1) + IDT
              ├─► Bootscreen Phase B + Audio-Handoff: nahtlose RDTSC-Weiterführung (last_t) & PCI-MMIO-Reaktivierung (A1278)
              ├─► mm::init() (Bootstep 7):
              │     ├─► Zoned Binary Buddy (ZoneDma32 < 4 GiB, ZoneNormal >= 4 GiB, Orders 0..=12 bis 16 MiB)
              │     ├─► Eigene 4-Level-PageTables (CR3): W^X (CR0.WP + EFER.NXE), Null-/Stack-Guard, GOP = IA32_PAT WC
              │     └─► SLUB-Kernel-Heap (#[global_allocator]: 11 Klassen 8..2048 B + Direct-Buddy) & Alloc-Selbsttest
              ├─► Phase-C-Heap-Migration: GlyphAtlas (512 KiB / 2 MiB), SPRITE_OVERLAY_BUF (3,38 / 13,5 MiB) &
              │     FOOTER_BAND_BUF in ZoneNormal allozieren; JetBrains Mono Regular & Bold mit Audio-Pump backen
              ├─► NVRAM-Kernel-Commit & Solar-Init: GeoPosition (H3 Res 6) lesen, CMOS-RTC (UTC) → NOAA-Tag/Nacht-Rig,
              │     gemessene Bootdauer mit 2-Stufen-Wear-Leveling einmalig in BootConfig zurückschreiben
              └─► Phase C („Forge Glass“-HUD & 120-Hz-RDTSC-Hauptloop):
                    ├─► Magnetischer Slide-In des Smoked-Paper-Glass-Panels (Header-Pills + System/Memory-Split-Cards)
                    ├─► One-Shot-Ausklang & sauberer Stop des Boot-Chimes, 10-Hz-Live-Footer (Bootzeit, µs, FPS, RAM, Solar)
                    └─► Interaktiver Rex-TTY-Server (512 Zeilen Heap-Scrollback, 64er History) & COM1-Diagnose-Shell
```

*(Nächste Ausbaustufen gemäß [`roadmap.md`](../roadmap.md) & [`planning/M5.md`](../planning/M5.md): **M5 Phase 3–5** mit lokaler Zeitzone/DST,
`#![no_std]`-ACPI-Parser + `EfiACPIReclaimMemory`-Reclaim, 8259-PIC-Abschaltung, Local APIC / I/O-APIC und HPET-kalibriertem `1000-Hz`-Timer; danach
**M6–M14** mit PCI/USB-HID-Tastatur, AHCI/GPT/FAT32 und Vollbild-Nerd-Font-Terminal + `uutils`-orientierter Shell.)*

---

## Speicherarchitektur, Paging & `.bss`-Diät (M4 + M5 Phase 2)

Das Speichersubsystem (`crates/kernel/src/mm/`) kombiniert drei eng verzahnte Schichten ohne externe Abhängigkeiten:

1. **Physischer Zoned Binary Buddy (`mm/buddy.rs`):**
   - **`ZoneDma32` (`64 KiB .. 4 GiB`):** Reserviert für 32-Bit-PCI-DMA und automatischer Fallback auf Maschinen mit `< 4 GiB` RAM (z. B. QEMU
     `-m 512M`).
   - **`ZoneNormal` (`4 GiB .. 64 GiB`):** Bevorzugte Zone (`ZonePolicy::NormalPreferred`) für SLUB-Slabs, Seitentabellen und große
     Grafik-Offscreen-Puffer auf 8-/16-GiB-MacBooks.
   - **Orders `0..=12` (`4 KiB .. 16 MiB`):** Ermöglicht zusammenhängende `13,51-MiB`-Retina-Sprite-Planes (`2432×1456×4 B`, Order `12`) ohne
     Überschreitung der 4-GiB-Zonengrenze (`DMA32_LIMIT_PFN` ist glatt durch `4096` teilbar).
   - **$O(1)$-Coalescing & Exclusions:** Eine kompakte State-Bitmap (`1 Bit / PFN` nur für freie Block-Köpfe) plus `FreeBlockHeader`
     (`magic = 0xB0DD`, `zone`, `order`) verhindert fehlerhaftes Verschmelzen. Kernel-Segmente, `BootInfo`, Memory-Map, Splash-Backbuffer/Sprites,
     SMBIOS und HDA-DMA-Ringe (inkl. `EfiBootServicesData`-VT-d-Puffer auf `A1502`) werden beim Aufbau strikt ausgespart.
2. **4-Level-Paging & Hardware-Härtung (`mm/paging.rs`):**
   - Dynamische `MAXPHYADDR`-Erkennung per `CPUID` (`36 Bit` auf Ivy Bridge `A1278`/`A1425`, `39 Bit` auf Broadwell `A1502`).
   - Strikte **`W^X`-Trennung** über Linker-Symbole aus `crates/kernel/kernel.ld` (`.text` = `RX`, `.rodata` = `RO + NX`, `.data`/`.bss` = `RW + NX`)
     mit erzwungenem `CR0.WP = 1` und `IA32_EFER.NXE = 1`.
   - **Guard-Pages:** Physische Seite `0` (`0x0..0x1000`, Null-Pointer-Falle) sowie `__stack_guard_page` unmittelbar unter dem 64-KiB-Kernel-Stack
     bleiben ungemappt und lösen deterministisch `#PF` aus (`IST1` fängt Folgefehler ab).
   - **`IA32_PAT` Write-Combining (`PA4 = WC`):** Mappt den GOP-/UGA-Framebuffer von `UC` auf `WC` um, sodass Non-Temporal-Stores über die
     Write-Combining-Line-Fill-Buffer der CPU mit maximalem Bus-Durchsatz gebündelt werden.
3. **SLUB-Kernel-Heap (`mm/slub.rs`, `#[global_allocator]`):**
   - **11 Größenklassen** (`8, 16, 32, 64, 96, 128, 192, 256, 512, 1024, 2048 B`), komplett **headerfrei** in $O(1)$ über Intrusive-Freelist pro
     4-KiB-Slab-Frame + Seiten-Metadaten-Lookup; Anforderungen `> 2048 B` gehen direkt an den Buddy-Allocator.
   - **`.bss`-Schrumpfung auf `~370 KiB`:** Durch die Heap-Auslagerung von `SPRITE_OVERLAY_BUF`, `FOOTER_BAND_BUF`, `GLYPH_ATLAS` (`Vec<[u8; 2]>` +
     `BTreeMap`) sowie des 512-Zeilen-TTY-Scrollbacks (`VecDeque<String>`) und der 64er `LineDiscipline`-History schrumpfte `.bss` auf allen vier
     Ziel-Kernels um **92–98 %**. Bewusst statisch in `.bss` verbleibt `CURSOR_PLANE_BUF` (`256 KiB`, 16-KiB-aligned) für den garantiert lock- und
     heap-freien Exception-/Crash-Pfad.
   - **Minimaler RAM-Bedarf:** Netto `~18–22 MiB` auf Non-Retina (empfohlen `>= 512 MiB`) bzw. `~65–80 MiB` auf Retina (empfohlen `>= 1 GiB`).

---

## 3-Plane-Display-Pipeline („Forge Glass“) & Crash-Diagnose

Um CPU-Hintergrundanimationen und UI-/Terminal-Rendering sauber zu entkoppeln (und ab M12/v1.0+ direkt auf die Hardware-Display-Planes der Intel-GPUs
abzubilden), arbeitet die Grafik-Pipeline strikt nach einem **3-Plane-Modell pro Display-Pipe**:

1. **`Primary Plane` (`XRGB8888`, Hintergrund):** Trägt während Phase A/B den prozeduralen GOP-Bootscreen (Radialverlauf, PCB-Leiterbahnen, animierte
   Energie-Swirls, zweischichtiges Parallax-Logo Zahnrad + Krabbe, Spline-Markenname `ϜerrumΩΣ` mit Zone-3-Glow-Cache, Retina-2×2-Upscaling ab
   `height >= 1200`).
2. **`Sprite / Overlay Plane` (`XRGB8888` + Source-Color-Keying `SPRITE_DEFAULT_COLOR_KEY`):** Nimmt in Phase C das physikalisch gedämpft einrastende
   (`MagneticSpringDamper`) „Smoked Paper Glass“-HUD auf: Header-Pills, System-/Memory-KPI-Split-Cards und den 10-Hz-Telemetrie-Footer. Die
   Textausgabe nutzt echte **JetBrains Mono Regular & Bold** Vektorkonturen aus einem 2-Kanal-`RG8Unorm`-Atlas (`R8` = 4×4-SSAA-Coverage, `G8` =
   Acryl-Meniskus-Höhenfeld für plastisches 3D-Impasto-Shading unter dem tageszeitabhängigen `LightingRig`). *Hardware-Invariante:* Da `A1278` (Gen
   6/7), `A1425` (Gen 7) und `A1502` (Gen 7.5/8) pro Pipe nur **1 Sprite-Plane ohne Per-Pixel-Alpha** besitzen (erst `A1708` Gen 9+ hat Universal
   Planes mit `ARGB8888`), nutzt die Architektur Source-Color-Keying für transparente Fugen und RAM-Backbuffer-Compositing für Halbtransparenz.
3. **`Cursor Plane` (`64×64` .. `256×256`, Premultiplied `ARGB8888`):** Unterstützt auf allen Haupt-Targets echtes Per-Pixel-Alpha inkl. additiver
   Glow-Ränder (`render_ember_cursor_argb` im Normalbetrieb).
4. **2-Plane-Exception- & Panic-Modus (`crates/kernel/src/panic.rs`):** Tritt eine CPU-Exception (`0..=31`, `#DF` über `IST1`) oder ein `panic!` auf,
   stoppt der Handler sofort Audio-DMA, blendet das Sprite-Overlay aus, färbt die **zentrale Krabbe** helligkeitserhaltend nach Schweregrad ein
   (**rostfarben** = Normalbetrieb, **blau** = Diagnose/`#BP`, **gelb** = Warnung/`panic!`, **lila** = kritisch wie `#PF`/`#GP`/`#DF`), rendert im
   unteren Drittel ein großes Spline-Fehlerbanner (`GP FAULT`, `PF PAGE FAULT` inkl. `CR2` & Guard-Page-Diagnose) ohne jeden VRAM-Read und gibt einen
   vollständigen Register-/Stack-Dump über `COM1` (`0x3F8`) aus.

---

## Audio-, NVRAM- & Clock-Subsystem

- **Echtzeit-Synthese & HDA-Streaming (`ferrum_common::audio_dt` + `ferrum-hal-audio`):** Der Boot-Chime wird zur Laufzeit prozedural synthetisiert
  (DDSP-optimierte Stufe-A-Biquad-/Harmonik-Modelle, 48 kHz, 16-Bit Stereo) und über einen 4×500-ms-Ringpuffer per PCI-Bus-Master-DMA ausgegeben. Beim
  Übergang über `ExitBootServices()` übergibt `AudioHandoffState` den laufenden Ring-Index samt `volume_q15` nahtlos an den Kernel, wo
  `ensure_pci_mmio_ready()` etwaige Apple-EFI-Resets (`MSE`/`BME`/`D3hot` auf `A1278`) minimal-invasiv repariert und den Song als **One-Shot** sauber
  zu Ende spielt.
- **5-Byte-NVRAM-Architektur (`ferrum-hal-nvram`, [`NVRAM_SPEC.md`](../spec/NVRAM_SPEC.md)):** Speichert unter `a4197816-64ad-4d16-b3aa-c177894e8021`
  (`NV|BS|RT = 0x07`) lediglich `BootConfig` (`1 B`), `ChimeVolume` (`1 B`) und `GeoPosition` (`3 B` H3 Res 6). Der Bootloader besitzt per
  Cargo-Feature keinen Schreibcode (`nvram-read`) und prüft vor `QueryVariableInfo` strikt `revision >= 0x0002_0000 && header_size >= 136` (Apple EFI
  1.10 meldet `0x0001000A`). Nur der Kernel (`nvram-write`, `nvram-geo`) aktualisiert die logarithmisch quantisierte Bootdauer – geschützt durch eine
  **2-Stufen-Hysterese** (`old_q == 0` oder `|old_q - new_q| >= 2`) gegen Flash-Wear.
- **CMOS-RTC & Astronomisches Tageslicht (`ferrum-hal-clock`):** Liest das UTC-Datum aus der CMOS-RTC (`0x70`/`0x71`), dekodiert die H3-Zelle aus
  `GeoPosition` (z. B. Hamburg, Berlin, München) in Breiten-/Längengrad und berechnet über das NOAA-Modell Sonnenauf- und -untergang
  (`SolarRamCache`), womit das `LightingRig` des „Forge Glass“-HUDs sowie das prozedurale Sonnen-/Mond-Icon im Footer automatisch zwischen Tag- und
  Nachtstimmung wechseln.

---

## Multi-Target-Entkopplung & Verifikationsmatrix

- **Modellspezifische Kompilierung statt Laufzeit-Bloat:** Während `ferrum-boot` (`hw-all`) alle Codecs und Display-Pfade zur Hardware-Erkennung
  mitbringt, bindet jeder `kernel.<modell>` per Cargo-Feature exakt die Treiberstrategien und Puffergrößen seiner Zielplattform ein.
- **Breite Host-Testbarkeit ohne Default-Target:** Da `.cargo/config.toml` bewusst kein globales Default-Target erzwingt, laufen Unit- und
  Headless-Rendering-Tests für `ferrum-common` (inkl. `splash` gegen `RamSurfaceMut`), `ferrum-hal*` (mit Mock-PCI-/NVRAM-/Clock-Backends in allen
  Feature-Kombinationen) und `ferrum-kernel --lib` (`buddy`, `paging`, `slub`, `idt`, `tty`) direkt unter `x86_64-unknown-linux-gnu` (`make test`,
  `make clippy` und CI in `.github/workflows/ci.yml`).
