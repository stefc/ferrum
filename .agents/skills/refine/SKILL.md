---
name: refine
description: >-
  Use this skill when the user invokes `/refine` or asks to refine/plan open GitHub issues
  labeled `ready` in `stefc/ferrum`: listing all `ready` issues, asking the user which ones
  to plan, delegating each selected issue to a Gemini Helium subagent scaled by Effort
  (`Low` -> `Gemini Helium (Low)`, `Medium` -> `Gemini Helium (Medium)`, else ->
  `Gemini Helium (High)`), writing a 4-sentence summary plus the full (phased) plan directly
  to the GitHub issue without modifying any repository files, removing `ready`, and adding
  `refined`.
---

# GitHub Issue Refiner (`refine`)

Runbook zum Planen (`Refinement`) offener GitHub-Issues mit dem Label `ready` in `stefc/ferrum`.
**Strikte Regel:** Während der gesamten Planung werden **keinerlei Änderungen am Code oder an Repo-Dateien**
vorgenommen. Der Plan wird ausschließlich an das jeweilige GitHub-Ticket angehängt.

## Tool-Priorität (MCP-Server `github` zuerst)

1. **Primär MCP-Server `github`:** Nutze für alle unterstützten GitHub-Operationen (Issues auflisten/lesen,
   Issue-Body aktualisieren, Labels prüfen/anlegen/ändern) zuerst die Tools des verbundenen MCP-Servers
   `github` (kein `BypassSandbox` erforderlich).
2. **Fallback `gh` CLI:** Nur für Operationen, die der `github`-MCP-Server nicht anbietet (z. B.
   GitHub-native `issueFields` wie `Effort` oder `Priority` via GraphQL), auf `gh` / `gh api graphql` mit
   `BypassSandbox: true` zurückfallen.

## 1. Initialisierung & `ready`-Issues laden

1. **Label `refined` prüfen:** Über den MCP-Server `github` prüfen, ob ein Label `refined` (GitHub-Labels
   sind case-insensitive) existiert (Fallback: `gh label list --repo stefc/ferrum --limit 100`). Falls es
   fehlt, anlegen:
   - Name: `refined`, Farbe: `1D76DB`, Beschreibung: `"Issue has an attached implementation plan"`
   - Fallback:
     `gh label create refined --repo stefc/ferrum --color "1D76DB" --description "Issue has an attached implementation plan"`
2. **Offene `ready`-Issues abrufen:**
   - Alle offenen Issues in `stefc/ferrum` mit Label `ready` (und ohne `refined`/`planned`) laden — inkl.
     Nummer, Titel, Body, Labels, `Issue Type`, `Priority` und **`Effort`**.
   - Falls `Effort` weder als Label (`effort:low`, `effort:medium`, `effort:high`) noch in der MCP-Antwort
     steht, per `gh api graphql` (`issueFieldValues` → `Effort`) nachladen.
   - Falls keine offenen `ready`-Issues existieren, dies dem Nutzer kurz melden und beenden.

## 2. Nutzer per Checkbox-Liste fragen

Stelle dem Nutzer die gefundenen `ready`-Issues kompakt als **Mehrfachauswahl-Checkbox-Liste** über
`ask_question` (`is_multi_select: true`) vor — pro Eintrag mit `#<Nr>`, `Priority`, `Effort`, gewähltem
Helium-Modell und Titel (z. B. `#76 [Medium/Low · Helium (Low)] ipcbench-Ausgabe modernisieren`). Bei sehr
vielen offenen `ready`-Issues (z. B. > 20) sortiere die neuesten bzw. höchstpriorisierten zuerst oder frage
in übersichtlichen Blöcken. Beginne erst nach der Auswahl mit der Planung.

*(Falls der Nutzer bereits konkrete Issue-Nummern nennt, z. B. `refine #17, #64`, direkt diese prüfen:
Tickets, die bereits `refined` oder `planned` sind, nicht überschreiben, sondern melden, und nur die
verbleibenden `ready`-Tickets ohne erneute Rückfrage planen.)*

## 3. Planung per Gemini-Helium-Subagent (Effort-Mapping)

Definiere einmalig pro `/refine`-Session über `define_subagent` einen dedizierten, strikt lesenden
Analyse-Subagenten mit MCP-Zugriff:
- `Name`: `"refine-rust-researcher"`
- `EnableWriteTools`: `false` (garantiert **keinerlei** Datei-/Repo-Änderungen oder Shell-Schreibbefehle)
- `EnableSubagentTools`: `false`
- `EnableMCPTools`: `true` (schaltet den MCP-Server `rust-analyzer` für strukturelle Code-Analyse frei)

Für jedes vom Nutzer bestätigte Ticket wird anschließend `invoke_subagent` mit
`TypeName: "refine-rust-researcher"` gestartet:

| Effort des Tickets | Modell (`Model`-Parameter) |
| :--- | :--- |
| `Low` / `effort:low` | `Gemini Helium (Low)` |
| `Medium` / `effort:medium` | `Gemini Helium (Medium)` |
| Alle anderen (`High`, `effort:high`, unbekannt) | `Gemini Helium (High)` |

**Auftrag an den Subagenten:**
- **Token-Budget-Disziplin (MCP-First / Skeleton-Before-Body):** Nutze für Rust-Code zuerst den
  MCP-Server `rust-analyzer` (`rust_find_symbol`, `rust_file_outline`, `rust_find_usages`, optional
  `rust_workspace_map`/`rust_ferrum_audit`; lies nur die Schemas der Tools, die du direkt brauchst).
  Lies `.rs`-Dateien `> 200` Zeilen **niemals** pauschal ab Zeile 1 über `read_file`: hole zuerst per
  `rust_file_outline` die Signaturen & Zeilenbereiche und lade einzelne Funktionen/Structs anschließend
  gezielt per `rust_read_symbol` statt `read_file` (`read_file` nur noch für `docs/`, `scripts/` oder
  einzelne Zeilenbereiche, die kein einzelnes Item sind). Ist `rust-analyzer` nicht initialisiert, melde
  dies kurz und falle auf gezielte Suchen + enge `read_file`-Fenster zurück.
- Lies die relevanten Stellen in der Codebase und Doku (`docs/`, `AGENTS.md`, betroffene Crates) rein lesend
  — **keine Datei-Änderungen**.
- Erstelle einen konkreten, umsetzbaren Implementierungsplan auf Deutsch:
  - **Komplexe Tickets** (mehrere Crates/Schichten, Architektur-/Treiber-/ABI-Änderungen oder `Effort` >=
    `Medium`) zwingend in **mehrere Phasen** (`Phase 1`, `Phase 2`, …) unterteilen, jeweils mit Ziel,
    betroffenen Dateien/Modulen und konkreten Verifikationsschritten (Tests, Clippy, QEMU/ISA/Stack-Checks).
  - Risiken, Randfälle und offene Fragen knapp benennen.
- Liefere exakt zwei Teile zurück:
  1. **Zusammenfassung** der Planung in **genau 4 Sätzen** (klare, verständliche Sprache).
  2. **Vollständiger Plan** in sauberem Markdown.

## 4. Plan an das Ticket anhängen & Labels aktualisieren

Für jedes fertig geplante Ticket:

1. **Ticket-Beschreibung aktualisieren** (MCP-Tool `update_issue`, Fallback: `gh issue edit <N> --repo
   stefc/ferrum --body-file -`):
   - **Kopf (Ticket-Beschreibung):** Die **4-Sätze-Zusammenfassung** der Planung.
   - **Angehängter Plan:** Direkt darunter in einem aufklappbaren `<details>`-Block:
     ```markdown
     <4-Sätze-Zusammenfassung der Planung>

     <details>
     <summary>Implementierungsplan</summary>

     <Vollständiger Plan (bei komplexen Tickets in Phasen unterteilt)>

     </details>
     ```
   - Falls die ursprüngliche Ticket-Beschreibung wichtige Referenzen (z. B. Logs, Hardware-IDs, Links)
     enthielt, diese am Ende des Plans unter `### Ursprünglicher Kontext` bewahren.
2. **Labels umstellen:**
   - Label `ready` **entfernen**
   - Label `refined` **hinzufügen**
   - (Primär über MCP-Server `github`; Fallback: `gh issue edit <N> --repo stefc/ferrum --remove-label ready
     --add-label refined`).

## 5. Abschlussmeldung

Gib dem Nutzer eine kompakte Übersicht aller geplanten Tickets (Nummer, Titel, genutztes Helium-Modell,
Anzahl Phasen, neuer Status `refined`) sowie ggf. übersprungener Tickets.
