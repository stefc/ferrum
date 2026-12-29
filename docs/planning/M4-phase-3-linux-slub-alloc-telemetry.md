# Milestone M4 – Phase 3: Linux-SLUB-Kernel-Heap, `alloc` & Live-Speicher-KPIs

## 1. Zielsetzung

Macht Rusts `alloc`-Crate (`Box`, `Vec`, `String`, `format!`) über einen eigenen, headerfreien
$O(1)$-Linux-SLUB-Allocator im Kernel nutzbar und präsentiert alle Buddy-, Paging- und SLUB-Kennzahlen
live im „Forge Glass“-HUD sowie in der `COM1`-Shell.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/mm/slub.rs` & `crates/kernel/src/mm/mod.rs`:
  - `#[global_allocator]` ohne externe Crates: `11` feste Größenklassen (`8, 16, 32, 64, 96, 128, 192,
    256, 512, 1024, 2048 B`) mit 64-B-aligned `SlabPageHeader` am Seitenanfang (`Order 0` bis `512 B`,
    `Order 2` = `16 KiB` für `1024`/`2048 B`) und **`0 B` Objekt-Header** pro Slot.
  - Direct-Buddy-Pfad für Anforderungen `> 2048 B` oder hohes Alignment; `1`-Slab-Hysterese verhindert
    Slab-Thrashing beim Freigeben.
  - Boot-Selbsttest `verify_alloc_primitives` (`Box`, wachsende `Vec`-Reallokationen, `String`/`format!`
    und Großobjekte).
- `crates/kernel/src/graphics/{diag.rs,footer.rs,shell_cmd.rs}` & `docs/arch/memory-kpis.md`:
  - Rechte HUD-Split-Card (`MEMORY & LINUX-SLUB HEAP KPIs`), `10-Hz`-Footer-Telemetrie und
    `COM1`-Befehle `mem`, `heap` sowie `heap --bench` (`3.000` gemischte Ops inkl. `RDTSC`-Zyklen,
    Nanosekunden und Prüfsumme).

## 3. Pflicht-Unit-Tests & Checks

- Host-Unit-Tests für alle `11` SLUB-Klassen, Direct-Buddy-Fallback, Alignment-Grenzfälle und
  Slab-Hysterese.
- QEMU-Lauf bestätigt `verify_alloc_primitives: OK` und `heap --bench` ohne Leaks oder Korruption.

## 4. Phasen-Gate

- `Box`, `Vec` und `String` funktionieren stabil im Kernel; alle KPIs sind live in HUD und Shell
  abrufbar (Dokumentation: [`docs/arch/memory-kpis.md`](../arch/memory-kpis.md)).
