# ϜerrumΩΣ – Abschlussbericht Milestone 6 (`v0.6.0`)

**Datum:** 26. Dezember 2026
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) + 4× LZ4-gepackte ELF64-Kernel `kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502` (`--release`; Dev/CI `FRLZ4K v1` unsigniert, Release `FRLZ4K v2` mit Ed25519-Signatur)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, unverändert ohne ABI-Bruch)
**Status Milestone M6:** **Erreicht (`v0.6.0`, in QEMU/OVMF sowie auf allen 4 echten MacBooks `A1181`, `A1278`, `A1425` und `A1502` verifiziert)** (hybride `MCFG`-ECAM-/`0xCF8`-PCI-Enumeration, Single-Vector-`MSI-X`/`MSI`/I/O-APIC-`INTx` auf Zero-SIMD-IRQs `0x40..=0x4F` mit `IOAPIC_LOCK`, zyklusfreies `ferrum-hal-usb` mit `xHCI`/`EHCI`/`OHCI` + `EP0`-Enumeration, „Forge Glass“-PCI/USB-HUD & `lspci`/`lsusb`-Shell, `16-KiB`-Kernel-Stack mit grünem Stack-Gate, `EfiRuntimeServicesCode` = `R+X` (`RWX = 0`), Release-`overflow-checks`, SLUB-/Buddy-Hardening sowie Release-only Ed25519-Kernel-Signierung `FRLZ4K v2`)

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

Milestone 6 wurde in sechs regulären Entwicklungsphasen (vgl. [`docs/planning/M6.md`](planning/M6.md)) sowie einer anschließenden 5-Phasen-Tech-Debt-Runde (vgl. [`docs/planning/tech-debt-v0.6.md`](planning/tech-debt-v0.6.md)) umgesetzt und sowohl in QEMU/OVMF als auch auf allen vier Ziel-MacBooks end-to-end verifiziert:

| Testprofil / Gerät | Konfiguration / Log-Datei | Geprüfte Schwerpunkte | Ergebnis |
| --- | --- | --- | --- |
| **QEMU / OVMF-KVM (Dual-USB)** | `q35`, `-cpu host`, `-m 512M`, `ich9-usb-ehci1` + `qemu-xhci` + `usb-kbd` + `usb-tablet` | `MCFG`-ECAM-Scan, `HC0 xHCI` auf exklusivem `MSIX 0x40`, `QEMU USB Keyboard` & `Tablet` via `EP0` enumeriert, `RWX = 0`, `lspci`/`lsusb`/`usb --ports`/`usb --rescan`, `FRLZ4K v1` & `v2` inkl. 1-Bit-Tamper-Abbruch | **OK** – `PCIe / PCI FABRIC` & `USB CONTROLLERS & DEVICES` live im HUD, `RWX=0`, Tamper-Negativtest blockt vor LZ4-Entpacken |
| **MacBook `A1181`** (`MacBook5,2`) | `Core2 Duo P7350`, `1280×800`, `MCP79`/`ALC885`, `A1181-20261226-135631-boot.log` | Dual-EFI/SSE2-only (`kernel.a1181`), `ehci+ohci`-Feature-Set, `RWX = 0` (`EfiRuntimeServicesCode` = `R+X`), `IOAPIC_LOCK`, `16-KiB`-Stack, `BootConfig=0x61` (`2716 ms`), `lz4=11.365 µs`, `Block0=7.184 µs` | **OK** – stabiler Boot inkl. Audio & NVRAM ohne AVX/SSE4.1 |
| **MacBook Pro `A1278`** (`MacBookPro9,2`) | `i5-3210M`, `1280×800`, `CS4206`, `A1278-20261226-135615-boot.log` | `kernel.a1278` (`ehci+xhci`), `RWX = 0`, `MSI-X`/`IOAPIC_LOCK`, Read-Only-BAR-Schutz für GOP & HDA, `16-KiB`-Stack, `splash_init_ms=558 ms`, `lz4=8.711 µs`, `Block0=4.103 µs` | **OK** – stabiler Boot inkl. Audio, HUD & PCI/USB-Scan |
| **MacBook Pro `A1425`** (`MacBookPro10,2`) | `i7-3540M`, `2560×1600`, `CS4206`, `A1425-20261226-135514-boot.log` | `kernel.a1425` (`ehci+xhci`), Retina-HUD, `RWX = 0`, `MSI-X`/`IOAPIC_LOCK`, `16-KiB`-Stack, `BootConfig=0x40`, `splash_init_ms=1.523 ms`, `lz4=7.027 µs`, `Block0=3.271 µs` | **OK** – stabiler Boot inkl. Retina-HUD, Audio & NVRAM |
| **MacBook Pro `A1502`** (`MacBookPro12,1`) | `i5-5287U`, `2560×1600`, `CS4208`, `A1502-20261226-135701-boot.log` | `kernel.a1502` (`xhci` + Broadwell `AVX2`), `RWX = 0`, `MSI-X`/`IOAPIC_LOCK`, `16-KiB`-Stack (`tick_fade_out`/`tick` unter Budget), `BootConfig=0x65` (`4103 ms`), `lz4=7.762 µs`, `Block0=3.032 µs` | **OK** – stabiler Boot ohne `#DF`, Audio via `EFI_PCI_IO_PROTOCOL` & NVRAM intakt |

---

## 2. Erreichte Ergebnisse in Milestone 6 & Tech-Debt-Runde

### 2.1 Phase 1 & Tech-Debt #3/#5 – `16-KiB`-Kernel-Stack, Stack-Gate & Kernel-Modularisierung
- **Kernel-Stack von `64 KiB` auf `16 KiB` geschrumpft (`crates/kernel/kernel.ld`):**
  - Hinter der ungemappten `4-KiB`-`__stack_guard_page` liegen nun exakt `16.384 Bytes` Kernel-Stack.
  - Der langlebige Phase-C-Laufzeitzustand (`KernelRuntimeState` inkl. Animations-, HUD- und USB-Inventar) wird per `alloc_zeroed` + In-Place-`reset()` auf den Heap ausgelagert (vermeidet große RValue-Stack-Temporaries und `#DF`).
- **Automatisierter Stack-Budget-Check (`scripts/check-stack-sizes.py`) grün auf allen Targets:**
  - Pflicht-Gate in `make kernels-release`, `make esp-release` und `.github/workflows/ci.yml`: prüft `__stack_top - __stack_bottom == 16384` sowie alle Funktionen `<= 2.048 B` und `kernel_main <= 1.536 B` über `core2`, `ivy` und `broadwell`.
  - Durch Auslagerung von Sub-Routinen (`#[inline(never)]` in `splash.rs`, kleiner Zeilen-Chunk in `restore_rect`, `sort_unstable_by_key` statt `driftsort_main`) liegt `kernel_main` bei `~312 B` und jede Funktion auf allen vier Ziel-Kernels unter dem Limit.
- **Modularisierung des Kernel-Monolithen:**
  - Aufspaltung von `crates/kernel/src/main.rs` in `runtime.rs` (State-Setup, Boot-Logger, PCI/USB-Init), `hud_loop.rs` (Panel-Rendering, Slide-/NVRAM-Commit, `10-Hz`-Footer & `PCI_IRQ_PENDING`-Drain) und ein schlankes `main.rs`.
  - Einführung von `HudCanvas<'a>` (`graphics/mod.rs`) und `ShellContext<'a>` (`graphics/shell_cmd.rs`) zum Abbau von `too_many_arguments` und überflüssigen `#[allow(dead_code)]`-Attributen.

### 2.2 Phase 2 & Tech-Debt #4 – Release-`overflow-checks`, SLUB-/Buddy-Hardening & `RWX = 0`
- **Arithmetik- & Allocator-Härtung:**
  - `overflow-checks = true` im `[profile.release]` aktiviert (inkl. Wrapping-Audit in Audio-/Grafik-Hot-Loops).
  - Boot-Entropie via `RDRAND` (CPUID-geprüft) / `RDTSC` / RTC für SLUB-Freelist-Pointer-Obfuskierung (`ptr ^ secret ^ addr.swap_bytes()`), `128-B`-`SlabPageHeader` mit $O(1)$-Double-Free-Bitmap (`512 Bit`), Release-Checks im `BuddyAllocator` sowie `--features heap-zero-on-free` in `make test` und `make clippy`.
- **Null `RWX`-Seiten im gesamten Kernel-Adressraum (`PagingStats::rwx_pages == 0`):**
  - `EfiRuntimeServicesCode` (UEFI-Typ `5`) wird in `mm/mod.rs` direkt strikt als `R+X` (`PTE_PRESENT` ohne `PTE_WRITABLE`/`PTE_NX`) gemappt; `PageTableBuilder::count_rwx_leaf_pages()` verifiziert `4-KiB`- und `2-MiB`-Leaf-Pages, `mem` und Boot-Log weisen `RWX=0` aus.
  - Auf allen vier echten MacBooks (`A1181`–`A1502`) ohne `#PF` bei `SetVariable` bestätigt.

### 2.3 Phase 3 & Tech-Debt #2 – Ed25519-Kernel-Signatur (`FRLZ4K v2`) & Dual-EFI-Release-Pipeline
- **Eigenes `#![no_std]`- & `#![forbid(unsafe_code)]`-Ed25519-Modul (`crates/common/src/ed25519.rs`):**
  - RFC-8032-`verify_strict` + SHA-512 ohne externe Crates, ohne `alloc` und ohne AVX/SSE4.1 (läuft identisch in `BOOTX64.EFI` und `BOOTIA32.EFI`).
  - Container-Format `FRLZ4K\0\x02` (`88-B`-Header mit `KernelTargetId`-Modellbindung und 64-Byte-Signatur + Raw-LZ4 + IEEE-CRC-32) mit Verify-before-Decompress.
- **Saubere Trennung Dev/CI vs. Release (`require-signed-kernel`):**
  - Dev & CI (`make esp-release` / `ci.yml`) packen deterministisch unsigniertes `FRLZ4K v1` ohne Secret-Abhängigkeit.
  - Release-Builds (`REQUIRE_SIGNED=1` in `.github/workflows/release.yml`) aktivieren `ferrum-boot --features require-signed-kernel`, signieren alle vier Kernels gegen `secrets.FERRUM_SIGNING_KEY` (validiert gegen `config/kernel-signing.pub`), bündeln **beide** EFI-Binaries (`BOOTX64.EFI` + `BOOTIA32.EFI`) im USB-Image und prüfen jede `FRLZ4K v2`-Signatur kryptografisch im Workflow.

### 2.4 Phase 4 & Tech-Debt #1 – Hybride PCI-/PCIe-Enumeration, `IOAPIC_LOCK` & Single-Vector-`MSI-X`
- **PCI-/PCIe-Bus-Scanner (`ferrum-hal::bus::pci`):**
  - Hybrider `HybridPciBus` aus `MCFG`-ECAM (`4-KiB`-Config-Space) und Port-`0xCF8`/`0xCFC`-Fallback, Bridge-Rekursion, Capability-Walker (`PM`, `MSI`, `MSI-X`, `PCIe`) und Vendor-/Device-/Class-Datenbank.
  - Read-Only-BAR-Schutz verhindert destruktives `0xFFFF_FFFF`-Sizing (kein `COMMAND.MSE`-Abschalten) auf aktiven Display-Controllern (`class == 0x03`) und dem laufenden HDA-Audio-Controller.
- **Interrupt-Routing & Zero-SIMD-PCI-IRQs (`0x40..=0x4F`):**
  - `IOAPIC_LOCK` (`IrqSpinLock`) serialisiert alle indirekten `IOREGSEL`/`IOWIN`-Zugriffe.
  - Vollwertiges Single-Vector-`MSI-X` (`Cap 0x11`, Tabellen-Eintrag `0` via `UC`-MMIO) mit Routing-Priorität **`1. MSI-X → 2. MSI → 3. Legacy INTx (I/O-APIC GSI) → 4. PolledFallback`**.
  - Reine Integer-`global_asm!`-Stubs (`0x40..=0x4F`) maskieren Level-`INTx` vor `LAPIC EOI`; `drivers::usb::poll_pending_irqs()` draint `PCI_IRQ_PENDING` aktiv im Hauptloop, ruft `ack_interrupts()` auf und demaskiert anschließend sauber.

### 2.5 Phase 5 – Zyklusfreies `ferrum-hal-usb` (`xHCI`, `EHCI`, `OHCI`) & `EP0`-Enumeration
- **Neues Crate `crates/hal-usb` (`#![no_std]`, nicht im Bootloader eingebunden):**
  - Einheitliches `UsbHostController`-Trait, USB-Chapter-9-Deskriptoren und `EP0`-Enumerator (`GET_DESCRIPTOR` + `SET_ADDRESS`).
  - Modellspezifisches Feature-Gating (`target-a1181` → `ehci+ohci`, `target-a1278`/`a1425` → `ehci+xhci`, `target-a1502` → `xhci`) und strikte Initialisierungsreihenfolge **`xHCI → EHCI → OHCI`** (EHCI übergibt Full-/Low-Speed-Ports auf `A1181` per `PORTSC.PortOwner = 1` an OHCI).
  - `xHCI` mit dynamischem `BAR0`-Bounds-Check (`16 KiB..1 MiB`), DMA-Seiten-Cleanup im Fehlerpfad, `CMD_INTE` und Event-Ring-Drain (`IR_ERDP` + `EHB`).

### 2.6 Phase 6 – „Forge Glass“-PCI/USB-HUD, `lspci`/`lsusb`-Shell & QEMU-Dual-USB-Rig
- **Sichtbare Hardware-Topologie auf dem Bildschirm:** Neue Split-/Full-Width-Darstellung `PCIe / PCI FABRIC` & `USB CONTROLLERS & DEVICES` direkt im „Forge Glass“-Panel.
- **Interaktive `COM1`-Shell:** Neue Diagnose- und Live-Hotplug-Befehle `lspci`, `lspci -v`, `lsusb`, `usb --ports` und `usb --rescan`.
- **QEMU-Q35-Standard-Rig (`scripts/run-qemu.sh`):** Bewährte Dual-Controller-Topologie (`ich9-usb-ehci1` + `qemu-xhci` + `usb-kbd` + `usb-tablet`) ohne Speed-Mismatch-Warnung.

---

## 3. Durchgeführte Verifikationen

- **CI & Formatierung / Linting:** `cargo fmt --all -- --check`, `make test` (inkl. `--features heap-zero-on-free` und `ferrum-hal-usb`-Feature-Kombinationen), `make clippy` (`-D warnings` inkl. `ferrum-boot --features require-signed-kernel`, Dual-EFI, alle 4 Bare-Metal-Kernels sowie featureloser Host-Clippy) — **grün** (0 Warnungen).
- **Release-Build & Stack-Budget:** `make esp-release` und `python3 scripts/check-stack-sizes.py` — **Exit-Code `0`** auf `core2`, `ivy` und `broadwell`.
- **QEMU/OVMF End-to-End:** Dual-USB-Boot (`ich9-usb-ehci1` + `qemu-xhci`), `MSIX 0x40`, `RWX=0`, `lspci`/`lsusb`/`usb --rescan`/`mem`, visueller `screendump`-Check sowie Ed25519-`FRLZ4K v2` Positiv- und 1-Bit-Tamper-Negativtest.
- **Echte MacBook-Hardware:** Physischer USB-Bootlauf auf **`A1181` (`MacBook5,2`)**, **`A1278` (`MacBookPro9,2`)**, **`A1425` (`MacBookPro10,2`)** und **`A1502` (`MacBookPro12,1`)** (Messwerte in [`docs/audio-benchmarks.md`](audio-benchmarks.md) fortgeschrieben).

---

## 4. Offene Punkte (Follow-ups nach M6)

1. **Verifikation der signierten Release-Images (`FRLZ4K v2`, `REQUIRE_SIGNED=1`) auf echter MacBook-Hardware:** Nach Veröffentlichung von `v0.6.0` das von GitHub Actions signierte `ferrumos-a1278.img` einmalig auf den physischen `FERRUMOS`-Stick schreiben und den `FRLZ4K v2 (Ed25519 OK)`-Boot auf echten Geräten gegenprüfen.
2. **Nächster Meilenstein – Milestone M7 (`v0.7.0`, USB-Tastatur & HID-Eingabe):** USB-Hub-Unterstützung (für interne Apple-Tastaturen hinter dem Intel Rate-Matching-Hub auf `A1278`/`A1425`), HID-Boot-Protokoll (`Interrupt IN`-Transfers auf `xHCI`/`EHCI`/`OHCI`), deutsches Tastaturlayout (`Shift`/`AltGr`/Key-Repeat) und Event-Queue zur Live-Eingabe direkt in der „Forge Glass“-Konsole (vgl. [`docs/roadmap.md`](roadmap.md)).
