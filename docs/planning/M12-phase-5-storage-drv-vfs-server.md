# Milestone M12 – Phase 5: Ring-3-Massenspeicher (`storage-drv.elf`) & Dateisystem-Server (`vfs-server.elf`, `[TD-07]`)

## 1. Zielsetzung

Überführt den gesamten Block-Storage-Stack (`AHCI`, `NVMe` inkl. `MCFG`-Bus `04` & Reset-Härtung `[TD-07]`
[#35](https://github.com/stefc/ferrum/issues/35), `USB-BOT` und GPT-Partitionserkennung) in den isolierten
Ring-3-Treiber `storage-drv.elf` (`VT-d` `Domain 3`) sowie die Dateisysteme (`FAT32` Read-Only `/boot/efi`,
`exFAT` Read/Write `/mnt/data`) in den komplett hardwarefreien Ring-3-Server `vfs-server.elf` (`0`
MMIO-/DMA-/IRQ-Capabilities).

## 2. Betroffene Crates & Dateien

- `crates/hal-storage/src/nvme/mod.rs` (`[TD-07]`, [#35](https://github.com/stefc/ferrum/issues/35)):
  - Gehärteter Controller-Disable-/Re-Init-Pfad (`CC.EN = 0` → Polling auf `CSTS.RDY == 0` mit
    `CAP.TO`-abgeleitetem Timeout und sauberem Queue-Reset), damit `storage-drv.elf` sowohl beim Kaltstart als
    auch nach einem Supervisor-Restart auf Apple-NVMe-SSDs (`A1502`, Bus `04`) deterministisch anläuft.
- `crates/storage-drv/` *(neues Ring-3-Binary → `/EFI/FERRUM/DRV/storage-drv.elf`, SSE2-Target,
  Ed25519-signiert)*:
  - Nutzt `UserHalPlatform` (`DeviceMmio`, `DmaMem` in `VT-d` `Domain 3`, `PciDevice`, `IrqControl`-Pulses)
    für `AHCI` und `NVMe` sowie einen `Endpoint`-Client zu `usb-drv.elf` für `USB-BOT`
    (`SCSI READ(10)`/`WRITE(10)`/`SYNCHRONIZE CACHE(10)`).
  - Parst GPT-Partitionstabellen und erzwingt die **`WriteProtectPolicy` (`WPROT`) doppelt**:
    1. Partitionen mit `Apple-APFS`-, `Apple-HFS+`-, `Apple-CoreStorage`-, `Apple-Boot`- oder
       `EFI-System`-GUID werden als unveränderlich Read-Only markiert (`OP_BLK_WRITE` wird unabhängig von
       Caller-Flags mit `Errno::WriteProtected` abgewiesen).
    2. `vfs-server.elf` erhält für `/boot/efi` ausschließlich ein Read-Only-Partition-Token und für
       `/mnt/data` (`FERRUM-DATA` `exFAT`) ein Read/Write-Token.
  - Bedient `OP_BLK_READ_EXTENT` (bis `64 KiB` pro Lease/SharedMem-Fenster für schnelle `A1181`-EHCI-Bursts!),
    `OP_BLK_WRITE_EXTENT`, `OP_BLK_FLUSH` und `lsblk`/`gpt`/`blk`-Introspektion.
- `crates/vfs-server/` *(neues Ring-3-Binary → `/EFI/FERRUM/DRV/vfs-server.elf`, SSE2-Target,
  Ed25519-signiert)*:
  - Besitzt **keinerlei** Hardware-Capabilities (`0` `DeviceMmio`, `0` `DmaMem`, `0` `IrqControl`, `0`
    `PciDevice`) — spricht ausschließlich über IPC + `SharedMem`/Leases mit `storage-drv.elf`!
  - Mountet beim Start automatisch `/boot/efi` (`FAT32` Read-Only, `64`-Sektor-Cache + `64-KiB`-Extent-Bursts)
    sowie optional `/mnt/data` (`exFAT` Read/Write) und reicht `/boot/efi/EFI/FERRUM/*.elf` einmalig zur
    Signaturprüfung (`sys_elf_verify` / `VerifiedElfCache` + `__discover`) weiter.
  - Bedient alle VFS-Operationen (`ls`, `cat`, `stat`, `df`, `cd`, `mount`, `umount`, `cp`, `mv`, `mkdir`,
    `touch`, `write`, `rm`, `rmdir`, Shell-`>`/`>>` und `FLUSH`-Kette vor `reboot`/`poweroff`).

## 3. Pflicht-Unit-Tests

- `storage_drv::wprot::tests::blocks_writes_to_apple_apfs_hfs_and_esp_even_on_rw_opcode`: Prüft alle
  geschützten Apple-/UEFI-GPT-GUIDs gegen jeglichen Schreibversuch.
- `hal_storage::nvme::tests::controller_reinit_waits_for_csts_rdy_clear_within_cap_to_budget`: Prüft den
  gehärteten `[TD-07]`-Supervisor-Re-Init-Pfad inkl. Timeout-Abbruch.
- `vfs_server::tests::recovers_clean_mount_and_retries_read_after_storage_peer_dead`: Simuliert
  `Err(PeerDead)` während eines `storage-drv`-Neustarts und verifiziert transparentes Re-Open auf
  Read-Only-/Clean-Mounts.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`
  (`storage-drv.elf` + `vfs-server.elf` signiert in `EFI/FERRUM/DRV/`) sowie `smoke-test-qemu.py` **PASS**
  über `a1181` (USB-BOT), `a1278` (AHCI + Dual-USB + `5G` High-RAM) und `a1502` (NVMe `512 B` & `4Kn` +
  `intel-iommu`).
