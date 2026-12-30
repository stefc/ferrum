# M10 – Phase 1: M11-Higher-Half- & DMA-Architekturbrücke (`[TD-16]`, `[TD-17]`, `[TD-18]`, `[TD-19]`)

**Master-Plan:** [`M10.md`](M10.md) · **Nächste Phase:**
[`M10-phase-2-kernel-mod-hud-split-stack-sentinel.md`](M10-phase-2-kernel-mod-hud-split-stack-sentinel.md)  
**Ziel-Release:** `v0.10.0` · **Abgedeckte Backlog-Tickets:** `[TD-16]`, `[TD-17]`, `[TD-18]` (Arch-Teil),
`[TD-19]`

---

## 1. Zielsetzung & Motivation

Bevor Milestone M11 ([`docs/spec/PROCESS_IPC_SPEC.md`](../spec/PROCESS_IPC_SPEC.md)) die untere Adresshälfte
(`0x0000_0000_0040_0000..0x0000_7FFF_FFFF_EFFF`) für Ring-3-Prozesse freiräumt und den Kernel in die Higher
Half (`0xFFFF_FFFF_8000_0000`) mit Direct Physical Map (`0xFFFF_8000_0000_0000`) verschiebt, beseitigt Phase 1
**ohne riskanten Big-Bang** alle impliziten `virt == phys`-Annahmen und Firmware-/IDT-Fallstricke im
bestehenden Code:

1. **Strikte Trennung von `cpu_virt` und `dma_phys` (`[TD-16]`):**
   Einführung eines typisierten DMA-/Phys-Adress-Vertrags in `HalPlatform` (`crates/common`) und
   `crates/kernel/src/mm/`. Alle HAL-Treiber (`hal-usb`, `hal-storage`, `hal-audio`), `PageTableBuilder`
   (`virt_base`), `BuddyAllocator` und `BootInfo`-Zugriffe übersetzen physische Adressen ausschließlich über
   `phys_to_virt(phys)` (`KERNEL_PHYS_OFFSET = 0` in M10, `0xFFFF_8000_0000_0000` per Ein-Zeilen-Switch in M11
   Phase 1!).
2. **`p_paddr`-fähiger ELF64-Loader & Dual-Half-fähiges `BOOTIA32.EFI`-Trampolin (`[TD-16]`):**
   `crates/boot/src/elf64.rs` berechnet physische Zielbereiche aus `p_paddr` (mit Fallback auf `p_vaddr` bei
   `p_paddr == 0`), während `entry_addr` das virtuelle `e_entry` behält; `crates/boot/src/trampoline32.rs`
   akzeptiert `u64`-Einstiegsadressen und wird für ein optionales Higher-Half-Alias-Mapping vorbereitet.
3. **`KERNEL_EFI_PML4`-Schutz um UEFI-Runtime-NVRAM (`[TD-17]`):**
   Da auf Apple-EFI (`0x0001000A`..`2.x`) kein `SetVirtualAddressMap()` aufgerufen wird, benötigen
   `GetVariable` und `SetVariable` ein aktives Lower-Half-Identity-Mapping für `EfiRuntimeServicesCode` (Typ
   5, `R+X`) und Firmware-Daten. Ein neuer `EfiRuntimeCallGuard` sichert unter `IrqSpinLock` (`cli`) das
   aktuelle `CR3`, schaltet bei Abweichung auf `KERNEL_EFI_PML4` um und stellt nach dem Firmware-Call das
   ursprüngliche `CR3` wieder her.
4. **Ring-3-fähige `SWAPGS`-Weichen, rückkehrfähiger User-Fault-Pfad & Page-Table-Teardown (`[TD-18]`,
   `[TD-19]`):**
   - `arch/exceptions.rs` und `arch/irq.rs` erhalten saubere `CS & 3 == 3`-Prüfungen für bedingtes `swapgs`
     beim Eintritt und vor `iretq`; `rust_exception_dispatch` trennt fatale Ring-0-Exceptions
     (`IN_EXCEPTION`-Freeze → 2-Plane-Crash-Screen) von zukünftigen Ring-3-Faults (rückkehrfähiger Hook ohne
     permanentes Setzen von `IN_EXCEPTION`).
   - `mm/paging.rs` ergänzt `PTE_USER` (`1 << 2`) sowie `free_user_pagetables(pml4_phys, is_shared_ro_frame)`
     zum leckfreien Abbau von Lower-Half-Seitentabellen (`PML4[0..255]`) unter striktem Schutz der
     Kernel-Einträge (`PML4[256..511]`).
   - `kernel.ld` behält `KEEP(*(.note.ferrum.*))` statt blindem `/DISCARD/ *(.note .note.*)`;
     `crates/common/src/ed25519.rs` ergänzt `verify_strict_with(|hasher| ...)` für beliebig viele
     ELF64-Segmente ohne Zwischenpuffer.

---

## 2. Betroffene Crates & Dateien

- **`crates/common/src/{lib.rs,ed25519.rs}`:**
  - `DmaAllocation { pub cpu_virt: usize, pub dma_phys: u64, pub pages: usize }` bzw.
    `HalPlatform::phys_to_virt(&self, phys: u64) -> usize` (Default `phys as usize`) + aktualisiertes
    `alloc_dma_buffer` / `mmio_virt(phys)`.
  - `ed25519::verify_strict_with<F: FnOnce(&mut Sha512)>(pubkey, feed_message, sig) -> bool`
    (`#![forbid(unsafe_code)]`; `verify_strict_chunks` delegiert intern darauf).
- **`crates/hal-usb/src/{xhci.rs,ehci.rs,ohci.rs,bot.rs}` & `crates/hal-storage/src/{ahci/*,nvme/*}` &
  `crates/hal-audio/src/transport.rs`:**
  - Ersetzen aller rohen `phys as usize as *mut T`-Casts für DMA-Ringe, Contexts, Bounce-Buffer und MMIO-BARs
    durch `plat.phys_to_virt(phys) as *mut T` bzw. gespeicherte `(cpu_virt, dma_phys)`-Paare.
- **`crates/boot/src/{elf64.rs,trampoline32.rs,main.rs}`:**
  - `Elf64Summary` führt getrennt `phys_load_start`/`phys_load_end` (`p_paddr`) und `entry_vaddr` (`e_entry`);
    `BootInfo` ABI v7 (`400 B`) bleibt **unverändert**!
- **`crates/kernel/src/mm/{mod.rs,paging.rs}` & `crates/kernel/kernel.ld`:**
  - Zentrale Konstante/Atomics `KERNEL_PHYS_OFFSET` + `kernel_efi_pml4_phys()`, `EfiRuntimeCallGuard`,
    `PTE_USER` und `free_user_pagetables`.
  - `kernel.ld`: `.note.ferrum : { KEEP(*(.note.ferrum .note.ferrum.*)) }` vor `/DISCARD/`.
- **`crates/kernel/src/arch/{irq.rs,exceptions.rs}`:**
  - Makros für bedingtes `swapgs` (`test byte ptr [rsp + OFFSET_CS], 3`) ohne Berührung von
    `XMM`/`YMM`-Registern (Zero-SIMD-Invariante bleibt zu 100 % erhalten!).

---

## 3. Hardware- & Sicherheits-Invarianten

> [!IMPORTANT]
> **1. Zero-SIMD-IRQs & `A1502` `VT-d`-Sicherheit bleiben unangetastet:**
> - Kein Hardware-IRQ-Stub in `arch/irq.rs` darf `XMM`/`YMM`-Register berühren; das bedingte `swapgs` nutzt
>   ausschließlich `test byte ptr [rsp + ...], 3` + `jz` (Flags werden vor `iretq` aus dem Hardware-Frame
>   restauriert).
> - Auf `A1502` (`VT-d` aktiv, `prefer_direct_dma = false`) liefert `UefiHalPlatform` im Bootloader weiterhin
>   die `EFI_PCI_IO_PROTOCOL`-Bus-Master-Adresse als `dma_phys` und die CPU-Adresse als `cpu_virt`.

> [!WARNING]
> **2. Keine versehentliche Freigabe von Kernel- oder RO-Shared-Frames:**
> `free_user_pagetables` iteriert **ausschließlich** über `PML4[0..256]` (niemals `256..512`!) und ruft für
> gemappte 4-KiB-Leaf-Frames ein Prädikat auf, sodass geteilte `VerifiedElf`-RO-Code-Frames oder
> `ReadOnlyKernelPage`-Frames (`ClockPage`) in M11 nicht doppelt an den `BuddyAllocator` zurückgegeben werden.

---

## 4. Pflicht-Unit-Tests (Phase 1)

1. **`crates/common/src/ed25519.rs`:**
   - `verify_strict_with_matches_chunks_across_many_segments`: Verifiziert RFC-8032-Testvektoren und
     segmentierte Streams (`> 32` Einzel-Updates) über `verify_strict_with` inkl. Ablehnung manipulierter
     Einzelbytes.
2. **`crates/kernel/src/mm/paging.rs`:**
   - `pagetable_builder_works_with_nonzero_higher_half_virt_base`: Testet `PageTableBuilder` auf dem Host mit
     simuliertem `virt_base != 0`, `PTE_USER`-Flags und `count_rwx_leaf_pages() == 0`.
   - `free_user_pagetables_reclaims_lower_half_only_and_preserves_shared_ro`: Baut eine gemischte PML4
     (Lower-Half `0..255` mit privaten RW- und geteilten RO-Seiten + Higher-Half `256..511`), führt
     `free_user_pagetables` aus und prüft, dass Higher-Half-Tabellen und geteilte RO-Frames unangetastet
     bleiben, während alle privaten Frames und `PT`/`PD`/`PDPT`/`PML4`-Tabellen exakt einmal freigegeben
     werden.
3. **HAL-DMA-Offset-Tests (`ferrum-hal-usb` & `ferrum-hal-storage`):**
   - Mock-`HalPlatform` mit künstlichem `phys_to_virt`-Versatz (`cpu_virt != dma_phys`) verifiziert, dass
     Hardware-Deskriptoren (`EhciQh`/`EhciQtd`, `XhciTrb`, `HbaPrdtEntry`, `NvmeSqEntry`) `dma_phys`
     eintragen, während CPU-Zugriffe auf `cpu_virt` erfolgen.
