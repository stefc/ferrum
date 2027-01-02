---
name: devop
description: >-
  Use this skill whenever preparing, merging, tagging, verifying, or publishing a FerrumOS GitHub
  release (`dev` -> `main` -> `release/vX.Y` with SemVer tag `vX.Y.Z`, hotfixes landing on the
  same `release/vX.Y` branch and tagging `vX.Y.(Z+1)`) via a dedicated `Gemini Helium (Low)`
  subagent, formatting release notes, backfilling QEMU screenshots into release descriptions,
  syncing the final release to the FERRUMOS USB stick, or bumping `dev` to the next version and
  volume icon color after a release.
---

# FerrumOS Release- & Post-Release-Workflow

Vollständiges Runbook für ein konsistentes FerrumOS-Release auf GitHub inklusive Pre-Flight-Checks,
CI-Artefakt-Trigger, Asset-/Signatur-Verifikation, strukturierten Release-Notes, QEMU-Screenshot,
optionalem USB-Stick-Sync und anschließender Vorbereitung des nächsten Milestones auf `dev`.

## Delegation & isolierter Worktree (verbindlich)

Der komplette Release- und Post-Release-Workflow läuft **immer** in einem Subagenten mit dem Modell
**`Gemini Helium (Low)`** innerhalb eines eigenen Git-Worktrees **`.worktrees/release`**, nie direkt im
Haupt-Checkout (`<orig>`):

1. Subagent per `invoke_subagent` starten (`TypeName: "self"`, `Model: "Gemini Helium (Low)"`).
2. **Worktree `.worktrees/release` vorbereiten:**
   - Vorab `git fetch origin dev main` (`BypassSandbox: true`).
   - Existiert `<orig>/.worktrees/release` noch nicht:
     `git worktree add --detach <orig>/.worktrees/release origin/dev`
   - Existiert `<orig>/.worktrees/release` bereits: prüfen, dass keine uncommitteten Änderungen vorliegen,
     und auf `origin/dev` (bzw. für `release/vX.Y` auf `origin/main`) umschalten.
   - Alle Release-Schritte (`release/vX.Y`-Push, Asset-/Signatur-Prüfung, QEMU-Screenshot, Release-Notes,
     optionaler USB-Sync und Post-Release-Bump-PR/Commit für `dev`) laufen strikt in `.worktrees/release`,
     ohne `<orig>` anzutasten. Nach Abschluss `.worktrees/release` sauber belassen oder auf Wunsch per
     `git worktree remove <orig>/.worktrees/release` entfernen.
3. Der Subagent meldet Release-URL, Tag `vX.Y.Z`, Verifikationsergebnisse und Bump-Status per `send_message`
   zurück.

## Tool-Priorität (MCP-Server `github` zuerst)

1. **Primär MCP-Server `github`:** Nutze für alle unterstützten GitHub-Operationen (PR `dev` → `main`
   erstellen/mergen, Releases lesen/erstellen/bearbeiten, Release-Notes aktualisieren, Workflow-Runs/Checks
   abfragen) zuerst die Tools des verbundenen MCP-Servers `github` (kein `BypassSandbox` erforderlich).
2. **Fallback `gh` CLI:** Nur für Operationen, die der `github`-MCP-Server nicht anbietet (z. B.
   Binär-Upload `gh release upload`, lokaler Asset-Download `gh release download` oder Streaming via
   `gh run watch`), sowie für schreibende `git`-Befehle (`git push`, `git tag`) auf die CLI mit
   `BypassSandbox: true` zurückfallen.

## 0. Pre-Flight-Checks & Übergang aus `qa` (Milestone-Closeout)

Vor dem Start des Releases auf `dev` sicherstellen:

1. **Milestone-Abschluss vollständig:** Der Skill `qa` (Teil B: Milestone-Closeout, ehem.
   `ferrum-milestone-closeout`) ist durchlaufen
   (`docs/report/milestone-<N>-abschlussbericht.md` vorhanden, `docs/roadmap.md` aktualisiert, alle Gates
   `make check`, `make test`, `make clippy`, `make image-release` inkl. `scripts/check-stack-sizes.py`
   und `make isa-check ISA_CHECK_ARGS=--require-all` bzw. MCP `elf_isa_and_irq_audit` grün) **und** der
   GitHub-Actions-`CI`-Lauf auf `dev` ist für den aktuellen Stand nachweislich grün (`success`).
2. **Sauberer Git-Stand:** `git status` auf `dev` prüfen – keine uncommitteten Release-Dateien,
   keine Build-Artefakte oder lokalen Benutzerpfade. Falls parallele lokale Änderungen im Working Tree
   liegen, niemals blind `git add -A` verwenden, sondern ausschließlich gezielt stagen (`git add <pfade>`).
3. **Versions- & Signing-Konsistenz:**
   - `Cargo.toml` (`[workspace.package] version`) sowie `BOOT_LABEL` / `BOOT_LABEL_ASCII` in
     `scripts/make-usb-img.sh` und `scripts/update-usb-efi.sh` zeigen bereits auf `X.Y.Z`.
   - `config/kernel-signing.pub` ist unverändert bzw. passt zum GitHub-Actions-Secret `FERRUM_SIGNING_KEY`.
4. **`release.yml`-Artefakt- & SemVer-Audit (Pflicht vor PR `dev` → `main`!):**
   - Prüfe `.github/workflows/release.yml` gezielt auf Vollständigkeit gegenüber neuen Artefakt-Klassen
     des abgeschlossenen Milestones: alle Build-Targets (`make release`, `make kernels-release`,
     `make userutils-release`, `make drivers-release`, `make isa-check ISA_CHECK_ARGS=--require-all`), alle
     Parameter an `scripts/make-usb-img.sh`
     (inkl. `target/drivers`), vollständige Signaturprüfung über
     `python3 scripts/verify-ferrum.py --pubkey config/kernel-signing.pub "${EFI_OUT}" "${IMG_OUT}"` sowie
     SemVer-`TAG="v${PKG_VER}"` und `BOOT_LABEL` aus `Cargo.toml` (zwingend für zweistellige
     `release/vX.Y`-Branches!). Fehlende Einträge zuerst auf `dev` korrigieren, bevor `dev` nach `main`
     gemergt wird.

## 1. PR `dev` → `main` erstellen und mergen

1. Falls noch fehlend, letzte Abschlussbericht-/Roadmap-Änderungen gezielt auf `dev` committen und pushen.
2. PR erstellen:
   ```bash
   gh pr create --base main --head dev --title "Release vX.Y.Z: <Kurzbeschreibung>" ...
   ```
3. **Hinweis bei Merge-Konflikten durch frühere Squash-Merges auf `main`:** Falls `main` einen älteren
   Squash-Commit trägt und Git Historien-Konflikte meldet, nach Rücksprache mit dem User
   `git fetch origin main && git merge -s ours origin/main --no-edit && git push origin dev` ausführen,
   damit der aktuelle `dev`-Baum verlustfrei in `main` gemergt werden kann.
   - **Schutz vor parallelen lokalen Commits/Änderungen:** Vor `git merge -s ours` unbedingt
     `git log --oneline origin/dev..HEAD` und `git status --short` prüfen. Liegen auf lokalem `dev`
     bereits parallele Folge-Milestone-Commits oder gestagte Dateien (die **nicht** ins Release
     gehören), **nicht** direkt lokal mergen, sondern einen sauberen Release-Merge-Commit ohne
     Index-/Working-Tree-Einfluss erzeugen und direkt nach `origin/dev` pushen:
     ```bash
     MERGE_SHA=$(git commit-tree <release-sha>^{tree} -p <origin-dev-sha> -p <origin-main-sha> -m "Merge remote-tracking branch 'origin/main' into dev")
     git push origin "${MERGE_SHA}:refs/heads/dev"
     ```
     *(Danach den lokalen unpushten Merge-Commit ggf. mit `git reset --soft <lokaler-folgestand>`
     zurücknehmen, ohne fremde Commits zu überschreiben.)*
4. PR in `main` mergen (`gh pr merge <nr> --merge`) und lokalen Stand holen (`git fetch origin main`).

## 2. Pflichtschritt: Zweistelligen `release/vX.Y`-Branch pushen (CI-Trigger & SemVer-Tag `vX.Y.Z`!)

> **Release-Branch-Konvention (ab `v0.11+` / künftigen Releases):**
> - Der Release-Branch trägt **nur zwei Versionsstellen**: **`release/vX.Y`** (z. B. `release/v0.11`,
>   `release/v0.12`) — **kein** Patch-Suffix wie `release/v0.11.0`.
> - **Hotfixes** (`hotfix/vX.Y.(Z+1)-<slug>`, vgl. Skill `hotfix`) landen direkt in **demselben**
>   Branch `release/vX.Y`.
> - Die **reale SemVer-Version** wird ausschließlich per **Git-Tag** markiert: **`vX.Y.0`**, nach dem
>   ersten Hotfix **`vX.Y.1`**, danach **`vX.Y.2`** usw. (abgeleitet aus `Cargo.toml`
>   `[workspace.package] version`!).
> - **Wichtig:** `.github/workflows/release.yml` triggert auf `push` auf Branches `release/v*`! Ein
>   bloßes `gh release create` auf `main` legt weder den Release-Branch an noch baut es die
>   CI-Release-Assets. *(Hinweis für `.github/workflows/release.yml`: Vor dem ersten
>   zweistelligen `release/vX.Y`-Push sicherstellen, dass `TAG` und `BOOT_LABEL` im Workflow aus
>   `Cargo.toml` `[workspace.package] version` statt aus `${GITHUB_REF_NAME#release/}` gelesen
>   werden — sonst würde das Tag nur `vX.Y` statt `vX.Y.Z` heißen!)*

```bash
git push origin origin/main:refs/heads/release/vX.Y
```

- **Release-Gates in `release.yml` (ab `v0.6.0`):** Das Workflow-Secret `FERRUM_SIGNING_KEY` muss zu
  `config/kernel-signing.pub` passen; gebaut wird mit `REQUIRE_SIGNED=1`, Dual-EFI (`BOOTX64.EFI` +
  `BOOTIA32.EFI`), `scripts/check-stack-sizes.py`, `make isa-check ISA_CHECK_ARGS=--require-all`
  (`tools/ferrum-build-elf` `check-isa-gates`) sowie kryptografischer `FRLZ4K v2`-Prüfung aller
  vier Kernels (`a1181`..`a1502`).
- Workflow überwachen (`gh run list --branch release/vX.Y` / `gh run watch <id> --exit-status`), bis der
  `Release`-Workflow grün durchgelaufen ist und Tag **`vX.Y.Z`** erzeugt hat.
- **Hinweis bei Hotfix-Builds / späterem Rebuild auf `release/vX.Y`:** Jedes Patch-Release erhöht
  zuvor `Cargo.toml` (`version = "X.Y.(Z+1)"`) und bekommt sein eigenes Tag `vX.Y.(Z+1)`; wird
  ein bestehendes Tag erneut gebaut, behält `softprops/action-gh-release@v2` hochgeladene Assets
  (`ferrum-vX.Y.Z.png`), setzt aber den Release-Body zurück – danach prüfen, ob Release-Notes und
  Screenshot-Link noch im Body stehen, und ggf. über `--notes-file` erneut setzen.
- **Historische Bestands-Branches:** Ältere dreistellige Branches (`release/v0.1.0`..`release/v0.11.0`)
  bleiben aus Historiengründen unverändert; alle neuen Releases und künftigen Hotfix-Linien nutzen
  `release/vX.Y`.

## 3. Release-Asset- & Tag-Verifikation

Nach erfolgreichem CI-Lauf das erzeugte GitHub-Release und seine Artefakte stichprobenartig gegenprüfen:

1. **Tag & Release-Metadaten prüfen:**
   ```bash
   git fetch origin tag vX.Y.Z
   gh release view vX.Y.Z --json tagName,targetCommitish,assets
   ```
   *(Hinweis: kein `git fetch --tags origin`, da das historische lokale `v0.1.0`-Tag abweichen kann und den
   Exit-Code `1` auslöst.)*
   Sicherstellen, dass Tag `vX.Y.Z` auf den gemergten `main`-Commit zeigt und alle erwarteten Assets
   (Image/Archive, Checksums) vorhanden sind.
2. **Signierte Artefakte & Checksums prüfen:**
   - Release-Assets in ein temporäres Verzeichnis `/tmp/ferrum-rel-verify` laden
     (`gh release download vX.Y.Z --dir /tmp/ferrum-rel-verify`).
   - Checksums prüfen: `sha256sum -c SHA256SUMS.txt`.
   - Die gepackten Kernel ohne `sudo`/Loop-Mount direkt per `mcopy` (Partition-Offset `1048576`)
     extrahieren und auf das `FRLZ4K\0\x02`-Header-Format (Ed25519-signiert) prüfen:
     ```bash
     mcopy -i ferrumos.img@@1048576 ::/EFI/BOOT/kernel.a1181 ::/EFI/BOOT/kernel.a1278 ::/EFI/BOOT/kernel.a1425 ::/EFI/BOOT/kernel.a1502 .
     mdir -i ferrumos.img@@1048576 ::/EFI/FERRUM
     ```
   - Zusätzlich prüfen, dass alle 8 Ed25519-signierten Ring-3-Utilities (`coreutils.elf`..`hudutils.elf`)
     unter `::/EFI/FERRUM/` sowie alle 4 signierten Ring-3-Treiber-ELFs
     (`audio-drv.elf`, `storage-drv.elf`, `usb-drv.elf`, `vfs-server.elf`) unter `::/EFI/FERRUM/DRV/`
     enthalten sind — am schnellsten über die komplette End-to-End-Prüfung:
     ```bash
     python3 scripts/verify-ferrum.py --sha256sums SHA256SUMS.txt --pubkey config/kernel-signing.pub ferrum-boot.efi ferrumos.img
     ```
   - Temporäres Verzeichnis `/tmp/ferrum-rel-verify` anschließend wieder entfernen.
   - Versionsprüfung in `BOOTX64.EFI`: Eingebettet ist `vX.Y.<commits>+<short_hash>` (nicht bloß
     `X.Y.0` wie in `FERRUM.TXT`) — gegen `b"X.Y."` / `b"<short_hash>"` und Byte-Gleichheit mit
     `ferrum-boot.efi` prüfen.
   - Hinweis: `gh`, `git push`, `lsblk` (udev-Labels) und `udisksctl` benötigen in der CLI-Sandbox
     `BypassSandbox: true`.

## 4. QEMU-Screenshot erzeugen & strukturierte Release-Notes pflegen

Jedes Release erhält strukturierte Release-Notes und einen aktuellen Screenshot der laufenden Version aus
QEMU/OVMF:

1. Bevorzugt direkt eine Kopie des in Schritt 3 heruntergeladenen, Ed25519-signierten Release-`ferrumos.img`
   (`/tmp/ferrum-rel-verify/ferrumos.img` → `/tmp/ferrumos-shot.img`) nutzen — das spart einen lokalen
   Release-Rebuild/Worktree und zeigt garantiert exakt den finalen Release-Commit-Hash im HUD. (Nur falls
   das Image noch nicht vorliegt: `make image-release` bzw. temporärer Worktree
   `git worktree add --detach /tmp/ferrum-rel vX.Y.Z`.)
2. Auf einer **Kopie** (`/tmp/ferrumos-shot.img`) mit Dual-USB-Topologie in QEMU booten, damit das HUD auch
   `PCIe / PCI FABRIC` und `USB CONTROLLERS & DEVICES` (`MSIX`, `QEMU USB Keyboard` & `Tablet`) zeigt und
   `target/ferrumos.img` sauber bleibt:
   ```bash
   cp target/ferrumos.img /tmp/ferrumos-shot.img
   qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -m 512M -vga std -display none \
     -device ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d -device qemu-xhci,id=xhci \
     -device usb-kbd,bus=xhci.0,port=1 -device usb-tablet,bus=xhci.0,port=2 \
     -monitor unix:/tmp/qmp.sock,server,nowait \
     -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd \
     -drive format=raw,file=/tmp/ferrumos-shot.img
   ```
   ~8 s bis zum eingerasteten HUD warten, `screendump /tmp/vX.Y.Z.ppm` + `quit` über den Monitor-Socket
   senden, per `magick /tmp/vX.Y.Z.ppm /tmp/ferrum-vX.Y.Z.png` konvertieren und das PNG kurz visuell prüfen.
3. **Release-Notes-Checkliste (`/tmp/vX.Y.Z-notes.md`):**
   - **Highlights:** 3–6 knappe Bulletpoints zu den neuen Funktionen des Milestones + Link auf
     `docs/report/milestone-<N>-abschlussbericht.md`.
   - **Hardware-Status-Tabelle:** Ehrliche Übersicht für `QEMU/OVMF`, `A1181`, `A1278`, `A1425`, `A1502`
     (verifiziert vs. offen).
   - **Bekannte Einschränkungen / Hinweise:** Offene Follow-ups, Speicher-Sicherheitsregel oder bekannte
     Quirks.
   - **Screenshot am Ende einbetten:**
     `![ferrum-vX.Y.Z](https://github.com/stefc/ferrum/releases/download/vX.Y.Z/ferrum-vX.Y.Z.png)`
4. Screenshot hochladen und Notes über `--notes-file` (ohne `$(...)`-Command-Substitution) setzen:
   ```bash
   gh release upload vX.Y.Z /tmp/ferrum-vX.Y.Z.png --clobber
   gh release edit vX.Y.Z --notes-file /tmp/vX.Y.Z-notes.md
   ```
   Danach temporäre Dateien unter `/tmp/` aufräumen.

## 5. Post-Release USB-Stick-Sync (`FERRUMOS`, falls Stick angeschlossen)

Wenn der `FERRUMOS`-USB-Stick für Hardware-Tests eingesteckt ist, den finalen Release-Stand synchronisieren:

1. **Sicherheitscheck:** Ausschließlich auf `TRAN=usb`, `FSTYPE=vfat`, `LABEL=FERRUMOS` mit vorhandener
   `FERRUM.TXT` schreiben (in Agent-Sessions `udisksctl mount -b /dev/sdX1` statt `sudo` verwenden).
2. **Alle Bootpfade aktualisieren und per `cmp -s` verifizieren:**
   - `EFI/BOOT/BOOTX64.EFI` + `EFI/BOOT/BOOTIA32.EFI`
   - **`System/Library/CoreServices/boot.efi`** (+ `.disk_label*`), sofern vorhanden (Apple EFI bootet
     diesen blessed Pfad vorrangig vor `EFI/BOOT/BOOTX64.EFI`!)
   - Alle `EFI/BOOT/kernel.a1181`..`kernel.a1502`, **`EFI/FERRUM/*.elf`** (8 signierte Ring-3-Utilities),
     **`EFI/FERRUM/DRV/*.elf`** (4 signierte Ring-3-Treiber-ELFs), `.disk_label*`, `FERRUM.TXT`,
     `.VolumeIcon.icns`
   - Vorzugsweise direkt die aus dem verifizierten, Ed25519-signierten Release-`ferrumos.img@@1048576`
     per `mcopy` nach `/tmp/ferrum-rel-stage` extrahierten Dateien (nicht den lokalen Dev-Build)
     synchronisieren, inkl. `.disk_label*` (`+h`) auch unter `System/Library/CoreServices/`, sofern vorhanden.
3. Direkt auf dem gemounteten Stick per
   `python3 scripts/verify-ferrum.py --pubkey config/kernel-signing.pub <mount>`
   gegenprüfen, `sync` ausführen und per `udisksctl unmount -b /dev/sdX1` sauber aushängen.

## 6. `dev` auf die nächste Version & nächste Icon-Farbe vorbereiten

Zurück auf Branch `dev`:

1. **Versionsnummer erhöhen (`vX.(Y+1).0`):**
   - `Cargo.toml` (`[workspace.package] version = "X.(Y+1).0"`)
   - `Cargo.lock` synchronisieren (`cargo check -p ferrum-common` mit direktem Rust-Nightly-`PATH`), da
     `Cargo.lock` getrackt wird
   - `scripts/make-usb-img.sh` (`BOOT_LABEL` & `BOOT_LABEL_ASCII`)
   - `scripts/update-usb-efi.sh` (`BOOT_LABEL` & `BOOT_LABEL_ASCII`)
2. **Volume-Icon (`assets/ferrum.png`) auf die nächste Farbe aus `assets/icons.webp` (`01`..`15`) umstellen:**
   - Aktuellen Farbstand per HSL
     (`magick <img.png> -alpha off -colorspace HSL -format "H=%[fx:round(mean.r*360)]°\n" info:`)
     gegen den Vorgänger-Release und `assets/icons.webp` prüfen, damit der Farbton garantiert **vorwärts**
     in der Palette wandert (Referenzwerte: `v0.4` = `04` Azur `203°`, `v0.5` = `05` Türkis `188°`,
     `v0.6` = `06` Mintgrün `168°`, `v0.7` = `07` Smaragdgrün `152°`, `v0.8` = `08` Grün `136°`,
     `v0.9` = `09` `120°`, `v0.10` = `10` `104°`, `v0.11` = `11` `89°`, `v0.12` = `12` `73°`,
     `v0.13` = `13` Goldgelb `57°`; Schritt `-modulate 100,100,91.1` ≈ `-16°`).
   - Im `magick`-Format-String keine `% `-Sequenzen verwenden; exakt `"H=%[fx:round(mean.r*360)]°\n"` nutzen.
   - Farbton unter Erhalt des Alpha-Kanals zuerst auf eine Vorschau-Datei verschieben
     (`magick assets/ferrum.png -modulate 100,100,<hue_faktor> /tmp/ferrum-next.png`), visuell + per HSL
     gegen Vorgänger und `assets/icons.webp` prüfen und erst dann nach `assets/ferrum.png` übernehmen.
3. **Gezielt committen & pushen:** Nur `Cargo.toml`, `Cargo.lock`, `scripts/make-usb-img.sh`,
   `scripts/update-usb-efi.sh` und `assets/ferrum.png` stagen, committen und auf `dev` pushen. Dabei
   `git add`, `git commit` und `git push` als **getrennte, prefix-matchbare Befehle** (ohne `&&`-Kette)
   ausführen, damit Auto-Approval greift und kein Permission-Timeout entsteht.
   - Bei parallelen lokalen Commits/Edits auf `dev` den 5-Datei-Bump in einem losgelösten Worktree
     (`git worktree add --detach /tmp/ferrum-bump origin/dev`) committen, direkt nach `origin/dev`
     pushen und das Worktree danach mit `git worktree remove --force /tmp/ferrum-bump` aufräumen.
