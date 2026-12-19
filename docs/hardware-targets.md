# Hardware-Targets für FerrumOS

FerrumOS verfolgt das Ziel, **Legacy-Apple-Intel-Hardware** dauerhaft sicher und schlank nutzbar zu halten. Die Entwicklung startet bewusst fokussiert auf **einem** Referenzgerät (**A1278**) und wird nach Erreichen der ersten stabilen Basis auf weitere Baureihen erweitert.

## Target-Matrix

| Target | Modell / Zeitraum | Status | Firmware | Speicher / I/O (grob) | Grafik | Besonderheiten |
|---|---|---|---|---|---|---|
| **A1278** | MacBook Pro 13" Unibody (bevorzugt 2011/2012: `MacBookPro8,1` / `9,2`) | **Start-Target (v1.0)** | 64-Bit-EFI | SATA (AHCI), USB 2.0/3.0 (EHCI/xHCI) | Intel HD 3000 / 4000 | Primäre Referenzplattform für M1–M14 |
| **A1425** | MacBook Pro 13" Retina (Late 2012 / Early 2013) | Geplant (nach v1.0) | 64-Bit-EFI | SATA-basierte SSD (AHCI), USB 3.0 (xHCI) | Intel HD 4000 | Retina-Auflösung (HiDPI-Skalierung im Terminal prüfen) |
| **A1502** | MacBook Pro 13" Retina (Late 2013 – Early 2015) | Geplant (nach v1.0) | 64-Bit-EFI | PCIe-SSD (AHCI / Apple-PCIe-Bridge), USB 3.0 | Intel Iris 5100 / 6100 | Retina-Framebuffer, ggf. PCIe/SPI-Unterschiede |
| **A1708** | MacBook Pro 13" Non-Touch Bar (2016 / 2017) | Geplant (nach v1.0) | 64-Bit-EFI | NVMe (Apple-Controller), USB-C / xHCI | Intel Iris 540 / 640 | NVMe-Treiber nötig, interne Tastatur/Trackpad über Apple SPI |
| **A1181** | MacBook 13" Polycarbonate (2006–2009) | Evtl. / Experimentell | Teils 32-Bit-EFI | SATA, USB 2.0 (UHCI/EHCI) | Intel GMA 950 / X3100 / Nvidia 9400M | 32-Bit-EFI erfordert separaten Boot-Pfad / Sonderbehandlung |

## Reihenfolge der Erweiterung

1. **A1278 (v1.0):** Vollständiger Durchstich bis M14 (Bootscreen, Boot-Sound, USB-Tastatur, AHCI + FAT32, Nerd-Font-Terminal, Shell).
2. **A1425 & A1502:** Sehr nahe an x86_64-UEFI-Grundlagen; vor allem xHCI, HiDPI-Skalierung und Speichercontroller-Anpassungen.
3. **A1708:** Deutlich modernere Plattform (NVMe, USB-C, Apple-SPI-Eingabegeräte).
4. **A1181 (optional):** Evaluierung erst nach stabiler x86_64-Basis, abhängig von Aufwand für 32-Bit-EFI und ältere Chipsätze.

## Sicherheitshinweis beim Testen

- Immer **zuerst in QEMU + OVMF** testen.
- Auf echten MacBooks ausschließlich mit einem **separaten USB-Stick** (GPT + FAT32 + `EFI/BOOT/BOOTX64.EFI`) booten (`Option`-Taste beim Einschalten gedrückt halten).
- Niemals ungetesteten Schreibcode (AHCI/NVMe/FAT) auf die interne Platte mit macOS loslassen.
