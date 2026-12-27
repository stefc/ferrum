# ϜerrumΩΣ – Abschlussbericht Milestone 9 (`v0.9.0`)

**Datum:** 27. Dezember 2026
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) + 4× LZ4-gepackte ELF64-Kernel `kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502` (`--release`; Dev/CI `FRLZ4K v1` unsigniert, Release `FRLZ4K v2` mit Ed25519-Signatur)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, unverändert ohne ABI-Bruch; `0 Bytes` FS-/Storage-/USB-Code im Bootloader)
**Status Milestone M9:** **Erreicht (`v0.9.0`, in QEMU/OVMF verifiziert; abschließender echter MacBook-Hardware-Test des finalen Standes offen)** (`ferrum-hal-fs`: `FAT32 Read-Only` + `exFAT Read/Write` per Default `rw`, Auto-Mount `/boot/efi` & `/mnt/data`, Dateisystem-Shell `cd`/`pwd`/`ls`/`cat`/`mount`/`umount`/`df`/`stat`/`mkdir`/`write`/`touch`/`rm`/`rmdir`, Scrollback & `Tab`-Completion, `OHCI`-Bulk & Hotplug-Cleanup, `VFS`→Storage-`FLUSH`, sowie reines ANSI-TTY mit 8 Kompass-Sessions, nautischer Windrose, Fullscreen-Crossfade, gekoppelten Magnet-Transitions, Kupfer-Header/-Footer & `Fn+↑/↓`→`PgUp`/`PgDn`)

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

Milestone 9 wurde entlang des Sechs-Phasen-Plans (vgl. [`docs/planning/M9.md`](planning/M9.md)) plus der nachträglich angefragten TTY-/HUD-Erweiterungen (vgl. [`docs/tty-sessions-plan.md`](tty-sessions-plan.md)) und `exFAT`-Default-`rw`-Umstellung umgesetzt und in QEMU/OVMF verifiziert:

| Testprofil / Gerät | Topologie & Schwerpunkt | Ergebnis |
| --- | --- | --- |
| **QEMU / OVMF-KVM (FAT32 + `exFAT` USB-Stick)** | `q35`, `qemu-xhci`, `usb-kbd`, `usb-storage` (`removable=on`, GPT: `p1` `FAT32` `FERRUMOS` `62 MiB` + `p2` `exFAT` `FERRUM-DATA` `32 MiB`) | **OK** – `/boot/efi` (`ro`) & `/mnt/data` (`rw` per Default) automatisch gemountet, `write /mnt/data/rw_test.txt hello-m9-rw`, `cat`, `umount`, `fsck.exfat -n` meldet `clean. directories 1, files 1` |
| **QEMU / OVMF-KVM (TTY / HUD / Fullscreen)** | `q35`, `qemu-xhci`, `usb-kbd`, Screenshots `v2_1`–`v2_8` & `v3_1`–`v3_6` | **OK** – `lsblk` mit Box-Zeichen `└─p1`, `PgUp` (`[-21L]`), gekoppelte `N↔S`-Magnet-Transition, `:q` restauriert vorherige Session, leerer Desktop ohne dunkles Oval, `:reboot`, Kupfer-Header & -Footer ohne Trennlinien, nicht pulsierende nautische Windrose unten rechts ohne Label/`HDA:0`, korrigierter Fullscreen-Cursor, Zero-Gap-Fullscreen-Crossfade, `[TAG]`-Farbcodes nur in Nord-TTY |
| **Host-Unit-Tests (`make test`)** | Alle Workspace-Crates & Feature-Kombinationen inkl. echter `mkfs.vfat`- & `mkfs.exfat`-Images | **OK** – `ferrum-hal-fs` (`12/12`), `ferrum-hal-storage` (`15/15`), `ferrum-hal-usb` (`30/30`), `ferrum-hal-gpu` (`18/18`), `ferrum-kernel --lib` (`69/69` `target-a1278`, `66/66` `a1181`/`a1425`/`a1502`) |
| **MacBook `A1181`** (`MacBook5,2`) | Echter Hardware-Test finaler `v0.9.0`-Stand (inkl. `OHCI`-Bulk `/boot/efi`, `exFAT` `rw` auf `sda2`, `Fn+↑/↓`) | **Offen** – auf echter Hardware noch ausstehend |
| **MacBook Pro `A1278`** (`MacBookPro9,2`) | Echter Hardware-Test finaler `v0.9.0`-Stand (inkl. `exFAT` `rw` Default, `Fn+↑/↓`, `:reboot`) | **Offen** – auf echter Hardware noch ausstehend *(vorheriger USB-Stand ohne Batch 3 `exFAT`-Default-`rw` wurde getestet)* |
| **MacBook Pro `A1425` / `A1502`** (Retina `2560×1600`) | Echter Hardware-Test (Retina-Cursor, Kupfer-Header/-Footer-Performance, `sprite_prev_buf` `~15,6 MiB`, Fullscreen-Crossfade, `exFAT` `rw`) | **Offen** – auf echter Hardware noch ausstehend |

---

## 2. Erreichte Ergebnisse in Milestone 9 (`v0.9.0`)

### 2.1 Phase 1 – Modul-Konsolidierung, Storage-`FLUSH` & `OHCI`-Bulk (`[TD-03]`, `[TD-06]`, `[TD-07]`, `[TD-09]`)
- `crates/kernel/src/drivers/storage.rs` (`1.175 LOC`) in [`crates/kernel/src/drivers/storage/`](../crates/kernel/src/drivers/storage) aufgeteilt (`mod.rs`, `ahci_bind.rs`, `nvme_bind.rs`, `usb_bot_bind.rs`, `registry.rs`).
- Tote Sprint-1-Stubs in `fs/` und `shell/` beseitigt und `graphics/shell_cmd.rs` nach [`crates/kernel/src/shell/diag_cmds.rs`](../crates/kernel/src/shell/diag_cmds.rs) verschoben.
- **`OHCI`-Bulk-Transport (`[TD-06]`):** [`crates/hal-usb/src/ohci.rs`](../crates/hal-usb/src/ohci.rs) (`+364 LOC`) plus `detach_usb_bot_disks` und `vfs.unmount_disk_ids` für sauberes Hotplug-Cleanup.
- **Storage-`FLUSH` (`[TD-07]` teilweise):** Durchgängige `VFS`→Storage-`FLUSH`-Kette (`NVM FLUSH`, `AHCI FLUSH CACHE EXT`, `SCSI SYNCHRONIZE CACHE(10)`) bei `umount`, `reboot` und `poweroff` (`ACPI S5`).

### 2.2 Phase 2 & 3 – `#![no_std]`-Crate `ferrum-hal-fs` (`FAT32 RO` + `exFAT R/W`)
- Neues, zyklusfreies Crate [`crates/hal-fs`](../crates/hal-fs) (`0 B` in `ferrum-boot`) mit `PartitionSlice`, Heap-basiertem `SectorCache` (`512 B` & `4096 B` `4Kn`), `FAT32 Read-Only` (`bpb.rs`, `dir.rs`, `lfn.rs`, `mod.rs` – `0` FAT32-Write-Symbole) und vollständigem `exFAT Read/Write` (`boot.rs`, `bitmap.rs`, `upcase.rs`, `entries.rs`, `mod.rs` – `BootChecksum`, Allocation-Bitmap `0x81`, Up-Case `0x82`, `NoFatChain` & FAT-Chain, native UTF-16-Entry-Sets).

### 2.3 Phase 4 & 5 – VFS, Auto-Mount (`/boot/efi` & `/mnt/data`) & Dateisystem-Shell
- [`crates/kernel/src/fs/mod.rs`](../crates/kernel/src/fs/mod.rs), [`path.rs`](../crates/kernel/src/fs/path.rs) und [`automount.rs`](../crates/kernel/src/fs/automount.rs): kanonische Pfadauflösung, 3-stufiger ESP-Matcher für `/boot/efi` (`FAT32`, strikt `ro`) sowie automatischer `exFAT`-Mount auf `/mnt/data` per **`mount_partition_with_default(..., None, ...)`** (standardmäßig **`rw`**, sofern durch `WriteProtectPolicy` zulässig; `FAT32` und geschützte Partitionen bleiben strikt `ro`).
- [`crates/kernel/src/shell/fs_cmds.rs`](../crates/kernel/src/shell/fs_cmds.rs): `pwd`, `cd`, `ls`, `cat`, `mount`, `umount`, `df`, `stat`, `mkdir`, `write`, `touch`, `rm`, `rmdir`; dynamischer `cwd`-Prompt.

### 2.4 Phase 6 – Scrollback, `Option+←/→`, `Tab`-Completion & Live-Syntax (`[UX-01]`, `[UX-02]`)
- [`crates/kernel/src/shell/completion.rs`](../crates/kernel/src/shell/completion.rs): kontextsensitive `Tab`-Completion (Befehle, Partitionen, VFS-Pfade) und Live-Syntax-Färbung im Prompt.
- [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs), [`crates/kernel/src/tty/mod.rs`](../crates/kernel/src/tty/mod.rs) und [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs): Scrollback-Navigation (`PageUp`/`PageDown`, `Shift+↑/↓`, Apple `Fn+↑/↓` über `HidKeyTransition::apple_fn`), `Option+←/→`-Wortsprung sowie `Ctrl+L`/`Ctrl+C`/`Ctrl+U`/`Ctrl+W`.

### 2.5 TTY-Sessions & HUD-Feinschliff
- Reines ANSI-TTY (`crates/kernel/src/tty/vt.rs`), 8 Kompass-Sessions (`Cmd+E/S/D/X/W/R/Z/C`, `crates/kernel/src/tty/manager.rs` mit Fokus-Historie), Vim-Befehlsmodus (`:q`, `:fs`, `:n`..`:nw`, `:reboot` in `vim_cmd.rs`).
- Prompt `root@<MODELL>`, Header ohne Versions-/Konsole-Hinweis mit größerer Krabbe und CPU-GHz-Pill oben rechts, einheitliches gebürstetes Kupfer in Header & Footer ohne Trennlinien, nicht pulsierende nautische 8-Punkt-Windrose unten rechts ohne Text/`HDA:0`, entfernte dunkle Splash-Vignette ([`crates/common/src/splash.rs`](../crates/common/src/splash.rs)), `lsblk`-Box-Zeichen (`├─p`/`└─p`), gekoppelte Magnet-Transitions (`blit_coupled_sprites_2d_ram`), Fullscreen ohne Rahmen mit korrigiertem Cursor-Clipping und Zero-Gap-Crossfade (`blit_crossfade_2d_ram`), sowie distinkte ANSI-256-`[TAG]`-Farbcodes und Nord-only-Kernel-Logs.

---

## 3. Durchgeführte Verifikationen

- **`make check && make test`:** Exit-Code `0` (`cargo fmt --all -- --check`, kompletter Workspace-Check, alle Feature-Kombinationen):
  - `ferrum-common`: `32/32 ok` (Basis + `--features splash`)
  - `ferrum-hal`: `8/8 ok` · `ferrum-hal-clock`: `8/8 ok` · `ferrum-hal-framebuf`: `4/4 ok` + `1/1` (`splash_headless`)
  - `ferrum-hal-nvram`: `5/5 ok` (`no-default-features`), `10/10 ok` (`write,geo`)
  - `ferrum-hal-audio`: `5/5 ok` (`intel-hda,cirrus,realtek`)
  - `ferrum-hal-gpu`: `18/18 ok` (`softpipe,intel-gen7`)
  - `ferrum-hal-usb`: `30/30 ok` (`ehci,xhci,ohci,storage`)
  - `ferrum-hal-storage`: `15/15 ok` (`usb-scsi,ahci,nvme`)
  - `ferrum-hal-fs`: `2/2` (core), `6/6` (`fat32`), `8/8` (`exfat`), `12/12` (`fat32,exfat`)
  - `ferrum-kernel --lib`: `62/62` (default), `63/63` (`heap-zero-on-free`), `66/66` (`a1181`/`a1425`/`a1502`), `69/69` (`a1278`)
- **`make clippy` (`-D warnings`) & `make esp-release` + `scripts/check-stack-sizes.py`:** Exit-Code `0` nach Batch 3 (`kernel_main = 488 B <= 1.536 B`, alle Funktionen `<= 1.984 B <= 2.048 B`, `render_brushed_metal_band` nach `#[inline(never)]` + `MetalBandSpec` unter Top-10).
- **Feature-Isolation (`llvm-nm`):**
  - `boot64` / `boot32`: `0` `hal_fs`, `0` `hal_storage`, `0` `nvme`/`ahci`/`xhci`/`ohci`/`ehci`
  - `core2` (`a1181`): `hal_fs=72`, `nvme=0`, `ahci=7`, `xhci=0`, `ohci=14`, `ehci=18`, `fat32_w=0`
  - `ivy` (`a1278`/`a1425`): `hal_fs=72`, `nvme=0`, `ahci=7`, `xhci=26`, `ohci=0`, `ehci=18`, `fat32_w=0`
  - `bdw` (`a1502`): `hal_fs=72`, `nvme=9`, `ahci=0`, `xhci=20`, `ohci=0`, `ehci=0`, `fat32_w=0`
- **Core-2-Duo- / IA32-ISA-Check (`llvm-objdump -d`):** `BOOTIA32.EFI`: `0` Treffer; `kernel.a1181`: nur die `2` erwarteten `CR4.OSXSAVE`-geschützten `xgetbv`-Instruktionen (`0` AVX/SSE4.1).
- **QEMU/OVMF End-to-End:** Batch 1 & 2 visuell via Screenshots geprüft (`v2_1`–`v2_8`, `v3_1`–`v3_6`); Batch 3 (`exFAT` Default-`rw`) via `verify_exfat_rw.py` + `fsck.exfat -n` (`clean. directories 1, files 1`) verifiziert.

---

## 4. Offene Punkte, Top-5-Tech-Debts & Ausblick

- **Offene Hardware-Tests:** Echter `v0.9.0`-Lauf (inkl. Batch 3 `exFAT`-Default-`rw` auf `sda2`, noch **nicht** auf `/dev/sda1` nachgeflasht) auf `A1181` (`OHCI`), `A1278`, `A1425` und `A1502` (Retina `2560×1600`, `sprite_prev_buf`-Speicher & Crossfade-Tempo, physisches Apple `Fn+↑/↓`, `:reboot`).
- **Offene Asset-Aufgabe:** Referenz-WAV- und Nerd-Font-Dateien physisch auf der `exFAT`-Testpartition ablegen (Vorbereitung für Sprint 11/12).
- **Top-5-Tech-Debt-Audit aus M9:** In [`docs/backlog-plan.md`](backlog-plan.md) als `[TD-11]` bis `[TD-15]` erfasst (`[TD-06]`, `[TD-09]`, `[UX-01]`, `[UX-02]` und `Opt+←/→` abgeschlossen; `[TD-03]` und `[TD-07]` teilweise umgesetzt): Aufspaltung von `hud_loop.rs` (`3.592 LOC`), Split von `exfat/mod.rs` (`1.286 LOC`) / `diag_cmds.rs` / `ldisc.rs` / `atlas.rs`, Bewertung/Dokumentation von `sprite_prev_buf` (`~3,9`/`~15,6 MiB`), Abbau breiter `#[allow(dead_code)]`-/`too_many_arguments`-Attribute sowie VFS-/Shell-Komfortlücken (`cat`-`16-KiB`-Limit, fehlendes `cp`/`mv`, Zweit-Stick-Auto-Mount).
- **Ausblick auf Milestone M10:** Prozessmodell, Ed25519-signiertes `ELF64` (`PT_NOTE`), Higher-Half-Kernel, `SYSCALL`/`SYSRET`, Capability-IPC & Zero-Syscall-`ClockPage` gemäß [`docs/PROCESS_IPC_SPEC.md`](PROCESS_IPC_SPEC.md).
