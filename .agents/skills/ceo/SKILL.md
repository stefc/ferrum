---
name: ceo
description: >-
  Use this skill when the user invokes the CEO role or asks for a Skill Usage Report,
  Python Script Usage Report, or monthly Model Token Report (aggregating local
  Antigravity CLI session transcripts to count skill executions vs. edits, Python
  script invocations per skill, or per-model token consumption in `Mio.` rounded up
  to 1 decimal place, and saving reports under `docs/arch/<month>-skill-usage.md`,
  `docs/arch/<month>-python-usage.md`, or `docs/arch/<month>-model-token.md`).
---

# Chief Executive Officer (`ceo`)

Strategische Übersichts- und Auswertungsrolle für das FerrumOS-Projekt. Erstellt faktenbasierte Nutzungs-
und Workflow-Berichte aus den lokalen Session-Protokollen, ohne Produktivcode zu verändern.

**Modellwahl (Standard):** **`Gemini Helium (Low)`** (sowohl für interaktive Reports als auch für den
monatlichen Automatiklauf des Model-Token-Reports), da die Zahlen vorab per Python-Skript deterministisch
berechnet werden und der Agent primär Aufbereitung und `wrap-markdown`-Prüfung übernimmt.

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

## Aktion: Python-Skript-Nutzungsreport

Wenn der Nutzer nach der **Nutzung von Python-Skripten** (z. B. meistaufgerufene Skripte pro Monat und
zuordnendem Skill) fragt:

1. **Auswertung per Scratch-Skript (`BypassSandbox: true`):**
   - Alle `transcript_full.jsonl`-Dateien im gewünschten Zeitraum (`created_at`) rein lesend durchsuchen.
   - Jeden `run_command`-Aufruf eines Python-Skripts (`python3 .../*.py` bzw. `scripts/*.py`) extrahieren;
     Worktree-Pfade auf `scripts/<name>.py` normalisieren und temporäre `scratch/`-Skripte ohne lokale
     Benutzerpfade ausweisen.
2. **Skill-Zuordnung:**
   - Jeden Skript-Aufruf dem **zuletzt geladenen `SKILL.md`-Zeitfenster** derselben Session zuordnen
     (ohne vorheriges `SKILL.md` als `(ohne Skill)`).
   - Aktive Sessions und Pflege-Sessions (`SKILL.md` in derselben Session auch per `edit_file`/`write_file`
     bearbeitet) getrennt als `aktiv` vs. `[Pflege]` ausweisen.
3. **Bericht ablegen (`docs/arch/<monat>-python-usage.md`):**
   - Top-Ergebnis (meistgenutztes Skript + zugehörige Skills), Top-10-Skript-Tabelle und Aufschlüsselung
     nach Skill ausgeben.
   - Keine `file://`- oder `/home/...`-Pfade in die Repo-Datei schreiben; vor Abschluss mit
     `cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110` formatieren und per `--check` +
     `! rg -n "file://|/home/"` prüfen.

## Aktion: Model-Token-Report (monatlich)

Der CEO-Skill erstellt den **Model-Token-Report 1× pro Monat** (für den abgelaufenen Vormonat bzw. den vom
Nutzer angefragten Monat). Eine automatische Ausführung am Monatsanfang erfolgt nur auf explizite
Beauftragung über `/schedule` bzw. einen wiederkehrenden Timer (z. B. `0 9 1 * *`).

1. **Auswertung per Scratch-Skript (`BypassSandbox: true`):**
   - Alle `transcript_full.jsonl`-Dateien unter
     `~/.gemini/antigravity-cli/brain/*/.system_generated/logs/transcript_full.jsonl` rein lesend auswerten
     und `created_at` nach dem Zielmonat filtern (UTC- vs. CET-Grenzzeilen prüfen und ausweisen).
   - Exakte Anzahl ausgewerteter Transkripte, aktive Sessions (Haupt- und Subagent-Sessions gemeinsam) sowie
     das reale `min..max`-Datum ehrlich dokumentieren; fehlende Tage im Monat klar benennen.
   - Einträge anhand `(conv_id, response_id)` deduplizieren, damit keine Tokens doppelt gezählt werden.
     `CHECKPOINT`-Einträge (`source = SYSTEM`, ohne `model`) getrennt von `PLANNER_RESPONSE` ausweisen.
2. **Einheit & Rundung:**
   - Alle Token-Werte (`Input`, `Output`, `Input + Output`, `Cache Read`, `Gesamt`) in **Millionen (`Mio.`)**
     angeben und **auf 1 Nachkommastelle aufrunden** (exakte Integer-Berechnung: `0 -> 0,0`, sonst
     `(tokens + 99_999) // 100_000` in Zehntel-Millionen mit deutschem Dezimalkomma).
   - `Summe`, `Input + Output` und `Gesamt` jeweils aus den exakten Rohwerten aufrunden und auf mögliche
     Rundungsdifferenzen gegenüber der Summe gerundeter Einzelzeilen hinweisen.
   - `Cache Read` und ungecachete Tokens (`Input + Output`) immer getrennt ausweisen und den
     Cache-Read-Anteil nennen; keine nicht geloggten Preise oder Quoten-Gewichte schätzen.
3. **Bericht ablegen (`docs/arch/<monat>-model-token.md`):**
   - Dateiname analog zu den übrigen Monatsberichten mit englischem Monatsnamen in Kleinbuchstaben
     (z. B. `docs/arch/december-model-token.md`, `docs/arch/january-model-token.md`).
   - Inhalt: **Datenbasis**, **Zusammenfassung nach Modellfamilie**, **Aufschlüsselung nach exakter
     Modell-ID** (sortiert nach Gesamtvolumen) und **Auffälligkeiten** (z. B. neue/unbekannte Modell-IDs
     gegenüber `docs/arch/llm.md`, `CHECKPOINT`-Anteil).
   - Keine `file://`- oder `/home/...`-Pfade in die Repo-Datei schreiben; Repo-Verweise nur relativ
     (z. B. `[llm.md](llm.md)`). Vor Abschluss zwingend formatieren und prüfen:
     ```bash
     cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 docs/arch/<monat>-model-token.md
     cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 --check docs/arch/<monat>-model-token.md
     ! rg -n "file://|/home/" docs/arch/<monat>-model-token.md
     ```
