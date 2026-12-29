# M6 – Phase 5: Einheitliches `ferrum-hal-usb` (`EHCI` + `xHCI` + `OHCI`) & USB-Enumeration

**Master-Plan:** [`M6.md`](M6.md) · **Vorherige Phase:**
[`M6-phase-4-pci-enumeration-irq.md`](M6-phase-4-pci-enumeration-irq.md) · **Nächste Phase:**
[`M6-phase-6-hud-shell-qemu.md`](M6-phase-6-hud-shell-qemu.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** Phase 4 abgeschlossen (`PciDeviceInfo`, `mm::map_mmio_uc`,
`ZoneDma32` & `pci_irq`)

---

## 1. Zielsetzung & Motivation

Phase 5 setzt das Herzstück von **Milestone M6** so um, dass die USB-Architektur nicht auf einem einzelnen
Gerät steckenbleibt, sondern für die kommenden Sprints **M7 (Tastatur & Multi-Touch-Trackpad/Touchpanel)** und
**M8 (USB-Sticks / Mass Storage)** auf **allen vier Ziel-MacBooks (`A1181` bis `A1502`)** sowie in **QEMU**
trägt:

1. **Neues zyklusfreies HAL-Crate `ferrum-hal-usb` (`crates/hal-usb`):** Hängt nach unten ausschließlich von
   `ferrum-common` ab (analog zu `ferrum-hal-audio`) und kapselt alle USB-Chapter-9-Protokollstrukturen, das
   `UsbHostController`-Trait, den `EP0`-Geräte-Enumerator sowie die drei Host-Controller-Treiber.
2. **Modellspezifisches Feature-Gating ohne Binary-Bloat:**
   - `ferrum-boot`: **0 Bytes** USB-Code.
   - `kernel.a1181`: **`ehci` + `ohci`** (`MacBook5,2` MCP79: `EHCI` für USB-2.0-Sticks + automatischer
     `PortOwner`-Handoff an `OHCI` für interne Full-Speed-Tastatur/Trackpad!).
   - `kernel.a1278` & `kernel.a1425`: **`ehci` + `xhci`** (Intel Rate-Matching-Hub am `EHCI` für interne
     Eingabegeräte + Panther-Point-`xHCI` für externe USB-3.0/2.0-Ports + QEMU).
   - `kernel.a1502`: **nur `xhci`** (Broadwell-`xHCI` bedient sowohl externe USB-3.0/2.0-Sticks als auch die
     interne Tastatur/Force-Touch-Trackpad-Einheit im Standard-USB-HID-Modus).
3. **Vollständige M6-Geräte-Enumeration bis zur USB-Adresse (`1..=127`):** Port-Erkennung, Port-Reset,
   `GET_DESCRIPTOR(Device, 8 B)` → `SET_ADDRESS` (bzw. xHCI `Address Device`) → `GET_DESCRIPTOR(Device, 18 B)`
   → `GET_DESCRIPTOR(Configuration)` (Interface-Klassen-Erkennung!) + UTF-16LE-Produkt-/Hersteller-Strings.

---

## 2. Kritische Hardware-Quirks & DMA-Invarianten

> [!CAUTION]
> **1. Initialisierungs-Reihenfolge `EHCI` VOR `OHCI` (`A1181` Companion-Controller-Handoff):**
> Sobald `EHCI` `CONFIGFLAG = 1` (`CF`) setzt, gehören zunächst **alle** physischen USB-Pins dem
> EHCI-Controller – der `OHCI`-Companion sieht `0` verbundene Geräte!
> - Erst wenn `EHCI` beim Port-Scan einen `Low-Speed`-Linienzustand (`PORTSC.LineStatus == 0b01`, `K-state`)
>   erkennt **oder** nach einem `50-ms`-Port-Reset `PORTSC.PortEnable == 0` bleibt (kein High-Speed-Chirp →
>   `12 Mbit/s` Full-Speed-Gerät ohne USB-2.0-Hub, genau wie `Apple Internal Keyboard / Trackpad` auf
>   `MacBook5,2`!), setzt `EHCI` bei `HCSPARAMS.N_CC > 0` gezielt `PORTSC.PortOwner = 1` (`Bit 13`).
> - Deshalb **muss** der USB-Manager zuerst alle `EHCI`-Controller initialisieren (inkl. Port-Scan &
>   Companion-Übergabe) und **erst danach** alle `OHCI`-Controller starten und enumerieren!

### 2. Intel-xHCI-Pflichtanforderungen (`Scratchpad Buffers`, `CSZ` & Panther-Point-Routing)

> [!WARNING]
> **Drei klassische Bare-Metal-Fallstricke auf echtem Intel-xHCI (`8086:1E31` & `8086:9CB1`):**
> 1. **Scratchpad Buffers (`HCSPARAMS2`):** QEMU `qemu-xhci` fordert `Max Scratchpad Buffers == 0`, echte
>    Intel-xHCI-Controller (`A1278`, `A1425`, `A1502`) fordern hingegen **`16..64` Scratchpad-Seiten**! Fehlt
>    der Scratchpad-Array-Pointer in `DCBAA[0]`, bricht `Enable Slot` / `Address Device` auf echter
>    MacBook-Hardware sofort mit `Host Controller Error` ab. Unser `xhci.rs` liest `MaxScratchpadBufsHi/Lo`
>    aus `HCSPARAMS2` und alloziert bei `> 0` das Array samt genullten 4-KiB-Seiten sauber über
>    `HalPlatform::alloc_dma_pages`.
> 2. **Context Size (`HCCPARAMS1.CSZ`, Bit 2):** Ist `CSZ == 1` (`64-Byte`-Kontexte statt `32-Byte`),
>    verdoppeln sich alle Offsets in `Input Context` und `Device Context`! `xhci.rs` parametrisiert jeden
>    Kontext-Zugriff dynamisch mit `ctx_size = if csz { 64 } else { 32 }`.
> 3. **Panther-Point-Switchover (`8086:1E31` auf `A1278` `MacBookPro9,2` & `A1425`):** Wir aktivieren
>    `USB3_PSSEN` (`PCI 0xD8 &= USB3PRM @ 0xDC`) für SuperSpeed-Links, schalten `USB2PR` (`PCI 0xD0`) in M6
>    aber bewusst **nicht** blind komplett von EHCI weg, damit der interne Rate-Matching-Hub (`8087:0024`)
>    stabil auf EHCI sichtbar bleibt (externe USB-3.0-Sticks erscheinen sofort auf xHCI, externe
>    USB-2.0-Sticks je nach Apple-EFI-Vorbelegung auf EHCI oder xHCI – und werden damit in jedem Fall von
>    einem unserer beiden aktiven Treiber enumeriert!).

### 3. Strikte `ZoneDma32`- & Cache-Kohärenz-Disziplin

> [!IMPORTANT]
> **32-Bit-DMA-Grenze & Memory-Fences:**
> - `OHCI` (`HCCA`, `ED`, `TD`) und `EHCI` (mit `CTRLDSSEGMENT = 0`: `QH`, `qTD`, Setup-/Data-Bounce-Buffer)
>   können physisch nur `< 4 GiB` adressieren und müssen ausschließlich über `HalPlatform::alloc_dma_pages`
>   (`ZoneDma32`) bezogen werden.
> - Vor jedem Doorbell-/Schedule-Kick und nach jedem Status-Poll führt der Transport `clflush` / `mfence`
>   (bzw. volatile Reads mit Compiler-/Memory-Fences) auf den Deskriptor- und Datenpuffern aus, damit weder
>   CPU-Store-Buffers noch veraltete Cachelines auf realen Intel-/Nvidia-Chipsätzen zu Hängern führen.

---

## 3. Crate-Architektur & Enumerations-Pipeline

```mermaid
flowchart TD
    PCI["Phase 4: PciTopology\nClass 0x0C, Subclass 0x03"] -->|"ProgIF 0x30"| XHCI["xhci::XhciController\nBIOS-Handoff (xECP=1), Scratchpads,\nDCBAA, Cmd/Event-Ring, Slot/EP0"]
    PCI -->|"ProgIF 0x20 (1. Prio)"| EHCI["ehci::EhciController\nEECP Handoff, Async QH/qTD,\nFS/LS -> PortOwner=1 an OHCI"]
    PCI -->|"ProgIF 0x10 (2. Prio nach EHCI!)"| OHCI["ohci::OhciController\nIR->OCR Handoff, HCCA,\nControl ED/TD für FS/LS"]

    XHCI --> ENUM["enum_core::enumerate_root_ports(&mut dyn UsbHostController)"]
    EHCI --> ENUM
    OHCI --> ENUM

    ENUM --> STEP1["1. Port-Reset -> UsbSpeed (LS/FS/HS/SS)\nDefault max_packet0 (8 / 8..64 / 64 / 512)"]
    STEP1 --> STEP2["2. Addr 0: GET_DESCRIPTOR(Device, 8 B)\nExakte bMaxPacketSize0 bestimmen"]
    STEP2 --> STEP3["3. SET_ADDRESS(new_addr) + 2 ms Settle\n(bei xHCI: Enable Slot + Address Device)"]
    STEP3 --> STEP4["4. GET_DESCRIPTOR(Device, 18 B)\n+ Config (Interface 0 Class!) + Strings"]
    STEP4 --> OUT["UsbDeviceSummary\nAddr, Speed, VID:DID, Class (HUB/HID/MSC), Name"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Workspace-Integration (`Cargo.toml`, `Makefile`, `crates/hal`, `crates/kernel`)

#### [MODIFY] [`Cargo.toml`](../../Cargo.toml) & [`Makefile`](../../Makefile)
- Fügt `"crates/hal-usb"` zu `[workspace].members` hinzu.
- Erweitert `make test`, `make check` und `make clippy` analog zu `ferrum-hal-audio` um die Einzel- und
  Kombi-Läufe für `ferrum-hal-usb`:
  - `--no-default-features --features ehci`
  - `--no-default-features --features xhci`
  - `--no-default-features --features ohci`
  - `--no-default-features --features "ehci,xhci,ohci"`

#### [MODIFY] [`crates/hal/Cargo.toml`](../../crates/hal/Cargo.toml), [`crates/hal/src/lib.rs`](../../crates/hal/src/lib.rs) & [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml)
- `crates/hal/Cargo.toml`:
  ```toml
  # 5. HAL-Komponente: USB-Host-Controller (nur im Kernel aktiv, 0 Bytes in ferrum-boot!)
  usb-ehci = ["dep:ferrum-hal-usb", "ferrum-hal-usb/ehci"]
  usb-xhci = ["dep:ferrum-hal-usb", "ferrum-hal-usb/xhci"]
  usb-ohci = ["dep:ferrum-hal-usb", "ferrum-hal-usb/ohci"]
  ```
- `crates/hal/src/lib.rs`:
  `#[cfg(any(feature = "usb-ehci", feature = "usb-xhci", feature = "usb-ohci"))] pub use ferrum_hal_usb as usb;`
- `crates/kernel/Cargo.toml`:
  - `target-a1181` += `"ferrum-hal/usb-ehci"`, `"ferrum-hal/usb-ohci"`
  - `target-a1278` += `"ferrum-hal/usb-ehci"`, `"ferrum-hal/usb-xhci"`
  - `target-a1425` += `"ferrum-hal/usb-ehci"`, `"ferrum-hal/usb-xhci"`
  - `target-a1502` += `"ferrum-hal/usb-xhci"`

---

### 4.2 Neues Crate `crates/hal-usb/`

#### [NEW] `crates/hal-usb/Cargo.toml` & `crates/hal-usb/src/lib.rs`
- Definiert `UsbControllerKind` (`Ohci`, `Ehci`, `Xhci`), `UsbSpeed` (`Low`, `Full`, `High`, `Super`),
  `UsbPortStatus` (`connected`, `enabled`, `powered`, `reset`, `owner_companion`, `speed_hint`), `UsbError`
  (`Timeout`, `Stall`, `Babble`, `TransactionError`, `DataBufferError`, `NoSlots`, `HandedOffToCompanion`,
  `DmaAllocFailed`, `ControllerHalted`) und das `UsbHostController`-Trait:
  ```rust
  pub trait UsbHostController {
      fn kind(&self) -> UsbControllerKind;
      fn port_count(&self) -> u8;
      fn port_status(&self, port: u8) -> UsbPortStatus;
      fn reset_and_enable_port(
          &mut self,
          port: u8,
          plat: &mut dyn HalPlatform,
      ) -> Result<UsbSpeed, UsbError>;

      /// Optionaler Hook für Controller mit Hardware-Slot-Adressierung (xHCI):
      /// Weist dem Gerät an `port` eine Adresse zu (`Some(assigned_addr)`).
      /// Liefert `Ok(None)` bei klassischen Controllern (EHCI/OHCI -> Standard SET_ADDRESS).
      fn assign_hardware_address(
          &mut self,
          port: u8,
          speed: UsbSpeed,
          desired_addr: u8,
          max_packet0: u16,
          plat: &mut dyn HalPlatform,
      ) -> Result<Option<u8>, UsbError> {
          let _ = (port, speed, desired_addr, max_packet0, plat);
          Ok(None)
      }

      /// Aktualisiert nach dem ersten 8-Byte-Device-Descriptor die echte `EP0`-MaxPacketSize.
      fn update_ep0_max_packet(
          &mut self,
          dev_addr: u8,
          max_packet0: u16,
          plat: &mut dyn HalPlatform,
      ) -> Result<(), UsbError> {
          let _ = (dev_addr, max_packet0, plat);
          Ok(())
      }

      /// Führt einen USB-Control-Transfer auf Endpoint 0 aus.
      fn control_transfer(
          &mut self,
          port: u8,
          dev_addr: u8,
          speed: UsbSpeed,
          max_packet0: u16,
          setup: SetupPacket,
          data: &mut [u8],
          direction_in: bool,
          plat: &mut dyn HalPlatform,
      ) -> Result<usize, UsbError>;

      /// Quittiert Controller-Interrupt-Flags und gibt die gelesene Statusmaske zurück.
      fn ack_interrupts(&mut self) -> u32;
  }
  ```
  *(Durch die beiden sauberen Default-Hooks `assign_hardware_address` und `update_ep0_max_packet` funktioniert
  derselbe Enumerator in `enum_core.rs` sowohl mit klassischen USB-Controllern `EHCI`/`OHCI` auf Adresse `0`
  als auch mit der Slot-/Evaluate-Context-Architektur von `xHCI` ohne hässliche Spezialweichen!)*

#### [NEW] `crates/hal-usb/src/ch9.rs` & `crates/hal-usb/src/enum_core.rs`
- `ch9.rs`:
  - `#[repr(C)] pub struct SetupPacket { pub bm_request_type: u8, pub b_request: u8, pub w_value: u16, pub w_index: u16, pub w_length: u16 }`
    (`8 Bytes`).
  - Bounds-sichere Parser für `UsbDeviceDescriptor` (`18 B`), `UsbConfigSummary` (extrahiert aus dem variablen
    Config-Blob das erste `InterfaceDescriptor` `bDescriptorType == 4`: `iface_class`, `iface_subclass`,
    `iface_protocol`, `num_endpoints` – erkennt damit zuverlässig `03:01:01` = **`HID Keyboard`**, `03:01:02`
    / `03:00:*` = **`HID Mouse/Trackpad`**, `08:06:50` = **`Mass Storage BOT`**, `09:00:*` = **`USB Hub`**!)
    sowie `decode_usb_string_ascii` (`UTF-16LE` → druckbares ASCII `0x20..=0x7E`).
- `enum_core.rs`:
  - Iteriert über `port = 1..=hc.port_count()`, überspringt leere oder an Companion abgegebene Ports, führt
    bis zu `2` Retry-Versuche bei langsam anlaufenden USB-Sticks durch, liest falls vorhanden `iManufacturer`
    + `iProduct` (Englisch `LANGID 0x0409` oder erste verfügbare Sprache) und trägt das Gerät in
    `UsbBusInventory` ein.

#### [NEW] `crates/hal-usb/src/ehci.rs` (`#[cfg(feature = "ehci")]`)
- Capability- & Operational-Register (`CAPLENGTH`, `HCSPARAMS`, `HCCPARAMS`, `USBCMD`, `USBSTS`, `USBINTR`,
  `FRINDEX`, `CTRLDSSEGMENT`, `ASYNCLISTADDR`, `CONFIGFLAG`, `PORTSC[0..N]`).
- `#[repr(C, align(32))] struct EhciQh` & `#[repr(C, align(32))] struct EhciQtd`:
  - Nutzt eine 2-QH-Ringliste in einer einzigen `4-KiB`-`ZoneDma32`-Seite (`Reclaim-Head-QH` mit `H=1` →
    `Transfer-QH` → zurück auf `Reclaim-Head-QH`), plus `8` vorallozierte `qTD`s und einen
    `1-KiB`-DMA-Bounce-Buffer in derselben `4-KiB`-Seite (`0` Laufzeit-Allokationen pro Control-Transfer!).

#### [NEW] `crates/hal-usb/src/ohci.rs` (`#[cfg(feature = "ohci")]`)
- Operational-Register (`HcRevision`, `HcControl`, `HcCommandStatus`, `HcInterruptStatus/Enable/Disable`,
  `HcHCCA`, `HcControlHeadED`, `HcFmInterval`, `HcRhDescriptorA/B`, `HcRhStatus`, `HcRhPortStatus[0..N]`).
- Alloziert eine einzige `4-KiB`-`ZoneDma32`-Seite für `HCCA` (`Offset 0x000`, `256 B`), `Control-ED`
  (`16-B`-aligned), `4` `General-TD`s (`SETUP`, `DATA`, `STATUS`, `Dummy-Tail`) und den
  `512-B`-DMA-Bounce-Buffer.

#### [NEW] `crates/hal-usb/src/xhci.rs` (`#[cfg(feature = "xhci")]`)
- Capability-, Operational-, Runtime- (`IR0: IMAN, IMOD, ERSTSZ, ERSTBA, ERDP`) und Doorbell-Register
  (`DB[0..MaxSlots]`).
- Extended-Capability-Walker (`xECP`):
  - `Cap ID 1` (`USB Legacy Support`): BIOS-to-OS-Handoff.
  - `Cap ID 2` (`Supported Protocol` `USB 2.0` vs. `USB 3.0`): Speichert, welche Root-Port-Nummern
    USB-2.0-Ports (brauchen explizites `PORTSC.PR = 1`) und welche USB-3.0-SuperSpeed-Ports (trainieren Link
    automatisch nach `U0`, Warm-Reset nur bei Fehlerzustand) sind!
- Kompakte Ring-Verwaltung (`TrbRing` mit `Cycle Bit` Toggle am `Link TRB`):
  - `DCBAA` + optionale `Scratchpad Buffers`, `Command Ring` (`64` TRBs), `Event Ring` (`64` TRBs + `1`
    `ERST`-Eintrag), sowie pro aktivem Slot ein `Device Context`, ein `Input Context` und ein
    `EP0 Transfer Ring` (`32` TRBs).
  - Bei `Full-Speed`-Geräten (deren `bMaxPacketSize0` `8, 16, 32` oder `64` sein kann) aktualisiert
    `update_ep0_max_packet` nach dem ersten 8-Byte-Read den `EP0 Context` sauber per
    `Evaluate Context`-Command-TRB!

---

### 4.3 Kernel-Treiber-Integration (`crates/kernel/src/drivers/usb.rs`)

#### [MODIFY] [`crates/kernel/src/drivers/mod.rs`](../../crates/kernel/src/drivers/mod.rs) & [NEW] `crates/kernel/src/drivers/usb.rs`
- `drivers::usb::init_all(&pci_topology, &acpi_info, &mut plat)`:
  1. Filtert alle PCI-Geräte mit `class == 0x0C && subclass == 0x03`.
  2. Sortiert strikt nach Controller-Reihenfolge: **`xHCI` (`0x30`) → `EHCI` (`0x20`) → `OHCI` (`0x10`)**!
  3. Weckt jedes unterstützte Gerät per `ensure_pci_power_d0`, mappt dessen `BAR0` über `mm::map_mmio_uc`,
     richtet das Interrupt-Binding über `arch::pci_irq::route_device_irq` ein, initialisiert den
     Host-Controller und enumeriert alle Root-Ports.
  4. Speichert die aktiven Controller-Instanzen + das `UsbBusInventory` im heap-basierten `KernelRuntimeState`
     (für Live-Rescans via `usb --rescan` und als direkte Übergabebasis für M7/M8!).

---

## 5. Verifikation & Abnahmekriterien (Phase 5)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal-usb --features "ehci,xhci,ohci"`):**
   - `ch9::tests::parses_composite_hid_and_mass_storage_descriptors`: Verifiziert
     Device-/Config-/Interface-Parsing an echten Byte-Dumps einer Apple-Internal-Keyboard/Trackpad-Einheit
     (`05AC:025A` / `05AC:0273`), eines Intel-Rate-Matching-Hubs (`8087:0024`) und eines
     USB-3.0-Mass-Storage-Sticks (`08:06:50`) inkl. UTF-16LE-String-Dekodierung.
   - `enum_core::tests::full_ep0_enumeration_assigns_addresses_and_recovers_on_stall`:
     Mock-`UsbHostController` durchläuft die komplette Sequenz für 3 Ports (inkl. `HandedOffToCompanion` auf
     Port 2).
   - `ehci::tests` / `xhci::tests` / `ohci::tests`: Prüfen Alignment-Garantien (`const`-Asserts auf `32 B` /
     `64 B` / `256 B`), TRB-Cycle-Bit-Wraparound am Link-TRB und Companion-PortOwner-Entscheidungslogik.
2. **Feature-Gate- & Clippy-Matrix:**
   - Alle 4 Einzel-/Kombi-Features von `ferrum-hal-usb` sowie alle 4 Kernel-Targets (`a1181`, `a1278`,
     `a1425`, `a1502`) kompilieren mit `-D warnings`.
   - Symbol-Check bestätigt: `kernel.a1502` enthält `0` EHCI/OHCI-Symbole; `kernel.a1181` enthält `0`
     xHCI-Symbole; `ferrum-boot` enthält `0` USB-Symbole.
