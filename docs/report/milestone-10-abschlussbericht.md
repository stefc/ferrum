# ϜerrumΩΣ – Abschlussbericht Milestone 10 (`v0.10.0`)

**Datum:** 28. Dezember 2026
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) + 4× LZ4-gepackte ELF64-Kernel `kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502` (`--release`; Dev/CI `FRLZ4K v1` unsigniert, Release `FRLZ4K v2` mit Ed25519-Signatur)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, unverändert ohne ABI-Bruch; `0 Bytes` FS-/Storage-/USB-Code im Bootloader)
**Status Milestone M10:** **Erreicht (`v0.10.0`, vollständig in QEMU/OVMF `9/9` inkl. `5G`-High-RAM-SMP verifiziert; Teil-Hardware-Tests `v0.10.116+0115136` auf allen 4 MacBooks durchgeführt, abschließender Gegentest der Post-Test-Fixes `v0.10.118+7886eaa` auf `A1181`–`A1502` offen)**

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

Milestone 10 wurde entlang aller sechs Phasen von [`docs/planning/M10.md`](../planning/M10.md) plus der anschließenden Hardware-Stabilisierung (`0115136`, `24c35f7`) und Skill-/Smoke-Test-Härtung (`7886eaa`) umgesetzt:

| Testprofil / Gerät | Topologie & Schwerpunkt | Ergebnis |
| --- | --- | --- |
| **QEMU / OVMF-KVM (`5G` High-RAM SMP)** | `q35`, `-m 5G -smp 2`, `MacBookPro9,2` (`ZoneNormal > 4 GiB` aktiv, `CR3 < 4 GiB` in `ZoneDma32`, `AP1` online, `/boot/efi`) | **OK** – `NORM > 0 MiB`, `[SMP] AP1 online`, `RWX = 0`, `/boot/efi` gemountet |
| **QEMU / OVMF-KVM (`a1278`, `a1502` `512 B`/`4Kn`)** | `smoke-test-qemu.py` (`-smp 2` & `-smp 1`): AHCI + xHCI/EHCI + FAT32/exFAT; NVMe `512 B` & `4096 B` auf Bus `04`; Audio-WAV-Handoff (`9 × 500 ms` Blöcke) | **OK** – `9/9 PASS`, Audio-WAV `block_repeats = 0`, `[FOOTER] fps=110 frame=238us` |
| **QEMU / OVMF-TCG (`a1181` `core2duo`)** | `-cpu core2duo` (ohne KVM, ohne AVX/SSE4.1), `EHCI` + `OHCI`-Bulk (`-smp 2` & `-smp 1`) | **OK** – `PASS`, `0` verbotene AVX-/SSE4.1-Instruktionen in `BOOTIA32.EFI` & `kernel.a1181` |
| **Host-Unit-Tests (`make test`)** | Alle Workspace-Crates & Feature-Kombinationen (inkl. `smoked_glass`, `AP1`-CR3-Guard, `teardown_user_address_space`, `pipe`, `vim_cmd`, `inspect_cmds`, `smc` `failed_keys_mask`/`BBIN`) | **OK** – `87/87` in `ferrum-kernel --lib` + alle HAL-/Common-Suites grün |
| **MacBook Pro `A1278`** (`MacBookPro9,2`, `16 GiB`, `i5-3210M`) | Echter USB-Test `v0.10.116+0115136` (`A1278-20261228-090145-boot.log`): `splash_init_ms = 173 ms` (`3,2×` schneller), Step-7-`CR3`-Fix bestätigt | **Teilweise OK** – Gegentest `v0.10.118+7886eaa` (`bootchart`, `battery`, `ptwalk`) **offen** (`[TD-24]`) |
| **MacBook Pro `A1425`** (`MacBookPro10,2`, `8 GiB`, `i7-3540M`, Retina `2560×1600`) | Echter USB-Test `v0.10.116+0115136` (`A1425-20261228-085958-boot.log`): `splash_init_ms = 385 ms` (`3,9×` schneller, `16.000 KiB` gespart), Step-7-`CR3`-Fix bestätigt | **Teilweise OK** – Gegentest `v0.10.118+7886eaa` **offen** (`[TD-24]`) |
| **MacBook Pro `A1502`** (`MacBookPro12,1`, `16 GiB`, `i5-5287U`, Retina `2560×1600`) | Echter USB-Test `v0.10.116+0115136` (`A1502-20261228-093804-boot.log`): `splash_init_ms = 271 ms` (`3,9×` schneller), `hw_dump: cached (skip)`, `DMAR INTR_REMAP_ACTIVE=1`; Audio-Loop, `1fps` & 4-stellige `WC`-Footer-Artefakte lokalisiert & in `24c35f7` behoben | **Fix bereit (offen)** – Hardware-Gegentest `v0.10.118+7886eaa` **offen** (`[TD-24]`) |
| **MacBook `A1181`** (`MacBook5,2`, `Core 2 Duo P7350`) | Echter USB-Test `v0.10.116+0115136` (`A1181-20261228-094646-boot.log`): `splash_init_ms = 324 ms` (`3,1×` schneller), `hw_dump: cached (skip)`; 70-s-Doppel-Flush-Stall in `write_boot_log` identifiziert & in `24c35f7` behoben | **Fix bereit (offen)** – Hardware-Gegentest `v0.10.118+7886eaa` (inkl. NVRAM-Self-Heal von `BootConfig=0x7F`) **offen** (`[TD-24]`) |

---

## 2. Erreichte Ergebnisse in Milestone 10 (`v0.10.0`)

### 2.1 Phase 1 – M11-Higher-Half-, DMA- & Ring-3-Architekturbrücke (`[TD-16]`–`[TD-19]`, `bca71d7`)
- **DMA-Adress-Entkopplung (`[TD-16]`):** `DmaAllocation` (`cpu_virt` + `dma_phys`) und zentrale `phys_to_virt`-Brücke in `ferrum-common` sowie allen USB-/Storage-/Audio-Treibern; `p_paddr`-Loader in [`crates/boot/src/elf64.rs`](../../crates/boot/src/elf64.rs) und `map_higher_half_alias_2m` in [`crates/boot/src/trampoline32.rs`](../../crates/boot/src/trampoline32.rs).
- **`KERNEL_EFI_PML4`-Guard (`[TD-17]`):** `EfiRuntimeCallGuard` in [`crates/kernel/src/mm/mod.rs`](../../crates/kernel/src/mm/mod.rs) schützt alle `GetVariable`/`SetVariable`-Aufrufe per `IrqSpinLock` und `CR3`-Sicherung ohne `SetVirtualAddressMap`.
- **Ring-3-`SWAPGS` & Teardown (`[TD-18]`, `[TD-19]`):** Bedingte `CS & 3 == 3`-`swapgs`-Weichen in [`crates/kernel/src/arch/irq.rs`](../../crates/kernel/src/arch/irq.rs) und [`crates/kernel/src/arch/exceptions.rs`](../../crates/kernel/src/arch/exceptions.rs), `teardown_user_address_space` in [`crates/kernel/src/mm/paging.rs`](../../crates/kernel/src/mm/paging.rs), `KEEP(*(.note.ferrum.*))` in [`crates/kernel/kernel.ld`](../../crates/kernel/kernel.ld) und `ed25519::verify_strict_with`.

### 2.2 Phase 2 – Kernel-Modularisierung, `hud`-Split & Stack-Sentinel (`[TD-03]`–`[TD-05]`, `[TD-11]`, `6356d85`)
- Monolithische `hud_loop.rs` (`3.592 LOC`) vollständig aufgeteilt in [`crates/kernel/src/hud/`](../../crates/kernel/src/hud) (`geometry.rs`, `glass.rs`, `transition.rs`, `cursor.rs`, `dispatch.rs`, `loop_tick.rs`, `pacing.rs`) samt zentraler `Rgb`/`Bgr`- & Color-Key-sicherer Glas-Restauration.
- `mm::stack_probe` befüllt `BSP`- und `IST1`-Stack mit `0xAA55_AA55_AA55_AA55`-Sentinels (`mem`-Telemetrie); [`scripts/check-stack-sizes.py`](../../scripts/check-stack-sizes.py) prüft neben Einzelframes (`<= 2.048 B`) auch die statische Call-Chain gegen den `16-KiB`-Stack.

### 2.3 Phase 3 – Bootzeit-Offensive & `bootchart` (`[PERF-01]`, `[PERF-02]`, `[PERF-05]`, `[UX-03]`, `94eb95a`)
- **Single-Pass-Splash im WB-RAM (`init_fast_single_pass`):** Spart `4–16 MiB` `prev_buffer` und senkt `splash_init_ms` auf realer Hardware um **`3,0–3,9×`** (`A1278`: `173 ms`, `A1425`: `385 ms`, `A1502`: `271 ms`, `A1181`: `324 ms`).
- **Hardware-Dump-Caching:** `check_existing_hw_inventory_version` überspringt identische `<MODELL>-hardware.txt`-Dumps (`hw_dump: cached (skip)`).
- **Auto-Mount-Dedup, parallele USB-Resets & `bootchart`:** Geprobte Volumes werden ohne Doppel-Mount übernommen (`12`-Sektor-`exFAT`-Batch-Read), `xHCI`-Root-Ports resetten parallel (`DefaultAddressZeroGuard` auf `EHCI`/`OHCI`, Lazy-Strings), Splash-Fade-Out überlappt mit Panel-Slide-In, und [`crates/kernel/src/shell/bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs) zeigt alle `RDTSC`-Bootstufen grafisch an.

### 2.4 Phase 4 – `AMP light` (`AP1`-Media-Core), `< 1 ms` IRQ-Wakeup & `CoopScheduler` (`[PERF-03]`, `[PERF-04]`, `28168c3`)
- [`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs) & [`crates/kernel/src/media_worker.rs`](../../crates/kernel/src/media_worker.rs): `AP1`-Bring-up per `INIT-SIPI-SIPI` (überlappt mit der `10-ms`-HPET-Kalibrierung), bevorzugter physischer Zweitkern, `16-KiB`-Stack + `4-KiB`-Guard-Page, temporäres `R+X`-Trampolin `0x8000`, reiner Integer-`ap1_asm_entry` (SSE2 + CPUID-geprüftes AVX + `IA32_PAT`-WC) und paralleles `GLYPH_ATLAS`-Prebake mit synchronem Audio-Pump-Handover und `cli; hlt`-Idle.
- Echte `CoopScheduler`-Taktung mit `RDTSC`-Messung und `< 1 ms`-Input-/PCI-IRQ-Breakout in `pace_frame`.

### 2.5 Phase 5 & 6 – Nerd-TTY-Cockpit, Bare-Metal-Inspektor, SMC/Batterie & QEMU-Smoke-Matrix (`[UX-04]`–`[UX-08]`, `[TD-10]`, `88a5773`, `7778343`)
- **Nerd-TTY-Cockpit:** Echter Vim-Normal-Mode (`j`/`k`, `gg`/`G`, `Ctrl+U`/`D`, `/pattern` mit `n`/`N`, Cross-Session-Yank `yy`/`p`), rechtsbündiger `RPROMPT` (`µs`/Zyklen), `Ctrl+R`-Reverse-I-Search, Zero-Fork-Stream-Pipes (`| grep`, `| head`, `| wc`, `| xxd`, `> file`), `watch <ms> <cmd>`, Fullscreen-`:vsplit <dir>`, Non-Retina-Fullscreen-Font ohne Bold-Impasto, `version` und Streichung von `/exit`.
- **Bare-Metal-Inspektor & SMC:** `ptwalk`, `cpuid`, whitelisted `msr`, `pci --dump`, `PTE_PRESENT`-geprüftes `xxd`, `elfinfo`, Read-Only-Apple-SMC (`smc`, `battery`, prozedurales Batterie-Symbol neben der Windrose) sowie `9/9`-QEMU-Smoke-Matrix in [`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py).

### 2.6 Hardware-Stabilisierung aus Human-in-the-Loop-Tests (`0115136`, `24c35f7`, `7886eaa`)
- **`A1278`/`A1425`/`A1502` (`> 4 GiB` RAM):** Root-`PML4` (`CR3`) strikt aus `ZonePolicy::Dma32Only` (`< 4 GiB`) alloziert (`is_trampoline_cr3_valid`), damit `mov cr3, eax` im 32-Bit-`AP1`-Trampolin auf `8/16-GiB`-MacBooks niemals abgeschnitten wird; neuer automatischer `-m 5G -smp 2`-Testfall in `smoke-test-qemu.py`.
- **`A1502` (Audio-Loop, `1fps` & Footer-Artefakte):** Volles `4 × 500 ms`-Ringpuffer-Priming *vor* `BootInfo.audio`-Snapshot ohne Post-Snapshot-Desync; synchrones `sync_footer_band_into_sprite` nach `tick_background_through_sprite`; einheitliche `RDTSC`-`monotonic_ms`-Zeitbasis + `hlt`-Oversleep-Wächter (`> 25 ms` → `120-Hz`-`RDTSC`-Pacing); SMC-Fast-Abort (`250 µs`), `failed_keys_mask` & `BBIN`-Fallback.
- **`A1181` (70-s-Stall bei Punkt 5):** `write_boot_log_opts` überspringt bei eindeutigen Zeitstempel-Logs den `Open(READ|WRITE)`-LFN-Root-Scan und entfernt das redundante `Flush()` direkt vor `Close()`; zusätzliche Bootscreen-Zwischenstufe `7b. ACPI, APIC/SMP & runtime state`.

---

## 3. Durchgeführte Verifikationen

- **`cargo fmt --all -- --check` & `make check`:** Exit-Code `0` über alle Crates und Target-Profile.
- **`make test`:** Exit-Code `0` (`87/87` in `ferrum-kernel --lib` inkl. SMC-Cache-/`BBIN`-Test, `AP1`-CR3-Guard, `teardown_user_address_space`, `pipe`, `vim_cmd`, `inspect_cmds` sowie alle `ferrum-common`- und `ferrum-hal-*`-Suites).
- **`make clippy` (`-D warnings`):** Exit-Code `0` (`0` Warnungen über alle 31 Host-, Feature-, Bare-Metal-Kernel-, Dual-EFI- und `require-signed-kernel`-Läufe).
- **`make image-release` & `make esp-release` + `scripts/check-stack-sizes.py`:** Exit-Code `0` (`kernel_main = 488 B <= 1.536 B`, Max-Frame `1.992 B <= 2.048 B`, statische Call-Chain `13.688–13.720 B < 16.384 B`, Guard-Page `4.096 B` / Stack `16.384 B`).
- **Core-2-Duo-ISA-Audit (`llvm-objdump -d`) & Feature-Isolation (`llvm-nm`):** `0` AVX/SSE4.1 in `BOOTIA32.EFI` & `kernel.a1181`; `a1181` (`ehci+ohci`, `0` `xhci`/`nvme`), `a1278`/`a1425` (`ehci+xhci+ahci`, `0` `ohci`/`nvme`), `a1502` (`xhci+nvme`, `0` `ehci`/`ohci`/`ahci`).
- **QEMU/OVMF End-to-End (`scripts/smoke-test-qemu.py` & WAV-Audit):** **`9/9 PASS`** (inkl. `a1278 High-RAM 5G ZoneNormal + AP1 -smp 2`), Audio-WAV `9 × 500 ms` nicht-stille Blöcke mit **`block_repeats = 0`**, `[FOOTER] fps=110 frame=238us`.

---

## 4. Offene Punkte, Top-5-Tech-Debts & Ausblick

- **Top-5-Tech-Debts aus M10 (`[TD-20]`–`[TD-24]`):** Vollständig priorisiert in [`docs/backlog-plan.md` §16](../backlog-plan.md#16-technische-schulden-aus-milestone-10-top-5-tickets-stand-v0100) eingetragen (`x2APIC`/Broadwell-`INTR_REMAP`, Split von `hud/dispatch.rs`/`boot/main.rs`/`uefi.rs`, dauerhaftes `AP1`-Offloading + SMP-Crash-Test, `splash.rs`-Split & Stack-Call-Chain-Headroom sowie abschließende Hardware-Regression auf `A1181`–`A1502` mit `v0.10.118+7886eaa`).
- **Ausblick auf Milestone 11 (`v0.11.0`):** Aktivierung des Higher-Half-Kernels (`0xFFFF_FFFF_8000_0000` + Direct Physical Map) auf Basis der M10-Architekturbrücke, `SYSCALL`/`SYSRET`, signiertes Ring-3-`ELF64` (`PT_NOTE`), Capability-IPC und Zero-Syscall-`ClockPage` gemäß [`docs/spec/PROCESS_IPC_SPEC.md`](../spec/PROCESS_IPC_SPEC.md).
