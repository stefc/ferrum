# Backlog-Plan: Offene Restpunkte aus größtenteils umgesetzten Plänen

Dieses Dokument sammelt ausschließlich die noch offenen Folgepunkte aus Plänen, deren Hauptumfang bereits implementiert und verifiziert wurde (die
ursprünglichen Detailpläne wurden anschließend aus `docs/` entfernt).

---

## 1. MacBook A1181 (Restpunkte aus `a1181-plan.md`)

**Bereits umgesetzt & auf echtem `MacBook5,2` bestätigt:** Dual-EFI (`BOOTX64.EFI` SSE2 + dyn. AVX & `BOOTIA32.EFI` + `trampoline32.rs`),
`kernel.a1181` (Core 2 Duo ohne AVX/SSE4.1), `realtek.rs` (`10DE:0AC0` MCP79 + `ALC885`/`ALC889A` + `CORBRP_SELF_CLEAR`), GOP `1280×800`, `PAT-WC`,
NVRAM `BootConfig` (`2,0 s` Bootzeit, `101 fps`, Sound aktiv).

**Noch offen:**
- [ ] **32-Bit-EFI-NVRAM-Schreibpfad (`MacBook2,1`):** Mixed-Mode 64→32-Bit-Thunk (oder ESP-Fallback-Persistenz) für `SetVariable` auf
  32-Bit-EFI-Geräten. *(Aktuell übergibt `BOOTIA32.EFI` alle 5 Bytes read-only vor `ExitBootServices()`.)*
- [ ] **Ältere A1181-Audio-Hardware:** Unterstützung für Intel `ICH7-M` / `ICH8-M` (`8086:27D8` / `8086:284B`) + SigmaTel `STAC9221`
  (`MacBook2,1–4,1`).
- [ ] **End-to-End-Test auf 32-Bit-EFI (`OVMF32.fd` / `MacBook2,1`):** Verifikation von `BOOTIA32.EFI` → `trampoline32.rs` → `kernel.a1181` inkl.
  GMA-950-`UGA_DRAW` und Pipe-B-Stride.
- [ ] **Startup-Manager-Label auf `MacBook5,2` (`MB52.0088`, EFI `0x0001000A`):** `.disk_label` / `.disk_label_2x` (auch mit `mattrib +h` und 15
  reinen Mac-CLUT-Graustufen ohne `0xD5`) werden auf removable FAT32-USB ignoriert → zeigt weiter `"EFI Boot"`. Gegentest mit macOS-`bless --label`
  bzw. kleinem HFS+-Volume offen.

---

## 2. DDSP-Audio-Optimierung (Restpunkte aus `audio-ddsp-plan.md`)

**Bereits umgesetzt:** Ausbaustufe A komplett (`tools/audio-ddsp/` inkl. `rbj.py`, `stft_loss.py`, `dsp_model.py`, `codegen_rust.py`,
`optimize_stage_a.py` + Stage-A-Presets & Jury-/Schur-Stabilitätstests in [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs)).

**Noch offen (optional):**
- [ ] **Referenz-WAV-Optimierung (Stufe A):** Gezielte Optimierung der Stage-A-Parameter gegen lokale 48-kHz-Referenzaufnahmen.
- [ ] **Ausbaustufe B (optional):** Zeitvariante / per-Note-Hüllkurven- oder Filterparameter, sofern der zusätzliche Speicherbedarf im `no_std`-Binary
  gerechtfertigt ist.

---

## 3. „Forge Glass“-Terminalkonsole (Restpunkte aus `terminal-console-plan.md`)

**Bereits umgesetzt (M3):** `ferrum-hal-gpu` 3-Plane-Modell (`SoftPipe` + Gen7-Dry-Run), `Rex`-TTY-Grundgerüst (`crates/kernel/src/tty/`),
JetBrains-Mono-`RG8Unorm`-Acryl-Atlas, Live-Telemetrie-Footer, `COM1`-Diagnose-Shell, Magnet-Slide-In & 2-Plane-Exception-Modus.

**Noch offen (M4–M14-Evolutionspfad):**
- [ ] **Echter Hardware-3-Plane-Display-Flip:** Direkte Intel-Gen7-/Gen9-Display-Plane-Programmierung (`Primary` / `SpriteOverlay` / `Cursor`) statt
  reinem `SoftPipe`-Compositing.
- [ ] **Interaktive Tastatur-Eingabe (`M7`):** Anbindung der USB-HID-Tastatur an den TTY-Input-Buffer.
- [ ] **Vollständiges Terminal (`M12`/`M13`):** VT100-/ANSI-Escape-Sequenzen (`vte`) und Nerd-Font-Glyphen jenseits von ASCII `0x20..=0x7E`.
  *(Scrollback-Ringpuffer & Heap-Migration für `GlyphAtlas`/`SPRITE_OVERLAY_BUF`/`FOOTER_BAND_BUF` in M5 abgeschlossen.)*

---

## 4. Memory-Management (UEFI-Memory-Reclaim)

**Aktueller Stand (M5):** Der Zoned Binary Buddy Allocator ([`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)) übernimmt
`EfiConventionalMemory` (Typ 7) und führt nach dem ACPI-Parse gezielt `EfiACPIReclaimMemory` (Typ 9) per `mm::reclaim_acpi_memory()` zurück.
`EfiBootServicesCode/Data` (Typ 3/4), `EfiLoaderCode/Data` (Typ 1/2) und `EfiACPIMemoryNVS` (Typ 10) bleiben bewusst ausgespart (u. a. zum Schutz
aktiver Apple-EFI-/VT-d-Audio-DMA-Puffer auf `A1502`).

**Noch offen:**
- [ ] **Sicheres Reclaimen von `EfiBootServices*` & `EfiLoader*`:** Nach Abschluss der eigenen Treiber-/Audio- und IOMMU-Initialisierung diese
  Regionen gezielt dem `BuddyAllocator` zuführen (mit expliziter Exclusion laufender DMA-/Handoff-Puffer, insbesondere auf `A1502`/VT-d).
- [x] **Kernel-Stack auf `16 KiB` verkleinern (`.bss`- & Stack-Disziplin):** In M6 (`v0.6.0`) in [`crates/kernel/kernel.ld`](../crates/kernel/kernel.ld)
  auf **`16 KiB`** (`16.384 B` hinter `4-KiB`-Guard-Page) reduziert; große Strukturen (`KernelRuntimeState`, `HudRuntimeState`, `UsbBusInventory`,
  `PciDeviceInfo`) auf den Heap ausgelagert und `scripts/check-stack-sizes.py` eingeführt (`.bss` ≈ `344 KiB`). *Follow-up:* `kernel_main` weiter
  von `5,1–6,3 KiB` auf `<= 1.536 B` drücken.
- [ ] **Stack-Sentinel & Live-High-Watermark-Telemetrie (`16-KiB`-Kernel-Stack & `IST1`):** Beim frühen Kernel-Start (`_kernel_start` in
  [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)) den freien Stack-Bereich `__stack_bottom` bis unterhalb des aktiven `RSP` (optional
  auch den `32-KiB`-`DOUBLE_FAULT_STACK` / `IST1` in [`crates/kernel/src/arch/gdt.rs`](../crates/kernel/src/arch/gdt.rs)) mit einem Sentinel-Muster
  (z. B. `0xAA` / `0xAA55_AA55_AA55_AA55`) vorfüllen. Ein Cold-Scan (`#[inline(never)]`) ab `__stack_bottom` bis zum ersten überschriebenen Wort
  ermittelt die reale Peak-Stack-Auslastung (High-Watermark inkl. Apple-EFI-`SetVariable`-Aufrufen und tiefen Grafik-/USB-Pfaden) sowie den
  verbleibenden Headroom zur ungemappten `4-KiB`-`__stack_guard_page` und gibt sie im Shell-Befehl `mem`
  ([`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)) bzw. in `MmKpiSnapshot`
  ([`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)) aus (Software-Ziel: eigener Peak `<= 8–10 KiB` bei `16 KiB` Hardware-Stack).

---

## 5. Zeitzonen-Unterstützung (TZ-Tabelle & lokale Zeit)

**Aktueller Stand (M5):** `ferrum-hal-clock` liest die CMOS-RTC als UTC, berechnet den NOAA-Sonnenstand anhand der 3-Byte-`GeoPosition` (H3 Res 6) aus
dem NVRAM und rechnet UTC mit einer eingebetteten Zeitzonentabelle inkl. DST in lokale Zeit (`date`/`tz`/`clock` & Footer) um.

**Noch offen:**
- [ ] **Optionale Erweiterung der TZ-Regionen:** Bei Bedarf weitere feingranulare IANA-Zeitzonen-Regionen bzw. externe `tzdb.bin`-Unterstützung über
  die ESP ergänzen.

---

## 6. Interrupts, Timer & ACPI (Restpunkte aus M5)

**Bereits umgesetzt (M5 / `v0.5.0`):** Zero-copy `#![no_std]`-ACPI-Parser (RSDP/RSDT/XSDT/MADT/FADT inkl. DSDT-`_S5_`/HPET/MCFG),
`EfiACPIReclaimMemory`-Reclaim, 8259-PIC-Remapping/Maskierung, Local APIC & I/O-APIC, HPET-1000-Hz-Timer (`0x30`), Zero-SIMD-Clobber-IRQ-Fastpaths,
Hybrid-Pacer (`hlt`/RDTSC) sowie System-Shell (`acpi`, `timer`/`irq`/`uptime`, `reboot`, `poweroff`).

**Noch offen:**
- [ ] **Echte MacBook-Hardware-Verifikation (M5):** Verifikation von ACPI-Parser, PIC/LAPIC/IOAPIC, HPET-1000-Hz-Timer, Zero-SIMD-IRQs,
  `reboot`/`poweroff` und lokaler Zeitzone auf `A1181`, `A1278`, `A1425` und `A1502`.
- [ ] **Optionaler kooperativer Scheduler:** Einfacher kooperativer Task-/Coroutine-Scheduler auf Basis des `1000-Hz`-APIC-Timers (bei Bedarf für
  spätere Treiber- oder Shell-Jobs).

---

## 7. Tastatur-Layouts, NVRAM-Persistenz & Hardware-Shortcuts (Folgepunkte aus M7)

**Bereits umgesetzt (M7 / `v0.7.0` auf `dev`):** Nicht-blockierende USB-HID-Boot-Keyboards über `xHCI`/`EHCI` (inkl. Split-Interrupt `S/C-mask`)/`OHCI`
([`crates/hal-usb/src/hid.rs`](../crates/hal-usb/src/hid.rs)), `InputEventQueue<128>`, Software-Typematic (`400 ms` / `33 ms`), `DeIso`, `MacDeIso`
(`0x35`/`0x64`-Swap + `Option`-Ebene) sowie ein erstes `UsAnsi`-Basis-Mapping in
[`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) (`kbd layout auto|de|mac-de|us`).

**Noch offen:**
- [ ] **Vollständiger US-Tastatur-Support (`UsAnsi` / `MacUsAnsi`) & Live-Toggle `US <-> DE` per `Cmd + Space`:**
  - Ausbau des bisherigen `UsAnsi`-Basis-Mappings in [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) um `MacUsAnsi` und
    `LayoutPolicy::AutoUs` (analog zu `AutoDe` → `MacDeIso` bei `VID == 0x05AC`, sonst `DeIso`), sodass Mac-spezifische Navigation (`Cmd + Left/Right` →
    `Home`/`End` in `map_special_key`, aktuell noch auf `MacDeIso` beschränkt) auch auf US-MacBooks ohne den deutschen `0x35`/`0x64`-ISO-Tausch greift.
  - Globaler Layout-Umschalter **`Cmd + Space`** (`Modifiers::gui()` + Usage `0x2C` bei `KeyAction::Press`, ignoriert `Repeat`, ohne aktives
    `Ctrl`/`Alt`) in [`crates/kernel/src/input/mod.rs`](../crates/kernel/src/input/mod.rs) /
    [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs): schaltet direkt zwischen `DE` (`AutoDe`) und `US` (`AutoUs`) um, ohne ein
    Leerzeichen in `LineDiscipline` einzufügen, setzt offene Dead-Key-/Typematic-Zustände (`KeymapState::reset()`) zurück, aktualisiert die sichtbare
    Layout-Anzeige im „Forge Glass“-HUD (`[SYS]`-Zeile / `kbd`) und stößt gedebounced die NVRAM-Speicherung an.
- [ ] **NVRAM-Spezifikation ([`docs/NVRAM_SPEC.md`](NVRAM_SPEC.md)) um persistentes Keyboard-Layout erweitern + historische Layout-Recherche:**
  - **Hardware-Grund:** Apple-Topcases (`05AC:*`) melden im USB-HID-Deskriptor für fast alle europäischen ISO-Tastaturen pauschal
    `bCountryCode = 13` (`0x0D = International ISO`) und für US-ANSI `0` (`Not Localized`) bzw. `33`, weshalb das physisch aufgedruckte Layout
    (z. B. Deutsch QWERTZ vs. UK QWERTY vs. Französisch AZERTY) nicht allein aus USB-HID erkennbar ist.
  - **NVRAM-Erweiterung (`v1.1` → `v1.2`, `6 B` → `7 B`):** Da `BootConfig` (`1 B`), `ChimeVolume` (`1 B`), `GeoPosition` (`3 B`) und das in
    [`docs/NVRAM_SPEC.md` `v1.1`](NVRAM_SPEC.md) neu aufgenommene `DisplayBrightness` (`1 B`) bitgenau belegt und gemäß
    [`docs/NVRAM_SPEC.md` §2.1](NVRAM_SPEC.md) stabil eingefroren sind, wird unter derselben Vendor-GUID
    `a4197816-64ad-4d16-b3aa-c177894e8021` eine **fünfte unabhängige `1-Byte`-EFI-Variable** (z. B. `KeyboardLayout`, Attr `0x7`, Default
    `0x00 = Auto`) ergänzt (`2 Bits` physische Matrix `Auto/ANSI/ISO/JIS` + `6 Bits` Layout-ID `0..=63`). Beinhaltet `>= 1 s` Write-Debounce bei
    `Cmd + Space`-Wechseln, Clean-Shutdown-Flush, Erweiterung von [`crates/hal-nvram`](../crates/hal-nvram) sowie Handoff in `ferrum-common`
    (`FERRUM_BOOT_ABI_VERSION`-Bump inkl. Read-Only-Preload in `BOOTIA32.EFI`). Optional prüfen: Read-Only-Erststart-Fallback auf Apples NVRAM-Variable
    `prev-lang:kbd` (GUID `7C436110-AB2A-4BBB-A880-FE41995C9F82`), falls `KeyboardLayout` noch nicht existiert.
  - **Historische Tastaturlayout-Recherche (Ausgangsbasis für die `6-Bit`-ID-Tabelle der Spec):**
    - *Drei physische Apple-Tastenmatrizen:* **ANSI** (`101/102` Tasten, flache `Return`-Taste, z. B. `05AC:0252`/`0272`), **ISO** (`102/103` Tasten,
      vertikale `Return`-Taste + Zusatz-Key neben `LShift`, `0x35`/`0x64`-Swap, z. B. `05AC:0253`/`0273`) und **JIS** (Japanisch mit `¥ |` `0x89`,
      `_ ろ` `0x87` sowie Daumentasten `英数 Eisū` `0x91` & `かな Kana` `0x90`, z. B. `05AC:0254`/`0274`).
    - *Classic Mac OS (`KMAP`/`KCHR`, System 1–9 / ADB) bis Mac OS X (`uchr`/`.keylayout` & Apple-Bestellcodes):* Historische `KCHR`-Kern-IDs
      (`0` = U.S. `LL`, `1` = French `F`, `2` = British `B`, `3` = German `D`, die bis heute in `prev-lang:kbd` wie `en-US:0`, `en-GB:2`, `de-DE:3`,
      `ja-JP:19` weiterleben) sowie regionale Apple-Topcases: *Schweiz* (`SF`/`SG`, Dual-Label DE/FR `ä/à ö/é ü/è` ohne `ß`), *International English*
      (`Z`, ISO mit `§ ±`), *Belgisch* (`AB`, AZERTY), *Niederländisch* (`N`, historisch eigenes `ƒ`-Layout, später Int. English ISO), *Nordisch*
      (`S`/`K` Schwedisch/Finnisch `å ä ö`, `DK` Dänisch `æ ø å`, `H` Norwegisch `ø æ å`, Isländisch), *Spanisch* (`E` Castilian vs. `LA`
      Lateinamerika), *Portugiesisch* (`PO` ISO & `BR` ABNT2), *Mittel-/Osteuropa* (`PL` Polnisch, `CZ` Tschechisch, `MG` Ungarisch mit `0` links von
      `1`, `SL` Slowakisch, `CR` Kroatisch/Slowenisch, `RO` Rumänisch, `RS` Russisch ЙЦУКЕН vs. *Russian – PC*, `UA` Ukrainisch, `GR` Griechisch,
      `TQ`/`TF` Türkisch-Q vs. historisches Türkisch-F), *Naher Osten & Asien* (`AR` Arabisch, `HB` Hebräisch, Persisch ISIRI 2901, `J` JIS, `KH`
      Koreanisch 2-Set Hangul, `CH` Pinyin, `TA`/`ZP` Zhuyin/Bopomofo & Cangjie).
    - *USB-HID `bCountryCode` (`0..=35`, HID 1.11 §6.2.1):* Vollständige Referenz inkl. historischer Codes (`34` Yugoslavia, `31`/`35` Turkish-Q/F)
      und Abgleich mit Apples `Code 13`-Sammelbelegung.
    - *Historische Layout-Umbrüche & Ergonomie-Layouts:* Italienisch *QZERTY* (Classic-Mac-/Schreibmaschinen-Layout) vs. modernes *Italiano PRO*
      (QWERTY), Polnisch *Typewriter* (QWERTZ) vs. *Polish Pro* (QWERTY), klassisches Apple-AZERTY (`!` auf `8`, `@ #` oben links) vs. PC-AZERTY/AFNOR,
      Apple-DE (`@` auf `Option+L`) vs. PC-DE (`AltGr+Q`), sowie *U.S. International*, *Dvorak* (inkl. Mac-Klassiker *Dvorak – QWERTY ⌘*), *Colemak*
      und *NEO 2*.
- [ ] **Komfort-Umlaute, `ß` & `€` auf US-Tastaturen (`Right Fn` + `a/o/u/e`, Ultra-Fast-`ss` → `ß`, `"A` → `Ä`):**
  - Alle Zielglyphen (`ä ö ü Ä Ö Ü ß €`) liegen im 106-Glyphen-`GlyphAtlas` ([`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs))
    bereits gebacken vor; im US-Layout (`UsAnsi` / `MacUsAnsi`) werden drei schnelle Eingabewege ergänzt:
  - **1. `Rechte Fn-Taste` + `a`/`o`/`u` → `ä`/`ö`/`ü` (mit `Shift`/`CapsLock` → `Ä`/`Ö`/`Ü`) & `+ e` → `€` (optional `+ s` → `ß`):** Durchreichen des
    in [`crates/hal-usb/src/hid.rs`](../crates/hal-usb/src/hid.rs) bereits erfassten `apple_fn`-Bits (`raw[8] & 0x01`) in `HidKeyTransition` und
    `Modifiers` sowie Unterstützung des rechten Modifiers (`Right Option / Right Alt` `0xE6` bzw. Application/Compose `0x65`), da MacBooks
    (`A1181`..`A1502`) ihre physische `fn`-Taste unten **links** besitzen und externe PC-US-Tastaturen eine rechte `Fn`-Taste meist nur keyboard-intern
    auswerten, während rechts neben der Leertaste konsistent `Right Alt/Option` (`0xE6`) sendet.
  - **2. Sehr schnelles doppeltes `s` (`ss`) → `ß` (`sz`):** Zeitgesteuerter Double-Tap-Automat auf Basis des `1000-Hz`-Timers (`now_ms`), der
    ausschließlich bei zwei echten unmodifizierten `KeyAction::Press`-Anschlägen auf `'s'` (`Usage 0x16`, niemals bei Software-Typematic
    `KeyAction::Repeat`!) innerhalb eines sehr engen, via `kbd` konfigurier-/abschaltbaren Fensters (z. B. `<= 90..120 ms`) greift — bevorzugt per
    verzögerungsfreiem Sofort-Echo des ersten `'s'` und atomarem In-Place-Replace (`Backspace + 'ß'` in
    [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs)), inkl. Schutz gegen Fehltrigger bei Shell-Wörtern (`less`, `pass`, `ssh`).
  - **3. Anführungszeichen-Compose (`"a` → `ä`, `"A` → `Ä`, `"o` → `ö`, `"O` → `Ö`, `"u` → `ü`, `"U` → `Ü`, optional `"s` → `ß`):** Erweiterung des
    `DeadKey`-Automaten in [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) um `DeadKey::Diaeresis` (`"` auf `Shift + '` im
    US-Layout), shell-sicher ausgelegt: `"` + `Space` ergibt `"`, `"` + Nicht-Umlaut (z. B. `"h` in `echo "hello"`) flusht verlustfrei beide Zeichen
    (`KeyDecodeResult::two('"', 'h')`), und `"` + `Enter` flusht das schließende `"` vor dem Absenden der Befehlszeile.
- [ ] **`Fn + PowerOn` schaltet den Rechner sauber aus (`ACPI S5 Poweroff`):**
  - Verhindert versehentliches Ausschalten bei kurzem Einzeldruck auf die Power-Taste (besonders auf `A1425`/`A1502`/`A1708`, wo `Power` direkt oben
    rechts über `Backspace` im Tastenfeld liegt) und löst bei gehaltenem **`Fn + PowerOn`** sofort einen sauberen Software-Shutdown aus:
  - **Hardware-Erkennung über alle Zielgeräte:**
    - *ACPI Fixed-Feature Power Button (`A1181`, `A1278`, `A1425`, `A1502`, QEMU):* Erweiterung von `FadtInfo` in
      [`crates/kernel/src/arch/acpi.rs`](../crates/kernel/src/arch/acpi.rs) um `pm1a_evt_blk` / `pm1b_evt_blk` (bzw. `x_pm1a_evt_blk`) und Polling von
      `PM1a_STS.PWRBTN_STS` (`Bit 8`, strikt **`RW1C`**: zum Quittieren eines Einzel-Drucks ohne `Fn` gezielt `1 << 8` schreiben, niemals
      Read-Modify-Write!) verknüpft mit aktivem `apple_fn`-Status aus `ferrum-hal-usb`.
    - *USB-HID Power-Usages (`A1425`/`A1502`-Topcase, externe Tastaturen, QEMU):* Zusätzliche Auswertung von HID Keyboard Page `0x07` Usage `0x66`
      (`Keyboard Power`) sowie Generic Desktop `0x01:0x81` (`System Power Down`) / Consumer `0x0C:0x0030` (`Power`) bei aktivem `Fn`.
  - **Kontrollierter Shutdown-Pfad:** Laufendes HDA-Audio stoppen (`AudioOutput::stop`), offene gedebouncte NVRAM-Writes (`ChimeVolume`,
    `DisplayBrightness`, `KeyboardLayout`) flushen, `[PWR] Fn+Power -> ACPI S5 shutdown` loggen und
    [`arch::power::poweroff(&rt.acpi)`](../crates/kernel/src/arch/power.rs) (`SLP_TYPa | SLP_EN` auf `PM1a_CNT`/`PM1b_CNT` inkl. QEMU-Fallback)
    ausführen.
- [ ] **`Fn + F1` / `Fn + F2` regeln die Helligkeit des internen Bildschirms mit NVRAM-Persistenz (`DisplayBrightness`, `NVRAM_SPEC.md` `v1.1`):**
  - **Tastenverarbeitung (vor `LineDiscipline`):** Apple-`Fn` (`apple_fn`-Bit `raw[8] & 0x01` aus [`crates/hal-usb/src/hid.rs`](../crates/hal-usb/src/hid.rs))
    + `F1` (Usage `0x3A`, dunkler) bzw. `F2` (Usage `0x3B`, heller) in [`crates/kernel/src/input/mod.rs`](../crates/kernel/src/input/mod.rs) /
    [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) abfangen; optional `Shift`/`Option` für feinere Stufen.
  - **Hardware-Backlight-Pfad (modellspezifisch feature-gegatet je `kernel.<modell>`):**
    - *Intel iGPU PWM (`A1278` HD 3000/4000, `A1425` HD 4000, `A1502` Iris 5100/6100):* Steuerung über `BLC_PWM_CTL` / `BLC_PWM_PCH_CTL2` unter
      Erhalt der firmwareseitigen PWM-Frequenz (bei Bedarf Apple-GMUX-/SMC-Fallback prüfen).
    - *Nvidia MCP79 / GeForce 9400M (`A1181` `MacBook5,2`):* Eigener Apple-SMC-/NV-PWM-Pfad (kein Intel-PWM-Code in `kernel.a1181`).
    - *QEMU / externes Display ohne internes Panel:* Sauberer Software-/No-Op-Fallback mit Log-/HUD-Rückmeldung (optional Shell-Befehl
      `backlight [0..255]`).
  - **NVRAM-Persistenz gemäß [`docs/NVRAM_SPEC.md` §6](NVRAM_SPEC.md) (`v1.1`, `6 B` gesamt):** Neue `1-Byte`-Variable **`DisplayBrightness`**
    (Vendor-GUID `a4197816-64ad-4d16-b3aa-c177894e8021`, Attr `0x00000007`, Default `0x80`, normalisiert `0..=255`). Änderungen sofort im RAM und
    auf der Backlight-Hardware anwenden; NVRAM-Write gedebounced (`>= 1 s` Ruhezeit nach der letzten Änderung, niemals pro `KeyAction::Repeat`-Schritt)
    sowie Flush bei sauberem Shutdown. Beim Boot sicheren Mindestwert (`BRIGHTNESS_MIN_BOOT = 0x10`) erzwingen, damit ein auf `0x00` abgedunkeltes
    Panel nach Neustart lesbar bleibt. Beinhaltet Erweiterung von [`crates/hal-nvram`](../crates/hal-nvram) sowie (bei Preload im Bootloader)
    `FERRUM_BOOT_ABI_VERSION`-Bump inkl. Read-Only-Preload in `BOOTIA32.EFI`.

---

## 8. Technische Schulden & Architektur-Diskrepanzen (Top-5-Tickets, Stand `v0.7.0`)

- [ ] **`[TD-01]` `xHCI`-Endpoint- & Slot-Lifecycle bei Hotplug/Rescan (`STOP_ENDPOINT`, `DISABLE_SLOT` & DMA-Freigabe):**
  `XhciController::close_interrupt_pipe` ([`crates/hal-usb/src/xhci.rs`](../crates/hal-usb/src/xhci.rs)) löscht bisher nur den Software-Slot ohne
  `STOP_ENDPOINT`/Deconfigure (aktiver Endpoint-DMA läuft weiter → `Context State Error` beim Rebind), und `assign_hardware_address_routed` leakt bei
  jedem `usb --rescan` bzw. `250-ms`-Hotplug neue Hardware-Slots samt je `2 × 4-KiB`-`ZoneDma32`-Seiten bis zu `UsbError::NoSlots` (auch bei
  `ADDRESS_DEVICE`-Fehlern). *Ziel:* Vollständiger Hardware-Teardown (`STOP_ENDPOINT`, `DISABLE_SLOT`, `DCBAA`-Reset, `plat.free_pages`) inkl.
  Fehler-Rollback.
- [x] **`[TD-02]` PCIe-`MCFG`-ECAM über Bus `3` hinaus öffnen & synchronisierten `HybridPciBus` zentralisieren (M8-Voraussetzung):**
  *In Milestone M8 (`v0.8.0`, `3050fa0`) umgesetzt:* `MCFG`-ECAM wird über Bus `3` hinaus geöffnet (`Bus 04` für `Samsung 144D:A80D` NVMe auf echtem
  `A1502` bestätigt) und über einen zentralen, per `IrqSpinLock` geschützten `HybridPciBus` im `KernelRuntimeState` für alle Treiberpfade
  bereitgestellt.
- [ ] **`[TD-03]` Gespaltene Kernel-Crate-Wurzel (`lib.rs` vs. `main.rs`), Modul-Attrappen & `256-KiB`-`.bss`-Altlast bereinigen:**
  [`crates/kernel/src/lib.rs`](../crates/kernel/src/lib.rs) und [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs) kompilieren zwei
  divergierende Modulbäume: `lib.rs` bindet leere/veraltete Sprint-1/3-Stubs (`fs/`, `shell/`, `terminal/`, `audio::KernelHalPlatform`) ein, lässt
  aber `runtime.rs`, `hud_loop.rs`, `panic.rs` und `platform.rs` (`~3.640 LOC`) ohne Host-Test-/`--lib`-Clippy-Abdeckung, während die echte Shell
  (`1.225 Z.`) unter [`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs) im Grafik-Modul liegt und
  `CURSOR_PLANE_BUF` (`256 KiB` `static mut`, ~80 % von `.bss`) im Crash-Pfad (`panic.rs`) gar nicht verwendet wird. *Ziel:* Einheitlicher Modulbaum
  (`shell_cmd` → `shell/`), Entfernung toter Stubs/`static mut`-Globals und Verkleinerung bzw. Heap-Migration von `CURSOR_PLANE_BUF`.
- [ ] **`[TD-04]` Echte `CoopScheduler`-Anbindung mit sofortigem IRQ-Wakeup & konsistente HUD-Dirty-Restauration:**
  In [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) sind `HudFooter10Hz` und `RtcSolar1Hz` im `CoopScheduler` leere No-Ops
  (`0 µs` Schein-Telemetrie neben separaten Frame-Zählern), `pace_frame` schläft nach PCI-/USB-IRQs bis zur Grafik-Frame-Deadline (`8,3..16,7 ms`)
  weiter statt `PCI_IRQ_PENDING` und `CriticalInput`-Tasks sofort abzuarbeiten, und `clear_and_restore_sprite_band` nutzt eine dritte, abweichende
  Smoked-Paper-Glass-Formel ohne `PixelFormat::Rgb`-Behandlung und ohne `SPRITE_DEFAULT_COLOR_KEY`-Kollisionsschutz. *Ziel:* Echte Scheduler-Taktung,
  sofortiger IRQ-Breakout in `pace_frame` und eine einzige farbformat-/colorkey-sichere Glas-Restaurationsfunktion.
- [ ] **`[TD-05]` Konsolidierung von Font-/GPU-/Target-Altlasten, Call-Graph-Stack-Check & Release-/Doku-Synchronisation:**
  Drei parallele Font-Pfade (`common::font`, `jetbrains_mono_data`, unangebundenes `FGF` in [`scripts/fgf-encoder.py`](../scripts/fgf-encoder.py)),
  ein leeres `virtio-gpu`-Cargo-Feature, dateiweites `#![allow(dead_code, clippy::all)]` in
  [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs), verwaistes
  [`targets/x86_64-unknown-uefi-avx.json`](../targets/x86_64-unknown-uefi-avx.json), fehlende Call-Chain-Summenprüfung in
  [`scripts/check-stack-sizes.py`](../scripts/check-stack-sizes.py) (`splash.rs`-Einzelframes bei `1.984 / 2.048 B`), irreführende
  `ferrumos-a1278.img`-Benennung für das universelle Multi-Target-Image in [`.github/workflows/release.yml`](../.github/workflows/release.yml)
  sowie deutlicher Doku-Drift in [`README.md`](../README.md), [`docs/architecture.md`](architecture.md) und
  [`docs/roadmap.md`](roadmap.md). *Ziel:* Tote Features/Targets abbauen, Lints & Call-Graph-Stack-Gate schärfen, Release-Artefakte neutral
  benennen und Kerndokumentation auf `v0.7.0`-Stand synchronisieren.

---

## 9. Technische Schulden aus Milestone 8 (Top-5-Tickets, Stand `v0.8.0`)

- [ ] **`[TD-06]` `USB-BOT`-Unterstützung auf `OHCI` (`A1181` `MacBook5,2`) & Bulk-Hotplug-Cleanup:**
  [`crates/hal-usb/src/bot.rs`](../crates/hal-usb/src/bot.rs) unterstützt bisher `xHCI` und `EHCI`, aber noch keine `OHCI`-Bulk-ED/TD-Pipes für
  Full-Speed-Massenspeicher am `A1181`; zudem fehlt beim Abziehen/Wiedereinstecken eines USB-Sticks ein sauberer Deregister-/Pipe-Close-Pfad im
  `BlockSubsystem` (ergänzt `[TD-01]`). *Ziel:* `OHCI`-Bulk-Transport und sicherer Hotplug-Teardown inkl. Deregistrierung aus der Block-Registry.
- [ ] **`[TD-07]` VT-d-/IOMMU-Pfade & Apple-NVMe-`FLUSH`/`FLR`-Hardening auf `A1502` (`MacBookPro12,1`):**
  Auf `A1502` sind `DMAR` (`39b`, `INTR_REMAP=1`, `X2APIC_OPT_OUT=1`) und der Samsung-NVMe-Controller (`144D:A80D`, `VS 2.0`, Bus `04`) aktiv.
  *Ziel:* Vor produktiven M9-Schreiboperationen auf SSDs explizite `NVMe FLUSH`-Integration beim `ACPI S5`-Shutdown, gehärtete `D3`/`FLR`-Reset-Timeouts
  und eine dokumentierte IOMMU-/DMA-Grenzprüfung nachziehen.
- [ ] **`[TD-08]` AHCI-/NVMe-Completion per IRQ/MSI-X & Multi-Sector-PRDT-/PRP-Chaining:**
  [`crates/hal-storage/src/ahci/port.rs`](../crates/hal-storage/src/ahci/port.rs) und
  [`crates/hal-storage/src/nvme/mod.rs`](../crates/hal-storage/src/nvme/mod.rs) nutzen aktuell synchrone Einzel-Queue-Completions per Polling.
  *Ziel:* Interrupt-gestützte Completion (MSI/MSI-X) und effizienteres Multi-Sektor-Streaming als Grundlage für schnelles FAT32-/WAV-/Font-Laden in
  M9–M12 ohne Vergrößerung des `16-KiB`-Stacks.
- [ ] **`[TD-09]` Modularisierung von [`crates/kernel/src/drivers/storage.rs`](../crates/kernel/src/drivers/storage.rs) (`1.175 LOC`):**
  Controller-Discovery, `AHCI`/`NVMe`/`USB-BOT`-Adapter, GPT-Scanning, Write-Guard und Shell-Formatierung liegen aktuell in einer einzelnen Datei.
  *Ziel:* Aufteilung in `drivers/storage/{mod,ahci,nvme,usb_bot,registry}.rs` für bessere Wartbarkeit und isolierte Host-Unit-Tests in M9.
- [ ] **`[TD-10]` Automatisierter Storage-QEMU-Smoke-Test (`make-qemu-test-disks.py`):**
  Die M8-End-to-End-Matrix (`sata0`, `sata1`, `usb0`, `usb1`, `nvme0n1` `512 B` + `4Kn`, `WPROT` auf `Apple-APFS`, `TEST-WRITE PASS`) läuft bisher
  manuell über [`scripts/run-qemu.sh`](../scripts/run-qemu.sh). *Ziel:* Ein reproduzierbares `Makefile`-Target bzw. ein leichtgewichtiger
  Smoke-Test-Lauf als Regressionsschutz vor M9 (`FAT32`).

---

## 10. Prompt-Navigation, Cursor-Physik & ELF64-Signatur-Note

- [ ] **Physische Cursor-Animation (`Home` / `End`) & pulsierende größere Aura:**
  - Beim Sprung an den Zeilenanfang (`Home` / `Cmd+←`) bzw. das Zeilenende (`End` / `Cmd+→`) springt der Ember-Textcursor in
    [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) aktuell verzögerungsfrei auf die Zielspalte und wirkt statisch.
  - **Zielverhalten:**
    - *Bewegungsphysik (`Home` / `End`):* Der Cursor soll sich *physisch* anfühlen — beim Start nimmt er über eine kurze Anfahrphase Geschwindigkeit
      auf (**Ease-In / Trägheit**) und bremst unmittelbar vor dem Ziel ab, um wie von einem Magneten angezogen **präzise auf der Zielzelle
      einzurasten** (sanft gedämpfter Snap ohne störendes Nachschwingen oder Überschießen über die Prompt-Grenzen).
    - *Pulsieren & größere Aura:* Im Stillstand (und dezent auch während der Bewegung) pulsiert der Ember-Cursor weich mit einer **sichtbar
      größeren, radial abfallenden Glow-Aura** über die benachbarten Pixel hinaus (analog zum „Forge Glass“-Ember-Stil, ohne die Lesbarkeit der
      Nachbarzeichen zu beeinträchtigen).
  - **Umsetzungshinweise:**
    - Getrennte **logische** Cursorposition in [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) (Tastatureingaben wirken sofort
      am Ziel!) und **visuelle** Sub-Pixel-Cursorposition (`f32`/`Fixed-Point`, getaktet über `RDTSC` bei `120 Hz`).
    - Beibehaltung der kontrastinvertierenden Darstellung (`best_contrast_ink_rgb`) auf der aktiven Zelle sowie **erweiterte
      Dirty-Rect-Restauration** für den gesamten Aura-Radius (ausschließlich aus RAM-Backbuffer / Glas-Restaurationsfunktion, keine VRAM-Reads,
      ohne Flackern oder Rückstände); Unterbrechung/Sofort-Retargeting, falls während der Bewegung weitere Tasten gedrückt werden.
- [ ] **Wortweises Springen im Prompt per `Option + Left` / `Option + Right`:**
  - In [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) und
    [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) soll `Option + ←` (bzw. `Alt + ←` auf PC-Tastaturen) den Cursor an den
    Anfang des vorherigen Wortes und `Option + →` (`Alt + →`) an das Ende bzw. den Anfang des nächsten Wortes bewegen.
  - **Wortgrenzen-Regeln:** Konsistentes Verhalten bei mehrfachen Leerzeichen, Pfadtrennern (`/`, `-`, `.`) sowie UTF-8-Sonderzeichen/Umlauten
    (`ä ö ü Ä Ö Ü ß €`); optional kompatibel mit der physischen Cursor-Animation (oder direkter kurzer Snap bei Einzelsprüngen).
- [ ] **Ed25519-Signatur direkt in der Executable als `ELF64`-Note ablegen (`.note.ferrum.sig`):**
  - Aktuell kapselt [`scripts/pack-kernel.py`](../scripts/pack-kernel.py) die Ed25519-Signatur ausschließlich im äußeren `FRLZ4K\0\x02`-Container
    (`88 B`-Header); die entpackte bzw. unkomprimierte `ELF64`-Datei selbst trägt ihre Signatur nicht mit sich.
  - **Zielverhalten:** Die Ed25519-Signatur (`64 B` + Signatur-Metadaten wie Algorithmus-/Key-ID) wird zusätzlich bzw. primär als standardkonforme
    **`ELF64`-`PT_NOTE`-Section** (z. B. `.note.ferrum.sig`, Owner `"FERRUM"`, `n_type = 0x4652_5349`) direkt in die ausführbare `ELF64`-Datei
    eingebettet.
  - **Umsetzungshinweise:**
    - Signier-Workflow (`scripts/sign-kernel.py` / `scripts/pack-kernel.py`): Signatur über den kanonischen Dateiinhalt bzw. alle ladbaren
      `PT_LOAD`-Segmente berechnen, während der Note-Payload beim Hashen deterministisch ausgenommen oder auf Nullen gesetzt wird (kein
      Zirkelschluss).
    - Verifikations-Workflow in `crates/boot` (`ferrum_common::ed25519`, `#![forbid(unsafe_code)]`): `PT_NOTE`-Parsing mit strengen Bounds-Checks
      gegen den Public Key (`config/kernel-signing.pub`); Abwärtskompatibilität/Migrationspfad zu `FRLZ4K v2` sowie `Host-Unit-Tests` für manipulierte
      Segmente, fehlende Note und falsche Key-ID einplanen.
