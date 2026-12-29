# Milestone M11 – Phase 1: Higher-Half-Kernel (`0xFFFF_FFFF_8400_0000`), Direct Physical Map & Stack-Headroom (`[TD-23]`)

## 1. Zielsetzung

Schaltet den Kernel von der bisherigen Identity-Map (`VMA == LMA == 0x0400_0000`) scharf auf das kanonische
**Higher-Half-Layout** (`VMA = 0xFFFF_FFFF_8400_0000`, physisches `AT(0x0400_0000)`) samt **Higher-Half Direct
Physical Map** (`KERNEL_PHYS_OFFSET = 0xFFFF_8000_0000_0000`) um — ohne `BootInfo` ABI v7 (`400 B`) zu brechen
und unter Erhalt von `PAT-WC`, `RWX = 0`, `AP1`-SMP (`CR3 < 4 GiB`) sowie `BOOTIA32.EFI`. Gleichzeitig wird
`dispatch_shell_line` (`[TD-23]`-Teilpaket) auf dem Stack entlastet.

## 2. Betroffene Crates & Dateien

- `targets/x86_64-unknown-none-{core2,ivy,broadwell}.json`: `"code-model": "small"` →
  **`"code-model": "kernel"`** (Pflicht für `R_X86_64_32S` in `[-2 GiB, 0)`).
- `crates/kernel/kernel.ld`: `KERNEL_VIRT_OFFSET = 0xFFFFFFFF80000000`, Start `. = 0xFFFFFFFF84000000`, jede
  `PT_LOAD`-Sektion mit explizitem `AT(ADDR(...) - KERNEL_VIRT_OFFSET)`, sodass `p_paddr = 0x0400_0000`
  (`ZoneDma32 < 4 GiB`) und `p_vaddr = 0xFFFF_FFFF_8400_0000` gelten.
- `crates/boot/src/{main.rs,uefi.rs,trampoline32.rs}`:
  - Neues Bootstrap-Higher-Half-Paging (`ZoneDma32 < 4 GiB` via `AllocateMaxAddress(0xFFFF_FFFF)`) vor
    `GetMemoryMap()` für **`BOOTX64.EFI`** (Identity `0..max_phys` mit `2-MiB`-Pages + Direct Physical Map
    `0xFFFF_8000_0000_0000` + Higher-Half-Kernel-Alias `0xFFFF_FFFF_8000_0000..+256 MiB` → physisch
    `0..256 MiB`), aktiviert unmittelbar nach `ExitBootServices()` vor dem Sprung nach `loaded.entry_vaddr`.
  - In `BOOTIA32.EFI` (`trampoline32.rs`): Aufruf des in M10 vorbereiteten `map_higher_half_alias_2m` für
    `0xFFFF_FFFF_8000_0000` und `0xFFFF_8000_0000_0000`.
- `crates/kernel/src/mm/{paging.rs,mod.rs,slub.rs,reclaim.rs}`:
  - `KERNEL_VIRT_OFFSET = 0xFFFF_FFFF_8000_0000`, `DIRECT_PHYS_MAP_OFFSET = 0xFFFF_8000_0000_0000`;
    `KERNEL_PHYS_OFFSET` wird beim Eintritt auf `DIRECT_PHYS_MAP_OFFSET` gesetzt.
  - `PageTableBuilder` erweitert um `map_4k_at(vaddr, paddr, flags, cache)` und
    `map_2m_at(vaddr, paddr, flags, cache)` (Tabellenzugriffe über
    `virt_base = DIRECT_PHYS_MAP_OFFSET as usize`).
  - Aufbau zweier `< 4 GiB`-Root-Tabellen (`ZonePolicy::Dma32Only`):
    1. **`KERNEL_MASTER_PML4`**: `PML4[0..255] = 0` (komplett frei für Ring-3-Prozesse!), `PML4[256..]` =
       Direct Physical Map (`WB+NX` für RAM, `PAT-WC+NX` für GOP, `UC+NX` für `map_mmio_uc`), `PML4[511]` =
       Higher-Half-Kernel (`W^X`: `.text` `R+X`, `.rodata` `R+NX`, `.data/.bss` `RW+NX`, ungemappte
       `4-KiB`-`__stack_guard_page`, `rwx_pages == 0`).
    2. **`KERNEL_EFI_PML4`**: Kopiert `PML4[256..511]` aus `KERNEL_MASTER_PML4` und ergänzt in `PML4[0..255]`
       die Lower-Half-Identity-Mappings für `EfiRuntimeServicesCode` (`R+X`), `EfiRuntimeServicesData`
       (`RW+NX`) und das frühe `AP1`-Trampolin `0x8000`.
- `crates/kernel/src/{main.rs,runtime.rs,panic.rs,arch/apic.rs,arch/timer.rs,arch/pci_irq.rs}` &
  `crates/hal-framebuf`:
  - `boot_info_ptr`, `BootAnimState`-Slices, `Song`-Zeiger, `LinearFramebuffer::from_info` (`fb.base` →
    `phys_to_virt(fb.base)`) sowie `LAPIC_MMIO_BASE`/IOAPIC/HPET/ECAM/BAR-Zugriffe konsequent über
    `phys_to_virt(phys)` (`Direct Physical Map`) adressieren.
- `crates/kernel/src/hud/dispatch.rs` & `scripts/check-stack-sizes.py`:
  - Auslagerung kalter Shell-Zweige aus `dispatch_shell_line` (`#[inline(never)]`), Reduktion des Frames von
    `1.992 B` auf `<= 1.400 B` (`[TD-23]`).

## 3. Pflicht-Unit-Tests

- `mm::paging::tests::higher_half_and_direct_physmap_keep_lower_half_empty_and_rwx_zero`: Prüft
  `PML4[0..255] == 0` in `KERNEL_MASTER_PML4`, `W^X` auf `0xFFFF_FFFF_8400_0000`, `PAT-WC` auf
  `0xFFFF_8000_0000_0000 + fb_phys`, `rwx_pages == 0` und Adressen `>= 0x1_4000_0000` (`> 4 GiB`).
- `mm::paging::tests::efi_pml4_shares_higher_half_and_preserves_efi_runtime_rx`: Prüft, dass `KERNEL_EFI_PML4`
  `PML4[256..511]` teilt und `EfiRuntimeServicesCode` in der Lower Half als `R+X` (`0` `RWX`) hält.
- `boot::elf64::tests::loads_higher_half_vaddr_at_low_paddr`: Prüft `p_vaddr = 0xFFFF_FFFF_8400_0000` mit
  `p_paddr = 0x0400_0000`.

## 4. Phasen-Gate

- `make check`, `make test`, `make clippy`, `make image-release` (`check-stack-sizes.py` grün,
  `dispatch_shell_line <= 1.400 B`), `smoke-test-qemu.py` **`9/9 PASS`** (inkl. `-m 5G -smp 2` &
  `a1181 core2duo`) mit aktivem Higher-Half-`CR3` und `ptwalk 0xffffffff84000000`.
