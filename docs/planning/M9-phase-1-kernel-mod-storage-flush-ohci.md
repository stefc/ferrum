# M9 – Phase 1: Kernel-Modul-Konsolidierung (`fs/` & `shell/`), Storage-`FLUSH`-Kette & `OHCI`-Bulk-Transport (`[TD-03]`, `[TD-09]`, `[TD-06]`, `[TD-07]`)

**Master-Plan:** [`M9.md`](M9.md) · **Nächste Phase:**
[`M9-phase-2-hal-fs-core-fat32.md`](M9-phase-2-hal-fs-core-fat32.md)  
**Ziel-Release:** `v0.9.0` · **Abgedeckte Backlog-Tickets:** `[TD-03]`, `[TD-09]`, `[TD-06]`, `[TD-07]`

---

## 1. Zielsetzung & Motivation

Bevor das Dateisystem (`FAT32` + `exFAT`), der virtuelle `/boot/efi`-Mount-Baum und die neuen
Dateisystem-Befehle (`cd`, `pwd`, `ls`, `cat`, `mount`, …) entstehen, räumt Phase 1 vier strukturelle und
hardwarenahe Schulden aus M7/M8 aus dem Weg:

1. **Einheitlicher Kernel-Modulbaum (`[TD-03]`):**
   `crates/kernel/src/lib.rs` und `crates/kernel/src/main.rs` binden künftig dieselben echten Module `fs` und
   `shell` ein; veraltete Sprint-1/3-Attrappen (`fs/mod.rs`-Platzhalter, leerer `shell/mod.rs`-Stub,
   unbenutzter `terminal/mod.rs`-Stub) werden bereinigt und der Diagnose-/Shell-Interpreter sauber aus
   `graphics/shell_cmd.rs` nach `shell/` überführt (mit Re-Export falls nötig), sodass VFS-Pfadlogik und
   Shell-Parser nativ per `cargo test -p ferrum-kernel --lib` auf dem Host getestet werden können.
2. **Modularisierung von `drivers/storage` (`[TD-09]`):**
   Aufteilung des `1.175` Zeilen großen `crates/kernel/src/drivers/storage.rs` in klar abgegrenzte Teilmodule
   (`mod.rs`, `registry.rs`, `ahci_bind.rs`, `nvme_bind.rs`, `usb_bot_bind.rs`), sodass `Vfs` in Phase 4 über
   saubere Disk-/Partitions-Handles (`DiskId`, `PartitionRef`) zugreift.
3. **Durchgängige Storage-Cache-`FLUSH`-Kette & `A1502`-NVMe-Härtung (`[TD-07]`):**
   Ergänzt `BlockSubsystem::flush_all(&mut plat)` und bindet es verbindlich in den kontrollierten `reboot`-
   und `poweroff`-Pfad (`ACPI S5`) ein (später in Phase 4 vorgeschaltet durch `Vfs::sync_all()`). Härtet
   zugleich den `NVMe`-Controller-Disable/Reset-Pfad (`CC.SHN = 01b` Normal Shutdown Notification vor
   `ACPI S5`, saubere `CSTS.SHST`-Warteschleife mit Timeout) für den `Samsung 144D:A80D` auf `A1502`
   (`Bus 04`).
4. **`OHCI`-Bulk-IN/OUT-Transport (`A1181`) & USB-BOT-Hotplug-Teardown (`[TD-06]`):**
   Vervollständigt `crates/hal-usb/src/ohci.rs` hinter `#[cfg(feature = "storage")]` um echte `Bulk-IN`- und
   `Bulk-OUT`-Endpoint-Deskriptoren (`HcBulkHeadED`, `HcControl.BLE`, `HcCommandStatus.BLF`, persistentes
   `DATA0`/`DATA1`-Toggle), sodass am `A1181` (`MacBook5,2`) auch Full-Speed-USB-1.1-Sticks/Hubs über
   `USB-BOT` laufen (`0 B` in `a1278`/`a1425`/`a1502`!). Ergänzt `close_bulk_pair` und sauberes Deregistrieren
   abgezogener USB-Laufwerke bei `usb --rescan`.

---

## 2. Betroffene Crates & Dateien

- **`crates/kernel/src/{lib.rs,main.rs,runtime.rs}`:** Angleichung der `mod fs;` / `mod shell;`-Einbindung für
  Host-Tests und Bare-Metal; Einbindung von `flush_on_shutdown()` vor `arch::power::{reboot, poweroff}`.
- **`crates/kernel/src/shell/` (Migration aus `graphics/shell_cmd.rs`):**
  - `shell/mod.rs`: `ShellContext`, `ShellAction`, Befehls-Dispatcher & Re-Exports.
  - `shell/sys_cmds.rs` / `shell/hw_cmds.rs`: bestehende System-, Speicher-, PCI-, USB- und Block-Befehle,
    vorbereitet für `shell/fs_cmds.rs` in Phase 5.
- **`crates/kernel/src/drivers/storage/` (Split aus `drivers/storage.rs`):**
  - `mod.rs`: `BlockSubsystem`, `flush_all()`, `shutdown_notify_all()`.
  - `registry.rs`: `DiskId(u16)` (stabil über Hotplug-Zyklen per Generation-Counter!), `PartitionHandle`,
    `read_partition_blocks()`, `write_partition_blocks()` (zwingend durch
    `WriteProtectPolicy::check_write_allowed`), `detach_usb_controller_disks()`.
  - `ahci_bind.rs`
    (`#[cfg(any(feature = "target-a1181", feature = "target-a1278", feature = "target-a1425"))]`)
  - `nvme_bind.rs` (`#[cfg(feature = "target-a1502")]`)
  - `usb_bot_bind.rs`
- **`crates/hal-storage/src/nvme/{regs.rs,mod.rs}`:**
  - `CC_SHN_MASK` / `CC_SHN_NORMAL (0x1 << 14)`, `CSTS_SHST_MASK (0x3 << 2)` / `CSTS_SHST_COMPLETE (0x2 << 2)`
    als reine `const fn`-Builder; `NvmeNamespaceDrive::shutdown_notify(&mut self, plat)` führt `NVM FLUSH` +
    `CC.SHN = Normal` mit gebundenem Timeout (`<= 500 ms`, non-fatal bei Timeout) aus.
- **`crates/hal-usb/src/{lib.rs,ohci.rs,ehci.rs,xhci.rs}`:**
  - `OhciController`: Implementierung von `open_bulk_pair`, `bulk_transfer`, `reset_bulk_pipe`,
    `close_bulk_pair` über `MAX_BULK_PAIRS_PER_HC = 4` (`16-B`-aligned `OhciEd` + `OhciTd`-Kette in
    `ZoneDma32`, `64-B`-Cacheline-isoliert).
  - `UsbHostController::close_bulk_pair(&mut self, handle: UsbBulkPairHandle, plat: &mut dyn HalPlatform)` zur
    sauberen Freigabe bei USB-Rescan/Detach.

---

## 3. Wichtige Hardware- & Architektur-Invarianten

> [!WARNING]
> **1. Generationssichere `DiskId` gegen Stale-Mount-Zugriffe nach USB-Hotplug:**
> Wird ein externer USB-Stick unter `/mnt/usb` gemountet, abgezogen und ein *anderer* USB-Stick eingesteckt
> (`usb --rescan`), darf ein altes Mount-Handle niemals versehentlich Sektoren des neuen Sticks adressieren!
> `DiskId { slot: u8, generation: u16 }` invalidiert beim Abziehen automatisch alle offenen Mounts dieses
> Geräts (`Err(StorageError::MediaNotPresent)`).

> [!IMPORTANT]
> **2. `OHCI` Bulk-List-Steuerung (`A1181` NVIDIA MCP79 `10DE:0AA5`/`0AA7`):**
> Vor Änderung von `HcBulkHeadED` muss `HcControl.BLE` (`Bit 5`) gelöscht und ein `SOF`-Frame (~`1 ms`)
> abgewartet werden (`HcBulkCurrentED = 0`), danach `HcBulkHeadED` setzen, `HcControl.BLE = 1` aktivieren und
> pro angestoßenem Transfer `HcCommandStatus = BLF (1 << 2)` triggern (`BLF` ist ein Write-to-Set-Command-Bit,
> kein RMW auf `HcCommandStatus`!).

---

## 4. Pflicht-Unit-Tests (Phase 1)

1. `crates/hal-usb/src/ohci.rs`:
   - `ohci_bulk_ed_td_layout_and_toggle_carry`: Prüft `size_of::<OhciEd>() == 16`, `OhciTd`-Alignment,
     `DATA0`/`DATA1`-Toggle-Übernahme aus `head_p & 0x2` sowie Halt-Bit (`head_p & 0x1`) bei `STALL`.
   - `ohci_cmd_status_blf_write_is_not_rmw`: Verifiziert, dass `BLF` ohne gesetzte fremde Command-Bits (`HCR`,
     `OCR`) erzeugt wird.
2. `crates/hal-storage/src/nvme/regs.rs`:
   - `nvme_cc_shutdown_notification_builder`: Prüft `build_cc_shn_normal(cc)` und
     `is_csts_shutdown_complete(csts)`.
3. `crates/kernel/src/drivers/storage/registry.rs` (neu auch via `cargo test -p ferrum-kernel --lib`):
   - `generation_mismatch_rejects_stale_disk_id_after_usb_detach`: Simuliert `register -> detach -> register`
     und verifiziert `Err(StorageError::MediaNotPresent)` auf dem alten `DiskId`.
   - `partition_io_always_enforces_write_protect_policy`: Verifiziert, dass `write_partition_blocks` auf
     `EfiSystem` und `AppleApfs` vor jedem Backend-Aufruf mit `StorageError::WriteProtected` abbricht.
