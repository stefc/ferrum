---
name: ferrum-milestone-closeout
description: >-
  Use this skill when finishing and closing out a FerrumOS milestone (M8+) via a dedicated
  `Claude Sonnet (Low)` subagent: running all quality, stack-size, ISA, and QEMU verification
  gates, running a Top-5 tech debt audit and filing them directly as GitHub issues with Issue Type
  `Technical Debt` while removing all completed items from `docs/backlog-plan.md` without
  replacement, writing `docs/report/milestone-<N>-abschlussbericht.md`, documenting the sprint's
  updating `docs/roadmap.md` and project docs, setting today's end date (`due_on`) on the
  GitHub milestone, recording honest hardware test status, committing cleanly on `dev`,
  verifying a green CI run on `dev`, and handing off to `ferrum-release-workflow`.
---

# FerrumOS Milestone-Abschluss (Closeout-Workflow)

Verbindliche Checkliste, um einen FerrumOS-Milestone auf `dev` vollständig, ehrlich verifiziert
und dokumentiert abzuschließen, bevor das GitHub-Release über `ferrum-release-workflow` erfolgt.

## 0. Delegation (verbindlich)

Der komplette Milestone-Closeout läuft **immer** in einem Subagenten mit dem Modell
**Claude Sonnet (Low)**, nie direkt im Hauptagenten:

1. Subagent per `invoke_subagent` starten (`TypeName: "self"`, Modell **Claude Sonnet (Low)** bzw.
   `Model: "inherit"`, sofern die Sitzung bereits auf Claude Sonnet (Low) steht). Ist Claude Sonnet (Low)
   nicht verfügbar, kurz beim Nutzer nachfragen.
2. Der Subagent führt alle Schritte (§1–§6) auf `dev` vollständig aus (nutzt für das Top-5-Tech-Debt-Audit
   bevorzugt den MCP-Server `rust-analyzer`: `rust_ferrum_audit`, `rust_file_outline`, `rust_find_usages`)
   und meldet am Ende den Abschlussbericht, Commit-Hash, CI-Status und GitHub-Milestone-Status per
   `send_message` zurück.

## 1. Qualitäts-, Build- & Verifikations-Gates auf `dev`

Alle Gates müssen vor dem Abschlussbericht **grün** sein (in Sandbox mit direktem Rust-Nightly-`PATH`,
vgl. Skills `ferrum-qemu-testing` & `rust-uefi-qemu-testing`; bei verbundenem MCP-Server `ferrum-build-elf`
bevorzugt `cargo_gate`, `elf_stack_audit` und `elf_isa_and_irq_audit` nutzen, sonst direkt über die
nachfolgenden `make`- und `scripts/check-*.py`-Befehle):

1. **Formatierung, Host-Tests & Clippy-Matrix:**
   - `make check`
   - `make test`
   - `make clippy` (inkl. featurelosem Host-Clippy `cargo clippy -p ferrum-kernel --lib -- -D warnings`, 0
     Warnungen)
2. **Release-Build & Stack-Budget-Gate:**
   - `make image-release` (baut Dual-EFI `BOOTX64.EFI`/`BOOTIA32.EFI`, alle vier `kernel.a1181`..`a1502`
     und führt `python3 scripts/check-stack-sizes.py` aus: `<= 2.048 B` pro Funktion,
     `kernel_main <= 1.536 B`).
3. **Core-2-Duo-ISA-Gate (`A1181`):**
   - Prüfen, dass `target/i686-unknown-uefi-sse2/release/ferrum-boot.efi` (`BOOTIA32.EFI`) und
     `target/x86_64-unknown-none-core2/release/ferrum-kernel` (`kernel.a1181`) **0**
     AVX/VEX/SSE4.1-Instruktionen
     enthalten (`/usr/bin/llvm-objdump -d`).
   - **Feature- & Treiber-Isolations-Gate:** Per `python3 scripts/check-driver-isolation.py --strict`
     nachweisen, dass alle 4 Kernel **`total_ring0_hal_symbols = 0`** (keine Symbole aus
     `ferrum_hal_{usb,storage,fs,audio}`) einlinken, sowie per `scripts/verify-ferrum.py` alle
     PE-/Kernel-/Utility-/Treiber-Artefakte in `target/ferrumos.img` prüfen.
4. **QEMU/OVMF-End-to-End-Lauf:**
   - Auf einer Kopie von `target/ferrumos.img` in QEMU/OVMF-KVM booten (mit aktiven Geräten an jedem im
     Milestone relevanten Controller).
   - Prüfen: sauberer Boot bis ins HUD, `RWX = 0`, keine Debug-Overlays im Normalboot, neue Funktionen
     und Shell-Befehle arbeiten fehlerfrei.
5. **Ehrliche Hardware-Status-Aufnahme:**
   - Für jedes Zielgerät (**A1181**, **A1278**, **A1425**, **A1502**) exakt festhalten, was auf echter
     Hardware verifiziert wurde und welche Tests noch offen sind (niemals vermuten oder stillschweigend
     abhaken).
   - Falls der `FERRUMOS`-Stick steckt: sowohl **Partition 1** (`FAT32`, `*-boot.log` &
     `*-hardware.yaml`) **als auch Partition 2** (`exFAT` `FERRUM-DATA`, z. B. `*.bootchart.txt` &
     `*.ipcbench.txt`) rein lesend (`udisksctl mount -o ro -b /dev/sdX1` & `/dev/sdX2`,
     `BypassSandbox: true`) auslesen, die Messwerte über alle 4 MacBooks systematisch auf
     Performance-Ausreißer (z. B. `Block-Storage`, `USB-Enum`, Retina-Splash-Overhead) vergleichen und
     in `docs/audio-benchmarks.md` sowie `docs/report/milestone-<N>-abschlussbericht.md` festhalten.
   - **Stick am Ende des Closeouts immer sauber aushängen:** Sind Partitionen des `FERRUMOS`-USB-Sticks
     beim Closeout gemountet (unabhängig davon, ob man sie selbst gemountet hat), vor dem
     Abschlussbericht bzw. Closeout-Commit `sync && udisksctl unmount` für **alle** gemounteten
     Stick-Partitionen (`sdX1` und `sdX2`) ausführen.

## 2. Abschlussbericht anlegen (`docs/report/milestone-<N>-abschlussbericht.md`)

Erstelle `docs/report/milestone-<N>-abschlussbericht.md` auf Deutsch im etablierten Projektformat
(Referenz: `docs/report/milestone-7-abschlussbericht.md`):

- **Kopfblock:** Datum, Build-Ziele (Dual-EFI + 4× LZ4-Kernel), `BootInfo`-ABI-Version, Gesamtstatus
  (inkl. ehrlicher Angabe zu QEMU vs. echter Hardware).
- **§1 Testzusammenfassung:** Tabelle mit Testprofil/Gerät, Hardware-/QEMU-Topologie, geprüften
  Schwerpunkten und Ergebnis (`OK` / `Offen`).
- **§2 Erreichte Ergebnisse:** Geordnet nach den Phasen des Milestone-Plans (`docs/planning/M<N>.md`),
  inklusive konkreter Dateipfade/Crates, wichtiger Hardware-Fixes und integrierter Backlog-Pakete.
- **§3 Durchgeführte Verifikationen:** Konkrete Liste aller tatsächlich gelaufenen Befehle und Gates
  (`make check`, `make test`, `make clippy`, `make image-release`, `check-stack-sizes.py`, ISA-Check,
  QEMU, echte Hardware).
- **§4 Offene Punkte, Top-5-Tech-Debts & Ausblick:** Ehrliche Follow-ups/Risiken, Verweis auf die neu
  angelegten Top-5-Tech-Debt-Issues auf GitHub und kurzer Ausblick auf Milestone `M<N+1>`.

## 3. Top-5-Tech-Debt-Audit (GitHub-Issues) & Backlog-Bereinigung (`docs/backlog-plan.md`)

Nach Abschluss der Implementierung gezielt den Codebestand des Milestones (`git diff` seit dem letzten
Release, neu entstandene Workarounds, `TODO`/`FIXME`, Stack-Spitzenwerte, Code-Duplikate, fehlende
Hardware-Tests oder Sicherheits-/Performance-Kompromisse) auf technische Schulden prüfen:

1. **Top 5 Tech Debts identifizieren & priorisieren:**
   - Genau die **5 wirkungsvollsten / riskantesten** offenen Tech Debts auswählen (mit kurzer
     Begründung, betroffenen Dateien/Crates und grobem Nutzen/Risiko).
2. **Direkt auf GitHub als Issue (`Technical Debt`) anlegen:**
   - Vorab Duplikat-Check gegen offene GitHub-Issues in `stefc/ferrum` durchführen.
   - Die neu identifizierten **Top 5 Tech Debts** **nicht** in `docs/backlog-plan.md` eintragen, sondern
     direkt als GitHub-Issues in `stefc/ferrum` anlegen (`gh issue create -R stefc/ferrum ...`,
     `BypassSandbox: true`) und per GraphQL `updateIssue` direkt den **Issue Type `Technical Debt`**
     (`IT_kwDOAAcXOM44BiIM`) setzen.
3. **`docs/backlog-plan.md` bereinigen:**
   - **Alle erledigten Einträge (`- [x]` sowie sämtliche abgeschlossenen Pakete des aktuellen Milestones)
     ersatzlos aus `docs/backlog-plan.md` streichen** (keine erledigten Einträge im Backlog behalten).

## 4. Projekt-Dokumentation, GitHub-Milestone & Wissen abgleichen

1. **`docs/roadmap.md` aktualisieren:**
   - In der Übersichtstabelle den Milestone-Eintrag aktualisieren (`✅` nur bei erfülltem Milestone-Ziel)
     und eine knappe Stichwort-Zusammenfassung ergänzen.
   - Im zugehörigen Sprint-Abschnitt erledigte Punkte abhaken (`[x]`), offene Hardware- oder
     Follow-up-Punkte ehrlich offen lassen (`[ ]`) und `docs/report/milestone-<N>-abschlussbericht.md`
     verlinken.
2. **GitHub-Milestone mit heutigem Enddatum abschließen:**
   - Den zugehörigen Milestone `M<N>` in `stefc/ferrum` per
     `gh api repos/stefc/ferrum/milestones/<M_NR> -X PATCH` (`BypassSandbox: true`) auf das **heutige Datum**
     als Enddatum (`due_on: "<YYYY-MM-DD>T00:00:00Z"`) sowie `state: "closed"` setzen (und das Enddatum
     ggf. in der Milestone-Beschreibung ergänzen).
3. **Optionale Begleit-Doku prüfen (nur bei Bedarf):**
   - `docs/audio-benchmarks.md`: neue Hardware-Messwerte ohne lokale Benutzerpfade fortschreiben.
   - `AGENTS.md` / `.agents/skills/ferrum-hardware-bringup/SKILL.md`: neu entdeckte, dauerhaft
     relevante Hardware-Quirks oder Architektur-Invarianten kompakt ergänzen.
   - `README.md`: prüfen, ob Status-/Feature-Übersicht aktualisiert werden sollte.

## 4a. Drei Top-Schwerpunkte mit Codeschnipseln (`docs/topics/vX.Y.Z.md`)

Lege für jeden abgeschlossenen Milestone/Sprint unter `docs/topics/vX.Y.Z.md` (Format-Referenz:
`docs/topics/v0.5.0.md`) eine deutschsprachige Zusammenstellung der **drei wichtigsten technischen
Schwerpunkte** des Sprints an:

- **Kopfblock:** Navigationszeile zu den vorherigen `docs/topics/v*.md`, Referenz-Branch (`dev` bzw.
  später `release/vX.Y.Z` samt Commit-Hash und Diff-Stat) sowie ein kurzes Leitmotiv.
- **Genau drei Themen (`## Thema 1` bis `## Thema 3`):**
  1. *Technischer Kontext & Architekturentscheidung* (Problem, getroffene Wahl, Hardware-/Sicherheitsgrund),
  2. *Original-Codeschnipsel* direkt aus dem aktuellen Repo-Stand mit Dateipfad und Zeilenangabe (keine
     erfundenen Beispiele, keine lokalen `/home/...`-Pfade),
  3. *Kurze Erläuterung* der zentralen Mechanik bzw. Invariante.
- **Staging:** `docs/topics/vX.Y.Z.md` zusammen mit `docs/report/milestone-<N>-abschlussbericht.md` im
  Abschluss-Commit auf `dev` mitnehmen.

## 5. Arbeitsbaum-Hygiene, Abschluss-Commit & grünes CI-Gate auf `dev`

1. `git status`, `git diff --stat` und Markdown-Lesbarkeit prüfen:
   - Keine Build-Artefakte (`target/`, `dist/`, `*.efi`, `*.img`, `*.icns`) im Commit.
   - Keine lokalen Benutzerpfade (`/home/...`) in Repo-Dateien.
   - Keine vergessenen Debug-Logs oder temporären Test-Änderungen.
   - Alle neu geschriebenen bzw. bearbeiteten Markdown-Dokumente
     (`docs/report/milestone-<N>-abschlussbericht.md`,
     `docs/topics/vX.Y.Z.md`, `docs/backlog-plan.md`, `docs/roadmap.md`) per
     `python3 scripts/wrap-markdown.py -w 110 <pfade>` sauber umbrechen und mit `--check` prüfen.
2. Gezielt stagen (`git add <pfade>`, kein blindes `git add -A`), mit klarer deutscher/englischer
   Commit-Nachricht auf `dev` committen (z. B.
   `docs(m<N>): Milestone-<N>-Abschlussbericht und Roadmap-Update`)
   und nach `origin/dev` pushen.
3. **Pflicht-Gate: CI auf `dev` muss grün sein:**
   - Nach dem Push den GitHub-Actions-Workflow `CI` (`.github/workflows/ci.yml`) für den aktuellen
     `dev`-Commit prüfen und abwarten (`gh run list --branch dev --workflow CI --limit 5` bzw.
     `gh run watch <run-id> --exit-status`).
   - *Sandbox-Hinweis:* `git push origin dev` sowie `gh run list`/`gh run watch` benötigen
     `BypassSandbox: true` (erst sandboxed versuchen, bei Blockade gezielt nur diesen Einzelbefehl
     erhöhen; beim `gh run list`-Aufruf `--json databaseId,...` nutzen, damit die ID nicht abgeschnitten
     wird).
   - **Ein Milestone gilt erst als abgeschlossen, wenn der CI-Lauf auf `dev` nachweislich grün (`success`)
     ist.**
   - Schlägt die CI fehl, muss der Fehler zuerst auf `dev` behoben, erneut gepusht und per grünem
     CI-Lauf verifiziert werden, bevor der Milestone abgeschlossen gemeldet oder ein Release gestartet wird.

## 6. Übergang zum Release

- Erst mit dem Abschluss-Commit **und** nachweislich grünem CI-Lauf auf `dev` ist der Milestone
  fachlich abgeschlossen.
- **Nicht eigenmächtig zum nächsten Milestone springen.**
- Wenn der Nutzer anschließend das GitHub-Release (`v0.<N>.0`) durchführen möchte, nahtlos an den
  Skill `ferrum-release-workflow` übergeben (`dev` → `main` → `release/vX.Y.Z` → QEMU-Screenshot →
  Versions- & Icon-Bump auf `dev`).
