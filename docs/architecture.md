# Architektur-Überblick (FerrumOS)

Dieses Dokument beschreibt den geplanten Gesamtaufbau von **FerrumOS** über den Cargo-Workspace hinweg. Die schrittweise Umsetzung folgt [`roadmap.md`](roadmap.md).

## Workspace-Aufbau

```text
ferrum-boot (UEFI) ──► ferrum-common (no_std Typen / BootInfo) ◄── ferrum-kernel (no_std)
```

| Crate | Verantwortung | Ziel-Platform |
|---|---|---|
| `crates/common` | Gemeinsame Datenstrukturen (`BootInfo`, `FramebufferInfo`, `PixelFormat`, `HardwareTarget`) ohne Plattformabhängigkeit | Host & Bare-Metal |
| `crates/boot` | UEFI-Bootloader (`EFI/BOOT/BOOTX64.EFI`): GOP-Framebuffer, Bootscreen, Memory Map, ACPI-RSDP, `ExitBootServices`, Kernel-Start | `x86_64-unknown-uefi` |
| `crates/kernel` | Eigenständiger Bare-Metal-Kernel mit klar getrennten Subsystemen | `x86_64` (Bare-Metal) |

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
