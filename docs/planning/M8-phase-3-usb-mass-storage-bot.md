# M8 – Phase 3: USB-Massenspeicher (`storage-usb`: Bulk-Pipes + `BOT 08:06:50` auf `xHCI`, `EHCI`, `OHCI`)

**Master-Plan:** [`M8.md`](M8.md) · **Vorherige Phase:**
[`M8-phase-2-hal-storage-gpt-features.md`](M8-phase-2-hal-storage-gpt-features.md) · **Nächste Phase:**
[`M8-phase-4-sata-ahci-ssd.md`](M8-phase-4-sata-ahci-ssd.md)  
**Ziel-Release:** `v0.8.0` · **Voraussetzungen:** Phase 2 (`BlockDevice`, `ferrum_hal_storage::scsi`), M7
(`ferrum-hal-usb` mit Multi-Tier-Hubs)

---

## 1. Zielsetzung & Motivation

USB-Sticks sind das **gemeinsame Bindeglied aller unterstützten MacBooks** (`A1181` bis `A1502`, später
`A1708`):
- Jedes Test-MacBook bootet von unserem `FERRUMOS`-USB-Stick (und kann an einem zweiten USB-Port einen
  dedizierten Scratch-USB-Stick für echte Sektor-Schreibtests aufnehmen, ohne jemals die interne macOS-SSD
  anzufassen!).
- In Milestone 9 wird das FAT32-Dateisystem direkt auf diesem Pfad Dateien (`WAV`, `FGF`-Fonts, Logs) vom
  USB-Stick lesen und schreiben.

Dafür erweitert Phase 3 `ferrum-hal-usb` hinter dem neuen Cargo-Feature **`storage`** um:
1. **Synchrone Bulk-IN- & Bulk-OUT-Pipes inkl. Endpoint-Halt-Recovery** über alle drei Host-Controller:
   - **`xHCI`** (`A1278`/`A1425` USB-3.0-Gehäuseports, `A1502` alle Ports, QEMU `qemu-xhci`),
   - **`EHCI`** (`A1181` High-Speed-USB-2.0-Ports, `A1278` 2011er Gehäuseports, QEMU `ich9-usb-ehci1` — inkl.
     **`64-Bit AC64` Appendix-B-Deskriptoren**!),
   - **`OHCI`** (`A1181` Full-Speed-Fallback hinter USB-1.1-Ports/Hubs).
2. **USB Mass Storage Bulk-Only Transport (`BOT`, `Class 0x08 / Subclass 0x06 / Protocol 0x50`)** in
   `crates/hal-usb/src/bot.rs` und die `BlockDevice`-Anbindung über `ferrum_hal_storage::scsi`.

---

## 2. Kritische Hardware-Fallen & USB-Stick-Quirks

> [!CAUTION]
> **1. Persistenter `DATA0`/`DATA1`-Toggle über `CBW` → `Data` → `CSW` hinweg!**
> Anders als `EP0`-Control-Transfers (die bei jedem `SETUP`-Token fest mit `DATA0` beginnen) wechseln
> Bulk-Endpoints nach `SET_CONFIGURATION` bei **jedem einzelnen Paket** zwischen `DATA0` und `DATA1` — über
> Transfer-Grenzen hinweg!
> - Ein `READ(10)` von `1` Sektor (`512 B` auf USB 2.0 High-Speed `max_pkt = 512`) empfängt auf `Bulk-IN` **1
>   Datenpaket** (`DATA0`, Toggle steht danach auf `DATA1`) und direkt danach das **`13-Byte CSW` auf
>   demselben `Bulk-IN`-Endpoint** (muss zwingend **`DATA1`** erwarten!).
> - Würde `bulk_transfer` bei jedem Aufruf mit `DATA0` starten, verwirft der Host-Controller das `13-B-CSW`
>   als Toggle-Duplikat und läuft in einen Timeout!
> - **Lösung pro Controller:**
>   - **`xHCI`:** Persistenter Hardware-`Endpoint Context` (`EP Type = 2` Bulk OUT, `EP Type = 6` Bulk IN) mit
>     langlebigem `Transfer Ring` pro geöffneter Bulk-Pipe; nach `CLEAR_FEATURE(ENDPOINT_HALT)` zwingend
>     `Reset Endpoint` + `Set TR Dequeue Pointer` ausführen, damit Host- und Device-Toggle beide wieder
>     synchron bei `DATA0` stehen!
>   - **`EHCI`:** Pro geöffneter Bulk-Pipe speichert der Treiber `toggle_in: bool` / `toggle_out: bool` (oder
>     hält `QH_DTC = 0` im persistenten Pipe-Slot und liest `qh.token & QTD_TOGGLE` nach Transferende zurück);
>     bei `CLEAR_FEATURE(ENDPOINT_HALT)` wird das gespeicherte Toggle-Bit explizit auf `false` (`DATA0`)
>     zurückgesetzt!
>   - **`OHCI`:** Persistenter `OhciEd` in `HcBulkHeadED` mit `TD_T_FROM_ED`, sodass `ed.head_p`
>     (`Bit 1 = toggleCarry`) automatisch mitläuft (Reset auf `0` bei `CLEAR_FEATURE(ENDPOINT_HALT)`).

> [!WARNING]
> **2. Dual-Protocol-USB-3.0-Sticks (`BOT 0x50` vs. `UASP 0x62`) & `GET_MAX_LUN`-Stall:**
> - Moderne USB-3.0-Sticks (z. B. SanDisk Extreme, Samsung BAR, externe NVMe/SATA-Gehäuse) bieten im
>   Configuration-Descriptor oft zwei Alternate Settings für Interface `0`: `AltSetting 0 = 08:06:50 (BOT)`
>   und `AltSetting 1 = 08:06:62 (UASP)` (oder umgekehrt). `ch9.rs` sucht gezielt das Alternate Setting mit
>   **`iface_class == 0x08 && iface_protocol == 0x50` (BOT)**; ist `alternate_setting != 0`, sendet der
>   Treiber nach `SET_CONFIGURATION` explizit `SET_INTERFACE(iface_num, alt_setting)`.
> - Viele einfache USB-Sticks antworten auf den Class-Request `GET_MAX_LUN` (`bmRequestType = 0xA1`,
>   `bRequest = 0xFE`) mit **`STALL`**. Gemäß USB-MSC-BOT-Spec §3.2 ist das **kein Fehler**, sondern
>   signalisiert `max_lun = 0` (`1` LUN).

> [!IMPORTANT]
> **3. Cold-Stick-`UNIT ATTENTION` (`CSW Status = 1`) & `64-KiB`-Transferdeckel:**
> - Direkt nach dem Anstecken / Port-Reset beantworten fast alle echten USB-Sticks das erste `TEST UNIT READY`
>   (oder sogar das erste `READ CAPACITY`) mit `bCSWStatus = 1 (Command Failed)`. Der Treiber **muss**
>   daraufhin sofort `REQUEST SENSE (18 B)` senden: meldet der Stick
>   `Sense Key 0x06 (UNIT ATTENTION, z. B. 0x28 Medium Changed / 0x29 Power On Reset)` oder
>   `0x02 / 0x04 (Logical Unit Becoming Ready)`, wartet der Spinup-Loop kurz (`20..50 ms`, mit
>   `AudioOutput::pump` + `BootScreenRenderer::tick`!) und wiederholt bis zu `6×`.
> - Einzelne SCSI-Transfers werden auf **`max_transfer_blocks = 128` (`64 KiB` bei `512 B`, bzw. `16` Blöcke
>   bei `4 KiB`)** begrenzt: Das passt auf `EHCI` (inkl. `64-Bit AC64 buffer_hi[5]`) bequem in eine kleine
>   qTD-Kette (`4 × 16 KiB`) und verhindert Firmware-Hänger auf günstigen USB-Stick-Controllern.
> - **`64-Byte`-Cacheline-Trennung:** `CBW` (`31 B`, Offset `0x000`) und `CSW` (`13 B`, Offset `0x040`) liegen
>   in getrennten `64-Byte`-Cachelines der DMA-Steuerseite!

---

## 3. USB-BOT- & SCSI-Protokollablauf

```mermaid
flowchart TD
    ENUM["ch9::find_mass_storage_bot_interface\nClass 0x08, Subclass 0x06/0x05/0x02, Proto 0x50\nBulk-IN EP + Bulk-OUT EP (+ opt. SET_INTERFACE)"] --> OPEN["hc.open_bulk_endpoints(Bulk-OUT, Bulk-IN)\nGET_MAX_LUN (STALL => max_lun = 0)"]
    OPEN --> SPIN["SCSI-Bring-up (LUN 0)\n1. INQUIRY (36 B -> Vendor/Product/Removable)\n2. TEST UNIT READY + REQUEST SENSE Loop (<= 6x)\n3. READ CAPACITY(10) (bei 0xFFFFFFFF -> CAP(16))"]
    SPIN --> IO["BOT Command Engine (<= 64 KiB pro Schritt)\n1. Bulk-OUT: 31-B CBW ('USBC', tag++)\n2. Optional Data-Stage (Bulk-IN / Bulk-OUT)\n   Bei STALL -> clear_bulk_halt(ep) -> weiter zu CSW!\n3. Bulk-IN: 13-B CSW ('USBS', tag-Match)\n   Status 0 => OK | Status 1 => REQUEST SENSE\n   Status 2 (Phase Error) => Reset Recovery (§5.3.4)"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Deskriptor-Parser & Host-Controller-Trait (`crates/hal-usb/{Cargo.toml,src/{lib.rs,ch9.rs}}`)

#### [MODIFY] [`crates/hal-usb/Cargo.toml`](../../crates/hal-usb/Cargo.toml)
- Ergänzt Feature `storage = []`.

#### [MODIFY] [`crates/hal-usb/src/ch9.rs`](../../crates/hal-usb/src/ch9.rs)
- Erweitert `UsbEndpointInfo` um `pub ss_max_burst: u8` (aus USB-3.0 SuperSpeed Endpoint Companion Descriptor
  `0x30`, Byte `2`, `0..=15` — wichtig für `xHCI` `Endpoint Context.Max Burst Size` auf
  SuperSpeed-USB-3.0-Sticks!).
- Erweitert `UsbInterfaceInfo` um:
  - `pub bulk_in_ep: Option<UsbEndpointInfo>`
  - `pub bulk_out_ep: Option<UsbEndpointInfo>`
- Parst für `Class 0x08` auch `bAlternateSetting != 0`-Interfaces, falls `AltSetting 0` `UASP (0x62)` ist und
  `AltSetting 1` `BOT (0x50)` bereitstellt, und bietet
  `UsbConfigSummary::find_mass_storage_bot_interface(&self) -> Option<UsbInterfaceInfo>`.
- Ergänzt `SetupPacket::set_interface(iface_num: u8, alt_setting: u8)`,
  `SetupPacket::clear_endpoint_halt(ep_addr: u8)`, `SetupPacket::msc_get_max_lun(iface_num: u8)`
  (`0xA1, 0xFE`) und `SetupPacket::msc_bulk_only_reset(iface_num: u8)` (`0x21, 0xFF`).

#### [MODIFY] [`crates/hal-usb/src/lib.rs`](../../crates/hal-usb/src/lib.rs)
- Ergänzt hinter `#[cfg(feature = "storage")]` (`MAX_BULK_DEVICES_PER_HC = 4`):
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct UsbBulkPairHandle(pub u8);

  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct UsbBulkPairConfig {
      pub dev_addr: u8,
      pub route: UsbRouteInfo,
      pub speed: UsbSpeed,
      pub in_ep_num: u8,
      pub in_max_packet: u16,
      pub in_max_burst: u8,
      pub out_ep_num: u8,
      pub out_max_packet: u16,
      pub out_max_burst: u8,
  }
  ```
- Neue Methoden auf `UsbHostController` (mit Default `Err(UsbError::Unsupported)`):
  - `open_bulk_pair(&mut self, cfg: UsbBulkPairConfig, plat: &mut dyn HalPlatform) -> Result<UsbBulkPairHandle, UsbError>`
  - `bulk_transfer(&mut self, pair: UsbBulkPairHandle, direction_in: bool, buf_phys: u64, len: usize, timeout_ms: u32, plat: &mut dyn HalPlatform) -> Result<usize, UsbError>`
    *(arbeitet direkt auf physischen DMA-Seiten `ZoneDma32`, `0` unnötige Kopien bei Block-DMA!)*
  - `clear_bulk_halt(&mut self, pair: UsbBulkPairHandle, direction_in: bool, max_packet0: u16, plat: &mut dyn HalPlatform) -> Result<(), UsbError>`
  - `close_bulk_pair(&mut self, pair: UsbBulkPairHandle, plat: &mut dyn HalPlatform)`

---

### 4.2 Bulk-Pipes in `xhci.rs`, `ehci.rs` und `ohci.rs`

#### [MODIFY] [`crates/hal-usb/src/xhci.rs`](../../crates/hal-usb/src/xhci.rs) (`#[cfg(feature = "storage")]`)
- `open_bulk_pair`: Alloziert eine `4-KiB`-DMA-Seite für die beiden `Transfer Rings` (`OUT` + `IN`, je
  `64 TRBs = 1.024 B` inkl. `Link TRB` mit `Toggle Cycle`!), programmiert `Endpoint Context[2*out_ep]`
  (`EP Type = 2` Bulk OUT, `CErr = 3`, `Max Packet = out_max_packet`, `Max Burst = out_max_burst`) und
  `Endpoint Context[2*in_ep + 1]` (`EP Type = 6` Bulk IN) per `Configure Endpoint` Command.
- `bulk_transfer`: Teilt `[buf_phys, buf_phys + len)` an `64-KiB`-Grenzen in `1..=4` gekettete `Normal TRBs`
  (`TRB_CHAIN` auf allen außer dem letzten, `TRB_IOC | TRB_ISP` auf dem letzten TRB), läutet Doorbell `dci`
  und wartet auf das `Transfer Event` (`CC_SUCCESS` / `CC_SHORT_PACKET` → `len - residual`; `CC_STALL_ERROR` →
  `Err(UsbError::Stall)`).
- `clear_bulk_halt`: Sendet xHCI `Reset Endpoint Command` (`TRB Type 14`, `TSP = 0`), setzt den Ring per
  `Set TR Dequeue Pointer Command` (`TRB Type 16`, `DCS = 1`) auf den aktuellen Enqueue-Slot zurück und sendet
  `SetupPacket::clear_endpoint_halt(ep_addr)` auf `EP0`.

#### [MODIFY] [`crates/hal-usb/src/ehci.rs`](../../crates/hal-usb/src/ehci.rs) (`#[cfg(feature = "storage")]`)
- Hält bis zu `4` `EhciBulkPairSlot`s mit explizitem `in_toggle: bool` und `out_toggle: bool`
  (`false = DATA0`).
- `bulk_transfer`: Baut in der Async-DMA-Seite den `128-B`-`EhciQh` (`QH_DTC = 1` + bis zu `5` verkettete
  `64-B`-`EhciQtd`s mit `64-Bit AC64 buffer_hi[5]`, je bis zu `16..20 KiB` Payload → deckt `64 KiB` in einem
  einzigen Async-Doorbell-Lauf ab!). Berechnet aus der Paketanzahl (`ceil(actual_len / max_pkt)`, bei `0 B` =
  `0`) bzw. aus dem finalen `qh.token & QTD_TOGGLE` deterministisch den Folgezustand von `in_toggle` /
  `out_toggle`.
- `clear_bulk_halt`: Sendet `SetupPacket::clear_endpoint_halt(ep_addr)` und setzt `in_toggle` bzw.
  `out_toggle` auf `false` (`DATA0`).

#### [MODIFY] [`crates/hal-usb/src/ohci.rs`](../../crates/hal-usb/src/ohci.rs) (`#[cfg(feature = "storage")]`)
- Unterstützt `open_bulk_pair` & `bulk_transfer` (in `4-KiB`-TD-Schritten über `HcBulkHeadED` + `CMD_BLF` +
  `CTRL_BLE`) für Full-Speed-Sticks am `A1181`.

---

### 4.3 BOT-Engine (`crates/hal-usb/src/bot.rs`)

#### [NEW] `crates/hal-usb/src/bot.rs` (`#[cfg(feature = "storage")]`)
- `#[repr(C, packed)] pub struct CommandBlockWrapper` (`31 Bytes`, Signatur `0x4342_5355`, `tag`,
  `data_transfer_length`, `flags`, `lun`, `cb_length`, `cb: [u8; 16]`) + `const`-Size-Assert.
- `#[repr(C, packed)] pub struct CommandStatusWrapper` (`13 Bytes`, Signatur `0x5342_5355`, `tag`,
  `data_residue`, `status`) + `const`-Size-Assert.
- Implementiert die vollständige USB-MSC-BOT-Zustandsmaschine inkl. `FirstBotError`-Freeze (`step`,
  `csw_status`, `usb_err`, `sense_packed`) vor jedem Retry.

---

## 5. Verifikation & Abnahmekriterien (Phase 3)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal-usb --features "ehci,xhci,ohci,storage"`):**
   - `bot::tests::cbw_and_csw_wire_layout_and_endianness`: Prüft exakt `31 B` / `13 B`, Signaturen
     `USBC`/`USBS` und Tag-Abgleich.
   - `bot::tests::recovers_from_data_in_stall_via_clear_halt_and_reads_csw`: Simuliert im Mock-HC einen
     `STALL` während `Data-IN`, verifiziert `clear_bulk_halt(IN)` und anschließendes Lesen von
     `CSW (Status = 1)` + `REQUEST SENSE`.
   - `bot::tests::performs_reset_recovery_on_phase_error_status_2`: Prüft
     `Bulk-Only Mass Storage Reset (0xFF)` → `ClearHalt(IN)` → `ClearHalt(OUT)`.
   - `ch9::tests::selects_bot_alt_setting_over_uasp_on_usb3_stick`: Prüft ein USB-3.0-Dual-Interface
     (`Alt 0 = UASP 0x62`, `Alt 1 = BOT 0x50` + SuperSpeed Companion `bMaxBurst = 3`).
   - `ehci::tests::advances_bulk_data_toggle_correctly_across_odd_and_even_packet_transfers`: Prüft `512 B`
     (`1` Paket → Toggle kippt `0 -> 1`) + `13 B CSW` (`1` Paket mit Toggle `1 -> 0`).
2. **Clippy & Feature-Gate:**
   - `ferrum-hal-usb` kompiliert sowohl ohne als auch mit `storage` unter `-D warnings`.
