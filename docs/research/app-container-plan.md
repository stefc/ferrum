# Plan: ZIP-basiertes `.App`-Containerformat im VFS (`Magic-Probe`, Cleanroom RFC-1951-Inflate & Read-Only-Ordner)

**Tracking:** Backlog-Ticket `[UX-10]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue [#14](https://github.com/stefc/ferrum/issues/14)

## 1. Ziel & Hintergrund

Eine reguläre ZIP-Datei, die auf dem Bootlaufwerk (`/boot/efi`) abgelegt und in `*.App` umbenannt wird (z. B. `Demo.App`), erscheint unter FerrumOS im virtuellen Dateisystem (`VfsState`) transparent als **normaler, schreibgeschützter Ordner** (`FsNodeKind::Directory`):

1. **Erkennung auf `/boot/efi` (Endung + 4-Byte-ZIP-Magic-Header):**
   - Aktiviert auf dem Bootlaufwerk `/boot/efi` über ein dediziertes Mount-Flag (`MountEntry::app_containers_enabled = true`).
   - Case-insensitive Suffix-Prüfung auf `.app` (`name.len() > 4`, z. B. `Demo.App`, `DEMO.APP` aus FAT32-8.3 oder `Tool.app`, unter Beibehaltung der Originalschreibweise in `ls` und im Prompt) **kombiniert mit einem 4-Byte-ZIP-Magic-Check** ab Datei-Offset `0`:
     - `0x0403_4B50` (`PK\x03\x04` — Local File Header eines nicht-leeren ZIP-Archivs) oder
     - `0x0605_4B50` (`PK\x05\x06` — End of Central Directory eines leeren ZIP-Archivs).
   - Dateien mit `.App`-Endung **ohne** gültigen ZIP-Magic-Header (z. B. eine Textdatei `notiz.App`) bleiben reguläre Dateien (`FsNodeKind::File`).
2. **Schnelles Eltern-`ls`, Lazy-Central-Directory-Validierung erst beim Zugriff:**
   - Beim Auflisten von `/boot/efi` findet für Nicht-`.App`-Dateien **kein** zusätzlicher Sektor-Read statt; ausschließlich für `*.App`-Kandidaten werden `4 Bytes` ab Offset `0` über den bestehenden `SectorCache` von `Fat32Volume` geprüft.
   - Das vollständige Parsen von `EOCD` (`0x0605_4B50`) und Central Directory (`0x0201_4B50`) erfolgt erst **lazy** beim ersten `cd`, `ls`, `stat` oder `cat` auf bzw. in `Demo.App` und wird im `MountEntry` gecacht. Ist die ZIP-Struktur trotz gültigem 4-Byte-Magic defekt, bricht der Zugriff deterministisch mit `FsError::CorruptAppArchive` (`"corrupt .App archive"`) ab.
3. **Nahtlose Read-Only-Navigation (`cd`, `ls`, `cat`, `stat`, `Tab`, `cp` heraus):**
   - `ls /boot/efi` zeigt `Demo.App/` (`ls -l`: `dr ... Demo.App/`), `Tab`-Completion ergänzt `/`.
   - `cd Demo.App` (sowie `cd Unterordner`, `cd ..`, `cd -`, `pwd`) wechselt regulär in die virtuelle Ordnerstruktur einschließlich automatisch synthetisierter Zwischenordner.
   - `ls`, `stat`, `cat`, `xxd`, `elfinfo` und `cp /boot/efi/Demo.App/<datei> /mnt/...` lesen sowohl unkomprimierte Einträge (**Method `0` = Stored**) als auch Standard-ZIP-komprimierte Einträge (**Method `8` = Deflate / RFC 1951**) inkl. IEEE-802.3-CRC-32-Prüfung.
4. **Harter Schreib- & Löschschutz (`read-only .App container`):**
   - Sämtliche mutierenden Operationen **innerhalb** eines `.App`-Containers (`write`, `touch`, `mkdir`, `rm`, `rmdir`, `cp`/`mv` als Ziel, `mv` aus dem Container heraus, Shell-Redirects `>`/`>>`, `dmesg --save`, `bootchart --save`) sowie `rmdir`/`write`/`mkdir` auf die Container-Wurzel selbst brechen vor jedem Disk-I/O ohne Seiteneffekte mit **`read-only .App container`** ab.
   - Das Löschen des äußeren Pakets als Ganzes per `rm` wird nicht durch die innere Container-Sperre überdeckt: Auf `/boot/efi` greift regulär der `FAT32`-Schreibschutz (`read-only filesystem`); sollte `app_containers_enabled` künftig auf einem `rw`-Mount (`/mnt/*`) aktiviert werden, bleibt das Innere (`Demo.App/...`) strikt gesperrt, während `rm /mnt/.../Demo.App` das Gesamtpaket entfernen darf.

---

## 2. Sequenz- & Architekturdiagramm

![Sequenz- & Architekturdiagramm: ZIP-basiertes .App-Containerformat im VFS](../../assets/app-container-vfs-sequence.png)

### Datenfluss durch Ring-3, IPC-Gateway, `VfsState` und `ferrum-hal-fs`

Alle Dateisystem-Konsumenten im System — Ring-3-Utilities (`fsutils.elf`) über [`crates/kernel/src/ipc/gateways/vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs), Ring-0-`Tab`-Completion in [`crates/kernel/src/shell/completion.rs`](../../crates/kernel/src/shell/completion.rs), `xxd`/`elfinfo` sowie Shell-Redirects (`>`/`>>`) — laufen zentral durch `VfsState` in [`crates/kernel/src/fs/mod.rs`](../../crates/kernel/src/fs/mod.rs).

```mermaid
flowchart TD
    Shell["Ring-3 fsutils.elf (cd, ls, cat, stat, rm, write, cp, mv)"] --> IPC["Ring-0 ipc/gateways/vfs.rs (OP_VFS_*)"]
    R0["Ring-0 Completion / xxd / elfinfo / Redirect > >>"] --> VFS["VfsState (crates/kernel/src/fs/mod.rs)"]
    IPC --> VFS
    VFS --> Split{"Pfad auf Mount mit app_containers_enabled?"}
    Split -- "Eltern-Ordner (z. B. ls /boot/efi)" --> Probe["4-Byte ZIP-Magic-Check auf *.App -> FsNodeKind::Directory"]
    Split -- "ContainerRoot / InnerPath (Demo.App/...)" --> Mode{"Read oder Write/Delete?"}
    Mode -- "Write / mkdir / rmdir / inner rm / inner mv" --> ErrRO["Err(FsError::ReadOnlyAppContainer)"]
    Mode -- "stat / read_dir / read_file_range" --> Cache["MountEntry::app_cache (ZipAppIndex + 1-Slot Entry-Cache)"]
    Cache --> ZipHal["ferrum_hal_fs::zip_app (EOCD + Central Dir + Stored/RFC 1951 Inflate + CRC-32)"]
    Probe --> Vol["MountedVolume (Fat32Volume + SectorCache)"]
    ZipHal --> Vol
```

---

## 3. Cleanroom- & Kernel-Invarianten (`MIT OR Apache-2.0`)

- **Reiner Cleanroom-Entwurf:** Der ZIP32-Container-Parser und der RFC-1951-Inflate-Dekompressor werden ausschließlich anhand der öffentlichen Spezifikationen **PKWARE `APPNOTE.TXT` (ISO/IEC 21320-1 Subset)** und **IETF RFC 1951 (`DEFLATE Compressed Data Format Specification version 1.3`)** ohne externe Crates und ohne Inspektion lokaler Host-Binaries implementiert.
- **`0 B` im UEFI-Bootloader (`ferrum-boot`):** Der gesamte `.App`-/ZIP-Code liegt in [`crates/hal-fs`](../../crates/hal-fs) (hinter dem Default-Feature `zip-app`) und im Kernel-VFS; `ferrum-boot` bindet `ferrum-hal-fs` nicht ein.
- **`16-KiB`-Kernel-Stack (`<= 2.048 B` pro Funktion):** Dynamische RFC-1951-Huffman-Tabellen (`288` Literal/Length- + `32` Distanz-Symbole) dürfen **niemals** als große Arrays auf dem Stack liegen. Sämtliche Lookup-/Scratch-Strukturen (`InflateTables`) sowie Dekompressionspuffer liegen auf dem Heap (`Box`/`Vec`), und alle Parser-/Inflate-Einstiegspunkte tragen `#[inline(never)]` (Ziel-Stack-Frame `< 1.024 B`). Auf `slice::sort_by_key` (`4.096-B`-`driftsort_main`) wird verzichtet; Sortierungen nutzen ausschließlich `sort_unstable_by`.
- **Wiederverwendung von `crc32_ieee`:** Für die obligatorische IEEE-802.3-CRC-32-Prüfung jedes entpackten ZIP-Eintrags nutzt `ferrum-hal-fs` direkt [`ferrum_common::kimg::crc32_ieee`](../../crates/common/src/kimg.rs) (`#![forbid(unsafe_code)]`, keine doppelte `1-KiB`-Lookup-Tabelle).

---

## 4. Komponenten & Detaildesign

### 4.1 Fehlercodes & Wire-Mapping (`ferrum-hal-fs` ↔ `vfs.rs` ↔ `fsutils.elf`)

1. **[`crates/hal-fs/src/types.rs`](../../crates/hal-fs/src/types.rs):** Erweiterung von `FsError` und `FsError::as_str()`:
   - `FsError::ReadOnlyAppContainer` → `"read-only .App container"`
   - `FsError::CorruptAppArchive` → `"corrupt .App archive"`
   - `FsError::UnsupportedAppFeature` → `"unsupported .App archive feature"`
2. **[`crates/kernel/src/ipc/gateways/vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs) (`map_fs_err_code`) & `crates/fsutils/src/main.rs` (`fs_err_str`):**
   - `11` ↔ `FsError::ReadOnlyAppContainer` (`"read-only .App container"`)
   - `12` ↔ `FsError::CorruptAppArchive` (`"corrupt .App archive"`)
   - `13` ↔ `FsError::UnsupportedAppFeature` (`"unsupported .App archive feature"`)
   - `VfsEntryWire` und `FERRUM_BOOT_ABI_VERSION` bleiben unverändert.

### 4.2 Cleanroom-ZIP32- & RFC-1951-Modul (`crates/hal-fs/src/zip_app/`)

Neues Modul `pub mod zip_app;` in [`crates/hal-fs/src/lib.rs`](../../crates/hal-fs/src/lib.rs) (komplett ohne `unsafe`):

| Teilmodul | Aufgabe & Sicherheitsgrenzen |
| :--- | :--- |
| `zip_app/mod.rs` | `has_app_extension(name)` (`len > 4`, ASCII-case-insensitives `.app`), `has_zip_magic(magic4)` (`0x0403_4B50` / `0x0605_4B50`), harte Schutzgrenzen: `MAX_APP_ENTRIES = 4_096`, `MAX_APP_CD_BYTES = 512 KiB`, `MAX_APP_ENTRY_UNCOMPRESSED_BYTES = 8 MiB`, `MAX_APP_PATH_DEPTH = 16`, `MAX_APP_ENTRY_PATH_LEN = 240`. |
| `zip_app/index.rs` | `#[inline(never)]` Rückwärtssuche nach `EOCD` (`0x0605_4B50`) im Tail-Fenster (`min(file_size, 22 + 65_535)` B), Validierung von Central Directory (`0x0201_4B50`), Ablehnung von Verschlüsselung (`gp_flags & 1 != 0`), Multi-Disk-/ZIP64-Sentinels und fremden Methoden (`!= 0 && != 8` → `UnsupportedAppFeature`). Zip-Slip-Schutz (weist `..`, `.`, NUL, Steuerzeichen und ungültiges UTF-8 mit `CorruptAppArchive` ab), Synthese impliziter Zwischenordner, MS-DOS-Zeitstempel-Dekodierung, `read_only_attr = true`. |
| `zip_app/inflate.rs` | `#[inline(never)]` Bitstream-Reader & Cleanroom-RFC-1951-Decoder für `BTYPE = 00` (Stored Block mit `LEN == !NLEN`), `BTYPE = 01` (Fixed Huffman §3.2.6) und `BTYPE = 10` (Dynamic Canonical Huffman §3.2.7; `BTYPE = 11` → `CorruptAppArchive`). Heap-allozierte `InflateTables`, striktes Ausgabelimit `expected_uncompressed_size` (bricht bei 1 Byte Überschreitung sofort gegen Zip-Bombs ab). |
| `zip_app/reader.rs` | `#[inline(never)]` Verifiziert den 30-Byte-Local-File-Header (`0x0403_4B50`) an `lh_offset`, berechnet den echten Payload-Start `lh_offset + 30 + lfh_name_len + lfh_extra_len` (unabhängig von der Central-Directory-`extra_len`), liest/entpackt in `Vec<u8>` (`<= 8 MiB`) und prüft `out.len() == uncompressed_size` sowie `crc32_ieee(&out) == entry.crc32`. |

### 4.3 Virtuelle `.App`-Ordnerschicht & Caching in `VfsState` (`crates/kernel/src/fs/`)

- **`MountEntry`-Erweiterung:**
  - `pub app_containers_enabled: bool`: standardmäßig `true` für `mp == "/boot/efi"`, sonst `false`.
  - `app_cache: Option<Box<CachedAppContainer>>`: speichert den geparsten `ZipAppIndex` des zuletzt angesprochenen `.App`-Containers auf diesem Mount sowie einen **`1-Slot`-Payload-Cache** `last_file: Option<(usize, Vec<u8>)>` (`<= 8 MiB`).
  - *Warum `1-Slot`-Payload-Cache?* `cat`, `xxd`, `elfinfo` und `cp` lesen Dateien über `OP_VFS_READ_RANGE` sequentiell in `4-KiB`-Stücken. Durch den `1-Slot`-Cache wird ein Deflate-Stream pro Lesevorgang genau **einmal** entpackt und CRC-geprüft; alle folgenden `4-KiB`-Chunks sind reine $O(1)$-`memcpy`-Kopien aus dem RAM.
- **Pfad-Auflösung (`resolve_app_path`):**
  - Zerlegt `sub` auf Mounts mit `app_containers_enabled` von links nach rechts. Sobald ein Pfadsegment `has_app_extension(seg)` erfüllt und auf `MountedVolume` als `FsNodeKind::File` (`size >= 22`) mit gültigem 4-Byte-ZIP-Magic vorliegt, teilt es den Pfad in:
    - `AppTarget::ContainerRoot { container_sub, file_meta }` (z. B. `/boot/efi/Demo.App`),
    - `AppTarget::Inner { container_sub, file_meta, inner_path }` (z. B. `/boot/efi/Demo.App/Contents/Info.txt`),
    - andernfalls `AppTarget::None` (inkl. Nicht-ZIP-Dateien wie `/boot/efi/notiz.App`).
- **Operationen im `VfsState`:**
  - `read_dir`: Promotet im Elternverzeichnis `*.App`-Dateien mit gültigem 4-Byte-ZIP-Magic zu `FsNodeKind::Directory` (`read_only_attr = true`); listet für `ContainerRoot` und virtuelle Unterordner in `Inner` die direkten Kinder aus `ZipAppIndex`.
  - `stat_path`: Validiert bei `ContainerRoot` lazy den `ZipAppIndex` (meldet bei Defekt sofort `CorruptAppArchive` beim `cd Demo.App` oder `stat Demo.App`) und liefert `FsNodeKind::Directory`; schlägt bei `Inner` den Knoten case-insensitiv im `ZipAppIndex` nach.
  - `read_file_range`: Liefert `IsADirectory` auf `ContainerRoot` und Unterordnern; bedient Dateizugriffe in `Inner` über den CRC-geprüften `1-Slot`-Payload-Cache.
  - `write_file`, `create_dir`, `remove_file`, `remove_dir`:
    - Für jedes `AppTarget::Inner` sowie für `write_file`/`create_dir`/`remove_dir` auf `AppTarget::ContainerRoot`: sofort `Err(FsError::ReadOnlyAppContainer)`.
    - Für `remove_file` auf `AppTarget::ContainerRoot`: auf `/boot/efi` regulär `Err(FsError::ReadOnlyFilesystem)`; auf einem etwaigen `rw`-Mount mit `app_containers_enabled` Cache-Invalidierung + Delegation an `m.volume.remove_file`.

### 4.4 Vorab-Guards in `ipc/gateways/vfs.rs` und Shell-Redirects

1. **`OP_VFS_WRITE_FILE` ([`crates/kernel/src/ipc/gateways/vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs)):** Prüft vor dem pauschalen `/boot/efi`-Stringcheck und vor dem `256-KiB`-Append-Vorablesen per `ctx.vfs.check_write_target(&target, ...)`, ob `target` in/auf einem `.App`-Container liegt, und liefert sofort `FsError::ReadOnlyAppContainer` (Code `11`).
2. **`OP_VFS_COPY_MOVE` ([`crates/kernel/src/ipc/gateways/vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs)):** Prüft bei `is_move == true` (`mv`) **vor** dem Schreiben nach `dst`, ob `src` in einem `.App`-Container (`ReadOnlyAppContainer`) oder auf einem `ro`-Mount (`ReadOnlyFilesystem`) liegt, damit ein abgewiesenes `mv /boot/efi/Demo.App/a.txt /mnt/.../b.txt` keine verwaiste Zieldatei erzeugt (`cp` aus `Demo.App` heraus bleibt regulär erlaubt).
3. **Shell-Redirects `>` / `>>` (`crates/kernel/src/hud/dispatch.rs`):** Prüft `rt.vfs.check_write_target(&canonical, ...)` vor dem `>>`-Vorablesen und vor dem `/boot/efi`-Shortcut, sodass `echo test > /boot/efi/Demo.App/x.txt` präzise `[PIPE-ERR] /boot/efi/Demo.App/x.txt: read-only .App container` meldet.

---

## 5. Verifikationsplan

1. **Synthetische Host-Unit-Tests (`make test` / `cargo test -p ferrum-hal-fs`):**
   - Komplett in Rust erzeugte ZIP-Testvektoren (keine Binär-Fixtures im Git): leeres ZIP (`EOCD`-only), `Stored`-Dateien (Method `0`), `Deflate`-Dateien (Method `8`: Uncompressed-, Fixed-Huffman- und Dynamic-Huffman-Blöcke inkl. `32-KiB`-LZ77-Backreferences), verschachtelte Pfade ohne explizite Ordner-Records, abweichende `extra_field_len` zwischen Central Directory und Local File Header.
   - Negativ- & Härtungstests: `notiz.App` ohne ZIP-Magic bleibt `FsNodeKind::File`; gültiges 4-Byte-Magic mit defektem `EOCD` → `CorruptAppArchive`; manipulierte CRC-32 → `CorruptAppArchive`; Zip-Slip (`../escape.txt`) → `CorruptAppArchive`; Zip-Bomb (`> 8 MiB`) → Abbruch ohne Überallokation; Verschlüsselung / BZip2 → `UnsupportedAppFeature`.
2. **Qualitäts-, Stack- & Bootloader-Gates:**
   - `make check` & `make clippy` (inkl. featurelosem `cargo clippy -p ferrum-kernel --lib -- -D warnings`).
   - `make esp-release` inkl. `python3 scripts/check-stack-sizes.py` (`<= 2.048 B` je Funktion, `kernel_main <= 1.536 B`) und `0 B` Differenz in `ferrum-boot`.
3. **End-to-End-QEMU-Test (`/boot/efi/Demo.App` auf FAT32-ESP, `-smp 1` & `-smp 2`):**
   - `Demo.App` (echtes Deflate-ZIP mit `Contents/Info.txt`) + `Plain.App` (Textdatei ohne ZIP-Magic) auf der Test-ESP:
     - `ls -l /boot/efi` zeigt `dr ... Demo.App/` und `-r ... Plain.App`.
     - `cd /boot/efi/Demo.App`, `ls`, `cat Contents/Info.txt`, `cd ..` funktionieren lückenlos.
     - `touch neu.txt`, `write Contents/Info.txt x`, `mkdir sub`, `rm Contents/Info.txt`, `rmdir Contents` und `echo x > Contents/Info.txt` brechen jeweils mit `read-only .App container` ab.
