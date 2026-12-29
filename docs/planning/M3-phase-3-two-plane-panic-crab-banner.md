# Milestone M3 – Phase 3: 2-Plane-Exception- & Panic-Screen (Fehler-Krabbe & Spline-Banner)

## 1. Zielsetzung

Macht jede CPU-Exception und jeden Rust-`panic!` ohne externen Debugger oder serielle Konsole direkt
auf dem MacBook-Display klar erkennbar — mit farbcodierter Fehler-Krabbe, überlappungsfreiem
Brand-Spline-Banner, sofortigem HDA-Stop und parallelem `COM1`-Registerdump.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/panic.rs`:
  - Implementiert den `#[panic_handler]` sowie den zentralen Exception-Renderpfad ohne Heap-Allokation
    und ohne VRAM-Reads.
  - Schaltet in den **2-Plane-Exception-Modus**: deaktiviert `SPRCTL_A`, restauriert die
    `Primary Plane` auf den dunklen RAM-Backbuffer und positioniert eine **`256×256` Premultiplied
    `ARGB8888`-Fehler-Krabbe** zentriert in der `Cursor Plane` (**blau** = diagnostisch/`#BP`,
    **gelb** = Warnung/`panic!`, **lila** = fatal `#GP`/`#PF`/`#DF`).
  - Zeichnet ab `y >= 67 %` den großen Brand-Spline-Fehlerbanner (`0 px` Überlappung, ohne `#`-Zeichen:
    `GP FAULT`, `PF PAGE FAULT`, `DF DOUBLE FAULT`), stoppt HDA-DMA sofort und schreibt den
    Register-/Backtrace-Dump auf `COM1`.
- `crates/boot/src/uefi.rs` & `crates/kernel/src/main.rs`:
  - Boot-Taste `Del`/`⌫` setzt `BootMode::FaultTest` zur Hardware-Demonstration des Fault-Screens.

## 3. Pflicht-Unit-Tests & Checks

- `planes::tests::exception_mode_disables_sprite_and_centers_256_cursor` in `ferrum-kernel --lib`.
- QEMU/OVMF-Test über `trap bp`, `trap panic` und `trap gp` bestätigt alle 3 Schweregrade und
  `[EXC-PLANE] spr_enabled=false cur_mode=256x256_ARGB cur_pos=(512,272)`.

## 4. Phasen-Gate

- Exceptions und Panics enden stabil im 2-Plane-Crash-Screen mit stummgeschaltetem HDA-DMA und
  vollständigem `COM1`-Log.
