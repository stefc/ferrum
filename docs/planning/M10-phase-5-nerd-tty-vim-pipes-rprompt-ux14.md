# M10 – Phase 5: Nerd-TTY-Cockpit I – Vim-Normal-Mode (`/search`, Yank), `RPROMPT`, Stream-Pipes, `watch`/`:vsplit` & Backlog-§14-Finish (`[UX-05]`, `[UX-06]`, `[UX-08]`, §14)

**Master-Plan:** [`M10.md`](M10.md) · **Vorherige Phase:**
[`M10-phase-4-amp-media-core-irq-wakeup.md`](M10-phase-4-amp-media-core-irq-wakeup.md) · **Nächste Phase:**
[`M10-phase-6-bare-metal-inspector-smc-battery-qemu.md`](M10-phase-6-bare-metal-inspector-smc-battery-qemu.md)
**Ziel-Release:** `v0.10.0` · **Abgedeckte Backlog-Tickets:** `[UX-05]`, `[UX-06]`, `[UX-08]`, Backlog §14
(`Non-Retina`, `/exit`, `version`, `Fn+↑/↓`)

---

## 1. Zielsetzung & Motivation

Phase 5 verwandelt das 8-Wege-Kompass-Terminal in ein hochproduktives, tastaturzentriertes Werkzeug für
Kernel- und UNIX-Nerds und schließt zugleich die offenen TTY-/Font-/Shell-Punkte aus
[`docs/backlog-plan.md`](../backlog-plan.md) §14 ab:

1. **Echter Vim-Normal-Mode mit Scrollback-Suche & Cross-Session-Yank (`[UX-05]`):**
   - Nach `Esc` (`WindowCmdMode::Normal` in `crates/kernel/src/tty/vim_cmd.rs`) navigieren `j`/`k` (±1 Zeile),
     `Ctrl+U`/`Ctrl+D` (±halbe Seite), `gg` (älteste Scrollback-Zeile) und `G` (Live-Prompt) direkt durch den
     512-Zeilen-Puffer.
   - **`/<pattern>` + `n`/`N`:** Öffnet die Suchzeile `/...`, springt inkrementell zum nächsten/vorherigen
     Treffer im Scrollback (case-insensitive bei Kleinbuchstaben = *Smartcase*!) und hebt alle sichtbaren
     Treffer im Viewport bernsteinfarben invertiert hervor.
   - **Cross-Session-Yank-Register (`yy` / `:yank` / `p` / `Ctrl+Y`):** `yy` im Normal-Mode kopiert die
     aktuelle/letzte Ausgabezeile (bzw. `:yank out` den letzten Befehlsblock) in ein globales
     `2-KiB`-Yank-Register im `SessionManager`; `p` (im Normal-Mode) oder `Ctrl+Y` (im Prompt) fügt den Text
     nahtlos in die Eingabezeile **jeder beliebigen** der 8 Kompass-Sessions ein.
2. **`Ctrl+R` Reverse-History-Search, `RPROMPT` (`RDTSC`-Zyklen & `µs`) & Zero-Fork-Stream-Pipes
   (`[UX-06]`):**
   - **`Ctrl+R` in `LineDiscipline`:** Interaktive Rückwärtssuche durch die Befehls-Historie
     (`(bck-i-search): ...`; erneutes `Ctrl+R` springt zum älteren Treffer, `Enter` führt aus, `→`/`Tab`
     übernimmt in den Prompt, `Esc`/`Ctrl+G` bricht ab).
   - **Rechtsbündiger `RPROMPT`:** Nach jedem ausgeführten Befehl zeigt die Abschluss-/Prompt-Zeile
     rechtsbündig gedimmt Status, Dauer in `µs`/`ms` und exakte `RDTSC`-Takte (z. B.
     `✓ 0 · 41.8 µs · 125,410 cyc`).
   - **Zero-Fork-Stream-Pipes & Datei-Redirect (`crates/kernel/src/shell/pipe.rs`):** Zerlegt Befehlszeilen
     vor dem Dispatch in Basisbefehl + optionale Filterkette (`| grep [-i|-v] <pat>`, `| head [-n] <N>`,
     `| tail [-n] <N>`, `| wc`, `| xxd`) sowie optionales `> /mnt/data/<datei>` bzw. `>> /mnt/data/<datei>`
     (strikt über `VfsState` + `WriteProtectPolicy`).
3. **Live-Dashboard `watch <ms> <cmd>` & Fullscreen-`:vsplit <dir>` (`[UX-08]`):**
   - **`watch [ms] <cmd>`** (Default `250 ms`, Min `50 ms`): Setzt die Session per `OSC 7501` auf `working`
     (leuchtend sichtbar in der Windrose, auch wenn man auf eine andere Session wechselt!) und aktualisiert
     den Befehl flackerfrei per `ESC[H` im Hintergrund-Takt, bis `Ctrl+C` oder `q` ihn beendet.
   - **`:vsplit <dir>` (`:vs <dir>`, `:vclose` / `:only`):** Teilt im `Cmd+A`-Fullscreen (`~125` Spalten) den
     Viewport vertikal `50:50` mit einer feinen Kupfer-/Glas-Trennlinie (`│`), sodass zwei Kompass-Sessions
     gleichzeitig live sichtbar sind (`Ctrl+W` / `Cmd+<Richtung>` wechselt den Fokus).
4. **Backlog-§14-Polishes (Non-Retina-Font, Streichung `/exit`, `version`, `Fn+↑/↓`):**
   - **Non-Retina (`height < 1200`, `A1181` & `A1278`) in `graphics/atlas.rs`:** Im Fullscreen wird auf
     Nicht-Retina-Displays der größere, klar lesbare Normalschnitt beibehalten (kein zu kleines
     `-2 pt`-Schrumpfen auf `1280×800`), und Bold-Glyphen werden auf `height < 1200` flach/konturscharf ohne
     3D-Impasto-Glanzlicht gebacken.
   - **`/exit` ersatzlos entfernen:** Komplett aus `diag_cmds.rs`, `hud/dispatch.rs`, `help` und
     `KNOWN_COMMANDS` (`completion.rs` inkl. Unit-Tests) streichen (Sessions schließen weiterhin sauber per
     `:q` oder `Cmd+Q`).
   - **Neuer Befehl `version`:** Gibt `FerrumOS v<VERSION>`, Build-Profil (`kernel.<modell>`), ABI-Version
     (`v7`) und CPU-ISA-Profil aus (inkl. `KNOWN_COMMANDS`-Eintrag).

---

## 2. Betroffene Crates & Dateien

- **`crates/kernel/src/tty/{vim_cmd.rs,ldisc.rs,manager.rs,mod.rs}`:** Erweitertes `WindowCmdMode` (`Prompt`,
  `Normal { pending_g: bool }`, `Command(String)`, `Search(String)`), Smartcase-Scrollback-Matcher,
  Yank-Buffer, `Ctrl+R`-Suchzustand und `vsplit_peer: Option<CompassDir>`.
- **`crates/kernel/src/shell/{pipe.rs,diag_cmds.rs,completion.rs,mod.rs}`:** Stream-Interceptor
  (`OutputFilterSink`), `watch`-Session-Job, `version`-Befehl, Entfernung von `/exit`,
  `RPROMPT`-Metrik-Erfassung (`rdtsc_before` / `rdtsc_after`).
- **`crates/kernel/src/graphics/atlas.rs` & `crates/kernel/src/hud/{geometry.rs,loop_tick.rs}`:**
  Non-Retina-Fullscreen- & Flat-Bold-Weiche (`!is_retina`), Dual-Pane-Viewport-Rendering für `:vsplit` und
  Treffer-Highlight im Scrollback.

---

## 3. Invarianten (`16-KiB`-Stack & `alloc_zeroed`)

> [!IMPORTANT]
> - **Kein Voll-Puffern riesiger Ausgaben auf dem Stack:** `OutputFilterSink` filtert zeilenweise im
>   Streaming-Durchlauf (`| grep`, `| head`, `| wc`), ohne erst ein Multi-Megabyte-`String` für `cat`
>   aufzubauen.
> - **`alloc_zeroed`-Niche-Sicherheit:** Neue `Option`- und Enum-Zustände in `SessionManager` (`vsplit_peer`,
>   `last_search`, `watch_job`) und `LineDiscipline` (`rev_search`) müssen in `init_in_place` explizit per
>   `ptr::write(None)` initialisiert werden!

---

## 4. Pflicht-Unit-Tests (Phase 5)

1. **`crates/kernel/src/tty/vim_cmd.rs` & `manager.rs`:**
   - `vim_normal_mode_navigates_gg_G_jk_searches_smartcase_and_yanks_across_sessions`: Testet
     `Esc -> /xhci -> Enter -> n -> N -> yy`, Wechsel nach `CompassDir::East` und Einfügen per `p`.
2. **`crates/kernel/src/tty/ldisc.rs`:**
   - `ctrl_r_reverse_isearch_cycles_matches_and_cancels_cleanly`: Prüft mehrfaches `Ctrl+R` über
     History-Einträge sowie Abbruch per `Esc`.
3. **`crates/kernel/src/shell/pipe.rs` & `completion.rs`:**
   - `stream_pipeline_filters_grep_head_wc_and_xxd_without_fork`: Prüft mehrstufige Filterung
     (`lspci | grep -i intel | head 2`).
   - `slash_exit_is_removed_and_version_is_completed`: Verifiziert `!is_known_command("/exit")` und
     `is_known_command("version")`.
4. **`crates/kernel/src/graphics/atlas.rs`:**
   - `non_retina_fullscreen_keeps_readable_cell_metrics_and_flat_bold`: Prüft `scale == 1.0` (`1280×800`) vs.
     `scale == 2.0` (`2560×1600`).
