# Audio- & Boot-Performance-Verlauf

Dieses Dokument hält reale Messwerte aus den `<timestamp>-boot.log`-Dateien auf dem FerrumOS-Test-USB-Stick fest, damit Fortschritte über Hardware- und Optimierungsschritte hinweg nachvollziehbar bleiben.

> **Hinweis zur Vergleichbarkeit:**
> - Bis einschließlich `v0.2.0` wurde `Pre-Render X ms / 2000 ms Audio` über die ersten `2.000 ms` gemessen.
> - Ab `v0.3.0` (Early-DMA-Start aus [audio-optimierung-plan.md](audio-optimierung-plan.md)) werden getrennt die HDA-Initialisierung (`Init X us`) und der erste Audio-Block (`Block0 Y us / 500 ms Audio` ab `BOOT_START_FRAME`) geloggt. Die Spalte *Normiert auf `2.000 ms`* ist bei `Block0` eine lineare `×4`-Hochrechnung und dient als Richtwert.

## 1. MacBook Pro A1278 (`MacBookPro9,2`, `i5-3210M @ 2.50 GHz`, `1280×800`, `CS4206`)

| Datum (UTC-Log) | Log-Datei | Stand | FP-Modus | TSC | Bootdauer-Ziel | HDA-Init | Audio-Messung | Normiert auf `2.000 ms` |
|---|---|---|---|---:|---:|---:|---|---:|
| 2026-12-19 | `20261219-133437-boot.log` | v0.2.0 (F#-Akkord) | Soft-FP | – | `10053 ms` | – | `2910 ms`, `LPIB=1028` | – |
| 2026-12-19 | `20261219-145428-boot.log` | v0.2.0 (F#-Akkord) | Soft-FP | `2494 MHz` | `10068 ms` | – | `2910 ms`, `LPIB=1460` | – |
| 2026-12-19 | `20261219-165249-boot.log` | v0.2.0 (D.T., Soft-FP) | Soft-FP | `2501 MHz` | `10865 ms` | – | `775 ms / 2000 ms` | `775 ms` |
| 2026-12-19 | `20261219-172234-boot.log` | v0.2.0 (D.T., Soft-FP) | Soft-FP | `2499 MHz` | `17845 ms` | – | `777 ms / 2000 ms` | `777 ms` |
| 2026-12-19 | `20261219-174504-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2499 MHz` | `17879 ms` | – | `41 ms / 2000 ms` | `41 ms` |
| 2026-12-20 | `20261220-074304-boot.log` | v0.3.0 (D.T., AVX + Opt.) | AVX | `2502 MHz` | `17880 ms` | `19.540 µs` | `Block0: 3.459 µs / 500 ms` | ~`13,8 ms` (×4) |

**Entwicklung auf dem A1278:**
- **Soft-FP → AVX (v0.2.0):** `775–777 ms` → `41 ms` (~**19× schneller**).
- **AVX (v0.2.0) → AVX + Optimierung (v0.3.0):** `41 ms` → ~`13,8 ms` hochgerechnet (~**3,0× schneller**, ca. **−66 %** Rechenzeit).
- **Gesamt (Soft-FP → v0.3.0):** ~**56× schneller**.
- **Time-to-first-sound (v0.3.0):** `19.540 µs + 3.459 µs = 22.999 µs` (~`23,0 ms`) bis DMA-Start.
- **Echtzeit-Reserve (v0.3.0):** `3,459 ms` für `500 ms` Audio ≈ **0,69 %** CPU-Last (~145× Echtzeit).

## 2. Weitere MacBook-Referenzen

| Modell | CPU / Grafik / Codec | Log-Datei | Stand | FP-Modus | TSC | Bootdauer-Ziel | Audio-Messung |
|---|---|---|---|---|---:|---:|---|
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `20261219-133843-boot.log` | v0.2.0 (F#-Akkord) | Soft-FP | – | `10000 ms` | `2910 ms`, `LPIB=1472` |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `20261219-165721-boot.log` | v0.2.0 (D.T., Soft-FP) | Soft-FP | `3001 MHz` | `14094 ms` | `620 ms / 2000 ms` |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `20261219-174527-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2999 MHz` | `51787 ms` | `33 ms / 2000 ms` |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `20261219-174201-boot.log` | v0.2.0 (D.T., AVX) | AVX | `3022 MHz` | `22160 ms` | `30 ms / 2000 ms` |
| A1502 (`MacBookPro11,1`) | `i5-4288U @ 2.60 GHz`, `2560×1600`, `CS4208` | `20261219-180059-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2600 MHz` | `10000 ms` | `41 ms / 2000 ms` |
| `MacBookPro14,1` | `i5-7360U @ 2.30 GHz`, `2880×1800`, `CS8409` | `20261219-180159-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2304 MHz` | `10000 ms` | `26 ms / 2000 ms` |

## 3. QEMU/OVMF-KVM (Entwicklungsumgebung)

| Datum | Log-Datei | Stand | FP-Modus | TSC | HDA-Init | Audio-Messung |
|---|---|---|---|---:|---:|---|
| 2026-12-20 | `20261220-073935-boot.log` | v0.3.0 (D.T., AVX + Opt.) | AVX | `2100 MHz` | `18.307 µs` | `Block0: 3.173 µs / 500 ms` |

## 4. Noch offen
- `v0.3.0`-Messwerte für **A1425** (`MacBookPro10,2`), **A1502** (`MacBookPro11,1` / `12,1`) und `MacBookPro14,1` fehlen noch.
- Direkte Messung der gesamten `2.000 ms`-Zeit auf A1278 (derzeit nur `Block0` über `500 ms` geloggt; dichtere Passagen können von der `×4`-Hochrechnung abweichen).
