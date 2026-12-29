# Backlog-Plan: Offene Restpunkte aus größtenteils umgesetzten Plänen

Dieses Dokument sammelt ausschließlich die noch offenen Folgepunkte aus Plänen, deren Hauptumfang bereits
implementiert und verifiziert wurde (die
ursprünglichen Detailpläne wurden anschließend aus `docs/` entfernt).

---

## 1. MacBook A1181 (Restpunkte aus `a1181-plan.md`)

**Bereits umgesetzt & auf echtem `MacBook5,2` bestätigt:** Dual-EFI (`BOOTX64.EFI` SSE2 + dyn. AVX &
`BOOTIA32.EFI` + `trampoline32.rs`),
`kernel.a1181` (Core 2 Duo ohne AVX/SSE4.1), `realtek.rs` (`10DE:0AC0` MCP79 + `ALC885`/`ALC889A` +
`CORBRP_SELF_CLEAR`), GOP `1280×800`, `PAT-WC`,
NVRAM `BootConfig` (`2,0 s` Bootzeit, `101 fps`, Sound aktiv).

**Noch offen:**
- [ ] **32-Bit-EFI-NVRAM-Schreibpfad (`MacBook2,1`):** Mixed-Mode 64→32-Bit-Thunk (oder
  ESP-Fallback-Persistenz) für `SetVariable` auf
  32-Bit-EFI-Geräten. *(Aktuell übergibt `BOOTIA32.EFI` alle 5 Bytes read-only vor `ExitBootServices()`.)*
- [ ] **Ältere A1181-Audio-Hardware:** Unterstützung für Intel `ICH7-M` / `ICH8-M` (`8086:27D8` / `8086:284B`)
  + SigmaTel `STAC9221`
  (`MacBook2,1–4,1`).
- [ ] **End-to-End-Test auf 32-Bit-EFI (`OVMF32.fd` / `MacBook2,1`):** Verifikation von `BOOTIA32.EFI` →
  `trampoline32.rs` → `kernel.a1181` inkl.
  GMA-950-`UGA_DRAW` und Pipe-B-Stride.
- [ ] **Startup-Manager-Label auf `MacBook5,2` (`MB52.0088`, EFI `0x0001000A`):** `.disk_label` /
  `.disk_label_2x` (auch mit `mattrib +h` und 15
  reinen Mac-CLUT-Graustufen ohne `0xD5`) werden auf removable FAT32-USB ignoriert → zeigt weiter
  `"EFI Boot"`. Gegentest mit macOS-`bless --label`
  bzw. kleinem HFS+-Volume offen.

---

## 2. DDSP-Audio-Optimierung (Restpunkte aus `audio-ddsp-plan.md`)

**Bereits umgesetzt:** Ausbaustufe A komplett (`tools/audio-ddsp/` inkl. `rbj.py`, `stft_loss.py`,
`dsp_model.py`, `codegen_rust.py`,
`optimize_stage_a.py` + Stage-A-Presets & Jury-/Schur-Stabilitätstests in
[`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs)).

**Noch offen (optional):**
- [ ] **Referenz-WAV-Optimierung (Stufe A):** Gezielte Optimierung der Stage-A-Parameter gegen lokale
  48-kHz-Referenzaufnahmen.
- [ ] **Ausbaustufe B (optional):** Zeitvariante / per-Note-Hüllkurven- oder Filterparameter, sofern der
  zusätzliche Speicherbedarf im `no_std`-Binary
  gerechtfertigt ist.

---

## 3. „Forge Glass“-Terminalkonsole (Restpunkte aus `terminal-console-plan.md`)

**Bereits umgesetzt (M3):** `ferrum-hal-gpu` 3-Plane-Modell (`SoftPipe` + Gen7-Dry-Run), `Rex`-TTY-Grundgerüst
(`crates/kernel/src/tty/`),
JetBrains-Mono-`RG8Unorm`-Acryl-Atlas, Live-Telemetrie-Footer, `COM1`-Diagnose-Shell, Magnet-Slide-In &
2-Plane-Exception-Modus.

**Noch offen (M4–M14-Evolutionspfad):**
- [ ] **Echter Hardware-3-Plane-Display-Flip:** Direkte Intel-Gen7-/Gen9-Display-Plane-Programmierung
  (`Primary` / `SpriteOverlay` / `Cursor`) statt
  reinem `SoftPipe`-Compositing.
- [ ] **Interaktive Tastatur-Eingabe (`M7`):** Anbindung der USB-HID-Tastatur an den TTY-Input-Buffer.
- [ ] **Vollständiges Terminal (`M12`/`M13`):** VT100-/ANSI-Escape-Sequenzen (`vte`) und Nerd-Font-Glyphen
  jenseits von ASCII `0x20..=0x7E`.
  *(Scrollback-Ringpuffer & Heap-Migration für `GlyphAtlas`/`SPRITE_OVERLAY_BUF`/`FOOTER_BAND_BUF` in M5
  abgeschlossen.)*

---

## 4. Memory-Management (UEFI-Memory-Reclaim)

**Aktueller Stand (M5):** Der Zoned Binary Buddy Allocator
([`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)) übernimmt
`EfiConventionalMemory` (Typ 7) und führt nach dem ACPI-Parse gezielt `EfiACPIReclaimMemory` (Typ 9) per
`mm::reclaim_acpi_memory()` zurück.
`EfiBootServicesCode/Data` (Typ 3/4), `EfiLoaderCode/Data` (Typ 1/2) und `EfiACPIMemoryNVS` (Typ 10) bleiben
bewusst ausgespart (u. a. zum Schutz
aktiver Apple-EFI-/VT-d-Audio-DMA-Puffer auf `A1502`).

**Noch offen:**
- [ ] **Sicheres Reclaimen von `EfiBootServices*` & `EfiLoader*`:** Nach Abschluss der eigenen Treiber-/Audio-
  und IOMMU-Initialisierung diese
  Regionen gezielt dem `BuddyAllocator` zuführen (mit expliziter Exclusion laufender DMA-/Handoff-Puffer,
  insbesondere auf `A1502`/VT-d).
- [x] **Kernel-Stack auf `16 KiB` verkleinern (`.bss`- & Stack-Disziplin):** In M6 (`v0.6.0`) in
  [`crates/kernel/kernel.ld`](../crates/kernel/kernel.ld)
  auf **`16 KiB`** (`16.384 B` hinter `4-KiB`-Guard-Page) reduziert; große Strukturen (`KernelRuntimeState`,
  `HudRuntimeState`, `UsbBusInventory`,
  `PciDeviceInfo`) auf den Heap ausgelagert und `scripts/check-stack-sizes.py` eingeführt (`.bss` ≈
  `344 KiB`). *Follow-up:* `kernel_main` weiter
  von `5,1–6,3 KiB` auf `<= 1.536 B` drücken.
- [ ] **Stack-Sentinel & Live-High-Watermark-Telemetrie (`16-KiB`-Kernel-Stack & `IST1`):** Beim frühen
  Kernel-Start (`_kernel_start` in
  [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)) den freien Stack-Bereich `__stack_bottom` bis
  unterhalb des aktiven `RSP` (optional
  auch den `32-KiB`-`DOUBLE_FAULT_STACK` / `IST1` in
  [`crates/kernel/src/arch/gdt.rs`](../crates/kernel/src/arch/gdt.rs)) mit einem Sentinel-Muster
  (z. B. `0xAA` / `0xAA55_AA55_AA55_AA55`) vorfüllen. Ein Cold-Scan (`#[inline(never)]`) ab `__stack_bottom`
  bis zum ersten überschriebenen Wort
  ermittelt die reale Peak-Stack-Auslastung (High-Watermark inkl. Apple-EFI-`SetVariable`-Aufrufen und tiefen
  Grafik-/USB-Pfaden) sowie den
  verbleibenden Headroom zur ungemappten `4-KiB`-`__stack_guard_page` und gibt sie im Shell-Befehl `mem`
  ([`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)) bzw. in
  `MmKpiSnapshot`
  ([`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)) aus (Software-Ziel: eigener Peak
  `<= 8–10 KiB` bei `16 KiB` Hardware-Stack).

---

## 5. Zeitzonen-Unterstützung (TZ-Tabelle & lokale Zeit)

**Aktueller Stand (M5):** `ferrum-hal-clock` liest die CMOS-RTC als UTC, berechnet den NOAA-Sonnenstand anhand
der 3-Byte-`GeoPosition` (H3 Res 6) aus
dem NVRAM und rechnet UTC mit einer eingebetteten Zeitzonentabelle inkl. DST in lokale Zeit
(`date`/`tz`/`clock` & Footer) um.

**Noch offen:**
- [ ] **Optionale Erweiterung der TZ-Regionen:** Bei Bedarf weitere feingranulare IANA-Zeitzonen-Regionen bzw.
  externe `tzdb.bin`-Unterstützung über
  die ESP ergänzen.

---

## 6. Interrupts, Timer & ACPI (Restpunkte aus M5)

**Bereits umgesetzt (M5 / `v0.5.0`):** Zero-copy `#![no_std]`-ACPI-Parser (RSDP/RSDT/XSDT/MADT/FADT inkl.
DSDT-`_S5_`/HPET/MCFG),
`EfiACPIReclaimMemory`-Reclaim, 8259-PIC-Remapping/Maskierung, Local APIC & I/O-APIC, HPET-1000-Hz-Timer
(`0x30`), Zero-SIMD-Clobber-IRQ-Fastpaths,
Hybrid-Pacer (`hlt`/RDTSC) sowie System-Shell (`acpi`, `timer`/`irq`/`uptime`, `reboot`, `poweroff`).

**Noch offen:**
- [ ] **Echte MacBook-Hardware-Verifikation (M5):** Verifikation von ACPI-Parser, PIC/LAPIC/IOAPIC,
  HPET-1000-Hz-Timer, Zero-SIMD-IRQs,
  `reboot`/`poweroff` und lokaler Zeitzone auf `A1181`, `A1278`, `A1425` und `A1502`.
- [ ] **Optionaler kooperativer Scheduler:** Einfacher kooperativer Task-/Coroutine-Scheduler auf Basis des
  `1000-Hz`-APIC-Timers (bei Bedarf für
  spätere Treiber- oder Shell-Jobs).

---

## 7. Tastatur-Layouts, NVRAM-Persistenz & Hardware-Shortcuts (Folgepunkte aus M7)

**Bereits umgesetzt (M7 / `v0.7.0` auf `dev`):** Nicht-blockierende USB-HID-Boot-Keyboards über `xHCI`/`EHCI`
(inkl. Split-Interrupt
`S/C-mask`)/`OHCI`
([`crates/hal-usb/src/hid.rs`](../crates/hal-usb/src/hid.rs)), `InputEventQueue<128>`, Software-Typematic
(`400 ms` / `33 ms`), `DeIso`, `MacDeIso`
(`0x35`/`0x64`-Swap + `Option`-Ebene) sowie ein erstes `UsAnsi`-Basis-Mapping in
[`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) (`kbd layout auto|de|mac-de|us`).

**Noch offen:**
- [ ] **Vollständiger US-Tastatur-Support (`UsAnsi` / `MacUsAnsi`) & Live-Toggle `US <-> DE` per
  `Cmd + Space`:**
  - Ausbau des bisherigen `UsAnsi`-Basis-Mappings in
    [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) um `MacUsAnsi` und
    `LayoutPolicy::AutoUs` (analog zu `AutoDe` → `MacDeIso` bei `VID == 0x05AC`, sonst `DeIso`), sodass
    Mac-spezifische Navigation (`Cmd + Left/Right`
    →
    `Home`/`End` in `map_special_key`, aktuell noch auf `MacDeIso` beschränkt) auch auf US-MacBooks ohne den
    deutschen `0x35`/`0x64`-ISO-Tausch
    greift.
  - Globaler Layout-Umschalter **`Cmd + Space`** (`Modifiers::gui()` + Usage `0x2C` bei `KeyAction::Press`,
    ignoriert `Repeat`, ohne aktives
    `Ctrl`/`Alt`) in [`crates/kernel/src/input/mod.rs`](../crates/kernel/src/input/mod.rs) /
    [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs): schaltet direkt zwischen `DE`
    (`AutoDe`) und `US` (`AutoUs`) um, ohne ein
    Leerzeichen in `LineDiscipline` einzufügen, setzt offene Dead-Key-/Typematic-Zustände
    (`KeymapState::reset()`) zurück, aktualisiert die sichtbare
    Layout-Anzeige im „Forge Glass“-HUD (`[SYS]`-Zeile / `kbd`) und stößt gedebounced die NVRAM-Speicherung
    an.
- [ ] **NVRAM-Spezifikation ([`docs/NVRAM_SPEC.md`](NVRAM_SPEC.md)) um persistentes Keyboard-Layout erweitern
  + historische Layout-Recherche:**
  - **Hardware-Grund:** Apple-Topcases (`05AC:*`) melden im USB-HID-Deskriptor für fast alle europäischen
    ISO-Tastaturen pauschal
    `bCountryCode = 13` (`0x0D = International ISO`) und für US-ANSI `0` (`Not Localized`) bzw. `33`, weshalb
    das physisch aufgedruckte Layout
    (z. B. Deutsch QWERTZ vs. UK QWERTY vs. Französisch AZERTY) nicht allein aus USB-HID erkennbar ist.
  - **NVRAM-Erweiterung (`v1.1` → `v1.2`, `6 B` → `7 B`):** Da `BootConfig` (`1 B`), `ChimeVolume` (`1 B`),
    `GeoPosition` (`3 B`) und das in
    [`docs/NVRAM_SPEC.md` `v1.1`](NVRAM_SPEC.md) neu aufgenommene `DisplayBrightness` (`1 B`) bitgenau belegt
    und gemäß
    [`docs/NVRAM_SPEC.md` §2.1](NVRAM_SPEC.md) stabil eingefroren sind, wird unter derselben Vendor-GUID
    `a4197816-64ad-4d16-b3aa-c177894e8021` eine **fünfte unabhängige `1-Byte`-EFI-Variable** (z. B.
    `KeyboardLayout`, Attr `0x7`, Default
    `0x00 = Auto`) ergänzt (`2 Bits` physische Matrix `Auto/ANSI/ISO/JIS` + `6 Bits` Layout-ID `0..=63`).
    Beinhaltet `>= 1 s` Write-Debounce bei
    `Cmd + Space`-Wechseln, Clean-Shutdown-Flush, Erweiterung von [`crates/hal-nvram`](../crates/hal-nvram)
    sowie Handoff in `ferrum-common`
    (`FERRUM_BOOT_ABI_VERSION`-Bump inkl. Read-Only-Preload in `BOOTIA32.EFI`). Optional prüfen:
    Read-Only-Erststart-Fallback auf Apples
    NVRAM-Variable
    `prev-lang:kbd` (GUID `7C436110-AB2A-4BBB-A880-FE41995C9F82`), falls `KeyboardLayout` noch nicht
    existiert.
  - **Historische Tastaturlayout-Recherche (Ausgangsbasis für die `6-Bit`-ID-Tabelle der Spec):**
    - *Drei physische Apple-Tastenmatrizen:* **ANSI** (`101/102` Tasten, flache `Return`-Taste, z. B.
      `05AC:0252`/`0272`), **ISO** (`102/103` Tasten,
      vertikale `Return`-Taste + Zusatz-Key neben `LShift`, `0x35`/`0x64`-Swap, z. B. `05AC:0253`/`0273`) und
      **JIS** (Japanisch mit `¥ |` `0x89`,
      `_ ろ` `0x87` sowie Daumentasten `英数 Eisū` `0x91` & `かな Kana` `0x90`, z. B. `05AC:0254`/`0274`).
    - *Classic Mac OS (`KMAP`/`KCHR`, System 1–9 / ADB) bis Mac OS X (`uchr`/`.keylayout` &
      Apple-Bestellcodes):* Historische `KCHR`-Kern-IDs
      (`0` = U.S. `LL`, `1` = French `F`, `2` = British `B`, `3` = German `D`, die bis heute in
      `prev-lang:kbd` wie `en-US:0`, `en-GB:2`, `de-DE:3`,
      `ja-JP:19` weiterleben) sowie regionale Apple-Topcases: *Schweiz* (`SF`/`SG`, Dual-Label DE/FR
      `ä/à ö/é ü/è` ohne `ß`), *International English*
      (`Z`, ISO mit `§ ±`), *Belgisch* (`AB`, AZERTY), *Niederländisch* (`N`, historisch eigenes `ƒ`-Layout,
      später Int. English ISO), *Nordisch*
      (`S`/`K` Schwedisch/Finnisch `å ä ö`, `DK` Dänisch `æ ø å`, `H` Norwegisch `ø æ å`, Isländisch),
      *Spanisch* (`E` Castilian vs. `LA`
      Lateinamerika), *Portugiesisch* (`PO` ISO & `BR` ABNT2), *Mittel-/Osteuropa* (`PL` Polnisch, `CZ`
      Tschechisch, `MG` Ungarisch mit `0` links von
      `1`, `SL` Slowakisch, `CR` Kroatisch/Slowenisch, `RO` Rumänisch, `RS` Russisch ЙЦУКЕН vs. *Russian –
      PC*, `UA` Ukrainisch, `GR` Griechisch,
      `TQ`/`TF` Türkisch-Q vs. historisches Türkisch-F), *Naher Osten & Asien* (`AR` Arabisch, `HB` Hebräisch,
      Persisch ISIRI 2901, `J` JIS, `KH`
      Koreanisch 2-Set Hangul, `CH` Pinyin, `TA`/`ZP` Zhuyin/Bopomofo & Cangjie).
    - *USB-HID `bCountryCode` (`0..=35`, HID 1.11 §6.2.1):* Vollständige Referenz inkl. historischer Codes
      (`34` Yugoslavia, `31`/`35` Turkish-Q/F)
      und Abgleich mit Apples `Code 13`-Sammelbelegung.
    - *Historische Layout-Umbrüche & Ergonomie-Layouts:* Italienisch *QZERTY*
      (Classic-Mac-/Schreibmaschinen-Layout) vs. modernes *Italiano PRO*
      (QWERTY), Polnisch *Typewriter* (QWERTZ) vs. *Polish Pro* (QWERTY), klassisches Apple-AZERTY (`!` auf
      `8`, `@ #` oben links) vs.
      PC-AZERTY/AFNOR,
      Apple-DE (`@` auf `Option+L`) vs. PC-DE (`AltGr+Q`), sowie *U.S. International*, *Dvorak* (inkl.
      Mac-Klassiker *Dvorak – QWERTY ⌘*), *Colemak*
      und *NEO 2*.
- [ ] **Komfort-Umlaute, `ß` & `€` auf US-Tastaturen (`Right Fn` + `a/o/u/e`, Ultra-Fast-`ss` → `ß`, `"A` →
  `Ä`):**
  - Alle Zielglyphen (`ä ö ü Ä Ö Ü ß €`) liegen im 106-Glyphen-`GlyphAtlas`
    ([`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs))
    bereits gebacken vor; im US-Layout (`UsAnsi` / `MacUsAnsi`) werden drei schnelle Eingabewege ergänzt:
  - **1. `Rechte Fn-Taste` + `a`/`o`/`u` → `ä`/`ö`/`ü` (mit `Shift`/`CapsLock` → `Ä`/`Ö`/`Ü`) & `+ e` → `€`
    (optional `+ s` → `ß`):** Durchreichen des
    in [`crates/hal-usb/src/hid.rs`](../crates/hal-usb/src/hid.rs) bereits erfassten `apple_fn`-Bits
    (`raw[8] & 0x01`) in `HidKeyTransition` und
    `Modifiers` sowie Unterstützung des rechten Modifiers (`Right Option / Right Alt` `0xE6` bzw.
    Application/Compose `0x65`), da MacBooks
    (`A1181`..`A1502`) ihre physische `fn`-Taste unten **links** besitzen und externe PC-US-Tastaturen eine
    rechte `Fn`-Taste meist nur
    keyboard-intern
    auswerten, während rechts neben der Leertaste konsistent `Right Alt/Option` (`0xE6`) sendet.
  - **2. Sehr schnelles doppeltes `s` (`ss`) → `ß` (`sz`):** Zeitgesteuerter Double-Tap-Automat auf Basis des
    `1000-Hz`-Timers (`now_ms`), der
    ausschließlich bei zwei echten unmodifizierten `KeyAction::Press`-Anschlägen auf `'s'` (`Usage 0x16`,
    niemals bei Software-Typematic
    `KeyAction::Repeat`!) innerhalb eines sehr engen, via `kbd` konfigurier-/abschaltbaren Fensters (z. B.
    `<= 90..120 ms`) greift — bevorzugt per
    verzögerungsfreiem Sofort-Echo des ersten `'s'` und atomarem In-Place-Replace (`Backspace + 'ß'` in
    [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs)), inkl. Schutz gegen Fehltrigger bei
    Shell-Wörtern (`less`, `pass`, `ssh`).
  - **3. Anführungszeichen-Compose (`"a` → `ä`, `"A` → `Ä`, `"o` → `ö`, `"O` → `Ö`, `"u` → `ü`, `"U` → `Ü`,
    optional `"s` → `ß`):** Erweiterung des
    `DeadKey`-Automaten in [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) um
    `DeadKey::Diaeresis` (`"` auf `Shift + '` im
    US-Layout), shell-sicher ausgelegt: `"` + `Space` ergibt `"`, `"` + Nicht-Umlaut (z. B. `"h` in
    `echo "hello"`) flusht verlustfrei beide Zeichen
    (`KeyDecodeResult::two('"', 'h')`), und `"` + `Enter` flusht das schließende `"` vor dem Absenden der
    Befehlszeile.
- [ ] **`Fn + PowerOn` schaltet den Rechner sauber aus (`ACPI S5 Poweroff`):**
  - Verhindert versehentliches Ausschalten bei kurzem Einzeldruck auf die Power-Taste (besonders auf
    `A1425`/`A1502`/`A1708`, wo `Power` direkt oben
    rechts über `Backspace` im Tastenfeld liegt) und löst bei gehaltenem **`Fn + PowerOn`** sofort einen
    sauberen Software-Shutdown aus:
  - **Hardware-Erkennung über alle Zielgeräte:**
    - *ACPI Fixed-Feature Power Button (`A1181`, `A1278`, `A1425`, `A1502`, QEMU):* Erweiterung von `FadtInfo`
      in
      [`crates/kernel/src/arch/acpi.rs`](../crates/kernel/src/arch/acpi.rs) um `pm1a_evt_blk` / `pm1b_evt_blk`
      (bzw. `x_pm1a_evt_blk`) und Polling von
      `PM1a_STS.PWRBTN_STS` (`Bit 8`, strikt **`RW1C`**: zum Quittieren eines Einzel-Drucks ohne `Fn` gezielt
      `1 << 8` schreiben, niemals
      Read-Modify-Write!) verknüpft mit aktivem `apple_fn`-Status aus `ferrum-hal-usb`.
    - *USB-HID Power-Usages (`A1425`/`A1502`-Topcase, externe Tastaturen, QEMU):* Zusätzliche Auswertung von
      HID Keyboard Page `0x07` Usage `0x66`
      (`Keyboard Power`) sowie Generic Desktop `0x01:0x81` (`System Power Down`) / Consumer `0x0C:0x0030`
      (`Power`) bei aktivem `Fn`.
  - **Kontrollierter Shutdown-Pfad:** Laufendes HDA-Audio stoppen (`AudioOutput::stop`), offene gedebouncte
    NVRAM-Writes (`ChimeVolume`,
    `DisplayBrightness`, `KeyboardLayout`) flushen, `[PWR] Fn+Power -> ACPI S5 shutdown` loggen und
    [`arch::power::poweroff(&rt.acpi)`](../crates/kernel/src/arch/power.rs) (`SLP_TYPa | SLP_EN` auf
    `PM1a_CNT`/`PM1b_CNT` inkl. QEMU-Fallback)
    ausführen.
- [ ] **`Fn + F1` / `Fn + F2` regeln die Helligkeit des internen Bildschirms mit NVRAM-Persistenz
  (`DisplayBrightness`, `NVRAM_SPEC.md` `v1.1`):**
  - **Tastenverarbeitung (vor `LineDiscipline`):** Apple-`Fn` (`apple_fn`-Bit `raw[8] & 0x01` aus
    [`crates/hal-usb/src/hid.rs`](../crates/hal-usb/src/hid.rs))
    + `F1` (Usage `0x3A`, dunkler) bzw. `F2` (Usage `0x3B`, heller) in
      [`crates/kernel/src/input/mod.rs`](../crates/kernel/src/input/mod.rs) /
    [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) abfangen; optional `Shift`/`Option`
    für feinere Stufen.
  - **Hardware-Backlight-Pfad (modellspezifisch feature-gegatet je `kernel.<modell>`):**
    - *Intel iGPU PWM (`A1278` HD 3000/4000, `A1425` HD 4000, `A1502` Iris 5100/6100):* Steuerung über
      `BLC_PWM_CTL` / `BLC_PWM_PCH_CTL2` unter
      Erhalt der firmwareseitigen PWM-Frequenz (bei Bedarf Apple-GMUX-/SMC-Fallback prüfen).
    - *Nvidia MCP79 / GeForce 9400M (`A1181` `MacBook5,2`):* Eigener Apple-SMC-/NV-PWM-Pfad (kein
      Intel-PWM-Code in `kernel.a1181`).
    - *QEMU / externes Display ohne internes Panel:* Sauberer Software-/No-Op-Fallback mit
      Log-/HUD-Rückmeldung (optional Shell-Befehl
      `backlight [0..255]`).
  - **NVRAM-Persistenz gemäß [`docs/NVRAM_SPEC.md` §6](NVRAM_SPEC.md) (`v1.1`, `6 B` gesamt):** Neue
    `1-Byte`-Variable **`DisplayBrightness`**
    (Vendor-GUID `a4197816-64ad-4d16-b3aa-c177894e8021`, Attr `0x00000007`, Default `0x80`, normalisiert
    `0..=255`). Änderungen sofort im RAM und
    auf der Backlight-Hardware anwenden; NVRAM-Write gedebounced (`>= 1 s` Ruhezeit nach der letzten Änderung,
    niemals pro
    `KeyAction::Repeat`-Schritt)
    sowie Flush bei sauberem Shutdown. Beim Boot sicheren Mindestwert (`BRIGHTNESS_MIN_BOOT = 0x10`)
    erzwingen, damit ein auf `0x00` abgedunkeltes
    Panel nach Neustart lesbar bleibt. Beinhaltet Erweiterung von [`crates/hal-nvram`](../crates/hal-nvram)
    sowie (bei Preload im Bootloader)
    `FERRUM_BOOT_ABI_VERSION`-Bump inkl. Read-Only-Preload in `BOOTIA32.EFI`.

---

## 8. Technische Schulden & Architektur-Diskrepanzen (Top-5-Tickets, Stand `v0.7.0`)

- [ ] **`[TD-01]` `xHCI`-Endpoint- & Slot-Lifecycle bei Hotplug/Rescan (`STOP_ENDPOINT`, `DISABLE_SLOT` &
  DMA-Freigabe):**
  `XhciController::close_interrupt_pipe` ([`crates/hal-usb/src/xhci.rs`](../crates/hal-usb/src/xhci.rs))
  löscht bisher nur den Software-Slot ohne
  `STOP_ENDPOINT`/Deconfigure (aktiver Endpoint-DMA läuft weiter → `Context State Error` beim Rebind), und
  `assign_hardware_address_routed` leakt bei
  jedem `usb --rescan` bzw. `250-ms`-Hotplug neue Hardware-Slots samt je `2 × 4-KiB`-`ZoneDma32`-Seiten bis zu
  `UsbError::NoSlots` (auch bei
  `ADDRESS_DEVICE`-Fehlern). *Ziel:* Vollständiger Hardware-Teardown (`STOP_ENDPOINT`, `DISABLE_SLOT`,
  `DCBAA`-Reset, `plat.free_pages`) inkl.
  Fehler-Rollback.
- [x] **`[TD-02]` PCIe-`MCFG`-ECAM über Bus `3` hinaus öffnen & synchronisierten `HybridPciBus` zentralisieren
  (M8-Voraussetzung):**
  *In Milestone M8 (`v0.8.0`, `3050fa0`) umgesetzt:* `MCFG`-ECAM wird über Bus `3` hinaus geöffnet (`Bus 04`
  für `Samsung 144D:A80D` NVMe auf echtem
  `A1502` bestätigt) und über einen zentralen, per `IrqSpinLock` geschützten `HybridPciBus` im
  `KernelRuntimeState` für alle Treiberpfade
  bereitgestellt.
- [ ] **`[TD-03]` Gespaltene Kernel-Crate-Wurzel (`lib.rs` vs. `main.rs`) & `256-KiB`-`.bss`-Altlast
  bereinigen:**
  *Teilweise in M9 (`v0.9.0`) gelöst:* Die toten Sprint-1-Stubs in `fs/` und `shell/` sind vereinheitlicht und
  `graphics/shell_cmd.rs` nach
  [`crates/kernel/src/shell/diag_cmds.rs`](../crates/kernel/src/shell/diag_cmds.rs) verschoben. *Offen:*
  `runtime.rs`, `hud_loop.rs`
  (`3.592 LOC`), `panic.rs` und `platform.rs` liegen weiterhin außerhalb von `lib.rs` ohne
  Host-Test-/`--lib`-Clippy-Abdeckung, und
  `CURSOR_PLANE_BUF` (`256 KiB` `static mut`, ~80 % von `.bss`) wird im Crash-Pfad (`panic.rs`) nicht
  verwendet. *Ziel:* Einheitlicher Modulbaum,
  Entfernung toter `static mut`-Globals und Verkleinerung bzw. Heap-Migration von `CURSOR_PLANE_BUF`.
- [ ] **`[TD-04]` Echte `CoopScheduler`-Anbindung mit sofortigem IRQ-Wakeup & konsistente
  HUD-Dirty-Restauration:**
  In [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) sind `HudFooter10Hz` und
  `RtcSolar1Hz` im `CoopScheduler` leere No-Ops
  (`0 µs` Schein-Telemetrie neben separaten Frame-Zählern), `pace_frame` schläft nach PCI-/USB-IRQs bis zur
  Grafik-Frame-Deadline (`8,3..16,7 ms`)
  weiter statt `PCI_IRQ_PENDING` und `CriticalInput`-Tasks sofort abzuarbeiten, und
  `clear_and_restore_sprite_band` nutzt eine dritte, abweichende
  Smoked-Paper-Glass-Formel ohne `PixelFormat::Rgb`-Behandlung und ohne
  `SPRITE_DEFAULT_COLOR_KEY`-Kollisionsschutz. *Ziel:* Echte Scheduler-Taktung,
  sofortiger IRQ-Breakout in `pace_frame` und eine einzige farbformat-/colorkey-sichere
  Glas-Restaurationsfunktion.
- [ ] **`[TD-05]` Konsolidierung von Font-/GPU-/Target-Altlasten, Call-Graph-Stack-Check &
  Release-/Doku-Synchronisation:**
  Drei parallele Font-Pfade (`common::font`, `jetbrains_mono_data`, unangebundenes `FGF` in
  [`scripts/fgf-encoder.py`](../scripts/fgf-encoder.py)),
  ein leeres `virtio-gpu`-Cargo-Feature, dateiweites `#![allow(dead_code, clippy::all)]` in
  [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs), verwaistes
  [`targets/x86_64-unknown-uefi-avx.json`](../targets/x86_64-unknown-uefi-avx.json), fehlende
  Call-Chain-Summenprüfung in
  [`scripts/check-stack-sizes.py`](../scripts/check-stack-sizes.py) (`splash.rs`-Einzelframes bei
  `1.984 / 2.048 B`), irreführende
  `ferrumos-a1278.img`-Benennung für das universelle Multi-Target-Image in
  [`.github/workflows/release.yml`](../.github/workflows/release.yml)
  sowie deutlicher Doku-Drift in [`README.md`](../README.md), [`docs/architecture.md`](architecture.md) und
  [`docs/roadmap.md`](roadmap.md). *Ziel:* Tote Features/Targets abbauen, Lints & Call-Graph-Stack-Gate
  schärfen, Release-Artefakte neutral
  benennen und Kerndokumentation auf `v0.7.0`-Stand synchronisieren.

---

## 9. Technische Schulden aus Milestone 8 (Top-5-Tickets, Stand `v0.8.0`)

- [x] **`[TD-06]` `USB-BOT`-Unterstützung auf `OHCI` (`A1181` `MacBook5,2`) & Bulk-Hotplug-Cleanup:**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* [`crates/hal-usb/src/ohci.rs`](../crates/hal-usb/src/ohci.rs)
  ergänzt `OHCI`-Bulk-ED/TD-Pipes (`+364 LOC`),
  und `detach_usb_bot_disks` in
  [`crates/kernel/src/drivers/storage/mod.rs`](../crates/kernel/src/drivers/storage/mod.rs) samt
  `vfs.unmount_disk_ids` in [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) räumen
  `BlockSubsystem` und `VfsState` beim
  Abziehen auf. *(Echte `A1181`-`OHCI`-USB-Hardware-Verifikation noch offen.)*
- [ ] **`[TD-07]` VT-d-/IOMMU-Pfade & Apple-NVMe-`FLUSH`/`FLR`-Hardening auf `A1502` (`MacBookPro12,1`):**
  *Teilweise in M9 (`v0.9.0`) umgesetzt:* Durchgängige `VFS`→Storage-`FLUSH`-Kette (`NVM FLUSH`,
  `AHCI FLUSH CACHE EXT`, `SCSI SYNCHRONIZE CACHE(10)`)
  bei `umount`, `reboot` und `poweroff` (`ACPI S5`). *Offen:* Gehärtete `D3`/`FLR`-Reset-Timeouts und
  dokumentierte IOMMU-/DMA-Grenzprüfung für
  `DMAR` (`39b`, `INTR_REMAP=1`, `X2APIC_OPT_OUT=1`) und `144D:A80D` (`VS 2.0`, Bus `04`) auf echtem `A1502`.
- [ ] **`[TD-08]` AHCI-/NVMe-Completion per IRQ/MSI-X & Multi-Sector-PRDT-/PRP-Chaining:**
  [`crates/hal-storage/src/ahci/port.rs`](../crates/hal-storage/src/ahci/port.rs) und
  [`crates/hal-storage/src/nvme/mod.rs`](../crates/hal-storage/src/nvme/mod.rs) nutzen aktuell synchrone
  Einzel-Queue-Completions per Polling.
  *Ziel:* Interrupt-gestützte Completion (MSI/MSI-X) und effizienteres Multi-Sektor-Streaming als Grundlage
  für schnelles WAV-/Font-Laden in
  M11–M12 ohne Vergrößerung des `16-KiB`-Stacks.
- [x] **`[TD-09]` Modularisierung von `crates/kernel/src/drivers/storage.rs` (`1.175 LOC`):**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* Aufgeteilt in
  [`crates/kernel/src/drivers/storage/`](../crates/kernel/src/drivers/storage) (`mod.rs`, `ahci_bind.rs`,
  `nvme_bind.rs`, `usb_bot_bind.rs`,
  `registry.rs`).
- [ ] **`[TD-10]` Automatisierter Storage-QEMU-Smoke-Test (`make-qemu-test-disks.py`):**
  Die M8-End-to-End-Matrix (`sata0`, `sata1`, `usb0`, `usb1`, `nvme0n1` `512 B` + `4Kn`, `WPROT` auf
  `Apple-APFS`, `TEST-WRITE PASS`) läuft bisher
  manuell über [`scripts/run-qemu.sh`](../scripts/run-qemu.sh). *Ziel:* Ein reproduzierbares `Makefile`-Target
  bzw. ein leichtgewichtiger
  Smoke-Test-Lauf als Regressionsschutz vor M9 (`FAT32`).

---

## 10. Prompt-Navigation, Cursor-Physik & ELF64-Signatur-Note

- [ ] **Physische Cursor-Animation (`Home` / `End`) & pulsierende größere Aura:**
  - Beim Sprung an den Zeilenanfang (`Home` / `Cmd+←`) bzw. das Zeilenende (`End` / `Cmd+→`) springt der
    Ember-Textcursor in
    [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) aktuell verzögerungsfrei auf die
    Zielspalte und wirkt statisch.
  - **Zielverhalten:**
    - *Bewegungsphysik (`Home` / `End`):* Der Cursor soll sich *physisch* anfühlen — beim Start nimmt er über
      eine kurze Anfahrphase Geschwindigkeit
      auf (**Ease-In / Trägheit**) und bremst unmittelbar vor dem Ziel ab, um wie von einem Magneten angezogen
      **präzise auf der Zielzelle
      einzurasten** (sanft gedämpfter Snap ohne störendes Nachschwingen oder Überschießen über die
      Prompt-Grenzen).
    - *Pulsieren & größere Aura:* Im Stillstand (und dezent auch während der Bewegung) pulsiert der
      Ember-Cursor weich mit einer **sichtbar
      größeren, radial abfallenden Glow-Aura** über die benachbarten Pixel hinaus (analog zum „Forge
      Glass“-Ember-Stil, ohne die Lesbarkeit der
      Nachbarzeichen zu beeinträchtigen).
  - **Umsetzungshinweise:**
    - Getrennte **logische** Cursorposition in
      [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) (Tastatureingaben wirken sofort
      am Ziel!) und **visuelle** Sub-Pixel-Cursorposition (`f32`/`Fixed-Point`, getaktet über `RDTSC` bei
      `120 Hz`).
    - Beibehaltung der kontrastinvertierenden Darstellung (`best_contrast_ink_rgb`) auf der aktiven Zelle
      sowie **erweiterte
      Dirty-Rect-Restauration** für den gesamten Aura-Radius (ausschließlich aus RAM-Backbuffer /
      Glas-Restaurationsfunktion, keine VRAM-Reads,
      ohne Flackern oder Rückstände); Unterbrechung/Sofort-Retargeting, falls während der Bewegung weitere
      Tasten gedrückt werden.
- [x] **Wortweises Springen im Prompt per `Option + Left` / `Option + Right`:**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* `DecodedKey::WordLeft`/`WordRight` in
  [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) (`word_left_boundary`,
  `word_right_boundary`, inkl. UTF-8-Umlaute und
  Pfadtrenner `/`, `-`, `.`, abgesichert durch Host-Unit-Test
  `option_arrow_jumps_utf8_words_and_path_segments`).
- [ ] **Ed25519-Signatur direkt in der Executable als `ELF64`-Note ablegen (`.note.ferrum.sig`):**
  - Aktuell kapselt [`scripts/pack-kernel.py`](../scripts/pack-kernel.py) die Ed25519-Signatur ausschließlich
    im äußeren `FRLZ4K\0\x02`-Container
    (`88 B`-Header); die entpackte bzw. unkomprimierte `ELF64`-Datei selbst trägt ihre Signatur nicht mit
    sich.
  - **Zielverhalten:** Die Ed25519-Signatur (`64 B` + Signatur-Metadaten wie Algorithmus-/Key-ID) wird
    zusätzlich bzw. primär als standardkonforme
    **`ELF64`-`PT_NOTE`-Section** (z. B. `.note.ferrum.sig`, Owner `"FERRUM"`, `n_type = 0x4652_5349`) direkt
    in die ausführbare `ELF64`-Datei
    eingebettet.
  - **Umsetzungshinweise:**
    - Signier-Workflow (`scripts/sign-kernel.py` / `scripts/pack-kernel.py`): Signatur über den kanonischen
      Dateiinhalt bzw. alle ladbaren
      `PT_LOAD`-Segmente berechnen, während der Note-Payload beim Hashen deterministisch ausgenommen oder auf
      Nullen gesetzt wird (kein
      Zirkelschluss).
    - Verifikations-Workflow in `crates/boot` (`ferrum_common::ed25519`, `#![forbid(unsafe_code)]`):
      `PT_NOTE`-Parsing mit strengen Bounds-Checks
      gegen den Public Key (`config/kernel-signing.pub`); Abwärtskompatibilität/Migrationspfad zu `FRLZ4K v2`
      sowie `Host-Unit-Tests` für manipulierte
      Segmente, fehlende Note und falsche Key-ID einplanen.

---

## 11. Boot- & Laufzeit-Beschleunigung (Performance-Tickets `[PERF-01]`..`[PERF-06]`, `[PERF-09]`)

- [ ] **`[PERF-01]` Überlappte USB- & Storage-Bring-up-State-Machine (`-300..800 ms` Bootzeit, Aufwand `M`):**
  Aktuell warten `xHCI`, `EHCI`, `OHCI` und interne Apple-Hub-Kaskaden in
  [`crates/hal-usb`](../crates/hal-usb) und
  [`crates/kernel/src/drivers/usb.rs`](../crates/kernel/src/drivers/usb.rs) alle elektrischen Fristen
  (`100 ms` Hub-Power-Good, `10–50 ms`
  Port-Reset + `10 ms` Recovery) streng seriell nacheinander ab, bevor
  [`crates/kernel/src/drivers/storage.rs`](../crates/kernel/src/drivers/storage.rs)
  startet. *Ziel:* Nicht-blockierende Bring-up-State-Machine, die Port-Power und Port-Resets über unabhängige
  Controller/Ports gleichzeitig anstößt
  (unter Wahrung der `xHCI -> EHCI -> OHCI`-Companion-Übergabe auf `A1181` und strikter Serialisierung
  ausschließlich während `ADDRESS_DEVICE` auf
  USB-Adresse `0`) und zeitlich mit dem `AHCI`-/NVMe-Controller-Enable & `IDENTIFY` überlappt.
- [ ] **`[PERF-02]` Bedarfsgesteuertes `<MODELL>-hardware.txt` & frühes GOP-Write-Combining vor
  `ExitBootServices()` (`-400..1.000 ms`, Aufwand
  `S–M`):**
  Vor `ExitBootServices()` bremsen das bei jedem Start neu auf den FAT32-USB-Stick geschriebene
  Hardware-Inventar
  ([`crates/boot/src/hw_dump.rs`](../crates/boot/src/hw_dump.rs)) sowie das unter Apple-EFI als `MTRR = UC`
  gemappte GOP-VRAM (auf Retina `A1425`:
  `1.525 ms` `splash_init_ms`, `A1502`: `1.061 ms`, vgl. [`docs/audio-benchmarks.md`](audio-benchmarks.md)).
  *Ziel:* `<MODELL>-hardware.txt` nur noch
  schreiben, wenn die Datei fehlt, ein Versionswechsel vorliegt oder beim Booten eine Diagnose-Taste gedrückt
  wird; zusätzlich prüfen, ob
  `Write-Combining`
  für den GOP-Framebuffer bereits sicher im UEFI-Bootloader
  ([`crates/boot/src/main.rs`](../crates/boot/src/main.rs)) aktiviert bzw. der
  Vor-`PAT-WC`-Zeichenaufwand auf Retina reduziert werden kann.
- [ ] **`[PERF-03]` Asymmetrischer Media-Core auf Kern 1 (`AMP light`: Video, Audio & HUD-Vorbacken,
  `-50..150 ms` + feste `120 fps`, Aufwand
  `M–L`):**
  Start eines zweiten CPU-Kerns (`AP1` laut ACPI-MADT) über ein `16→64-Bit`-Trampolin in `ZoneDma32`
  (`< 1 MiB`) und `INIT-SIPI-SIPI` in
  [`crates/kernel/src/arch/apic.rs`](../crates/kernel/src/arch/apic.rs) (das `10-ms`-INIT-Fenster
  kostenneutral mit der `10-ms`-HPET-Kalibrierung
  überlappen). *Ziel:* Eigener `16-KiB`-Stack + Guard-Page + GDT/TSS sowie zwingend identisches Per-Core-Setup
  für `IA32_PAT` (`PAT-WC`) und
  `CR4.OSFXSR`/`OSXSAVE` + `XCR0` (`SSE2` auf `A1181`, `AVX` auf `A1278`..`A1502`); Kern 1 übernimmt exklusiv
  `LinearFramebuffer`,
  `BootScreenRenderer` (`120 Hz`) und `AudioOutput::pump` (ersetzt kooperative `pump_audio`-Callbacks) und
  bäckt während der Treiber-Wartezeiten auf
  Kern 0 parallel `GLYPH_ATLAS` sowie das statische Smoked-Glass-Panel im RAM vor (setzt Kapselung der
  `static mut`-Puffer aus `[TD-03]` voraus).
- [ ] **`[PERF-04]` Sofortiger Input-IRQ-Wakeup in `pace_frame` (`< 1 ms` Tipp-Latenz, Aufwand `S`):**
  In [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) schläft die `hlt`-Schleife von
  `pace_frame` nach einem USB-/Tastatur-IRQ
  aktuell weiter bis zur nächsten Frame-Deadline (`8,3 ms` bei `120 Hz` bzw. `16,7 ms` bei `60 Hz`). *Ziel:*
  Bei gesetztem `PCI_IRQ_PENDING` /
  anstehenden `CriticalInput`-Events sofort aus `pace_frame` ausbrechen, `UsbHidPoll` ausführen und
  Prompt-/Cursor-Dirty-Row unverzüglich rendern
  (ergänzt `[TD-04]`).
- [ ] **`[PERF-05]` Deduplizierter `VFS`-Auto-Mount, `exFAT`-Batch-Reads & überlapptes Splash-Fade/Slide-In
  (`-350..750 ms`, Aufwand `S–M`):**
  In [`crates/kernel/src/fs/automount.rs`](../crates/kernel/src/fs/automount.rs) verwirft
  `auto_mount_boot_esp` aktuell die erfolgreich geprobten
  `FAT32`- und `exFAT`-Instanzen samt warmem `SectorCache` und `Up-Case Table` und mountet beide Partitionen
  direkt danach über Einzel-Sektor-USB-BOT
  ein zweites Mal. Zusätzlich addiert [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs)
  durch serielles `FADE_OUT_DURATION_MS`
  (`250 ms`), anschließendes synchrones `GlyphAtlas`-Backen und `~500 ms` Slide-In rund `800–950 ms` vor der
  Bootzeit-Messung. *Ziel:* Geprobtes
  `MountedVolume` direkt in `VfsState` übernehmen, `12`-Sektor-`exFAT`-BootChecksum am Stück lesen,
  `GlyphAtlas`/Panel vorab backen und
  Splash-Fade-Out
  mit dem Nord-Panel-Slide-In überlappen (`kernel_ready_ms` + `ui_settled_ms`, ergänzt
  `[PERF-02]`/`[PERF-03]`, Detailplan:
  [`docs/planning/M10.md`](planning/M10.md)).
- [ ] **`[PERF-06]` Präemptiver Pro-Kern-$O(1)$-Bitmap-Scheduler mit Hyper-Threading-Awareness über fünf
  Intel-Generationsgrenzen (`A1181` .. `A1708`, Aufwand `M–L`):**
  Aktuell besitzt der Kernel nur den kooperativen Ring-0-`CoopScheduler`
  ([`crates/kernel/src/sched/mod.rs`](../crates/kernel/src/sched/mod.rs),
  `[TD-04]`) sowie den synchronen Einzel-Prozess-Runner `run_process_sync`
  ([`crates/kernel/src/proc/sched_proc.rs`](../crates/kernel/src/proc/sched_proc.rs)), während
  [`crates/kernel/src/arch/smp.rs`](../crates/kernel/src/arch/smp.rs) nur einen einzelnen Zweitkern (`AP1`)
  weckt (`[PERF-03]`) und
  [`crates/kernel/src/arch/apic.rs`](../crates/kernel/src/arch/apic.rs) bei voraktiviertem `x2APIC` abbricht.
  Als Fundament für `Phase-B`-Ring-3-Treiber
  führt `crates/kernel/src/proc/sched/` (unter Aufteilung von `proc/table.rs`) einen allokationsfreien,
  präemptiven Pro-Kern-$O(1)$-Bitmap-Scheduler für
  alle logischen CPUs (`2C/2T` ohne HT auf `A1181` bis `2C/4T` mit Hyper-Threading auf `A1278`–`A1708`) mit
  `32` Prioritätsstufen (Treiber/Server
  `16..=31` + `8`-stufige, SMT-kapazitätsskalierte MLFQ `8..=15`) ein, der `ready_mask` strikt per `BSR` statt
  `LZCNT`/`TZCNT` scannt. Der Dispatcher
  kombiniert pro logischem Thread Lazy-`CR3` und Lazy-FPU im Idle-Pfad (spart Komplett-TLB-Flushes ohne `PCID`
  auf `A1181` bei threadgenauer
  Shootdown-Maske) mit `ARAT`-geprüftem `STI; HLT` (`C1`-Sperre auf `A1181`, gibt auf HT-Kernen `100 %` der
  Pipeline an den aktiven Sibling frei;
  optionaler `IA32_TSC_DEADLINE`-Fastpath ab `A1278`) sowie `FXSAVE64` (`512 B`) vs. `XSAVEOPT64`
  (`CPUID.0DH`). Eine per `CPUID.0BH` (bzw.
  `01H`/`04H`-Fallback auf `A1181`) ermittelte 2-stufige Hyper-Threading-Idle-Maske (`idle_phys` vor
  `idle_logical` via `BSF` für Core-Spreading &
  Sibling-Relief, ergänzt `[PERF-04]`) sowie ein zweifunktionaler `ApicOps`-Layer (`eoi` / `send_ipi` für
  `xAPIC`-MMIO und `x2APIC`-MSR) steuern das
  Multi-Core-/SMT-Wakeup deterministisch (Detailplan:
  [`docs/preemptive-scheduler-plan.md`](preemptive-scheduler-plan.md), Visualisierung:
  [`assets/preemptive-scheduler-sequence.png`](../assets/preemptive-scheduler-sequence.png), GitHub-Ticket:
  [#16](https://github.com/stefc/ferrum/issues/16)).
- [ ] **`[PERF-09]` Paralleler Kernel-Boot auf `BSP + AP1..AP3` (`AHCI/NVMe ‖ USB`, Parallel-Ed25519 &
  Utility-Pipeline, Aufwand `M`):**
  Obwohl All-AP-`INIT-IPI` + `10-ms`-HPET-Kalibrierung
  ([`crates/kernel/src/arch/smp.rs`](../crates/kernel/src/arch/smp.rs)), das `GLYPH_ATLAS`-Prebake auf `AP1`
  ([`crates/kernel/src/media_worker.rs`](../crates/kernel/src/media_worker.rs)) und der überlappte
  Splash-Fade-Out/HUD-Slide-In bereits parallel laufen, erfolgen die größten Kernel-Boot-Zeitfresser im
  M12-Stand noch strikt sequenziell auf `BSP`: die 4× Ed25519-Prüfung vorgelagerter Treiber-ELFs
  (`ingest_boot_modules` in
  [`crates/kernel/src/proc/supervisor.rs`](../crates/kernel/src/proc/supervisor.rs)), `usb::init_all()` vor
  `storage::init_all()` ([`crates/kernel/src/runtime.rs`](../crates/kernel/src/runtime.rs)), unabhängige
  `xHCI`/`EHCI`-Controller sowie Lesen + Ed25519 + `__discover` aller `8` Ring-3-Utilities
  (`boot_discover_and_selftest_utilities` in
  [`crates/kernel/src/shell/proc_cmds.rs`](../crates/kernel/src/shell/proc_cmds.rs)). *Ziel:* Auf Basis der
  M12-Architektur (`BSP + AP1..AP3`, `PerCpuRunQueue`, getrennte `VT-d`-Domänen `2` & `3`) sollen diese vier
  unabhängigen Pfade parallelisiert werden, um die Gesamtbootzeit auf `A1181`–`A1502` deutlich zu verkürzen
  (ergänzt `[PERF-01]`, `[PERF-03]`, `[PERF-05]` und `[PERF-08]` /
  [#60](https://github.com/stefc/ferrum/issues/60)). Konkret werden die 4 vorgeladenen Treiber-ELFs lockfrei
  über `BSP + AP1..AP3` parallel Ed25519-verifiziert, `usb-drv.elf` (`VT-d` Dom 2, inkl. verschränkter
  `xHCI`/`EHCI`-Resets bei gewahrter `EHCI`-vor-`OHCI`-Companion-Reihenfolge auf `A1181`) und der
  `AHCI`/`NVMe`-Teil von `storage-drv.elf` (`VT-d` Dom 3) direkt nach dem PCI-Scan zeitgleich gestartet (mit
  spätem USB-BOT-Rebind über `OP_BLK_REBIND_USB = 0x0011`) sowie die 8 Utilities per I/O-‖-CPU-Pipeline bzw.
  synchronem `coreutils.elf` + asynchroner Hintergrund-Discovery der restlichen 7 Utilities nach HUD-Start
  entkoppelt. Harte Abhängigkeiten (`mm::init` → `ACPI/SMP` → `VT-d` → `PCI-Scan`, `EHCI -> OHCI` auf `A1181`,
  `/boot/efi` vor Utility-Lesen) sowie die Lock-Hierarchie (`KernelLockRank`), das `16-KiB`-Stack-Budget und
  die QEMU-Smoke-Matrix (`-smp 1`, `-smp 2`, `-smp 4,cores=2,threads=2`, `intel-iommu`) bleiben strikt gewahrt
  (Detailplan: [`docs/parallel-boot-steps-plan.md`](parallel-boot-steps-plan.md), GitHub-Ticket:
  [#63](https://github.com/stefc/ferrum/issues/63)).

---

## 12. „Forge Glass“-UX, Shell-Komfort & Hardware-Diagnose (UX-Tickets `[UX-01]`..`[UX-10]`, `[UX-12]`..`[UX-14]`)

- [x] **`[UX-01]` Tab-Completion & Live-Syntax-Färbung im Shell-Prompt (Aufwand `S–M`):**
  *In Milestone M9 (`v0.9.0`) umgesetzt:*
  [`crates/kernel/src/shell/completion.rs`](../crates/kernel/src/shell/completion.rs) (`KNOWN_COMMANDS`,
  `is_known_command`, kontextsensitive Vervollständigung für Befehle, Partitionen und
  `/boot/efi`-/`/mnt/*`-Pfade) sowie Live-Syntax-Färbung im
  Prompt in [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs).
- [x] **`[UX-02]` Scrollback-Navigation & Standard-Editier-Shortcuts in der HUD-Konsole (Aufwand `S`):**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* `PageUp`/`PageDown` (inkl. Apple `Fn+↑`/`Fn+↓` über
  `HidKeyTransition::apple_fn`), `Shift+↑/↓` im
  Scrollback-Ringpuffer sowie `Ctrl+L` (Clear), `Ctrl+C`, `Ctrl+U` und `Ctrl+W` in
  [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) und
  [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs).
  *(Physischer `Fn+↑`/`Fn+↓`-Byte-8-Test auf echter MacBook-Tastatur noch offen.)*
- [ ] **`[UX-03]` `bootchart`-Shell-Befehl & persistentes `dmesg --save` auf `FERRUMOS` ab M9 (Aufwand `S`):**
  Auf echter MacBook-Hardware ohne `COM1` endet das Dateilogging bislang bei `ExitBootServices()`. *Ziel:*
  Feingranulare `RDTSC`-Zeitstempel für alle
  Boot-Phasen (`UEFI-Splash`, `LZ4`, `MM/PAT-WC`, `ACPI/IRQ`, `PCI`, `USB`, `Storage`, `Fade-Out/HUD`)
  erfassen und per Shell-Befehl `bootchart` in
  [`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs) als kompakte
  Balkenübersicht darstellen; ab M9 (FAT32-Write,
  strikt geschützt durch den `WPROT`-Guard ausschließlich auf `FERRUMOS`/Testpartition) Export des kompletten
  Kernel-Logs per `dmesg --save`.
- [ ] **`[UX-04]` MacBook-SMC-Telemetrie & Live-Hotplug-Feedback im HUD-Header (Aufwand `M`):**
  Read-Only-Anbindung ausgewählter Apple-SMC-Sensoren (`Ports 0x300..0x31F`, mit sauberem No-Op-Fallback in
  QEMU/OVMF) für CPU-Temperatur,
  Lüfterdrehzahl (`RPM`) und Akku-/MagSafe-Status. *Ziel:* Kompakte Telemetrie-Anzeige im HUD-Header bzw. über
  einen `smc`-Shell-Befehl sowie ein
  kurzes bernsteinfarbenes Pulse-Highlight auf der `USB`-/Storage-Header-Pill in
  [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs),
  sobald im laufenden Betrieb ein USB-Gerät oder Massenspeicher an- oder abgesteckt wird.
- [ ] **`[UX-05]` Echter Vim-Normal-Mode (`/pattern`-Suche, `gg`/`G`, `j`/`k`) & Cross-Session-Yank (`yy`/`p`)
  (Aufwand `S–M`):**
  In [`crates/kernel/src/tty/vim_cmd.rs`](../crates/kernel/src/tty/vim_cmd.rs) schluckt
  `WindowCmdMode::Normal` nach `Esc` bislang alle Tasten außer
  `:`, `i`, `a`, `Enter` und `Esc`. *Ziel:* Scrollback-Navigation per `j`/`k`, `Ctrl+U`/`Ctrl+D` und `gg`/`G`,
  inkrementelle Suche `/<suchwort>`
  (`n`/`N`) mit Amber-Treffer-Highlight sowie ein Kernel-Yank-Register (`yy` kopieren, `p`/`Ctrl+Y` in
  beliebiger Kompass-Session einfügen). Ergänzt
  `[UX-02]`; Detailplan in [`docs/planning/M10.md`](planning/M10.md).
- [ ] **`[UX-06]` Rechtsbündiger `RPROMPT` (`RDTSC`-Zyklen & `µs`), `Ctrl+R`-History-Suche &
  Zero-Fork-Stream-Pipes (Aufwand `S–M`):**
  [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) bietet bisher `↑`/`↓`-Historie ohne
  `Ctrl+R`, und Shell-Ausgaben in
  [`crates/kernel/src/shell/`](../crates/kernel/src/shell) laufen ungefiltert ohne Laufzeitanzeige in den
  TTY-Puffer. *Ziel:* Nach jedem Befehl
  rechtsbündig Exit-Status, `µs`-Dauer und `RDTSC`-Takte einblenden, `Ctrl+R`-Substring-Suche ergänzen und
  einen allokationsarmen Stream-Filter für
  `| grep <pat>`, `| head [N]`, `| xxd` sowie `> /mnt/data/<datei>` vorschalten. Bereitet die Syntax für
  M11-`SharedMem`-Pipelines vor (ergänzt
  `[UX-01]`, Detailplan: [`docs/planning/M10.md`](planning/M10.md)).
- [ ] **`[UX-07]` Bare-Metal-MMU- & Hardware-Inspektor (`ptwalk`, `cpuid`, `msr`, `pci --dump`, `xxd`,
  `elfinfo`) (Aufwand `S–M`):**
  Für tiefgehende Bare-Metal-Diagnose und die M11-Higher-Half-Vorbereitung fehlen in
  [`crates/kernel/src/shell/diag_cmds.rs`](../crates/kernel/src/shell/diag_cmds.rs) direkte Inspektionsbefehle
  auf Page-Table-, MSR-, Config-Space-
  und `ELF64`-Ebene. *Ziel:* Read-Only-Befehle `ptwalk <vaddr>` (4-Level-`CR3`-Walk inkl. `PAT`/`W^X`),
  `cpuid`, whitelisted `msr` (inkl.
  `IA32_THERM_STATUS`-Die-Temperatur), `pci --dump <bdf>`, `xxd` (Dateien & `PTE_PRESENT`-geprüfter Speicher)
  sowie `elfinfo <pfad>` (`PT_LOAD`-`W^X`
  & `PT_NOTE`-Signatur). Ergänzt `[UX-03]` und `[UX-04]`; Detailplan in
  [`docs/planning/M10.md`](planning/M10.md).
- [ ] **`[UX-08]` Live-Dashboard-Modus `watch <ms> <cmd>` & Fullscreen-`:vsplit <dir>` (Aufwand `S–M`):**
  [`crates/kernel/src/tty/vt.rs`](../crates/kernel/src/tty/vt.rs) unterstützt bereits `ESC[H` (`CursorHome`)
  und `OSC 7501`-Session-States, wird aber
  noch nicht für periodische Live-Ansichten oder geteilte Fullscreen-Panes genutzt. *Ziel:* Flackerfreier
  `watch <ms> <cmd>`-Modus (abbruchbar per
  `Ctrl+C`/`q`, mit `OSC 7501`-Windrose-Status auf Nachbar-Sessions) sowie ein `:vsplit <dir>`-Modus im
  `Cmd+A`-Fullscreen für zwei Kompass-Sessions
  nebeneinander. Detailplan in [`docs/planning/M10.md`](planning/M10.md).
- [ ] **`[UX-09]` Cleanroom-Shell-Befehl `uname` (`-a`/`-A`/`-s`/`-r`/`-v`/`-m`/`-p`/`-i`/`-o`) &
  `ϜerrumΩΣ`-Glyphen im Terminal-`GlyphAtlas` (Aufwand `S`):**
  Die Diagnose-Shell in [`crates/kernel/src/shell/diag_cmds.rs`](../crates/kernel/src/shell/diag_cmds.rs)
  besitzt neben dem Kurzbefehl `version`
  (Backlog §14 / M10) noch keinen standardisierten `uname`-Befehl zur gezielten Abfrage einzelner Systemfelder
  (`-a`, `-A`, `-s`, `-r`, `-v`, `-m`,
  `-p`, `-i`, `-o`, `--help`), und der Terminal-`GlyphAtlas` in
  [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs) bildet
  die drei griechischen Marken-Lettern von `ϜerrumΩΣ` (`U+03DC`, `U+03A9`, `U+03A3`) bislang auf Leerzeichen
  ab. *Ziel:* Ein host-testbares
  Cleanroom-Modul `crates/kernel/src/shell/uname.rs` (`#![no_std]`, `#[inline(never)]`) gibt die Felder in
  kanonischer Reihenfolge einzeilig oder
  beschriftet (`-A` / `--all-labeled`) aus, lässt unbekannte `-p`-/`-i`-Werte bei `-a`/`-A` weg (`unknown` bei
  Einzelabfrage) und transliteriert
  `ϜerrumΩΣ` auf dem seriellen `COM1`-Spiegelpfad gemäß `AGENTS.md` zu ASCII `FerrumOS`. Parallel wird
  `GlyphAtlas` über
  [`scripts/gen-jetbrains-spline-font.py`](../scripts/gen-jetbrains-spline-font.py) von `106` auf `109` fest
  gebackene Glyphen (`Σ` und `Ω` nativ aus
  JetBrains Mono, `Ϝ` als maßgeschneiderte Digamma-Kontur) erweitert. Integriert sich nahtlos in die
  `Tab`-Completion (`[UX-01]`) und Stream-Pipes
  (`[UX-06]`); vollständiger Detailplan in [`docs/uname-plan.md`](uname-plan.md) (GitHub-Ticket:
  [#11](https://github.com/stefc/ferrum/issues/11)).
- [ ] **`[UX-10]` ZIP-basiertes `.App`-Containerformat im VFS (`Magic-Probe`, Cleanroom RFC-1951-Inflate &
  Read-Only-Ordner, Aufwand `M`):**
  Bislang behandelt `VfsState` in [`crates/kernel/src/fs/mod.rs`](../crates/kernel/src/fs/mod.rs) sämtliche
  Dateien auf dem Bootlaufwerk
  (`/boot/efi`, `FAT32 ro`) flach als reguläre `FsNodeKind::File`-Einträge, ohne gebündelte Anwendungspakete
  als navigierbare Verzeichnisbäume
  abbilden zu können. Ein neues Cleanroom-`#![no_std]`-Modul `crates/hal-fs/src/zip_app/` (`0 B` in
  `ferrum-boot`, nutzt
  [`ferrum_common::kimg::crc32_ieee`](../crates/common/src/kimg.rs)) erkennt auf `/boot/efi` Dateien mit
  case-insensitiver `.App`-Endung und gültigem
  4-Byte-ZIP-Magic-Header (`PK\x03\x04` / `PK\x05\x06`) beim Eltern-`ls` als `FsNodeKind::Directory` und parst
  `EOCD` + Central Directory samt
  `Stored` (Method `0`) und RFC-1951-`Deflate` (Method `8`) erst lazy beim `cd`, `ls`, `stat` oder `cat` im
  Container. Heap-allozierte
  Huffman-Tabellen (`#[inline(never)]`, `< 1 KiB` Stack-Frame auf dem `16-KiB`-Kernel-Stack), ein
  `1-Slot`-Payload-Cache (`<= 8 MiB` pro Datei gegen
  Re-Inflate bei `4-KiB`-`OP_VFS_READ_RANGE`-Blöcken) sowie strikte Zip-Slip-/Zip-Bomb-Grenzen ermöglichen
  nahtlose Nutzung durch Ring-3-`fsutils.elf`,
  `Tab`-Completion (`[UX-01]`), Stream-Pipes (`[UX-06]`) und `xxd`/`elfinfo` (`[UX-07]`). Sämtliche Schreib-,
  Erstell-, Verschiebe- und Löschzugriffe
  im Container-Inneren (`write`, `touch`, `mkdir`, `rm`, `rmdir`, `mv`, Redirects `>`/`>>`) sowie `rmdir` auf
  den Container selbst brechen vor jedem
  Disk-I/O deterministisch mit `FsError::ReadOnlyAppContainer` (`"read-only .App container"`, Wire-Code `11`)
  ab, während Nicht-ZIP-Dateien mit
  `.App`-Endung reguläre Dateien bleiben (Detailplan: [`docs/app-container-plan.md`](app-container-plan.md),
  Visualisierung:
  [`assets/app-container-vfs-sequence.png`](../assets/app-container-vfs-sequence.png), GitHub-Ticket:
  [#14](https://github.com/stefc/ferrum/issues/14)).
- [ ] **`[UX-12]` Automatisches Kernel-Boot-Timing-Log auf dem Bootstick (`/mnt/data` `exFAT` & `BootInfo` v9,
  Aufwand `S`):**
  Aktuell landen auf dem `FERRUMOS`-USB-Stick nur die Bootloader-Logs (`<MODELL>-<TS>-boot.log`) auf Partition
  1 (`/boot/efi`, `FAT32` strikt Read-Only), während die im Kernel bereits per `RDTSC` in
  `BOOT_STAGE_TIMELINE` (`11` Phasen) gemessenen Kernel-Bootup-Zeiten
  ([`crates/kernel/src/services.rs`](../crates/kernel/src/services.rs),
  [`crates/kernel/src/shell/bootchart.rs`](../crates/kernel/src/shell/bootchart.rs)) bislang nur im RAM
  (`bootchart`, vgl. `[UX-03]`), auf `COM1` und 1-Byte-quantisiert im NVRAM vorliegen. *Ziel:* Unmittelbar
  nach `BootStage::UiSettled` (und `commit_nvram_and_log`, also ohne Verfälschung von
  `kernel_ready_ms`/`ui_settled_ms`, vgl. `[PERF-05]`) persistiert ein schlanker Helper
  `maybe_persist_kernel_boot_log` (`#[inline(never)]`, `< 1 KiB` Stack) die komplette Boot-Timeline
  automatisch als reines ASCII-Log `<MODELL>-<YYYYMMDD-HHMMSS>-kernel.log` auf die von
  `init-usb.sh`/`update-usb-efi.sh` angelegte `exFAT`-Datenpartition `/mnt/data` (`FERRUM-DATA`, exklusiv per
  `WriteGuardMode` entsperrt). Über die zwei `reserved`-`u64`-Slots von `BootInfo` (`ABI v9`, weiterhin
  `400 B` Cross-Bitness) reicht `ferrum-boot` seinen exakten `EFI_TIME`-Zeitstempel sowie die
  Pre-Handoff-Dauern (`splash_init_ms`, `kernel_load_ms`, `drv_preload_ms`, `handoff_ms`) durch, sodass
  `*-boot.log` (Part 1) und `*-kernel.log` (Part 2) exakt paarweise korrelieren und eine durchgängige
  End-to-End-Zeitleiste ab `efi_main` bilden. Auf Medien ohne `/mnt/data` (`exFAT rw`) erfolgt ein sauberer,
  nicht-fataler Skip (`[BOOTLOG] skip`), während Host-Tests, `check-stack-sizes.py` und die
  Dual-`FAT32`/`exFAT`-QEMU-Smoke-Matrix die Persistenz samt `flush_disk()` absichern (Detailplan:
  [`docs/kernel-bootlog-plan.md`](kernel-bootlog-plan.md), Visualisierung:
  [`assets/kernel-bootlog-sequence.png`](../assets/kernel-bootlog-sequence.png), GitHub-Ticket:
  [#58](https://github.com/stefc/ferrum/issues/58)).
- [ ] **`[UX-13]` `bootchart` mit Unicode-Block-Glyphen (`U+2580..=U+2595`) & prozeduralem Zell-Renderer
  (Aufwand `S`):**
  Aktuell zeichnet `applet_bootchart` in [`crates/coreutils/src/main.rs`](../crates/coreutils/src/main.rs)
  (sowie [`crates/kernel/src/shell/bootchart.rs`](../crates/kernel/src/shell/bootchart.rs), vgl. `[UX-03]`)
  die 40-Spalten-Phasenbalken grob mit ASCII-`#`- und `.`-Zeichen, während
  [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs) neben `106` Spline-Glyphen
  bisher nur 15 prozedurale Box-Drawing-Zeichen (`draw_box_drawing_char_clipped`) kennt und
  Unicode-Block-Elemente auf Leerzeichen abbildet. *Ziel:* Ein neues, host-testbares Teilmodul
  `crates/kernel/src/graphics/block_glyphs.rs` (`~120 LOC`, entlastet `atlas.rs` gemäß `[TD-12]`) rendert
  Unicode-Block-Elemente (`U+2580..=U+2595`: horizontale/vertikale Achtel-Blöcke `▏..█`/`▁..▇`, `▀`, `▐` sowie
  Track-Schattierungen `░`/`▒`/`▓`) pixelgenau Kante-zu-Kante über die volle `cell_w × cell_h`-Zelle mit
  vollem Subpixel-Scroll-Clipping, `0 B` zusätzlichem Atlas-RAM und `0 ms` Boot-Prebake-Overhead.
  `applet_bootchart` (und `format_bootchart`) nutzt diese Block-Glyphen für `8×` feinere Sub-Cell-Balken
  (`40 × 8 = 320` Stufen, eingerahmt von `│...│`, `<= 94` sichtbare Spalten) mit einem `░`-Track und
  dauerabhängiger ANSI-256-Farbskala (`< 100 ms` Cyan, `100–249 ms` Amber, `>= 250 ms` Ember) sowie einem
  `--ascii`-Fallback für Pipes und reine ASCII-Logs (ergänzt `[UX-12]` /
  [#58](https://github.com/stefc/ferrum/issues/58) und `M13` `FeTerm` /
  [#26](https://github.com/stefc/ferrum/issues/26)). Host-Unit-Tests (Pixel-Coverage über alle 4
  Atlas-Geometrien, Clipping, Color-Key-Schutz, UTF-8-Spaltenbreite `<= 94`) sowie die QEMU-Smoke-Matrix
  sichern das Rendering samt `bootchart --ascii` ohne Regression auf `A1181`–`A1502` ab (Detailplan:
  [`docs/bootchart-block-glyphs-plan.md`](bootchart-block-glyphs-plan.md), Visualisierung:
  [`assets/bootchart-block-glyphs-blueprint.png`](../assets/bootchart-block-glyphs-blueprint.png),
  GitHub-Ticket: [#59](https://github.com/stefc/ferrum/issues/59)).
- [ ] **`[UX-14]` USB-exklusives `install`-Applet (ESP-Backup + `/EFI/FerrumOS/`, `1-GiB`-exFAT-Root `/` &
  Apple-EFI-NVRAM, Aufwand `L`):** ([#62](https://github.com/stefc/ferrum/issues/62))
  Ein eigenständiges, nur auf dem USB-Stick ausgeliefertes Ring-3-Binary (`/EFI/FERRUM/install.elf`)
  installiert ϜerrumΩΣ per Pflichtparameter `install <blockdev>` auf ein anderes Ziellaufwerk, sichert bei
  vorhandener ESP ein bestehendes `BOOTX64.EFI` als `.bak`, legt Kernel/Fonts/Utilities/Treiber unter
  `/EFI/FerrumOS/` ab und formatiert daneben eine `1 GiB` große `exFAT`-Partition (`FerrumOS`) als neuen
  Root-Mount `/` (ohne `install.elf` mitzukopieren). Da `ferrum-hal-fs::fat32` derzeit rein lesend ist,
  `storage-drv/src/wprot.rs` ESP- und Apple-Partitionen strikt schützt und `hal-nvram` bisher nur
  `FERRUM_CONFIG_GUID` schreibt, ergänzt der Entwurf einen isolierten ESP-/exFAT-Installer-Pfad (unter
  Beibehalt des `Apple-APFS`/`HFS+`-Schutzes), `\EFI\FerrumOS\`-Auflösung in `ferrum-boot` sowie das Setzen
  der Apple-EFI-NVRAM-Variable `efi-boot-device-data` (`7C436110-...`, Ziel-ESP-GPT-GUID) mit anschließendem
  Reboot (vgl. `[TD-26]` [#49](https://github.com/stefc/ferrum/issues/49)). Vollständiger Detailplan:
  [`docs/install-applet-plan.md`](install-applet-plan.md) (Visualisierung:
  [`assets/install-applet-sequence.png`](../assets/install-applet-sequence.png)).

---

## 13. Technische Schulden aus Milestone 9 (Top-5-Tickets, Stand `v0.9.0`)

- [ ] **`[TD-11]` Monolithische `hud_loop.rs` (`3.592 LOC`) aufteilen & Host-testbar machen:**
  [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) bündelt Konsolengeometrie,
  Kompass-Transitions, Fullscreen-Crossfades,
  Vim-Befehls-Dispatch, Cursor-Clipping/-Pulsing, Shell-Ausführung und Frame-Pacing außerhalb von `lib.rs`
  (ergänzt `[TD-03]`). *Ziel:*
  Aufspaltung in fokussierte Module (`hud/{geometry,transition,cursor,dispatch,loop_tick}.rs`) inkl.
  Host-Unit-Tests für Geometrie,
  Cursor-Clipping und Fokus-Historie.
- [ ] **`[TD-12]` Monolithische `exfat/mod.rs` (`1.286 LOC`), `diag_cmds.rs` (`1.304 LOC`), `ldisc.rs`
  (`998 LOC`) & `atlas.rs` (`998 LOC`):**
  [`crates/hal-fs/src/exfat/mod.rs`](../crates/hal-fs/src/exfat/mod.rs) vereint Mount, Stream-I/O,
  Cluster-/Bitmap-Allokation, Verzeichnis-Scan,
  Schreib-/Löschoperationen und Tests in einer Datei; auch `shell/diag_cmds.rs`, `tty/ldisc.rs` und
  `graphics/atlas.rs` nähern sich bzw. liegen
  über `1.000 LOC`. *Ziel:* Strukturierter Split in kleine Teilmodule ohne Stack-Budget-Regression
  (`<= 2.048 B`).
- [ ] **`[TD-13]` Permanenter Zweit-Sprite-Puffer `sprite_prev_buf` (`~3,9 MiB` / `~15,6 MiB` Retina) &
  Plan-Drift:**
  [`crates/kernel/src/runtime.rs`](../crates/kernel/src/runtime.rs) alloziert beim ersten Session-Wechsel
  dauerhaft einen zweiten
  Vollbild-Sprite-Puffer
  für lückenlose gekoppelte Slides und Fullscreen-Crossfades (`~15,6 MiB` auf `2560×1600`-Retina), während
  [`docs/tty-sessions-plan.md`](tty-sessions-plan.md) noch ein Ein-Puffer-Konzept beschreibt. *Ziel:*
  Retina-Speicher-/Frame-Zeit-Messung auf
  `A1425`/`A1502`, optionale Freigabe nach Animationsende bzw. Band-Buffer-Reduktion sowie Doku-Abgleich.
- [ ] **`[TD-14]` Breite `#[allow(dead_code)]`- & `clippy::too_many_arguments`-Attribute in `tty/`, `fs/` &
  `hud_loop.rs`:**
  In [`crates/kernel/src/tty/`](../crates/kernel/src/tty) (`#![allow(dead_code)]` in `ldisc.rs`/`vt.rs`, `17×`
  in `mod.rs`, `3×` in `manager.rs`)
  sowie [`crates/kernel/src/fs/mod.rs`](../crates/kernel/src/fs/mod.rs) und `hud_loop.rs` werden Lints
  pauschal unterdrückt. *Ziel:* Tote Helfer
  entfernen, Test-only-Code präzise mit `#[cfg_attr(not(test), allow(dead_code))]` gaten und Parameter-Structs
  (`MountRequest`, `SwitchSpec`) nutzen.
- [ ] **`[TD-15]` VFS-/Shell-Komfortlücken nach M9 (`cat`-Limit, fehlendes `cp`/`mv`, Zweit-Stick-Auto-Mount &
  `fsck`-Matrix):**
  [`crates/kernel/src/fs/automount.rs`](../crates/kernel/src/fs/automount.rs) hängt `/mnt/data` nur von der
  Boot-Disk ein (weitere `exFAT`-USB-Sticks
  erfordern manuelles `mount`); `cat` kappt bei `16 KiB` / `256` Zeilen ohne Pager, `cp`/`mv`/`rename` fehlen
  noch, und `unmount_disk_ids` meldet
  bei plötzlich abgezogenem Medium noch keinen Hinweis auf verworfene Cache-Blöcke. *Ziel:* Streaming-Pager
  für `cat`, optionales `cp`/`mv`,
  `Dirty`-Warnung bei Detach und Integration des `FAT32`+`exFAT`-`512 B`/`4Kn`-Laufs in den automatisierten
  QEMU-Smoke-Test (`[TD-10]`).

---

## 14. Offene UX-, Shell-, Non-Retina-, Batterie- & Bootzeit-Punkte

- [ ] **MacBook-Tastenkombinationen für `PgUp` / `PgDn` & zeilenweises Scrollen:**
  `Fn + Pfeil hoch` soll seitenweise nach oben (`PgUp`), `Fn + Pfeil runter` seitenweise nach unten (`PgDn`)
  und `Shift + Pfeil hoch/runter`
  zeilenweise im Scrollback scrollen. Die Software-Zuordnung liegt bereits in
  [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) und
  [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) (vgl. `[UX-02]`), muss aber auf echter
  MacBook-Hardware einschließlich
  Apple-`Fn`-Reporting (`raw[8] & 0x01`) verifiziert und bei Abweichungen behoben werden.
- [ ] **Non-Retina-Anpassungen für `A1278` und `A1181` (größerer Fullscreen-Font & ohne Bold-Lichteffekte):**
  Auf Nicht-Retina-Panels (`height < 1200`, also `A1181` und `A1278`) soll der Font im Fullscreen-Modus wieder
  vergrößert werden, um die Lesbarkeit
  zu verbessern. Außerdem entfallen auf diesen Geräten die 3D-Licht-/Impasto-Effekte bei Bold-Schriften in
  [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs) zugunsten klarer, flacher
  Fettschrift.
- [ ] **`/exit` ersatzlos streichen:**
  Der Shell-Befehl `/exit` wird ersatzlos entfernt, einschließlich Handler und Hilfe-Eintrag in
  [`crates/kernel/src/shell/diag_cmds.rs`](../crates/kernel/src/shell/diag_cmds.rs) sowie Eintrag und Tests in
  [`crates/kernel/src/shell/completion.rs`](../crates/kernel/src/shell/completion.rs).
- [ ] **Batterie-Symbol in jeder Footer-Zeile neben der Windrose:**
  In [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs) wird in jeder
  Footer-Zeile direkt neben `draw_windrose` ein
  prozedural gezeichnetes Batterie-Symbol angezeigt. Die Platzreservierung (`windrose_reserve`) wird dabei
  angepasst, damit der Footer-Text nicht
  überlappt und Systeme ohne Akku (etwa in QEMU) sauber dargestellt werden.
- [ ] **Shell-Befehl `battery` (Health, Ladekapazität und Akkustatus):**
  Ein neuer Shell-Befehl `battery` in [`crates/kernel/src/shell/`](../crates/kernel/src/shell) (samt Eintrag
  in `completion.rs` und `help`) zeigt
  Health, Ladestand, Design- und aktuelle Ladekapazität, Ladezyklen, Spannung sowie Lade- und Netzteilstatus
  an. Die Werte stammen bevorzugt aus
  Apple-SMC-/ACPI-Auslesung mit sauberem Fallback ohne Akku (ergänzt `[UX-04]`).
- [ ] **Kernel-Bootzeit (~5 s) senken & Display-/Audio-Hintergrundprozesse auf Kern 1 auslagern:**
  Die auf einigen Geräten auf bis zu rund `5 s` gestiegene Kernel-Bootzeit soll analysiert und wieder deutlich
  gedrückt werden (ergänzt `[PERF-01]`
  und `[PERF-02]`). Zudem sollen Bildschirm- und Audio-Hintergrundprozesse (`BootScreenRenderer`/Compositing
  und `AudioOutput::pump`) auf den zweiten
  CPU-Kern ausgelagert werden, damit Kern 0 den Hardware-Bring-up ohne kooperative Render- und
  Audio-Unterbrechungen durchführt (vgl. `[PERF-03]`).
- [ ] **Shell-Befehl `version` einführen:**
  Ein neuer Shell-Befehl `version` in [`crates/kernel/src/shell/`](../crates/kernel/src/shell) (samt Eintrag
  in `completion.rs` und `help`) gibt die
  Versionsnummer des laufenden Kernels aus.

---

## 15. M11-Vorstufen-TechDebt für Milestone 10 (`[TD-16]`..`[TD-19]`)

- [ ] **`[TD-16]` Entkopplung von `virt == phys` (`cpu_virt` vs. `dma_phys`) in `HalPlatform`, Treibern &
  Boot-Handoff:**
  `HalPlatform::alloc_dma_pages` in [`crates/common/src/lib.rs`](../crates/common/src/lib.rs) sowie sämtliche
  USB-/Storage-/Audio-Treiber,
  `PageTableBuilder` (`virt_base = 0` in [`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)),
  [`crates/boot/src/elf64.rs`](../crates/boot/src/elf64.rs) (`p_vaddr`) und
  [`crates/boot/src/trampoline32.rs`](../crates/boot/src/trampoline32.rs)
  setzen aktuell `virt == phys` voraus. Sobald M11 Ring-3-Prozesse in `PML4[0..255]` einblendet, würde jeder
  direkte `phys as *mut T`-Zugriff ohne
  `PHYS_MAP_OFFSET` fehlschlagen. *Ziel:* Konsequente Trennung von `cpu_virt` und `dma_phys` über einen
  zentralen `phys_to_virt`-Offset (`0` in M10,
  `0xFFFF_8000_0000_0000` ab M11) samt `p_paddr`-Unterstützung im Bootloader (Detailplan:
  [`docs/planning/M10.md`](planning/M10.md)).
- [ ] **`[TD-17]` `KERNEL_EFI_PML4`-Schutz um UEFI-Runtime-`GetVariable`/`SetVariable` ohne
  `SetVirtualAddressMap`:**
  [`crates/hal-nvram/src/backend.rs`](../crates/hal-nvram/src/backend.rs) springt nach `ExitBootServices()`
  direkt die physischen Firmware-Adressen
  in `EfiRuntimeServicesCode` (Typ `5`, `R+X`) an, da auf Apple-EFI bewusst kein `SetVirtualAddressMap()`
  aufgerufen wird. Bei aktivem User-`CR3` in
  M11 fehlt dieses Lower-Half-Identity-Mapping und würde beim NVRAM-Debounce oder Shutdown-Flush einen `#PF`
  auslösen. *Ziel:* Kapselung aller
  `EfiRuntimeNvramBackend`-Aufrufe in einen `IrqSpinLock`-geschützten Guard, der `CR3` temporär auf die
  `KERNEL_EFI_PML4` schaltet (Detailplan:
  [`docs/planning/M10.md`](planning/M10.md)).
- [ ] **`[TD-18]` Ring-3-fähige `SWAPGS`-/Exception-Return-Weichen & `IrqSpinLock`-Entkopplung von
  `KernelRuntimeState`:**
  [`crates/kernel/src/arch/irq.rs`](../crates/kernel/src/arch/irq.rs) und
  [`crates/kernel/src/arch/exceptions.rs`](../crates/kernel/src/arch/exceptions.rs) prüfen beim Eintritt noch
  nicht `CS & 3 == 3` für `swapgs`,
  `rust_exception_dispatch` (`-> !`) blockiert per `IN_EXCEPTION` jede Rückkehr nach User-Faults, und
  [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) hält `KernelRuntimeState` als exklusiven
  `&mut`-Borrow. *Ziel:* Bedingte
  `swapgs`-Weichen in IDT-Stubs, rückkehrfähiger User-Fault-Pfad sowie Herauslösen geteilter Kernel-Services
  (`SessionManager`, `VfsState`) hinter
  feingranulare `IrqSpinLock`s für `AP1` (M10) und Syscalls (M11). Ergänzt `[TD-03]` und `[TD-11]`; Detailplan
  in
  [`docs/planning/M10.md`](planning/M10.md).
- [ ] **`[TD-19]` Rekursiver User-Page-Table-Teardown in `mm/paging.rs`, `PT_NOTE`-Erhalt &
  `ed25519::verify_strict_with`:**
  [`crates/kernel/src/mm/paging.rs`](../crates/kernel/src/mm/paging.rs) besitzt noch keinen Teardown-Pfad für
  Prozess-`PML4..PT`-Bäume, und
  [`crates/kernel/kernel.ld`](../crates/kernel/kernel.ld) verwirft `*(.note .note.*)` im `/DISCARD/`-Block.
  *Ziel:* Host-getesteter
  Lower-Half-Page-Table-Reclaim (schützt Higher-Half `256..511` und refcounted RO-Frames), explizites
  `KEEP(*(.note.ferrum.*))` sowie ein
  Streaming-Helper `verify_strict_with` in [`crates/common/src/ed25519.rs`](../crates/common/src/ed25519.rs)
  ohne feste Chunk-Obergrenze. Ergänzt
  Backlog §10; Detailplan in [`docs/planning/M10.md`](planning/M10.md).

---

## 16. Release-Sicherheit & Wechselseitige Boot-Verifikation (`[TD-20]`..`[TD-21]`)

- [ ] **`[TD-20]` Wechselseitige Ed25519-Bootloader-Signatur im PE/COFF-Header (`DataDirectory[4]` + `.fsig`)
  & Kernel-Gegenprüfung
  (`REQUIRE_SIGNED=1`):**
  Aktuell prüft [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) im Release-Build
  (`require-signed-kernel`) zwar die `FRLZ4K v2`-Signatur des
  Kernels, umgekehrt akzeptiert [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs) aber noch jeden
  aufrufenden Bootloader ohne Gegenprüfung
  (etwa ein veraltetes `System/Library/CoreServices/boot.efi` oder ein manipuliertes
  `BOOTX64.EFI`/`BOOTIA32.EFI`). Ein neues Skript
  `scripts/sign-efi.py` verankert die Ed25519-Signatur dual im PE/COFF-Image — als gemappte Read-Only-Section
  `.fsig` (`FRPESIG v1`) für die sofortige
  de-relozierte In-Memory-Prüfung vor `mm::reclaim_boot_code_memory` (Phase A) sowie als `WIN_CERTIFICATE` in
  `OptionalHeader.DataDirectory[4]` für
  die Volldatei-Gegenprüfung über `/boot/efi` (Phase B, `BootInfo`-ABI `v8`). In der Entwicklungsphase und
  regulären CI (`REQUIRE_SIGNED=0`) bleibt
  weiterhin alles komplett unsigniert ohne Bootzeit-Overhead, während `REQUIRE_SIGNED=1` in
  [`.github/workflows/release.yml`](../.github/workflows/release.yml) beide Richtungen
  (`require-signed-kernel` + `require-signed-bootloader`)
  gleichzeitig aktiviert. Nutzt `ed25519::verify_strict_with` aus `[TD-19]` und ergänzt die
  `ELF64`-Note-Signatur aus §10; vollständiger Detailplan in
  [`docs/bootloader-signing-plan.md`](bootloader-signing-plan.md) (Visualisierung:
  [`assets/bootloader-pe-signing-sequence.png`](../assets/bootloader-pe-signing-sequence.png), GitHub-Ticket:
  [#10](https://github.com/stefc/ferrum/issues/10)).
- [ ] **`[TD-21]` Wechselseitige Release-SemVer-Prüfung (`PE/COFF .fver` ↔ `ELF64 PT_NOTE`) & dreiteilige
  Version unter dem Volume-Icon:**
  Bislang betten [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) und
  [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs) den
  Versionsstring `FERRUM_VERSION` (`<major>.<minor>.<git_height>+<hash>`) nur für Textausgaben ein, ohne
  wechselseitig zu prüfen, dass Bootloader und
  Kernel aus exakt demselben Release-Build stammen, und `.disk_label` unter dem Apple-EFI-Volume-Icon nutzt
  hartcodierte Strings (bzw. verliert in
  [`.github/workflows/release.yml`](../.github/workflows/release.yml) den Namen `ϜerrumΩΣ`). *Ziel:* Ein
  `#![forbid(unsafe_code)]`-Modul
  `crates/common/src/version_check.rs` verankert einen 64-Byte-`FerrumVersionRecord` statisch im PE/COFF-Image
  (`OptionalHeader`
  `/version:<major>.<minor>` + gemappte Read-Only-Section `.fver`) sowie als echte `@note`-Sektion
  `.note.ferrum.version` (`PT_NOTE` `"FVER"`
  innerhalb von `R+NX`-`.rodata`) im `ELF64`-Kernel. Im Release-Profil (`cfg!(not(debug_assertions))`)
  verweigert `ferrum-boot` vor
  `ExitBootServices()` den Aufruf eines Kernels mit abweichender `PT_NOTE`-SemVer, während `ferrum-kernel`
  über `BootInfo`-ABI `v8`
  (`bootloader_image_base`/`size`, gegen `EfiLoaderCode` geprüft) den PE-Header seines Aufrufers im RAM
  gegenprüft und bei Konflikt mit lila Krabbe
  (`BOOT VERSION MISMATCH`) anhält. Zusätzlich leitet `scripts/version-info.py` den vorderen dreiteiligen
  SemVer-Teil (`<major>.<minor>.<git_height>`)
  automatisch für `.disk_label` / `.disk_label_2x` (`ϜerrumΩΣ <major>.<minor>.<git_height>`) unter dem
  Volume-Icon ab (ergänzt `[TD-20]`; Detailplan:
  [`docs/version-check-plan.md`](version-check-plan.md), Visualisierung:
  [`assets/bootloader-kernel-version-sequence.png`](../assets/bootloader-kernel-version-sequence.png),
  GitHub-Ticket:
  [#13](https://github.com/stefc/ferrum/issues/13)).
