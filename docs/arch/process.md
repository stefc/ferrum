# Entwicklungsprozess, Projekt-Skills & Human-in-the-Loop (ϜerrumΩΣ)

Dieses Dokument beschreibt alle **12 Projekt-Skills** unter [`.agents/skills/`](../../.agents/skills/),
ihre **Rollenzuordnung** (`PO`, `Architekt`, `Dev`, `QA`, `Hardware`, `Release`), ihre **GitHub- (`GH`)
und Git-Operationen (`GIT`)**, ihre gegenseitigen **Abhängigkeiten** sowie die **typischen
Prozessabläufe** inklusive aller bewussten **Human-in-the-Loop-(HITL)-Stopp-Gates**.

![Entwicklungsprozess, Projekt-Skills und Human-in-the-Loop](../../assets/ferrum-process-blueprint.png)

> **Hinweis zum globalen Begleit-Skill:** Die Prüf- und Build-Runbooks
> [`qa`](../../.agents/skills/qa/SKILL.md),
> [`ferrum-milestone-closeout`](../../.agents/skills/ferrum-milestone-closeout/SKILL.md) und
> [`developer`](../../.agents/skills/developer/SKILL.md) verweisen zusätzlich auf den
> außerhalb des Repositories installierten Host-Skill `rust-uefi-qemu-testing` (u. a. Rust-Nightly-`PATH`
> ohne Rustup-Proxy, OVMF-Pfade und `vvfat`-Workarounds auf Linux-Hosts). Er ist kein Bestandteil von
> `.agents/skills/`.

---

## 1. Rollenmodell im Projekt

Jeder Skill ist genau einer Primärrolle zugeordnet (einzelne Querschnitts-Skills bedienen zusätzlich eine
Nebenrolle, z. B. `architect` als Qualitäts-/Performance-Berater):

| Rolle | Fokus & Verantwortung | Zugeordnete Skills |
| --- | --- | --- |
| **Product Owner (PO) & Triage** | Anforderungen als kurze Tickets erfassen, nach `Type`/`Priority`/`Effort` klassifizieren & überwachen, `refined`-Tickets bewerten & einplanen, Backlog-Abgleich | `product-owner`, `backlog-maintain` |
| **Architekt & Planung** | Cleanroom-Recherche, technische Spezifikationen, Blueprint-Skizzen, Tech-Debt-Audits, Ticket-Refinement und Milestone-Planung | `architect`, `research`, `ferrum-milestone-kickoff` |
| **Hardware-Engineer** | 1-Loop-Bring-up, `<MODELL>-hardware.yaml`-Audit, `RW1C`/`ZoneDma32Only`-Checklisten, CPU-/SMP-Grenzen (`A1181`–`A1708`), USB-Stick-Diagnose | `ferrum-hardware-bringup` |
| **Entwickler (Dev)** | Autonome PR-Implementierung in isolierten Git-Worktrees für Einzel-Tickets/Features (Modus A), Milestones `M<N>` (Modus B) und Release-Hotfixes (Modus C) | `developer` |
| **Qualitätssicherung (QA) & Closeout** | Build-/Stack-/ISA-/Isolations-Prüfungen, QEMU/OVMF-Smoke-Matrix, Ed25519-Tamper-Tests, Milestone-Abschlussbericht, Top-5-Tech-Debt-Audit | `qa`, `ferrum-milestone-closeout` |
| **Release-Manager (DevOps)** | `release.yml`-Audit, PR `dev` → `main`, `release/vX.Y`-Push & SemVer-Tag `vX.Y.Z`, Signatur-/Asset-Prüfung, Screenshot, Version-/Icon-Bump | `devop` |
| **Human in the Loop (HITL)** | Scope-Hoheit, Priorisierung, Plan-Freigaben, Git-Push/Merge-Entscheidungen, PR-Review, Issue-Close und physische MacBook-Hardware-Tests | *(Nutzer / Reviewer)* |

---

## 2. Gesamtübersicht aller 12 Projekt-Skills

Legende der Spalte **GitHub / Git**:
- **`GH`** = nutzt GitHub (MCP-Server `github` und/oder `gh` CLI für Issues, Labels, PRs, Milestones, CI).
- **`GIT`** = führt lokale/remote Git-Operationen aus (Worktrees, Branches, Commits, Merges, Cherry-Picks,
  Push).
- **`—`** = reines Fach-/Prüf-Runbook ohne eigene GitHub- oder Git-Mutationen.

| Skill | Trigger | Rolle | GitHub / Git | Modell / Delegation | Worktree / Branch | Hauptartefakte |
| --- | --- | --- | --- | --- | --- | --- |
| [`product-owner`](../../.agents/skills/product-owner/SKILL.md) | `/product-owner` | PO & Triage | **`GH`** | `Gemini Hydrogen (Low)` (Anlage, Score & 30-min-Watcher) | *(kein Repo-Edit)* | Neue Issues (`<= 10` S.), `Type`/`Priority`/`Effort`, Label `ready`/`planned` |
| [`backlog-maintain`](../../.agents/skills/backlog-maintain/SKILL.md) | `/backlog-maintain` | PO / Kurator | **`GH + GIT`** | Direkt | `dev` + Abgleich `.worktrees/research` | Konsolidierte `docs/backlog-plan.md` & `docs/roadmap.md` |
| [`architect`](../../.agents/skills/architect/SKILL.md) | `/architect` / Audit | Architekt (Nebenrolle QA) | **`GH`** | `architect-rust-researcher`: `Gemini Helium (Low\|Medium\|High)` (Teil A) · `Gemini Neon (Low)` (Teil B Audit) | *(Refinement & Audit read-only; Backlog-Edit nach Freigabe)* | 4-S.-Summary + `<details>`-Plan, `[TD-XX]`/PERF-/UX-Befund |
| [`research`](../../.agents/skills/research/SKILL.md) | `/research` (bzw. `/plan`) | Architekt | **`GH + GIT`** | Direkt | `.worktrees/research` (`research`) | `docs/research/<slug>-plan.md`, opt. PNG, Backlog & Issue |
| [`ferrum-milestone-kickoff`](../../.agents/skills/ferrum-milestone-kickoff/SKILL.md) | Kickoff `M<N>` | Architekt | **`GIT`** | Direkt | `dev` | `docs/planning/M<N>.md`, Phasenpläne, Blueprint-PNG |
| [`ferrum-hardware-bringup`](../../.agents/skills/ferrum-hardware-bringup/SKILL.md) | Treiber / HW-Debug | Hardware-Engineer | `—` | Querschnitts-Runbook | *(kein eigener Branch)* | HW-Audit, `RW1C`/DMA-Checkliste, USB-Deploy-Regeln |
| [`developer`](../../.agents/skills/developer/SKILL.md) | `#<N>` / `M<N>` / Hotfix | Dev | **`GH + GIT`** | Implementer-Subagent (`self`) + Aufrufer (§6) | `.worktrees/feature-<N>`, `.worktrees/implement` (`dev`) · `.worktrees/hotfix` (`release/vX.Y`) | 7 Gates, PR + autonome Konflikt-/CI-/Kommentar-Wache (§5), Closeout (§6) |
| [`qa`](../../.agents/skills/qa/SKILL.md) | Build / QEMU-Test | QA | `—` | Querschnitts-Runbook | *(aktueller Worktree)* | `make test-qemu-smoke` (`13/13`), ISA-/Stack-/Tamper-Checks |
| [`ferrum-milestone-closeout`](../../.agents/skills/ferrum-milestone-closeout/SKILL.md) | `/ferrum-milestone-closeout` | QA / Closeout | **`GH + GIT`** | Verbindlich `Claude Sonnet (Low)` | `dev` | Abschlussbericht, `docs/topics/vX.Y.Z.md`, Top-5-TD-Issues, GH-Milestone `closed` (`due_on`), CI grün |
| [`devop`](../../.agents/skills/devop/SKILL.md) | Release / Patch | Release-Manager | **`GH + GIT`** | Verbindlich `Gemini Helium (Low)` | `.worktrees/release` (`dev` → `main` → `release/vX.Y`) | Tag `vX.Y.Z`, Assets, Screenshot, Bump auf `vX.(Y+1).0` |

---

## 3. Abhängigkeitsgraph zwischen den Skills

Der folgende Graph unterscheidet **direkte Prozessübergaben** (durchgezogene Pfeile) von
**Querschnitts- bzw. Format-Abhängigkeiten** (gestrichelte Pfeile). Jeder Skill-Knoten ist mit seinen
verwendeten Systemen markiert: **`[GH]`** (GitHub), **`[GIT]`** (Git-Operationen) oder **`[GH · GIT]`**
(beide).

```mermaid
flowchart TD
    subgraph PO["PO & Backlog-Steuerung"]
        PO_SK["product-owner\n[GH]"]
        BM["backlog-maintain\n[GH · GIT]"]
    end

    subgraph ARCH["Architekt & Planung"]
        REF["architect\n[GH]"]
        RES["research\n[GH · GIT]"]
        KO["ferrum-milestone-kickoff\n[GIT]"]
    end

    subgraph DEV["Dev (isolierte Worktrees, immer per PR)"]
        TI["developer\n[GH · GIT]\nA: Ticket/Feature (dev)\nB: Milestone M<N> (dev)\nC: Hotfix (release/vX.Y)"]
    end

    subgraph QAREL["QA, Hardware & Release"]
        HW["ferrum-hardware-bringup"]
        QT["qa"]
        CO["ferrum-milestone-closeout\n[GH · GIT]"]
        REL["devop\n[GH · GIT]"]
        EXT["rust-uefi-qemu-testing\n(globaler Host-Skill)"]
    end

    %% Ticket-Fluss (Modus A)
    PO_SK -->|"neues Issue -> Triage (Label: ready)"| REF
    REF -->|"Label: refined"| PO_SK
    PO_SK -->|"Score + Label: planned"| TI

    %% Research, Tech-Debt & Backlog
    REF -.->|"4-Saetze- & <details>-Format"| RES
    RES -.->|"Plan + PNG (.worktrees/research)"| TI
    RES -.->|"offene Research-Tickets"| BM
    REF -.->|"Audit-Befunde"| BM
    PO_SK -.->|"Ticket-Bestand"| BM
    BM -.->|"priorisierte Kandidaten"| KO
    REF -.->|"Top-5-Audit-Raster"| CO

    %% Milestone-Zyklus (Modus B) & Hotfix (Modus C)
    KO -->|"docs/planning/M<N>.md (1..n)"| TI
    TI -->|"PR -> dev gemergt (Modus B)"| CO
    TI -->|"PR -> release/vX.Y + Patch (Modus C)"| REL
    CO -->|"CI gruen auf dev"| REL
    REL -->|"Post-Release Bump"| KO

    %% Querschnitts-Abhaengigkeiten
    HW -.->|"1-Loop-Checkliste"| KO
    HW -.->|"HW-/DMA-Regeln"| TI
    QT -.->|"7 Pflicht-Gates (A/B/C)"| TI
    QT -.->|"Release- & Tamper-Checks"| CO
    QT -.->|"Asset- / HW-Checks"| REL
    EXT -.->|"Nightly-PATH / OVMF / vvfat"| QT
```

---

## 4. Detailbeschreibung der Skills nach Rolle

### 4.1 Product Owner (PO) & Triage

- **`product-owner`** ([`SKILL.md`](../../.agents/skills/product-owner/SKILL.md))
  - **Zweck:** Übersetzt Nutzeraufgaben in kurze, klare GitHub-Issues in `stefc/ferrum` (`<= 10` Sätze,
    Duplikat-Check, IST-Abgleich, ohne eigenmächtige Triage), übernimmt anschließend Triage (`Issue Type`,
    `Priority`, `Effort`, Label `ready`) samt 30-Min.-Watcher (ehem. `github-triager-watcher`) und
    priorisiert später `refined`-Issues über den Quotienten `Priority / Effort` (`Urgent=4..Low=1` geteilt
    durch `Low=1..High=3`).
  - **Delegation:** Ticket-Anlage, Triage/Watcher und Priorisierung/`planned` über
    **`Gemini Hydrogen (Low)`**.
  - **Abhängigkeiten:** Übergibt getriagte Tickets (`ready`) an `architect`; verweist auf
    `backlog-maintain`, `architect` und `research`.
  - **HITL:** Nutzer formuliert die Aufgabe; Nutzer erhält Triage-/Watcher-Meldungen und wählt per
    Checkbox-Liste (`ask_question`) aus, welche `refined`-Tickets das Label `planned` erhalten (wobei
    `refined` direkt entfernt wird).

- **`backlog-maintain`** ([`SKILL.md`](../../.agents/skills/backlog-maintain/SKILL.md))
  - **Zweck:** Führt den bidirektionalen **4-Wege-Delta-Abgleich** zwischen `docs/backlog-plan.md` auf
    `dev` **und** `.worktrees/research`, allen GitHub-Issues (`issueType` + `Priority`) sowie zukünftigen
    Milestones in `docs/roadmap.md` durch. Ordnet Aufgaben in 7 feste Cluster (`[TD]`..`[AUDIO]/[CLOCK]`),
    sortiert `P1 → P2 → P3` und wahrt die `<= 4`-Sätze-Regel.
  - **Abhängigkeiten:** Konsumiert Ergebnisse aus `research`, `product-owner`, `architect` (Tech-Debt) und
    `ferrum-milestone-closeout`; liefert eine bereinigte Planungsbasis für `ferrum-milestone-kickoff`.
  - **HITL:** Code-seitig gelöste, auf GitHub aber noch offene Tickets werden **niemals** ungefragt
    geschlossen, sondern dem Nutzer gemeldet. `git add`/`commit`/`push` erst nach expliziter Freigabe.

### 4.2 Architekt & Planung

- **`architect`** ([`SKILL.md`](../../.agents/skills/architect/SKILL.md))
  - **Zweck:** Vereint zwei Architekt-Aufgaben: **(A) Ticket-Refinement (`/architect`)** auf offenen
    `ready`-Issues strikt ohne Repo-Dateiänderungen (4-Sätze-Zusammenfassung + `<details>`-Plan im
    GitHub-Issue, `ready` → `refined`); **(B) Tech-Debt-Audit, Backlog-Pflege & Ideen (ehem.
    `ferrum-tech-debt`)** entlang von Architektur/Testbarkeit, Stack/`.bss`/Speicher, Hardware/DMA/IRQ/ISA
    und Doku-/Release-Drift inkl. `<= 4`-Sätze-`[TD-XX]`-Format, GitHub-Layout für Planungsdokumente
    und OS-/„Forge Glass“-UX-Ideen.
  - **Delegation (`architect-rust-researcher`, read-only + MCP):** Teil A skaliert nach Effort (`Low` →
    `Gemini Helium (Low)`, `Medium` → `Gemini Helium (Medium)`, `High`/unbekannt → `Gemini Helium (High)`);
    Teil B (Tech-Debt-Audit, Stack/ELF & OS-/UX-Ideen) läuft verbindlich in **`Gemini Neon (Low)`** (nur
    freigegebene `docs/backlog-plan.md`-Edits erfolgen anschließend durch den Aufrufer).
  - **Abhängigkeiten:** Baut für Refinement auf `product-owner` (§3 `ready`) auf, übergibt `refined`-Tickets
    an `product-owner` (§2), liefert Ticket-Layout/Kürze-Regeln für `research` und `backlog-maintain` sowie
    das Audit-Raster für `ferrum-milestone-closeout`.
  - **HITL:** Der Nutzer wählt vorab explizit per `ask_question` (oder Klartext bei Einzelticket), welche
    `ready`-Tickets geplant werden dürfen; neue Tickets werden erst nach Zustimmung in `docs/backlog-plan.md`
    eingetragen.

- **`research`** ([`SKILL.md`](../../.agents/skills/research/SKILL.md))
  - **Zweck:** Cleanroom-Recherche (`MIT OR Apache-2.0`, nur öffentliche Specs/Manpages via `search_web`),
    Architektur-/Feature-Planung unter `.worktrees/research/docs/research/<slug>-plan.md`, optionale
    monochrome Blueprint-Skizze (`assets/<slug>.png`), `<= 4`-Sätze-Backlog-Eintrag und wechselseitig
    verlinktes GitHub-Issue (mit optionaler zweispaltiger Bild-Tabelle und `<details>`-Vollanhang).
  - **Abhängigkeiten:** Nutzt die Ticket- und Kürze-Konventionen aus `architect` (Teil B); seine Pläne werden
    später von `developer` konsumiert und von `backlog-maintain` cross-worktree abgeglichen.
  - **HITL:** Nutzer gibt Thema bzw. `/plan`-Entwurf frei; `git push` nach `origin/research` erfolgt nur auf
    Nutzerwunsch.

- **`ferrum-milestone-kickoff`** ([`SKILL.md`](../../.agents/skills/ferrum-milestone-kickoff/SKILL.md))
  - **Zweck:** Startet den nächsten Milestone `M<N>` auf `dev`: prüft Versionsstand/Roadmap/Vorbericht,
    wertet `<MODELL>-hardware.yaml` und Feature-Flags pro `kernel.<modell>` aus, erstellt den Master-Plan
    `docs/planning/M<N>.md`, Einzelphasen `M<N>-phase-<P>-<slug>.md` und mindestens eine Pflicht-Blueprint-PNG
    unter `assets/m<N>-*.png`.
  - **Abhängigkeiten:** Folgt auf `devop` (Post-Release-Bump), zieht bei
    Treiber-/PCI-/DMA-Milestones `ferrum-hardware-bringup` hinzu und übergibt den freigegebenen Plan an
    `implement`.
  - **HITL:** Offene Scope-/Design-Fragen klären und **explizite Plan-Freigabe** einholen, bevor
    `docs/planning/M<N>*.md` committet und Phase 1 gestartet wird.

### 4.3 Hardware-Engineer

- **`ferrum-hardware-bringup`** ([`SKILL.md`](../../.agents/skills/ferrum-hardware-bringup/SKILL.md))
  - **Zweck:** Querschnitts-Methodik („1-Loop-Methodik“), um USB-Stick-Debug-Schleifen auf echter
    MacBook-Hardware (`A1181`–`A1708`) bereits vor dem ersten Boot zu vermeiden: `VT-d`/`DMAR`-Prüfung,
    `ZoneDma32Only` (`< 4 GiB`), `64-B`-Cacheline-Alignment, `RW1C`-Masken-Builder, Linux-Quirk-Abgleich,
    CPU-/HT-/SMP-Grenzen, Ring-3-Total-Isolation, On-Screen-Flight-Recorder (First-Error-Freeze) und
    verifizierter `FERRUMOS`-USB-Stick-Deploy.
  - **Abhängigkeiten:** Pflicht-/Fachlektüre für `ferrum-milestone-kickoff`, `developer` und `hotfix`; nutzt
    QEMU-Topologien aus `qa`.
  - **HITL:** Physisches Stecken, Booten und Beobachten echter MacBooks (`A1181`–`A1502`) via
    `FERRUMOS`-USB-Stick.

### 4.4 Entwicklung (Dev, isolierte Worktrees, immer per PR)

- **`developer`** ([`SKILL.md`](../../.agents/skills/developer/SKILL.md)) — **`[GH · GIT]`**
  - **Zweck:** Einheitlicher PR-Implementierungs-Workflow in 3 Modi:
    - **Modus A (Einzel-Ticket / Feature):** `.worktrees/feature-<N>` (`feature/<slug>` ab `dev`, v. a.
      bei freier Kapazität im Milestone), PR gegen `dev` mit `Refs #<N>`.
    - **Modus B (Milestone `M<N>`):** `.worktrees/implement` (`implement` ab `dev`), phasenweise Umsetzung
      `1..n` aus `docs/planning/M<N>.md` (1 Commit + Zwischenmeldung pro Phase), danach PR gegen `dev`.
    - **Modus C (Release-Hotfix):** `.worktrees/hotfix` (`hotfix/<slug>` ab `origin/release/vX.Y`),
      minimaler Fix + Repro-Test, PR gegen `release/vX.Y`, danach Patch-Tag `vX.Y.(Z+1)` +
      Pflicht-Cherry-Pick-Backport (`git cherry-pick -x`) nach `dev`.
  - **PR-Wache (§5) & Abschluss (§6):** Der Implementer-Subagent erfüllt alle 7 Pflicht-Gates, hält den PR
    per `gh event listen` (`15`-min-Timeout) autonom konfliktfrei, grün und beantwortet/bearbeitet neue
    PR-/Review-Kommentare bis zum Merge. Der Aufrufer (§6) wartet den Merge ab, schließt ggf. das Issue,
    übernimmt bei Hotfix den Backport nach `dev` und räumt Worktree + Branch auf.
  - **Abhängigkeiten:** Nutzt Pläne aus `research`, `architect`, `product-owner` bzw.
    `ferrum-milestone-kickoff` sowie `ferrum-hardware-bringup` und `qa`; übergibt nach
    Milestone-PR-Merge an `ferrum-milestone-closeout` bzw. bei Hotfix an `devop`.
  - **HITL:** Nutzer beauftragt `#<N>`, `M<N>` oder Hotfix; **PR-Review & Merge** erfolgen auf GitHub.
    Stoppt nur bei fachlich widersprüchlichen Konflikten/Kommentaren oder `3×` gleicher roter CI.

### 4.5 Qualitätssicherung (QA) & Closeout

- **`qa`** ([`SKILL.md`](../../.agents/skills/qa/SKILL.md))
  - **Zweck:** Zentrales Verifikations-Runbook für Dual-EFI-/Kernel-Builds, `kernel.ld`-Rebuilds,
    Host-Clippy (`--lib`), GPT/FAT32-Images, Intel-HDA-/MacBook-Audio-Quirks (`A1181`–`A1502`),
    `.VolumeIcon.icns`/`.disk_label*`, `boot.log`/`<MODELL>-hardware.yaml`, `check-stack-sizes.py`,
    Ed25519-`FRLZ4K v2`- und Utility-Tamper-Tests, Dual-Partition-`FAT32`+`exFAT`-Tests, ISA-Gates sowie
    `make test-qemu-smoke` (`10/10` inkl. High-RAM `5G` und HT `-smp 4`).
  - **Abhängigkeiten:** Baut auf dem globalen Host-Skill `rust-uefi-qemu-testing` auf; wird von allen
    Dev-, Closeout-, Hardware- und Release-Skills genutzt.
  - **HITL:** Auswertung echter Hardware-Logs (z. B. Retina `height >= 1200`) auf dem `FERRUMOS`-Stick.

- **`ferrum-milestone-closeout`** ([`SKILL.md`](../../.agents/skills/ferrum-milestone-closeout/SKILL.md))
  - **Zweck:** Schließt einen Milestone auf `dev` sauber ab: Qualitäts-/Stack-/ISA-/Isolations-/QEMU-Gates,
    ehrlicher Hardware-Status (inkl. read-only Auslesen beider Partitionen des `FERRUMOS`-Sticks samt
    `unmount`), **Top-5-Tech-Debt-Audit** (direkt als GitHub-Issues `Technical Debt`, erledigte Einträge
    ersatzlos aus `docs/backlog-plan.md` streichen), `docs/report/milestone-<N>-abschlussbericht.md`,
    `docs/topics/vX.Y.Z.md`, `docs/roadmap.md`-Update, GitHub-Milestone `closed` + `due_on = heute`,
    Commit/Push auf `dev` und **Pflicht-Gate: grüner CI-Lauf auf `dev`**.
  - **Delegation:** Verbindlich Subagent **`Claude Sonnet (Low)`**.
  - **Abhängigkeiten:** Folgt auf `developer` (Modus B), nutzt `qa` und übergibt an
    `devop`.
  - **HITL:** Rückfrage, falls `Claude Sonnet (Low)` nicht verfügbar ist; kein eigenmächtiger Sprung in den
    nächsten Milestone; Release erst auf Nutzerwunsch.

### 4.6 Release-Manager (DevOps)

- **`devop`** ([`SKILL.md`](../../.agents/skills/devop/SKILL.md))
  - **Zweck:** Führt das vollständige Release durch: Pre-Flight-Check (`release.yml`-Artefakt- &
    SemVer-Audit), PR `dev` → `main` & Merge, Push des **zweistelligen** Branches `release/vX.Y` (triggert
    `.github/workflows/release.yml` mit `REQUIRE_SIGNED=1` → Tag `vX.Y.Z`), Asset-/Checksum-/Signatur-Prüfung
    (`verify-ferrum.py`), QEMU-Screenshot + Release-Notes, Post-Release-Sync des `FERRUMOS`-USB-Sticks sowie
    Versions- & Icon-Farb-Bump auf `dev` für `vX.(Y+1).0`.
  - **Abhängigkeiten:** Folgt auf `ferrum-milestone-closeout` (Minor-/Milestone-Release) oder `hotfix`
    (Patch-Release `vX.Y.(Z+1)` auf demselben `release/vX.Y`-Branch); bereitet den nächsten
    `ferrum-milestone-kickoff` vor.
  - **HITL:** Rücksprache vor `git merge -s ours` bei Squash-Merge-Konflikten auf `main`; physischer
    USB-Stick-Sync; expliziter Start/Freigabe des Releases.

---

## 5. Typische Prozessabläufe (Ende-zu-Ende)

Die vier Standardabläufe entsprechen den horizontalen Bändern in der
[Blueprint-Zeichnung](../../assets/ferrum-process-blueprint.png):

1. **Ticket-Flow (`Issue → Triage → Refine → Planned → PR → Merge`)**
   1. *Mensch (`HITL`):* Beschreibt Problem oder Idee in eigenen Worten.
   2. `product-owner` (§1, `Gemini Hydrogen Low`): Duplikat-Check, IST-Abgleich, Issue `<= 10` Sätze anlegen.
   3. `product-owner` (§3, `Gemini Hydrogen Low`): Setzt `Type`, `Priority`, `Effort` + Label `ready`;
      beobachtet danach im 30-Min.-Takt weiter.
   4. *Mensch (`HITL`):* Wählt beim `/architect`-Lauf die gewünschten `ready`-Tickets aus.
   5. `architect` (`Gemini Helium Low/Medium/High`, read-only): Hängt 4-Sätze-Zusammenfassung +
      `<details>`-Plan ans Issue; `ready` → `refined`.
   6. `product-owner` (§2, `Gemini Hydrogen Low`): Berechnet `Priority / Effort` und zeigt Checkbox-Liste.
   7. *Mensch (`HITL`):* Wählt Tickets aus → Label `planned`.
   8. `developer`: Arbeitet in `.worktrees/feature-<N>`, erfüllt alle 7 Gates, öffnet PR
      (`Refs #<N>`) und hält ihn per `gh event listen` konfliktfrei und grün.
   9. *Mensch (`HITL`):* Reviewt und mergt den PR auf GitHub → Aufrufer schließt Issue und räumt Worktree auf.

2. **Research, Tech-Debt & Backlog-Sync**
   1. `research` (`/research`) erstellt im Worktree `.worktrees/research` Cleanroom-Plan, optionales
      Blueprint-PNG, `<= 4`-Sätze-Backlog-Eintrag und wechselseitig verlinktes GitHub-Issue (Format nach
      `architect`).
   2. `architect` (Teil B) identifiziert technische Schulden über 5 Dimensionen plus PERF-/UX-Ideen.
   3. `backlog-maintain` (`/backlog-maintain`) gleicht `dev`, `.worktrees/research`, GitHub und
      `docs/roadmap.md` bidirektional ab.
   4. *Mensch (`HITL`):* Gibt neue Themen, Tech-Debt-Übernahmen, Commits/Pushes sowie das Schließen
      code-gelöster Issues frei.

3. **Milestone-Zyklus (`M<N>`)**
   1. `ferrum-milestone-kickoff` (+ `ferrum-hardware-bringup`) erstellt `docs/planning/M<N>.md`,
      Phasenpläne `1..n` und Blueprint-PNG.
   2. *Mensch (`HITL`):* Klärt offene Scope-Fragen und gibt den Plan vor Commit / Phase 1 frei.
   3. `developer` (Modus B) setzt alle Phasen `1..n` autonom in `.worktrees/implement` um
      (1 Commit/Phase, Zwischenmeldungen, 7 Pflicht-Gates) und öffnet einen PR gegen `dev` (inkl. §5
      Konflikt-/CI-/Kommentar-Wache).
   4. *Mensch (`HITL`):* Reviewt und mergt den Milestone-PR auf GitHub.
   5. `ferrum-milestone-closeout` (`Claude Sonnet Low`) führt alle Gates aus, liest ggf. den
      `FERRUMOS`-Stick aus, legt Top-5-Tech-Debt-Issues an, streicht erledigte Backlog-Einträge ersatzlos,
      schreibt Abschlussbericht + `docs/topics/vX.Y.Z.md`, schließt den GitHub-Milestone (`due_on = heute`)
      und prüft **grüne CI auf `dev`**.
   6. `devop` mergt `dev` → `main`, pusht `release/vX.Y`, verifiziert Tag `vX.Y.Z` +
      Signaturen, erstellt QEMU-Screenshot + Release-Notes und bumpt `dev` auf `vX.(Y+1).0`.
   7. *Mensch (`HITL`):* Löst das Release aus, synchronisiert bzw. bootet echte MacBooks (`A1181`–`A1502`).

4. **Release-Hotfix (`developer` Modus C)**
   - Minimaler Bugfix + Repro-Test auf `hotfix/<slug>` in `.worktrees/hotfix` ab `origin/release/vX.Y`,
     geprüft mit `qa`, per PR gegen `release/vX.Y` inkl. §5 Konflikt-/CI-/Kommentar-Wache.
   - *Mensch (`HITL`):* Reviewt und mergt den Hotfix-PR, gibt Patch-Tag `vX.Y.(Z+1)` (über
     `devop`), `cherry-pick -x` nach `dev` und Issue-Close frei.

---

## 6. Übersicht: Human in the Loop (HITL) vs. Autonomie

| Phase / Situation | Eingriff durch den Menschen (`HITL`) | Läuft autonom im Agenten / Subagenten |
| --- | --- | --- |
| **Anforderungen & Intake** | Idee/Aufgabe formulieren, konkrete Zielwerte vorgeben | Duplikat-Check, IST-Abgleich, Issue-Anlage (`<= 10` S.), Triage-Klassifikation & 30-min-Watcher |
| **Planung & Priorisierung** | Auswahl der `/architect`-Tickets; `planned`-Checkboxen; Freigabe von `docs/planning/M<N>.md` & Tech-Debt-Übernahme | Read-only-Planung (`architect`), `Priority / Effort`-Berechnung, Cleanroom-Recherche & Blueprint-Rendering |
| **Implementierung** | Startauftrag (`/implement`, `#<N>`, `/feature`, `/hotfix`); Klärung bei Blockern oder schmutzigen Worktrees | Code-Edits, Unit-Tests, Clippy, Stack-/ISA-/Isolation-Checks, `10/10` QEMU-Smoke, Phasen-Commits, PR-Konflikte & CI-Fixes (bis 3 Versuche) |
| **Git- & Release-Hoheit** | PR-Review & Merge auf GitHub; Freigabe von `git push`, Merges nach `dev`/`main`, `merge -s ours`, Issue-Close & Release-Trigger | Erstellung des PR, CI-Monitoring (`gh event listen`), Release-Asset-/Signatur-Prüfung, QEMU-Screenshot & Post-Release-Bump |
| **Physische Hardware** | `FERRUMOS`-USB-Stick anstecken, echte MacBooks (`A1181`–`A1502`) booten, Display-/Audio-/Tastatur-Verhalten prüfen | `boot.log`/`<MODELL>-hardware.yaml` auswerten, read-only Stick-Partitionen prüfen und sauber aushängen (`sync && udisksctl unmount`) |
| **Eskalation** | Fachliche Entscheidung bei widersprüchlichen Anforderungen, fehlendem Pflicht-Modell (`Claude Sonnet Low`) oder `3×` gleicher roter CI | Reaktive Benachrichtigung per `send_message` ohne Polling |

---

## 7. Worktree-Matrix & Bekannte Konventions-Hinweise

### 7.1 Isolierte Git-Worktrees

| Pfad | Branch-Schema | Skill(s) | Besonderheit |
| --- | --- | --- | --- |
| `<repo>` (Haupt-Checkout) | `dev` | `ferrum-milestone-kickoff`, `ferrum-milestone-closeout`, `backlog-maintain` | Integrations-Branch; `.worktrees/` steht lokal in `.git/info/exclude` |
| `.worktrees/research` | `research` | `research` (gelesen von `backlog-maintain`, `developer`) | **Kein** destruktiver `reset --hard dev` (enthält langlebige Planungs-Commits) |
| `.worktrees/implement` | `implement` | `developer` (Modus B) | Wird zu Beginn frisch auf `dev` zurückgesetzt (`target/` bleibt erhalten) |
| `.worktrees/feature-<N>` | `feature/<slug>` | `developer` (Modus A) | Ein eigener Worktree pro Ticket/Feature für parallele PRs; nach Merge entfernt |
| `.worktrees/hotfix` | `hotfix/<slug>` | `developer` (Modus C) | Ab `origin/release/vX.Y` (Altbestand: `release/vX.Y.Z`), PR gegen `release/vX.Y` |
| `.worktrees/release` | detached / `release/vX.Y` | `devop` | Isolierter Release-Worktree (`Gemini Helium Low`), tastet Haupt-Checkout `dev` nicht an |

### 7.2 Dokumentierte Randhinweise (IST-Stand der Skills)

- **GitHub-Tool-Priorität:** Die neueren Ticket-Skills (`architect`,
  `product-owner`) nutzen primär den MCP-Server `github` und fallen nur für native `issueFields`
  (`Priority`, `Effort`) bzw. `issueTypeId` auf `gh api graphql` zurück.
- **Label-Schreibweise & Übergang (`refined` → `planned`):** `architect` und
  `product-owner` verwenden durchgängig kleingeschriebenes `refined`; beim Setzen von `planned` entfernt
  `product-owner` das Label `refined` (`refined` und `planned` gelten für die Triage als bereits
  bearbeitet).
- **ABI-Versionshinweis in `ferrum-milestone-kickoff`:**
  [`ferrum-milestone-kickoff`](../../.agents/skills/ferrum-milestone-kickoff/SKILL.md)
  erwähnt im Leitplankentext noch `BootInfo`-ABI v7, maßgeblich für den aktuellen Codebestand ist jedoch
  [`AGENTS.md`](../../AGENTS.md) (`FERRUM_BOOT_ABI_VERSION = 8`, `400 B`).
- **Release-Branch-Konvention:** Alle neuen Releases nutzen zweistellige Branches (`release/vX.Y`);
  Hotfixes landen auf demselben Branch und erhalten das Patch-Tag `vX.Y.(Z+1)`. Historische dreistellige
  Branches (`release/v0.1.0`..`release/v0.11.0`) bleiben unverändert.
