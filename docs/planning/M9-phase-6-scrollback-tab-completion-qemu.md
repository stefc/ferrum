# M9 – Phase 6: Konsolen-Scrollback, `Option + ←/→`, `Tab`-Completion & Multi-Target-QEMU-Verifikation (`[UX-01]`, `[UX-02]`, §10)

**Master-Plan:** [`M9.md`](M9.md) · **Vorherige Phase:**
[`M9-phase-5-shell-fs-commands-assets.md`](M9-phase-5-shell-fs-commands-assets.md)  
**Ziel-Release:** `v0.9.0` · **Abgedeckte Backlog-Tickets:** `[UX-01]`, `[UX-02]`, Backlog §10
(`Option + Left/Right` wortweises Springen)

---

## 1. Zielsetzung & Motivation

Phase 6 rundet Milestone 9 durch die beiden wichtigsten Shell-Bedienbarkeits-Pakete aus dem Backlog sowie das
vollständige **Multi-Target-QEMU-Verifikations-Rig** für FAT32 und exFAT ab:

1. **Konsolen-Scrollback & Standard-Editier-Shortcuts (`[UX-02]`):**
   Macht mehrzeilige Ausgaben von `ls -l /boot/efi` und `cat /boot/efi/<MODELL>-hardware.txt` über
   `PageUp`/`PageDown` sowie `Shift + ↑/↓` im „Forge Glass“-Konsolenband flüssig durchblätterbar (inkl.
   kompakter Scroll-Positionsanzeige `[-18L]` und automatischem Snap-to-Bottom bei normaler Eingabe) und
   aktiviert `Ctrl+L` (Clear), `Ctrl+C` (Zeile verwerfen), `Ctrl+U` (links vom Cursor löschen) und `Ctrl+W`
   (Wort links löschen).
2. **Wortweises Springen im Prompt per `Option + ←` / `Option + →` (Backlog §10):**
   Erlaubt schnelles Navigieren durch lange Dateipfade wie
   `cat /boot/efi/System/Library/CoreServices/boot.efi` per `Option + Left/Right` (MacBook `05AC:*`) bzw.
   `Alt + Left/Right` (PC-Tastatur) unter sauberer Beachtung von `/`, `-`, `.`, Leerzeichen und mehrbytigen
   UTF-8-Umlauten (`äöüß€`).
3. **Kontextsensitive `Tab`-Completion & Live-Befehlsfärbung (`[UX-01]`):**
   Vervollständigt auf `Tab` im ersten Token Shell-Befehle (`ca<Tab>` → `cat `), bei Storage-/Mount-Befehlen
   Blockgeräte/Partitionen (`usb0p1`, `sata1p3`, `nvme0n1p3`) und bei Dateisystem-Befehlen (`cd`, `ls`, `cat`,
   `stat`, `mkdir`, `write`, `rm`, `rmdir`) direkt echte Verzeichnis- und Dateipfade aus dem `Vfs` (`/b<Tab>`
   → `/boot/`, `/boot/e<Tab>` → `/boot/efi/`, `cat /boot/efi/FER<Tab>` → `cat /boot/efi/FERRUM.TXT`). Färbt
   außerdem das erste Befehlswort im Prompt dezent grünlich (bekannter Befehl) bzw. bernsteinfarben
   (unbekannter Befehl) unter voller Wahrung des kontrastinvertierenden Ember-Cursors
   (`best_contrast_ink_rgb`).
4. **Erweitertes QEMU-Test-Rig (`FAT32` + `exFAT`, `512 B` & `4Kn`, `xHCI`/`EHCI`/`OHCI`):**
   Testet alle M9-Pfade automatisierbar über `a1278`, `a1502` (`512 B` & `4Kn` NVMe) und `a1181` (Core 2 Duo +
   `EHCI` & `OHCI` Full-Speed-USB-Stick).

---

## 2. Betroffene Dateien

- **`crates/kernel/src/input/keymap.rs`:** Neue `SpecialKey`-Varianten (bzw. Modifier-Auswertung) `WordLeft`,
  `WordRight`, `ScrollLineUp` (`Shift + ↑`), `ScrollLineDown` (`Shift + ↓`), `PageUp`, `PageDown`, `Tab`,
  `CtrlU`, `CtrlW`.
- **`crates/kernel/src/tty/{mod.rs,ldisc.rs}`:**
  - `TtySessionServer`: `scroll_offset_lines: usize`, `scroll_up(n)`, `scroll_down(n)`, `reset_scroll()`,
    fensterbasierter Slice-Zugriff für das HUD-Konsolenband.
  - `LineDiscipline`: UTF-8-sichere Wortgrenzen-Navigation (`move_word_left`, `move_word_right`),
    `delete_word_left` (`Ctrl+W`), `delete_to_line_start` (`Ctrl+U`), `replace_token_at_cursor(...)` für
    `Tab`-Completion.
- **`crates/kernel/src/shell/completion.rs` (NEU):** Kontextsensitiver Completion-Provider (Befehlsliste,
  Subcommands, `BlockSubsystem`-Gerätenamen, `VfsState`-Pfad-Lookup mit `/` hinter Verzeichnissen und
  Longest-Common-Prefix bei Mehrfachtreffern).
- **`crates/kernel/src/hud_loop.rs`:** Dirty-Row-Rendering für Scrollback-Offset + dezente
  Scroll-Badge-Anzeige + Live-Befehls-Token-Färbung im Prompt (`best_contrast_ink_rgb` bleibt auf der
  Cursor-Zelle aktiv!).
- **`scripts/{make-qemu-test-disks.py,run-qemu.sh}`:** Erzeugt auf den temporären QEMU-Testmedien
  (`/tmp/ferrum-qemu-*.raw`) neben `Apple-APFS` (Write-Guard-Test) und der Read-Only-`FAT32`-ESP eine
  dedizierte **exFAT-Testpartition** (`FERRUM-TEST`, inkl. `NoFatChain`-Datei, Unterordnern, Umlaut-Dateiname,
  `CHIME.WAV` & `FONT.FGF`).

---

## 3. Wichtige UX- & Hardware-Invarianten

- **Wortgrenzen-Definition für Dateipfade (`Option + ←/→` & `Ctrl+W`):**
  Als Wortzeichen gelten ASCII-Alphanumerik (`a-z`, `A-Z`, `0-9`), `_` sowie alle Nicht-ASCII-UTF-8-Codepoints
  (`äöüß€`); Trenner wie `/`, ` `, `-`, `.` begrenzen Pfadsegmente natürlich, sodass `Option + ←` in
  `/boot/efi/EFI/BOOT/kernel.a1278` Schritt für Schritt an `a1278` → `kernel` → `BOOT` → `EFI` → `efi` →
  `boot` anhält!
- **Keine I/O-Blockade beim Tippen:**
  Live-Syntax-Färbung im Prompt prüft ausschließlich das **Befehlswort im RAM** (`O(1)`/`O(k)` gegen die
  statische Befehlstabelle — **0** Disk-Zugriffe beim normalen Tippen!). Disk-/VFS-Lookups für Pfade finden
  **nur** bei explizitem Druck auf `Tab` statt.
- **QEMU-`OHCI`-Verifikation für `A1181` (`[TD-06]`):**
  `scripts/run-qemu.sh` unterstützt im `QEMU_TARGET=a1181`-Profil optional `-device pci-ohci,id=ohci` +
  `-device usb-storage,bus=ohci.0,...`, damit der neue `OHCI`-Bulk-BOT-Pfad lokal echte Sektor-DMAs und
  FAT32/exFAT-Mounts unter `-cpu core2duo` ausführt.

---

## 4. Pflicht-Unit-Tests & End-to-End-Matrix (Phase 6)

1. **Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
   - `tty::ldisc::tests::option_arrow_jumps_utf8_words_and_path_segments`: Prüft `Option + ←/→` und
     `Ctrl+W`/`Ctrl+U` auf `"cat /boot/efi/gruß-äöü€.txt"`.
   - `tty::tests::scrollback_clamps_to_ring_bounds_and_snaps_back_on_input`: Prüft `PageUp`/`PageDown` und
     Auto-Reset bei Tastendruck.
   - `shell::completion::tests::completes_commands_mountpoints_and_vfs_paths_with_lcp`: Prüft eindeutige
     Vervollständigung (`ca` → `cat `), Longest-Common-Prefix bei mehreren Boot-Logs (`A1278-20261227-`) und
     `/`-Suffix bei Verzeichnissen (`/boot/ef` → `/boot/efi/`).
2. **QEMU-End-to-End-Abnahmeläufe:**
   - **`QEMU_TARGET=a1278`:** Auto-Mount `/boot/efi` (`FAT32, ro`), `cd`/`pwd`/`ls`/`cat FERRUM.TXT`, Mount &
     Read/Write-Roundtrip auf `exFAT`-Partition (`sata1p3` / `usb0p3`), `WPROT`-Abweisung auf `/boot/efi` und
     `Apple-APFS`.
   - **`QEMU_TARGET=a1502` (`512 B` & `4Kn` NVMe auf Bus `04`):** `/boot/efi`-Mount + `exFAT`-Read/Write auf
     `4096-B`-Sektoren + sauberer `NVMe FLUSH` & `CC.SHN` bei `poweroff`.
   - **`QEMU_TARGET=a1181` (`-cpu core2duo`):** `0` AVX/SSE4.1-Instruktionen, `/boot/efi` über `EHCI` &
     `OHCI`-USB-Massenspeicher lesbar.
