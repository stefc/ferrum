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
- [ ] **Startup-Manager-Label auf `MacBook5,2` (`MB52.0088`, EFI `0x0001000A` — Prio: niedrig):** [`scripts/make-usb-img.sh`](../scripts/make-usb-img.sh) und [`scripts/update-usb-efi.sh`](../scripts/update-usb-efi.sh) legen `.disk_label*` (`+h`) unter `/`, `/EFI/BOOT/` und `/System/Library/CoreServices/` (neben `boot.efi`) ab, womit `A1278`–`A1502` das Label direkt anzeigen. Ein 10-Varianten-Matrix-Test auf echtem `A1181` hat bestätigt, dass die 2009er Firmware jede ungeblesste FAT32-Partition unabhängig von Pfad, `+h` oder `SystemVersion.plist` pauschal mit `"EFI Boot"` beschriftet und `/.disk_label` auf FAT32 nur bei aktivem Port-Blessing (`efi-boot-device`) lädt. *Optionale Idee (niedrige Prio):* Kleine statische Read-Only-`HFS+`-Booter-Partition (~4 MiB mit gesetztem `finderInfo[0]`/`[1]`-Blessing für `boot.efi`, `.VolumeIcon.icns` und `.disk_label*`), während [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) und der Kernel ohne eigenen HFS+-Treiber weiterhin `kernel.a*`, `EFI/FERRUM/*.elf` und `boot.log` von der benachbarten FAT32-Partition nutzen (Trade-off: zweiter `"EFI Boot"`-Eintrag im Mac-Bootmenü, solange `/EFI/BOOT/BOOTX64.EFI` für QEMU/PC-UEFI auf FAT32 bleibt).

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
- [x] **Stack-Sentinel & Live-High-Watermark-Telemetrie (`16-KiB`-Kernel-Stack & `IST1`):** *In Milestone M10 (`v0.10.0`, Phase 2) umgesetzt:* `mm::stack_probe` füllt `BSP`- und `IST1`-Stack mit `0xAA55_AA55_AA55_AA55`-Sentinels und zeigt Peak-Nutzung sowie Headroom zur `4-KiB`-Guard-Page live in `mem` an.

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
- [x] **`[TD-03]` Gespaltene Kernel-Crate-Wurzel (`lib.rs` vs. `main.rs`) & `256-KiB`-`.bss`-Altlast bereinigen:**
  *In Milestone M9 & M10 (`v0.10.0`, Phase 2) umgesetzt:* `hud_loop.rs` (`3.592 LOC`) wurde in [`crates/kernel/src/hud/`](../crates/kernel/src/hud) aufgeteilt, die Host-testbaren Module über `lib.rs` angebunden und gemeinsam genutzte Kernel-Services in [`crates/kernel/src/services.rs`](../crates/kernel/src/services.rs) gekapselt.
- [x] **`[TD-04]` Echte `CoopScheduler`-Anbindung mit sofortigem IRQ-Wakeup & konsistente HUD-Dirty-Restauration:**
  *In Milestone M10 (`v0.10.0`, Phase 2 & 4) umgesetzt:* `CoopScheduler` taktet alle periodischen Jobs mit echter `RDTSC`-Laufzeitmessung, `pace_frame` bricht bei `PCI_IRQ_PENDING`/Input sofort (`< 1 ms`) aus `hlt` aus, und [`crates/kernel/src/hud/glass.rs`](../crates/kernel/src/hud/glass.rs) stellt eine zentrale, `Rgb`/`Bgr`- und colorkey-sichere Glas-Restauration bereit.
- [x] **`[TD-05]` Konsolidierung von Font-/GPU-/Target-Altlasten, Call-Graph-Stack-Check & Release-/Doku-Synchronisation:**
  *In Milestone M10 (`v0.10.0`, Phase 2) umgesetzt:* Statische Call-Chain-Prüfung in [`scripts/check-stack-sizes.py`](../scripts/check-stack-sizes.py) aktiv (`13,7 / 16 KiB`), tote Targets/Features bereinigt und Kerndokumentation synchronisiert. *(Die Font-Pfad-Konsolidierung wandert regulär in M12/M13.)*

---

## 9. Technische Schulden aus Milestone 8 (Top-5-Tickets, Stand `v0.8.0`)

- [x] **`[TD-06]` `USB-BOT`-Unterstützung auf `OHCI` (`A1181` `MacBook5,2`) & Bulk-Hotplug-Cleanup:**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* [`crates/hal-usb/src/ohci.rs`](../crates/hal-usb/src/ohci.rs) ergänzt `OHCI`-Bulk-ED/TD-Pipes (`+364 LOC`),
  und `detach_usb_bot_disks` in [`crates/kernel/src/drivers/storage/mod.rs`](../crates/kernel/src/drivers/storage/mod.rs) samt
  `vfs.unmount_disk_ids` in [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) räumen `BlockSubsystem` und `VfsState` beim
  Abziehen auf. *(Echte `A1181`-`OHCI`-USB-Hardware-Verifikation noch offen.)*
- [ ] **`[TD-07]` VT-d-/IOMMU-Pfade & Apple-NVMe-`FLUSH`/`FLR`-Hardening auf `A1502` (`MacBookPro12,1`):**
  *Teilweise in M9 (`v0.9.0`) umgesetzt:* Durchgängige `VFS`→Storage-`FLUSH`-Kette (`NVM FLUSH`, `AHCI FLUSH CACHE EXT`, `SCSI SYNCHRONIZE CACHE(10)`)
  bei `umount`, `reboot` und `poweroff` (`ACPI S5`). *Offen:* Gehärtete `D3`/`FLR`-Reset-Timeouts und dokumentierte IOMMU-/DMA-Grenzprüfung für
  `DMAR` (`39b`, `INTR_REMAP=1`, `X2APIC_OPT_OUT=1`) und `144D:A80D` (`VS 2.0`, Bus `04`) auf echtem `A1502`.
- [ ] **`[TD-08]` AHCI-/NVMe-Completion per IRQ/MSI-X & Multi-Sector-PRDT-/PRP-Chaining:**
  [`crates/hal-storage/src/ahci/port.rs`](../crates/hal-storage/src/ahci/port.rs) und
  [`crates/hal-storage/src/nvme/mod.rs`](../crates/hal-storage/src/nvme/mod.rs) nutzen aktuell synchrone Einzel-Queue-Completions per Polling.
  *Ziel:* Interrupt-gestützte Completion (MSI/MSI-X) und effizienteres Multi-Sektor-Streaming als Grundlage für schnelles WAV-/Font-Laden in
  M11–M12 ohne Vergrößerung des `16-KiB`-Stacks.
- [x] **`[TD-09]` Modularisierung von `crates/kernel/src/drivers/storage.rs` (`1.175 LOC`):**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* Aufgeteilt in
  [`crates/kernel/src/drivers/storage/`](../crates/kernel/src/drivers/storage) (`mod.rs`, `ahci_bind.rs`, `nvme_bind.rs`, `usb_bot_bind.rs`,
  `registry.rs`).
- [x] **`[TD-10]` Automatisierter Storage-QEMU-Smoke-Test (`make-qemu-test-disks.py`):**
  *In Milestone M10 (`v0.10.0`, Phase 6) umgesetzt:* [`scripts/smoke-test-qemu.py`](../scripts/smoke-test-qemu.py) + `make test-qemu-smoke` prüft automatisch `9/9` Fälle (`a1278` AHCI/xHCI/EHCI/exFAT + `5G` High-RAM `ZoneNormal`+`AP1`, `a1502` NVMe `512 B`/`4Kn` Bus 04, `a1181` `core2duo` TCG+OHCI, jeweils `-smp 2` & `-smp 1`).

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
- [x] **Wortweises Springen im Prompt per `Option + Left` / `Option + Right`:**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* `DecodedKey::WordLeft`/`WordRight` in
  [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) (`word_left_boundary`, `word_right_boundary`, inkl. UTF-8-Umlaute und
  Pfadtrenner `/`, `-`, `.`, abgesichert durch Host-Unit-Test `option_arrow_jumps_utf8_words_and_path_segments`).
- [ ] **Ed25519-Signatur direkt in der Executable als `ELF64`-Note ablegen (`.note.ferrum.sig`):**
  - *Teilweise in Milestone M11 (`v0.11.0`) umgesetzt:* Alle 8 Ring-3-Utilities unter `/boot/efi/EFI/FERRUM/*.elf` tragen ihre Ed25519-Signatur
    (`PT_NOTE` `SIG1` + `APP1`, Owner `"FERRUM"`) bereits direkt im `ELF64`-Binary und werden vom `#![forbid(unsafe_code)]`-Verifier in
    [`crates/kernel/src/proc/elf_verify.rs`](../crates/kernel/src/proc/elf_verify.rs) geprüft.
  - *Noch offen für Kernel-Images:* [`scripts/pack-kernel.py`](../scripts/pack-kernel.py) kapselt die Kernel-Signatur weiterhin ausschließlich im
    äußeren `FRLZ4K\0\x02`-Container (`88 B`-Header); eine optionale `PT_NOTE`-Prüfung direkt im entpackten `kernel.<modell>` (`crates/boot`)
    bleibt als Folgepunkt offen.

---

## 11. Boot- & Laufzeit-Beschleunigung (Performance-Tickets `[PERF-01]`..`[PERF-05]`)

- [x] **`[PERF-01]` Überlappte USB- & Storage-Bring-up-State-Machine (`-300..800 ms` Bootzeit, Aufwand `M`):**
  *In Milestone M10 (`v0.10.0`, Phase 3) umgesetzt:* Parallele `xHCI`-Root-Port-Resets mit `DefaultAddressZeroGuard` (`EHCI`/`OHCI`) und Lazy-USB-String-Deskriptoren in [`crates/hal-usb/src/enum_core.rs`](../crates/hal-usb/src/enum_core.rs).
- [x] **`[PERF-02]` Bedarfsgesteuertes `<MODELL>-hardware.txt` & Single-Pass-Splash vor `ExitBootServices()` (`-400..1.000 ms`, Aufwand `S–M`):**
  *In Milestone M10 (`v0.10.0`, Phase 3) umgesetzt:* `check_existing_hw_inventory_version` überspringt identische `<MODELL>-hardware.txt`-Dumps (`hw_dump: cached (skip)`), und `init_fast_single_pass` senkte `splash_init_ms` auf realer Hardware um `3,0–3,8×` (`A1278`: `173 ms`, `A1425`: `385 ms`, `A1502`: `271 ms`, `A1181`: `324 ms`).
- [x] **`[PERF-03]` Asymmetrischer Media-Core auf Kern 1 (`AMP light`: `AP1`-Bring-up & paralleles `GlyphAtlas`-Prebake):**
  *In Milestone M10 (`v0.10.0`, Phase 4) umgesetzt:* [`crates/kernel/src/arch/smp.rs`](../crates/kernel/src/arch/smp.rs) startet `AP1` (bevorzugt physischen Zweitkern, `CR3 < 4 GiB` in `ZoneDma32`, temporäres `R+X`-Trampolin `0x8000`, reiner Integer-`ap1_asm_entry` mit `PAT-WC` & `SSE2`/`AVX`) und bäckt `GLYPH_ATLAS` parallel vor (Ausbau auf permanentes Audio-/Compositing-Offloading siehe `[TD-22]`).
- [x] **`[PERF-04]` Sofortiger Input-IRQ-Wakeup in `pace_frame` (`< 1 ms` Tipp-Latenz, Aufwand `S`):**
  *In Milestone M10 (`v0.10.0`, Phase 4) umgesetzt:* `should_break_out_of_pace` in [`crates/kernel/src/hud/pacing.rs`](../crates/kernel/src/hud/pacing.rs) und [`crates/kernel/src/hud/loop_tick.rs`](../crates/kernel/src/hud/loop_tick.rs) weckt `pace_frame` sofort bei `PCI_IRQ_PENDING` oder anstehenden Input-Events.
- [x] **`[PERF-05]` Deduplizierter `VFS`-Auto-Mount, `exFAT`-Batch-Reads & überlapptes Splash-Fade/Slide-In (`-350..750 ms`, Aufwand `S–M`):**
  *In Milestone M10 (`v0.10.0`, Phase 3) umgesetzt:* [`crates/kernel/src/fs/automount.rs`](../crates/kernel/src/fs/automount.rs) übernimmt geprobte Volumes direkt ohne Doppel-Mount, liest `12`-Sektor-`exFAT`-BootChecksums am Stück, und `run_main_loop` überlappt Splash-Fade-Out (`>= 40 %`) mit dem Nord-Panel-Slide-In.

---

## 12. „Forge Glass“-UX, Shell-Komfort & Hardware-Diagnose (UX-Tickets `[UX-01]`..`[UX-08]`)

- [x] **`[UX-01]` Tab-Completion & Live-Syntax-Färbung im Shell-Prompt (Aufwand `S–M`):**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* [`crates/kernel/src/shell/completion.rs`](../crates/kernel/src/shell/completion.rs) (`KNOWN_COMMANDS`,
  `is_known_command`, kontextsensitive Vervollständigung für Befehle, Partitionen und `/boot/efi`-/`/mnt/*`-Pfade) sowie Live-Syntax-Färbung im
  Prompt in [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs).
- [x] **`[UX-02]` Scrollback-Navigation & Standard-Editier-Shortcuts in der HUD-Konsole (Aufwand `S`):**
  *In Milestone M9 (`v0.9.0`) umgesetzt:* `PageUp`/`PageDown` (inkl. Apple `Fn+↑`/`Fn+↓` über `HidKeyTransition::apple_fn`), `Shift+↑/↓` im
  Scrollback-Ringpuffer sowie `Ctrl+L` (Clear), `Ctrl+C`, `Ctrl+U` und `Ctrl+W` in
  [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) und [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs).
  *(Physischer `Fn+↑`/`Fn+↓`-Byte-8-Test auf echter MacBook-Tastatur noch offen.)*
- [x] **`[UX-03]` `bootchart`-Shell-Befehl & Boot-Stage-Timeline (Aufwand `S`):**
  *In Milestone M10 (`v0.10.0`, Phase 3) umgesetzt:* [`crates/kernel/src/shell/bootchart.rs`](../crates/kernel/src/shell/bootchart.rs) erfasst alle `RDTSC`-Bootstufen (`kernel_ready_ms` / `ui_settled_ms`) und rendert sie als Balkendiagramm (`bootchart`). *(Optionaler Dateiexport `dmesg --save` auf `/mnt/data` bleibt als Folgepunkt offen.)*
- [x] **`[UX-04]` MacBook-SMC-Telemetrie & Live-Hotplug-Feedback im HUD-Header (Aufwand `M`):**
  *In Milestone M10 (`v0.10.0`, Phase 6) umgesetzt:* Read-Only-Apple-SMC-Treiber in [`crates/kernel/src/drivers/smc.rs`](../crates/kernel/src/drivers/smc.rs) (mit `failed_keys_mask`-Caching, `BBIN`-Fallback & QEMU-Sofortabbruch) plus `smc`/`battery`-Befehle und Kupfer-Hotplug-Rim-Pulse.
- [x] **`[UX-05]` Echter Vim-Normal-Mode (`/pattern`-Suche, `gg`/`G`, `j`/`k`) & Cross-Session-Yank (`yy`/`p`) (Aufwand `S–M`):**
  *In Milestone M10 (`v0.10.0`, Phase 5) umgesetzt:* Vollständige Normal-Mode-Navigation (`j`/`k`, `gg`/`G`, `Ctrl+U`/`D`), `/pattern`-Smartcase-Suche (`n`/`N`) mit Highlight und Cross-Session-Yank (`yy`/`p`) in [`crates/kernel/src/tty/vim_cmd.rs`](../crates/kernel/src/tty/vim_cmd.rs).
- [x] **`[UX-06]` Rechtsbündiger `RPROMPT` (`RDTSC`-Zyklen & `µs`), `Ctrl+R`-History-Suche & Zero-Fork-Stream-Pipes (Aufwand `S–M`):**
  *In Milestone M10 (`v0.10.0`, Phase 5) umgesetzt:* `RPROMPT` (`µs`/Zyklen), `Ctrl+R`-Reverse-I-Search in [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs) und Zero-Fork-Stream-Pipeline (`| grep`, `| head`, `| wc`, `| xxd`, `> file`) in [`crates/kernel/src/shell/pipe.rs`](../crates/kernel/src/shell/pipe.rs).
- [x] **`[UX-07]` Bare-Metal-MMU- & Hardware-Inspektor (`ptwalk`, `cpuid`, `msr`, `pci --dump`, `xxd`, `elfinfo`) (Aufwand `S–M`):**
  *In Milestone M10 (`v0.10.0`, Phase 6) umgesetzt:* [`crates/kernel/src/shell/inspect_cmds.rs`](../crates/kernel/src/shell/inspect_cmds.rs) bietet `ptwalk`, `cpuid`, whitelisted `msr`, `pci --dump`, `PTE_PRESENT`-geprüftes `xxd` und `elfinfo`.
- [x] **`[UX-08]` Live-Dashboard-Modus `watch <ms> <cmd>` & Fullscreen-`:vsplit <dir>` (Aufwand `S–M`):**
  *In Milestone M10 (`v0.10.0`, Phase 5) umgesetzt:* Nicht-blockierender `watch`-Modus (`Ctrl+C`/`q`, `OSC 7501`) und Fullscreen-`:vsplit <dir>` in [`crates/kernel/src/hud/dispatch.rs`](../crates/kernel/src/hud/dispatch.rs) & [`crates/kernel/src/hud/geometry.rs`](../crates/kernel/src/hud/geometry.rs).

---

## 13. Technische Schulden aus Milestone 9 (Top-5-Tickets, Stand `v0.9.0`)

- [x] **`[TD-11]` Monolithische `hud_loop.rs` (`3.592 LOC`) aufteilen & Host-testbar machen:**
  *In Milestone M10 (`v0.10.0`, Phase 2) umgesetzt:* Aufgeteilt in [`crates/kernel/src/hud/`](../crates/kernel/src/hud) (`geometry.rs`, `glass.rs`, `transition.rs`, `cursor.rs`, `dispatch.rs`, `loop_tick.rs`, `pacing.rs`) inkl. Host-Unit-Tests (weiterer Split von `dispatch.rs` siehe `[TD-21]`).
- [ ] **`[TD-12]` Monolithische `exfat/mod.rs` (`1.286 LOC`), `diag_cmds.rs` (`1.304 LOC`), `ldisc.rs` (`998 LOC`) & `atlas.rs` (`998 LOC`):**
  [`crates/hal-fs/src/exfat/mod.rs`](../crates/hal-fs/src/exfat/mod.rs) vereint Mount, Stream-I/O, Cluster-/Bitmap-Allokation, Verzeichnis-Scan,
  Schreib-/Löschoperationen und Tests in einer Datei; auch `shell/diag_cmds.rs`, `tty/ldisc.rs` und `graphics/atlas.rs` nähern sich bzw. liegen
  über `1.000 LOC`. *Ziel:* Strukturierter Split in kleine Teilmodule ohne Stack-Budget-Regression (`<= 2.048 B`).
- [ ] **`[TD-13]` Permanenter Zweit-Sprite-Puffer `sprite_prev_buf` (`~3,9 MiB` / `~15,6 MiB` Retina) & Plan-Drift:**
  [`crates/kernel/src/runtime.rs`](../crates/kernel/src/runtime.rs) alloziert beim ersten Session-Wechsel dauerhaft einen zweiten Vollbild-Sprite-Puffer
  für lückenlose gekoppelte Slides und Fullscreen-Crossfades (`~15,6 MiB` auf `2560×1600`-Retina), während
  [`docs/tty-sessions-plan.md`](tty-sessions-plan.md) noch ein Ein-Puffer-Konzept beschreibt. *Ziel:* Retina-Speicher-/Frame-Zeit-Messung auf
  `A1425`/`A1502`, optionale Freigabe nach Animationsende bzw. Band-Buffer-Reduktion sowie Doku-Abgleich.
- [ ] **`[TD-14]` Breite `#[allow(dead_code)]`- & `clippy::too_many_arguments`-Attribute in `tty/`, `fs/` & `hud_loop.rs`:**
  In [`crates/kernel/src/tty/`](../crates/kernel/src/tty) (`#![allow(dead_code)]` in `ldisc.rs`/`vt.rs`, `17×` in `mod.rs`, `3×` in `manager.rs`)
  sowie [`crates/kernel/src/fs/mod.rs`](../crates/kernel/src/fs/mod.rs) und `hud_loop.rs` werden Lints pauschal unterdrückt. *Ziel:* Tote Helfer
  entfernen, Test-only-Code präzise mit `#[cfg_attr(not(test), allow(dead_code))]` gaten und Parameter-Structs (`MountRequest`, `SwitchSpec`) nutzen.
- [ ] **`[TD-15]` VFS-/Shell-Komfortlücken nach M9 (`cat`-Limit, fehlendes `cp`/`mv`, Zweit-Stick-Auto-Mount & `fsck`-Matrix):**
  [`crates/kernel/src/fs/automount.rs`](../crates/kernel/src/fs/automount.rs) hängt `/mnt/data` nur von der Boot-Disk ein (weitere `exFAT`-USB-Sticks
  erfordern manuelles `mount`); `cat` kappt bei `16 KiB` / `256` Zeilen ohne Pager, `cp`/`mv`/`rename` fehlen noch, und `unmount_disk_ids` meldet
  bei plötzlich abgezogenem Medium noch keinen Hinweis auf verworfene Cache-Blöcke. *Ziel:* Streaming-Pager für `cat`, optionales `cp`/`mv`,
  `Dirty`-Warnung bei Detach und Integration des `FAT32`+`exFAT`-`512 B`/`4Kn`-Laufs in den automatisierten QEMU-Smoke-Test (`[TD-10]`).

---

## 14. Offene UX-, Shell-, Non-Retina-, Batterie- & Bootzeit-Punkte

- [ ] **MacBook-Tastenkombinationen für `PgUp` / `PgDn` & zeilenweises Scrollen:**
  `Fn + Pfeil hoch` soll seitenweise nach oben (`PgUp`), `Fn + Pfeil runter` seitenweise nach unten (`PgDn`) und `Shift + Pfeil hoch/runter`
  zeilenweise im Scrollback scrollen. Die Software-Zuordnung liegt bereits in
  [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) und
  [`crates/kernel/src/hud_loop.rs`](../crates/kernel/src/hud_loop.rs) (vgl. `[UX-02]`), muss aber auf echter MacBook-Hardware einschließlich
  Apple-`Fn`-Reporting (`raw[8] & 0x01`) verifiziert und bei Abweichungen behoben werden.
- [x] **Non-Retina-Anpassungen für `A1278` und `A1181` (größerer Fullscreen-Font & ohne Bold-Lichteffekte):**
  *In Milestone M10 (`v0.10.0`, Phase 5) umgesetzt:* Non-Retina (`height < 1200`) behält im Fullscreen den größeren Normalschnitt (`GLYPH_ATLAS`) und rendert Bold-Glyphen in [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs) klar und flach ohne 3D-Impasto.
- [x] **`/exit` ersatzlos streichen:**
  *In Milestone M10 (`v0.10.0`, Phase 5) umgesetzt:* Handler, Hilfe und Completion-Eintrag entfernt (`slash_exit_is_removed_and_version_is_completed`).
- [x] **Batterie-Symbol in jeder Footer-Zeile neben der Windrose:**
  *In Milestone M10 (`v0.10.0`, Phase 6) umgesetzt:* Prozedurales Batterie-Symbol direkt neben der Windrose in [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs) inkl. QEMU-/AC-Fallback.
- [x] **Shell-Befehl `battery` (Health, Ladekapazität und Akkustatus):**
  *In Milestone M10 (`v0.10.0`, Phase 6) umgesetzt:* `battery` (und `smc`) in [`crates/kernel/src/shell/diag_cmds.rs`](../crates/kernel/src/shell/diag_cmds.rs) auf Basis von [`crates/kernel/src/drivers/smc.rs`](../crates/kernel/src/drivers/smc.rs) (inkl. `BBIN`-Fallback & `failed_keys_mask`).
- [x] **Kernel-Bootzeit (~5 s) senken & Display-/Audio-Hintergrundprozesse auf Kern 1 auslagern:**
  *In Milestone M10 (`v0.10.0`, Phase 3 & 4) umgesetzt:* Single-Pass-Splash (`3,0–3,8×` schneller auf `A1181`–`A1502`), Auto-Mount-Dedup, parallele USB-Resets und `AP1`-Prebake (vgl. `[PERF-01]`–`[PERF-05]`, `[TD-22]`).
- [x] **Shell-Befehl `version` einführen:**
  *In Milestone M10 (`v0.10.0`, Phase 5) umgesetzt:* `version` gibt die eingebettete Kernel-Version inkl. Profil und Commit-Hash aus.

---

## 15. M11-Vorstufen-TechDebt für Milestone 10 (`[TD-16]`..`[TD-19]`)

- [x] **`[TD-16]` Entkopplung von `virt == phys` (`cpu_virt` vs. `dma_phys`) in `HalPlatform`, Treibern & Boot-Handoff:**
  *In Milestone M10 (`v0.10.0`, Phase 1) umgesetzt:* `DmaAllocation` (`cpu_virt`/`dma_phys`), `phys_to_virt`-Brücke sowie `p_paddr`-Loader in [`crates/boot/src/elf64.rs`](../crates/boot/src/elf64.rs) und `map_higher_half_alias_2m` in [`crates/boot/src/trampoline32.rs`](../crates/boot/src/trampoline32.rs).
- [x] **`[TD-17]` `KERNEL_EFI_PML4`-Schutz um UEFI-Runtime-`GetVariable`/`SetVariable` ohne `SetVirtualAddressMap`:**
  *In Milestone M10 (`v0.10.0`, Phase 1) umgesetzt:* `EfiRuntimeCallGuard` in [`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs) kapselt alle `GuardedEfiNvramBackend`-Aufrufe mit `IrqSpinLock` und `CR3`-Sicherung.
- [x] **`[TD-18]` Ring-3-fähige `SWAPGS`-/Exception-Return-Weichen & `IrqSpinLock`-Entkopplung von `KernelRuntimeState`:**
  *In Milestone M10 (`v0.10.0`, Phase 1 & 2) umgesetzt:* Bedingtes `CS & 3 == 3`-`swapgs` in [`crates/kernel/src/arch/irq.rs`](../crates/kernel/src/arch/irq.rs) & [`crates/kernel/src/arch/exceptions.rs`](../crates/kernel/src/arch/exceptions.rs), `UserFaultRecovery` sowie [`crates/kernel/src/services.rs`](../crates/kernel/src/services.rs).
- [x] **`[TD-19]` Rekursiver User-Page-Table-Teardown in `mm/paging.rs`, `PT_NOTE`-Erhalt & `ed25519::verify_strict_with`:**
  *In Milestone M10 (`v0.10.0`, Phase 1) umgesetzt:* `teardown_user_address_space` in [`crates/kernel/src/mm/paging.rs`](../crates/kernel/src/mm/paging.rs), `KEEP(*(.note.ferrum.*))` in [`crates/kernel/kernel.ld`](../crates/kernel/kernel.ld) und `verify_strict_with` in [`crates/common/src/ed25519.rs`](../crates/common/src/ed25519.rs).

---

## 16. Technische Schulden aus Milestone 10 (Top-5-Tickets, Stand `v0.10.0`)

- [ ] **`[TD-20]` `x2APIC`- & Broadwell-`INTR_REMAP`-Support (`A1502`/`A1708`):**
  [`crates/kernel/src/arch/apic.rs`](../crates/kernel/src/arch/apic.rs) bricht bei aktivem `IA32_APIC_BASE.EXTD` (`x2APIC`) frühzeitig ab, und auf echtem `A1502` meldet `DMAR` `INTR_REMAP_ACTIVE=1`, sodass aktuell der `RDTSC`-Fallback (`monotonic_ms` / `hlt_timer_unreliable`) in [`crates/kernel/src/hud/loop_tick.rs`](../crates/kernel/src/hud/loop_tick.rs) einspringt. *Ziel:* MSR-basierten `x2APIC`-Timer- und `EOI`-Pfad (`0x80B`/`0x832`/`0x838`) samt `irq.rs`-Dispatch ergänzen, damit `A1502`/`A1708` wieder stromsparendes `hlt`-Pacing mit `1000-Hz`-LAPIC-IRQs nutzen.
- [ ] **`[TD-21]` Monolithische `hud/dispatch.rs` (`1.954 LOC`), `boot/main.rs` (`2.035 LOC`) & `uefi.rs` (`1.844 LOC`):**
  Trotz erfolgreichem Split von `hud_loop.rs` (`[TD-11]`) bündelt [`crates/kernel/src/hud/dispatch.rs`](../crates/kernel/src/hud/dispatch.rs) weiterhin Viewport-Rendering, Eingabe-Routing, Vim-Modus und Shell-Dispatch (`dispatch_shell_line` liegt mit `1.992 B` dicht am `2.048-B`-Limit); auch [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) und [`crates/boot/src/uefi.rs`](../crates/boot/src/uefi.rs) überschreiten `1.800 LOC`. *Ziel:* Aufteilung in fokussierte Teilmodule und Reduktion von `dispatch_shell_line` auf `<= 1.536 B`.
- [ ] **`[TD-22]` `AP1`-Media-Core über Prebake hinaus erweitern & SMP-Crash-Freeze testen (`AMP light`):**
  [`crates/kernel/src/media_worker.rs`](../crates/kernel/src/media_worker.rs) übernimmt auf `AP1` aktuell das parallele `GLYPH_ATLAS`-Prebake und legt `AP1` nach Handover per `cli; hlt` schlafen, während laufendes Audio-Pumping und HUD-Compositing auf `BSP` bleiben (ergänzt `[PERF-03]`). *Ziel:* Optionales dauerhaftes SPSC-Audio-/Compositing-Offloading auf `AP1` sowie automatisierter `-smp 2`-Fault-Test für `broadcast_crash_stop_others()`.
- [ ] **`[TD-23]` `splash.rs`-Split (`4.929 LOC`) & Stack-Call-Chain-Headroom (`13,7 / 16 KiB`):**
  [`crates/common/src/splash.rs`](../crates/common/src/splash.rs) ist mit `4.929 LOC` die größte Datei im Repo (`1.984 B` Einzelframes), und die statische Call-Chain ab `_kernel_start` in [`scripts/check-stack-sizes.py`](../scripts/check-stack-sizes.py) erreicht `13.720 / 16.384 B` (`~2,6 KiB` Reserve vor M11-Syscall-Pfaden). *Ziel:* `splash.rs` in Layout/Shader/Animation/Text aufteilen und Top-Frames entlang `run_main_loop -> dispatch_shell_line` um mindestens `2 KiB` absenken.
- [ ] **`[TD-24]` Abschließende Hardware-Regression auf `A1181`–`A1502` mit `v0.10.118+7886eaa`:**
  Die M10-Post-Test-Fixes für `A1502` (Audio-Handoff ohne Ring-Loop, synchrones Footer-Sprite-Mirroring, `hlt`-Oversleep-Wächter, SMC-`failed_keys_mask`/`BBIN`) und `A1181` (`write_boot_log_opts` ohne Doppel-Flush + NVRAM-Self-Heal von `BootConfig=0x7F`) sind in QEMU (`9/9 PASS`, WAV `block_repeats=0`) verifiziert, auf den vier physischen MacBooks aber noch gegenzutesten. *Ziel:* Hardware-Gegentest inkl. `bootchart`, `battery`, `ptwalk` und `Fn+↑/↓` durchführen und finale Bootzeiten in [`docs/audio-benchmarks.md`](audio-benchmarks.md) nachtragen.

---

## 17. Technische Schulden aus Milestone 11 (Top-5-Tickets, Stand `v0.11.0`)

- [ ] **`[TD-25]` Ring-3-Prozess-Monolith `proc/table.rs` (`1.485 LOC`) & fehlende Timer-Preemption (`Phase A` kooperativ):**
  [`crates/kernel/src/proc/table.rs`](../crates/kernel/src/proc/table.rs) bündelt Prozess-Allokation, `Parked`-Warm-Pool, ELF-Mapping, Spawn/Reap und IPC-Wartezustände in einer Datei, und Ring-3-Utilities laufen aktuell kooperativ bis `sys_exit` ohne Timer-Preemption gegen CPU-gebundene Endlosschleifen. *Ziel:* Aufteilung in `spawn.rs`/`pool.rs`/`reap.rs` sowie ein präemptiver LAPIC-Timer-Quantum-Cut (z. B. `10 ms`) mit `FXSAVE`/`XSAVE`-Sicherung für langlebige Ring-3-Dienste in M12.
- [ ] **`[TD-26]` Dauerhafte `EfiBootServicesCode`-Reservierung & `KERNEL_EFI_PML4`-Runtime-Härte auf `A1278`–`A1502`:**
  Durch den `A1181`-Startup-Manager-Fix (`7ccfd66`) bleibt `EfiBootServicesCode` (Typ `3`) vom Stufe-A-Reclaim ausgenommen und dauerhaft `R+X` in `KERNEL_EFI_PML4` gemappt, weil Apple EFI `0x0001000A` nach `Alt`-Boot aus `SetVariable` in diesen Bereich springt. *Ziel:* Gezielter `nvram`-Schreibtest nach Stufe-B-Reclaim auf `A1278`/`A1425`/`A1502` sowie eine optionale `#PF`-Recovery innerhalb `EfiRuntimeCallGuard` (analog Linux `efi_crash_gracefully_on_page_fault`) für fehlerhafte Firmware-Aufrufe.
- [ ] **`[TD-27]` Automatisierter QEMU-Tamper-Negativtest für Ed25519-signierte Ring-3-Utilities (`EFI/FERRUM/*.elf`):**
  [`crates/kernel/src/proc/elf_verify.rs`](../crates/kernel/src/proc/elf_verify.rs) ist über Host-Unit-Tests abgesichert, aber [`scripts/smoke-test-qemu.py`](../scripts/smoke-test-qemu.py) prüft bislang nur den Gut-Fall (`8` signierte Utilities, `36` interaktive Befehle) und noch keinen 1-Bit-Tamper einer `.elf`-Datei auf dem Boot-ESP. *Ziel:* Einen automatisierten QEMU-Negativtest ergänzen, der ein manipuliertes `PT_LOAD`-Byte in `/EFI/FERRUM/coreutils.elf` verlässlich ablehnt (`InvalidSignature`) und sauber ins HUD bootet.
- [ ] **`[TD-28]` Gekappte `64-KiB`-Stdin-Pipe-Pufferung ohne echtes Streaming/Backpressure:**
  Die in `shellutils.elf` ausgelagerten Filter (`grep`, `head`, `tail`, `wc`, `xxd`) lesen Pipe-Eingaben über `OP_EXEC_READ_STDIN` aus einem gekappten `64-KiB`-Kernel-Puffer statt über echte Ring-3-`SharedMem`-Ringpuffer mit Backpressure. *Ziel:* Streaming-fähige `SharedMem`-/`Lease`-Pipes für große Dateien (`> 64 KiB`) und Multi-Stage-Pipelines einführen.
- [ ] **`[TD-29]` Abschließende M11-Hardware-Verifikation auf `A1278`, `A1425` und `A1502`:**
  Während `A1181` (`MacBook5,2`) auf `v0.11.147+d05ae34` vollständig verifiziert ist (inkl. `Alt`-Startup-Manager-`#PF`-Fix, FAT32-Burst-Boot, Renesas-SMC `battery`/`smc` und allen 8 Ring-3-Utilities), steht der End-to-End-Hardware-Test des finalen M11-Stands (`KERNEL_EFI_PML4`, 8 Ring-3-Utilities, Smooth-Scrolling `Shift+↑/↓`) auf `A1278`, `A1425` und `A1502` noch aus. *Ziel:* Hardware-Gegentest auf allen drei Modellen durchführen und Messwerte in [`docs/audio-benchmarks.md`](audio-benchmarks.md) nachtragen.
