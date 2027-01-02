---
name: developer
description: >-
  Use whenever the user asks to implement, fix, or work on GitHub issues or tickets
  (e.g. "implementiere #<N>", "fix #<N>", "Ticket(s) umsetzen", "/developer", "/ticket-implementer").
  Unified implementation workflow for `stefc/ferrum` covering single GitHub issues/features
  (`#<N>` / `feature/<slug>`), planned milestones (`M<N>`, phased), and release hotfixes
  (`hotfix/<slug>`): all modes work via Pull Requests with autonomous merge-conflict, CI,
  and PR/review-comment handling until merge. Modes A and B branch from and PR into `dev`;
  Hotfix branches from and PRs into `release/vX.Y` with cherry-pick backport to `dev`.
---

# FerrumOS Einheitlicher Implementierungs-Workflow (`developer`)

Konsolidiertes Runbook für **alle** Code-Umsetzungen in `stefc/ferrum`: Einzel-Tickets/Features (`#<N>`),
Milestones (`M<N>`) und Release-Hotfixes (`hotfix/<slug>`). **Alle Modi arbeiten über Pull Requests** mit
autonomer Überwachung von CI, Merge-Konflikten und PR-/Review-Kommentaren (§5). Bis auf **`hotfix`**
(Basis & Ziel `release/vX.Y`) arbeiten alle Modi auf Basis und Ziel **`dev`**.

Rollenteilung: Ein **Implementer-Subagent** (`TypeName: "self"`, Modell laut Nutzerwunsch) erledigt die
Umsetzung im isolierten Worktree, PR-Erstellung und Überwachung bis zum Merge (§1–§5); der **aufrufende
Agent** wartet den Merge ab, schließt ggf. das Issue, übernimmt bei Hotfix den Backport nach `dev` und
räumt auf (§6). Standard-Modellwahl (keine Claude-Modelle):
- **`Effort: Low`**, reine `cargo fmt`-/Doku-Fixes, PR-CI-Monitoring (`gh pr checks --watch`) und
  Ticket-Abschluss nach Merge: **`Gemini Helium (Low)`**.
- **Normale / `Medium`-Tickets:** **`Gemini 4 Neon (Medium)`** *(Fallback ohne `Neon`: `Gemini Helium
  (High)`)*.
- **Hochrisiko-Bare-Metal** (USB, `VT-d`, SMP, `RW1C`, `16-KiB`-Stack) / `High`-Effort: **`Gemini 4 Neon
  (High)`** *(Eskalation bei festgefahrenem Debug-Loop: `Gemini 4 Neon (Xhigh)`; Fallback ohne `Neon`:
  `Gemini Helium (Xhigh)`)*.

## 0. Modus wählen (Basis-Branch, Worktree & PR-Ziel)

| Modus | Auslöser | Basis & PR-Ziel | Worktree & Branch | Besonderheit |
| :--- | :--- | :--- | :--- | :--- |
| **A: Ticket / Feature** | `#<N>` (v. a. bei freier Kapazität im Milestone) oder `feature/<slug>` | `origin/dev` → `dev` | `.worktrees/feature-<N>` (bzw. `<slug>`) → `feature/<slug>` | PR gegen `dev` (`Refs #<N>`), §5 + §6 |
| **B: Milestone** | `M<N>` / `docs/planning/M<N>.md` (Phasen `1..n`) | `origin/dev` → `dev` | `.worktrees/implement` → `implement` (oder `feature/m<N>`) | 1 Commit + Meldung pro Phase, danach PR gegen `dev` (§5 + §6) |
| **C: Hotfix** | Bug/Regression in bestehendem Release | `origin/release/vX.Y` (alt: `vX.Y.Z`) | `.worktrees/hotfix` → `hotfix/<slug>` | Minimaler Fix + PR gegen `release/vX.Y` (§5 + §6) + Cherry-Pick nach `dev` |

- **Ref-Schutz:** Niemals einen Branch literal `feature` oder `hotfix` anlegen (Kollision mit `feature/*`
  bzw. `hotfix/*`).
- **Multi-Ticket-Batch (mehrere `#<N>` gleichzeitig, z. B. `implementiere #107, #109 und #111`):**
  1. **1 Subagent pro Ticket (parallel):** Für jedes `#<N>` einen eigenen `self`-Subagenten starten (kein
     Sammel-Branch).
  2. **1 Worktree pro Ticket:** Jeder Subagent legt seinen eigenen isolierten Worktree
     `.worktrees/feature-<N>` (Branch `feature/<N>-<slug>` ab `origin/dev`) an und arbeitet strikt darin.
  3. **1 PR pro Ticket:** Jeder Subagent führt §2–§5 eigenständig aus (Gates, Commit, Push,
     `gh pr create --base dev`, `gh pr checks <PR> --watch` im Hintergrund, Fix bei roter CI/Konflikten) und
     wartet bis zum durchgewinkten/gemergten PR.
  4. **Einzel-Abschluss (§6):** Sobald ein PR gemergt ist, schließt der aufrufende Agent genau dieses Ticket
     (`gh issue close <N>`) und entfernt `.worktrees/feature-<N>` + Branch.
- **Sandbox, Auto-Approval & Nightly-`PATH`:** Nur schreibende `git`-Befehle und `gh` mit
  `BypassSandbox: true` — strikt als **getrennte Einzelbefehle** (keine `&&`/`;`-Kette, keine Backticks oder
  `$(...)` in doppelten Anführungszeichen), damit Prefix-Auto-Approval im Subagenten greift. Alle
  Reads/Edits/Builds/Tests strikt im jeweiligen Worktree mit
  `export PATH="${HOME}/.rustup/toolchains/nightly-x86_64-unknown-linux-gnu/bin:${PATH}"`.

## 1. Worktree vorbereiten & Vorab-Checks

*(Zur Orientierung in `.rs`-Dateien `> 200` LOC zuerst den MCP-Server `rust-analyzer` mit `workspace_root`
auf den aktiven Worktree-Pfad nutzen: `rust_file_outline` → gezielt `rust_read_symbol` statt großer
`read_file`-Blöcke für einzelne Funktionen/Structs, sowie `rust_find_usages` vor Signatur-, Trait- oder
`#[repr(C)]`-ABI-Änderungen über alle 29 Crates und `#[cfg]`-Targets — inkl. Review-Fix-Runden in §5 und
Hotfixes in Modus C. Bricht im Subagenten ein MCP-Call einmal mit Permission-Timeout (`60 s`) ab, sofort
auf `rg -n` + enge `read_file`-Fenster wechseln.)*

- **Modus A (Einzel-Ticket / Feature):**
  - Bei `#<N>` vorab kurz gegen `origin/dev` prüfen (`git log --grep="#<N>"` bzw. betroffene Datei), ob
    das Ticket bereits gemergt ist (z. B. nach Quota-Abbruch eines früheren Agenten); falls ja, keinen
    leeren PR erstellen, sondern direkt zum Schließen (`done`, Kommentar mit Beleg, Label `planned`
    entfernen) melden.
  - **Parallele Wellen:** Vor dem parallelen Start mehrerer Tickets betroffene Dateien/Crates abgleichen;
    überlappende Tickets in getrennte Wellen aufteilen. Jedes Ticket ändert strikt nur eigene Ziel-Crates
    ohne Übergangslösungen in Vorgänger-Dateien und integriert nach deren Merge sofort `origin/dev`.
  - Erst `git fetch origin dev`, dann
    `git worktree add -b feature/<slug> <orig>/.worktrees/feature-<N> origin/dev` (getrennte Aufrufe!).
  - Plan aus Issue `#<N>` bzw. `.worktrees/research/docs/research/<slug>-plan.md` lesen (Plan + ggf.
    `assets/<slug>*.png` in den Worktree übernehmen, damit Plan- und Asset-Links auf `dev` gültig bleiben).
- **Modus B (Milestone `M<N>`):**
  - Prüfen, ob `docs/planning/M<N>.md` (und ggf. numerisch sortierte `M<N>-phase-*.md`) klare Phasen `1..n`
    enthält; sonst stoppen und auf `product-owner` (Teil B: Milestone-Kickoff) verweisen.
  - `.worktrees/implement` nach `git fetch origin dev` auf frischem `origin/dev` anlegen/zurücksetzen;
    strikt **Phase `1..n` nacheinander**
    umsetzen, pro Phase 1 Commit (`feat(m<N>): Phase <k> – <Kurztitel>`) + `send_message` an den Aufrufer.
- **Modus C (Hotfix `hotfix/<slug>`):**
  - `git fetch origin release/vX.Y` (kein `git fetch --tags origin`!); Worktree `.worktrees/hotfix` ab
    `origin/release/vX.Y` anlegen (Datenverlust-Schutz bei bestehendem Worktree: kein blindes
    `reset --hard` bei uncommitteten Änderungen).
  - **Minimaler Scope:** Nur Reproduktion vor dem Fix, kleinstmöglicher Fix + Regressionstest — keine
    Refactorings, keine neuen Features aus `dev`.

## 2. Pflicht-Gates vor jedem Push (keins auslassen!)

*(Sofern der MCP-Server `ferrum-build-elf` verbunden ist, bevorzugt `cargo_gate` (`workspace_root` auf den
Worktree), `elf_stack_audit` und `elf_isa_and_irq_audit` für token-effiziente Prüfläufe nutzen; die
nachfolgenden `make`-/`scripts/check-*.py`-Aufrufe dienen als direkter Fallback — auch sofort bei einem
60-s-Permission-Timeout des MCP-Servers im Subagenten.)*

1. `cargo fmt --all -- --check`
2. `make test`
3. `make clippy` (inkl. `cargo clippy -p ferrum-kernel --lib -- -D warnings`)
4. `make esp-release` (bei Milestone-Abnahme/Hotfix `make image-release`) +
   `check-driver-isolation.py --strict` (`0` Ring-0-HAL-Symbole) + `check-stack-sizes.py`
   (`<= 2.048 B`/Fn, `kernel_main <= 1.536 B`)
5. `make isa-check` (bzw. `make isa-check ISA_CHECK_ARGS=--require-all` /
   `cargo run --release --manifest-path tools/ferrum-build-elf/Cargo.toml --bin check-isa-gates --
   --require-all` oder MCP `elf_isa_and_irq_audit`)
6. `make test-qemu-smoke` → **alle Tests grün**; neue/geänderte Kommandos und Fehlerpfade aktiv prüfen
   (geänderte Marker in `scripts/smoke-test-qemu.py` mitziehen).
7. `cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 --check` + `! rg -n "file://|/home/"`
   auf geänderte Doku.

## 3. Mit Ziel-Branch synchron bleiben

- Direkt vor dem Push nacheinander `git fetch origin <base>` und `git merge origin/<base>` ausführen
  (`<base>` = `dev` in Modus A/B, `release/vX.Y` in Modus C); bei Konflikten die **neue Struktur von
  `<base>`** übernehmen und eigene Änderungen dort einpflegen; danach §2 komplett wiederholen.

## 4. Doku, PR & Meldung (alle Modi)

- **Dokumentation mitziehen:** Betroffene Benutzer- und Projekt-Doku (z. B. `docs/manual/*`,
  `README.md`, `docs/spec/*`) immer prüfen und bei neuen/geänderten Befehlen, Shortcuts oder
  Verhalten direkt im selben PR aktualisieren
  (`cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 --check`).
- Branch pushen (`git -C <wt> push -u origin <branch>`) und Pull Request gegen `<base>` (`dev` in Modus
  A/B, `release/vX.Y` in Modus C) als **zwei getrennte `run_command`-Aufrufe** (ohne `&&`!) öffnen:
  `gh pr create --repo stefc/ferrum --base <base> ... --body-file <tmp-Datei>` (Body mit `Refs #<N>`
  immer per Datei und ohne `&&`-Kette, damit Subagenten kein 60-s-Permission-Timeout erleiden; **nicht**
  `Closes`, Issue schließt der Aufrufer).
- `gh pr checks <PR> --watch` abwarten; erst bei grüner CI an den Aufrufer melden: PR-URL, Commits,
  gelaufene Gates (ehrlich, inkl. offener Hardware-Tests) und 3–4 Stichpunkte in einfacher Sprache.

## 5. PR bis zum Merge autonom konfliktfrei, grün & auf Kommentare reaktiv halten (alle Modi)

- **Sofort nach `gh pr create` (auch ohne Subagent):** Niemals passiv auf den Nutzer warten, sondern
  umgehend `gh pr checks <PR> --repo stefc/ferrum --watch` als Hintergrund-Task (`WaitMsBeforeAsync: 500`,
  `NotificationTimeoutSeconds: 600`, `BypassSandbox: true`) starten.
- Nach der PR-Meldung **nicht beenden**, sondern den PR (auch in Modus B und Modus C!) überwachen, bis er
  `MERGED` oder `CLOSED` ist (Hintergrund-Task, `BypassSandbox: true`):
  `gh event listen --resource https://github.com/stefc/ferrum/pull/<PR> --event com.github.pull_request.state.changed.v1 --timeout 5m`
  und direkt nach PR-Erstellung sowie nach jedem Event/Timeout (Exit `8`) prüfen:
  - `gh pr view <PR> --json state,mergeable,mergeStateStatus,statusCheckRollup,comments,reviews`
  - `gh api repos/stefc/ferrum/pulls/<PR>/comments`
- **Bei `mergeable == CONFLICTING`** ohne Rückfrage lösen: `git fetch origin <base> && git merge
  origin/<base>`, inhaltlich auflösen (neue `<base>`-Struktur gewinnt, kein pauschales `--ours`/`--theirs`,
  kein `--force`), §2 wiederholen, pushen, `gh pr checks <PR> --watch`, kurz melden.
- **Bei neuen PR- oder Review-Kommentaren:**
  - Änderungswunsch/Bug-Hinweis → im Worktree umsetzen, §2 wiederholen, pushen, CI abwarten, mit Commit-Hash
    antworten (`gh pr comment <PR>` bzw. Review-Reply via `gh api`).
  - Frage ohne Code-Änderung → sachlich direkt im PR/Review-Thread beantworten.
- **Bei roter CI ohne Konflikt:** `gh run view <RUN_ID> --log-failed`, fixen, §2, pushen.
- Nur stoppen und fragen bei fachlicher Entscheidung oder nach 3 erfolglosen Fix-Versuchen derselben
  CI-Ursache. Bei `MERGED`/`CLOSED` Überwachung beenden und kurz melden.

## 6. Aufrufer: Merge abwarten, abschließen, aufräumen

- Eigener Listener als Absicherung (Hintergrund-Task, `BypassSandbox: true`):
  Vorab `gh pr view <PR> --repo stefc/ferrum --json state,mergedAt` prüfen und getrennt (ohne `;`/`&&`)
  `gh event listen --resource https://github.com/stefc/ferrum/pull/<PR> --event com.github.pull_request.state.changed.v1 --timeout 60m`
  starten.
- **Nach `MERGED`:**
  - **Modus A:** `gh issue close <N> --comment "<Zusammenfassung in reinem Text ohne Backticks/$()>"` und
    `gh issue edit <N> --remove-label planned` (falls gesetzt — auch wenn das Ticket bereits auf
    `origin/dev` fertig vorgefunden wurde); danach **sequenziell** (nicht parallel!) zuerst
    `git worktree remove <orig>/.worktrees/feature-<N>` und anschließend `git branch -D feature/<slug>`.
  - **Modus B:** `git -C <orig> pull --ff-only origin dev`; auf Wunsch Übergabe an
    `qa` (Teil B: Milestone-Closeout).
  - **Modus C (Hotfix):** Auf Wunsch Patch-Release-Tag `vX.Y.(Z+1)` auf `release/vX.Y` via `devop`
    sowie **Pflicht-Backport** des reinen Fix-Commits nach `dev` per
    `git -C <orig> cherry-pick -x <fix_commit_sha>` (ohne Patch-Versions-Bump) + Gegenprüfung auf `dev`;
    Issue `#<N>` schließen und Worktree auf Wunsch entfernen.
