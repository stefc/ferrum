---
name: backlog-maintain
description: >-
  Use this skill when the user invokes `/backlog-maintain` or asks to audit, reconcile,
  clean up, or maintain GitHub backlog hygiene (`stefc/ferrum`) against the codebase and
  `docs/roadmap.md`: detecting duplicate or stale/already-implemented GitHub issues,
  verifying `Issue Type`, `Priority`, `Effort`, and workflow labels (`ready`/`refined`/`planned`),
  cross-checking `.worktrees/research` plan files, and linking selected issues into future
  milestones in `docs/roadmap.md`.
---

# FerrumOS GitHub-Backlog-Hygiene & Roadmap-Abgleich (`backlog-maintain`)

Standard-Runbook für die laufende Pflege des GitHub-Backlogs in `stefc/ferrum` sowie den Abgleich mit dem
Codebestand und den zukünftigen Milestones in [`docs/roadmap.md`](../../../docs/roadmap.md).
**Alleinige Wahrheit ist immer GitHub (`stefc/ferrum`)** — es wird keine lokale Backlog-Markdown-Datei
geführt.

**Modellwahl (Standard):** GraphQL-Bestandsaufnahmen, Triage-/Label-Prüfungen, `docs/roadmap.md`-Links und
`wrap-markdown.py`-Checks bevorzugt mit **`Gemini Helium (Low)`** (Subagent `TypeName: "self"`,
`Model: "Gemini Helium (Low)"`). Nur für nicht-triviale Code-Prüfungen („bereits im Code gelöst?") auf
`Gemini Helium (Medium)` hochstufen.

## 1. Bestandsaufnahme (GitHub, Code & `.worktrees/research`)

Bevor Labels, Felder oder `docs/roadmap.md` angepasst werden, den vollständigen IST-Stand erheben:

1. **Alle GitHub-Issues inkl. `issueType` & Extra-Feldern (`Priority`, `Effort`) abfragen:**
   - Primär MCP-Server `github` nutzen; für `issueType` und native `issueFields` (`Priority`, `Effort`)
     per `gh api graphql` (`BypassSandbox: true`, ohne `projectsV2`) ergänzen:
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
             labels(first: 20) { nodes { name } }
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
2. **Code- & Research-Abgleich:**
   - Offene Issues gegen den aktuellen Codebestand auf `dev` (über `rust-analyzer` / `rg` / `git log`)
     sowie Planungsdateien unter `docs/research/*.md` (und ggf. `.worktrees/research/docs/research/*.md`)
     prüfen.
3. **Vier-Wege-Hygiene-Check:**
   - **A) Fehlende Triage-Felder (`Issue Type`, `Priority`, `Effort`) oder fehlende Workflow-Labels
     (`ready` / `refined` / `planned`):** Lücken melden bzw. über `product-owner` nachziehen.
   - **B) Duplikate oder thematische Überschneidungen unter offenen Issues:** Erkannte Duplikate mit
     konkretem Verweis auf das jeweilige Schwester-Ticket dem Nutzer melden.
   - **C) Bereits im Code gelöste, auf GitHub noch `OPEN` stehende Issues:** Code-IST-Stand ehrlich prüfen
     und dem Nutzer mit Commit-/Datei-Beleg zum Schließen vorschlagen (**niemals** ungefragt Issues auf
     GitHub schließen!).
   - **D) `Priority`- oder Milestone-Drift:** Fehlende oder abweichende GitHub-Milestones nachpflegen und
     passende Tickets in [`docs/roadmap.md`](../../../docs/roadmap.md) verlinken.

## 2. Verifizierte GitHub-GraphQL-IDs (`stefc/ferrum`)

Verwende beim Anlegen oder Nachpflegen direkt die verifizierten Node-IDs von `stefc/ferrum`
(`repositoryId`: `R_kgDOWZTRKA`):

### A) `issueTypeId` & Standard-`labelIds`

| Typ / Label | GraphQL-ID | Verwendung |
|---|---|---|
| `Technical Debt` (`issueTypeId`) | `IT_kwDOAAcXOM44BiIM` | Architektur-Gaps, Refactoring, Stack-/CI-/ISA-Härte |
| `Feature` (`issueTypeId`) | `IT_kwDOAAcXOM4CPF7s` | Neue Subsysteme, Performance-, UX-, Hardware-/Input-Features |
| `Bug` (`issueTypeId`) | `IT_kwDOAAcXOM4CPF7r` | Reproduzierbare Fehler & Regressionen |
| `Task` (`issueTypeId`) | `IT_kwDOAAcXOM4CPF7q` | Dokumentation (`docs/manual/`), Hardware-Gegentests, Pflegeaufgaben |
| `enhancement` (`labelIds`) | `LA_kwDOWZTRKM8AAAADJwInlQ` | Standard-Label für Erweiterungen & Tech-Debt-Härtung |
| `documentation` (`labelIds`) | `LA_kwDOWZTRKM8AAAADJwInhA` | Handbuch-, Spezifikations- und Doku-Aufgaben |
| `bug` (`labelIds`) | `LA_kwDOWZTRKM8AAAADJwInbw` | Fehler-Tickets |

### B) Natives GitHub-Zusatzfeld `Priority` & `Effort` (`IssueFieldSingleSelect`)

- **Feld-ID (`Priority`):** `IFSS_kgDOAvmHJA`
  - **`Urgent`** (`PINK`): `IFSSO_kgDOBTVVxw` — Unmittelbarer Milestone-Blocker, Speicherkorruption,
    Daten-/Hardware-Gefahr
  - **`High`** (`RED`): `IFSSO_kgDOBTVVyQ` — Hohe Sicherheits-/Stabilitätsrelevanz (`VT-d`, `RW1C`,
    Stack-Reserve, Release-/CI-Gate, offene Kern-HW-Tests)
  - **`Medium`** (`YELLOW`): `IFSSO_kgDOBTVVyg` — Mittlere Priorität: Laufzeit-/IPC-Ausbau, Host-Testbarkeit,
    Komfort-Features
  - **`Low`** (`GREEN`): `IFSSO_kgDOBTVVyw` — Modularisierungs-/LOC-Kosmetik, visuelle Feinheiten, optionale
    Extras
- **Feld-ID (`Effort`):** `IFSS_kgDOAvmHJw`
  - **`High`**: `IFSSO_kgDOBTVVzA` | **`Medium`**: `IFSSO_kgDOBTVVzQ` | **`Low`**: `IFSSO_kgDOBTVVzg`

### C) Batch-Anlage & Feld-Update ohne Shell-Substitution

Schreibe GraphQL-Payloads als JSON-Datei in das Konversations-`scratch/`-Verzeichnis (innerhalb der
Sandbox) und führe danach einen `gh api graphql --input <scratch.json>`-Aufruf (`BypassSandbox: true`)
aus:

- **`Priority`/`Effort` auf bestehendem Issue setzen (`setIssueFieldValue`):**
  ```graphql
  mutation SetIssueField($input: SetIssueFieldValueInput!) {
    setIssueFieldValue(input: $input) {
      issueFields {
        ... on IssueFieldSingleSelectValue { value }
      }
    }
  }
  ```

## 3. Verlinkung mit zukünftigen Milestones (`docs/roadmap.md`)

Passt ein offenes GitHub-Issue fachlich in einen kommenden Milestone (`docs/roadmap.md`), wird es
sauber auf GitHub dem Milestone zugewiesen und in `docs/roadmap.md` am zugehörigen `- [ ]`-Punkt
verlinkt (`[#<N>](https://github.com/stefc/ferrum/issues/<N>)`), ohne abgeschlossene Milestones
inhaltlich umzuschreiben.

## 4. Pflicht-Validierung bei Änderungen an `docs/roadmap.md`

Führe nach jeder Änderung an `docs/roadmap.md` innerhalb der Sandbox diese Prüfungen aus:

```bash
cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 docs/roadmap.md
cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 --check docs/roadmap.md
! rg -n "file://|/home/" docs/roadmap.md
```

Änderungen an `docs/roadmap.md` erst nach expliziter Freigabe des Nutzers committen (`git add
docs/roadmap.md`) und pushen.
