---
name: ticket-implementer
description: >-
  Use this skill when the user asks to implement a single GitHub issue (`#<N>`) of
  `stefc/ferrum` autonomously in a subagent with its own worktree and a pull request back
  to `dev`: worktree `.worktrees/feature-<N>` on `feature/<slug>`, full quality gates,
  ticking the backlog entry, opening the PR with `Refs #<N>`, notifying the caller,
  autonomously resolving merge conflicts, red CI, and new PR/review comments (implementing
  requested changes or replying) until the PR is merged, waiting for the merge via
  `gh event listen`, closing the issue with a plain-language summary, and removing the
  worktree.
---

# FerrumOS Ticket-Implementierung per Pull Request (`ticket-implementer`)

Rollenteilung: Ein **Implementer-Subagent** (Modell laut Nutzerwunsch) erledigt §1–§5;
der **aufrufende Agent** erledigt §6 (Merge abwarten, Issue schließen, aufräumen).

## 1. Worktree pro Ticket
- `git worktree add -b feature/<slug> <orig>/.worktrees/feature-<N> dev`
  (eigener Ordner pro Ticket, damit parallele Tickets sich nicht blockieren).
- Plan aus `.worktrees/research/docs/research/<slug>-plan.md` lesen; Plan + ggf.
  `assets/<slug>*.png` in den Worktree übernehmen, damit Backlog-Links auf `dev` gültig sind.
- Alle Reads/Edits/Builds strikt im Worktree; nur schreibende `git`-Befehle und `gh` mit
  `BypassSandbox: true`.

## 2. Pflicht-Gates vor jedem Push (keins auslassen!)
1. `cargo fmt --all -- --check`
2. `make test`
3. `make clippy` (inkl. `cargo clippy -p ferrum-kernel --lib -- -D warnings`) — **CI bricht
   sonst ab** (z. B. `type-complexity`, `manual-is-multiple-of`).
4. `make esp-release` + `check-driver-isolation.py --strict` + `check-stack-sizes.py`
5. `make isa-check` (bzw. `scripts/check-isa-gates.py`)
6. `make test-qemu-smoke` → **alle Tests grün**; neue/angepasste Kommandos aktiv prüfen.
   Ändert sich eine geprüfte Ausgabe, Marker in `scripts/smoke-test-qemu.py` mitziehen.
7. `wrap-markdown.py -w 110 --check` + `! rg -n "file://|/home/"` auf geänderte Doku.

## 3. Mit `dev` synchron bleiben
- Direkt vor dem Push: `git fetch origin dev && git merge origin/dev`; bei Konflikten die
  **neue Struktur von `dev`** übernehmen (z. B. `src/applets/<name>.rs` statt `main.rs`)
  und die eigenen Änderungen dort einpflegen; danach §2 komplett wiederholen.

## 4. Backlog, PR & Meldung
- Backlog-Eintrag in `docs/backlog-plan.md` auf `- [x]` mit `*Umgesetzt in #<N> (...):*`.
- `git push -u origin feature/<slug>`; `gh pr create --base dev ... --body "Refs #<N> ..."`
  (**nicht** `Closes`, Issue schließt der Aufrufer).
- `gh pr checks <PR> --watch` abwarten; erst bei grüner CI an den Aufrufer melden:
  PR-URL, Commits, gelaufene Gates (ehrlich, inkl. offener Hardware-Tests) und 3–4
  Stichpunkte in einfacher Sprache.

## 5. PR bis zum Merge autonom konfliktfrei, grün & auf Kommentare reaktiv halten
- Nach der Meldung **nicht beenden**, sondern den PR überwachen, bis er `MERGED` oder
  `CLOSED` ist (Hintergrund-Task, `BypassSandbox: true`):
  `gh event listen --resource https://github.com/stefc/ferrum/pull/<PR> --event com.github.pull_request.state.changed.v1 --timeout 15m`
  und nach jedem Event bzw. Timeout (Exit `8`) prüfen:
  - Status & Konflikte:
    `gh pr view <PR> --json state,mergeable,mergeStateStatus,statusCheckRollup,comments,reviews`
  - Inline-Review-Kommentare: `gh api repos/stefc/ferrum/pulls/<PR>/comments`
  Konflikte (durch Merges anderer PRs nach `dev`) und neue Kommentare lösen kein
  `state.changed`-Event aus — daher den 15-Min.-Timeout als Prüfintervall nutzen (und
  direkt nach dem PR-Erstellen einmalig sofort prüfen).
- Bei `mergeable == CONFLICTING` **ohne Rückfrage** lösen:
  1. `git fetch origin dev && git merge origin/dev` im Worktree `.worktrees/feature-<N>`.
  2. Konflikte inhaltlich auflösen: neue Struktur von `dev` gewinnt, eigene Änderungen
     werden dort eingepflegt; in `docs/backlog-plan.md` beide Seiten erhalten (fremde
     `[x]`-Einträge behalten, eigenen Eintrag abgehakt lassen). Niemals `--ours`/`--theirs`
     pauschal auf ganze Dateien anwenden und niemals `git push --force`.
  3. §2 komplett wiederholen, Merge-Commit pushen, `gh pr checks <PR> --watch` abwarten.
  4. Kurze Meldung an den Aufrufer: welche Dateien kollidierten, wie gelöst, CI-Status.
- Bei **neuen PR- oder Review-Kommentaren** (noch nicht beantwortet/bearbeitet):
  1. **Änderungswunsch / Bug-Hinweis:** Im Worktree `.worktrees/feature-<N>` umsetzen, §2
     komplett wiederholen, committen, pushen, `gh pr checks <PR> --watch` abwarten und auf
     den Kommentar mit Commit-Hash + kurzer Erklärung antworten (`gh pr comment <PR>` bzw.
     Review-Reply via `gh api`).
  2. **Frage / Klärung ohne Code-Änderung:** Direkt sachlich und knapp im PR bzw.
     Review-Thread beantworten.
  3. Kurze Meldung an den Aufrufer, welche Kommentare bearbeitet oder beantwortet wurden.
- Bei roter CI ohne Konflikt ebenso autonom: `gh run view <RUN_ID> --log-failed`, fixen,
  §2, pushen.
- Nur stoppen und den Aufrufer fragen, wenn ein Konflikt oder Kommentar eine **fachliche
  Entscheidung** erfordert (z. B. widersprüchliche Anforderungen) oder dieselbe CI-Ursache
  nach 3 Fix-Versuchen bestehen bleibt.
- Bei `MERGED`/`CLOSED`: Überwachung beenden und dem Aufrufer kurz melden.

## 6. Aufrufer: Merge abwarten, schließen, aufräumen
- Eigener Listener als Absicherung (Hintergrund-Task, `BypassSandbox: true`):
  `gh pr view <PR> --json state,mergedAt; gh event listen --resource https://github.com/stefc/ferrum/pull/<PR> --event com.github.pull_request.state.changed.v1 --timeout 60m`
  (Exit `8` = Timeout → neu starten; nach Event `state == MERGED` per `gh pr view` prüfen).
- Meldet der Nutzer rote CI/Konflikte: per `send_message` an **denselben** Subagenten
  zurückgeben (§2/§3/§5). Ist er nicht mehr aktiv (z. B. Quota-Abbruch `429`), selbst lösen
  oder einen neuen Subagenten mit Verweis auf diesen Skill starten.
- Nach `MERGED`: `gh issue close <N> --comment "<Zusammenfassung in einfacher Sprache>"`,
  dann `git worktree remove <orig>/.worktrees/feature-<N>` und `git branch -D feature/<slug>`.
