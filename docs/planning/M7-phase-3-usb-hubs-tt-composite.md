# M7 – Phase 3: Multi-Tier-USB-Hub-Treiber (`Class 0x09`), Transaction-Translator-Routing & Composite-Deskriptoren

**Master-Plan:** [`M7.md`](M7.md) · **Vorherige Phase:**
[`M7-phase-2-coop-scheduler-esc-chirp.md`](M7-phase-2-coop-scheduler-esc-chirp.md) ·
**Nächste Phase:** [`M7-phase-4-usb-interrupt-hid-keyboard.md`](M7-phase-4-usb-interrupt-hid-keyboard.md)  
**Ziel-Release:** `v0.7.0` · **Voraussetzungen:** M6 (`ferrum-hal-usb` mit `xHCI`/`EHCI`/`OHCI` &
Root-Port-`EP0`-Enumeration)

---

## 1. Zielsetzung & Motivation

In Milestone 6 enumerierte `ferrum-hal-usb` ausschließlich Geräte, die **unmittelbar an einem Root-Hub-Port**
stecken, und las aus dem
Configuration-Descriptor lediglich das **erste Interface (`Interface 0`)** ohne dessen Endpoint-Deskriptoren
und ohne `SET_CONFIGURATION`.

Für echte MacBook-Hardware (insbesondere das Primärziel **`A1278`** sowie **`A1425`**) reicht das für
Tastatureingaben nicht aus, weil die interne
Apple-Tastatur gleich **drei** strukturelle USB-Eigenschaften vereint:

1. **Mehrstufige interne Hub-Kaskade (`Depth 2..3`):**
   Auf `A1278` (`MacBookPro8,1` / `9,2`) und `A1425` (`MacBookPro10,2`) hängt am `EHCI`-Root-Port 1 zuerst der
   **Intel Rate-Matching-Hub (`8087:0024`,
   High-Speed)**, dahinter an einem Downstream-Port der interne **SMSC USB-2.0-Hub (`0424:2513`,
   High-Speed)**, und erst an dessen Downstream-Ports
   hängen `Apple Internal Keyboard / Trackpad` (**Full-Speed, `12 Mbit/s`**) sowie der
   `BRCM20702`-Bluetooth-Hub (`0A5C:4500`, Full-Speed).
2. **High-Speed-zu-Full/Low-Speed-Übergang (Transaction Translator / Split Transactions):**
   Da der Root-Port zwischen `EHCI` und `8087:0024` mit `480 Mbit/s` (`High-Speed`) läuft, spricht `EHCI` die
   `12-Mbit/s`-Tastatur hinter dem SMSC-Hub
   über **USB-2.0-Split-Transactions** an (`HubAddr` + `PortNumber` des zuständigen High-Speed-Parent-Hubs im
   `EhciQh`). Analog benötigt `xHCI` für
   Geräte hinter externen USB-2.0/3.0-Hubs den **20-Bit-`Route String`**, den Hub-Context (`Hub = 1`,
   `Number of Ports`, `TTT`) sowie bei
   FS/LS-Geräten hinter HS-Hubs **`Parent Hub Slot ID` + `Parent Port Number`**.
3. **Composite-USB-Geräte mit mehreren Interfaces & Endpoints:**
   Sowohl interne Apple-Tastatur-/Trackpad-Einheiten (`05AC:0237`, `05AC:0253`, `05AC:025A`, `05AC:0273`) als
   auch viele externe USB-Tastaturen mit
   Multimedia-/Maus-Funktionen exponieren `2..4` Interfaces. Wir müssen alle Interfaces samt ihren
   `Interrupt-IN`-Endpoint-Deskriptoren erfassen und
   das Gerät verbindlich per `SET_CONFIGURATION(bConfigurationValue)` aktivieren.

---

## 2. Kritische Hardware-Quirks & Stack-Invarianten

> [!CAUTION]
> **1. USB 2.0 §11.14 Transaction-Translator-Vererbungsregel bei Hub-Kaskaden:**
> Hängt ein `Full-Speed`- oder `Low-Speed`-Gerät hinter mehreren Hubs, ist der zuständige Transaction
> Translator (`TT`) **immer der unterste
> `High-Speed`-Hub in der Kette** — zusammen mit dem **Downstream-Port genau dieses High-Speed-Hubs**, über
> den der Pfad in die
> `Full-/Low-Speed`-Domäne wechselt:
> - **Fall A (`EHCI [HS] -> Hub1 8087:0024 [HS], P3 -> Hub2 0424:2513 [HS], P2 -> Apple Keyboard [FS]`):**
>   Der Geschwindigkeitswechsel `HS -> FS` findet an `Hub2`, Port `2` statt → `tt_hub_addr = Hub2.addr`,
>   `tt_port = 2`.
> - **Fall B (`... -> Hub2 0424:2513 [HS], P1 -> Hub3 0A5C:4500 [FS], P1 -> HID-ProxyKeyboard [FS/LS]`):**
>   Der Geschwindigkeitswechsel `HS -> FS` fand bereits an `Hub2`, Port `1` statt! `Hub3` ist selbst nur ein
>   Full-Speed-Hub ohne eigenen TT → `Hub3`
>   **vererbt** `tt_hub_addr = Hub2.addr` und `tt_port = 1` unverändert an alle seine Downstream-Kinder!

> [!WARNING]
> **2. Keine rekursive Hub-Traversierung auf dem `16-KiB`-Kernel-Stack!**
> Eine rekursive Funktion `enumerate_hub(...) -> enumerate_port(...) -> enumerate_hub(...)` würde ihre lokalen
> Deskriptor-Puffer (`[u8; 255]`
> Config-Buffer, `[u8; 66]` String-Buffer) mit jeder Hub-Ebene vervielfachen und das `2.048-B`-Funktions- bzw.
> `16-KiB`-Gesamt-Stack-Budget gefährden.
> - **Invariante:** `enum_core.rs` arbeitet **strikt iterativ (Breitensuche / BFS)** über die bereits im
>   Heap-allozierten `UsbBusInventory::devices`!
>   Jeder neu gefundene Hub mit `depth < MAX_HUB_DEPTH` (`4`) wird einfach als normaler Eintrag in
>   `UsbBusInventory` abgelegt; eine äußere Schleife
>   expandiert nacheinander alle noch nicht besuchten `Hub`-Einträge im Inventar mit konstantem Stack-Frame
>   (`< 1.200 B`).

> [!IMPORTANT]
> **3. Multi-TT vs. Single-TT Modus (`bDeviceProtocol` bei `High-Speed`-Hubs):**
> - Meldet ein High-Speed-Hub `device_class == 0x09 && device_protocol == 2` (Multi-TT Capable), startet er
>   nach `SET_CONFIGURATION` standardmäßig
>   trotzdem in **Alternate Setting `0` (Single-TT-Modus, kompatibel mit `MTT = 0`)**!
> - Solange wir kein explizites `SET_INTERFACE(0, 1)` senden, bleibt der Hub deterministisch im
>   **Single-TT-Modus** (`tt_multi = false`,
>   `QH.Mult = 1`, `xHCI Slot.MTT = 0`). Das vermeidet auf Intel-RMH- und SMSC-Hubs subtile
>   `MTT`-Mismatch-Hänger zwischen Hub und Host-Controller!

---

## 3. Hub-Enumerations- & Routing-Pipeline

```mermaid
flowchart TD
    ROOT["1. Root-Port-Scan (Depth 0)\nroute_string = 0, tt = None"] --> EP0["enumerate_device_at_route(hc, route, speed)\nGET_DESC(8) -> SET_ADDR/Slot -> GET_DESC(18)\n-> GET_CONFIG(Interfaces 0..4 + Endpoints)\n-> SET_CONFIGURATION(cfg_val) -> Strings"]
    EP0 --> INV["UsbBusInventory::devices[idx]\n(im Heap, bis zu 32 Geräte pro HC)"]
    INV --> BFS{"Unexpandierter Hub in\ndevices[] mit depth < 4?"}
    BFS -->|"Ja: hub_dev"| HUBINIT["hub::init_and_scan_hub_ports(hc, hub_dev)\n1. xHCI: configure_hub(ports, ttt)\n2. GET_HUB_DESCRIPTOR (0x29 / 0x2A)\n3. SET_PORT_FEATURE(PORT_POWER) + PwrOn2PwrGood\n4. Für Port 1..N mit CCS=1: PORT_RESET -> child_speed"]
    HUBINIT --> CHILD_ROUTE["UsbRouteInfo::append_hop(hub_dev, hub_port, child_speed)\n- route_string |= (port.min(15)) << (4 * depth)\n- Falls hub==HS && child in {FS,LS} && tt==0:\n  tt_hub_addr = hub.addr, tt_port = hub_port"]
    CHILD_ROUTE --> EP0
    BFS -->|"Nein"| DONE["Fertiges Multi-Tier-Inventar\n(inkl. HID-Interfaces & Interrupt-IN-EPs für Phase 4)"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Erweiterte Routing-, Interface- & Endpoint-Typen (`crates/hal-usb/src/{lib.rs,ch9.rs}`)

#### [MODIFY] [`crates/hal-usb/src/lib.rs`](../../crates/hal-usb/src/lib.rs)
- Führt `MAX_HUB_DEPTH: u8 = 4` und `UsbRouteInfo` (`12 Bytes`, `Copy`) ein:
  ```rust
  /// Vollständiger physischer Pfad vom Host-Controller bis zu einem USB-Gerät.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
  pub struct UsbRouteInfo {
      /// 1-basierter Root-Hub-Port am Host-Controller.
      pub root_port: u8,
      /// Hub-Tiefe (`0` = direkt am Root-Port, `1..=4` = hinter `depth` Hubs).
      pub depth: u8,
      /// 20-Bit-xHCI-Route-String (`4 Bit` pro Hub-Tier `0..=4`, Ports `> 15` auf `15` geclampt).
      pub route_string: u32,
      /// USB-Adresse des unmittelbaren Eltern-Hubs (`0` bei Root-Port).
      pub parent_hub_addr: u8,
      /// 1-basierter Downstream-Port am unmittelbaren Eltern-Hub (`0` bei Root-Port).
      pub parent_hub_port: u8,
      /// USB-Adresse des zuständigen High-Speed-Transaction-Translator-Hubs (`0` = kein Split nötig).
      pub tt_hub_addr: u8,
      /// Hardware-Slot-ID (für xHCI) des zuständigen High-Speed-TT-Hubs (`0` = keiner).
      pub tt_hub_slot: u8,
      /// 1-basierter Downstream-Port am zuständigen High-Speed-TT-Hub (`0` = keiner).
      pub tt_port: u8,
  }
  ```
  - Mit reiner `const`-Methode
    `pub const fn child_route(self, parent_addr: u8, parent_slot: u8, parent_speed: UsbSpeed, hub_port: u8, child_speed: UsbSpeed) -> Option<Self>`
    (implementiert exakt die USB-2.0-§11.14-TT-Vererbung und den 20-Bit-`route_string`!).
- Erweitert `UsbHostController` abwärtskompatibel (bestehende `port`-Methoden delegieren auf
  `UsbRouteInfo::from_root_port(port)`):
  - `assign_hardware_address_routed(&mut self, route: UsbRouteInfo, speed: UsbSpeed, desired_addr: u8, max_packet0: u16, plat: &mut dyn HalPlatform) -> Result<Option<u8>, UsbError>`
  - `configure_hub(&mut self, dev_addr: u8, num_ports: u8, tt_think_time: u8, plat: &mut dyn HalPlatform) -> Result<(), UsbError>`
    (Default `Ok(())`
    für `EHCI`/`OHCI`; aktualisiert in `xHCI` den `Slot Context` mit `Hub = 1`, `Number of Ports` und `TTT`!).
  - `control_transfer_routed(&mut self, route: UsbRouteInfo, dev_addr: u8, speed: UsbSpeed, max_packet0: u16, setup: SetupPacket, data: &mut [u8], direction_in: bool, plat: &mut dyn HalPlatform) -> Result<usize, UsbError>`

#### [MODIFY] [`crates/hal-usb/src/ch9.rs`](../../crates/hal-usb/src/ch9.rs)
- Ergänzt Endpoint- und Multi-Interface-Parsing (`0` Heap-Allokationen):
  ```rust
  pub const MAX_PARSED_INTERFACES: usize = 4;
  pub const EP_ATTR_TYPE_MASK: u8 = 0x03;
  pub const EP_ATTR_INTERRUPT: u8 = 0x03;
  pub const EP_ATTR_BULK: u8 = 0x02;

  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
  pub struct UsbEndpointInfo {
      /// `bEndpointAddress` (Bit 7 = `1` für `IN`, Bits `3:0` = Endpoint-Nummer `1..=15`).
      pub address: u8,
      /// `bmAttributes` (`Bits 1:0`: `2` = Bulk, `3` = Interrupt).
      pub attributes: u8,
      /// Reine Paketgröße (`wMaxPacketSize & 0x07FF`).
      pub max_packet_size: u16,
      /// `bInterval` (Rohwert aus dem Endpoint-Descriptor).
      pub interval: u8,
  }

  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct UsbInterfaceInfo {
      pub interface_number: u8,
      pub alternate_setting: u8,
      pub num_endpoints: u8,
      pub iface_class: u8,
      pub iface_subclass: u8,
      pub iface_protocol: u8,
      pub class_kind: InterfaceClass,
      /// Erster gefundener `Interrupt-IN`-Endpoint dieses Interfaces (`Some` bei HID/Hub).
      pub interrupt_in_ep: Option<UsbEndpointInfo>,
  }
  ```
- `UsbConfigSummary` speichert nun `pub interfaces: [UsbInterfaceInfo; MAX_PARSED_INTERFACES]` und
  `pub interface_count: u8` (nur
  `bAlternateSetting == 0`-Standardinterfaces), behält die bisherigen Top-Level-Felder (`class_kind`,
  `iface_class`, …) kompatibel bei und bietet
  `pub fn find_hid_keyboard_interface(&self, vendor_id: u16) -> Option<UsbInterfaceInfo>`:
  - Findet `InterfaceClass::HidKeyboard` (`03:01:01`) auf **beliebigem** Interface `0..interface_count`
    (entscheidend für Composite-Apple-Keyboards!).
- Ergänzt Hub-Class-Setup-Helfer (`SetupPacket::get_hub_descriptor`, `get_hub_port_status`,
  `set_hub_port_feature`, `clear_hub_port_feature`).

---

### 4.2 Neuer Hub-Treiber & Iterativer BFS-Enumerator (`crates/hal-usb/src/{hub.rs,enum_core.rs}`)

#### [NEW] `crates/hal-usb/src/hub.rs`
- Parst sowohl USB-2.0-Hub-Deskriptoren (`bDescriptorType == 0x29`: `bNbrPorts`, `wHubCharacteristics` inkl.
  `TT Think Time` Bits `6:5`,
  `bPwrOn2PwrGood`) als auch USB-3.0-SuperSpeed-Hub-Deskriptoren (`bDescriptorType == 0x2A`, inkl.
  `SET_HUB_DEPTH` `bRequest = 0x0C` mit
  `wValue = route.depth as u16` für SuperSpeed-Hubs!).
- `pub struct HubPortResetOutcome { pub port: u8, pub speed: UsbSpeed }`
- `pub fn init_hub_and_power_ports(...) -> Result<UsbHubDescriptor, UsbError>`:
  1. Liest den Hub-Descriptor (`0x2A` bei `UsbSpeed::Super`, sonst `0x29` mit Fallback auf `0x29`).
  2. Ruft `hc.configure_hub(hub_addr, desc.num_ports.min(15), desc.tt_think_time, plat)?` auf.
  3. Falls `speed == UsbSpeed::Super`: Sendet `SET_HUB_DEPTH(route.depth)`.
  4. Schaltet auf allen Ports `1..=num_ports` `PORT_POWER` (`Feature 8`) ein und wartet einmalig
     `(desc.power_on_to_good_2ms as u64 * 2_000).max(20_000)` µs (ein einziger Sammel-Wait für alle Ports
     statt `N ×` seriell — hält die Bootzeit
     kurz!).
- `pub fn reset_hub_port_if_connected(...) -> Result<Option<UsbSpeed>, UsbError>`:
  - Liest `GET_PORT_STATUS(port)` (`4 B`). Ist `PORT_CONNECTION` (`Bit 0`) `0`, sofort `Ok(None)` (`0 µs`
    Stall!).
  - Sendet `SET_PORT_FEATURE(PORT_RESET = 4)`, pollt bis `PORT_RESET == 0` / `C_PORT_RESET == 1` (Timeout
    `100 ms`), löscht `C_PORT_RESET`
    (`Feature 20`) + `C_PORT_CONNECTION` (`Feature 16`), wartet `10 ms` Recovery und dekodiert `UsbSpeed`
    (`Super` bei SS-Hub, sonst `Bit 9` → `Low`,
    `Bit 10` → `High`, sonst `Full`).

#### [MODIFY] [`crates/hal-usb/src/enum_core.rs`](../../crates/hal-usb/src/enum_core.rs)
- Erweitert `UsbDeviceSummary` um `pub route: UsbRouteInfo`,
  `pub interfaces: [UsbInterfaceInfo; MAX_PARSED_INTERFACES]`, `pub interface_count: u8`
  und `pub hub_ports: u8`.
- **Verbindliches `SET_CONFIGURATION`:** Nach dem Lesen von Config- und String-Deskriptoren sendet
  `enumerate_device_at_route` bei
  `summary.config_value != 0` immer `SetupPacket::set_configuration(summary.config_value)` + `2 ms`
  Settle-Zeit.
- **Iterative Multi-Tier-BFS in `enumerate_root_ports_into`:**
  1. Enumeriert wie bisher alle verbundenen Root-Ports (`depth = 0`, `UsbRouteInfo::from_root_port(port)`).
  2. Läuft anschließend mit einem Index `scan_idx = 0..` über `inv.devices`:
     - Ist `inv.devices[scan_idx]` ein Hub (`device_class == 0x09 || iface_class == InterfaceClass::Hub`) und
       `route.depth < MAX_HUB_DEPTH` (`4`) und
       `inv.count < MAX_USB_DEVICES` (`32`):
     - Kopiert das `12-B`-`hub_route` & `hub_addr`/`hub_speed`, ruft `hub::init_hub_and_power_ports(...)` auf,
       speichert `hub_ports = desc.num_ports`
       und enumeriert jeden verbundenen Hub-Port `1..=desc.num_ports.min(15)` direkt ans Ende von
       `inv.devices`!

---

### 4.3 Controller-Anpassungen für Split-Transactions & Hub-Slots (`ehci.rs`, `xhci.rs`, `ohci.rs`)

#### [MODIFY] [`crates/hal-usb/src/ehci.rs`](../../crates/hal-usb/src/ehci.rs)
- Erweitert den QH-Aufbau in `control_transfer_routed`:
  - `eps_bits`: `UsbSpeed::High => QH_EPS_HIGH`, `UsbSpeed::Full => QH_EPS_FULL`,
    `UsbSpeed::Low => QH_EPS_LOW`.
  - Ist `speed != UsbSpeed::High`:
    - `ep_chars |= QH_CONTROL_EP` (`Bit 27`, Pflicht laut EHCI-Spec §3.6.1 für Non-High-Speed Control
      Endpoints!).
    - `ep_caps |= ((route.tt_hub_addr as u32 & 0x7F) << 16) | ((route.tt_port as u32 & 0x7F) << 23)`!

#### [MODIFY] [`crates/hal-usb/src/xhci.rs`](../../crates/hal-usb/src/xhci.rs)
- `assign_hardware_address_routed`:
  - Schreibt in `Slot Context`:
    - `DWord 0`: `(route.route_string & 0xF_FFFF) | (speed_id << 20) | (1 << 27)` (`Context Entries = 1`),
    - `DWord 1`: `(route.root_port as u32) << 16`,
    - `DWord 2`: falls `route.tt_hub_slot != 0 && matches!(speed, UsbSpeed::Full | UsbSpeed::Low)`:
      `(route.tt_hub_slot as u32) | ((route.tt_port as u32) << 8)`.
- `configure_hub`:
  - Aktualisiert den `Input Slot Context` des Hubs (`DWord 0 |= 1 << 26` [`Hub = 1`], `DWord 1 |= (num_ports
    as u32) << 24`, `DWord 2 |=
    ((tt_think_time as u32) & 0x3) << 16`) und sendet einen **`Configure
    Endpoint` Command TRB** (`TRB_TYPE_CONFIGURE_ENDPOINT = 12`, `Add Context
    Flags = 1 << 0 )!

#### [MODIFY] [`crates/hal-usb/src/ohci.rs`](../../crates/hal-usb/src/ohci.rs)
- Implementiert `control_transfer_routed` über die bereits vorhandene `dev_addr`- und
  `low_speed = (speed == UsbSpeed::Low)`-Logik (`OHCI` arbeitet
  nativ auf `12 Mbit/s` / `1.5 Mbit/s` ohne Split-Translator; FS-Hubs leiten Pakete anhand von `dev_addr`
  transparent weiter und schalten für LS-Ports
  automatisch die Präambel `PRE` ein, sobald `ED_LOW_SPEED` gesetzt ist!).

---

## 5. Verifikation & Abnahmekriterien (Phase 3)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal-usb --features "ehci,xhci,ohci"`):**
   - `route_tests::inherits_high_speed_tt_across_downstream_full_speed_hub`: Verifiziert exakt die
     `A1278`-Kaskade
     (`Root P1 [HS] -> Hub1 Addr 1 [HS], P3 -> Hub2 Addr 2 [HS], P2 -> Hub3 Addr 3 [FS], P4 -> Keyboard [FS]`):
     - `Keyboard.route.route_string == 0x0423` (Tier 1 = `3`, Tier 2 = `2`, Tier 3 = `4`),
     - `Keyboard.route.tt_hub_addr == 2` (`Hub2` SMSC, **nicht** `Hub3` FS-Hub und **nicht** `Hub1`!),
       `Keyboard.route.tt_port == 2`.
   - `ch9::tests::parses_multi_interface_apple_composite_device_and_endpoints`: Prüft an einem vollständigen
     `Apple Internal Keyboard / Trackpad`-Config-Blob (`3` Interfaces: Management, HID Boot Keyboard `EP 0x81`
     `8 B` `8 ms`, HID Trackpad `EP 0x82`
     `64 B` `2 ms`), dass `find_hid_keyboard_interface` zuverlässig Interface `1` samt `EP 0x81` extrahiert.
   - `enum_core::tests::bfs_enumerates_3_tier_hub_tree_without_recursion`: Simuliert im `MockHc` einen
     2-stufigen Hub-Baum mit 2 Endgeräten dahinter
     und prüft `SET_CONFIGURATION`, `PORT_POWER`, `PORT_RESET` und vollständige `UsbRouteInfo` auf allen 4
     Einträgen.
   - `ehci::tests::builds_split_transaction_qh_for_full_speed_behind_hs_hub`: Prüft Bit-genau `QH_EPS_FULL`,
     `QH_CONTROL_EP`, `HubAddr` (`Bits 22:16`)
     und `PortNumber` (`Bits 29:23`).
2. **Stack-Budget & Clippy:**
   - Alle 4 Feature-Kombinationen von `ferrum-hal-usb` kompilieren mit `-D warnings`; `check-stack-sizes.py`
     bestätigt, dass
     `enumerate_root_ports_into` unter `1.500 B` Stack-Frame bleibt.
