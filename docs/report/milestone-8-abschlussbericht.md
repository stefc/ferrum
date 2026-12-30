# ϜerrumΩΣ – Abschlussbericht Milestone 8 (`v0.8.0`)

**Datum:** 27. Dezember 2026
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) + 4× LZ4-gepackte ELF64-Kernel `kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502` (`--release`; Dev/CI `FRLZ4K v1` unsigniert, Release `FRLZ4K v2` mit Ed25519-Signatur)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, unverändert ohne ABI-Bruch; `0 Bytes` Storage-/USB-Code im Bootloader)
**Status Milestone M8:** **Erreicht (`v0.8.0`, in QEMU/OVMF sowie auf echter MacBook-Hardware `A1181`, `A1278`, `A1425` und `A1502` verifiziert)** (modellspezifisch feature-gegateter Massenspeicher-Stack `ferrum-hal-storage`: `USB-BOT`/`SCSI`, `SATA-AHCI`, `PCIe-NVMe`, `GPT`-Parser mit Write-Guard für produktive `Apple-APFS`-/`HFS+`-Volumes, `MCFG`-ECAM über Bus `3` hinaus mit zentralem `HybridPciBus`, `DMAR`-Basis-Audit, `BlockSubsystem`-Registry, HUD-Storage-Zeile & `lsblk`/`diskinfo`/`gpt`/`read`/`test-write`-Shell)

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

Milestone 8 wurde entlang des Sechs-Phasen-Plans (vgl. [`docs/planning/M8.md`](../planning/M8.md)) inklusive modellspezifischer Cargo-Feature-Flags (`0 B` NVMe-Code in `a1181`/`a1278`/`a1425`, `0 B` AHCI-Code in `a1502`, `0 B` Storage-Code in `ferrum-boot`) umgesetzt und sowohl in QEMU/OVMF (AHCI, xHCI/EHCI-USB-BOT, NVMe `512 B` & `4Kn` auf Bus `04`) als auch auf allen vier unterstützten MacBook-Generationen verifiziert:

| Testprofil / Gerät | Storage- & PCIe-Topologie | Geprüfte Schwerpunkte | Ergebnis |
| --- | --- | --- | --- |
| **QEMU / OVMF-KVM (`a1278`)** | `q35`, `sata0` (AHCI, APFS-Schutz), `sata1` (AHCI, Test-GPT), `usb0` (xHCI SuperSpeed BOT), `usb1` (EHCI High-Speed BOT) | `AHCI`-DMA-Read/Write, `USB-BOT`/`SCSI`, `GPT`-Erkennung, `WPROT`-Schutz auf `Apple-APFS`, `TEST-WRITE PASS` auf `sata1p3`/`usb0p3`/`usb1p3`, `811 ms` Boot, `116 fps` | **OK** – alle Controller & Shell-Befehle fehlerfrei |
| **QEMU / OVMF-KVM (`a1502`)** | `q35`, `rp4` / **Bus `04`** `NVMe` (`512 B` & `4Kn` LBA-Topologien) | `MCFG`-ECAM (`Bus > 3`), `NVMe` Admin-/IO-Queue & PRP, `TEST-WRITE PASS` auf `nvme0n1p3`, `272 ms`/`261 ms` Boot, `117`/`115 fps`, `0` AHCI-Symbole | **OK** – beide Sektorgrößen (`512 B` & `4Kn`) fehlerfrei |
| **QEMU / OVMF-TCG (`a1181`)** | `-cpu core2duo`, SSE2-only `kernel.a1181` | Core-2-Duo-ISA-Kompatibilität (`0` AVX/SSE4.1), Boot & Storage-Init ohne Crash | **OK** |
| **MacBook `A1181`** (`MacBook5,2`, P7350) | Nvidia `MCP79` SATA AHCI `[00:0B.0] 10DE:0AB9` (`ABAR=0xD3484000`, `PI=0x03`, `VS 1.2`), `MCFG` `0x00..0xFF @ 0xF0000000`, kein `DMAR` | `v0.8.78+7caf4d3` Boot (`splash_init=1012 ms`, `realtek-alc885`), `NVRAM BootConfig=0x64` (`Ziel 3701 ms`), Hardware-Dump `A1181-hardware.txt`, Nutzertest | **OK** – auf echter Hardware bestätigt (`2026-12-27`) |
| **MacBook Pro `A1278`** (`MacBookPro9,2`, i5-3210M) | Intel 7 Series SATA AHCI `[00:1F.2] 8086:1E03` (`ABAR=0xA0816000`, `PI=0x03`, `VS 1.3`), `MCFG` `0x00..0x9A @ 0xE0000000`, `DMAR` (`36b`, `INTR_REMAP=1`) | `v0.8.78+7caf4d3` Boot (`splash_init=559 ms`, `intel-hda`), Hardware-Dump `A1278-hardware.txt`, Nutzertest | **OK** – auf echter Hardware bestätigt (`2026-12-27`) |
| **MacBook Pro `A1425`** (`MacBookPro10,2`, i7-3540M) | Intel 7 Series SATA AHCI `[00:1F.2] 8086:1E03` (`ABAR=0xA0616000`, `PI=0x01`, `VS 1.3`), `MCFG` `0x00..0x9A @ 0xE0000000`, `DMAR` (`36b`, `INTR_REMAP=1`) | `v0.8.78+7caf4d3` Boot (`splash_init=1525 ms`, `intel-hda`), `NVRAM BootConfig=0x40`, Hardware-Dump `A1425-hardware.txt`, Nutzertest | **OK** – auf echter Hardware bestätigt (`2026-12-27`) |
| **MacBook Pro `A1502`** (`MacBookPro12,1`, i5-5287U) | Samsung **NVMe** `[04:00.0] 144D:A80D` (**Bus `04`**, `VS 2.0`, `CSTS=0x1`), `MCFG` `0x00..0x9B @ 0xE0000000`, `DMAR` (`39b`, `INTR_REMAP=1`, `X2APIC_OPT_OUT=1`) | `v0.8.78+7caf4d3` Boot (`splash_init=1061 ms`, `cirrus-cs4208`), `NVRAM BootConfig=0x62` (`Ziel 3011 ms`), Hardware-Dump `A1502-hardware.txt`, Nutzertest | **OK** – auf echter Hardware bestätigt (`2026-12-27`) |

---

## 2. Erreichte Ergebnisse in Milestone 8 (`v0.8.0`)

### 2.1 Phase 1 – `ferrum-hal-storage`, `BlockDevice`-Trait & `GPT`-Parser
- Neues, zyklusfreies `#![no_std]`-Crate [`crates/hal-storage`](../../crates/hal-storage):
  - Einheitliches `BlockDevice`-Trait (`crates/hal-storage/src/block.rs`) inkl. Sektor-Bounds-Checks, Read-/Write-Abstraktion und Write-Protection-Flags.
  - Vollständiger `GPT`-Partitionstabellen-Parser (`crates/hal-storage/src/gpt.rs`) mit `CRC32`-Header-/Entry-Prüfung, Backup-GPT-Awareness, GUID-Formatierung und expliziter Erkennung geschützter macOS-Partitionstypen (`Apple-APFS`, `HFS+`).
  - Stack-schonende In-Place-Initialisierung (`GptDiskLayout::reset_in_place`) und Heap-Boxing gegen `16-KiB`-Stack-Spitzen.

### 2.2 Phase 2 – `USB-BOT` / `SCSI` (`crates/hal-usb/src/bot.rs`, `crates/hal-storage/src/scsi.rs`)
- Mass-Storage-Class-Unterstützung (`Bulk-Only Transport`, `08:06:50`) über `xHCI` (`crates/hal-usb/src/xhci.rs`) und `EHCI` (`crates/hal-usb/src/ehci.rs`) inkl. Bulk-IN/OUT-Pipes, `CBW`/`CSW`-Handling und `RESET_RECOVERY`.
- `SCSI`-Kommandoschicht (`INQUIRY`, `TEST_UNIT_READY`, `REQUEST_SENSE`, `READ_CAPACITY(10/16)`, `READ(10/16)`, `WRITE(10/16)`).

### 2.3 Phase 3 – `SATA-AHCI` (`crates/hal-storage/src/ahci/`)
- Vollständige AHCI-Controller- und Port-Implementierung (`regs.rs`, `cmd.rs`, `port.rs`, `mod.rs`) für Intel-7-Series (`8086:1E03` auf `A1278`/`A1425`) und Nvidia `MCP79` (`10DE:0AB9` auf `A1181`) inkl. `S64A`-Support, FIS-/CLB-DMA-Einrichtung, `IDENTIFY DEVICE` und synchronem DMA-Read/Write.
- Feature-Gating stellt sicher, dass `kernel.a1502` **0** `ahci`-Symbole enthält.

### 2.4 Phase 4 – `MCFG`-ECAM (`Bus > 3`), `DMAR`-Audit & `PCIe-NVMe` (`crates/hal-storage/src/nvme/`)
- **`[TD-02]` abgeschlossen:** `MCFG`-ECAM wird in `crates/kernel/src/runtime.rs` und `crates/kernel/src/arch/acpi.rs` über Bus `3` hinaus geöffnet (z. B. `Bus 04` auf `A1502` für `144D:A80D`) und über einen zentralen, per `IrqSpinLock` geschützten `HybridPciBus` bereitgestellt.
- Vollständige `NVMe`-Implementierung (`regs.rs`, `queue.rs`, `prp.rs`, `mod.rs`) mit Admin-/I/O-Submission-/Completion-Queues, `PRP1`/`PRP2`, `Identify Controller/Namespace` und Unterstützung für `512 B`- sowie `4Kn`-Sektorgrößen.
- Feature-Gating stellt sicher, dass `kernel.a1181`, `kernel.a1278` und `kernel.a1425` **0** `nvme`-Symbole enthalten.

### 2.5 Phase 5 – Kernel-Integration, `BlockSubsystem`, Write-Guard & Shell
- Neues Kernel-Subsystem [`crates/kernel/src/drivers/storage.rs`](../../crates/kernel/src/drivers/storage.rs) mit geordneter Initialisierung (`init_ahci_disks`, `init_nvme_disks`, `init_usb_bot_disks`), Partition-Write-Guard (`WPROT` auf `Apple-APFS`), Live-HUD-Anzeige (`crates/kernel/src/graphics/diag.rs`, `hud_loop.rs`) und Shell-Befehlen (`crates/kernel/src/graphics/shell_cmd.rs`).

### 2.6 Phase 6 – Feature-Isolation, QEMU-Test-Rig & Hardware-Verifikation
- Reproduzierbarer Testplatten-Generator [`scripts/make-qemu-test-disks.py`](../../scripts/make-qemu-test-disks.py) und erweitertes [`scripts/run-qemu.sh`](../../scripts/run-qemu.sh) (Multi-Bus-`q35`, `sata0`/`sata1`, `usb0`/`usb1`, `nvme0n1` `512 B` & `4Kn`).
- Alle vier MacBooks (`A1181`, `A1278`, `A1425`, `A1502`) lieferten am `2026-12-27` fehlerfreie `v0.8.78+7caf4d3`-Boot-Logs und vollständige `<Modell>-hardware.txt`-Dumps (inkl. Messwert-Eintrag in [`docs/audio-benchmarks.md`](../audio-benchmarks.md)).

---

## 3. Durchgeführte Verifikationen

- **Host-Tests & Clippy-Matrix (`3050fa0`):** `make test` (`ferrum-hal-storage` `14/14`, `ferrum-hal-usb` `28/28`, `ferrum-hal` `8/8`, alle 4 `ferrum-kernel`-Targets) und `make clippy` (27 Läufe, `0` Warnungen) — **grün**.
- **Release-Build & Stack-Budget-Gate (`3050fa0`):** `make esp-release` + `python3 scripts/check-stack-sizes.py` (`kernel_main = 488 B <= 1.536 B`, alle Funktionen `<= 2.048 B`, Guard `4.096 B`, Stack `16.384 B`) — **Exit-Code `0`**.
- **Feature-Isolation & Core-2-Duo-ISA-Gate (`3050fa0`):** `llvm-nm` (`core2`/`ivy`: `0` `nvme` / `6` `ahci`; `broadwell`: `0` `ahci` / `8` `nvme`; `boot64`/`boot32`: `0` `ferrum_hal_storage`), `llvm-objdump -d` (`0` AVX/SSE4.1 in `BOOTIA32.EFI` und `kernel.a1181`) — **grün**.
- **QEMU/OVMF (`3050fa0`):** `a1278` (`sata0`, `sata1`, `usb0`, `usb1`), `a1502` (`512 B` & `4Kn` NVMe auf Bus `04`), `a1181` (`-cpu core2duo` TCG), interaktive DMA-Tests (`WPROT` auf `Apple-APFS`; `TEST-WRITE PASS` auf `sata1p3`, `usb0p3`, `usb1p3`, `nvme0n1p3`) — **grün**.
- **Echte MacBook-Hardware (`v0.8.78+7caf4d3`, `2026-12-27`):** `A1181`, `A1278`, `A1425` und `A1502` erfolgreich gebootet, frische Boot-Logs & `<Modell>-hardware.txt` ausgewertet, alle Hardware-Tests vom Nutzer bestätigt. *(Hinweis: Nach `3050fa0` wurden ausschließlich Dokumentationsdateien geändert.)*

---

## 4. Offene Punkte, Top-5-Tech-Debts & Ausblick

- **Top-5-Tech-Debt-Audit aus M8:** In [`docs/backlog-plan.md`](../backlog-plan.md) als `[TD-06]` bis `[TD-10]` erfasst (`[TD-02]` wurde durch M8 abgeschlossen): `OHCI`-`USB-BOT` + Bulk-Hotplug-Cleanup, `A1502`-VT-d-/NVMe-Flush-/FLR-Hardening, Multi-Queue-/MSI-X-Completion statt Polling, Modularisierung von `drivers/storage.rs` (`1.175 LOC`) und CI-Smoke-Test-Automatisierung für `make-qemu-test-disks.py`.
- **Zusätzlich im Backlog erfasst:** `Fn + F1` / `Fn + F2` Helligkeitsregelung des internen Displays mit persistenter `1-Byte`-NVRAM-Variable `DisplayBrightness` ([`docs/spec/NVRAM_SPEC.md`](../spec/NVRAM_SPEC.md) `v1.1`).
- **Ausblick auf Milestone M9 (`v0.9.0`, FAT32-Dateisystem):** Lese-/Schreibanbindung auf Basis des in M8 geschaffenen `BlockDevice`-Traits und `GPT`-Layers, Verzeichnis- und Datei-Operationen sowie Vorbereitung für WAV-/Font-Assets.
