# Plan: Refactoring — Ring-3-Utilities pro Applet separieren & Treiber-Server (`-drv` / `vfs-server`) modularisieren

**Tracking:** Backlog-Ticket `[TD-40]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#66](https://github.com/stefc/ferrum/issues/66) *(erweitert & bündelt `[TD-38]`)*

---

## 1. Motivation & Zielbild

Mit dem Abschluss der Microkernel-Umstellung (M11 `Phase A` + M12 `Phase B`) sind sowohl die `8`
Ed25519-signierten Ring-3-Utilities (`EFI/FERRUM/*.elf`, insgesamt **`60` Applets** + `8× __discover`) als
auch die `4` isolierten Ring-3-Treiber-/System-Server (`EFI/FERRUM/DRV/*.elf`) stark gewachsen. Heute stecken
nahezu alle Implementierungen noch in **`12` monolithischen `main.rs`-Dateien** mit zusammen **`8.900`
Zeilen** (Gesamtumfang der 12 Crates: `9.180 LOC`).

Das erschwert Reviews, parallele Weiterentwicklung (z. B. `[UX-13]` `bootchart`, `[UX-15]` `mkfs.exfat`,
`[UX-16]` `gpt`-Partitionierung), gezielte Host-Unit-Tests und die Lesbarkeit von Treiber-State-Machines
erheblich.

**Ziel dieses Refactorings:**
1. **1 Applet = 1 Quelldatei** in allen `8` Ring-3-Utilities (z. B. `crates/coreutils/src/applets/uptime.rs`,
   `mem.rs`, `date.rs`, ...), begleitet von einem schlanken `main.rs`-Harness (`<= 90 LOC`), `discovery.rs`
   und ggf. `common.rs`.
2. **Logische Modul-Aufteilung** aller `4` Ring-3-Server (`storage-drv`, `usb-drv`, `vfs-server`, `audio-drv`)
   entlang klarer Zuständigkeiten (`rpc.rs`, `state.rs`, Bus-/Backend-Module, `path.rs`/`mount.rs`,
   bestehendes `wprot.rs`), sodass `main.rs` nur noch Bootstrapping/Entry enthält und reine Daten-/State-Logik
   per `lib.rs` host-testbar wird (bündelt `[TD-38]`).
3. **Zero-ABI- & Zero-Boot-Overhead:** Alle `12` signierten Output-ELFs, `applets.txt`-Manifeste,
   `APP1`/`SIG1`-Signaturen, Capability-Bitmasken und Runtime-Verhalten bleiben **100 % unverändert**.

---

## 2. Code-IST-Analyse (Stand `dev` / M12)

### 2.1 Die 8 Ring-3-Utilities (`4.728 LOC` in 8× `main.rs`, `60` Applets)

| Crate | Aktuelle Datei | LOC | Applets (ohne `__discover`) |
|---|---|---:|---|
| `coreutils` | [`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs) | `1.152` | `11`: `mem`, `date`, `version`, `heap`, `sys`, `uptime`, `bootchart`, `sysinfo`, `dmesg`, `power`, `uname` |
| `fsutils` | [`crates/fsutils/src/main.rs`](../../crates/fsutils/src/main.rs) | `1.103` | `15`: `pwd`, `cd`, `ls`, `cat`, `stat`, `df`, `mount`, `umount`, `cp`, `mv`, `mkdir`, `touch`, `write`, `rm`, `rmdir` |
| `shellutils` | [`crates/shellutils/src/main.rs`](../../crates/shellutils/src/main.rs) | `840` | `10`: `help`, `clear`, `tty`, `history`, `utils`, `grep`, `head`, `tail`, `wc`, `xxd` |
| `hudutils` | [`crates/hudutils/src/main.rs`](../../crates/hudutils/src/main.rs) | `466` | `5`: `fps`, `gpu`, `light`, `hud`, `fonts` |
| `hwutils` | [`crates/hwutils/src/main.rs`](../../crates/hwutils/src/main.rs) | `397` | `7`: `pci`, `usb`, `lsblk`, `gpt`, `blk`, `battery`, `smc` |
| `procutils` | [`crates/procutils/src/main.rs`](../../crates/procutils/src/main.rs) | `292` | `7`: `ps`, `capls`, `ipctrace`, `ipcbench`, `sched`, `faulttest`, `drvkill` |
| `cpuutils` | [`crates/cpuutils/src/main.rs`](../../crates/cpuutils/src/main.rs) | `272` | `4`: `cpuid`, `msr`, `ptwalk`, `elfinfo` |
| `kbdutils` | [`crates/kbdutils/src/main.rs`](../../crates/kbdutils/src/main.rs) | `206` | `1`: `kbd` |

### 2.2 Die 4 Ring-3-Treiber- & System-Server (`4.172 LOC` in 4× `main.rs`)

| Crate | Aktuelle Dateien | LOC `main.rs` | Bereits ausgelagert | Kern-Verantwortlichkeiten in `main.rs` |
|---|---|---:|---|---|
| `storage-drv` | [`crates/storage-drv/src/main.rs`](../../crates/storage-drv/src/main.rs) | `1.521` | `wprot.rs` (`104`), `lib.rs` (`5`) | `DiskId`/`RegisteredDisk`, `USB-BOT`-IPC-Bridge, `StorageServerState` (`AHCI`/`NVMe`/GPT/`lsblk`), `drv_main`-RPC-Loop |
| `vfs-server` | [`crates/vfs-server/src/main.rs`](../../crates/vfs-server/src/main.rs) | `1.286` | `lib.rs` (`93`) | `StorageIpcPartitionIo`, `EspMatchTier`/Auto-Mount, Pfad-Kanonisierung & Error-Mapping, `VfsServerState`, `drv_main`-RPC-Loop |
| `usb-drv` | [`crates/usb-drv/src/main.rs`](../../crates/usb-drv/src/main.rs) | `1.173` | — | `ActiveHc`/`HcEntry` (`xHCI`/`EHCI`/`OHCI` + PCI-D0), `BoundKeyboard` (HID), `BoundBotDevice` (SCSI), `UsbServerState`, `drv_main`-RPC-Loop |
| `audio-drv` | [`crates/audio-drv/src/main.rs`](../../crates/audio-drv/src/main.rs) | `192` | `lib.rs` (`78`) | `LiveAudioContext`, `applet_audio_drv_main`-RPC-Loop |

---

## 3. Warum Multi-Entry-ELFs ohne Laufzeitkosten modularisierbar sind

[`scripts/sign-user-elf.py`](../../scripts/sign-user-elf.py) liest die Applet-Einsprungadressen
(`applet_uptime`, `applet_mem`, ...) direkt aus `.symtab`/`.strtab` des gelinkten Multi-Entry-Binaries, und
jedes Utility-Binary hält seine Entry-Symbole über
`#[used] #[link_section = ".rodata.applets_keep"] static APPLET_ENTRY_KEEP` vor Release-LTO und
`--gc-sections` lebendig.

Für den Linker und den Signer spielt es **keine Rolle**, ob
`#[unsafe(no_mangle)] pub extern "C" fn applet_uptime() -> !` direkt in `src/main.rs` oder in
`src/applets/uptime.rs` definiert ist — solange `main.rs` das Modul einbindet und das Funktionssymbol in
`APPLET_ENTRY_KEEP` referenziert. Damit bleiben:
- die Anzahl der signierten ELFs (`8` Utilities + `4` Treiber-Server),
- die Ed25519-Prüfzeit beim Booten,
- alle `applets.txt`-Manifeste und `CAP_BIT_*`-Masken sowie
- das `CommandRegistry`-Discovery-Protokoll

vollständig unverändert.

---

## 4. Ziel-Verzeichnisstruktur

### 4.1 Einheitliches Muster für alle 8 Ring-3-Utilities

```text
crates/<pkg>/
├── applets.txt              # unverändert (Capability-Manifest für APP1 + SIG1)
└── src/
    ├── main.rs              # <= 90 LOC: #![no_std], #![no_main], #[panic_handler], APPLET_ENTRY_KEEP
    ├── discovery.rs         # CommandDescriptor-Tabelle + applet_discover()
    ├── common.rs            # gemeinsame RPC-/Formatier-Helfer des Crates (nur wenn benötigt)
    ├── lib.rs               # optional: reine Parser-/Formatier-Funktionen für Host-`cargo test --lib`
    └── applets/
        ├── mod.rs           # `pub mod <applet>;` + Re-Exports der `applet_*`-Entry-Funktionen
        └── <applet>.rs      # exakt 1 Quelldatei pro Applet (typisch 30–180 LOC)
```

#### Konkrete Applet-Dateien pro Utility-Crate

| Crate | Dateien unter `src/applets/` |
|---|---|
| `coreutils` (`11`) | `mem.rs`, `date.rs`, `version.rs`, `heap.rs`, `sys.rs`, `uptime.rs`, `bootchart.rs`, `sysinfo.rs`, `dmesg.rs`, `power.rs`, `uname.rs` |
| `fsutils` (`15`) | `pwd.rs`, `cd.rs`, `ls.rs`, `cat.rs`, `stat.rs`, `df.rs`, `mount.rs`, `umount.rs`, `cp.rs`, `mv.rs` *(gemeinsame Copy-/Move-Logik in `common.rs`; `cp`/`mv` behalten ihre `applets.txt`-Zuordnung bzw. eigene Entry-Symbole `applet_cp`/`applet_mv`)*, `mkdir.rs`, `touch.rs`, `write.rs`, `rm.rs`, `rmdir.rs` *(vorbereitet für `mkfs_exfat.rs` aus `[UX-15]` / [#64](https://github.com/stefc/ferrum/issues/64))* |
| `shellutils` (`10`) | `help.rs`, `clear.rs`, `tty.rs`, `history.rs`, `utils.rs`, `grep.rs`, `head.rs`, `tail.rs`, `wc.rs`, `xxd.rs` |
| `hudutils` (`5`) | `fps.rs`, `gpu.rs`, `light.rs`, `hud.rs`, `fonts.rs` |
| `hwutils` (`7`) | `pci.rs`, `usb.rs`, `lsblk.rs`, `gpt.rs` *(vorbereitet für `[UX-16]` / [#65](https://github.com/stefc/ferrum/issues/65))*, `blk.rs`, `battery.rs`, `smc.rs` |
| `procutils` (`7`) | `ps.rs`, `capls.rs`, `ipctrace.rs`, `ipcbench.rs`, `sched.rs`, `faulttest.rs`, `drvkill.rs` |
| `cpuutils` (`4`) | `cpuid.rs`, `msr.rs`, `ptwalk.rs`, `elfinfo.rs` |
| `kbdutils` (`1`) | `kbd.rs` *(einheitliche Struktur über alle 8 Utility-Crates)* |

> **Hinweis zu Alias-Applets (`cp`/`mv`, `power`, `sysinfo`):**
> - Bei `cp` und `mv` in `fsutils` teilen sich beide Befehle aktuell `applet_cp_mv`. Durch Trennung in
>   `applets/cp.rs` (`applet_cp`) und `applets/mv.rs` (`applet_mv`) mit gemeinsamem Transfer-Helfer in
>   `common.rs` (und minimaler 2-Zeilen-Anpassung in `crates/fsutils/applets.txt`) ist die Regel „1 Applet = 1
>   Datei“ ohne Ausnahme erfüllt.
> - Multi-Verb-Applets mit demselben Capability-Profil (`power.rs` für `reboot`/`poweroff`/`shutdown`,
>   `sysinfo.rs` für `idt`/`acpi`/`audio`/`nvram`) bleiben jeweils klar benannte Einzeldateien gemäß
>   `applets.txt` — oder werden nur dann weiter getrennt, wenn ein Befehl künftig eigene Capabilities
>   benötigt.

### 4.2 Modul-Aufteilung der 4 Ring-3-Treiber- & System-Server

```text
crates/storage-drv/src/                 crates/usb-drv/src/
├── lib.rs       (wprot + Host-Tests)   ├── lib.rs       (Route/Format-Tests)
├── main.rs      (<= 60 LOC Entry)      ├── main.rs      (<= 60 LOC Entry)
├── wprot.rs     (unverändert, 104 LOC) ├── hc.rs        (ActiveHc, xHCI/EHCI/OHCI, PCI-D0)
├── disk.rs      (DiskId, Backend, IO)  ├── hid.rs       (BoundKeyboard, Polling)
├── usb_bot.rs   (USB-BOT IPC/SCSI)     ├── bot.rs       (BoundBotDevice, Bulk-SCSI)
├── state.rs     (StorageServerState)   ├── state.rs     (UsbServerState, Inventar)
└── rpc.rs       (drv_main, OP_BLK_*)   └── rpc.rs       (drv_main, OP_USB_*)

crates/vfs-server/src/                  crates/audio-drv/src/
├── lib.rs       (Pfad/Mount-Tests)     ├── lib.rs       (unverändert, 78 LOC)
├── main.rs      (<= 60 LOC Entry)      ├── main.rs      (<= 50 LOC Entry)
├── storage_io.rs (IPC-Partition-IO)    └── rpc.rs       (LiveAudioContext, Dispatch)
├── mount.rs     (EspMatchTier, Mounts)
├── path.rs      (Kanonisierung, Wire)
├── state.rs     (VfsServerState)
└── rpc.rs       (drv_main, OP_VFS_*)
```

```mermaid
flowchart TB
    subgraph Utilities["8 Ring-3-Utilities (EFI/FERRUM/*.elf)"]
        UM["main.rs (<= 90 LOC)\n_start / panic / APPLET_ENTRY_KEEP"]
        UD["discovery.rs\nCommandDescriptor + __discover"]
        UC["common.rs\nShared RPC/Fmt Helpers"]
        UA["applets/<name>.rs\n60 separate Applet-Dateien\n(z. B. uptime.rs, gpt.rs, ls.rs)"]
        UM --> UD
        UM --> UA
        UA --> UC
    end

    subgraph Drivers["4 Ring-3-Server (EFI/FERRUM/DRV/*.elf)"]
        DM["main.rs (<= 60 LOC)\n_start / panic / KEEP_APPLETS"]
        DR["rpc.rs\nIPC-Loop + SharedMem"]
        DS["state.rs\nServer-Zustandsautomat"]
        DB["Domain-Module\ndisk/usb_bot/wprot · hc/hid/bot · mount/path/storage_io"]
        DL["lib.rs\nHost-Unit-Tests (cargo test --lib)"]
        DM --> DR
        DR --> DS
        DS --> DB
        DL -.testet reine Logik.-> DB
    end
```

---

## 5. Umsetzungsphasen (schrittweise & risikoarm)

Das Refactoring lässt sich strikt ohne Funktionsänderung in **4 sauber reviewbare Phasen** (1 Commit pro
Phase) aufteilen:

- **Phase 1 — Große Utilities (`coreutils`, `fsutils`, `shellutils`):**
  - Aufspaltung der drei größten Monolithen (`1.152`, `1.103`, `840 LOC`) in `main.rs`, `discovery.rs`,
    `common.rs` und insgesamt `36` einzelne Applet-Dateien unter `src/applets/`.
  - Prüfung, dass `scripts/sign-user-elf.py` alle Symbole unverändert signiert und `make test-qemu-smoke` grün
    bleibt.
- **Phase 2 — Übrige 5 Utilities (`hudutils`, `hwutils`, `procutils`, `cpuutils`, `kbdutils`):**
  - Übertragung desselben Layout-Standards auf die verbleibenden `24` Applets (`1.633 LOC` total).
  - Ergänzung einer kurzen Konventions-Notiz in den relevanten Crate-Header-Kommentaren, damit künftige
    Applets (`mkfs.exfat`, `install`, ...) automatisch im `src/applets/<name>.rs`-Muster entstehen.
- **Phase 3 — Treiber-Server (`storage-drv`, `usb-drv`, `vfs-server`, `audio-drv`):**
  - Aufteilung der `4.172 LOC` in `main.rs` gemäß §4.2 (`rpc.rs`, `state.rs`, Domain-Module) bei unveränderter
    `VT-d`-Domänen- und `WPROT`-Semantik.
  - Bewusster Erhalt von `alloc_zeroed`-In-Place-Initialisierungen (`alloc_gpt_layout_boxed`,
    `init_xhci_boxed`, `alloc_inventory_boxed`) und Stack-Grenzen (`<= 2.048 B`/Funktion).
- **Phase 4 — Host-Unit-Tests & Qualitäts-Audit (`lib.rs`-Öffnung):**
  - Extraktion reiner Logik (Formatierer, Pfad-Kanonisierung, ESP-Ranking, Route-Formatierung, Argument-Parser
    einzelner Applets) in host-testbare `lib.rs`-Module der Server-/Utility-Crates.
  - Vollständiger CI-, ISA-, Stack- und QEMU-Abnahmelauf.

---

## 6. Verifikations- & Abnahmekriterien

- **Struktur-Check:**
  - Jedes der `8` Utility-Crates besitzt `src/applets/<applet>.rs` für jedes Applet aus `applets.txt` sowie
    eine schlanke `src/main.rs` (`<= 90 LOC`).
  - Keine Treiber-Server-`main.rs` überschreitet `90 LOC`, und kein logisches Teilmodul überschreitet unnötig
    `~400 LOC`.
- **Null-Regression bei Build, Signierung & Isolation:**
  - `make test` (inkl. neuer `--lib`-Host-Tests für Treiber-/Utility-Logik) und `make clippy` (inkl.
    featurelosem Host-Clippy `cargo clippy -p ferrum-kernel --lib -- -D warnings`) sind ohne Warnungen grün.
  - `make esp-release` / `make kernels-release` bauen und signieren alle `8` Utilities (`EFI/FERRUM/*.elf`)
    und `4` Treiber-Server (`EFI/FERRUM/DRV/*.elf`) fehlerfrei (`scripts/sign-user-elf.py --verify` für alle
    `12` ELFs).
  - `scripts/check-driver-isolation.py --strict` bestätigt weiterhin `0` HAL-Treiber-Symbole im Kernel.
  - Core-2-Duo-ISA-Audit bestätigt `0` `AVX`/`SSE4.1`/`lzcnt`/`tzcnt`/`rdtscp` in allen `12` Ring-3-ELFs.
  - `scripts/check-stack-sizes.py` hält alle Stack-Grenzen ein.
- **Laufzeit-Smoke-Test:**
  - `make test-qemu-smoke` (`-smp 1` & `-smp 2`) bootet bis ins HUD, discovert alle `8` Utilities, startet
    alle `4` Treiber-Server (`usb-drv`, `storage-drv`, `vfs-server`, `audio-drv`) und führt Stichprobenbefehle
    aus allen Utility-Crates (`uptime`, `mem`, `ls`, `gpt`, `ps`, `cpuid`, `hud`, `kbd`, `grep`) fehlerfrei
    aus.
