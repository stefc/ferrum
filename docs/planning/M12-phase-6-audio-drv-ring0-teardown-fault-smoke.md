# Milestone M12 – Phase 6: Ring-3-Audio (`audio-drv.elf`), Rückbau der Ring-0-Treiber (`0-B`-Nachweis) & Fault-Recovery-Matrix

## 1. Zielsetzung

Schließt Microkernel `Phase B` (Milestone M12) ab: lagert die Laufzeit-Fortsetzung des HDA-Audio-Streams in
den Ed25519-signierten Ring-3-Treiber `audio-drv.elf` (`VT-d` `Domain 4`) aus, entfernt sämtlichen USB-,
Storage-, Dateisystem- und Audio-Treibercode aus Ring 0 (`0-B`-Symbolnachweis in allen 4
`kernel.<modell>`-ELFs!) und beweist die Fehlertoleranz durch echte Live-Prozess-Abschüsse (`drvkill`) mit
unterbrechungsfreiem Supervisor-Restart in der erweiterten `12/12`-QEMU-Smoke-Matrix.

## 2. Betroffene Crates & Dateien

- `crates/audio-drv/` *(neues Ring-3-Binary → `/EFI/FERRUM/DRV/audio-drv.elf`, SSE2-Target,
  Ed25519-signiert)*:
  - Übernimmt `AudioHandoffState` (`intel-hda` `CS4206`, `cirrus` `CS4208`, `realtek` `ALC885` mit `MCP79`
    `AZX_DCAPS_CORBRP_SELF_CLEAR`) nach `ExitBootServices()` über `DeviceMmio` (HDA-`BAR0`), `PciDevice`
    (`ensure_pci_mmio_ready` nur bei echtem Controller-Reset) und ein dediziertes Handoff-/DMA-Mapping in
    `VT-d` `Domain 4`.
  - Pumpt den One-Shot-DDSP-Boot-Chime präemptiv in Ring 3 zu Ende, stoppt den Stream sauber und meldet
    `OP_AUDIO_ONESHOT_DONE` an Ring 0, woraufhin Ring 0 deterministisch das **Stufe-B-UEFI-Memory-Reclaim**
    (`EfiLoaderData` / `EfiBootServicesData`, wie gewohnt ohne `EfiBootServicesCode`!) auslöst.
  - Stellt RPCs für `audio`-Statusabfragen sowie `OP_AUDIO_STOP_FOR_SHUTDOWN` (`reboot` / `poweroff`) bereit.
- **Konsequenter Ring-0-Treiber-Rückbau (`crates/kernel/`):**
  - Entfernt `ferrum-hal-usb`, `ferrum-hal-storage`, `ferrum-hal-fs` und `ferrum-hal-audio` aus
    `crates/kernel/Cargo.toml`.
  - Entfernt die obsoleten Ring-0-Treiber-Bindungen (`crates/kernel/src/drivers/usb.rs`,
    `crates/kernel/src/drivers/storage/`, `crates/kernel/src/fs/{mod.rs,automount.rs}`, sowie den verwaisten
    M3-Stub `crates/kernel/src/audio/mod.rs`) und leitet `VfsGateway`/`HwGateway`/Shutdown-Flushes schlank auf
    die überwachten Ring-3-Service-Endpoints um.
  - Reduziert den Ring-0-`CoopScheduler` auf reine Kernel-Hausmeisteraufgaben (bzw. ersetzt verbleibende
    Treiber-Poll-Jobs durch die präemptiven Ring-3-Server).
- `crates/procutils/src/main.rs`, `Makefile`,
  `scripts/{make-usb-img.sh,update-usb-efi.sh,verify-ferrum.py,smoke-test-qemu.py}`:
  - Neues Diagnose-Applet `drvkill <usb|storage|vfs|audio>` (sendet mit `CAP_BIT_PROC_CTRL` einen
    Test-Fault-Trigger an den gewählten Treiber-Server bzw. prüft `ps`/`supv`-Restart-Zähler).
  - Build-, Image-, USB-Sync- und `verify-ferrum.py`-Pipeline bündeln und verifizieren alle **4** Treiber-ELFs
    (`/EFI/FERRUM/DRV/{usb-drv,storage-drv,vfs-server,audio-drv}.elf`) neben den **8** Utility-ELFs
    (`/EFI/FERRUM/*.elf`).
  - `scripts/smoke-test-qemu.py` wächst auf **`12/12` Profile** (inkl. `a1502_vtd` mit `intel-iommu`, `a1278`
    `-smp 4,cores=2,threads=2` & `-m 5G`, `a1181` `core2duo` TCG und Live-`drvkill`-Recovery-Sequenz für
    `usb`, `storage` und `vfs`).

## 3. Pflicht-Unit-Tests & Statische Binär-Gates

- `llvm-nm`-Gate (automatisiert in `scripts/check-driver-isolation.py` / Smoke-Precheck):
  - Prüft für `kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502`, dass **`0` Symbole** auf
    `ferrum_hal_usb`, `ferrum_hal_storage`, `ferrum_hal_fs` oder `ferrum_hal_audio` matchen.
- `llvm-objdump -d`-ISA-Gate:
  - Prüft für alle **12** Ring-3-ELFs (`8` Utilities + `4` Treiber), `BOOTIA32.EFI`, `BOOTX64.EFI` und
    `kernel.a1181` **`0`** verbotene `AVX`/`VEX`-, `SSE4.1`-, `rdtscp`- und `lzcnt`-Instruktionen
    (`kernel.a1278`/`a1425` zusätzlich `0` `AVX2`/`FMA`/`lzcnt`).
- `mm::reclaim::tests::stage_b_reclaim_waits_for_ring3_audio_oneshot_or_supervisor_fault`: Stellt sicher, dass
  Stufe-B-Reclaim auch dann sicher greift (bzw. DMA vorher stoppt), wenn `audio-drv.elf` während des
  Boot-Chimes faultet.

## 4. Phasen- & Milestone-M12-Abschluss-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy` (`-D warnings` über alle Targets &
  `--lib`), `make image-release` (`check-stack-sizes.py` grün),
  `python3 scripts/verify-ferrum.py target/ferrumos.img` (mit Dev-Key `--allow-unsigned-dev` bzw. Release-Key)
  und `python3 scripts/smoke-test-qemu.py --image target/ferrumos.img` **`12/12 PASS`** inkl.
  Live-Supervisor-Neustart von `usb-drv.elf`, `storage-drv.elf` und `vfs-server.elf` ohne System-Reboot!
