# ϜerrumΩΣ – Abschlussbericht Milestone 5 (`v0.5.0`)

**Datum:** 26. Dezember 2026
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) + 4× LZ4-gepackte ELF64-Kernel `kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502` (`--release`)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, unverändert ohne ABI-Bruch)
**Status Milestone M5:** **Erreicht (`v0.5.0`, in QEMU/OVMF verifiziert)** (Zero-copy `#![no_std]`-ACPI-Parser + `EfiACPIReclaimMemory`-Reclaim, 8259A-PIC-Stilllegung, Local APIC & I/O-APIC, HPET-kalibrierter `1000-Hz`-APIC-Timer mit Zero-SIMD-IRQs, `sti` & `hlt`/RDTSC-Hybrid-Pacer, lokale Zeitzone/DST, `ferrum-hal-framebuf` & `.bss`-Schrumpfung auf `~370 KiB`; Verifikation auf echter MacBook-Hardware noch offen)

---

## 1. Testzusammenfassung (QEMU/OVMF & Hardware-Status)

Milestone 5 wurde in fünf aufeinander aufbauenden Phasen entwickelt (vgl. [`docs/M5-phase-1-hal-framebuf.md`](../M5-phase-1-hal-framebuf.md) bis [`docs/M5-phase-5-apic-hpet-timer.md`](../M5-phase-5-apic-hpet-timer.md)) und über mehrere QEMU-Profile end-to-end abgenommen:

| Testprofil / Gerät | Konfiguration | Geprüfte Schwerpunkte | Ergebnis |
| --- | --- | --- | --- |
| **QEMU / OVMF-KVM (Standard)** | `q35`, `-cpu host`, `-m 512M`, `ICH9-HDA`, `COM1` | ACPI (`RSDT`/`XSDT`, `MADT`, `FADT`+`_S5_`, `HPET`, `MCFG`), `reclaim_acpi_memory`, `LAPIC 1000 Hz`, `IF=1`, Shell (`acpi`, `timer`, `date`, `poweroff`) | **OK** – `< 2 %` Drift ggü. `RDTSC`, `0` APIC-Errors, sauberer Exit-Code `0` bei ACPI-S5-`poweroff` |
| **QEMU / OVMF-KVM (High-RAM)** | `q35`, `-cpu host`, `-m 6144M` | `MAX_ORDER = 12` (`16 MiB`), Heap-Migration von `SPRITE_OVERLAY_BUF`, `GLYPH_ATLAS` & `FOOTER_BAND_BUF` in `ZoneNormal` (`>= 4 GiB`) | **OK** – große Offscreen-Puffer liegen in `ZoneNormal`, `.bss` bei `~370 KiB` |
| **QEMU / TCG (`core2duo`)** | `q35`, `-cpu core2duo` (ohne KVM/AVX/SSE4.1) | `kernel.a1181` & `ferrum-hal-framebuf` Dual-ISA-SSE2-Pfad (`movntdq`), APIC-Timer-IRQs ohne `#UD` | **OK** – bootet fehlerfrei ohne AVX/SSE4.1, `1000-Hz`-Ticks aktiv |
| **QEMU Fault-Test (`F9` / Crash)** | `q35`, aktivierter `1000-Hz`-APIC-Timer | `cli` + `apic::stop_on_crash()` in `panic.rs`, heap-/lock-freier 2-Plane-Exception-Screen mit `0` VRAM-Reads | **OK** – Timer sofort maskiert, zentrale Fehler-Krabbe steht flackerfrei ohne Re-Entrancy |
| **Echte MacBook-Hardware** | `A1181`, `A1278`, `A1425`, `A1502` | Vorbereitender Stack-Fix (`24-KiB`-Array in `draw_progress_bar_impl` entfernt gegen `#DF` auf `A1502`); physischer USB-Bootlauf mit `v0.5.0` | **Noch offen** (dokumentiert in [`docs/backlog-plan.md` §6](../backlog-plan.md#6-interrupts-timer--acpi-restpunkte-aus-m5)) |

---

## 2. Erreichte Ergebnisse in Milestone 5

### 2.1 Phase 1 – Framebuffer-HAL (`ferrum-hal-framebuf`) & Grafik-Entkopplung
- **Neues Crate `ferrum-hal-framebuf` (`#![no_std]`, hängt nur von `ferrum-common` ab):**
  - Kapselt den validierten Hardware-Framebuffer in `LinearFramebuffer` (**0 VRAM-Read-Methoden**) sowie Offscreen-RAM-Puffer in `RamSurfaceMut`.
  - Einheitliches Dual-ISA-Non-Temporal-Streaming (`blit_span_nt`, `blit_rect_nt`, `fill_span_nt`, `fill_rect_nt`, `flush_wc`) mit 256-Bit-AVX-1.0 (`vmovntdq`) und 128-Bit-SSE2-Fallback (`movntdq` für Core 2 Duo `A1181` & `BOOTIA32.EFI`) sowie zentraler `IA32_MTRR`-Diagnose (`mtrr.rs`).
- **Zeigerfreie Grafik-Algorithmen in `ferrum-common`:**
  - Neues Ausgabe-Trait `FrameSink` und zentrales Modul `ferrum_common::pixel` (`ColorMasks` inkl. exakter `Bitmask`-Skalierung, SSE2-/SWAR-Zeilenblender ohne SSE4.1/AVX2).
  - Verschiebung von `font.rs` und `splash.rs` hinter optionale Feature-Gates nach `ferrum-common` (`#![forbid(unsafe_code)]` im gesamten Bootscreen-Renderer); `panic.rs` restauriert Krabben-Randpixel ausschließlich aus dem RAM-Backbuffer.

### 2.2 Phase 2 – Console-Heap-Migration & `.bss`-Schrumpfung (`ZoneNormal`)
- **92–98 % kleineres Kernel-`.bss` (`~370 KiB` statt `4,45–16,54 MiB`):**
  - Erhöhung der maximalen Buddy-Order auf **`MAX_ORDER = 12` (`16 MiB` zusammenhängend)** mit Compile-Time-Assert an der `4-GiB`-`DMA32`-Grenze.
  - Einmalige Allokation von `SPRITE_OVERLAY_BUF` (`3,38 MiB` Non-Retina / `13,51 MiB` Retina), `GLYPH_ATLAS` (`512 KiB` / `2 MiB`) und `FOOTER_BAND_BUF` direkt nach `mm::init()` über `ZonePolicy::NormalPreferred` (wandert auf 8-/16-GiB-MacBooks automatisch in `ZoneNormal >= 4 GiB`).
  - `CURSOR_PLANE_BUF` (`256 KiB`) verbleibt bewusst statisch in `.bss`, damit der `IST1`-Exception-/Panic-Pfad zu 100 % heap- und lock-frei bleibt; der `120-Hz`-Render- und `10-Hz`-Footer-Loop arbeitet weiterhin mit `0` Heap-Allokationen pro Frame.
- **Dynamisches TTY- & Shell-Subsystem:**
  - `TtySessionServer` nutzt einen zeilenbasierten `VecDeque<String>`-Scrollback (`512` Zeilen), `LineDiscipline` eine `64`-Einträge-Command-History (`rx_ring: [u8; 256]` bleibt statisch ISR-sicher).
  - `GlyphAtlas` erhält einen dynamischen `BTreeMap<(char, bool), usize>`-Slot-Cache für künftige Nicht-ASCII-Glyphen (Vorarbeit M12/M13); `shell_cmd.rs` und `diag.rs` nutzen `String`/`format!` ohne `1024-B`-Trunkierung.

### 2.3 Phase 3 – Lokale Uhrzeit & Sommer-/Winterzeit (`DST`) in `ferrum-hal-clock`
- **Dateisystemfreie `#![no_std]`-Zeitzonen-Engine (`crates/hal-clock/src/tz.rs`):**
  - Berechnet aus der UTC-`CMOS RTC` und dem H3-Res-6-Zellzentrum der 3-Byte-NVRAM-Variable `GeoPosition` in $O(1)$ und ohne Heap-Allokation die lokale Uhrzeit samt Wochentag, Schaltjahres-/Datumsübertrag und gesetzlicher Sommerzeit (`BootInfo` ABI v7 bleibt unverändert).
  - Deckt Europa (`WET`/`WEST`, **`CET`/`CEST`** inkl. Hamburg, Berlin, München mit exakter `01:00-UTC`-Umschaltung am letzten März-/Oktober-Sonntag, `EET`/`EEST`, `GMT`), Nordamerika (`EST`..`PST`), wichtige feste Zonen (`IST` `UTC+5:30`, `CST`, `JST`) sowie einen globalen Längengrad-Fallback (`UTC-12`..`UTC+14`) ab; ohne `GeoPosition` bleibt `UTC` aktiv.
  - Astronomische Sonnenauf-/-untergangszeiten (`SolarRamCache` / `LightingRig`) rechnen intern weiterhin strikt in UTC, während der `10-Hz`-Footer (z. B. `Sat 13:19 CET 53.6N,10.0E`) und die Shell-Befehle `date` / `tz` automatisch Lokalzeit und DST-Status ausweisen.

### 2.4 Phase 4 – Live-MMIO-Paging, `#![no_std]`-ACPI-Parser & `EfiACPIReclaimMemory`-Reclaim
- **Dynamisches Live-Nachmapping in die aktive `CR3`-Hierarchie (`mm::ensure_mapped_wb` & `mm::map_mmio_uc`):**
  - Öffnet die laufende 4-Level-Seitentabelle unter strikter Lock-Ordnung (`BUDDY_ALLOC` → `PAGING_STATS`), mappt hohe Firmware-Tabellen bei Bedarf als `WB+NX` nach und trägt Chipsatz-MMIO-Fenster (`0xFEC0_0000` I/O-APIC, `0xFED0_0000` HPET, `0xFEE0_0000` Local APIC) 4-KiB-granular als **`Strong Uncacheable (UC) + RW + NX`** ein (inkl. automatischem 2-MiB-HugePage-Split und `invlpg`).
- **Eigener zero-copy `#![no_std]`-ACPI-Parser (`crates/kernel/src/arch/acpi.rs`, 0 externe Crates):**
  - Unaligned-sichere (`read_unaligned`), längen- und prüfsummenvalidierte Auswertung von `RSDP` (v2 `XSDT` mit v1-32-Bit-`RSDT`-Fallback für `A1181`), `MADT` (Local-APIC-Adresse inkl. 64-Bit-Override, bis zu 16 CPUs, 4 I/O-APICs, 16 Interrupt Source Overrides, NMIs), `FADT` (`PM_TMR`, `PM1a/b_CNT`, `RESET_REG` sowie Byte-Scan in `DSDT` nach `\_S5_` für Soft-Off), `HPET` und `MCFG` (PCIe-ECAM-Segmente für M6).
- **Sicheres Reclaim von `EfiACPIReclaimMemory` (`mm::reclaim_acpi_memory`):**
  - Direkt nach Überführung aller Tabellenfakten in den komplett zeigerfreien `AcpiInfo`-Wert werden freie Seiten vom UEFI-Typ `9` unter Beachtung sämtlicher Handoff-Exclusions dem `BuddyAllocator` zugeführt (`reclaimed_acpi_pages`); `EfiACPIMemoryNVS` (Typ `10`) und `EfiBootServicesData` (Typ `4`) bleiben strikt geschützt.

### 2.5 Phase 5 – 8259A-PIC, Local APIC, I/O-APIC, HPET-`1000-Hz`-Timer & System-Shell
- **Interrupt-Controller (`arch/pic.rs` & `arch/apic.rs`):**
  - Remappt Master- und Slave-8259A-PIC per ICW1–ICW4 kollisionsfrei auf `0x20..=0x2F` und maskiert alle 16 Legacy-Leitungen (`0xFF`).
  - Aktiviert den Local APIC (`IA32_APIC_BASE`, `SVR = 0x1FF`, Error-LVT `0xFE`) sowie alle `MADT`-I/O-APICs (initial maskiert + `route_isa_irq` mit automatischer `MADT`-ISO-Auflösung für Polarity/Trigger/GSI).
- **HPET & dreistufige `1000-Hz`-APIC-Timer-Kalibrierung (`arch/timer.rs`):**
  - Initialisiert den HPET-Main-Counter und kalibriert den Local-APIC-Timer (`Divide = 16`) über ein `10-ms`-Messfenster mit dreistufiger Fallback-Kette (**`HPET` → `ACPI PM-Timer` (`3,579545 MHz`) → `RDTSC`**) auf exakt **`1000 Hz` (`1 ms` Periodik, Vektor `0x30`)**.
- **Zero-SIMD-Clobber-IRQ-Fastpaths (`arch/irq.rs`) & Hybrid-Pacer:**
  - Reine Integer-`global_asm!`-ISRs für `0x30` (APIC-Timer), `0x27`/`0x2F` (PIC-Spurious, kein LAPIC-EOI), `0xFE` (APIC-Error, ESR-Reset + EOI) und `0xFF` (APIC-Spurious, kein EOI gemäß Intel SDM) berühren **0 `XMM`/`YMM`-Register** und korrumpieren niemals unterbrochene AVX-/SSE2-Grafik- oder Audio-Schleifen.
  - `panic.rs` führt vor der Crash-Darstellung sofort `cli` + `arch::apic::stop_on_crash()` aus.
  - Nach Freigabe von `sti` nutzt der `120-Hz`-Hauptloop (sobald der One-Shot-Boot-Sound beendet ist) einen stromsparenden **`hlt`/RDTSC-Hybrid-Pacer** (`hlt` bei `> 1.500 µs` Restzeit bis zum nächsten `1-ms`-IRQ, danach mikrosekundengenaues `RDTSC`-Finish).
- **HUD, Live-Uptime & System-Shell (`arch/power.rs`, `shell_cmd.rs`):**
  - Neue Split-Card-Zeile `ACPI / IRQ`, echter interruptgetriebener Uptime-Sekundenzähler im Footer sowie die neuen `COM1`-Shell-Befehle `acpi`, `timer` (`irq` / `uptime`), `date` (`tz`), `reboot` (`FADT.reset_reg` → `0xCF9` → `8042`) und `poweroff` (`shutdown` via ACPI S5 `PM1a/b_CNT`).

### 2.6 Zusätzliche Stabilitäts- & Tooling-Ergänzungen zum Release `v0.5.0`
- **Beseitigung eines `24-KiB`-Stack-Frames im Bootscreen (`crates/common/src/splash.rs`):** Entfernt ein großes lokales Stack-Array in `draw_progress_bar_impl`, das auf Broadwell (`A1502`) einen Double Fault (`#DF`) auslösen konnte.
- **USB-Setup & Font-Spezifikation:** Plattformübergreifendes Initialisierungsskript `scripts/init-usb.sh` (Linux/macOS) sowie Spezifikation und Analyse des künftigen Ferrum-Glyphenformats ([`docs/spec/FGF_SPEC.md`](../spec/FGF_SPEC.md), [`docs/research/font-rendering-analysis.md`](../research/font-rendering-analysis.md)).

---

## 3. Durchgeführte Verifikationen

- **Formatierung & Linting:** `make check`, `make clippy` (`-D warnings` über alle Workspace-Crates, Dual-EFI-Targets `x86_64`/`i686`, alle 4 Bare-Metal-Kernel-Profile sowie featureloser Host-Clippy `cargo clippy -p ferrum-common -p ferrum-kernel --lib -- -D warnings`) — **grün** (0 Warnungen).
- **Host-Unit-Tests (`make test`):**
  - `ferrum-common` & `ferrum-hal-framebuf`: `Bitmask`-Pack/Unpack-Roundtrips, SSE2/SWAR-Blender, Headless-Splash-Render gegen `RamSurfaceMut`, Alignment- (`0..16`) & Clipping-Tests für `blit_span_nt` / `fill_span_nt`.
  - `ferrum-hal-clock`: EU-Sommerzeit-Umschaltung (`CET` ↔ `CEST` um `01:00 UTC` für Hamburg/Berlin/München), Nordamerika-DST, Jahreswechsel-Übertrag und `UTC`-Fallback.
  - `ferrum-kernel`: `MAX_ORDER = 12` Buddy-Split/Coalesce, 512-Zeilen-TTY-Scrollback & 64er History sowie synthetische Binär-Tests für `RSDP` v1/v2, `RSDT`/`XSDT`, `MADT`, `FADT` + `\_S5_`, `HPET` und `MCFG`.
- **Release-Artefakte & `.bss`-Footprint:** `make esp-release` und `make image-release` bauen alle 4 gepackten Kernels (`kernel.a1181`..`kernel.a1502`) und Dual-EFI fehlerfrei; `size` bestätigt `.bss ~370 KiB` auf allen vier Ziel-Kernels.
- **Headless QEMU/OVMF End-to-End:** `q35` KVM (`-m 512M` & `-m 6144M`), TCG (`-cpu core2duo`), `COM1`-Befehlsabnahme (`acpi`, `timer`, `date`, `mem`, `heap`, `tty`, `poweroff` → Exit-Code `0`), visueller `screendump`-Check und `F9`-Panic-Stabilitätstest.

---

## 4. Offene Punkte (Follow-ups nach M5)

1. **Echte MacBook-Hardware-Verifikation (`A1181`, `A1278`, `A1425`, `A1502`):** Physischer USB-Bootlauf mit `v0.5.0+` zur Bestätigung der Apple-ACPI-Tabellen (`MADT`-Threads, `HPET`, `MCFG`, `\_S5_`), des `1000-Hz`-APIC-Timers, der lokalen Zeitzone (`CET`/`CEST`) im Footer sowie von `reboot` / `poweroff` auf echter Hardware (geführt in [`docs/backlog-plan.md` §6](../backlog-plan.md#6-interrupts-timer--acpi-restpunkte-aus-m5)).
2. **Optionaler kooperativer Scheduler:** Bei Bedarf einfacher kooperativer Task-/Coroutine-Scheduler auf Basis des `1000-Hz`-APIC-Timers für spätere asynchrone Treiber- oder Shell-Hintergrundaufgaben.
3. **Sicheres Reclaim von `EfiBootServices*` / `EfiLoader*`:** Erst nach vollständiger Ablösung aller UEFI-/VT-d-Handoff-Puffer (geführt in [`docs/backlog-plan.md` §4](../backlog-plan.md#4-memory-management-uefi-memory-reclaim)).
4. **Nächster Meilenstein:** **Milestone M6 – PCI und USB-Grundlagen** (`docs/roadmap.md`: hybride `MCFG`-ECAM-PCIe-Enumeration, MSI/MSI-X & Zero-SIMD-PCI-IRQs `0x40..=0x4F`, `ferrum-hal-usb` mit `xHCI`/`EHCI`/`OHCI` sowie `16-KiB`-Kernel-Stack & Ed25519-Kernel-Signierung).
