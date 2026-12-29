---
name: feature
description: >-
  Use this skill when the user invokes `/feature` or asks to work out-of-band on a
  standalone feature branch (`feature/<slug>`) inside the dedicated `.worktrees/feature`
  git worktree without disturbing `dev`, `.worktrees/implement`, or `.worktrees/research`,
  including isolated development, verification, commits, and optional push or merge back
  into `dev`.
---

# FerrumOS Feature-Branch-Workflow im Worktree `.worktrees/feature` (`feature`)

Standard-Runbook für außerplanmäßige Einzel-Features, Prototypen oder Bugfixes auf einem
eigenen Feature-Branch (`feature/<slug>`) im isolierten Git-Worktree `.worktrees/feature`,
ohne den laufenden Haupt-Checkout (`dev`), die Milestone-Umsetzung (`.worktrees/implement`)
oder die Planungsarbeit (`.worktrees/research`) zu beeinträchtigen.

## 0. Feature-Branch & Scope klären (vor Worktree & Code!)

1. **Branch-Namen (`feature/<slug>`) festlegen:**
   - Nutze für außerplanmäßige Feature-Arbeit immer das Präfix `feature/<slug>` (z. B.
     `feature/usb-hid-fix`, `feature/a1181`, `feature/tty-session`).
   - **Wichtig (Git-Ref-Namenskonflikt):** Lege **niemals** einen Branch mit dem bloßen Namen
     `feature` an, da im Repository bereits `feature/*`-Branches existieren (`refs/heads/feature`
     würde mit `refs/heads/feature/*` kollidieren). Der Worktree-Ordner heißt `.worktrees/feature`,
     der ausgecheckte Branch darin heißt `feature/<slug>`.
   - Falls der Nutzer noch keinen Namen/Slug genannt hat, leite einen kurzen, sprechenden
     kebab-case-Slug ab oder frage kurz nach.
2. **Basis-Branch & Kontext bestimmen:**
   - Prüfe, ob `feature/<slug>` bereits lokal (`git show-ref --verify refs/heads/feature/<slug>`)
     oder auf dem Remote (`refs/remotes/origin/feature/<slug>`) existiert.
   - Existiert der Branch noch nicht, zweige standardmäßig von `dev` ab (sofern der Nutzer
     keine andere Basis angibt).
   - Prüfe bei Bedarf, ob ein zugehöriges Backlog-Ticket (`[TD-XX]`/`[PERF-XX]`/`[UX-XX]`),
     GitHub-Issue (`#<N>`) oder Planungsdokument (`docs/research/<slug>-plan.md`) existiert.
3. **Scope-Grenze:**
   - Bearbeite ausschließlich das angefragte Feature. Taste keine laufenden Milestone-Arbeiten
     in `<orig>` (`dev`) oder `.worktrees/implement` an.

## 1. Worktree `.worktrees/feature` vorbereiten & isolieren

1. **Ausgangszustand prüfen:**
   - Bestimme den originären Worktree (`<orig>`) und prüfe `git worktree list`.
   - Stelle sicher, dass `.worktrees/` lokal in `.git/info/exclude` eingetragen ist, damit
     `dev` unberührt bleibt.
   - Zielpfad ist immer `<orig>/.worktrees/feature` (innerhalb des Repo-Roots für vollen
     Sandbox-Zugriff).
2. **Worktree anlegen oder sicher umschalten:**
   - **Fall A — `.worktrees/feature` existiert noch nicht:**
     - Branch existiert bereits lokal:
       ```bash
       git worktree add <orig>/.worktrees/feature feature/<slug>
       ```
     - Branch existiert nur auf `origin`:
       ```bash
       git worktree add --track -b feature/<slug> <orig>/.worktrees/feature origin/feature/<slug>
       ```
     - Neuer Feature-Branch ab `dev`:
       ```bash
       git worktree add -b feature/<slug> <orig>/.worktrees/feature dev
       ```
   - **Fall B — `.worktrees/feature` existiert bereits:**
     - **Datenverlust-Schutz (kein blindes Reset!):** Prüfe zuerst
       `git -C <wt> branch --show-current` und `git -C <wt> status --short`.
     - Liegen dort uncommittete Änderungen oder ungetrackte Arbeitsdateien eines anderen
       Features vor, **niemals** ungefragt `git reset --hard` oder `git clean -fd` ausführen —
       stoppe und kläre mit dem Nutzer, ob zuerst committet, gestasht oder verworfen werden soll.
     - Ist der Worktree sauber und es soll auf einen anderen Branch gewechselt werden:
       - Bestehender Branch: `git -C <wt> checkout feature/<slug>`
       - Neuer Branch ab `dev`: `git -C <wt> checkout -b feature/<slug> dev`
     - Ist der gewünschte `feature/<slug>` bereits ausgecheckt, arbeite direkt darauf weiter
       (ein Rebase/Merge mit aktuellem `dev` erfolgt nur auf Wunsch des Nutzers).
3. **Kontrolle & Session-Disziplin:**
   - Prüfe `git worktree list` und `git -C <wt> log -n 1 --oneline`.
   - Binde ab sofort **alle** Datei-Reads/-Edits, Builds, Tests und Git-Befehle
     (`git -C <wt> ...`) strikt an `<wt>` (`<orig>/.worktrees/feature`), ohne `<orig>`,
     `.worktrees/implement` oder `.worktrees/research` anzutasten.
   - **Sandbox-Hinweis:** Führe **ausschließlich** schreibende Git-Befehle (`git worktree`,
     `git checkout`, `git add`, `git commit`, `git push`, `git merge`, `.git/info/exclude`)
     bei Bedarf mit `BypassSandbox: true` aus; alle Datei-Edits, Builds, Tests, Lints und
     QEMU-Läufe laufen innerhalb der Standard-Sandbox.

## 2. Implementierung, Checks & Commits in `.worktrees/feature`

1. **FerrumOS-Invarianten wahren (`<wt>/AGENTS.md`):**
   - Vor `cargo`/`make` im Worktree den Nightly-`PATH` ohne Rustup-Proxy setzen
     (vgl. Skill `rust-uefi-qemu-testing`):
     ```bash
     export PATH="${HOME}/.rustup/toolchains/nightly-x86_64-unknown-linux-gnu/bin:${PATH}"
     ```
   - Cleanroom-Prinzip (`MIT OR Apache-2.0`), Deutsch für Code-Kommentare, Doku und
     Commit-Messages, keine lokalen Benutzerpfade.
   - Keine Build-Artefakte (`target/`, `dist/`, `*.efi`, `*.img`, `*.raw`, `*.log`,
     `config/*.key`) committen.
   - Bei Kernel-/Boot-/Hardware-Änderungen u. a. `16-KiB`-Stack (`<= 2.048 B`/Fn),
     `alloc_zeroed`-Niche-Sicherheit, Zero-SIMD-IRQs, Core-2-Duo-ISA-Grenzen,
     `touch crates/kernel/src/main.rs` nach `crates/kernel/kernel.ld`-Änderungen sowie die
     Speicher-Sicherheitsregel (zuerst QEMU/OVMF, echte Hardware nur über `FERRUMOS`-Stick)
     beachten.
2. **Qualitäts-Gates im Worktree ausführen:**
   - Bei Code-Änderungen mindestens:
     - `cargo fmt --all -- --check`
     - `make test`
     - `make clippy` (inkl. featurelosem Host-Clippy `cargo clippy -p ferrum-kernel --lib -- -D warnings` bei Änderungen an `crates/kernel`)
   - Bei Bare-Metal-/Boot-/Linker-/ABI-/Treiber-Änderungen zusätzlich (vgl. Skill `ferrum-qemu-testing`):
     - `make esp-release`
     - `python3 scripts/check-stack-sizes.py`
     - ggf. Core-2-Duo-/Ivy-Bridge-ISA-Check (`\b(lzcnt|tzcnt)[bwlq]?\b`) und `make test-qemu-smoke`
    - jedes neu angelegte Shell-/Bench-/Diagnose-Kommando und jeder Fault-/Eviction-Pfad muss im
      QEMU-Lauf mindestens einmal aktiv ausgeführt werden (kein ungeprüftes Diag-Kommando mergen).
3. **Gezielte Commits auf `feature/<slug>`:**
   - Stage ausschließlich die zum Feature gehörenden Dateien (kein blindes `git add -A`).
   - Erstelle saubere, nachvollziehbare Commits auf `feature/<slug>` (z. B.
     `feat(<bereich>): <Kurztitel>` oder `fix(<bereich>): <Kurztitel>`).

## 3. Abschluss, optionaler Push & Merge nach `dev`

1. **Ehrlichen Abschlussbericht geben:**
   - Prüfe `git -C <wt> status --short` und `git -C <wt> log --oneline dev..HEAD`.
   - Berichte dem Nutzer kompakt über Branch, Commits, tatsächlich gelaufene Prüfungen und
     noch offene Punkte (z. B. echte MacBook-Hardware-Tests).
2. **Keine eigenmächtige Integration:**
   - Führe **weder** `git push` **noch** einen Merge nach `dev` ohne ausdrücklichen Wunsch des
     Nutzers aus.
   - Auf Wunsch des Nutzers:
     - **Pushen:** `git -C <wt> push -u origin feature/<slug>`
     - **In `dev` mergen:** Vorab sicherstellen, dass `<wt>` sauber ist und `<orig>` sauber auf
       `dev` steht (`git -C <orig> branch --show-current` == `dev`, `git -C <orig> status --short`
       leer). Prüfe `git merge-base dev feature/<slug>`:
       - Identisch mit `dev`: `git -C <orig> merge --ff-only feature/<slug>`
       - Sonst: `git -C <orig> merge --no-ff feature/<slug>`
       Bei Merge-Konflikten niemals blind überschreiben — sauber abbrechen bzw. transparent
       mit dem Nutzer klären.
     - **Worktree behalten oder entfernen:** `.worktrees/feature` kann für künftige
       Feature-Branches bestehen bleiben (spart `target/`-Rebuilds) oder auf ausdrücklichen
       Wunsch per `git worktree remove <orig>/.worktrees/feature` entfernt werden.
