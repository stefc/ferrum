---
name: ferrum-tech-debt
description: >-
  Use this skill when adding, updating, auditing, prioritizing, or reviewing backlog items
  and technical debt (`[TD-XX]`, `[PERF-XX]`, `[UX-XX]`, or user-requested items in
  `docs/backlog-plan.md`) in FerrumOS, creating or updating mutually linked GitHub issues
  for planning documents (<= 4-sentence summary, optional side-by-side PNG sketch, and full
  planning document attached in a collapsible `<details>` block), or proposing concrete ideas
  to accelerate boot/runtime performance and improve the "Forge Glass" UX on MacBook hardware
  (`A1181`..`A1708`).
---

# FerrumOS Tech-Debt-Audit, Performance- & UX-Ideen

Strukturierter Workflow, um technische Schulden jederzeit (auch unabhängig vom Milestone-Ende)
evidenzbasiert aufzuspüren, als `[TD-XX]`-Tickets in `docs/backlog-plan.md` festzuhalten und dem
Nutzer konkrete Beschleunigungs- sowie UX-Verbesserungsideen vorzuschlagen.

## 1. Vorbereitung & Duplikat-Abgleich

1. **Bestehenden Backlog lesen (`docs/backlog-plan.md`):**
   - Prüfe alle offenen Punkte und die höchsten vorhandenen Ticket-Nummern (`[TD-XX]`, `[PERF-XX]`,
     `[UX-XX]`), damit keine bereits erfassten Tickets oder Ideen doppelt vorgeschlagen werden.
   - Prüfe, ob ältere Tickets inzwischen im Code gelöst wurden (falls ja: mit `- [x]`
     samt Version/Commit markieren statt still zu löschen).
2. **Aktuelle Mess- & Planungsbasis sichten:**
   - `docs/roadmap.md` (aktueller Milestone-Scope – niemals eigenmächtig künftige Milestones coden!),
   - `docs/audio-benchmarks.md` und jüngster `docs/report/milestone-<N>-abschlussbericht.md` für reale
     MacBook-Bootzeiten (`A1181`..`A1502`), Frame-Zeiten und offene Hardware-Befunde.

## 2. Evidenzbasiertes Tech-Debt-Audit (FerrumOS-Prüfraster)

Nutze für die Bestandsaufnahme primär den MCP-Server `rust-analyzer` (`rust_ferrum_audit` für `> 800 LOC`,
`#[repr(C)]`, `unsafe fn`, `global_asm!`, `alloc_zeroed`, `static mut`; `rust_file_outline` für
`lib.rs`-vs.-`main.rs`-Abgleich; `rust_find_usages` für tote/redundante Pfade), um Volltext-Reads zu
vermeiden. Untersuche den aktuellen Codebestand gezielt entlang dieser fünf FerrumOS-spezifischen Dimensionen
(immer mit konkreten Dateipfaden, Zeilen/LOC oder Messwerten belegen):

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
   - Große `static mut`-Puffer in `.bss`, mögliche `alloc_zeroed`-Niche-Fallen bei `Option<Enum>`
     sowie fehlende Seiten-/Slot-/Pipe-Freigaben bei Hotplug, Rescan oder Fehler-Rollbacks.
3. **Hardware-, DMA-, IRQ- & ISA-Invarianten (`A1181`..`A1708`):**
   - Rohe Read-Modify-Write-Zugriffe auf `RW1C`/`RW1CS`-Register, fehlende `64-B`-Cacheline-Isolation
     oder fehlende `64-Bit`-Deskriptor-Pfade (`AC64`),
   - `VT-d`-/IOMMU-Sicherheit auf `A1502` (`GSTS.TES`), blockierendes Polling statt MSI/MSI-X,
   - Core-2-Duo-ISA-Reinheit (`0` AVX/SSE4.1 in `BOOTIA32.EFI` & `kernel.a1181`), Zero-SIMD-IRQ-Fastpaths
     und strikte `0-B`-Feature-Isolation ausgeschlossener Treiber pro `kernel.<modell>` (per MCP
     `elf_isa_and_irq_audit` oder Fallback `scripts/check-isa-gates.py` &
     `scripts/check-driver-isolation.py --strict`).
4. **Doku- & Release-Drift:**
   - Abweichungen zwischen Implementierung und `README.md`, `docs/arch/architecture.md`,
     `docs/spec/NVRAM_SPEC.md`, `docs/roadmap.md` oder `.github/workflows/*.yml`.

## 3. Backlog-Punkte & `[TD-XX]`-Tickets in `docs/backlog-plan.md` pflegen

- Priorisiere nach **Risiko × Hebel**:
  1. Hardware-/Daten-/Speicher-Sicherheit (`WPROT`, `VT-d`, `RW1C`, DMA-Leaks, Stack-Overflow),
  2. Laufzeit-Stabilität & echte Hardware-Kompatibilität (`A1181`..`A1502`),
  3. Host-Testbarkeit, Modularisierung & Build-/CI-Gates,
  4. Doku- & Aufräumarbeiten.
- Fokussiere auf die **Top 3–5 wirkungsvollsten neuen Tickets** im etablierten Projektformat
  (keine lokalen Benutzerpfade!):
  ```markdown
  - [ ] **`[TD-XX]` Kurzer, präziser Titel (betroffenes Subsystem):**
    Konkreter Befund mit relativen Links (`[`crates/...`](../crates/...)`), Ursache und realem
    Risiko/Overhead. *Ziel:* Klar abnehmbarer Zielzustand inkl. Test-/Verifikationskriterium.
  ```
- **Kürze-Invariante & Code-IST-Abgleich bei Backlog-Einträgen:**
  - Formuliere jeden neuen Punkt in `docs/backlog-plan.md` (insbesondere vom Nutzer diktierte UX-,
    Shell-, Hardware- oder Performance-Punkte) prägnant in **maximal 4 Sätzen** — keine ausufernden
    Mini-Spezifikationen oder tief verschachtelten Unterlisten (Detailpläne gehören in
    `docs/planning/M<N>.md`).
  - Prüfe vor dem Eintragen kurz den realen Code-IST-Stand (`git grep` / relevante Module) sowie
    bestehende `[TD-XX]`-/`[PERF-XX]`-/`[UX-XX]`-Tickets: benenne bereits vorhandene
    Teil-Implementierungen ehrlich (z. B. offene Hardware-Verifikation) und setze Querverweise
    (`vgl. [UX-02]`, `ergänzt [PERF-03]`) statt Duplikate anzulegen.
- Trage neue Tickets erst in `docs/backlog-plan.md` ein, wenn der Nutzer das Festhalten angefragt
  oder der Auswahl zugestimmt hat.
- Formatiere geänderte Markdown-Dateien anschließend mit
  `python3 scripts/wrap-markdown.py -w 110 docs/backlog-plan.md` und prüfe per `--check`, damit keine
  überlangen Zeilen entstehen.

## 4. GitHub-Ticket-Format für Planungsdokumente (`<= 4` Sätze, PNG daneben & `<details>`-Vollanhang)

Wenn zu einem Backlog-/Planungsthema (`docs/research/<slug>-plan.md` bzw. `docs/planning/...`) ein
GitHub-Ticket
angelegt oder aktualisiert wird (siehe auch Skill `research`), gilt verbindlich folgender Aufbau:

1. **Einzeiliger Tracking-Kopf:**
   - Verlinkt beidseitig auf `docs/backlog-plan.md` und die gepushte Planungsdatei
     `docs/research/<slug>-plan.md`
     (Permalinks auf den Commit-SHA bzw. Ziel-Branch + Raw-Datei-Link), während `docs/research/<slug>-plan.md`
     und `docs/backlog-plan.md` im Repo auf `[#<N>](https://github.com/stefc/ferrum/issues/<N>)` zeigen.
2. **Sichtbarer Hauptbereich — strikt 4-Sätze-Regel (+ optionale PNG-Skizze daneben):**
   - Im direkt sichtbaren Teil des GitHub-Tickets steht **nur eine Zusammenfassung des
     Planungsdokuments nach der 4-Sätze-Regel** (**maximal 4 Sätze**, mit Code-IST-Abgleich und
     Ticket-Querverweisen — niemals der aufgeklappte Langplan!).
   - **Optionale PNG-Skizze (nicht immer notwendig):** Eine Skizze wird nur erstellt, wenn
     komplexe Abläufe, Datenlayouts oder visuelle UI-Entwürfe tatsächlich davon profitieren (oder auf
     Nutzerwunsch); bei kleinen, selbsterklärenden Tickets entfällt sie bewusst.
   - **Wenn in der Planung eine Skizze als PNG enthalten ist** (z. B. `assets/<slug>.png`), muss diese
     direkt **neben der Zusammenfassung** im sichtbaren Kopfbereich stehen (zweispaltige GFM-Tabelle:
     links die `<= 4`-Sätze-Zusammenfassung, rechts das anklickbare PNG über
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
   - Da die öffentliche GitHub-CLI/API keine binären `user-attachments`-Uploads an Issues erlaubt, wird
     das komplette Planungsdokument `docs/research/<slug>-plan.md` direkt unter der Zusammenfassung
     **ungekürzt
     in Gänze** in einem eingeklappten `<details>`-Block angehängt (zwingend mit Leerzeile direkt nach
     `</summary>`, damit GitHub Überschriften, Tabellen, Codeblöcke und Mermaid-Diagramme rendert, und
     mit aufgelösten GitHub-`blob/`- bzw. `raw.githubusercontent.com`-URLs statt relativer `../`-Links):
     ```markdown
     <details>
     <summary><strong>Vollständiges Planungsdokument: <code>docs/research/&lt;slug&gt;-plan.md</code></strong> (aufklappen)</summary>

     <gesamter Inhalt des Planungsdokuments in Gänze>

     </details>
     ```

## 5. Ideen-Präsentation: OS-Beschleunigung & UX-Verbesserung

Präsentiere dem Nutzer zusätzlich zum Tech-Debt-Befund jeweils **2–4 konkrete, maßgeschneiderte
Ideen** (mit geschätztem Effekt, Komplexität `S`/`M`/`L` und passendem Milestone-Kontext), die
**noch nicht** eins zu eins in `docs/backlog-plan.md` stehen:

### A) Suchraster für OS-Beschleunigung (Bootzeit, FPS & Latenz)
- **Pre-`ExitBootServices`-Pfad (`crates/boot`):**
  - Frühes `IA32_PAT`-Write-Combining für den GOP-Framebuffer bereits im Bootloader aktivieren
    (auf Retina `A1425`/`A1502` läuft GOP unter Apple-EFI noch als `MTRR = UC` → `1,0–1,5 s`
    allein in `splash_init_ms`),
  - `<MODELL>-hardware.txt` bedarfsgesteuert schreiben (z. B. nur wenn Datei fehlt, bei neuem
    Build-Hash oder per Diagnose-Taste) statt bei jedem Boot langsam über UEFI-FAT32/USB 2.0.
- **Überlappte Hardware-Init-State-Machines (`crates/kernel`):**
  - Elektrische Wartezeiten (`100 ms` USB-Hub-Power-Good, `10–50 ms` Port-Resets auf `xHCI`/`EHCI`)
    über unabhängige Controller/Ports zeitlich verschränken (nur USB-Adresse `0` serialisieren) und
    parallel zum `AHCI`-/NVMe-Controller-Spinup laufen lassen.
- **Asymmetrischer Media-Core (`AMP light` auf Kern 1):**
  - Zweiten CPU-Kern per `INIT-SIPI-SIPI` (überlappt mit der `10-ms`-HPET-Kalibrierung) exklusiv
    für `120-Hz`-Splash/Compositing, `AudioOutput::pump` und paralleles Vorbacken von `GlyphAtlas` +
    Smoked-Glass-Panel nutzen *(Pflicht auf Kern 1: eigener `16-KiB`-Stack + TSS, identisches
    `IA32_PAT`-WC und `CR4.OSFXSR`/`OSXSAVE` + `XCR0`)*.
- **Laufzeit-Reaktionszeit & Grafik-Pipeline:**
  - Sofortiger IRQ-Breakout aus `hlt` in `pace_frame` bei Tastatur-/USB-IRQs (`< 1 ms` Input-Latenz
    statt Warten auf das `8,3-ms`-Frame-Intervall),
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
  - Integrierter `bootchart`-Shell-Befehl, der die exakten Millisekunden pro Boot-Phase als
    kompakte ASCII-/Balken-Übersicht im HUD zeigt.
- **MacBook-Hardware-Integration & Diagnose ohne `COM1`:**
  - Apple-SMC-Readout (`0x300`) für CPU-/Gehäuse-Temperatur, Lüfterdrehzahl und Akku-/MagSafe-Status
    in einer kompakten HUD-Telemetrie-Pill,
  - Sanftes Idle-Auto-Dimming zum Schutz des Panels bei Inaktivität,
  - Ab M9 (FAT32-Write): `dmesg --save` / Crash-Snapshot auf die `FERRUMOS`-Partition, damit
    Kernel-Logs nach `ExitBootServices()` auf echten MacBooks ohne Abfotografieren auslesbar sind.
