# Backlog-Plan: Offene Aufgaben nach Bereich & Priorität

Bereinigter Stand nach **Milestone M13 (`v0.13.0`)**: Alle erledigten `[x]`-Aufgaben sowie die in M13
abgeschlossenen Pakete (`[TD-30]`, `[TD-31]`, `[TD-32]`, `[TD-33]`, `[TD-34]`, `[TD-38]`, `[TD-40]`,
`[TD-01]`, `[TD-27]`, `[PERF-07]`, `[UX-09]`, `[UX-13]`, `#26`, `#29`) wurden ersatzlos entfernt; neu
hinzugekommen sind die Top-5-Tech-Debts aus dem M13-Audit (**`[TD-42]`–`[TD-46]`**).
Historie siehe `docs/report/milestone-*-abschlussbericht.md`, `docs/audio-benchmarks.md` und Git-Log.

*(Hinweis zur ID-Trennung: Nach dem Merge von Branch `research` nach `dev` liegen sämtliche Planungsdokumente
(`docs/*-plan.md`) und Blueprints (`assets/*.png`) direkt auf `dev`. Die Sicherheits-Konzepttickets `#10` und
`#13` laufen in Abschnitt 3 (`[SEC]`) bewusst getrennt von den `dev`-Einträgen `[TD-20]` (`#44`) und `[TD-21]`
(`#45`); `[PERF-06]` (`#16`, `docs/research/preemptive-scheduler-plan.md`) wurde bereits in M12 umgesetzt.)*

---

## 1. `[TD]` Technische Schulden & Architektur-Hardening

### `P1` – Sicherheit, Speicher, DMA, Ring-3-SMP & Hardware-Nachtests
- [ ] **`[TD-43]` Echter MacBook-Hardware-Gegentest für M13 (`boot.fgf`/`jetbrains-mono.fgf`, `FeTerm`,
  `bootchart`, `uname`, `Cmd+Space`, `A1181`–`A1502`, `Priority: High`):**
  Alle M13-Änderungen (`0387866`..`33dfe14`) sind in QEMU/OVMF verifiziert, stehen aber auf allen vier
  physischen MacBooks (`A1181`, `A1278`, `A1425`, `A1502`) noch aus — insbesondere Retina-`4×4`-SSAA-Kosten,
  `boot.fgf`-GOP-Splash-Timing, `FeTerm`-`120-Hz`-Dirty-Cell-Rendering, `bootchart`-14-Phasen-Farben und
  `Cmd+Space` `DE <-> US` auf Apple-Topcases.
- [ ] **`[TD-35]` `VT-d` Hardware-Root-Table-Commit (`RTADDR`/`GCMD_SRTP`/`GCMD_TE`) &
  `FSTS`/`FRCD`-Fault-Handler (`Priority: High`):**
  [`crates/kernel/src/mm/vtd.rs`](../crates/kernel/src/mm/vtd.rs) (`767 LOC`, `#![allow(dead_code)]`) baut
  `3-/4-Level`-`SlDomainTable`s inkl. `RMRR`-1:1-Mapping und `ECAP.C`-`clflush` korrekt auf, programmiert aber
  bewusst noch kein Live-`RTADDR_REG`/`GCMD_SRTP`-Umschalten auf Apple-Hardware (Schutz von `GSTS.IRES = 1`).
  *Ziel:* Hardware-Commit mit `GCMD = (GSTS & 0x96FF_FFFF) | ...`, Context-Entries pro BDF und
  `FSTS`/`FRCD`-Fault-Diagnose auf `A1278`–`A1502` aktivieren, `#![allow(dead_code)]` entfernen und per
  `a1502_vtd`-Fault-Negativtest absichern.
- [ ] **`[TD-36]` Echter MacBook-Hardware-Nachtest des finalen `0`-Symbol-Ring-3-Treiber-Stands
  (`A1181`–`A1502`, `Priority: High`):**
  Alle vier MacBooks (`A1181`, `A1278`, `A1425`, `A1502`) wurden am 29.12.2026 erfolgreich auf dem
  M12-Zwischenstand `v0.12.175+5deda6d` (`boot.log`, `bootchart`, `ipcbench`, exFAT-Write) verifiziert; der
  anschließende vollständige `0`-Symbol-Rückbau (`d2c1ad6`, alle 4 Treiber-ELFs live in Ring 3) lief bisher
  nur in QEMU `12/12`. *Ziel:* USB-Stick-Gegentest von `d2c1ad6` auf allen 4 MacBooks inkl. Tastatur,
  AHCI/NVMe/exFAT, Audio-One-Shot, `drvkill` und `bootchart`/`ipcbench`-Abgleich.
- [ ] **`[TD-07]` VT-d-/IOMMU-Pfade & Apple-NVMe-`FLUSH`/`FLR`-Hardening auf `A1502` (`MacBookPro12,1`):**
  ([#35](https://github.com/stefc/ferrum/issues/35))
  *Umgesetzt in M9 & M12 (QEMU `a1502_vtd` `intel-iommu` mit `storage-drv.elf`/`vfs-server.elf` live in Ring
  3, `0` Ring-0-HAL-Symbole & Host-Tests verifiziert; echte `A1502`-Hardware offen):* Durchgängige
  `VFS`→Storage-`FLUSH`-Kette bei `umount`/`reboot`/`poweroff`, Ring-0-`VT-d`-Domänen (`GSTS.IRES`-Erhalt,
  `RMRR`-1:1-Mapping, `ECAP.C`-`clflush`) sowie `CAP.TO`-gedeckelte `CSTS.RDY`-Reset-Schleife mit
  `CSTS.CFS`-Abbruch in `crates/hal-storage/src/nvme/mod.rs`. *Offen:* Verifikation von `DMAR` (`39b`,
  `INTR_REMAP=1`, `X2APIC_OPT_OUT=1`) und `144D:A80D` (`VS 2.0`, Bus `04`) auf echtem `A1502`.
- [ ] **`[TD-26]` Dauerhafte `EfiBootServicesCode`-Reservierung & `KERNEL_EFI_PML4`-Runtime-Härte auf
  `A1278`–`A1502`:** ([#49](https://github.com/stefc/ferrum/issues/49))
  Seit dem `A1181`-Startup-Manager-Fix (`7ccfd66`) bleibt `EfiBootServicesCode` (Typ `3`) vom Stufe-A-Reclaim
  ausgenommen und dauerhaft `R+X` in `KERNEL_EFI_PML4` gemappt. *Ziel:* Gezielter `nvram`-Schreibtest nach
  Stufe-B-Reclaim auf `A1278`/`A1425`/`A1502` sowie optionale `#PF`-Recovery innerhalb `EfiRuntimeCallGuard`
  für fehlerhafte Firmware-Aufrufe.
- [ ] **`[TD-20]` `x2APIC`- & Broadwell-`INTR_REMAP`-Support (`A1502`/`A1708`):**
  ([#44](https://github.com/stefc/ferrum/issues/44))
  *Teilweise in `[PERF-06]` ([#16](https://github.com/stefc/ferrum/issues/16)) umgesetzt:* Der MSR-basierte
  `ApicOps`-Basispfad für voraktiviertes `x2APIC` existiert in
  [`crates/kernel/src/arch/apic.rs`](../crates/kernel/src/arch/apic.rs). *Offen:*
  `INTR_REMAP_ACTIVE=1`-Kompatibilität sowie realer `x2APIC`-Hardware-Test auf `A1502`/`A1708` für
  stromsparendes `1000-Hz`-`hlt`-Pacing *(getrennt von `#10` auf Branch `research`)*.

### `P2` – Laufzeit, IPC, Storage-Interrupts, SMP & Host-Testbarkeit
- [ ] **`[TD-42]` Monolithische `ferrum-font` (`tier3.rs` `1.392 LOC`) & `ferrum-uabi` (`wire.rs` `1.365 LOC`)
  aufteilen sowie `clippy::too_many_arguments`-Signaturen bereinigen (`Priority: Medium`):**
  Beide in M13 ausgelagerten Crates überschreiten bereits `1.350 LOC` in Einzeldateien
  ([`crates/font/src/tier3.rs`](../crates/font/src/tier3.rs),
  [`crates/uabi/src/wire.rs`](../crates/uabi/src/wire.rs)) und tragen zusammen `10`
  `#[allow(clippy::too_many_arguments)]`- bzw. `#[allow(dead_code)]`-Attribute. *Ziel:* In fokussierte
  Teilmodule und kompakte Parameter-Structs ohne ABI- oder Tier-Änderung schneiden.
- [ ] **`[TD-44]` `fgf_cache.rs`-`#![allow(dead_code)]` & Alt-`atlas.rs`-Duplikat abbauen
  (`Priority: Medium`):**
  [`crates/kernel/src/graphics/fgf_cache.rs`](../crates/kernel/src/graphics/fgf_cache.rs) trägt ein
  dateiweites `#![cfg_attr(all(target_arch = "x86_64", target_os = "none"), allow(dead_code))]`, während
  [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs) (`998 LOC`) weiterhin
  `8` `#[allow(dead_code)]`- und `6` `#[allow(clippy::too_many_arguments)]`-Attribute neben dem neuen
  `FGF`-Cache-Pfad hält. *Ziel:* Produktiven `FgfGlyphCache`-Pfad vereinheitlichen und verwaiste
  Alt-Atlas-Helfer entfernen.
- [ ] **`[TD-37]` Retina-Splash-Step-Overhead (`~350–400 ms` auf `A1425`/`A1502`) &
  `A1425`-`USB-Enum`-Ausreißer (`+2.085 ms`, `Priority: Medium`):**
  Die realen `v0.12.175+5deda6d`-Bootcharts ([`docs/audio-benchmarks.md` §7](audio-benchmarks.md)) zeigen auf
  beiden Retina-MacBooks `105–127 ms` pro frühem Bootstep (`ACPI/APIC/IRQ` `118/106 ms` vs. `13–14 ms`
  Non-Retina) sowie `+2.085 ms` `USB-Enum` auf `A1425` (`+828 ms` langsamer als das chipsatzgleiche `A1278`;
  vgl. `[PERF-08]` [#60](https://github.com/stefc/ferrum/issues/60)). *Ziel:* Gedrosselte
  Dirty-Rect-Splash-Updates auf Retina (`2560×1600`) und Per-Port-USB-Timing-Trace auf `A1425` zur
  Ursachenbehebung.
- [ ] **`[TD-41]` Kernel-Konsolidierung: 4 Modell-Kernel auf 3 Plattform-Kernel reduzieren (`kernel.core2`,
  `kernel.ivy`, `kernel.broadwell`, `Priority: Medium`, Aufwand `M`):**
  ([#67](https://github.com/stefc/ferrum/issues/67))
  Aktuell baut das [`Makefile`](../Makefile) vier modellspezifische Kernel-Images (`kernel.a1181`,
  `kernel.a1278`, `kernel.a1425` über ein separates `target/kernel-a1425/`-Verzeichnis und `kernel.a1502`),
  obwohl seit dem `0`-Symbol-Microkernel-Rückbau (M12) sämtliche Hardware-Treiber in Ring 3 laufen und sich
  `target-a1278` sowie `target-a1425` in [`crates/kernel/Cargo.toml`](../crates/kernel/Cargo.toml) und ihrer
  CPU-Ziel-JSON (`x86_64-unknown-none-ivy.json`) praktisch nicht mehr unterscheiden. *Ziel:* Die vier
  Modell-Kernel werden auf genau drei CPU-plattformbezogene Kernel-Images — **`kernel.core2`** (`A1181`,
  SSE2/SSSE3), **`kernel.ivy`** (`A1278` & `A1425`, AVX 1.0 + `gpu-intel-gen7`) und **`kernel.broadwell`**
  (`A1502` & künftig `A1708`, AVX2/FMA3) — konsolidiert, indem Cargo-Features auf
  `platform-core2`/`platform-ivy`/`platform-broadwell` umgestellt und die letzten Compile-Time-Differenzen
  (`SPRITE_MAX_W`/`H`, `FOOTER_MAX_PIXELS` in
  [`crates/kernel/src/runtime.rs`](../crates/kernel/src/runtime.rs))
  dynamisch aus der GOP-Auflösung abgeleitet werden. `BootInfo.target` (`HardwareTarget::A1181..A1708` per
  SMBIOS) bleibt ohne ABI-v8-Bruch vollständig für Laufzeit-Quirks, Shell-Prompt und `uname -i` erhalten,
  während [`crates/boot/src/sysinfo.rs`](../crates/boot/src/sysinfo.rs) (`kernel_filename()`) rein nach
  CPU-Plattform auflöst (mit CPUID-Fallback) und `Makefile`, USB-/Verify-/ISA-/Smoke-Skripte sowie `coreutils`
  (`version`/`uname`) synchron auf `kernel.{core2,ivy,broadwell}` umgestellt werden. Dadurch entfällt der
  doppelte `target/kernel-a1425/`-Build samt ~25 % Kernel-Build-/Clippy-/CI-Zeit und ESP-Speicherplatz,
  während alle Core-2-Duo-/Ivy-Bridge-/Broadwell-ISA-Grenzen, Stack-Limits und Ed25519-`FRLZ4K v2`-Signaturen
  strikt erhalten bleiben (Detailplan:
  [`docs/research/platform-kernels-plan.md`](research/platform-kernels-plan.md)).
- [ ] **`[TD-08]` AHCI-/NVMe-Completion per IRQ/MSI-X & Multi-Sector-PRDT-/PRP-Chaining:**
  ([#36](https://github.com/stefc/ferrum/issues/36))
  [`crates/hal-storage/src/ahci/port.rs`](../crates/hal-storage/src/ahci/port.rs) und
  [`crates/hal-storage/src/nvme/mod.rs`](../crates/hal-storage/src/nvme/mod.rs) nutzen aktuell synchrone
  Einzel-Queue-Completions per Polling. *Ziel:* Interrupt-gestützte Completion (MSI/MSI-X) und effizienteres
  Multi-Sektor-Streaming ohne Vergrößerung des `16-KiB`-Stacks.
- [ ] **`[TD-28]` Streaming-fähige `SharedMem`-/`Lease`-Pipes ohne `64-KiB`-Stdin-Limit (`→`
  [`M13`](roadmap.md#sprint-13--font-rendering-nerd-font-terminal--shell-gerüst-woche-3739)):**
  ([#51](https://github.com/stefc/ferrum/issues/51))
  Obwohl auf `dev` bereits ein isolierter `PipeStreamRing`-Prototyp
  ([`crates/kernel/src/ipc/pipe_stream.rs`](../crates/kernel/src/ipc/pipe_stream.rs)) und der AST-Parser
  [`crates/kernel/src/shell/parser.rs`](../crates/kernel/src/shell/parser.rs) existieren, führt
  [`crates/kernel/src/hud/dispatch.rs`](../crates/kernel/src/hud/dispatch.rs) Shell-Pipelines (`a | b | c`)
  weiterhin seriell per Store-and-Forward über globale Singletons (`ACTIVE_EXEC_STATE`, `USER_TTY_CAPTURE`)
  und offsetbasiertes `OP_EXEC_READ_STDIN` ohne Backpressure oder `EPIPE` aus. *Ziel:* Jede Pipe-Kante erhält
  ein refcount-verwaltetes `20-KiB`-`SharedMem`-Objekt
  ([`crates/kernel/src/ipc/shmem.rs`](../crates/kernel/src/ipc/shmem.rs): `1` `PipeShmControl`-Seite mit
  `head`/`tail`-Atomics + `16-KiB`-SPSC-Datenring) samt prozesslokalem `ProcessExecEnv`, sodass
  `ferrum-user-rt` und die Filter in [`crates/shellutils/src/main.rs`](../crates/shellutils/src/main.rs) im
  Fastpath ohne Syscall streamen. Bei vollem oder leerem Ring blockieren und wecken sich Producer und Consumer
  über `PerCpuRunQueue`, während ein früher Reader-Exit sofort `Errno::BrokenPipe` (`EPIPE`) signalisiert und
  alle Stufen gleichzeitig auf `BSP + AP1..AP3` laufen. *Abnahme:* `> 4-MiB`-Host-Wrap-Around-Tests, `0`
  geleakte `SharedMem`-Seiten, Stack-/ISA-Gates sowie Multi-Stage-Streaming (`> 64 KiB`) in QEMU und auf
  `A1181`–`A1502` (Detailplan:
  [`docs/research/streaming-sharedmem-pipes-plan.md`](research/streaming-sharedmem-pipes-plan.md)).
- [ ] **`[TD-22]` `AP1`-Media-Core über Prebake hinaus erweitern & SMP-Crash-Freeze testen (`AMP light`):**
  ([#46](https://github.com/stefc/ferrum/issues/46))
  In [`crates/kernel/src/media_worker.rs`](../crates/kernel/src/media_worker.rs) übernimmt `AP1` das
  `GLYPH_ATLAS`-Prebake und wechselt (seit `[PERF-06]`/`#16` samt `AP2..AP_{N-1}`) in den Idle-Loop, während
  laufendes Audio-Pumping und HUD-Compositing auf `BSP` bleiben. *Ziel:* Optionales dauerhaftes
  SPSC-Audio-/Compositing-Offloading prüfen und automatisierten `-smp 2`-Fault-Test für
  `broadcast_crash_stop_others()` ergänzen.
- [ ] **`[TD-15]` VFS-/Shell-Komfortlücken nach M9 (`cat`-Limit, Zweit-Stick-Auto-Mount &
  `Dirty`-Detach-Warnung):** ([#42](https://github.com/stefc/ferrum/issues/42))
  [`crates/vfs-server/src/main.rs`](../crates/vfs-server/src/main.rs) hängt `/mnt/data` nur von der Boot-Disk
  ein, `cat` kappt bei `16 KiB`/`256` Zeilen ohne Pager, und `OP_VFS_SRV_UNMOUNT_DISK_IDS` meldet beim
  Abziehen noch keinen Hinweis auf verworfene Cache-Blöcke. *Ziel:* Streaming-Pager für `cat`,
  Zweit-Stick-Auto-Mount und `Dirty`-Warnung bei Detach ergänzen.
- [ ] **`[TD-13]` Permanenter Zweit-Sprite-Puffer `sprite_prev_buf` (`~3,9 MiB` / `~15,6 MiB` Retina) &
  Plan-Drift:** ([#40](https://github.com/stefc/ferrum/issues/40))
  [`crates/kernel/src/runtime.rs`](../crates/kernel/src/runtime.rs) alloziert beim ersten Session-Wechsel
  dauerhaft einen zweiten Vollbild-Sprite-Puffer (`~15,6 MiB` auf Retina), während
  [`docs/research/tty-sessions-plan.md`](research/tty-sessions-plan.md) noch ein Ein-Puffer-Konzept
  beschreibt. *Ziel:*
  Retina-Messung auf `A1425`/`A1502`, optionale Freigabe/Band-Reduktion nach Animationsende sowie
  Doku-Abgleich.

### `P3` – Modularisierung, Stack-Headroom & Lint-Bereinigung
- [ ] **`[TD-45]` `scripts/build-fgf-fonts.py` (`864 LOC`) CI-Unit-Tests & `FGF`-`CRC-32`-Negativtest
  (`Priority: Low`):**
  [`scripts/build-fgf-fonts.py`](../scripts/build-fgf-fonts.py) erzeugt `boot.fgf` und `jetbrains-mono.fgf`
  offline ohne dedizierte Python-Unit-Tests in der CI; zudem fehlt analog zu `a1278_elf_tamper` ein
  automatisierter QEMU-Negativtest für den `[FGF-ERR] ... fallback=boot.fgf`-Pfad bei manipulierter
  `.fgf`-CRC.
- [ ] **`[TD-46]` Gemeinsamer `ClipSurface`-Kontext für `block_glyphs.rs`, `box_drawing.rs` &
  `feterm/render.rs` (`Priority: Low`):**
  Die drei Module duplizieren Pixel-Clipping und `SPRITE_DEFAULT_COLOR_KEY`-Bereinigung mit
  `#[allow(clippy::too_many_arguments)]`-Signaturen. *Ziel:* Kompakten `&mut ClipSurface<'_>`-Kontext
  extrahieren und den Stack-Headroom von `build_renderer_boxed` (`2.048 B`) / `dispatch_sysinfo_ro`
  (`2.024 B`) weiter entspannen.
- [ ] **`[TD-39]` Asynchrone Multi-Core-Treiber-RPC-Queues (`driver_rpc.rs`) & `ferrum-hal`-Feature-Cleanup
  (`Priority: Low`):**
  [`crates/kernel/src/ipc/driver_rpc.rs`](../crates/kernel/src/ipc/driver_rpc.rs) (`165 LOC`) bedient alle 4
  Ring-3-Treiber synchron über ein `64-KiB`-`SharedMem`-Fenster, und
  [`crates/hal/Cargo.toml`](../crates/hal/Cargo.toml) führt noch die von `ferrum-kernel` nicht mehr genutzten
  Treiber-Umbrella-Features (`usb-*`/`storage-*`/`fs-*`). *Ziel:* Parallele `AP1..AP3`-Treiber-Ausführung
  prüfen und ungenutzte `ferrum-hal`-Features bereinigen.
- [ ] **`[TD-23]` `splash.rs`-Split (`4.929 LOC`) & Stack-Call-Chain-Headroom:**
  ([#47](https://github.com/stefc/ferrum/issues/47))
  [`crates/common/src/splash.rs`](../crates/common/src/splash.rs) ist mit `4.929 LOC` die größte Datei im Repo
  (`1.984 B` Einzelframes); die statische Call-Chain in
  [`scripts/check-stack-sizes.py`](../scripts/check-stack-sizes.py) liegt aktuell bei
  `10,9–12,8 KiB / 16 KiB`. *Ziel:* `splash.rs` in Layout/Shader/Animation/Text aufteilen und weitere
  Stack-Reserve schaffen.
- [ ] **`[TD-21]` Monolithische `hud/dispatch.rs` (`1.954 LOC`), `boot/main.rs` (`2.035 LOC`) & `uefi.rs`
  (`1.844 LOC`):** ([#45](https://github.com/stefc/ferrum/issues/45))
  Trotz `hud_loop.rs`-Split überschreiten
  [`crates/kernel/src/hud/dispatch.rs`](../crates/kernel/src/hud/dispatch.rs),
  [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) und
  [`crates/boot/src/uefi.rs`](../crates/boot/src/uefi.rs) `1.800 LOC`, und `dispatch_shell_line` liegt nahe am
  `2.048-B`-Limit. *Ziel:* In fokussierte Teilmodule aufteilen und `dispatch_shell_line` auf `<= 1.536 B`
  drücken *(getrennt von `#13` auf Branch `research`)*.
- [ ] **`[TD-12]` Monolithische `exfat/mod.rs` (`1.286 LOC`), `diag_cmds.rs` (`1.304 LOC`), `ldisc.rs`
  (`998 LOC`) & `atlas.rs` (`998 LOC`):** ([#39](https://github.com/stefc/ferrum/issues/39))
  Die vier Dateien liegen um bzw. über `1.000 LOC` und bündeln zu viele Verantwortlichkeiten. *Ziel:*
  Strukturierter Split in kleine Teilmodule ohne Stack-Budget-Regression (`<= 2.048 B`).
- [ ] **`[TD-14]` Breite `#[allow(dead_code)]`- & `clippy::too_many_arguments`-Attribute in `tty/`, `fs/` &
  `hud/` (`tty/`-/`hud/`-Teil `→`
  [`M13`](roadmap.md#sprint-13--font-rendering-nerd-font-terminal--shell-gerüst-woche-3739)):**
  ([#41](https://github.com/stefc/ferrum/issues/41))
  Nach dem M12-Microkernel-Umzug (`vfs-server.elf`) und M13 (`FeTerm`, `SwitchSpec`/`GlassRestoreSpec`) stehen
  in [`crates/kernel/src/tty/`](../crates/kernel/src/tty) noch `26` unbedingte `#[allow(dead_code)]`- und `4`
  `#[allow(unused_imports)]`-Attribute (davon `19` auf längst produktiven `TtySessionServer`-Elementen), in
  [`crates/kernel/src/hud/`](../crates/kernel/src/hud) je ein `#[allow(dead_code)]` und
  `#[allow(clippy::too_many_arguments)]` samt modulweitem `allow(dead_code)` auf `pub mod hud;` in
  [`crates/kernel/src/lib.rs`](../crates/kernel/src/lib.rs) sowie zwei angrenzende
  `too_many_arguments`-Stellen
  in [`crates/kernel/src/feterm/render.rs`](../crates/kernel/src/feterm/render.rs).
  [`crates/kernel/src/fs/mod.rs`](../crates/kernel/src/fs/mod.rs) besitzt zwar `0` `allow`-Attribute, schleppt
  aber `10` verwaiste `(_storage, _usb, _plat)`-Dummy-Parameter-Tripel sowie `3` nach `vfs-server` duplizierte
  Helfer (`EspMatchTier`, `classify_esp_candidate`, `immediate_virtual_child`) mit
  `#[cfg_attr(not(test), allow(dead_code))]` mit. *Ziel:* Überflüssige `allow`-Attribute und `4` tote
  `tty`-Helfer entfernen, `DECSCUSR` in `tty/vt.rs` verdrahten, die `3` FS-Helfer nach
  [`crates/vfs-server/src/lib.rs`](../crates/vfs-server/src/lib.rs) deduplizieren, die `10` Dummy-Tripel
  abbauen und lange Signaturen über `8-B`-Referenz-Structs (`&MountRequest<'_>`, `&mut ShellCmdExecReq<'_>`,
  `&mut FeTermSurface<'_>`, `<= 2.048 B` Stack/Fn) ablösen (ergänzt
  `[TD-34]`/[#57](https://github.com/stefc/ferrum/issues/57) &
  `[TD-12]`/[#39](https://github.com/stefc/ferrum/issues/39); Detailplan:
  [`docs/research/allow-attribute-cleanup-plan.md`](research/allow-attribute-cleanup-plan.md)).

---

## 2. `[PERF]` Build- & Laufzeit-Beschleunigung

### `P1` – Schnelle Release- & Iterations-Zyklen
- [ ] **`[PERF-08]` A1502 `Block-Storage`-Init (`+1.097 ms`, `23×` langsamer als `A1278`) analysieren &
  beschleunigen (`Priority: High` `→`
  [`M14`](roadmap.md#sprint-14--basis-befehle-und-release-v10-woche-4042)):**
  ([#60](https://github.com/stefc/ferrum/issues/60))
  Auf dem realen MacBook Pro **A1502** (`v0.12.175+5deda6d`, `a1502.bootchart.txt`) benötigt `Block-Storage`
  **`+1.097 ms`** (`A1278`: `+47 ms`, `A1181`: `+166 ms`, `A1425`: `+340 ms`), obwohl `A1502` beim
  `USB-Enum` (`+634 ms`, nur `xHCI`) das schnellste Gerät ist. Im Code durchlaufen
  [`crates/hal-storage/src/nvme/mod.rs`](../crates/hal-storage/src/nvme/mod.rs)
  (`disable_controller_and_wait_rdy_clear`, `CC.EN=1`-`CSTS.RDY`-Polling mit `on_wait()`-Retina-Ticks sowie
  synchrone Admin-Queue-Commands) und [`crates/storage-drv/src/main.rs`](../crates/storage-drv/src/main.rs)
  (Ring-3-`USB-BOT`-Bind/`TUR`) sequentielle Warteschleifen (vgl. `[TD-07]`
  [#35](https://github.com/stefc/ferrum/issues/35), `[TD-08]`
  [#36](https://github.com/stefc/ferrum/issues/36)).
  *Ziel:* Sub-Phasen-Zeitstempel innerhalb von `Block-Storage` (NVMe-Disable/Enable/`CSTS.RDY`,
  Admin-Identify, `USB-BOT`/`TUR`, GPT-Scan) auf dem `A1502` messen, unnötige `on_wait()`-Stalls bzw. Timeouts
  abbauen und die Dauer Richtung `< 200 ms` senken.
- [ ] **`[PERF-09]` Paralleler Kernel-Boot auf `BSP + AP1..AP3` (`AHCI/NVMe ‖ USB`, Parallel-Ed25519 &
  Utility-Pipeline, Aufwand `M`):** ([#63](https://github.com/stefc/ferrum/issues/63))
  Obwohl All-AP-`INIT-IPI` + `10-ms`-HPET-Kalibrierung
  ([`crates/kernel/src/arch/smp.rs`](../crates/kernel/src/arch/smp.rs)), das `GLYPH_ATLAS`-Prebake auf `AP1`
  ([`crates/kernel/src/media_worker.rs`](../crates/kernel/src/media_worker.rs)) und der überlappte
  Splash-Fade-Out/HUD-Slide-In bereits parallel laufen, erfolgen die größten Kernel-Boot-Zeitfresser im
  M12-Stand noch strikt sequenziell auf `BSP`: die 4× Ed25519-Prüfung vorgelagerter Treiber-ELFs
  (`ingest_boot_modules` in
  [`crates/kernel/src/proc/supervisor.rs`](../crates/kernel/src/proc/supervisor.rs)), `usb::init_all()` vor
  `storage::init_all()` ([`crates/kernel/src/runtime.rs`](../crates/kernel/src/runtime.rs)), unabhängige
  `xHCI`/`EHCI`-Controller sowie Lesen + Ed25519 + `__discover` aller `8` Ring-3-Utilities
  (`boot_discover_and_selftest_utilities` in
  [`crates/kernel/src/shell/proc_cmds.rs`](../crates/kernel/src/shell/proc_cmds.rs)). *Ziel:* Auf Basis der
  M12-Architektur (`BSP + AP1..AP3`, `PerCpuRunQueue`, getrennte `VT-d`-Domänen `2` & `3`) sollen diese vier
  unabhängigen Pfade parallelisiert werden, um die Gesamtbootzeit auf `A1181`–`A1502` deutlich zu verkürzen
  (ergänzt `[PERF-01]`, `[PERF-03]`, `[PERF-05]` und `[PERF-08]` /
  [#60](https://github.com/stefc/ferrum/issues/60)). Konkret werden die 4 vorgeladenen Treiber-ELFs lockfrei
  über `BSP + AP1..AP3` parallel Ed25519-verifiziert, `usb-drv.elf` (`VT-d` Dom 2, inkl. verschränkter
  `xHCI`/`EHCI`-Resets bei gewahrter `EHCI`-vor-`OHCI`-Companion-Reihenfolge auf `A1181`) und der
  `AHCI`/`NVMe`-Teil von `storage-drv.elf` (`VT-d` Dom 3) direkt nach dem PCI-Scan zeitgleich gestartet (mit
  spätem USB-BOT-Rebind über `OP_BLK_REBIND_USB = 0x0011`) sowie die 8 Utilities per I/O-‖-CPU-Pipeline bzw.
  synchronem `coreutils.elf` + asynchroner Hintergrund-Discovery der restlichen 7 Utilities nach HUD-Start
  entkoppelt. Harte Abhängigkeiten (`mm::init` → `ACPI/SMP` → `VT-d` → `PCI-Scan`, `EHCI -> OHCI` auf `A1181`,
  `/boot/efi` vor Utility-Lesen) sowie die Lock-Hierarchie (`KernelLockRank`), das `16-KiB`-Stack-Budget und
  die QEMU-Smoke-Matrix (`-smp 1`, `-smp 2`, `-smp 4,cores=2,threads=2`, `intel-iommu`) bleiben strikt gewahrt
  (Detailplan: [`docs/research/parallel-boot-steps-plan.md`](research/parallel-boot-steps-plan.md)).

---

## 3. `[SEC]` Sicherheit & Signierung

### `P2` – Durchgängige In-Image-Signaturprüfung
- [ ] **Ed25519-Signatur auch für Kernel-Images direkt als `ELF64`-Note ablegen (`.note.ferrum.sig`):**
  ([#38](https://github.com/stefc/ferrum/issues/38))
  Alle 8 Ring-3-Utilities unter `/boot/efi/EFI/FERRUM/*.elf` tragen ihre Ed25519-Signatur (`PT_NOTE`
  `SIG1`/`APP1`) seit M11 direkt im `ELF64`-Binary, während
  [`scripts/pack-kernel.py`](../scripts/pack-kernel.py) die Kernel-Signatur weiter nur im äußeren
  `FRLZ4K\0\x02`-Container (`88 B`) kapselt. *Ziel:* Optionale `PT_NOTE`-Prüfung direkt im entpackten
  `kernel.<modell>` (`crates/boot`) samt Tamper-Negativtests ergänzen.
- [ ] **Wechselseitige Ed25519-Bootloader-Signatur im PE/COFF-Header (`DataDirectory[4]` + `.fsig`) &
  Kernel-Gegenprüfung (`REQUIRE_SIGNED=1`):** ([#10](https://github.com/stefc/ferrum/issues/10))
  Aktuell prüft [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) im Release-Build
  (`require-signed-kernel`) zwar die `FRLZ4K v2`-Signatur des Kernels, umgekehrt akzeptiert
  [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs) aber noch jeden aufrufenden Bootloader ohne
  Gegenprüfung (etwa ein veraltetes `System/Library/CoreServices/boot.efi` oder ein manipuliertes
  `BOOTX64.EFI`/`BOOTIA32.EFI`). Ein neues Skript `scripts/sign-efi.py` verankert die Ed25519-Signatur dual im
  PE/COFF-Image — als gemappte Read-Only-Section `.fsig` (`FRPESIG v1`) für die sofortige de-relozierte
  In-Memory-Prüfung vor `mm::reclaim_boot_code_memory` (Phase A) sowie als `WIN_CERTIFICATE` in
  `OptionalHeader.DataDirectory[4]` für die Volldatei-Gegenprüfung über `/boot/efi` (Phase B). In der
  Entwicklungsphase und regulären CI (`REQUIRE_SIGNED=0`) bleibt weiterhin alles komplett unsigniert ohne
  Bootzeit-Overhead, während `REQUIRE_SIGNED=1` in
  [`.github/workflows/release.yml`](../.github/workflows/release.yml) beide Richtungen
  (`require-signed-kernel` + `require-signed-bootloader`) gleichzeitig aktiviert. Detailplan:
  [`docs/research/bootloader-signing-plan.md`](research/bootloader-signing-plan.md) (Visualisierung:
  [`assets/bootloader-pe-signing-sequence.png`](../assets/bootloader-pe-signing-sequence.png)).
- [ ] **Wechselseitige Release-SemVer-Prüfung (`PE/COFF .fver` ↔ `ELF64 PT_NOTE`) & dreiteilige Version unter
  dem Volume-Icon:** ([#13](https://github.com/stefc/ferrum/issues/13))
  Bislang betten [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) und
  [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs) den Versionsstring `FERRUM_VERSION`
  (`<major>.<minor>.<git_height>+<hash>`) nur für Textausgaben ein, ohne wechselseitig zu prüfen, dass
  Bootloader und Kernel aus exakt demselben Release-Build stammen, und `.disk_label` unter dem
  Apple-EFI-Volume-Icon nutzt hartcodierte Strings. *Ziel:* Ein `#![forbid(unsafe_code)]`-Modul
  `crates/common/src/version_check.rs` verankert einen 64-Byte-`FerrumVersionRecord` statisch im PE/COFF-Image
  (`.fver`) sowie als `@note`-Sektion `.note.ferrum.version` (`PT_NOTE` `"FVER"`) im `ELF64`-Kernel. Im
  Release-Profil verweigert `ferrum-boot` den Aufruf eines Kernels mit abweichender `PT_NOTE`-SemVer, während
  `ferrum-kernel` den PE-Header seines Aufrufers im RAM gegenprüft und bei Konflikt mit lila Krabbe
  (`BOOT VERSION MISMATCH`) anhält. Zusätzlich leitet `scripts/version-info.py` den dreiteiligen SemVer-Teil
  automatisch für `.disk_label` / `.disk_label_2x` ab (Detailplan:
  [`docs/research/version-check-plan.md`](research/version-check-plan.md), Visualisierung:
  [`assets/bootloader-kernel-version-sequence.png`](../assets/bootloader-kernel-version-sequence.png)).

---

## 4. `[UX]` Dokumentation, Terminal, Grafik & „Forge Glass“

### `P1` – Referenzdokumentation
- [ ] **`[UX-11]` Benutzerhandbuch unter `docs/manual/` (Shell-Befehle, Keyboard-Shortcuts &
  `:vim`-Befehlszeile, Aufwand `S–M` `→`
  [`M14`](roadmap.md#sprint-14--basis-befehle-und-release-v10-woche-4042)):**
  ([#17](https://github.com/stefc/ferrum/issues/17))
  Bislang existiert kein Verzeichnis `docs/manual/`, sodass die `65` Applets aus den 8 Ring-3-Utilities
  (`crates/*/applets.txt`), die geschützten Ring-0-Builtins (`run`, `watch`, `trap`, `>`/`>>`), alle
  Tastenkombinationen ([`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs),
  [`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs),
  [`crates/kernel/src/hud/`](../crates/kernel/src/hud)) sowie die `:vim`-Prompt-Befehle
  ([`crates/kernel/src/tty/vim_cmd.rs`](../crates/kernel/src/tty/vim_cmd.rs)) nur verstreut dokumentiert sind.
  *Ziel:* Kompaktes deutsches Nachschlagewerk mit gruppierten Shell-Befehlen samt Parametern/Kurzbeschreibung,
  allen Keyboard-Shortcuts und `:vim`-Referenz, vollständig abgeglichen gegen den Code ohne lokale
  Benutzerpfade.

### `P2` – Terminal, Diagnose, Container, Installer & Hardware-Display-Planes
- [ ] **`[UX-12]` Automatisches Kernel-Boot-Timing-Log auf dem Bootstick (`/mnt/data` `exFAT` & `BootInfo` v9,
  Aufwand `S`):** ([#58](https://github.com/stefc/ferrum/issues/58))
  Aktuell landen auf dem `FERRUMOS`-USB-Stick nur die Bootloader-Logs (`<MODELL>-<TS>-boot.log`) auf Partition
  1 (`/boot/efi`, `FAT32` strikt Read-Only), während die im Kernel bereits per `RDTSC` in
  `BOOT_STAGE_TIMELINE` (`11` Phasen) gemessenen Kernel-Bootup-Zeiten
  ([`crates/kernel/src/services.rs`](../crates/kernel/src/services.rs),
  [`crates/kernel/src/shell/bootchart.rs`](../crates/kernel/src/shell/bootchart.rs)) bislang nur im RAM
  (`bootchart`), auf `COM1` und 1-Byte-quantisiert im NVRAM vorliegen. *Ziel:* Unmittelbar nach
  `BootStage::UiSettled` (und `commit_nvram_and_log`, also ohne Verfälschung von
  `kernel_ready_ms`/`ui_settled_ms`) persistiert ein schlanker Helper `maybe_persist_kernel_boot_log`
  (`#[inline(never)]`, `< 1 KiB` Stack) die komplette Boot-Timeline automatisch als reines ASCII-Log
  `<MODELL>-<YYYYMMDD-HHMMSS>-kernel.log` auf `/mnt/data` (`FERRUM-DATA`, exklusiv per `WriteGuardMode`
  entsperrt). Über die zwei `reserved`-`u64`-Slots von `BootInfo` (`ABI v9`, weiterhin `400 B` Cross-Bitness)
  reicht `ferrum-boot` seinen exakten `EFI_TIME`-Zeitstempel sowie die Pre-Handoff-Dauern durch, sodass
  `*-boot.log` (Part 1) und `*-kernel.log` (Part 2) exakt paarweise korrelieren. Auf Medien ohne `/mnt/data`
  (`exFAT rw`) erfolgt ein sauberer, nicht-fataler Skip (`[BOOTLOG] skip`), während Host-Tests,
  `check-stack-sizes.py` und die Dual-`FAT32`/`exFAT`-QEMU-Smoke-Matrix die Persistenz samt `flush_disk()`
  absichern (Detailplan: [`docs/research/kernel-bootlog-plan.md`](research/kernel-bootlog-plan.md),
  Visualisierung:
  [`assets/kernel-bootlog-sequence.png`](../assets/kernel-bootlog-sequence.png)).
- [ ] **`[UX-10]` ZIP-basiertes `.App`-Containerformat im VFS (`Magic-Probe`, Cleanroom RFC-1951-Inflate &
  Read-Only-Ordner, Aufwand `M`):** ([#14](https://github.com/stefc/ferrum/issues/14))
  Bislang behandelt das VFS sämtliche Dateien auf dem Bootlaufwerk (`/boot/efi`, `FAT32 ro`) flach als
  reguläre `FsNodeKind::File`-Einträge, ohne gebündelte Anwendungspakete als navigierbare Verzeichnisbäume
  abbilden zu können. Ein neues Cleanroom-`#![no_std]`-Modul `crates/hal-fs/src/zip_app/` (`0 B` in
  `ferrum-boot`) erkennt `.App`-Dateien mit gültigem 4-Byte-ZIP-Magic-Header beim Eltern-`ls` als
  `FsNodeKind::Directory` und parst `EOCD` + Central Directory samt `Stored` und RFC-1951-`Deflate` erst lazy
  beim `cd`, `ls`, `stat` oder `cat`. Heap-allozierte Huffman-Tabellen (`< 1 KiB` Stack-Frame), ein
  `1-Slot`-Payload-Cache (`<= 8 MiB`) sowie strikte Zip-Slip-/Zip-Bomb-Grenzen sichern die Nutzung in Ring 3
  ab. Sämtliche Schreib- und Löschzugriffe im Container-Inneren brechen deterministisch mit
  `FsError::ReadOnlyAppContainer` ab (Detailplan:
  [`docs/research/app-container-plan.md`](research/app-container-plan.md),
  Visualisierung: [`assets/app-container-vfs-sequence.png`](../assets/app-container-vfs-sequence.png)).
- [ ] **`[UX-14]` USB-exklusives `install`-Applet (ESP-Backup + `/EFI/FerrumOS/`, `1-GiB`-exFAT-Root `/` &
  Apple-EFI-NVRAM, Aufwand `L`):** ([#62](https://github.com/stefc/ferrum/issues/62))
  Ein eigenständiges, nur auf dem USB-Stick ausgeliefertes Ring-3-Binary (`/EFI/FERRUM/install.elf`)
  installiert ϜerrumΩΣ per Pflichtparameter `install <blockdev>` auf ein anderes Ziellaufwerk, sichert bei
  vorhandener ESP ein bestehendes `BOOTX64.EFI` als `.bak`, legt Kernel/Fonts/Utilities/Treiber unter
  `/EFI/FerrumOS/` ab und formatiert daneben eine `1 GiB` große `exFAT`-Partition (`FerrumOS`) als neuen
  Root-Mount `/` (ohne `install.elf` mitzukopieren). Da `ferrum-hal-fs::fat32` derzeit rein lesend ist,
  `storage-drv/src/wprot.rs` ESP- und Apple-Partitionen strikt schützt und `hal-nvram` bisher nur
  `FERRUM_CONFIG_GUID` schreibt, ergänzt der Entwurf einen isolierten ESP-/exFAT-Installer-Pfad (unter
  Beibehalt des `Apple-APFS`/`HFS+`-Schutzes), `\EFI\FerrumOS\`-Auflösung in `ferrum-boot` sowie das Setzen
  der Apple-EFI-NVRAM-Variable `efi-boot-device-data` (`7C436110-...`, Ziel-ESP-GPT-GUID) mit anschließendem
  Reboot (vgl. `[TD-26]` [#49](https://github.com/stefc/ferrum/issues/49)). Vollständiger Detailplan:
  [`docs/research/install-applet-plan.md`](research/install-applet-plan.md) (Visualisierung:
  [`assets/install-applet-sequence.png`](../assets/install-applet-sequence.png)).
- [ ] **`[UX-15]` `fsutils`-Applet `mkfs.exfat` (GPT-Volume mit `exFAT` & Label formatieren,
  POSIX-Standardstruktur
  & ausführliche Ordner-Doku, Aufwand `M`):** ([#64](https://github.com/stefc/ferrum/issues/64))
  Aktuell bietet [`crates/fsutils/applets.txt`](../crates/fsutils/applets.txt) `15` Dateisystem-Applets
  (`pwd`..`rmdir`) und [`crates/hal-fs/src/exfat/`](../crates/hal-fs/src/exfat) einen
  Read/Write-exFAT-Treiber,
  aber noch kein Werkzeug, um eine GPT-Partition direkt unter ϜerrumΩΣ mit `exFAT`, Volume-Label und der
  minimalen POSIX-Grundstruktur zu formatieren. *Ziel:* Ein neues Ring-3-Applet **`mkfs.exfat`**
  (`mkfs.exfat -L <label> <partition>`, `CAP_BIT_VFS_ADMIN` in `fsutils.elf`, gespeist von einem
  Cleanroom-`#![no_std]`-Formatter `crates/hal-fs/src/exfat/format.rs` mit Main-/Backup-Boot-Region,
  `BootChecksum`, Allocation-Bitmap `0x81`, Up-Case `0x82` und `<= 11`-Zeichen-UTF-16LE-Label `0x83`)
  formatiert gezielt entsperrte GPT-Datenpartitionen (`512 B` & `4Kn`) und legt anschließend per sofortigem
  Self-Mount die realen Standard-Verzeichnisse **`boot/efi`**, **`bin/`**, **`etc/`**, **`root/`**,
  **`var/log/`** und **`mnt/`** an (ohne Pseudo-Verzeichnisse wie `/dev`, `/tmp`, `/run`, `/sys` auf Platte zu
  schreiben). Die doppelte `WPROT`-Schranke
  ([`crates/storage-drv/src/wprot.rs`](../crates/storage-drv/src/wprot.rs))
  blockiert weiterhin ausnahmslos `Apple-APFS`, `Apple-HFS+`, `Apple-CoreStorage`, `Apple-Boot` und
  `EFI-System` (`ERRNO_WRITE_PROTECTED`), während ein Unmount-Check, LBA-Anzeige und interaktive
  Partitionsnamen-Bestätigung versehentliches Formatieren ausschließen (dient zugleich als wiederverwendbare
  Basis für `[UX-14]` / [#62](https://github.com/stefc/ferrum/issues/62)). Ergänzend entsteht eine
  ausführliche
  Verzeichnisbaum-Dokumentation (`docs/arch/filesystem-hierarchy.md`, verlinkt in `README.md` und `[UX-11]`),
  die Zweck, Rechte, typische Inhalte und Abgrenzung zu virtuellen Pseudo-Verzeichnissen für jeden einzelnen
  Ordner beschreibt; Host-Unit-Tests, `WPROT`-Negativtests und `fsck.exfat` im QEMU-Dual-Partition-Lauf
  sichern
  die Konformität ab (Detailplan: [`docs/research/mkfs-exfat-plan.md`](research/mkfs-exfat-plan.md)).
- [ ] **`[UX-16]` `gpt`-Tool um Anlegen & Löschen von GPT-Partitionen erweitern (`sgdisk`-analog,
  SSD-Installationsvorbereitung, Aufwand `M`):** ([#65](https://github.com/stefc/ferrum/issues/65))
  Aktuell ist das Ring-3-Applet `gpt` in `hwutils.elf`
  ([`crates/hwutils/src/main.rs`](../crates/hwutils/src/main.rs), Capability `0x00040001`) rein lesend und
  [`crates/hal-storage/src/gpt.rs`](../crates/hal-storage/src/gpt.rs) bietet zwar einen IEEE-CRC32-geprüften
  GPT-Parser für `512 B` und `4Kn`, aber noch keinen GPT-Writer zum Erzeugen oder Entfernen von Partitionen.
  *Ziel:* Das `gpt`-Tool wird im Cleanroom-Entwurf analog zum Linux-Werkzeug `sgdisk` um Schreib- und
  Prüfoperationen erweitert (`-p` Druck samt Lückenanzeige, `-v` Integritätsprüfung, `-n <nr>:<start>:<ende>`
  zum Anlegen mit `1-MiB`-Alignment sowie `+512M`/`+1G`-Größen, `-d <nr>` zum Löschen, `-c <nr>:<name>` zum
  Umbenennen, `-t <nr>:<typ>` für Typ-GUIDs wie `0700`/`8300`/`ef00`/`ferrum` sowie `--dry-run`), sodass eine
  Ziel-SSD direkt unter ϜerrumΩΣ für die Installation vorbereitet werden kann. Schreibende Operationen laufen
  ausschließlich über neue, durch `CAP_BIT_HW_CTRL` geschützte `storage-drv.elf`-Opcodes und ein neues
  `#![no_std]`-Modul `crates/hal-storage/src/gpt_write.rs`, das Backup- vor Primary-GPT-Header/Entry-Array mit
  frischem IEEE-CRC32 und `flush_disk()` atomar fortschreibt, eine Live-Re-Probe anstößt und per harter
  `WPROT`-Schranke ([`crates/storage-drv/src/wprot.rs`](../crates/storage-drv/src/wprot.rs)) das Löschen,
  Überschreiben oder Verändern von `Apple-APFS`-, `Apple-HFS+`-, `Apple-CoreStorage`-, `Apple-Boot`-,
  `EFI-System`-, gemounteten oder Boot-USB-Partitionen kategorisch blockiert. Damit schließt das Ticket die
  Vorbereitungskette vor `mkfs.exfat` (`[UX-15]` / [#64](https://github.com/stefc/ferrum/issues/64)) und dem
  SSD-Installer (`[UX-14]` / [#62](https://github.com/stefc/ferrum/issues/62)), abgesichert durch
  Host-Unit-Tests für `512 B`/`4Kn`, `WPROT`-Negativtests sowie QEMU-Roundtrip-Prüfungen mit `sgdisk -v`
  (Detailplan: [`docs/research/gpt-partition-edit-plan.md`](research/gpt-partition-edit-plan.md)).
- [ ] **Echter Hardware-3-Plane-Display-Flip:** ([#25](https://github.com/stefc/ferrum/issues/25))
  Direkte Intel-Gen7-/Gen9-Display-Plane-Programmierung (`Primary` / `SpriteOverlay` / `Cursor`) statt reinem
  `SoftPipe`-Compositing (später `ARGB8888` Universal Planes auf `A1708`).

### `P3` – Visuelle Verfeinerung
- [ ] **Physische Cursor-Animation (`Home` / `End`) & pulsierende größere Aura:**
  ([#37](https://github.com/stefc/ferrum/issues/37))
  Getrennte logische Cursorposition ([`crates/kernel/src/tty/ldisc.rs`](../crates/kernel/src/tty/ldisc.rs))
  und visuelle Sub-Pixel-Position (`120 Hz` `RDTSC`, Ease-In + magnetischer Snap) mit kontrastinvertierender
  aktiver Zelle und pulsierender Glow-Aura samt erweiterter RAM-Backbuffer-Dirty-Rect-Restauration.

---

## 5. `[INPUT]` / `[PWR]` / `[NVRAM]` Tastatur, Power & Backlight

### `P2` – MacBook-Alltagsfunktionen
- [ ] **`Fn + F1` / `Fn + F2` Bildschirmhelligkeit mit NVRAM-Persistenz (`DisplayBrightness`, `NVRAM_SPEC.md`
  `v1.1`):** ([#33](https://github.com/stefc/ferrum/issues/33))
  Modellspezifischen Backlight-Pfad (Intel iGPU PWM auf `A1278`–`A1502`, SMC/NV-PWM auf `A1181`, No-Op in
  QEMU) und gedebouncte `1-B`-Variable `DisplayBrightness` (`BRIGHTNESS_MIN_BOOT = 0x10`) gemäß
  [`docs/spec/NVRAM_SPEC.md` §6](spec/NVRAM_SPEC.md) umsetzen.
- [ ] **`Fn + PowerOn` für kontrollierten `ACPI S5 Poweroff`:**
  ([#32](https://github.com/stefc/ferrum/issues/32))
  `PM1a/b_STS.PWRBTN_STS` (strikt `RW1C`!) und HID-Power-Usages mit `apple_fn` verknüpfen, damit kurzes Tippen
  auf `Power` nicht versehentlich abschaltet und gehaltenes `Fn + PowerOn` Audio stoppt, NVRAM flusht und
  [`arch::power::poweroff`](../crates/kernel/src/arch/power.rs) ausführt.
- [ ] **`NVRAM_SPEC.md` `v1.2` um persistentes `KeyboardLayout` (`1 B`) erweitern + historische
  Layout-ID-Tabelle:** ([#30](https://github.com/stefc/ferrum/issues/30))
  Da Apple-Topcases (`05AC:*`) für fast alle europäischen ISO-Tastaturen pauschal `bCountryCode = 13` melden,
  eine fünfte `1-B`-EFI-Variable `KeyboardLayout` (`2 Bit` Matrix + `6 Bit` ID, optional Read-Only-Fallback
  auf `prev-lang:kbd`) sowie eine historische Layout-ID-Tabelle ergänzen (`FERRUM_BOOT_ABI_VERSION`-Bump).

### `P3` – Eingabekomfort
- [ ] **Komfort-Umlaute, `ß` & `€` auf US-Tastaturen (`Right Fn`/`Opt` + `a/o/u/e`, Ultra-Fast-`ss` → `ß`,
  `"A` → `Ä`):** ([#31](https://github.com/stefc/ferrum/issues/31))
  Drei optionale, shell-sichere Eingabewege für die im `GlyphAtlas` bereits gebackenen Zeichen
  (`ä ö ü Ä Ö Ü ß €`) über `Right Option`/`apple_fn`, eng getaktetes Double-Tap-`ss` (`<= 90..120 ms`, nur
  echte `Press`-Events) und `DeadKey::Diaeresis` (`"h` → `"h`).

---

## 6. `[HW]` Echte Hardware-Verifikation & Modell-Erweiterungen (`A1181`..`A1502`)

### `P1` – Offene Hardware-Detailtests auf `A1278`, `A1425` und `A1502`
- [ ] **`[TD-24]` Hardware-Regression M10-Post-Test-Fixes auf `A1278`/`A1425`/`A1502`:**
  ([#48](https://github.com/stefc/ferrum/issues/48))
  End-to-End-Boot und `ipcbench` auf `v0.11.1` sind für alle 4 Modelle bestätigt
  (`[TD-29]`/[#52](https://github.com/stefc/ferrum/issues/52)); offen bleibt die gezielte Einzelprüfung der
  M10-Spezialbefehle (u. a. `A1502` Audio-Handoff/Footer/`hlt`-Wächter/SMC sowie `bootchart`, `battery`,
  `ptwalk`, `Fn+↑/↓`) auf `A1278`, `A1425` und `A1502`.
- [ ] **MacBook-Tastenkombinationen für `PgUp` / `PgDn` (`Fn+↑/↓`) & `Shift+↑/↓` auf echter Hardware:**
  ([#43](https://github.com/stefc/ferrum/issues/43))
  Software-Zuordnung (`apple_fn`, `raw[8] & 0x01`) liegt in
  [`crates/kernel/src/input/keymap.rs`](../crates/kernel/src/input/keymap.rs) und `hud/` vor (vgl. `[UX-02]`);
  physische Verifikation auf MacBook-Tastaturen steht noch aus.
- [ ] **Echte MacBook-Hardware-Verifikation (M5):** ([#28](https://github.com/stefc/ferrum/issues/28))
  Dokumentierter Gesamttest von ACPI-Parser, PIC/LAPIC/IOAPIC, HPET-1000-Hz-Timer, Zero-SIMD-IRQs,
  `reboot`/`poweroff` und lokaler Zeitzone auf `A1181`, `A1278`, `A1425` und `A1502`.

### `P2` – 32-Bit-EFI & ältere `A1181`-Revisionen (`MacBook2,1–4,1`)
- [ ] **32-Bit-EFI-NVRAM-Schreibpfad (`MacBook2,1`):** ([#20](https://github.com/stefc/ferrum/issues/20))
  Mixed-Mode-64→32-Bit-Thunk (oder ESP-Fallback-Persistenz) für `SetVariable` auf 32-Bit-EFI-Geräten (aktuell
  read-only Preload in `BOOTIA32.EFI`).
- [ ] **End-to-End-Test auf 32-Bit-EFI (`OVMF32.fd` / `MacBook2,1`):**
  ([#22](https://github.com/stefc/ferrum/issues/22))
  Verifikation von `BOOTIA32.EFI` → `trampoline32.rs` → `kernel.a1181` inkl. GMA-950-`UGA_DRAW` und
  Pipe-B-Stride.
- [ ] **Ältere `A1181`-Audio-Hardware (`ICH7-M` / `ICH8-M` + `STAC9221`):**
  ([#21](https://github.com/stefc/ferrum/issues/21))
  Unterstützung für `8086:27D8` / `8086:284B` + SigmaTel `STAC9221` (`MacBook2,1–4,1`; `MacBook5,2`
  `MCP79`/`ALC885` ist bereits bestätigt).

### `P3` – Niedrige Priorität
- [ ] **Startup-Manager-Label auf `MacBook5,2` (`MB52.0088`, EFI `0x0001000A` — Prio: niedrig):**
  ([#23](https://github.com/stefc/ferrum/issues/23))
  Ein 10-Varianten-Test auf echtem `A1181` bestätigte, dass die 2009er Firmware jede ungeblesste
  FAT32-Partition pauschal mit `"EFI Boot"` beschriftet und `/.disk_label` nur bei aktivem Port-Blessing
  (`efi-boot-device`) lädt. *Optionale Idee:* Statische ~4-MiB-Read-Only-`HFS+`-Booter-Partition mit
  `finderInfo[0]`/`[1]`-Blessing, während Kernel und Ring-3-Utilities weiterhin von FAT32 geladen werden.

---

## 7. `[AUDIO]` / `[CLOCK]` Optionale Erweiterungen

### `P3` – Optional
- [ ] **DDSP-Referenz-WAV-Optimierung (Stufe A) & Ausbaustufe B:**
  ([#24](https://github.com/stefc/ferrum/issues/24))
  Stage-A-Parameter ([`tools/audio-ddsp/`](../tools/audio-ddsp),
  [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs)) gezielt gegen lokale
  48-kHz-Referenzaufnahmen optimieren.
  - [ ] **Ausbaustufe B (optional, siehe [#24](https://github.com/stefc/ferrum/issues/24)):** Zeitvariante /
    per-Note-Hüllkurven- oder Filterparameter, sofern der zusätzliche Speicherbedarf im `no_std`-Binary
    gerechtfertigt ist.
- [ ] **Optionale Erweiterung der TZ-Regionen:** ([#27](https://github.com/stefc/ferrum/issues/27))
  Bei Bedarf weitere feingranulare IANA-Zeitzonen-Regionen bzw. externe `tzdb.bin`-Unterstützung über die ESP
  ergänzen.
