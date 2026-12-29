# M10 – Phase 2: Kernel-Modularisierung, `hud_loop`-Aufspaltung, Service-Locks & Stack-Sentinel (`[TD-03]`, `[TD-05]`, `[TD-11]`, `[TD-14]`, `[TD-18]`, Backlog §4)

**Master-Plan:** [`M10.md`](M10.md) · **Vorherige Phase:**
[`M10-phase-1-m11-higher-half-dma-bridge.md`](M10-phase-1-m11-higher-half-dma-bridge.md) · **Nächste Phase:**
[`M10-phase-3-sub2s-boot-splash-automount-usb.md`](M10-phase-3-sub2s-boot-splash-automount-usb.md)  
**Ziel-Release:** `v0.10.0` · **Abgedeckte Backlog-Tickets:** `[TD-03]`, `[TD-04]` (Glas-Restauration),
`[TD-05]`, `[TD-11]`, `[TD-14]`, `[TD-18]` (Service-Locks), Backlog §4 (Stack-Sentinel)

---

## 1. Zielsetzung & Motivation

Phase 2 räumt die größte verbleibende Struktur- und Wartbarkeitsschuld im Kernel ab und schafft gleichzeitig
die Thread-/Core-Sicherheit für **`AP1` (Phase 4)** und **Syscall-Services (M11)**:

1. **Aufteilung der monolithischen `hud_loop.rs` (`3.592 LOC`) & Angleichung `lib.rs` ↔ `main.rs` (`[TD-03]`,
   `[TD-11]`):**
   Zerlegung von `crates/kernel/src/hud_loop.rs` in ein sauber geschnittenes Modulverzeichnis
   `crates/kernel/src/hud/`, das auch über `lib.rs` eingebunden ist, sodass Konsolen-Geometrie,
   Cursor-Clipping, Fokus-Historie und Glas-Restauration direkt in `cargo test -p ferrum-kernel --lib` laufen.
2. **Feingranulare `IrqSpinLock`-Kapselung geteilter Kernel-Services (`[TD-18]`):**
   Löst `SessionManager` (für `CAP_TTY_OUT` & Nord-Logs), `VfsState` und das neue `BootStageTimeline`-Array
   aus dem exklusiven lokalen `&mut`-Stack-Borrow der Grafik-Schleife heraus (strikte, zyklenfreie
   Lock-Ordnung!), ohne unnötige Contention im `120-Hz`-Render-Pfad.
3. **Konsolidierung von Altlasten, Lints & Glas-Restauration (`[TD-04]`, `[TD-05]`, `[TD-14]`):**
   - Eine einzige farbformat- (`PixelFormat::Bgr` & `Rgb`) und `SPRITE_DEFAULT_COLOR_KEY`-kollisionssichere
     Smoked-Paper-Glass-Restaurationsfunktion für Viewport-, Prompt- und Cursor-Dirty-Rects.
   - Abbau pauschaler `#![allow(dead_code)]`-Attribute in `tty/` und `fs/`, Entfernung verwaister Artefakte
     (`targets/x86_64-unknown-uefi-avx.json`, leeres `virtio-gpu`-Feature) und Bereinigung von
     `clippy::too_many_arguments` mittels Parameter-Structs.
4. **Live-Stack-Sentinel & statischer Call-Chain-Stack-Check (Backlog §4, `[TD-05]`):**
   - Vorfüllen des freien `16-KiB`-Kernel-Stacks (`__stack_bottom .. RSP - 128`) und des
     `32-KiB`-`DOUBLE_FAULT_STACK` (`IST1`) beim Start mit `0xAA55_AA55_AA55_AA55`; ein
     `#[inline(never)]`-Cold-Scanner ermittelt den realen High-Watermark-Peak (inkl.
     UEFI-`SetVariable`-Aufrufen!) für `MmKpiSnapshot` und den Shell-Befehl `mem`.
   - Erweiterung von `scripts/check-stack-sizes.py` um eine Call-Graph-Tiefenanalyse über `llvm-objdump -d`,
     damit tiefe Ketten früh auffallen (Entscheidungsbasis für `8-KiB`- vs. `16-KiB`-Syscall-Stacks in M11).

---

## 2. Betroffene Crates & Dateien

- **`crates/kernel/src/{lib.rs,main.rs,runtime.rs,platform.rs}`:**
  - Gemeinsamer Modulbaum; Verlagerung nicht benötigter `static mut`-Altlasten bzw. saubere Kapselung von
    `CURSOR_PLANE_BUF` für den `IST1`-Crash-Pfad.
- **`crates/kernel/src/hud/` (ersetzt `hud_loop.rs`):**
  - `mod.rs`: Öffentliche Schnittstelle & gemeinsame Typen (`HudViewportGeometry`, `DirtyBandSpec`).
  - `geometry.rs`: Reine, Host-testbare Layout-Berechnung (Normal vs. Fullscreen vs. `:vsplit` vorbereitet für
    Phase 5).
  - `glass.rs`: Einheitliche `restore_smoked_glass_rect(...)` (`Bgr`/`Rgb`- & Colorkey-sicher).
  - `transition.rs`: 2D-Kompass-Slides (`MagneticSpringDamper`) & Zero-Gap-Fullscreen-Crossfade + optionale
    Freigabe/Wiederverwendung von `sprite_prev_buf` (`[TD-13]`).
  - `cursor.rs`: Kontrastinvertierender Ember-Cursor (`best_contrast_ink_rgb`) & Aura-Dirty-Rect.
  - `dispatch.rs`: Tastatur-/Shortcut-/`COM1`-Routing & Shell-Aufruf.
  - `loop_tick.rs`: Frame-Pacing (`pace_frame`) & `CoopScheduler`-Anbindung.
- **`crates/kernel/src/mm/stack_probe.rs` & `scripts/check-stack-sizes.py`:**
  - Bare-Metal-Sentinel-Init + `scan_stack_high_watermark()` (`used_bytes`, `headroom_bytes` für `BSP`, `IST1`
    und ab Phase 4 `AP1`).
  - Statischer Call-Graph-Max-Path-Report in `scripts/check-stack-sizes.py`.

---

## 3. Architektur- & Sicherheits-Invarianten

> [!WARNING]
> **1. Strikte Lock-Hierarchie (Deadlock-Freiheit für SMP & IRQs):**
> 1. Niemals innerhalb eines Hardware-IRQ-Stubs (`0x30`, `0x40..=0x4F`) einen Spinlock greifen (IRQs setzen
>    weiterhin ausschließlich Atomics wie `TIMER_TICKS_MS` / `PCI_IRQ_PENDING`).
> 2. Reihenfolge bei verschachtelten `IrqSpinLock`s im Kernel-Kontext: `VFS_LOCK` → `STORAGE/USB` → `PCI_BUS`
>    → `BUDDY_ALLOC` → `PAGING_STATS`; `TTY_SESSIONS_LOCK` wird niemals während blockierender Disk-I/O
>    gehalten (Befehlsausgaben puffern kurz oder schreiben nach I/O-Ende).
> 3. **`alloc_zeroed`-Niche-Regel:** Beim Umbau von `HudRuntimeState` / `KernelRuntimeState` jedes
>    `Option<T>`- und Enum-Feld explizit per `ptr::write` initialisieren.

---

## 4. Pflicht-Unit-Tests (Phase 2)

1. **`crates/kernel/src/hud/geometry.rs` & `glass.rs` (`cargo test -p ferrum-kernel --lib`):**
   - `console_geometry_clips_cleanly_across_non_retina_and_retina_modes`: Prüft Spalten-/Zeilenraster und
     Randabstände für `1280×800` und `2560×1600` (Normal & Fullscreen).
   - `smoked_glass_restore_never_emits_sprite_color_key_in_rgb_or_bgr`: Verifiziert, dass
     `restore_smoked_glass_rect` niemals versehentlich `SPRITE_DEFAULT_COLOR_KEY` erzeugt (keine transparenten
     „Pixellöcher“ im Glas!).
2. **`crates/kernel/src/mm/stack_probe.rs`:**
   - `watermark_scanner_computes_exact_used_and_free_headroom`: Prüft die Sentinel-Auswertung auf
     synthetischen Stack-Arrays (unberührt, halb belegt, fast voll).
3. **`scripts/check-stack-sizes.py`:**
   - Läuft in `make esp-release` über alle vier Kernel-Binaries (`core2`, `ivy`, `broadwell`) mit Exit-Code
     `0` (`<= 2.048 B` Einzelframe, `kernel_main <= 1.536 B`).
