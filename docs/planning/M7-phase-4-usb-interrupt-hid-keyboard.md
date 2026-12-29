# M7 – Phase 4: Nicht-blockierende `Interrupt-IN`-Pipes (`xHCI`/`EHCI`/`OHCI`) & HID-Boot-Keyboard-Treiber

**Master-Plan:** [`M7.md`](M7.md) · **Vorherige Phase:**
[`M7-phase-3-usb-hubs-tt-composite.md`](M7-phase-3-usb-hubs-tt-composite.md) · **Nächste
Phase:** [`M7-phase-5-keymap-de-repeat-queue.md`](M7-phase-5-keymap-de-repeat-queue.md)  
**Ziel-Release:** `v0.7.0` · **Voraussetzungen:** Phase 3 abgeschlossen (`UsbRouteInfo`, Multi-Tier-Hubs,
Composite-`UsbEndpointInfo`,
`SET_CONFIGURATION`)

---

## 1. Zielsetzung & Motivation

Bisher unterstützt `ferrum-hal-usb` ausschließlich synchrone `Control`-Transfers auf `Endpoint 0` (`EP0`).
USB-HID-Tastaturen liefern ihre
Tastenberichte jedoch asynchron über einen unidirektionalen **`Interrupt-IN`-Endpoint** (typischerweise
`EP 0x81`, `8 Bytes` Paketgröße im
Boot-Protokoll, `bInterval = 8..10 ms`).

Phase 4 rüstet alle drei Host-Controller (`xHCI`, `EHCI`, `OHCI`) mit einer **einheitlichen, strikt
nicht-blockierenden
`Interrupt-IN`-Pipe-Schnittstelle** aus und setzt darauf den hardwarenahen **USB-HID-Boot-Keyboard-Treiber
(`crates/hal-usb/src/hid.rs`)** auf:

1. **Einheitliche `Interrupt-IN`-Pipes über alle 4 MacBook-Zielmodelle:**
   - `xHCI` (`A1278` extern, `A1425` extern, `A1502` intern + extern, QEMU),
   - `EHCI` inkl. **Periodic-Split-Interrupt-Schedule** (`S-mask` / `C-mask`) für Full-/Low-Speed-Tastaturen
     hinter dem Intel Rate-Matching-Hub /
     SMSC-Hub (`A1278` & `A1425` intern!, externe Hubs am `A1181`),
   - `OHCI` über `OhciHcca::interrupt_table` (`A1181` `MacBook5,2` intern + extern).
2. **HID-Boot-Protokoll-Treiber (`03:01:01`):**
   - Konfiguriert jede erkannte Tastatur deterministisch in das 8-Byte-Boot-Protokoll (`SET_PROTOCOL(0)`),
     deaktiviert redundantes
     Hardware-Auto-Repeat zugunsten unseres präzisen Kernel-Timers (`SET_IDLE(0)`), steuert Status-LEDs
     (`CapsLock`) via `SET_REPORT` und übersetzt
     8-Byte-Reports fehlerfrei (inkl. `6KRO`-Phantom-Schutz) in diskrete Press-/Release-Kanten.

---

## 2. Kritische Hardware- & Echtzeit-Invarianten

> [!CAUTION]
> **1. Strikt nicht-blockierendes `poll_interrupt_in` (`0 µs` Busy-Wait bei `NAK`!):**
> Solange der Benutzer keine Taste drückt, beantwortet eine USB-Tastatur jeden periodischen `IN`-Token des
> Host-Controllers mit **`NAK`**.
> - Im Gegensatz zu `EP0`-Control-Transfers darf `poll_interrupt_in` **niemals** in einer `stall_us`-Schleife
>   auf Daten warten, da sonst der
>   `120-Hz`-HUD-Loop (`8.333 µs` Framebudget) einfrieren würde!
> - **Architektur:** Der Host-Controller hält pro geöffneter Pipe dauerhaft **einen aktiven
>   Transfer-Deskriptor** (`Normal TRB` / `EhciQtd` /
>   `OhciTd`) im periodischen Hardware-Schedule eingehängt. `poll_interrupt_in` prüft in **`< 1 µs`** per
>   volatilem RAM-Read, ob die Hardware den
>   Deskriptor abgeschlossen hat:
>   - **Noch aktiv (`NAK`):** Sofort `Ok(None)` zurückgeben — Deskriptor bleibt unangetastet scharfgeschaltet!
>   - **Abgeschlossen (`ACK` + Daten):** `1..=max_packet` Bytes aus dem DMA-Slot lesen, den Deskriptor sofort
>     für den nächsten Bericht wieder
>     scharfschalten (`re-arm`) und `Ok(Some(len))` liefern.

> [!WARNING]
> **2. Persistenz des `DATA0`/`DATA1`-Data-Toggles über alle Berichte hinweg:**
> Jeder erfolgreiche `Interrupt-IN`-Bericht wechselt das erwartete PID-Toggle zwischen `DATA0` und `DATA1`.
> Würde der Treiber beim Re-Arming jedes Mal
> hart `DATA0` programmieren, verwirft der Host-Controller **jeden zweiten Tastendruck** (z. B. das
> `Key-Release`, wodurch Tasten endlos „kleben“
> bleiben)!
> - **`xHCI`:** Verwaltet den Data-Toggle vollautomatisch im Hardware-`Endpoint Context`
>   (`EP State = Running`).
> - **`EHCI`:** Im `Interrupt-QH` wird **`QH_DTC = 0`** (`Data Toggle Control = aus QH-Overlay statt aus qTD`)
>   gesetzt! Dadurch schreibt der
>   EHCI-Controller das getoggelte `dt`-Bit nach jedem Paket selbst ins QH-Overlay zurück; beim Re-Arming wird
>   lediglich `next_qtd` und `token` im
>   `EhciQtd` erneuert, während `qh.token & QTD_TOGGLE` im QH-Overlay erhalten bleibt!
> - **`OHCI`:** Im `OhciTd` wird `TD_T_FROM_ED` (`0b00 << 24`) verwendet! Der OHCI-Controller führt das
>   Toggle-Bit automatisch in `OhciEd::head_p`
>   (`Bit 1 = toggleCarry`) weiter, wenn ein abgeschlossener TD zum `DoneHead` wandert und ein neuer Active-TD
>   vor den Dummy-Tail gehängt wird.

> [!IMPORTANT]
> **3. `EHCI` Split-Interrupt-Masken (`S-mask` / `C-mask`) hinter High-Speed-Hubs (`A1278` / `A1425`):**
> Für eine Full- oder Low-Speed-Tastatur hinter einem High-Speed-Hub (`route.tt_hub_addr != 0`) schreibt die
> EHCI-Spezifikation (§4.12.2) im
> Periodic-QH zwingend Microframe-Split-Masken in `ep_caps` vor (`S-mask != 0` und `C-mask != 0`, sonst
> ignoriert EHCI den Periodic-QH komplett!):
> - `UFrame S-mask` (`Bits 7:0`) = **`0x01`** (Start-Split in µFrame `0`),
> - `UFrame C-mask` (`Bits 15:8`) = **`0x1C`** (Complete-Splits in µFrames `2`, `3` und `4` = Bits `2..=4`,
>   deckt bis zu `187,5..375 µs` FS/LS-Buszeit
>   + Hub-TT-Pipeline sicher ohne Frame-Wrap ab!).
> - Für native High-Speed-Interrupt-Geräte (`speed == High`) gilt `S-mask = 0x01`, `C-mask = 0x00`.

---

## 3. Datenfluss: Periodischer DMA-Schedule bis `RawHidKeyEvent`

```mermaid
flowchart LR
    subgraph HC["ferrum-hal-usb Host-Controller (ZoneDma32)"]
        X["xHCI: Endpoint Context[DCI]\n32-TRB Intr-Ring + Doorbell"]
        E["EHCI: 4-KiB Periodic Frame List\nIntr-QH (DTC=0, S=0x01, C=0x1C)"]
        O["OHCI: HCCA.interrupt_table[0..31]\nIntr-ED (toggleCarry) + Active/Tail-TD"]
    end

    X --> POLL["poll_interrupt_in(pipe, &mut buf[..8])\n< 1 us non-blocking"]
    E --> POLL
    O --> POLL

    POLL -->|"Some(8 Bytes)"| HID["hid::HidBootKeyboardState::process_report\n1. Rollover-Guard ([0x01; 6] -> skip)\n2. Modifier-Diff (0xE0..0xE7)\n3. 6KRO-Set-Diff (Released, dann Pressed)"]
    HID --> OUT["HidKeyTransition\n{ usage: u8, pressed: bool,\n  modifiers: u8, is_apple_iso: bool }"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Erweiterung des `UsbHostController`-Traits (`crates/hal-usb/src/lib.rs`)

#### [MODIFY] [`crates/hal-usb/src/lib.rs`](../../crates/hal-usb/src/lib.rs)
- Führt `MAX_INTERRUPT_PIPES_PER_HC: usize = 4`, `UsbPipeHandle(pub u8)` und `UsbInterruptPipeConfig` ein:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct UsbInterruptPipeConfig {
      pub dev_addr: u8,
      pub route: UsbRouteInfo,
      pub speed: UsbSpeed,
      /// Endpoint-Nummer `1..=15` (ohne Richtungsbit `0x80`).
      pub ep_num: u8,
      /// Maximale Paketgröße (`1..=64` Bytes für Boot-HID).
      pub max_packet_size: u16,
      /// Rohwert `bInterval` aus dem Endpoint-Descriptor.
      pub interval_raw: u8,
  }
  ```
- Erweitert `UsbHostController` um:
  - `fn open_interrupt_in(&mut self, cfg: UsbInterruptPipeConfig, plat: &mut dyn HalPlatform) -> Result<UsbPipeHandle, UsbError>`
  - `fn poll_interrupt_in(&mut self, pipe: UsbPipeHandle, out: &mut [u8], plat: &mut dyn HalPlatform) -> Result<Option<usize>, UsbError>`
  - `fn close_interrupt_pipe(&mut self, pipe: UsbPipeHandle)`

---

### 4.2 Nicht-blockierende `Interrupt-IN`-Implementierung in `xhci.rs`, `ehci.rs` und `ohci.rs`

#### [MODIFY] [`crates/hal-usb/src/xhci.rs`](../../crates/hal-usb/src/xhci.rs)
- **Intervall-Umrechnung (`pub const fn compute_xhci_ep_interval(speed: UsbSpeed, b_interval: u8) -> u8`):**
  - Bei `High` / `Super`: `(b_interval.clamp(1, 16) - 1)` (Exponent bereits in `125-µs`-Einheiten).
  - Bei `Full` / `Low`: `b_interval` ist in `1 ms = 8 × 125 µs` angegeben → wählt den größten Exponenten
    `3..=10`, sodass
    `2^exp * 125 µs <= b_interval.max(1) * 1000 µs` (für `8..15 ms` → Exponent `6` = `8 ms`).
- **`open_interrupt_in`:**
  - Alloziert bei Bedarf eine `4-KiB`-`ZoneDma32`-Pipe-Seite für bis zu `4` Interrupt-Pipes
    (`je 32 TRBs = 512 B Ring + 64 B Daten-Slot`).
  - Berechnet `dci = (cfg.ep_num as usize) * 2 + 1` (`EP1 IN -> DCI 3`).
  - Beschreibt `Input Control Context` (`Add Flags = (1 << 0) | (1 << dci)`), erhöht
    `Slot Context.Context Entries` auf `max(cur, dci)` und befüllt
    `Endpoint Context[dci]` (`EP Type = 7` [`Interrupt IN`], `CErr = 3`, `Max Packet Size =
    cfg.max_packet_size.min(64)`, `Interval`, `TR Dequeue
    Pointer = ring_dma | 1`, `Average TRB Length = 8 ).
  - Sendet `Configure Endpoint` Command TRB, legt den ersten `Normal TRB` (`param = buf_dma`,
    `status = max_pkt`,
    `control = TRB_TYPE_NORMAL | TRB_IOC | TRB_ISP`) in den Interrupt-Ring und läutet
    `ring_doorbell(slot_id, dci as u32)`.
- **`poll_interrupt_in` + kleiner Event-Stash:**
  - Draint anstehende Einträge aus dem `Event Ring` ohne `stall_us`: Transfer-Events für `dci >= 3` werden
    direkt dem passenden `IntrPipeSlot`
    zugeordnet (`completed_len`, `cc`).
  - Liegt ein fertiges Paket (`CC_SUCCESS` oder `CC_SHORT_PACKET`) für `pipe` vor: `cache_flush_range`,
    kopiert `actual_len = max_pkt - residual` nach
    `out`, schiebt sofort einen frischen `Normal TRB` nach, läutet `Doorbell(slot_id, dci)` und gibt
    `Ok(Some(actual_len))` zurück.

#### [MODIFY] [`crates/hal-usb/src/ehci.rs`](../../crates/hal-usb/src/ehci.rs)
- Alloziert bei `EhciController::init` eine zweite `4-KiB`-`ZoneDma32`-Seite für die
  **`1024-Einträge-Periodic-Frame-List`
  (`OP_PERIODICLISTBASE = 0x14`)** und nutzt den freien Bereich ab `0x600..0xFFF` der ersten DMA-Seite für bis
  zu `4` `IntrPipeSlot`s (je
  `64 B EhciQh + 32 B EhciQtd + 64 B Buffer = 160 B`).
- Alle `1024` Frame-List-Einträge zeigen initial auf `LINK_TERMINATE`; beim Öffnen einer Pipe mit `8 ms`
  Intervall wird deren `Interrupt-QH` alle `8`
  Frames (`frame % 8 == slot_idx`) in die Kette eingehängt und `CMD_PSE` (`Bit 4` in `OP_USBCMD`) aktiviert.
- **`Interrupt-QH`-Setup:** `QH_DTC = 0` (Hardware-Data-Toggle im QH-Overlay!), `Mult = 1`, `S-mask = 0x01`,
  und bei
  `speed != High && route.tt_hub_addr != 0` `C-mask = 0x1C` + `HubAddr` + `PortNumber`.
- **`poll_interrupt_in`:** Invalidiert Cacheline des `EhciQtd` + QH-Overlays, liest `qtd.token`:
  - `QTD_STATUS_ACTIVE != 0` → `Ok(None)` (`0 µs` Wait!).
  - `QTD_STATUS_HALTED != 0` → Fehler melden (`Err(UsbError::Stall)`).
  - Sonst `actual = max_pkt - ((token >> 16) & 0x7FFF)`: kopiert Daten nach `out`, setzt `qtd` wieder auf
    `QTD_STATUS_ACTIVE | QTD_PID_IN | QTD_CERR_3 | (max_pkt << 16)`, hängt `qh.next_qtd = qtd_phys` ein
    (**ohne `qh.token` Toggle-Bit zu löschen!**)
    und liefert `Ok(Some(actual))`.

#### [MODIFY] [`crates/hal-usb/src/ohci.rs`](../../crates/hal-usb/src/ohci.rs)
- Nutzt den freien Bereich `0x600..0xFFF` der bestehenden `4-KiB`-`ZoneDma32`-Seite für bis zu `4`
  `IntrPipeSlot`s (`1 × OhciEd + 2 × OhciTd`
  Ping-Pong Active/Tail + `64 B` Buffer).
- Trägt beim Öffnen einer Pipe den `OhciEd` in jeden 8. Slot von `OhciHcca::interrupt_table[0..32]` ein und
  aktiviert `CTRL_PLE` (`Bit 2` in
  `HC_CONTROL`).
- `poll_interrupt_in` prüft `((*ed).head_p & !0xF) == (*ed).tail_p`: Falls gleich, wurde der Active-TD
  abgearbeitet → kopiert gelesene Bytes
  (`cbp == 0` ⇒ volle `max_pkt`, sonst `cbp - buf_phys`), macht den bisherigen Tail-TD zum neuen Active-TD
  (`TD_T_FROM_ED`, sodass
  `head_p.toggleCarry` intakt bleibt!) und hängt den recycelten TD als neuen Dummy-Tail an.

---

### 4.3 Neues Modul `crates/hal-usb/src/hid.rs` (HID-Boot-Keyboard)

#### [NEW] `crates/hal-usb/src/hid.rs`
- **HID-Class-Requests (`bmRequestType = 0x21` Host-to-Interface Class):**
  - `REQ_HID_SET_REPORT: u8 = 0x09` (`wValue = 0x0200` Output Report, `1 Byte` LED-Bitmaske:
    `Bit 0 = NumLock`, `Bit 1 = CapsLock`,
    `Bit 2 = ScrollLock`),
  - `REQ_HID_SET_IDLE: u8 = 0x0A` (`wValue = 0x0000` → nur bei Zustandsänderung senden),
  - `REQ_HID_SET_PROTOCOL: u8 = 0x0B` (`wValue = 0x0000` → **Boot Protocol**, `0x0001` = Report Protocol).
- **8-Byte-Boot-Report-Differenzmaschine (`HidBootKeyboard`):**
  ```rust
  pub const HID_MOD_LCTRL: u8 = 1 << 0;
  pub const HID_MOD_LSHIFT: u8 = 1 << 1;
  pub const HID_MOD_LALT: u8 = 1 << 2;
  pub const HID_MOD_LGUI: u8 = 1 << 3;
  pub const HID_MOD_RCTRL: u8 = 1 << 4;
  pub const HID_MOD_RSHIFT: u8 = 1 << 5;
  pub const HID_MOD_RALT: u8 = 1 << 6;
  pub const HID_MOD_RGUI: u8 = 1 << 7;

  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct HidKeyTransition {
      /// USB-HID-Usage-ID (`0x04..=0x73` für Tasten, `0xE0..=0xE7` für Modifier-Edges).
      pub usage: u8,
      /// `true` = Taste neu gedrückt, `false` = Taste losgelassen.
      pub pressed: bool,
      /// Aktuelle Modifier-Bitmaske zum Zeitpunkt des Übergangs.
      pub modifiers: u8,
      /// `true`, wenn das Gerät als Apple-Tastatur (`VID == 0x05AC`) erkannt wurde.
      pub is_apple: bool,
  }
  ```
- **Regeln in
  `HidBootKeyboard::diff_report(&mut self, raw: &[u8], out: &mut [HidKeyTransition; 16]) -> usize`:**
  1. Akzeptiert Reports mit `raw.len() >= 8` (manche Apple-Tastaturen hängen ein `9.`/`10.` Fn-/Media-Byte an
     das 8-Byte-Boot-Präfix an — falls
     `is_apple && raw.len() >= 9`, wird zusätzlich das Apple-`Fn`-Bit ausgewertet, ohne
     Standard-8-Byte-Reports zu brechen!).
  2. **Phantom-/Rollover-Schutz:** Enthält `raw[2..8]` den Fehlercode `0x01` (`ErrorRollOver`), wird der
     gesamte Report ignoriert (`0` Events,
     `self.prev_keys` bleibt erhalten!).
  3. Emittiert zuerst Modifier-Transitions (`0xE0..=0xE7`), danach alle **losgelassenen** Tasten
     (`in prev_keys, nicht in cur_keys`) und zuletzt alle
     **neu gedrückten** Tasten (`in cur_keys && code >= 0x04, nicht in prev_keys`).

---

## 5. Verifikation & Abnahmekriterien (Phase 4)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal-usb --features "ehci,xhci,ohci"`):**
   - `hid::tests::diffs_modifiers_multi_key_chord_and_ignores_rollover_0x01`: Prüft `LShift` → `'a'` → `'b'` →
     `7`-Tasten-`ErrorRollOver [0x01; 6]`
     (kein falsches Release!) → Release `'a'` → Release `LShift`.
   - `hid::tests::handles_apple_9_byte_boot_report_gracefully`: Verifiziert `05AC:0253`-Reports mit `8` und
     `9` Bytes.
   - `xhci::tests::computes_correct_endpoint_interval_exponents`: Prüft FS/LS `1 ms -> 3`, `8 ms -> 6`,
     `10 ms -> 6`, HS `4 -> 3`.
   - `ehci::tests::preserves_data_toggle_bit_in_qh_overlay_across_rearm`: Prüft, dass `QH_DTC == 0` gesetzt
     ist und Re-Arming das `QTD_TOGGLE`-Bit im
     `EhciQh::token` nicht überschreibt.
2. **Clippy & Feature-Isolation:**
   - `ferrum-hal-usb` baut in allen 4 Feature-Varianten (`ehci`, `xhci`, `ohci`, `ehci,xhci,ohci`) mit
     `-D warnings`; `0` Bytes in `ferrum-boot`.
