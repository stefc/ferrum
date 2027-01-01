# Skill-Nutzungsbericht Dezember (`2026-12-03` – `2027-01-01`)

Dieser Bericht wertet alle **265 gespeicherten Konversations-Transkripte** (`transcript_full.jsonl`) der
lokalen Antigravity-CLI-Installation vom **03.12.2026 bis 01.01.2027** aus. Dabei wird strikt zwischen
**aktiver Ausführung** eines Skills (die zugehörige `SKILL.md` wurde gelesen, ohne sie in derselben Session
zu bearbeiten) und **reiner Skill-Pflege** (Sessions, in denen die `SKILL.md` editiert wurde) getrennt.

## 1. Projekt-Skills (`.agents/skills/`)

| Skill | Aktive Sessions *(+ Pflege)* | Zeitraum | Ausgeführte Kernaktionen (gemessene Aufrufe) |
| :--- | :---: | :--- | :--- |
| [`developer`](../../.agents/skills/developer/SKILL.md) *(ehem. `ticket-implementer`)* | **21** *(+4)* | 30.12.–01.01. | **Modus A** (`feature/*`): 19× · **Modus B** (`M<N>`): 2× · **§2 Gates**: 142× · **§4/§5 PR-Create/-Watch**: 181× · **§6 Cleanup** (`close`/`worktree remove`): 38× |
| [`qa`](../../.agents/skills/qa/SKILL.md) *(ehem. `ferrum-qemu-testing`)* | **18** *(+5)* | 28.12.–01.01. | **QEMU/Smoke**: 81× · **Clippy**: 72× · **Host-Tests**: 68× · **Image/ESP-Release**: 48× · **Stack/ISA/0-Sym-Gates**: 46× |
| [`research`](../../.agents/skills/research/SKILL.md) | **18** *(+4)* | 28.12.–01.01. | **§1 `.worktrees/research`**: 107× · **§2 Detailpläne** (`docs/research/*-plan.md`): 42× · **§3/§4 Backlog & GitHub-Link**: 34× · **§2 Blueprint-PNG** (`rsvg-convert`): 7× |
| [`architect`](../../.agents/skills/architect/SKILL.md) *(ehem. `refine`, inkl. `ferrum-tech-debt`)* | **16** *(+2)* | 30.12.–01.01. | **§3 Helium-Subagenten gestartet**: 28× · **§4 Ticket-Plan + `ready→refined`**: 14× · **§2 Checkbox-Auswahl** (`ask_question`): 5× *(vor Übernahme als `ferrum-tech-debt`: **13** *(+8)*, `graphql`/`gh issue` `133×`, `backlog-plan.md` `12×`)* |
| [`devop`](../../.agents/skills/devop/SKILL.md) *(ehem. `ferrum-release-workflow`)* | **13** *(+9)* | 26.12.–01.01. | **§5 USB-Stick-Sync**: 60× · **§3 Verify (`verify-ferrum.py`/Download)**: 30× · **§4 QEMU-Screenshot + Notes**: 18× · **§1/§2 PR/Release-Branch**: 11× · **§6 Version/Icon-Bump**: 5× |
| [`ferrum-hardware-bringup`](../../.agents/skills/ferrum-hardware-bringup/SKILL.md) | **12** *(+5)* | 26.12.–01.01. | **Binary-Gates**: 45× · **QEMU-Läufe**: 36× · **Host-Tests/Clippy**: 63× · **USB-Sync**: 26× · **Phasen-/Hardware-Doku**: 23× |
| [`ferrum-milestone-kickoff`](../../.agents/skills/ferrum-milestone-kickoff/SKILL.md) | **7** *(+5)* | 27.12.–01.01. | **§3 Master-/Phasenpläne** (`docs/planning/M*.md`): 24× · **§3 Blueprint-PNGs** (`rsvg-convert`): 20× |
| [`ferrum-milestone-closeout`](../../.agents/skills/ferrum-milestone-closeout/SKILL.md) | **6** *(+9)* | 27.12.–01.01. | **§1 Verifikations-Gates**: 16× · **§4 Tech-Debt-Issues / Backlog-Cleanup**: 9× · **§2 Abschlussbericht** (`docs/report/`): 2× |
| [`product-owner`](../../.agents/skills/product-owner/SKILL.md) *(inkl. Triage & Watcher, ehem. `github-triager-watcher`)* | **6** *(+4)* | 30.12.–01.01. | **§1 Neues Ticket** (`gh issue create`): 28× · **§2/§3 Edit / `planned` / Milestone**: 24× · **§4 Hydrogen-Subagenten**: 11× *(vor Zusammenlegung als `github-triager-watcher`: **6** *(+3)*, GraphQL `18×`, Watcher `8×`, `ready` `2×`)* |
| [`backlog-maintain`](../../.agents/skills/backlog-maintain/SKILL.md) | **4** *(+0)* | 30.12.–01.01. | **§1/§2 GraphQL-Abgleich**: 16× · **PR-/Cleanup-Schritte**: 8× · **Watcher-Timer**: 7× |
| [`ferrum-mcp-dev`](../../.agents/skills/ferrum-mcp-dev/SKILL.md) | **3** *(+0)* | 01.01. | Neu angelegt und bei der MCP-Einrichtung (`PR`/`Worktree`/`rust_find_symbol`) referenziert |

*(Hinweis zu abgelösten Vorgängern vor der Konsolidierung am 30.12. zu `developer`: `feature` **5×**,
`implement` **3×** *(+3 Pflege)*, `hotfix` **3×** *(+1 Pflege)*.)*

## 2. Globale & Built-in-Skills

| Skill | Aktive Sessions *(+ Pflege)* | Zeitraum | Typischer Einsatz |
| :--- | :---: | :--- | :--- |
| `agy-customizations` *(built-in)* | **38** *(+0)* | 03.12.–01.01. | Nachschlagewerk beim Erstellen/Anpassen von Skills, Rules & MCP-Configs |
| `rust-uefi-qemu-testing` *(global)* | **35** *(+10)* | 19.12.–01.01. | Generische Rust-Nightly-`PATH`-, Cargo-, UEFI- & QEMU-Gates (`Clippy 309×`, `Release-Build 273×`, `QEMU 244×`) |
| `antigravity-guide` *(built-in)* | **5** *(+0)* | 21.12.–01.01. | Modellnamen-, CLI- und Subagent-Nachschlagen |
| `bluetooth-pairing-transfer` *(global)* | **3** *(+1)* | 12.12.–27.12. | BT-MAC-/Pairing-Setup außerhalb des `ferrum`-Kernflows |
| Sonstige Einmal-/Altskills (`render-math-spec` 2×, `broadcom-bt-spoof-mac` 1×, `verify`/`gemini-gem-sync`/`chapter-pdf`/`md-wrap` je 1×) | **7** | 03.12.–23.12. | Frühere Einzelaufgaben & Skill-Pflege |

## 3. Messmethodik

- **Datenbasis:** 265 `transcript_full.jsonl`-Protokolle aus `~/.gemini/antigravity-cli/brain/` zwischen
  `2026-12-03` und `2027-01-01`.
- **Aktionszuordnung:** In längeren Sessions mit mehreren geladenen Skills werden Tool-Aufrufe jeweils dem
  zuletzt geöffneten Skill-Zeitfenster zugeordnet, um Doppelzählungen über verschiedene Workflows hinweg zu
  minimieren.
- **Slash-Commands:** Da `history.jsonl` nur Rohtext ohne separate Slash-Command-Metadaten speichert, basiert
  die Zählung auf expliziten `SKILL.md`-Lesezugriffen in den Transkripten.
