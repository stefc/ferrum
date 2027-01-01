---
name: backlog-maintain
description: >-
  Use this skill when the user invokes `/backlog-maintain` or asks to reconcile, synchronize,
  clean up, cluster, sort, or audit `docs/backlog-plan.md` against GitHub issues (`stefc/ferrum`):
  detecting unlinked backlog items or orphaned GitHub issues across `dev` and `.worktrees/research`,
  removing completed/closed tasks, clustering by domain (`[TD]`, `[PERF]`, `[SEC]`, `[UX]`, etc.),
  syncing the native GitHub `Priority` extra field (`Urgent`/`High`/`Medium`/`Low` <-> `P1`..`P3`),
  and linking fitting tickets directly into future milestones in `docs/roadmap.md`.
---

# FerrumOS Backlog- & GitHub-Ticket-Abgleich (`backlog-maintain`)

Standard-Runbook für den bidirektionalen Abgleich und die laufende Pflege zwischen
[`docs/backlog-plan.md`](../../../docs/backlog-plan.md), den GitHub-Issues des Repositories
(`stefc/ferrum`) und den zukünftigen Milestones in [`docs/roadmap.md`](../../../docs/roadmap.md).

## 1. Bestandsaufnahme & Cross-Worktree-Abgleich (vor Änderungen!)

Bevor Einträge gelöscht, verschoben oder Tickets angelegt werden, immer den vollständigen IST-Stand
auf beiden Seiten erheben:

1. **Alle GitHub-Issues inkl. `issueType` & Extra-Feld `Priority` abfragen (`BypassSandbox: true`):**
   - Nutze `gh api graphql` **ohne** `projectsV2`-Abfrage (`projectsV2` scheitert ohne `read:project`-Scope,
     während native `repository.issueFields` und `issue.issueFieldValues` direkt mit `repo`-Scope laufen):
     ```graphql
     query {
       repository(owner: "stefc", name: "ferrum") {
         issues(first: 100, orderBy: {field: CREATED_AT, direction: ASC}) {
           nodes {
             id
             number
             state
             title
             url
             issueType { name }
             labels(first: 10) { nodes { name } }
             issueFieldValues(first: 10) {
               nodes {
                 __typename
                 ... on IssueFieldSingleSelectValue {
                   value
                   optionId
                   field { ... on IssueFieldSingleSelect { id name } }
                 }
               }
             }
           }
         }
       }
     }
     ```
2. **`dev` **und** `research`-Worktree gemeinsam berücksichtigen:**
   - Werte sowohl `docs/backlog-plan.md` auf `dev` als auch `.worktrees/research/docs/backlog-plan.md`
     (bzw. `git show origin/research:docs/backlog-plan.md`) aus.
   - **Wichtig:** Reine Konzept-/Planungstickets auf Branch `research` (z. B. archivierte `/research`-Pläne,
     die bewusst noch nicht nach `dev` gemergt sind) dürfen **nicht** fälschlich als „verwaiste Tickets“
     gelöscht oder doppelt angelegt werden — vermerke sie transparent im Kopfhinweis von
     `docs/backlog-plan.md`.
   - Neue IDs (`[TD-XX]`, `[PERF-XX]`, `[UX-XX]`) werden kollisionsfrei als
     **`max(dev, research, alle GitHub-Issue-Titel) + 1`** vergeben.
3. **Vier-Wege-Delta-Matrix bilden:**
   - **A) Offen im Backlog ohne `[#<N>]`-Link:** GitHub-Issue mit passendem `issueTypeId` und
     Extra-Feld `Priority` nachziehen und Link `[#<N>](https://github.com/stefc/ferrum/issues/<N>)`
     in `docs/backlog-plan.md` eintragen.
   - **B) Offenes GitHub-Issue (`OPEN`, `dev`-Scope) fehlt in `docs/backlog-plan.md`:** Prägnanten
     Eintrag (`<= 4` Sätze) im passenden Bereichs-Cluster und Prioritäts-Block ergänzen.
   - **C) Erledigte Aufgaben (`- [x]` im Backlog oder `CLOSED` auf GitHub):**
     - Ist ein GitHub-Ticket `CLOSED` und der Fix auf `dev` verifiziert, wird der erledigte Punkt bei
       einer Backlog-Bereinigung aus `docs/backlog-plan.md` entfernt (Historie bleibt über
       `docs/report/milestone-*-abschlussbericht.md` und das Git-Log erhalten).
     - Ist ein Backlog-Punkt im Code bereits gelöst, das GitHub-Issue aber noch `OPEN`, prüfe den
       Code-IST-Stand ehrlich und melde das Ticket dem Nutzer zum Schließen (**niemals** ungefragt
       Tickets auf GitHub schließen!).
   - **D) `Priority`- oder Milestone-Drift:** Fehlendes oder abweichendes GitHub-Zusatzfeld `Priority`
     nachpflegen und Tickets mit klarem Ziel-Milestone in `docs/roadmap.md` verlinken.

## 2. GitHub-GraphQL-IDs & Extra-Feld `Priority` (`stefc/ferrum`)

Verwende beim Anlegen (`createIssue`) und Nachpflegen (`setIssueFieldValue` / `updateIssue`)
direkt die verifizierten Node-IDs von `stefc/ferrum` (`repositoryId`: `R_kgDOWZTRKA`):

### A) `issueTypeId` & Standard-`labelIds`

| Typ / Label | GraphQL-ID | Verwendung |
|---|---|---|
| `Technical Debt` (`issueTypeId`) | `IT_kwDOAAcXOM44BiIM` | `[TD-XX]`-Tickets, Architektur-Gaps, Refactoring, Stack-/CI-Härte |
| `Feature` (`issueTypeId`) | `IT_kwDOAAcXOM4CPF7s` | Neue Subsysteme, `[PERF-XX]`, `[UX-XX]`, Hardware-/Input-Features |
| `Bug` (`issueTypeId`) | `IT_kwDOAAcXOM4CPF7r` | Reproduzierbare Fehler & Regressionen |
| `Task` (`issueTypeId`) | `IT_kwDOAAcXOM4CPF7q` | Dokumentation (`docs/manual/`), Hardware-Gegentests, Pflegeaufgaben |
| `enhancement` (`labelIds`) | `LA_kwDOWZTRKM8AAAADJwInlQ` | Standard-Label für Erweiterungen & Tech-Debt-Härtung |
| `documentation` (`labelIds`) | `LA_kwDOWZTRKM8AAAADJwInhA` | Handbuch-, Spezifikations- und Doku-Aufgaben |
| `bug` (`labelIds`) | `LA_kwDOWZTRKM8AAAADJwInbw` | Fehler-Tickets |

### B) Natives GitHub-Zusatzfeld `Priority` (`IssueFieldSingleSelect`)

- **Feld-ID (`Priority`):** `IFSS_kgDOAvmHJA`

| GitHub `Priority` | `singleSelectOptionId` | Zuordnung in `docs/backlog-plan.md` | Leitlinie (`Risiko × Hebel`) |
|---|---|---|---|
| **`Urgent`** (`PINK`) | `IFSSO_kgDOBTVVxw` | **`P1`** (`Priority: Urgent`) | Unmittelbarer Milestone-Blocker, Speicherkorruption, Daten-/Hardware-Gefahr |
| **`High`** (`RED`) | `IFSSO_kgDOBTVVyQ` | **`P1`** (`Priority: High`) | Hohe Sicherheits-/Stabilitätsrelevanz (`VT-d`, `RW1C`, Stack-Reserve, Release-/CI-Gate, offene Kern-HW-Tests) |
| **`Medium`** (`YELLOW`) | `IFSSO_kgDOBTVVyg` | **`P2`** (`Priority: Medium`) | Mittlere Priorität: Laufzeit-/IPC-Ausbau, Host-Testbarkeit, Komfort-Features |
| **`Low`** (`GREEN`) | `IFSSO_kgDOBTVVyw` | **`P3`** (`Priority: Low`) | Modularisierungs-/LOC-Kosmetik, visuelle Feinheiten, optionale Extras |

*(Optionales Zusatzfeld `Effort`: `IFSS_kgDOAvmHJw` mit `High` = `IFSSO_kgDOBTVVzA`, `Medium` =
`IFSSO_kgDOBTVVzQ`, `Low` = `IFSSO_kgDOBTVVzg`.)*

### C) Batch-Anlage & Priority-Nachpflege ohne Shell-Substitution

Schreibe GraphQL-Payloads als JSON-Datei in das Konversations-`scratch/`-Verzeichnis (innerhalb der
Sandbox) und führe danach genau einen `gh api graphql --input <scratch.json>`-Aufruf (`BypassSandbox: true`)
aus:

- **Neues Issue inkl. `Priority` (`createIssue`):**
  ```json
  {
    "repositoryId": "R_kgDOWZTRKA",
    "title": "[TD-XX] Kurzer, präziser Titel",
    "body": "<Tracking-Zeile + max. 4 Sätze + optionaler <details>-Block>",
    "issueTypeId": "IT_kwDOAAcXOM44BiIM",
    "labelIds": ["LA_kwDOWZTRKM8AAAADJwInlQ"],
    "issueFields": [
      {
        "fieldId": "IFSS_kgDOAvmHJA",
        "singleSelectOptionId": "IFSSO_kgDOBTVVyQ"
      }
    ]
  }
  ```
- **`Priority` auf bestehendem Issue setzen/ändern (`setIssueFieldValue`):**
  ```graphql
  mutation SetPrio($input: SetIssueFieldValueInput!) {
    setIssueFieldValue(input: $input) {
      issueFields {
        ... on IssueFieldSingleSelectValue { value }
      }
    }
  }
  ```
  mit
  `variables.input = { "issueId": "<Issue.id>", "issueFields": [{ "fieldId": "IFSS_kgDOAvmHJA", "singleSelectOptionId": "<OptionId>" }] }`.

## 3. Aufbau, Clustering & Kürze-Regeln für `docs/backlog-plan.md`

1. **Nur offene Aufgaben (`- [ ]`):**
   - `docs/backlog-plan.md` führt ausschließlich **offene** Aufgaben. Im Kopfbereich stehen die
     aktuelle Anzahl offener GitHub-Tickets sowie der Hinweis auf
     `docs/report/milestone-*-abschlussbericht.md`
     für abgeschlossene Punkte und auf eventuelle reine `research`-Branch-Tickets.
2. **Sieben feste Bereichs-Cluster (in dieser Reihenfolge):**
   1. `## 1. [TD] Technische Schulden & Architektur-Hardening`
   2. `## 2. [PERF] Build- & Laufzeit-Beschleunigung`
   3. `## 3. [SEC] Sicherheit & Signierung`
   4. `## 4. [UX] Dokumentation, Terminal, Grafik & „Forge Glass“`
   5. `## 5. [INPUT] / [PWR] / [NVRAM] Tastatur, Power & Backlight`
   6. `## 6. [HW] Echte Hardware-Verifikation & Modell-Erweiterungen (A1181..A1502)`
   7. `## 7. [AUDIO] / [CLOCK] Optionale Erweiterungen`
3. **Prioritäts-Sortierung innerhalb jedes Clusters:**
   - Unterabschnitte strikt in der Reihenfolge **`### P1 ...` → `### P2 ...` → `### P3 ...`**
     (innerhalb von `P1` zuerst `Priority: Urgent`, danach `Priority: High`).
4. **Strikte 4-Sätze-Invariante & Format (`AGENTS.md`):**
   - Jeder Backlog-Eintrag und jeder direkt sichtbare Haupttext eines GitHub-Issues darf **maximal
     4 Sätze** umfassen (Deutsch, mit Code-IST-Abgleich, relativen Pfaden ``[`crates/...`](../crates/...)``,
     Ticket-Link ``[#<N>](https://github.com/stefc/ferrum/issues/<N>)`` und Querverweisen).
   - Ausführliche Audit-Nachweise, Abnahmekriterien oder komplette Planungsdokumente gehören auf
     GitHub ausschließlich in einen eingeklappten `<details>`-Block (mit Leerzeile nach `</summary>`).

## 4. Direkte Verlinkung in zukünftige Milestones (`docs/roadmap.md`)

Passt ein offenes oder neu erfasstes Ticket fachlich in einen kommenden Milestone (`Sprint 12 / M12`,
`Sprint 13 / M13`, `Sprint 14 / M14` oder `Ausblick nach v1.0`), wird es **beidseitig** verlinkt:

1. **In `docs/backlog-plan.md` & im GitHub-Issue-Kopf:** Verweis auf den Roadmap-Abschnitt
   (`-> [`M12`](roadmap.md#sprint-12--...)` bzw. GitHub-Blob-URL im Issue-Tracking-Header).
2. **Direkt in `docs/roadmap.md`:** Am zugehörigen `- [ ]`-Punkt des zukünftigen Sprints den
   kompakten Ticket-Verweis ergänzen (z. B. `(**`[TD-30]`** [#53](https://github.com/stefc/ferrum/issues/53))
   ),
   ohne abgeschlossene Milestones (`M1`–`M11`) inhaltlich umzuschreiben.

## 5. Pflicht-Validierung nach jedem Pflege-Lauf

Führe nach jeder Änderung an `docs/backlog-plan.md` oder `docs/roadmap.md` innerhalb der Sandbox
diese Prüfungen aus:

1. **Pfad-Hygiene & Zeilenumbruch (`0` lokale Benutzer-/ `file://`-Pfade, `<= 110` Zeichen):**
   ```bash
   python3 scripts/wrap-markdown.py -w 110 docs/backlog-plan.md docs/roadmap.md
   python3 scripts/wrap-markdown.py -w 110 --check docs/backlog-plan.md docs/roadmap.md
   ! rg -n "file://|/home/" docs/backlog-plan.md docs/roadmap.md
   ```
2. **Vollständigkeits- & Link-Invariante:**
   - `0` erledigte `- [x]`-Zeilen in `docs/backlog-plan.md`,
   - jede Top-Level-Aufgabe (`^- \[ \]`) besitzt mindestens einen
     `https://github.com/stefc/ferrum/issues/<N>`-Link,
   - die Vereinigungsmenge aus verlinkten offenen Issues in `docs/backlog-plan.md` und den explizit
     dokumentierten `research`-Branch-Issues deckt `100 %` aller `OPEN`-Issues auf GitHub ab (`0` Lücken,
     `0` versehentlich noch als offen geführte `CLOSED`-Issues).
3. **Git-Disziplin:**
   - Änderungen erst nach expliziter Freigabe des Nutzers gezielt stagen
     (`git add docs/backlog-plan.md docs/roadmap.md`),
     committen und pushen.
