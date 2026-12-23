# Architektur- & Umsetzungsplan: OS-NVRAM-Konfiguration (`ferrum-hal-nvram`) & Realtime-Clock/Solar (`ferrum-hal-clock`)

**Spezifikationsbasis:** [`docs/NVRAM_SPEC.md`](NVRAM_SPEC.md) (Version 1.0)  
**Betroffene Subsysteme:** `ferrum-common`, `ferrum-hal-nvram` *(neu)*, `ferrum-hal-clock` *(neu)*, `ferrum-hal`, `ferrum-hal-audio`, `ferrum-hal-gpu`, `ferrum-boot`, `ferrum-kernel`, [`README.md`](../README.md), [`Makefile`](../Makefile)

---

## 1. Zielsetzung & Kontext

Bisher persistiert ϜerrumΩΣ die gemessene Bootdauer und die Bootloader-Quote in zwei unkomprimierten Variablen (`ferrum_boot_duration` à 8 Bytes und `ferrum_boot_ratio` à 4 Bytes) unter einer vorläufigen GUID und schreibt beide Variablen **bei jedem Bootvorgang** ungefiltert in den Flash-gestützten EFI-NVRAM. Zudem nutzt der Boot-Sound einen starren Software-Pegel (`MASTER_VOLUME = 0.05`), und die Forge-Glass-Konsole liest die CMOS-RTC direkt im Grafikmodul mit einem fest codierten Tag/Nacht-Fenster (`06:00–18:00`) ohne geografischen Sonnenstand.

Dieser Plan setzt [`docs/NVRAM_SPEC.md`](NVRAM_SPEC.md) vollständig für ϜerrumΩΣ um:

1. **5-Byte-NVRAM-Format & Schreibzyklen-Minimierung (`a4197816-64ad-4d16-b3aa-c177894e8021`):**
   - Ablösung der bisherigen Variablen `ferrum_boot_duration` und `ferrum_boot_ratio` durch die drei unabhängigen EFI-Variablen `BootConfig` (1 Byte), `ChimeVolume` (1 Byte) und `GeoPosition` (3 Bytes) mit Attributen `0x0000_0007` (`NON_VOLATILE | BOOTSERVICE_ACCESS | RUNTIME_ACCESS`).
   - Logarithmische 6-Bit-Bootdauer (`100 ms .. 60.000 ms`, Code `0 = Unknown`, Codes `1..=63`): Persistenz im NVRAM erfolgt **ausschließlich**, wenn zuvor noch kein Messwert vorlag (`old_q == 0`) oder die neue Messung um **mindestens zwei Kodierstufen** (`|old_q - new_q| >= 2`, ca. `+22,9 %` / `-18,7 %`) vom gespeicherten Wert abweicht.
2. **HAL-Abstraktion `ferrum-hal-nvram` mit strikter Read/Write- & Aufgaben-Trennung:**
   - Eigenständiges `#![no_std]`-Crate `crates/hal-nvram` unter dem Dach von `ferrum-hal`.
   - **`ferrum-boot` erhält ausschließlich Lesezugriff auf `BootConfig` und `ChimeVolume`** (kompilierzeitlich per Cargo-Feature erzwungen: kein `SetVariable`, keine Schreibfunktionen, kein `alloc`; **`GeoPosition` wird vom Bootloader nicht benötigt und daher auch nicht ausgelesen**).
   - **`ferrum-kernel` erhält Lese- und Schreibzugriff** und liest `GeoPosition` erst im Kernel selbst über `GetVariable` aus, inklusive H3-Resolution-6-Geometrievalidierung (`h3o` mit `default-features = false` auf dem M4-SLUB-Heap).
3. **Bootdauer-Messung, Progressbar (immer max. 100 %) & 5-ms-Anzeige:**
   - Monotone `RDTSC`-Messung ab dem frühestmöglichen Eintritt in `efi_main` bis zum **Ready Milestone** im Kernel (Forge-Glass-Panel vollständig gerendert, Magnet-Slide-In eingerastet, Shell interaktiv bereit).
   - Der Bootloader leitet seinen Fortschrittsbalken direkt aus `elapsed_ms` relativ zur aus `BootConfig` dekodierten Schätzdauer ab (ohne separate `ferrum_boot_ratio`-Variable). **Die Progressanzeige ist dabei (sowohl in der Berechnung als auch im Renderer) immer hart auf `100 %` (`1.0`) limitiert, auch wenn ein längerer Bootvorgang rechnerisch über `100 %` ergibt.**
   - Anzeige der tatsächlichen Bootdauer dieses Starts **unten links im 10-Hz-Footer** direkt neben der Uptime (`HH:MM:SS`) in **`ms`, aufgerundet auf jeweils `5 ms`**.
4. **Chime-Auswahl & NVRAM-Lautstärke (`ferrum-hal-audio`):**
   - `Chime 0` (`Off`): Kein Boot-Sound (HDA-DMA wird beim Boot gar nicht erst gestartet).
   - `Chime 1`: Aktueller prozeduraler Instrumental-Song (`D.T.` / AC/DC).
   - `Chime 2` & `Chime 3`: Reserve (derzeit nicht belegt → gemäß Spec §4.1 stummer Boot ohne Fehler).
   - Wiedergabe erfolgt mit der in `ChimeVolume` hinterlegten Lautstärke (`1..=127`, Bit 7 = `Muted`) über eine wahrnehmungsgerechte Perceptual-Gain-Kurve inklusive nahtlosem Pegel-Handoff an den Kernel.
5. **HAL-Abstraktion `ferrum-hal-clock` mit H3-Geokoordinate & Sonnenstand:**
   - Auslagerung des CMOS-RTC-Zugriffs (`0x70`/`0x71`) aus `crates/kernel/src/graphics/cmos_rtc.rs` in ein eigenes `#![no_std]`-Crate `crates/hal-clock` (Uhrzeit-Darstellung vorerst explizit in **UTC**).
   - Astronomische Berechnung von **Sonnenaufgang und Sonnenuntergang** (scheinbarer Horizont `-0.833°`, inkl. Polartag/Polarnacht, im RAM pro Kalendertag gecacht) für das dekodierte H3-Zellzentrum aus `GeoPosition`.
   - Anzeige der Geokoordinate neben der Uhrzeit im Footer sowie ausführlich mit Sonnenaufgang/-untergang in der `[RTC  ]`-Statuszeile; Kopplung von Tag/Nacht-Icon (`☀`/`☾`) und 3D-Panel-Beleuchtung (`LightingRig`) an den echten Sonnenstand.
6. **macOS-NVRAM-Dokumentation in [`README.md`](../README.md):**
   - Praxisnahe Anleitung zum Setzen, Auslesen und Löschen der Werte unter macOS mittels `sudo nvram` (inkl. Beispielen für *ChimeSound AC/DC + Hamburg H3-encoded* sowie *Chime aus + Berlin*).

---

## 2. Abstimmungsentscheidungen & Wichtige Leitplanken

> [!IMPORTANT]
> **Festgelegte Design-Entscheidungen:**
> 1. **Ready Milestone der Bootdauer:** Die Messung startet beim Eintritt in `efi_main` (`RDTSC`) und endet, sobald das Forge-Glass-Terminal gerendert, per Magnet-Slide-In eingerastet (`slide_spring.settled`) und eingabebereit ist. Fehlerhafte Starts, der `Esc`-Textkonsolenmodus, der Bootloader-Fallback-Loop sowie `F8`/`F9`/`Del`-Fault-Tests aktualisieren `BootConfig` niemals.
> 2. **Zeitzonen-Behandlung ohne Dateisystem (M4):** `ferrum-hal-clock` führt und zeigt die Uhrzeit vorerst durchgängig in **UTC** an, berechnet Sonnenaufgang und Sonnenuntergang jedoch astronomisch exakt für die dekodierte H3-Geokoordinate in UTC und steuert damit `LightingRig` sowie das Sonnen-/Mond-Symbol.
> 3. **Dual-Anzeige in der Konsole:** Im 95-Zeichen-Footer erscheinen unten links neben der Uptime die auf `5 ms` aufgerundete Bootdauer und neben der Uhrzeit die kompakte Lat/Lon-Koordinate; die `[RTC  ]`- und `[NVRAM]`-Zeilen im Konsolenpanel zeigen zusätzlich Datum, UTC-Uhrzeit, volle Koordinate, Sonnenauf-/untergang und den NVRAM-Schreibstatus.

> [!WARNING]
> **ABI-Invariante (`ferrum-common`):** Da `BootInfo` und `AudioHandoffState` für die NVRAM-Übergabe (`NvramBootHandoff`, `get_variable_addr`, `volume_q15`) erweitert werden, muss `FERRUM_BOOT_ABI_VERSION` von `4` auf **`5`** erhöht und der `size_of`/`offset_of!`-Unit-Test in [`crates/common/src/lib.rs`](../crates/common/src/lib.rs) aktualisiert werden. Alle Übergabe-Structs bleiben strikt `#[repr(C)]` ohne Rust-`Option`.

---

## 3. Ziel-Architektur

```mermaid
flowchart TD
    subgraph Boot["ferrum-boot (UEFI, kein alloc)"]
        B_ENTRY["efi_main: boot_entry_tsc = rdtsc()"]
        B_READ["hal::nvram (nur Read-Feature)\nLiest nur BootConfig & ChimeVolume (kein GeoPosition)"]
        B_AUDIO["hal::audio\nChime1 + Perceptual Gain (Volume 1..127)\nStumm bei Off / Muted / Vol=0 / Chime2-3"]
        B_PROG["GOP Splash Progressbar\nmin(elapsed_ms / splash_target_ms, 1.0) <= 100%"]
        B_ENTRY --> B_READ
        B_READ --> B_AUDIO
        B_READ --> B_PROG
    end

    subgraph Common["ferrum-common (#[repr(C)] ABI v5)"]
        BI["BootInfo\n+ NvramBootHandoff (BootConfig + ChimeVolume)\n+ get_variable_addr & set_variable_addr\n+ AudioHandoffState.volume_q15"]
    end

    subgraph HAL["HAL-Komponenten"]
        HNVRAM["ferrum-hal-nvram\ndefault: Read-Only (BootConfig, ChimeVolume) + libm\nfeature write: 2-Step Policy + Debounce + SetVariable\nfeature geo: GeoPosition Read/Write + h3o Res-6"]
        HCLOCK["ferrum-hal-clock\nRealtimeClock + CmosRtc (0x70/0x71 UTC)\nNOAA/Meeus Solar (-0.833 deg, RAM-Cache)"]
        HGPU["ferrum-hal-gpu\nLightingRig::from_solar_window"]
    end

    subgraph Kernel["ferrum-kernel (Ring 0, SLUB alloc)"]
        K_STEP["Bootsteps 6..9 (Progress <= 100%) + 600ms Fade-Out + Slide-In"]
        K_READY["Ready Milestone (slide_spring.settled)\n1. round_up_to_5ms fuer UI\n2. commit_boot_duration_once (nur bei >= 2 Steps)"]
        K_GEO["Liest GeoPosition via GetVariable\n-> H3 (lat, lng) -> SolarEvents (UTC) -> LightingRig"]
        K_UI["Forge Glass Console\nFooter: Uptime + BootMs (5ms) | UTC + Lat/Lon + Sun/Moon\nPanel: [NVRAM] & [RTC] Statuszeilen + COM1 Shell"]
        K_STEP --> K_READY
        K_GEO --> K_UI
        K_READY --> K_UI
    end

    B_PROG --> BI
    B_AUDIO --> BI
    BI --> K_STEP
    BI --> K_GEO
    B_READ --> HNVRAM
    K_READY --> HNVRAM
    K_GEO --> HNVRAM
    K_GEO --> HCLOCK
    K_UI --> HCLOCK
    K_UI --> HGPU
```

---

## 4. Geplante Änderungen nach Komponenten

### 4.1 Workspace & ABI-Vertrag (`Cargo.toml`, `crates/common`)

#### [MODIFY] [`Cargo.toml`](../Cargo.toml)
- Workspace-`members` um `"crates/hal-nvram"` und `"crates/hal-clock"` erweitern.

#### [MODIFY] [`crates/common/src/lib.rs`](../crates/common/src/lib.rs)
- Erhöhen von `FERRUM_BOOT_ABI_VERSION` von `4` auf **`5`**.
- Entfernen der veralteten NVRAM-Konstanten `FERRUM_NVRAM_GUID_RAW`, `FERRUM_BOOT_DURATION_VAR_UTF16`, `FERRUM_BOOT_RATIO_VAR_UTF16` und `DEFAULT_BOOT_RATIO` (GUID und Variablennamen liegen künftig ausschließlich gekapselt in `ferrum-hal-nvram`).
- Neuer ABI-stabiler Handoff-Typ `NvramVarStatus` (`#[repr(u8)]`: `MissingDefault = 0`, `Valid = 1`, `Malformed = 2`, `ReadError = 3`) und `NvramBootHandoff` (`#[repr(C)]`, 8 Bytes ohne implizites Padding – übergibt nur die beiden vom Bootloader gelesenen Variablen `BootConfig` und `ChimeVolume`, da `GeoPosition` erst im Kernel gelesen wird):
  ```rust
  #[repr(u8)]
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum NvramVarStatus {
      /// Variable nicht im NVRAM vorhanden (`EFI_NOT_FOUND`), In-Memory-Default aktiv.
      MissingDefault = 0,
      /// Variable gültig gelesen und validiert.
      Valid = 1,
      /// Variable vorhanden, aber falsche Byte-Länge oder ungültiger Inhalt.
      Malformed = 2,
      /// UEFI-Lesefehler oder `RuntimeServices` nicht verfügbar.
      ReadError = 3,
  }

  #[repr(C)]
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct NvramBootHandoff {
      /// Effektives `BootConfig`-Byte (Default `0x40`).
      pub boot_config: u8,
      /// Im NVRAM persistiertes `BootConfig`-Byte (`0x40` mit `BootTimeCode = 0`, falls nicht `Valid`).
      pub persisted_boot_config: u8,
      /// Effektives `ChimeVolume`-Byte (Default `0x40`).
      pub chime_volume: u8,
      pub boot_config_status: NvramVarStatus,
      pub chime_volume_status: NvramVarStatus,
      pub reserved: [u8; 3],
  }
  ```
- Erweiterung von `AudioHandoffState` um `pub volume_q15: u16` (Q15-Festkomma-Gain `0..=32768`, plus explizites Padding-Feld für stabiles C-Layout), damit der Kernel beim Weiterpumpen des 4×500-ms-Ringpuffers denselben Lautstärkepegel wie der Bootloader beibehält.
- Erweiterung von `BootInfo` um:
  - `pub get_variable_addr: u64` (`EFI_RUNTIME_SERVICES::GetVariable`-Funktionszeiger für atomare Read-Modify-Write-Prüfungen im Kernel)
  - `pub nvram: NvramBootHandoff`
- Aktualisierung der `size_of::<BootInfo>()`- und `offset_of!`-Tests in `crates/common/src/lib.rs`.

---

### 4.2 Neues HAL-Crate `ferrum-hal-nvram` (`crates/hal-nvram`)

> [!TIP]
> **`no_std`- & `alloc`-Isolation:** `h3o` (`0.12`, `default-features = false`) bindet intern `extern crate alloc;` ein. Da `ferrum-boot` keinen `#[global_allocator]` besitzt, liegt `h3o` hinter dem optionalen Feature `geo`. Der Bootloader aktiviert nur das Basis-Crate (`libm` ist rein `core`-basiert), während `ferrum-kernel` (mit M4-SLUB-Heap) und Host-Tests `write` + `geo` aktivieren.

#### [NEW] `crates/hal-nvram/Cargo.toml`
```toml
[package]
name = "ferrum-hal-nvram"
version.workspace = true
edition.workspace = true
license.workspace = true
description = "Read/write-separated EFI NVRAM configuration HAL for FerrumOS (NVRAM_SPEC v1.0)"

[features]
default = []
write = []
geo = ["dep:h3o"]

[dependencies]
ferrum-common = { path = "../common" }
libm = { version = "0.2", default-features = false }
h3o = { version = "0.12", default-features = false, optional = true }

[lints]
workspace = true
```

#### [NEW] `crates/hal-nvram/src/lib.rs`
- Definiert den privaten Vendor-Namespace `FERRUM_CONFIG_GUID` (`a4197816-64ad-4d16-b3aa-c177894e8021`), die UTF-16LE-Variablennamen `BootConfig` und `ChimeVolume` (sowie unter `#[cfg(feature = "geo")]` `GeoPosition`) und das verpflichtende Attribut-Bitfeld `EFI_VAR_NV_BS_RT = 0x0000_0007`.
- Re-exportiert die Teilmodule `boot_config`, `volume`, `backend` und `#[cfg(feature = "geo")] pub mod geo;`.

#### [NEW] `crates/hal-nvram/src/boot_config.rs`
- Implementiert Spec §3 vollständig:
  - `TIME_MASK = 0x3F`, `CHIME_MASK = 0xC0`, `BOOT_DEFAULT = 0x40`, `MIN_MS = 100.0`, `MAX_MS = 60_000.0`, `LOG_STEPS = 62.0`, `UPDATE_THRESHOLD = 2`.
  - `Chime` (`Off = 0`, `Chime1 = 1`, `Chime2 = 2`, `Chime3 = 3`) inkl. `is_asset_available(self) -> bool` (`true` nur für `Chime::Chime1`, `false` für `Off`/`Chime2`/`Chime3`).
  - Immer verfügbar (Read-Pfad): `get_chime(byte: u8) -> Chime`, `boot_time_code(byte: u8) -> u8`, `decode_boot_time(byte: u8) -> Option<f64>`, `decode_boot_time_ms(byte: u8) -> Option<u64>`, `compute_boot_progress(elapsed_ms: u64, target_ms: u64) -> f32` (**immer hart auf `[0.0, 1.0]` = max. `100 %` geklemmt**, auch wenn `elapsed_ms > target_ms` über `100 %` ergibt), `round_up_5ms(ms: u64) -> u64` (`if ms == 0 { 0 } else { ms.div_ceil(5) * 5 }`) sowie `no_std`-Formatierhelfer für Logs (`fmt_hex_u8_or_na` → `"0x40"` bei `NvramVarStatus::Valid`, sonst `"n/a"`).
  - Nur unter `#[cfg(feature = "write")]`: `encode_boot_time(ms: u64) -> u8`, `update_boot_time(old_byte: u8, new_code: u8) -> Option<u8>`, `with_chime(byte: u8, chime: Chime) -> u8`.

#### [NEW] `crates/hal-nvram/src/volume.rs`
- Implementiert Spec §4 vollständig:
  - `MUTE_MASK = 0x80`, `VOLUME_MASK = 0x7F`, `VOLUME_DEFAULT = 0x40`.
  - Immer verfügbar (Read-Pfad):
    - `chime_volume(byte: u8) -> u8`, `chime_muted(byte: u8) -> bool`
    - `should_play(boot_byte: u8, volume_byte: u8) -> bool` (prüft `get_chime(boot) != Chime::Off && !chime_muted(vol) && chime_volume(vol) != 0`)
    - `should_play_available_asset(boot_byte: u8, volume_byte: u8) -> bool` (prüft zusätzlich `get_chime(boot).is_asset_available()`, sodass `Chime2`/`Chime3` laut Spec §4.1 sauber stumm bleiben).
    - `volume_to_gain_q15(volume_byte: u8) -> u16`: Mappt `0..=127` auf eine wahrnehmungsgerechte dB-Kurve (`0` / `muted` → `0`; `1..=127` exponentiell über `-45 dB .. 0 dB` innerhalb eines sicheren Hardware-Headrooms `MAX_SAFE_GAIN ≈ 0.35` am Soft-Limiter, sodass Default `64` ca. `-22 dBFS` angenehme Zimmerlautstärke ergibt und `127` kräftig ohne Clipping klingt).
  - Nur unter `#[cfg(feature = "write")]`: `with_volume(byte: u8, volume: u8) -> u8`, `with_mute(byte: u8, muted: bool) -> u8` sowie `VolumeDebouncer` (hält ausstehende RAM-Änderungen mit `QUIET_PERIOD_MS = 1_000` zurück und schreibt erst nach Ablauf der Ruhezeit oder beim Shutdown, falls `pending != persisted`).

#### [NEW] `crates/hal-nvram/src/geo.rs` (`#[cfg(feature = "geo")]`)
- Implementiert Spec §5 mit `h3o` (`CellIndex`, `LatLng`, `Resolution::Six`):
  - `GEO_UNKNOWN = [0, 0, 0]`, `GEO_MAX_PACKED = 14_353_178`.
  - `decode_geo(bytes: [u8; 3]) -> Result<Option<CellIndex>, GeoError>` (Radix-7-Entpackung, Prüfung `packed <= 14_353_178`, Rekonstruktion mit Mode `1`, Resolution `6` und 9 ungenutzten Digits `= 7`, Validierung über `CellIndex::try_from(raw)` inkl. Pentagon-Ablehnung).
  - `cell_center(cell: CellIndex) -> GeoCoord` (`lat_deg: f64`, `lng_deg: f64` mit Formatierungshelfern für kompakte ASCII-Ausgabe wie `53.6N,10.0E` und `53.57N, 9.99E`).
  - `#[cfg(feature = "write")]`: `encode_geo(cell: CellIndex) -> Option<[u8; 3]>` und `encode_lat_lng(lat_deg: f64, lng_deg: f64) -> Option<[u8; 3]>`.

#### [NEW] `crates/hal-nvram/src/backend.rs`
- **Read-Only-Schicht (immer aktiv):**
  - `pub trait NvramReadBackend { fn get_var(&self, name_utf16: *const u16, buf: &mut [u8]) -> Result<usize, NvramEfiError>; }`
  - `EfiGetVariableReader`: Kapselt ausschließlich den UEFI-`GetVariable`-Funktionszeiger (`extern "efiapi" fn(...) -> usize`) – besitzt **keinen** `SetVariable`-Zeiger.
  - `NvramReader<B: NvramReadBackend>::read_boot_settings(&self) -> NvramBootHandoff`:
    - Liest im Bootloader **ausschließlich** `BootConfig` (exakt 1 Byte) und `ChimeVolume` (exakt 1 Byte) – `GeoPosition` wird im Bootloader nicht angefasst.
    - Unterscheidet präzise `MissingDefault` (`EFI_NOT_FOUND`), `Malformed` (`EFI_BUFFER_TOO_SMALL` oder `len != 1`) und `ReadError` (sonstiger UEFI-Fehler) und fällt bei allen Nicht-`Valid`-Fällen sicher auf die In-Memory-Defaults (`0x40`, `0x40`) zurück, **ohne** ins NVRAM zu schreiben.
  - `#[cfg(feature = "geo")] NvramReader<B>::read_geo_position(&self) -> GeoReadResult`:
    - Wird erst im Kernel über `EfiGetVariableReader::new(boot_info.get_variable_addr)` aufgerufen, liest `GeoPosition` (exakt 3 Bytes), validiert sie per `decode_geo` (`h3o`) und stellt `fmt_hex_geo_or_na` (`"0x9D 0x0E 0x1C"` bei `Valid`, sonst `"n/a"`) für Kernel-Diagnose & `COM1` bereit.
- **Read-Write-Schicht (`#[cfg(feature = "write")]`):**
  - `pub trait NvramWriteBackend: NvramReadBackend { fn set_var(&mut self, name_utf16: *const u16, data: &[u8]) -> Result<(), NvramEfiError>; }` (lehnt `data.is_empty()` strikt ab, damit niemals versehentlich eine Variable gelöscht wird, Spec §2.1 Punkt 6).
  - `EfiRuntimeNvramBackend`: Kapselt `(get_variable_addr, set_variable_addr)` nach `ExitBootServices()`. Kein `QueryVariableInfo()`-Aufruf (Spec §7.2: Apple EFI 1.10 Kompatibilität).
  - `NvramKernelStore<B: NvramWriteBackend>`:
    - Hält den gecachten `persisted`-Zustand aus `NvramBootHandoff`, einen `boot_time_committed: bool`-Einmal-Guard und einen Fehlerzähler (`last_write_error: Option<usize>`).
    - `commit_boot_duration_once(&mut self, measured_ms: u64) -> BootTimeCommitOutcome`:
      1. Falls `boot_time_committed` bereits `true` ist → `AlreadyCommitted`.
      2. Setzt `boot_time_committed = true` (maximal ein Versuch pro Boot, keine Retry-Schleife bei Fehlern, Spec §2.1 Punkt 7 & §3.3).
      3. Berechnet `new_q = encode_boot_time(measured_ms)`.
      4. Liest – sofern `get_variable_addr != 0` – einmalig das aktuelle `BootConfig`-Byte frisch gegen (Read-Modify-Write-Serialisierung zum Schutz zwischenzeitlicher Chime-Bits, Spec §2.1 Punkt 8; bei `EFI_NOT_FOUND` wird `0x40` bzw. die In-Memory-Chime-Auswahl mit `old_q = 0` verwendet).
      5. Ruft `update_boot_time(persisted_byte, new_q)` auf:
         - Bei `None` (`new_q == 0` oder `|old_q - new_q| < 2`) → `SkippedWithinThreshold { old_q, new_q }` (**0 Schreibzyklen**).
         - Bei `Some(updated_byte)` → schreibt exakt 1 Byte via `set_var("BootConfig", &[updated_byte])`, aktualisiert `persisted_boot_config` nur bei `Ok(())` und liefert `Written { old_q, new_q, new_byte }` bzw. `WriteFailed(err)`.
    - Analog stehen Methoden `set_chime`, `set_volume_debounced`, `flush_pending_volume` und `#[cfg(feature = "geo")] set_geo_cell` bereit, die jeweils vor jedem `set_var` auf Byte-Ungleichheit zum persistierten Stand prüfen.

---

### 4.3 Neues HAL-Crate `ferrum-hal-clock` (`crates/hal-clock`)

#### [NEW] `crates/hal-clock/Cargo.toml`
```toml
[package]
name = "ferrum-hal-clock"
version.workspace = true
edition.workspace = true
license.workspace = true
description = "Realtime clock (CMOS RTC / UTC) and astronomical solar calculator HAL for FerrumOS"

[dependencies]
libm = { version = "0.2", default-features = false }

[lints]
workspace = true
```

#### [NEW] `crates/hal-clock/src/lib.rs` & `crates/hal-clock/src/cmos.rs`
- Übernimmt und bereinigt die CMOS-RTC-Logik aus `crates/kernel/src/graphics/cmos_rtc.rs`:
  - `UtcDateTime` (`year`, `month`, `day`, `weekday`, `hour`, `minute`, `second`) mit `weekday_short()`, `minutes_of_day() -> f32` und `days_from_civil(year, month, day) -> i64`.
  - `pub trait RealtimeClock { fn read_utc(&self) -> UtcDateTime; }`
  - `CmosRtc`: Ring-0-Portzugriff auf `0x70`/`0x71` (MC146818) mit `UIP`-Spin-Guard (`Status A` Bit 7) und doppelter Register-Konsistenzprüfung (`0x00`, `0x02`, `0x04`, `0x07`, `0x08`, `0x09`, `0x0B`), BCD/Binär- sowie 12h/24h-Auswertung.
  - `FixedClock` für deterministische Host-Unit-Tests.

#### [NEW] `crates/hal-clock/src/solar.rs`
- Astronomischer Sonnenaufgangs- und Sonnenuntergangs-Rechner nach **NOAA / Jean Meeus (J2000.0)** in `f64` über `libm`, komplett `#![no_std]` und ohne Heap:
  - Scheinbarer Horizont bei Sonnenhöhe **`-0.833°`** ($\cos(90.833^\circ)$).
  - Rückgabetyp:
    ```rust
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum SolarDayState {
        /// Regulärer Tag mit Sonnenaufgang und Sonnenuntergang (in UTC-Minuten `0.0..1440.0`).
        Regular {
            sunrise_utc_min: f32,
            sunset_utc_min: f32,
            solar_noon_utc_min: f32,
        },
        /// Polartag / Mitternachtssonne (Sonne bleibt ganztägig über -0.833°).
        PolarDay { solar_noon_utc_min: f32 },
        /// Polarnacht (Sonne bleibt ganztägig unter -0.833°).
        PolarNight,
    }
    ```
  - Zyklische Tageszeit-Prüfung auf dem 24-Stunden-Kreis (`is_day_at_utc_minutes(now_min)`), damit auch Orte östlich/westlich von Europa (bei denen `sunset_utc_min < sunrise_utc_min` über `00:00 UTC` wickelt) exakt ausgewertet werden.
  - `SolarRamCache`: Cacht `(year, month, day, geo_bytes)` → `Option<SolarDayState>` im RAM, sodass der 10-Hz-Footer die Trigonometrie nur einmal pro Kalendertag (bzw. bei Ortsänderung) ausführt und niemals ins NVRAM schreibt (Spec §6.1).

---

### 4.4 Dach-Crate `ferrum-hal`, `ferrum-hal-audio` & `ferrum-hal-gpu`

#### [MODIFY] [`crates/hal/Cargo.toml`](../crates/hal/Cargo.toml) & [`crates/hal/src/lib.rs`](../crates/hal/src/lib.rs)
- Neue Features in `ferrum-hal`:
  - `nvram-read = ["dep:ferrum-hal-nvram"]`
  - `nvram-write = ["nvram-read", "ferrum-hal-nvram/write"]`
  - `nvram-geo = ["nvram-read", "ferrum-hal-nvram/geo"]`
  - `clock = ["dep:ferrum-hal-clock"]`
- Re-Exports in `crates/hal/src/lib.rs`:
  - `#[cfg(feature = "nvram-read")] pub use ferrum_hal_nvram as nvram;`
  - `#[cfg(feature = "clock")] pub use ferrum_hal_clock as clock;`

#### [MODIFY] [`crates/hal/src/video/splash.rs`](../crates/hal/src/video/splash.rs)
- Defensive `100 %`-Klammerung direkt im Renderer: In `BootScreenRenderer::draw_progress_bar_impl` wird `let progress = clamp01(progress);` erzwungen, damit `fill_right` selbst bei rechnerischen Werten `> 1.0` niemals über den rechten Balkenrand (`100 %`) hinauszeichnen kann.

#### [MODIFY] [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs) & [`crates/hal-audio/src/transport.rs`](../crates/hal-audio/src/transport.rs)
- In `crates/common/src/audio_dt.rs`:
  - `Song` auf sauberen Referenzpegel normieren (bzw. `MASTER_VOLUME` so auslegen, dass Vollausschlag `volume = 127` den sicheren unverzerrten Maximalpegel repräsentiert, während `AudioOutput` die NVRAM-Lautstärke anwendet). Bestehende `audio_dt`-Unit-Tests bleiben grün.
- In `crates/hal-audio/src/transport.rs`:
  - `AudioOutput` erhält ein Feld `volume_q15: u16` (Standard `32768` = `1.0` für abwärtskompatible Aufrufe via `AudioOutput::start`, plus `AudioOutput::start_with_volume(..., volume_q15)`).
  - Nach `source.render_i16(slice)` (sowohl beim Initial-Block `0` als auch in `pump`) skaliert eine schnelle, branchfreie Q15-Schleife (`((s as i32 * self.volume_q15 as i32) >> 15) as i16`) die Samples vor dem `flush_cache_range`.
  - `handoff_state()` und `resume_from_handoff()` übernehmen `volume_q15` verlustfrei über `ExitBootServices()`.

#### [MODIFY] [`crates/hal-gpu/src/lighting.rs`](../crates/hal-gpu/src/lighting.rs)
- Erweiterung von `LightingRig` um echte Sonnenfenster-Steuerung:
  - `LightingRig::from_solar_window(now_utc_min: f32, sunrise_utc_min: f32, sunset_utc_min: f32) -> Self` (berechnet `day_factor` mit 30-Minuten-Dämmerungs-Smoothstep vor `sunrise` und nach `sunset` zyklisch auf `[0, 1440)` und normiert den Sonnenbogen $s \in [0, 1]$ auf die tatsächliche Tageslänge zwischen Auf- und Untergang).
  - `LightingRig::polar_day(now_utc_min: f32, solar_noon_utc_min: f32) -> Self` und `LightingRig::polar_night() -> Self`.
  - `LightingRig::from_hm` bleibt als Fallback für unbekannte `GeoPosition` (`00 00 00`) und manuelle `light time HH:MM`-Overrides erhalten.

---

### 4.5 UEFI-Bootloader (`crates/boot`) – Read-Only NVRAM, Chime/Volume & Progressbar

#### [MODIFY] [`crates/boot/Cargo.toml`](../crates/boot/Cargo.toml)
- Aktiviert ausschließlich Lese-Features:
  `ferrum-hal = { path = "../hal", features = ["hw-all", "nvram-read", "clock"] }`
  *(Kein `nvram-write`, kein `nvram-geo`, kein `alloc`!)*

#### [MODIFY] [`crates/boot/src/uefi.rs`](../crates/boot/src/uefi.rs)
- Entfernen von `FERRUM_NVRAM_GUID`, `BOOT_DURATION_VAR_NAME`, `read_boot_duration_ms`, `write_boot_duration_ms` und `read_boot_ratio`.
- Bereitstellen eines minimalen, rein lesenden Funktionszeiger-Zugriffs `runtime_get_variable_fn(runtime_services)` (für `ferrum_hal::nvram::EfiGetVariableReader`) sowie der Roh-Adressen `(get_variable_addr, set_variable_addr)` für `BootInfo`.

#### [MODIFY] [`crates/boot/src/main.rs`](../crates/boot/src/main.rs)
1. **Frühester Messstart:** Direkt zu Beginn von `efi_main` wird `let boot_entry_tsc = read_tsc();` erfasst (vor SMBIOS, vor NVRAM-Reads, vor Audio-Init).
2. **Einmaliges NVRAM-Lesen (nur Boot-relevante Variablen):** Vor `start_background_audio` liest `NvramReader::new(EfiGetVariableReader::new(...)).read_boot_settings()` ausschließlich `BootConfig` (1 B) und `ChimeVolume` (1 B) in `nvram_handoff`. **`GeoPosition` wird vom Bootloader nicht benötigt und daher nicht ausgelesen.**
3. **Bedingter Audio-Start mit NVRAM-Lautstärke & Hex-Log:**
   - Prüft `should_play_available_asset(nvram_handoff.boot_config, nvram_handoff.chime_volume)`.
   - Nur bei `true` (`Chime1`, unmuted, `Volume > 0`) wird `start_background_audio(..., volume_to_gain_q15(nvram_handoff.chime_volume))` gestartet.
   - Andernfalls bleibt HDA beim Boot komplett aus, und `tsc_hz` wird über `calibrate_tsc_hz(st.boot_services)` bestimmt.
   - **Hexadezimale NVRAM-Ausgabe im Boot-Log (`<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` & `Esc`-Konsole):**
     Der Bootloader gibt im Abschnitt `--- Grafik (GOP) & NVRAM ---` die beiden von ihm ausgelesenen NVRAM-Variablen hexadezimal aus, sofern sie im NVRAM gefunden wurden (`NvramVarStatus::Valid`), und ansonsten **`n/a`**:
     ```text
     # Beispiel A: Variablen im NVRAM gefunden
     NVRAM BootConfig:  0x6E (Chime1, Ziel: 10385 ms)
     NVRAM ChimeVolume: 0x40 (aktiv, Vol 64/127)

     # Beispiel B: Variablen nicht im NVRAM vorhanden (Erststart)
     NVRAM BootConfig:  n/a (Default: Chime1, Ziel: 3500 ms)
     NVRAM ChimeVolume: n/a (Default: aktiv, Vol 64/127)
     ```
4. **Progressbar-Steuerung ohne `ferrum_boot_ratio` (immer hart auf max. `100 %` limitiert):**
   - `expected_total_ms = decode_boot_time_ms(nvram_handoff.boot_config).unwrap_or(DEFAULT_FIRST_BOOT_EST_MS)` (z. B. `3_500 ms` In-Memory-Schätzwert bei Code `0`).
   - Da die Gesamtbootdauer bis zum eingerasteten Forge-Glass-Panel reicht (inkl. `600 ms` Fade-Out + `~450 ms` Slide-In), skaliert der Ladebalken (`0 % .. 100 %`) gegen `splash_target_ms = expected_total_ms.saturating_sub(1_050).max(250)`.
   - Sowohl im Bootloader (`init_layered` & Kernel-Laden) als auch im Kernel (`report_step`) wird der Fortschritt über `compute_boot_progress(elapsed_ms, splash_target_ms)` berechnet und **immer hart auf `[0.0, 1.0]` (`0 % ..= 100 %`) limitiert** – auch dann, wenn `elapsed_ms > splash_target_ms` rechnerisch einen Wert über `100 %` ergibt. Der aktuelle Stand wird in `BootAnimState` (`boot_start_tsc = boot_entry_tsc`, `expected_duration_ms = expected_total_ms`, `progress`) monoton steigend an den Kernel übergeben.
5. **Kein NVRAM-Write im Fallback-Loop:** Im Endlos-Fallback-Loop (falls kein Kernel-Image geladen werden konnte) wird der alte `write_boot_duration_ms`-Block ersatzlos entfernt.

---

### 4.6 Bare-Metal-Kernel (`crates/kernel`) – Ready-Commit, Geo/Solar, Footer & Shell

#### [MODIFY] [`crates/kernel/Cargo.toml`](../crates/kernel/Cargo.toml)
- Einbindung der Schreib-, Geo- und Clock-HAL-Features:
  `ferrum-hal = { path = "../hal", features = ["nvram-write", "nvram-geo", "clock"] }`

#### [DELETE] `crates/kernel/src/graphics/cmos_rtc.rs` & [MODIFY] [`crates/kernel/src/graphics/mod.rs`](../crates/kernel/src/graphics/mod.rs)
- Der direkte CMOS-Portzugriff im Grafikmodul entfällt; alle Aufrufer nutzen `ferrum_hal::clock::{CmosRtc, RealtimeClock, SolarDayState, SolarRamCache, UtcDateTime}`.

#### [MODIFY] [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)
1. **Ablösung von `save_boot_metrics_nvram`:**
   - Statt des unkonditionalen Schreibens von `ferrum_boot_duration` und `ferrum_boot_ratio` beim Start des Fade-Outs initialisiert der Kernel `NvramKernelStore` mit `EfiRuntimeNvramBackend::new(boot_info.get_variable_addr, boot_info.set_variable_addr)` und `boot_info.nvram`.
2. **H3-Geokoordinate & Sonnenstand beim Kernel-Start (direkter `GeoPosition`-Read im Kernel):**
   - Liest `GeoPosition` (3 Bytes) einmalig im Kernel über `NvramReader::new(EfiGetVariableReader::new(boot_info.get_variable_addr)).read_geo_position()`, protokolliert den Rohwert auf `COM1`/TTY hexadezimal (`0x9D 0x0E 0x1C`) bzw. als `n/a` und dekodiert ihn über `ferrum_hal::nvram::geo::decode_geo` + `cell_center` zu `Option<GeoCoord>`.
   - Liest die UTC-Zeit über `CmosRtc.read_utc()` und ermittelt über `SolarRamCache` den `SolarDayState` (Sonnenaufgang/-untergang in UTC) für das aktuelle UTC-Datum.
   - Steuert `LightingRig` für das Forge-Glass-Panel und den 10-Hz-Footer direkt über `SolarDayState` (Fallback auf `06:00–18:00 UTC`, falls `GeoPosition` fehlt, `[0, 0, 0]` oder ungültig ist; manueller Override per `light time HH:MM` bleibt möglich).
3. **Ready Milestone & 2-Stufen-NVRAM-Commit:**
   - Sobald `slide_spring.settled` erreicht ist (Übergang in den interaktiven Shell-/Cursor-Betrieb):
     - `raw_boot_ms = anim_state.elapsed_ms(now_tsc).unwrap_or(fallback_ms)`
     - `display_boot_ms = ferrum_hal::nvram::round_up_5ms(raw_boot_ms)` (aufgerundet auf `5 ms` für die Anzeige!)
     - `commit_outcome = nvram_store.commit_boot_duration_once(raw_boot_ms)` (schreibt `BootConfig` **nur**, wenn `new_q != 0 && (old_q == 0 || |old_q - new_q| >= 2)`).
     - Einmalige Diagnosezeile auf `COM1` (z. B. `[NVRAM] boot=843ms (ui=845ms, q=22, old_q=21) -> skip (<2 steps)` oder `-> written BootConfig=0x56`).
4. **Erweiterte Statuszeilen im Forge-Glass-Panel (`[NVRAM]` + `[RTC  ]`):**
   - Unterhalb der Split-Cards zeigen 4 übersichtliche Zeilen den Systemstatus:
     - `[MM   ] Buddy+SLUB (11 cls) | alloc=... free=... | Vec/String/Box: PASS`
     - `[GPU  ] 3-Plane Pipe A ready | Gen7 dry-run: PASS`
     - `[NVRAM] Chime1 Vol 64/127 | est 860ms -> boot 845ms (q=22)` *(bzw. `Chime Off`, `Muted`, `est unknown`)*
     - `[RTC  ] 2026-12-23 07:08:07 UTC | 53.57N, 9.99E | rise 07:36 set 15:02 UTC (NIGHT)` *(bzw. `Geo: unknown | 06:00-18:00 UTC fallback` oder `polar day` / `polar night`)*

#### [MODIFY] [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs)
- Erweiterung von `FooterTelemetry` um:
  - `pub boot_duration_5ms: u64` (auf `5 ms` aufgerundete Bootdauer)
  - `pub geo_coord: Option<(f32, f32)>` (`(lat_deg, lng_deg)` aus H3-Zelle)
- **Zeichengenaues 95-Zeichen-Layout im Footer (`1280×800` & `2560×1600`):**
  - Links direkt neben der Uptime (`HH:MM:SS`) erscheint die auf `5 ms` aufgerundete Bootdauer in `ms`; rechts bei der UTC-Uhrzeit erscheint die kompakte Geokoordinate (`DD.dN,DDD.dE` ohne Vorzeichen dank Hemisphären-Suffix `N/S` und `E/W`, bzw. `UTC no-geo` bei `00 00 00`) vor dem Sonnen-/Mondsichel-SDF-Icon:
    ```text
    00:00:12 845ms 2.5GHz | 7912M H:12K | 60fps 310us WC | Wed 07:08 53.6N,10.0E   | HDA:ON COM1
    ```
  - Selbst im theoretischen Maximalfall (`99:59:59 60000ms 3.5GHz | 16384M H:99K | 99fps 999us WC | Wed 23:59 33.9S,151.2E   | HDA:0 COM1`) bleibt die Zeile innerhalb der 95 Zeichen, sodass rechts kein Feld abgeschnitten wird.

#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)
- Neue Diagnose-Befehle für `COM1`:
  - `nvram`: Zeigt die gelesenen Bytes/Status von `BootConfig`, `ChimeVolume`, `GeoPosition`, dekodierte Schätzdauer, aktuelle Bootdauer (roh & 5-ms-gerundet) und das Ergebnis der 2-Stufen-Update-Prüfung.
  - `clock`: Zeigt aktuelle CMOS-RTC-Zeit (UTC), dekodiertes H3-Zellzentrum (`lat`, `lng`) sowie berechneten Sonnenaufgang, Sonnenhöchststand und Sonnenuntergang in UTC.
  - `light`: Zeigt zusätzlich an, ob das Sonnenfenster aus der H3-Geokoordinate, dem `06:00–18:00 UTC`-Fallback oder einem manuellen Override stammt.

---

### 4.7 Build-Pipeline & Dokumentation (`Makefile`, `README.md`)

#### [MODIFY] [`Makefile`](../Makefile)
- `make test`, `make check` und `make clippy` erweitern um:
  - `ferrum-hal-nvram` im Read-Only-Profil (`--no-default-features`)
  - `ferrum-hal-nvram` im vollen Kernel-Profil (`--no-default-features --features "write,geo"`)
  - `ferrum-hal-clock`
- Da `.github/workflows/ci.yml` direkt `make test`, `make clippy` und `make esp-release` aufruft, bleibt die CI automatisch synchron.

#### [MODIFY] [`README.md`](../README.md)
- Neuer Abschnitt **„NVRAM-Konfiguration unter macOS“** mit:
  1. Übersicht der drei Variablen unter der Vendor-GUID `a4197816-64ad-4d16-b3aa-c177894e8021` (`BootConfig`, `ChimeVolume`, `GeoPosition`, zusammen 5 Bytes) und ihrer Bedeutung.
  2. **Beispiel 1 – ChimeSound AC/DC (`D.T.`, Chime 1), Lautstärke setzen & Ort Hamburg (H3 Res-6 encoded):**
     ```bash
     # Chime 1 (AC/DC - D.T.) auswählen (Bootdauer wird beim nächsten Start automatisch gelernt)
     sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:BootConfig=%40
     # Lautstärke auf Standard (64 / 127 = %40) bzw. kräftiger (96 / 127 = %60) setzen
     sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:ChimeVolume=%40
     # Standort Hamburg (H3 Resolution 6: 0861F15AD7FFFFFF -> 3 Bytes LE: 9D 0E 1C)
     sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:GeoPosition=%9d%0e%1c
     ```
  3. **Beispiel 2 – Chime beim Booten aus (`Chime 0`) & Ort Berlin (H3 Res-6 encoded):**
     ```bash
     # Kein Song beim Booten (Chime 0)
     sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:BootConfig=%00
     # Standort Berlin (H3 Resolution 6: 0861F1D48FFFFFFF -> 3 Bytes LE: 63 17 1C)
     sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:GeoPosition=%63%17%1c
     ```
  4. Ergänzende Referenztabelle (Hamburg `%9d%0e%1c`, Berlin `%63%17%1c`, München `%e8%87%1c`, Unbekannt `%00%00%00`), Hinweis zum temporären Muten via `ChimeVolume=%c0` (behält `Chime 1` bei), Tipp zum Erhalten bereits gelernter Timing-Bits beim Ändern des Chimes unter macOS, Auslesen per `nvram <GUID>:<Name>` und Zurücksetzen per `sudo nvram -d <GUID>:<Name>`.

---

## 5. Verifikationsplan

### 5.1 Automatisierte Host-Unit-Tests (`make test`)

1. **Spec-Conformance-Tests in `ferrum-hal-nvram` (alle Fälle aus [`docs/NVRAM_SPEC.md`](NVRAM_SPEC.md) §8.1–§8.4):**
   - **§8.1 BootConfig, Timing & 100-%-Progress-Clamping:** `encode_boot_time` für `0`, `1`, `100`, `10_000` (`46`), `60_000` (`63`), `90_000` (`63`), Monotonie über den gesamten Wertebereich; `decode_boot_time(0x40) == None`, `decode_boot_time(0x6E) ≈ 10_384.847 ms`; `update_boot_time` für Erstmessung (`0x40 -> Some(0x6E)`), 1 Schritt Abweichung (`None`), ±2 Schritte (`Some(0x70)` / `Some(0x6C)` unter Erhalt der Chime-Bits), `new_code == 0` (`None`); `with_chime` erhält Timing-Bits; `round_up_5ms` (`0->0`, `1->5`, `5->5`, `841->845`, `845->845`, `846->850`); `compute_boot_progress` liefert bei `elapsed_ms > target_ms` (z. B. `5_000 ms / 2_000 ms`) exakt `1.0` (`100 %`, niemals `> 1.0`).
   - **§8.2 Audio & Volume:** `with_mute`, `with_volume` (Mute-Bit bleibt erhalten), `should_play` & `should_play_available_asset` (inkl. Stummschaltung bei Reserve `Chime2`/`Chime3`), Monotonie & Headroom-Grenzen von `volume_to_gain_q15`, 1-Sekunden-Debounce in `VolumeDebouncer`.
   - **§8.3 GeoPosition (H3 Res-6):** Exakte Byte-Roundtrips für Hamburg (`[0x9D, 0x0E, 0x1C]` ↔ `0x0861_F15A_D7FF_FFFF`), Berlin (`[0x63, 0x17, 0x1C]` ↔ `0x0861_F1D4_8FFF_FFFF`) und München (`[0xE8, 0x87, 0x1C]` ↔ `0x0861_F8D4_4FFF_FFFF`) inkl. Zellzentrum-Koordinaten; `[0, 0, 0] -> Ok(None)`; `[0xFF, 0xFF, 0xFF] -> Err(OutOfRange)`; ungültige Pentagon-Kinderpfade -> `Err(InvalidH3Cell)`; falsche H3-Resolution -> `None`.
   - **§8.4 Mock-EFI-Persistenz, Bootloader-Isolation & Hex-Formatierung:** Verifiziert, dass `read_boot_settings()` im Bootloader ausschließlich `BootConfig` und `ChimeVolume` liest (`GeoPosition`-Abfragen `== 0`); Start mit fehlenden Variablen (`EFI_NOT_FOUND` → Defaults, 0 Writes, Log-Helfer liefern `"n/a"`); Start mit vorhandenen Variablen (Log-Helfer liefern `"0x6E"`, `"0x40"` bzw. im Kernel `"0x9D 0x0E 0x1C"`); Start mit korrupter Variablenlänge (→ Defaults + `Malformed`-Status → `"n/a"`, kein Boot-Abbruch); 0 Writes bei `|old_q - new_q| <= 1`, genau 1 Write bei Erstboot oder `>= 2` Stufen; simulierter `SetVariable`-Fehler (→ kein Retry-Loop, System läuft weiter).
2. **Astronomische Solar- & RTC-Tests in `ferrum-hal-clock`:**
   - BCD-/Binär- und 12h/24h-Dekodierung sowie Sakamoto-Wochentag.
   - Sonnenaufgang & Sonnenuntergang in UTC für Hamburg, Berlin und München zur Wintersonnenwende (z. B. 23.12.: Hamburg Sonnenaufgang ~`07:36 UTC`, Sonnenuntergang ~`15:02 UTC`) und Sommersonnenwende (21.06.: Hamburg Sonnenaufgang ~`02:50 UTC`, Sonnenuntergang ~`19:53 UTC`, Toleranz ±3 min gegenüber NOAA-Referenz).
   - Polarnacht & Polartag (z. B. Tromsø / Svalbard `69.65° N` bzw. `78.22° N` im Dezember → `PolarNight`, im Juni → `PolarDay`) sowie Datums-Wraparound bei Tokio (`139.69° E`) und San Francisco (`-122.42° W`).
   - RAM-Cache-Trefferprüfung (gleiches Datum + gleiche `GeoPosition` triggert keine Neuberechnung).
3. **Footer-Layout- & ABI-Tests (`ferrum-common`, `ferrum-kernel`):**
   - `BootInfo` ABI-v5 Layout-Check.
   - Längentest der formatierten Footer-Zeile (`<= 95` Zeichen für alle Extremwerte inkl. unbekannter und bekannter Geokoordinate).

Exakte Test- und Prüfkommandos:
```bash
make fmt
make check
make test
make clippy
make esp-release
```

### 5.2 QEMU/OVMF-Integrationstest (mit persistentem `OVMF_VARS.4m.fd`)

1. **Erststart mit frischem `OVMF_VARS.4m.fd`:**
   - Verifizieren über `-serial stdio` (`COM1`) und `<QEMU-...>-boot.log`, dass im Bootloader-Log `NVRAM BootConfig: n/a` und `NVRAM ChimeVolume: n/a` (ohne `GeoPosition`-Abfrage) sowie im Kernel-Log auf `COM1` `GeoPosition=n/a` ausgegeben wird, der Boot-Sound mit Default-Pegel spielt, die Bootdauer beim Einrasten des Panels auf `5 ms` gerundet im Footer angezeigt und genau **einmalig** (`old_q=0 -> new_q`) in `BootConfig` geschrieben wird (`ChimeVolume` und `GeoPosition` werden **nicht** geschrieben!).
2. **Zweitstart mit identischem `OVMF_VARS.4m.fd`:**
   - Verifizieren, dass `<QEMU-...>-boot.log` nun `NVRAM BootConfig: 0x..` hexadezimal ausgibt, während `ChimeVolume` weiterhin auf `n/a` steht, `ferrum-boot` den gespeicherten `BootTimeCode` für die Progressbar nutzt (stets auf max. `100 %` begrenzt), und der Kernel beim Ready-Milestone meldet: `skip (<2 steps)` (**0 NVRAM-Schreibzugriffe**).
3. **Test mit gesetzter `GeoPosition` (z. B. Hamburg `9D 0E 1C`) und `Chime 0` (`00`):**
   - Verifizieren, dass `<QEMU-...>-boot.log` `NVRAM BootConfig: 0x00` ausgibt, beim Boot kein Ton abgespielt wird, der Kernel `GeoPosition=0x9D 0x0E 0x1C` liest, im Footer `53.6N,10.0E` neben der UTC-Uhrzeit erscheint und `[RTC  ]` sowie `clock`/`nvram` auf `COM1` die korrekten Sonnenaufgangs- und Sonnenuntergangszeiten samt Tag/Nacht-Beleuchtung ausgeben.

### 5.3 Manuelle Verifikation auf echter MacBook-Hardware (offen für Nutzer-Test)

1. Unter macOS auf dem Zielgerät (**A1278**, später **A1425** / **A1502**) die Variablen gemäß [`README.md`](../README.md) per `sudo nvram` setzen (z. B. Hamburg + AC/DC-Chime bzw. Berlin + Chime aus).
2. Test-USB-Stick über `./scripts/update-usb-efi.sh` aktualisieren (internes macOS-Volume wird niemals beschrieben) und per `Alt`/Option-Taste booten.
3. Prüfen:
   - Hörbare Lautstärkeänderung bzw. Stummschaltung entsprechend `BootConfig` & `ChimeVolume`.
   - Korrekte Bootdauer-Anzeige (5-ms-Schritte) unten links neben der Uptime sowie H3-Geokoordinate, Sonnen-/Mond-Status und Sonnenaufgang/-untergang in der Forge-Glass-Konsole.
   - Nach Reboot nach macOS: Auslesen von `nvram a4197816-64ad-4d16-b3aa-c177894e8021:BootConfig` bestätigt, dass die oberen 2 Chime-Bits unverändert geblieben und die unteren 6 Bits mit dem gemessenen `BootTimeCode` belegt sind.
