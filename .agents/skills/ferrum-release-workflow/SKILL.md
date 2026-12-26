---
name: ferrum-release-workflow
description: >-
  Use this skill whenever preparing, merging, tagging, or publishing a FerrumOS GitHub release
  (`dev` -> `main` -> `release/vX.Y.Z`), backfilling QEMU screenshots into release descriptions,
  or bumping `dev` to the next version and volume icon color after a release.
---

# FerrumOS Release- & Post-Release-Workflow

Vollständiges Runbook für ein konsistentes FerrumOS-Release auf GitHub inklusive Abschlussbericht, CI-Artefakt-Trigger, QEMU-Screenshot und
anschließender Vorbereitung des nächsten Milestones auf `dev`.

## 1. Abschlussbericht & PR `dev` → `main` erstellen und mergen

1. Falls noch fehlend, Milestone-Abschlussbericht (`docs/milestone-<N>-abschlussbericht.md`) anlegen, in `docs/roadmap.md` verlinken und gezielt
   auf `dev` committen (`git add <pfade>`, kein blindes `git add -A`, damit parallele lokale Änderungen im Working Tree unberührt bleiben).
2. Prüfen, dass `dev` alle Checks (`make check`, `make test`, `make clippy`, `make image-release` inkl. `scripts/check-stack-sizes.py`) besteht.
3. PR erstellen: `gh pr create --base main --head dev --title "Release vX.Y.Z: <Kurzbeschreibung>" ...`
4. **Hinweis bei Merge-Konflikten durch frühere Squash-Merges auf `main`:** Falls `main` einen älteren Squash-Commit trägt und Git Historien-Konflikte
   meldet, nach Rücksprache mit dem User `git fetch origin main && git merge -s ours origin/main --no-edit && git push origin dev` ausführen, damit
   der aktuelle `dev`-Baum verlustfrei in `main` gemergt werden kann.
5. PR in `main` mergen (`gh pr merge <nr> --merge`) und lokalen Stand holen (`git fetch origin main`).

## 2. Pflichtschritt: `release/vX.Y.Z`-Branch pushen (CI-Trigger!)

> **Wichtig:** `.github/workflows/release.yml` triggert auf `push` auf Branches `release/v*`! Ein bloßes `gh release create` auf `main` legt weder den
> Release-Branch an noch baut es die CI-Release-Assets.

```bash
git push origin origin/main:refs/heads/release/vX.Y.Z
```

- **Release-Gates in `release.yml` (ab `v0.6.0`):** Das Workflow-Secret `FERRUM_SIGNING_KEY` muss zu `config/kernel-signing.pub` passen; gebaut wird
  mit `REQUIRE_SIGNED=1`, Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`), `scripts/check-stack-sizes.py` sowie kryptografischer `FRLZ4K v2`-Prüfung aller
  vier Kernels (`a1181`..`a1502`).
- Anschließend prüfen (`gh run list --branch release/vX.Y.Z` / `gh run watch <id> --exit-status`), ob der `Release`-Workflow grün durchgelaufen ist.
- **Hinweis bei späterem Rebuild eines bestehenden `release/vX.Y.Z`-Branches:** `softprops/action-gh-release@v2` behält hochgeladene Assets
  (`ferrum-vX.Y.Z.png`), setzt aber den Release-Body zurück – danach prüfen, ob der Screenshot-Link noch im Body steht, und ggf. über `--notes-file`
  erneut anhängen.

## 3. QEMU-Screenshot erzeugen & in die Release-Beschreibung einbinden

Jedes Release erhält in der Release-Beschreibung einen aktuellen Screenshot der laufenden Version aus QEMU/OVMF:

1. Release-Image bauen (`make image-release`; falls `dev` bereits weiter ist, in einem temporären Worktree
   `git worktree add --detach /tmp/ferrum-rel vX.Y.Z` arbeiten und danach `git worktree remove --force /tmp/ferrum-rel` aufräumen).
2. Auf einer **Kopie** (`/tmp/ferrumos-shot.img`) mit Dual-USB-Topologie in QEMU booten, damit das HUD auch `PCIe / PCI FABRIC` und
   `USB CONTROLLERS & DEVICES` (`MSIX`, `QEMU USB Keyboard` & `Tablet`) zeigt und `target/ferrumos.img` sauber bleibt:
   ```bash
   cp target/ferrumos.img /tmp/ferrumos-shot.img
   qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -m 512M -vga std -display none \
     -device ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d -device qemu-xhci,id=xhci \
     -device usb-kbd,bus=xhci.0,port=1 -device usb-tablet,bus=xhci.0,port=2 \
     -monitor unix:/tmp/qmp.sock,server,nowait \
     -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd \
     -drive format=raw,file=/tmp/ferrumos-shot.img
   ```
   ~8 s bis zum eingerasteten HUD warten, `screendump /tmp/vX.Y.Z.ppm` + `quit` über den Monitor-Socket senden, per
   `magick /tmp/vX.Y.Z.ppm /tmp/ferrum-vX.Y.Z.png` konvertieren und das PNG kurz visuell prüfen.
3. Als Asset hochladen und über `--notes-file` (ohne `$(...)`-Command-Substitution) am Ende der Release-Notes einbetten:
   ```bash
   gh release upload vX.Y.Z /tmp/ferrum-vX.Y.Z.png --clobber
   gh release view vX.Y.Z --json body -q .body > /tmp/vX.Y.Z-notes.md
   printf '\n![ferrum-vX.Y.Z](https://github.com/stefc/ferrum/releases/download/vX.Y.Z/ferrum-vX.Y.Z.png)\n' >> /tmp/vX.Y.Z-notes.md
   gh release edit vX.Y.Z --notes-file /tmp/vX.Y.Z-notes.md
   ```
   Danach temporäre Dateien unter `/tmp/` aufräumen.

## 4. `dev` auf die nächste Version & nächste Icon-Farbe vorbereiten

Zurück auf Branch `dev`:

1. **Versionsnummer erhöhen (`vX.(Y+1).0`):**
   - `Cargo.toml` (`[workspace.package] version = "X.(Y+1).0"`)
   - `Cargo.lock` synchronisieren (`cargo check -p ferrum-common` mit direktem Rust-Nightly-`PATH`), da `Cargo.lock` getrackt wird
   - `scripts/make-usb-img.sh` (`BOOT_LABEL` & `BOOT_LABEL_ASCII`)
   - `scripts/update-usb-efi.sh` (`BOOT_LABEL` & `BOOT_LABEL_ASCII`)
2. **Volume-Icon (`assets/ferrum.png`) auf die nächste Farbe aus `assets/icons.webp` (`01`..`15`) umstellen:**
   - Aktuellen Farbstand per HSL (`magick <img.png> -alpha off -colorspace HSL -format "H=%[fx:round(mean.r*360)]°\n" info:`) gegen den
     Vorgänger-Release und `assets/icons.webp` prüfen, damit der Farbton garantiert **vorwärts** in der Palette wandert (Referenzwerte:
     `v0.4` = `04` Azur `203°`, `v0.5` = `05` Türkis `188°`, `v0.6` = `06` Mintgrün `168°`, `v0.7` = `07` Smaragdgrün `152°`).
   - Farbton unter Erhalt des Alpha-Kanals zuerst auf eine Vorschau-Datei verschieben
     (`magick assets/ferrum.png -modulate 100,100,<hue_faktor> /tmp/ferrum-next.png`), visuell + per HSL gegen Vorgänger und `assets/icons.webp`
     prüfen und erst dann nach `assets/ferrum.png` übernehmen.
3. **Gezielt committen & pushen:** Nur `Cargo.toml`, `Cargo.lock`, `scripts/make-usb-img.sh`, `scripts/update-usb-efi.sh` und `assets/ferrum.png`
   stagen, committen und auf `dev` pushen.
