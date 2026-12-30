# M5 – Phase 3: Lokale Uhrzeit & Sommer-/Winterzeit (`DST`) aus `CMOS RTC` + `GeoPosition`

**Master-Plan:** [`docs/planning/M5.md`](planning/M5.md) · **Vorherige Phase:**
[`docs/M5-phase-2-console-heap.md`](M5-phase-2-console-heap.md) ·
**Nächste Phase:** [`docs/M5-phase-4-acpi-reclaim.md`](M5-phase-4-acpi-reclaim.md) **Ziel-Release:** `v0.6.0`
· **Voraussetzungen:** Phase 2
abgeschlossen (`shell_cmd.rs` auf `String`)

---

## 1. Zielsetzung & Motivation

`ferrum-hal-clock` liest bereits die Hardware-Echtzeituhr (`CMOS RTC` über Ports `0x70`/`0x71` in `UTC`) und
berechnet mithilfe der
3-Byte-NVRAM-Variable `GeoPosition` (H3 Resolution 6, vgl. [`docs/spec/NVRAM_SPEC.md`](../spec/NVRAM_SPEC.md)) den
astronomischen Sonnenauf- und -untergang
(`SolarDayState`) für das Tag-/Nacht-`LightingRig`.

Im `10-Hz`-Telemetrie-Footer
([`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs)) wurde bislang jedoch immer
die rohe
**UTC-Stunde** ausgegeben – selbst wenn `GeoPosition` z. B. auf Hamburg (`[0x9C, 0x0E, 0x1C]`), Berlin
(`[0x62, 0x17, 0x1C]`) oder München
(`[0xE7, 0x87, 0x1C]`) gesetzt ist.

Phase 3 ergänzt in `ferrum-hal-clock` eine komplett eigenständige, dateisystemfreie `#![no_std]`-Zeitzonen-
und Sommer-/Winterzeit-Engine (`tz.rs`),
integriert sie in den HUD-Footer sowie die `COM1`-Shell (`date`/`tz`) und benötigt **keinerlei ABI-Änderung**
an `BootInfo`
(`FERRUM_BOOT_ABI_VERSION = 7` bleibt unverändert).

---

## 2. Design-Entscheidungen & Invarianten

> [!IMPORTANT]
> **Warum koordinatenbasierte `#![no_std]`-Regelauflösung statt ESP-Datei?**
> - FerrumOS besitzt vor Sprint 9 noch keinen FAT-Dateisystemtreiber im Kernel, und ein zusätzlicher ESP-Blob
>   im Bootloader würde eine unnötige
>   `BootInfo`-ABI-Erhöhung auf Version 8 samt Memory-Exclusion erfordern.
> - Aus dem bereits im Kernel vorhandenen H3-Res-6-Zellzentrum `(lat_deg, lng_deg)` lassen sich die
>   Haupt-Zeitzonen und gesetzlichen DST-Regeln
>   (insbesondere EU/EWR `WET`/`CET`/`EET`, Nordamerika `EST`..`PST` sowie wichtige feste Zonen wie `JST`,
>   `CST/China`, `IST/Indien`, `AEST`) in **< 4
>   KiB reinem Rust-Code** deterministisch, `O(1)` und ohne jede Heap-Allokation bestimmen – mit lückenlosem
>   nautischem Längengrad-Fallback (`UTC±HH`)
>   für jeden anderen Punkt der Erde!

> [!NOTE]
> **Trennung zwischen astronomischer UTC-Berechnung und lokaler Anzeige:**
> - `SolarRamCache::get_or_compute` und `select_lighting_rig` arbeiten intern **weiterhin strikt mit `rtc_now`
>   in UTC**, da `SolarDayState`
>   (`sunrise_utc_min`, `sunset_utc_min`) in UTC-Minuten definiert ist.
> - Nur bei fehlender `GeoPosition` (`solar_state == None`) oder für die menschenlesbare Anzeige im Footer und
>   im `date`-Befehl wird `LocalDateTime`
>   genutzt.

---

## 3. Datenfluss

```mermaid
flowchart LR
    RTC["CmosRtc::read_utc()\n(Ports 0x70/0x71 -> UtcDateTime)"] --> SOLAR["SolarRamCache (UTC)\nLightingRig Sun / Night"]
    GEO["NVRAM GeoPosition (3 B)\nH3 Res 6 -> (lat_deg, lng_deg)"] --> SOLAR
    RTC --> TZ["ferrum_hal_clock::tz::resolve_local_time\n(EU / US / Feste Zonen / Lng-Fallback)"]
    GEO --> TZ
    TZ --> FOOTER["10-Hz-Footer (0 Alloc)\n'Wed 22:54 CET 53.6N,10.0E'"]
    TZ --> SHELL["COM1-Shell: 'date' / 'tz'\nUTC, Lokalzeit, Offset, DST & Sunrise/Sunset"]
```

---

## 4. Detaillierte Änderungen nach Komponenten

### 4.1 Zeitzonen- & DST-Arithmetik in `ferrum-hal-clock`

#### [NEW] `crates/hal-clock/src/tz.rs`
1. **Kalender- & Offset-Arithmetik (`const fn`, schaltjahresfest):**
   - `pub const fn is_leap_year(year: u16)-> bool`: `(year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)`
   - `pub const fn days_in_month(year: u16, month: u8)-> u8`
   - `pub const fn last_sunday_of_month(year: u16, month: u8)-> u8`: Nutzt
     `calc_weekday(year, month, last_day)` aus
     [`cmos.rs`](../crates/hal-clock/src/cmos.rs), liefert `last_day - weekday`.
   - `pub const fn nth_sunday_of_month(year: u16, month: u8, nth: u8)-> u8`: Für US/CA-Sommerzeit (2. Sonntag
     im März, 1. Sonntag im November).
   - `pub const fn apply_utc_offset(utc: UtcDateTime, offset_minutes: i16)-> UtcDateTime`:
     - Verschiebt `(year, month, day, hour, minute, second)` exakt um `offset_minutes` (`-720..=+840`),
       behandelt Tag-, Monats- und Jahresüberträge
       vorwärts wie rückwärts (z. B. `31.12. 23:30 UTC` + `60 min` → `01.01. (year+1) 00:30`) und berechnet
       `weekday = calc_weekday(y, m, d)` neu.

2. **Gesetzliche DST-Prüffunktionen (`const fn`):**
   - **EU-Sommerzeit (`is_eu_dst(utc: UtcDateTime)-> bool`):**
     - Einheitliche EU-Regel (alle Zonen schalten gleichzeitig um **`01:00 UTC`** um!):
     - Monate `4..=9`: `true`; Monate `1..=2` und `11..=12`: `false`.
     - März (`month == 3`): aktiv ab `(day > last_sun) || (day == last_sun && utc.hour >= 1)`.
     - Oktober (`month == 10`): aktiv solange `(day < last_sun) || (day == last_sun && utc.hour < 1)`.
   - **Nordamerika-Sommerzeit (`is_us_dst(utc: UtcDateTime, std_offset_hours: i8)-> bool`):**
     - Start: 2. Sonntag im März um `02:00` lokaler Standardzeit (`(2 - std_offset_hours) as u8` Uhr UTC).
     - Ende: 1. Sonntag im November um `02:00` lokaler Sommerzeit (`(2 - (std_offset_hours + 1)) as u8` Uhr
       UTC).

3. **Zonen-Klassifikation & Ergebnis-Typ:**
   ```rust
   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub enum DstRule {
       None,
       Eu,
       NorthAmerica,
   }

   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub struct LocalDateTime {
       pub local: UtcDateTime,
       pub utc_offset_minutes: i16,
       pub is_dst: bool,
       pub tz_abbr: &'static str,
       pub rule: DstRule,
   }

   pub fn resolve_local_time(utc: UtcDateTime, coord: Option<(f64, f64)>) -> LocalDateTime
   ```
   - **`coord == None`:** `utc`, `0 min`, `is_dst = false`, `"UTC"`, `DstRule::None`.
   - **Europa & Nordatlantik (`lat 35.0..=72.0`, `lng -25.0..=40.0`):**
     - Island (`lat >= 63.0 && lng < -12.0`): `"GMT"` (`0 min`, kein DST).
     - UK / Irland / Portugal / Kanaren (`lng < -5.5` oder
       `(lat >= 50.0 && lat <= 61.0 && lng < 1.8 && !(lat < 51.1 && lng > 1.3))` mit sauberer
       Bounding-Box für GB/IE/PT vs. FR/BENELUX): `WET` (`+0`) / `WEST` (`+60`), `DstRule::Eu`.
     - **Mitteleuropa (`lng -5.5..=20.0`, sowie Norwegen/Schweden bis `lng <= 24.5` bei `lat >= 55.0` — deckt
       komplett
       DE/AT/CH/FR/ES/IT/BENELUX/PL/DK/SE/NO inkl. Hamburg, Berlin, München ab):** **`CET` (`+60 min`) /
       `CEST` (`+120 min`)**, `DstRule::Eu`.
     - Osteuropa (`lng > 20.0..=31.5`, FI/Baltikum/RO/GR/BG/UA): `EET` (`+120 min`) / `EEST` (`+180 min`),
       `DstRule::Eu`.
     - Türkei / Westrussland (`lng > 31.5..=40.0`): `"UTC+3"` (`+180 min`, kein DST).
   - **Nordamerika (`lat 24.0..=72.0`, `lng -130.0..=-52.0`):**
     - Längengrad-Bänder für `EST/EDT` (`-5/-4`), `CST/CDT` (`-6/-5`), `MST/MDT` (`-7/-6`), `PST/PDT`
       (`-8/-7`) mit `DstRule::NorthAmerica`.
   - **Wichtige feste Zonen (ohne DST):**
     - Indien (`lat 6.0..=36.0`, `lng 68.0..=97.5`): `"IST"` (`+330 min`, `UTC+5:30`!).
     - China (`lat 18.0..=53.5`, `lng 73.5..=135.0`, außerhalb Indiens): `"CST"` (`+480 min`).
     - Japan (`lat 24.0..=46.0`, `lng 129.0..=146.0`): `"JST"` (`+540 min`).
   - **Globaler Fallback:** `let h = ((lng / 15.0).round() as i16).clamp(-12, 14);` → statisches
     `&'static str`-Lookup `"UTC-12"`.. `"UTC"`..
     `"UTC+14"`, `offset = h * 60`.

#### [MODIFY] [`crates/hal-clock/src/lib.rs`](../crates/hal-clock/src/lib.rs)
- Exportiert `pub mod tz;` sowie
  `pub use tz::{apply_utc_offset, is_eu_dst, resolve_local_time, DstRule, LocalDateTime};` und einen Helfer
  `format_hhmm_local(utc_minutes: u16, offset_minutes: i16)-> [u8; 5]` zur lokalen Darstellung von Sonnenauf-
  und -untergang in der Shell.

---

### 4.2 Integration in HUD-Footer & `COM1`-Shell

#### [MODIFY] [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs)
- Erweitert `FooterTelemetry` um `pub tz_abbr: &'static str` (und benennt die Anzeigefelder sprechend in
  `local_weekday`, `local_hour`, `local_min`
  um):
  - Wenn `geo_coord.is_some()`: zeigt z. B. `Wed 23:40 CET 53.6N,10.0E` (bzw. `CEST` im Sommer).
  - Wenn `geo_coord.is_none()`: `fmt_compact_geo` gibt leer zurück bzw. die Zeile zeigt kompakt
    `Wed 22:40 UTC` (vermeidet doppeltes `"UTC UTC"`!).
- Bleibt zu **100 % `0`-Alloc** auf dem Stack (`FooterBuf`).

#### [MODIFY] [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)
#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)
- Im 1-Hz-RTC-Update-Block von `main.rs` wird
  `let local_now = resolve_local_time(rtc_now, geo_info.coord.map(|c| (c.lat_deg, c.lng_deg)));` berechnet
  (`~20 ns`, nur 1× pro Sekunde!) und an `FooterTelemetry` sowie `execute_command` übergeben.
- Neuer Shell-Befehl **`date`** (Alias **`tz`** / **`clock`**) in `shell_cmd.rs` (und Ergänzung in `help`):
  - Zeigt:
    - `UTC      : 2026-12-23 Wed 21:54:30 UTC`
    - `Local    : 2026-12-23 Wed 22:54:30 CET (UTC+01:00, DST=off, rule=EU)`
    - `Geo (H3): 53.57N, 10.01E (raw=9C 0E 1C)` (oder `n/a -> UTC fallback`)
    - `Solar    : sunrise 08:35 CET (07:35 UTC) | sunset 16:04 CET (15:04 UTC) | mode=NIGHT`

---

## 5. Verifikationsplan für Phase 3

1. **Unit-Tests in `ferrum-hal-clock` (`cargo test -p ferrum-hal-clock`):**
   - `hamburg_berlin_munich_winter_is_cet_and_summer_is_cest`: Prüft mit den echten H3-Zentren für Hamburg
     (`53.55, 9.99`), Berlin (`52.52, 13.40`)
     und München (`48.14, 11.58`) Winter (`+60`, `"CET"`) und Sommer (`+120`, `"CEST"`).
   - `eu_dst_exact_boundary_transitions_2026`:
     - Letzter Sonntag im März 2026 (`29.03.2026`): `00:59:59 UTC` → `01:59:59 CET`, `01:00:00 UTC` →
       `03:00:00 CEST`.
     - Letzter Sonntag im Oktober 2026 (`25.10.2026`): `00:59:59 UTC` → `02:59:59 CEST`, `01:00:00 UTC` →
       `02:00:00 CET`.
   - `date_rollover_across_midnight_month_and_leap_year`: Prüft Vorwärts- (`31.12.2026 23:30 UTC` + `CET` →
     `01.01.2027 00:30 Thu`) und
     Rückwärts-Übertrag (`01.03.2024 02:00 UTC` in `EST -300 min` → `29.02.2024 21:00` Schaltjahr!).
   - `missing_geo_falls_back_to_utc` & `india_half_hour_offset_ist`: Prüft `None` → `"UTC"` und Mumbai
     (`19.07, 72.88`) → `"IST"` (`+330 min`).
2. **Workspace-Checks & QEMU-Prüfung:**
   - `make check && make test && make clippy`
   - In QEMU über `COM1` `date` aufrufen (ohne NVRAM-Geo → `UTC`, sowie nach Setzen von `geo` falls Befehl
     vorhanden bzw. mit gesetzter NVRAM-Variable
     → `CET`/`CEST`) und per `screendump` prüfen, dass das Sonnen-/Mond-Icon im Footer weiterhin exakt in der
     3-Zeichen-Lücke sitzt (wichtig, da sich
     die `prefix`-Länge um das TZ-Kürzel ändert — `prefix` enthält das TZ-Kürzel, sodass
     `prefix.as_str().len()` die Icon-Position automatisch exakt
     mitverschiebt!).
