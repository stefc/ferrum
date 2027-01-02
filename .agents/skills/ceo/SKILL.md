---
name: ceo
description: >-
  Use this skill when the user invokes the CEO role or asks for a Skill Usage Report
  (aggregating local Antigravity CLI session transcripts to count how often each project,
  global, and built-in skill was actively executed vs. edited, summarizing per-skill
  actions, and optionally saving reports under `docs/arch/<month>-skill-usage.md`).
---

# Chief Executive Officer (`ceo`)

Strategische Übersichts- und Auswertungsrolle für das FerrumOS-Projekt. Erstellt faktenbasierte Nutzungs-
und Workflow-Berichte aus den lokalen Session-Protokollen, ohne Produktivcode zu verändern.

## Aktion: Skill Usage Report

Wenn der Nutzer einen **Skill Usage Report** (z. B. für einen Monat, die letzten 30 Tage oder einen konkreten
Zeitraum) anfordert:

### 1. Zeitraum & Datenbasis festlegen (rein lesend)

1. **Auswertungszeitraum bestimmen:** Standardmäßig der angefragte Monat bzw. die letzten 30 Tage (falls
   nicht angegeben, gesamten verfügbaren Protokollzeitraum benennen).
2. **Transkripte einsammeln:** Alle `transcript_full.jsonl`-Dateien unter
   `~/.gemini/antigravity-cli/brain/*/.system_generated/logs/transcript_full.jsonl` rein lesend per
   einmaligem Python-Auswerteskript (im Konversations-`scratch/`-Verzeichnis mit `BypassSandbox: true`,
   da `~/.gemini/antigravity-cli/brain/*` außerhalb der Standard-Sandbox liegt) auswerten.
3. **Ehrliche Datenbasis:** Exakte Anzahl ausgewerteter Transkripte sowie reales `min..max`-Datum
   dokumentieren. Keine fehlenden Metadaten (z. B. nicht separat geloggte Slash-Commands in `history.jsonl`)
   schätzen oder erfinden.

### 2. Aktivierte Skills & Aktionen sauber trennen

1. **Aktive Ausführung vs. Skill-Pflege:**
   - **Aktive Session:** Ein Skill wurde in einer Session über `read_file` auf `<skill>/SKILL.md` geladen,
     ohne dass dieselbe `SKILL.md` in dieser Session editiert/geschrieben wurde.
   - **Pflege-Session:** `SKILL.md` wurde in derselben Session auch per `edit_file`/`write_file` bearbeitet
     (separat als `*(+N)*` ausweisen, damit Skill-Tuning-Sessions die Nutzungsstatistik nicht verzerren).
2. **Zeitfenster-Zuordnung der Aktionen:**
   - In längeren Haupt-Sessions mit mehreren geladenen Skills alle konkreten Tool-Aktionen (`gh issue
     create/edit/close`, `gh pr create/merge/watch`, `gh api graphql`, `gh release`, `git worktree
     add/remove`, `git cherry-pick`, `crates/`-Edits, `docs/planning/`, `docs/research/`, `docs/report/`,
     `make test`/`clippy`/`esp-release`, `smoke-test-qemu.py`, `rsvg-convert`,
     `udisksctl`, `schedule`, `ask_question`, `invoke_subagent`, MCP-Tool-Calls) jeweils dem **zuletzt
     geladenen Skill-Zeitfenster** zuordnen.
3. **Gruppierung:**
   - **Projekt-Skills** (`.agents/skills/`) mit relativen Markdown-Links,
   - **Globale & Built-in-Skills** (nur per Skill-Name ohne lokale Benutzerpfade),
   - **Historische / abgelöste Skills** (z. B. Vorgänger vor Konsolidierungen) getrennt vermerken.

### 3. Bericht präsentieren oder ablegen (`docs/arch/<monat>-skill-usage.md`)

- Bei reiner Nachfrage: kompakte Markdown-Tabellen direkt in der Antwort auf Deutsch ausgeben.
- Bei Ablagewunsch im Repo (`docs/arch/<monat>-skill-usage.md`):
  - Ausschließlich relative Links für Repo-Dateien (`../../.agents/skills/<name>/SKILL.md`) und **keine**
    lokalen Benutzerpfade (`file://` oder `/home/...`) in die Markdown-Datei schreiben.
  - Vor Abschluss zwingend formatieren und prüfen:
    ```bash
    cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 docs/arch/<monat>-skill-usage.md
    cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 --check docs/arch/<monat>-skill-usage.md
    ! rg -n "file://|/home/" docs/arch/<monat>-skill-usage.md
    ```
