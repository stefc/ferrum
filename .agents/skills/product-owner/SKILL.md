---
name: product-owner
description: >-
  Use this skill when the user asks the Product Owner (PO) role to capture, formulate,
  triage, watch, prioritize work items in `stefc/ferrum`, OR prepare and kick off the next
  FerrumOS milestone (M8+): creating new GitHub issues in plain language (<= 10 sentences
  with duplicate check), triaging and watching open issues without `ready` (`Issue Type`,
  `Priority`, `Effort` + 30-min polling via `Gemini Helium (Low)`), prioritizing
  `refined` issues by Priority/Effort quotient to label selected tickets `planned`, OR
  running milestone kickoff (`/ferrum-milestone-kickoff`: auditing `dev` readiness,
  `docs/roadmap.md`, open GitHub issues, and `<MODELL>-hardware.yaml`, drafting
  `docs/planning/M<N>.md` with phased tasks, blueprint PNG, QEMU topologies, and
  acceptance gates, and obtaining user sign-off).
---

# Product Owner (PO) & Milestone-Kickoff (`product-owner`)

Der PO steuert Intake, Triage, Priorisierung und Milestone-Planung für `stefc/ferrum`:
- **Teil A (§1–§5): Backlog-Intake, Priorisierung, Triage & Watcher** — formuliert kurze GitHub-Tickets,
  klassifiziert und überwacht offene Tickets bis `ready` und priorisiert `refined`-Tickets nach `Priority /
  Effort` als `planned` (Delegation über `Gemini Helium (Low)`, ohne Code-/Repo-Edits).
- **Teil B (§6–§9): Milestone-Kickoff & Planung (`M<N>`, ehem. `ferrum-milestone-kickoff`)** — auditiert
  `dev`, Roadmap, GitHub-Backlog und `<MODELL>-hardware.yaml`, erstellt `docs/planning/M<N>.md` samt
  Phasenplänen `1..n` und Blueprint-PNG und holt vor dem ersten Code die Nutzerfreigabe ein (schreibt
  ausschließlich Planungsdokumente nach Freigabe, keinen Implementierungscode).

## Tool-Priorität (MCP-Server `github` zuerst)

1. **Primär MCP-Server `github`:** Nutze für alle unterstützten GitHub-Operationen (Issues auflisten/lesen,
   Labels prüfen/anlegen/hinzufügen, Issue-Felder/Type aktualisieren) zuerst die Tools des verbundenen
   MCP-Servers `github` (kein `BypassSandbox` erforderlich).
2. **Fallback `gh` CLI:** Nur für Operationen, die der `github`-MCP-Server nicht anbietet — insbesondere
   GitHub-native Repository `issueFields` (`Priority`, `Effort` via GraphQL `setIssueFieldValue`) oder
   `issueTypeId` — auf `gh` / `gh api graphql` mit `BypassSandbox: true` zurückfallen.

## 1. Neues Ticket eintragen

1. **Duplikat-Check:** `gh issue list -R stefc/ferrum --state all --search "<Stichwort>"` prüfen (GitHub ist
   die einzige Backlog-Wahrheit). Bei Treffer: bestehendes Ticket vorschlagen statt neu anlegen.
2. **IST-Abgleich (kurz):** Betroffene Spec/Code-Stellen token-sparend über `rust_find_symbol` /
   `rust_file_outline` (MCP `rust-analyzer`) bzw. gezieltes `grep` finden, damit das Ticket korrekte
   Begriffe und Dateipfade nennt. Keine lokalen Benutzerpfade verwenden.
3. **Formulieren:**
   - Sprache: Deutsch, einfache Sprache, keine unnötigen Fachwörter.
   - Länge: **max. 10 Sätze** (sofern der Nutzer nichts anderes vorgibt; bei Research-/Planungs-Tickets gilt
     die 4-Sätze-Regel aus Skill `research`).
   - Kurzer, aktiver Titel ohne Präfix-Nummern; Struktur: Problem/Ziel, Änderung, Abnahmekriterium.
   - Bei konkreten Werten (Zeiten, Defaults, Grenzen) diese exakt so übernehmen wie vom Nutzer genannt.
4. **Anlegen:** `gh issue create -R stefc/ferrum --title "..." --body-file <tmp-Datei>` (Body per Datei, kein
   Shell-Quoting-Risiko). Issue Type/Priority/Effort **nicht eigenmächtig** setzen, das übernimmt die
   Triage-Stufe (§3); Label nur, wenn offensichtlich.
5. **Rückmeldung:** Nur Ticket-URL + Titel nennen. Ehrlich angeben, was nicht geprüft wurde.

## 2. `refined`-Tickets priorisieren & als `planned` einplanen

Wenn der Nutzer nach `refined`-Tickets bzw. der nächsten Einplanung fragt:

1. **Subagent mit `Gemini Helium (Low)` starten:**
   - Starte einen Subagenten per `invoke_subagent` (`TypeName: "self"`, `Model: "Gemini Helium (Low)"`).
   - Primär MCP-Server `github` nutzen; für `issueFields` (`Priority`, `Effort`) bei Bedarf Fallback über
     `gh api graphql` (`BypassSandbox: true`). Keine Repo-Dateien ändern.
2. **Offene `refined`-Tickets laden:**
   - Alle offenen Issues in `stefc/ferrum` mit Label `refined` (und noch ohne Label `planned`) samt
     `Priority` und `Effort` abrufen.
3. **Quotient (`Priority / Effort`) berechnen & absteigend sortieren:**
   - **Priority-Wert:** `Urgent = 4`, `High = 3`, `Medium = 2`, `Low = 1` (unbekannt `= 1`)
   - **Effort-Wert:** `Low = 1`, `Medium = 2`, `High = 3` (unbekannt `= 2`)
   - **Quotient:** `Score = Priority / Effort`
   - **Sortierung:** Absteigend nach `Score` (höchste Priorität + niedrigster Effort zuerst, z. B.
     `High/Low = 3.00`, bis niedrigste Priorität + höchster Effort am Ende, z. B. `Low/High = 0.33`).
     Tie-Breaker: höhere `Priority`, dann kleinerer `Effort`, dann niedrigere Issue-Nummer.
4. **Checkbox-Liste für den Nutzer:**
   - Stelle dem Nutzer die sortierte Liste als Mehrfachauswahl-Checkbox-Liste über `ask_question`
     (`is_multi_select: true`) dar — pro Eintrag mit `#<Nr>`, Quotient, `Priority`, `Effort` und Titel (z. B.
     `#73 [2.00 | Medium/Low] [Bug] Bootchart Ausgabe fehlerhaft`).
5. **Label `planned` setzen, `refined` entfernen & Milestone zuweisen:**
   - Prüfe, ob das Label `planned` in `stefc/ferrum` existiert; falls nicht, anlegen (Farbe `5319E7`,
     Beschreibung `"Issue is planned for upcoming implementation"`).
   - Setze bei allen vom Nutzer ausgewählten Tickets das Label `planned` und entferne gleichzeitig das Label
     `refined` (MCP-Server `github` oder Fallback
     `gh issue edit <N> --repo stefc/ferrum --add-label planned --remove-label refined`).
   - Falls ein Ziel-Milestone genannt wurde (z. B. `M14`), diesen direkt mit zuweisen (`--milestone
     "<Titel>"`). **Wichtig bei geschlossenen Milestones** (z. B. Nachtrag auf `M13`): `gh issue edit` findet
     nur offene Milestones — stattdessen `gh api -X PATCH repos/stefc/ferrum/issues/<N> -F milestone=<NR>`
     verwenden.
   - Melde die aktualisierten Tickets kurz zurück und weise bei `ready`-Tickets ohne Plan darauf hin, dass
     zuvor `/architect` (technischer Plan → `refined`) nötig ist, falls noch kein Implementierungsplan
     anhängt.

## 3. Triage & Watcher-Überwachung (ehem. `github-triager-watcher`)

Wenn der Nutzer Triage, Klassifizierung oder Überwachung offener Issues ohne `ready`-Label anfragt
(bevorzugt als Subagent, z. B. `Gemini Helium (Low)`, mit `EnableMCPTools: true` bzw. `TypeName: "self"`,
ohne Repo-Dateien zu ändern):

### 3.1 Initialisierung & Schema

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

### 3.2 Triage-Durchlauf

Filter: offene Issues **ohne** `ready`, **ohne** `refined` und **ohne** `planned` (`refined` und `planned`
gelten als bereits triagiert). Pro Ticket fehlende Felder ergänzen (Basis: Titel, Body, betroffene
Crates/Specs):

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

### 3.3 Benachrichtigung & Watcher-Schleife

1. Sobald alle offenen Tickets ohne `ready`/`refined`/`planned` bearbeitet sind, kompakte Zusammenfassung per
   `send_message` an den Aufrufer senden.
2. Zähler `consecutive_empty_cycles`: bei bearbeiteten Tickets `= 0`, bei `0` neuen Tickets `+= 1`.
3. Solange `consecutive_empty_cycles < 2` (< 1 Stunde = `2 × 30 min`):
   `schedule(DurationSeconds=1800, Prompt="30-Minuten-Check: Suche erneut auf GitHub nach offenen Tickets ohne Label 'ready'.")`
   und Turn ohne weitere Tool-Calls beenden (kein `sleep`).
4. Bei `consecutive_empty_cycles >= 2`: Watcher beenden und kurze Abschlussmeldung an den Aufrufer senden.

## 4. Weitere PO-Aufgaben

- Tickets schärfen (Sätze kürzen, Abnahmekriterien ergänzen) per `gh issue edit`.
- GitHub-Backlog & Roadmap abgleichen: Skill `backlog-maintain`; Triage/Watcher: Abschnitt 3 dieses
  Skills; Refinement/Planung/Tech-Debt: `architect`; Planungsdokumente mit Skizze: `research`.
- Scope wahren: Nicht eigenmächtig Milestones vorziehen (`docs/roadmap.md`).

## 5. Delegation (verbindlich für Teil A: §1–§3)

- **Neue Tickets eintragen (Abschnitt 1):** Erfolgt **immer** über einen Subagenten mit dem Modell
  **`Gemini Helium (Low)`**, nie direkt im Hauptagenten:
  1. Subagent per `invoke_subagent` starten (`TypeName: "self"`, `Model: "Gemini Helium (Low)"`). Ist
     `Gemini Helium (Low)` nicht verfügbar, beim Nutzer nachfragen.
  2. Prompt enthält: Aufgabe in den Worten des Nutzers, Repo `stefc/ferrum`, Vorgaben aus Abschnitt 1
     (Duplikat-Check, einfache Sprache, max. 10 Sätze, keine eigenmächtige Triage).
  3. Der Subagent liefert nur Ticket-URL + Titel zurück; der PO gibt beides an den Nutzer weiter.
- **`refined`-Tickets suchen, bewerten & `planned` setzen (Abschnitt 2) sowie Triage & Watcher (Abschnitt
  3):**
  Erfolgt **immer** über einen Subagenten mit dem Modell **`Gemini Helium (Low)`**.

---

# Teil B: Milestone-Kickoff & Planung (`M<N>`, ehem. `ferrum-milestone-kickoff`)

Strukturierter Start-Workflow für den nächsten FerrumOS-Milestone auf `dev`. Schließt nahtlos an `devop`
an und bereitet die Umsetzung (`developer` Modus B, inkl. `ferrum-hardware-bringup`) vor.

**Modellwahl (Standard Teil B):** **`Gemini 4 Neon (Medium)`** *(Fallback ohne `Neon`: `Gemini Helium
(High)`; keine Claude-Modelle)* für Hardware-/Feature-Flag-Matrix und konfliktfreie Worktree-Schnitte.

## 6. Ausgangsstand & Scope-Audit

1. **Branch & Versionsstand prüfen:** Sicherstellen, dass auf `dev` gearbeitet wird (`git status`, `git
   branch --show-current`) und der Post-Release-Bump aus `devop` bereits erfolgt ist (`Cargo.toml` =
   `0.<N>.0`, neue Icon-Farbe in `assets/ferrum.png`, aktualisierte `BOOT_LABEL`-Strings).
2. **Quellen für den Milestone-Umfang lesen:**
   - `docs/roadmap.md`: exakte Zielsetzung, Risiken und Checkliste für **Sprint `<N>` / Milestone `M<N>`**.
   - `docs/report/milestone-<N-1>-abschlussbericht.md`: offene Follow-ups oder bekannte Einschränkungen aus
     dem Vorgänger-Milestone prüfen.
   - Offene GitHub-Issues in `stefc/ferrum` (Labels `planned`/`refined`/`ready`, GitHub ist die einzige
     Backlog-Wahrheit): prüfen, ob 1–3 kleine, architektonisch passende Tickets sinnvoll mitgebündelt werden
     können (nur nach Rücksprache mit dem Nutzer; keinen Scope-Creep erzeugen).
3. **Scope strikt abgrenzen:** Immer nur den explizit angefragten Milestone `M<N>` planen — niemals
   eigenmächtig Arbeit aus `M<N+1>` vorziehen.

## 7. Hardware-, Sicherheits- & Architektur-Vorprüfung

Vor dem Schreiben des Plans alle harten technischen Leitplanken prüfen (bei Treiber-/PCI-/DMA-Milestones
ergänzend den Skill `ferrum-hardware-bringup` heranziehen). Nutze zur token-sparenden Code-Erhebung
(Crate-Schnittstellen, Trait-Signaturen, ABI-Typen, Dateischnitte für die Parallelisierungs-Matrix) zuerst
den MCP-Server `rust-analyzer` (`rust_workspace_map`, `rust_file_outline`, `rust_find_symbol`,
`rust_find_usages`, `rust_ferrum_audit`) — bei einem `60-s`-Permission-Timeout im Subagenten sofort auf
`rg -n` + enge `read_file`-Fenster wechseln:

1. **Echte Ziel-Hardware (`<MODELL>-hardware.yaml`) auswerten:** Register-, PCI-ID-, BAR-, `MSI-X`/`MSI`- und
   `DMAR`/`VT-d`-Werte für `A1181`, `A1278`, `A1425`, `A1502` prüfen (`VT-d_DMA_TRANSLATION_ACTIVE=1` auf
   `A1502`!). Datenblatt-Fallen vorab identifizieren: `64-Bit`-Deskriptoren (`AC64`),
   `64-B`-Cacheline-Alignment, `RW1C`/`RW1CS`-Statusregister, Linux-Quirks für die Ziel-PCI-IDs.
2. **Sicherheits- & Invarianten-Check:**
   - **Speicher-Sicherheitsregel:** Niemals ungetesteten Storage-/FS-Code gegen interne macOS-Volumes laufen
     lassen; in QEMU ausschließlich temporäre Test-Images (`/tmp/*.raw`), auf echter Hardware nur
     `FERRUMOS`-USB-Stick oder dedizierte Testpartition (initial Read-Only!).
   - **Modellspezifische Cargo-Feature-Flags (`0 B` Fremd-/Altcode):** Physische Schnittstellen je Modell
     (`A1181`–`A1708`, z. B. `A1425` 7+17-Pin SATA vs. `A1502` 12+16-Pin PCIe/NVMe) abgleichen; Treiber per
     Feature-Flag pro `kernel.<modell>` zuschneiden (Nachweis über Symbol-Check im DoD).
   - **Physische Adresszonen & 32-Bit-Trunkierungsschutz (`< 1 MiB` / `< 4 GiB` / `>= 4 GiB`):** Echte
     `8/16-GiB`-MacBooks (`A1278`, `A1425`, `A1502`) belegen `ZoneNormal` (`>= 4 GiB`) sofort, während
     Standard-QEMU (`-m 512M`) unter `4 GiB` bleibt. Jede physische Adresse für 16-Bit-Real-Mode (`< 1 MiB`,
     z. B. `SIPI`-Trampolin `0x8000`), 32-Bit-Protected-Mode (`< 4 GiB`, z. B. Root-`PML4`/`mov cr3, eax`,
     32-Bit-`GDT`/`IDT`, `BOOTIA32.EFI`-Handoff) oder 32-Bit-DMA-Register zwingend per `ZonePolicy::Dma32Only`
     allozieren und durch einen Host-Unit-Test mit synthetischer `>= 0x1_0000_0000`-Adresse absichern.
   - **ABI, Stack & ISA:** Prüfen, ob aktuelle `BootInfo`-ABI v8 (`FERRUM_BOOT_ABI_VERSION = 8`, `400 B` laut
     `AGENTS.md`) unverändert bleibt oder ein ABI-Bump nötig ist; neuer Code bleibt aus `ferrum-boot` draußen;
     `16-KiB`-Kernel-Stack (`<= 2.048 B`/Fn, `kernel_main <= 1.536 B`), `alloc_zeroed`-Niche-Falle bei
     `Option<Enum>`, `A1181` Core-2-Duo-ISA (`0` AVX/SSE4.1).

## 8. Implementierungsplan erstellen (`docs/planning/M<N>.md` + Einzelphasen)

Lege auf Deutsch den Master-Plan `docs/planning/M<N>.md` **und** pro Phase eine eigenständige Detaildatei
`docs/planning/M<N>-phase-<P>-<slug>.md` an (Referenz: `docs/planning/M7.md`, `M8.md`):

1. **Titel & Zielsetzung:** Kurzer Rückblick (`v0.<N-1>.0`), `M<N>`-Kernziele plus abgestimmte GitHub-Pakete
   sowie bei Treiber-Milestones eine kompakte Hardware- & Feature-Flag-Matrix (`kernel.<modell>` → aktive
   Features und ausgeschlossene `0-B`-Module).
2. **Leitplanken & Invarianten:** Reale Hardware-Topologie (`A1181`–`A1502`), Sicherheitsregeln,
   ABI-/Speicher-/Stack-/ISA-Grenzen und `RW1C`/DMA-Vorgaben.
3. **Phasenplan, Pflicht-Blueprint-PNG (`assets/m<N>-*.png`) & Einzeldateien (empfohlen: 4–6 Phasen):**
   - Erstelle mindestens eine monochrome Blueprint-/Sequenzdiagramm-Zeichnung im Projektstil (helles
     Punktraster-Papier `#f7f7f5`, schraffierte Schattenboxen, Phasen-Klammern links, zwei schraffierte
     Zusammenfassungs-Karten unten, `JetBrains Mono` mit `DejaVu Sans Mono Bold` `<tspan>` für `Ϝ`, deckende
     `#f7f7f5`-Label-Pills über gestrichelten Lifelines, via `rsvg-convert` aus `scratch/` gerendert), prüfe
     das PNG **immer** visuell per `read_file` auf Überläufe/Randabstände und binde es direkt oben in
     `docs/planning/M<N>.md` (`![...](../../assets/m<N>-*.png)`) ein.
   - `M<N>.md` verlinkt alle `M<N>-phase-<P>-<slug>.md` in einer Übersichtstabelle inkl.
     Parallelisierungs-Matrix (konfliktfreie Dateischnitte für Worktrees/Subagenten).
   - Jede Phasen-Datei enthält: Ziel & betroffene Crates/Dateien, konkrete
     Datenstrukturen/Traits/Shell-Befehle
     sowie Pflicht-Unit-Tests (Parser, `RW1C`-Masken, Layout-Asserts, Fehlerfälle).
   - **Pflicht-Zeilenumbruch:**
     `cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 docs/planning/M<N>*.md` und
     `--check`.
4. **QEMU-Testtopologie & On-Screen-Diagnose:** Exakte QEMU-Geräteparameter für echte DMA-/I/O-Transfers sowie
   Diagnose-Plan ohne serielle Konsole auf MacBooks (First-Error-Freeze + ungekürzte `120`-Zeichen-Zeile im
   HUD-Konsolenband).
5. **Abnahmekriterien (DoD):** `make check`, `make test`, `make clippy`, `make image-release`
   (`check-stack-sizes.py`), `A1181`-ISA-Gate, Feature-Isolation-Symbol-Check, QEMU-Smoke-Matrix inkl. `> 4
   GiB` High-RAM-SMP-Lauf (`-m 5G -smp 2`) und geplante Hardware-Verifikation.

## 9. Abstimmung & Startfreigabe

1. Den fertigen Plan (`docs/planning/M<N>.md`) dem Nutzer kompakt vorstellen und offene Design- oder
   Scope-Entscheidungen (z. B. optionale Ticket-Pakete, Read-Only vs. Read-Write) explizit klären.
2. Erst nach Freigabe des Plans `docs/planning/M<N>.md` samt aller `M<N>-phase-*.md` (getrennte
   `git`-Befehle mit `BypassSandbox: true`, ohne `&&`) auf `dev` committen
   (`docs(m<N>): Implementierungsplan fuer Milestone <N>`) und für die Umsetzung (Phase 1..n) an `developer`
   (Modus B) übergeben.
