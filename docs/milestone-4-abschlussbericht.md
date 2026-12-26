# ϜerrumΩΣ – Abschlussbericht Milestone 4 (`v0.4.0` / `v0.4.1`)

**Datum:** 23. Dezember 2026
**Build-Ziele:** Dual-EFI `BOOTX64.EFI` (`x86_64-unknown-uefi-sse2` + dyn. AVX) & `BOOTIA32.EFI` (`i686-unknown-uefi-sse2` + 32→64-Bit-Trampolin) sowie LZ4-gepackte ELF64-Kernel `kernel.a1278`, `kernel.a1425`, `kernel.a1502` und `kernel.a1181` (`FRLZ4K\0\x01`, `--release`)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, Cross-Bitness 32/64 ohne `usize`/Rust-`Option`)
**Status Milestone M4:** **Umgesetzt & in QEMU/OVMF-KVM verifiziert** (Zoned Binary Buddy Allocator, eigenes 4-Level-Paging mit `W^X` & `IA32_PAT` Write-Combining, Linux-SLUB-Kernel-Heap & `alloc` inkl. `Box`/`Vec`/`String`; `PAT-WC`- & 5-Byte-NVRAM-Zwischenstände auf **A1278**, **A1425**, **A1502** sowie `v0.4.1` auf **`MacBook5,2` (`A1181`)** bestätigt – finale Hardware-Endabnahme der gepackten `kernel.<modell>`-Artefakte auf A1278/A1425/A1502 noch offen)

---

## 1. Testzusammenfassung (QEMU/OVMF & echte Hardware)

Die dreistufige Speicherverwaltung (`crates/kernel/src/mm/`) wurde ohne externe Fremd-Crates implementiert und sowohl in QEMU/OVMF-KVM als auch in Teil- und Vorabläufen auf echter MacBook-Hardware geprüft:

| Umgebung / Gerät | Getesteter Stand | Auflösung / Paging | Ergebnis & Beobachtungen |
| --- | --- | --- | --- |
| **QEMU / OVMF-KVM (`-m 512M`)** | `v0.4.0` / `v0.4.1` (`kernel.a1278`) | `1280×800`, `PAT-WC`, `W^X:ON` | **OK** – `ZoneDma32`-Fallback, SLUB-Selbsttest (`Box`/`Vec`/`String`), `heap --bench` & `NULL-GUARD`-`#PF` bestanden |
| **QEMU / OVMF-KVM (`-m 6144M`)** | `v0.4.0` / `v0.4.1` (`kernel.a1278`) | `1280×800`, `PAT-WC`, `W^X:ON` | **OK** – `DMA32` (`< 4 GiB`) / `NORM` (`>= 4 GiB`) sauber getrennt, `ZoneNormal` bevorzugt für SLUB & Page-Tables |
| **MacBook Pro A1278** (`MacBookPro9,2`) | `v0.4.31+3c0b004` (`A1278-20261223-100127-boot.log`) | `1280×800` (1×), `PAT-WC` | **Vorabstand OK** – `splash_init_ms` `959 ms → 429 ms`, `~1,5 s` Bootdauer, `120 fps`; Test mit finalem LZ4-`kernel.a1278` offen |
| **MacBook Pro A1425** (`MacBookPro10,2`) | `v0.4.31+3c0b004` (`A1425-20261223-100322-boot.log`) | `2560×1600` (2× Retina), `PAT-WC` | **Vorabstand OK** – `splash_init_ms` `1.499 ms → 1.181 ms`, `~1,5 s` Bootdauer, `120 fps`; Test mit finalem LZ4-`kernel.a1425` offen |
| **MacBook Pro A1502** (`MacBookPro12,1`) | `v0.4.31+3c0b004` (`A1502-20261223-100423-boot.log`) | `2560×1600` (2× Retina), `PAT-WC` | **Vorabstand OK** – `BootConfig=0x63` (`3.338 ms` gelernt), `splash_init_ms=622 ms`, `~1,5 s` Bootdauer, `120 fps`, Ton aktiv; finaler LZ4-Test offen |
| **MacBook A1181** (`MacBook5,2`, Core 2 Duo) | `v0.4.1` (`kernel.a1181`, Dual-EFI) | `1280×800` (1×), `PAT-WC` | **OK** – SSE2-Bootloader + `kernel.a1181` ohne AVX/SSE4.1, Nvidia MCP79 (`10DE:0AC0`) + Realtek-Audio aktiv, `2,0 s` Bootdauer, `101 fps` |

---

## 2. Erreichte Ergebnisse in Milestone 4

Die detaillierte Architektur und alle HUD-/Shell-Kennzahlen der Speicherverwaltung sind ergänzend in [`docs/memory-kpis.md`](memory-kpis.md) dokumentiert.

### 2.1 Physischer Frame-Allocator (`mm/buddy.rs`)
- **Linux-inspirierter Zoned Binary Buddy Allocator (0 externe Crates):**
  - Trennt physischen RAM strikt in **`ZoneDma32`** (`64 KiB .. 4 GiB`, für 32-Bit-PCI-DMA-Controller und als Fallback auf Systemen `<= 4 GiB`) und **`ZoneNormal`** (`>= 4 GiB`, bevorzugt über `ZonePolicy::NormalPreferred` auf 8-/16-GiB-MacBooks).
  - Verwaltet Zweierpotenz-Blöcke der Orders `0..=10` (`4 KiB .. 4 MiB`) über intrusive 16-Byte-`FreeBlockHeader` (`magic = 0xB0DD`, 0 Bytes Extra-RAM für freie Seiten) und eine kompakte 1-Bit-pro-PFN-State-Bitmap (`O(1)`-XOR-Coalescing via `buddy_pfn = pfn ^ (1 << order)`).
- **Konservativer DMA- & Handoff-Schutz:**
  - Übernimmt ausschließlich `EfiConventionalMemory` (UEFI-Typ `7`) unter explizitem Ausschluss von Kernel-ELF, `BootInfo`, UEFI-Memory-Map, Splash-Backbuffer/Sprites, Audio-Ring-DMA sowie RSDP/SMBIOS.
  - `EfiBootServicesCode/Data` (Typ `3`/`4`) bleibt bewusst unangetastet, damit über `EFI_PCI_IO_PROTOCOL` gemappte VT-d-/Audio-DMA-Puffer (insbesondere auf dem `A1502`) nach `ExitBootServices()` nicht überschrieben werden.

### 2.2 4-Level-Paging, `W^X` & Framebuffer `IA32_PAT` Write-Combining (`mm/paging.rs`)
- **Eigene gehärtete 4-Level-Seitentabellen (`CR3`):**
  - Ersetzt die flachen Firmware-Tabellen durch ein eigenes 1:1-Identity-Mapping mit dynamischer `MAXPHYADDR`-Maskierung aus `CPUID.80000008H` (`36 Bit` auf Ivy Bridge `A1278`/`A1425`, `39 Bit` auf Broadwell `A1502` – verhindert `#PF (RSVD)`).
  - Nutzt **2-MiB-HugePages** für zusammenhängenden RAM (minimaler Page-Table-Footprint & geringe TLB-Last) und feingranulare **4-KiB-Pages** für Kernel-Segmente, Guard-Pages und MMIO.
- **Speicherschutz (`W^X` & Guard-Pages):**
  - Aktiviert `EFER.NXE` und `CR0.WP`: `.text` ist `R+X`, `.rodata` ist `R+NX`, `.data`/`.bss` sind `R+W+NX`; `EfiRuntimeServicesCode` bleibt gezielt für NVRAM-`SetVariable` ausführbar.
  - Entmappt explizit die virtuelle Null-Seite (`0x0000_0000`, `null_guard=true`) sowie `__stack_guard_page` unterhalb des Kernel-Stacks (`stack_guard=true`, fängt Stack-Overflows deterministisch über `#PF` bzw. `IST1` ab).
- **Behebung des Apple-EFI-`MTRR=UC`-Flaschenhalses (`FB:PAT-WC`):**
  - Da Apple EFI und OVMF den GOP-Framebuffer in den MTRRs als `Uncacheable (UC)` markieren (vgl. [`docs/audio-benchmarks.md` §5](audio-benchmarks.md#5-gop-framebuffer-cache-mtrr-befund-ab-v030)), programmiert der Kernel `IA32_PAT` (`MSR 0x277`, Slot `PA4 = 0x01`) auf **Write-Combining (`WC`)** um.
  - Auf `A1278`, `A1425` (Retina `2560×1600`) und `A1502` (Retina `2560×1600`) stieg die Bildrate dadurch von `~60 fps` auf **`120 fps`** bei einer Verkürzung der gesamten Bootdauer auf **`~1,5 s`**.

### 2.3 Linux-SLUB-Kernel-Heap & `alloc`-Integration (`mm/slub.rs`)
- **Headerfreier $O(1)$-SLUB-Allocator (`#[global_allocator]`):**
  - 11 feste Größenklassen (`8, 16, 32, 64, 96, 128, 192, 256, 512, 1024, 2048 B`) mit 64-Byte-aligned `SlabPageHeader` am Seitenanfang (`Order 0 = 4 KiB` bis `512 B`, `Order 2 = 16 KiB` für `1024`/`2048 B`) und **0 Bytes Objekt-Header** in belegten Slots.
  - Anforderungen `> 2048 B` (oder mit höherem Alignment) werden nahtlos über den Direct-Buddy-Pfad (`2^order` Seiten) bedient; leere Slabs kehren mit 1-Slab-Hysterese in den Buddy zurück.
  - `IrqSpinLock` (`mm/sync.rs`) sichert Buddy und SLUB interruptfest über `pushfq; cli` + `RFLAGS`-Restore ab.
- **Selbsttest, HUD-Telemetrie & Shell:**
  - Automatisierter Boot-Selbsttest (`verify_alloc_primitives`) prüft `Box`, wachsende `Vec`-Reallokationen, `String`/`format!` sowie Großobjekte vor dem HUD-Start.
  - Rechte HUD-Split-Card (`MEMORY & LINUX-SLUB HEAP KPIs`), `10-Hz`-Footer und die `COM1`-Shell-Befehle `mem`, `heap` und `heap --bench` (`3.000` gemischte Ops inkl. `RDTSC`-Zyklen/Nanosekunden und Prüfsumme) machen alle Speicher-KPIs live sichtbar.

### 2.4 Bonus-Pakete in `v0.4.0` & `v0.4.1`
- **LZ4-Kernel-Kompression (`FRLZ4K\0\x01`):** `scripts/pack-kernel.py` packt die ELF64-Kernels deterministisch als Raw-LZ4-Block mit IEEE-CRC-32 (`EFI/BOOT/kernel.<modell>`); `ferrum_common::kimg` prüft und entpackt sie im Bootloader vor dem ELF-Loading.
- **5-Byte-NVRAM-Spezifikation ([`docs/NVRAM_SPEC.md`](NVRAM_SPEC.md)) & Solar-Clock (`ferrum-hal-clock`):**
  - Streng per Feature-Gate getrennte NVRAM-HAL (`ferrum-hal-nvram`): Bootloader rein lesend (`BootConfig` `1 B`, `ChimeVolume` `1 B`, Guard für fehlendes `QueryVariableInfo` unter Apple EFI 1.10 `0x0001000A`); Kernel liest `GeoPosition` (`3 B` H3 Resolution 6), berechnet über CMOS-RTC (UTC) den astronomischen NOAA-Sonnenstand für das Tag-/Nacht-`LightingRig` und schreibt die gelernte Bootdauer mit **2-Stufen-Wear-Leveling** in `BootConfig` zurück.
  - Entfernen der alten `10,1-s`-Simulationsbremse (Bootsteps laufen in Echtzeit; Hintergrund-Chime dezent ausgesteuert).
- **DDSP-Stufe-A-Audio-Toolchain (`tools/audio-ddsp/`):** Offline-Multi-Scale-STFT-Optimierung + Rust-Codegen und Jury-/Schur-Biquad-Stabilitätstests für `ferrum_common::audio_dt`.
- **Dual-EFI & MacBook `A1181` (`v0.4.1`, `BootInfo` ABI v7):**
  - `BOOTX64.EFI` startet als reines SSE2-Binary mit bedingtem `CPUID`-AVX-Unlock; `BOOTIA32.EFI` ergänzt Apple-UGA-Support und schaltet über `trampoline32.rs` (`24-KiB`-Identity-Map `0..4 GiB`) in den 64-Bit Long Mode.
  - Neuer `kernel.a1181` (`x86_64-unknown-none-core2`, kein AVX/SSE4.1) und Audio-Strategie `realtek.rs` (`ALC885`/`ALC889A` + `AZX_DCAPS_CORBRP_SELF_CLEAR` für Nvidia MCP79 `10DE:0AC0`), erfolgreich auf echtem `MacBook5,2` verifiziert.

---

## 3. Durchgeführte Verifikationen

- **Formatierung & Linting:** `make check`, `make clippy` (`-D warnings` über Host, Dual-EFI `x86_64`/`i686` und alle 4 Bare-Metal-Kernel-Targets sowie featureloser Host-Clippy) — **grün** (0 Warnungen).
- **Host-Unit-Tests (`make test`):** Buddy-Split/XOR-Coalescing, Zonentrennung (`Dma32`/`Normal`), 4-Level-PageTable-Builder (`2 MiB`/`4 KiB`, `W^X`, `PAT-WC`, `MAXPHYADDR`-Maske), SLUB-Klassenallokation/Hysterese, LZ4+CRC-32-Container (`kimg`), 5-Byte-NVRAM-Wear-Leveling, H3-Res-6-Koordinaten (Hamburg/Berlin/München), NOAA-Sonnenstand und Cross-Bitness-`BootInfo`-ABI-v7-Layout (`400 B`).
- **QEMU/OVMF-KVM:**
  - `-m 512M` & `-m 6144M`: Sauberer Boot bis ins „Forge Glass“-HUD, `verify_alloc_primitives: OK`, `FB:PAT-WC`, `W^X:ON`, `heap --bench` ohne Fehler/Leaks.
  - Gezielter Fault-Test (`Del` / Null-Pointer-Zugriff): Löst erwartungsgemäß `#PF` auf der entmappten `NULL-GUARD`-Seite (`CR2 = 0x0`) mit zentraler Fehler-Krabbe im 2-Plane-Exception-Modus aus.
- **Echte Hardware:**
  - **A1278, A1425, A1502:** Zwischenstände `v0.4.29` und `v0.4.31` (mit aktivem `PAT-WC` und 5-Byte-NVRAM) per USB-Stick getestet (`120 fps`, `~1,5 s` Bootzeit; Bootlogs in [`docs/audio-benchmarks.md`](audio-benchmarks.md)).
  - **A1181 (`MacBook5,2`):** Mit `v0.4.1` vollständig per USB-Stick verifiziert (`1280×800`, NVRAM, MCP79/Realtek-Ton, `2,0 s` Bootzeit, `101 fps`).

---

## 4. Offene Punkte & Übergang zu Milestone 5

1. **Hardware-Endabnahme der finalen `v0.4.0`/`v0.4.1`-Release-Kernels auf A1278, A1425 und A1502:** Nach dem Hinzufügen der `#[inline(never)]`-Cold-Path-Trennung und der LZ4-`kernel.<modell>`-Kompression steht der abschließende USB-Gegenlauf auf diesen drei Geräten (exakte `boot_ms`-/`frame_us`-Einzelwerte sowie `DMA32`/`NORM`-Anzeige bei 8/16 GiB RAM) noch aus.
2. **Console-Heap-Migration & `.bss`-Schrumpfung (in Milestone 5 Phase 2 umgesetzt):** Auslagerung von `SPRITE_OVERLAY_BUF`, `GLYPH_ATLAS` und `FOOTER_BAND_BUF` aus `.bss` in `ZoneNormal` (`MAX_ORDER = 12`) sowie Umbau von `TtySessionServer` und `shell_cmd.rs` auf dynamische `alloc`-Container (`VecDeque<String>`, `String`).
3. **A1181-Restpunkte ([`docs/backlog-plan.md` §1](backlog-plan.md#1-macbook-a1181-restpunkte-aus-a1181-planmd)):** 32-Bit-EFI-End-to-End-Test (`OVMF32.fd` / `MacBook2,1`), 32-Bit-NVRAM-Schreibpfad sowie ältere Intel-`ICH7-M`/`ICH8-M`-Audio-Hardware (`STAC9221`).
4. **Nächster Meilenstein:** **Milestone M5 – Interrupts, Timer, ACPI** ([`docs/milestone-5-abschlussbericht.md`](milestone-5-abschlussbericht.md)).
