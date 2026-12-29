# Implementierungsplan: Abbau der Top 5 Technischen Schulden (`v0.6.x`)

**Bezug:** Nach Abschluss von Milestone M6 ([`M6.md`](M6.md)) · **Ziel-Branch:** `dev` (`v0.6.x` vor Milestone
M7)

---

## Zielsetzung & getroffene Design-Entscheidungen

Auf Basis einer vollständigen Ist-Analyse von `46.928` LOC Rust (`crates/`), `Makefile`, `scripts/` und
`.github/workflows/` sowie einem Lauf von [`scripts/check-stack-sizes.py`](../../scripts/check-stack-sizes.py)
auf den aktuellen Release-ELFs bündelt dieser Plan die **Top 5 Technischen Schulden** (sortiert nach Risiko
und Auswirkung auf kommende Milestones M7/M8+) in fünf einzeln verifizierbaren Phasen:

| Rang | Schweregrad | Technische Schuld | Zielzustand |
|---:|---|---|---|
| **#1** | **Kritisch (Bug / M7-Blocker)** | Unvollständiger PCI-/USB-IRQ-Pfad (`IOREGSEL`/`IOWIN`-Race, toter `take_pci_irq_pending()`, fehlendes `MSI-X`, `64-KiB`-`BAR0`-Deckel) | `IOAPIC_LOCK`, vollwertiges Single-Vector-`MSI-X` (`Cap 0x11`), aktiver `PCI_IRQ_PENDING`-Drain im Hauptloop, `xHCI`-`BAR0`-Bounds & DMA-Cleanup |
| **#2** | **Kritisch (Build-Bug / Release)** | Defekte CI-/Release-Signatur- & Dual-EFI-Pipeline (Key-Mismatch nach frischem Clone, fehlendes `BOOTIA32.EFI` in `release.yml`, fehlendes `stack-check` in `esp-release`/CI) | Ed25519-Signierung **strikt nur im Release** (`require-signed-kernel`, `FRLZ4K v1` in Dev/CI vs. `v2` im Release), Dual-EFI (`BOOTIA32.EFI`) in `release.yml`, erzwungenes `stack-check`-Gate |
| **#3** | **Hoch (Stabilität / `#DF`)** | Verletztes `16-KiB`-Stack-Budget (`kernel_main` `5,1–6,3 KiB`, `broadwell` `tick_fade_out` `3,8 KiB`, `tick` `3,3 KiB`, `render_panel_once` `2,1 KiB`) | `scripts/check-stack-sizes.py` liefert Exit-Code `0` auf allen 3 Kernel-Targets (`alle Funktionen <= 2.048 B`, `kernel_main <= 1.536 B`) |
| **#4** | **Hoch (Security / Ring 0)** | Letzte `RWX`-Lücke im Kernel-Adressraum (`EfiRuntimeServicesCode` Typ `5` als `PTE_PRESENT | PTE_WRITABLE` ohne `PTE_NX`, kein `rwx_pages`-Audit) | `EfiRuntimeServicesCode` **sofort `R+X`**, `PagingStats::rwx_pages == 0` in Boot-Log/HUD/`mem`, `heap-zero-on-free` in `make test`/`clippy` |
| **#5** | **Mittel-Hoch (Wartbarkeit)** | Monolithische Dateien (`splash.rs` `4.875 Z.`, `kernel_main` `1.167 Z.`, `boot/main.rs` `1.953 Z.`) & `48× too_many_arguments` / `112× allow(...)` | `main.rs` aufgeteilt in `runtime.rs` + `hud_loop.rs` + schlankes `main.rs`, `ShellContext` & `HudCanvas`, Abbau überflüssiger `#[allow(dead_code)]`, USB-Sort-Unit-Tests |

---

## Wichtige Leitplanken & Risiken

> [!IMPORTANT]
> **Geändertes Cargo-Feature in `crates/boot` (`require-signed-kernel` statt `allow-unsigned-kernel`):**
> - **Default (`cargo build -p ferrum-boot` / `make esp-release` / `ci.yml`):** Akzeptiert unsignierte
>   `FRLZ4K\0\x01`-Container (und optional signierte `v2`, falls vorhanden); `pack-kernel.py` schreibt ohne
>   `FERRUM_SIGNING_KEY` deterministisch `FRLZ4K\0\x01`.
> - **Release (`release.yml` / `make esp-release REQUIRE_SIGNED=1`):** Aktiviert
>   `--features require-signed-kernel` in `ferrum-boot` (`allow_unsigned = false`) und verlangt zwingend
>   `FERRUM_SIGNING_KEY` passend zu [`config/kernel-signing.pub`](../../config/kernel-signing.pub)
>   (`FRLZ4K\0\x02`).

### Pflicht-Gegentest auf echter MacBook-Hardware (`EfiRuntimeServicesCode` `R+X`)

> [!WARNING]
> In QEMU/OVMF (`UEFI 2.70`) sind `EfiRuntimeServicesCode` (Typ `5`) und `EfiRuntimeServicesData` (Typ `6`)
> sauber getrennt (`rwx_pages == 0` + `SetVariable` fehlerfrei). Auf älteren Apple-EFIs
> (`EFI 1.10 / 0x0001000A` auf `A1181`–`A1502`) muss nach dem Umbau zwingend ein echter USB-Stick-Boot
> inklusive `SetVariable`-Commit (`BootConfig`) verifiziert werden.

---

## Phasen-Ablauf & Abhängigkeiten

```mermaid
flowchart TD
    P1["Phase 1 (TechDebt #1): PCI/USB-IRQ & MSI-X\nIOAPIC_LOCK + MSI-X Table Mapping (Entry 0)\nPCI_IRQ_PENDING Drain + xHCI BAR0 Bounds/Cleanup"]
    P2["Phase 2 (TechDebt #4): 0 RWX & Heap-Zero-Tests\nEfiRuntimeServicesCode -> R+X (PTE_PRESENT)\nPagingStats::rwx_pages == 0 + heap-zero-on-free CI"]
    P3["Phase 3 (TechDebt #3 + #5): Stack-Budget & Modularisierung\nsplash.rs AVX2-Subframes #[inline(never)]\nmain.rs -> runtime.rs + hud_loop.rs + ShellContext/HudCanvas\ncheck-stack-sizes.py == 0 auf allen 4 Targets"]
    P4["Phase 4 (TechDebt #2): Release-only Signing & CI/Release\nrequire-signed-kernel Feature + v1 Default / v2 Release\nrelease.yml mit BOOTIA32.EFI + esp-release stack-check"]
    P5["Phase 5: Gesamt-Verifikation & Doku-Sync\nmake check/test/clippy/esp-release/image-release\nQEMU MSI-X + RWX=0 + Signed/Unsigned BootTests + Doku"]

    P1 --> P3
    P2 --> P3
    P3 --> P4 --> P5
```

*(Hinweis: **Phase 1** und **Phase 2** berühren vollständig disjunkte Dateien und können parallel in
isolierten Worktrees umgesetzt werden.)*

---

## Detaillierte Änderungen nach Phasen

### Phase 1 (TechDebt #1): Vollwertiges `MSI-X`, I/O-APIC-Lock, `PCI_IRQ_PENDING`-Drain & `xHCI`-BAR0-Schutz

#### [MODIFY] [`crates/kernel/src/arch/apic.rs`](../../crates/kernel/src/arch/apic.rs)
- Führt `static IOAPIC_LOCK: IrqSpinLock<()> = IrqSpinLock::new(());` ein (`IrqSpinLock` sichert `RFLAGS`,
  führt `cli` aus und restauriert `IF` beim Drop – verhindert auf dem BSP jede Unterbrechung durch
  `irq_stub_pci_0..15` zwischen `IOREGSEL`-Write und `IOWIN`-Read/Write).
- Schützt `init_lapic_and_ioapic` (I/O-APIC-Teil), `route_isa_irq`, `route_gsi_explicit` und
  `set_ioapic_entry_masked` mit `let _guard = IOAPIC_LOCK.lock();`.

#### [MODIFY] [`crates/kernel/src/arch/pci_irq.rs`](../../crates/kernel/src/arch/pci_irq.rs)
- Implementiert **PCI 3.0 §6.8.2 Single-Vector `MSI-X`**:
  ```rust
  const MSIX_CTRL_ENABLE: u16 = 1 << 15;
  const MSIX_CTRL_FN_MASK: u16 = 1 << 14;
  const MSIX_ENTRY_SIZE: u64 = 16;
  const MSIX_VEC_CTRL_MASK: u32 = 1 << 0;

  /// Programmiert MSI-X Tabellen-Eintrag 0 im zugehörigen Memory-BAR auf `vector`.
  /// `map_mmio` ist als Callback abstrahiert (`mm::map_mmio_uc` auf Bare-Metal,
  /// lokaler Pufferspeicher in Host-Unit-Tests!).
  pub fn enable_msix_with_mapper<F: FnMut(u64, u64) -> Option<usize>>(
      pci: &mut impl PciConfigBus,
      dev: &PciDeviceInfo,
      vector: u8,
      dest_apic_id: u8,
      mut map_mmio: F,
  ) -> bool
  ```
  - Ablauf:
    1. Prüft `msix = dev.caps.msix?`, `table_bir < 6` und Memory-BAR (`Mem32`/`Mem64`) mit `bar_base != 0`.
    2. Deaktiviert ggf. klassisches `MSI` (`MSI_CTRL_ENABLE = 0`), da MSI und MSI-X nicht gleichzeitig aktiv
       sein dürfen.
    3. Stellt `PCI_COMMAND.MSE` (`Bit 1`) sicher und setzt `MSIX_CTRL_ENABLE | MSIX_CTRL_FN_MASK` an
       `msix.offset + 2`.
    4. Berechnet `table_phys = bar_base.checked_add(msix.table_offset as u64)?` und
       `map_bytes = ((msix.table_size.min(64) as u64) * MSIX_ENTRY_SIZE).max(16)`, mappt über
       `map_mmio(table_phys, map_bytes)`.
    5. Maskiert vorsorglich Einträge `1..msix.table_size.min(64)` (`VectorControl |= 1`) und beschreibt
       **Eintrag `0`**:
       - `[entry0 + 0x00] = 0xFEE0_0000 | ((dest_apic_id as u32) << 12)`
       - `[entry0 + 0x04] = 0`
       - `[entry0 + 0x08] = vector as u32`
       - `[entry0 + 0x0C] = 0` (Unmasked)
    6. Setzt `PCI_COMMAND.INTX_DISABLE` (`Bit 10`) und löscht `MSIX_CTRL_FN_MASK`
       (`(ctrl & !MSIX_CTRL_FN_MASK) | MSIX_CTRL_ENABLE`).
- **Neue Priorität in `route_device_irq`:** **`1. MSI-X` → `2. MSI` → `3. Legacy INTx (I/O-APIC GSI)` →
  `4. PolledFallback`** (`QEMU xHCI 1B36:000D` wechselt damit von geteiltem `GSI 10` auf exklusives
  `MSIX 0x40`).

#### [MODIFY] [`crates/hal-usb/src/xhci.rs`](../../crates/hal-usb/src/xhci.rs)
- Erweitert
  `XhciController::init(mmio_base: u64, mmio_len: u64, plat: &mut dyn HalPlatform) -> Result<Self, UsbError>`:
  - Prüft vor jedem Zugriff `cap_len + 0x40 + (port_count as u64) * 0x10 <= mmio_len`,
    `db_off + 256 * 4 <= mmio_len`, `rts_off + 0x40 <= mmio_len` und in der `xECP`-Schleife
    `xecp_off + 16 <= mmio_len` (`Err(UsbError::ProtocolError)` statt `#PF`).
  - Gibt bereits allozierte DMA-Seiten (`core_cpu`, `sp_array_cpu`, Scratchpad-Pages) im Fehlerpfad sauber
    über `plat.free_pages(addr, 1)` frei.
  - Aktiviert `CMD_INTE` (`1 << 2`) in `OP_USBCMD` und erweitert `ack_interrupts()` um Event-Ring-Drain +
    Fortschreibung von `IR_ERDP` inklusive `EHB` (`1 << 3`, W1C).

#### [MODIFY] [`crates/kernel/src/drivers/usb.rs`](../../crates/kernel/src/drivers/usb.rs)
- Erweitert das `BAR0`-Mapping-Fenster auf `dev.bars[0].size_u64().clamp(0x4000, 0x10_0000)`
  (`16 KiB .. 1 MiB`) und übergibt `bar0_len` an `XhciController::init`.
- Ergänzt `pub fn poll_pending_irqs(sub: &mut UsbSubsystem) -> u32`: liest
  `arch::irq::take_pci_irq_pending()`, quittiert alle betroffenen Controller per `ack_interrupts()` und
  demaskiert Level-getriggerte I/O-APIC-GSIs erst anschließend per `pci_irq::unmask_after_ack(vector)`.

---

### Phase 2 (TechDebt #4): `EfiRuntimeServicesCode` sofort `R+X` (`RWX = 0`) & `heap-zero-on-free`-Absicherung

#### [MODIFY] [`crates/kernel/src/mm/paging.rs`](../../crates/kernel/src/mm/paging.rs) & [`crates/kernel/src/mm/mod.rs`](../../crates/kernel/src/mm/mod.rs)
- Mappt UEFI-Speichertyp `5` (`EfiRuntimeServicesCode`) in `mm/mod.rs` direkt mit **`PTE_PRESENT`** (`R+X`,
  ohne `PTE_WRITABLE` und ohne `PTE_NX`).
- Erweitert `PagingStats` um `pub rwx_pages: u64`, ergänzt
  `PageTableBuilder::count_rwx_leaf_pages(&self) -> u64` (prüft effektive hierarchische `WRITABLE`- und
  `NX`-Bits für `4-KiB`- und `2-MiB`-Leaf-Pages) und leitet `wx_active = stats.rwx_pages == 0` echt ab.

#### [MODIFY] [`crates/kernel/src/mm/slub.rs`](../../crates/kernel/src/mm/slub.rs), [`crates/kernel/src/graphics/shell_cmd.rs`](../../crates/kernel/src/graphics/shell_cmd.rs) & [`Makefile`](../../Makefile)
- Zeigt `RWX=0` (`mm_kpi.paging.rwx_pages`) im `[MM]`-Boot-Log und in `mem` an.
- Ergänzt Unit-Test `#[cfg(feature = "heap-zero-on-free")] fn zero_on_free_scrubs_payload_bytes()` in
  `slub.rs` und bindet `--features heap-zero-on-free` in `make test` und `make clippy` ein.

---

### Phase 3 (TechDebt #3 + #5): `16-KiB`-Stack-Budget grün (`<= 2.048 B` / `1.536 B`) & Modularisierung

#### [MODIFY] [`crates/common/src/splash.rs`](../../crates/common/src/splash.rs)
- Markiert `compose_and_blit_status`, `restore_rect`, `blit_logo_upper` und `blit_logo_lower` mit
  `#[inline(never)]` und verkleinert den Zeilen-Chunk in `restore_rect` (`[0u32; 256]`), sodass `tick` und
  `tick_fade_out` auch auf `broadwell` (`AVX2`) unter `1.800 B` bleiben.

#### [NEW] `crates/kernel/src/runtime.rs` & [NEW] `crates/kernel/src/hud_loop.rs`
#### [MODIFY] [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs)
- Zerlegt den `2.355`-Zeilen-Monolithen `main.rs` (`kernel_main` bisher `1.167 Z.` / `5,1–6,3 KiB`
  Stack-Frame):
  - **`runtime.rs`:** `StackBuf<N>`, `HudRuntimeState`, `KernelRuntimeState` (nimmt zusätzlich `anim_state`,
    `boot_duration_*`, `fade_start_*`, `next_deadline_tsc` in den Heap auf), `alloc_kernel_runtime_state`,
    `init_hud_runtime_state`, `init_pci_and_usb`, Boot-Logger.
  - **`hud_loop.rs`:** `render_panel_once` + ausgelagertes `draw_status_and_prompt` (`< 1.300 B`),
    `step_slide_and_commit_nvram`, `step_settled_hud_and_shell` (inkl. `drivers::usb::poll_pending_irqs`),
    `step_footer_10hz`.
  - **`main.rs`:** `_kernel_start`, `run_early_boot`, schlankes `kernel_main` (`< 120 Z.`, Stack-Frame
    **`< 1.024 B`**), Panic-/Halt-Einstieg.

#### [MODIFY] [`crates/kernel/src/graphics/mod.rs`](../../crates/kernel/src/graphics/mod.rs), [`crates/kernel/src/graphics/diag.rs`](../../crates/kernel/src/graphics/diag.rs), [`crates/kernel/src/graphics/header.rs`](../../crates/kernel/src/graphics/header.rs) & [`crates/kernel/src/graphics/shell_cmd.rs`](../../crates/kernel/src/graphics/shell_cmd.rs)
- Führt **`HudCanvas<'a>`** in `graphics/mod.rs` ein (bündelt `atlas`, `spr`, `stride`, `width`, `height`,
  `light`, `scale`) und entfernt `#[allow(clippy::too_many_arguments)]` in `diag.rs` und `header.rs`.
- Führt **`ShellContext<'a>`** in `shell_cmd.rs` ein (reduziert `execute_command` von `23` Parametern auf `3`
  und entfernt `#[allow(clippy::too_many_arguments)]`).
- Bereinigt überflüssige `#[allow(dead_code)]`-Attribute in `apic.rs`, `irq.rs`, `pci_irq.rs` und `mm/*.rs`
  und ergänzt Host-Unit-Tests für `drivers/usb.rs` (`xHCI -> EHCI -> OHCI`-Sortierung).

---

### Phase 4 (TechDebt #2): Signierung strikt nur im Release, Dual-EFI `release.yml` & erzwungenes Stack-Gate

#### [MODIFY] [`crates/boot/Cargo.toml`](../../crates/boot/Cargo.toml) & [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs)
- Ersetzt `allow-unsigned-kernel` durch **`require-signed-kernel = []`**.
- `let allow_unsigned = !cfg!(feature = "require-signed-kernel");` – klare Unterscheidung im `boot.log`
  zwischen `FRLZ4K v2 (Ed25519 OK, ...)` und `FRLZ4K v1 (unsigned dev/ci build, ...)`.

#### [MODIFY] [`crates/common/build.rs`](../../crates/common/build.rs) & [`scripts/pack-kernel.py`](../../scripts/pack-kernel.py)
- **`crates/common/build.rs`:** Entfernt `gen-dev-signing-key.py --ensure`; löst
  `EMBEDDED_KERNEL_SIGNING_PUBKEY` rein deterministisch auf (`FERRUM_SIGNING_PUBKEY` →
  `FERRUM_SIGNING_KEY --derive-pub` → [`config/kernel-signing.pub`](../../config/kernel-signing.pub)).
- **`scripts/pack-kernel.py`:** Packt **ohne** `FERRUM_SIGNING_KEY`/`--sign` deterministisch als
  **unsignierten `FRLZ4K\0\x01`-Container** (`24-B`-Header, LZ4 + CRC-32); **mit**
  `FERRUM_SIGNING_KEY`/`--sign` (im Release) als **Ed25519-signierten `FRLZ4K\0\x02`-Container**
  (`88-B`-Header + `KernelTargetId` + Self-Verify).

#### [MODIFY] [`Makefile`](../../Makefile), [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) & [`.github/workflows/release.yml`](../../.github/workflows/release.yml)
- **`Makefile`:** Optionales `REQUIRE_SIGNED ?= 0` (`BOOT_FEATURES`), explizites Target `stack-check`,
  `esp-release` ruft `release kernels-release` auf (führt `scripts/check-stack-sizes.py` immer aus!), `clippy`
  prüft zusätzlich `ferrum-boot --features require-signed-kernel`.
- **`.github/workflows/ci.yml`:** Läuft komplett ohne Secret (`FRLZ4K v1`), inklusive `make test`,
  `make clippy` (mit `require-signed-kernel` & `heap-zero-on-free`) und `make esp-release` (mit scharfem
  `check-stack-sizes.py`).
- **`.github/workflows/release.yml`:** Erzwingt `secrets.FERRUM_SIGNING_KEY` gegen
  `config/kernel-signing.pub`, baut mit `REQUIRE_SIGNED=1 make release` + `make kernels-release`, führt
  `make test` aus, übergibt **`target/ferrumOs.efi32`** als 4. Argument an `scripts/make-usb-img.sh`
  (`BOOTIA32.EFI` im Release-Image!) und verifiziert `BOOTX64.EFI`, `BOOTIA32.EFI` sowie die
  `FRLZ4K\0\x02`-Ed25519-Signaturen aller `kernel.a*`.

---

### Phase 5: Gesamt-Verifikation & Dokumentations-Abgleich

#### [MODIFY] [`AGENTS.md`](../../AGENTS.md), [`docs/arch/architecture.md`](../arch/architecture.md), [`docs/research/security-hardening-plan.md`](../research/security-hardening-plan.md) & [`docs/roadmap.md`](../roadmap.md)
- Aktualisiert Release-only-Signierung, `RWX = 0`, `MSI-X` + `IOAPIC_LOCK`, die neue Kernel-Modulstruktur und
  den grünen `check-stack-sizes.py`-Status.

---

## Verifikationsplan

### Automatisierte Tests
1. `make check && make test && make clippy` (inkl. `--features heap-zero-on-free` und
   `ferrum-boot --features require-signed-kernel`).
2. `make esp-release` + `python3 scripts/check-stack-sizes.py` → **Exit-Code `0`** über `core2`, `ivy` und
   `broadwell`.
3. **QEMU/OVMF Lauf A (Dev/CI ohne Key, nach `rm -rf target/dev-keys`):** `make image-release` →
   `HC0 xHCI 00:04.0 (8p, MSIX 0x40)`, `RWX:0` in `mem`, `FRLZ4K v1 (unsigned dev/ci build)`, `BOOTIA32.EFI`
   auf ESP vorhanden.
4. **QEMU/OVMF Lauf B (Release-Simulation `REQUIRE_SIGNED=1` + `FERRUM_SIGNING_KEY`):** Positivlauf
   `FRLZ4K v2 (Ed25519 OK)` + Negativlauf (`v1` oder 1-Bit-Flip in `v2` wird vor dem Entpacken abgelehnt).

### Manuelle Verifikation (echte MacBook-Hardware)
- Separater `FERRUMOS`-USB-Stick (`./scripts/update-usb-efi.sh`) auf **`A1181` (`MacBook5,2`)**, **`A1278`**,
  **`A1425`** und **`A1502`**:
  1. Kein `#PF` beim `SetVariable`-Commit (`BootConfig`) trotz `EfiRuntimeServicesCode` = `R+X` (`RWX = 0`).
  2. Saubere `MSI-X`/`MSI`/`GSI`-Zuordnung und USB-Enumeration ohne `#PF` oder IRQ-Sturm.
