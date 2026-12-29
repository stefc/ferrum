# M9 – Phase 5: Dateisystem-Shell (`cd`, `pwd`, `ls`, `cat`, `mount`, Schreibbefehle), dynamischer Prompt & Referenz-Assets

**Master-Plan:** [`M9.md`](M9.md) · **Vorherige Phase:**
[`M9-phase-4-vfs-automount-boot-efi.md`](M9-phase-4-vfs-automount-boot-efi.md) · **Nächste Phase:**
[`M9-phase-6-scrollback-tab-completion-qemu.md`](M9-phase-6-scrollback-tab-completion-qemu.md)  
**Ziel-Release:** `v0.9.0` · **Voraussetzungen:** Phase 1 (`shell/`-Modulstruktur), Phase 4 (`VfsState` &
`/boot/efi`)

---

## 1. Zielsetzung & Motivation

Phase 5 stellt dem Nutzer im „Forge Glass“-HUD die geforderten Dateisystem-Befehle (**`cd`**, **`pwd`**,
**`ls`**, **`cat`**) sowie die ergänzenden Sprint-9-Werkzeuge für Mounts, Metadaten und kontrollierte
Schreibtests auf **exFAT**-Volumes (während `/boot/efi` als Read-Only-FAT32 eingehängt ist) bereit, zeigt das
aktuelle Arbeitsverzeichnis live im Shell-Prompt an und legt vorbereitende Referenz-Assets (WAV & Font/Text)
für die kommenden Sprints auf den Test-Partitionen ab.

---

## 2. Betroffene Dateien

- **`crates/kernel/src/shell/{mod.rs,fs_cmds.rs}`:** Implementierung und Routing aller Dateisystem-Befehle.
- **`crates/kernel/src/hud_loop.rs`:** Dynamische Prompt-Darstellung `ferrum@<modell> <cwd> >` (mit smarter
  Pfad-Kürzung `…/<letzte_segmente>` bei sehr tiefen Verzeichnissen, damit die Eingabezeile auf `1280×800`
  stets genug Platz behält).
- **`scripts/{init-usb.sh,update-usb-efi.sh,make-usb-img.sh,make-qemu-test-disks.py}`:**
  - `init-usb.sh` und `update-usb-efi.sh` richten auf dem physischen Test-USB-Stick automatisch die zweite
    **`512-MiB`-exFAT-Partition** (`PARTLABEL=FERRUM-TEST`, `LABEL=FERRUM-DATA`, GPT-Typ
    `Microsoft Basic Data`) ein (`make-usb-img.sh` unterstützt dies analog über `EXFAT_SIZE_MIB=512`, während
    der Default `0` das schlanke `64-MiB`-CI-Release-Image erhält).
  - Ablage kompakter Test-/Referenz-Assets (`README.TXT`, `CHIME.WAV`, `FONT.FGF`) auf der exFAT-Partition
    (sowie optional unter `/EFI/FERRUM/` auf der ESP) im USB-/QEMU-Test-Rig.

---

## 3. Spezifikation der Shell-Befehle (`crates/kernel/src/shell/fs_cmds.rs`)

### 3.1 Kernbefehle (`pwd`, `cd`, `ls`, `cat`)

1. **`pwd`**
   - Gibt das aktuelle kanonische Arbeitsverzeichnis (`vfs.cwd()`) aus (direkt nach dem Boot: `/`; nach
     `cd /boot/efi`: `/boot/efi`).
2. **`cd [pfad]`**
   - `cd` ohne Argument wechselt nach `/boot/efi` (falls gemountet, sonst `/`), `cd /` nach `/`, `cd -`
     wechselt in das vorherige Arbeitsverzeichnis (`prev_cwd`).
   - Unterstützt relative (`cd EFI/BOOT`, `cd ..`) und absolute Pfade
     (`cd /boot/efi/System/Library/CoreServices`), prüft per `vfs.stat_path`, dass das Ziel existiert und ein
     Verzeichnis (`FsNodeKind::Directory`) ist, und übernimmt die kanonische Schreibweise in den Prompt.
3. **`ls [-l] [-a] [pfad]`**
   - Ohne `pfad`: listet `vfs.cwd()`. Funktioniert sowohl auf virtuellen Knoten (`/`, `/boot`, `/mnt`) als
     auch in FAT32-/exFAT-Verzeichnissen (und zeigt bei Übergabe eines Dateipfads dessen Einzel-Eintrag).
   - Standard-Ansicht: kompakte, mehrspaltige bzw. übersichtliche Darstellung mit `/` hinter Verzeichnissen
     (Verzeichnisse zuerst, alphabetisch per `sort_unstable_by` ohne Stack-lastiges `driftsort_main`!).
   - `-l`: Typ (`d`/`-` + `r`/`w`), Größe (`B` / `KiB` / `MiB`), Änderungszeit (`YYYY-MM-DD HH:MM`) und
     Dateiname (inkl. UTF-8-Umlauten aus dem 106-Glyphen-Atlas); `-a` blendet zusätzlich versteckte Dotfiles
     (`.VolumeIcon.icns`, `.disk_label*`) ein (Hinweis: optional Dotfiles auf `/boot/efi` auch direkt oder mit
     `-a` sauber sichtbar).
4. **`cat <datei> [-n] [--head <zeilen>] [--hex]`**
   - Streamt die Datei stückweise über einen kleinen Heap-Puffer (`4 KiB`, `0 B` großes Stack-Array!) statt
     riesige Dateien komplett in den RAM zu laden.
   - **Binär- & Konsolen-Schutz:** Erkennt Binärdateien (z. B. `BOOTX64.EFI` oder `kernel.a1278` anhand von
     NUL-Bytes / Steuerzeichen in den ersten `512 B`) automatisch und bricht ohne `--hex` mit einem klaren
     Hinweis (`[FS] binary file (514 KiB) - use 'cat --hex <file>'`) nach einer kompakten Vorschau ab, statt
     tausende unlesbare Zeilen ins Terminal zu schreiben; mit `--hex` wird ein sauberer 16-Byte-Hex+ASCII-Dump
     (standardmäßig erste `256 B` bzw. `--head N`) ausgegeben.
   - Für Textdateien (`FERRUM.TXT`, `<MODELL>-hardware.txt`, `<MODELL>-*-boot.log`) werden `\r\n` und `\n`
     sauber zeilenweise ausgegeben (mit Deckelung z. B. `256` Zeilen pro Aufruf + Hinweis auf `--head`/Offset,
     blätterbar über Scrollback aus Phase 6!).

### 3.2 Mount- & kontrollierte Schreibbefehle (Sprint-9-Checkliste)

- **`mount` / `df`:** Zeigt alle aktiven Mountpoints (`/boot/efi -> usb0p1 [FAT32 'FERRUMOS', ro, 33 MiB]`
  usw.) inkl. Clustergröße und freiem Speicher.
- **`mount [--rw] <part> <ziel>` & `umount <ziel>`:** Hängt eine weitere FAT32- oder exFAT-Partition (z. B.
  `mount usb1p1 /mnt/usb` oder `mount --rw sata1p3 /mnt/test`) ein bzw. flusht und hängt sie sauber aus.
- **`stat <pfad>`:** Zeigt exakte Dateigröße, Zeitstempel, Attribute und Dateisystemtyp.
- **`mkdir <pfad>`, `write <datei> <text...>` (Alias `touch <datei>` bei leerem Text), `rm <datei>`,
  `rmdir <pfad>`:**
  - Arbeiten ausschließlich auf `MountMode::ReadWrite`-**exFAT**-Mounts (`FERRUM-TEST` / freigegebene
    Wechselmedien-exFAT-Partition) und rufen nach dem Schreibvorgang `sync()` auf, sodass Änderungen sofort
    crashsicher auf dem Medium landen.
  - Auf `/boot/efi` (`FAT32, ro`), jedem anderen FAT32-Volume oder geschützten Partitionen liefern sie eine
    klare Fehlermeldung `[FS] read-only / write-protected`.

---

## 4. Vorbereitende Referenz-Assets auf Partitionen (Sprint 9 → Sprints 11/12)

Gemäß [`docs/roadmap.md`](../roadmap.md) („Nerd-Font-Datei und WAV-Datei auf die Partition legen“):
- `scripts/make-usb-img.sh` und `scripts/make-qemu-test-disks.py` legen unter `/EFI/FERRUM/` (bzw. auf dem
  exFAT-Testvolume) ein kleines, lizenzsauberes Referenzpaket ab:
  - `README.TXT` (UTF-8-Testtext inkl. `ä ö ü Ä Ö Ü ß € ° µ`)
  - `CHIME.WAV` (kompakter prozedural beim Build erzeugter `16-Bit 48-kHz`-PCM-WAV-Testclip, z. B. `~32 KiB`,
    ideal für `stat`/`cat --hex` in M9 und direkt nutzbar für den WAV-Parser in M11!)
  - `FONT.FGF` (kompaktes Glyphen-/Font-Test-Asset über `scripts/fgf-encoder.py` bzw. Metadaten-Stub für
    M12/M13).
- Keine Binär-Blobs werden ins Git-Repository eingecheckt (`AGENTS.md`-Invariante!); die kleinen Testdateien
  werden deterministisch beim Image-Build in `target/` bzw. `/tmp/` generiert.

---

## 5. Pflicht-Unit-Tests (Phase 5)

- **Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
  1. `shell::fs_cmds::cd_pwd_ls_and_cat_text_workflow`: Kompletter In-Memory-Durchlauf
     `pwd ("/") -> ls / -> cd /boot/efi -> pwd -> ls -> cat FERRUM.TXT -> cd EFI/BOOT -> cd - ("/boot/efi")`.
  2. `shell::fs_cmds::cat_detects_binary_elf_and_supports_hex_mode`: Prüft, dass Binärdaten (`\x7FELF...`)
     ohne `--hex` abgefangen und mit `--hex` sauber als Hex/ASCII formatiert werden.
  3. `shell::fs_cmds::write_mkdir_rm_blocked_on_fat32_boot_efi_and_allowed_on_rw_exfat_mount`: Verifiziert
     `ReadOnlyFilesystem`-/Schreibschutz auf `/boot/efi` (FAT32) und erfolgreichen Roundtrip auf `/mnt/test`
     (**exFAT**).
