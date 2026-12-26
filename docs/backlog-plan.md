# Backlog-Plan: Offene Restpunkte aus größtenteils umgesetzten Plänen

Dieses Dokument sammelt ausschließlich die noch offenen Folgepunkte aus Plänen, deren Hauptumfang bereits implementiert und verifiziert wurde (die
ursprünglichen Detailpläne wurden anschließend aus `docs/` entfernt).

---

## 1. MacBook A1181 (Restpunkte aus `a1181-plan.md`)

**Bereits umgesetzt & auf echtem `MacBook5,2` bestätigt:** Dual-EFI (`BOOTX64.EFI` SSE2 + dyn. AVX & `BOOTIA32.EFI` + `trampoline32.rs`),
`kernel.a1181` (Core 2 Duo ohne AVX/SSE4.1), `realtek.rs` (`10DE:0AC0` MCP79 + `ALC885`/`ALC889A` + `CORBRP_SELF_CLEAR`), GOP `1280×800`, `PAT-WC`,
NVRAM `BootConfig` (`2,0 s` Bootzeit, `101 fps`, Sound aktiv).

**Noch offen:**
- [ ] **32-Bit-EFI-NVRAM-Schreibpfad (`MacBook2,1`):** Mixed-Mode 64→32-Bit-Thunk (oder ESP-Fallback-Persistenz) für `SetVariable` auf
  32-Bit-EFI-Geräten. *(Aktuell übergibt `BOOTIA32.EFI` alle 5 Bytes read-only vor `ExitBootServices()`.)*
- [ ] **Ältere A1181-Audio-Hardware:** Unterstützung für Intel `ICH7-M` / `ICH8-M` (`8086:27D8` / `8086:284B`) + SigmaTel `STAC9221`
  (`MacBook2,1–4,1`).
- [ ] **End-to-End-Test auf 32-Bit-EFI (`OVMF32.fd` / `MacBook2,1`):** Verifikation von `BOOTIA32.EFI` → `trampoline32.rs` → `kernel.a1181` inkl.
  GMA-950-`UGA_DRAW` und Pipe-B-Stride.
- [ ] **Startup-Manager-Label auf `MacBook5,2` (`MB52.0088`, EFI `0x0001000A`):** `.disk_label` / `.disk_label_2x` (auch mit `mattrib +h` und 15
  reinen Mac-CLUT-Graustufen ohne `0xD5`) werden auf removable FAT32-USB ignoriert → zeigt weiter `"EFI Boot"`. Gegentest mit macOS-`bless --label`
  bzw. kleinem HFS+-Volume offen.

---

## 2. DDSP-Audio-Optimierung (Restpunkte aus `audio-ddsp-plan.md`)

**Bereits umgesetzt:** Ausbaustufe A komplett (`tools/audio-ddsp/` inkl. `rbj.py`, `stft_loss.py`, `dsp_model.py`, `codegen_rust.py`,
`optimize_stage_a.py` + Stage-A-Presets & Jury-/Schur-Stabilitätstests in [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs)).

**Noch offen (optional):**
- [ ] **Referenz-WAV-Optimierung (Stufe A):** Gezielte Optimierung der Stage-A-Parameter gegen lokale 48-kHz-Referenzaufnahmen.
- [ ] **Ausbaustufe B (optional):** Zeitvariante / per-Note-Hüllkurven- oder Filterparameter, sofern der zusätzliche Speicherbedarf im `no_std`-Binary
  gerechtfertigt ist.

---

## 3. „Forge Glass“-Terminalkonsole (Restpunkte aus `terminal-console-plan.md`)

**Bereits umgesetzt (M3):** `ferrum-hal-gpu` 3-Plane-Modell (`SoftPipe` + Gen7-Dry-Run), `Rex`-TTY-Grundgerüst (`crates/kernel/src/tty/`),
JetBrains-Mono-`RG8Unorm`-Acryl-Atlas, Live-Telemetrie-Footer, `COM1`-Diagnose-Shell, Magnet-Slide-In & 2-Plane-Exception-Modus.

**Noch offen (M4–M14-Evolutionspfad):**
- [ ] **Echter Hardware-3-Plane-Display-Flip:** Direkte Intel-Gen7-/Gen9-Display-Plane-Programmierung (`Primary` / `SpriteOverlay` / `Cursor`) statt
  reinem `SoftPipe`-Compositing.
- [ ] **Interaktive Tastatur-Eingabe (`M7`):** Anbindung der USB-HID-Tastatur an den TTY-Input-Buffer.
- [ ] **Vollständiges Terminal (`M12`/`M13`):** VT100-/ANSI-Escape-Sequenzen (`vte`) und Nerd-Font-Glyphen jenseits von ASCII `0x20..=0x7E`.
  *(Scrollback-Ringpuffer & Heap-Migration für `GlyphAtlas`/`SPRITE_OVERLAY_BUF`/`FOOTER_BAND_BUF` in M5 abgeschlossen.)*

---

## 4. Memory-Management (UEFI-Memory-Reclaim)

**Aktueller Stand (M5):** Der Zoned Binary Buddy Allocator ([`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)) übernimmt
`EfiConventionalMemory` (Typ 7) und führt nach dem ACPI-Parse gezielt `EfiACPIReclaimMemory` (Typ 9) per `mm::reclaim_acpi_memory()` zurück.
`EfiBootServicesCode/Data` (Typ 3/4), `EfiLoaderCode/Data` (Typ 1/2) und `EfiACPIMemoryNVS` (Typ 10) bleiben bewusst ausgespart (u. a. zum Schutz
aktiver Apple-EFI-/VT-d-Audio-DMA-Puffer auf `A1502`).

**Noch offen:**
- [ ] **Sicheres Reclaimen von `EfiBootServices*` & `EfiLoader*`:** Nach Abschluss der eigenen Treiber-/Audio- und IOMMU-Initialisierung diese
  Regionen gezielt dem `BuddyAllocator` zuführen (mit expliziter Exclusion laufender DMA-/Handoff-Puffer, insbesondere auf `A1502`/VT-d).
- [x] **Kernel-Stack auf `16 KiB` verkleinern (`.bss`- & Stack-Disziplin):** In M6 (`v0.6.0`) in [`crates/kernel/kernel.ld`](../crates/kernel/kernel.ld)
  auf **`16 KiB`** (`16.384 B` hinter `4-KiB`-Guard-Page) reduziert; große Strukturen (`KernelRuntimeState`, `HudRuntimeState`, `UsbBusInventory`,
  `PciDeviceInfo`) auf den Heap ausgelagert und `scripts/check-stack-sizes.py` eingeführt (`.bss` ≈ `344 KiB`). *Follow-up:* `kernel_main` weiter
  von `5,1–6,3 KiB` auf `<= 1.536 B` drücken.
- [ ] **Stack-Sentinel & Live-High-Watermark-Telemetrie (`16-KiB`-Kernel-Stack & `IST1`):** Beim frühen Kernel-Start (`_kernel_start` in
  [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)) den freien Stack-Bereich `__stack_bottom` bis unterhalb des aktiven `RSP` (optional
  auch den `32-KiB`-`DOUBLE_FAULT_STACK` / `IST1` in [`crates/kernel/src/arch/gdt.rs`](../crates/kernel/src/arch/gdt.rs)) mit einem Sentinel-Muster
  (z. B. `0xAA` / `0xAA55_AA55_AA55_AA55`) vorfüllen. Ein Cold-Scan (`#[inline(never)]`) ab `__stack_bottom` bis zum ersten überschriebenen Wort
  ermittelt die reale Peak-Stack-Auslastung (High-Watermark inkl. Apple-EFI-`SetVariable`-Aufrufen und tiefen Grafik-/USB-Pfaden) sowie den
  verbleibenden Headroom zur ungemappten `4-KiB`-`__stack_guard_page` und gibt sie im Shell-Befehl `mem`
  ([`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)) bzw. in `MmKpiSnapshot`
  ([`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)) aus (Software-Ziel: eigener Peak `<= 8–10 KiB` bei `16 KiB` Hardware-Stack).

---

## 5. Zeitzonen-Unterstützung (TZ-Tabelle & lokale Zeit)

**Aktueller Stand (M5):** `ferrum-hal-clock` liest die CMOS-RTC als UTC, berechnet den NOAA-Sonnenstand anhand der 3-Byte-`GeoPosition` (H3 Res 6) aus
dem NVRAM und rechnet UTC mit einer eingebetteten Zeitzonentabelle inkl. DST in lokale Zeit (`date`/`tz`/`clock` & Footer) um.

**Noch offen:**
- [ ] **Optionale Erweiterung der TZ-Regionen:** Bei Bedarf weitere feingranulare IANA-Zeitzonen-Regionen bzw. externe `tzdb.bin`-Unterstützung über
  die ESP ergänzen.

---

## 6. Interrupts, Timer & ACPI (Restpunkte aus M5)

**Bereits umgesetzt (M5 / `v0.5.0`):** Zero-copy `#![no_std]`-ACPI-Parser (RSDP/RSDT/XSDT/MADT/FADT inkl. DSDT-`_S5_`/HPET/MCFG),
`EfiACPIReclaimMemory`-Reclaim, 8259-PIC-Remapping/Maskierung, Local APIC & I/O-APIC, HPET-1000-Hz-Timer (`0x30`), Zero-SIMD-Clobber-IRQ-Fastpaths,
Hybrid-Pacer (`hlt`/RDTSC) sowie System-Shell (`acpi`, `timer`/`irq`/`uptime`, `reboot`, `poweroff`).

**Noch offen:**
- [ ] **Echte MacBook-Hardware-Verifikation (M5):** Verifikation von ACPI-Parser, PIC/LAPIC/IOAPIC, HPET-1000-Hz-Timer, Zero-SIMD-IRQs,
  `reboot`/`poweroff` und lokaler Zeitzone auf `A1181`, `A1278`, `A1425` und `A1502`.
- [ ] **Optionaler kooperativer Scheduler:** Einfacher kooperativer Task-/Coroutine-Scheduler auf Basis des `1000-Hz`-APIC-Timers (bei Bedarf für
  spätere Treiber- oder Shell-Jobs).


