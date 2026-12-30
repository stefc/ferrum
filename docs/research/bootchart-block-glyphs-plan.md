# Umsetzungsplan: Erweiterung des `bootchart`-Applets in FerrumOS

**Tracking:** Backlog-Ticket `[UX-13]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#59](https://github.com/stefc/ferrum/issues/59)

![Bootchart Mock](../../assets/bootchart-mock.png)

## Zielsetzung & Überblick

Das Ring-3-Diagnose-Applet `bootchart` (`EFI/FERRUM/coreutils.elf`, Applet-Index `10`) sowie sein
Host-testbarer Kernel-Spiegelformatierer (`crates/kernel/src/shell/bootchart.rs`) werden zu einer
vollständigen End-to-End-Boot-Zeitachsenansicht vom ersten `RDTSC`-Takt des UEFI-Bootloaders (`ferrum-boot`)
bis zum Einrasten des Forge-Glass-HUDs (`UI-Settled`) ausgebaut.

Die Erweiterung umfasst neun aufeinander abgestimmte Kernfunktionen:

1. **a) Abgerundeter Blockgrafik-Rahmen (`╭───╮`, `│ ... │`, `╰───╯`):** Geschlossene `92`-Spalten-Karte
   (`<= 94` Spalten im `1280×800`-Normal-HUD) mit Forge-Copper-Rahmen (`ANSI 173`) und Titelzeile.
2. **b) Plain-JSON-Export (`bootchart --json` / `-j`):** `#![no_std]`-Cleanroom-Serialisierung ohne Rahmen
   und ohne ANSI-Codes (RFC-8259-konforme Punkt-Dezimalzahlen) für Pipes und `/mnt/data/*.json`.
3. **c) Plain-YAML-Export (`bootchart --yaml` / `-y`):** Feldgleiche YAML-1.2-Blockausgabe ohne ANSI/Rahmen
   inkl. strikter Fehlerbehandlung bei widersprüchlichen Flags (`--json --yaml` → Exit-Code `2`).
4. **d) Integration der UEFI-Bootloader-Zeit (`[BOO] Bootloader` ab `0,00 s`):** Lückenlose Erfassung ab
   Bootloader-Eintritt über `ExitBootServices()` bis zum Kernel-Handoff (`400 B` `BootInfo`-Layout bleibt
   erhalten).
5. **e) Spannweiten-Visualisierung mit Blockgrafik (`│`, `├┤`, `├─┤`):** Ablösung der bisherigen `░`-Spuren
   durch lückenlose Maßlinien (`1` Zelle `│`, `2` Zellen `├┤` als gestrecktes `H`, `N >= 3` Zellen
   `├` + `(N-2)×─` + `┤`).
6. **f) Zeitachsen-Footer mit `1,0 s`-Sekundenraster:** Durchgehende Achsenlinie mit `1×` beschriftetem
   Marker pro voller Sekunde (`0,0 s`, `1,0 s`, `2,0 s`, …) und Mindestspanne `1,0 s` für schnelle
   QEMU-Boots (`< 1,0 s`).
7. **g) 3-Letter-Komponentenkürzel + Beschreibung (`[BOO]` .. `[GUI]`):** Ausbau der `BootStageTimeline` von
   `11` auf alle `14` realen Bootphasen inkl. `SMP`, `VT-d` und `Audio-Handoff`.
8. **h) BG-Farbgradient auf `[XYZ]` gemäß `assets/icons.webp` (`01`..`15`):** Echter horizontal-diagonaler
   Pixel-Farbverlauf im HUD-Zellrenderer (`SGR 48:8:1:...`) kombiniert mit 5-stufigem Standard-Truecolor-
   Fallback (`SGR 48;2`) für `COM1` und geprüftem WCAG-Kontrast (`>= 4,5:1` auf allen Zellen).
9. **i) Deutsche Komma-Zahlenformatierung (`,`):** Einheitliche Formatierung aller visuellen Zeiten und
   Achsenmarker mit Dezimalkomma (`0,77 s`, `+766,2 ms`, `+1,16 s`, `0,0 s`, `1,0 s`) in reiner
   Integer-Fixpunktarithmetik (`0` Floats in Ring 3).

---

## 1. Code-IST-Analyse & Asset-Farbanalyse

### 1.1 Aktuelle `bootchart`-Pipeline (`ferrum-boot` → `ferrum-kernel` → `uabi` → `coreutils.elf`)

| Schicht / Datei | Aktueller IST-Stand im Code | Befund / Erweiterungsbedarf |
| :--- | :--- | :--- |
| [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs#L1510-L1525) | `efi_main` liest in Zeile `1519` `let boot_entry_tsc = read_tsc();`. In `run_gop_bootscreen` (`L1234`, `L1339`) wird `anim.boot_start_tsc = boot_entry_tsc` und `anim.tsc_hz = tsc_hz` in `BootInfo` übergeben. | Auf Nicht-Splash-/Fallback-Pfaden bleibt `anim.boot_start_tsc` ggf. `0`; außerdem fehlt ein expliziter `bootloader_exit_tsc` direkt vor `ExitBootServices()` (`L1150`). |
| [`crates/common/src/lib.rs`](../../crates/common/src/lib.rs#L413-L515) | `BootInfo` ABI v8 ist exakt `400 B` groß (`FERRUM_BOOT_ABI_VERSION = 8`) und hält am Ende `pub reserved: [u64; 2]` bei Offset `384..400` (`16 B` frei). | `reserved[0]` kann ohne Größenänderung (`400 B` konstant!) optional `bootloader_exit_tsc: u64` aufnehmen; alternativ reicht `anim.boot_start_tsc .. handoff_tsc` sogar komplett ohne ABI-Bump. |
| [`crates/kernel/src/services.rs`](../../crates/kernel/src/services.rs#L17-L135) | `BootStage` (`COUNT = 11`, Leaf-Lock `BOOT_STAGE_TIMELINE`): Stufe `0` heißt aktuell irreführend `KernelEntry` (`"Kernel-Entry"`), obwohl ihr Delta `0..handoff_tsc` zu `100 %` die UEFI-Bootloader-Zeit misst. `stage_ms()` schneidet auf ganze `ms` ab; `SMP`, `VT-d` und `Audio-Handoff` fehlen als eigene Messpunkte. | Umbenennung von Stufe `0` zu `Bootloader` (`[BOO] Bootloader`), Ergänzung von `SmpBringup` (`[SMP]`), `VtdIommu` (`[VTD]`) und `AudioHandoff` (`[AUD]`) → `COUNT = 14`, plus `stage_us()` für `0,1 ms`-Genauigkeit. |
| [`crates/uabi/src/wire.rs`](../../crates/uabi/src/wire.rs#L558-L605) | `BootStageItemWire` (`24 B`: `ms: u64`, `label: [u8; 16]`) und `BootchartWire` (`288 B`, festes Array `[BootStageItemWire; 11]`), befüllt in [`sysinfo.rs`](../../crates/kernel/src/ipc/gateways/sysinfo.rs#L95-L116). | Erweiterung auf `MAX_BOOTCHART_STAGES = 16` Slots mit Mikrosekunden-Zeitstempel `end_us: u64`, `code: [u8; 4]` (`"BOO\0"`), `icon_idx: u8` und `label: [u8; 16]` (`32 B`/Item → `536 B` Gesamt-Wire-Größe). |
| [`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs#L897-L1008) & [`bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs#L27-L115) | Zeichnet `40`-Zellen-Achtelbalken (`▏..█`) auf `░`-Hintergrund mit ganzen `ms`-Zahlen ohne Rahmen, ohne Zeitachse, ohne `[XYZ]`-Badges und kennt nur `--ascii` / `-a`. | Umbau auf gerahmtes `92`-Spalten-Layout mit `[XYZ]`-Gradient-Badges, `│`/`├┤`/`├─┤`-Spannweiten, `1,0 s`-Zeitachse, Komma-Zahlen sowie `--json`/`-j` und `--yaml`/`-y`. |

### 1.2 Analyse der Terminal- & HUD-Rendering-Pipeline (Text, Farben, Blockgrafik)

Eine zentrale Erkenntnis der Code-Analyse ist, dass FerrumOS nach Milestone M13 zwei eng verwandte
Zell-Renderer im Kernel besitzt, die für `bootchart` synchron gehalten werden müssen:

1. **Aktiver Live-HUD-Viewport (`TtySessionServer` → `VtParser` → `GlyphAtlas`):**
   - [`hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs#L490-L625)
     rendert die Shell-Sessions (`North`..`NorthWest`) über `TtyLine` (`MAX_LINE_BYTES = 2048`, beliebige
     Anzahl `TtyStyleSpan`s pro Zeile in
     [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs#L35-L115)).
   - [`tty/vt.rs`](../../crates/kernel/src/tty/vt.rs#L345-L386) parst
     bereits `16`-Farben, `256`-Farben (`38;5;n` / `48;5;n`) und `24-Bit-Truecolor` (`38;2;r;g;b` /
     `48;2;r;g;b`), ignoriert jedoch bisher `:`-Subparameter (`L285`: `b':' | b'?' => VtEvent::None`) sowie
     `SGR 53` (`Overline`).
   - [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs#L703-L760)
     (`colorize_tag_prefixes`) färbt `[TAG]`-Präfixe am Zeilenanfang nur dann automatisch ein, wenn davor
     **keine** ANSI-Sequenz steht (`at_tag_pos` wird bei `'│'` und bei `0x1B` sofort `false` → unsere
     `│ [BOO]`-Zeilen werden davon garantiert nicht überschrieben).
   - [`graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs#L285-L518)
     besitzt **bereits** einen prozeduralen Kante-zu-Kante-Renderer `draw_box_drawing_char_clipped` für
     `─ │ ┌ ┐ └ ┘ ╭ ╮ ╰ ╯ ├ ┤ ┬ ┴ ┼` über alle vier HUD-Zellgrößen (`12×26`, `24×52`, `10×22`, `20×44 px`)
     mit `SPRITE_DEFAULT_COLOR_KEY`-Schutz (`0x00FF_00FF` → `^= 1`).
2. **`FeTerm`-Zellraster (`FeTermParser` → `FeTermGrid` → `feterm/render.rs`):**
   - [`feterm/parser.rs`](../../crates/kernel/src/feterm/parser.rs#L710-L748)
     parst bereits `SGR 53` (`ATTR_OVERLINE`) sowie Colon-SGR `38:8:mode:r0:g0:b0:r1:g1:b1` und
     `48:8:mode:r0:g0:b0:r1:g1:b1` (`FILL_GRAD_OKLAB`).
   - **Zwei gefundene Lücken in `feterm/render.rs`:**
     1. `render_single_cell` (`L184–L192`) wertet `style.grad_mode` bisher nicht aus, sondern interpoliert
        `FILL_GRAD_OKLAB` nur vertikal (`t = ly / ch`).
     2. `render_single_cell` (`L211–L227`) ruft zwar `block_glyphs::render_block_glyph_clipped`
        (`U+2580..=U+259F`) auf, **nicht** aber den prozeduralen Box-Drawing-Fastpath (`U+2500..=U+257F`)!
        Dadurch würden `╭ ╮ ╰ ╯ ├ ┤` in `FeTerm` auf `FgfGlyphCache` / `.notdef`-Tofu zurückfallen.
   - **Saubere Architektur-Lösung:** Wir extrahieren `draw_box_drawing_char_clipped` aus `atlas.rs` in ein
     gemeinsames `#![forbid(unsafe_code)]`-Modul `crates/kernel/src/graphics/box_drawing.rs` (analog zu
     `block_glyphs.rs`), ergänzen `'╵'` (`U+2575`) und `'╷'` (`U+2577`) sowie den gekappten Balken-Modus
     (`capped_vertical` via `SGR 53`) und rufen diesen identischen Fastpath sowohl in `atlas.rs` als auch in
     `feterm/render.rs` auf (`0 B` zusätzlicher Font-/Atlas-RAM!).

### 1.3 Exakte RGB-Farbanalyse von `assets/icons.webp` (`01`..`15`)

`assets/icons.webp` (`1536×921 px`, 5×3-Raster) enthält die 15 metallisch facettierten Ferrum-Embleme
(`01`..`15`), deren Farbspektrum von Violett (`275°`) über Indigo, Royalblau, Azur, Cyan, Mint, Smaragd,
Grün, Limette, Gelbgrün, Gold, Bernstein und Ember-Orange bis Kupfer-Bronze (`20°`) wandert. Per PPM-Analyse
aller gesättigten Facettenpixel (`S >= 0.42`) wurden für die 14 realen Bootphasen folgende Start-/End-Farben
und WCAG-2.1-Kontrastwerte bestimmt:

| Nr. | Kürzel | Beschreibung (`<= 15` Z.) | Icon | Mittl. Hue | BG-Gradient `c0 → c1` | Textfarbe (`Bold`) | Min. WCAG (alle 5 Zellen) | Balken-Akzent |
| --: | :--- | :--- | :---: | ---: | :--- | :---: | ---: | :---: |
| 0 | `[BOO]` | `Bootloader` | `01` | `275,2°` | `#2C1750 → #7624B5` | `#FFFFFF` | **`8,80 : 1`** | `#C07CFF` |
| 1 | `[IDT]` | `GDT/IDT/TSS` | `02` | `246,0°` | `#161063 → #4330CE` | `#FFFFFF` | **`9,52 : 1`** | `#8E80FF` |
| 2 | `[MEM]` | `MM/PAT-WC/SLUB` | `03` | `222,0°` | `#0A2266 → #2054DF` | `#FFFFFF` | **`7,25 : 1`** | `#6BA0FF` |
| 3 | `[IRQ]` | `ACPI/APIC/IRQ` | `04` | `206,1°` | `#08366E → #167CC4` | `#FFFFFF` | **`4,99 : 1`** | `#6EC6F2` |
| 4 | `[SMP]` | `SMP/AP1-Bringup` | `05` | `190,1°` | `#078FA8 → #5AEFF8` | `#080A0F` | **`5,37 : 1`** | `#54E6FA` |
| 5 | `[VTD]` | `VT-d/IOMMU-Init` | `06` | `170,4°` | `#089680 → #55F2DD` | `#080A0F` | **`5,55 : 1`** | `#42EBCE` |
| 6 | `[AUD]` | `Audio-Handoff` | `07` | `162,0°` | `#0A8E68 → #54ECA8` | `#080A0F` | **`5,12 : 1`** | `#4AE8A8` |
| 7 | `[PCI]` | `PCIe/ECAM-Scan` | `08` | `135,0°` | `#169E3C → #5FF792` | `#080A0F` | **`5,84 : 1`** | `#58F082` |
| 8 | `[USB]` | `USB-Stack` | `09` | `107,1°` | `#35A222 → #88F86C` | `#080A0F` | **`6,04 : 1`** | `#7CF056` |
| 9 | `[STO]` | `Block-Storage` | `10` | `80,7°` | `#75A212 → #CCF86A` | `#080A0F` | **`6,63 : 1`** | `#C2EE52` |
| 10 | `[VFS]` | `VFS-AutoMount` | `11` | `48,1°` | `#B58E14 → #F4E87C` | `#080A0F` | **`6,64 : 1`** | `#F5DC42` |
| 11 | `[SYS]` | `Kernel-Ready` | `12` | `33,5°` | `#B87016 → #FFCA7A` | `#080A0F` | **`5,08 : 1`** | `#FABC4A` |
| 12 | `[HUD]` | `HUD/Atlas-Bake` | `13` | `25,4°` | `#BD4C06 → #FFA83E` | `#080A0F` | **`4,72 : 1`** | `#FF9E3A` |
| 13 | `[GUI]` | `UI-Settled` | `15` | `20,6°` | `#681A0B → #B55B34` | `#FFFFFF` | **`5,30 : 1`** | `#EA9B62` |

*(Icon `14` Rostrot `11,8°`, `#6E1B0E → #C44A2D` bleibt als definierter 15. Paletteneintrag für optionale
Diagnose-/Recovery-Stufen in der konstanten Lookup-Tabelle hinterlegt.)*

---

## 2. Detaillierter Entwurf der Features (a–i)

### a) Rahmen mit runden Ecken (`╭───╮`, `│ ... │`, `╰───╯`) & Viewport-Budget

- **Spaltenbudget (`BOX_W = 92`):** Im `1280×800`-Normal-HUD (`A1181`/`A1278`) sowie auf `2560×1600`-Retina
  (`A1425`/`A1502`, `scale = 2.0`) liefert `compute_console_geometry` exakt **`max_cols = 94` Spalten** und
  **`visible_rows = 23` Zeilen**. Mit fester Rahmenbreite **`92` Spalten** und **`18` Zeilen** (`1` Kopf +
  `14` Phasen + `2` Zeitachsen-Footerzeilen + `1` Boden) passt das komplette Diagramm inklusive Echo-Prompt
  oben und aktivem Eingabe-Prompt unten (`20 <= 23` Zeilen) **ohne Wegscrollen** vollständig auf einen
  einzigen Bildschirm.
- **Rahmenaufbau:**
  - **Oberkante:**
    `\x1b[38;5;173m╭─ \x1b[1;38;5;222mBOOTCHART\x1b[0;38;2;200;210;226m · Kernel 2,35 s · UI 3,11 s · Gesamt 3,11 s \x1b[38;5;173m───...───╮\x1b[0m`
    (identischer Forge-Copper-/Gold-Stil wie `format_box_pair` in `crates/kernel/src/tty/mod.rs`).
  - **Seitenwände:** Jede innere Zeile beginnt mit `\x1b[38;5;173m│\x1b[0m ` (`2` Spalten) und wird exakt auf
    `88` sichtbare Innenspalten gepaddet, gefolgt von ` \x1b[38;5;173m│\x1b[0m` (`2` Spalten → Summe `92`).
  - **Unterkante:**
    `\x1b[38;5;173m╰──────────────────────────────────────────────────────────────────────────────────────────╯\x1b[0m`.
  - **`--ascii`-Modus (`bootchart --ascii` / `-a`):** Verwendet `+---...---+` und `| ... |` auf denselben
    `92` Spalten ohne ANSI-Farbcodes, sodass Text-Captures (`bootchart --ascii > /mnt/data/boot.txt`) eine
    sauber gerahmte ASCII-Tabelle liefern.

### b) Plain JSON-Ausgabe (`bootchart --json` / `-j`)

- **Verhalten:** Gibt ausschließlich valides UTF-8-JSON ohne Rahmen und ohne ANSI-Sequenzen auf `stdout` aus
  (direkt weiterleitbar in Pipes oder Dateien wie `bootchart -j > /mnt/data/bootchart.json`).
- **Zahlenformat & `#![no_std]`-Cleanroom-Umsetzung:**
  - Gemäß RFC 8259 verwenden alle JSON-Zahlen zwingend den **Dezimalpunkt `.`** (niemals `,`).
  - Keine Abhängigkeit zu `serde` oder `serde_json`: Ein kompakter `#![forbid(unsafe_code)]`-Formatter
    schreibt direkt per `core::fmt::Write` in `BufWriter::<512>`. Millisekundenwerte werden aus `end_us`
    verlustfrei per Integer-Division mit einer Nachkommastelle (`us_to_ms_tenths`: `(us + 50) / 100` →
    `"{}.{}", tenths / 10, tenths % 10`) und Sekunden mit drei Nachkommastellen (`(us + 500) / 1000` →
    `"{}.{:03}", ms / 1000, ms % 1000`) formatiert (`0` Floating-Point-Instruktionen in Ring 3!).
  - Ein kleiner `write_json_str`-Helfer maskiert defensiv `"` und `\`, obwohl alle Phasennamen statisches
    ASCII sind.
- **JSON-Schema:**
  ```json
  {
    "schema_version": 1,
    "unit": "ms",
    "bootloader_ms": 766.2,
    "kernel_ready_ms": 2351.0,
    "ui_settled_ms": 3114.4,
    "total_ms": 3114.4,
    "total_s": 3.114,
    "stages": [
      {
        "index": 0,
        "code": "BOO",
        "name": "Bootloader",
        "start_ms": 0.0,
        "end_ms": 766.2,
        "duration_ms": 766.2
      }
    ]
  }
  ```
  *(Ist `ui_settled_ms` bei einem sehr frühen Aufruf vor Panel-Einrasten noch nicht erreicht, wird
  JSON-konform `null` ausgegeben.)*

### c) Plain YAML-Ausgabe (`bootchart --yaml` / `-y`) & Flag-Validierung

- **Verhalten:** Reine YAML-1.2-Blockausgabe ohne Rahmen und ohne ANSI-Codes, feldidentisch zum JSON-Schema
  (Zahlen ebenfalls mit Punkt `.`, damit Standard-YAML-Parser sie als `float`/`int` statt als String
  typisieren; `null` für noch nicht erreichte Meilensteine):
  ```yaml
  schema_version: 1
  unit: ms
  bootloader_ms: 766.2
  kernel_ready_ms: 2351.0
  ui_settled_ms: 3114.4
  total_ms: 3114.4
  total_s: 3.114
  stages:
    - index: 0
      code: BOO
      name: Bootloader
      start_ms: 0.0
      end_ms: 766.2
      duration_ms: 766.2
  ```
- **Deterministischer CLI-Argument-Parser (`BootchartMode`):**
  - Unterstützte Flags: `--ascii` / `-a`, `--json` / `-j`, `--yaml` / `-y`, `--help` / `-h`.
  - **Konfliktprüfung:** Werden zwei verschiedene Ausgabeformate kombiniert (z. B. `bootchart --json --yaml`,
    `bootchart -j -a`, `bootchart -y --ascii`), gibt das Applet ohne Syscall
    `bootchart: conflicting output flags (--ascii, --json, --yaml are mutually exclusive)` aus und beendet
    sich mit **`sys_exit(2)`**.
  - Unbekannte Optionen (`bootchart --xml`) liefern `bootchart: unknown option '--xml' (try --help)` und
    **`sys_exit(2)`**.

### d) Integration der UEFI-Bootloader-Zeit (`[BOO] Bootloader` ab `0,00 s`) & `BootInfo`-ABI-Analyse

- **Messkette in `ferrum-boot` (`crates/boot/src/main.rs`):**
  1. `efi_main` erfasst als erste Aktion `boot_entry_tsc = read_tsc()` (`t = 0,00 s`). Optional kann im
     Assembler-Prolog `efi_start:` / `_efi_start:` (`L155`/`L195`) `rdtsc` bereits vor den 12 CR0/CR4-Befehlen
     gelesen werden (Unterschied `< 25 ns`).
  2. Wir stellen in `crates/boot/src/main.rs` (`boot_kernel_from_esp`) sicher, dass
     `boot_info.anim.boot_start_tsc = boot_entry_tsc` und `boot_info.anim.tsc_hz = tsc_hz` **immer** befüllt
     werden – selbst dann, wenn `BootAnimState` aus einem Nicht-Splash-Pfad stammt.
  3. In `kernel_main` (`crates/kernel/src/main.rs:616`) liest der Kernel unmittelbar nach `ExitBootServices()`
     und dem `CR3`-/Trampolin-Sprung `handoff_tsc = read_tsc()` und zeichnet
     `tl.record(BootStage::Bootloader, handoff_tsc)` auf.
- **`BootInfo`-ABI-Analyse (`crates/common/src/lib.rs`):**
  - **Empfohlener Pfad (ABI v8 unverändert `400 B`, `0` Layout-Bruch):** Da `anim.boot_start_tsc` (Offset
    `128`) und `anim.tsc_hz` (Offset `136`) bereits Teil von `BootInfo` ABI v8 sind und zwischen dem letzten
    `ExitBootServices()`-Aufruf und der ersten Zeile von `kernel_main` lediglich `mov cr3` (64-Bit) bzw.
    `enter_long_mode_and_jump` (32-Bit, `< 50 µs`) liegen, bildet `0 .. handoff_tsc` exakt die vollständige
    Bootloader-Phase **`[BOO] Bootloader`** ab – **ohne** `FERRUM_BOOT_ABI_VERSION = 8` brechen zu müssen und
    ohne Zeitlücke vor der ersten Kernel-Phase `[IDT]`.
  - **Optionaler Zusatzpfad (falls `ExitBootServices`-Sub-Timing separat gewünscht ist → ABI v9, weiterhin
    exakt `400 B`):** `BootInfo` besitzt bei Offset `384..400` `pub reserved: [u64; 2]`. Wird `reserved[0]` zu
    `pub bootloader_exit_tsc: u64` (Offset `384`) + `pub reserved: [u64; 1]` (Offset `392`) umgewidmet, bleibt
    `size_of::<BootInfo>() == 400` bit-identisch erhalten; gemäß `AGENTS.md` wird in diesem Fall
    `FERRUM_BOOT_ABI_VERSION` auf `9` erhöht und der Compile-Time-Block (`offset_of!(BootInfo,
    bootloader_exit_tsc) == 384`, `offset_of!(BootInfo, reserved) == 392`) in `crates/common/src/lib.rs`
    aktualisiert. **Empfehlung:** ABI v8 unverändert beibehalten, da `[BOO] = 0..handoff_tsc` den gesamten
    Bootloader-Handoff lückenlos erfasst und `0` ABI-Churn erzeugt.

### e) Dauer-Visualisierung mit Blockgrafik (`│`, `├┤`, `├─┤`) & lückenloses Rendering

- **Exakte Spaltenaufteilung einer Phasenzeile (`92` sichtbare Zeichen):**
  ```text
  │ [BOO] Bootloader      0,77 s +766,2 ms  ├──────────┤                                     │
  01234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901
  │ 2..6  8..22 (15)      24..29 31..39     42..89 (PLOT_W = 48 Spalten)                    91
  ```
- **Monotone Breiten- & Positionsformel (verhindert Rundungs-Anomalien):**
  Sei `PLOT_W = 48`, `axis_max_us` die Skalen-Obergrenze und `step_us = axis_max_us / max_col` die Zeiteinheit
  pro Plot-Spalte:
  1. **Startspalte:**
     `c_start = ((start_us as u128 * max_col as u128 + axis_max_us as u128 / 2) / axis_max_us as u128).min((PLOT_W - 1) as u128) as usize`.
  2. **Monotone Balkenbreite `w` aus `delta_us = end_us - start_us`:**
     - **`delta_us < step_us` → `w = 1`:** Ein einzelner senkrechter Strich **`│`** (`U+2502`).
     - **`step_us <= delta_us < 2 * step_us` → `w = 2`:** Zwei verbundene T-Stücke **`├┤`**
       (`U+251C` + `U+2524`), die exakt wie ein über zwei Zeichen gestrecktes `H` erscheinen.
     - **`delta_us >= 2 * step_us` → `w >= 3`:** `c_end = round(end_us / step_us)`,
       `w = (c_end.saturating_sub(c_start) + 1).max(3)`, geklemmt auf `PLOT_W`: **`├` + `(w - 2) × ─` + `┤`**.
  3. **ASCII-Fallback (`--ascii`):** `w = 1` → `|`, `w = 2` → `++`, `w >= 3` → `+` + `(w - 2) × -` + `+`.
- **Nahtlose horizontale Verbindung & vertikale Zeilentrennung (`SGR 53` Capped-Span-Modus):**
  - Horizontal laufen in `box_drawing.rs` die Mittelstriche von `'├'` (`lx >= cx - stroke_r .. cell_w`), `'─'`
    (`0 .. cell_w`) und `'┤'` (`0 .. cx + stroke_r`) exakt auf `cy = cell_h * 0.5` bis an die Zellkante →
    **`0` Pixel Lücke** zwischen `├` und `┤` bzw. `├─┤` auf Non-Retina und Retina.
  - Damit zwei untereinanderliegende Phasen in derselben Spalte (z. B. mehrere schnelle `< 50 ms`-Phasen `│`)
    **nicht** vertikal zu einer durchgehenden Leiter verschmelzen, während der äußere Box-Rahmen `│` auf
    Spalte `0` und `91` lückenlos durchgeht, werten `VtParser`/`TtyStyle` und `FeTerm` für Box-Drawing-Zeichen
    das Standard-Attribut **`SGR 53` (`Overline` / Capped-Span)** aus: Ist `SGR 53` aktiv, kürzt
    `box_drawing.rs` nur die **vertikalen** Schenkel von `│`, `├`, `┤`, `┼` oben und unten um
    `inset_y = (cell_h * 3) / 16` (`~4–5 px`), während horizontale Verbindungen zu `100 %` Kante-zu-Kante
    bleiben. Auf `COM1` / externen Terminals bleiben die Zeichen reguläres Unicode `│`, `├`, `─`, `┤`.

### f) Footerzeile mit Zeitachse (`1×` Marker pro Sekunde)

- **Adaptive Skalierung für schnelle QEMU-Boots (`< 1,0 s`) vs. MacBook-Hardware (`1,5 s..5,4 s`):**
  - **Fall 1 – Schneller Boot `total_us <= 1_000_000` (z. B. QEMU/KVM mit `420 ms`):**
    Die Zeitachse wird auf mindestens **`1,0 s` (`1_000_000 µs`)** gespannt (`cols_per_sec = 45`, `0,0 s` bei
    Plot-Spalte `0`, `1,0 s` bei Plot-Spalte `45`). So sind **immer** mindestens die beiden vollen
    Sekundenmarker `0,0 s` und `1,0 s` sichtbar und ein `420 ms`-Boot füllt maßstabsgetreu `42 %` der
    `1,0 s`-Strecke.
  - **Fall 2 – Regulärer MacBook-Boot `1,0 s < total_s <= 7,0 s` (z. B. `A1278` `3,11 s`, `A1502` `4,80 s`):**
    `max_sec = total_us.div_ceil(1_000_000)` (bzw. wenn `total_us` nur knapp über `N` Sekunden liegt und in
    die Restspalten `45..47` passt, `cols_per_sec = 45 / N`, z. B. `N = 3` → `cols_per_sec = 15`, deckt
    `0,00 s .. 3,13 s` perfekt ab; für `3,14..4,20 s` `cols_per_sec = 11` mit Markern `0,0 s`, `1,0 s`,
    `2,0 s`, `3,0 s`, `4,0 s`; für `4,21..5,30 s` `cols_per_sec = 9` mit `0,0 s .. 5,0 s`). Dadurch fällt
    **jede volle Sekunde `s * cols_per_sec` exakt auf eine ganzzahlige Zellspalte** ohne
    Sub-Spalten-Rundungsdrift!
  - **Fall 3 – Extrem langer Diagnose-Boot `> 7,0 s`:** Da jedes Label `"X,0 s"` `5` Zeichen breit ist (`+2`
    Leerzeichen Mindestabstand = `7` Spalten), blieben auf `48` Spalten maximal `7` Labels überlappungsfrei.
    Ab `> 7,0 s` bleiben die `1,0 s`-Ticks (`┼`) auf der Achsenlinie erhalten, während nur alle `2,0 s` (ab
    `> 14 s` alle `5,0 s`) beschriftet werden.
- **Zweizeiliger Achsen-Footer am Boden der Box:**
  - Zeile `N+2`: Links kompakte Legende `Dauer: │ <67 ms  ├┤ <133 ms  ├─┤ Spanne`, rechts die durchgehende
    Achsenlinie `├──────────────┼──────────────┼──────────────┼──` mit goldenen Sekunden-Ticks (`├` bei
    `0,0 s`, `┼` bei `1,0 s`, `2,0 s`, `3,0 s`).
  - Zeile `N+3`: Links `Zeitachse (RDTSC · 1,0 s Raster)`, rechts lotrecht unter den Ticks die Labels `0,0 s`,
    `1,0 s`, `2,0 s`, `3,0 s`.

### g) Vollständige Mapping-Tabelle aller 14 realen FerrumOS-Bootphasen

Alle `14` Stufen entsprechen echten, chronologisch disjunkten Abschnitten im aktuellen Bootpfad (die drei vom
QEMU-Smoke-Test geprüften Beschreibungen `"Kernel-Ready"`, `"HUD/Atlas-Bake"` und `"UI-Settled"` bleiben 1:1
erhalten):

| `BootStage`-Enum | Index | Badge | Beschreibung (`15` Sp.) | Exakte Messstelle (`BOOT_STAGE_TIMELINE.lock().record(...)`) |
| :--- | --: | :---: | :--- | :--- |
| `Bootloader` | `0` | `[BOO]` | `Bootloader` | `crates/kernel/src/main.rs:619` (`handoff_tsc` direkt bei Eintritt in `kernel_main`, Delta ab `boot_start_tsc`) |
| `Protection` | `1` | `[IDT]` | `GDT/IDT/TSS` | `crates/kernel/src/main.rs:304` (nach `arch::init_protection` & `BSP`/`IST1`-Stack-Sentinels) |
| `MemoryPatWc` | `2` | `[MEM]` | `MM/PAT-WC/SLUB` | `crates/kernel/src/main.rs:347` (nach `mm::init` Buddy/Paging/SLUB & `cpu_caps::init_bsp`) |
| `AcpiIrq` | `3` | `[IRQ]` | `ACPI/APIC/IRQ` | `crates/kernel/src/main.rs:478` (nach ACPI-Parse, Stage-A-Reclaim, IOAPIC/LAPIC & `enable_interrupts`) |
| `SmpBringup` *(neu)* | `4` | `[SMP]` | `SMP/AP1-Bringup` | `crates/kernel/src/main.rs:491` (nach `ingest_boot_fonts`, `AP1`-Prebake-Kickoff & `proc::init`) |
| `VtdIommu` *(neu)* | `5` | `[VTD]` | `VT-d/IOMMU-Init` | `crates/kernel/src/main.rs:503` (nach `mm::vtd::init(&acpi_info_box)` & `ingest_boot_modules`) |
| `AudioHandoff` *(neu)* | `6` | `[AUD]` | `Audio-Handoff` | `crates/kernel/src/main.rs:673` (nach `resume_audio_handoff` / Ring-3-`audio-drv.elf`-Start) |
| `PciScan` | `7` | `[PCI]` | `PCIe/ECAM-Scan` | `crates/kernel/src/runtime.rs:1056` (nach `MCFG`-ECAM-Hierarchie-Scan & Live-`DMAR`-`TES`-Probe) |
| `UsbEnum` | `8` | `[USB]` | `USB-Stack` | `crates/kernel/src/runtime.rs:1098` (nach `drivers::usb::init_all`: `xHCI -> EHCI -> OHCI` & HID) |
| `Storage` | `9` | `[STO]` | `Block-Storage` | `crates/kernel/src/runtime.rs:1109` (nach `drivers::storage::init_all`: `AHCI`/`NVMe`/`USB-BOT` & GPT) |
| `AutoMount` | `10` | `[VFS]` | `VFS-AutoMount` | `crates/kernel/src/runtime.rs:1129` (nach `auto_mount_boot_esp` für `/boot/efi` & `/mnt/data`) |
| `KernelReady` | `11` | `[SYS]` | `Kernel-Ready` | `crates/kernel/src/main.rs:713` (nach Ed25519-Utility-Discovery `__discover` & Cold/Warm-Selftest) |
| `HudPrebake` | `12` | `[HUD]` | `HUD/Atlas-Bake` | `crates/kernel/src/hud/dispatch.rs:903` (nach `AP1`-Atlas-Handover & erstem Nord-Panel-Render) |
| `UiSettled` | `13` | `[GUI]` | `UI-Settled` | `crates/kernel/src/hud/transition.rs:784` (sobald Splash-Fade-Out & `120-Hz`-Panel-Slide einrasten) |

### h) BG-Farbgradient auf dem Komponentenkürzel: Variantenvergleich & Architektur-Empfehlung

Für die Darstellung des Hintergrund-Farbgradienten über die 5 Zeichen `[` `X` `Y` `Z` `]` wurden beide
technischen Ansätze gegen den FerrumOS-Terminalstack evaluiert:

| Kriterium | Variante H1: Reine Zeichenzellen-RGB-Stufen (`5× SGR 48;2;r;g;b`) | Variante H2 (Empfehlung): Hybrider Pixel-Gradient (`SGR 48;2` + `SGR 48:8:1:r0:g0:b0:r1:g1:b1`) |
| :--- | :--- | :--- |
| **Visuelle Qualität im FerrumOS-HUD** | 5 diskrete Farbstufen; auf Retina (`24×52 px`/Zelle = `120 px` Badge) sind 4 vertikale `24-px`-Stufenkanten sichtbar. | **100 % stufenloser, pixelgenauer Horizontal-/Diagonal-Verlauf** über alle `60 px` (Non-Retina) bzw. `120 px` (Retina) hinweg. |
| **Kompatibilität mit `COM1` / Host-Terminals** | 100 % ECMA-48-Standard (`xterm`, `kitty`, `tmux`). | **Ebenfalls 100 % kompatibel:** `bootchart` sendet pro Zelle zuerst `48;2;r_mid;g_mid;b_mid` und danach `48:8:1:...`. Externe Terminals ignorieren `48:8:1` und zeigen automatisch die 5 Truecolor-Stufen! |
| **Kernel-Komplexität & Speicher** | `0` Zeilen Kernel-Änderung. | Nur `~55` Zeilen `#![forbid(unsafe_code)]`-Integer-Lerp in `vt.rs`, `atlas.rs` und `feterm/render.rs`; **`0 B` Heap**, kein Multi-Cell-Span-Tracking im Grid nötig, da jede Zelle `k = 0..4` ihr eigenes exakt anschließendes Teilsegment `[C(k/5) → C((k+1)/5)]` erhält! |
| **`SPRITE_DEFAULT_COLOR_KEY`-Schutz** | Pro Zelle `packed ^= 1`. | Pro Pixel `sanitize_sprite_rgb(packed)` (`0` transparente Löcher im Sprite-Overlay). |

> [!TIP]
> **Empfehlung für FerrumOS: Variante H2 (Zellsegmentierter Pixel-Gradient mit `48;2`-Fallback).**
> Weil `bootchart` die Gesamtstrecke `[c0 → c1]` bereits in 5 nahtlos aneinandergrenzende Zell-Intervalle
> `[C_k → C_{k+1}]` (`k = 0..=4`) zerlegt, muss das Terminal-Grid keinerlei zellenübergreifenden Zustand
> verwalten: Jede Einzelzelle interpoliert lokal in reiner Integer-Arithmetik
> `t_q8 = ((lx * 3 + (ly * cw) / ch) * 256) / (4 * cw)` (leichter `15°`-Metallic-Winkel passend zu den
> Facetten in `assets/icons.webp`), und an jeder Zellgrenze gilt `C_right(k) == C_left(k+1)` pixel-identisch.

### i) Zahlenformatierung mit Komma `,` (`#![no_std]` Integer-Fixpunkt)

Alle sichtbaren Zahlen im Standard- und `--ascii`-Modus nutzen konsequent `,` als Dezimaltrennzeichen (`0`
`f32`/`f64`-Operationen im Ring-3-Applet):

- **Kumulative Phasenzeit & Header-Summen (`fmt_sec_comma_2`):** `end_us` gerundet auf Hundertstelsekunden
  `(us + 5_000) / 10_000` → **`0,77 s`**, **`2,35 s`**, **`3,11 s`**.
- **Phasendauer (`fmt_delta_comma`):**
  - Für `delta_us < 1_000_000` (`< 1,0 s`): Gerundet auf Zehntel-Millisekunden `(us + 50) / 100` →
    **`+13,2 ms`**, **`+39,2 ms`**, **`+766,2 ms`**.
  - Für `delta_us >= 1_000_000` (`>= 1,0 s`): Gerundet auf Hundertstelsekunden `(us + 5_000) / 10_000` →
    **`+1,16 s`**.
- **Zeitachsen-Beschriftung (`fmt_axis_sec_comma`):** Volle Sekunden mit einer Nachkommastelle →
  **`0,0 s`**, **`1,0 s`**, **`2,0 s`**, **`3,0 s`**.
- *(In `--json` und `--yaml` bleibt das Dezimaltrennzeichen strikt `.` gemäß Spezifikation!)*

---

## 3. Betroffene Dateien & Umsetzungsphasen

```mermaid
flowchart LR
    B["Phase 1: Bootloader & Timeline\ncrates/boot/src/main.rs\ncrates/kernel/src/services.rs\ncrates/kernel/src/main.rs + runtime.rs"]
    U["Phase 2: UABI-Wire & Gateway\ncrates/uabi/src/wire.rs\ncrates/kernel/src/ipc/gateways/sysinfo.rs"]
    G["Phase 3: Box-Drawing & Pixel-Gradient\ncrates/kernel/src/graphics/box_drawing.rs\ncrates/kernel/src/tty/vt.rs + atlas.rs\ncrates/kernel/src/feterm/render.rs"]
    A["Phase 4: bootchart-Applet & Tests\ncrates/coreutils/src/main.rs\ncrates/kernel/src/shell/bootchart.rs\nscripts/smoke-test-qemu.py"]

    B --> U --> G --> A
```

### Phase 1: Durchgängige Bootloader-Zeitbasis & 14-Stufen-`BootStageTimeline`
- **[`crates/boot/src/main.rs`](../../crates/boot/src/main.rs):**
  Sicherstellen, dass `anim_state.boot_start_tsc = boot_entry_tsc` und `anim_state.tsc_hz = tsc_hz` vor
  `ExitBootServices()` auf jedem Pfad gesetzt sind (`BootInfo` ABI v8 bleibt unverändert `400 B`).
- **[`crates/kernel/src/services.rs`](../../crates/kernel/src/services.rs):**
  `BootStage` von `11` auf `14` Varianten erweitern (`Bootloader = 0`, `Protection = 1`, `MemoryPatWc = 2`,
  `AcpiIrq = 3`, `SmpBringup = 4`, `VtdIommu = 5`, `AudioHandoff = 6`, `PciScan = 7`, `UsbEnum = 8`,
  `Storage = 9`, `AutoMount = 10`, `KernelReady = 11`, `HudPrebake = 12`, `UiSettled = 13`), Methoden
  `code(self) -> &'static str`, `icon_index(self) -> u8`, `label(self) -> &'static str` sowie
  `stage_us(&self, stage: BootStage) -> Option<u64>` ergänzen.
- **[`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs):**
  `BootStage::KernelEntry` auf `BootStage::Bootloader` umstellen und die drei neuen `record(...)`-Aufrufe für
  `SmpBringup`, `VtdIommu` und `AudioHandoff` an den vorhandenen Subsystemgrenzen setzen (`kernel_main`-Stack
  bleibt unverändert `<= 1.536 B`).

### Phase 2: UABI-Wire-Erweiterung (`BootchartWire`)
- **[`crates/uabi/src/wire.rs`](../../crates/uabi/src/wire.rs):**
  `MAX_BOOTCHART_STAGES = 16`; `BootStageItemWire` (`32 B`: `end_us: u64`, `code: [u8; 4]`, `icon_idx: u8`,
  `_pad: [u8; 3]`, `label: [u8; 16]`); `BootchartWire` (`536 B`: `bootloader_us: i64`, `kernel_ready_us: i64`,
  `ui_settled_us: i64`, `count: u32`, `items: [BootStageItemWire; 16]`) inkl. Roundtrip-Unit-Tests.
- **[`crates/kernel/src/ipc/gateways/sysinfo.rs`](../../crates/kernel/src/ipc/gateways/sysinfo.rs):**
  `fill_bootchart_wire()` auf `stage_us`, `stage.code()` und `stage.icon_index()` umstellen.

### Phase 3: Geteilter Box-Drawing-Renderer & SGR-Pixel-Gradient im HUD & `FeTerm`
- **[`crates/kernel/src/graphics/box_drawing.rs`](../../crates/kernel/src/graphics/atlas.rs#L285-L518)
  *(neu, extrahiert aus `atlas.rs`)*:**
  Gemeinsamer `#![forbid(unsafe_code)]`-Fastpath für `╭ ╮ ╰ ╯ ─ │ ┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼ ╵ ╷` inkl.
  `capped_vertical: bool` (`SGR 53` für nicht-verschmelzende Phasenbalken `│`, `├┤`, `├─┤`). Einbindung in
  `atlas.rs` **und**
  [`feterm/render.rs`](../../crates/kernel/src/feterm/render.rs).
- **[`crates/kernel/src/tty/vt.rs`](../../crates/kernel/src/tty/vt.rs) &
  [`atlas.rs`](../../crates/kernel/src/graphics/atlas.rs):**
  `TtyStyle` um `bg_grad_end: Option<Rgb>` und `overline: bool` (`SGR 53` / `SGR 55`) erweitern; Colon-SGR
  `48:8:1:r0:g0:b0:r1:g1:b1` in `VtParser` parsen und in `draw_styled_char_clipped` (sowie in
  `feterm/render.rs` für `grad_mode == 1`) als schnellen Integer-Pixelgradienten mit `sanitize_sprite_rgb`
  rendern.

### Phase 4: `applet_bootchart` (`coreutils.elf`), Spiegel-Formatter & Test-Gates
- **[`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs) &
  [`crates/kernel/src/shell/bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs):**
  Konstante 15-Icon-Gradiententabelle (`ICON_BADGE_PALETTE` aus `assets/icons.webp`), CLI-Flag-Parser
  (`Default`, `Ascii`, `Json`, `Yaml`, `Help`, Konfliktfehler → Exit `2`), `92`-Spalten-Box-Renderer mit
  `│`/`├┤`/`├─┤`, `1,0 s`-Zeitachsen-Footer, Komma-Formatter sowie Plain-JSON/YAML-Serializer implementieren.
- **[`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py#L390-L392):**
  Bestehende `bootchart`- und `bootchart --ascii`-Checks um `[BOO]`, `Bootloader`, `,` und `0,0 s` erweitern
  sowie `bootchart --json` (`"schema_version": 1`, `"code": "BOO"`) und `bootchart --yaml`
  (`schema_version: 1`, `code: BOO`) in die `12/12`-QEMU-Smoke-Matrix aufnehmen.

---

## 4. Verifikations- & Abnahmekriterien

1. **Host-Unit-Tests (`cargo test -p ferrum-common -p ferrum-uabi -p ferrum-kernel --lib`):**
   - Exakte `92`-Spalten-Invariante (`<= 94` sichtbare Zeichen ohne ANSI-Sequenzen auf jeder Zeile).
   - Balkengeometrie-Tests für `w = 1` (`│`), `w = 2` (`├┤`), `w >= 3` (`├─┤`, `├───┤`) sowie pixelgenauer
     Nachbarschaftstest in `box_drawing::tests` (`0` Lückenpixel an der Zellgrenze zwischen `├` und `┤`,
     vertikaler Abstand `> 0` bei aktivem `capped_vertical`, `0` Lückenpixel am Außenrahmen `╭─╮│╰─╯`).
   - Zeitachsen-Skalierungstests für `< 1,0 s` (`420 ms` QEMU → Achse `0,0 s .. 1,0 s`), `3,11 s` (`A1278` →
     `0,0 s`, `1,0 s`, `2,0 s`, `3,0 s`) und `> 7,0 s` (Überlappungsschutz).
   - Schema- & Dezimaltrenner-Tests: Visuell ausschließlich `,` (`0` Punkte in Zahlen), in `--json` und
     `--yaml` ausschließlich `.` und `0` ANSI-/Rahmenzeichen; Flag-Konflikt `--json --yaml` liefert
     Fehlercode.
2. **Qualitäts-, Stack-, Isolations- & ISA-Gates:**
   - `make check`, `make test`, `make clippy` (inkl. featurelosem
     `cargo clippy -p ferrum-kernel --lib -- -D warnings`).
   - `python3 scripts/check-stack-sizes.py` (`<= 2.048 B`/Fn, `kernel_main <= 1.536 B`),
     `python3 scripts/check-driver-isolation.py --strict` (`0` Ring-0-HAL-Symbole) und
     `python3 scripts/check-isa-gates.py` (`0` AVX/SSE4.1/`LZCNT`/`TZCNT` in `coreutils.elf` & `A1181`).
   - `python3 scripts/smoke-test-qemu.py` (`12/12 PASS` über alle Hardware-Profile `a1181`..`a1502_vtd`).
