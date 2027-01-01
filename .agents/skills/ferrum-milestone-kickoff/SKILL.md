---
name: ferrum-milestone-kickoff
description: >-
  Use this skill when preparing and planning the next FerrumOS milestone (M8+): auditing
  `dev` readiness, reviewing `docs/roadmap.md`, open GitHub issues (`stefc/ferrum`), and the
  previous closeout report, running the hardware/datasheet pre-audit (`<MODELL>-hardware.yaml`),
  drafting `docs/planning/M<N>.md` with phased tasks, QEMU topologies, and acceptance gates,
  and getting user sign-off before writing implementation code.
---

# FerrumOS Milestone-Kickoff & Planung (`M<N>`)

Strukturierter Start-Workflow für den nächsten FerrumOS-Milestone auf `dev`. Schließt nahtlos an
`devop` an und bereitet die Implementierung (inkl. `ferrum-hardware-bringup`) vor.

## 1. Ausgangsstand & Scope-Audit

1. **Branch & Versionsstand prüfen:**
   - Sicherstellen, dass auf `dev` gearbeitet wird (`git status`, `git branch --show-current`) und der
     Post-Release-Bump aus `devop` bereits erfolgt ist (`Cargo.toml` = `0.<N>.0`,
     neue Icon-Farbe in `assets/ferrum.png`, aktualisierte `BOOT_LABEL`-Strings).
2. **Quellen für den Milestone-Umfang lesen:**
   - `docs/roadmap.md`: exakte Zielsetzung, Risiken und Checkliste für **Sprint `<N>` / Milestone `M<N>`**.
   - `docs/report/milestone-<N-1>-abschlussbericht.md`: offene Follow-ups oder bekannte Einschränkungen aus
     dem
     Vorgänger-Milestone prüfen.
   - Offene GitHub-Issues in `stefc/ferrum` (Labels `planned`/`refined`/`ready`, GitHub ist die einzige
     Backlog-Wahrheit): prüfen, ob 1–3 kleine, architektonisch passende Tickets sinnvoll mitgebündelt werden
     können (nur nach Rücksprache mit dem Nutzer; keinen Scope-Creep erzeugen).
3. **Scope strikt abgrenzen:**
   - Immer nur den explizit angefragten Milestone `M<N>` planen – niemals eigenmächtig Arbeit aus
     `M<N+1>` vorziehen.

## 2. Hardware-, Sicherheits- & Architektur-Vorprüfung

Vor dem Schreiben des Plans alle harten technischen Leitplanken prüfen (bei Treiber-/PCI-/DMA-Milestones
ergänzend den Skill `ferrum-hardware-bringup` heranziehen). Nutze zur token-sparenden Code-Erhebung
(Crate-Schnittstellen, Trait-Signaturen, ABI-Typen, Dateischnitte für die Parallelisierungs-Matrix) zuerst
den MCP-Server `rust-analyzer` (`rust_workspace_map`, `rust_file_outline`, `rust_find_symbol`,
`rust_find_usages`, `rust_ferrum_audit`) statt großer Volltext-`read_file`-Aufrufe:

1. **Echte Ziel-Hardware (`<MODELL>-hardware.yaml`) auswerten:**
   - Register-, PCI-ID-, BAR-, `MSI-X`/`MSI`- und `DMAR`/`VT-d`-Werte für `A1181`, `A1278`, `A1425`,
     `A1502` prüfen (`VT-d_DMA_TRANSLATION_ACTIVE=1` auf `A1502`!).
   - Datenblatt-Fallen vorab identifizieren: `64-Bit`-Deskriptoren (`AC64`), `64-B`-Cacheline-Alignment,
     `RW1C`/`RW1CS`-Statusregister, Linux-Quirks für die Ziel-PCI-IDs.
2. **Sicherheits- & Invarianten-Check:**
   - **Speicher-Sicherheitsregel (ab M8 Storage/FS):** Niemals ungetesteten Storage-/FS-Code gegen
     interne macOS-Volumes laufen lassen; in QEMU ausschließlich temporäre Test-Images (`/tmp/*.raw`),
     auf echter Hardware nur `FERRUMOS`-USB-Stick oder dedizierte Testpartition (initial Read-Only!).
   - **Modellspezifische Cargo-Feature-Flags (`0 B` Fremd-/Altcode):** Für jedes Zielmodell
     (`A1181`–`A1708`) physische Schnittstellen und Technikwechsel vorab abgleichen (z. B. `A1425`
     7+17-Pin SATA vs. `A1502` 12+16-Pin PCIe/NVMe). Treiber strikt per Feature-Flag pro
     `kernel.<modell>` zuschneiden, sodass ältere Modelle keinen nicht unterstützten und jüngere
     keinen unerwünschten Legacy-Code enthalten (Nachweis über Symbol-Check im DoD).
   - **Physische Adresszonen & 32-Bit-Trunkierungsschutz (`< 1 MiB` / `< 4 GiB` / `>= 4 GiB`):**
     Echte `8/16-GiB`-MacBooks (`A1278`, `A1425`, `A1502`) belegen `ZoneNormal` (`>= 4 GiB`) sofort,
     während Standard-QEMU (`-m 512M`) alles unter `4 GiB` hält! Jede physische Adresse für
     16-Bit-Real-Mode (`< 1 MiB`, z. B. `SIPI`-Trampolin `0x8000`), 32-Bit-Protected-Mode
     (`< 4 GiB`, z. B. Root-`PML4`/`mov cr3, eax`, 32-Bit-`GDT`/`IDT`, `BOOTIA32.EFI`-Handoff) oder
     32-Bit-DMA-Register muss zwingend per `ZonePolicy::Dma32Only` alloziert und durch einen
     Host-Unit-Test mit synthetischer `>= 0x1_0000_0000`-Adresse abgesichert werden.
   - **ABI, Stack & ISA:** Bleibt `BootInfo`-ABI v7 unverändert oder ist ein ABI-Bump nötig? Bleibt der
     neue Code aus `ferrum-boot` draußen? `16-KiB`-Kernel-Stack (`<= 2.048 B`/Fn, `kernel_main <= 1.536 B`),
     `alloc_zeroed`-Niche-Falle bei `Option<Enum>`, `A1181` Core-2-Duo-ISA (`0` AVX/SSE4.1).

## 3. Implementierungsplan erstellen (`docs/planning/M<N>.md` + Einzelphasen)

Lege auf Deutsch den Master-Plan `docs/planning/M<N>.md` **und** für jede Phase eine eigenständige
Detaildatei `docs/planning/M<N>-phase-<P>-<slug>.md` an (Referenz: `docs/planning/M7.md`, `M8.md`):

1. **Titel & Zielsetzung:**
   - Kurzer Rückblick auf den erreichten Stand (`v0.<N-1>.0`) und klare Aufzählung der `M<N>`-Kernziele
     plus ggf. abgestimmter Backlog-Pakete.
   - Bei Treiber-Milestones eine kompakte Hardware- & Feature-Flag-Matrix (`kernel.<modell>` →
     aktive Features und explizit ausgeschlossene `0-B`-Module).
2. **Wichtige Leitplanken & Invarianten:**
   - Reale Hardware-Topologie der Ziel-MacBooks (`A1181`–`A1502`), Sicherheitsregeln (z. B. Read-Only-Gate),
     ABI-/Speicher-/Stack-/ISA-Grenzen und `RW1C`/DMA-Vorgaben.
3. **Phasenplan, Blueprint-Zeichnung & Einzeldateien (empfohlen: 4–6 inkrementelle Phasen):**
   - **Pflicht-Zeichnung (`assets/m<N>-*.png`, abgeglichen mit Skill `research`):** Erstelle mindestens eine
     monochrome Blueprint-/Sequenzdiagramm-Zeichnung im Projektstil (helles Punktraster-Papier `#f7f7f5`,
     schraffierte Schattenboxen, Phasen-Klammern links, zwei schraffierte Zusammenfassungs-Karten unten,
     `JetBrains Mono` mit `DejaVu Sans Mono Bold` `<tspan>` für `Ϝ`, deckende `#f7f7f5`-Label-Pills über
     gestrichelten Lifelines, via `rsvg-convert` aus `scratch/` gerendert), prüfe das PNG **immer**
     visuell per `read_file` auf Überläufe/Randabstände und binde es direkt oben in
     `docs/planning/M<N>.md` (`![...](../../assets/m<N>-*.png)`) ein.
   - `M<N>.md` verlinkt alle `M<N>-phase-<P>-<slug>.md` in einer Übersichtstabelle inkl.
     Parallelisierungs-Matrix (konfliktfreie Dateischnitte für Worktrees/Subagenten).
   - Jede Einzeldatei `M<N>-phase-<P>-<slug>.md` enthält:
     - **Ziel & betroffene Crates/Dateien** (z. B. neuer `ferrum-hal-*`-Crate vs. Kernel-Integration).
     - **Konkrete Datenstrukturen / Traits / Shell-Befehle** (ohne Implementierungsdetails vorwegzunehmen,
       die erst beim Coden entstehen).
     - **Pflicht-Unit-Tests** (Host-Tests für Parser, `RW1C`-Masken, Layout-Asserts, Fehlerfälle).
   - **Pflicht-Zeilenumbruch (`scripts/wrap-markdown.py`):** Formatiere `docs/planning/M<N>.md` und alle
     `docs/planning/M<N>-phase-*.md` vor der Abnahme mit
     `python3 scripts/wrap-markdown.py -w 110 docs/planning/M<N>*.md` und prüfe per
     `python3 scripts/wrap-markdown.py -w 110 --check docs/planning/M<N>*.md` (Tabellen, Code-/Mermaid-Blöcke
     und Überschriften bleiben unberührt; Fließtext/Listen/Alerts bleiben gut lesbar `<= 110` Zeichen).
4. **QEMU-Testtopologie & On-Screen-Diagnose:**
   - Exakte QEMU-Geräteparameter, damit jeder neue Treiberpfad lokal echte DMA-/I/O-Transfers ausführt
     (kein leer laufender Controller).
   - Diagnose-Plan ohne serielle Konsole auf MacBooks: First-Error-Freeze + ungekürzte `120`-Zeichen-Zeile
     im HUD-Konsolenband bei Bring-up-Fehlern.
5. **Abnahmekriterien (Definition of Done):**
   - `make check`, `make test`, `make clippy`, `make image-release` (`check-stack-sizes.py`),
     `A1181`-ISA-Gate, Feature-Isolation-Symbol-Check, QEMU-Smoke-Matrix inkl. `> 4 GiB`
     High-RAM-SMP-Lauf (`-m 5G -smp 2`) und geplante Hardware-Verifikation.

## 4. Abstimmung & Startfreigabe

1. Den fertigen Plan (`docs/planning/M<N>.md`) dem Nutzer kompakt vorstellen und offene Design- oder
   Scope-Entscheidungen (z. B. optionale Backlog-Pakete, Read-Only vs. Read-Write) explizit klären.
2. Erst nach Freigabe des Plans `docs/planning/M<N>.md` samt aller `M<N>-phase-*.md` gezielt auf `dev`
   committen
   (`docs(m<N>): Implementierungsplan fuer Milestone <N>`) und mit **Phase 1** beginnen.
