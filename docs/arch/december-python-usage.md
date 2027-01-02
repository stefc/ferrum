# Python-Skript-Nutzungsreport – Dezember 2026

## Datenbasis

- **Zeitraum:** `2026-12-03T12:17:52Z` bis `2026-12-31T19:32:55Z`
- **Ausgewertete Transkripte:** 212 Dezember-Sessions (aus insgesamt 294 lokalen
  `transcript_full.jsonl`-Dateien)
- **Sessions mit Python-Skript-Aufrufen:** 76
- **Zuordnungsmethodik:** Jeder `run_command`-Aufruf eines Python-Skripts (`python3 .../*.py` bzw.
  `scripts/*.py`) wird dem zuletzt in derselben Session per `read_file` geladenen `SKILL.md`-Zeitfenster
  zugeordnet. Sessions, in denen dieselbe `SKILL.md` auch per `edit_file`/`write_file` bearbeitet wurde,
  sind separat als `[Pflege]` ausgewiesen.

## Top-Ergebnis

Das im Dezember 2026 am meisten aufgerufene Python-Skript ist **`scripts/smoke-test-qemu.py`** mit
**203 Aufrufen**. Die meisten Aufrufe erfolgten im Kontext der QEMU-Test-Skills:

- **`ferrum-qemu-testing`** (historischer Projekt-Skill): **71** aktive Aufrufe *(+11 Pflege)* = **82**
- **`rust-uefi-qemu-testing`** (globaler Skill): **62** aktive Aufrufe *(+12 Pflege)* = **74**
- **`ferrum-hardware-bringup`** ([SKILL.md](../../.agents/skills/ferrum-hardware-bringup/SKILL.md)): **23**
  aktive Aufrufe *(+3 Pflege)* = **26**
- **(ohne Skill):** **14** Aufrufe

## Top-10 Python-Skripte (Repo-Skripte & Scratch-Skripte)

| Rang | Skript | Gesamt | Haupt-Skills (aktiv + Pflege) |
| --- | --- | ---: | --- |
| 1 | `scripts/smoke-test-qemu.py` | 203 | `ferrum-qemu-testing` (71+11), `rust-uefi-qemu-testing` (62+12), `ferrum-hardware-bringup` (23+3), `(ohne Skill)` (14) |
| 2 | `scripts/wrap-markdown.py` | 164 | `(ohne Skill)` (21), `ferrum-qemu-testing` (16+1), `research` (14+16), `ferrum-milestone-closeout` (4+14), `ferrum-release-workflow` (9+7), `ferrum-tech-debt` (8+6) |
| 3 | `scripts/check-stack-sizes.py` | 108 | `ferrum-qemu-testing` (25+1), `rust-uefi-qemu-testing` (23+11), `(ohne Skill)` (17), `ferrum-hardware-bringup` (8), `implement` (0+7), `ferrum-milestone-closeout` (6) |
| 4 | `scripts/verify-ferrum.py` | 82 | `ferrum-hardware-bringup` (24+20), `ferrum-qemu-testing` (7+4), `implement` (0+8), `(ohne Skill)` (5), `ticket-implementer` (4) |
| 5 | `scripts/check-isa-gates.py` | 69 | `ferrum-hardware-bringup` (28), `ferrum-qemu-testing` (26), `implement` (0+6), `(ohne Skill)` (5), `ferrum-release-workflow` (4) |
| 6 | `scripts/check-driver-isolation.py` | 59 | `ferrum-qemu-testing` (25+1), `(ohne Skill)` (12), `ferrum-hardware-bringup` (8), `implement` (0+7), `rust-uefi-qemu-testing` (4) |
| 7 | `scripts/sign-user-elf.py` | 44 | `ferrum-qemu-testing` (0+20), `rust-uefi-qemu-testing` (4+20) |
| 8 | `scripts/md_wrap.py` | 18 | `cover-alpha-png` (0+9), `md-wrap` (6), `gemini-gem-sync` (3) |
| 9 | `scratch/gen_feterm_sketches.py` *(temporär)* | 17 | `research` (17) |
| 10 | `scripts/pack-kernel.py` | 12 | `rust-uefi-qemu-testing` (3+3), `ferrum-hardware-bringup` (0+2) |

## Python-Skript-Aufrufe nach Skill

| Skill | Aktiv | Pflege | Gesamt |
| --- | ---: | ---: | ---: |
| `ferrum-qemu-testing` *(historisch)* | 175 | 39 | 214 |
| `rust-uefi-qemu-testing` *(global)* | 119 | 61 | 180 |
| `ferrum-hardware-bringup` | 103 | 32 | 135 |
| `(ohne Skill)` | 97 | 0 | 97 |
| `research` | 40 | 18 | 58 |
| `ferrum-release-workflow` *(historisch)* | 28 | 11 | 39 |
| `implement` *(historisch)* | 3 | 35 | 38 |
| `ferrum-milestone-closeout` *(historisch)* | 7 | 28 | 35 |
| `ferrum-tech-debt` *(historisch)* | 18 | 9 | 27 |
| `ticket-implementer` *(historisch)* | 16 | 2 | 18 |
| `product-owner` | 7 | 4 | 11 |
| `agy-customizations` *(built-in)* | 11 | 0 | 11 |
| `cover-alpha-png` | 0 | 9 | 9 |
| `hotfix` *(historisch)* | 6 | 1 | 7 |
| `ferrum-milestone-kickoff` *(historisch)* | 6 | 0 | 6 |
| `md-wrap` | 6 | 0 | 6 |
| `backlog-maintain` | 6 | 0 | 6 |
| `gemini-gem-sync` | 3 | 0 | 3 |
| `github-triager-watcher` *(historisch)* | 0 | 2 | 2 |
| `antigravity_guide` *(built-in)* | 2 | 0 | 2 |
