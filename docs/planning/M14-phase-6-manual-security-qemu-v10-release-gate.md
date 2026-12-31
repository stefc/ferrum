# Milestone M14 – Phase 6: Benutzerhandbuch (`[UX-11]` `#17`), `FGF`-Tests (`[TD-45]` `#80`), `16/16+`-QEMU-Matrix & `v1.0`-Endabnahme

## 1. Zielsetzung

Vollendet Milestone M14 für das stabile Release **`v1.0`**: Erstellt das vollständige deutsche
Benutzerhandbuch unter `docs/manual/` (`[UX-11]` [#17](https://github.com/stefc/ferrum/issues/17)), ergänzt
Python-Unit-Tests für den `FGF`-Generator samt automatisiertem `FGF`-`CRC-32`-Negativtest in QEMU (`[TD-45]`
[#80](https://github.com/stefc/ferrum/issues/80)), baut die QEMU-Smoke-Matrix auf alle M14-Workflows und
Security-Negativtests (`16/16+`) aus, verifiziert sämtliche Stack-, Isolations-, ISA- und Signatur-Gates und
dokumentiert die strukturierte 4-MacBook-Hardware-Endabnahme (`A1181`, `A1278`, `A1425`, `A1502`).

## 2. Betroffene Dokumentation, Tests & Skripte

- **Benutzerhandbuch `docs/manual/` (NEU, `[UX-11]` `#17`) & `README.md`:**
  - `docs/manual/README.md`: Inhaltsverzeichnis, Systemüberblick, Bauen (`make esp-release`,
    `make image-release`),
    Booten (QEMU/OVMF & MacBook `Alt`-Startup-Manager), modellspezifische Hardware-Hinweise (`A1181`–`A1502`,
    `VT-d`, `WPROT`, `Cmd+Space` `DE <-> US`) und Querverweis auf
    [`docs/arch/filesystem-hierarchy.md`](../arch/filesystem-hierarchy.md).
  - `docs/manual/shell-commands.md`: Vollständige, direkt gegen alle `crates/*/applets.txt` (inkl. `echo`,
    `gpt`, `mkfs.exfat` und USB-exklusivem `install`) und Ring-0-Builtins (`run`, `watch`, `trap`, Pipes,
    `>`/`>>`) abgeglichene Befehlsreferenz — gruppiert nach Domäne mit Parametern, Beispielen und
    Capability-Hinweisen (ohne lokale Benutzerpfade!).
  - `docs/manual/shortcuts-and-vim.md`: Vollständige Referenz aller Tastenkombinationen (Kompass-Sessions
    `Cmd+E/S/D/X/W/R/Z/C`, `Cmd+Space`, `Fn+↑/↓`, `Shift+↑/↓`, `Ctrl+R`, `Tab`-Completion, `:vsplit`) sowie
    aller `:vim`-Normal-Mode- und Befehlszeilen-Kommandos (abgeglichen gegen `keymap.rs`, `ldisc.rs`,
    `vim_cmd.rs`).
  - `docs/manual/ssd-installation.md`: Schritt-für-Schritt-Anleitung für die sichere SSD-Vorbereitung und
    Installation (`gpt -p`/`-n`/`-v` → `mkfs.exfat -L FerrumOS` → `install <disk>`), klare `WPROT`- und
    Backup-Hinweise für macOS-Dual-Boot-Systeme.
- **`[TD-45]` (`#80`) – Python-Unit-Tests für `scripts/build-fgf-fonts.py` & `FGF`-`CRC-32`-Negativtest:**
  - Neue Test-Suite (z. B. `scripts/test_build_fgf_fonts.py` über Python-Standardbibliothek `unittest`,
    integriert in `make test` bzw. `.github/workflows/ci.yml`): prüft deterministische Bit-Reproduzierbarkeit,
    `Tier 0/1`- vs. `Tier 2/3`-Closure, Subr-/Composite-Referenzen, `EXT_METRICS`/`EXT_HINT`/`EXT_KERN_LIGA`
    und fehlerhafte Eingaben (ungültige Opcodes, Überlauf, kaputte `CRC-32`).
- **Automatisierte Security-Negativtests & `16/16+`-QEMU-Smoke-Matrix (`scripts/smoke-test-qemu.py`):**
  - Bestehende `13/13`-Profile bleiben vollständig grün (`a1278` `-m 5G -smp 2` High-RAM,
    `-smp 4,cores=2,threads=2` HT-SMP, `a1502` NVMe `512 B`/`4Kn`, `a1502_vtd` `intel-iommu`, `a1181`
    `core2duo` TCG + `OHCI`, `a1278_drvkill`, `a1278_elf_tamper` `[TD-27]`) inkl. Prüfung der
    `*-kernel.log`-Persistenz (`[UX-12]`).
  - **Neu Profil 14 (`a1278_gpt_mkfs`):** Automatisierter Roundtrip auf separatem Test-Image
    (`/tmp/ferrum-gpt-test.raw`) mit `gpt -p`, `gpt -n`, `gpt -v`, negativem `gpt -d 2` (auf `Apple-APFS` →
    `WPROT`-Ablehnung!), negativem `mkfs.exfat` auf `EFI-SYS`/`Apple-APFS` (→ `WPROT`-Ablehnung!), positivem
    `mkfs.exfat -L FerrumOS`, Mount + Skeleton-Check sowie anschließender Host-Prüfung mit `sgdisk -v` und
    `fsck.exfat -n`.
  - **Neu Profil 15 (`a1278_install_ssd`):** Dual-Drive-QEMU-Roundtrip (USB-Stick mit `install.elf` +
    Dual-Boot-Test-SSD mit fremdem `BOOTX64.EFI` & `Apple-APFS`-Dummy) →
    `install ahci0 --yes-confirm-disk=ahci0` → zweiter QEMU-Start **ohne USB-Stick** direkt von Ziel-SSD →
    Verifikation von `/`, `/boot/efi/EFI/FerrumOS/`, `BOOTX64.EFI.bak`, byte-identischem `Apple-APFS` und
    fehlendem `install.elf`.
  - **Neu Profil 16 (`a1278_fgf_crc_tamper`, `[TD-45]` `#80`):** 1-Bit-Manipulation in `jetbrains-mono.fgf`
    im temporären Image → verifiziert deterministische `CRC-32`-Ablehnung, `[FGF-ERR]`-Meldung und
    unterbrechungsfreien Fallback auf `boot.fgf` ohne Kernel-Panic.
  - **Shell-Stresstest-Sektion:** `> 150` Dateien, lange `cat`-/`echo`-Ausgaben, `mkdir -p`, `cp -r`,
    `rm -rf` im laufenden QEMU-Smoke-Test.
- **Release-`v1.0`-Hardware-Abnahme-Checkliste (`A1181`, `A1278`, `A1425`, `A1502`):**
  - Deckt für alle 4 physischen MacBooks ab: USB-Boot (`BOOTX64.EFI` + `boot.efi`), `boot.fgf` +
    `jetbrains-mono.fgf` (`[TD-43]` M13-Gegentest), `FeTerm` `120 Hz`, `Cmd+Space`, `bootchart` (insb.
    `A1502` `Block-Storage < 200 ms` `[PERF-08]`), `ipcbench`, `drvkill`, `gpt -p`/`-v` (rein lesend auf
    interner SSD!), `mkfs.exfat` ausschließlich auf separater Testpartition/Test-USB sowie
    `reboot`/`poweroff`.

## 3. Pflicht-Abnahme-Gates für Milestone M14 / Release `v1.0`

1. `cargo fmt --all -- --check`
2. `make check`
3. `make test` (inkl. aller neuen Host-Unit-Tests für `echo`, `fsutils`, `gpt_write`, `exfat/format`,
   `install-fs`, `hal-nvram`, `nvme` `[PERF-08]` und `wprot`)
4. `make clippy` (`0` Warnungen, inkl. `cargo clippy -p ferrum-kernel --lib -- -D warnings`)
5. `make image-release` inkl.:
   - `python3 scripts/check-stack-sizes.py` (`<= 2.048 B`/Fn, `kernel_main <= 1.536 B`)
   - `python3 scripts/check-driver-isolation.py --strict` (`total_ring0_hal_symbols == 0`)
   - `python3 scripts/check-isa-gates.py` (`0` verbotene Opcodes in allen Binaries inkl. `install.elf`)
   - `python3 scripts/verify-ferrum.py --allow-unsigned-dev --pubkey target/dev-keys/user-signing.pub target/ferrumos.img`
6. `python3 scripts/test_build_fgf_fonts.py` (`[TD-45]` PASS) &
   `python3 scripts/smoke-test-qemu.py --image target/ferrumos.img` → **`16/16+ PASS`** (inkl. `sgdisk -v`,
   `fsck.exfat -n` & `a1278_fgf_crc_tamper`)
7. `python3 scripts/wrap-markdown.py -w 110 --check docs/manual/*.md docs/arch/filesystem-hierarchy.md docs/planning/M14*.md`
8. **Ehrlicher Hardware-Status:** Alle auf echter MacBook-Hardware (`A1181`–`A1502`) geprüften und noch
   offenen Punkte werden im M14-Abschlussbericht getrennt und transparent ausgewiesen.
