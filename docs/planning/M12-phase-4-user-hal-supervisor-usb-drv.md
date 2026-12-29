# Milestone M12 – Phase 4: `UserHalPlatform`, Ring-0-Supervisor-Recovery & Ring-3-USB-Server (`usb-drv.elf`, `[TD-01]`)

## 1. Zielsetzung

Baut das gemeinsame `#![no_std]`-Userspace-Treiber-SDK in `crates/user-rt`, den Ring-0-Treiber-Supervisor für
unterbrechungsfreien Neustart abgestürzter Ring-3-Server (`Faulted` → `PeerDead` → Respawn aus
`VerifiedElfCache`) und überführt als ersten produktiven Hardware-Stack den gesamten USB-Host- &
HID-Tastatur-Stack (`xHCI -> EHCI -> OHCI`, inkl. `[TD-01]` [#34](https://github.com/stefc/ferrum/issues/34))
in den Ed25519-signierten Ring-3-Server `usb-drv.elf`.

## 2. Betroffene Crates & Dateien

- `crates/user-rt/src/{hal_plat.rs,pci_proxy.rs,irq_wait.rs,lib.rs}`:
  - **`UserHalPlatform`**: Implementiert `ferrum_common::HalPlatform` in Ring 3:
    - `stall_us(us)` über die Zero-Syscall-`ClockPage` (`lfence; rdtsc`, `0` Syscalls),
    - `alloc_dma_region(pages)` / `free_dma_region` über `DmaPool` + `sys_mem_map(DmaMem)` → liefert
      `DmaAllocation { cpu_virt: user_va, dma_phys: iova_or_phys, pages }`,
    - `mmio_virt(bar_phys)` über die per `sys_mem_map(DeviceMmio)` eingeblendete BAR-Tabelle.
  - **`UserPciBus`**: Implementiert `ferrum_common::PciConfigBus` über das BDF-gebundene `PciDevice`-Handle.
- `crates/kernel/src/proc/supervisor.rs` *(neu)* & `crates/kernel/src/ipc/sync_rpc.rs`:
  - Verwaltet logische System-Service-Slots (`ServiceId::{Usb, Storage, Vfs, Audio}`) mit generationssicherer
    Endpoint-Indirektion:
    1. Fällt ein überwachter Server in `Faulted` oder unerwartetes `Dead`, schaltet der Supervisor sofort
       `PCI COMMAND.BME = 0` auf allen zugeordneten BDFs, maskiert dessen `IrqControl`-Vektoren, räumt alle
       `DmaMem`-Mappings + `VT-d`-SL-PTEs (`IOTLB`-Flush) ab und weckt laufende
       `SendBlocked`/`ReplyBlocked`-Clients mit `Err(Errno::PeerDead)`.
    2. Startet den Server aus dem bereits im RAM liegenden `VerifiedElfCache`-Eintrag (`BootModuleTable`) mit
       frischen Capabilities neu (Rate-Limit/Backoff gegen Endlos-Crash-Loops) und protokolliert
       `[SUPV-RESTART]` im HUD-Konsolenband.
- `crates/hal-usb/src/xhci.rs` (`[TD-01]`, [#34](https://github.com/stefc/ferrum/issues/34)):
  - Vervollständigt `close_interrupt_pipe` und den Slot-Teardown um `STOP_ENDPOINT`, `DISABLE_SLOT`,
    `DCBAA[slot] = 0` und `plat.free_dma_region(...)` inkl. Fehler-Rollback, damit `usb --rescan`, Hotplug und
    Supervisor-Restarts keine Hardware-Slots oder `ZoneDma32`-Seiten leaken.
- `crates/usb-drv/` *(neues Ring-3-Binary → `/EFI/FERRUM/DRV/usb-drv.elf`, SSE2-Target, Ed25519-signiert)*:
  - Initialisiert USB-Controller strikt in der Reihenfolge **`xHCI -> EHCI -> OHCI`** (erhält `A1181`
    Companion-`PortOwner=1`, Intel-7-Series-`EHCI` `AC64` `128-B`-QH/`64-B`-qTD und `xHCI` `PORTSC_PED`
    `RW1CS`-Schutz).
  - Wartet per `sys_recv` auf `IrqControl`-Pulses (`0x40..=0x4F`) + `250-ms`-Hotplug-Tick, schiebt
    HID-Boot-Keyboard-Events in einen Lockfree-`SharedMem`-Ring + Console-Pulse und beantwortet RPCs für
    `USB-BOT` (`OP_USB_BOT_XFER`) sowie `lsusb`/`usb --ports`/`usb --rescan`.

## 3. Pflicht-Unit-Tests

- `hal_usb::xhci::tests::close_pipe_and_slot_teardown_issues_stop_endpoint_disable_slot_and_frees_dma`: Prüft
  `[TD-01]`-Befehlsfolge und `0` geleakte `DmaAllocation`-Seiten über `100` Rescan-Zyklen.
- `proc::supervisor::tests::faulted_driver_disables_bme_flushes_vtd_wakes_clients_peerdead_and_respawns`:
  Verifiziert Teardown-Reihenfolge, `PeerDead`-Zustellung, frische `ProcessId.generation` und
  Crash-Loop-Bremse.
- `user_rt::hal_plat::tests::bar_offset_translation_rejects_out_of_bounds_mmio_ranges`: Prüft strikte
  BAR-Adressübersetzung in `UserHalPlatform`.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release` (`usb-drv.elf`
  mit `0` AVX/SSE4.1/`lzcnt` gebaut, signiert und per `BootModuleTable` geladen) sowie `smoke-test-qemu.py`
  **PASS** (HID-Tastatur + `lsusb` laufen über `usb-drv.elf` in Ring 3!).
