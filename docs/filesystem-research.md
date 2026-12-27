# Dateisystem-Recherche für ϜerrumΩΣ

Diese Übersicht fasst moderne und klassische Dateisysteme, Zukunftstrends sowie deren Eignung für SSDs und den Einsatz in einem Bare-Metal-Rust-Kernel (`no_std` + `alloc`, `16 KiB` Kernel-Stack) zusammen.

---

## 1. Feature-Vergleich moderner Dateisysteme

| Dateisystem | Architektur | Prüfsummen (Daten) | Snapshots / CoW | Kompression | Verschlüsselung | Besonderheiten / Grenzen |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **OpenZFS** | CoW + Volume-Manager | Ja (End-to-End, Self-Healing) | Ja | Ja (`lz4`/`zstd`) | Ja (nativ) | Goldstandard für Integrität; hoher RAM-Bedarf, CDDL-Lizenz, hohe Komplexität |
| **Btrfs** | CoW + Subvolumes | Ja | Ja | Ja (`zstd`/`lz4`) | Nein (über dm-crypt) | Sehr guter Linux-SSD-Allrounder (`discard=async`); RAID5/6 gilt weiterhin als problematisch |
| **bcachefs** | CoW + Multi-Device | Ja | Ja | Ja (`zstd`/`lz4`) | Ja (nativ) | Verbindet CoW-Features mit hoher NVMe-Performance & Tiering; noch jünger als ZFS/XFS |
| **APFS** | CoW (Flash-optimiert) | Nur Metadaten | Ja (sehr schnell) | Ja (`decmpfs`) | Ja (nativ) | Apple-Ökosystem; Closed-Source-Implementierung, auf Linux/OS nur Read-Only zuverlässig |
| **ReFS** | CoW / Integrität | Ja (optional/Streams) | Block-Cloning | – | BitLocker | Windows-Server/Workstation-Fokus, plattformgebunden |
| **XFS / ext4** | Klassisch / Journaling | Nur Metadaten | XFS: Reflinks | Nein | `fscrypt` | Extrem ausgereift und schnell, aber kein vollständiges End-to-End-CoW |
| **F2FS** | Log-Structured (Flash) | Optional | Nein | Ja | `fscrypt` | Speziell für Flash/SSDs entwickelt (Out-of-Place-Writes, geringe Write-Amplification) |
| **RedoxFS** | CoW (Rust) | Ja | Basis-CoW | Nein | Ja (`AES-256-XTS`) | Schlankes, vollständig in Rust geschriebenes CoW-FS; gutes Vorbild/Crate-Kandidat |

---

## 2. Zukunftstrends bei Dateisystemen

1. **NVMe- & ZNS-native Dateisysteme:** Durch *Zoned Namespaces* (ZNS) und *Flexible Data Placement* (FDP) rücken Flash-Eigenschaften direkt ins OS – sequenzielles Schreiben in Zonen reduziert Write-Amplification und verlängert die SSD-Lebensdauer.
2. **Copy-on-Write + End-to-End-Prüfsummen als Standard:** Schutz gegen *Silent Data Corruption* (Bit-Rot) und atomare Absturzsicherheit ohne klassisches `fsck`.
3. **Memory-Safe-Implementierungen (Rust):** Dateisystem-Parser sind klassische Angriffs- und Crash-Ziele (z. B. manipulierte USB-Medien).
4. **Verschmelzung von FS, Volume-Manager & Tiering:** Trennung von Partition, RAID und FS löst sich auf; heiß/kalt-Tiering (RAM/NVMe/Cold-Storage) und native Verschlüsselung werden Standard.

---

## 3. Klassische Austausch- & Legacy-Dateisysteme

### FAT12 vs. FAT16 vs. FAT32

Die Zahl bezeichnet die Bitbreite eines Eintrags in der *File Allocation Table* (FAT). Gemäß Microsoft-Spezifikation erfolgt die Typ-Erkennung **ausschließlich über die Anzahl der Daten-Cluster**:

| Eigenschaft | **FAT12** | **FAT16** | **FAT32** |
| :--- | :--- | :--- | :--- |
| **FAT-Eintragsbreite** | 12 Bit (1,5 B, gepackt) | 16 Bit (2 B) | 32 Bit (28 Bit effektiv) |
| **Cluster-Anzahl** | `< 4.085` | `4.085 .. 65.524` | `>= 65.525` |
| **Max. Partitionsgröße** | ~16 MiB | 2 GiB (bis 4 GiB) | 2 TiB (bei 512-B-Sektoren) |
| **Max. Dateigröße** | ~16 MiB | 2 GiB | **4 GiB − 1 Byte** |
| **Root-Verzeichnis** | Feste Größe & Position | Feste Größe & Position | Normale Cluster-Kette (beliebig wachsend) |
| **Bootsektor** | Klassischer BPB | Klassischer BPB | Erweiterter BPB + `FSInfo` + Backup-Bootsektor |

### FAT32 vs. exFAT

| Eigenschaft | **FAT32** | **exFAT** |
| :--- | :--- | :--- |
| **Max. Dateigröße** | 4 GiB − 1 Byte | 16 EiB (praktisch unbegrenzt) |
| **Freispeicher-Suche** | Scan der FAT-Tabelle | **Allocation Bitmap** (schnell auf großen Medien) |
| **Fragmentierung** | Immer FAT-Kette | `No-FAT-Chain`-Flag für zusammenhängende Dateien |
| **Dateinamen** | 8.3 + LFN-Workaround | Nativ UTF-16 (bis 255 Zeichen) |
| **Zeitstempel** | 2-s-Auflösung, keine Zeitzone | 10-ms-Auflösung + UTC-Offset |
| **Prüfsummen** | Keine (2 FAT-Kopien) | Checksums für Bootsektor, Up-Case-Table & Entry-Sets |
| **UEFI / Boot-Kompatibilität** | **Pflichtstandard für UEFI-ESP** | **Nicht im UEFI-Standard** |

### NTFS

* **Stärken:** Master File Table (MFT, kleine Dateien direkt *resident*), Metadaten-Journaling (`$LogFile`), B+-Bäume für Verzeichnisse, ACLs, Hard-/Symlinks, Sparse Files, Alternate Data Streams.
* **Schwächen:** Kein CoW, keine Daten-Prüfsummen, proprietäres und extrem komplexes On-Disk-Format (macOS nur Read-Only, kein UEFI-Standard). Für einen eigenen Bare-Metal-Treiber unverhältnismäßig aufwendig.

---

## 4. Welches CoW-Dateisystem eignet sich am besten für SSDs?

* **Linux-Desktop / Laptop:** **Btrfs** (automatische SSD-Optimierung, `discard=async`, transparente `zstd`-Kompression reduziert physische Schreibvorgänge).
* **Apple-Ökosystem:** **APFS** (von Grund auf auf Flash/NVMe ausgelegt, sehr geringe Latenz).
* **Linux + NVMe / Zukunft:** **bcachefs** (hohe NVMe-Performance, End-to-End-Prüfsummen, eingebautes SSD-Tiering).
* **Workstations / Server (viel RAM):** **OpenZFS** (mit `ashift=12`/`13`, `compression=lz4`/`zstd`, `autotrim=on`, `atime=off`).
* **Flash-spezialisiert ohne klassische CoW-Snapshots:** **F2FS** (Log-Structured / Out-of-Place-Writes).

**Allgemeine SSD-Regeln für CoW-Dateisysteme:**
* `lz4`/`zstd`-Kompression aktivieren (weniger geschriebene Bytes → geringerer Verschleiß).
* Asynchrones TRIM (`discard=async` / `autotrim=on`) nutzen.
* Sauberes `4 KiB`/`8 KiB`-Alignment und `noatime`/`relatime` setzen.
* 10–20 % freien Speicherplatz als Puffer gegen Fragmentierung lassen.

---

## 5. Relevanz & Rust-Crates für ϜerrumΩΣ

### Boot-Medium & Austausch
* **FAT32** bleibt für den `FERRUMOS`-USB-Stick (GPT + FAT32-ESP) wegen UEFI und Apple EFI zwingend erforderlich.
* **exFAT** ist sinnvoll als optionaler zweiter Austausch-Treiber für große Dateien (`> 4 GiB`) auf USB-Medien.

### RedoxFS als mögliches natives Dateisystem (Crate-Option)
**RedoxFS** (MIT-Lizenz, kompatibel zu Apache-2.0) bietet CoW, Prüfsummen, optionale `AES-256-XTS`-Verschlüsselung und abstrahiert das Blockgerät über ein `Disk`-Trait (`read_at`/`write_at`).

Vor einer Einbindung in den Bare-Metal-Kernel sind vier Punkte zu prüfen:
1. **`no_std` + `alloc`:** Kompilierbarkeit mit `default-features = false` auf `x86_64-unknown-none` ohne transitive `std`/`libc`-Abhängigkeiten.
2. **16-KiB-Kernel-Stack-Budget:** `redoxfs` arbeitet mit `4-KiB`-Blöcken; Stack-Puffer `[u8; 4096]` würden `check-stack-sizes.py` (`<= 2.048 B` pro Funktion) verletzen und müssten auf Heap-Allokation (`alloc_zeroed`) liegen.
3. **ISA-Grenzen (`A1181` Core 2 Duo):** Bei deaktivierten Krypto-Features (oder strikt ohne AES-NI/AVX) bleibt `kernel.a1181` SSE2/SSSE3-kompatibel.
4. **Voraussetzung:** Ein funktionierender Block-Device-Treiber (USB Mass Storage, AHCI/SATA oder NVMe).

### APFS (Read-Only) in Rust
Da Apples APFS-Implementierung proprietär ist und das interne macOS-Volume auf MacBooks aus Sicherheitsgründen **niemals beschrieben** werden darf, kommt für APFS ohnehin nur **Read-Only** in Betracht:
* **`apfs-core`** (aus `apfs-forensic`): Reiner Rust-Read-Only-Parser ohne `unsafe` (Superblocks, OMAP, B-Trees, Extents, Snapshots, `decmpfs`).
* **`exhume_apfs`**: Forensik-/Metadaten-orientierter Read-Only-Parser in Rust.
* **Hinweis:** Beide Crates basieren auf `std::io::{Read, Seek}` (nicht out-of-the-box `no_std`) und unterstützen keine FileVault-verschlüsselten Volumes ohne Schlüsselableitung. Sie eignen sich jedoch gut als Referenz oder für Host-Tools.
