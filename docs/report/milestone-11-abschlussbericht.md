# ϜerrumΩΣ – Abschlussbericht Milestone 11 (`v0.11.0`)

**Datum:** 28. Dezember 2026
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) + 4× LZ4-gepackte ELF64-Kernel `kernel.a1181`,
`kernel.a1278`, `kernel.a1425`, `kernel.a1502` + 8 Ed25519-signierte Ring-3-Utilities unter
`/EFI/FERRUM/*.elf` (`coreutils`, `shellutils`, `procutils`, `fsutils`, `hwutils`, `cpuutils`, `kbdutils`,
`hudutils`; 65 Applets)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, unverändert ohne ABI-Bruch; `0 Bytes`
FS-/Storage-/USB-Code im Bootloader) + Ring-3-Syscall-/IPC-ABI v2.0
([`docs/spec/PROCESS_IPC_SPEC.md`](../spec/PROCESS_IPC_SPEC.md))
**Status Milestone M11:** **Erreicht (`v0.11.0` / Hotfix `v0.11.1`, vollständig in QEMU/OVMF `9/9` inkl.
`5G`-High-RAM-SMP & 36 interaktiven Ring-3-Shell-Befehlen sowie am 29.12.2026 auf allen 4 realen Ziel-MacBooks
`A1181`, `A1278`, `A1425` und `A1502` inkl. `ipcbench` verifiziert)**

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

Milestone 11 wurde entlang aller sechs Phasen von [`docs/planning/M11.md`](../planning/M11.md), der
anschließenden vollständigen Auslagerung von 65 Shell-Befehlen in 8 signierte Ring-3-Utilities mit
`__discover`-Protokoll, Smooth-Scrolling (`Shift+↑/↓`) sowie der Hardware-Stabilisierung auf `A1181` und
`A1278` umgesetzt:

| Testprofil / Gerät | Topologie & Schwerpunkt | Ergebnis |
| --- | --- | --- |
| **QEMU / OVMF-KVM (`5G` High-RAM SMP)** | `q35`, `-m 5G -smp 2`, `MacBookPro9,2` (Higher-Half + Physmap, `ZoneNormal > 4 GiB`, `AP1` online, Ring-3-Discovery) | **OK** – `17/17` Marker, `NORM > 0 MiB`, `[SMP] AP1 online`, `RWX = 0`, 8 Ring-3-Utilities geladen |
| **QEMU / OVMF-KVM (`a1278`, `a1502` `512 B`/`4Kn`)** | `smoke-test-qemu.py` (`-smp 2` & `-smp 1`): AHCI + xHCI/EHCI + FAT32/exFAT + 36 interaktive Ring-3-Shell-Befehle (`help`, `version`, `mem`, `ps`, `capls`, `ls`, `cd`, `pwd`, `grep`, `wc`, `xxd`, `cpuid`, `lspci`, `lsusb`, `kbd`, `hud`, …); NVMe `512 B` & `4096 B` Bus `04` | **OK** – `9/9 PASS` + **36/36 interaktive Ring-3-Befehle OK** |
| **QEMU / OVMF-TCG (`a1181` `core2duo`)** | `-cpu core2duo` (ohne KVM, ohne AVX/SSE4.1/PCID/RDTSCP), `EHCI` + `OHCI` + Ring-3 (`-smp 2` & `-smp 1`) | **OK** – `PASS`, `0` verbotene AVX-/SSE4.1-Instruktionen in `BOOTIA32.EFI` & `kernel.a1181` |
| **Host-Unit-Tests (`make test`)** | Alle Workspace-Crates & Feature-Kombinationen (inkl. `elf_verify`, `syscall`, `ipc`, `proc::table`, `registry`, `fat32` Burst-Read, `smc` Renesas-H8S-Endianness & `BRSC`, Smooth-Scroll) | **OK** – `117–122/122` in `ferrum-kernel --lib` + alle `ferrum-common`-, `ferrum-hal-*`- & `ferrum-user-rt`-Suites grün |
| **MacBook `A1181`** (`MacBook5,2`, `Core 2 Duo P7350`) | Echter USB-Test `v0.11.147+d05ae34` & Release `v0.11.1` (`0.11.155+b0f1689`): direkter Boot & `Alt`-Startup-Manager (`3,9 s` Bootzeit), Renesas-`H8S/2117`-SMC (`battery`/`smc`), alle 8 Ring-3-Utilities & `ipcbench` (`29 ns/op` / `45 µs` / `15 µs` / `61 µs`) | **OK** – vollständig auf echter `A1181`-Hardware bestätigt |
| **MacBook Pro `A1278`** (`MacBookPro9,2`, `16 GiB`, `i5-3210M`) | Release `v0.11.1` (`0.11.155+b0f1689`): `KERNEL_EFI_PML4` stabil (`3,2 s` Bootzeit), alle 8 Ring-3-Utilities & `ipcbench` (`10 ns/op` / `31 µs` / `10 µs` / `35 µs`) | **OK** – am 29.12.2026 verifiziert (`[TD-29]`, [#52](https://github.com/stefc/ferrum/issues/52)) |
| **MacBook Pro `A1425`** (`MacBookPro10,2`, `8 GiB`, `i7-3540M`, Retina) | Release `v0.11.1` (`0.11.155+b0f1689`): Retina-Boot (`5,4 s` Bootzeit), alle 8 Ring-3-Utilities & `ipcbench` fehlerfrei | **OK** – am 29.12.2026 verifiziert (`[TD-29]`, [#52](https://github.com/stefc/ferrum/issues/52)) |
| **MacBook Pro `A1502`** (`MacBookPro12,1`, `16 GiB`, `i5-5287U`, Retina) | Release `v0.11.1` (`0.11.155+b0f1689`): Retina-Boot mit aktivem `VT-d` (`4,4 s` Bootzeit), alle 8 Ring-3-Utilities & schnellste `ipcbench`-Werte (`9 ns/op` / `26 µs` / `8 µs` / `29 µs`) | **OK** – am 29.12.2026 verifiziert (`[TD-29]`, [#52](https://github.com/stefc/ferrum/issues/52)) |

---

## 2. Erreichte Ergebnisse in Milestone 11 (`v0.11.0`)

### 2.1 Phase 1 – Higher-Half-Kernel & Direct Physical Map (`d49c4aa`)
- Vollständige Aktivierung des Higher-Half-Mappings (`0xFFFF_FFFF_8000_0000`) und der Direct Physical Map
  (`0xFFFF_8000_0000_0000`) auf Basis der M10-DMA-Brücke in [`crates/kernel/src/mm/`](../../crates/kernel/src/mm)
  bei unverändert `rwx_pages == 0`.
- Saubere Trennung zwischen `KERNEL_PML4` (User-Lower-Half `PML4[0..255]` + geteilte Higher-Half
  `PML4[256..511]`) und `KERNEL_EFI_PML4` für `EfiRuntimeCallGuard` (`GetVariable`/`SetVariable` ohne
  `SetVirtualAddressMap`).

### 2.2 Phase 2 – GDT-Umbau, `SYSCALL`/`SYSRET`, `PCID`/`SMEP`/`SMAP` (`b48636b`)
- `SYSCALL`/`SYSRET`-kompatibles GDT-Layout (`User-Data 0x18`, `User-Code 0x20`, `TSS 0x28`) in
  [`crates/kernel/src/arch/gdt.rs`](../../crates/kernel/src/arch/gdt.rs).
- Vollständiger `SWAPGS`- und `SYSCALL`/`SYSRET`-Fastpath in
  [`crates/kernel/src/arch/syscall.rs`](../../crates/kernel/src/arch/syscall.rs) mit kanonischem
  `RCX`/`RSP`-Guard (`< 0x0000_8000_0000_0000`, `CVE-2012-0217`-Schutz mit `iretq`-Fallback),
  `IA32_SFMASK = IF|DF|TF|AC` sowie CPUID-geprüftem `PCID`/`INVPCID`/`SMEP`/`SMAP` (mit sauberem
  `Core 2 Duo`-Fallback auf `A1181`).

### 2.3 Phase 3 – `#![forbid(unsafe_code)]`-ELF64-Verifier & `VerifiedElf`-Cache (`0d8a93f`)
- Speichersicherer ELF64-Parser & -Verifier in
  [`crates/kernel/src/proc/elf_verify.rs`](../../crates/kernel/src/proc/elf_verify.rs): erzwingt striktes `W^X`,
  gültige User-Adressgrenzen, `PT_NOTE` `SIG1` (Ed25519 über `ferrum_common::ed25519::verify_strict_with`) und
  `APP1` (`32-B`-`AppletEntry`-Tabelle mit kryptografisch signierten `required_caps`).
- `VerifiedElf`-Cache in [`crates/kernel/src/proc/elf_cache.rs`](../../crates/kernel/src/proc/elf_cache.rs) teilt
  geprüfte `RO`/`RX`-Seiten zwischen Prozess-Instanzen.

### 2.4 Phase 4 & 5 – Prozessmodell, Capability-IPC, Leases, Pulses, `SharedMem` & `ClockPage` (`a946b94`, `b8553c5`)
- `Process`-Tabelle mit `alloc_zeroed`-In-Place-Init, `HandleTable`, `Parked`-Warm-Pool,
  `sys_spawn`/`sys_exit`, `FXSAVE`/`XSAVE`-Sicherung und Priority Inheritance in
  [`crates/kernel/src/proc/`](../../crates/kernel/src/proc).
- Dreistufiges Capability-IPC in [`crates/kernel/src/ipc/`](../../crates/kernel/src/ipc) (`CALL`/`RECV`/`REPLY`
  mit `40 B` Inline-Payload, `LeaseDesc` direkt über die Direct Physical Map, `64-Bit`-Pulses, `SharedMem`)
  sowie schreibgeschützte Zero-Syscall-`ClockPage` (`lfence; rdtsc`) und Pseudo-Inboxes für Ring-0-Dienste
  (`SYS`, `VFS`, `HW`, `CPU`, `KBD`, `HUD`).

### 2.5 Phase 6 & Ring-3-Utility-Split – 8 signierte Utilities, `__discover` & Smooth-Scrolling (`049f95b`–`3b27d47`)
- **`ferrum-user-rt`-SDK** ([`crates/user-rt/`](../../crates/user-rt)) als schlanke `#![no_std]`-Ring-3-Laufzeit
  mit Syscall-Wrappern, IPC-/Lease-Helfern, `ClockPage`-Client und `__discover`-Handshake.
- **8 Ed25519-signierte Ring-3-Utilities (65 Applets)** unter `crates/user-*/` → `/boot/efi/EFI/FERRUM/*.elf`:
  - `coreutils.elf` (`49 KiB`), `shellutils.elf` (`41 KiB`), `procutils.elf` (`19 KiB`), `fsutils.elf`
    (`55 KiB`), `hwutils.elf` (`23 KiB`), `cpuutils.elf` (`19 KiB`), `kbdutils.elf` (`23 KiB`), `hudutils.elf`
    (`28 KiB`).
- **`CommandRegistry`-Capability-Firewall**
  ([`crates/kernel/src/shell/registry.rs`](../../crates/kernel/src/shell/registry.rs)):
  `effective_caps = desc.requested_caps & applet_required_caps & CAP_BITS_ALL & !CAP_BIT_DISCOVERY` — Ring-0
  behält nur den minimalen Shell-Kern (`run`, `watch`, `trap`, `>`/`>>`, Vim `:`), was den statischen
  Stack-Call-Chain-Bedarf um `~900 B` reduzierte.
- **Smooth-Scrolling (`c1ea5de`):** Subpixel-weiches `120-Hz`-Scrollback mit `Shift+↑/↓`-Hold-Rampe (bis
  `5 Zeilen/s`) und sanftem Auslaufen (Trägheit) beim Loslassen.
- **Dokumentation (`3b27d47`):** [`docs/spec/PROCESS_IPC_SPEC.md`](../spec/PROCESS_IPC_SPEC.md) auf v2.0 (vollständiger
  Ist-Stand inkl. Pseudo-Inboxes, 8 Utilities und `__discover`) aktualisiert.

### 2.6 Hardware-Stabilisierung aus Human-in-the-Loop-Tests (`22a6d43`, `cc6b1af`, `f1adfee`, `9a8ec36`, `7ccfd66`, `d05ae34`, `14030ff`)
- **`A1278` Apple EFI 1.10 `#PF` (`22a6d43`):** 2-Pass-1:1-Mapping aller relevanten UEFI-Speichertypen in
  `KERNEL_EFI_PML4` für `GetVariable`/`SetVariable`.
- **`A1181` `13,4 s` Bootzeit-Regression (`cc6b1af`):** `64`-Sektor-Cache, zusammenhängende
  `64-KiB`-FAT32-Extent-Burst-Reads ([`crates/hal-fs/src/fat32/mod.rs`](../../crates/hal-fs/src/fat32/mod.rs)),
  Single-Call-ELF-Laden sowie EHCI `10-µs`-Fast-Poll & `STS_ASS`-geprüftes `1,5-ms`-IAA-Wait.
- **`A1181` Renesas `H8S/2117` SMC (`f1adfee`, `9a8ec36`):** `wait_smc_idle` vor/nach jedem Key,
  `16-µs`-LPC-Settle-Pacing, `16-ms`-Timeout, `succeeded_keys_mask`-Schutz, `B0*`-Auto-Endianness +
  `BRSC`-Fallback (`battery` & `smc` auf realem `A1181` bestätigt).
- **`A1181` `Alt`-Startup-Manager `#PF 0xBD575A3A Err 0x11` (`7ccfd66`):** `EfiBootServicesCode` (Typ `3`) vom
  Stufe-A-Reclaim ausgenommen und `R+X` in `KERNEL_EFI_PML4` + `R+NX` im Physmap gemappt (`rwx_pages == 0`),
  `GeoPosition`-3-Byte-Preload im 64-Bit-Bootloader und früher Schwellenwert-Check in
  `commit_boot_duration_once`.
- **Apple-EFI-Asset-Sync (`d05ae34`, `14030ff`):** `System/Library/CoreServices/boot.efi` + `.disk_label*`
  (FAT `+h`) konsistent in `make-usb-img.sh`, `update-usb-efi.sh` und `Makefile`.

---

## 3. Durchgeführte Verifikationen

- **`cargo fmt --all -- --check` & `make check`:** Exit-Code `0` über alle Crates, Dual-EFI-, Kernel- und 8
  Ring-3-Targets.
- **`make test`:** Exit-Code `0` (`117–122` bestandene Tests pro Feature-Matrix in `ferrum-kernel --lib` plus
  alle `ferrum-common`-, `ferrum-hal-*`- und `ferrum-user-rt`-Suites).
- **`make clippy` (`-D warnings`):** Exit-Code `0` (`0` Warnungen über alle Host-, Feature-, Bare-Metal-,
  Dual-EFI- und Ring-3-Läufe).
- **`make image-release` + `scripts/check-stack-sizes.py`:** Exit-Code `0`:
  - `kernel.a1181`: `1.340.416 → 806.969 B` (`60,2 %`), `kernel.a1278`: `1.374.440 → 834.372 B` (`60,7 %`),
    `kernel.a1425`: `1.374.440 → 834.608 B` (`60,7 %`), `kernel.a1502`: `1.371.560 → 830.392 B` (`60,5 %`).
  - Stack-Budget: `kernel_main = 472 B <= 1.536 B`, Max. Einzelframe `1.784 B <= 2.048 B`
    (`init_pci_and_usb`), statische Call-Chain `10.952 B` (`broadwell`), `12.760 B` (`core2`), `12.824 B`
    (`ivy`) `< 16.384 B` (`> 3,5 KiB` Reserve).
- **Core-2-Duo-ISA-Audit (`llvm-objdump -d`) & Feature-Isolation (`llvm-nm`):**
  - `BOOTIA32.EFI`: `vex=0, sse41_rdtscp=0, xgetbv_xsetbv=0`; `kernel.a1181`:
    `vex=0, sse41_rdtscp=0, xgetbv_xsetbv=4`.
  - Feature-Isolation: `core2` (`nvme=0, cirrus=0`), `ivy` (`nvme=0, realtek=0`), `broadwell`
    (`ahci=0, realtek=0`), `BOOTX64.EFI`/`BOOTIA32.EFI` (`ferrum_hal_(storage|usb|fs)=0`).
- **QEMU/OVMF End-to-End (`scripts/smoke-test-qemu.py`):** **`9/9 PASS`** inkl. `5G`-High-RAM-SMP und **36/36
  interaktiver Ring-3-Shell-Befehle**.
- **Echte Hardware (`v0.11.1` / `0.11.155+b0f1689` am 29.12.2026, `[TD-29]` /
  [#52](https://github.com/stefc/ferrum/issues/52)):** Alle 4 Ziel-MacBooks inkl. `ipcbench` bestätigt
  (`A1278`: `3,2 s`, `10 ns`/`31 µs`/`10 µs`/`35 µs`; `A1181`: `3,9 s`, `29 ns`/`45 µs`/`15 µs`/`61 µs`;
  `A1502`: `4,4 s`, `9 ns`/`26 µs`/`8 µs`/`29 µs`; `A1425`: `5,4 s`, `ipcbench` OK; Details in
  [`docs/audio-benchmarks.md` §6](../audio-benchmarks.md)).

---

## 4. Offene Punkte, Top-5-Tech-Debts & Ausblick

- **Top-5-Tech-Debts aus M11 (`[TD-25]`–`[TD-29]`):** Priorisiert in
  [`docs/backlog-plan.md` §17](../backlog-plan.md#17-technische-schulden-aus-milestone-11-top-5-tickets-stand-v0110)
  eingetragen (`proc/table.rs`-Split & präemptives Timer-Scheduling, `EfiBootServicesCode`-Reclaim &
  `KERNEL_EFI_PML4`-Härte, automatisierter QEMU-Tamper-Negativtest für `EFI/FERRUM/*.elf`,
  `SharedMem`-Streaming-Pipes ohne `64-KiB`-Cap sowie abschließende M11-Hardware-Verifikation auf
  `A1278`/`A1425`/`A1502`).
- **Ausblick auf Milestone 12 (`v0.12.0`):** Terminalemulator mit erweitertem Font-Rendering,
  Monospace-Zellraster, `vte`-Escape-Sequenzen und Dirty-Cell-Rendering auf Basis der nun isolierten
  Ring-3-Prozess- und IPC-Schicht.
