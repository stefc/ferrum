# M8 – Phase 1: Vollständiges `MCFG`-ECAM-Mapping (`Bus > 3`), zentraler `HybridPciBus` & `DMAR`-Telemetrie

**Master-Plan:** [`M8.md`](M8.md) · **Nächste Phase:**
[`M8-phase-2-hal-storage-gpt-features.md`](M8-phase-2-hal-storage-gpt-features.md)  
**Ziel-Release:** `v0.8.0` · **Backlog-Referenz:** [`docs/backlog-plan.md` §8 `[TD-02]`](../backlog-plan.md) ·
**Voraussetzungen:** `v0.7.0` (`acpi.rs`, `pci_scan.rs`, `mm::map_mmio_uc`)

---

## 1. Zielsetzung & Motivation

In [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs) kappt `init_pci_and_usb` das Mapping
der aus ACPI `MCFG` gelesenen PCIe-ECAM-Segmente aktuell pauschal auf maximal vier Busse
(`let map_buses = ((seg.end_bus - seg.start_bus) as u64).min(3) + 1;`) und verwirft die lokale
`HybridPciBus`-Instanz unmittelbar nach dem initialen Scan.

Für Milestone 8 — insbesondere für **PCIe-NVMe auf dem `A1502` (`MacBookPro11,1` / `12,1`)** und später
**`A1708`** — müssen drei Punkte als Fundament vor den Storage-Treibern bereinigt werden:

1. **PCIe-NVMe liegt auf `A1502` hinter höheren PCIe-Root-Ports (`Bus >= 3..6`):**
   Auf Haswell-/Broadwell-MacBooks belegen Wi-Fi (`BCM4360`), FaceTime-HD-PCIe-Kamera (`14E4:1570`) und der
   Thunderbolt-Controller (`Falcon Ridge`) typischerweise die unteren Root-Port-Sekundärbusse (`Bus 01..03`
   bzw. mit Thunderbolt-Bridge-Reservation bis `0x60+`), sodass die PCIe-x4-NVMe-SSD häufig auf **`Bus 03`
   oder `Bus 04` (`04:00.0`)** (und bei umnummerierten Bridges noch höher) erscheint. Ohne ECAM-Mapping für
   `Bus > 3` fällt `HybridPciBus` auf `X86PortPciBus` (`0xCF8`/`0xCFC`) zurück und verliert den Zugriff auf
   den Extended Config Space (`0x100..0xFFF`, z. B. PCIe AER / L1 PM Substates).
2. **Zentraler, Interrupt-sicherer `IrqSpinLock<HybridPciBus>` in `KernelRuntimeState`:**
   Bisher greifen spätere Treiberpfade (`drivers/usb.rs`, `pci_irq.rs`) direkt über ungesperrte
   `X86PortPciBus`-Instanzen auf `0xCF8`/`0xCFC` zu (`0xCF8` Adress-Latch + `0xCFC` Datenport sind ohne Lock
   nicht atomar!). Ein zentraler `IrqSpinLock<HybridPciBus>` serialisiert Legacy-Port-Fallbacks und nutzt
   überall vorrangig atomare `32-Bit`-MMIO-ECAM-Zugriffe.
3. **Kernel-seitige `DMAR`-Auswertung (`DRHD` & Live-`GSTS.TES`):**
   Der Bootloader protokolliert `DMAR` bereits vor `ExitBootServices()` in `<MODELL>-hardware.txt`. Für das
   Bare-Metal-DMA von `NVMe` und `AHCI` nach `ExitBootServices()` soll auch `crates/kernel/src/arch/acpi.rs`
   die `DMAR`-DRHD-Einheiten erfassen und per Read-Only-MMIO-Check (`GSTS.TES`, Offset `+0x1C`, Bit `31`)
   prüfen, ob Apple EFI die DMA-Translation beim `ExitBootServices()`-Übergang wie erwartet deaktiviert hat
   (`TES == 0`) oder ob eine aktive Remapping-Unit (`TES == 1`) gemeldet werden muss.

---

## 2. Kritische Hardware- & Paging-Invarianten

> [!CAUTION]
> **1. Sparsames Page-Table-Budget beim `MCFG`-ECAM-Mapping (`256 MiB` pro Segment):**
> Ein vollständiges `MCFG`-Segment (`Bus 0x00..=0xFF`) umfasst `256 × 1 MiB = 256 MiB` physischen
> MMIO-Adressraum (auf Intel-MacBooks meist `0xE000_0000..0xEFFF_FFFF` oder `0xF000_0000..0xFFFF_FFFF`,
> `2-MiB`-aligned).
> - Da `mm::map_mmio_uc` große `2-MiB`-aligned Regionen effizient abbildet (bzw. `4-KiB`-PTs aus dem
>   `BuddyAllocator` bezieht), kostet ein komplettes `256-MiB`-Segment selbst mit `4-KiB`-PTs nur `128`
>   Page-Table-Seiten (`512 KiB`) — mit `2-MiB`-Huge-Pages in `map_mmio_uc` sogar nur **eine einzige
>   `4-KiB`-PD-Seite**!
> - **Sicherheitsregel:** Schlägt das Komplett-Mapping auf Systemen mit knappem frühen Page-Pool fehl, wird
>   mindestens `Bus 0..=15` (`16 MiB`) vorab gemappt und jeder beim Bridge-Walk (`header_type == 0x01`,
>   `secondary_bus`) entdeckte höhere Bus `sec..=sub` gezielt per `1-MiB`-`map_mmio_uc` nachgemappt, bevor
>   `scan_bus_hierarchy` ihn betritt.

> [!WARNING]
> **2. `DRHD`-Register (`DMAR`) im Kernel strikt Read-Only prüfen:**
> In Phase 1 liest der Kernel `DRHD.VER` (`+0x00`), `DRHD.CAP` (`+0x08`) und `DRHD.GSTS` (`+0x1C`)
> ausschließlich **lesend** (`read_volatile` nach `mm::map_mmio_uc(reg_base, 0x1000)`), solange auf `A1502` in
> der frühen Bootphase noch der HDA-One-Shot-Boot-Sound über `EFI_PCI_IO_PROTOCOL`-Puffer laufen kann! Es wird
> **kein** `GCMD.TE = 0`-Schreibzugriff während laufendem Audio-DMA ausgeführt.

> [!IMPORTANT]
> **3. Schutz aktiver GOP- & Audio-BARs bleibt unangetastet:**
> `ProtectedBdfs` in `scan_bus_hierarchy` schützt weiterhin alle Display-Controller (`class == 0x03`) sowie
> den aktiven HDA-Controller vor jedem `0xFFFF_FFFF`-BAR-Sizing-Schreibzugriff (`write_count == 0`).

---

## 3. Initialisierungs- & Zugriffsfluss

```mermaid
flowchart LR
    ACPI["arch::acpi::parse_tables\nMCFG (Segmente 0..4)\n+ NEU: DMAR (DRHD reg_base, RMRR count)"] --> MAP["mm::map_mmio_uc\n1. MCFG ECAM (start_bus..=end_bus)\n2. DRHD reg_base (4 KiB RO -> GSTS.TES)"]
    MAP --> BUS["rt.pci_bus: IrqSpinLock<HybridPciBus>\nAtomarer ECAM-MMIO (0..4096 B)\n+ gelockter 0xCF8/0xCFC-Fallback"]
    BUS --> SCAN["scan_bus_hierarchy (RO-Schutz GOP/HDA)\nFindet Geräte auf Bus 0..255\n(inkl. A1502 NVMe auf Bus 03/04+)"]
    BUS --> DRV["Gemeinsamer Bus für:\n- drivers::usb\n- drivers::storage (AHCI / NVMe)\n- arch::pci_irq (MSI-X / MSI)"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 `DMAR`-Parsing in `crates/kernel/src/arch/acpi.rs`

#### [MODIFY] [`crates/kernel/src/arch/acpi.rs`](../../crates/kernel/src/arch/acpi.rs)
- Ergänzt kompakte, `Copy`-fähige `DmarInfo`-Strukturen ohne Heap:
  ```rust
  pub const MAX_DMAR_DRHDS: usize = 4;

  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
  pub struct DmarDrhdUnit {
      pub segment: u16,
      pub include_pci_all: bool,
      pub reg_base_phys: u64,
  }

  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
  pub struct DmarInfo {
      pub present: bool,
      pub host_addr_width_bits: u8,
      pub intr_remap_supported: bool,
      pub drhds: [DmarDrhdUnit; MAX_DMAR_DRHDS],
      pub drhd_count: usize,
      pub rmrr_count: usize,
  }
  ```
- Erweitert `AcpiInfo` um `pub dmar: DmarInfo` und parst `b"DMAR"` in `parse_tables_with_mapper` via
  `parse_dmar(tbl, &mut info)` (bounds-sicher über `read_u16_le`/`read_u64_le`).
- Neue Hilfsfunktion `pub fn probe_dmar_live_tes(dmar: &DmarInfo) -> u8`:
  - Mappt für jede `drhds[i]` `reg_base_phys` (`4 KiB`) per `mm::map_mmio_uc` und liefert eine Bitmaske
    zurück, bei welchen DRHD-Units `GSTS.TES` (`Bit 31` an `+0x1C`) nach `ExitBootServices()` aktiv (`1`) ist.

---

### 4.2 `HybridPciBus`-Erweiterung & Storage-PCI-IDs (`crates/hal/src/bus/{pci.rs,pci_ids.rs}`)

#### [MODIFY] [`crates/hal/src/bus/pci.rs`](../../crates/hal/src/bus/pci.rs)
- Ergänzt auf `HybridPciBus`:
  - `pub fn window_count(&self) -> usize`
  - `pub fn covers_bus(&self, bus: u8) -> bool` (prüft, ob `bus` echt per ECAM statt per `0xCF8`-Fallback
    abgedeckt ist).
- Stellt sicher, dass `EcamWindow::offset` bei `end_bus == 255` ohne `u8`-Overflow arbeitet
  (`(bus - self.start_bus) as usize`, maximal `255 << 20 = 0x0FF0_0000`, `256 MiB`).

#### [MODIFY] [`crates/hal/src/bus/pci_ids.rs`](../../crates/hal/src/bus/pci_ids.rs)
- Ergänzt bekannte PCI-Vendor- und Device-IDs für M8-Storage-Controller:
  - **QEMU / VirtIO / RedHat:** `(0x1B36, 0x0010) => "QEMU NVMe Ctrl"`
  - **Samsung (Apple OEM & M.2 NVMe):** `(0x144D, 0xA800) => "XP941 PCIe SSD"`,
    `(0x144D, 0xA801) => "Apple SSUBX PCIe AHCI"`, `(0x144D, 0xA802) => "SM951/PM951 NVMe"`,
    `(0x144D, 0xA804) => "SM961/PM961 NVMe"`, `(0x144D, 0xA808) => "970 EVO/PRO NVMe"`,
    `(0x144D, 0xA809) => "980 NVMe"`, `(0x144D, 0xA80A) => "PM9A1/980 PRO NVMe"`
  - **Apple Custom NVMe:** `(0x106B, 0x2001) => "Apple S1X NVMe"`, `(0x106B, 0x2002) => "Apple S2X NVMe"`,
    `(0x106B, 0x2003) => "Apple S3X NVMe"`, `(0x106B, 0x2005) => "Apple ANS2 NVMe"`
  - **Marvell / WD / Crucial / Phison (gängige Sintech-M.2-Upgrades):** `0x15B7` (`SanDisk/WD`), `0x1344`
    (`Micron/Crucial`), `0x1987` (`Phison`), `0x1CC1` (`ADATA`), `0x1D97` (`Lexar`),
    `(0x11AB, 0x9183) => "88SS9183 PCIe AHCI"`.
  - **Intel 8/9-Series PCIe Root Ports (`A1502`):** `0x9C10..=0x9C1A` / `0x9C90..=0x9C9A`
    (`8/9 Series PCIe RP`).

---

### 4.3 Zentralisierung in `KernelRuntimeState` (`crates/kernel/src/{runtime.rs,drivers/usb.rs,graphics/shell_cmd.rs}`)

#### [MODIFY] [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs)
- Fügt `pub(crate) pci_bus: crate::mm::sync::IrqSpinLock<ferrum_hal::bus::pci::HybridPciBus>` und
  `pub(crate) dmar_live_tes_mask: u8` zu `KernelRuntimeState` hinzu (In-Place-Init auf dem per `alloc_zeroed`
  reservierten Heap-Block!).
- Mappt in `init_pci_and_usb` jedes `MCFG`-Segment über seinen vollen Bereich `seg.start_bus..=seg.end_bus`
  (`((seg.end_bus - seg.start_bus) as u64 + 1) * 1024 * 1024` Bytes; mit Fallback auf `16` Busse +
  Bridge-Nachmapping, falls das Adressfenster über nicht-mappbaren Regionen liegen sollte).
- Protokolliert `[PCI] ... mode=MCFG-ECAM(00..FF) dmar=present(tes=0x0)` ins Boot-Log und zeigt den
  `DMAR`/`ECAM`-Bereich im Shell-Befehl `acpi` und `lspci` an.
- Übergibt `&rt.pci_bus` an `drivers::usb::init_all` (und in Phase 6 an `drivers::storage::init_all`), sodass
  sämtliche `enable_pci_mmio_and_bme`- und `ensure_pci_power_d0`-Aufrufe über den synchronisierten
  `HybridPciBus` laufen.

---

## 5. Verifikation & Abnahmekriterien (Phase 1)

1. **Host-Unit-Tests (`make test`):**
   - `arch::acpi::tests::parses_dmar_drhd_and_rmrr_entries`: Prüft synthetische `DMAR`-Tabelle mit
     `1 × DRHD (include_all=1)` + `1 × RMRR` inkl. Checksum-Validierung.
   - `bus::pci::tests::ecam_window_covers_high_buses_up_to_255`: Prüft `EcamWindow::offset` für `Bus 0x00`,
     `Bus 0x04` (`04:00.0`, `NVMe`), `Bus 0x60` und `Bus 0xFF` inkl. Extended-Config-Offset `0x100..0xFFC`.
   - `bus::pci_ids::tests::recognizes_nvme_and_apple_storage_ids`: Prüft `1B36:0010`, `144D:A802/A808` und
     `106B:2003`.
2. **Clippy & Stack-Budget:**
   - `make check`, `make clippy` (`-D warnings`) und `make kernels-release` (`check-stack-sizes.py` grün).
