# Milestone M13 – Phase 5: Scrollback, Input (`Cmd+Space` `#29`), Streaming-Pipes (`#51`) & Nerd-Font-Shell-Gerüst (`#11`)

## 1. Zielsetzung

Verbindet `FeTerm` mit einer vollständigen Tastatur- und Scrollback-Pipeline (inkl. US-MacBook-Layout &
`Cmd + Space` Live-Toggle aus [#29](https://github.com/stefc/ferrum/issues/29)), hebt das bisherige
`64-KiB`-Stdin-Pufferlimit bei Shell-Pipelines durch echtes `SharedMem`-/`Lease`-Streaming mit Backpressure
auf (`[TD-28]` [#51](https://github.com/stefc/ferrum/issues/51)) und liefert das neue Shell-Gerüst mit
farbigem Nerd-Font-Prompt, erweitertem Zeilen-Editor, Quoting-/Variablen-Befehlsparser sowie den
Ring-3-Applets `uname` (`[UX-09]` [#11](https://github.com/stefc/ferrum/issues/11)) und `fonts`.

## 2. Betroffene Crates & Dateien

- **Tastatureingabe, Scrollback & US/DE-Live-Toggle (`crates/kernel/src/input/`,
  `crates/kernel/src/tty/{ldisc.rs,vim_cmd.rs}` & `crates/kernel/src/hud/`, `#29`):**
  - **US-Tastatur & `Cmd + Space` (`#29`):** Ergänzt `MacUsAnsi` und `LayoutPolicy::AutoUs` in
    `crates/kernel/src/input/keymap.rs` (`Cmd + Left/Right` → `Home`/`End` auf Apple-Topcases `05AC:*` auch
    ohne deutschen `0x35`/`0x64`-ISO-Tausch) sowie den globalen Shortcut **`Cmd + Space`** (nur bei
    `KeyAction::Press` ohne `Ctrl`/`Alt`): schaltet verzögerungsfrei zwischen `DE` (`AutoDe`) und `US`
    (`AutoUs`) um, ruft `KeymapState::reset()` für offene Dead-Keys/Typematic auf und aktualisiert das
    Layout-Badge im HUD/Prompt.
  - **Terminal-Input-Modi:** Im `?1049h` Alternate Screen / Raw-TUI-Modus kodiert `FeTerm` Pfeil-, Funktions-
    und Modifiertasten gemäß `DECCKM` (`?1h`), Bracketed Paste (`?2004h`) und progressivem `CSI-u`-Subset
    direkt in den Eingabestrom des Vordergrundprozesses; im Primary-Stream-Modus bleiben `PgUp`/`PgDn`,
    `Fn+↑/↓`, `Shift+↑/↓` Smooth-Scrolling sowie der `:vim`-Normal-Mode (`j`/`k`, `gg`/`G`, `/pattern`,
    `yy`/`p` plus neu **`:hex`** / **`:rect`** zum Live-Wechsel zwischen Rechteck- und Honeycomb-Viewport!)
    voll erhalten.
  - **Zeilen-Editor (`LineDiscipline`):** In-Place-Cursor-Navigation (`←`/`→`, `Home`/`End`, Wort-Sprünge
    `Opt+←/→` bzw. `Alt+B`/`Alt+F`, `Backspace`/`Delete`, `Ctrl+A`/`E`/`U`/`K`/`W`/`L`), deduplizierte
    Befehls-Historie (`↑`/`↓` + `Ctrl+R` inkrementelle Rückwärtssuche) und kontextsensitive Tab-Completion
    (Befehle + VFS-Verzeichnisse/Dateien).
- **Streaming-fähige `SharedMem`-/`Lease`-Pipes ohne `64-KiB`-Limit (`crates/kernel/src/ipc/`,
  `crates/user-rt/` & `crates/shellutils/`, `[TD-28]` `#51`):**
  - Ersetzt die starre `64-KiB`-Komplettpufferung in `OP_EXEC_READ_STDIN` durch einen seitenbasierten
    `SharedMem`-SPSC-Pipe-Ringpuffer (`16..32 KiB` pro Kante mit Reader-/Writer-Wakeup über den präemptiven
    `PerCpuRunQueue`-Scheduler und sauberem `EOF`/`EPIPE`-Abbruch, wenn `head` früh beendet!).
  - Ermöglicht nebenläufige Multi-Stage-Pipelines (`cat large.bin | xxd | head`,
    `cat big.log | grep pattern | wc`) über beliebig große Dateien (`>> 64 KiB`, z. B. `512 KiB`–`4 MiB` auf
    `/boot/efi` oder `/mnt/data`) bei konstant kleinem RAM-Footprint.
- **Shell-Gerüst & Farbiger Nerd-Font-Prompt (`crates/kernel/src/shell/` & `crates/shellutils/`):**
  - **Farbiger Nerd-Font-Prompt:** Nutzt echte Nerd-Font-PUA-Icons und Truecolor-/OKLab-Akzente aus
    `jetbrains-mono.fgf`:
    - **Links (`PROMPT`):** Modell-Pill mit Hardware-Icon + `ferrum@a1181`..`ferrum@a1502` (modellsynchron
      gemäß `AGENTS.md`!), aktives Arbeitsverzeichnis mit RW-Ordner- bzw. RO-Lock-Icon (`/boot/efi`),
      Layout-Indikator (`DE`/`US`) und farbcodiertes Prompt-Symbol (`✓` Grün bei `$? == 0`, `✗ <code >`
      Ember-Rot bei Fehler).
    - **Rechts (`RPROMPT`):** Ausführungsdauer des letzten Befehls (`µs`/`ms` + `RDTSC`-Zyklen mit Uhren-Icon)
      und aktiver Kompass-Session-Slot (`N..NW`).
  - **Shell-Befehlsparser:** Host-getesteter Tokenizer & AST für Single-Quotes `'...'`, Double-Quotes `"..."`,
    Backslash-Escapes `\ `, Umgebungsvariablen-Expansion (`$?`, `$PWD`, `$MODEL`, `$TERM` = `feterm`,
    `$LAYOUT`), Befehlsverkettung (`;`, `&&`, `||`), Multi-Stage-Pipelines (`|`) und Dateiumleitungen (`>`,
    `>>`).
- **Cleanroom-`uname` (`[UX-09]` `#11`) & `fonts`-Showcase (`crates/coreutils/` & `crates/hudutils/`):**
  - **`uname` (`#11`, Cleanroom `#![no_std]` in `coreutils.elf` + Host-Modul):** Unterstützt `-s`, `-r`, `-v`,
    `-m`, `-p`, `-i`, `-o`, `-a` (einzeilig) und `-A`/`--all-labeled` (mehrzeilig beschriftet) in kanonischer
    Feldreihenfolge; gibt im GOP-Terminal `ϜerrumΩΣ` aus (gerendert über `jetbrains-mono.fgf` / `boot.fgf`),
    während der serielle `COM1`-Spiegel automatisch allokationsfrei zu ASCII `FerrumOS` transliteriert.
  - **`fonts` / `feterm` (`hudutils.elf`):** Kompaktes Diagnose- und Showcase-Applet, das geladene
    `.fgf`-Dateien (`boot.fgf` `Tier 1`, `jetbrains-mono.fgf` `Tier 2/3`), `CRC-32`-Status,
    `FgfGlyphCache`-Hit-Rate, Nerd-Font-PUA-Icons (`1x`/`2x`), Ligaturen (`->`, `=>`, `!=`),
    `Italic`/Curly-Underline und OKLab-Zellgradienten ausgibt.

## 3. Pflicht-Unit-Tests

- `input::keymap::tests::mac_us_ansi_and_cmd_space_toggle_reset_dead_keys_cleanly`: Prüft `MacUsAnsi` (kein
  `0x35`/`0x64`-Swap, `Cmd+Left/Right` → `Home`/`End`) sowie `Cmd + Space` `DE <-> US` inkl. Dead-Key-Reset
  (`#29`).
- `ipc::pipe_stream::tests::streams_1mib_payload_with_backpressure_and_early_reader_close_epipe`: Prüft
  `1 MiB` Durchsatz über einen `16-KiB`-Ring ohne Datenverlust sowie sofortiges `EPIPE` bei frühem
  `head -n 5`-Close (`#51`).
- `shell::parser::tests::parses_quotes_escapes_vars_and_chained_pipelines`: Prüft `'a | b'`, `"status=$?"`,
  `cmd1 && cmd2 | cmd3 >> out.txt` und Fehlerfälle (unclosed quote, leere Pipe-Stufe).
- `shell::uname::tests::canonical_field_order_labeled_mode_and_com1_ascii_transliteration`: Prüft alle
  Kurz-/Langoptionen von `uname` sowie `ϜerrumΩΣ` → `FerrumOS` auf `COM1` (`#11`).

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`
  (`check-stack-sizes.py`, `check-driver-isolation.py --strict`, `check-isa-gates.py`, `verify-ferrum.py`) und
  `smoke-test-qemu.py` **`12/12 PASS`** (inkl. `uname -A`, `fonts`, `Cmd+Space`-Layouttest und `> 64 KiB`
  Streaming-Pipeline).
