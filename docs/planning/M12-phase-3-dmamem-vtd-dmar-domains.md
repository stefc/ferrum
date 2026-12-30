# Milestone M12 – Phase 3: `DmaMem`-Capabilities & Ring-0-Intel-`VT-d`-Domänen (`DMAR`, `[TD-31]` Teil 2 & `[TD-07]`)

## 1. Zielsetzung

Implementiert die Hardware-DMA-Isolation für Ring-3-Treiber gemäß
[`docs/spec/PROCESS_IPC_SPEC.md` §10.2](../spec/PROCESS_IPC_SPEC.md), `[TD-31]`
([#54](https://github.com/stefc/ferrum/issues/54)) und `[TD-07]`
([#35](https://github.com/stefc/ferrum/issues/35)): vollständiges `DMAR`-(`DRHD` + `RMRR`)-Parsing,
Ring-0-Intel-`VT-d`-Second-Level-Page-Tables für alle drei Core-i-MacBooks (`A1278`/`A1425` `36b`, `A1502`
`39b`, jeweils `GSTS = 0xC3000000` mit aktivem `TES=1` und `IRES=1`!), sauberer Direkt-DMA-Bypass für `A1181`
(kein `DMAR`) sowie `DmaMem`-Capabilities mit Use-After-Free-freiem Teardown.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/arch/acpi.rs`:
  - Erweitert `DmarInfo` um
    `DmarRmrrRegion { segment: u16, base_phys: u64, limit_phys: u64, scopes: [u16; 8], scope_count: u8 }`
    (`MAX_DMAR_RMRRS = 8`) sowie DRHD-Device-Scopes (damit `DRHD #0` `include_all=0` für iGPU `00:02.0` sauber
    von `DRHD #1` `include_all=1` `@ 0xFED91000` getrennt wird!).
- `crates/kernel/src/mm/{vtd.rs,mod.rs}` *(neu: `vtd.rs`)*:
  - Liest `VER_REG`, `CAP_REG` (`SAGAW` für 3-Level `39-Bit` vs. 4-Level `48-Bit` SL-Paging, `ND`, `CM`,
    `FRO`) und `ECAP_REG` (`C` Page-Walk-Coherency, `IRO`).
  - Verwaltet Root-Table (`4 KiB`), Context-Tables (`4 KiB` je aktivem PCI-Bus `0x00`..`0x04`) und
    Second-Level-Page-Tables pro Domäne (`Domain 1`: Ring-0/Handoff/`RMRR`, `Domain 2`: `usb-drv`, `Domain 3`:
    `storage-drv`, `Domain 4`: `audio-drv`) aus `ZonePolicy::Dma32Only`.
  - **Drei harte MacBook-Hardware-Invarianten (`A1278`–`A1502`):**
    1. **`RMRR`-Übernahme vor `SRTP`:** Alle `RMRR`-Bereiche (`0x89800000..0x8FFFFFFF`) werden vor dem
       Umschalten von `RTADDR_REG` 1:1 (`SL_PTE_READ | SL_PTE_WRITE`) in die betroffenen BDF-Domänen
       eingetragen.
    2. **`GSTS.IRES`-Schutz bei `GCMD`-Writes:** Jedes Schreiben auf `GCMD_REG` berechnet
       `persistent = read32(GSTS_REG) & 0x96FF_FFFF` und setzt/ändert nur das gewünschte Aktionsbit
       (`GCMD_SRTP`, `GCMD_TE`), sodass **`GSTS.IRES = 1` (`IRTA_REG` Interrupt Remapping)** niemals
       abgeschaltet wird!
    3. **Cache-Kohärenz (`ECAP.C == 0`):** Ist `ECAP.C == 0`, wird jede geänderte Root-, Context- und
       SL-PTE-Cacheline vor `CCMD`/`IOTLB`-Invalidierung per `clflush` + `mfence` zurückgeschrieben.
  - Diagnose-Helfer `vtd::poll_fault_record()` friert im Fehlerfall das erste `FRCD`-Fault-Register
    (`source_id`, `fault_addr`, `fault_reason`) ein und gibt `[VTD-ERR]` auf HUD/`COM1` aus
    (First-Error-Freeze!).
- `crates/kernel/src/proc/handle.rs` & `crates/kernel/src/ipc/{dma_mem.rs,shmem.rs}`:
  - `HandleEntry::DmaPool { domain_id: u16, bdf: u16, max_pages: u16, rights: u16 }` &
    `HandleEntry::DmaMem { dma_id: u32, rights: u16 }`.
  - Alloziert genullte, physisch zusammenhängende `ZoneDma32`-Seiten (`Order 0..=10`, `< 4 GiB`), trägt
    `iova == dma_phys` in die `VT-d`-Domäne (`domain_id`) ein, mappt den Puffer per `sys_mem_map` nach Ring 3
    und gibt `(user_vaddr, dma_phys)` zurück.
  - **Sichere Freigabe-Reihenfolge bei Prozess-Exit/`Faulted`:** `PCI COMMAND.BME = 0` →
    `vtd::unmap_domain_range` + synchroner `IOTLB`-Flush → User-PTE-Unmap → `buddy::free_pages`.

## 3. Pflicht-Unit-Tests

- `arch::acpi::tests::parses_real_macbook_dmar_drhd_and_rmrr_scopes_a1278_a1425_a1502`: Testet synthetische
  Byte-Abbilder der realen `A1278`-(`36b`), `A1425`-(`36b`) und `A1502`-(`39b`, Bus `04`)-`DMAR`-Tabellen
  inkl. `DRHD #0`/`#1` und `RMRR`.
- `mm::vtd::tests::gcmd_builder_preserves_active_ires_qies_and_never_clears_interrupt_remapping`: Prüft die
  reine `const fn` `build_gcmd_from_gsts(gsts, action_bits)` gegen `GSTS = 0xC300_0000`.
- `mm::vtd::tests::sl_page_table_maps_3level_and_4level_iova_and_tears_down_cleanly`: Prüft 3-Level- (`39b`)
  und 4-Level- (`48b`) Second-Level-Mappings, `RMRR`-Vorbelegung und vollständige Freigabe.
- `ipc::dma_mem::tests::dma_teardown_unmaps_iommu_before_returning_frames_to_zone_dma32`: Verifiziert strikte
  `ZoneDma32`-Zuteilung (`< 0x1_0000_0000`, selbst wenn `ZoneNormal >= 4 GiB` voll verfügbar ist!) und die
  exakte Teardown-Reihenfolge.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`
  (`check-stack-sizes.py` grün) sowie `smoke-test-qemu.py` erweitert um ein **`intel-iommu`-Testprofil**
  (`-device intel-iommu,intremap=off,caching-mode=on`), das den Boot mit aktiver `VT-d`-Engine grün besteht!
