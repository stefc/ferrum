# Milestone M1 – Phase 3: Hardware-Erkennung (`SMBIOS`, `CPUID` & `UEFI-Memory-Map`)

## 1. Zielsetzung

Inventarisiert die Zielmaschine bereits im Bootloader rein lesend ohne Fremd-Crates, sodass
MacBook-Modell, Board-ID, CPU-Typ, Firmware-Revision und verfügbarer physischer RAM direkt beim Start
verifiziert werden können.

## 2. Betroffene Crates & Dateien

- `crates/boot/src/sysinfo.rs`:
  - **`CPUID`-Abfrage:** Liest Vendor-String (`GenuineIntel`), Extended Brand String (`0x80000002..=4`),
    Feature-Flags und Kernanzahl.
  - **`SMBIOS`-Scanner:** Durchsucht die UEFI-Configuration-Table nach `SMBIOS_TABLE_GUID` /
    `SMBIOS3_TABLE_GUID`, validiert Anchor/Checksumme und parst Typ-1- (`Product Name`, z. B.
    `MacBookPro9,2`, `MacBookPro10,2`, `MacBookPro12,1`) sowie Typ-2-Einträge (`Board-ID`).
  - **`UEFI-Memory-Map`-Auswertung:** Ruft `BootServices::GetMemoryMap()` mit sauberer
    Puffergrößen-Ermittlung auf und summiert Gesamtspeicher sowie freien `EfiConventionalMemory`-RAM.
- `crates/boot/src/uefi.rs` & `crates/boot/src/main.rs`:
  - Stellt `ConfigurationTable`-Lookup und strukturierte Konsolenausgabe der erkannten Hardwarewerte
    bereit.

## 3. Pflicht-Unit-Tests & Checks

- Validierung der Ausgabe in QEMU/OVMF (`QEMU`, `OVMF`, RAM-Summe passend zu `-m 512M`).
- Hardware-Abgleich der ausgelesenen `SMBIOS`-Modellnamen, Board-IDs und RAM-Größen auf **A1278**
  (`16 GiB`), **A1425** (`8 GiB`) und **A1502** (`16 GiB`).

## 4. Phasen-Gate

- Alle drei Ziel-MacBooks erkennen Modell, Board-ID, CPU-Name und RAM-Größe fehlerfrei und legen die
  Basis für die spätere modellabhängige Kernel-Auswahl in Milestone M3.
