# Milestone M14 – Phase 1: Stack-Headroom (`[TD-46]` `#77`), `uutils`-Basis-Befehle & Shell-Stresstests

## 1. Zielsetzung

Schafft zunächst über `[TD-46]` ([#77](https://github.com/stefc/ferrum/issues/77)) wieder sicheren
Stack-Headroom an den beiden engsten Kernel-Funktionen (`build_renderer_boxed = 2.048 B`,
`dispatch_sysinfo_ro = 2.024 B`) und vervollständigt anschließend die interaktive FerrumOS-Shell für Release
`v1.0` um alle in [`docs/roadmap.md`](../roadmap.md) (Sprint 14) geforderten Basis-Befehle mit konsistenten
`uutils`-orientierten Optionen (Cleanroom-Entwurf anhand öffentlicher POSIX-/Coreutils-Spezifikationen),
sauberer Fehlerbehandlung/Exit-Codes sowie Stresstests für viele Dateien und lange Ausgaben.

## 2. Betroffene Crates & Dateien

- **`[TD-46]` (`#77`) – `crates/kernel/src/graphics/{block_glyphs.rs,box_drawing.rs}`,
  `crates/kernel/src/feterm/render.rs`, `crates/kernel/src/hud/mod.rs` & `crates/kernel/src/ipc/gateway.rs`:**
  - Gemeinsamer `8-B`-Referenz-Kontext `&mut ClipSurface<'_>` (Pixel-Buffer, Stride, Clip-Rechteck) für
    `block_glyphs.rs`, `box_drawing.rs` und `feterm/render.rs`, um Parameterlisten zu entschlacken und
    Stack-Spills im Renderer zu reduzieren.
  - Gezielte Stack-Entlastung von `build_renderer_boxed` (aktuell `2.048 B` → Ziel `< 1.800 B`) und
    `dispatch_sysinfo_ro` (aktuell `2.024 B` → Ziel `< 1.700 B`) über `#[inline(never)]`-Sub-Helper bzw.
    In-Place-Initialisierung ohne Vergrößerung des `.bss`-Segments.

- **`crates/shellutils/src/applets/echo.rs` (NEU) & `crates/shellutils/applets.txt`:**
  - Neues Ring-3-Applet **`echo`** (`CAP_BIT_TTY_OUT = 0x0001`, `4` Stack-Seiten):
    - Unterstützt `-n` (kein abschließendes `\n`), `-e` (Escape-Sequenzen `\n`, `\r`, `\t`, `\\`, `\0`,
      `\xHH`, `\e`/`\x1b` für ANSI/FeTerm-Tests), `-E` (Escapes deaktivieren, Default) und `--`.
    - Saubere Behandlung leerer Argumente, kombinierter Flags (`-ne`) und Streaming über `BufWriter` ohne
      künstliche Kurzzeilen-Kappung.
- **`crates/fsutils/src/applets/` (`ls.rs`, `cat.rs`, `cd.rs`, `pwd.rs`, `cp.rs`, `mv.rs`, `rm.rs`,
  `mkdir.rs`,
  `touch.rs`, `rmdir.rs`, `common.rs`):**
  - **`ls`:** Ergänzt `-h` (menschenlesbare Größen `KiB`/`MiB`), `-1` (ein Eintrag pro Zeile), `-r`
    (umgekehrte Sortierung), `-S` (Sortierung nach Größe) und Unterstützung mehrerer Pfad-Argumente sowie
    Erhöhung/Streaming über `MAX_LS = 128` hinaus für Verzeichnisse mit vielen Dateien.
  - **`cat`:** Unterstützt mehrere Datei-Argumente (`cat f1 f2 ...`), `-n` (Zeilennummern), `-b`
    (nicht-leere Zeilen nummerieren), `-s` (aufeinanderfolgende Leerzeilen zusammenfassen) sowie
    vollständiges Chunk-Streaming ohne `16-KiB`-/`256`-Zeilen-Abbruch (behält `--head N` und `--hex` bei).
  - **`cd` & `pwd`:** `cd` ohne Argument wechselt nach `/root` (sofern vorhanden, sonst `/`), `cd -`
    wechselt ins vorherige Verzeichnis (`OLDPWD`), `cd ~` expandiert auf `/root`; `pwd` akzeptiert `-P`/`-L`.
  - **`mkdir` & `rmdir`:** `mkdir -p` (rekursive Elternanlage ohne Fehler bei existierendem Ordner), `-v`,
    mehrere Pfade; `rmdir -p` (leere Eltern mitlöschen) und mehrere Pfade.
  - **`rm`, `cp`, `mv`, `touch`:**
    - `rm`: `-r`/`-R` (rekursives Löschen von Verzeichnisbäumen mit Zyklus-/Tiefen-Schutz `MAX_DEPTH = 16`),
      `-f` (keine Fehlermeldung bei fehlender Datei, Exit `0`), `-v`, mehrere Pfade.
    - `cp`: `-r`/`-R` (rekursives Kopieren), `-f`, `-v`, Kopieren in ein bestehendes Zielverzeichnis
      (`cp a b dir/`).
    - `mv`: `-f`, `-v`, Verschieben in ein Zielverzeichnis (`mv a dir/`) sowie sauberes Cross-Mount-Fallback
      (Copy + Delete unter `WPROT`).
    - `touch`: mehrere Datei-Argumente in einem Aufruf (`touch a b c`).
- **`crates/shellutils/src/applets/{clear.rs,help.rs}` & `crates/coreutils/src/applets/power.rs`:**
  - `clear`: Standard-Screen + optional `-x` (Scrollback erhalten); `help`: gruppierte Übersicht nach
    Kategorien (`Dateisystem`, `Shell & Filter`, `System & Speicher`, `Hardware & Storage`, `Prozesse & IPC`,
    `HUD & Grafik`) sowie gezielte Detailhilfe `help <befehl>`.
  - `reboot` & `poweroff`: verifizieren, dass beide direkt aufrufbar sind, vor dem ACPI-S5-/Reset-Aufruf
    einen vollständigen `VFS`-/`Storage`-`FLUSH` auslösen und klare Status-/Fehlerausgaben liefern.
- **`crates/kernel/src/shell/completion.rs` & `crates/kernel/src/hud/dispatch.rs`:**
  - `echo` in Tab-Completion und Dispatcher-Registry (via `__discover`) verifizieren; konsistente
    Exit-Code-Weitergabe (`$?`) prüfen.

## 3. Pflicht-Unit- & Stresstests

- **Host-Unit-Tests (`cargo test -p ferrum-kernel --lib` &
  `ferrum-fsutils`/`ferrum-shellutils`/`ferrum-coreutils`):**
  - `ClipSurface`-Clip-Bounds-Tests für `block_glyphs.rs`, `box_drawing.rs` und `feterm/render.rs` (inkl.
    Rand-/Null-Dimension-Clipping ohne Panics).
  - `echo`-Flag- und Escape-Parser (`-n`, `-e`, `-E`, `-ne`, `\x1b[31m`, `--`, unbekanntes Flag wird als Text
    ausgegeben wie in `uutils`/`POSIX`).
  - `ls`-Sortier-Komparatoren (`-r`, `-S`), `cat`-Optionen (`-n`, `-b`, `-s`), `mkdir -p`-Pfadzerlegung
    (`/a/b/c` → `["/a", "/a/b", "/a/b/c"]`), Zielpfad-Auflösung bei `cp`/`mv` in Zielverzeichnisse.
  - Negativ- & Fehlerfälle: `rm` auf Verzeichnis ohne `-r` → Exit `1`, `rm -f` auf fehlende Datei → Exit `0`,
    Schreibzugriff auf Read-Only `/boot/efi` → sauberer `ReadOnly`-Fehler ohne Panic.
- **QEMU-Stresstests (auf `/mnt/data` `exFAT`):**
  - Anlegen von `> 150` Dateien in einem Testverzeichnis, `ls -la`, `ls -S -r`, `mkdir -p a/b/c/d`,
    `cp -r`, `rm -rf`, `cat` einer `> 64-KiB`-Datei und lange `echo`-/`ls`-Ausgaben über `FeTerm`-Scrollback.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy` (`-D warnings`),
  `make image-release` (`check-stack-sizes.py <= 2.048 B` mit nachweislich reduziertem Frame für
  `build_renderer_boxed < 1.800 B` und `dispatch_sysinfo_ro < 1.700 B`,
  `check-driver-isolation.py --strict == 0`, `check-isa-gates.py` `0` verbotene Opcodes in
  `fsutils.elf`/`shellutils.elf`/`coreutils.elf`) und `smoke-test-qemu.py` **`13/13 PASS`** (inkl. neuer
  `echo`- und Multi-Flag-Checks).
