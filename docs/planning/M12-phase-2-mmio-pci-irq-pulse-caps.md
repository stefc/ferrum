# Milestone M12 – Phase 2: `DeviceMmio` (`UC`/`WC`), `PciDevice`-Gateway & `IrqControl` → `O(1)`-`Pulse` (`[TD-31]` Teil 1)

## 1. Zielsetzung

Stellt die ersten beiden `Phase-B`-Hardware-Capabilities gemäß
[`docs/spec/PROCESS_IPC_SPEC.md` §10.2](../spec/PROCESS_IPC_SPEC.md) und `[TD-31]`
([#54](https://github.com/stefc/ferrum/issues/54)) bereit: geräte- und BAR-grenzengeprüfte
`DeviceMmio`-Mappings über `sys_mem_map`, BDF-isolierten PCI-Config-Space-Zugriff (`PciDevice`) sowie
Zero-SIMD-IRQ-zu-Pulse-Forwarding (`IrqControl`) mit deterministischem Level-`INTx`-Mask-before-EOI- und
Demask-on-Ack-Protokoll.

## 2. Betroffene Crates & Dateien

- `crates/common/src/uabi.rs` & `crates/kernel/src/proc/{handle.rs,table.rs}`:
  - Neue `HandleEntry`-Varianten (mit expliziter `init_in_place`-Initialisierung gegen
    `alloc_zeroed`-Niche-Fallen und Attenuation-Only-Regeln in `attenuate_for_delegation`):
    - `DeviceMmio { bdf: u16, bar_idx: u8, cache_wc: bool, base_phys: u64, page_count: u32, rights: u16 }`,
    - `PciDevice { bdf: u16, class_code: u32, allowed_bars_mask: u8, rights: u16 }`,
    - `IrqControl { vector: u8, bdf: u16, level_triggered: bool, rights: u16 }`.
  - `DynamicMapping` in `proc/table.rs` erhält `kind: DynamicMappingKind` (`RamSharedOrKernelPage` vs.
    `DeviceMmioBar`), sodass `teardown_user_address_space` und `MEM_MAP_FLAG_UNMAP` zwar die User-PTEs löschen
    und TLB/PCID invalidieren, physische PCI-BAR-Adressen aber **niemals** an den RAM-Buddy-Allocator
    übergeben.
- `crates/kernel/src/ipc/{shmem.rs,pci_cap.rs,irq_ctrl.rs,mod.rs}` & `crates/kernel/src/arch/irq.rs`:
  - **`sys_mem_map(DeviceMmio)` (`shmem.rs`):** Mappt `base_phys .. base_phys + page_count * 4096` in
    `0x0000_4000_0000_0000..=0x0000_6FFF_FFFF_FFFF` mit `PTE_PRESENT | PTE_USER | PTE_NX` plus
    `PTE_PCD | PTE_PWT` (`UC`, Standard für Register-BARs) bzw. `PAT-WC` (`cache_wc == true`), `PTE_WRITABLE`
    nur bei `want_write && (rights & RIGHT_WRITE) != 0`.
  - **`PciDevice`-RPCs (`pci_cap.rs`):** `OP_PCI_READ_CFG32`, `OP_PCI_WRITE_CMD_SAFE` (erlaubt nur
    `COMMAND.BME`/`MSE`/`INTX_DISABLE`, verweigert jegliche `MSE`-Abschaltung oder BAR-Manipulation auf
    aktiven Display-Controllern `class == 0x03`!), `OP_PCI_ENABLE_MSI_OR_INTX`, `OP_PCI_QUERY_BAR`.
  - **`IrqControl` (`arch/irq.rs` + `irq_ctrl.rs`):**
    - `OP_IRQ_BIND_PULSE(endpoint_handle, pulse_bit)` registriert `(target_pid, pulse_bit)` für Vektor
      `0x40 + slot` (`slot < 16`).
    - Im Zero-SIMD-Interruptpfad (`0x40..=0x4F`) bleibt Level-`INTx` vor `LAPIC EOI` im I/O-APIC maskiert; ein
      schlanker Lockfree-Hook setzt `pending_pulses |= pulse_bit` und weckt den gebundenen Treiber
      (`RecvBlocked` → `Ready` + ggf. `VEC_IPI_RESCHED`).
    - `OP_IRQ_ACK` demaskiert den I/O-APIC-Pin unter `IOAPIC_LOCK` erst nach Quittierung durch den
      Ring-3-Treiber; stirbt/faultet der Treiber, maskiert das Handle-Cleanup den Vektor sofort dauerhaft.

## 3. Pflicht-Unit-Tests

- `ipc::shmem::tests::device_mmio_maps_uc_nx_enforces_bar_bounds_and_never_frees_bar_to_buddy`: Prüft
  PTE-Flags (`PTE_PCD | PTE_NX | PTE_USER`), Read-Only-Ablehnung ohne `RIGHT_WRITE` und `0`
  `free_frame`-Aufrufe beim Unmap/Prozess-Tod.
- `ipc::pci_cap::tests::pci_device_cap_blocks_foreign_bdf_and_protects_active_vga_mse`: Prüft strikte
  BDF-Isolation und Read-Only-Schutz von `class == 0x03`.
- `ipc::irq_ctrl::tests::level_intx_masks_delivers_coalesced_pulse_and_demasks_only_on_ack_or_stays_masked_on_fault`:
  Verifiziert den kompletten Mask → Pulse → Recv-Wakeup → Ack-Zyklus sowie sicheres Maskiert-Bleiben bei
  `Faulted`.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`
  (`check-stack-sizes.py` grün, `rwx_pages == 0`) und `smoke-test-qemu.py` **`10/10 PASS`**.
