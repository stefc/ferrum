---
name: implement
description: >-
  Use this skill when the user invokes `/implement` or asks to autonomously implement a
  planned FerrumOS milestone (`M<N>`) phase by phase (`1..n`) inside a dedicated `implement`
  git worktree using an autonomous subagent, creating one commit per phase with short
  progress notifications to the caller, and merging the completed result back into `dev`
  in the original git worktree.
---

# FerrumOS Autonome Milestone-Implementierung (`implement`)

Standard-Runbook für die durchgängige, phasenweise Umsetzung eines bereits geplanten
FerrumOS-Milestones (`M<N>`) in einem isolierten Git-Worktree `implement` per autonomen
Subagent, inklusive Commit & kurzer Benachrichtigung nach jeder Phase und abschließendem
Merge zurück in `dev` im originären Worktree.

## 0. Milestone-Eingabe & Plan-Prüfung (vor Worktree & Code!)

1. **Milestone auflösen:**
   - Übernehme den vom Nutzer übergebenen Milestone (z. B. `M10`, `M11` oder einen Pfad wie
     `docs/planning/M10.md`).
   - Falls kein Milestone genannt wurde, frage kurz nach.
2. **Master-Plan & Phasenaufteilung prüfen:**
   - Prüfe, ob `docs/planning/M<N>.md` existiert.
   - Suche zugehörige Phasen-Dateien `docs/planning/M<N>-phase-*.md` und sortiere sie
     **numerisch** nach der Phasennummer `1..n` (nicht lexikografisch `1, 10, 2`!).
   - Falls keine separaten `M<N>-phase-*.md`-Dateien existieren, prüfe, ob `M<N>.md` selbst
     eindeutig nummerierte, in sich abgeschlossene Phasen (`Phase 1` .. `Phase n`) mit
     konkreten Dateien, Aufgaben und Abnahmekriterien definiert.
3. **Abbruch-Kriterium:**
   - Steht **kein** Plan bereit oder ist der Plan **nicht** klar in Phasen `1..n` aufgeteilt
     (z. B. fehlende/widersprüchliche Phasennummern oder leere Platzhalter), **stoppe sofort**,
     verändere keinen Worktree und informiere den Nutzer (ggf. Verweis auf den Skill
     `ferrum-milestone-kickoff`, um zuerst den Plan zu erstellen).
4. **Scope-Grenze:**
   - Es wird ausschließlich der angeforderte Milestone `M<N>` umgesetzt — niemals eigenmächtig
     in einen Folgemilestone springen.

## 1. Originären Worktree (`dev`) prüfen & Worktree `implement` vorbereiten

1. **Ausgangszustand erfassen:**
   - Bestimme den originären Worktree (`<orig>`) und prüfe `git worktree list`,
     `git status --short` sowie `git rev-parse --verify dev` (`<base_sha>`).
   - Prüfe, ob auf `<orig>` Branch `dev` aktiv ist. Liegen im originären Worktree
     uncommittete Änderungen vor, die einen späteren Merge in `dev` gefährden könnten,
     stoppe und kläre dies kurz mit dem Nutzer (keine fremden Änderungen verwerfen!).
2. **Pfad für den Worktree `implement` wählen:**
   - Prüfe per `git worktree list`, ob bereits ein Worktree mit Namen/Branch `implement`
     existiert.
   - Falls noch keiner existiert, nutze `<orig>/.worktrees/implement` (schreibbar innerhalb
     der Standard-Sandbox; trage `.worktrees/` lokal in `.git/info/exclude` ein, damit `dev`
     unberührt bleibt). Nur wenn ein bestehender Worktree bereits an einem anderen Pfad liegt,
     verwende dessen Pfad weiter.
3. **Worktree `implement` anlegen oder leeren & frisch auf `dev` setzen:**
   - **Wenn `implement` bereits existiert:**
     - Prüfe `git -C <wt> status --short`.
     - Leere ihn und ziehe den frischen Stand von `dev` ein:
       ```bash
       git -C <wt> checkout -B implement dev
       git -C <wt> reset --hard dev
       git -C <wt> clean -fd
       ```
       *(Hinweis: `target/` bleibt ohne `-x` erhalten und vermeidet unnötige Komplett-Rebuilds;
       tracked Änderungen und ungetrackte Arbeitsdateien werden sauber verworfen.)*
   - **Wenn `implement` noch nicht existiert:**
     - Prüfe `git show-ref --verify refs/heads/implement`.
     - Falls der Branch nicht existiert:
       ```bash
       git worktree add -b implement <wt> dev
       ```
     - Falls der Branch bereits existiert:
       ```bash
       git worktree add <wt> implement
       git -C <wt> reset --hard dev
       git -C <wt> clean -fd
       ```
   - Kontrolliere abschließend `git worktree list` und `git -C <wt> log -n 1 --oneline`
     (muss `<base_sha>` von `dev` entsprechen).
4. **Sandbox-Hinweis:**
   - `.git/` ist in der Standard-Sandbox typischerweise schreibgeschützt. Führe daher
     **ausschließlich** schreibende Git-Befehle (`git worktree`, `git add`, `git commit`,
     `git merge`, `.git/info/exclude`) bei Bedarf mit `BypassSandbox: true` aus; alle
     Datei-Edits, Builds, Tests, Lints, Python-Checks und QEMU-Läufe laufen in der Sandbox.

## 2. Autonomen Subagent für die phasenweise Umsetzung starten

Starte genau einen autonomen Subagenten (`invoke_subagent` mit `TypeName: "self"`,
`Workspace: "inherit"`, `Role: "M<N> Autonomous Implementer"`).

Übergib im Subagent-Prompt **zwingend**:

- **Exakter Worktree-Pfad** `<wt>` (Branch `implement`, Basis `dev` @ `<base_sha>`). Der
  Subagent darf **keine** Dateien außerhalb von `<wt>` verändern (insbesondere nicht in
  `<orig>`).
- **Conversation-ID des Aufrufers** (`<caller_conversation_id>`) für aktive
  Phasen-Zwischenmeldungen per `send_message`.
- **Sortierte Phasenliste `1..n`** mit exakten Pfaden zu `docs/planning/M<N>.md` und allen
  Phasenplänen `docs/planning/M<N>-phase-*.md`.
- **Pflichtlektüre vor dem ersten Edit:**
  - `<wt>/AGENTS.md`
  - `<wt>/.agents/skills/ferrum-hardware-bringup/SKILL.md`
  - Skill `ferrum-qemu-testing` + globaler Skill `rust-uefi-qemu-testing` (u. a. Nightly-`PATH` ohne
    Rustup-Proxy!)
  - `<wt>/docs/planning/M<N>.md` und alle Phasenpläne `1..n`
  - relevanter Spezifikations-Kontext laut Plan (z. B. `docs/spec/PROCESS_IPC_SPEC.md`,
    `docs/spec/NVRAM_SPEC.md`, `docs/backlog-plan.md`).
- **Build- & Repo-Invarianten:**
  - Vor `cargo`/`make`:
    `export PATH="${HOME}/.rustup/toolchains/nightly-x86_64-unknown-linux-gnu/bin:${PATH}"`
  - Code-Kommentare, neue Doku und Commit-Messages auf **Deutsch**; keine lokalen Benutzerpfade.
  - Keine Build-Artefakte (`target/`, `*.efi`, `*.img`, `*.raw`, `*.log`, `config/*.key`) committen.
  - `overflow-checks = true`, `alloc_zeroed`-Niche-Sicherheit, Zero-SIMD-IRQs,
    `touch crates/kernel/src/main.rs` nach Änderungen an `crates/kernel/kernel.ld`.
- **Strikter Phasen-Ablauf `k = 1..n` (nacheinander, ohne Eigen-Merge in `dev`):**
  1. Alle Aufgaben und Pflicht-Unit-Tests von Phase `k` vollständig umsetzen.
  2. Qualitäts-Gates der Phase ausführen (mindestens `cargo fmt --all -- --check`, `make test`,
     `make clippy`; bei Linker-/Architektur-/Release-/SMP-Phasen zusätzlich `make esp-release`,
     `python3 scripts/check-stack-sizes.py` (Frames **und** statische Call-Chain-Tiefe) sowie ggf.
     Core-2-Duo-ISA-Check).
     Fehlschläge beheben, niemals Gates stillschweigend überspringen.
  3. Ausschließlich die Dateien von Phase `k` gezielt stagen und **einen eigenen Git-Commit**
     auf Branch `implement` anlegen (z. B. `feat(m<N>): Phase <k> – <Kurztitel>`).
  4. **Sofort nach dem Commit** den Aufrufer über `send_message` an
     `<caller_conversation_id>` kurz benachrichtigen:
     >
     `Phase <k>/<n> abgeschlossen — Commit <hash> (<Titel>) | Checks: <kurzes Ergebnis> | Weiter mit: Phase <k+1> (<Kurztitel>)`
     Danach **ohne Rückfrage** direkt mit Phase `k + 1` fortfahren (außer bei einem echten
     Blocker, der nicht im Worktree lösbar ist).
- **End-Abnahme nach Phase `n`:**
  - Alle Definition-of-Done-Gates aus `M<N>.md` komplett ausführen (typisch `make check`,
    `make test`, `make clippy`, `make esp-release`/`make image-release`,
    `python3 scripts/check-stack-sizes.py` (Frames & Call-Chain),
    `python3 scripts/check-driver-isolation.py --strict` (`0` Ring-0-HAL-Symbole),
    `scripts/verify-ferrum.py`, `llvm-objdump` Core-2-Duo-ISA-Check (`forbidden=0` über alle
    Ring-3-ELFs + `kernel.a1181` + `BOOTIA32.EFI`) und bei Bare-Metal-/SMP-Milestones
    `make test-qemu-smoke` inkl. aktivem QEMU-Aufruf aller neu hinzugefügten Shell-/Bench-Befehle
    sowie Fault-/Eviction-Pfade).
  - **Strikte Ziel-Gate-Regel (keine „Übergangs-Reste“):** Definiert der Plan ein quantitatives
    Architektur- oder Sicherheits-Gate (z. B. `0` Ring-0-HAL-Symbole per `--strict`, `forbidden=0`),
    darf die Abschlussphase **nicht** mit einer weichen/nicht-strikten Variante oder verbliebenen
    Übergangs-Resten als abgeschlossen gemeldet werden — das Gate muss im `--strict`-Modus mit
    Exit-Code `0` bestehen und in `Makefile`/CI verankert sein.
  - Sauberes `git -C <wt> status --short` sicherstellen (keine uncommitteten Reste).
  - **Keinen** Merge nach `dev` und keinen `git push` im Subagenten durchführen.
  - Abschlussbericht per `send_message` an `<caller_conversation_id>` senden:
    1. `git log` aller `n` Phasen-Commits + `git status --short`,
    2. kurze Zusammenfassung je Phase inkl. Commit-Hash,
    3. exakte Prüfergebnisse (Tests, Clippy, Stack-Check, ISA-/Isolation-Check, QEMU),
    4. offene Punkte (z. B. echte MacBook-Hardware-Tests).

## 3. Phasen-Benachrichtigungen an den Nutzer weitergeben

- Nach dem Start des Subagenten **nicht** in einer Schleife pollen — das System weckt den
  Aufrufer reaktiv bei jeder Nachricht.
- Gib jede eingehende Phasen-Zwischenmeldung (`Phase k/n abgeschlossen`) kurz und knapp
  (1–2 Sätze mit Commit-Hash, Status und nächster Phase) an den Nutzer weiter.
- Meldet der Subagent einen Blocker, analysiere ihn gezielt oder halte Rücksprache mit dem
  Nutzer, bevor es weitergeht.

## 4. Merge zurück in den originären Worktree (`dev`) & Abschluss

Sobald der Subagent Phase `n` samt End-Abnahme abgeschlossen hat:

1. **Vorabprüfung beider Worktrees:**
   - `git -C <wt> status --short` muss leer sein.
   - `git -C <orig> status --short` prüfen und sicherstellen, dass `<orig>` auf Branch `dev`
     steht (`git -C <orig> branch --show-current`).
   - Prüfe vor dem Merge zusätzlich `git merge-base dev implement` (identisch mit `dev` →
     `--ff-only`, sonst `--no-ff`) sowie mögliche Dateikonflikte mit ungetrackten Dateien in
     `<orig>` (`git diff --name-only dev..implement`).
   - Falls `dev` seit `<base_sha>` nicht verändert wurde, führe einen sauberen
     Fast-Forward-Merge aus, damit alle `n` einzelnen Phasen-Commits erhalten bleiben:
     ```bash
     git -C <orig> merge --ff-only implement
     ```
   - Wurde `dev` inzwischen fortgeschrieben, führe stattdessen `git -C <orig> merge --no-ff implement`
     aus. Bei Merge-Konflikten **nicht** blind überschreiben — sauber abbrechen bzw.
     transparent melden und mit dem Nutzer klären.
2. **Nachkontrolle im originären Worktree (`dev`):**
   - `git -C <orig> log -n <n+2> --oneline`
   - `git -C <orig> status --short`
3. **Abschlussmeldung an den Nutzer:**
   - Fasse Merge-Status auf `dev`, alle `n` Phasen-Commits, die tatsächlich gelaufenen
     Prüfungen und alle noch offenen Punkte (insbesondere echte MacBook-Hardware-Tests)
     ehrlich zusammen.
   - **Nicht** eigenmächtig pushen, taggen oder einen Closeout-/Release-Workflow starten.
     Verweise bei Bedarf auf `ferrum-milestone-closeout` (und danach `ferrum-release-workflow`).
   - Der Worktree `<wt>` (`implement`) kann sauber für den nächsten Milestone bestehen bleiben
     oder auf ausdrücklichen Wunsch des Nutzers per `git worktree remove <wt>` entfernt werden.
