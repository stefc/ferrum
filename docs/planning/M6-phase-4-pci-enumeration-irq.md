# M6 – Phase 4: PCI-/PCIe-Enumeration, geschütztes BAR-Sizing & Interrupt-Routing

**Master-Plan:** [`M6.md`](M6.md) · **Vorherige Phase:**
[`M6-phase-3-ed25519-kernel-signing.md`](M6-phase-3-ed25519-kernel-signing.md) · **Nächste Phase:**
[`M6-phase-5-hal-usb-controllers.md`](M6-phase-5-hal-usb-controllers.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** Phasen 1–3 sowie M5 (`AcpiInfo::mcfg`, `mm::map_mmio_uc`,
`LAPIC`/`IOAPIC`) abgeschlossen

---

## 1. Zielsetzung & Motivation

Phase 4 bildet die erste Hälfte des regulären **Milestone M6 (Sprint 6: PCI und USB-Grundlagen)** aus
[`docs/roadmap.md`](../roadmap.md):

1. **Vollständiger PCI-/PCIe-Topologie-Scanner (`ferrum-hal::bus::pci`):** Durchsucht alle PCI-Segmente, Busse
   (`0..=255`), PCI-to-PCI-Bridges und Multi-Function-Geräte über einen hybriden Konfigurationsbus (**PCIe
   `MCFG` ECAM** bis `4096 B` + nahtloser Fallback auf Legacy-Ports `0xCF8`/`0xCFC`).
2. **Sichere BAR- & Capability-Analyse:** Dekodiert `BAR0..BAR5` (I/O, 32-Bit-MMIO, 64-Bit-MMIO, Prefetchable
   + Fenstergröße) unter striktem Schutz aktiver Scanout-/Audio-DMA-Geräte und liest die Capability-Kette
   (`PM 0x01`, `MSI 0x05`, `PCIe 0x10`, `MSI-X 0x11`).
3. **Zweistufiges PCI-Interrupt-Routing (`crates/kernel/src/arch/pci_irq.rs`):** Verdrahtet PCI-Geräte
   bevorzugt über **MSI / MSI-X** direkt auf den Local APIC (`xHCI`, künftig `AHCI`/`NVMe`) und fällt für
   Legacy-Controller ohne MSI (**`EHCI` & `OHCI`**!) automatisch auf **Level-getriggerte `I/O-APIC`-GSIs** mit
   IRQ-Storm-sicherem Top-Half-Masking und **Zero-SIMD-Clobber-Stubs** (`0x40..=0x4F`) zurück.

---

## 2. Kritische Hardware- & Architektur-Invarianten

> [!CAUTION]
> **1. Niemals `COMMAND.MSE = 0` auf aktiver Display-GPU oder laufendem HDA-Audio-Controller!**
> Um die Größe einer PCI-BAR zu ermitteln, deaktiviert die Standard-Prozedur `PCI_COMMAND.IOSE | MSE`
> (`Bits 0..1`), schreibt `0xFFFF_FFFF` in das BAR-Register, liest die Größenmaske zurück und restauriert den
> alten Wert.
> - Auf echter Hardware (`A1181`–`A1502`) läuft während des Boot-Übergangs bereits **aktiver Display-Scanout**
>   (GOP/UGA-VRAM) **und** **laufender PCI-Bus-Master-Ring-DMA** des HDA-Audio-Controllers (`BootInfo.audio`).
>   Ein Abschalten von `MSE` auf diesen beiden Funktionen provoziert PCIe-Completion-Timeouts, Display-Freeze
>   oder Audio-Hänger!
> - **`ProtectedBdfList`-Invariante:** Der Scanner nimmt eine Liste geschützter `(bus, dev, func)`-Tupel
>   entgegen (automatisch befüllt mit `class == 0x03` Display-Controllern und
>   `BootInfo.audio.pci_bus/dev/func`) und liest deren BARs **ausschließlich read-only** (`size = 0` bzw. aus
>   bekannter Handoff-Info, `sizing_skipped = true`).

### 2. Zero-SIMD-Clobber & Schutz vor Level-Triggered INTx-Stürmen

> [!WARNING]
> **Level-Triggered Active-Low `INTx` bei `EHCI` & `OHCI` vs. Edge-Triggered `MSI` bei `xHCI`:**
> - **MSI (`xHCI`):** Ist flankengetriggert (`Edge`). Der `global_asm!`-ISR-Stub (`0x40..=0x4F`) setzt per
>   `lock bts` das Pending-Bit, inkrementiert den Zähler, schreibt `0` nach `[LAPIC + 0xB0]` (`EOI`) und kehrt
>   per `iretq` zurück (**0 berührte `XMM`/`YMM`-Register!**).
> - **Legacy PCI `INTx` (`EHCI`, `OHCI`):** Ist pegelgetriggert (`Level, Active-Low`) am `I/O-APIC`. Solange
>   das USB-Statusregister (`USBSTS` / `HcInterruptStatus`) im Controller nicht gelöscht wurde, bleibt die
>   Leitung aktiv! Würde der ISR-Stub nur `LAPIC EOI` senden, feuert derselbe Interrupt beim `iretq` in einer
>   Endlosschleife!
> - **Lösung:** Ist einem Vektor `0x40 + i` eine `I/O-APIC`-GSI zugeordnet (`PCI_VEC_IOAPIC_MMIO[i] != 0`),
>   maskiert der reine Integer-`global_asm!`-Stub den zugehörigen I/O-APIC-Redirection-Eintrag
>   (`IOREGSEL = 0x10 + 2*pin`, `IOWIN |= 1 << 16`) **vor** dem `LAPIC EOI`. Sobald der Treiber im
>   Kernel-Kontext `ack_interrupts()` ausgeführt hat, demaskiert `pci_irq::unmask_after_ack(vector)` den
>   I/O-APIC-Eintrag wieder sauber.

### 3. Sparsames `MCFG`-ECAM-MMIO-Mapping

> [!NOTE]
> **On-Demand- / Bus-weise `UC`-Mappings für ECAM:**
> Ein volles 256-Bus-ECAM-Segment umfasst `256 MiB` (`65.536` 4-KiB-PTEs). Da auf MacBooks und QEMU Q35
> typischerweise nur `4..12` Busse real belegt sind, mappt der Kernel ECAM-Seiten bus- oder geräteweise bei
> Bedarf über `mm::map_mmio_uc` (statt pauschal 256 MiB Seitentabellen beim Start aufzubauen).

---

## 3. PCI-Scan- & Interrupt-Routing-Fluss

```mermaid
flowchart TD
    ACPI["AcpiInfo::mcfg\n(ECAM-Segmente)"] --> BUS["HybridPciBus\nECAM (0..4095 B) + Fallback 0xCF8 (0..255 B)"]
    BUS --> SCAN["scan_pci_topology(&mut bus, protected_bdfs)\nBus 0 + rekursive PCI-PCI-Bridges (Header Type 1)"]
    SCAN --> DEV["PciTopology (Vec<PciDeviceInfo>)\nBDF, VID:DID, Class/ProgIF, BAR0..5, Caps (PM/MSI/MSIX/PCIe)"]
    DEV --> ROUTE["arch::pci_irq::route_device_irq(&dev)"]
    ROUTE -->|"Cap 0x05 / 0x11 vorhanden"| MSI["MSI / MSI-X Konfig\nAddr 0xFEE0_0000 | (apic_id<<12)\nData = vec (0x40..0x4F, Edge)\nCMD.INTX_DISABLE = 1"]
    ROUTE -->|"Kein MSI (z. B. EHCI / OHCI)"| INTX["Legacy INTx -> I/O-APIC GSI\nPIRQx / Q35-PCH Swizzle / EFI irq_line\nActiveLow + Level + Auto-Mask im ISR"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Erweiterung des PCI-Subsystems in `ferrum-hal`

#### [MODIFY] [`crates/common/src/lib.rs`](../../crates/common/src/lib.rs)
- Erweitert `PciConfigBus` abwärtskompatibel um Default-Methoden für den `12-Bit`-Extended-Config-Space
  (`0..4096`):
  ```rust
  pub trait PciConfigBus {
      fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32;
      fn write_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u8, val: u32);

      /// Liest aus dem PCIe Extended Config Space (`0..4096`, 4-Byte-aligned).
      /// Fällt ohne ECAM ab Offset `>= 256` auf `0xFFFF_FFFF` zurück.
      fn read_ext_u32(&self, bus: u8, dev: u8, func: u8, offset: u16) -> u32 {
          if offset < 256 {
              self.read_u32(bus, dev, func, offset as u8)
          } else {
              0xFFFF_FFFF
          }
      }
  }
  ```
  *(Keine Änderung an `#[repr(C)]`-Handoff-Structs; `FERRUM_BOOT_ABI_VERSION = 7` bleibt unverändert!)*

#### [MODIFY] [`crates/hal/src/bus/pci.rs`](../../crates/hal/src/bus/pci.rs) & [NEW] `crates/hal/src/bus/pci_scan.rs`, `crates/hal/src/bus/pci_ids.rs`
1. **`EcamWindow` & `HybridPciBus` (`pci.rs`):**
   - Kapselt bis zu `4` gemappte `MCFG`-Segmente (`ecam_phys`, `start_bus`, `end_bus`) +
     `X86PortPciBus`-Fallback.
2. **Typisierte Gerätetopologie (`pci_scan.rs`):**
   ```rust
   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub struct PciBdf {
       pub seg: u16,
       pub bus: u8,
       pub dev: u8,
       pub func: u8,
   }

   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub enum PciBar {
       None,
       Io { base: u32, size: u32 },
       Mem32 { base: u32, size: u32, prefetchable: bool },
       Mem64 { base: u64, size: u64, prefetchable: bool },
   }

   #[derive(Clone, Copy, Debug)]
   pub struct PciDeviceInfo {
       pub bdf: PciBdf,
       pub vendor_id: u16,
       pub device_id: u16,
       pub subsys_vendor: u16,
       pub subsys_id: u16,
       pub class: u8,
       pub subclass: u8,
       pub prog_if: u8,
       pub revision: u8,
       pub header_type: u8,
       pub command: u16,
       pub irq_pin: u8,
       pub irq_line: u8,
       pub bars: [PciBar; 6],
       pub bar_sizing_skipped: bool,
       pub caps: PciCapabilities,
   }
   ```
   - `PciCapabilities` enthält `pm_cap: Option<PmCap>`, `msi_cap: Option<MsiCap>`, `msix_cap: Option<MsixCap>`
     und `pcie_cap: Option<PcieCap>` (Link-Speed `2.5 / 5.0 / 8.0 GT/s` und Link-Width `x1..x16` aus
     `LNKSTA`).
   - `scan_bus_hierarchy` begrenzt die Capability-Schleife hart auf max. `48` Hops (Endlosschleifen-Schutz bei
     fehlerhafter Firmware) und max. `128` Funktionen.
3. **Vendor-/Device-/Class-Katalog (`pci_ids.rs`):**
   - `pub fn class_short_name(class: u8, subclass: u8, prog_if: u8) -> &'static str` (unterscheidet z. B. bei
     `0C:03` exakt `USB UHCI` `0x00`, `USB OHCI` `0x10`, `USB EHCI` `0x20`, `USB xHCI` `0x30`, und bei
     `01:06:01` `SATA AHCI`).
   - `pub fn vendor_short_name(vid: u16) -> &'static str` &
     `pub fn lookup_device_name(vid: u16, did: u16) -> Option<&'static str>` für Intel
     (`Sandy/Ivy/Broadwell/ICH9/Q35`), Nvidia (`MCP79` EHCI/OHCI/HDA/LPC/SATA & `GeForce 9400M`), Broadcom
     (`BCM4331`/`BCM4360`/`NetXtreme`/`SDXC`), Cirrus, Realtek, Apple und QEMU/RedHat (`1B36:000D`
     `qemu-xhci`, `8086:293A` `ICH9 EHCI`, `8086:2922` `ICH9 AHCI`).

---

### 4.2 Zero-SIMD-Vektoren & PCI-Interrupt-Router im Kernel

#### [MODIFY] [`crates/kernel/src/arch/apic.rs`](../../crates/kernel/src/arch/apic.rs) & [`crates/kernel/src/arch/irq.rs`](../../crates/kernel/src/arch/irq.rs)
- Reserviert Vektorbereich **`0x40..=0x4F`** (`VEC_PCI_BASE = 0x40`, `NUM_PCI_VECTORS = 16`):
  - `pub static PCI_IRQ_PENDING: AtomicU32 = AtomicU32::new(0);`
  - `pub static PCI_IRQ_COUNTS: [AtomicU64; 16]`
  - `pub static PCI_VEC_IOAPIC_BASE: [AtomicU64; 16]` & `PCI_VEC_IOAPIC_REG: [AtomicU32; 16]` (nur `!= 0` bei
    Level-getriggerten I/O-APIC-Leitungen!).
- Makro-erzeugte reine Integer-`global_asm!`-Stubs `irq_stub_pci_0 .. irq_stub_pci_15` in `irq.rs` (**0
  `XMM`/`YMM`-Zugriffe**):
  1. `lock bts dword ptr [rip + PCI_IRQ_PENDING], <slot>`
  2. `lock add qword ptr [rip + PCI_IRQ_COUNTS + <slot>*8], 1`
  3. Falls `PCI_VEC_IOAPIC_BASE[<slot>] != 0`: maskiert Bit `16` im Redirection-Register
     (`[ioapic + 0x00] = reg`, `[ioapic + 0x10] |= (1 << 16)`).
  4. Schreibt `0` nach `[lapic + 0xB0]` (`EOI`) und kehrt per `iretq` zurück.
- Ergänzt in `apic.rs`:
  `pub unsafe fn route_gsi_explicit(gsi: u32, vector: u8, dest_apic_id: u8, active_low: bool, level_triggered: bool, acpi: &AcpiInfo) -> Option<(u64, u32)>`
  sowie `pub unsafe fn set_ioapic_entry_masked(ioapic_base: u64, redtbl_lo_reg: u32, masked: bool)`.

#### [NEW] `crates/kernel/src/arch/pci_irq.rs`
- Verwaltet die Allokation der 16 Vektoren (`0x40..=0x4F`; Level-INTx-Geräte auf derselben GSI teilen sich
  denselben Vektor!) und liefert ein beschreibendes `PciIrqBinding`:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum PciIrqMode {
      None,
      Msi { vector: u8 },
      MsiX { vector: u8 },
      IoApicGsi { gsi: u32, vector: u8, shared: bool },
      PolledFallback,
  }
  ```
- **MSI-Konfiguration (`enable_msi`):** Unterstützt sowohl 32-Bit- als auch 64-Bit-MSI-Header sowie optionale
  Per-Vector-Masking-Bits!
- **Legacy-INTx-GSI-Auflösung (`resolve_legacy_gsi`):**
  1. Auf Intel LPC (`00:1f.0`, Vendor `0x8086`): Prüft `PIRQ[A..D]_ROUT` (`0x60..0x63`) / `PIRQ[E..H]_ROUT`
     (`0x68..0x6B`) sowie die native APIC-Zuordnung `GSI = 16 + ((dev + pin - 1) & 3)` (bzw. ICH9/PCH
     `D29`/`D26` EHCI-Routing-Register).
  2. Auf Nvidia MCP79 (`A1181`) und bei gültiger Firmware-Vorbelegung (`irq_line` in `1..=23` != `0xFF`):
     Nutzt `MADT`-ISO-Übersetzung bzw. `GSI = irq_line as u32` (`ActiveLow`, `LevelTriggered`).

---

## 5. Verifikation & Abnahmekriterien (Phase 4)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal -p ferrum-kernel --lib`):**
   - `pci_scan::tests::enumerates_multifunction_and_pci_bridges`: Synthetischer `MockPciBus` mit Host-Bridge
     (`00:00.0`), Multi-Function-LPC/SATA/SMBus (`00:1f.0..3`), PCI-PCI-Bridge (`00:1c.0` → Bus `1`) und
     NVMe/Wi-Fi auf Bus `1` inkl. Zyklusschutz.
   - `pci_scan::tests::sizes_32bit_and_64bit_bars_and_protects_active_gpu_audio`: Prüft exaktes
     64-Bit-BAR-Sizing (`BAR0+BAR1`) auf USB-Controllern und beweist, dass auf als geschützt markierten
     Display-/Audio-BDFs **kein einziger `write_u32`-Aufruf** erfolgt!
   - `pci_scan::tests::parses_pm_msi_msix_and_pcie_capabilities`: Prüft 32-/64-Bit-MSI-Layout-Erkennung und
     PCIe-Link-Speed-Extraktion.
2. **QEMU-Q35-Laufzeitprüfung:**
   - Boot-Log meldet `[PCI] MCFG=0xB0000000 (bus 0..255) | N functions scanned (GOP & HDA BARs protected)`.
   - Keine Unterbrechung von Boot-Animation oder HDA-Chime während des PCI-Scans; `APIC_ERROR_COUNT == 0`.
