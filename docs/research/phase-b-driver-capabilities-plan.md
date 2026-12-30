# Plan: Microkernel-`Phase-B`-Capabilities (`DeviceMmio`, `PciDevice`, `IrqControl`, `DmaPool`/`DmaMem` & `VT-d`-Domänen)

**Tracking:** Backlog-Ticket `[TD-31]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#54](https://github.com/stefc/ferrum/issues/54)

---

## 1. Kontext & Problemstellung

Der Übergang von Microkernel `Phase A` (M11: 8 Ed25519-signierte Ring-3-Utilities über Ring-0-Gateways) zu
Microkernel `Phase B` (M12: **`0`-Symbol-Microkernel**, in dem `ferrum-kernel` `0` Symbole aus
`ferrum_hal_{usb,storage,fs,audio}` enthält und alle Hardware-/Dateisystem-Treiber isoliert in
`usb-drv.elf`, `storage-drv.elf`, `vfs-server.elf` und `audio-drv.elf` in Ring 3 laufen) erforderte fünf
privilegierte Hardware- und Speicher-Capabilities, die in `Phase A` bewusst noch fehlten:

1. **`DeviceMmio` (`UC` / `PAT-WC`):** BAR-grenzengeprüftes Einblenden physischer PCI-Controller-Register
   in Ring 3 ohne Ausführbarkeit (`NX`) und **ohne** versehentliche Rückgabe physischer MMIO-BAR-Adressen
   an den Buddy-Frame-Allokator beim Prozess-Teardown.
2. **`PciDevice` (BDF-isoliertes PCI-/ECAM-Gateway):** Kontrollierter Zugriff auf den PCI-Config-Space
   (`0xCF8`/`0xCFC` bzw. `MCFG-ECAM` inkl. Bus `04` Apple-NVMe) strikt beschränkt auf den zugewiesenen
   `bus:dev.func`, unter unbedingtem Schutz von `COMMAND.MSE` auf aktiven Display-Controllern
   (`class == 0x03`).
3. **`IrqControl` (`0x40..=0x4F` → `O(1)`-Pulse):** Weiterleitung der Zero-SIMD-Hardware-PCI-Interrupts an
   Ring-3-Treiber über koaleszierte 64-Bit-Pulses mit automatischer I/O-APIC-Maskierung für Level-`INTx`
   vor `LAPIC EOI`, explizitem `OP_IRQ_ACK`-Demasking und sofortiger Dauer-Maskierung bei Treiber-Crash
   (Schutz vor Interrupt-Stürmen).
4. **`DmaPool` / `DmaMem` & Ring-0-`VT-d`-Domänen (`DMAR`):** Kontingentierte `ZoneDma32`-Allokation
   (`< 4 GiB`,
   physisch zusammenhängend) gebunden an isolierte Intel-`VT-d`-Second-Level-Domänen (`DRHD #1 @ 0xFED91000`
   auf `A1278`–`A1502`, `BypassDirectDma32` auf `A1181`) inklusive `RMRR`-1:1-Übernahme, `GSTS.IRES`-Schutz,
   `ECAP.C`-`clflush` und einer strikt Use-After-Free-freien Teardown-Kette (`PCI COMMAND.BME = 0` →
   `VT-d Unmap + IOTLB-Flush` → `User-PTE-Unmap` → `Buddy-Free`).
5. **`HeapPool`:** Kontingentierter anonymer Ring-3-Heap für Treiber-Server (`vfs-server` mit `0` HW-Caps,
   aber bis zu `12 MiB` Heap für Dateisystem-Caches).

**Ehrlicher Umsetzungsstatus auf `dev`:** Ticket `[TD-31]` ([#54](https://github.com/stefc/ferrum/issues/54))
wurde in Milestone M12 Phase 2–4 **im Code weitgehend vollständig umgesetzt** und in der 12-stufigen
QEMU-Matrix (inklusive `a1502_vtd` mit `-device intel-iommu`, `drvkill`-Fault-Injection und
`scripts/check-driver-isolation.py --strict`) verifiziert. Bewusst separiert in das Folgeticket **`[TD-35]`**
wurde lediglich das scharfe Hardware-Umschalten von `RTADDR_REG`/`GCMD_SRTP` auf echten Apple-EFIs (zum Schutz
des aktiven `GSTS.IRES = 1` Interrupt-Remappings), und in **`[TD-36]`** steht der echte USB-Stick-Nachtest des
finalen `0`-Symbol-Stands (`d2c1ad6`) auf den vier physischen Ziel-MacBooks (`A1181`–`A1502`) an.

---

## 2. Code-IST-Analyse (`dev` nach Milestone M12 & M13)

Die Inspektion der Kernel-Module auf `dev` zeigt die exakt realisierte Capability-Architektur:

### 2.1 Capability-Repräsentation & Attenuation ([`crates/kernel/src/proc/handle.rs`](../../crates/kernel/src/proc/handle.rs), `699 LOC`)

- `HandleEntry` (`Z. 176–242`) definiert alle sechs Phase-B-Varianten:
  - `DeviceMmio { bdf, bar_idx, cache_wc, base_phys, page_count, rights }`,
  - `PciDevice { bdf, class_code, allowed_bars_mask, rights }`,
  - `IrqControl { vector, bdf, level_triggered, rights }`,
  - `DmaPool { domain_id, bdf, max_pages, rights }`,
  - `DmaMem { dma_id, rights }`,
  - `HeapPool { max_pages, rights }`.
- `HandleEntry::attenuate_for_delegation` (`Z. 274–459`) erzwingt für jede Phase-B-Capability striktes
  *Attenuation-Only* (`RIGHT_DELEGATE` Pflicht, `(requested_rights & !rights) == 0`), und
  `HandleTable::init_in_place` (`Z. 499–506`) schützt alle 32 Slots explizit per
  `ptr::write(HandleEntry::Empty)`
  vor der `alloc_zeroed`-Niche-Falle.

### 2.2 `DeviceMmio`, `DmaMem`-Mapping & `HeapPool` ([`crates/kernel/src/ipc/shmem.rs`](../../crates/kernel/src/ipc/shmem.rs), `860 LOC`)

- **`DeviceMmio` in `handle_sys_mem_map` (`Z. 330–389`):**
  - Prüft `RIGHT_READ` (sowie `RIGHT_WRITE` bei `MEM_MAP_FLAG_WRITE`), `4-KiB`-Alignment von `base_phys` und
    `1 <= page_count <= MAX_DEVICE_MMIO_PAGES` (`4.096` Seiten = `16 MiB`).
  - Setzt für Register-BARs (`cache_wc == false`) `PTE_PCD | PTE_PWT` (`Uncacheable`) und für Framebuffer-BARs
    (`cache_wc == true`) `PTE_PAT_4K` (`PAT PA4 = Write-Combining`), stets kombiniert mit
    `PTE_PRESENT | PTE_USER | PTE_NX`.
  - Verfolgt das Mapping im PCB als `DynamicMappingKind::DeviceMmioBar` (`proc/table.rs` Z. `81–87`). Beim
    Unmap (`MEM_MAP_FLAG_UNMAP`) und beim Prozess-Teardown (`reap.rs::unmap_all_dynamic`) werden
    ausschließlich
    die User-PTEs entfernt + per `tlb_flush_vaddr` invalidiert — die physischen BAR-Adressen werden
    **niemals**
    an `buddy::free_frame` übergeben (abgesichert durch den Unit-Test
    `device_mmio_maps_uc_nx_enforces_bar_bounds_and_never_frees_bar_to_buddy`).
- **`HeapPool` (`Z. 176–242`):** `handle_heap_alloc_pages` alloziert kontingentierte User-Heap-Seiten im
  Fenster `0x0000_2000_0000_0000..0x0000_3FFF_FFFF_FFFF` (`RW+NX`) mit vollständigem OOM-Rollback und
  automatischer Freigabe in `reap.rs::free_all_heap_frames`.

### 2.3 BDF-isoliertes `PciDevice`-Gateway ([`crates/kernel/src/ipc/pci_cap.rs`](../../crates/kernel/src/ipc/pci_cap.rs), `314 LOC`)

- Kapselt die global beim PCI-Scan registrierte `HybridPciBus`-Instanz (`MCFG-ECAM` + Port-`0xCF8`-Fallback,
  wichtig für Bus `04` Apple-NVMe auf `A1502`).
- Unterstützt `OP_PCI_READ_CFG32` (4-Byte-aligned bis `4.096 B` Extended Config Space, lehnt fremde BDFs mit
  `Errno::InvalidHandle` ab), `OP_PCI_QUERY_BAR` (nur freigegebene Bits in `allowed_bars_mask`, inkl.
  64-Bit-BAR-Zusammensetzung),
  `OP_PCI_WRITE_CMD_SAFE` (erlaubt ausschließlich `PCI_CMD_SAFE_MASK = MSE | BME | INTX_DISABLE` und verbietet
  das Löschen von `MSE` auf `PCI_CLASS_DISPLAY = 0x03`!) sowie `OP_PCI_WRITE_CFG32_DEV` (gerätespezifische
  Offsets `>= 0x40` wie `PMCSR`, `USBLEGSUP`, Intel-`xHCI`-Port-Routing `0xD0`/`0xD8` und HDA-BAR0-Restore).
- **Kleiner offener Detailpunkt:** `OP_PCI_ENABLE_MSI_OR_INTX` (`Z. 107–114`) liest aktuell in
  `dispatch_pci_device_op`
  nur das `COMMAND`-Register zurück, während die eigentliche MSI/MSI-X/INTx-Programmierung beim
  Supervisor-Spawn
  in Ring 0 erfolgt. Für dynamisches Re-Arming nach einem Controller-FLR/Reset in Ring 3 sollte dieser Opcode
  optional direkt an `route_device_irq` angebunden oder klar als Readback-Bestätigung dokumentiert werden.

### 2.4 Zero-SIMD-`IrqControl`-zu-Pulse-Router ([`crates/kernel/src/arch/irq.rs`](../../crates/kernel/src/arch/irq.rs) & [`crates/kernel/src/ipc/irq_ctrl.rs`](../../crates/kernel/src/ipc/irq_ctrl.rs), `545 LOC`)

- Die `16` ASM-Stubs `irq_stub_pci_0..15` (`0x40..=0x4F` in `arch/irq.rs` Z. `498–558`) berühren `0`
  `XMM`/`YMM`-Register, setzen atomar `lock bts [PCI_IRQ_PENDING], slot`, maskieren Level-`INTx` sofort im
  I/O-APIC (`IOWIN |= 0x1_0000`) und senden danach `LAPIC EOI` (`xAPIC` MMIO `+0xB0` oder `x2APIC` MSR
  `0x80B`).
- `IrqPulseRouter` (`ipc/irq_ctrl.rs`) bindet Vektoren via `OP_IRQ_BIND_PULSE` an ein
  `(target_pid, pulse_bit)`-Paar
  (erfordert `Endpoint`-Handle mit `RIGHT_PULSE`), koalesziert Ereignisse per `O(1)`-ODER in `pending_pulses`,
  weckt `RecvBlocked`-Treiber über `enqueue_ready_process` (`VEC_IPI_RESCHED`) und demaskiert den I/O-APIC-Pin
  unter `IOAPIC_LOCK` erst nach `OP_IRQ_ACK`.
- Stirbt oder faultet der Treiber (`reap.rs` Z. `83`, `144`, `234` sowie `supervisor.rs` Z. `639`), ruft der
  Kernel sofort `mask_and_unbind_all_for_pid(dead_pid)` auf, sodass kein unquittierter Level-IRQ das System
  einfrieren kann.
- **Wichtiger Code-IST-Befund (`drain_pending_pci_irqs_to_pulses`):** In `ipc/irq_ctrl.rs` Z. `291` trägt
  `pub fn drain_pending_pci_irqs_to_pulses() -> usize` aktuell noch `#[allow(dead_code)]`, weil die
  M12-Treiber (`usb-drv`, `storage-drv`, `audio-drv`) derzeit synchron per RPC/Polling getrieben werden und
  der
  periodische Aufruf im `1000-Hz`-/`HUD`-Hauptloop noch nicht scharf eingehängt ist (relevant für `[TD-08]` /
  [#36](https://github.com/stefc/ferrum/issues/36) AHCI/NVMe-IRQ-Completion).

### 2.5 `DmaPool`/`DmaMem` & Ring-0-`VT-d`-Engine ([`crates/kernel/src/ipc/dma_mem.rs`](../../crates/kernel/src/ipc/dma_mem.rs) `615 LOC`, [`crates/kernel/src/mm/vtd.rs`](../../crates/kernel/src/mm/vtd.rs) `767 LOC`)

- **`DmaMemTable` (`ipc/dma_mem.rs`):**
  - Verwaltet bis zu `MAX_DMA_MEM_OBJECTS = 192` physisch zusammenhängende `ZoneDma32`-Blöcke (`< 4 GiB`, bis
    `Order 10` = `4 MiB`), prüft das Pro-Treiber-Kontingent (`default_dma_pages_for`: je `512` Seiten =
    `2 MiB`
    für `usb-drv`, `storage-drv`, `audio-drv`; **`0` Seiten** für `vfs-server`!) und bietet sowohl
    Handle-basierte
    Allokation (`OP_DMA_ALLOC` / `OP_DMA_FREE`) als auch Handle-Slot-sparendes Direktmapping
    (`OP_DMA_ALLOC_MAPPED` / `OP_DMA_FREE_BY_ID`) sowie `register_external_handoff` für
    Bootloader-Audio-Ringe.
  - Erzwingt in `teardown_all_for_pid_with` (`Z. 224–268`) mit einem winzigen `192-B`-Index-Array auf dem
    Stack
    die exakte Vier-Stufen-Kette:
    1. `hw_disable_pci_bme(bdf)` (`PCI COMMAND.BME = 0`),
    2. `vtd::unmap_domain_range(domain_id, phys_base, page_count)` (inkl. synchronem `IOTLB`-Flush),
    3. User-PTE-Unmap in `reap.rs`,
    4. `hw_free_dma32(phys_base, page_count)` (nur wenn `!external_handoff`).
- **`VT-d`-Domänen-Engine (`mm/vtd.rs`):**
  - Wählt auf MacBooks gezielt die `DRHD`-Unit mit `include_pci_all == true` (`DRHD #1 @ 0xFED91000`, lässt
    `DRHD #0` exklusiv der Intel-iGPU `00:02.0`), baut `3-Level`-(`39b`) bzw.
    `4-Level`-(`48b`)-`SlDomainTable`s
    für `VTD_DOMAIN_USB (2)`, `VTD_DOMAIN_STORAGE (3)` und `VTD_DOMAIN_AUDIO (4)` auf, trägt alle
    `DMAR`-`RMRR`-Fenster
    vorab 1:1 ein, führt bei `ECAP.C == 0` `clflush + mfence` aus und schützt `GSTS.IRES` über
    `build_gcmd_from_gsts(gsts, set, clear)` (`0x96FF_FFFF`).
  - **Bewusste Grenze zu `[TD-35]`:** `mm/vtd.rs` trägt noch `#![allow(dead_code)]` und schreibt
    `root_table_phys`
    noch nicht live in `RTADDR_REG` / `GCMD_SRTP`, solange die BDF-Context-Table-Population und der
    `FSTS`/`FRCD`-Handler nicht separat in `[TD-35]` gegen echte `A1278`–`A1502`-Hardware freigegeben sind.

---

## 3. Zielarchitektur & Verbleibende Abschluss-Spezifikation

### 3.1 Zusammenspiel von Supervisor, Capabilities, `VT-d` & Teardown

```mermaid
sequenceDiagram
    participant SUP as Ring-0 Supervisor (supervisor.rs)
    participant DRV as Ring-3 Treiber (usb/storage/audio-drv.elf)
    participant KRN as Phase-B Gateways (pci_cap / shmem / dma_mem / irq_ctrl)
    participant VTD as VT-d & Hardware (DRHD #1 / IOAPIC / ZoneDma32)

    SUP->>DRV: Spawn mit PciDevice + DeviceMmio + IrqControl + DmaPool + HeapPool
    DRV->>KRN: sys_mem_map(DeviceMmio, WRITE) -> UC/WC + NX User-VA
    DRV->>KRN: sys_call(DmaPool, OP_DMA_ALLOC_MAPPED, pages)
    KRN->>VTD: alloc_dma_pages(<4G) + vtd::map_domain_range + flush_vtd_cacheline
    KRN-->>DRV: (dma_id, iova==phys, user_va)
    DRV->>KRN: sys_call(IrqControl, OP_IRQ_BIND_PULSE, self_ep, pulse_bit)
    Note over DRV,VTD: Laufender Betrieb (0 HAL-Symbole in ferrum-kernel)
    Note over DRV,SUP: Fault / drvkill / Exit
    SUP->>KRN: mask_and_unbind_all_for_pid(dead_pid)
    KRN->>VTD: IOAPIC redtbl |= 1<<16 (Mask)
    SUP->>KRN: dma_mem::teardown_all_for_pid(dead_pid)
    KRN->>VTD: 1. PCI COMMAND.BME = 0
    KRN->>VTD: 2. SL-PTE = 0 + Global IOTLB Invalidate
    SUP->>KRN: 3. unmap_all_dynamic (DeviceMmioBar NIE an Buddy!)
    KRN->>VTD: 4. buddy::free_pages(ZoneDma32)
    SUP->>DRV: Zero-Disk Respawn aus VerifiedElfCache (neue Generation)
```

### 3.2 Abgrenzung & Rest-Verdrahtung zum Schließen von `#54`

Um `#54` (`[TD-31]`) ohne Überschneidung mit `[TD-35]` sauber abzuschließen, werden zwei präzise Restpunkte
bereinigt und die Hardware-Abnahme mit `[TD-36]` gekoppelt:

1. **Aktives Einhängen von `drain_pending_pci_irqs_to_pulses()` im Kernel-Tick / RPC-Wait:**
   - Entfernen von `#[allow(dead_code)]` auf `ipc::irq_ctrl::drain_pending_pci_irqs_to_pulses()` und Aufruf im
     regulären HUD-/Idle-/RPC-Pump-Pfad (`hud/loop_tick.rs` und `ipc/driver_rpc.rs`), sobald
     `PCI_IRQ_PENDING != 0` ist (ein einziger `Relaxed`-Atomic-Load im Fastpath = `0` Overhead ohne
     ausstehenden
     PCI-IRQ, macht `IrqControl`-Pulses sofort live nutzbar für `[TD-08]`).
2. **Klare Schnittstellen-Verknüpfung zu `[TD-35]` & `[TD-36]`:**
   - Das scharfe Beschreiben von `RTADDR_REG` + Context-Table + `GCMD_SRTP` bleibt explizit in `[TD-35]`
     gekapselt, damit `#54` das gesamte Ring-3-Capability-Modell (`HandleEntry`, `DeviceMmio`, `PciDevice`,
     `IrqControl`, `DmaPool`/`DmaMem`, `HeapPool` und die Teardown-Ordnung) dokumentiert und abschließt.

---

## 4. Phased Implementation Plan

### Phase 1 (Bereits auf `dev` erledigt — M12 Phase 2–4): Capability-Kern & `0`-Symbol-Treiber-Isolation
- **Status:** Vollständig auf `dev` umgesetzt in
  [`crates/kernel/src/proc/handle.rs`](../../crates/kernel/src/proc/handle.rs),
  [`crates/kernel/src/ipc/shmem.rs`](../../crates/kernel/src/ipc/shmem.rs),
  [`crates/kernel/src/ipc/pci_cap.rs`](../../crates/kernel/src/ipc/pci_cap.rs),
  [`crates/kernel/src/ipc/irq_ctrl.rs`](../../crates/kernel/src/ipc/irq_ctrl.rs),
  [`crates/kernel/src/ipc/dma_mem.rs`](../../crates/kernel/src/ipc/dma_mem.rs),
  [`crates/kernel/src/mm/vtd.rs`](../../crates/kernel/src/mm/vtd.rs) und
  [`crates/kernel/src/proc/supervisor.rs`](../../crates/kernel/src/proc/supervisor.rs).

### Phase 2 (Kleines Rest-Delta auf `dev`): Live-Drain-Hook für `IrqControl`
- **Dateien:** [`crates/kernel/src/ipc/irq_ctrl.rs`](../../crates/kernel/src/ipc/irq_ctrl.rs),
  [`crates/kernel/src/ipc/driver_rpc.rs`](../../crates/kernel/src/ipc/driver_rpc.rs),
  [`crates/kernel/src/hud/loop_tick.rs`](../../crates/kernel/src/hud/loop_tick.rs).
- **Arbeitspakete:**
  - Schnellen Inline-Check
    `if crate::arch::irq::has_pending_pci_irqs() { crate::ipc::irq_ctrl::drain_pending_pci_irqs_to_pulses(); }`
    in den Haupt-Tick und die RPC-Warteschleife hängen und `#[allow(dead_code)]` auf
    `drain_pending_pci_irqs_to_pulses` entfernen.

### Phase 3 (Hardware-Abnahme gekoppelt mit `[TD-36]`): MacBook-Verifikation (`A1181`–`A1502`)
- **Umfang:** Boot des finalen `0`-Symbol-Stands vom `FERRUMOS`-USB-Stick auf allen 4 Ziel-MacBooks inkl.
  Prüfung von `capls` (sichtbare `DeviceMmio`-, `PciDevice`-, `DmaPool`- und `HeapPool`-Capabilities pro
  Treiber, `0` HW-Caps bei `vfs-server`), `[VTD]`-Bootzeile (`mode=bypass` auf `A1181`,
  `active drhd=0xFED91000`
  auf `A1278`–`A1502`) sowie Live-Fault-Recovery per `drvkill usb` / `drvkill storage` / `drvkill vfs`.

---

## 5. Verifikations- & Abnahmekriterien zum Schließen von `#54`

1. **Host-Unit-Tests (`make test`):**
   - `device_mmio_maps_uc_nx_enforces_bar_bounds_and_never_frees_bar_to_buddy` (`ipc/shmem.rs`),
   - `heap_pool_alloc_maps_rw_nx_enforces_quota_and_frees_all_frames_on_teardown` (`ipc/shmem.rs`),
   - `pci_device_cap_blocks_foreign_bdf_and_protects_active_vga_mse` (`ipc/pci_cap.rs`),
   - `level_intx_masks_delivers_coalesced_pulse_and_demasks_only_on_ack_or_stays_masked_on_fault`
     (`ipc/irq_ctrl.rs`),
   - `dma_teardown_unmaps_iommu_before_returning_frames_to_zone_dma32` (`ipc/dma_mem.rs`),
   - `gcmd_builder_preserves_active_ires_qies_and_never_clears_interrupt_remapping` &
     `sl_page_table_maps_3level_and_4level_iova_and_tears_down_cleanly` (`mm/vtd.rs`).
2. **Statische Isolations-, Stack- & ISA-Gates:**
   - `python3 scripts/check-driver-isolation.py --strict`: exakt `0` Symbole aus
     `ferrum_hal_{usb,storage,fs,audio}` in allen Release-Kernel-ELFs.
   - `python3 scripts/check-stack-sizes.py`: alle Funktionen `<= 2.048 B`, `kernel_main <= 1.536 B`.
   - `python3 scripts/check-isa-gates.py`: alle 4 Ring-3-Treiber-ELFs (`usb-drv`, `storage-drv`, `vfs-server`,
     `audio-drv`) strikt SSE2-kompatibel (`0` AVX/SSE4.1/`lzcnt`/`tzcnt`/`rdtscp`).
3. **QEMU-Smoke-Matrix (`make test-qemu-smoke`):**
   - Besteht alle Topologien inklusive `a1502_vtd`
     (`-machine q35 -device intel-iommu,intremap=off,caching-mode=on`)
     sowie den automatisierten `drvkill`-Supervisor-Recovery-Test (`0` geleakte `ZoneDma32`-Seiten nach
     Treiber-Respawn).
4. **Echte MacBook-Hardware (`A1181`–`A1502` via `[TD-36]`, strikt vom `FERRUMOS`-USB-Stick):**
   - Bestätigung von USB-Tastatur (`usb-drv`), Block-Storage (`storage-drv`), FAT32/exFAT (`vfs-server`),
     One-Shot-Boot-Chime (`audio-drv`), `capls` und `drvkill` auf `A1181`, `A1278`, `A1425` und `A1502` bei
     unberührtem internem macOS-Laufwerk (`WPROT` aktiv); der scharfe `RTADDR_REG`/`GCMD_SRTP`-Hardware-Commit
     wird anschließend separat in `[TD-35]` abgenommen.
