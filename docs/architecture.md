# Architektur-Überblick (FerrumOS)

Dieses Dokument beschreibt den geplanten Gesamtaufbau von **FerrumOS** über den Cargo-Workspace hinweg. Die schrittweise Umsetzung folgt [`roadmap.md`](roadmap.md).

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
| `crates/boot` | UEFI-Bootloader (`EFI/BOOT/BOOTX64.EFI`): `UefiHalPlatform`, GOP-Framebuffer, Bootscreen, Memory Map, ACPI-RSDP, `ExitBootServices`, Kernel-Start (`hw-all`) | `x86_64-unknown-uefi` |
| `crates/kernel` | Eigenständiger Bare-Metal-Kernel mit klar getrennten Subsystemen und modellspezifischen Feature-Profilen (`target-a1278`, `target-a1425`, `target-a1502`) | `x86_64` (Bare-Metal) |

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

Obwohl v1.0 gezielt für das **MacBook Pro A1278** entwickelt wird, sollen Hardware-Unterschiede (Speichercontroller, USB-Host-Controller, Display-Auflösung, Audio-Codecs) sauber von der Kernlogik getrennt bleiben:

- `ferrum_common::HardwareTarget` repräsentiert die geplanten Modellreihen (`A1278`, `A1425`, `A1502`, `A1708`, `A1181`).
- Dateisystem, Terminalemulator, Shell und Grafikprimitiven arbeiten ausschließlich gegen interne Traits (z. B. Block-Device-Trait, Eingabe-Event-Queue, Framebuffer-Schnittstelle).
- Host-seitige Unit-Tests laufen für reine Logik-Komponenten (z. B. Parser, Layout, `ferrum-common`) direkt unter `x86_64-unknown-linux-gnu`.
