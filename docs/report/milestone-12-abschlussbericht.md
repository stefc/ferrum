# ϜerrumΩΣ – Abschlussbericht Milestone 12 (`v0.12.0`)

**Datum:** 29. Dezember 2026  
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI` + `System/Library/CoreServices/boot.efi`), 4×
LZ4-gepackte Higher-Half-ELF64-Kernel `kernel.a1181` (`664 KiB`), `kernel.a1278` (`683 KiB`),
`kernel.a1425` (`684 KiB`), `kernel.a1502` (`693 KiB`), 8 Ed25519-signierte Ring-3-Utilities unter
`/EFI/FERRUM/*.elf` (inkl. `drvkill`) sowie **4 Ed25519-signierte Ring-3-Treiber-Server** unter
`/EFI/FERRUM/DRV/*.elf` (`audio-drv.elf`, `usb-drv.elf`, `storage-drv.elf`, `vfs-server.elf`)  
**ABI-Basis:** `BootInfo` ABI v8 (`400 Bytes`, `#[repr(C)]`, Cross-Bitness 32/64 ohne `usize`/`Option`;
`boot_modules_addr`/`boot_modules_bytes` für Treiber-Preload vor `ExitBootServices()` bei `0 B`
Treiber-HAL-Code im Bootloader) + Ring-3-Treiber-IPC-ABI (`crates/common/src/drv_ipc.rs`)  
**Status Milestone M12:** **Erreicht (`v0.12.0` – Microkernel `Phase B` mit vollständigem
`0`-Symbol-Ring-0-HAL-Rückbau; `12/12`-QEMU-Smoke-Matrix inkl. `intel-iommu` & `drvkill`-Live-Recovery
bestanden; Vorabstand `v0.12.175+5deda6d` auf allen 4 realen Ziel-MacBooks `A1181`/`A1278`/`A1425`/`A1502`
inkl. `boot.log`, `bootchart`, `ipcbench` & exFAT-Write verifiziert; abschließender Hardware-Gegentest des
finalen `0`-Symbol-Rückbaus `d2c1ad6` als `[TD-36]` offen)**

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

Milestone 12 wurde in zwei aufeinander aufbauenden Wellen umgesetzt: zunächst die sechs Kernphasen von
[`docs/planning/M12.md`](../planning/M12.md) (`626c172`..`b1c085c`, auf allen vier MacBooks als
`v0.12.175+5deda6d` verifiziert) sowie anschließend der vollständige vierphasige
**`0`-Symbol-Ring-0-HAL-Rückbau**
(`55cf197`..`e7a76ec`, Merge `d2c1ad6`), der `ferrum-hal-audio`, `ferrum-hal-usb`, `ferrum-hal-storage` und
`ferrum-hal-fs` vollständig in die 4 Ring-3-Server verschiebt:

| Testprofil / Gerät | Topologie & geprüfter Stand | Ergebnis |
| --- | --- | --- |
| **QEMU / OVMF-KVM (`a1278`, `5G` High-RAM, HT `2C/4T`)** | `d2c1ad6` (`0`-Symbol-Stand): `-m 5G -smp 2`, `-smp 4,cores=2,threads=2` (`schedtest`), `-smp 2` & `-smp 1` mit **40** interaktiven Ring-3-Shell-Befehlen | **OK** – `PASS`, `NORM > 0 MiB`, `RWX = 0`, `40/40` Befehle über Ring-3-Treiber |
| **QEMU / OVMF-KVM (`a1502` NVMe `512 B`/`4Kn` & `a1502_vtd`)** | `d2c1ad6`: Apple-NVMe-Topologie Bus `04` (`512 B` & `4096 B`, `-smp 2` & `-smp 1`) + `intel-iommu` (`[VTD] active`) | **OK** – `PASS`, `storage-drv.elf` + `VT-d`-Domänen aktiv |
| **QEMU / OVMF-TCG (`a1181` `core2duo` + `OHCI`)** | `d2c1ad6`: `-cpu core2duo` ohne KVM/AVX/SSE4.1/PCID/RDTSCP, `EHCI` + `OHCI` (`-smp 2` & `-smp 1`) | **OK** – `PASS`, `0` verbotene Opcodes in `kernel.a1181`, `BOOTIA32.EFI` & allen `12` Ring-3-ELFs |
| **QEMU / OVMF-KVM (`a1278_drvkill` Self-Healing)** | `d2c1ad6`: Live-`drvkill usb`, `drvkill storage`, `drvkill vfs`, `drvkill audio` → `[SUPV-RESTART]` + anschließendes `ls /boot/efi`, `lsblk`, `usb`, `ps` | **OK** – `PASS` (`12/12` Gesamt-Matrix), kaskadierendes Recovery ohne Reboot |
| **MacBook `A1181`** (`MacBook5,2`, Core 2 Duo `P7350`, `4 GiB`) | Echte Hardware `v0.12.175+5deda6d` (`A1181-20261229-125129-boot.log`, `a1181.bootchart.txt`, `a1181.ipcbench.txt`): USB-Boot, exFAT-Write, `ClockPage 30 ns`, `Warm 17 µs` | **OK** (`5deda6d`); Nachtest `0`-Symbol-Stand `d2c1ad6` offen (`[TD-36]`) |
| **MacBook Pro `A1278`** (`MacBookPro9,2`, `i5-3210M`, `16 GiB`) | Echte Hardware `v0.12.175+5deda6d` (`A1278-20261229-124113-boot.log`, `a1278.bootchart.txt`, `a1278.ipcbench.txt`): schnellster Boot **`3.114 ms`**, `ClockPage 10 ns`, `Warm 11 µs` | **OK** (`5deda6d`); Nachtest `0`-Symbol-Stand `d2c1ad6` offen (`[TD-36]`) |
| **MacBook Pro `A1425`** (`MacBookPro10,2`, `i7-3540M`, `8 GiB`, Retina) | Echte Hardware `v0.12.175+5deda6d` (`A1425-20261229-124329-boot.log`, `a1425.bootchart.txt`, `a1425.ipcbench.txt`): Retina-Boot `5.390 ms`, schnellster `ClockPage` **`8 ns`**, `Warm 11 µs` | **OK** (`5deda6d`); Nachtest `0`-Symbol-Stand `d2c1ad6` offen (`[TD-36]`) |
| **MacBook Pro `A1502`** (`MacBookPro12,1`, `i5-5287U`, `16 GiB`, Retina) | Echte Hardware `v0.12.175+5deda6d` (`A1502-20261229-123753-boot.log`, `a1502.bootchart.txt`, `a1502.ipcbench.txt`): Retina-Boot `4.796 ms`, schnellster Spawn/IPC (**`24 µs` Cold / `8 µs` Warm / `28 µs` `mem`**) | **OK** (`5deda6d`); Nachtest `0`-Symbol-Stand `d2c1ad6` offen (`[TD-36]`) |

### 1.1 Vollständige reale MacBook-Messwerte (`v0.12.175+5deda6d`, 29.12.2026)

Alle vier MacBooks booteten `v0.12.175+5deda6d` direkt vom `FERRUMOS`-USB-Stick (Erstboot inkl.
`<MODELL>-hardware.txt: ok`) und schrieben ihre `bootchart`- und `ipcbench`-Ergebnisse aus der FerrumOS-Shell
auf die exFAT-Partition (`/mnt/data`):

#### Bootloader-, `bootchart`- & `ipcbench`-Übersicht

| Modell | `splash_init` | `FRLZ4K v1` | `kernel_ready` | `ui_settled` | `ClockPage` | `Cold Spawn` | `Warm Rebirth` (Ø 5) | Ring-3 `mem` (`RPC+Lease`) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **A1278** (`i5-3210M`, `2550 MHz`) | **`173 ms`** | `19.510 µs` | **`2.351 ms`** | **`3.114 ms`** | `10 ns` (`27 cyc`) | `32 µs` | `11 µs` | `36 µs` |
| **A1181** (`P7350`, `2220 MHz`) | `361 ms` | `25.804 µs` | `2.977 ms` | `3.891 ms` | `30 ns` (`67 cyc`) | `50 µs` | `17 µs` | `64 µs` |
| **A1502** (`i5-5287U`, `2966 MHz`, Retina) | `290 ms` | `16.941 µs` | `3.810 ms` | `4.796 ms` | `9 ns` (`27 cyc`) | **`24 µs`** | **`8 µs`** | **`28 µs`** |
| **A1425** (`i7-3540M`, `3051 MHz`, Retina) | `398 ms` | **`15.824 µs`** | `4.331 ms` | `5.390 ms` | **`8 ns`** (`27 cyc`) | `31 µs` | `11 µs` | `30 µs` |

#### `bootchart`-Stufenaufschlüsselung & identifizierte Hardware-Ausreißer

| Boot-Stufe (Delta) | **A1278** (`1280×800`) | **A1181** (`1280×800`) | **A1425** (Retina) | **A1502** (Retina) | Befund |
| :--- | ---: | ---: | ---: | ---: | :--- |
| `Kernel-Entry` | `+766 ms` | `+861 ms` | `+1.002 ms` | `+1.274 ms` | Erstboot inkl. `hw_dump` & `splash_init` |
| `GDT/IDT/TSS` | `+39 ms` | `+68 ms` | **`+124 ms`** | **`+105 ms`** | Retina-Splash-Step-Overhead (`[TD-37]`) |
| `MM/PAT-WC/SLUB` | `+40 ms` | `+70 ms` | **`+125 ms`** | **`+107 ms`** | Retina-Splash-Step-Overhead (`[TD-37]`) |
| `ACPI/APIC/IRQ` | `+13 ms` | `+14 ms` | **`+118 ms`** | **`+106 ms`** | **`~100 ms`** reine Retina-Splash-Kosten pro Step! |
| `PCIe/ECAM/DMAR` | `+53 ms` | `+82 ms` | **`+127 ms`** | **`+114 ms`** | Retina-Splash-Step-Overhead (`[TD-37]`) |
| `USB-Enum` | `+1.257 ms` | `+1.206 ms` | **`+2.085 ms`** | **`+634 ms`** | `A1502` (nur `xHCI`) 2× schneller; **`A1425` `+828 ms` Ausreißer (`[TD-37]`)** |
| `Block-Storage` | **`+47 ms`** | `+166 ms` | `+340 ms` | **`+1.097 ms`** | **`A1502` `23×` langsamer (`[PERF-08]`, [#60](https://github.com/stefc/ferrum/issues/60))!** |
| `VFS-AutoMount` | **`+88 ms`** | `+355 ms` | `+260 ms` | `+236 ms` | `A1181` USB 2.0 + Ed25519 ohne AVX |
| `Kernel-Ready` | `+48 ms` | `+155 ms` | `+150 ms` | `+137 ms` | Treiber-Preload & Discovery |
| `HUD/Atlas-Bake` | `+194 ms` | `+330 ms` | `+494 ms` | `+417 ms` | Retina `2×2`-SSAA (`1024×1024`) |
| `UI-Settled` | `+569 ms` | `+584 ms` | `+565 ms` | `+569 ms` | Einheitliche Slide-In-/Fade-Dauer |

---

## 2. Erreichte Ergebnisse in Milestone 12 (`v0.12.0`)

### 2.1 Präemptiver HT-SMP-Scheduler (`[PERF-06]`) & Phase 1 – Per-CPU-Ring-3, Stack-/SMP-Härtung & `BootInfo v8` (`626c172`)
- Pro-Kern-$O(1)$-`BSR`-Bitmap-Scheduler (`32` Prioritätsstufen, ohne `LZCNT`-Falle auf `A1181`–`A1425`),
  `CPUID.0BH`-Hyper-Threading (`2C/2T`..`2C/4T`), Core-Spreading, `ApicOps` (`xAPIC`/`x2APIC`),
  `TSC-Deadline`, `Lazy-CR3`/FPU, `ARAT`-Idle und `FXSAVE64`/`XSAVEOPT64`.
- Vollständige Per-CPU-Entkopplung aller Ring-3-Übergangspuffer (`PerCpuRing3Slot`,
  `KERNEL_FPU_SAVE[MAX_CPUS]`, `idle_kernel_rsp`, `VEC_IPI_RESCHED`; `[TD-30]` `#53`).
- `init_acpi_and_runtime` von `2.040 B` auf `< 1.400 B` entlastet, ungemappte `4-KiB`-Guard-Pages inkl.
  Rollback vor AP-Kernel- und `IST1`-Stacks sowie paralleles All-AP-`INIT`-IPI-Fenster (`[TD-33]` `#56`).
- **`BootInfo` ABI v8 (`400 B`):** `ferrum-boot` (`crates/boot/src/fs_boot.rs`) lädt alle signierten
  Treiber-ELFs (`\EFI\FERRUM\DRV\*.elf`) vor `ExitBootServices()` per `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` in
  `EfiLoaderData < 4 GiB` (`BootModuleTable`) und löst das Microkernel-Boot-Henne-Ei-Problem dauerhaft.

### 2.2 Phase 2 & 3 – Hardware-Capabilities (`DeviceMmio`, `PciDevice`, `IrqControl`, `DmaMem`) & Ring-0-Intel-`VT-d` (`55aa7b9`, `fa065e7`)
- **`DeviceMmio` (`UC`/`PAT-WC`):** BAR-grenzengeprüftes Mapping (`PTE_USER | PTE_NX`, niemals Rückgabe von
  MMIO-Adressen an den RAM-Buddy) in [`crates/kernel/src/ipc/shmem.rs`](../../crates/kernel/src/ipc/shmem.rs).
- **`PciDevice`-Gateway:** BDF-isoliert mit ECAM-Unterstützung und striktem `MSE`-Schutz aktiver
  Display-Controller (`class == 0x03`,
  [`crates/kernel/src/ipc/pci_cap.rs`](../../crates/kernel/src/ipc/pci_cap.rs)).
- **`IrqControl`-Pulses:** Zero-SIMD-ISR-Stubs (`0x40..=0x4F`) maskieren Level-`INTx` vor `LAPIC EOI`,
  senden `O(1)`-Pulses und demaskieren erst bei `OP_IRQ_ACK`
  ([`crates/kernel/src/ipc/irq_ctrl.rs`](../../crates/kernel/src/ipc/irq_ctrl.rs)).
- **`DMAR` + Ring-0-`VT-d`-Domänen (`[TD-31]` `#54`):** Vollständiger `DRHD`/`RMRR`/`DeviceScope`-Parser
  und `3-/4-Level`-Second-Level-Domänen-Engine
  ([`crates/kernel/src/mm/vtd.rs`](../../crates/kernel/src/mm/vtd.rs))
  mit `RMRR`-1:1-Mapping, `ECAP.C`-`clflush`, `GSTS.IRES`-Erhalt und `BypassDirectDma32` für `A1181` sowie
  `DmaPool`/`DmaMem` in `ZoneDma32`
  ([`crates/kernel/src/ipc/dma_mem.rs`](../../crates/kernel/src/ipc/dma_mem.rs)).

### 2.3 Phase 4–6 & vollständiger `0`-Symbol-Ring-0-HAL-Rückbau (`20a695d`..`b1c085c`, `55cf197`..`e7a76ec`)
- **`ferrum-user-rt` Ring-3-Treiber-SDK:** Deterministischer `#![no_std]`-`FreeListHeap`
  ([`crates/user-rt/src/alloc_rt.rs`](../../crates/user-rt/src/alloc_rt.rs), `#[global_allocator]` über
  `HandleEntry::HeapPool`, `0` AVX/SSE4.1/`lzcnt`), `UserHalPlatform`, `UserPciBus`, `IrqPulseHandle` und
  `64-KiB`-`SharedMem`-IPC-Bridge ([`crates/common/src/drv_ipc.rs`](../../crates/common/src/drv_ipc.rs),
  [`crates/kernel/src/ipc/driver_rpc.rs`](../../crates/kernel/src/ipc/driver_rpc.rs)).
- **Ring-0-Supervisor (`[SUPV-RESTART]`):**
  [`crates/kernel/src/proc/supervisor.rs`](../../crates/kernel/src/proc/supervisor.rs)
  pinnt alle 4 Treiber-ELFs in `VerifiedElfCache`, delegiert Hardware-Capabilities pro Domäne (`vfs-server`
  erhält strikt **`0` Hardware-Capabilities**!), isoliert Faults (`BME=0` → IRQ-Mask → `VT-d`-Flush →
  `PeerDead`) und startet abgestürzte Server samt kaskadierendem Re-Bind über
  `drvkill <usb|storage|vfs|audio>`
  ohne Disk-I/O neu.
- **Alle 4 Treiber live in Ring 3 — `0` Ring-0-HAL-Symbole (`407 → 0`):**
  - `audio-drv.elf` (`85 KiB`, `VT-d Domain 4`): `ferrum-hal-audio` (`intel-hda`, `cirrus`, `realtek`),
    One-Shot-Fortsetzung & Stage-B-Reclaim-Trigger (`panic.rs` schaltet HDA im Crash-Fall rein über direktes
    MMIO-`SD_CTL.RUN = 0` stumm).
  - `usb-drv.elf` (`113 KiB`, `VT-d Domain 2`): `ferrum-hal-usb` (`xHCI -> EHCI -> OHCI`, Multi-Tier-Hubs,
    HID-Keyboard, USB-BOT-RPCs, `[TD-01]` `#34` 100-Zyklen-Teardown).
  - `storage-drv.elf` (`129 KiB`, `VT-d Domain 3`): `ferrum-hal-storage` (`AHCI`, `NVMe` inkl. Bus `04`,
    `512 B`/`4Kn` & `[TD-07]`-`CAP.TO`/`CSTS.CFS`-Reset, `USB-BOT` via Ring-3-IPC an `usb-drv`, GPT & doppelte
    `WPROT`-Policy gegen `Apple-APFS`/`HFS+`/`CoreStorage`/`ESP`).
  - `vfs-server.elf` (`181 KiB`, **`0` Hardware-Capabilities**): `ferrum-hal-fs` (`FAT32 RO` `/boot/efi`
    inkl. `64-KiB`-Extent-Bursts, `exFAT RW` `/mnt/data` inkl. `FLUSH`-Kette).
- **Messbare Kernel-Schrumpfung (`FRLZ4K v1`):**
  - `kernel.a1181`: `830 KiB` → **`664 KiB`** (`-166 KiB` / **`-20,0 %`**)
  - `kernel.a1278`: `857 KiB` → **`683 KiB`** (`-174 KiB` / **`-20,3 %`**)
  - `kernel.a1425`: `858 KiB` → **`684 KiB`** (`-174 KiB` / **`-20,3 %`**)
  - `kernel.a1502`: `854 KiB` → **`693 KiB`** (`-161 KiB` / **`-18,9 %`**)

---

## 3. Durchgeführte Verifikationen

- **`cargo fmt --all -- --check` & `make check`:** **PASS** (inkl. aller 8 Utilities & 4 Ring-3-Treiber).
- **`make test`:** **PASS** (alle Workspace-Suites inkl. `144` Kernel-, `40` Common-,
  `user-rt --features alloc`,
  `hal-usb` `[TD-01]`, `hal-storage` `[TD-07]`, `storage-drv`, `vfs-server`, `audio-drv`).
- **`make clippy` + `cargo clippy -p ferrum-kernel --lib -- -D warnings`:** **PASS** (`0` Warnungen).
- **`make image-release`:** **PASS** inkl.:
  - **`scripts/check-stack-sizes.py`:** `kernel_main = 232–248 B <= 1.536 B`, alle Frames `<= 2.048 B`,
    schwerste Call-Chain `10,1–10,3 KiB / 16 KiB`.
  - **`scripts/check-driver-isolation.py --strict`:** **PASS (`total_ring0_hal_symbols=0`, Exit `0`)** auf
    `core2`, `ivy` und `broadwell` (fest im `Makefile` & damit in CI verankert).
- **`scripts/verify-ferrum.py --allow-unsigned-dev --pubkey target/dev-keys/user-signing.pub target/ferrumos.img`:**
  **PASS (`20/20` Artefakte)** inkl. `BOOTX64`/`BOOTIA32`/`boot.efi`, `4` Kernels, `8` Utilities und `4`
  Treiber-ELFs.
- **Core-2-Duo-/Ivy-Bridge-ISA-Audit (`llvm-objdump`):** **`0` AVX/SSE4.1/`lzcnt`/`tzcnt`/`rdtscp`** in allen
  `12` Ring-3-ELFs, `kernel.a1181` und `BOOTIA32.EFI`.
- **`scripts/smoke-test-qemu.py --image target/ferrumos.img`:** **`12/12 PASS`** (inkl. `a1278` `5G`,
  HT `2C/4T` + `schedtest`, `40` interaktive Ring-3-Befehle, `a1502` NVMe `512 B`/`4Kn`, `a1502_vtd`
  `intel-iommu`, `a1181` `core2duo` OHCI & `a1278_drvkill`).
- **Echte MacBook-Hardware:** Alle 4 Zielgeräte (`A1181`, `A1278`, `A1425`, `A1502`) am 29.12.2026 auf
  `v0.12.175+5deda6d` verifiziert (vollständige Logs in §1.1 &
  [`docs/audio-benchmarks.md` §7](../audio-benchmarks.md)).

---

## 4. Offene Punkte, Top-5-Tech-Debts & Ausblick auf M13

1. **Top-5-Tech-Debts aus dem M12-Audit (neu in [`docs/backlog-plan.md`](../backlog-plan.md) erfasst, plus
   `[PERF-08]` [#60](https://github.com/stefc/ferrum/issues/60)):**
   - **`[TD-35]`** `VT-d` Hardware-Root-Table-Commit (`RTADDR`/`GCMD_SRTP`/`GCMD_TE`) & `FSTS`/`FRCD`-Handler
     auf echter `A1278`–`A1502`-Hardware (aktuell konservativ zum Schutz von `GSTS.IRES=1` als
     Shadow-Domänen).
   - **`[TD-36]`** Echter MacBook-Hardware-Nachtest des finalen `0`-Symbol-Stands `d2c1ad6` auf
     `A1181`–`A1502`
     (inkl. Live-`drvkill`, USB/NVMe/exFAT & `bootchart`/`ipcbench`-Abgleich gegen `5deda6d`).
   - **`[TD-37]`** Retina-Splash-Step-Overhead (`~350–400 ms` auf `A1425`/`A1502`) &
     `A1425`-`USB-Enum`-Ausreißer
     (`+2.085 ms`) aus den realen M12-`bootchart`s beheben (ergänzt `[PERF-08]` `#60` für `A1502`
     `Block-Storage +1.097 ms`).
   - **`[TD-38]`** Split der gewachsenen Ring-3-Treiber-`main.rs` (`storage-drv` `1.521 LOC`, `vfs-server`
     `1.286 LOC`, `usb-drv` `1.173 LOC`) in testbare Module + Host-Unit-Tests.
   - **`[TD-39]`** Asynchrone Multi-Core-Treiber-RPC-Queues statt synchroner Single-Thread-`driver_rpc`-Brücke
     &
     Aufräumen ungenutzter `ferrum-hal`-Umbrella-Features.
2. **Nächster Meilenstein:** **Milestone M13** (*Font-Rendering mit `FGF` – `boot.fgf` & `jetbrains-mono.fgf`
   mit gestaffelten Bootloader-/Kernel-Tiers –, `FeTerm`-Zellraster-Terminal, `vte`-Escape-Sequenzen,
   Truecolor
   & Nerd-Font-Shell-Prompt*, siehe [`docs/roadmap.md`](../roadmap.md)).
