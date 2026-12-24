---
name: ferrum-release-workflow
description: >-
  Use this skill whenever preparing, merging, tagging, or publishing a FerrumOS GitHub release
  (`dev` -> `main` -> `release/vX.Y.Z`), backfilling QEMU screenshots into release descriptions,
  or bumping `dev` to the next version and volume icon color after a release.
---

# FerrumOS Release- & Post-Release-Workflow

Vollständiges Runbook für ein konsistentes FerrumOS-Release auf GitHub inklusive CI-Artefakt-Trigger, QEMU-Screenshot und anschließender Vorbereitung
des nächsten Milestones auf `dev`.

## 1. PR `dev` → `main` erstellen & mergen

1. Prüfen, dass `dev` sauber ist und alle Checks (`make check`, `make test`, `make clippy`, `make image-release`) grün sind.
2. PR erstellen: `gh pr create --base main --head dev --title "Release vX.Y.Z: <Kurzbeschreibung>" ...`
3. **Hinweis bei Merge-Konflikten durch frühere Squash-Merges auf `main`:** Falls `main` einen älteren Squash-Commit trägt und Git Historien-Konflikte
   meldet, nach Rücksprache mit dem User `git fetch origin main && git merge -s ours origin/main --no-edit && git push origin dev` ausführen, damit
   der aktuelle `dev`-Baum verlustfrei in `main` gemergt werden kann.
4. PR in `main` mergen (`gh pr merge <nr> --merge`) und lokalen Stand holen (`git fetch origin main`).

## 2. Pflichtschritt: `release/vX.Y.Z`-Branch pushen (CI-Trigger!)

> **Wichtig:** `.github/workflows/release.yml` triggert auf `push` auf Branches `release/v*`! Ein bloßes `gh release create` auf `main` legt weder den
> Release-Branch an noch baut es die CI-Release-Assets.

```bash
git push origin origin/main:refs/heads/release/vX.Y.Z
```

Anschließend prüfen (`gh run list --branch release/vX.Y.Z`), ob der `Release`-Workflow angelaufen ist, bzw. das GitHub-Release `FerrumOS vX.Y.Z`
(Tag `vX.Y.Z`, Target `main` bzw. `release/vX.Y.Z`) prüfen/anlegen.

## 3. QEMU-Screenshot erzeugen & in die Release-Beschreibung einbinden

Jedes Release erhält in der Release-Beschreibung einen aktuellen Screenshot der laufenden Version aus QEMU/OVMF:

1. Release-Image bauen (falls `dev` bereits weiter ist, in einem temporären Worktree `git worktree add --detach /tmp/ferrum-rel vX.Y.Z` arbeiten und
   danach `git worktree remove --force /tmp/ferrum-rel` aufräumen).
2. In QEMU (`-machine q35 -enable-kvm -cpu host -m 512M -vga std -display none -monitor unix:/tmp/qmp.sock,server,nowait`) mit `OVMF_CODE.4m.fd`
   booten, ~7 s bis zum eingerasteten HUD warten, `screendump /tmp/vX.Y.Z.ppm` auslösen und per `magick /tmp/vX.Y.Z.ppm /tmp/ferrum-vX.Y.Z.png`
   konvertieren.
3. Als Asset hochladen und am Ende der Release-Notes einbetten:
   ```bash
   gh release upload vX.Y.Z /tmp/ferrum-vX.Y.Z.png --clobber
   gh release edit vX.Y.Z --notes "$(gh release view vX.Y.Z --json body -q .body)

   ![ferrum-vX.Y.Z](https://github.com/stefc/ferrum/releases/download/vX.Y.Z/ferrum-vX.Y.Z.png)"
   ```

## 4. `dev` auf die nächste Version & nächste Icon-Farbe vorbereiten

Zurück auf Branch `dev`:

1. **Versionsnummer erhöhen (`vX.(Y+1).0`):**
   - `Cargo.toml` (`[workspace.package] version = "X.(Y+1).0"`)
   - `scripts/make-usb-img.sh` (`BOOT_LABEL` & `BOOT_LABEL_ASCII`)
   - `scripts/update-usb-efi.sh` (`BOOT_LABEL` & `BOOT_LABEL_ASCII`)
2. **Volume-Icon (`assets/ferrum.png`) auf die nächste Farbe aus `assets/icons.webp` (`01`..`15`) umstellen:**
   - Aktuelle Farbnummer in `git log -n 5 -- assets/ferrum.png` bzw. optisch gegen `assets/icons.webp` prüfen (z. B. `v0.4`/`v0.5` = `04` Azur,
     `v0.6` = `05` Türkis/Cyan, `v0.7` = `06` Mint/Smaragd usw.).
   - Farbton unter Erhalt des Alpha-Kanals per ImageMagick verschieben (`magick assets/ferrum.png -modulate 100,100,<hue_faktor> assets/ferrum.png`).
