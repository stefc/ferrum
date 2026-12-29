# M7 – Phase 6: Deutsche `JetBrains Mono`-Glyphen, UTF-8-`LineDiscipline` & Live-On-Screen-Konsole im „Forge Glass“-HUD

**Master-Plan:** [`M7.md`](M7.md) · **Vorherige Phase:**
[`M7-phase-5-keymap-de-repeat-queue.md`](M7-phase-5-keymap-de-repeat-queue.md)  
**Ziel-Release:** `v0.7.0` · **Backlog-Referenz:** [`docs/backlog-plan.md` §3.2](../backlog-plan.md) ·
**Voraussetzungen:** Phasen 1–5 abgeschlossen

---

## 1. Zielsetzung & Motivation

Phase 6 verbindet alle Bausteine der Phasen 1–5 zum sichtbaren End-to-End-Erlebnis von **Milestone M7**
(*„Tippen auf der Tastatur lässt Zeichen auf
dem Bildschirm erscheinen“* in [`docs/roadmap.md`](../roadmap.md)):

1. **Echte deutsche/europäische `JetBrains Mono`-Glyphen im `GlyphAtlas` (`ä ö ü Ä Ö Ü ß € ° § µ`):**
   - Bisher enthielt `jetbrains_mono_data.rs` nur ASCII `0x20..=0x7E`; ein getipptes `ä`, `ß` oder `€` wäre
     auf dem Bildschirm als Leerzeichen
     erschienen.
   - Da der `512×512`- (bzw. `1024×1024`-Retina-)Atlas `544` Slots besitzt, von denen nur `190` durch ASCII
     belegt sind, betten wir die `11` deutschen
     Tastatur-Sonderzeichen in `Regular` und `Bold` (`22` feste Slots `190..211`) mit **`0 Bytes` zusätzlichem
     Atlas-RAM** und vollem
     3D-Acryl-Impasto-Shading ein.
2. **UTF-8-Codepoint-Editing & Cursor-Navigation in `tty::ldisc::LineDiscipline`:**
   - Rüstet `LineDiscipline` von reinem ASCII-Append auf echtes In-Line-Editing mit UTF-8-Codepoint-Grenzen
     (`Backspace`/`Delete` zerschneiden niemals
     Mehrbyte-Zeichen!), Cursor-Spaltenbewegung (`←`, `→`, `Home`, `End`, `Ctrl+A`/`E`/`U`/`W`) und live
     abrufbarer 64-Einträge-Command-History (`↑`,
     `↓`) auf — simultan bedienbar über **USB-HID-Tastatur und `COM1`**.
3. **Flackerfreie Live-On-Screen-Konsole im „Forge Glass“-Panel (`0 µs` Idle-Zusatzlast):**
   - Statt des bisherigen rein statischen Prompts erhält der untere Bereich des „Forge Glass“-Panels ein
     **5-zeiliges Live-Konsolenfenster** (letzte
     Ausgaben/Befehlsantworten + aktive, horizontal mitscrollende Prompt-Zeile), in dem der atmende
     **`Cursor Plane`-Ember-Glow** beim Tippen flüssig
     mit jedem Zeichen mitgleitet.
4. **Hub-Baum-Darstellung im HUD, `kbd`-Diagnose-Shell & automatisierte QEMU-QMP-`send-key`-Abnahme:**
   - Zeigt in der rechten Card `USB CONTROLLERS & DEVICES` kaskadierte Hub-Pfade
     (`P1.3.2->A4 [FS] 05AC:0253 Apple Internal Keyboard [KBD]`), ergänzt
     `kbd` (`layout`, `rate`, `--events`) und testet sowohl direkte `xHCI`-Tastaturen als auch
     `EHCI`-Split-Transactions hinter einem `usb-hub` in
     QEMU.

---

## 2. Layout-, Performance- & Font-Invarianten

> [!IMPORTANT]
> **1. `0 µs` Zusatzlast im Idle-Frame — Partielles Dirty-Row-Blitting statt Full-Panel-Redraw:**
> Ein komplettes Neuzeichnen des gesamten `1200×728`- bzw. `2400×1456`-Panels dauert mehrere Millisekunden und
> würde bei schnellem Tippen (oder
> `30-Hz`-Key-Repeat) die `120-Hz`-Framezeit (`~18 µs` auf `A1278`) ruinieren.
> - **Invariante:** `HudRuntimeState` verfolgt `(last_drawn_tty_gen, last_drawn_ldisc_rev)`. Sind beide
>   unverändert (kein Tastendruck, keine neue
>   Logzeile), führt der Hauptloop **null** Konsolen-Arbeit aus (`0 µs`!).
> - Ändert sich nur die Eingabezeile (Tastendruck / Cursorbewegung), restauriert
>   `#[inline(never)] fn redraw_prompt_row_in_place` **ausschließlich den
>   `1 × CELL_H` hohen Prompt-Streifen** aus `backbuffer` (Smoked-Paper-Glass-Formel identisch zu
>   `commit_nvram_and_update_row`), zeichnet Prompt +
>   sichtbares Eingabefenster und blittet nur diesen einen Streifen per `blit_span_nt` + `flush_wc()`
>   (`< 25 µs`!) ins VRAM; `hud.cursor_panel_xy`
>   wird sofort auf die neue Cursor-Spalte gesetzt.
> - Ändert sich der Ausgabe-Scrollback (`Enter` / Befehlsausgabe), restauriert `redraw_console_band_in_place`
>   lediglich das `5`-Zeilen-Konsolenband am
>   unteren Panelrand (`< 95 µs`), ohne die oberen Hardware-/Memory-/PCI-/USB-Cards neu zu backen!

> [!WARNING]
> **2. Exaktes Vertikal-Budget im „Forge Glass“-Panel (`728 px` Non-Retina / `1456 px` Retina):**
> Damit obere Split-Cards, M6/M7-PCI/USB-Cards, Statuszeile, 4-zeiliges Shell-Ausgabefenster, Live-Prompt und
> 10-Hz-Footer ohne jede Überlappung
> sitzen (`1×`-Basis, Retina `× 2.0`):
> - `y = 11 .. 65` (`54 px`): Header + Modell-Pills
> - `y = 82 .. 294` (`212 px`): Obere Split-Cards (`HARDWARE & PROTECTION SUMMARY` |
>   `MEMORY & LINUX-SLUB HEAP KPIs`)
> - `y = 312 .. 508` (`196 px`): Untere Split-Cards (`PCIe / PCI FABRIC` | `USB CONTROLLERS & DEVICES` inkl.
>   Hub-Pfad & `[KBD]`-Badge)
> - `y = 518` (`1` kombinierte kompakte Systemzeile `[NVRAM/RTC]`): Chime/Boot-ms + UTC/Solar-Status
> - `y = 548 .. 636` (`3` sichtbare Scrollback-/Antwortzeilen der Konsole in gedämpftem Silber-Blau + `1`
>   aktive Prompt-Zeile
>   `ferrum@<modell> / > <input>` bei `y = 640`, mit horizontalem Viewport-Panning ab Spalte
>   `> max_input_cols`)
> - `y = 684 .. 720`: 10-Hz-Live-Telemetrie-Footer

> [!NOTE]
> **3. Dual-Echo-Konsistenz (`On-Screen` = Unicode/UTF-8, `COM1` = UTF-8/ASCII-clean):**
> - Sowohl Eingaben von allen erkannten USB-HID-Tastaturen (Hotplug-fähig: externe + interne Tastatur
>   funktionieren gleichzeitig!) als auch Bytes von
>   `COM1` münden in derselben `tty_srv.ldisc`.
> - Alle Befehlsausgaben von `execute_command` laufen über einen Dual-Sink, der sowohl auf `COM1`
>   (`serial_write_str`) schreibt als auch die Zeilen in
>   `tty_srv.push_log_str(...)` anhängt, sodass jede Antwort sofort auf dem MacBook-Bildschirm sichtbar wird.

---

## 3. Visuelles HUD-Layout mit Live-Konsole (`v0.7.0`)

```text
+--------------------------------------------------------------------------------------------------+
| [Crab] ϜerrumΩΣ v0.7.0              [MacBookPro9,2 . A1278] [Ivy Bridge . AVX] [CPL0 . IRQ 1kHz] |
|                                                                                                  |
| +-- HARDWARE & PROTECTION SUMMARY -----------+  +-- MEMORY & LINUX-SLUB HEAP KPIs -------------+ |
| | TARGET   A1278 (MacBookPro9,2)             |  | BUDDY    498 / 510 MiB (+26M recl)           | |
| | DISPLAY  8086:0166 (1280x800)              |  | ZONES    DMA32 498 MiB | NORM 0 MiB          | |
| | CR3/MMU  0x... (36b PA) W^X:ON RWX:0 16K   |  | PAGING   2M:255 4K:528 | FB:PAT-WC           | |
| | ACPI/IRQ v2 4C IOAPIC HPET 1kHz (5 tasks)  |  | SLUB     28 / 64 KiB (XOR+BMAP:ON)           | |
| +--------------------------------------------+  +----------------------------------------------+ |
|                                                                                                  |
| +-- PCIe / PCI FABRIC (11 funcs, ECAM) ------+  +-- USB CONTROLLERS & DEVICES (2 HC, 4 dev) ---+ |
| | 00:00.0 8086:29C0 Host Bridge              |  | HC0 xHCI 00:03.0 (4p, MSIX 0x40)             | |
| | 00:01.0 1234:1111 VGA Display  [RO-BAR]    |  |  +- P1->A1 [HS] 0627:0001 USB Keyboard [KBD] | |
| | 00:03.0 1B36:000D USB xHCI     [MSIX 0x40] |  | HC1 EHCI 00:1D.0 (6p, GSI23->0x41)           | |
| | 00:1B.0 8086:293E HD Audio     [RO-BAR]    |  |  +- P1->A2 [HS] 8087:0024 Rate Match Hub     | |
| | 00:1D.0 8086:293A USB EHCI     [GSI 23]    |  |  +- P1.2->A3 [FS] 05AC:0253 Apple Kbd  [KBD] | |
| | 00:1F.2 8086:2922 SATA AHCI                |  |                                              | |
| +--------------------------------------------+  +----------------------------------------------+ |
|                                                                                                  |
| [SYS] ClassicChime Vol 64/127 -> boot 1495ms (q=22) | 2026-12-26 16:30 CET | KBD: mac-de (2 act) |
|   > kbd                                                                                          |
|   KBD0 HC0 P1   A1 0627:0001 ep=0x81(8B,8ms) layout=de     led=0x00 ev=42                        |
|   KBD1 HC1 P1.2 A3 05AC:0253 ep=0x81(8B,8ms) layout=mac-de led=0x00 ev=18 (TT=A2:P2)             |
| ferrum@a1278 / > echo Hallo Ϝerrum — äöüß € @ | [] {}_                                           |
|--------------------------------------------------------------------------------------------------|
| Boot 1.5s | 18 us | 120 fps | 498/510 MiB | SLUB 28K | Up 34s | Sat 16:30 CET [Sun] 53.6N,10.0E  |
+--------------------------------------------------------------------------------------------------+
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Erweiterung des `GlyphAtlas` um deutsche/europäische Sonderzeichen

#### [MODIFY] [`scripts/gen-jetbrains-spline-font.py`](../../scripts/gen-jetbrains-spline-font.py), [`crates/kernel/src/graphics/jetbrains_mono_data.rs`](../../crates/kernel/src/graphics/jetbrains_mono_data.rs) & [`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs)
- Ergänzt in `gen-jetbrains-spline-font.py` die geordnete Zusatzliste:
  `EXTRA_CODEPOINTS = [0x00A7, 0x00B0, 0x00B5, 0x00C4, 0x00D6, 0x00DC, 0x00DF, 0x00E4, 0x00F6, 0x00FC, 0x20AC]`
  (`§, °, µ, Ä, Ö, Ü, ß, ä, ö, ü, €`).
- Exportiert die `11` zusätzlichen Glyphen direkt hinter den `95` ASCII-Einträgen (`TOTAL_BAKED_GLYPHS = 106`
  pro Schnitt → `212` feste Slots `0..212`
  von `544` verfügbaren Slots; `DYNAMIC_SLOT_START` rückt von `190` auf `212`).
- `GlyphAtlas::slot_index(ch: char, bold: bool) -> usize` löst ASCII `0x20..=0x7E` weiterhin per Subtraktion
  und die `11` Zusatz-Codepoints über ein
  winziges `match ch` in $O(1)$ ohne `BTreeMap`-Zugriff auf!

---

### 4.2 UTF-8- & In-Line-Cursor-Erweiterung in `tty::ldisc`

#### [MODIFY] [`crates/kernel/src/tty/ldisc.rs`](../../crates/kernel/src/tty/ldisc.rs)
- Erweitert `LineDiscipline` um:
  - `cursor_byte: usize` (immer auf einer gültigen UTF-8-Codepoint-Grenze `0..=line_buf.len()`),
  - `revision: u64` (inkrementiert bei jeder sichtbaren Änderung von Text oder Cursorposition für den
    `0-µs`-Dirty-Check im HUD!),
  - einen `4-Byte`-UTF-8- & CSI-Assembler für `COM1`-Byte-Streams (`push_rx_byte` setzt mehrteilige
    UTF-8-Sequenzen sowie `ESC [ A/B/C/D/H/F` und
    `ESC [ 3 ~` automatisch in dieselben Edit-Operationen um!),
  - `pub fn apply_decoded_key(&mut self, key: DecodedKey) -> LdiscEvent`:
    - `Unicode(ch)`: Fügt `ch.encode_utf8(...)` an `cursor_byte` ein (sofern
      `line_buf.len() + len <= MAX_LINE_BYTES`).
    - `Backspace`: Löscht den vollständigen UTF-8-Codepoint links von `cursor_byte`.
    - `Delete`: Löscht den vollständigen UTF-8-Codepoint rechts von `cursor_byte`.
    - `ArrowLeft` / `ArrowRight` / `Home` (`Ctrl+A`) / `End` (`Ctrl+E`): Verschiebt `cursor_byte` zeichengenau
      und liefert `LdiscEvent::LineMutated`.
    - `ArrowUp` / `ArrowDown`: Lädt `history_prev()` / `history_next()` direkt in `line_buf`, setzt
      `cursor_byte = line_buf.len()` und sendet auf
      `COM1` `\r\x1b[2Kferrum> <line>`.
    - `Control(0x15)` (`Ctrl+U`): Löscht bis Zeilenanfang; `Control(0x17)` (`Ctrl+W`): Löscht vorheriges Wort.
  - `pub fn current_line_str(&self) -> &str` & `pub fn cursor_char_index(&self) -> usize` (für exaktes
    Positionieren des `Cursor Plane`-Ember-Cursors
    in Zeichenspalten!).

---

### 4.3 USB-HID-Orchestrierung, Hotplug-Check & Scheduler-Verdrahtung

#### [MODIFY] [`crates/kernel/src/drivers/usb.rs`](../../crates/kernel/src/drivers/usb.rs)
- Erweitert `UsbSubsystem` um `pub keyboards: Vec<ActiveUsbKeyboard>`:
  ```rust
  pub struct ActiveUsbKeyboard {
      pub controller_idx: usize,
      pub dev_addr: u8,
      pub route: UsbRouteInfo,
      pub vendor_id: u16,
      pub product_id: u16,
      pub iface_num: u8,
      pub ep_addr: u8,
      pub max_packet: u16,
      pub interval_ms: u8,
      pub pipe: UsbPipeHandle,
      pub state: ferrum_hal::usb::hid::HidBootKeyboard,
      pub led_mask: u8,
      pub report_count: u64,
  }
  ```
- `bind_hid_keyboards(sub: &mut UsbSubsystem, plat: &mut dyn HalPlatform)`:
  - Durchsucht nach `enumerate_root_ports_into` (und nach jedem `rescan_ports`) alle enumerierten Geräte über
    alle Interfaces (`0..interface_count`)
    nach `InterfaceClass::HidKeyboard`, führt `SET_PROTOCOL(0)`, `SET_IDLE(0)`, `SET_REPORT(led_mask)` und
    `open_interrupt_in` aus und trägt jede
    Tastatur in `sub.keyboards` ein.
- `poll_hid_keyboards(sub: &mut UsbSubsystem, input_sys: &mut crate::input::InputSubsystem, now_ms: u64, plat: &mut dyn HalPlatform) -> usize`:
  - Pollt nicht-blockierend alle aktiven Keyboard-Pipes, übergibt gelesene Reports an
    `HidBootKeyboard::diff_report` →
    `input_sys.handle_transition(...)` und synchronisiert bei geänderter `CapsLock`-Maske sofort die
    Hardware-LED per `SET_REPORT`.
- `check_root_hotplug_nonblocking(sub: &mut UsbSubsystem) -> bool`:
  - Prüft alle `250 ms` über `port_status(port)` ohne Bus-Stall, ob sich `connected` gegenüber dem letzten
    Stand an einem Root-Port geändert hat
    (An-/Abstecken einer externen USB-Tastatur), und stößt nur bei tatsächlicher Änderung einen gezielten
    Port-Update + HUD-Card-Refresh an!

#### [MODIFY] [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs) & [`crates/kernel/src/hud_loop.rs`](../../crates/kernel/src/hud_loop.rs)
- Ergänzt `pub(crate) sched: crate::sched::CoopScheduler` und `pub(crate) input: crate::input::InputSubsystem`
  in `KernelRuntimeState` (In-Place-Init
  ohne Stack-Temporary) und registriert die 5 Standard-Tasks (`usb-hid-poll` `8 ms`, `kbd-typematic` `16 ms`,
  `hud-footer` `100 ms`, `usb-hotplug`
  `250 ms`, `rtc-solar` `1000 ms`).
- Bei `drivers::usb::poll_pending_irqs(&mut rt.usb) > 0` weckt `step_settled_hud_and_shell` sofort
  `rt.sched.wake_now(rt.usb_hid_task)` auf!
- Implementiert `#[inline(never)] fn redraw_prompt_row_in_place(...)` und
  `#[inline(never)] fn redraw_console_band_in_place(...)` sowie die
  `InputEventQueue -> tty_srv.ldisc`-Einspeisung in `poll_shell_and_commands`.

---

### 4.4 Neue `kbd`-Diagnosebefehle & QEMU-Hub-Test-Rig

#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../../crates/kernel/src/graphics/shell_cmd.rs) & [`crates/kernel/src/graphics/diag.rs`](../../crates/kernel/src/graphics/diag.rs)
- `diag.rs`: Formatiert in `render_pci_usb_cards` Geräte hinter Hubs mit Pfad-Notation (`P1.3.2->A4` statt nur
  `P1->A4`) und markiert gebundene
  Tastaturen mit `[KBD]`.
- `shell_cmd.rs`:
  - `kbd` / `kbd --status`: Listet alle aktiven USB-Tastaturen (HC, Hub-Route + TT, `VID:PID`,
    Endpoint/Intervall, aktives Layout `de`/`mac-de`/`us`,
    LED-Bitmaske, empfangene HID-Reports & Queue-Statistik).
  - `kbd layout auto | de | mac-de | us`: Schaltet das aktive Tastaturlayout live im Betrieb um!
  - `kbd rate <delay_ms> <interval_ms>`: Konfiguriert Typematic-Delay (`150..1000 ms`) und Intervall
    (`15..250 ms`).
  - `kbd --events`: Gibt die letzten `16` aufgezeichneten HID-Transitions (`t_ms`, `usage`, `action`, `mods`,
    `decoded`) zur schnellen
    Vor-Ort-Diagnose auf echter MacBook-Hardware aus.

#### [MODIFY] [`scripts/run-qemu.sh`](../../scripts/run-qemu.sh)
- Unterstützt über `QEMU_USB_KBD_BUS` zwei vollwertige Test-Topologien:
  - **Default (`xhci` + `ehci-hub`):** `usb-kbd` an `qemu-xhci` (`MSIX 0x40`) **und** ein zweites `usb-kbd`
    **hinter dem `usb-hub` an
    `ich9-usb-ehci1`** (`GSI 23 -> 0x41`, testet in jedem Lauf gleichzeitig `xHCI`-Interrupt-Rings **und**
    `EHCI`-High-Speed-Hub-Split-Transactions!).

---

## 5. Verifikation & Abnahmekriterien (Phase 6 / Gesamt-Abnahme M7)

1. **Vollständige Test-, Lint- & Stack-Pipeline:**
   - `python3 scripts/gen-jetbrains-spline-font.py --check`
   - `make check && make test && make clippy && make esp-release && make image-release` (`0` Warnungen,
     `check-stack-sizes.py` Exit-Code `0` auf
     `core2`, `ivy`, `broadwell`).
2. **Automatisierter QEMU-End-to-End-Test via QMP `send-key` + `screendump`:**
   - Bootet das Dual-Keyboard-Rig (`usb-kbd` direkt an `xHCI` + `usb-kbd` hinter `usb-hub` an `EHCI` → `lsusb`
     und HUD zeigen beide `[KBD]`-Geräte
     inkl. `P1.1->A2` am EHCI-Hub!).
   - Sendet über QMP `send-key` echte USB-HID-Tastendrücke:
     1. `k-b-d-ret` → On-Screen-Konsolenband zeigt die `KBD0`/`KBD1`-Statuszeilen; Ember-Cursor kehrt zum
        leeren Prompt zurück.
     2. Deutsche Layout-Sequenz (`Shift`, `AltGr`, Umlaut-Positionen `0x2F`/`0x33`/`0x34`/`0x2D`, `Backspace`,
        `ArrowLeft`, `ArrowUp`) → `screendump`
        beweist scharf gerenderte Zeichen `ä ö ü ß € @ | [ ] { }` in JetBrains Mono und einen exakt auf der
        Einfügespalte sitzenden Ember-Cursor.
     3. Key-Repeat-Test (`send-key` mit `hold-time: 650` ms) → Zeichen wird nach `400 ms` deterministisch
        mehrfach ausgegeben und stoppt sofort beim
        Release.
     4. Footer-Gegenprüfung im Idle nach dem Tippen: `120 fps`, `frame_us` unverändert niedrig, `BUDDY free`
        zeigt das abgeschlossene
        Stufe-A/B-Memory-Reclaim (`RWX = 0`).
3. **Echte MacBook-Hardware-Abnahme (separater `FERRUMOS`-USB-Stick via `./scripts/update-usb-efi.sh`):**
   - **Stufe 1 (Externe USB-Tastatur):** Test am externen USB-Port auf **`A1278`**, **`A1181`
     (`MacBook5,2`)**, **`A1425`** und **`A1502`**.
   - **Stufe 2 (Interne Apple-Tastatur):** Direkte Eingabe ohne externes Zubehör auf allen vier MacBooks
     (`EHCI -> 8087:0024 -> 0424:2513 -> Apple Keyboard` mit Split-Transactions auf `A1278`/`A1425`, `OHCI`
     auf `A1181`, `xHCI` auf `A1502`),
     Verifikation von `Option+L = @`, Umlauten, `< > |` vs. `^ °`, `CapsLock`-LED, `sched`/`mem` und sauberem
     `poweroff` per getipptem Befehl!
