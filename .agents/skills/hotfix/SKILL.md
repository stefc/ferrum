---
name: hotfix
description: >-
  Use this skill when the user invokes `/hotfix` or asks to fix a bug or regression in a
  FerrumOS release branch (`release/vX.Y` — legacy `release/vX.Y.Z` — or tag `vX.Y.Z`) using
  an autonomous subagent inside the dedicated `.worktrees/hotfix` git worktree
  (`hotfix/<slug>`), including a minimal regression fix, QEMU/ISA/stack verification,
  patch-release handoff (`release/vX.Y` + tag `vX.Y.(Z+1)`), and cherry-pick backport to `dev`.
---

# FerrumOS Autonomer Release-Hotfix-Workflow (`hotfix`)

Standard-Runbook für gezielte, minimale Bugfixes an einem bestehenden Release-Branch
(**zweistellig `release/vX.Y`**, historisch `release/vX.Y.Z`, bzw. Tag `vX.Y.Z`) per autonomen
Subagent im isolierten Git-Worktree `.worktrees/hotfix`, inklusive Regressionstest,
QEMU-Verifikation, Patch-Release auf demselben `release/vX.Y`-Branch mit SemVer-Tag **`vX.Y.(Z+1)`**
und Backport nach `dev`.

## 0. Ziel-Release, Bug & Branch klären (vor Worktree & Code!)

1. **Quell-Release & Bug-Ticket auflösen:**
   - Übernehme den betroffenen Release-Branch (**Standard ab `v0.11+`: `origin/release/vX.Y`**,
     z. B. `origin/release/v0.11`; Altbestand ggf. `origin/release/v0.11.0`, Tag `v0.11.0`) oder
     die zugehörige Ticketnummer (`#<N>`) / Fehlerbeschreibung.
   - Falls unklar ist, auf welchem `release/vX.Y`-Branch der Fix landen soll, prüfe
     `git branch -a | grep release/` und frage kurz nach.
   - Lies das GitHub-Ticket (`gh issue view <N>`) bzw. Reproduktionslogs vollständig, bevor der
     Subagent startet.
2. **Branch-Name (`hotfix/<slug>`):**
   - Der Worktree-Ordner heißt immer `<orig>/.worktrees/hotfix`, der ausgecheckte Branch darin
     immer **`hotfix/<slug>`** (z. B. `hotfix/v0.11.1-ipcbench-pf`) — niemals literal `hotfix`,
     damit `refs/heads/hotfix` nicht mit `refs/heads/hotfix/*` kollidiert.
3. **Minimale Scope-Grenze:**
   - Ein Hotfix enthält **ausschließlich** den minimalen Fix, den zugehörigen Regressionstest und
     (nur auf Wunsch für ein Patch-Release) den Versions-Bump `vX.Y.Z -> vX.Y.(Z+1)`.
   - Keine Refactorings, keine neuen Features und kein eigenmächtiges Vorziehen von Änderungen
     aus `dev` in den Release-Branch!

## 1. Worktree `.worktrees/hotfix` vorbereiten & isolieren

1. **Ausgangszustand prüfen:**
   - Bestimme `<orig>` und prüfe `git worktree list` sowie `git status --short` auf `<orig>`.
   - Stelle sicher, dass `.worktrees/` lokal in `.git/info/exclude` eingetragen ist.
   - Hole bei Bedarf den aktuellen Release-Stand:
     ```bash
     git fetch origin release/vX.Y.Z
     ```
     *(Hinweis: kein `git fetch --tags origin`, da das historische lokale `v0.1.0`-Tag abweichen
     kann und Exit-Code `1` auslöst.)*
2. **Worktree `.worktrees/hotfix` anlegen oder sicher umschalten:**
   - **Wenn `.worktrees/hotfix` noch nicht existiert:**
     - Neuer Hotfix-Branch ab dem Ziel-Release-Branch:
       ```bash
       git worktree add -b hotfix/<slug> <orig>/.worktrees/hotfix origin/release/vX.Y.Z
       ```
     - Existiert `hotfix/<slug>` bereits lokal:
       ```bash
       git worktree add <orig>/.worktrees/hotfix hotfix/<slug>
       ```
   - **Wenn `.worktrees/hotfix` bereits existiert:**
     - **Datenverlust-Schutz:** Prüfe zuerst `git -C <wt> branch --show-current` und
       `git -C <wt> status --short`. Bei uncommitteten Änderungen **niemals** blind
       `git reset --hard` oder `git clean -fd` ausführen — erst mit dem Nutzer klären!
     - Ist `<wt>` sauber: `git -C <wt> checkout -b hotfix/<slug> origin/release/vX.Y.Z` (bzw.
       bestehenden `hotfix/<slug>` auschecken).
3. **Kontrolle & Sandbox-Hinweis:**
   - `git -C <wt> log -n 1 --oneline` muss auf `<base_sha>` von `origin/release/vX.Y.Z` zeigen.
   - `.git/`-Schreibzugriffe (`git worktree`, `git checkout`, `git add`, `git commit`, `git push`,
     `git cherry-pick`) bei Bedarf mit `BypassSandbox: true` ausführen; alle Datei-Edits, Builds,
     Tests, Clippy, Stack-/ISA-Checks und QEMU-Läufe laufen innerhalb der Standard-Sandbox.

## 2. Autonomen Subagenten im Worktree `.worktrees/hotfix` starten

Starte genau einen autonomen Subagenten (`invoke_subagent` mit `TypeName: "self"`,
`Workspace: "inherit"`, `Role: "Hotfix vX.Y.Z <Kurzslug>"`).

Übergib im Subagent-Prompt **zwingend**:

- **Exakter Worktree-Pfad** `<wt>` (`<orig>/.worktrees/hotfix`, Branch `hotfix/<slug>`, Basis
  `origin/release/vX.Y.Z` @ `<base_sha>`). Der Subagent darf **keine** Dateien außerhalb von `<wt>`
  verändern (insbesondere weder `<orig>` noch `.worktrees/implement`, `.worktrees/research` oder
  `.worktrees/feature`!).
- **Aufrufer-Conversation-ID** (`<caller_conversation_id>`) für kurze Zwischenmeldungen per
  `send_message` (Ursache gefunden / Fix & Tests grün / Abschlussbericht).
- **Bug-Beschreibung, Reproduktionsschritte & Akzeptanzkriterium** (z. B. exakte Register-Dumps,
  QEMU-Profil und erwartetes Gut-Verhalten).
- **Pflichtlektüre vor dem ersten Edit (Stand des Ziel-Release-Branches!):**
  - `<wt>/AGENTS.md`
  - `<wt>/.agents/skills/ferrum-hardware-bringup/SKILL.md` (falls vorhanden)
  - `<wt>/.agents/skills/ferrum-qemu-testing/SKILL.md` (bzw. globaler Skill `rust-uefi-qemu-testing`)
- **Build- & Sicherheits-Invarianten:**
  - Vor jedem `cargo`/`make`:
    `export PATH="${HOME}/.rustup/toolchains/nightly-x86_64-unknown-linux-gnu/bin:${PATH}"`
  - Code-Kommentare, Doku und Commit-Messages auf **Deutsch**; keine lokalen Benutzerpfade; keine
    Build-Artefakte (`target/`, `*.efi`, `*.img`, `*.raw`, `*.log`, `config/*.key`) committen.
  - Cleanroom-Prinzip (`MIT OR Apache-2.0`), `overflow-checks = true`, `alloc_zeroed`-Niche-Schutz,
    Zero-SIMD-IRQs, `TSS.rsp0` auf exklusivem `16-KiB`-Guard-Stack, **kein** Ring-3-Fallthrough
    über `return false` in `panic::handle_exception`.
- **Strikter Hotfix-Ablauf im Subagenten:**
  1. **Reproduktion vor dem Fix:** Fehler im Host-Unit-Test und/oder gezielten QEMU-Lauf (exakt auf
     `origin/release/vX.Y.Z`) reproduzieren und Ursache präzise benennen (`send_message`: kurz).
  2. **Minimaler Fix + Regressionstest:** Kleinstmögliche Änderung plus Host-Unit-Test **und**
     aktiver Smoke-Test des bisher defekten Befehls-/Fehlerpfads (inkl. Eviction-/Fault-Pfad,
     falls zutreffend) in `scripts/smoke-test-qemu.py` (soweit auf dem Release-Branch vorhanden).
  3. **Vollständige Verifikations-Gates auf `<wt>` (Exit-Code `0`):**
     - `cargo fmt --all -- --check`
     - `make test`
     - `make clippy` (inkl. featurelosem `cargo clippy -p ferrum-kernel --lib -- -D warnings`)
     - `make image-release` *(Hinweis: lokal `REQUIRE_SIGNED=0`, `release.yml` signiert mit `FERRUM_SIGNING_KEY` / `REQUIRE_SIGNED=1`)*
     - `python3 scripts/check-stack-sizes.py` (Einzelframes `<= 2.048 B`, `kernel_main <= 1.536 B`, Call-Chain `< 16 KiB`)
     - `llvm-objdump -d`-ISA-Audit mit **AT&T-Suffix-Regex `\b(lzcnt|tzcnt)[bwlq]?\b`** (`kernel.a1181` & `BOOTIA32.EFI`: `0` AVX/VEX/SSE4.1/`rdtscp`; geänderte Module auf `core2`/`ivy`: `0` `lzcnt*`/`tzcnt*`)
     - `llvm-nm`-Feature-Isolation & `scripts/smoke-test-qemu.py --image target/ferrumos.img` (alle auf dem Release-Branch vorhandenen Profile + der reproduzierte Hotfix-Testfall **PASS**!).
     - Bei Stale-`OUT_DIR`-Verdacht nach `git checkout`: Kernel-Dateigrößen und eingebettete Version prüfen.
  4. **Gezielter Commit (ohne Push / ohne Merge / ohne Ticket-Schließen!):**
     - Ausschließlich die Fix- und Testdateien stagen (z. B. `fix(<bereich>): <Kurztitel> (#<N>)`).
     - `git -C <wt> status --short` muss leer sein.
     - Abschlussbericht per `send_message` an `<caller_conversation_id>`:
       1. Root-Cause in 2–4 Sätzen,
       2. `git log --oneline origin/release/vX.Y.Z..HEAD` & `git diff --stat`,
       3. exakte Prüfergebnisse (Tests, Clippy, Stack-Frames & Call-Chain, ISA-Counts, QEMU-Profile inkl. Repro-Fall vor/nach Fix),
       4. ehrliche Liste offener Punkte (z. B. echte MacBook-Hardware, `REQUIRE_SIGNED=1`-CI-Signatur).

## 3. Überwachung & Integration (Release-Branch + Backport nach `dev`)

- Nach dem Start des Subagenten **nicht** pollen — reaktiv auf `send_message` warten und
  Zwischenstände knapp (1–2 Sätze) an den Nutzer weitergeben.
- Nach Eingang des Abschlussberichts **nur auf ausdrücklichen Wunsch des Nutzers** ausführen:
  1. **Hotfix-Branch pushen & in denselben zweistelligen Release-Branch `release/vX.Y` übernehmen (Tag `vX.Y.(Z+1)`):**
     - Branch pushen: `git -C <wt> push -u origin hotfix/<slug>`.
     - Für das **Patch-Release `vX.Y.(Z+1)`** landen die Hotfix-Commits direkt in **demselben
       zweistelligen Release-Branch `release/vX.Y`** (kein neuer `release/vX.Y.(Z+1)`-Branch!):
       in `<wt>` `Cargo.toml` (`[workspace.package] version = "X.Y.(Z+1)"`), `Cargo.lock` sowie
       `BOOT_LABEL` / `BOOT_LABEL_ASCII` in `scripts/make-usb-img.sh` und `scripts/update-usb-efi.sh`
       auf `X.Y.(Z+1)` erhöhen, committen und nach `origin/release/vX.Y` pushen (ggf. per PR).
       Die reale Version wird ausschließlich über das **Git-Tag `vX.Y.(Z+1)`** markiert!
     - *(Voraussetzung in `.github/workflows/release.yml`: `TAG` und `BOOT_LABEL` werden aus
       `Cargo.toml` `[workspace.package] version` gelesen statt aus `${GITHUB_REF_NAME#release/}`.)*
       Anschließend gemäß Skill `ferrum-release-workflow` den `Release`-Workflow (`REQUIRE_SIGNED=1`),
       Checksums, `FRLZ4K v2`-Signaturen und Release-Notes prüfen.
     - *(Falls ausdrücklich ein Rebuild eines bestehenden Tags `vX.Y.Z` erfolgt:
       `softprops/action-gh-release@v2` setzt den Release-Body zurück → Body prüfen und ggf. per
       `--notes-file` wiederherstellen.)*
  2. **Backport nach `dev` (Pflicht gegen Regressionen!):**
     - Prüfe zuerst `git -C <orig> branch --show-current` (`dev`) und `git -C <orig> status --short`.
     - Übernimm den reinen Fix-Commit (**ohne** Patch-Versions-Bump!) per Cherry-Pick:
       ```bash
       git -C <orig> cherry-pick -x <fix_commit_sha>
       ```
     - Bei Konflikten nicht blind überschreiben — sauber abbrechen (`git cherry-pick --abort`)
       oder transparent mit dem Nutzer klären.
     - Falls `dev` bereits neuere Infrastruktur nutzt (z. B. Scheduler/Smoke-Test), nach dem
       Cherry-Pick mindestens `make test`, `make clippy` und den betroffenen QEMU-Testlauf auf
       `dev` gegenprüfen.
  3. **GitHub-Ticket & Abschlussbericht:**
     - Ehrlichen Abschlussbericht geben (Commit-SHA, Patch-Release-/Backport-Status, tatsächlich
       gelaufene Prüfungen, offene Hardware-Tests).
     - GitHub-Ticket `#<N>` erst schließen, wenn der Fix verifiziert, gepusht und der Nutzer dies
       beauftragt hat.
     - `.worktrees/hotfix` kann für künftige Hotfixes bestehen bleiben (spart `target/`-Rebuilds)
       oder auf Wunsch per `git worktree remove <orig>/.worktrees/hotfix` entfernt werden.
