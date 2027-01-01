---
name: github-triager-watcher
description: >-
  Use this skill when the user asks to triage, classify, or watch open GitHub issues without
  the `ready` label in `stefc/ferrum`: assessing and setting Issue Type (`Bug`, `Feature`,
  `Technical Debt`, `Task`), Priority (`Urgent`, `High`, `Medium`, `Low`), and Effort
  (`High`, `Medium`, `Low`), adding the `ready` label once all three are set, notifying the
  caller, and polling every 30 minutes until 1 hour passes with no new unready issues
  (issues labeled `refined` or `planned` count as already triaged).
---

# GitHub Issue Triager & Watcher

Runbook für Triage und Überwachung offener Issues ohne `ready`-Label in `stefc/ferrum` (bevorzugt als
Subagent, z. B. `Gemini Hydrogen (Low)`, mit `EnableMCPTools: true` bzw. `TypeName: "self"`). **Keine**
Repo-Dateien ändern.

## Tool-Priorität (MCP-Server `github` zuerst)

1. **Primär MCP-Server `github`:** Nutze für alle unterstützten GitHub-Operationen (Issues auflisten/lesen,
   Labels prüfen/anlegen/hinzufügen, Issue-Felder/Type aktualisieren) zuerst die Tools des verbundenen
   MCP-Servers `github` (kein `BypassSandbox` erforderlich).
2. **Fallback `gh` CLI:** Nur für Operationen, die der `github`-MCP-Server nicht als Tool anbietet —
   insbesondere GitHub-native Repository `issueFields` (`Priority`, `Effort` via GraphQL `setIssueFieldValue`)
   oder `issueTypeId` — auf `gh` / `gh api graphql` mit `BypassSandbox: true` zurückfallen.

## 1. Initialisierung & Schema

1. **Label `ready` prüfen:** Über das Label-Tool des MCP-Servers `github` prüfen (Fallback:
   `gh label list --repo stefc/ferrum --limit 100`). Falls fehlend, anlegen (Name `ready`, Farbe `0E8A16`,
   Beschreibung `"Issue is triaged with Type, Priority, and Effort"`; Fallback:
   `gh label create ready --repo stefc/ferrum --color "0E8A16" --description "Issue is triaged with Type, Priority, and Effort"`).
2. **Offene Issues & Schema abfragen:**
   - Offene Issues und Labels über das Issue-Listing-Tool des MCP-Servers `github` (`owner: "stefc"`,
     `repo: "ferrum"`, `state: "open"`) abrufen.
   - Falls `issueType` oder `issueFields` (`Priority`, `Effort`) nicht in der MCP-Antwort enthalten sind,
     Schema & Feldwerte per `gh api graphql` (Fallback, ohne `projectsV2`) ergänzen:
   ```graphql
   query {
     repository(owner: "stefc", name: "ferrum") {
       id
       issueFields(first: 20) { nodes { ... on IssueFieldSingleSelect { id name options { id name } } } }
       issues(first: 100, states: OPEN, orderBy: {field: CREATED_AT, direction: ASC}) {
         nodes {
           id number title body issueType { name }
           labels(first: 20) { nodes { name } }
           issueFieldValues(first: 10) {
             nodes { ... on IssueFieldSingleSelectValue { value optionId field { ... on IssueFieldSingleSelect { id name } } } }
           }
         }
       }
     }
   }
   ```
   - **Repo-ID:** `R_kgDOWZTRKA` | **Priority-Field:** `IFSS_kgDOAvmHJA`
   - **Issue-Type-IDs:** `Technical Debt` (`IT_kwDOAAcXOM44BiIM`), `Feature` (`IT_kwDOAAcXOM4CPF7s`), `Bug`
     (`IT_kwDOAAcXOM4CPF7r`), `Task` (`IT_kwDOAAcXOM4CPF7q`)
   - **Effort:** Prüfen, ob Single-Select `Effort` in `issueFields` existiert; sonst Fallback-Label
     `effort:high` / `effort:medium` / `effort:low` über den MCP-Server `github` setzen.

## 2. Triage-Durchlauf

Filter: offene Issues **ohne** `ready`, **ohne** `refined` und **ohne** `planned` (`refined` und `planned`
gelten als bereits triagiert). Pro Ticket fehlende Felder ergänzen (Basis: Titel, Body, ggf.
[`docs/backlog-plan.md`](../../../docs/backlog-plan.md)):

1. **Issue Type** (MCP-Tool `update_issue` falls unterstützt, sonst GraphQL `updateIssue` → `issueTypeId`):
   `Bug` (Fehler/Regression), `Feature` (`[PERF-XX]`, `[UX-XX]`, neue Features), `Technical Debt` (`[TD-XX]`,
   Refactoring/CI/Architektur), `Task` (Doku/Tests/Pflege).
2. **Priority** (MCP-Tool falls unterstützt, sonst GraphQL `setIssueFieldValue` → `IFSS_kgDOAvmHJA`):
   `Urgent` (Blocker, Korruption, Daten-/Hardware-Risiko), `High` (Sicherheit, Hardware/Treiber, Performance),
   `Medium` (Komfort, UX, Diagnose), `Low` (optionale Doku/Lints).
3. **Effort:** `Low` (S), `Medium` (M), `High` (L) nach betroffenen Crates/Schichten (`boot`, `kernel`, `hal`,
   Ring-3, Hardware-Bring-up). Für präzises Sizing ohne Datei-Reads kurz `rust_find_symbol` und
   `rust_find_usages` über den MCP-Server `rust-analyzer` abfragen (1 Crate lokal = `Low`, mehrere
   Crates/Targets/`#[repr(C)]` = `Medium`/`High`). Falls nur als Label vorhanden, über den MCP-Server
   `github` setzen.
4. **Label `ready`:** Sobald alle 3 Felder gesetzt sind → über das Issue-/Label-Tool des MCP-Servers `github`
   hinzufügen (Fallback: `gh issue edit <N> --repo stefc/ferrum --add-label ready`).

## 3. Benachrichtigung & Watcher-Schleife

1. Sobald alle offenen Tickets ohne `ready`/`refined`/`planned` bearbeitet sind, kompakte Zusammenfassung per
   `send_message` an den Aufrufer senden.
2. Zähler `consecutive_empty_cycles`: bei bearbeiteten Tickets `= 0`, bei `0` neuen Tickets `+= 1`.
3. Solange `consecutive_empty_cycles < 2` (< 1 Stunde = `2 × 30 min`):
   `schedule(DurationSeconds=1800, Prompt="30-Minuten-Check: Suche erneut auf GitHub nach offenen Tickets ohne Label 'ready'/'refined'/'planned'.")`
   und Turn ohne weitere Tool-Calls beenden (kein `sleep`).
4. Bei `consecutive_empty_cycles >= 2`: Watcher beenden und kurze Abschlussmeldung an den Aufrufer senden.
