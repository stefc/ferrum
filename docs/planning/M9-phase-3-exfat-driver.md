# M9 – Phase 3: `exFAT`-Treiber in `ferrum-hal-fs` (`NoFatChain`, Allocation-Bitmap & Entry-Sets)

**Master-Plan:** [`M9.md`](M9.md) · **Vorherige Phase:**
[`M9-phase-2-hal-fs-core-fat32.md`](M9-phase-2-hal-fs-core-fat32.md) · **Nächste Phase:**
[`M9-phase-4-vfs-automount-boot-efi.md`](M9-phase-4-vfs-automount-boot-efi.md)  
**Ziel-Release:** `v0.9.0` · **Voraussetzungen:** Phase 2 (`ferrum-hal-fs` Core-Typen, `PartitionSlice`,
`SectorCache`)

---

## 1. Zielsetzung & Motivation

Phase 3 ergänzt `ferrum-hal-fs` hinter dem Feature `exfat` um einen vollständigen, spezifikationskonformen
**`#![no_std]`-Read/Write-exFAT-Treiber** (`crates/hal-fs/src/exfat/`). Da FAT32 in FerrumOS bewusst als
reiner Read-Only-Reader für die UEFI-Boot-ESP (`/boot/efi`) ausgelegt ist (`Option A`), ist **exFAT das
einzige Read/Write-Arbeits- und Austausch-Dateisystem** im Kernel (große USB-Sticks & Datenpartitionen
`> 32 GiB`, Dateien `> 4 GiB`, native UTF-16-Dateinamen bis `255` Zeichen ohne `8.3`-Ballast, schnelle
Freispeicher-Bitmap) auf allen MacBooks (`A1181`..`A1502`).

Die Phase berührt ausschließlich `crates/hal-fs/src/exfat/*` (plus den Feature-Export in
`crates/hal-fs/src/lib.rs`) und kann daher zu 100 % parallel zu Phase 4 (`crates/kernel/src/fs/*`) entwickelt
werden.

---

## 2. Betroffene Dateien (`crates/hal-fs/src/exfat/`)

- `mod.rs`: `ExFatVolume`, Mount-Sequenz, Implementierung der `FileSystem`-Operationen.
- `boot.rs`: Main- (`Sektor 0..11`) & Backup-Boot-Region-Parser (`Sektor 12..23`) inkl.
  32-Bit-`BootChecksum`-Verifikation (`Sektor 11`).
- `bitmap.rs`: Lesen, Bit-Allokation und Freigabe in der `Allocation Bitmap` (`EntryType 0x81`, Bit `0` =
  Cluster `2`).
- `upcase.rs`: Validierung der `Up-Case Table` (`EntryType 0x82`, 32-Bit-Prüfsumme) & speichersparender
  Case-Insensitive-UTF-16-Namensvergleich + `NameHash`-Berechnung (`16-Bit`-Hash im
  `0xC0`-Stream-Extension-Eintrag!).
- `entries.rs`: Parser & Builder für exFAT-Directory-Entry-Sets (`0x83` Volume Label, `0x85` File Directory
  Entry + `0xC0` Stream Extension + `1..17 × 0xC1` File Name Entries) inklusive **`16-Bit SetChecksum`**.

---

## 3. Spezifikations-Invarianten & Datenblatt-Fallen (Microsoft exFAT Rev. 1.00)

> [!WARNING]
> **1. `NoFatChain`-Flag (`0xC0` Byte 1 `GeneralSecondaryFlags & 0x02`) ist der Normalfall auf exFAT!**
> Anders als bei FAT32 schreibt macOS/Linux/Windows nicht-fragmentierte Dateien auf exFAT mit
> **`NoFatChain = 1`**. In diesem Modus werden in die exFAT-FAT-Tabelle **keine** Verkettungseinträge
> geschrieben!
> - **`NoFatChain == 1`:** Cluster `i` (`0..cluster_count`) liegt direkt bei `first_cluster + i`.
> - **`NoFatChain == 0`:** Klassische 32-Bit-FAT-Kette (volle `32 Bit`, nicht `28 Bit` wie FAT32!
>   `0xFFFF_FFF7` Bad, `0xFFFF_FFFF` EOC) mit Zyklusschutz (`<= cluster_count` Schritte).
> - Beim **eigenen Schreiben** neuer Dateien allozieren wir bevorzugt einen zusammenhängenden Bereich in der
>   Allocation-Bitmap (`NoFatChain = 1`, spart sämtliche FAT-Sektor-Writes!) und fallen automatisch auf
>   `NoFatChain = 0` + FAT-Verkettung zurück, wenn das Volume fragmentiert ist.

> [!IMPORTANT]
> **2. Drei Pflicht-Prüfsummen & `NameHash` auf exFAT:**
> Damit von FerrumOS geschriebene Dateien und Verzeichnisse anschließend auch unter **macOS (`fsck_exfat`) und
> Linux** fehlerfrei akzeptiert werden, müssen alle exFAT-Prüfsummen bitgenau stimmen:
> 1. **`BootChecksum` (`u32`, Sektor 11):** Rotierender Byte-Hash (`(sum >> 1) | (sum << 31)`) über die ersten
>    `11` Sektoren unter Auslassung der Offsets `106`, `107` (`VolumeFlags`) und `112` (`PercentInUse`). Fällt
>    die Main-Boot-Region durch, wird automatisch auf die Backup-Boot-Region (`Sektor 12..23`) zurückgefallen.
> 2. **`SetChecksum` (`u16`, `0x85` Offset `2..4`):** Rotierender 16-Bit-Byte-Hash über das gesamte Entry-Set
>    (`(1 + SecondaryCount) * 32` Bytes) unter Auslassung der Bytes `2` und `3` des primären `0x85`-Eintrags.
> 3. **`NameHash` (`u16`, `0xC0` Offset `4..6`):** Rotierender 16-Bit-Byte-Hash über die per Up-Case-Table
>    großgeschriebenen UTF-16LE-Bytes des Dateinamens (`NameLength` Code-Units) — beschleunigt
>    Verzeichnis-Lookups auf einen einzigen `u16`-Vergleich pro Entry-Set und wird von `fsck_exfat` streng
>    geprüft!

> [!NOTE]
> **3. `ValidDataLength` vs. `DataLength` & `512 B` / `4Kn`:**
> - `0xC0` speichert `ValidDataLength` (`Offset 8..16`) und `DataLength` (`Offset 24..32`) als `u64`.
>   Lesezugriffe liefern bis `ValidDataLength` echte Clusterdaten und im Bereich `ValidDataLength..DataLength`
>   Nullen (Sparse/Prealloc-Schutz).
> - `BytesPerSectorShift` (`9` = `512 B`, `12` = `4096 B`) wird gegen `logical_block_size` der
>   `PartitionSlice` validiert (`0 B` Stack-Puffer, Nutzung desselben Heap-`SectorCache` aus Phase 2).

---

## 4. Pflicht-Unit-Tests (Phase 3)

- **Host-Unit-Tests (`cargo test -p ferrum-hal-fs --features exfat`):**
  1. `exfat_boot_checksum_and_backup_fallback`: Verifiziert die `BootChecksum`-Berechnung und das Umschalten
     auf `Sektor 12..23`, wenn in `Sektor 0` ein Bit gekippt wird.
  2. `exfat_entry_set_checksum_and_upcase_name_hash_vectors`: Prüft `SetChecksum` und `NameHash` gegen
     Referenzvektoren (inkl. gemischter Groß-/Kleinschreibung, langer Dateinamen `> 45` Zeichen über
     `4 × 0xC1` und deutscher Umlaute `ÄÖÜäöüß€`).
  3. `exfat_reads_both_nofatchain_contiguous_and_fragmented_fat_chain_files`: Testet Lesen in beiden
     Stream-Modi auf **`512 B`** und **`4096 B` (`4Kn`)** Volumes.
  4. `exfat_write_mkdir_fragmented_fallback_and_delete_roundtrip`: Erzeugt Verzeichnis + Dateien
     (zusammenhängend `NoFatChain = 1` sowie künstlich fragmentierte Bitmap `NoFatChain = 0`), löscht Einträge
     (`0x85 -> 0x05`, Bitmap-Freigabe) und verifiziert volle Konsistenz aller Prüfsummen und freien Cluster.
