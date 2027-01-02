---
name: qa
description: >-
  Use this skill when building, verifying, QEMU/OVMF-testing, or closing out a FerrumOS
  milestone (M8+): dual-EFI/kernel builds (`kernel.ld` rebuilds, host clippy `--lib`),
  GPT/FAT32 images (`scripts/make-usb-img.sh`, `.VolumeIcon.icns`, `.disk_label*`),
  Intel-HDA/MacBook audio quirks (`A1181`..`A1502`), GOP bootscreen/`boot.log`/
  `<MODELL>-hardware.yaml`, stack & call-chain checks, Ed25519 `FRLZ4K v2` tamper tests,
  dual-partition `FAT32`+`exFAT` USB tests, Core-2-Duo ISA audits, `make test-qemu-smoke`
  (`-smp 1` & `-smp 2`), OR finishing/closing out a milestone via `Gemini 4 Neon (Medium)`
  (`/qa`, `/ferrum-milestone-closeout`, Top-5 Tech Debt issues,
  `docs/report/milestone-<N>-abschlussbericht.md`, `docs/topics/vX.Y.Z.md`,
  `docs/roadmap.md`, GitHub milestone close, green CI on `dev`, and handoff to `devop`).
---

# FerrumOS Qualitätssicherung, QEMU-Tests & Milestone-Closeout (`qa`)

Zentrales Runbook für **Verifikation & Milestone-Abschluss** in `stefc/ferrum`:
- **Teil A (§1–§8): Build-, Image- & QEMU/OVMF-Verifikation** — projektspezifische Build-, Stack-, ISA-,
  Audio-, Image- und QEMU-Checks (ergänzt den globalen Host-Skill `rust-uefi-qemu-testing` für
  Rust-Nightly-`PATH`, QEMU-`vvfat`, CachyOS-OVMF-Pfade und `pflash`-`readonly=on`).
- **Teil B (§9–§15): Milestone-Abschluss (`Closeout`, ehem. `ferrum-milestone-closeout`)** — verbindlicher
  Abschluss eines Milestones (`M8+`) auf `dev` durch `Gemini 4 Neon (Medium)` inkl. Top-5-Tech-Debt-Issues,
  Abschlussbericht, `docs/topics/vX.Y.Z.md`, `docs/roadmap.md`, GitHub-Milestone-Abschluss, grünem `dev`-CI
  und Übergabe an `devop`.

---

# Teil A: Build-, Image- & QEMU/OVMF-Verifikation

**Modellwahl für mechanische Gate-Läufe:** Das Ausführen und Zusammenfassen fester Befehle (`make
check/test/clippy`, `check-stack-sizes.py`, `check-driver-isolation.py`, `verify-ferrum.py`,
`smoke-test-qemu.py`) bevorzugt an einen Subagenten mit **`Gemini Helium (Low)`** auslagern.

## 1. FerrumOS-Build- & Target-Fallen

```bash
make fmt
make test
make clippy
make esp-release
make image-release
```

- `ferrum-boot` baut dual über `targets/x86_64-unknown-uefi-sse2.json` → `target/ferrumOs.efi64`
  und `targets/i686-unknown-uefi-sse2.json` → `target/ferrumOs.efi32`
  (`-Z json-target-spec -Z build-std=core,alloc,compiler_builtins -Z build-std-features=compiler-builtins-mem`).
- Die `Makefile`-Ziele erzeugen zusätzlich `target/kernels/kernel.a1181|a1278|a1425|a1502`
  und halten `target/esp/EFI/BOOT/` synchron.
- **Linker-Skript-Rebuild:** Änderungen an `crates/kernel/kernel.ld` lösen in Cargo allein kein
  Relink von `ferrum-kernel` aus → vorher `touch crates/kernel/src/main.rs`.
- **Host-Clippy für `ferrum-kernel`:** Auf dem Host immer `--lib` angeben
  (`cargo clippy -p ferrum-kernel --lib -- -D warnings`), nicht `--bin` (ohne Bare-Metal-Target
  fehlt `#[global_allocator]`).
- **Stale-`OUT_DIR`-Schutz nach `git checkout` / A/B-Benchmarks:** Nach einem Branch- oder
  Commit-Wechsel in einem warmen Worktree prüfen, dass der eingebettete Versions-Hash (`version`)
  mit `HEAD` übereinstimmt — andernfalls neben dem Textstring zusätzlich die `kernel.a*`-Größen
  gegen den erwarteten Commit abgleichen (oder `build.rs`-Output gezielt neu erzeugen).

## 2. GPT/FAT32-Image (`scripts/make-usb-img.sh`)

```bash
./scripts/make-usb-img.sh target/ferrumOs.efi64 target/ferrumos.img a1278
parted -s target/ferrumos.img unit s print
mdir -i target/ferrumos.img@@1048576 ::/EFI/BOOT
mtype -i target/ferrumos.img@@1048576 ::/FERRUM.TXT
```

- Startsektor `2048` → Byte-Offset `1048576`.
- Unter `::/EFI/BOOT/` müssen `BOOTX64.EFI`, `BOOTIA32.EFI`,
  `kernel.a1181|a1278|a1425|a1502` sowie `.disk_label*` liegen.
- **Core-2-Duo-ISA-Test & lokales OVMF:** Ohne lokales `ia32`-OVMF-FD für Core-2-Duo-Prüfungen
  ohne AVX `qemu-system-x86_64 -machine q35 -cpu core2duo -m 512M` (TCG ohne `-enable-kvm`) nutzen.

## 3. Verifizierte Intel-HDA- & MacBook-Audio-Fallen (QEMU & Hardware)

- **Multi-Controller-Scan (PCH vor HDMI):** Auf Haswell/Broadwell-MacBooks (z. B. `A1502`)
  zuerst PCH-IDs (`8086:1C20`, `1E20`, `8C20`, `9C20`, `9CA0`) wählen und Intel-HDMI-Audio
  (`0A0C`, `0C0C`, `0D0C`, `160C`) überspringen – sonst landet die Suche auf `[00:03.0] 8086:160C`
  statt `[00:1B.0] 8086:9CA0`.
- **Power-Wakeup (`D3hot → D0`):** PCI Power Management Capability (`0x01`) suchen, `PMCSR` auf
  `D0` schalten und ~10 ms warten, bevor HDA-Register genutzt werden (behebt CORB/RIRB-Timeout auf `A1502`).
- **Sauberer Reset & Stop-Waits:** `STATESTS` per W1C (`0x7FFF`) **vor** `GCTL.CRST=0` löschen;
  beim Reset und in `CorbRirb::init()` explizit warten, bis `CORBRUN`/`RIRBRUN` (Bit 1) `0` sind.
- **Immediate-Command-Diagnose (`ICOI`/`ICII`/`ICIS` = `0x60`/`0x64`/`0x68`):**
  Fallback-/Probe-Schnittstelle, wenn CORB/RIRB `0000:0000` liefert.
- **`RINTCNT` (`0x5A`):** `0x00FF` verwenden (`0` blockiert CORB in QEMU komplett, `1` stoppt nach
  dem ersten Verb); nach jeder gelesenen Antwort `RIRBSTS` (`0x5D`) mit `0x05` quittieren.
- **`CORBCTL` (`0x4C`) / `RIRBCTL` (`0x5C`):** zwingend als **8-Bit** (`u8`) schreiben, sonst
  überschreibt ein `u32`-Write `CORBSIZE`/`RIRBSIZE`.
- **Bus-Master-DMA / VT-d auf Haswell+ Macs (`EFI_PCI_IO_PROTOCOL`):** Rohes `AllocatePages`
  funktioniert auf Ivy Bridge (`A1278`, `A1425`), wird aber auf Haswell/Broadwell/Kaby Lake
  (`11,1`, `12,1`, `14,1`) vom Apple-EFI-IOMMU/VT-d blockiert (`CORBSTS.CMEI=1`, `LPIB_2ms=0`,
  Fallback auf IC). Lösung: `EFI_PCI_IO_PROTOCOL::AllocateBuffer` + `Map(BusMasterCommonBuffer)`
  mit getrennter `cpu_addr` (CPU/Cache-Flush) und `dma_addr` (Hardware-Register/`BDL`).
- **`EfiBootServicesData` (`4`) für `PciIo::AllocateBuffer`:** `EfiLoaderData` (`2`) liefert in
  OVMF `EFI_INVALID_PARAMETER` (`0x8000000000000002`); zwingend `EFI_BOOT_SERVICES_DATA` (`4`) übergeben.
- **DMA-Kohärenz auf echtem Intel PCH (`8086:1E20`):** PCI-Register `0x44` (`TCSEL`) auf `TC0`
  (`& !0x07`) setzen und `PCM`, `CORB`, `RIRB`, `BDL` per `clflush` + `mfence` flushen.
- **24-Bit-sicheres `SD_CTL`-Schreiben:** `SD_CTL` als einzelnes `u32` mit `& 0x00FF_FFFF`
  schreiben (keine separaten `u16`/`u8`-Writes), um die RW1C-Bits in `SD_STS` (Byte 3) nicht
  unbeabsichtigt zu löschen.
- **`ExitBootServices()`-Reset auf `A1278` (`ctl=0xffffff lpib=4294967295`):** All-Ones-MMIO-Read
  nach dem Kernel-Sprung bedeutet, dass Apple EFI PCI `COMMAND` (`MSE`/`BME`), `BAR0` oder `PMCSR`
  (`D3hot`) deaktiviert hat. `ensure_pci_mmio_ready()` prüft dies und stellt Register nur bei
  tatsächlichem Reset wieder her.
- **IC-Fallback & `GET_SUBSYSTEM_ID`:** Vor Wechsel auf Immediate Commands CORB/RIRB stoppen
  (`stop_and_wait`) und `CORBSTS` (`0x01`) / `RIRBSTS` (`0x05`) per W1C löschen.
  `GET_SUBSYSTEM_ID` ist `(cad, 1, 0xF20, 0x00)` (nicht `0xF00/0x01`).
- **Codec-Auswahl:** Alle gesetzten Bits in `STATESTS` prüfen und Cirrus Logic (`0x1013:*`)
  bevorzugen (HDMI kann ebenfalls aktiv sein).
- **Apple-GPIO- & Codec-Fixups (live verifiziert):**
  - `CS4206`/`CS4207` (`1013:4206`/`4207`) → AFG-GPIO Mask/Dir/Data `0x0E` (auf **A1278**
    `MacBookPro9,2` & **A1425** `MacBookPro10,2` bestätigt).
  - `CS4208` (`1013:4208`, `SSID 106B:7B00`) → auf **A1502** `MacBookPro12,1` (`8086:9CA0`) mit
    `EFI_PCI_IO_PROTOCOL`, `GPIO=0x01` (Speaker) / `0x02` (Headphone), Mixer-/Selector-Unmute und
    `LPIB_2ms > 0` bestätigt. Hinweis: `8086:9CA0` meldet keine PCIe-Capability (`cap 0x0`);
    Legacy-Offset `0x78` (`0x800`) nur read-only loggen.
- **Bekannte MacBook-HDA-PCI-IDs:** `8086:1C20` (A1278 2011), `8086:1E20` (A1278 2012 / A1425),
  `8086:8C20` / `9C20` (A1502 2013/2014), `8086:9CA0` (A1502 2015), `10DE:0AC0` (A1181 `MacBook5,2`);
  QEMU: `8086:293E` / `2668`.
- **Nvidia MCP79 / `MacBook5,2` (`10DE:0AC0` + `ALC885`/`ALC889A`):** `CORBRP` Bit 15 löscht sich
  nach Schreiben von `0x8000` sofort selbst (`AZX_DCAPS_CORBRP_SELF_CLEAR`) – ohne Sonderfall
  bricht `CorbRirb::init()` ab (`RP=0x0 CTL=0x0/0x0 SZ=0x42/0x42`). Realtek `ALC885`/`ALC889A`
  (`10EC:0885`) ist mit `GPIO=0x03` (`SSID 0x106B:*`) auf echtem `MacBook5,2` bestätigt (`2,0 s`,
  `101 fps`).

## 4. `.VolumeIcon.icns` & `.disk_label*` prüfen

- `::/.VolumeIcon.icns` muss Legacy-Chunks (`it32`, `t8mk` – nötig für ältere Intel-Mac-EFIs)
  **und** PNG-Chunks (`ic07`, `ic08`) enthalten.
- `.disk_label` (`12 px`), `.disk_label_2x` (`24 px`) und `.disk_label.contentDetails` liegen mit
  gesetztem FAT-`Hidden`-Attribut (`+h`, `0x02`) an allen drei Apple-EFI-Suchpfaden:
  `::/` (ESP-Root), `::/EFI/BOOT/` sowie `::/System/Library/CoreServices/` (neben `boot.efi`).
  Wichtig für `MacBook5,2` (`MB52.0088`, EFI `0x0001000A`): Steckt der Stick in dem per
  `Ctrl+Enter` (`efi-boot-device`, inkl. `USB(Port,0)`) hinterlegten USB-Port, steht er im
  Startup-Manager an **1. Stelle** und lädt **`::/.disk_label` aus dem ESP-Root**; auf einem
  nicht geblessten Port landet FAT32-USB als generischer UEFI-Fallback (`"EFI Boot"`) an 2. Stelle.

## 5. GOP-Bootscreen, `boot.log`, `<MODELL>-hardware.yaml` & Boot-Tasten

```bash
LOGFILE=$(mdir -b -i /tmp/test.img@@1048576 ::/ | grep -i "boot.log" | head -n 1 | tr -d '\r')
test -n "$LOGFILE" && mtype -i /tmp/test.img@@1048576 "$LOGFILE" || echo "Kein boot.log gefunden"
# `<MODELL>-hardware.yaml` wird ausschließlich im `Esc`-Textmodus oder bei `F2` erzeugt:
mtype -i /tmp/test.img@@1048576 ::/QEMU-hardware.yaml | head -n 40
```

- **OVMF-Retina-Grenze:** Solange der Bootloader kein `GOP::SetMode` aufruft, bleibt OVMF trotz
  `-device virtio-vga,xres=2560,yres=1600` bei `1280×800`; Retina-Pfade (`height >= 1200`) müssen
  auf echter Hardware (`A1425`/`A1502`) über `boot.log` geprüft werden.
- **Boot-Tasten (`F8`/`F9`/`Del`) & GDT/IDT/TR-Check in QEMU:** Für `sendkey`-Fault-Tests erst auf
  `starting Boot` im Serial-Log warten und die Taste alle `60 ms` (`15×`) senden (`~180 ms`
  verpasst das frühe UEFI-Polling-Fenster). Im Normalboot per Monitor `info registers` prüfen,
  dass `GDT`, `IDT` und `TR` (`TSS64-busy`) im geladenen Kernelbereich liegen.
- **Echte USB-Logs lesen:** Pfade unter `/run/media/<user>/FERRUMOS/` sind in der Standard-Sandbox
  nicht lesbar; zum Inspizieren gezielt `BypassSandbox: true` nutzen.

## 6. Stack-Budget, Ed25519-Tamper-Test & QEMU-Q35-Dual-USB

- **Stack-Frame- & Call-Chain-Check nach Relink/Änderungen an `kernel.ld` oder großen Structs:**
  `python3 scripts/check-stack-sizes.py` prüft `__stack_top - __stack_bottom == 16384`,
  `<= 2.048 B` pro Frame, `kernel_main <= 1.536 B`, die Top-10-Frames **sowie** die statische
  Call-Chain-Tiefe aller Release-ELFs via `llvm-objdump` / `llvm-nm`. Auf `sort_by_key`
  (`driftsort_main` = `4.096 B`), `Box::new(Large::new())` und stackgroße Parser-/Formatter-Structs
  (z. B. `elfinfo`: besser `verify_elf64_into` direkt in einen Heap-Puffer statt Rückgabe per
  Value) achten (`sort_unstable_by_key` bzw. `alloc_zeroed` + `reset()` nutzen).
- **QEMU-Q35-Dual-USB ohne Speed-Mismatch-Warnung & aktiver EHCI-DMA-Test:**
  `-device usb-hub` (Full-Speed) nicht direkt an `ich9-usb-ehci1` (`ehci.0`, High-Speed) hängen
  (`Warning: speed mismatch`). Standard-Topologie (beachten: QEMU meldet `HCCPARAMS.AC64=0`, echte
  Intel-7-Series-EHCIs auf `A1278`/`A1425` nutzen `AC64=1` Appendix B `buffer_hi[5]`):
  `-device ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d -drive if=none,id=usbdisk,format=raw,file=/tmp/dummy-usb.raw -device usb-storage,bus=ehci.0,port=1,drive=usbdisk -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0,port=1 -device usb-tablet,bus=xhci.0,port=2`.
- **Ed25519-`FRLZ4K v2` 1-Bit-Tamper-Negativtest (auf Kopie!):**
  `mcopy -i /tmp/tampered.img@@1048576 ::/EFI/BOOT/kernel.a1278 /tmp/k`, Byte `120` (im
  LZ4-Payload nach dem 88-B-Header) mit `^= 0x01` kippen, zurückkopieren und QEMU starten → es
  darf **kein** `K`-Byte auf `COM1` erscheinen (Abbruch vor dem Entpacken).
- **Automatisierter Ring-3-Utility-Tamper-Negativtest (`EFI/FERRUM/*.elf`, `[TD-27]`):**
  `make test-qemu-tamper` (bzw.
  `cargo run --release --manifest-path tools/ferrum-smoke-qemu/Cargo.toml -- --image target/ferrumos.img --filter tamper`,
  auch Teil von
  `make test-qemu-smoke`) kopiert `target/ferrumos.img` isoliert in ein temporäres Verzeichnis,
  injiziert per `mcopy` drei 1-Bit-Flips (`PT_LOAD` in `coreutils.elf`, `SIG1` in `zz_badsig.elf`,
  `APP1`-Capabilities in `zz_badcap.elf`) und verifiziert Ende-zu-Ende über `COM1`, dass alle drei
  ELFs mit `Ed25519 signature verification failed` abgelehnt werden, während die übrigen `7`
  Utilities sauber ins HUD starten.

## 7. Dual-Partition-`FAT32`+`exFAT`-USB-Test in QEMU (ohne Root)

- Per `dd` die ESP aus `target/ferrumos.img` (ab Sektor `2048`, `126976` Sektoren) extrahieren,
  daneben eine leere `32-MiB`-Datei mit `mkfs.exfat -L FERRUM-DATA` formatieren und beide mit
  `parted -s <img.img> mklabel gpt mkpart FERRUMOS fat32 ... set 1 esp on mkpart FERRUM-DATA ...`
  in eine gemeinsame GPT-Datei setzen.
- Als Wechselmedium an `qemu-xhci` anhängen:
  `-drive if=none,id=usbstick,format=raw,file=<img.img> -device usb-storage,bus=xhci.0,port=2,drive=usbstick,removable=on`.
- Nach `write` + `cat` + `umount` die `exFAT`-Partition wieder per `dd` auslesen und mit
  `fsck.exfat -n` prüfen (`clean. directories ..., files ...`).

## 8. Verifikations-Gates

- *(MCP-Shortcut: Bei verbundenem Server `ferrum-build-elf` prüfen `cargo_gate`, `elf_stack_audit`,
  `elf_isa_and_irq_audit` und `elf_section_top` die nachfolgenden Build-, Stack-, ISA-,
  Treiber-Isolations- und Zero-SIMD-IRQ-Checks direkt In-Process; bei Bedarf bleiben
  `scripts/check-*.py` als Fallback nutzbar.)*
- Bei Audio-Änderungen: `CORB rp == wp == RIRB wp`, keine Underruns (`ur=0`), nicht-triviale
  Roh-PCM-Samples ohne Clipping (`peak <= 32767`, beim Ring-DMA z. B. `ring_repeats=0`,
  `block_repeats=0`).
- Bei Kernel-Builds: ELF64-Audio-Isolation (`realtek` nur in `kernel.a1181`, `intel-hda` nur in
  `kernel.a1278`/`kernel.a1425`, `cirrus` nur in `kernel.a1502`) sowie vollständiges ISA-, Isolations- &
  Zero-SIMD-IRQ-Gate über `make isa-check ISA_CHECK_ARGS=--require-all` (bzw.
  `cargo run --release --manifest-path tools/ferrum-build-elf/Cargo.toml --bin check-isa-gates --
  --require-all` oder das MCP-Tool `elf_isa_and_irq_audit`). Der `iced-x86`-Prüfer verifiziert In-Process
  ohne `llvm-objdump`/Regex-Workarounds `0` AVX/VEX/SSE4.1/`lzcnt`/BMI1/`rdtscp`/`invpcid` in
  `BOOTIA32.EFI`, `kernel.a1181` und allen 13 Ring-3-ELFs (inkl. erlaubter SSE2-Opcodes
  `pextrw`/`pminub`/`pmaxub`, LLVM-`rep bsf`/`tzcnt` `F3 0F BC` als `[Hinweis]` sowie der `4`
  `CPUID`/`OSXSAVE`-geschützten `xgetbv`/`xsetbv` in `kernel.a1181`), `0` AVX2/FMA3/`lzcnt`/BMI1 in
  `BOOTX64.EFI` und `kernel.a1278`/`a1425`, `0` Ring-0-HAL-Symbole sowie alle 22 Zero-SIMD-IRQ-Stubs.
- Bei SMP-, Paging- oder Treiber-Änderungen: `make test-qemu-smoke`
  (`cargo run --release --manifest-path tools/ferrum-smoke-qemu/Cargo.toml -- --image target/ferrumos.img`)
  muss alle `10/10` Fälle
  (`-smp 2`, `-smp 1` und **`-smp 4,cores=2,threads=2` HT** über `a1278`, `a1502` `512B`/`4096B`
  und `a1181` `core2duo` **sowie** den `> 4 GiB`-High-RAM-Fall `a1278 (High-RAM 5G ZoneNormal + AP1) -smp 2`;
  auf Low-RAM-CI-Hosts `< 6 GiB MemAvailable` automatisch übersprungen) bestehen.
- **Smoke-Coverage für neue Befehle & Eviction-/Fault-Pfade:** Jedes neue Shell-, Diagnose- oder
  Benchmark-Kommando (`bootchart`, `ipcbench`, `run schedtest`, `faulttest`, …) sowie jeder neue
  Pool-/Eviction-Pfad (`shrink_parked_oom` → Spawn → Exit) muss mindestens einmal im
  automatisierten QEMU-Lauf ausgeführt werden (verhindert stille Regressionen wie `#18`).

---

# Teil B: Milestone-Abschluss (`Closeout`, ehem. `ferrum-milestone-closeout`)

Verbindliche Checkliste, um einen FerrumOS-Milestone auf `dev` vollständig, ehrlich verifiziert und
dokumentiert abzuschließen, bevor das GitHub-Release über `devop` erfolgt.

## 9. Delegation (verbindlich `Gemini 4 Neon (Medium)`)

Der Milestone-Closeout läuft **immer** in einem Subagenten mit **`Gemini 4 Neon (Medium)`**, nie direkt im
Hauptagenten *(Fallback ohne `Neon`: `Gemini Helium (High)`; keine Claude-Modelle verwenden)*:

1. Per `invoke_subagent` (`TypeName: "self"`, `Model: "Gemini 4 Neon (Medium)"` bzw. `"inherit"`, falls die
   Session bereits auf Gemini 4 Neon (Medium) steht) starten; fehlt das Modell, kurz beim Nutzer nachfragen.
2. Der Subagent führt §10–§15 auf `dev` aus (`rust-analyzer`: `rust_ferrum_audit`, `rust_file_outline`,
   `rust_find_usages`; bei `60-s`-Permission-Timeout sofort Fallback auf `rg -n` + `read_file`-Fenster) und
   meldet Abschlussbericht, Commit-Hash, CI- und Milestone-Status per `send_message`.

## 10. Verifikations-Gates & ehrlicher Hardware-Status auf `dev`

Alle Gates aus Teil A (§1–§8; bevorzugt per MCP `ferrum-build-elf`: `cargo_gate`, `elf_stack_audit`,
`elf_isa_and_irq_audit`, sonst CLI/Scripts) müssen auf `dev` **grün** sein:

1. **Basis-Matrix:** `make check`, `make test` und `make clippy` (inkl. `cargo clippy -p ferrum-kernel --lib
   --
   -D warnings`, `0` Warnungen).
2. **Release, Stack, ISA & Isolation:** `make image-release` (`BOOTX64.EFI`/`BOOTIA32.EFI`,
   `kernel.a1181`..`a1502`, `check-stack-sizes.py`), `make isa-check ISA_CHECK_ARGS=--require-all`
   (`check-isa-gates` / MCP `elf_isa_and_irq_audit`: `0` verbotene ISA-Instruktionen über Dual-EFI, alle 4
   Kernel und alle 13 Ring-3-ELFs, `0` Ring-0-HAL-Symbole, 22 Zero-SIMD-IRQ-Stubs),
   `python3 scripts/check-driver-isolation.py --strict` und `scripts/verify-ferrum.py` auf
   `target/ferrumos.img`.
3. **QEMU/OVMF-End-to-End:** Kopie von `target/ferrumos.img` in QEMU/OVMF-KVM mit aktiven
   Milestone-Geräten booten → sauber ins HUD, `RWX = 0`, keine Debug-Overlays, neue Befehle OK.
4. **Ehrliche Hardware-Status-Aufnahme (`A1181`..`A1502`):**
   - Pro Zielgerät (**A1181**, **A1278**, **A1425**, **A1502**) exakt belegen, was auf echter Hardware
     lief und was offen bleibt (niemals ungeprüft abhaken).
   - Steckt der `FERRUMOS`-Stick: **Partition 1** (`FAT32`: `*-boot.log`, `*-hardware.yaml`) **und**
     **Partition 2** (`exFAT` `FERRUM-DATA`: `*.bootchart.txt`, `*.ipcbench.txt`) rein lesend
     (`udisksctl mount -o ro -b /dev/sdX1` bzw. `sdX2`, getrennte Aufrufe mit `BypassSandbox: true`) prüfen,
     über alle 4 MacBooks auf Ausreißer vergleichen und in `docs/audio-benchmarks.md` + Abschlussbericht
     festhalten.
   - **Stick vor Commit/Abschluss immer aushängen:** `sync` und `udisksctl unmount -b <dev>` für **alle**
     gemounteten Partitionen (`sdX1`, `sdX2`), auch wenn bereits vorab gemountet.

## 11. Abschlussbericht anlegen (`docs/report/milestone-<N>-abschlussbericht.md`)

Erstelle `docs/report/milestone-<N>-abschlussbericht.md` auf Deutsch im etablierten Projektformat
(Referenz: `docs/report/milestone-7-abschlussbericht.md`):

- **Kopfblock:** Datum, Build-Ziele (Dual-EFI + 4× LZ4-Kernel), `BootInfo`-ABI-Version, Gesamtstatus (inkl.
  ehrlicher Angabe zu QEMU vs. echter Hardware).
- **§1 Testzusammenfassung:** Tabelle mit Testprofil/Gerät, Hardware-/QEMU-Topologie, geprüften Schwerpunkten
  und Ergebnis (`OK` / `Offen`).
- **§2 Erreichte Ergebnisse:** Geordnet nach den Phasen von `docs/planning/M<N>.md`, inkl. konkreter
  Dateipfade/Crates, wichtiger Hardware-Fixes und integrierter Tickets.
- **§3 Durchgeführte Verifikationen:** Konkrete Liste aller tatsächlich gelaufenen Befehle und Gates.
- **§4 Offene Punkte, Top-5-Tech-Debts & Ausblick:** Ehrliche Follow-ups/Risiken, Verweis auf die neu
  angelegten Top-5-Tech-Debt-Issues auf GitHub und kurzer Ausblick auf Milestone `M<N+1>`.

## 12. Top-5-Tech-Debt-Audit & GitHub-Issue-Hygiene

Nach Abschluss der Implementierung gezielt den Codebestand des Milestones (`git diff` seit dem letzten
Release, neu entstandene Workarounds, `TODO`/`FIXME`, Stack-Spitzenwerte, Code-Duplikate, fehlende
Hardware-Tests oder Sicherheits-/Performance-Kompromisse) auf technische Schulden prüfen:

1. **Top 5 Tech Debts identifizieren & priorisieren:** Genau die **5 wirkungsvollsten / riskantesten**
   offenen Tech Debts auswählen (mit Begründung, betroffenen Dateien/Crates und Nutzen/Risiko).
2. **Direkt auf GitHub als Issue (`Technical Debt`) anlegen:** Vorab Duplikat-Check auf GitHub durchführen
   (GitHub ist die einzige Wahrheit — keine lokale Backlog-Datei pflegen), per `gh issue create -R
   stefc/ferrum --body-file <tmp>` (`BypassSandbox: true`) anlegen und per GraphQL `updateIssue` direkt den
   **Issue Type `Technical Debt`** (`IT_kwDOAAcXOM44BiIM`) setzen.
3. **Milestone-Issues auf GitHub abgleichen:** Prüfen, ob umgesetzte Issues sauber geschlossen bzw. restliche
   offene Folgepunkte transparent auf GitHub vermerkt sind (niemals Hardware-Tests ungeprüft abhaken).

## 13. Projekt-Doku, GitHub-Milestone & Drei Top-Schwerpunkte (`docs/topics/vX.Y.Z.md`)

1. **`docs/roadmap.md` aktualisieren:** Übersichtstabelle (`✅` nur bei erfülltem Milestone-Ziel) + knappe
   Zusammenfassung; im Sprint-Abschnitt erledigte Punkte abhaken (`[x]`), offene Hardware-/Follow-up-Punkte
   ehrlich offen lassen (`[ ]`) und `docs/report/milestone-<N>-abschlussbericht.md` verlinken.
2. **GitHub-Milestone mit heutigem Enddatum schließen:** Per `gh api repos/stefc/ferrum/milestones/<M_NR> -X
   PATCH` (`BypassSandbox: true`) auf das **heutige Datum** (`due_on: "<YYYY-MM-DD>T00:00:00Z"`) sowie
   `state: "closed"` setzen (Enddatum ggf. auch in der Milestone-Beschreibung ergänzen).
3. **Begleit-Doku prüfen:** `docs/audio-benchmarks.md`, `AGENTS.md`, `ferrum-hardware-bringup/SKILL.md` und
   `README.md` bei Bedarf ohne lokale Benutzerpfade nachführen.
4. **Drei Top-Schwerpunkte (`docs/topics/vX.Y.Z.md`, Referenz `docs/topics/v0.5.0.md`):**
   - **Kopfblock:** Navigationszeile zu vorherigen `docs/topics/v*.md`, Referenz-Branch (`dev` bzw.
     `release/vX.Y.Z` samt Commit-Hash und Diff-Stat) sowie Leitmotiv.
   - **Genau drei Themen (`## Thema 1` bis `## Thema 3`):** jeweils (1) Technischer Kontext &
     Architekturentscheidung, (2) Original-Codeschnipsel direkt aus dem Repo mit Dateipfad und Zeilenangabe
     (keine erfundenen Beispiele, keine `/home/...`-Pfade), (3) kurze Erläuterung der Mechanik/Invariante.

## 14. Arbeitsbaum-Hygiene, Commit & grünes CI-Gate auf `dev`

1. `git status`, `git diff --stat` und Markdown prüfen: keine Build-Artefakte (`target/`, `dist/`, `*.efi`,
   `*.img`, `*.icns`), keine `/home/...`-Pfade, keine vergessenen Debug-Logs; alle neuen/bearbeiteten
   Markdown-Dokumente (`docs/report/milestone-<N>-abschlussbericht.md`, `docs/topics/vX.Y.Z.md`,
   `docs/roadmap.md`) per `cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 <pfade>`
   umbrechen und `--check` bestehen.
2. Gezielt stagen (`git add <pfade>`, niemals `git add -A`), auf `dev` committen (`docs(m<N>):
   Milestone-<N>-Abschlussbericht und Roadmap-Update`) und nach `origin/dev` pushen — `git add`, `git
   commit` und `git push` strikt als **getrennte Einzelbefehle** (`BypassSandbox: true`).
3. **Pflicht-Gate: CI auf `dev` muss grün sein:** Nach dem Push `CI` (`.github/workflows/ci.yml`) abwarten
   (`gh run list --branch dev --workflow CI --limit 5 --json databaseId,...`, danach `gh run watch <run-id>
   --exit-status` mit `BypassSandbox: true`). Bei roter CI zuerst auf `dev` beheben, pushen und erneut grün
   verifizieren.

## 15. Übergang zum Release

- Erst mit Abschluss-Commit **und** nachweislich grünem CI-Lauf auf `dev` ist der Milestone abgeschlossen.
- **Nicht eigenmächtig zum nächsten Milestone springen.**
- Auf Nutzerwunsch zum GitHub-Release (`v0.<N>.0`) nahtlos an den Skill `devop` übergeben (`dev` → `main` →
  `release/vX.Y` → QEMU-Screenshot → Versions- & Icon-Bump auf `dev`).
