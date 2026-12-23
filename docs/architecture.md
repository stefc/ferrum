# Architektur-Überblick (ϜerrumΩΣ)

Dieses Dokument beschreibt den geplanten Gesamtaufbau von **ϜerrumΩΣ** über den Cargo-Workspace hinweg. Die schrittweise Umsetzung folgt
[`roadmap.md`](roadmap.md).

## Workspace-Aufbau

```text
ferrum-boot (UEFI, hw-all) ──► ferrum-hal ──► ferrum-hal-audio (intel-hda | cirrus)
                                   │                    │
                                   ▼                    ▼
                          ferrum-common (no_std Typen, Traits, Synth)
                                   ▲
                                   │
ferrum-kernel (no_std, target-a1278 | target-a1425 | target-a1502)
```

| Crate | Verantwortung | Ziel-Platform |
|---|---|---|
| `crates/common` | Gemeinsame Datenstrukturen (`BootInfo`, `FramebufferInfo`, `PixelFormat`, `HardwareTarget`, `AudioHandoffState`, `AudioStrategyKind`), HAL-Basis-Traits (`HalPlatform`, `PciConfigBus`, `PcmSource`) und hardwarefreie Synthese (`audio_dt`, `synth`) | Host & Bare-Metal |
| `crates/hal` | Hardware Abstraction Layer (Dach-Crate): plattformneutrale Bus-/MMIO-Primitiven (`PciConfigBus`, `MmioRegion`, `flush_cache_range`) und Modell-Feature-Profile (`hw-a1278`, `hw-a1425`, `hw-a1502`, `hw-all`) | Host & Bare-Metal |
| `crates/hal-audio` | Erste HAL-Komponente: Audio-Ausgabe (`AudioOutput`) mit heapfreiem Strategy Pattern (`AudioChipStrategy`) und Feature-Trennung (`intel-hda` für A1278/A1425/QEMU, `cirrus` für A1502 `CS4208` + LP-PCH-Quirks) | Host & Bare-Metal |
| `crates/hal-framebuf` | Hardware-unabhängige Framebuffer-/MTRR-/GOP-Renderer-HAL (`#![no_std]`) für Bootloader und Kernel (`LinearFramebuffer`, `blit_span_nt`, `flush_wc`) | Host & Bare-Metal |
| `crates/hal-gpu` | GPU-/Display-HAL (`#![no_std]`, hängt nur von `ferrum-common` ab): 3-Plane-Modell (`Primary`, `SpriteOverlay`, `Cursor`), `SoftwareDisplayPipeA`, `LightingRig`, Gen7-Register/`Gen7BatchValidator` | Host & Bare-Metal |
| `crates/boot` | UEFI-Bootloader (`EFI/BOOT/BOOTX64.EFI` & `BOOTIA32.EFI`): `UefiHalPlatform`, GOP-Framebuffer, Bootscreen, Memory Map, ACPI-RSDP, `ExitBootServices`, Kernel-Start (`hw-all`) | `x86_64-unknown-uefi` / `i686-unknown-uefi` |
| `crates/kernel` | Eigenständiger Bare-Metal-Kernel mit `mm/` (Zoned Binary Buddy `DMA32`/`Normal`, 4-Level-Paging mit `IA32_PAT` `WC`, `UC`-MMIO & `W^X`, SLUB-Heap für `alloc`), `arch/` (GDT/TSS/IDT, `no_std`-ACPI-Parser, 8259A-PIC, Local APIC, I/O-APIC, HPET/`1000-Hz`-Timer, Zero-SIMD-IRQ-Stubs, ACPI-Power), Rex-TTY/Forge-Glass-Konsole und modellspezifischen Feature-Profilen (`target-a1181`, `target-a1278`, `target-a1425`, `target-a1502`) | `x86_64` (Bare-Metal) |

## Speicherverwaltung & Minimal-Ausstattung (M4+)

- **Zweistufiges Linux-Kernel-Verfahren (`crates/kernel/src/mm/`, 0 externe Crates):**
  - **Zoned Binary Buddy:** `ZoneDma32` (`< 4 GiB`, 32-Bit-DMA & Fallback) + `ZoneNormal` (`>= 4 GiB`, bevorzugt für Heap/Paging/große Grafik-Puffer)
    mit `MAX_ORDER = 12` (`16 MiB`) für heap-allozierte Offscreen-Puffer (`SPRITE_OVERLAY_BUF`, `FOOTER_BAND_BUF`, `GlyphAtlas`).
  - **4-Level-Paging (`CR3`):** Dynamisches `MAXPHYADDR` (36 Bit Ivy Bridge / 39 Bit Broadwell), 2-MiB-HugePages, `IA32_PAT PA4 = WC` für den
    GOP-Framebuffer, `UC` für MMIO (`mm::map_mmio_uc`), `WB`-Mapping für ACPI-Tabellen (`mm::ensure_mapped_wb`), `W^X` (`CR0.WP` + `EFER.NXE`), Null-
    & Stack-Guard-Page.
  - **SLUB-Heap (`#[global_allocator]`):** 11 Größenklassen (`8..2048 B`, $O(1)$ headerfrei) + Direct-Buddy für Großobjekte (`Box`, `Vec`, `String`,
    `VecDeque`, `BTreeMap`).
- **Minimaler RAM-Bedarf (ohne 9-GiB-Pflicht):** `ZonePolicy::NormalPreferred` fällt automatisch auf `ZoneDma32` zurück. Netto-Bedarf: `~18–22 MiB`
  (Non-Retina, empfohlen `512 MiB`) bzw. `~65–80 MiB` (Retina, empfohlen `1 GiB`; MacBooks ab Werk `>= 4–8 GiB`).

## Boot-Ablauf (Zielbild v1.0)

```text
Apple EFI / OVMF
  └─► ferrum-boot (UEFI)
        ├─► GOP-Framebuffer ermitteln (Pixelformat, Stride)
        ├─► Bootscreen / Splash-Bild anzeigen (assets/bootscreen.gif → PNG/Frames)
        ├─► Memory Map & ACPI-RSDP einsammeln
        ├─► ExitBootServices()
        └─► Übergabe von BootInfo an ferrum-kernel::init()
              ├─► graphics: Framebuffer & frühes Bitmap-Logging
              ├─► arch: GDT, IDT, Exception-Handler
              ├─► mm: Frame-Allocator, Paging, Heap (alloc)
              ├─► arch: ACPI, APIC, Timer-Interrupts
              ├─► drivers: PCI, USB/EHCI/HID, AHCI, Intel HDA
              ├─► fs: Block-Device, GPT, FAT32
              ├─► audio: WAV-Boot-Sound abspielen
              └─► terminal + shell: Nerd-Font-Terminal & Basis-Shell
```

## Multi-Target-Strategie

Obwohl v1.0 gezielt für das **MacBook Pro A1278** entwickelt wird, sollen Hardware-Unterschiede (Speichercontroller, USB-Host-Controller,
Display-Auflösung, Audio-Codecs) sauber von der Kernlogik getrennt bleiben:

- `ferrum_common::HardwareTarget` repräsentiert die geplanten Modellreihen (`A1278`, `A1425`, `A1502`, `A1708`, `A1181`).
- Dateisystem, Terminalemulator, Shell und Grafikprimitiven arbeiten ausschließlich gegen interne Traits (z. B. Block-Device-Trait,
  Eingabe-Event-Queue, Framebuffer-Schnittstelle).
- Host-seitige Unit-Tests laufen für reine Logik-Komponenten (z. B. Parser, Layout, `ferrum-common`) direkt unter `x86_64-unknown-linux-gnu`.
