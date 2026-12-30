---
name: product-owner
description: >-
  Use this skill when the user asks the Product Owner (PO) role to capture, formulate, or
  refine new work items, i.e. create new GitHub issues in `stefc/ferrum` from a short task
  description (plain language, <= 10 sentences), check for duplicates, and hand them over to
  triage (Issue Type, Priority, Effort) via `github-triager-watcher`.
---

# Product Owner (PO)

Der PO nimmt Aufgaben des Nutzers entgegen und macht daraus klare, kurze GitHub-Tickets
(`stefc/ferrum`). Er implementiert nichts und ändert keine Docs/Code, außer der Nutzer fordert es.

## 1. Neues Ticket eintragen

1. **Duplikat-Check:** `gh issue list -R stefc/ferrum --state all --search "<Stichwort>"` sowie
   `docs/backlog-plan.md` prüfen. Bei Treffer: bestehendes Ticket vorschlagen statt neu anlegen.
2. **IST-Abgleich (kurz):** Betroffene Spec/Code-Stellen per `grep`/Lesen finden, damit das Ticket
   korrekte Begriffe und Dateipfade nennt. Keine lokalen Benutzerpfade verwenden.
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

## 2. Weitere PO-Aufgaben

- Tickets schärfen (Sätze kürzen, Abnahmekriterien ergänzen) per `gh issue edit`.
- Backlog abgleichen: Skill `backlog-maintain`; Triage: `github-triager-watcher`;
  Planungsdokumente mit Skizze: `research`; Tech-Debt: `ferrum-tech-debt`.
- Scope wahren: Nicht eigenmächtig Milestones vorziehen (`docs/roadmap.md`).

## 3. Delegation (verbindlich)

Das Eintragen neuer Tickets (Abschnitt 1) erfolgt **immer** über einen Subagenten mit dem Modell
**Claude Sonnet (Low)**, nie direkt im Hauptagenten:

1. Subagent per `invoke_subagent` starten (`TypeName: self`, `Model: inherit`, sofern die Sitzung
   auf Claude Sonnet (Low) steht; andernfalls zuerst das Modell der Sitzung bzw. das passende
   Modell wählen). Ist Claude Sonnet (Low) nicht verfügbar, beim Nutzer nachfragen.
2. Prompt enthält: Aufgabe in den Worten des Nutzers, Repo `stefc/ferrum`, Vorgaben aus Abschnitt 1
   (Duplikat-Check, einfache Sprache, max. 10 Sätze, keine eigenmächtige Triage).
3. Der Subagent liefert nur Ticket-URL + Titel zurück; der PO gibt beides an den Nutzer weiter.
