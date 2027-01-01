---
name: architect
description: >-
  Use this skill when the user invokes `/architect` (or `/refine`), asks to refine/plan open
  GitHub issues labeled `ready` in `stefc/ferrum` (delegating to Gemini Helium scaled by
  Effort, writing a 4-sentence summary + full phased plan to the issue without modifying repo
  files, removing `ready` and adding `refined`), OR asks to audit technical debt, update or
  review backlog items (`[TD-XX]`, `[PERF-XX]`, `[UX-XX]` in `docs/backlog-plan.md`), format
  linked planning GitHub issues, or propose OS boot/runtime performance and "Forge Glass" UX
  improvements on MacBook hardware (`A1181`..`A1708`).
---

# FerrumOS Architekt (`architect`)

Zentrales Runbook für die Architekten-Rolle in `stefc/ferrum`:
- **Teil A (§1–§5): GitHub Issue Refiner (`/architect`, `/refine`)** — plant offene `ready`-Tickets strikt
  **ohne** Änderungen am Code oder an Repo-Dateien.
- **Teil B (§6–§10): Tech-Debt-Audit, Backlog-Pflege, Planungs-Issue-Layout & OS-Ideen** (ehem.
  `ferrum-tech-debt`) — spürt technische Schulden evidenzbasiert auf, pflegt `docs/backlog-plan.md` (nur
  nach Nutzerfreigabe), definiert das GitHub-Layout für Planungsdokumente und schlägt Performance-/UX-Ideen
  vor.

## Tool-Priorität (MCP-Server `github` zuerst)

1. **Primär MCP-Server `github`:** Nutze für alle unterstützten GitHub-Operationen (Issues auflisten/lesen,
   Issue-Body aktualisieren, Labels prüfen/anlegen/ändern) zuerst die Tools des verbundenen MCP-Servers
   `github` (kein `BypassSandbox` erforderlich).
2. **Fallback `gh` CLI:** Nur für Operationen, die der `github`-MCP-Server nicht anbietet (z. B.
   GitHub-native `issueFields` wie `Effort` oder `Priority` via GraphQL), auf `gh` / `gh api graphql` mit
   `BypassSandbox: true` zurückfallen.

---

# Teil A: GitHub Issue Refiner (`/architect`)

**Strikte Regel für Teil A:** Während der gesamten Planung werden **keinerlei Änderungen am Code oder an
Repo-Dateien** vorgenommen. Der Plan wird ausschließlich an das jeweilige GitHub-Ticket angehängt.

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

Definiere einmalig pro `/architect`-Session über `define_subagent` einen dedizierten, strikt lesenden
Analyse-Subagenten mit MCP-Zugriff:
- `Name`: `"architect-rust-researcher"`
- `EnableWriteTools`: `false` (garantiert **keinerlei** Datei-/Repo-Änderungen oder Shell-Schreibbefehle)
- `EnableSubagentTools`: `false`
- `EnableMCPTools`: `true` (schaltet den MCP-Server `rust-analyzer` für strukturelle Code-Analyse frei)

Für jedes vom Nutzer bestätigte Ticket wird anschließend `invoke_subagent` mit
`TypeName: "architect-rust-researcher"` gestartet:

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

---

# Teil B: Tech-Debt-Audit, Backlog-Pflege & OS-/UX-Ideen (ehem. `ferrum-tech-debt`)

## 6. Delegation, Vorbereitung & Duplikat-Abgleich

Das gesamte **Read-Only-Audit (§6–§7) sowie das Ausarbeiten der Ideen (§10)** laufen verbindlich in einem
Subagenten mit dem Modell **`Gemini Neon (Low)`**, um das Hauptagenten-Kontextfenster zu schonen:

1. **Read-Only-Subagent definieren & starten (`Gemini Neon (Low)`):**
   - Falls in der aktuellen Session noch nicht geschehen, einmalig über `define_subagent` registrieren:
     `Name: "architect-rust-researcher"`, `EnableWriteTools: false`, `EnableSubagentTools: false`,
     `EnableMCPTools: true` (schaltet `rust-analyzer` und `ferrum-build-elf` frei).
   - Per `invoke_subagent` (`TypeName: "architect-rust-researcher"`, `Model: "Gemini Neon (Low)"`) mit
     den Prüfkriterien aus §6, §7 und §10 beauftragen; der Subagent liefert die Top 3–5 belegten
     `[TD-XX]`-Vorschläge plus jeweils 2–4 OS-Beschleunigungs- und UX-Ideen per `send_message` zurück.
   - Der Hauptagent präsentiert den Befund und übernimmt **erst nach expliziter Zustimmung des Nutzers**
     Backlog-Edits in `docs/backlog-plan.md` (§8) oder verlinkte GitHub-Tickets (§9).
2. **Bestehenden Backlog lesen (`docs/backlog-plan.md`):**
   - Prüfe alle offenen Punkte und die höchsten vorhandenen Ticket-Nummern (`[TD-XX]`, `[PERF-XX]`,
     `[UX-XX]`), damit keine bereits erfassten Tickets oder Ideen doppelt vorgeschlagen werden.
   - Prüfe, ob ältere Tickets inzwischen im Code gelöst wurden (falls ja: mit `- [x]` samt
     Version/Commit markieren statt still zu löschen).
3. **Aktuelle Mess- & Planungsbasis sichten:**
   - `docs/roadmap.md` (aktueller Milestone-Scope – niemals eigenmächtig künftige Milestones coden!),
   - `docs/audio-benchmarks.md` und jüngster `docs/report/milestone-<N>-abschlussbericht.md` für reale
     MacBook-Bootzeiten (`A1181`..`A1502`), Frame-Zeiten und offene Hardware-Befunde.

## 7. Evidenzbasiertes Tech-Debt-Audit (FerrumOS-Prüfraster)

Nutze für die Bestandsaufnahme primär den MCP-Server `rust-analyzer` (`rust_ferrum_audit` für `> 800 LOC`,
`#[repr(C)]`, `unsafe fn`, `global_asm!`, `alloc_zeroed`, `static mut`; `rust_file_outline` für
`lib.rs`-vs.-`main.rs`-Abgleich; `rust_find_usages` für tote/redundante Pfade), um Volltext-Reads zu
vermeiden. Untersuche den aktuellen Codebestand gezielt entlang dieser fünf FerrumOS-spezifischen
Dimensionen (immer mit konkreten Dateipfaden, Zeilen/LOC oder Messwerten belegen):

1. **Architektur-, Modul- & Testbarkeits-Schulden:**
   - Übergroße Einzeldateien (`> 800 LOC`, z. B. monolithische Treiber-/HUD-/Boot-Module),
   - Divergenz zwischen `crates/kernel/src/lib.rs` und `main.rs` (Code ohne Host-`cargo test` /
     `--lib`-Clippy-Abdeckung),
   - Tote Cargo-Features, verwaiste `targets/*.json`, `TODO`/`FIXME` oder pauschale
     `#[allow(dead_code, clippy::all)]`-Attribute.
2. **Stack-, `.bss`- & Speicher-Disziplin:**
   - MCP `ferrum-build-elf` (`elf_stack_audit`, `elf_section_top`) bzw. fallbackweise
     `python3 scripts/check-stack-sizes.py` prüfen: Einzelframes nahe der `2.048-B`-Grenze,
     `kernel_main` (`<= 1.536 B`) und tiefe Aufrufketten gegen den `16-KiB`-Kernel-Stack.
   - Große `static mut`-Puffer in `.bss`, mögliche `alloc_zeroed`-Niche-Fallen bei `Option<Enum>` sowie
     fehlende Seiten-/Slot-/Pipe-Freigaben bei Hotplug, Rescan oder Fehler-Rollbacks.
3. **Hardware-, DMA-, IRQ- & ISA-Invarianten (`A1181`..`A1708`):**
   - Rohe Read-Modify-Write-Zugriffe auf `RW1C`/`RW1CS`-Register, fehlende `64-B`-Cacheline-Isolation oder
     fehlende `64-Bit`-Deskriptor-Pfade (`AC64`),
   - `VT-d`-/IOMMU-Sicherheit auf `A1502` (`GSTS.TES`), blockierendes Polling statt MSI/MSI-X,
   - Core-2-Duo-ISA-Reinheit (`0` AVX/SSE4.1 in `BOOTIA32.EFI` & `kernel.a1181`), Zero-SIMD-IRQ-Fastpaths
     und strikte `0-B`-Feature-Isolation ausgeschlossener Treiber pro `kernel.<modell>` (per MCP
     `elf_isa_and_irq_audit` oder Fallback `scripts/check-isa-gates.py` &
     `scripts/check-driver-isolation.py --strict`).
4. **Doku- & Release-Drift:**
   - Abweichungen zwischen Implementierung und `README.md`, `docs/arch/architecture.md`,
     `docs/spec/NVRAM_SPEC.md`, `docs/roadmap.md` oder `.github/workflows/*.yml`.

## 8. Backlog-Punkte & `[TD-XX]`-Tickets in `docs/backlog-plan.md` pflegen

- Priorisiere nach **Risiko × Hebel**:
  1. Hardware-/Daten-/Speicher-Sicherheit (`WPROT`, `VT-d`, `RW1C`, DMA-Leaks, Stack-Overflow),
  2. Laufzeit-Stabilität & echte Hardware-Kompatibilität (`A1181`..`A1502`),
  3. Host-Testbarkeit, Modularisierung & Build-/CI-Gates,
  4. Doku- & Aufräumarbeiten.
- Fokussiere auf die **Top 3–5 wirkungsvollsten neuen Tickets** im etablierten Projektformat (keine lokalen
  Benutzerpfade!):
  ```markdown
  - [ ] **`[TD-XX]` Kurzer, präziser Titel (betroffenes Subsystem):**
    Konkreter Befund mit relativen Links (`[`crates/...`](../crates/...)`), Ursache und realem
    Risiko/Overhead. *Ziel:* Klar abnehmbarer Zielzustand inkl. Test-/Verifikationskriterium.
  ```
- **Kürze-Invariante & Code-IST-Abgleich bei Backlog-Einträgen:**
  - Formuliere jeden neuen Punkt in `docs/backlog-plan.md` (insbesondere vom Nutzer diktierte UX-, Shell-,
    Hardware- oder Performance-Punkte) prägnant in **maximal 4 Sätzen** — keine ausufernden
    Mini-Spezifikationen oder tief verschachtelten Unterlisten (Detailpläne gehören in
    `docs/planning/M<N>.md`).
  - Prüfe vor dem Eintragen kurz den realen Code-IST-Stand (`git grep` / relevante Module) sowie bestehende
    `[TD-XX]`-/`[PERF-XX]`-/`[UX-XX]`-Tickets: benenne bereits vorhandene Teil-Implementierungen ehrlich
    (z. B. offene Hardware-Verifikation) und setze Querverweise (`vgl. [UX-02]`, `ergänzt [PERF-03]`)
    statt Duplikate anzulegen.
- Trage neue Tickets erst in `docs/backlog-plan.md` ein, wenn der Nutzer das Festhalten angefragt oder der
  Auswahl zugestimmt hat.
- Formatiere geänderte Markdown-Dateien anschließend mit
  `python3 scripts/wrap-markdown.py -w 110 docs/backlog-plan.md` und prüfe per `--check`, damit keine
  überlangen Zeilen entstehen.

## 9. GitHub-Ticket-Format für Planungsdokumente (`<= 4` Sätze, PNG daneben & `<details>`-Vollanhang)

Wenn zu einem Backlog-/Planungsthema (`docs/research/<slug>-plan.md` bzw. `docs/planning/...`) ein
GitHub-Ticket angelegt oder aktualisiert wird (siehe auch Skill `research`), gilt verbindlich folgender
Aufbau:

1. **Einzeiliger Tracking-Kopf:**
   - Verlinkt beidseitig auf `docs/backlog-plan.md` und die gepushte Planungsdatei
     `docs/research/<slug>-plan.md` (Permalinks auf den Commit-SHA bzw. Ziel-Branch + Raw-Datei-Link),
     während `docs/research/<slug>-plan.md` und `docs/backlog-plan.md` im Repo auf
     `[#<N>](https://github.com/stefc/ferrum/issues/<N>)` zeigen.
2. **Sichtbarer Hauptbereich — strikt 4-Sätze-Regel (+ optionale PNG-Skizze daneben):**
   - Im direkt sichtbaren Teil des GitHub-Tickets steht **nur eine Zusammenfassung des Planungsdokuments nach
     der 4-Sätze-Regel** (**maximal 4 Sätze**, mit Code-IST-Abgleich und Ticket-Querverweisen — niemals der
     aufgeklappte Langplan!).
   - **Optionale PNG-Skizze (nicht immer notwendig):** Eine Skizze wird nur erstellt, wenn komplexe Abläufe,
     Datenlayouts oder visuelle UI-Entwürfe tatsächlich davon profitieren (oder auf Nutzerwunsch); bei
     kleinen, selbsterklärenden Tickets entfällt sie bewusst.
   - **Wenn in der Planung eine Skizze als PNG enthalten ist** (z. B. `assets/<slug>.png`), muss diese
     direkt **neben der Zusammenfassung** im sichtbaren Kopfbereich stehen (zweispaltige GFM-Tabelle: links
     die `<= 4`-Sätze-Zusammenfassung, rechts das anklickbare PNG über
     `https://raw.githubusercontent.com/stefc/ferrum/<sha>/assets/<slug>.png`):
     ```markdown
     <table>
     <tr>
     <td valign="top">

     <Zusammenfassung des Planungsdokuments in maximal 4 Sätzen>

     </td>
     <td width="46%" valign="top">
     <a href="https://github.com/stefc/ferrum/blob/<sha>/assets/<slug>.png"><img src="https://raw.githubusercontent.com/stefc/ferrum/<sha>/assets/<slug>.png" alt="<Skizzentitel>" /></a>
     </td>
     </tr>
     </table>
     ```
   - Enthält die Planung **keine** PNG-Skizze, steht oben schlicht der 4-Sätze-Absatz ohne Tabelle.
3. **Planungsdokument in Gänze anhängen (`<details>`):**
   - Da die öffentliche GitHub-CLI/API keine binären `user-attachments`-Uploads an Issues erlaubt, wird das
     komplette Planungsdokument `docs/research/<slug>-plan.md` direkt unter der Zusammenfassung **ungekürzt
     in Gänze** in einem eingeklappten `<details>`-Block angehängt (zwingend mit Leerzeile direkt nach
     `</summary>`, damit GitHub Überschriften, Tabellen, Codeblöcke und Mermaid-Diagramme rendert, und mit
     aufgelösten GitHub-`blob/`- bzw. `raw.githubusercontent.com`-URLs statt relativer `../`-Links):
     ```markdown
     <details>
     <summary><strong>Vollständiges Planungsdokument: <code>docs/research/&lt;slug&gt;-plan.md</code></strong> (aufklappen)</summary>

     <gesamter Inhalt des Planungsdokuments in Gänze>

     </details>
     ```

## 10. Ideen-Präsentation: OS-Beschleunigung & UX-Verbesserung

Präsentiere dem Nutzer zusätzlich zum Tech-Debt-Befund jeweils **2–4 konkrete, maßgeschneiderte Ideen**
(mit geschätztem Effekt, Komplexität `S`/`M`/`L` und passendem Milestone-Kontext), die **noch nicht** eins
zu eins in `docs/backlog-plan.md` stehen:

### A) Suchraster für OS-Beschleunigung (Bootzeit, FPS & Latenz)
- **Pre-`ExitBootServices`-Pfad (`crates/boot`):**
  - Frühes `IA32_PAT`-Write-Combining für den GOP-Framebuffer bereits im Bootloader aktivieren (auf Retina
    `A1425`/`A1502` läuft GOP unter Apple-EFI noch als `MTRR = UC` → `1,0–1,5 s` allein in
    `splash_init_ms`),
  - `<MODELL>-hardware.yaml` ausschließlich bedarfsgesteuert (nur bei `Esc`-Textmodus oder `F2`) schreiben
    statt bei jedem Boot langsam über UEFI-FAT32/USB 2.0.
- **Überlappte Hardware-Init-State-Machines (`crates/kernel`):**
  - Elektrische Wartezeiten (`100 ms` USB-Hub-Power-Good, `10–50 ms` Port-Resets auf `xHCI`/`EHCI`) über
    unabhängige Controller/Ports zeitlich verschränken (nur USB-Adresse `0` serialisieren) und parallel zum
    `AHCI`-/NVMe-Controller-Spinup laufen lassen.
- **Asymmetrischer Media-Core (`AMP light` auf Kern 1):**
  - Zweiten CPU-Kern per `INIT-SIPI-SIPI` (überlappt mit der `10-ms`-HPET-Kalibrierung) exklusiv für
    `120-Hz`-Splash/Compositing, `AudioOutput::pump` und paralleles Vorbacken von `GlyphAtlas` +
    Smoked-Glass-Panel nutzen *(Pflicht auf Kern 1: eigener `16-KiB`-Stack + TSS, identisches
    `IA32_PAT`-WC und `CR4.OSFXSR`/`OSXSAVE` + `XCR0`)*.
- **Laufzeit-Reaktionszeit & Grafik-Pipeline:**
  - Sofortiger IRQ-Breakout aus `hlt` in `pace_frame` bei Tastatur-/USB-IRQs (`< 1 ms` Input-Latenz statt
    Warten auf das `8,3-ms`-Frame-Intervall),
  - Echter Hardware-Plane-Flip (Intel Gen7/Gen9 `Primary` + `SpriteOverlay` + `Cursor`) statt
    Software-Blitting, Multi-Sektor-DMA & MSI-X-Completions für schnelles Asset-Streaming (M9–M12).

### B) Suchraster für UX- & „Forge Glass“-Verbesserungen
- **Shell-Komfort & Tastatur-Ergonomie:**
  - Tab-Completion für Shell-Befehle, Block-Devices (`sata0p1`, `nvme0n1`) und später FAT32-Pfade,
  - Live-Command-Hinting im Prompt (dezente Farbmarkierung gültiger vs. unbekannter Befehle),
  - `PageUp`/`PageDown` (oder `Shift + ↑/↓`) zum Blättern im Scrollback-Ringpuffer sowie `Ctrl+L`
    (Clear), `Ctrl+C` (Zeile verwerfen) und `Ctrl+U`/`Ctrl+W`.
- **Visuelles & akustisches Feedback:**
  - Dezente, per `mute`/NVRAM abschaltbare HDA-Mikro-Sounds (z. B. sanfter Tiefton-Impuls bei
    `WPROT`-Schreibschutz-Blockade oder ungültiger Eingabe),
  - Live-Hotplug-Indikator im HUD-Header (kurzes Aufleuchten der `USB`-/Storage-Pill beim An-/Abstecken),
  - Integrierter `bootchart`-Shell-Befehl, der die exakten Millisekunden pro Boot-Phase als kompakte
    ASCII-/Balken-Übersicht im HUD zeigt.
- **MacBook-Hardware-Integration & Diagnose ohne `COM1`:**
  - Apple-SMC-Readout (`0x300`) für CPU-/Gehäuse-Temperatur, Lüfterdrehzahl und Akku-/MagSafe-Status in
    einer kompakten HUD-Telemetrie-Pill,
  - Sanftes Idle-Auto-Dimming zum Schutz des Panels bei Inaktivität,
  - Ab M9 (FAT32-Write): `dmesg --save` / Crash-Snapshot auf die `FERRUMOS`-Partition, damit Kernel-Logs
    nach `ExitBootServices()` auf echten MacBooks ohne Abfotografieren auslesbar sind.
