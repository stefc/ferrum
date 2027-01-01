---
name: ferrum-qemu-testing
description: >-
  Use this skill when building, verifying, or QEMU/OVMF-testing FerrumOS specifically:
  dual-EFI/kernel builds (`kernel.ld` rebuilds, host clippy `--lib`), GPT/FAT32 images
  (`scripts/make-usb-img.sh`, `.VolumeIcon.icns`, `.disk_label*`), Intel-HDA/MacBook audio
  quirks (`A1181`..`A1502`), GOP bootscreen/`boot.log`/`<MODELL>-hardware.yaml`, stack &
  call-chain checks, Ed25519 `FRLZ4K v2` tamper tests, dual-partition `FAT32`+`exFAT` USB
  tests, Core-2-Duo ISA audits, and `make test-qemu-smoke` (`-smp 1` & `-smp 2`).
---

# FerrumOS Build-, Image- & QEMU/OVMF-Verifikation

Projektspezifisches Runbook für FerrumOS. Die generischen Host-/Sandbox-Schritte
(Rust-Nightly-`PATH` ohne Rustup-Proxy, QEMU-`vvfat`-Workaround, CachyOS-OVMF-Pfade,
`readonly=on` nur auf `pflash`, generische KVM-/Monitor-/WAV-Rezepte) stehen im globalen
Skill `rust-uefi-qemu-testing`.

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
  `python3 scripts/smoke-test-qemu.py --image target/ferrumos.img --filter tamper`, auch Teil von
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
  `kernel.a1278`/`kernel.a1425`, `cirrus` nur in `kernel.a1502`) und für `BOOTIA32.EFI` +
  `target/x86_64-unknown-none-core2/release/ferrum-kernel` per `/usr/bin/llvm-objdump -d` +
  Python-Regex prüfen, dass **0** AVX/VEX/SSE4.1-Instruktionen vorliegen (für `LZCNT`/`TZCNT`
  **AT&T-Suffix-Regex `\b(lzcnt|tzcnt)[bwlq]?\b`** nutzen, da `llvm-objdump` z. B. `tzcntl` ausgibt,
  und neue Module explizit gegen vorbestehende Altlast prüfen; in `kernel.a1181` sind
  seit M10 **`4`** `CPUID`/`OSXSAVE`-geschützte `xgetbv`/`xsetbv` erwartet: `2` in `ap1_asm_entry`
  und `2` aus dem in `graphics::diag` / `diag_cmds` ge-inlineten Check; kein POSIX
  `grep -E '\t...'` nutzen; in der SSE4.1-Regex **`pextr[bdq]`** statt `pextr[bwdq]` sowie keine
  SSE2-Opcodes wie `pminub`/`pmaxub` aufnehmen, da `pextrw`/`pminub`/`pmaxub` SSE2 sind).
- Bei SMP-, Paging- oder Treiber-Änderungen: `make test-qemu-smoke`
  (`python3 scripts/smoke-test-qemu.py --image target/ferrumos.img`) muss alle `10/10` Fälle
  (`-smp 2`, `-smp 1` und **`-smp 4,cores=2,threads=2` HT** über `a1278`, `a1502` `512B`/`4096B`
  und `a1181` `core2duo` **sowie** den `> 4 GiB`-High-RAM-Fall `a1278 (High-RAM 5G ZoneNormal + AP1) -smp 2`;
  auf Low-RAM-CI-Hosts `< 6 GiB MemAvailable` automatisch übersprungen) bestehen.
- **Smoke-Coverage für neue Befehle & Eviction-/Fault-Pfade:** Jedes neue Shell-, Diagnose- oder
  Benchmark-Kommando (`bootchart`, `ipcbench`, `run schedtest`, `faulttest`, …) sowie jeder neue
  Pool-/Eviction-Pfad (`shrink_parked_oom` → Spawn → Exit) muss mindestens einmal im
  automatisierten QEMU-Lauf ausgeführt werden (verhindert stille Regressionen wie `#18`).
