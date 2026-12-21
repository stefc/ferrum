# ϜerrumΩΣ – Abschlussbericht Milestone 2 (`v0.2.0`)

**Datum:** 19. Dezember 2026
**Build-Ziel:** `targets/x86_64-unknown-uefi-avx.json` (`ferrum-boot.efi`, `--release`, 153 KiB)
**FP-Basis:** AVX als Mindestvoraussetzung (`CR4.OSFXSR|OSXMMEXCPT|OSXSAVE`, `XCR0=0x7`)
**Status Milestone M2:** **Erreicht** (prozeduraler GOP-Bootscreen, AVX-Hardware-FP, HDA-Hintergrundaudio auf A1278 & A1425, `boot.log` & NVRAM-Persistenz bestätigt)

---

## 1. Testzusammenfassung (Echte Hardware)

Alle drei Referenz-MacBooks wurden mit dem aktuellen Release-Build (AVX, Zone-3-Caching, Retina-2×2-Upscaling, HDA-Power-Wakeup/Reset-Fix & Immediate-Command-Fallback) über USB-Stick (GPT + FAT32-ESP) gebootet und geprüft:

| Gerät | Bootlog | Grafik / Splashscreen | Audio (`D.T.` Ring-DMA 4×500 ms) | Gesamteindruck |
| --- | --- | --- | --- | --- |
| **MacBook Pro A1278** (`MacBookPro9,2`) | `20261219-174504-boot.log` | **Sehr gut** (`1280×800`, nativ) | **OK**, hörbar & sauber (`Pre-Render 41 ms`) | Splashscreen & Sound einwandfrei |
| **MacBook Pro A1425** (`MacBookPro10,2`) | `20261219-174527-boot.log` | **Sehr gut** (`2560×1600`, Retina 2×2-Upscaling) | **OK**, hörbar & sauber (`Pre-Render 33 ms`) | Splashscreen & Sound einwandfrei |
| **MacBook Pro A1502** (`MacBookPro12,1`) | `20261219-174201-boot.log` | **Sehr gut** (`2560×1600`, Retina 2×2-Upscaling) | **Kein Ton hörbar** (`CS4208` erkannt, DMA aktiv, `Pre-Render 30 ms`) | Splashscreen einwandfrei; Lautsprecher-Routing/Init noch offen |

> **Anmerkung zur Lautstärke:** Der Sound ist auf A1278 und A1425 sauber, soll in einem späteren Durchlauf aber etwas **dezenter** ausgesteuert werden.

---

## 2. Detektierte Hardware & Bootzeiten (letzte drei Bootlogs)

| Merkmal | A1278 (`174504`) | A1425 (`174527`) | A1502 (`174201`) |
| --- | --- | --- | --- |
| **Modell** | `MacBookPro9,2` (`Apple Inc.`) | `MacBookPro10,2` (`Apple Inc.`) | `MacBookPro12,1` (`Apple Inc.`) |
| **Board-ID** | `Mac-6F01561E16C75D06` | `Mac-AFD8A9D944EA4843` | `Mac-E43C1C25D4880AD6` |
| **SMBIOS** | `2.4` | `2.4` | `2.7` |
| **UEFI-Revision** | `0x0001000A` (`Apple`, `CC: n/v`) | `0x0001000A` (`Apple`, `CC: n/v`) | `0x0001000A` (`Apple`, `CC: n/v`) |
| **CPU** | `Intel Core i5-3210M @ 2.50GHz` (Ivy Bridge) | `Intel Core i7-3540M @ 3.00GHz` (Ivy Bridge) | `Intel Core i5-5287U @ 2.90GHz` (Broadwell) |
| **RAM (gesamt / frei)** | `16290 MiB / 16153 MiB` | `8066 MiB / 7862 MiB` | `16286 MiB / 15900 MiB` |
| **GOP-Framebuffer** | `1280×800`, Stride `1280`, `BGRR` @ `0x90000000` | `2560×1600`, Stride `2560`, `BGRR` @ `0x90000000` | `2560×1600`, Stride `2560`, `BGRR` @ `0xB0000000` |
| **FP-Modus / Register** | `AVX` (`CR0=0x80000013`, `CR4=0x40668`, `XCR0=0x7`) | `AVX` (`CR0=0x80000013`, `CR4=0x40668`, `XCR0=0x7`) | `AVX` (`CR0=0x80010013`, `CR4=0x40668`, `XCR0=0x7`) |
| **TSC-Zeitbasis** | `2499 MHz` (`2499665320 Hz`) | `2999 MHz` (`2999199040 Hz`) | `3022 MHz` (`3022334100 Hz`) |
| **Bootdauer-Ziel (NVRAM)** | `17879 ms` | `51787 ms` | `22160 ms` |
| **Gefundene HDA-Controller** | `[00:1B.0] 8086:1E20` (Intel 7 Series HDA) | `[00:1B.0] 8086:1E20` (Intel 7 Series HDA) | `[00:03.0] 8086:160C` (HDMI), **`[00:1B.0] 8086:9CA0`** (Wildcat Point-LP) |
| **Audio-Codec** | `#0 1013:4206` (`CS4206`) | `#0 1013:4206` (`CS4206`) | `#0 1013:4208` (`CS4208`) |
| **HDA-Routing** | `AFG=1 DAC=3 Pin=3 STATESTS=0x9` | `AFG=1 DAC=3 Pin=3 STATESTS=0x9` | `AFG=1 DAC=4 Pin=3 STATESTS=0x1` |
| **Audio Pre-Render (2000 ms)** | **`41 ms`** | **`33 ms`** | **`30 ms`** |

*Hinweis zu `Bootdauer-Ziel (NVRAM)`:* Der Wert stammt jeweils aus dem gespeicherten UEFI-NVRAM-Eintrag `ferrum_boot_duration` des vorherigen Laufs (beim ersten Start `10000 ms`). Da die Endlos-Animation `ferrum_boot_duration` erst beim ersten Schleifendurchlauf mit `now_ms >= denom_ms` fortschreibt, können frühere Läufe mit längerer Initialisierung oder Verweildauer höhere Zielwerte erzeugt haben (insbesondere `51787 ms` auf dem A1425 aus der Soft-Float-Phase).

*Hinweis zu `CR0`:* Auf dem A1502 (`Broadwell`) ist zusätzlich `CR0.WP` (Bit 16, `0x80010013`) von der Apple-Firmware gesetzt; auf A1278 und A1425 (`Ivy Bridge`) lautet `CR0=0x80000013`. AVX ist auf allen drei Geräten identisch aktiv (`CR4=0x40668`, `XCR0=0x7`).

---

## 3. Vergleich: Vorher (Soft-Float / Vor-Fix) vs. Abschlussstand (AVX & Optimierungen)

| Kennzahl | A1278 | A1425 | A1502 |
| --- | --- | --- | --- |
| **Audio Pre-Render (2000 ms)** | `775 ms` → **`41 ms`** (**18,9× schneller**) | `620 ms` → **`33 ms`** (**18,8× schneller**) | Fehler (`0000:0000`) → **`30 ms`** |
| **HDA-Controller-Auswahl** | `8086:1E20` | `8086:1E20` | `8086:160C` (HDMI) → **`8086:9CA0` (PCH)** |
| **Codec-Erkennung** | `CS4206` | `CS4206` | `0000:0000` (`AFG=254`) → **`CS4208` (`AFG=1`)** |
| **Immediate-Command-Fallback** | nicht nötig | nicht nötig | nicht nötig (CORB/RIRB läuft nach `D0`/Reset-Fix!) |
| **Grafik-Pfad** | Zone-3-Cache, RAM-Zeilen-Bursts | Zone-3-Cache, Retina 2×2-Upscaling, 2 Fade-Stufen | Zone-3-Cache, Retina 2×2-Upscaling, 2 Fade-Stufen |

Der auf dem A1502 zuvor aufgetretene `CORB`/`RIRB`-Timeout (`AFG=254`, `Codec 0000:0000`) ist durch das Wecken per `PMCSR` (`D3hot → D0`), das explizite Warten auf `CORBRUN`/`RIRBRUN == 0` sowie das Löschen von `STATESTS` vor `GCTL.CRST = 0` vollständig behoben. Es wurde **kein** Immediate-Command-Fallback (`IC`/`IRS`) benötigt.

---

## 4. Erreichte Ergebnisse in Milestone 2

- **Prozeduraler GOP-Bootscreen (`#![no_std]`):** Radialverlauf, PCB-Leiterbahnen, animierte Energie-Swirls mit Funken, zweischichtiges rostiges Parallax-Logo (`logo_gear` + `logo_crab`), prozedurale Bézier-Spline-Typografie mit proportionalem Kerning (`ϜerrumΩΣ`, Subtitel, `v0.2.0`, nummerierte englische Boot-Stages `1.`–`6.`).
- **Performance & Flackerfreiheit:**
  - `AVX` als Hardware-FP-Basis (`targets/x86_64-unknown-uefi-avx.json` + reiner Integer-Prolog `efi_start`).
  - Getrennte Zonen (Zone 4 statisch mit `0 px` Diff im QEMU-Test), Zone-3-Caching (`title_glow_cache` + `title_static_cache`), RAM-Zeilen-Bursts (`copy_nonoverlapping`).
  - Auf Retina-Displays (`height >= 1200`): 2×2-Upscaling für Hintergrund und Logo-Sprites sowie 2 statt 4 Fade-Stufen bei nativ scharfen Texten.
- **Shared State & Zeitbasis für M3:** `#[repr(C)]`-Strukturen (`PixelFormat`, `FramebufferInfo`, `BootAnimState`, `BootInfo`) ohne Rust-ABI-`Option`, gemeinsame `RDTSC`-Zeitbasis mit deterministischen Partikel-/Pulsfunktionen.
- **Hintergrundaudio (Intel HDA):** Prozeduraler 9-Spur-Song (`audio_dt.rs`, 48 kHz Stereo `i16`) über nicht-blockierenden 4×500-ms-Ring-DMA (`2000 ms` Puffer, kooperatives `pump()` ohne künstlichen Stall).
- **Diagnose & Dual-Boot:** Default = grafischer Bootscreen, `Esc` = Textkonsolen-Boot (`FerrumOS`), persistentes `<YYYYMMDD-HHMMSS>-boot.log` auf dem FAT32-Volume, NVRAM-Eintrag `ferrum_boot_duration`. Veraltete `Greek TestString`- und `HII Font Proto`-Tests wurden entfernt.

---

## 5. Offene Punkte (Follow-ups nach M2)

1. **A1502-Ton (`CS4208`, `1013:4208`) aktivieren:** Controller, Codec (`AFG=1 DAC=4 Pin=3`) und DMA-Ring laufen bereits fehlerfrei. Als Nächstes müssen `CS4208`-spezifische Details geprüft werden (GPIO-Bits, Pin-MUX/`SET_CONNECT_SEL`-Zuordnung, `EAPD` sowie ggf. Cirrus-Vendor-Koeffizienten wie im ALSA-`patch_cirrus`-Fixup für `MacBookPro12,1`).
2. **Audio-Lautstärke reduzieren:** Ausgabepegel auf A1278 und A1425 (später auch A1502) etwas dezenter einstellen (z. B. über Master-Gain oder `safe_gain_from_caps` / Sample-Skalierung).
3. **`ferrum_boot_duration`-Messung bereinigen:** Sicherstellen, dass die NVRAM-Bootdauer künftig nicht durch frühere Endlos-Splash-Verweildauern oder den alten Soft-Float-Wert (`51787 ms` auf A1425) verfälscht wird.
4. **Nächster Meilenstein (noch nicht gestartet):** Milestone **M3** gemäß `docs/roadmap.md` (`ExitBootServices`, Übergabe `BootInfo` & `BootAnimState` an den Kernel, GDT/IDT, Exception- und Panic-Handler).

---

## 6. Durchgeführte Verifikationen

- **Echte Hardware (dieser Bericht):** A1278 (`MacBookPro9,2`), A1425 (`MacBookPro10,2`), A1502 (`MacBookPro12,1`) per USB-Stick.
- **Automatisierte Prüfungen & QEMU/OVMF-KVM:** `make fmt`, `make test` (`2 passed`), `make clippy` (Host + UEFI-AVX, `-D warnings`), `make esp-release`, `make image-release`, Headless-Audio-Test (`WAV: 19.55 s`, `peak=30645`, `0` Underruns) sowie `1280×800`-Screenshot- & Zone-4-Diff-Test (`0 px`).
- **Nicht in QEMU reproduzierbar (nur echte Hardware):** `2560×1600`-Retina-Auflösung (OVMF blieb mangels `GOP::SetMode` bei `1280×800`) und reale Intel-PCH-Codecs (`CS4206` / `CS4208`).
