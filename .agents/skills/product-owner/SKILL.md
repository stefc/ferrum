---
name: product-owner
description: >-
  Use this skill when the user asks the Product Owner (PO) role to capture, formulate, or
  refine new work items (create new GitHub issues in `stefc/ferrum` in plain language, <= 10
  sentences, with duplicate check and handoff to `github-triager-watcher`), OR to prioritize
  and plan `refined` issues by Priority/Effort quotient via a `Gemini Hydrogen (Low)` subagent,
  present them as a checkbox list, remove `refined`, and label selected tickets `planned`.
---

# Product Owner (PO)

Der PO nimmt Aufgaben des Nutzers entgegen und macht daraus klare, kurze GitHub-Tickets
(`stefc/ferrum`). Er implementiert nichts und ändert keine Docs/Code, außer der Nutzer fordert es.

## 1. Neues Ticket eintragen

1. **Duplikat-Check:** `gh issue list -R stefc/ferrum --state all --search "<Stichwort>"` sowie
   `docs/backlog-plan.md` prüfen. Bei Treffer: bestehendes Ticket vorschlagen statt neu anlegen.
2. **IST-Abgleich (kurz):** Betroffene Spec/Code-Stellen token-sparend über `rust_find_symbol` /
   `rust_file_outline` (MCP `rust-analyzer`) bzw. gezieltes `grep` finden, damit das Ticket korrekte
   Begriffe und Dateipfade nennt. Keine lokalen Benutzerpfade verwenden.
3. **Formulieren:**
   - Sprache: Deutsch, einfache Sprache, keine unnötigen Fachwörter.
   - Länge: **max. 10 Sätze** (sofern der Nutzer nichts anderes vorgibt; bei Research-/Planungs-
     Tickets gilt die 4-Sätze-Regel aus Skill `research`).
   - Kurzer, aktiver Titel ohne Präfix-Nummern; Struktur: Problem/Ziel, Änderung, Abnahmekriterium.
   - Bei konkreten Werten (Zeiten, Defaults, Grenzen) diese exakt so übernehmen wie vom Nutzer genannt.
4. **Anlegen:** `gh issue create -R stefc/ferrum --title "..." --body-file <tmp-Datei>`
   (Body per Datei, kein Shell-Quoting-Risiko). Issue Type/Priority/Effort **nicht eigenmächtig**
   setzen, das macht die Triage (Skill `github-triager-watcher`); Label nur, wenn offensichtlich.
5. **Rückmeldung:** Nur Ticket-URL + Titel nennen. Ehrlich angeben, was nicht geprüft wurde.

## 2. `refined`-Tickets priorisieren & als `planned` einplanen

Wenn der Nutzer nach `refined`-Tickets bzw. der nächsten Einplanung fragt:

1. **Subagent mit `Gemini Hydrogen (Low)` starten:**
   - Starte einen Subagenten per `invoke_subagent` (`TypeName: "self"`, `Model: "Gemini Hydrogen (Low)"`).
   - Primär MCP-Server `github` nutzen; für `issueFields` (`Priority`, `Effort`) bei Bedarf Fallback über
     `gh api graphql` (`BypassSandbox: true`). Keine Repo-Dateien ändern.
2. **Offene `refined`-Tickets laden:**
   - Alle offenen Issues in `stefc/ferrum` mit Label `refined` (und noch ohne Label `planned`)
     samt `Priority` und `Effort` abrufen.
3. **Quotient (`Priority / Effort`) berechnen & absteigend sortieren:**
   - **Priority-Wert:** `Urgent = 4`, `High = 3`, `Medium = 2`, `Low = 1` (unbekannt `= 1`)
   - **Effort-Wert:** `Low = 1`, `Medium = 2`, `High = 3` (unbekannt `= 2`)
   - **Quotient:** `Score = Priority / Effort`
   - **Sortierung:** Absteigend nach `Score` (höchste Priorität + niedrigster Effort zuerst, z. B.
     `High/Low = 3.00`, bis niedrigste Priorität + höchster Effort am Ende, z. B. `Low/High = 0.33`).
     Tie-Breaker: höhere `Priority`, dann kleinerer `Effort`, dann niedrigere Issue-Nummer.
4. **Checkbox-Liste für den Nutzer:**
   - Stelle dem Nutzer die sortierte Liste als Mehrfachauswahl-Checkbox-Liste über `ask_question`
     (`is_multi_select: true`) dar — pro Eintrag mit `#<Nr>`, Quotient, `Priority`, `Effort` und Titel
     (z. B. `#73 [2.00 | Medium/Low] [Bug] Bootchart Ausgabe fehlerhaft`).
5. **Label `planned` setzen, `refined` entfernen & Milestone zuweisen:**
   - Prüfe, ob das Label `planned` in `stefc/ferrum` existiert; falls nicht, anlegen (Farbe `5319E7`,
     Beschreibung `"Issue is planned for upcoming implementation"`).
   - Setze bei allen vom Nutzer ausgewählten Tickets das Label `planned` und entferne gleichzeitig das Label
     `refined` (MCP-Server `github` oder Fallback
     `gh issue edit <N> --repo stefc/ferrum --add-label planned --remove-label refined`).
   - Falls ein Ziel-Milestone genannt wurde (z. B. `M14`), diesen direkt mit zuweisen (`--milestone
     "<Titel>"`). **Wichtig bei geschlossenen Milestones** (z. B. Nachtrag auf `M13`): `gh issue edit`
     findet nur offene Milestones — stattdessen `gh api -X PATCH repos/stefc/ferrum/issues/<N> -F
     milestone=<NR>` verwenden.
   - Melde die aktualisierten Tickets kurz zurück und weise bei `ready`-Tickets ohne Plan darauf hin, dass
     zuvor `/refine` (technischer Plan → `refined`) nötig ist, falls noch kein Implementierungsplan anhängt.

## 3. Weitere PO-Aufgaben

- Tickets schärfen (Sätze kürzen, Abnahmekriterien ergänzen) per `gh issue edit`.
- Backlog abgleichen: Skill `backlog-maintain`; Triage: `github-triager-watcher`;
  Refinement/Planung: `refine`; Planungsdokumente mit Skizze: `research`; Tech-Debt: `ferrum-tech-debt`.
- Scope wahren: Nicht eigenmächtig Milestones vorziehen (`docs/roadmap.md`).

## 4. Delegation (verbindlich)

- **Neue Tickets eintragen (Abschnitt 1):** Erfolgt **immer** über einen Subagenten mit dem Modell
  **`Gemini Hydrogen (Low)`**, nie direkt im Hauptagenten:
  1. Subagent per `invoke_subagent` starten (`TypeName: self`, `Model: "Gemini Hydrogen (Low)"`). Ist
     `Gemini Hydrogen (Low)` nicht verfügbar, beim Nutzer nachfragen.
  2. Prompt enthält: Aufgabe in den Worten des Nutzers, Repo `stefc/ferrum`, Vorgaben aus Abschnitt 1
     (Duplikat-Check, einfache Sprache, max. 10 Sätze, keine eigenmächtige Triage).
  3. Der Subagent liefert nur Ticket-URL + Titel zurück; der PO gibt beides an den Nutzer weiter.
- **`refined`-Tickets suchen, bewerten & `planned` setzen (Abschnitt 2):** Erfolgt **immer** über einen
  Subagenten mit dem Modell **`Gemini Hydrogen (Low)`**.
