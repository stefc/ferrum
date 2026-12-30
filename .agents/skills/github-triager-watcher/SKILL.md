---
name: github-triager-watcher
description: >-
  Use this skill when the user asks to triage, classify, or watch open GitHub issues without
  the `ready` label in `stefc/ferrum`: assessing and setting Issue Type (`Bug`, `Feature`,
  `Technical Debt`, `Task`), Priority (`Urgent`, `High`, `Medium`, `Low`), and Effort
  (`High`, `Medium`, `Low`), adding the `ready` label once all three are set, notifying the
  caller, and polling every 15 minutes until 1 hour passes with no new unready issues
  (issues labeled `Refined` count as already triaged).
---

# GitHub Issue Triager & Watcher (`github-triager-watcher`)

Standard-Runbook für die automatisierte Triage und Überwachung offener GitHub-Issues ohne
`ready`-Label in `stefc/ferrum`, bevorzugt als autonomer Subagent (z. B. mit Modell
`Gemini Neon (Low)`), damit der Hauptagent nicht blockiert wird.

## 1. Initialisierung & GitHub-Schema-Abfrage

Führe alle `gh`-Befehle mit `BypassSandbox: true` aus; ändere **keine** Dateien im
Git-Repository.

1. **Label `ready` sicherstellen:**
   - Prüfe per `gh label list --repo stefc/ferrum --limit 100`. Fehlt `ready`, lege es an:
     `gh label create ready --repo stefc/ferrum --color "0E8A16" --description "Issue is triaged with Type, Priority, and Effort"`.
2. **Native Issue-Felder (`Priority`, `Effort`) & Issue-Types abfragen:**
   - Nutze `gh api graphql` auf `repository(owner: "stefc", name: "ferrum")` (**ohne**
     `projectsV2`, da `repo`-Scope genügt):
     ```graphql
     query {
       repository(owner: "stefc", name: "ferrum") {
         id
         issueFields(first: 20) {
           nodes {
             ... on IssueFieldSingleSelect {
               id
               name
               options { id name }
             }
           }
         }
         issues(first: 100, states: OPEN, orderBy: {field: CREATED_AT, direction: ASC}) {
           nodes {
             id
             number
             title
             body
             issueType { name }
             labels(first: 20) { nodes { name } }
             issueFieldValues(first: 10) {
               nodes {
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
   - Bekannte `issueTypeId`-Werte in `stefc/ferrum` (`R_kgDOWZTRKA`):
     - `Technical Debt`: `IT_kwDOAAcXOM44BiIM` (`[TD-XX]`, Refactoring, Architektur-/Stack-/CI-Härte)
     - `Feature`: `IT_kwDOAAcXOM4CPF7s` (`[PERF-XX]`, `[UX-XX]`, neue Subsysteme/Applets/Hardware-Features)
     - `Bug`: `IT_kwDOAAcXOM4CPF7r` (reproduzierbare Fehler & Regressionen)
     - `Task`: `IT_kwDOAAcXOM4CPF7q` (Doku, Hardware-Nachtests, Pflegeaufgaben)
   - Prüfe vorab, ob das native Single-Select-Feld `Effort` bereits unter `issueFields`
     existiert (analog zu `Priority` = `IFSS_kgDOAvmHJA`). Falls es fehlt, nutze ein klares
     Fallback-Label (`effort:high` / `effort:medium` / `effort:low`) oder melde das fehlende
     Feld und dokumentiere es konsistent.

## 2. Triage-Durchlauf für offene Tickets ohne `ready`

Filtere alle offenen Issues heraus, denen das Label `ready` fehlt, und prüfe pro Ticket:

> Label-Pipeline: `ready` (triagiert) → `Refined` (Umsetzungsplan hinterlegt). Tickets mit
> `Refined` gelten als triagiert und werden **nicht** erneut bewertet oder mit `ready`
> versehen (Filter: weder `ready` noch `Refined`).

1. **Issue Type** (`Bug`, `Feature`, `Technical Debt`, `Task`):
   - Wenn noch nicht gesetzt, anhand Titel, Beschreibung und ggf.
     [`docs/backlog-plan.md`](../../../docs/backlog-plan.md)
     bewerten und via `updateIssue` (`issueTypeId`) setzen.
2. **Priority** (`Urgent`, `High`, `Medium`, `Low`):
   - Wenn noch nicht gesetzt, nach **Risiko × Hebel** bewerten:
     - `Urgent`: unmittelbarer Blocker, Speicherkorruption, Daten-/Hardware-Risiko
     - `High`: wichtige Sicherheits-, Hardware-, Treiber- oder Performance-Ziele
     - `Medium`: Komfort-, Modularisierungs-, UX- oder Diagnose-Erweiterungen
     - `Low`: optionale Verfeinerung oder nachrangige Doku-/Lint-Arbeit
   - Via GraphQL `setIssueFieldValue` (`fieldId: "IFSS_kgDOAvmHJA"`) setzen.
3. **Effort** (`High`, `Medium`, `Low`):
   - Wenn noch nicht gesetzt, anhand betroffener Crates/Schichten (`boot`, `kernel`, `hal`,
     Ring-3-Applets, Hardware-Bring-up) bewerten (`Low` = S, `Medium` = M, `High` = L) und
     setzen.
4. **Label `ready` setzen:**
   - Sobald **alle drei** Kriterien (`Issue Type`, `Priority`, `Effort`) gesetzt sind,
     füge das Label `ready` per `gh issue edit <N> --repo stefc/ferrum --add-label ready` hinzu.

## 3. Benachrichtigung & 15-Minuten-Watcher-Schleife

1. **Zusammenfassung an Aufrufer senden:**
   - Sobald keine offenen Tickets ohne `ready` mehr vorliegen, sende eine kompakte
     Zusammenfassung per `send_message` an die übergebene Parent-`conversationId` (bearbeitete
     Tickets inkl. gesetztem `Type`, `Priority`, `Effort` und `ready` bzw. `0` neue Tickets).
2. **15-Minuten-Timer & 1-Stunden-Abbruchbedingung:**
   - Halte einen Zähler `consecutive_empty_cycles`:
     - Wurden in diesem Zyklus Tickets bearbeitet → `consecutive_empty_cycles = 0`.
     - Lagen `0` neue Tickets ohne `ready` vor → `consecutive_empty_cycles += 1`.
   - Solange `consecutive_empty_cycles < 4` (weniger als 1 Stunde = `4 × 15 min` ohne neue
     Tickets):
     - Starte
       `schedule(DurationSeconds=900, Prompt="15-Minuten-Check: Suche erneut auf GitHub nach offenen Tickets ohne Label 'ready'.")`
       und beende den Turn ohne weitere Tool-Calls (niemals `sleep` in der Shell!).
   - Sobald `consecutive_empty_cycles >= 4` (eine volle Stunde ohne neue unklassifizierte
     Tickets):
     - Beende den Watcher-Zyklus und liefere eine kurze Abschlussmeldung an den Aufrufer.
