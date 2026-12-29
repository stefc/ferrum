# Milestone M4 – Phase 1: Physischer Zoned Binary Buddy Allocator & `IrqSpinLock`

## 1. Zielsetzung

Implementiert den physischen Seiten-Allocator des Kernels vollständig ohne externe Crates als
Linux-inspirierten Zoned Binary Buddy (`ZoneDma32` + `ZoneNormal`) mit deterministischem Schutz aller
Bootloader-Handoff- und VT-d-DMA-Bereiche.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/mm/sync.rs`:
  - Interruptfester `IrqSpinLock<T>` (`pushfq; cli` beim Lock, exakt wiederhergestelltes `RFLAGS` beim
    Drop) als Synchronisationsbasis für Buddy, Paging und SLUB.
- `crates/kernel/src/mm/buddy.rs` & `crates/kernel/src/mm/mod.rs`:
  - Zwei physische Zonen: **`ZoneDma32`** (`64 KiB .. 4 GiB`, für 32-Bit-DMA und `<= 4 GiB`-Systeme)
    und **`ZoneNormal`** (`>= 4 GiB`, über `ZonePolicy::NormalPreferred` bevorzugt auf 8-/16-GiB-MacBooks).
  - Verwaltet Blöcke der Orders `0..=10` (`4 KiB .. 4 MiB`) über intrusive `16-B`-`FreeBlockHeader`
    (`magic = 0xB0DD`) und eine 1-Bit-pro-PFN-State-Bitmap für $O(1)$-XOR-Coalescing
    (`buddy_pfn = pfn ^ (1 << order)`).
  - Übernimmt ausschließlich `EfiConventionalMemory` (Typ `7`) und klammert Kernel-ELF, `BootInfo`,
    UEFI-Memory-Map, Backbuffer/Sprites, Audio-DMA, RSDP/SMBIOS sowie `EfiBootServicesCode/Data` aus.

## 3. Pflicht-Unit-Tests & Checks

- Host-Unit-Tests in `ferrum-kernel --lib`: Split/Merge-Invarianten über Orders `0..=10`,
  XOR-Coalescing, `ZoneDma32`/`ZoneNormal`-Auswahl, OOM- & Exclusion-Schnittmengen.
- QEMU `-m 512M` (`ZoneDma32`-Fallback) und `-m 6144M` (aktive `ZoneNormal` `>= 4 GiB`).

## 4. Phasen-Gate

- Der Buddy verwaltet physischen RAM sauber bis `> 4 GiB`, schützt laufende HDA-/VT-d-DMA-Puffer und
  liefert alle Frames für das nachfolgende 4-Level-Paging.
