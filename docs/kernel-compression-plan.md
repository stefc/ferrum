# Plan: LZ4-Kernel-Komprimierung & Namensschema `kernel.<modell>`

**Ziel:** Die modellspezifischen ELF64-Kernel beim Build deterministisch komprimieren, im Dateisystem der FAT32-ESP unter dem neuen Namensschema **`kernel.<modell>`** (z. B. `kernel.a1278`, `kernel.a1425`, `kernel.a1502`) ablegen und in [`crates/boot`](../crates/boot/src/main.rs) vor `load_elf64_segments()` mit **0 Bytes Heap**, **0 neuen Crates** und **0 Bytes Zusatz-RAM nach `ExitBootServices()`** entpacken und per CRC-32 verifizieren.

---

## 1. Ist-Analyse & Messwerte auf den aktuellen Release-Binaries

Aktueller Stand (`--release`):
- `ferrum-boot` liest `a1278-kernel.img`, `a1425-kernel.img` oder `a1502-kernel.img` über `read_boot_file_to_pages()` komplett in temporäre UEFI-Seiten (`EfiLoaderData`), kopiert die drei `PT_LOAD`-Segmente (`.text`, `.rodata`, `.data` + genulltes `.bss`) via [`crates/boot/src/elf64.rs`](../crates/boot/src/elf64.rs) an die feste Link-Basis `0x04000000` und gibt den Dateipuffer danach per `FreePages` frei.
- Das rohe ELF64 auf dem Host (`target/<triple>/release/ferrum-kernel`) bleibt für `nm`/`objdump`-Diagnosen ungestrippt erhalten.

### Gemessene Kompressionsraten (aktueller Stand v0.4.0)

| Modell / Datei (neu) | Bisheriger Name | ELF64 roh | LZ4 (Pure-Python Block) | LZ4-HC (`-9`) | Zstd (`-19`, Vergleich) |
|---|---|---:|---:|---:|---:|
| **`kernel.a1278`** (Ivy Bridge, `intel-hda`) | `a1278-kernel.img` | `494.176 B` (`482,6 KiB`) | `~291 KiB` (~60 %) | `255.755 B` (`249,8 KiB`, **51,8 %**) | `197.325 B` (`192,7 KiB`, 39,9 %) |
| **`kernel.a1425`** (Ivy Bridge Retina, `intel-hda`) | `a1425-kernel.img` | `494.176 B` (`482,6 KiB`) | `~290 KiB` (~60 %) | `254.441 B` (`248,5 KiB`, **51,5 %**) | `196.800 B` (`192,2 KiB`, 39,8 %) |
| **`kernel.a1502`** (Broadwell Retina, `cirrus`) | `a1502-kernel.img` | `485.856 B` (`474,5 KiB`) | `289.866 B` (`283,1 KiB`, **59,7 %**) | `253.141 B` (`247,2 KiB`, **52,1 %**) | `195.576 B` (`191,0 KiB`, 40,3 %) |

---

## 2. Architektur-Entscheidungen

| Thema | Entscheidung | Begründung |
|---|---|---|
| **Dateinamensschema** | **`kernel.<modell>`** (`kernel.a1278`, `kernel.a1425`, `kernel.a1502`, reserviert: `kernel.a1708`) | Klare Gruppierung unter `/EFI/BOOT/kernel.*`; Modellreihe steht direkt in der Extension. VFAT-LFN wird von OVMF und Apple EFI 1.10 (`A1278`–`A1502`) bereits heute für `a1278-kernel.img` genutzt; Pfadlänge `\EFI\BOOT\kernel.a1502` (22 Zeichen) passt ohne Änderung in `encode_utf16_path::<64>`. |
| **Algorithmus** | **Raw LZ4 Block** in eigenem 24-Byte-Header (`FRLZ4K\0\x01`) | `#![no_std]`-Dekomprimierer in ~100 Zeilen sicherem Rust ohne Heap, ohne FSE/Huffman-Scratch-Tabellen und ohne neue Crates. Entpack-Durchsatz auf Ivy Bridge > 2 GiB/s (`~485 KiB` in **`< 250 µs`**), sodass das laufende HDA-Ring-DMA-Audio (`4 × 500 ms`) keinerlei Underrun-Risiko hat. |
| **Integritätsschutz** | **IEEE CRC-32** über das entpackte ELF64 im Header | Erkennt beschädigte Blöcke oder unvollständige Kopien auf USB-Sticks **vor** dem Kopieren nach `0x04000000` und vor `ExitBootServices()`. `const`-Tabelle (`256 × u32` = `1 KiB` in `.rodata`) prüft `500 KiB` in `< 200 µs`. |
| **Dual-Mode-Loader** | Automatische Erkennung anhand der ersten 8 Bytes (`FRLZ4K\0\x01` vs. `\x7FELF`) | Akzeptiert sowohl komprimierte `kernel.<modell>` als auch unkomprimierte ELF64-Dateien (hilfreich für schnelle Einzeltests). |
| **Crate-Platzierung** | Dekomprimierer + Header-Parser in **`ferrum-common`** (`crates/common/src/kimg.rs`) | Ermöglicht direkte Host-Unit-Tests (`cargo test -p ferrum-common`) inkl. Fuzz-/Overlap-/Corrupt-Input-Fällen, ohne das UEFI-Target booten zu müssen. |
| **Build-Packer** | Reines Python-3-Stdlib-Skript **`scripts/pack-kernel.py`** (mit Self-Verify beim Packen) | Funktioniert lokal und in GitHub Actions (`ubuntu-latest`, `.github/workflows/ci.yml`) **ohne** zusätzliche `apt`-Pakete (`liblz4-tool`) oder Host-Crates. Packzeit pro Kernel < 0,4 s. |
| **Boot-ABI (`BootInfo`)** | **Unverändert** (`FERRUM_BOOT_ABI_VERSION` bleibt `5`) | Der Kernel sieht weiterhin exakt seine an `0x04000000` geladenen `PT_LOAD`-Segmente; alle Entpack-Puffer werden vor `GetMemoryMap()` via `FreePages` freigegeben. |

---

## 3. Container-Format & Speicher-Lebenszyklus

### 3.1 Binärlayout `FerrumKernelHeader` (24 Bytes, Little-Endian)

| Offset | Größe | Feld | Beschreibung |
|---:|---:|---|---|
| `0x00` | `8 B` | `magic` | `b"FRLZ4K\x00\x01"` (Format-Kennung + Version `1`) |
| `0x08` | `4 B` | `uncompressed_size` | Exakte Länge des unkomprimierten ELF64 in Bytes (`1 ..= MAX_KERNEL_RAW_BYTES`, z. B. `32 MiB`) |
| `0x0C` | `4 B` | `compressed_size` | Exakte Länge des folgenden LZ4-Blocks (`== file_len - 24`) |
| `0x10` | `4 B` | `uncompressed_crc32` | IEEE-802.3-CRC-32 des unkomprimierten ELF64 |
| `0x14` | `4 B` | `flags` | Reserviert (`0`; spätere Flags z. B. Algorithmus-/Strip-Kennung) |
| `0x18` | `compressed_size` | `payload` | Raw-LZ4-Blockstream (Sequenzen aus `token`, optionaler Literal-Zusatzlänge, Literals, `u16`-LE-Offset, optionaler Match-Zusatzlänge) |

### 3.2 Speicher-Lebenszyklus im Bootloader (`0 B` Rückstand nach `ExitBootServices`)

```mermaid
flowchart TD
    A["FAT32-ESP: \\EFI\\BOOT\\kernel.a1502"] -->|"read_boot_file_to_pages()\n+ bg_audio.pump()"| B["file_buf (UEFI Pages)\n~250-290 KiB"]
    B --> C{"Magic-Check"}
    C -->|"FRLZ4K\\0\\x01"| D["allocate_pages_any(elf_pages)\n~485 KiB"]
    D --> E["LZ4-Entpacken + CRC-32-Prüfung\n(< 0,5 ms)"]
    E --> F["free_pages(file_buf)\n(komprimierter Puffer sofort frei)"]
    F --> G["elf64::inspect_elf64() &\nload_elf64_segments() -> 0x04000000"]
    G --> H["free_pages(elf_buf)\n(Entpack-Puffer vor GetMemoryMap frei)"]
    C -->|"\\x7FELF (Fallback)"| I["load_elf64_segments() direkt aus file_buf\n+ free_pages(file_buf)"]
    H --> J["GetMemoryMap() -> ExitBootServices()\n-> Sprung in Kernel-Entry (0x04000000)"]
    I --> J
```

---

## 4. Konkreter Umsetzungsplan

### Phase 1: `#![no_std]`-LZ4-Container & Dekomprimierer in `ferrum-common`
1. Neues Modul [`crates/common/src/kimg.rs`](../crates/common/src/lib.rs) anlegen und in `ferrum-common` exportieren:
   - `FERRUM_KERNEL_MAGIC: [u8; 8] = *b"FRLZ4K\x00\x01"`, `HEADER_SIZE = 24`, `MAX_KERNEL_RAW_BYTES = 32 * 1024 * 1024`.
   - `inspect_kernel_image(data: &[u8]) -> Result<KernelImageKind, KernelImageError>` erkennt `KernelImageKind::Lz4(FerrumKernelHeader)` oder `KernelImageKind::RawElf64` (`data.starts_with(b"\x7FELF")`).
   - `decompress_lz4_block(src: &[u8], dst: &mut [u8]) -> Result<usize, KernelImageError>`:
     - Komplett ohne `unsafe` (oder strikt bounds-geprüft), mit `checked_add` auf allen Längen- und Offset-Berechnungen.
     - Korrekte Behandlung überlappender Rückwärtsreferenzen (`offset < match_len`, z. B. `offset == 1` bei langen Null-Runs im ELF-Padding) sowie schneller Block-Copy bei `offset >= match_len`.
     - Exakte Endlängenprüfung (`written == dst.len()` und vollständiger Verbrauch von `src`).
   - `crc32_ieee(data: &[u8]) -> u32` mit `const`-berechneter 1-KiB-Tabelle.
   - `unpack_lz4_kernel(file_data: &[u8], dst: &mut [u8]) -> Result<(), KernelImageError>` kombiniert Header-Prüfung, Entpacken und CRC-32-Abgleich.
2. Host-Unit-Tests in `crates/common/src/kimg.rs`:
   - Synthetische Testvektoren (reine Literals, RLE-Overlap mit `offset = 1` und `offset = 4`, lange Längen `>= 15 + 255`, leere/abgeschnittene Inputs, `offset == 0`, Offset vor Pufferanfang, CRC-Mismatch, `uncompressed_size > MAX_KERNEL_RAW_BYTES`, `\x7FELF`-Passthrough).

### Phase 2: Deterministischer Build-Packer `scripts/pack-kernel.py`
1. Neues Skript `scripts/pack-kernel.py` (reine Python-3-Stdlib) erstellen:
   - Aufruf: `python3 scripts/pack-kernel.py <input-elf64> <output-kernel.<modell>>`
   - Validiert am Eingang die ELF64-Magic (`\x7FELF`, 64-Bit, Little-Endian, `EM_X86_64`).
   - Komprimiert das vollständige ELF64 deterministisch als Raw-LZ4-Block (Hash-Chain-Matcher für gute Rate nahe ~53–59 % ohne externe Tools).
   - **Build-Time-Self-Check:** Entpackt den erzeugten LZ4-Block im Skript sofort wieder im Speicher und bricht den Build hart ab, falls Byte-Inhalt oder CRC-32 nicht exakt mit dem Eingabe-ELF übereinstimmen.
   - Schreibt atomar (über `.tmp`-Datei + `os.replace`) die Zieldatei `kernel.<modell>` und gibt eine kompakte Größenzeile aus (z. B. `kernel.a1502: 485856 -> 268412 B (55.2%, crc32=0x3978AC6B)`).

### Phase 3: Bootloader-Integration & Umbenennung auf `kernel.<modell>`
1. [`crates/boot/src/sysinfo.rs`](../crates/boot/src/sysinfo.rs) (`kernel_filename`):
   - `HardwareTarget::A1278 => "kernel.a1278"`
   - `HardwareTarget::A1425 => "kernel.a1425"`
   - `HardwareTarget::A1502 => "kernel.a1502"`
   - `HardwareTarget::A1708 => "kernel.a1708"`
   - `HardwareTarget::A1181 => "kernel.a1278"`
2. [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) (`try_load_and_jump_kernel`):
   - Nach `read_boot_file_to_pages()` mittels `ferrum_common::kimg::inspect_kernel_image(file_slice)` verzweigen:
     - **`KernelImageKind::Lz4(hdr)`:**
       1. `elf_pages = (hdr.uncompressed_size as usize).div_ceil(4096)` via `allocate_pages_any()` reservieren.
       2. `t0 = read_tsc()`, `unpack_lz4_kernel(file_slice, elf_slice)` ausführen, `decomp_us` berechnen, `bg_audio.pump()` aufrufen.
       3. Bei Fehler beide Puffer (`file_pages`, `elf_pages`) per `free_pages` freigeben und klaren Fehlercode ins `boot.log` schreiben (`"kernel lz4 unpack/crc failed"`).
       4. Bei Erfolg `file_pages` **sofort** freigeben, danach `elf64::inspect_elf64(elf_slice)` + `elf64::load_elf64_segments(elf_slice, base_offset)` ausführen und `elf_pages` freigeben.
     - **`KernelImageKind::RawElf64`:** Bestehender Direktpfad für unkomprimierte ELFs.
   - Diagnosezeile unter `--- Kernel-Handoff ---` im `boot.log` erweitern:
     - Komprimiert: `kernel: kernel.a1502 (lz4 268412 -> 485856 B, crc32=0x3978AC6B, 215 us, 3 PT_LOAD) [0x4000000..0x50F7000] entry=0x4000000`
     - Unkomprimiert: `kernel: kernel.a1502 (raw 485856 B, 3 PT_LOAD) [0x4000000..0x50F7000] entry=0x4000000`

### Phase 4: Build-System, Image-/USB-Skripte, `.gitignore` & Doku
1. [`Makefile`](../Makefile):
   - In `kernels`: nach jedem `cargo build -p ferrum-kernel ...` statt `cp ... *-kernel.img` neu `python3 scripts/pack-kernel.py target/.../ferrum-kernel $(KERNELS_DIR)/kernel.a1278` (analog `.a1425`, `.a1502`) aufrufen; veraltete `$(KERNELS_DIR)/*-kernel.img` entfernen.
   - In `esp`: veraltete `$(ESP_DIR)/EFI/BOOT/*-kernel.img` entfernen und `cp $(KERNELS_DIR)/kernel.a* $(ESP_DIR)/EFI/BOOT/` ausführen.
   - Hilfetext in `make help` auf `kernel.<modell>` aktualisieren.
2. [`scripts/make-usb-img.sh`](../scripts/make-usb-img.sh):
   - Schleife von `"${KERNELS_DIR}"/*-kernel.img` auf `"${KERNELS_DIR}"/kernel.a*` umstellen; Prüfung ergänzen, dass `KERNEL_COUNT > 0` ist (damit kein stilles Image ohne Kernel entsteht).
3. [`scripts/update-usb-efi.sh`](../scripts/update-usb-efi.sh):
   - Glob auf `"${KERNELS_DIR}"/kernel.a*` umstellen.
   - Auf dem verifizierten `FERRUMOS`-USB-Stick (`TRAN=usb`, `vfat`, `FERRUM.TXT`) veraltete `${MOUNT_DIR}/EFI/BOOT/*-kernel.img` löschen, neue `kernel.a*` kopieren und jede Datei weiterhin per `cmp -s` prüfen.
4. [`.gitignore`](../.gitignore):
   - `kernel.a[0-9][0-9][0-9][0-9]` ergänzen! *(Wichtig: Die bisherige Regel `*.img` greift bei der neuen Extension `.a1502` nicht mehr; Repo-Invariante verbietet das Committen gebauter Binaries.)*
5. Dokumentation aktualisieren:
   - `AGENTS.md`, `README.md` und relevante Stellen in `docs/architecture.md` / `docs/hardware-targets.md` auf `kernel.a1278`, `kernel.a1425`, `kernel.a1502` nachziehen (historische Abschlussberichte M2/M3 bleiben als Zeitdokument unverändert).

### Phase 5: Verifikation & Boot-Tests
1. **Host-Tests & Lints:**
   - `make fmt && cargo fmt --all -- --check`
   - `make test` (inkl. neuer `kimg`-Unit-Tests in `ferrum-common` und Roundtrip-Test mit `scripts/pack-kernel.py`)
   - `make clippy` (alle Targets mit `-D warnings`)
2. **Release-Build & Image-Prüfung:**
   - `make esp-release && make image-release`
   - Mit `mdir -i target/ferrumos.img@@1048576 ::/EFI/BOOT` prüfen, dass `BOOTX64.EFI`, `kernel.a1278`, `kernel.a1425` und `kernel.a1502` (und **keine** alten `*-kernel.img`) im GPT/FAT32-Image liegen.
   - Audio-Treiber-Isolation an den ungepackten Build-Artefakten bzw. nach Test-Entpacken prüfen (`intel-hda` nur in `kernel.a1278`/`kernel.a1425`, `cirrus` nur in `kernel.a1502`).
3. **Headless-QEMU/OVMF-Boot- & Audio-Test:**
   - QEMU (`q35`, KVM, OVMF, ICH9-HDA) von `target/ferrumos.img` booten.
   - Im geschriebenen `QEMU-*-boot.log` auf der ESP prüfen, dass `kernel: kernel.a1278 (lz4 ... -> ... B, crc32=..., ... us, 3 PT_LOAD)` protokolliert wird, der Kernel sauber in Ring 0 startet (`GDT`/`IDT`/`TR` aktiv) und das HDA-Audio ohne Underrun (`ur=0`) weiterläuft.

---

## 5. Abnahmekriterien & Risiken

### Abnahmekriterien
- **Namensschema:** Auf `target/kernels/`, `target/esp/EFI/BOOT/` und im GPT-Image existieren ausschließlich `kernel.a1278`, `kernel.a1425`, `kernel.a1502` (keine `*-kernel.img`-Reste).
- **Größe & Geschwindigkeit:** Dateigröße auf der ESP sinkt um **~40–48 %**; Entpacken inkl. CRC-32 im Bootloader dauert auf x86_64 **`< 2 ms`** (typisch `< 0,5 ms` bei aktuellem Kernelumfang).
- **Speicher-Invarianten:** `0 Bytes` Heap im Bootloader, `0 Bytes` nicht freigegebener Zusatzspeicher nach `ExitBootServices()`, keine Änderung an `BootInfo`.
- **CI-Kompatibilität:** `ci.yml` (`make test`, `make clippy`, `make esp-release`) läuft ohne Änderung an den GitHub-Actions-Runner-Paketen grün durch.

### Risiken & Gegenmaßnahmen
- **Falle `xmas-elf` & Section-Header beim Strippen:** `xmas_elf::ElfFile::new()` prüft `sh_offset + sh_size <= data.len()`, sofern `e_shnum > 0`. Deshalb das ELF64 in `pack-kernel.py` **nicht** blind hinter dem letzten `PT_LOAD` abschneiden! Entweder das vollständige ELF64 komprimieren (LZ4 drückt Null-Padding ohnehin auf wenige Bytes zusammen, und `.symtab`/`.strtab` kosten komprimiert nur ~12 KiB) oder reguläres `llvm-strip --strip-unneeded` verwenden, das den ELF-Header konsistent anpasst.
- **Überlappende LZ4-Matches (`offset < match_len`):** Ein naives `copy_nonoverlapping` im LZ4-Decoder wäre bei RLE-Sequenzen (`offset == 1`, sehr häufig in `.rodata`/Padding) fehlerhaft/UB. Gegenmaßnahme: Im Decoder `offset == 0` als `InvalidOffset` abweisen, bei `offset < match_len` deterministisch Byte-für-Byte aus `dst` kopieren und nur bei `offset >= match_len` Slice-Kopien (`copy_within`) verwenden – explizit per Unit-Test abgedeckt.
- **Verwaiste `*-kernel.img` auf bestehenden USB-Sticks:** `Makefile` (`esp`) und `scripts/update-usb-efi.sh` löschen vorhandene `*-kernel.img` im Zielverzeichnis aktiv, damit die ESP übersichtlich bleibt.
- **Unbeabsichtigtes Committen von `kernel.a*`:** Durch expliziten Eintrag `kernel.a[0-9][0-9][0-9][0-9]` in `.gitignore` vor dem ersten Build abgesichert.
