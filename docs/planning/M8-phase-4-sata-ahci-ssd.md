# M8 – Phase 4: SATA-SSD-Treiber (`storage-ahci` — `A1181`, `A1278`, `A1425`, QEMU `ICH9`)

**Master-Plan:** [`M8.md`](M8.md) · **Vorherige Phase:**
[`M8-phase-3-usb-mass-storage-bot.md`](M8-phase-3-usb-mass-storage-bot.md) · **Nächste Phase:**
[`M8-phase-5-pcie-nvme-ssd.md`](M8-phase-5-pcie-nvme-ssd.md)  
**Ziel-Release:** `v0.8.0` · **Cargo-Feature:** `ferrum-hal-storage/ahci` (aktiv in `target-a1181`,
`target-a1278`, `target-a1425`; **`0 Bytes` in `target-a1502`!**)

---

## 1. Zielsetzung & Motivation

Die drei MacBook-Generationen **`A1181` (`MacBook5,2`)**, **`A1278` (`MacBookPro8,1` / `9,2`)** und **`A1425`
(`MacBookPro10,2`)** besitzen für ihr internes Massenspeicher-Laufwerk physikalisch **ausschließlich eine
SATA-Schnittstelle** an einem PCI-AHCI-Host-Bus-Adapter (`Class 0x01 / Subclass 0x06 / ProgIF 0x01`):

- **`A1181` (`MacBook5,2`):** NVIDIA MCP79 SATA AHCI (`10DE:0AB8` / `10DE:0AB9`, SATA II `3 Gbit/s`,
  2,5"-Schacht + SuperDrive ATAPI).
- **`A1278` (`MacBookPro8,1` / `9,2`):** Intel 6-Series HM65 (`8086:1C03`) bzw. 7-Series HM77 (`8086:1E03`,
  SATA III `6 Gbit/s`, 2,5"-Schacht + SuperDrive ATAPI).
- **`A1425` (`MacBookPro10,2`):** Intel 7-Series HM77 (`8086:1E03`, SATA III `6 Gbit/s` am
  7+17-Pin-Apple-Blade-Connector).
- **QEMU `q35`:** Intel ICH9 SATA AHCI (`8086:2922`).

Auf dem jüngeren **`A1502`** (und künftig **`A1708`**) ist dieses Modul per `#[cfg(feature = "ahci")]`
**komplett abgewählt (`0 Bytes` im Binary)**.

---

## 2. Kritische AHCI-Datenblatt- & Hardware-Invarianten (`ferrum-hardware-bringup`)

> [!CAUTION]
> **1. `ABAR` liegt in `BAR5` (PCI-Offset `0x24`), nicht in `BAR0`! + Strikte Port-Stopp-Sequenz:**
> - `BAR0..BAR4` sind bei AHCI-Controllern Legacy-ATA-Taskfile-I/O-Ports. Das Memory-Mapped
>   AHCI-Registerfenster (`ABAR`, `4..8 KiB`) liegt immer in **`bars[5]`** (`PCI_COMMAND.MSE | BME` + `D0`
>   sicherstellen!).
> - **AHCI 1.3.1 §10.1.2:** `PxCLB`/`PxCLBU` und `PxFB`/`PxFBU` dürfen **niemals** beschrieben werden, solange
>   die Port-DMA-Engines laufen! Zwingende Stopp-Reihenfolge:
>   1. `PxCMD.ST` (`Bit 0`) löschen → bis `500 ms` auf **`PxCMD.CR == 0` (`Bit 15`)** warten.
>   2. `PxCMD.FRE` (`Bit 4`) löschen → bis `500 ms` auf **`PxCMD.FR == 0` (`Bit 14`)** warten.
>   3. Erst jetzt `PxFB`/`PxFBU` und `PxCLB`/`PxCLBU` programmieren, `PxSERR` & `PxIS` per `RW1C` quittieren,
>      `PxCMD.FRE = 1` setzen, auf `PxTFD & (BSY 0x80 | DRQ 0x08) == 0` warten und schließlich `PxCMD.ST = 1`
>      aktivieren.

> [!WARNING]
> **2. Reine `RW1C`-Register (`PxIS`, `PxSERR`, `GHC.IS`) & `64-Bit`-Adressierung (`CAP.S64A`):**
> - `PxIS` (`Port + 0x10`), `PxSERR` (`Port + 0x30`) und `GHC.IS` (`ABAR + 0x08`) sind **`RW1C`-Register**:
>   Ein `1`-Bit löscht den jeweiligen Status! Für alle Schreibzugriffe werden reine `const fn`-Masken-Builder
>   verwendet (mit Host-Unit-Tests) — niemals `read | bit`.
> - Auf Intel 6/7-Series und MCP79 ist `CAP.S64A == 1` (`Bit 31`). Auch wenn unsere DMA-Seiten aus `ZoneDma32`
>   (`< 4 GiB`) kommen, **müssen** `PxCLBU`, `PxFBU`, `HbaCmdHeader.ctbau` und `HbaPrdtEntry.dbau` explizit
>   geschrieben werden (`(phys >> 32) as u32`), da UEFI dort hohe 64-Bit-Adressen hinterlassen haben kann!

> [!IMPORTANT]
> **3. NVIDIA MCP79 (`A1181`) & ATAPI-SuperDrive-Filterung:**
> - **Kein NCQ (`FPDMA QUEUED`):** Sowohl NVIDIA MCP79 (`10DE:0AB8`/`0AB9`) als auch frühe Apple-SSD-Firmwares
>   sind in Linux `drivers/ata/ahci.c` für NCQ-/MSI-Instabilitäten bekannt. Unser Treiber nutzt bewusst
>   deterministisches **Single-Slot-LBA48-DMA auf Slot `0`** (`READ DMA EXT 0x25`, `WRITE DMA EXT 0x35`,
>   `FLUSH CACHE EXT 0xEA`) — schnell, schlank und 100 % immun gegen NCQ-Bugs!
> - **SATA-Disk vs. ATAPI-SuperDrive (`PxSIG` an `Port + 0x24`):** Auf `A1181` und `A1278` hängt an Port `1`
>   das optische DVD-Laufwerk (`PxSIG == 0xEB14_0101` SATAPI). Der Treiber bindet als Block-Festplatte
>   ausschließlich Ports mit **`PxSIG == 0x0000_0101` (ATA Disk)** und protokolliert ATAPI-Ports sauber als
>   `[AHCI] Port N: ATAPI optical skipped`.

---

## 3. DMA-Speicherlayout & Befehlsfluss pro AHCI-Port

```mermaid
flowchart LR
    subgraph DMA["1x 4-KiB ZoneDma32-Steuerseite pro SATA-Disk-Port (64-B-isoliert)"]
        CL["0x000..0x3FF: Command List (1 KiB, align 1024)\n32 x HbaCmdHeader (32 B)"]
        FIS["0x400..0x4FF: Received FIS (256 B, align 256)\nHardware-geschrieben -> eigene Cachelines!"]
        CT["0x500..0x8FF: Command Table Slot 0 (1 KiB, align 128)\n64 B CFIS (FisRegH2D) + 64 B Rsvd + 32 x PRDT (16 B = bis 128 KiB)"]
    end

    REQ["BlockDevice::read_blocks / write_blocks / flush"] --> BUILD["Slot 0 vorbereiten (clflush CT & CL[0])\n1. FisRegH2D (fis_type=0x27, c=1, cmd=0xEC/0x25/0x35/0xEA, LBA48)\n2. PRDT[0..N] (4-KiB-Seiten, dbc = bytes - 1)\n3. PxIS = 0xFFFF_FFFF (RW1C clear)"]
    BUILD --> ISSUE["PxCI = 1 << 0\nWarten bis (PxCI & 1) == 0 ODER (PxIS & TFES) != 0\nBei Fehler: FirstStorageError einfrieren VOR PxIS-Clear!"]
```

---

## 4. Detaillierte Änderungen nach Dateien (`crates/hal-storage/src/ahci/`)

### 4.1 Register, `RW1C`-Builder & Hardware-Deskriptoren (`ahci/{regs.rs,cmd.rs}`)

#### [NEW] `crates/hal-storage/src/ahci/regs.rs`
- HBA-Globalregister (`CAP = 0x00`, `GHC = 0x04`, `IS = 0x08`, `PI = 0x0C`, `VS = 0x10`, `CAP2 = 0x24`,
  `BOHC = 0x28`) und Port-Register (`base = 0x100 + port * 0x80`: `PxCLB`, `PxCLBU`, `PxFB`, `PxFBU`, `PxIS`,
  `PxIE`, `PxCMD`, `PxTFD`, `PxSIG`, `PxSSTS`, `PxSCTL`, `PxSERR`, `PxSACT`, `PxCI`).
- Reine, getestete `const fn`-Register-Builder:
  - `pub const fn build_ghc_enable_ahci(cur_ghc: u32) -> u32` (setzt `GHC_AE = 1 << 31`, lässt `HR = Bit 0`
    garantiert `0`!).
  - `pub const fn build_ghc_port_irq_ack(port: u8) -> u32` (`1u32 << port`, reines `RW1C` ohne fremde Ports zu
    löschen!).
  - `pub const fn build_pxis_clear_mask(observed_pxis: u32) -> u32` (maskiert ausschließlich definierte
    `RW1C`-Statusbits, RsvdZ = `0`).
  - `pub const fn build_pxserr_clear_all() -> u32` (`0x07FF_0F03`, alle definierten
    `ERR`-/`DIAG`-`RW1C`-Bits).

#### [NEW] `crates/hal-storage/src/ahci/cmd.rs`
- Exakte `#[repr(C)]`-Hardware-Layouts mit `const`-Größen- und Offset-Assertions:
  - `HbaCmdHeader` (`32 Bytes`: `flags_cfl_prdtl`, `prdbc`, `ctba`, `ctbau`, `rsvd[4]`)
  - `FisRegH2D` (`20 Bytes`: `fis_type = 0x27`, `pm_c = 0x80`, `command`, `feature_lo`, `lba0..2`,
    `device = 0x40` [LBA-Mode], `lba3..5`, `feature_hi`, `count_lo`, `count_hi`, `icc`, `control`)
  - `HbaPrdtEntry` (`16 Bytes`: `dba`, `dbau`, `rsvd`, `dbc_i` mit `(byte_len - 1) & 0x003F_FFFF`, gerade
    Byteanzahl!)
- `parse_ata_identify(words: &[u16; 256]) -> AtaIdentifyInfo`:
  - Dekodiert ATA-Strings (`Serial` Words `10..=19`, `Firmware` Words `23..=26`, `Model` Words `27..=46`) mit
    dem **ATA-16-Bit-Big-Endian-Zeichenpaar-Swap** (`(w >> 8) as u8`, `(w & 0xFF) as u8`) + ASCII-Trimming.
  - Liest `LBA48`-Gesamtsektoren (`Words 100..=103`, Fallback auf `LBA28` `Words 60..=61`, falls
    `Word 83 Bit 10 == 0`) sowie logische/physische Sektorgröße aus `Word 106` + `Words 117..=118` (`512 B`
    Default, `4096 B` falls `Word 106 Bit 14 == 1 && Bit 15 == 0 && Bit 12 == 1`).

---

### 4.2 Controller- & Port-Treiber (`ahci/{mod.rs,port.rs}`)

#### [NEW] `crates/hal-storage/src/ahci/{mod.rs,port.rs}`
- `AhciController::probe_and_init_ports(abar_phys: u64, plat: &mut dyn HalPlatform, on_wait: &mut dyn FnMut()) -> Result<AhciPortSet, StorageError>`:
  1. Führt bei `(cap2 & CAP2_BOH) != 0` den BIOS/OS-Ownership-Handoff (`BOHC.OOS = 1`, bis `25 ms` auf
     `BOS == 0` warten) aus.
  2. Aktiviert `GHC.AE = 1` (ohne unnötigen `GHC.HR`-Controller-Reset, damit von Apple-EFI bereits
     hochgefahrene SATA-PHY-Links sofort stabil in `DET == 3, IPM == 1` bleiben — spart ~500 ms Bootzeit!).
  3. Initialisiert jeden implementierten `ATA`-Disk-Port (`PxSSTS.DET == 3`, `PxSIG == 0x0000_0101`) als
     `AhciDiskPort` (`impl BlockDevice`) mit einer `4-KiB`-Steuerseite + einem `64-KiB`-DMA-Bounce-Puffer
     (`16` zusammenhängende/einzelne `4-KiB`-`ZoneDma32`-Seiten über bis zu `16` PRDT-Einträge, sodass
     `read_blocks`/`write_blocks` beliebige Caller-Slices ohne Alignment-Zwang akzeptiert!) und führt sofort
     `IDENTIFY DEVICE (0xEC)` aus.

---

## 5. Verifikation & Abnahmekriterien (Phase 4)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal-storage --no-default-features --features ahci`):**
   - `ahci::cmd::tests::descriptor_sizes_and_lba48_fis_encoding`: Prüft `size_of::<HbaCmdHeader>() == 32`,
     `FisRegH2D == 20`, `HbaPrdtEntry == 16` und bitgenaue Kodierung eines `LBA48`-Zugriffs über `2 TiB`
     (`LBA = 0x0001_2345_6789`, `count = 128`).
   - `ahci::cmd::tests::parses_ata_identify_byte_swapped_strings_and_4kn_sector_size`: Prüft
     `"aSsmnu gSS D6800"` → `"Samsung SSD 860"`, `LBA48`-Sektoren und `512e` vs. `4Kn` (`Word 106`).
   - `ahci::regs::tests::rw1c_builders_never_set_ghc_hr_or_reserved_bits`: Prüft `build_ghc_enable_ahci`,
     `build_ghc_port_irq_ack`, `build_pxis_clear_mask` und `build_pxserr_clear_all`.
   - `ahci::port::tests::filters_atapi_superdrive_signature_0xeb140101`: Verifiziert, dass ein SuperDrive-Port
     nicht fälschlich als `BlockDevice` gebunden wird.
2. **Feature-Isolation:**
   - Kompiliert warnungsfrei unter `--features ahci`; in `kernel.a1502` (`--features target-a1502`) wird **`0`
     AHCI-Code** übersetzt.
