# M6 – Phase 1: Kernel-Stack auf `16 KiB` verkleinern & Stack-Frame-Disziplin

**Master-Plan:** [`M6.md`](M6.md) · **Nächste Phase:**
[`M6-phase-2-release-slub-hardening.md`](M6-phase-2-release-slub-hardening.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** `v0.5.0`-Basis auf `dev` (Zoned Binary Buddy & SLUB-Heap aus
M4/M5 aktiv)

---

## 1. Zielsetzung & Motivation

Aktuell reserviert [`crates/kernel/kernel.ld`](../../crates/kernel/kernel.ld) **`64 KiB`** Kernel-Stack
(`__stack_bottom`..`__stack_top`) hinter der ungemappten `4-KiB`-`__stack_guard_page`. Ursache waren
historisch gewachsene lokale Strukturen in [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs) (vor
Verfügbarkeit des SLUB-Heaps) sowie temporäre Format- und Grafik-Caches auf dem Stack.

Bevor in Milestone M6 umfangreiche neue Subsystem-Zustände (`PciTopology` mit bis zu `64` PCI-Funktionen und
`UsbSubsystem` mit mehreren Host-Controllern und enumerierten Geräten) hinzukommen, setzt Phase 1 den offenen
Backlog-Punkt aus [`docs/backlog-plan.md` §4.2](../backlog-plan.md) um:

1. **Entschlackung von `kernel_main` (`< 1,5 KiB` eigener Stack-Frame):** Alle langlebigen Laufzeitstrukturen
   nach `mm::init()` wandern in eine dedizierte, heap-allozierte Struktur `Box<KernelRuntimeState>` (ohne
   großes Return-by-Value-Kopieren über den Stack).
2. **Schrumpfung des Kernel-Stacks von `64 KiB` auf `16 KiB` (`16.384 Bytes`):** Spart `48 KiB` statisches
   `.bss` pro Kernel-Image und hält die Call-Tiefe diszipliniert analog zum Linux-x86_64-Kernel
   (`THREAD_SIZE = 16 KiB`).
3. **Automatisiertes Build-Gate (`scripts/check-stack-sizes.py`):** Prüft bei jedem Release-Kernel-Build
   (`a1181`, `a1278`, `a1425`, `a1502`), dass keine einzelne Funktion das Stack-Frame-Budget
   (`<= 2.048 Bytes`) sprengt – verhindert zuverlässig Hardware-Double-Faults (`#DF`) wie den kürzlich
   behobenen `24-KiB`-Frame-Bug auf `A1502`.

---

## 2. Sicherheits- & Architektur-Leitplanken

> [!CAUTION]
> **Kein Return-by-Value großer Structs bei `Box::new(...)`!**
> Im Debug-Build (und teils selbst unter `opt-level = 3`) allokiert `Box::new(LargeStruct { ... })` das RValue
> zuerst auf dem Stack des Aufrufers und kopiert es anschließend in den Heap!
> - `KernelRuntimeState` darf daher entweder nur kompakte Felder (`<= 1–2 KiB` gesamt) bündeln und große
>   Sub-Arrays als `Vec<T>` / eigene `Box<T>` halten, **oder** über `#[inline(never)]`-Phasen-Helfer
>   schrittweise befüllt werden, deren Einzelframes jeweils `< 1 KiB` bleiben.

### Schutz des Crash- & Exception-Pfads (`IST1`)

> [!IMPORTANT]
> **Unabhängiger `IST1`-Exception-Stack bleibt unangetastet:**
> - Der `32-KiB`-`IST1`-Stack in [`crates/kernel/src/arch/gdt.rs`](../../crates/kernel/src/arch/gdt.rs) für
>   `#DF` (Double Fault) sowie `CURSOR_PLANE_BUF` (`256 KiB` in `.bss`) bleiben vollständig erhalten.
> - Falls der `16-KiB`-Kernel-Stack jemals überlaufen sollte, trifft `rsp` deterministisch die ungemappte
>   `__stack_guard_page`, und der Handler erkennt den Stack-Guard-Treffer über `mm::stack_guard_range()`
>   sauber als lila Crash-Krabbe (`PF PAGE FAULT`).

### L1I-Cache-Disziplin (`AGENTS.md`)

> [!NOTE]
> **Cold-Init außerhalb der 120-Hz-Hauptschleife:**
> Wegen globalem `lto = true` + `codegen-units = 1` werden die ausgelagerten Boot-Init-Schritte
> (`early_init_mm_and_irqs`, `init_phase_c_runtime`) explizit mit `#[inline(never)]` markiert. So überlappen
> sich deren temporäre `StackBuf`-Instanzen nicht mit dem Frame von `kernel_main`, und der heiße 120-Hz-Loop
> bleibt optimal im `32-KiB`-L1I-Cache.

---

## 3. Speicher- & Stack-Layout nach Phase 1

```mermaid
flowchart LR
    subgraph BSS[".bss Sektion (4-KiB-aligned)"]
        STATIC["Statische Kernel-Daten\nCURSOR_PLANE_BUF (256 KiB)\nIDT / GDT / IST1 (32 KiB)\nROW_SCRATCH_BUF (10 KiB)"]
        GUARD["__stack_guard_page\n4 KiB UNMAPPED\n(löst #PF aus)"]
        KSTACK["Kernel-Stack\n__stack_bottom .. __stack_top\n16 KiB (statt 64 KiB)"]
    end

    subgraph HEAP["SLUB / Buddy Heap (ZoneNormal bevorzugt)"]
        RT["Box<KernelRuntimeState>\nPipeA, GpuProbe, AcpiInfo,\nSolarCache, NvramStore, MemMap,\nspäter M6: PciTopology + UsbState"]
        BUFS["Vec-Offscreen-Puffer\nSPRITE_OVERLAY_BUF\nFOOTER_BAND_BUF\nGLYPH_ATLAS"]
    end

    KSTACK -->|"Pointer (8 B)"| RT
    RT --> BUFS
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Linker-Skript & Paging-Verifikation

#### [MODIFY] [`crates/kernel/kernel.ld`](../../crates/kernel/kernel.ld)
- Ändert die Stack-Größe von `65536` (`64 KiB`) auf `16384` (`16 KiB`) und aktualisiert den
  Kopfbereichs-Kommentar:
  ```ld
      .bss ALIGN(16384) : {
          __bss_start = .;
          *(.bss .bss.*)
          *(COMMON)
          . = ALIGN(4096);
          __stack_guard_page = .;
          . += 4096;
          __stack_bottom = .;
          . += 16384;
          __stack_top = .;
          __bss_end = .;
      }
  ```
- `mm::init()` liest die Linker-Symbole `__stack_guard_page`, `__stack_bottom` und `__stack_top` bereits
  symbolisch aus `KernelLayout::from_linker_symbols()`, sodass Guard-Page-Unmapping und `stack_guard_range()`
  ohne Hardcoding automatisch mitwandern.

---

### 4.2 Aufteilung von `kernel_main` & Heap-State (`crates/kernel/src/main.rs`)

#### [MODIFY] [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs)
1. **Isolierte `#[inline(never)]`-Boot-Logging-Helfer:**
   - `fn log_mm_init_report(report: &mm::MmInitReport, tty_srv: &mut tty::TtySessionServer)` (kapselt
     `StackBuf::<256>` lokal; Stack wird vor Rückkehr sofort freigegeben).
   - `fn log_acpi_and_irq_init(acpi: &arch::acpi::AcpiInfo, reclaimed_pages: u64, irq: &arch::IrqTimerInitReport, if_flag: u8, tty_srv: &mut tty::TtySessionServer)`
     (kapselt `StackBuf::<224>` lokal).
   - `fn log_rtc_nvram_and_mtrr(...)` (kapselt `StackBuf::<192>` lokal).
2. **Einführung von `KernelRuntimeState` (auf dem Heap nach `mm::init()`):**
   ```rust
   struct KernelRuntimeState {
       acpi_info: arch::acpi::AcpiInfo,
       reclaimed_acpi_pages: u64,
       nvram_store: NvramKernelStore<EfiRuntimeNvramBackend>,
       geo_info: ferrum_hal::nvram::GeoReadResult,
       solar_cache: SolarRamCache,
       rtc_now: ferrum_hal::clock::UtcDateTime,
       local_now: ferrum_hal::clock::LocalDateTime,
       solar_state: Option<SolarDayState>,
       last_memmap: graphics::diag::MemoryMapSummary,
       nvram_commit_msg: alloc::string::String,
       #[cfg(any(
           feature = "target-a1181",
           feature = "target-a1278",
           feature = "target-a1425",
           feature = "target-a1502"
       ))]
       hud: HudRuntimeState,
   }
   ```
   - `HudRuntimeState` bündelt `soft_pipe: SoftwareDisplayPipeA`, `gpu_info: GpuProbeInfo`, Panel-Geometrie
     (`panel_x`, `panel_y_target`, `panel_w`, `panel_h`, `panel_stride_px`, `panel_corner_r`),
     `slide_spring: MagneticSpringDamper`, `sprite_overlay_buf: Vec<u32>`, `footer_band_buf: Vec<u32>` sowie
     die Pacer-/FPS-Zähler.
   - `nvram_commit_msg` nutzt nun `String` (mit `String::with_capacity(96)`) statt `StackBuf::<96>` auf dem
     Stack.
3. **Aktualisierung der `mem`-Diagnoseausgabe (`crates/kernel/src/graphics/shell_cmd.rs`):**
   - Weist in `mem` explizit die aktive Kernel-Stack-Spanne (`16 KiB` + `4 KiB Guard`) aus
     (`__stack_top - __stack_bottom`).

---

### 4.3 Automatisierter Stack-Budget-Check (`scripts/check-stack-sizes.py`)

#### [NEW] `scripts/check-stack-sizes.py`
- Reines Python-3-Standardbibliotheks-Skript:
  - Analysiert alle ELF64-Binaries unter `target/x86_64-unknown-none-*/release/ferrum-kernel` (bzw. übergebene
    Pfade) mittels `llvm-objdump -d` (automatische Erkennung im Rustup-Toolchain-Sysroot oder System-`PATH`,
    Fallback `objdump -d`).
  - Parst Funktionssymbole und alle Stack-Allokationsinstruktionen (`sub rsp, 0x...` sowie `add rsp, -0x...`).
  - Prüft außerdem per `llvm-nm` / ELF-Symboltabelle, dass `__stack_top - __stack_bottom == 16384` und
    `__stack_bottom - __stack_guard_page == 4096` gilt.
  - Gibt die **Top-10 größten Stack-Frames** pro Kernel tabellarisch aus und bricht mit Exit-Code `1` ab,
    falls:
    - irgendeine Funktion `> 2.048 Bytes` (`MAX_FN_FRAME_BYTES = 2048`) reserviert, oder
    - `kernel_main` `> 1.536 Bytes` reserviert.

#### [MODIFY] [`Makefile`](../../Makefile)
- Neues Ziel `stack-check` (aufgerufen am Ende von `kernels-release`):
  ```makefile
  kernels-release:
  	$(MAKE) PROFILE=release kernels
  	python3 scripts/check-stack-sizes.py
  ```

---

## 5. Verifikation & Abnahmekriterien (Phase 1)

1. **Build- & Stack-Budget-Gate:**
   - `make kernels-release` baut alle vier Ziel-Kernel (`a1181`, `a1278`, `a1425`, `a1502`) fehlerfrei;
     `check-stack-sizes.py` bestätigt `__stack_top - __stack_bottom = 16384 B`, `kernel_main < 1536 B` und
     alle Funktionen `<= 2048 B`.
   - `size target/x86_64-unknown-none-*/release/ferrum-kernel` zeigt eine weitere `.bss`-Reduktion um
     `~48 KiB` auf allen vier Targets (`~322 KiB`).
2. **Host-Tests & Clippy:**
   - `make test` und `make clippy` (inkl. featurelosem Host-Lauf
     `cargo clippy -p ferrum-common -p ferrum-kernel -- -D warnings`) laufen ohne Warnung durch.
3. **QEMU-Laufzeit- & Guard-Page-Test:**
   - Vollständiger Boot in QEMU/OVMF inkl. Audio-Chime, Magnet-Slide-In, `1000-Hz`-APIC-Timer-IRQs (die auf
     dem aktiven `16-KiB`-Kernel-Stack eintreten!) sowie Ausführen aller intensiven `COM1`-Befehle (`acpi`,
     `mem --top`, `heap --bench`, `date`, `trap bp` / `trap panic`).
