---
name: research
description: >-
  Use this skill when the user invokes `/research` or asks to research, design, sketch, and
  archive a FerrumOS feature, security concept, architecture plan, or backlog item inside the
  dedicated `.worktrees/research` git worktree (`docs/research/<slug>-plan.md` + `<= 4`-sentence entry
  in `docs/backlog-plan.md` + mutually linked GitHub issue with a `<= 4`-sentence summary,
  optional side-by-side PNG sketch, and the full planning document attached in a `<details>`
  block).
---

# FerrumOS Research-, Planungs- & GitHub-Ticket-Workflow (`research`)

Standard-Runbook für Cleanroom-Recherchen, Architektur-/Feature-Entwürfe, Backlog-Erfassung
und die Ablage wechselseitig verlinkter GitHub-Tickets im isolierten Git-Worktree
`.worktrees/research` (Gegenstück zum `implement`-Skill). Wird auch standardmäßig ausgeführt,
sobald der Nutzer einen per `/plan` entworfenen Einzel-Feature- oder Architektur-Plan freigibt,
sofern nicht ausdrücklich die sofortige Code-Umsetzung angefordert wurde.

## 1. Worktree-Isolation (`.worktrees/research`)

1. **Worktree prüfen oder anlegen:**
   - Prüfe per `git worktree list`, ob `<orig>/.worktrees/research` (Branch `research`) bereits
     existiert.
   - Falls nicht vorhanden, lege ihn innerhalb des Repo-Roots unter `<orig>/.worktrees/research`
     an (und stelle sicher, dass `.worktrees/` lokal in `.git/info/exclude` eingetragen ist, damit
     `dev` sauber bleibt).
   - **Wichtig (kein destruktiver Reset!):** Auf `research` liegen fortlaufende Planungs-Commits
     (`origin/research`), die ggf. noch nicht nach `dev` gemerged sind. Überschreibe `research`
     daher **niemals** ungefragt per `git reset --hard dev` und stage **niemals** fremde, bereits
     uncommittet geänderte Dateien im Worktree (`git -C <wt> status --short` vorab prüfen!).
2. **Session- & Sandbox-Disziplin:**
   - Binde alle Planungs-/Backlog-/Asset-Schreibzugriffe und Git-Befehle (`git -C <wt> ...`)
     strikt an `<wt>`, ohne den Haupt-Checkout (`dev`) oder `.worktrees/implement` anzutasten.
   - Nur schreibende Git-Befehle (`git add`, `git commit`, `git push`) und `gh`-Netzwerkaufrufe
     laufen bei Bedarf mit `BypassSandbox: true`; alle Code-Recherchen, Datei-Edits und
     Validierungs-Checks laufen innerhalb der Standard-Sandbox.

## 2. Cleanroom-Recherche & Planungsdokument (`docs/research/<slug>-plan.md`)

1. **Code-IST- & Invarianten-Audit:**
   - Nutze für Rust-Code-Recherchen (sowohl auf `<orig>`/`dev` als auch auf `<wt>` per
     `workspace_root`-Parameter) primär den MCP-Server `rust-analyzer` (`rust_workspace_map`,
     `rust_find_symbol`, `rust_file_outline`, `rust_find_usages`, `rust_read_symbol`, `rust_ferrum_audit`),
     statt `.rs`-Dateien `> 200` LOC pauschal per `read_file` zu laden. Delegierst du Recherche an
     Subagenten, definiere einen Read-Only-Subagenten mit `EnableMCPTools: true` (`EnableWriteTools: false`).
   - Prüfe den aktuellen Codebestand (auf `<orig>`/`dev` **und** `<wt>`), `AGENTS.md`, `docs/roadmap.md`
     sowie die höchste vergebene `[TD-XX]`-/`[PERF-XX]`-/`[UX-XX]`-Nummer über **beide** Worktrees
     hinweg (`rg -o "\[(TD|PERF|UX)-[0-9]+\]" <orig>/docs/backlog-plan.md <wt>/docs/backlog-plan.md | sort -u`
     →
     `max(dev, research) + 1`), damit langlebige `research`-Commits beim späteren Merge niemals mit
     Milestone-Closeout-Tickets auf `dev` kollidieren.
   - Wahre das **Cleanroom-Prinzip** (`MIT OR Apache-2.0`: für öffentlich dokumentierte UNIX-/CLI-Optionen
     bei Bedarf nach öffentlichen Manpages / POSIX-Spezifikationen im Internet via `search_web` suchen —
     niemals lokale Host-Binaries per `--help`/`strings`/Disassembly oder GPL-Quellen inspizieren) sowie alle
     FerrumOS-Invarianten (`#![no_std]`, `16-KiB`-Kernel-Stack mit `<= 2.048 B`/Fn,
     `alloc_zeroed`-Niche-Sicherheit,
     Core-2-Duo-ISA-Reinheit auf `A1181`, ASCII `FerrumOS` auf `COM1`/`con_out` vs. `ϜerrumΩΣ` im
     GOP-Renderer).
2. **Detailplan unter `<wt>/docs/research/<slug>-plan.md` ablegen:**
   - Sprache: **Deutsch**; **keine** lokalen Benutzerpfade (`file://` oder `/home/...`), sondern
     ausschließlich relative Repo-Links (`../../crates/...`, `../backlog-plan.md`).
   - Direkt unter dem `# Plan: ...`-Titel steht die wechselseitige Tracking-Zeile:
     ```markdown
     **Tracking:** Backlog-Ticket `[<ID>]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue [#<N>](https://github.com/stefc/ferrum/issues/<N>)
     ```
   - **Optionale Skizze (`assets/<slug>.png` — nicht immer notwendig!):**
     - Eine PNG-Skizze ist **keine Pflicht** und wird nur dann erstellt, wenn das Ticket tatsächlich
       visuell oder strukturell davon profitiert (z. B. komplexe Mehrkomponenten-Sequenzen,
       Speicher-/Dateiformat-Layouts, UI-/Rendering-Entwürfe) oder der Nutzer ausdrücklich eine
       Skizze wünscht.
     - Bei kleinen, linearen oder selbsterklärenden Tickets (z. B. einzelne CLI-Optionen, kleine
       Bugfixes, Config-/Doku-Anpassungen, überschaubare Folge-Tickets) **entfällt** das PNG bewusst:
       Es genügt kompakter Text (ggf. ein kurzes Code-Snippet oder Mermaid-Diagramm im Detailplan),
       und im GitHub-Ticket steht oben schlicht der `<= 4`-Sätze-Absatz ohne Bild-Tabelle.
     - Wird eine Skizze erstellt, lege sie unter `<wt>/assets/<slug>.png` ab und binde sie im
       Detailplan relativ (`../../assets/<slug>.png`) ein.
   - **Monochrome Blueprint-/Sequenzdiagramm-Skizzen (sofern erstellt, `assets/<slug>.png`):**
     - Stil: Monochromes technisches Diagramm auf hellem Punktraster-Papier (`#f7f7f5` + Punktraster,
       schraffierte Schattenboxen, Phasen-Klammern links, zwei schraffierte Zusammenfassungs-Karten unten;
       Referenz: `assets/bootloader-pe-signing-sequence.png`).
     - Ist der `image-generator`-Subagent nicht verfügbar (z. B. `HTTP 503`) oder exakte technische
       Beschriftung gefordert, generiere ein SVG in `scratch/` und rendere es deterministisch via
       `rsvg-convert` nach `<wt>/assets/<slug>.png`:
       - Nutze `JetBrains Mono` als Hauptschrift, rendere das altgriechische Digamma `Ϝ` (`U+03DC`,
         fehlt in JetBrains Mono!) jedoch explizit über
         `<tspan font-family="DejaVu Sans Mono, DejaVu Sans, monospace" font-weight="700">Ϝ</tspan>`.
       - Hinterlege Pfeil- und Self-Arrow-Texte auf gestrichelten Lifelines mit einem deckenden
         Papier-Rechteck (`fill="#f7f7f5" fill-opacity="0.93"`).
       - Prüfe das fertig gerenderte PNG vor `git add` **immer** visuell per `read_file` auf
         Randabstände, Kasten-Überläufe und korrekte Sonderzeichen.

## 3. Backlog-Eintrag in `docs/backlog-plan.md` (`<= 4` Sätze)

- Ergänze das neue Ticket (`[TD-XX]`, `[PERF-XX]` oder `[UX-XX]`) im passenden Abschnitt von
  `<wt>/docs/backlog-plan.md` gemäß `architect` (Abschnitt 8):
  - Strikt **maximal 4 Sätze** (keine Unterlisten; alle Details stehen in `docs/research/<slug>-plan.md`).
  - Ehrlicher Code-IST-Abgleich + Querverweise auf verwandte Tickets (`vgl. [UX-01]` usw.).
  - Relative Verlinkung auf `[`docs/research/<slug>-plan.md`](research/<slug>-plan.md)` (ggf. PNG unter
    `../assets/...`)
    sowie auf das GitHub-Ticket `[#<N>](https://github.com/stefc/ferrum/issues/<N>)`.

## 4. GitHub-Ticket anlegen & wechselseitig verlinken (`gh api graphql`)

Reihenfolge zur Vermeidung eines Henne-Ei-Problems zwischen Ticketnummer `#<N>` und Commit-SHA:

1. **GitHub-Issue anlegen (`createIssue` via `gh api graphql`):**
   - Setze `issueTypeId` passend zum Vorhaben (z. B. `Feature` = `IT_kwDOAAcXOM4CPF7s`,
     `Technical Debt` = `IT_kwDOAAcXOM44BiIM`, `Bug` = `IT_kwDOAAcXOM4CPF7r`, `Task` = `IT_kwDOAAcXOM4CPF7q`)
     sowie die gewünschten Labels (z. B. `enhancement`). Notiere die vergebene Nummer `#<N>` und Node-ID.
2. **Markdown-Dateien finalisieren, prüfen, committen & pushen:**
   - Trage `#<N>` in `<wt>/docs/research/<slug>-plan.md` und `<wt>/docs/backlog-plan.md` ein.
   - Prüfe auf verbotene lokale Pfade und sauberen Zeilenumbruch (`<= 110` Zeichen für
     Fließtext/Listen/Alerts):
     ```bash
     python3 scripts/wrap-markdown.py -w 110 <wt>/docs/research/<slug>-plan.md <wt>/docs/backlog-plan.md
     python3 scripts/wrap-markdown.py -w 110 --check <wt>/docs/research/<slug>-plan.md <wt>/docs/backlog-plan.md
     ! rg -n "file://|/home/" <wt>/docs/research/<slug>-plan.md <wt>/docs/backlog-plan.md
     ```
   - Stage **ausschließlich** die zu diesem Thema gehörenden Dateien (`docs/research/<slug>-plan.md`,
     `docs/backlog-plan.md` und ggf. `assets/<slug>.png`), committe auf `research` und pushe (sofern
     vom Nutzer gewünscht) nach `origin/research`. Notiere den vollen `<commit_sha>`.
3. **GitHub-Ticket auf das verbindliche Layout aktualisieren (`updateIssue`):**
   - **Tracking-Kopfzeile** mit Permalinks auf `<commit_sha>` (`docs/backlog-plan.md`,
     `docs/research/<slug>-plan.md` und Raw-Download).
   - **Sichtbarer Hauptteil — strikt 4-Sätze-Regel (+ optionale PNG-Skizze daneben):**
     - Im aufgeklappt sichtbaren Ticket-Bereich steht **nur eine Zusammenfassung des
       Planungsdokuments in maximal 4 Sätzen** (kein Volltext im Hauptbereich!).
     - **Falls eine PNG-Skizze vorhanden ist**, steht sie direkt **neben der Zusammenfassung** in
       einer zweispaltigen Tabelle
       (`<table><tr><td valign="top">\n\n<4-Sätze-Zusammenfassung>\n\n</td><td width="46%" valign="top"><a href="https://github.com/stefc/ferrum/blob/<sha>/assets/<slug>.png"><img src="https://raw.githubusercontent.com/stefc/ferrum/<sha>/assets/<slug>.png" alt="..." /></a></td></tr></table>`).
     - **Ohne PNG-Skizze** steht oben nur der 4-Sätze-Zusammenfassungsabsatz.
   - **Vollständiges Planungsdokument in Gänze angehängt (`<details>`):**
     - Direkt darunter wird der **komplette, ungekürzte Inhalt** von `docs/research/<slug>-plan.md` in einem
       eingeklappten `<details>`-Block angehängt (mit Leerzeile nach `</summary>` für korrektes
       Markdown-/Tabellen-/Mermaid-Rendering und mit auf `https://github.com/stefc/ferrum/blob/...`
       bzw. `https://raw.githubusercontent.com/stefc/ferrum/<sha>/...` aufgelösten Links/Bildern):
       ```markdown
       <details>
       <summary><strong>Vollständiges Planungsdokument: <code>docs/research/&lt;slug&gt;-plan.md</code></strong> (aufklappen)</summary>

       <gesamter Inhalt von docs/research/<slug>-plan.md in Gänze>

       </details>
       ```
