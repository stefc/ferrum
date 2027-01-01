# Hardware-Targets für ϜerrumΩΣ

ϜerrumΩΣ verfolgt das Ziel, **Legacy-Apple-Intel-Hardware** dauerhaft sicher und schlank nutzbar zu halten.
Die Entwicklung startet bewusst fokussiert auf **einem** Referenzgerät (**A1278**) und wird nach Erreichen der
ersten stabilen Basis auf weitere Baureihen erweitert.

## Target-Matrix

| Target | Modell / Zeitraum | Status | Firmware | Speicher / I/O (grob) | Grafik | Besonderheiten |
|---|---|---|---|---|---|---|
| **A1278** | MacBook Pro 13" Unibody (bevorzugt 2011/2012: `MacBookPro8,1` / `9,2`) | **Start-Target (v1.0)** | 64-Bit-EFI | SATA (AHCI), USB 2.0/3.0 (EHCI/xHCI) | Intel HD 3000 / 4000 | Primäre Referenzplattform für M1–M14 |
| **A1425** | MacBook Pro 13" Retina (Late 2012 / Early 2013) | Geplant (nach v1.0) | 64-Bit-EFI | SATA-basierte SSD (AHCI), USB 3.0 (xHCI) | Intel HD 4000 | Retina-Auflösung (HiDPI-Skalierung im Terminal prüfen) |
| **A1502** | MacBook Pro 13" Retina (Late 2013 – Early 2015) | Geplant (nach v1.0) | 64-Bit-EFI | PCIe-SSD (AHCI / Apple-PCIe-Bridge), USB 3.0 | Intel Iris 5100 / 6100 | Retina-Framebuffer, ggf. PCIe/SPI-Unterschiede |
| **A1708** | MacBook Pro 13" Non-Touch Bar (2016 / 2017) | Geplant (nach v1.0) | 64-Bit-EFI | NVMe (Apple-Controller), USB-C / xHCI | Intel Iris 540 / 640 | NVMe-Treiber nötig, interne Tastatur/Trackpad über Apple SPI |
| **A1181** | MacBook 13" Polycarbonate (2006–2009, Fokus **`MacBook5,2`**) | In Arbeit (`feature/a1181`, **`MacBook5,2` Boot + `realtek`-Sound + NVRAM bestätigt: `2,0 s`, `101 fps`**) | `MacBook5,2`/`3,1`/`4,1`: 64-Bit-EFI ohne AVX (`BOOTX64.EFI`); `MacBook1,1`/`2,1`: 32-Bit-EFI (`BOOTIA32.EFI` → Trampolin) | SATA, USB 2.0 (UHCI/EHCI/OHCI) | Nvidia 9400M (`10DE:0863`, `MacBook5,2`) / GMA 950 / X3100 | `kernel.a1181` (Core 2 Duo SSE2/SSSE3, kein AVX/SSE4.1, Strategie `realtek` für MCP79 `10DE:0AC0` + `ALC885`/`ALC889A` + `CORBRP_SELF_CLEAR`); Backlog: `.disk_label*` auf `MB52.0088` (`"EFI Boot"`) & 32-Bit-EFI-NVRAM-Write (vgl. GitHub-Issues [#20](https://github.com/stefc/ferrum/issues/20) und [#23](https://github.com/stefc/ferrum/issues/23)) |

## GPU- & Display-Plane-Spezifikationen

Für die geplante Hybrid-Anzeige (z. B. Tiling-Window-Manager mit dynamischem CPU-Hintergrund und GPU-Fenstern)
gelten pro aktiver Display-Pipe folgende Hardware-Spezifikationen der integrierten GPUs:

| Target | GPU / Architektur | Primary | Sprite / Overlay (pro Pipe) | Sprite-Transparenz | Hardware-Cursor |
|---|---|---|---|---|---|
| **A1278** | Intel HD 3000 (Sandy Bridge, Gen 6) / HD 4000 (Ivy Bridge, Gen 7) | 1 (`XRGB8888`) | **1** | Nur **Source Color Keying** (`XRGB8888`, kein Per-Pixel-Alpha) | 1 (`64×64` / `128×128` / `256×256`, `ARGB8888` Pre-multiplied Alpha) |
| **A1425** | Intel HD 4000 (Ivy Bridge, Gen 7) | 1 (`XRGB8888`) | **1** | Nur **Source Color Keying** (`XRGB8888`, kein Per-Pixel-Alpha) | 1 (`64×64` / `128×128` / `256×256`, `ARGB8888` Pre-multiplied Alpha) |
| **A1502** | Intel Iris 5100 (Haswell, Gen 7.5) / Iris 6100 (Broadwell, Gen 8) | 1 (`XRGB8888`) | **1** | Nur **Source Color Keying** (`XRGB8888`, kein Per-Pixel-Alpha) | 1 (`64×64` / `128×128` / `256×256`, `ARGB8888` Pre-multiplied Alpha) |
| **A1708** | Intel Iris 540 (Skylake, Gen 9) / Iris Plus 640 (Kaby Lake, Gen 9.5) | 1 (Universal Plane) | **2** (Pipe A/B), **1** (Pipe C) | **Echtes Per-Pixel-Alpha (`ARGB8888`)** | 1 (`64×64` / `128×128` / `256×256`, `ARGB8888` Pre-multiplied Alpha) |
| **A1181** | Intel GMA 950 (Gen 3) / X3100 (Gen 4) / Nvidia 9400M | 1 | **0–1** (Legacy-Video-Overlay) | Stark eingeschränkt / kein modernes Sprite | 1 (`64×64` ARGB auf GMA/Gen 3–4) |

### Architektur-Hinweise für die 3-Plane-Nutzung
- **Primary Plane:** Linearer Framebuffer für den dynamischen Hintergrund (CPU-Rendering).
- **Sprite / Overlay Plane:** Eine gemeinsame Ebene für nebeneinanderliegende Kachelfenster (GPU/Blitter). Auf
  **A1278–A1502** werden transparente Gaps zum Hintergrund über **Source Color Keying** realisiert;
  halbtransparente Fenster über dem Wallpaper erfordern dort Compositing.
- **Cursor Plane:** Unterstützt auf allen Haupt-Targets (`A1278`–`A1708`) echtes 32-Bit **`ARGB8888` mit
  Pre-multiplied Alpha** (`MCURSOR_MODE_*_ARGB_AX`). Im reinen Tastaturbetrieb (ohne Maus) kann sie direkt für
  einen **Glowing Text-Cursor** genutzt werden (Positionierung via `CURPOS`, Puls-Animation via
  `CURBASE`-Wechsel, additive Leuchteffekte durch niedrige Alpha-Werte bei hellen RGB-Werten).

## Speicher- & MMU-Spezifikationen (Milestone M4+)

Für Frame-Allocator (`Zoned Binary Buddy`), 4-Level-Paging (`IA32_PAT` `WC`, `W^X`) und den `SLUB`-Kernel-Heap
gelten folgende Plattform-Parameter:

| Target | Architektur | `MAXPHYADDR` | `SMEP` / `SMAP` | Typischer RAM (Serienausstattung) | Besonderheiten für `mm/` |
|---|---|---|---|---|---|
| **A1278** | Ivy Bridge (`i5-3210M`) | **`36 Bit`** (`64 GiB`) | `SMEP` ✅ / `SMAP` ❌ | `4–16 GiB` (Referenz: `16 GiB`) | MMIO-Hole ab `0x9000_0000`, `CR0.WP` ab EFI `0` → aktivieren; GOP `UC` → `PAT-WC` |
| **A1425** | Ivy Bridge (`i7-3540M`) | **`36 Bit`** (`64 GiB`) | `SMEP` ✅ / `SMAP` ❌ | `8 GiB` | Retina `2560×1600` (`16 MiB` GOP `UC` → `PAT-WC`); ~4 GiB+ in `ZoneNormal` |
| **A1502** | Broadwell (`i5-5287U`) | **`39 Bit`** (`512 GiB`) | `SMEP` ✅ / `SMAP` ✅ | `8–16 GiB` (Referenz: `16 GiB`) | **VT-d aktiv:** HDA-DMA in `EfiBootServicesData` (Typ 4) muss geschützt bleiben; GOP @ `0xB000_0000` `UC` → `PAT-WC` |
| **QEMU/OVMF** | Host-KVM / `qemu64` | variabel (z. B. `39 Bit`) | hostabhängig | `512 MiB` – `6 GiB` (Tests) | `< 4 GiB`: `NormalPreferred` fällt automatisch auf `ZoneDma32` zurück |

- **Minimal-RAM-Ausstattung (vgl. [`console-heap-plan.md`](../console-heap-plan.md)):** Empfohlenes Minimum
  **`512 MiB`** (Non-Retina, netto `~18–22 MiB`) bzw. **`1 GiB`** (Retina, netto `~65–80 MiB`). Es sind
  **keine 9 GiB RAM** erforderlich; `ZoneNormal` (`>= 4 GiB`) wird automatisch genutzt, sobald verfügbar.

## Reihenfolge der Erweiterung

1. **A1278 (v1.0):** Vollständiger Durchstich bis M14 (Bootscreen, Boot-Sound, USB-Tastatur, AHCI +
   FAT32/exFAT, Ring-3-Treiber, Nerd-Font-Terminal, Shell).
2. **A1425 & A1502:** Sehr nahe an x86_64-UEFI-Grundlagen; vor allem xHCI, HiDPI-Skalierung und
   Speichercontroller-Anpassungen.
3. **A1708:** Deutlich modernere Plattform (NVMe, USB-C, Apple-SPI-Eingabegeräte).
4. **A1181 (optional):** Evaluierung erst nach stabiler x86_64-Basis, abhängig von Aufwand für 32-Bit-EFI und
   ältere Chipsätze.

## Sicherheitshinweis beim Testen

- Immer **zuerst in QEMU + OVMF** testen.
- Auf echten MacBooks ausschließlich mit einem **separaten USB-Stick** (GPT + FAT32 + `EFI/BOOT/BOOTX64.EFI`)
  booten (`Option`-Taste beim Einschalten gedrückt halten).
- Niemals ungetesteten Schreibcode (AHCI/NVMe/FAT) auf die interne Platte mit macOS loslassen.
