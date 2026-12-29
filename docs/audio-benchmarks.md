# Audio- & Boot-Performance-Verlauf

Dieses Dokument hält reale Messwerte aus den `<timestamp>-boot.log`-Dateien auf dem ϜerrumΩΣ-Test-USB-Stick
fest, damit Fortschritte über Hardware- und Optimierungsschritte hinweg nachvollziehbar bleiben.

> **Hinweis zur Vergleichbarkeit:**
> - Bis einschließlich `v0.2.0` wurde `Pre-Render X ms / 2000 ms Audio` über die ersten `2.000 ms` gemessen.
> - Ab `v0.3.0` (Early-DMA-Start) werden getrennt die HDA-Initialisierung (`Init X us`) und der erste
>   Audio-Block (`Block0 Y us / 500 ms Audio` ab `BOOT_START_FRAME`) geloggt. Die Spalte *Normiert auf
>   `2.000 ms`* ist bei `Block0` eine lineare `×4`-Hochrechnung und dient als Richtwert.

## 1. MacBook Pro A1278 (`MacBookPro9,2`, `i5-3210M @ 2.50 GHz`, `1280×800`, `CS4206`)

| Datum (UTC-Log) | Log-Datei | Stand | FP-Modus | TSC | Bootdauer-Ziel | HDA-Init | Audio-Messung | Normiert auf `2.000 ms` |
|---|---|---|---|---:|---:|---:|---|---:|
| 2026-12-19 | `20261219-133437-boot.log` | v0.2.0 (F#-Akkord) | Soft-FP | – | `10053 ms` | – | `2910 ms`, `LPIB=1028` | – |
| 2026-12-19 | `20261219-145428-boot.log` | v0.2.0 (F#-Akkord) | Soft-FP | `2494 MHz` | `10068 ms` | – | `2910 ms`, `LPIB=1460` | – |
| 2026-12-19 | `20261219-165249-boot.log` | v0.2.0 (D.T., Soft-FP) | Soft-FP | `2501 MHz` | `10865 ms` | – | `775 ms / 2000 ms` | `775 ms` |
| 2026-12-19 | `20261219-172234-boot.log` | v0.2.0 (D.T., Soft-FP) | Soft-FP | `2499 MHz` | `17845 ms` | – | `777 ms / 2000 ms` | `777 ms` |
| 2026-12-19 | `20261219-174504-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2499 MHz` | `17879 ms` | – | `41 ms / 2000 ms` | `41 ms` |
| 2026-12-20 | `20261220-074304-boot.log` | v0.3.0 (D.T., AVX + Opt.) | AVX | `2502 MHz` | `17880 ms` | `19.540 µs` | `Block0: 3.459 µs / 500 ms` | ~`13,8 ms` (×4) |
| 2026-12-20 | `A1278-20261220-131747-boot.log` | v0.3.0 (HAL + `EFI_PCI_IO_PROTOCOL`, **1/3 Vol.**) | AVX | `2557 MHz` | `17880 ms` | `19.928 µs` | `Block0: 3.422 µs / 500 ms` (`LPIB_2ms=24`) | ~`13,7 ms` (×4) |
| 2026-12-20 | `A1278-20261220-133040-boot.log` | v0.3.0 (Grafik-Opt. + MTRR-Check) | AVX | `2555 MHz` | `17890 ms` | `19.856 µs` | `Block0: 3.364 µs / 500 ms` (`LPIB_2ms=28`) | ~`13,5 ms` (×4) |
| 2026-12-23 | `A1278-20261223-054732-boot.log` | v0.4.27+e059eac (M4, noch Alt-NVRAM) | AVX | `2496 MHz` | `17962 ms` | `20.351 µs` | `Block0: 3.450 µs / 500 ms` (`LPIB_2ms=32`, `splash_init_ms=959 ms`) | ~`13,8 ms` (×4) |
| 2026-12-23 | `A1278-20261223-075531-boot.log` | v0.4.29+f269e0a (M4 `PAT-WC`, 5-B-NVRAM) | AVX | `2549 MHz` | `3500 ms` *(Default, `n/a`)* | `20.132 µs` | `Block0: 3.434 µs / 500 ms` (`LPIB_2ms=20`, `splash_init_ms=939 ms`) | ~`13,7 ms` (×4) |
| 2026-12-23 | `A1278-20261223-100127-boot.log` | v0.4.31+3c0b004 (FPS-/Boot-Opt. + `QueryVariableInfo`) | AVX | `2568 MHz` | `3500 ms` *(Default, `n/a`)* | `19.998 µs` | `Block0: 3.381 µs / 500 ms` (`LPIB_2ms=24`, **`splash_init_ms=429 ms`**) | ~`13,5 ms` (×4) |
| 2026-12-26 | `A1278-20261226-135615-boot.log` | v0.6.66+8fdf3f1 (M6 TechDebt: `RWX=0`, `MSI-X`, `FRLZ4K v1`) | AVX | `2550 MHz` | `3500 ms` *(Default, `n/a`)* | `20.763 µs` | `Block0: 4.103 µs / 500 ms` (`LPIB_2ms=20`, `splash_init_ms=558 ms`, `lz4=8.711 µs`) | ~`16,4 ms` (×4) |
| 2026-12-27 | `A1278-20261227-114822-boot.log` | v0.8.78+7caf4d3 (M8 Storage, `FRLZ4K v1`) | AVX | `2542 MHz` | `3500 ms` *(Default, `n/a`)* | `20.512 µs` | `Block0: 4.016 µs / 500 ms` (`LPIB_2ms=20`, `splash_init_ms=559 ms`, `lz4=11.095 µs`) | ~`16,1 ms` (×4) |
| 2026-12-28 | `A1278-20261228-090145-boot.log` | v0.10.116+0115136 (M10 Single-Pass-Splash, `CR3<4G`) | AVX | `2552 MHz` | `3500 ms` *(Default, `n/a`)* | `20.807 µs` | `Block0: 4.088 µs / 500 ms` (`LPIB_2ms=24`, **`splash_init_ms=173 ms`**, `lz4=16.670 µs`) | ~`16,4 ms` (×4) |
| 2026-12-29 | `A1278-20261229-095625-boot.log` | **v0.11.155+b0f1689** (`v0.11.1` Release, **`FRLZ4K v2` Ed25519**) | AVX | `2548 MHz` | `3500 ms` *(Default, `n/a`)* | `20.841 µs` | `Block0: 4.120 µs / 500 ms` (`LPIB_2ms=24`, `splash_init_ms=186 ms`, **`ed25519+lz4=18.553 µs`**) | ~`16,5 ms` (×4) |

**Entwicklung auf dem A1278:**
- **Soft-FP → AVX (v0.2.0):** `775–777 ms` → `41 ms` (~**19× schneller**).
- **AVX (v0.2.0) → AVX + Optimierung (v0.3.0):** `41 ms` → ~`13,8 ms` hochgerechnet (~**3,0× schneller**, ca.
  **−66 %** Rechenzeit).
- **Gesamt (Soft-FP → v0.3.0):** ~**56× schneller**.
- **Time-to-first-sound (v0.3.0):** `19.540 µs + 3.459 µs = 22.999 µs` (~`23,0 ms`) bis DMA-Start.
- **Echtzeit-Reserve (v0.3.0):** `3,459 ms` für `500 ms` Audio ≈ **0,69 %** CPU-Last (~145× Echtzeit).

## 2. Weitere MacBook-Referenzen

| Modell | CPU / Grafik / Codec | Log-Datei | Stand | FP-Modus | TSC | Bootdauer-Ziel | Audio-Messung |
|---|---|---|---|---|---:|---:|---|
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `20261219-133843-boot.log` | v0.2.0 (F#-Akkord) | Soft-FP | – | `10000 ms` | `2910 ms`, `LPIB=1472` |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `20261219-165721-boot.log` | v0.2.0 (D.T., Soft-FP) | Soft-FP | `3001 MHz` | `14094 ms` | `620 ms / 2000 ms` |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `20261219-174527-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2999 MHz` | `51787 ms` | `33 ms / 2000 ms` |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261220-132113-boot.log` | v0.3.0 (HAL + `EFI_PCI_IO_PROTOCOL`, **1/3 Vol.**) | AVX | `3056 MHz` | `51816 ms` | `Init 19.289 µs`, `Block0: 2.756 µs / 500 ms` (`LPIB_2ms=24`, ~`11,0 ms` ×4) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261220-133204-boot.log` | v0.3.0 (Grafik-Opt. + MTRR-Check) | AVX | `3055 MHz` | `51891 ms` | `Init 19.395 µs`, `Block0: 2.752 µs / 500 ms` (`LPIB_2ms=24`, ~`11,0 ms` ×4) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261223-054934-boot.log` | v0.4.27+e059eac (M4, noch Alt-NVRAM) | AVX | `3055 MHz` | `51891 ms` | `Init 19.360 µs`, `Block0: 2.745 µs / 500 ms` (`LPIB_2ms=24`, `splash_init_ms=1.497 ms`) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261223-075122-boot.log` | v0.4.29+f269e0a (M4 `PAT-WC`, 5-B-NVRAM) | AVX | `3046 MHz` | `3500 ms` *(`BootConfig=0x40`)* | `Init 19.411 µs`, `Block0: 2.772 µs / 500 ms` (`LPIB_2ms=20`, `splash_init_ms=1.499 ms`) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261223-100322-boot.log` | v0.4.31+3c0b004 (FPS-/Boot-Opt. + `QueryVariableInfo`) | AVX | `3001 MHz` | `3500 ms` *(`BootConfig=0x40`)* | `Init 19.353 µs`, `Block0: 2.843 µs / 500 ms` (`LPIB_2ms=24`, **`splash_init_ms=1.181 ms`**) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261226-135514-boot.log` | v0.6.66+8fdf3f1 (M6 TechDebt: `RWX=0`, `MSI-X`, `FRLZ4K v1`) | AVX | `3050 MHz` | `3500 ms` *(`BootConfig=0x40`)* | `Init 19.674 µs`, `Block0: 3.271 µs / 500 ms` (`LPIB_2ms=24`, `splash_init_ms=1.523 ms`, `lz4=7.027 µs`) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261227-115325-boot.log` | v0.8.78+7caf4d3 (M8 Storage, `FRLZ4K v1`) | AVX | `3051 MHz` | `3500 ms` *(`BootConfig=0x40`)* | `Init 19.829 µs`, `Block0: 3.266 µs / 500 ms` (`LPIB_2ms=20`, `splash_init_ms=1.525 ms`, `lz4=8.943 µs`) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261228-085958-boot.log` | v0.10.116+0115136 (M10 Single-Pass-Splash, `CR3<4G`) | AVX | `3064 MHz` | `3500 ms` *(`BootConfig=0x40`)* | `Init 19.678 µs`, `Block0: 3.344 µs / 500 ms` (`LPIB_2ms=20`, **`splash_init_ms=385 ms`**, `lz4=13.472 µs`) |
| A1425 (`MacBookPro10,2`) | `i7-3540M @ 3.00 GHz`, `2560×1600`, `CS4206` | `A1425-20261229-100304-boot.log` | **v0.11.155+b0f1689** (`v0.11.1` Release, **`FRLZ4K v2` Ed25519**) | AVX | `3052 MHz` | `3500 ms` *(`BootConfig=0x40`, `Vol=0x40`)* | `Init 19.710 µs`, `Block0: 3.369 µs / 500 ms` (`LPIB_2ms=20`, `splash_init_ms=387 ms`, **`ed25519+lz4=15.017 µs`**) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `20261219-174201-boot.log` | v0.2.0 (D.T., AVX) | AVX | `3022 MHz` | `22160 ms` | `30 ms / 2000 ms` |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `20261220-103416-boot.log` | v0.3.0 (HAL, IC-Fallback, stumm) | AVX | `2940 MHz` | `22256 ms` | `Init 200.688 µs`, `Block0: 2.457 µs / 500 ms` (`LPIB_2ms=0`) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `20261220-130150-boot.log` | v0.3.0 (HAL + `EFI_PCI_IO_PROTOCOL`, **Ton OK**) | AVX | `2954 MHz` | `22256 ms` | `Init 33.833 µs`, `Block0: 2.426 µs / 500 ms` (`LPIB_2ms=20`, ~`9,7 ms` ×4) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261220-131750-boot.log` | v0.3.0 (HAL + `EFI_PCI_IO_PROTOCOL`, **1/3 Vol.**) | AVX | `2956 MHz` | `22263 ms` | `Init 31.776 µs`, `Block0: 2.412 µs / 500 ms` (`LPIB_2ms=20`, ~`9,6 ms` ×4) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261220-133240-boot.log` | v0.3.0 (Grafik-Opt. + MTRR-Check) | AVX | `2962 MHz` | `22270 ms` | `Init 33.325 µs`, `Block0: 2.382 µs / 500 ms` (`LPIB_2ms=28`, ~`9,5 ms` ×4) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261223-054819-boot.log` | v0.4.27+e059eac (M4, noch Alt-NVRAM) | AVX | `2965 MHz` | `11165 ms` | `Init 33.000 µs`, `Block0: 3.866 µs / 500 ms` (`LPIB_2ms=24`, `splash_init_ms=803 ms`) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261223-075433-boot.log` | v0.4.29+f269e0a (M4 `PAT-WC`, **`BootConfig=0x63`**) | AVX | `2961 MHz` | **`3338 ms`** | `Init 34.576 µs`, `Block0: 2.422 µs / 500 ms` (`LPIB_2ms=24`, `splash_init_ms=804 ms`) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261223-100423-boot.log` | v0.4.31+3c0b004 (FPS-/Boot-Opt. + `QueryVariableInfo`) | AVX | `2965 MHz` | **`3338 ms`** | `Init 31.742 µs`, `Block0: 2.476 µs / 500 ms` (`LPIB_2ms=24`, **`splash_init_ms=622 ms`**) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261226-135701-boot.log` | v0.6.66+8fdf3f1 (M6 TechDebt: `RWX=0`, `MSI-X`, `FRLZ4K v1`) | AVX | `2964 MHz` | `4103 ms` *(`BootConfig=0x65`)* | `Init 32.980 µs`, `Block0: 3.032 µs / 500 ms` (`LPIB_2ms=28`, `splash_init_ms=1.046 ms`, `lz4=7.762 µs`) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261227-115958-boot.log` | v0.8.78+7caf4d3 (M8 Storage, `FRLZ4K v1`) | AVX | `2960 MHz` | `3011 ms` *(`BootConfig=0x62`)* | `Init 32.096 µs`, `Block0: 3.028 µs / 500 ms` (`LPIB_2ms=24`, `splash_init_ms=1.061 ms`, `lz4=9.678 µs`) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261228-093804-boot.log` | v0.10.116+0115136 (M10 Single-Pass-Splash, `hw_dump` cached) | AVX | `2941 MHz` | `4103 ms` *(`BootConfig=0x65`)* | `Init 32.416 µs`, `Block0: 3.127 µs / 500 ms` (`LPIB_2ms=20`, **`splash_init_ms=271 ms`**, `lz4=14.598 µs`) |
| A1502 (`MacBookPro12,1`) | `i5-5287U @ 2.90 GHz`, `2560×1600`, `CS4208` | `A1502-20261229-095916-boot.log` | **v0.11.155+b0f1689** (`v0.11.1` Release, **`FRLZ4K v2` Ed25519**) | AVX | `2962 MHz` | `4103 ms` *(`BootConfig=0x65`)* | `Init 32.300 µs`, `Block0: 3.101 µs / 500 ms` (`LPIB_2ms=28`, `splash_init_ms=281 ms`, **`ed25519+lz4=16.150 µs`**) |
| A1181 (`MacBook5,2`) | `Core2 Duo P7350 @ 2.00 GHz`, `1280×800`, `ALC885` (`MCP79`) | `A1181-20261226-135631-boot.log` | v0.6.66+8fdf3f1 (M6 TechDebt: `RWX=0`, `IOAPIC_LOCK`, `FRLZ4K v1`) | SSE2 | `2215 MHz` | `2716 ms` *(`BootConfig=0x61`)* | `Init 26.118 µs`, `Block0: 7.184 µs / 500 ms` (`LPIB_2ms=20`, `splash_init_ms=1.015 ms`, `lz4=11.365 µs`) |
| A1181 (`MacBook5,2`) | `Core2 Duo P7350 @ 2.00 GHz`, `1280×800`, `ALC885` (`MCP79`) | `A1181-20261227-120505-boot.log` | v0.8.78+7caf4d3 (M8 Storage, `FRLZ4K v1`) | SSE2 | `2209 MHz` | `3701 ms` *(`BootConfig=0x64`)* | `Init 26.098 µs`, `Block0: 7.266 µs / 500 ms` (`LPIB_2ms=16`, `splash_init_ms=1.012 ms`, `lz4=14.588 µs`) |
| A1181 (`MacBook5,2`) | `Core2 Duo P7350 @ 2.00 GHz`, `1280×800`, `ALC885` (`MCP79`) | `A1181-20261228-094646-boot.log` | v0.10.116+0115136 (M10 Single-Pass-Splash, `hw_dump` cached) | SSE2 | `2227 MHz` | `60000 ms` *(`BootConfig=0x7F`, Doppel-Flush-Stall behoben in `24c35f7`)* | `Init 25.830 µs`, `Block0: 7.207 µs / 500 ms` (`LPIB_2ms=16`, **`splash_init_ms=324 ms`**, `lz4=21.848 µs`) |
| A1181 (`MacBook5,2`) | `Core2 Duo P7350 @ 2.00 GHz`, `1280×800`, `ALC885` (`MCP79`) | `A1181-20261229-100812-boot.log` | **v0.11.155+b0f1689** (`v0.11.1` Release, **`FRLZ4K v2` Ed25519**) | SSE2 | `2233 MHz` | `6873 ms` *(`BootConfig=0x6A`)* | `Init 26.294 µs`, `Block0: 7.402 µs / 500 ms` (`LPIB_2ms=24`, `splash_init_ms=364 ms`, **`ed25519+lz4=24.389 µs`**) |
| A1502 (`MacBookPro11,1`) | `i5-4288U @ 2.60 GHz`, `2560×1600`, `CS4208` | `20261219-180059-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2600 MHz` | `10000 ms` | `41 ms / 2000 ms` |
| `MacBookPro14,1` | `i5-7360U @ 2.30 GHz`, `2880×1800`, `CS8409` | `20261219-180159-boot.log` | v0.2.0 (D.T., AVX) | AVX | `2304 MHz` | `10000 ms` | `26 ms / 2000 ms` |

## 3. QEMU/OVMF-KVM (Entwicklungsumgebung)

| Datum | Log-Datei | Stand | FP-Modus | TSC | HDA-Init | Audio-Messung |
|---|---|---|---|---:|---:|---|
| 2026-12-20 | `20261220-073935-boot.log` | v0.3.0 (D.T., AVX + Opt.) | AVX | `2100 MHz` | `18.307 µs` | `Block0: 3.173 µs / 500 ms` |
| 2026-12-20 | `QEMU-20261220-130645-boot.log` | v0.3.0 (HAL + `EFI_PCI_IO_PROTOCOL`, **1/3 Vol.**) | AVX | `2098 MHz` | `20.400 µs` | `Block0: 3.562 µs / 500 ms` (`LPIB_2ms=196`) |
| 2026-12-20 | `QEMU-20261220-132739-boot.log` | v0.3.0 (Grafik-Opt. + MTRR-Check) | AVX | `2098 MHz` | `19.933 µs` | `Block0: 3.248 µs / 500 ms` (`LPIB_2ms=196`) |

## 4. HAL-/DMA-Verifikation (v0.3.0 Regression)

Alle drei Zielgeräte laufen mit `EFI_PCI_IO_PROTOCOL`-DMA (`alloc=0x0 map=0x0`, `ok=2`), nativem CORB/RIRB
(`STS_preIC=0x0`, kein `(via IC)`) und sofort anlaufendem Stream (`SD_STS=0x20`, `SD_CTL=0x140002`):

| Modell | Log-Datei | Strategie | Codec-SSID | `pci_io` | GPIO | `LPIB_2ms` | Init | `Block0` (500 ms) |
|---|---|---|---|---|---|---:|---:|---:|
| **A1278** (`MacBookPro9,2`) | `A1278-20261220-131747-boot.log` | `intel-hda` | `106B:5200` | `ja` (`ok=2`) | `0xE` | `24` | `19.928 µs` | `3.422 µs` |
| **A1425** (`MacBookPro10,2`) | `A1425-20261220-132113-boot.log` | `intel-hda` | `106B:3B00` | `ja` (`ok=2`) | `0xE` | `24` | `19.289 µs` | `2.756 µs` |
| **A1502** (`MacBookPro12,1`) | `A1502-20261220-131750-boot.log` | `cirrus-cs4208` | `106B:7B00` | `ja` (`ok=2`) | `0x1` | `20` | `31.776 µs` | `2.412 µs` |

*(Nebenbefund: Auf dem A1502 meldet `8086:9CA0` keine PCIe-Capability (`cap 0x0`), auf Legacy-Offset `0x78`
steht `0x800` – mit `EFI_PCI_IO_PROTOCOL` und `clflush`/`mfence` ohne Auswirkung.)*

## 5. GOP-Framebuffer-Cache (MTRR-Befund ab v0.3.0)

Die neue MTRR-Diagnose (`ferrum_hal::video::inspect_framebuffer_caching`) zeigt auf **allen drei getesteten
MacBooks** und in QEMU/OVMF, dass die Firmware den GOP-Framebuffer als **`UC (Uncacheable)`** statt
`WC (Write-Combining)` mappt:

| Modell | GOP-Auflösung / BAR | MTRR-Typ | Variable Range (`base` / `mask`) | Default-Typ |
|---|---|---|---|---|
| **A1278** (`MacBookPro9,2`) | `1280×800` @ `0x90000000` | **`UC`** | `0x90000000` / `0xFF0000000` (`vcnt=10`) | `WB` |
| **A1425** (`MacBookPro10,2`) | `2560×1600` @ `0x90000000` | **`UC`** | `0x90000000` / `0xFF0000000` (`vcnt=10`) | `WB` |
| **A1502** (`MacBookPro12,1`) | `2560×1600` @ `0xB0000000` | **`UC`** | `0xA0000000` / `0x7FE0000000` (`vcnt=10`) | `WB` |
| **QEMU/OVMF** | `1280×800` @ `0x80000000` | **`UC`** | `0x80000000` / `0x7F80000000` (`vcnt=8`) | `WB` |

**Konsequenz:** Bei `UC` fallen auch Non-Temporal Streaming-Stores (`vmovntdq`) auf langsame, uncombinierte
PCIe-Writes zurück. Der größte verbleibende Grafik-Sprung auf Retina (**A1425** `51,9 s`, **A1502** `22,3 s`
Bootdauer-Ziel) liegt daher im **Umschalten des GOP-BARs auf `Write-Combining (WC)`** (spätestens über eigene
PAT-Seitentabellen in Milestone 4).

## 6. M11 / `v0.11.1` End-to-End-Bootzeit & Ring-3-`ipcbench` auf echter Hardware (`0.11.155+b0f1689`)

Am **2026-12-29** wurde das offiziell Ed25519-signierte Release **`v0.11.1`** (`0.11.155+b0f1689`, `FRLZ4K v2`
+ 8 signierte Ring-3-Utilities in `/EFI/FERRUM/*.elf`, inkl. `#18`-Re-Entranz-Fix) vom `FERRUMOS`-USB-Stick
auf allen vier physischen Ziel-MacBooks gebootet und inkl. `ipcbench` (`RDTSC`-Mikrobenchmarks in
`procutils.elf` → `ProcGateway::OP_PROC_IPCBENCH`) verifiziert (`[TD-29]`,
[#52](https://github.com/stefc/ferrum/issues/52)):

| Modell | Log-Datei (`2026-12-29`) | Bootzeit (USB, Erstboot inkl. `hw_dump`) | `FRLZ4K v2` (`Ed25519` + `LZ4` + `CRC-32`) | `splash_init_ms` | `ClockPage` Seqlock (`ns/op`) | `Cold spawn` → `date` → `park` (`µs`) | `Warm rebirth` → `date` → `park` (`µs`, Ø 5) | Ring-3 `mem` (`RPC + Lease`, `µs`) |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| **A1278** (`MacBookPro9,2`, `2548 MHz`) | `A1278-20261229-095625-boot.log` | **`3,2 s`** | `18.553 µs` *(+1,9 ms vs. `v1`)* | `186 ms` | `10 ns/op` | `31 µs` | `10 µs` | `35 µs` |
| **A1181** (`MacBook5,2`, `2233 MHz`) | `A1181-20261229-100812-boot.log` | **`3,9 s`** | `24.389 µs` *(+2,5 ms vs. `v1`)* | `364 ms` | `29 ns/op` | `45 µs` | `15 µs` | `61 µs` |
| **A1502** (`MacBookPro12,1`, `2962 MHz`) | `A1502-20261229-095916-boot.log` | **`4,4 s`** | `16.150 µs` *(+1,6 ms vs. `v1`)* | `281 ms` | **`9 ns/op`** | **`26 µs`** | **`8 µs`** | **`29 µs`** |
| **A1425** (`MacBookPro10,2`, `3052 MHz`) | `A1425-20261229-100304-boot.log` | **`5,4 s`** | **`15.017 µs`** *(+1,5 ms vs. `v1`)* | `387 ms` | *(OK)* | *(OK)* | *(OK)* | *(OK)* |

- **`FRLZ4K v2` Ed25519-Overhead im UEFI-Bootloader:** Der Vergleich zu den unsignierten `FRLZ4K v1`-Läufen
  aus `v0.10.116` zeigt, dass die vollständige `#![forbid(unsafe_code)]`-Ed25519-Signaturprüfung über
  `~835 KiB` gepackten Kernel vor dem Entpacken nur **`1,5 ms` (`A1425`/`A1502`) bis `2,5 ms` (`A1181` Core 2
  Duo)** kostet.
- **Erstboot-Hinweis (`<MODELL>-hardware.txt: ok`):** Da `0.11.155+b0f1689` auf allen vier Geräten zum ersten
  Mal gebootet wurde, enthalten die gemessenen Gesamt-Bootzeiten (`3,2–5,4 s`) jeweils auch den einmaligen
  Read-Only-PCI/ACPI-Scan + FAT32-Write für `<MODELL>-hardware.txt` (ab dem zweiten Boot derselben Version
  gecacht).
- **Kürzeste IPC-/Spawn-Latenzen (`A1502`, Broadwell):** `9 ns/op` Zero-Syscall-`ClockPage`, `8 µs`
  Warm-Rebirth aus dem `Parked`-Pool (`26 µs` Kalt-Spawn inkl. 4-Level-`PML4`-Aufbau, `29 µs`
  `mem`-RPC+Lease).
- **Ivy Bridge (`A1278`) vs. Core 2 Duo (`A1181` ohne `PCID`):** `10 µs` vs. `15 µs` Warm-Rebirth und `3,2 s`
  vs. `3,9 s` Gesamt-Bootzeit; auf `A1425` lief `ipcbench` ebenfalls fehlerfrei durch (Einzelwerte nicht
  separat mitgeschrieben).

## 7. M12 / `v0.12.175+5deda6d` End-to-End-`bootchart` & Ring-3-`ipcbench` auf echter Hardware (29.12.2026)

Am **29.12.2026** wurde der M12-Stand **`v0.12.175+5deda6d`** (`BootInfo v8` + Preload von 4
Ring-3-Treiber-ELFs,
präemptiver HT-SMP-Scheduler, `DMAR`/`VT-d`, `drvkill`) auf **allen vier physischen Ziel-MacBooks** vom
`FERRUMOS`-USB-Stick gebootet; jedes Gerät schrieb seine eigenen `bootchart`- und `ipcbench`-Dateien über den
exFAT-Treiber direkt auf `/mnt/data`:

| Modell | Log-Datei (`2026-12-29`) | `splash_init` | `FRLZ4K v1` | `kernel_ready` | `ui_settled` | `ClockPage` | `Cold Spawn` | `Warm Rebirth` (Ø 5) | Ring-3 `mem` (`RPC+Lease`) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **A1278** (`MacBookPro9,2`, `2550 MHz`) | `A1278-20261229-124113-boot.log` | **`173 ms`** | `19.510 µs` | **`2.351 ms`** | **`3.114 ms`** | `10 ns` (`27 cyc`) | `32 µs` | `11 µs` | `36 µs` |
| **A1181** (`MacBook5,2`, `2220 MHz`) | `A1181-20261229-125129-boot.log` | `361 ms` | `25.804 µs` | `2.977 ms` | `3.891 ms` | `30 ns` (`67 cyc`) | `50 µs` | `17 µs` | `64 µs` |
| **A1502** (`MacBookPro12,1`, `2966 MHz`, Retina) | `A1502-20261229-123753-boot.log` | `290 ms` | `16.941 µs` | `3.810 ms` | `4.796 ms` | `9 ns` (`27 cyc`) | **`24 µs`** | **`8 µs`** | **`28 µs`** |
| **A1425** (`MacBookPro10,2`, `3051 MHz`, Retina) | `A1425-20261229-124329-boot.log` | `398 ms` | **`15.824 µs`** | `4.331 ms` | `5.390 ms` | **`8 ns`** (`27 cyc`) | `31 µs` | `11 µs` | `30 µs` |

### `bootchart`-Phasenvergleich & Ausreißer-Befund (`v0.12.175+5deda6d`)

| Boot-Phase (Delta) | **A1278** (`1280×800`) | **A1181** (`1280×800`) | **A1425** (Retina) | **A1502** (Retina) |
|---|---:|---:|---:|---:|
| `Kernel-Entry` *(Erstboot inkl. `hw_dump`)* | `+766 ms` | `+861 ms` | `+1.002 ms` | `+1.274 ms` |
| `GDT/IDT/TSS` | `+39 ms` | `+68 ms` | **`+124 ms`** | **`+105 ms`** |
| `MM/PAT-WC/SLUB` | `+40 ms` | `+70 ms` | **`+125 ms`** | **`+107 ms`** |
| `ACPI/APIC/IRQ` | `+13 ms` | `+14 ms` | **`+118 ms`** | **`+106 ms`** |
| `PCIe/ECAM/DMAR` | `+53 ms` | `+82 ms` | **`+127 ms`** | **`+114 ms`** |
| `USB-Enum` | `+1.257 ms` | `+1.206 ms` | **`+2.085 ms`** | **`+634 ms`** |
| `Block-Storage` | **`+47 ms`** | `+166 ms` | `+340 ms` | **`+1.097 ms`** |
| `VFS-AutoMount` | **`+88 ms`** | `+355 ms` | `+260 ms` | `+236 ms` |
| `Kernel-Ready` | `+48 ms` | `+155 ms` | `+150 ms` | `+137 ms` |
| `HUD/Atlas-Bake` | `+194 ms` | `+330 ms` | `+494 ms` | `+417 ms` |
| `UI-Settled` | `+569 ms` | `+584 ms` | `+565 ms` | `+569 ms` |

- **Ausreißer 1 – `A1502` `Block-Storage = +1.097 ms` (`23×` langsamer als `A1278`):** Trotz schnellster
  `USB-Enum` (`+634 ms`, nur `xHCI`) verliert der `A1502` über `1 s` in `Block-Storage` (Apple-NVMe
  `144D:A801` / `USB-BOT`-Warteschleifen; erfasst als `[PERF-08]`,
  [#60](https://github.com/stefc/ferrum/issues/60)).
- **Ausreißer 2 – `A1425` `USB-Enum = +2.085 ms` (`+828 ms` langsamer als chipsatzgleiches `A1278`):**
  Erfasst in `[TD-37]`.
- **Ausreißer 3 – Retina-Splash-Step-Overhead (`~350–400 ms` auf `A1425`/`A1502`):** Alle vier frühen
  Kernel-Stufen (`GDT`, `MM`, `ACPI`, `PCIe`) liegen auf beiden Retina-Geräten bei `105–127 ms` statt
  `13–82 ms` auf `1280×800` (besonders sichtbar bei `ACPI/APIC/IRQ`: `13 ms` vs. `118/106 ms`; erfasst in
  `[TD-37]`).
- **Stabile `ClockPage`:** Exakt `27` Zyklen (`8–10 ns`) auf allen drei Core-i-MacBooks (`A1278`, `A1425`,
  `A1502`), `67` Zyklen (`30 ns`) auf Core 2 Duo (`A1181`).

## 8. Noch offen
- **Hardware-Nachtest `0`-Symbol-Stand (`d2c1ad6`, `[TD-36]`):** Gegentest der finalen Ring-3-Live-Treiber
  (`audio-drv`/`usb-drv`/`storage-drv`/`vfs-server` bei `0` Ring-0-HAL-Symbolen) auf `A1181`–`A1502` inkl.
  `bootchart`/`ipcbench`-Abgleich gegen `5deda6d`.
- **Hardware-Stand (`v0.4.31+3c0b004`):** Auf den drei getesteten MacBooks (**A1278**, **A1425**, **A1502**)
  wurden im Footer **`120 fps`** und **`~1,5 s` Bootdauer** beobachtet (vorher `~60 fps` / `3–4 s`). Exakte
  `frame_us`-Einzelwerte pro Modell stehen noch aus.
- `v0.3.0+`-Messwerte (inkl. `EFI_PCI_IO_PROTOCOL`-DMA) für **A1502 (`MacBookPro11,1`)** und **A1708
  (`MacBookPro14,1`)** fehlen noch.
- Direkte Messung der gesamten `2.000 ms`-Audio-Zeit auf echter Hardware (derzeit nur `Block0` über `500 ms`
  geloggt; dichtere Passagen können von der `×4`-Hochrechnung abweichen).
