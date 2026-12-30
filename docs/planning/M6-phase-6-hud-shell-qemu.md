# M6 – Phase 6: Sichtbare `PCIe & USB`-Topologie im „Forge Glass“-HUD, `lspci`/`lsusb`-Shell & QEMU-Rig

**Master-Plan:** [`M6.md`](M6.md) · **Vorherige Phase:**
[`M6-phase-5-hal-usb-controllers.md`](M6-phase-5-hal-usb-controllers.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** Phasen 1–5 abgeschlossen

---

## 1. Zielsetzung & Motivation

Phase 6 schließt **Milestone M6** sichtbar für den Benutzer auf dem Bildschirm, interaktiv in der
Diagnose-Shell und vollautomatisiert in QEMU ab:

1. **On-Screen-Anzeige im „Forge Glass“-HUD (`roadmap.md`: *„PCI-Liste und erkannte USB-Geräte werden
   angezeigt“*):**
   - Nutzt den freien Raum unterhalb der beiden oberen Split-Cards im Smoked-Paper-Glass-Panel für eine sauber
     gestaltete, zweispaltige Card **`PCIe / PCI FABRIC & USB TOPOLOGY`** – sowohl auf Non-Retina (`1280×800`,
     `A1181`/`A1278`/QEMU) als auch nativ scharf skaliert (`2×`) auf Retina (`2560×1600`, `A1425`/`A1502`).
2. **Interaktive `lspci`- & `lsusb`-Shell inkl. Live-Hotplug-Rescan (`usb --rescan`):**
   - Ermöglicht tiefe Hardware-Inspektion über `COM1` (und ab M7 direkt über die Tastatur) sowie
     Live-Neu-Enumeration angesteckter USB-Sticks mit sofortigem Neuzeichnen der HUD-Card auf dem Bildschirm
     (`ShellAction::RefreshPanel`).
3. **Reproduzierbares Dual-Controller-QEMU-Setup (`scripts/run-qemu.sh`) & Dokumentations-Abschluss:**
   - Hängt an `-machine q35` standardmäßig sowohl einen **ICH9-EHCI**-Controller (Legacy `INTx`, mit
     USB-2.0-Hub) als auch einen **QEMU-xHCI**-Controller (`MSI`, mit virtueller USB-Tastatur &
     USB-Tablet/Stick) an, sodass jede CI-/QEMU-Sitzung beide Bus-Welten real enumeriert.

---

## 2. Layout- & Performance-Invarianten

> [!IMPORTANT]
> **1. Geometrie-Budget auf `1280×800` (`panel_h = 728 px`) & Retina (`2560×1600`, `panel_h = 1456 px`):**
> Damit Header, obere Split-Cards, die neue M6-PCI/USB-Card, die kompakte System-Zusammenfassungszeile, der
> `ferrum@<modell> / >`-Prompt (samt `Cursor Plane`-Ember-Glow!) und der 10-Hz-Footer ohne jede Überlappung in
> `728 px` (`1×`) bzw. `1456 px` (`2×`) passen, gilt folgendes vertikales Budget (`1×`-Basis, auf Retina exakt
> `× 2.0`):
> - `y = 11 .. 65` (`54 px`): HUD-Header + Modell-Pills
> - `y = 85 .. 317` (`232 px`): Obere Split-Cards (`HARDWARE & PROTECTION SUMMARY` |
>   `MEMORY & LINUX-SLUB HEAP KPIs`, `7` Zeilen)
> - `y = 335 .. 565` (`230 px`): **NEU – M6-Split-/Full-Card `PCIe / PCI FABRIC` (links) |
>   `USB CONTROLLERS & DEVICES` (rechts)** (`bis zu 8` Gerätezeilen links + `bis zu 8`
>   Controller-/USB-Gerätezeilen rechts)
> - `y = 580 .. 622` (`2` kompakte Statuszeilen: `[SYS/NVRAM]` + `[RTC/SOLAR]`)
> - `y = 638`: Prompt `ferrum@<modell> / > ` + pulsierender Ember-Cursor (`Cursor Plane`)
> - `y = 684 .. 720`: 10-Hz-Live-Telemetrie-Footer (`Bootzeit`, `µs`, `FPS`, `RAM`, `Local Time + Solar-Icon`)

### 2. ASCII-Grenze des `GlyphAtlas` & L1I-Cold-Disziplin

> [!WARNING]
> **Nur ASCII `0x20..=0x7E` in `GlyphAtlas::draw_text` & `#[inline(never)]` für Card-Renderer:**
> - Da `GlyphAtlas` aktuell ASCII `0x20..=0x7E` abbildet, verwenden alle Spalten-Trenner und Pfeile in der
>   neuen PCI/USB-Card reines, klares ASCII (`->`, `|`, `[HS]`, `[SS]`, `[FS]`, `[LS]`) statt
>   Unicode-Box-Drawing-Zeichen.
> - `render_pci_usb_cards` wird wie `render_split_cards` mit `#[inline(never)]` markiert und nur einmal beim
>   Panel-Aufbau (bzw. bei `usb --rescan` / `RefreshPanel`) im RAM-Sprite-Puffer gerendert – die laufende
>   120-Hz-Framezeit (`frame_us`) im Hauptloop bleibt dadurch bei **exakt `0 µs` Zusatzlast**!

### 3. Konsistente Modell- & Audio-Pumping-Pflege

> [!NOTE]
> **Audio-Pump während des Panel-Aufbaus & Bootscreen-Stage 8:**
> Vor und nach der USB-Enumeration (`Bootstep 8: "8. PCIe fabric & USB bus enumeration (M6)"`) wird bei
> aktivem `audio_ctx` jeweils `audio_out.pump(song, &plat)` aufgerufen, damit ein `50-ms`-USB-Port-Reset
> niemals den `4×500-ms`-HDA-Ringpuffer leerlaufen lässt!

---

## 3. Visuelles HUD-Layout (`Forge Glass` Panel in `v0.6.0`)

```text
+--------------------------------------------------------------------------------------------------+
| [Crab] FerrumOS v0.6.0              [MacBookPro9,2 . A1278] [Ivy Bridge . AVX] [CPL0 . IRQ 1kHz] |
|                                                                                                  |
| +-- HARDWARE & PROTECTION SUMMARY -----------+  +-- MEMORY & LINUX-SLUB HEAP KPIs -------------+ |
| | TARGET   A1278 (MacBookPro9,2)             |  | BUDDY    472 / 510 MiB (120,832 pg)          | |
| | DISPLAY  8086:0166 (1280x800)              |  | ZONES    DMA32 472 MiB | NORM 0 MiB          | |
| | CR0/CR4  0x80010033 / 0x40668              |  | PAGING   2M:255 4K:520 | FB:PAT-WC           | |
| | CR3/MMU  0x... (36b PA) W^X:ON STK:16K     |  | SLUB     24 / 64 KiB (XOR+BMAP:ON)           | |
| | ACPI/IRQ v2 4C IOAPIC HPET 1kHz            |  | LATENCY  42 cyc (~16 ns) | frag 8%           | |
| +--------------------------------------------+  +----------------------------------------------+ |
|                                                                                                  |
| +-- PCIe / PCI FABRIC (11 funcs, ECAM) ------+  +-- USB CONTROLLERS & DEVICES (2 HC, 3 dev) ---+ |
| | 00:00.0 8086:29C0 Host Bridge              |  | HC0 xHCI 00:03.0 (4p, MSI 0x40)              | |
| | 00:01.0 1234:1111 VGA Display  [RO-BAR]    |  |  +- P1->A1 [HS] 0627:0001 QEMU USB Keyboard  | |
| | 00:03.0 1B36:000D USB xHCI     [MSI 0x40]  |  |  +- P2->A2 [HS] 0627:0001 QEMU USB Tablet    | |
| | 00:1B.0 8086:293E HD Audio     [RO-BAR]    |  | HC1 EHCI 00:1D.0 (6p, GSI23->0x41)           | |
| | 00:1D.0 8086:293A USB EHCI     [GSI 23]    |  |  +- P1->A1 [HS] 0409:55AA QEMU USB Hub       | |
| | 00:1F.0 8086:2918 LPC Bridge               |  |                                              | |
| | 00:1F.2 8086:2922 SATA AHCI                |  |                                              | |
| +--------------------------------------------+  +----------------------------------------------+ |
|                                                                                                  |
| [NVRAM] ClassicChime Vol 64/127 -> boot 1520ms (q=22) | [RTC] 2026-12-26 06:35 CET (daylight)    |
| ferrum@a1278 / > _                                                                               |
|--------------------------------------------------------------------------------------------------|
| Boot 1.5s | 18 us | 120 fps | 472/510 MiB | SLUB 24K | Up 12s | Sat 06:35 CET [Sun] 53.6N,10.0E  |
+--------------------------------------------------------------------------------------------------+
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 HUD-Card-Renderer & Boot-Integration (`diag.rs` & `main.rs`)

#### [MODIFY] [`crates/kernel/src/graphics/diag.rs`](../../crates/kernel/src/graphics/diag.rs)
- Passt die Höhe der oberen Split-Cards von `256 * scale` leicht auf `228 * scale` an (alle `6–7` Zeilen
  bleiben großzügig lesbar; zeigt zusätzlich `STK:16K` und `XOR+BMAP` an).
- Ergänzt `#[inline(never)] pub fn render_pci_usb_cards(...)`:
  - Zeichnet zwei abgerundete Kupfer-Glas-Cards im identischen `render_rounded_card_frame`-Stil direkt
    unterhalb der oberen Reihe:
    - **Links (`PCIe / PCI FABRIC (N funcs, ECAM|PORT)`):** Sortiert/priorisiert relevante Systemfunktionen
      (Host-Bridge, Display, USB, Audio, Storage, Network, LPC) auf bis zu `7` sichtbare Zeilen
      (`BB:DD.F VID:DID ShortName [MSI/GSI/RO]`) und zeigt bei `N > 7` unten `+K more (run 'lspci')` an.
    - **Rechts (`USB CONTROLLERS & DEVICES (H HC, D dev)`):** Listet jeden initialisierten Host-Controller
      (`HCi <Kind> BB:DD.F (Np, <IRQ>)`) und direkt eingerückt darunter seine enumerierten USB-Geräte
      (`+- Pp->Aa [SPD] VID:PID Name/Class`); falls an einem Controller kein Gerät steckt, erscheint
      `+- (no root devices connected)`.

#### [MODIFY] [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs)
- Fügt Bootstep `"8. PCIe fabric & USB bus enumeration (M6)"` (`progress = 0.72`) ein:
  1. Baut `HybridPciBus` mit den `MCFG`-Segmenten aus `rt.acpi_info` auf.
  2. Scannt `rt.pci_topology` (mit Schutz für `gpu_probe_early` und `boot_info.audio`).
  3. Pumpt bei aktivem `audio_ctx` einmal zwischen PCI-Scan und USB-Init sowie zwischen den einzelnen
     USB-Host-Controllern den Audio-Ring.
  4. Ruft `drivers::usb::init_all(...)` auf und protokolliert eine kompakte `[PCI]`- und
     `[USB]`-Zusammenfassung auf `COM1` und im `TTY_SERVER`.
- Ruft beim Panel-Aufbau (und bei `ShellAction::RefreshPanel`) `graphics::diag::render_pci_usb_cards(...)`
  auf.

---

### 4.2 Neue Diagnose-Shell-Befehle (`crates/kernel/src/graphics/shell_cmd.rs`)

#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../../crates/kernel/src/graphics/shell_cmd.rs)
- Erweitert `help` und den Befehlsdispatcher um:
  - **`pci` / `lspci`:** Vollständige Tabelle aller gefundenen PCI-Funktionen ohne Zeilenlimit
    (`Seg:Bus:Dev.Func`, `VID:DID`, `Class/Sub/ProgIF`, `Device-Name`, `BAR0`, `IRQ-Binding`).
  - **`pci -v` / `lspci -v`:** Detaillierte Mehrzeilen-Ansicht pro Gerät mit allen belegten `BAR0..BAR5`
    (Adresse, Größe in KiB/MiB, `32/64-bit`, `Prefetchable` / `IO`, `RO-Protected`), `Command`/`Status`,
    Power-State (`D0..D3hot`) und allen erkannten Capabilities (`MSI`, `MSI-X`, `PCIe GenX xY`).
  - **`usb` / `lsusb`:** Vollständige Übersicht aller USB-Host-Controller (Typ, BDF, MMIO-BAR, Port-Anzahl,
    IRQ-Modus & ausgelöste Interrupt-Zähler) sowie aller enumerierten USB-Geräte (`Bus/HC`, `Port`, `Addr`,
    `Speed`, `VID:PID`, `USB-BCD`, `EP0 MaxPkt`, `DevClass`, `Iface0Class`, `Manufacturer` + `Product`).
  - **`usb --ports`:** Roher Port-Register-Dump aller Root-Ports jedes Controllers (`Port 1..N`: `conn`, `en`,
    `pwr`, `owner`, `speed`).
  - **`usb --rescan`:** Führt `drivers::usb::rescan_ports(&mut rt.usb, &mut plat)` aus, gibt neu verbundene
    oder abgezogene Geräte aus und liefert `ShellAction::RefreshPanel` zurück → aktualisiert sofort die
    On-Screen-Card!
  - **`irq` / `timer`:** Zeigt zusätzlich zu `0x30` (APIC-Timer) alle aktiven PCI/USB-Vektoren `0x40..=0x4F`
    mit ihren Live-Interrupt-Zählern an.

---

### 4.3 QEMU-Q35-USB-Test-Rig & Dokumentations-Nachpflege

#### [MODIFY] [`scripts/run-qemu.sh`](../../scripts/run-qemu.sh)
- Ergänzt standardmäßig aktivierte, per `QEMU_USB=0` abschaltbare USB-Testgeräte:
  ```bash
  USB_ARGS=()
  if [[ "${QEMU_USB:-1}" != "0" ]]; then
    USB_ARGS=(
      -device ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d
      -device usb-hub,bus=ehci.0,port=1
      -device qemu-xhci,id=xhci
      -device usb-kbd,bus=xhci.0,port=1
      -device usb-tablet,bus=xhci.0,port=2
    )
  fi
  ```
  *(Deckt mit Standard-QEMU-Paketen ohne externe Image-Dateien gleichzeitig `ICH9-EHCI` + `Legacy GSI` +
  `USB-Hub` sowie `xHCI` + `MSI` + `HID Keyboard` + `HID Tablet/Touch` ab!)*

#### [MODIFY] [`docs/roadmap.md`](../roadmap.md), [`docs/backlog-plan.md`](../backlog-plan.md), [`docs/research/security-hardening-plan.md`](../research/security-hardening-plan.md), [`docs/arch/architecture.md`](../arch/architecture.md) & [`AGENTS.md`](../../AGENTS.md)
- Abhaken von Sprint 6 / Milestone M6 sowie der erledigten Backlog-Punkte (`16-KiB`-Kernel-Stack,
  `overflow-checks = true`, SLUB/Buddy-Hardening, Ed25519 `FRLZ4K v2`), ehrliche Kennzeichnung noch offener
  echter MacBook-Hardware-Gegentests (`A1181`–`A1502`) und Ergänzung von `ferrum-hal-usb` im
  Architektur-Crate-Graphen (10 Crates).

---

## 5. Verifikation & Abnahmekriterien (Phase 6 / Gesamt-Abnahme M6)

1. **Vollständige CI- & Build-Pipeline:**
   - `make check && make test && make clippy && make esp-release && make image-release` laufen mit `0`
     Warnungen und bestandenem `check-stack-sizes.py` durch.
2. **QEMU/OVMF-End-to-End-Abnahme (`make run` / Headless mit QMP-Screendump):**
   - Serien-Log zeigt `[PCI]`-Scan (`>= 8` Funktionen inkl. `8086:293A` ICH9-EHCI und `1B36:000D` QEMU-xHCI)
     sowie `[USB]`-Enumeration von **mindestens 3 USB-Geräten** (`QEMU USB Hub` am EHCI mit `Addr 1`,
     `QEMU USB Keyboard` am xHCI mit `Addr 1`, `QEMU USB Tablet` am xHCI mit `Addr 2`).
   - QMP-`screendump` bestätigt visuell: Beide neuen Cards (`PCIe / PCI FABRIC` und
     `USB CONTROLLERS & DEVICES`) zeigen alle `VID:DID`-Paare, Geschwindigkeiten und Produktnamen ohne
     Textüberlappung mit Prompt, Ember-Cursor oder Footer an.
   - `COM1`-Shell-Test bestätigt `lspci`, `lspci -v`, `lsusb`, `usb --ports`, `usb --rescan`, `irq`, `mem`,
     `heap --bench` und sauberes `poweroff`.
3. **Vorbereitung für echte MacBook-Hardware (`A1181`, `A1278`, `A1425`, `A1502`):**
   - `target/esp` und `target/ferrumos.img` enthalten die aktuellen Ed25519-signierten `FRLZ4K v2`-Kernel und
     Dual-EFI-Binaries für den USB-Stick-Test via `./scripts/update-usb-efi.sh`.
