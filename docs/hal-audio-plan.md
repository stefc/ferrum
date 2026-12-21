# Plan Hardware Abstraction Layer (HAL) – Audio als erste Komponente (`ferrum-hal` / `ferrum-hal-audio`)

**Kontext (vgl. [`docs/architecture.md`](architecture.md), [`docs/milestone-2-abschlussbericht.md`](milestone-2-abschlussbericht.md), [`docs/milestone-3-plan.md`](milestone-3-plan.md) & [`docs/audio-optimierung-plan.md`](audio-optimierung-plan.md)):**
Bisher liegt der gesamte Audio-Treiber- und Synthese-Code ([`crates/boot/src/hda.rs`](../crates/boot/src/hda.rs), [`crates/boot/src/audio.rs`](../crates/boot/src/audio.rs), [`crates/boot/src/audio_dt.rs`](../crates/boot/src/audio_dt.rs)) direkt im UEFI-Bootloader `ferrum-boot` und ist an `EFI_BOOT_SERVICES` gekoppelt. Um die Hardware-Unterschiede zwischen den unterstützten MacBook-Baureihen (**A1278**, **A1425**, **A1502**, später **A1708**) ab Milestone 3 sauber für Bootloader **und** dedizierte Kernel-Binaries zu kapseln, wird ein plattformunabhängiger **`#![no_std]` Hardware Abstraction Layer (HAL)** eingeführt – mit dem **Audio-Hardware-Zugriff als erster HAL-Komponente** und allen Erkenntnissen zur Ton-Aktivierung auf dem **MacBook Pro A1502 (`CS4208`)**.

---

## 1. Architektur-Ziele

1. **Audio als erste Komponente eines modularen ϜerrumΩΣ-HAL (`crates/hal` + `crates/hal-audio`):**
   - **`crates/hal` (`ferrum-hal`):** Gemeinsames HAL-Fundament außerhalb von Bootloader und Kernel. Definiert bzw. bündelt die plattformneutralen Basis-Schnittstellen (`HalPlatform` für DMA-/Seiten-Allokation, Mikrosekunden-Wartezeit und `RDTSC`; `PciConfigBus`, volatile `MmioRegion` und DMA-Cache-Kohärenz `clflush`/`mfence`) sowie die gerätespezifischen Feature-Profile (`hw-a1278`, `hw-a1425`, `hw-a1502`, `hw-all`). Spätere Hardware-Subsysteme (M6/M7 USB `ehci`/`xhci` & Input `usb-hid`/`apple-spi`, M8 Storage `ahci`/`apple-nvme`) folgen exakt demselben Aufbau.
   - **`crates/hal-audio` (`ferrum-hal-audio`):** Eigenständiges Audio-HAL-Crate mit einer abstrakten Client-Schnittstelle (`AudioOutput` + `PcmSource`) und einem **heapfreien `#![no_std]` Strategy Pattern** (`AudioChipStrategy`), aufgeteilt auf zwei Cargo-Features:
     - Feature **`intel-hda`** (`IntelHdaStrategy`): Standard-Intel-HDA-Pfad für **A1278**, **A1425** (`8086:1C20`/`1E20` + `CS4206`) und **QEMU** (`ich9-intel-hda`).
     - Feature **`cirrus`** (`CirrusStrategy`): Spezialisierter Treiberpfad für **A1502** (`8086:9CA0`/`9C20`/`8C20` Wildcat/Lynx Point-LP + Cirrus Logic **`CS4208` `1013:4208`**, `SSID 106b:7b00`).
2. **Strikte Trennung von Hardware-Zugriff (HAL) und Software-Synthese:**
   - Der HAL kennt weder Musikpartituren noch WAV-Parser, sondern streamt jede beliebige Implementierung des minimalen `PcmSource`-Traits. Die komplett hardwarefreie Klangerzeugung (`Song` `D.T.` und F#-`Chime`) liegt getrennt in [`crates/common`](../crates/common/src/lib.rs) (vgl. [`docs/audio-optimierung-plan.md`](audio-optimierung-plan.md)).
3. **Gezielte Feature-Einbindung in Bootloader vs. Kernel:**
   - **`ferrum-boot` (`BOOTX64.EFI`):** Aktiviert `hw-all` (`intel-hda` + `cirrus`), damit ein universelles Boot-Image auf A1278, A1425, A1502 und in QEMU startet und zur Laufzeit automatisch die passende Strategie wählt.
   - **`ferrum-kernel` (`kernel-<modell>.elf`):** Aktiviert pro Zielmodell **ausschließlich** das zugehörige Feature (`target-a1278` & `target-a1425` → `intel-hda`; `target-a1502` → `cirrus`). Nicht benötigter Treibercode wird im jeweiligen Kernel-Binary gar nicht erst mitkompiliert.

---

## 2. Schichten- & Strategy-Diagramm

### 2.1 HAL-Gesamtarchitektur im Workspace

```mermaid
flowchart TD
    subgraph Clients["System-Clients (nutzen nur abstrakte HAL-Schnittstellen)"]
        BOOT["ferrum-boot (UEFI)\nUefiHalPlatform\nFeature: hw-all (intel-hda + cirrus)"]
        K1278["ferrum-kernel (A1278 / A1425)\nKernelHalPlatform\nFeature: hw-a1278 / hw-a1425 (nur intel-hda)"]
        K1502["ferrum-kernel (A1502)\nKernelHalPlatform\nFeature: hw-a1502 (nur cirrus)"]
    end

    subgraph HAL["Hardware Abstraction Layer (außerhalb von Bootloader & Kernel)"]
        CORE["ferrum-hal (crates/hal)\nHalPlatform (DMA, Pages, Stall, RDTSC)\nBus-Layer (PciConfigBus, MmioRegion, Cache-Coherency)\nModell-Bundles (hw-a1278, hw-a1425, hw-a1502, hw-all)"]
        AUDIO["1. Komponente: ferrum-hal-audio (crates/hal-audio)\nAbstrakte Schnittstelle: AudioOutput\nStrategy-Trait: AudioChipStrategy"]
        STRAT_HDA["Feature: intel-hda\nIntelHdaStrategy\n(A1278, A1425, QEMU)"]
        STRAT_CIR["Feature: cirrus\nCirrusStrategy\n(A1502 CS4208 + LP-PCH Quirks)"]
        FUTURE["Spätere HAL-Komponenten (M6-M8)\nhal-usb (ehci | xhci)\nhal-input (usb-hid | apple-spi)\nhal-storage (ahci | apple-nvme)"]
    end

    COMMON["ferrum-common\n(#[repr(C)] BootInfo, AudioHandoffState,\nHalPlatform/PciConfigBus-Traits, PcmSource, Song/Chime)"]

    BOOT --> CORE
    K1278 --> CORE
    K1502 --> CORE
    CORE --> AUDIO
    CORE -.->|"gleiches Muster ab M6"| FUTURE
    AUDIO --> STRAT_HDA
    AUDIO --> STRAT_CIR
    CORE --> COMMON
    AUDIO --> COMMON
```

### 2.2 Strategy Pattern in `ferrum-hal-audio`

```mermaid
classDiagram
    class HalPlatform {
        <<interface>>
        +stall_us(us)
        +alloc_dma_pages(pages) Option~u64~
        +alloc_pages(pages) Option~u64~
        +free_pages(phys, pages)
        +read_tsc() u64
    }
    class PciConfigBus {
        <<interface>>
        +read_u32(bus, dev, func, offset) u32
        +write_u32(bus, dev, func, offset, val)
    }
    class AudioOutput {
        +start(platform, pci, source, tsc_hz) AudioDiagReport
        +resume_from_handoff(state) Option~AudioOutput~
        +pump(source, now_tsc)
        +handoff_state() AudioHandoffState
        +stop()
    }
    class AudioChipStrategy {
        <<interface>>
        +kind() AudioStrategyKind
        +name() str
        +controller_priority(dev) u8
        +prepare_controller(platform, pci, dev, diag)
        +supports_codec(vendor_id, subsystem_id) bool
        +configure_codec(platform, verbs, cad, vendor_id, diag) Result
    }
    class IntelHdaStrategy {
        +Intel 6/7 Series & ICH9 (TCSEL=0)
        +Generischer AFG/DAC/Mixer/Pin Walk
        +CS4206/4207 GPIO 0x0E
    }
    class CirrusStrategy {
        +LP-PCH PMCSR D0, CGCTL.MISCBDCGE=0, DEVC.NOSNOOP=0
        +NID 0x24 PROC_ON + 6 cs4208_coef_init_verbs
        +AFG Out/In Amp-Caps Fallback
        +Bi-Amped Pins 0x10/0x12/0x13 + SPDIF 0x21 Off
        +PinSense 0x10 -> GPIO 0x01 / 0x03 + Settle
    }

    AudioOutput ..> HalPlatform : nutzt
    AudioOutput ..> PciConfigBus : scannt
    AudioOutput --> AudioChipStrategy : wählt & delegiert
    AudioChipStrategy <|.. IntelHdaStrategy : feature = "intel-hda"
    AudioChipStrategy <|.. CirrusStrategy : feature = "cirrus"
```

---

## 3. Ursachenanalyse & Lösungsstrategie für MacBook Pro A1502 (`cirrus`-Feature)

Auf dem **MacBook Pro A1502 (`MacBookPro12,1`, Early 2015)** meldete Milestone 2 bereits den analogen PCH-Controller `[00:1B.0] 8086:9CA0` (Intel Wildcat Point-LP) und den Codec `#0 1013:4208` (`CS4208`, `AFG=1 DAC=4 Pin=3 STATESTS=0x1`), blieb jedoch stumm. Der Abgleich mit den Linux-Treibern (`sound/pci/hda/hda_intel.c` und `sound/hda/codecs/cirrus/cs420x.c`, Profil `CS4208_MBP11` für `SSID 106b:7b00`) zeigt vier Ursachen, die direkt in `CirrusStrategy` behoben werden:

1. **Vendor-Processing-Widget `NID 0x24` (`CS4208_VENDOR_NID`) nach `GCTL.CRST`:**
   - Der harte HDA-Link-Reset (`GCTL.CRST = 0 -> 1`) verwirft die vom Apple-EFI (für den Mac-Startgong) gesetzten internen Cirrus-Register.
   - Im Gegensatz zum `CS4206` (A1278/A1425) benötigt der `CS4208` auf `NID 0x24` (`wtype = 0x0F`) zwingend `AC_VERB_SET_PROC_STATE (0x703) = 0x01` sowie die 6 Koeffizienten aus `cs4208_coef_init_verbs` über `0x500` (`SET_COEF_INDEX`) / `0x400` (`SET_PROC_COEF`):
     `(0x0000, 0x0080)`, `(0x0004, 0x0C04)`, `(0x0005, 0x1000)`, `(0x001D, 0x0BF6)`, `(0x0033, 0x0001)`, `(0x0034, 0x1C01)`.
2. **Wildcat/Lynx Point-LP Clock-Gating (`CGCTL` `0x48`) & PCIe No-Snoop (`DEVC` `0x78`):**
   - Auf den Low-Power-PCHs (`8086:9CA0`, `9C20`, `8C20`) löscht Linux in `azx_init_pci()` explizit Bit 6 (`MISCBDCGE`) in `INTEL_HDA_CGCTL` (`PCI 0x48`, verhindert Dynamic Backbone Clock Gating des DMA-Streams) sowie Bit 11 (`NOSNOOP`) in `INTEL_SCH_HDA_DEVC` (`PCI 0x78`). Bisher wurde nur `TCSEL` (`0x44`) gesetzt.
3. **Bi-Amped `CS4208_MBP11`-Pin-Layout, SPDIF-Switch & GPIO-Reihenfolge:**
   - Das A1502 nutzt getrennte DAC-/Pin-Pfade für Kopfhörer (`DAC 0x02 → Pin 0x10`), Hochtöner (`DAC 0x03 → Pin 0x12`, Default `0x90100110`) und Tieftöner (`DAC 0x04 → Pin 0x13`, Default `0x90100112`) sowie einen optischen SPDIF-Ausgang (`Pin 0x21`) in derselben 3,5-mm-Kombi-Buchse.
   - `CirrusStrategy` schaltet `Pin 0x21` explizit ab (`PIN_CTL = 0x00`, analog `cs4208_fixup_spdif_switch`), aktiviert `0x10`, `0x12` und `0x13` explizit (auch falls ein Pin nach `CRST` rohes `connectivity == 1` meldet), prüft `GET_PIN_SENSE` (`0xF09`) an `0x10` und schaltet **nach** der Widget-Konfiguration die Endstufen-GPIOs auf `AFG 0x01` frei (`GPIO_MASK = 0x03`, `GPIO_DIR = 0x03`, `GPIO_DATA = 0x01` für Speaker `GPIO0` bzw. `0x03` bei Kopfhörer) inklusive `10 ms` Verstärker-Settle.
4. **HDA-konformer `AFG`-Amp-Caps-Fallback & `SD_LPIB`-Anlaufprüfung:**
   - Meldet ein Widget ohne eigenes `Amp Param Override` (`wcaps` Bit 3 = 0) bei `0xF00 / 0x12` den Wert `0`, wird auf die Default-Amp-Capabilities des `AFG` (`0x01`) zurückgefallen statt `gain = 0` (`-63,5 dB`) zu setzen.
   - Nach `SD_CTL = RUN` prüft `AudioOutput` bis zu `2 ms` lang, ob `SD_LPIB > 0` tatsächlich anläuft, und schreibt `initial_lpib` ins `boot.log`.

---

## 4. Geplante Änderungen nach Komponenten

### 4.1 Workspace & ABI-/Trait-Basis ([`Cargo.toml`](../Cargo.toml), [`crates/common`](../crates/common/src/lib.rs))

- Workspace-Mitglieder in [`Cargo.toml`](../Cargo.toml) um `"crates/hal"` und `"crates/hal-audio"` erweitern.
- In [`crates/common/src/lib.rs`](../crates/common/src/lib.rs) ergänzen (strikt `#![no_std]`, keine externen Crates für `--offline`-Kompatibilität):
  1. Gemeinsame Basis-Traits `HalPlatform` und `PciConfigBus` (verhindert zyklische Abhängigkeiten zwischen dem Dach-Crate `ferrum-hal` und den einzelnen Komponenten-Crates wie `ferrum-hal-audio`).
  2. `PcmSource`-Trait sowie das hardwarefreie Synthese-Modul `synth` (`Song` aus `audio_dt.rs`, `generate_startup_chime` aus `audio.rs`).
  3. `#[repr(C)]` Übergabetypen `AudioStrategyKind` (`None`, `IntelHda`, `Cirrus`) und `AudioHandoffState` (ohne Rust-ABI-`Option`, gemäß `AGENTS.md`) für die nahtlose Stream-Übergabe über `ExitBootServices()` in Milestone 3.

---

### 4.2 HAL-Dachcrate `ferrum-hal` (`crates/hal`)

- **`crates/hal/Cargo.toml`:**
  ```toml
  [features]
  default = []

  # 1. HAL-Komponente: Audio-Hardware-Zugriff
  audio-intel-hda = ["dep:ferrum-hal-audio", "ferrum-hal-audio/intel-hda"]
  audio-cirrus    = ["dep:ferrum-hal-audio", "ferrum-hal-audio/cirrus"]

  # Modell-Hardware-Profile (wachsen ab M6 um USB, Input, Storage):
  hw-a1278 = ["audio-intel-hda"]
  hw-a1425 = ["audio-intel-hda"]
  hw-a1502 = ["audio-cirrus"]
  hw-all   = ["audio-intel-hda", "audio-cirrus"]
  ```
- **`crates/hal/src/`:**
  - `bus/pci.rs`: `X86PortPciBus` (`0xCF8`/`0xCFC`), `ensure_pci_power_d0`, schneller Bus-0-PCI-Scanner sowie `MockPciBus` für Host-Unit-Tests.
  - `bus/mmio.rs`: Volatile `u8`/`u16`/`u32`-MMIO-Helfer und `flush_cache_range` (`clflush` + `mfence` auf `x86_64`).
  - `lib.rs`: Re-Export der Basis-Traits und `#[cfg(any(feature = "audio-intel-hda", feature = "audio-cirrus"))] pub use ferrum_hal_audio as audio;`.

---

### 4.3 Erste HAL-Komponente `ferrum-hal-audio` (`crates/hal-audio`)

- **`crates/hal-audio/Cargo.toml`:**
  - Definiert die beiden expliziten Chip-Features `intel-hda = []` und `cirrus = []` (`default = []`).
- **`crates/hal-audio/src/strategy/mod.rs`:**
  - Heapfreies `#![no_std]` Strategy Pattern über Zero-Sized Types in `REGISTERED_STRATEGIES: &[&dyn AudioChipStrategy]`.
  - Zweistufige Auswahl: (1) bestes `(HdaPciDevice, &dyn AudioChipStrategy)`-Paar nach `controller_priority`, (2) passende Codec-Strategie nach `supports_codec(vendor_id, subsystem_id)`.
- **`crates/hal-audio/src/strategy/intel_hda.rs` (`#[cfg(feature = "intel-hda")]`):**
  - Kapselt den bewährten Pfad für **A1278, A1425 und QEMU** (`8086:1C20`/`1E20`/`293E`/`2668`, `TCSEL=0`, HDA-1.0a-Widget-Walk, `CS4206/4207`-GPIO `0x0E`, `AFG`-Amp-Caps-Fallback).
- **`crates/hal-audio/src/strategy/cirrus.rs` (`#[cfg(feature = "cirrus")]`):**
  - Kapselt den spezialisierten Pfad für **A1502 (`CS4208` + Wildcat/Lynx Point-LP)** mit LP-PCH-Quirks (`CGCTL.MISCBDCGE=0`, `DEVC.NOSNOOP=0`), `NID 0x24`-Initialisierung (`cs4208_coef_init_verbs`), `AFG`-Amp-Fallback, Bi-Amped-Freischaltung (`0x10`, `0x12`, `0x13`), SPDIF-Abschaltung (`0x21`) und PinSense-gesteuertem `GPIO`-Amp-Enable.
- **`crates/hal-audio/src/{lib.rs, transport.rs}`:**
  - Gemeinsamer HDA-MMIO-, CORB/RIRB- (inkl. Immediate-Command-Fallback) und Ring-DMA-Transport sowie die abstrakte Fassade `AudioOutput` (`start`, `resume_from_handoff`, `pump`, `handoff_state`, `stop`) mit `SD_LPIB`-Anlaufprüfung.

---

### 4.4 Einbindung in `ferrum-boot`, `ferrum-kernel` & `Makefile`

- **`crates/boot`:**
  - Bindet `ferrum-hal` mit `features = ["hw-all"]` ein, implementiert `UefiHalPlatform` über `BootServices` und ersetzt `crates/boot/src/{hda.rs, audio.rs, audio_dt.rs}`.
  - Erweitert den Audio-Block im `<timestamp>-boot.log` um `Strategie`, `SSID`, `CGCTL`/`DEVC`, `GPIO` und `LPIB_2ms`.
- **`crates/kernel`:**
  - Definiert in [`crates/kernel/Cargo.toml`](../crates/kernel/Cargo.toml) die Modell-Features:
    - `target-a1278 = ["ferrum-hal/hw-a1278"]` (kompiliert **nur** `intel-hda`)
    - `target-a1425 = ["ferrum-hal/hw-a1425"]` (kompiliert **nur** `intel-hda`)
    - `target-a1502 = ["ferrum-hal/hw-a1502"]` (kompiliert **nur** `cirrus`)
  - Bereitet in [`crates/kernel/src/audio/mod.rs`](../crates/kernel/src/audio/mod.rs) `KernelHalPlatform` (`RDTSC`-Stall) und die nahtlose Stream-Übernahme aus `AudioHandoffState` für Milestone 3 vor.
- **[`Makefile`](../Makefile) & [`docs/architecture.md`](architecture.md):**
  - `make test`, `make check` und `make clippy` prüfen `ferrum-hal` und `ferrum-hal-audio` in allen drei Feature-Kombinationen (`intel-hda`, `cirrus`, `intel-hda + cirrus`) sowie `ferrum-kernel` für alle drei Zielmodelle mit `-D warnings`.

---

## 5. Verifikationsplan

### 5.1 Automatisierte Host- & QEMU-Tests
1. **Host-Unit-Tests über die gesamte Feature-Matrix:**
   ```bash
   make test
   cargo test -p ferrum-hal-audio --no-default-features --features intel-hda
   cargo test -p ferrum-hal-audio --no-default-features --features cirrus
   cargo test -p ferrum-hal-audio --no-default-features --features "intel-hda,cirrus"
   cargo test -p ferrum-kernel --no-default-features --features target-a1278
   cargo test -p ferrum-kernel --no-default-features --features target-a1502
   ```
   - Verifiziert per `MockPciBus` + `MockVerbBus` die exakte Register- und Verb-Sequenz von `CirrusStrategy` (`CGCTL`, `DEVC`, `NID 0x24` + 6 Coefs, `SPDIF 0x21` Off, `0x10`/`0x12`/`0x13` On, `AFG`-Amp-Fallback, `GPIO`), die unveränderte `IntelHdaStrategy` sowie die strikte Feature-Isolation pro Kernel-Profil.
2. **Formatierung & Lints (`-D warnings`):**
   ```bash
   make fmt
   make check
   make clippy
   ```
3. **UEFI-Release-Build (`target/esp` + GPT-USB-Image) & QEMU-HDA-Test:**
   ```bash
   make esp-release
   make image-release
   ```
   - Headless-QEMU/OVMF-KVM-Boot mit `ich9-intel-hda` + WAV-Capture: Prüft `Strategie: intel-hda` und `LPIB_2ms > 0` im `<timestamp>-boot.log` sowie fehlerfreie Audio-Aufnahme.

### 5.2 Echte MacBook-Hardware
1. Test-USB-Stick über `./scripts/update-usb-efi.sh` aktualisieren (internes macOS-Volume bleibt unangetastet).
2. **MacBook Pro A1502 (`MacBookPro12,1`):** Prüfen, ob Tweeter + Woofer nun hörbar spielen und das neue `<timestamp>-boot.log` `Strategie: cirrus-cs4208`, `SSID=106B:7B00`, `CGCTL`/`DEVC` und `LPIB_2ms > 0` ausweist.
3. **Regressionstest MacBook Pro A1278 / A1425:** Gegenprüfen, dass `Strategie: intel-hda` gewählt wird und der Klang unverändert sauber bleibt.
